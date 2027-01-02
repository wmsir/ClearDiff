use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};

use crate::merge::{MergeHunkKind, MergeResolution, ThreeWayMergeResult};
use crate::text::{DiffRowKind, InlineSpan, TextDiffResult};

/// A review comment anchored to a side (`"left"`, `"right"`, or `"both"`) and 1-based line
/// number for embedding into exported HTML and Document Redline reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportReviewComment {
    pub id: String,
    pub side: String,
    pub line_no: usize,
    pub author: String,
    pub body: String,
    pub status: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommentSide {
    Left,
    Right,
    Both,
}

fn parse_comment_side(raw: &str) -> CommentSide {
    match raw.trim().to_ascii_lowercase().as_str() {
        "left" | "l" | "orig" | "original" => CommentSide::Left,
        "right" | "r" | "rev" | "revised" => CommentSide::Right,
        _ => CommentSide::Both,
    }
}

fn is_comment_resolved(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "resolved" | "closed" | "approved" | "done"
    )
}

struct ReviewCommentLabels {
    heading: &'static str,
    total: &'static str,
    open: &'static str,
    resolved: &'static str,
    col_id: &'static str,
    col_location: &'static str,
    col_status: &'static str,
    col_author: &'static str,
    col_comment: &'static str,
    col_created: &'static str,
    both_sides: &'static str,
}

impl ReviewCommentLabels {
    fn for_locale(locale: &str) -> Self {
        match cleardiff_core::resolve_report_locale(locale) {
            "zh-CN" => Self {
                heading: "审阅批注签核汇总",
                total: "批注总数",
                open: "待处理",
                resolved: "已解决",
                col_id: "编号",
                col_location: "位置",
                col_status: "状态",
                col_author: "审阅人",
                col_comment: "批注内容",
                col_created: "时间",
                both_sides: "双侧",
            },
            "zh-TW" => Self {
                heading: "審閱批註簽核彙總",
                total: "批註總數",
                open: "待處理",
                resolved: "已解決",
                col_id: "編號",
                col_location: "位置",
                col_status: "狀態",
                col_author: "審閱人",
                col_comment: "批註內容",
                col_created: "時間",
                both_sides: "雙側",
            },
            "de-DE" => Self {
                heading: "Prüfkommentare & Freigabe",
                total: "Gesamt",
                open: "Offen",
                resolved: "Erledigt",
                col_id: "ID",
                col_location: "Position",
                col_status: "Status",
                col_author: "Autor",
                col_comment: "Kommentar",
                col_created: "Erstellt",
                both_sides: "Beide",
            },
            "ja-JP" => Self {
                heading: "レビューコメント承認サマリー",
                total: "合計",
                open: "未解決",
                resolved: "解決済み",
                col_id: "ID",
                col_location: "位置",
                col_status: "状態",
                col_author: "作成者",
                col_comment: "コメント",
                col_created: "日時",
                both_sides: "両方",
            },
            "hi-IN" => Self {
                heading: "समीक्षा टिप्पणी स्वीकृति सारांश",
                total: "कुल",
                open: "खुला",
                resolved: "सुलझाया गया",
                col_id: "आईडी",
                col_location: "स्थान",
                col_status: "स्थिति",
                col_author: "लेखक",
                col_comment: "टिप्पणी",
                col_created: "समय",
                both_sides: "दोनों",
            },
            "fr-FR" => Self {
                heading: "Synthèse des commentaires de révision",
                total: "Total",
                open: "Ouvert",
                resolved: "Résolu",
                col_id: "ID",
                col_location: "Emplacement",
                col_status: "Statut",
                col_author: "Auteur",
                col_comment: "Commentaire",
                col_created: "Date",
                both_sides: "Deux côtés",
            },
            "ru-RU" => Self {
                heading: "Сводка замечаний проверки",
                total: "Всего",
                open: "Открыто",
                resolved: "Решено",
                col_id: "ID",
                col_location: "Позиция",
                col_status: "Статус",
                col_author: "Автор",
                col_comment: "Комментарий",
                col_created: "Дата",
                both_sides: "Обе стороны",
            },
            "it-IT" => Self {
                heading: "Riepilogo commenti di revisione",
                total: "Totale",
                open: "Aperto",
                resolved: "Risolto",
                col_id: "ID",
                col_location: "Posizione",
                col_status: "Stato",
                col_author: "Autore",
                col_comment: "Commento",
                col_created: "Data",
                both_sides: "Entrambi",
            },
            "pt-BR" => Self {
                heading: "Resumo de aprovação dos comentários",
                total: "Total",
                open: "Aberto",
                resolved: "Resolvido",
                col_id: "ID",
                col_location: "Local",
                col_status: "Status",
                col_author: "Autor",
                col_comment: "Comentário",
                col_created: "Data",
                both_sides: "Ambos",
            },
            "ko-KR" => Self {
                heading: "검토 의견 승인 요약",
                total: "전체",
                open: "미해결",
                resolved: "해결됨",
                col_id: "ID",
                col_location: "위치",
                col_status: "상태",
                col_author: "작성자",
                col_comment: "의견",
                col_created: "작성 시각",
                both_sides: "양쪽",
            },
            "es-ES" => Self {
                heading: "Resumen de aprobación de comentarios",
                total: "Total",
                open: "Abierto",
                resolved: "Resuelto",
                col_id: "ID",
                col_location: "Ubicación",
                col_status: "Estado",
                col_author: "Autor",
                col_comment: "Comentario",
                col_created: "Fecha",
                both_sides: "Ambos",
            },
            "tr-TR" => Self {
                heading: "İnceleme Yorumları Onay Özeti",
                total: "Toplam",
                open: "Açık",
                resolved: "Çözüldü",
                col_id: "ID",
                col_location: "Konum",
                col_status: "Durum",
                col_author: "Yazar",
                col_comment: "Yorum",
                col_created: "Tarih",
                both_sides: "Her ikisi",
            },
            "id-ID" => Self {
                heading: "Ringkasan Persetujuan Komentar Tinjauan",
                total: "Total",
                open: "Terbuka",
                resolved: "Selesai",
                col_id: "ID",
                col_location: "Lokasi",
                col_status: "Status",
                col_author: "Penulis",
                col_comment: "Komentar",
                col_created: "Waktu",
                both_sides: "Keduanya",
            },
            "nl-NL" => Self {
                heading: "Overzicht beoordelingsopmerkingen",
                total: "Totaal",
                open: "Open",
                resolved: "Opgelost",
                col_id: "ID",
                col_location: "Locatie",
                col_status: "Status",
                col_author: "Auteur",
                col_comment: "Opmerking",
                col_created: "Datum",
                both_sides: "Beide",
            },
            "ar-SA" => Self {
                heading: "ملخص اعتماد ملاحظات المراجعة",
                total: "الإجمالي",
                open: "مفتوح",
                resolved: "تم الحل",
                col_id: "المعرّف",
                col_location: "الموضع",
                col_status: "الحالة",
                col_author: "المراجع",
                col_comment: "الملاحظة",
                col_created: "التاريخ",
                both_sides: "الجانبان",
            },
            "vi-VN" => Self {
                heading: "Tổng hợp phê duyệt nhận xét rà soát",
                total: "Tổng số",
                open: "Đang mở",
                resolved: "Đã giải quyết",
                col_id: "ID",
                col_location: "Vị trí",
                col_status: "Trạng thái",
                col_author: "Người nhận xét",
                col_comment: "Nội dung",
                col_created: "Thời gian",
                both_sides: "Hai bên",
            },
            "bn-BD" => Self {
                heading: "পর্যালোচনা মন্তব্য অনুমোদন সারসংক্ষেপ",
                total: "মোট",
                open: "খোলা",
                resolved: "সমাধানকৃত",
                col_id: "আইডি",
                col_location: "অবস্থান",
                col_status: "অবস্থা",
                col_author: "লেখক",
                col_comment: "মন্তব্য",
                col_created: "সময়",
                both_sides: "উভয়",
            },
            _ => Self {
                heading: "Review Comments Sign-Off",
                total: "Total",
                open: "Open",
                resolved: "Resolved",
                col_id: "ID",
                col_location: "Location",
                col_status: "Status",
                col_author: "Author",
                col_comment: "Comment",
                col_created: "Created",
                both_sides: "Both",
            },
        }
    }
}

struct ReviewCommentIndex {
    left: HashMap<usize, Vec<usize>>,
    right: HashMap<usize, Vec<usize>>,
    both: HashMap<usize, Vec<usize>>,
}

impl ReviewCommentIndex {
    fn build(comments: &[ReportReviewComment]) -> Self {
        let mut idx = Self {
            left: HashMap::new(),
            right: HashMap::new(),
            both: HashMap::new(),
        };
        for (i, c) in comments.iter().enumerate() {
            match parse_comment_side(&c.side) {
                CommentSide::Left => idx.left.entry(c.line_no).or_default().push(i),
                CommentSide::Right => idx.right.entry(c.line_no).or_default().push(i),
                CommentSide::Both => idx.both.entry(c.line_no).or_default().push(i),
            }
        }
        idx
    }

    fn matching_indices(&self, left_line: Option<usize>, right_line: Option<usize>) -> Vec<usize> {
        let mut found = Vec::new();
        if let Some(l) = left_line {
            if let Some(v) = self.left.get(&l) {
                found.extend_from_slice(v);
            }
            if let Some(v) = self.both.get(&l) {
                found.extend_from_slice(v);
            }
        }
        if let Some(r) = right_line {
            if let Some(v) = self.right.get(&r) {
                found.extend_from_slice(v);
            }
            if let Some(v) = self.both.get(&r) {
                found.extend_from_slice(v);
            }
        }
        if found.len() > 1 {
            found.sort_unstable();
            found.dedup();
        }
        found
    }
}

fn format_comment_location(
    comment: &ReportReviewComment,
    lbl: &cleardiff_core::ReportLabels,
    clbl: &ReviewCommentLabels,
) -> String {
    let side_label = match parse_comment_side(&comment.side) {
        CommentSide::Left => lbl.left,
        CommentSide::Right => lbl.right,
        CommentSide::Both => clbl.both_sides,
    };
    format!("{} #{}", escape_html(side_label), comment.line_no)
}

fn format_comment_status_badge(
    comment: &ReportReviewComment,
    clbl: &ReviewCommentLabels,
) -> (&'static str, String) {
    let resolved = is_comment_resolved(&comment.status);
    let cls = if resolved { "rc-resolved" } else { "rc-open" };
    let trimmed = comment.status.trim();
    let lower = trimmed.to_ascii_lowercase();
    let label = if resolved {
        if lower == "resolved" || lower.is_empty() {
            escape_html(clbl.resolved)
        } else {
            format!("{} ({})", escape_html(clbl.resolved), escape_html(trimmed))
        }
    } else if lower == "open" || lower.is_empty() {
        escape_html(clbl.open)
    } else {
        format!("{} ({})", escape_html(clbl.open), escape_html(trimmed))
    };
    (cls, label)
}

fn render_inline_comment_cards(
    indices: &[usize],
    comments: &[ReportReviewComment],
    attached: &mut [bool],
    lbl: &cleardiff_core::ReportLabels,
    clbl: &ReviewCommentLabels,
    card_class: &str,
) -> String {
    let mut html = String::new();
    for &idx in indices {
        let c = &comments[idx];
        let anchor_attr = if !attached[idx] {
            attached[idx] = true;
            format!(" id=\"rc-inline-{idx}\"")
        } else {
            String::new()
        };
        let (st_cls, st_label) = format_comment_status_badge(c, clbl);
        let loc_html = format_comment_location(c, lbl, clbl);
        let safe_id = escape_html(&c.id);
        let safe_author = escape_html(&c.author);
        let safe_time = escape_html(&c.created_at);
        let safe_body = escape_html(&c.body);
        html.push_str(&format!(
            "<div class=\"{card_class} {st_cls}\"{anchor_attr}>\
               <div class=\"rc-card-head\">\
                 <span class=\"rc-badge {st_cls}\">{st_label}</span>\
                 <span class=\"rc-loc\">{loc_html}</span>\
                 <strong class=\"rc-author\">{safe_author}</strong>\
                 <span class=\"rc-id\">#{safe_id}</span>\
                 <span class=\"rc-time\">{safe_time}</span>\
               </div>\
               <div class=\"rc-card-body\">{safe_body}</div>\
             </div>"
        ));
    }
    html
}

fn render_review_summary_section(
    comments: &[ReportReviewComment],
    attached: &[bool],
    lbl: &cleardiff_core::ReportLabels,
    clbl: &ReviewCommentLabels,
    section_class: &str,
) -> String {
    if comments.is_empty() {
        return String::new();
    }
    let resolved_count = comments
        .iter()
        .filter(|c| is_comment_resolved(&c.status))
        .count();
    let open_count = comments.len() - resolved_count;

    let mut rows = String::with_capacity(comments.len() * 200);
    for (idx, c) in comments.iter().enumerate() {
        let (st_cls, st_label) = format_comment_status_badge(c, clbl);
        let loc_text = format_comment_location(c, lbl, clbl);
        let loc_cell = if attached.get(idx).copied().unwrap_or(false) {
            format!("<a class=\"rc-jump\" href=\"#rc-inline-{idx}\">{loc_text}</a>")
        } else {
            loc_text
        };
        let safe_id = escape_html(&c.id);
        let safe_author = escape_html(&c.author);
        let safe_body = escape_html(&c.body);
        let safe_time = escape_html(&c.created_at);
        rows.push_str(&format!(
            "        <tr>\
               <td class=\"rc-col-id\">{safe_id}</td>\
               <td class=\"rc-col-loc\">{loc_cell}</td>\
               <td class=\"rc-col-st\"><span class=\"rc-badge {st_cls}\">{st_label}</span></td>\
               <td class=\"rc-col-author\">{safe_author}</td>\
               <td class=\"rc-col-body\">{safe_body}</td>\
               <td class=\"rc-col-time\">{safe_time}</td>\
             </tr>\n"
        ));
    }

    format!(
        r#"<section class="{section_class}" aria-label="{heading}">
  <div class="rc-summary-head">
    <h2>{heading}</h2>
    <div class="rc-summary-pills">
      <span class="rc-pill rc-pill-total">{total_lbl}: {total}</span>
      <span class="rc-pill rc-open">{open_lbl}: {open_count}</span>
      <span class="rc-pill rc-resolved">{resolved_lbl}: {resolved_count}</span>
    </div>
  </div>
  <table class="rc-summary-table">
    <thead>
      <tr>
        <th>{col_id}</th>
        <th>{col_loc}</th>
        <th>{col_st}</th>
        <th>{col_author}</th>
        <th>{col_comment}</th>
        <th>{col_created}</th>
      </tr>
    </thead>
    <tbody>
{rows}    </tbody>
  </table>
</section>
"#,
        section_class = section_class,
        heading = escape_html(clbl.heading),
        total_lbl = escape_html(clbl.total),
        total = comments.len(),
        open_lbl = escape_html(clbl.open),
        open_count = open_count,
        resolved_lbl = escape_html(clbl.resolved),
        resolved_count = resolved_count,
        col_id = escape_html(clbl.col_id),
        col_loc = escape_html(clbl.col_location),
        col_st = escape_html(clbl.col_status),
        col_author = escape_html(clbl.col_author),
        col_comment = escape_html(clbl.col_comment),
        col_created = escape_html(clbl.col_created),
        rows = rows,
    )
}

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
    export_text_diff_html_inner(title, left_label, right_label, result, &[], locale)
}

/// Exports a localized standalone HTML text diff report with inline review comment cards
/// embedded beneath matching lines and a top review sign-off summary table.
pub fn export_text_diff_html_with_comments(
    left_title: &str,
    right_title: &str,
    diff: &TextDiffResult,
    comments: &[ReportReviewComment],
    locale: &str,
) -> String {
    let title = format!("{left_title} → {right_title}");
    export_text_diff_html_inner(&title, left_title, right_title, diff, comments, locale)
}

fn export_text_diff_html_inner(
    title: &str,
    left_label: &str,
    right_label: &str,
    result: &TextDiffResult,
    comments: &[ReportReviewComment],
    locale: &str,
) -> String {
    let lbl = cleardiff_core::ReportLabels::for_locale(locale);
    let clbl = ReviewCommentLabels::for_locale(locale);
    let comment_index = (!comments.is_empty()).then(|| ReviewCommentIndex::build(comments));
    let mut attached = vec![false; comments.len()];

    let mut rows_html = String::with_capacity(result.rows.len() * 140 + comments.len() * 200);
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

        if let Some(ref cidx) = comment_index {
            let matched = cidx.matching_indices(row.left_line_no, row.right_line_no);
            if !matched.is_empty() {
                let cards = render_inline_comment_cards(
                    &matched,
                    comments,
                    &mut attached,
                    &lbl,
                    &clbl,
                    "rc-card",
                );
                rows_html.push_str(&format!(
                    "<tr class=\"review-row\"><td colspan=\"4\"><div class=\"rc-thread\">{cards}</div></td></tr>\n"
                ));
            }
        }
    }

    let review_summary_html =
        render_review_summary_section(comments, &attached, &lbl, &clbl, "rc-summary");
    let review_meta_html = if comments.is_empty() {
        String::new()
    } else {
        let resolved_count = comments
            .iter()
            .filter(|c| is_comment_resolved(&c.status))
            .count();
        let open_count = comments.len() - resolved_count;
        format!(
            "\n    <span>{}: {} ({}: {}, {}: {})</span>",
            escape_html(clbl.total),
            comments.len(),
            escape_html(clbl.open),
            open_count,
            escape_html(clbl.resolved),
            resolved_count,
        )
    };
    let review_styles = if comments.is_empty() {
        ""
    } else {
        r#"
  .rc-summary { margin: 14px 20px; padding: 14px 16px; background: #25272b; border: 1px solid #393b40; border-radius: 8px; }
  .rc-summary-head { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 10px; margin-bottom: 10px; }
  .rc-summary h2 { margin: 0; font-size: 14px; font-weight: 600; color: #f1f5f9; }
  .rc-summary-pills { display: flex; flex-wrap: wrap; gap: 8px; font-size: 12px; }
  .rc-pill { padding: 2px 9px; border-radius: 999px; font-weight: 600; }
  .rc-pill-total { background: rgba(148, 163, 184, 0.16); color: #e2e8f0; }
  .rc-pill.rc-open, .rc-badge.rc-open { background: rgba(245, 158, 11, 0.2); color: #fbbf24; }
  .rc-pill.rc-resolved, .rc-badge.rc-resolved { background: rgba(16, 185, 129, 0.2); color: #34d399; }
  .rc-summary-table { width: 100%; border-collapse: collapse; table-layout: auto; font-family: inherit; font-size: 12px; }
  .rc-summary-table th { background: #1e1f22; color: #cbd5e1; padding: 6px 8px; border-bottom: 1px solid #393b40; text-align: left; }
  .rc-summary-table td { padding: 6px 8px; border-bottom: 1px solid #313338; vertical-align: top; }
  .rc-col-id, .rc-col-loc, .rc-col-st, .rc-col-time { white-space: nowrap; }
  .rc-col-body { white-space: pre-wrap; word-break: break-word; }
  .rc-jump { color: #60a5fa; text-decoration: none; }
  .rc-jump:hover { text-decoration: underline; }
  .rc-badge { display: inline-block; padding: 1px 7px; border-radius: 999px; font-size: 11px; font-weight: 600; }
  tr.review-row td { background: #1a1c20; padding: 6px 14px; border-bottom: 1px solid #323438; }
  .rc-thread { display: flex; flex-direction: column; gap: 6px; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif; }
  .rc-card { background: #262930; border: 1px solid #3a3d45; border-inline-start: 3px solid #f59e0b; border-radius: 6px; padding: 8px 10px; }
  .rc-card.rc-resolved { border-inline-start-color: #10b981; opacity: 0.9; }
  .rc-card-head { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; font-size: 11.5px; color: #9da1a8; margin-bottom: 4px; }
  .rc-author { color: #f1f5f9; }
  .rc-loc { padding: 1px 6px; border-radius: 4px; background: #1e2026; color: #cbd5e1; font-family: ui-monospace, Consolas, monospace; }
  .rc-id { color: #7e8490; font-family: ui-monospace, Consolas, monospace; }
  .rc-time { margin-inline-start: auto; color: #8c929d; }
  .rc-card-body { font-size: 12.5px; line-height: 1.5; color: #e5e7eb; white-space: pre-wrap; word-break: break-word; }"#
    };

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
  mark.hl-r {{ background: rgba(16, 185, 129, 0.42); color: #fff; border-radius: 2px; }}{review_styles}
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
    <span>{hunks_lbl}: {hunks}</span>{review_meta_html}
  </div>
</header>
{review_summary_html}<table>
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
        review_styles = review_styles,
        review_meta_html = review_meta_html,
        review_summary_html = review_summary_html,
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
            (MergeHunkKind::BothSame, _) if h.word_auto_merged => "Auto-Merged (Word-Level)",
            (MergeHunkKind::BothSame, _) => "Both Identical",
            (MergeHunkKind::Conflict, MergeResolution::Unresolved) => "Conflict (Unresolved)",
            (MergeHunkKind::Conflict, MergeResolution::TakeLeft) if h.regex_auto_resolved => {
                "Auto-Resolved (Regex → Left)"
            }
            (MergeHunkKind::Conflict, MergeResolution::TakeRight) if h.regex_auto_resolved => {
                "Auto-Resolved (Regex → Right)"
            }
            (MergeHunkKind::Conflict, MergeResolution::TakeBase) if h.regex_auto_resolved => {
                "Auto-Resolved (Regex → Base)"
            }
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

struct RedlineLabels {
    heading: &'static str,
    original_doc: &'static str,
    revised_doc: &'static str,
    unimportant: &'static str,
    empty_doc: &'static str,
}

impl RedlineLabels {
    fn for_locale(locale: &str) -> Self {
        match cleardiff_core::resolve_report_locale(locale) {
            "zh-CN" => Self {
                heading: "ClearDiff 文档修订红线报告",
                original_doc: "原文档",
                revised_doc: "修订稿",
                unimportant: "非重要差异",
                empty_doc: "文档内容为空",
            },
            "zh-TW" => Self {
                heading: "ClearDiff 文件修訂紅線報告",
                original_doc: "原文件",
                revised_doc: "修訂稿",
                unimportant: "非重要差異",
                empty_doc: "文件內容為空",
            },
            "de-DE" => Self {
                heading: "ClearDiff Dokument-Redline-Bericht",
                original_doc: "Original",
                revised_doc: "Überarbeitet",
                unimportant: "Unwesentlich",
                empty_doc: "Dokument ist leer",
            },
            "ja-JP" => Self {
                heading: "ClearDiff 文書改訂レッドラインレポート",
                original_doc: "元の文書",
                revised_doc: "改訂文書",
                unimportant: "軽微な差分",
                empty_doc: "文書は空です",
            },
            "hi-IN" => Self {
                heading: "ClearDiff दस्तावेज़ रेडलाइन रिपोर्ट",
                original_doc: "मूल दस्तावेज़",
                revised_doc: "संशोधित दस्तावेज़",
                unimportant: "गौण अंतर",
                empty_doc: "दस्तावेज़ खाली है",
            },
            "fr-FR" => Self {
                heading: "Rapport de révision de document — ClearDiff",
                original_doc: "Original",
                revised_doc: "Révisé",
                unimportant: "Mineur",
                empty_doc: "Document vide",
            },
            "ru-RU" => Self {
                heading: "Отчёт редакторских правок документа — ClearDiff",
                original_doc: "Исходный",
                revised_doc: "Редакция",
                unimportant: "Несущественно",
                empty_doc: "Документ пуст",
            },
            "it-IT" => Self {
                heading: "Rapporto di revisione documento — ClearDiff",
                original_doc: "Originale",
                revised_doc: "Revisionato",
                unimportant: "Secondario",
                empty_doc: "Documento vuoto",
            },
            "pt-BR" => Self {
                heading: "Relatório de revisão de documento — ClearDiff",
                original_doc: "Original",
                revised_doc: "Revisado",
                unimportant: "Menor",
                empty_doc: "Documento vazio",
            },
            "ko-KR" => Self {
                heading: "ClearDiff 문서 개정 레드라인 보고서",
                original_doc: "원본",
                revised_doc: "수정본",
                unimportant: "비중요 차이",
                empty_doc: "문서가 비어 있습니다",
            },
            "es-ES" => Self {
                heading: "Informe de revisión de documento — ClearDiff",
                original_doc: "Original",
                revised_doc: "Revisado",
                unimportant: "Menor",
                empty_doc: "Documento vacío",
            },
            "tr-TR" => Self {
                heading: "ClearDiff Belge Revizyon Raporu",
                original_doc: "Orijinal",
                revised_doc: "Revize",
                unimportant: "Önemsiz",
                empty_doc: "Belge boş",
            },
            "id-ID" => Self {
                heading: "Laporan Revisi Dokumen — ClearDiff",
                original_doc: "Dokumen Asli",
                revised_doc: "Dokumen Revisi",
                unimportant: "Minor",
                empty_doc: "Dokumen kosong",
            },
            "nl-NL" => Self {
                heading: "ClearDiff Documentrevisierapport",
                original_doc: "Origineel",
                revised_doc: "Herzien",
                unimportant: "Ondergeschikt",
                empty_doc: "Document is leeg",
            },
            "ar-SA" => Self {
                heading: "تقرير مراجعة وتعديلات المستند — ClearDiff",
                original_doc: "المستند الأصلي",
                revised_doc: "النسخة المعدّلة",
                unimportant: "تغييرات طفيفة",
                empty_doc: "المستند فارغ",
            },
            "vi-VN" => Self {
                heading: "Báo cáo rà soát chỉnh sửa tài liệu — ClearDiff",
                original_doc: "Bản gốc",
                revised_doc: "Bản sửa đổi",
                unimportant: "Không quan trọng",
                empty_doc: "Tài liệu trống",
            },
            "bn-BD" => Self {
                heading: "ClearDiff নথি সংশোধন রেডলাইন প্রতিবেদন",
                original_doc: "মূল নথি",
                revised_doc: "সংশোধিত নথি",
                unimportant: "অপ্রধান",
                empty_doc: "নথিটি খালি",
            },
            _ => Self {
                heading: "ClearDiff Document Redline Report",
                original_doc: "Original",
                revised_doc: "Revised",
                unimportant: "Unimportant",
                empty_doc: "Document is empty",
            },
        }
    }
}

const MAX_REDLINE_INLINE_LINE_BYTES: usize = 4_096;
const MAX_REDLINE_INLINE_LINES: usize = 4_000;
const REDLINE_INLINE_BUDGET: Duration = Duration::from_millis(500);

fn try_render_zipped_redline_spans(
    left_spans: &[InlineSpan],
    right_spans: &[InlineSpan],
) -> Option<String> {
    let mut out = String::with_capacity(
        left_spans.iter().map(|s| s.text.len()).sum::<usize>()
            + right_spans.iter().map(|s| s.text.len()).sum::<usize>()
            + 32,
    );
    let mut li = 0usize;
    let mut ri = 0usize;

    while li < left_spans.len() || ri < right_spans.len() {
        while li < left_spans.len() && left_spans[li].changed {
            if !left_spans[li].text.is_empty() {
                out.push_str("<del class=\"rl-del-inline\">");
                out.push_str(&escape_html(&left_spans[li].text));
                out.push_str("</del>");
            }
            li += 1;
        }
        while ri < right_spans.len() && right_spans[ri].changed {
            if !right_spans[ri].text.is_empty() {
                out.push_str("<ins class=\"rl-ins-inline\">");
                out.push_str(&escape_html(&right_spans[ri].text));
                out.push_str("</ins>");
            }
            ri += 1;
        }
        if li < left_spans.len() && ri < right_spans.len() {
            if left_spans[li].text != right_spans[ri].text {
                return None;
            }
            out.push_str(&escape_html(&left_spans[li].text));
            li += 1;
            ri += 1;
        } else if li < left_spans.len() || ri < right_spans.len() {
            return None;
        }
    }

    Some(out)
}

fn render_inline_redline_modified(
    left: &str,
    right: &str,
    left_spans: Option<&[InlineSpan]>,
    right_spans: Option<&[InlineSpan]>,
    inline_lines_used: &mut usize,
    inline_deadline: Instant,
) -> String {
    if let (Some(ls), Some(rs)) = (left_spans, right_spans) {
        if let Some(zipped) = try_render_zipped_redline_spans(ls, rs) {
            return if zipped.is_empty() {
                "<span class=\"rl-blank\">&nbsp;</span>".to_string()
            } else {
                zipped
            };
        }
    }

    if left.len() <= MAX_REDLINE_INLINE_LINE_BYTES
        && right.len() <= MAX_REDLINE_INLINE_LINE_BYTES
        && *inline_lines_used < MAX_REDLINE_INLINE_LINES
        && Instant::now() <= inline_deadline
    {
        *inline_lines_used += 1;
        let diff = TextDiff::configure()
            .timeout(Duration::from_millis(15))
            .diff_chars(left, right);
        let mut out = String::with_capacity(left.len() + right.len() + 32);
        let mut active_tag: Option<ChangeTag> = None;
        let mut buf = String::new();

        let flush = |tag: Option<ChangeTag>, text: &mut String, dst: &mut String| {
            if text.is_empty() {
                return;
            }
            match tag {
                Some(ChangeTag::Equal) => dst.push_str(&escape_html(text)),
                Some(ChangeTag::Delete) => {
                    dst.push_str("<del class=\"rl-del-inline\">");
                    dst.push_str(&escape_html(text));
                    dst.push_str("</del>");
                }
                Some(ChangeTag::Insert) => {
                    dst.push_str("<ins class=\"rl-ins-inline\">");
                    dst.push_str(&escape_html(text));
                    dst.push_str("</ins>");
                }
                None => {}
            }
            text.clear();
        };

        for change in diff.iter_all_changes() {
            let tag = change.tag();
            if active_tag != Some(tag) {
                flush(active_tag, &mut buf, &mut out);
                active_tag = Some(tag);
            }
            buf.push_str(change.value());
        }
        flush(active_tag, &mut buf, &mut out);

        return if out.is_empty() {
            "<span class=\"rl-blank\">&nbsp;</span>".to_string()
        } else {
            out
        };
    }

    let mut out = String::with_capacity(left.len() + right.len() + 64);
    if !left.is_empty() {
        out.push_str("<del class=\"rl-del-inline\">");
        out.push_str(&escape_html(left));
        out.push_str("</del>");
    }
    if !right.is_empty() {
        out.push_str("<ins class=\"rl-ins-inline\">");
        out.push_str(&escape_html(right));
        out.push_str("</ins>");
    }
    if out.is_empty() {
        "<span class=\"rl-blank\">&nbsp;</span>".to_string()
    } else {
        out
    }
}

/// Convenience wrapper for [`export_document_redline_html_localized`] using automatic locale detection.
pub fn export_document_redline_html(
    left_title: &str,
    right_title: &str,
    diff: &TextDiffResult,
) -> String {
    export_document_redline_html_localized(left_title, right_title, diff, "auto")
}

/// Exports a self-contained, print-friendly legal/document inline redline HTML report.
///
/// Renders summary metric cards (added, deleted, modified, unimportant, unchanged) with full
/// localization across all 17 canonical locales, followed by a single-column flowing redline
/// document with margin change bars, red strikethrough deletions (`<del>`), green underlined
/// insertions (`<ins>`), inline character-level change spans for modified lines, and `@media print`
/// pagination rules. All user-supplied titles and document text are strictly HTML-escaped.
pub fn export_document_redline_html_localized(
    left_title: &str,
    right_title: &str,
    diff: &TextDiffResult,
    locale: &str,
) -> String {
    export_document_redline_html_with_comments(left_title, right_title, diff, &[], locale)
}

/// Exports a self-contained, print-friendly legal/document inline redline HTML report with
/// inline review annotation cards embedded under matching lines and a top sign-off summary table.
pub fn export_document_redline_html_with_comments(
    left_title: &str,
    right_title: &str,
    diff: &TextDiffResult,
    comments: &[ReportReviewComment],
    locale: &str,
) -> String {
    let lbl = cleardiff_core::ReportLabels::for_locale(locale);
    let rl = RedlineLabels::for_locale(locale);
    let clbl = ReviewCommentLabels::for_locale(locale);
    let comment_index = (!comments.is_empty()).then(|| ReviewCommentIndex::build(comments));
    let mut attached = vec![false; comments.len()];

    let mut body_html = String::with_capacity(diff.rows.len() * 160 + comments.len() * 200 + 256);
    let inline_deadline = Instant::now() + REDLINE_INLINE_BUDGET;
    let mut inline_lines_used = 0usize;

    if diff.rows.is_empty() {
        body_html.push_str(&format!(
            "    <div class=\"rl-empty\">{}</div>\n",
            escape_html(rl.empty_doc)
        ));
    } else {
        for row in &diff.rows {
            match row.kind {
                DiffRowKind::Equal => {
                    let line_ref = row
                        .right_line_no
                        .or(row.left_line_no)
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    let txt = row
                        .right_text
                        .as_deref()
                        .or(row.left_text.as_deref())
                        .unwrap_or("");
                    let content = if txt.is_empty() {
                        "<span class=\"rl-blank\">&nbsp;</span>".to_string()
                    } else {
                        escape_html(txt)
                    };
                    body_html.push_str(&format!(
                        "    <div class=\"rl-row rl-eq\"><span class=\"rl-mark\" aria-hidden=\"true\"></span><span class=\"rl-ln\">{line_ref}</span><div class=\"rl-text\">{content}</div></div>\n"
                    ));
                }
                DiffRowKind::Unimportant => {
                    let line_ref = match (row.left_line_no, row.right_line_no) {
                        (Some(l), Some(r)) if l == r => l.to_string(),
                        (Some(l), Some(r)) => format!("{l}→{r}"),
                        (Some(l), None) => format!("L{l}"),
                        (None, Some(r)) => format!("R{r}"),
                        (None, None) => String::new(),
                    };
                    let txt = row
                        .right_text
                        .as_deref()
                        .or(row.left_text.as_deref())
                        .unwrap_or("");
                    let content = if txt.is_empty() {
                        "<span class=\"rl-blank\">&nbsp;</span>".to_string()
                    } else {
                        escape_html(txt)
                    };
                    body_html.push_str(&format!(
                        "    <div class=\"rl-row rl-unimp\"><span class=\"rl-mark\" aria-hidden=\"true\">·</span><span class=\"rl-ln\">{line_ref}</span><div class=\"rl-text\">{content}</div></div>\n"
                    ));
                }
                DiffRowKind::LeftOnly => {
                    let line_ref = row
                        .left_line_no
                        .map(|n| format!("L{n}"))
                        .unwrap_or_default();
                    let txt = row.left_text.as_deref().unwrap_or("");
                    let content = if txt.is_empty() {
                        "<del class=\"rl-del-inline rl-blank-chg\">&nbsp;</del>".to_string()
                    } else {
                        format!("<del class=\"rl-del-inline\">{}</del>", escape_html(txt))
                    };
                    body_html.push_str(&format!(
                        "    <div class=\"rl-row rl-del\"><span class=\"rl-mark\" aria-hidden=\"true\">−</span><span class=\"rl-ln\">{line_ref}</span><div class=\"rl-text\">{content}</div></div>\n"
                    ));
                }
                DiffRowKind::RightOnly => {
                    let line_ref = row
                        .right_line_no
                        .map(|n| format!("R{n}"))
                        .unwrap_or_default();
                    let txt = row.right_text.as_deref().unwrap_or("");
                    let content = if txt.is_empty() {
                        "<ins class=\"rl-ins-inline rl-blank-chg\">&nbsp;</ins>".to_string()
                    } else {
                        format!("<ins class=\"rl-ins-inline\">{}</ins>", escape_html(txt))
                    };
                    body_html.push_str(&format!(
                        "    <div class=\"rl-row rl-ins\"><span class=\"rl-mark\" aria-hidden=\"true\">+</span><span class=\"rl-ln\">{line_ref}</span><div class=\"rl-text\">{content}</div></div>\n"
                    ));
                }
                DiffRowKind::Changed => {
                    let line_ref = match (row.left_line_no, row.right_line_no) {
                        (Some(l), Some(r)) if l == r => l.to_string(),
                        (Some(l), Some(r)) => format!("{l}→{r}"),
                        (Some(l), None) => format!("L{l}"),
                        (None, Some(r)) => format!("R{r}"),
                        (None, None) => String::new(),
                    };
                    let l_txt = row.left_text.as_deref().unwrap_or("");
                    let r_txt = row.right_text.as_deref().unwrap_or("");
                    let content = render_inline_redline_modified(
                        l_txt,
                        r_txt,
                        row.left_spans.as_deref(),
                        row.right_spans.as_deref(),
                        &mut inline_lines_used,
                        inline_deadline,
                    );
                    body_html.push_str(&format!(
                        "    <div class=\"rl-row rl-mod\"><span class=\"rl-mark\" aria-hidden=\"true\">±</span><span class=\"rl-ln\">{line_ref}</span><div class=\"rl-text\">{content}</div></div>\n"
                    ));
                }
            }

            if let Some(ref cidx) = comment_index {
                let matched = cidx.matching_indices(row.left_line_no, row.right_line_no);
                if !matched.is_empty() {
                    let cards = render_inline_comment_cards(
                        &matched,
                        comments,
                        &mut attached,
                        &lbl,
                        &clbl,
                        "rl-review-card",
                    );
                    body_html.push_str(&format!(
                        "    <aside class=\"rl-review-thread\" aria-label=\"{}\">{cards}</aside>\n",
                        escape_html(clbl.heading)
                    ));
                }
            }
        }
    }

    let review_summary_html = if comments.is_empty() {
        String::new()
    } else {
        format!(
            "\n  {}",
            render_review_summary_section(comments, &attached, &lbl, &clbl, "rl-review-summary")
        )
    };
    let review_styles = if comments.is_empty() {
        ""
    } else {
        r#"
  .rl-review-summary {
    margin: 0;
    padding: 16px 30px 18px;
    border-bottom: 1px solid var(--border-hairline);
    background: #fcfdff;
  }
  .rc-summary-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 10px;
    margin-bottom: 10px;
  }
  .rl-review-summary h2 {
    margin: 0;
    font-size: 14.5px;
    font-weight: 700;
    color: var(--ink-primary);
  }
  .rc-summary-pills {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    font-size: 12px;
  }
  .rc-pill {
    padding: 2px 10px;
    border-radius: 999px;
    font-weight: 600;
  }
  .rc-pill-total {
    background: #f1f5f9;
    color: #334155;
  }
  .rc-pill.rc-open, .rc-badge.rc-open {
    background: #fef3c7;
    color: #92400e;
  }
  .rc-pill.rc-resolved, .rc-badge.rc-resolved {
    background: #d1fae5;
    color: #065f46;
  }
  .rc-summary-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 12.5px;
  }
  .rc-summary-table th {
    background: #f8fafc;
    color: var(--ink-muted);
    font-weight: 600;
    text-align: left;
    padding: 6px 8px;
    border-bottom: 1px solid var(--border-hairline);
  }
  .rc-summary-table td {
    padding: 6px 8px;
    border-bottom: 1px solid #eef2f6;
    vertical-align: top;
  }
  .rc-col-id, .rc-col-loc, .rc-col-st, .rc-col-time { white-space: nowrap; }
  .rc-col-body { white-space: pre-wrap; word-break: break-word; }
  .rc-jump { color: #2563eb; text-decoration: none; font-weight: 600; }
  .rc-jump:hover { text-decoration: underline; }
  .rc-badge {
    display: inline-block;
    padding: 1px 8px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 600;
  }
  .rl-review-thread {
    margin: 4px 0 8px 72px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif;
  }
  .rl-review-card {
    background: #fffbeb;
    border: 1px solid #fde68a;
    border-inline-start: 3px solid #d97706;
    border-radius: 6px;
    padding: 8px 12px;
    break-inside: avoid;
    page-break-inside: avoid;
  }
  .rl-review-card.rc-resolved {
    background: #f0fdf4;
    border-color: #bbf7d0;
    border-inline-start-color: #059669;
  }
  .rc-card-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    font-size: 11.5px;
    color: var(--ink-muted);
    margin-bottom: 4px;
  }
  .rc-author { color: var(--ink-primary); }
  .rc-loc {
    padding: 1px 6px;
    border-radius: 4px;
    background: rgba(15, 23, 42, 0.05);
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  }
  .rc-id {
    color: var(--ink-subtle);
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  }
  .rc-time {
    margin-inline-start: auto;
    color: var(--ink-subtle);
  }
  .rc-card-body {
    font-size: 13px;
    line-height: 1.55;
    color: var(--ink-primary);
    white-space: pre-wrap;
    word-break: break-word;
  }"#
    };

    let safe_left_title = escape_html(left_title);
    let safe_right_title = escape_html(right_title);
    let safe_heading = escape_html(rl.heading);
    let doc_title = format!("{safe_heading} — {safe_left_title} → {safe_right_title}");

    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}" dir="{html_dir}">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>{doc_title}</title>
<style>
  :root {{
    --bg-canvas: #f3f5f8;
    --bg-paper: #ffffff;
    --ink-primary: #18202c;
    --ink-muted: #5b6575;
    --ink-subtle: #8b95a5;
    --border-hairline: #e2e8f0;
    --del-ink: #b91c1c;
    --del-bg: #fee2e2;
    --del-bar: #dc2626;
    --del-row: #fef7f7;
    --ins-ink: #065f46;
    --ins-bg: #d1fae5;
    --ins-bar: #059669;
    --ins-row: #f3fdf8;
    --mod-bar: #2563eb;
    --mod-row: #f8fbff;
    --unimp-bar: #cbd5e1;
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    padding: 28px 18px 48px;
    background: var(--bg-canvas);
    color: var(--ink-primary);
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", "Noto Sans", sans-serif;
    line-height: 1.6;
    -webkit-font-smoothing: antialiased;
  }}
  .rl-page {{
    max-width: 920px;
    margin: 0 auto;
    background: var(--bg-paper);
    border: 1px solid var(--border-hairline);
    border-radius: 10px;
    box-shadow: 0 8px 28px rgba(15, 23, 42, 0.06);
    overflow: hidden;
  }}
  .rl-header {{
    padding: 24px 30px 20px;
    border-bottom: 1px solid var(--border-hairline);
    background: linear-gradient(180deg, #fbfcfe 0%, #ffffff 100%);
  }}
  .rl-header h1 {{
    margin: 0 0 10px 0;
    font-size: 20px;
    font-weight: 700;
    letter-spacing: -0.01em;
    color: var(--ink-primary);
  }}
  .rl-doc-meta {{
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px 16px;
    font-size: 13px;
    color: var(--ink-muted);
    margin-bottom: 16px;
  }}
  .rl-doc-pill {{
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 10px;
    border-radius: 6px;
    background: #f8fafc;
    border: 1px solid var(--border-hairline);
    max-width: 100%;
    word-break: break-all;
  }}
  .rl-doc-pill strong {{
    color: var(--ink-primary);
    font-weight: 600;
  }}
  .rl-summary-grid {{
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(132px, 1fr));
    gap: 10px;
    margin-bottom: 14px;
  }}
  .rl-card {{
    padding: 10px 14px;
    border-radius: 8px;
    border: 1px solid var(--border-hairline);
    background: #ffffff;
  }}
  .rl-card-label {{
    font-size: 11.5px;
    color: var(--ink-muted);
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.02em;
    margin-bottom: 2px;
  }}
  .rl-card-value {{
    font-size: 22px;
    font-weight: 700;
    line-height: 1.25;
    font-variant-numeric: tabular-nums;
  }}
  .rl-card-add {{ border-inline-start: 4px solid var(--ins-bar); }}
  .rl-card-add .rl-card-value {{ color: var(--ins-ink); }}
  .rl-card-del {{ border-inline-start: 4px solid var(--del-bar); }}
  .rl-card-del .rl-card-value {{ color: var(--del-ink); }}
  .rl-card-mod {{ border-inline-start: 4px solid var(--mod-bar); }}
  .rl-card-mod .rl-card-value {{ color: #1d4ed8; }}
  .rl-card-unimp {{ border-inline-start: 4px solid var(--unimp-bar); }}
  .rl-card-unimp .rl-card-value {{ color: var(--ink-muted); }}
  .rl-card-same {{ border-inline-start: 4px solid #94a3b8; }}
  .rl-card-same .rl-card-value {{ color: var(--ink-primary); }}
  .rl-legend {{
    display: flex;
    flex-wrap: wrap;
    gap: 14px;
    font-size: 12px;
    color: var(--ink-muted);
    padding-top: 8px;
    border-top: 1px dashed var(--border-hairline);
  }}
  .rl-legend-item {{
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }}
  .rl-body {{
    padding: 20px 26px 32px;
    font-family: Georgia, "Noto Serif SC", "Songti SC", "Times New Roman", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
    font-size: 14.5px;
    line-height: 1.78;
  }}
  .rl-empty {{
    padding: 36px 16px;
    text-align: center;
    color: var(--ink-subtle);
    font-style: italic;
  }}
  .rl-row {{
    display: grid;
    grid-template-columns: 18px 54px 1fr;
    gap: 0 8px;
    align-items: baseline;
    padding: 2px 10px 2px 8px;
    border-inline-start: 3px solid transparent;
    border-radius: 2px;
  }}
  .rl-row.rl-del {{
    border-inline-start-color: var(--del-bar);
    background: var(--del-row);
  }}
  .rl-row.rl-ins {{
    border-inline-start-color: var(--ins-bar);
    background: var(--ins-row);
  }}
  .rl-row.rl-mod {{
    border-inline-start-color: var(--mod-bar);
    background: var(--mod-row);
  }}
  .rl-row.rl-unimp {{
    border-inline-start-color: var(--unimp-bar);
    color: var(--ink-muted);
  }}
  .rl-mark {{
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    font-size: 12px;
    font-weight: 700;
    text-align: center;
    user-select: none;
  }}
  .rl-del .rl-mark {{ color: var(--del-bar); }}
  .rl-ins .rl-mark {{ color: var(--ins-bar); }}
  .rl-mod .rl-mark {{ color: var(--mod-bar); }}
  .rl-unimp .rl-mark {{ color: var(--ink-subtle); }}
  .rl-ln {{
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    font-size: 11px;
    color: var(--ink-subtle);
    text-align: end;
    user-select: none;
    white-space: nowrap;
  }}
  .rl-text {{
    white-space: pre-wrap;
    word-break: break-word;
    min-width: 0;
  }}
  del.rl-del-inline {{
    color: var(--del-ink);
    background: var(--del-bg);
    text-decoration: line-through;
    text-decoration-thickness: 1.5px;
    text-decoration-color: var(--del-bar);
    padding: 0 2px;
    border-radius: 2px;
  }}
  ins.rl-ins-inline {{
    color: var(--ins-ink);
    background: var(--ins-bg);
    text-decoration: underline;
    text-decoration-thickness: 1.5px;
    text-decoration-color: var(--ins-bar);
    text-underline-offset: 2px;
    padding: 0 2px;
    border-radius: 2px;
  }}
  .rl-blank {{
    display: inline-block;
    min-height: 1em;
  }}
  .rl-blank-chg {{
    display: inline-block;
    min-width: 1.5em;
  }}
  @page {{
    size: A4;
    margin: 16mm 14mm;
  }}
  @media print {{
    body {{
      background: #ffffff;
      padding: 0;
      color: #111827;
      -webkit-print-color-adjust: exact;
      print-color-adjust: exact;
    }}
    .rl-page {{
      max-width: none;
      border: none;
      border-radius: 0;
      box-shadow: none;
    }}
    .rl-header {{
      padding: 0 0 14px;
      background: #ffffff;
      break-after: avoid;
      page-break-after: avoid;
    }}
    .rl-summary-grid {{
      break-inside: avoid;
      page-break-inside: avoid;
    }}
    .rl-body {{
      padding: 12px 0 0;
      font-size: 11pt;
      line-height: 1.65;
    }}
    .rl-row {{
      break-inside: avoid;
      page-break-inside: avoid;
    }}
    del.rl-del-inline {{
      text-decoration: line-through !important;
    }}
    ins.rl-ins-inline {{
      text-decoration: underline !important;
    }}
  }}{review_styles}
</style>
</head>
<body>
<article class="rl-page">
  <header class="rl-header">
    <h1>{safe_heading}</h1>
    <div class="rl-doc-meta">
      <span class="rl-doc-pill"><strong>{orig_lbl}:</strong> {safe_left_title}</span>
      <span aria-hidden="true">→</span>
      <span class="rl-doc-pill"><strong>{rev_lbl}:</strong> {safe_right_title}</span>
      <span class="rl-doc-pill"><strong>{hunks_lbl}:</strong> {hunks}</span>
    </div>
    <section class="rl-summary-grid" aria-label="Summary">
      <div class="rl-card rl-card-add">
        <div class="rl-card-label">{added_lbl}</div>
        <div class="rl-card-value">{added}</div>
      </div>
      <div class="rl-card rl-card-del">
        <div class="rl-card-label">{deleted_lbl}</div>
        <div class="rl-card-value">{deleted}</div>
      </div>
      <div class="rl-card rl-card-mod">
        <div class="rl-card-label">{modified_lbl}</div>
        <div class="rl-card-value">{modified}</div>
      </div>
      <div class="rl-card rl-card-unimp">
        <div class="rl-card-label">{unimp_lbl}</div>
        <div class="rl-card-value">{unimportant}</div>
      </div>
      <div class="rl-card rl-card-same">
        <div class="rl-card-label">{same_lbl}</div>
        <div class="rl-card-value">{same}</div>
      </div>
    </section>
    <div class="rl-legend">
      <span class="rl-legend-item"><del class="rl-del-inline">{deleted_lbl}</del></span>
      <span class="rl-legend-item"><ins class="rl-ins-inline">{added_lbl}</ins></span>
      <span class="rl-legend-item">± {modified_lbl}</span>
      <span class="rl-legend-item">· {unimp_lbl}</span>
    </div>
  </header>{review_summary_html}
  <main class="rl-body">
{body}  </main>
</article>
</body>
</html>"#,
        html_lang = lbl.html_lang,
        html_dir = lbl.html_dir,
        doc_title = doc_title,
        safe_heading = safe_heading,
        orig_lbl = escape_html(rl.original_doc),
        rev_lbl = escape_html(rl.revised_doc),
        safe_left_title = safe_left_title,
        safe_right_title = safe_right_title,
        hunks_lbl = escape_html(lbl.hunks),
        hunks = diff.stats.total_hunks,
        added_lbl = escape_html(lbl.added),
        added = diff.stats.right_only_lines,
        deleted_lbl = escape_html(lbl.deleted),
        deleted = diff.stats.left_only_lines,
        modified_lbl = escape_html(lbl.modified),
        modified = diff.stats.changed_lines,
        unimp_lbl = escape_html(rl.unimportant),
        unimportant = diff.stats.unimportant_lines,
        same_lbl = escape_html(lbl.same),
        same = diff.stats.same_lines,
        review_styles = review_styles,
        review_summary_html = review_summary_html,
        body = body_html,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::merge_three_way;
    use crate::text::{diff_texts, TextDiffOptions};

    #[test]
    fn exports_three_way_merge_html_cleanly() {
        let res = merge_three_way("a\nleft_val\nc", "a\nbase_val\nc", "a\nright_val\nc");
        let html = export_three_way_merge_html_localized("Merge", "L", "B", "R", &res, "en");
        assert!(html.contains("<html lang=\"en\""));
        assert!(html.contains("left_val"));
        assert!(html.contains("right_val"));
        assert!(html.contains("mk-conflict"));
    }

    #[test]
    fn redline_html_renders_summary_inline_spans_markers_and_print_styles() {
        let left = concat!(
            "MASTER SERVICE AGREEMENT\n",
            "Section 1. Confidentiality applies.\n",
            "The fee is $1,000 due within 15 days.\n",
            "Legacy clause to remove.\n",
            "End of agreement."
        );
        let right = concat!(
            "master service agreement\n",
            "Section 1. Confidentiality applies.\n",
            "The fee is $1,250 due within 30 days.\n",
            "New indemnification clause added.\n",
            "Extra notice clause.\n",
            "End of agreement."
        );

        let diff = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignore_case: true,
                ..Default::default()
            },
        );
        let html = export_document_redline_html_localized(
            "MSA_v1.docx",
            "MSA_v2.docx",
            &diff,
            "en-US",
        );

        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("<html lang=\"en\" dir=\"ltr\">"));
        assert!(html.contains("ClearDiff Document Redline Report"));
        assert!(html.contains("MSA_v1.docx"));
        assert!(html.contains("MSA_v2.docx"));
        // Summary metric cards present
        assert!(html.contains("rl-summary-grid"));
        assert!(html.contains("rl-card-add"));
        assert!(html.contains("rl-card-del"));
        assert!(html.contains("rl-card-mod"));
        assert!(html.contains("rl-card-unimp"));
        // Flowing single-column redline rows and margin markers
        assert!(html.contains("rl-row rl-unimp"));
        assert!(html.contains("rl-row rl-eq"));
        assert!(html.contains("rl-row rl-mod"));
        assert!(html.contains("rl-row rl-ins"));
        // Inline char-level redline spans inside modified row (`000` -> `250` shares trailing `0`)
        assert!(html.contains(
            "<del class=\"rl-del-inline\">00</del><ins class=\"rl-ins-inline\">25</ins>0"
        ));
        assert!(html.contains(
            "<del class=\"rl-del-inline\">15</del><ins class=\"rl-ins-inline\">30</ins>"
        ));
        // Print pagination styles
        assert!(html.contains("@page"));
        assert!(html.contains("@media print"));
        assert!(html.contains("break-inside: avoid"));

        // Verify fallback char-level redline works even when compute_inline was disabled
        let no_inline_diff = diff_texts(
            "Pay $100 today.",
            "Pay $200 today.",
            &TextDiffOptions {
                compute_inline: false,
                ..Default::default()
            },
        );
        let no_inline_html = export_document_redline_html("old.txt", "new.txt", &no_inline_diff);
        assert!(no_inline_html.contains("<del class=\"rl-del-inline\">1</del><ins class=\"rl-ins-inline\">2</ins>"));

        // Verify deleted-only row and empty document handling
        let del_diff = diff_texts("keep\nremoved line", "keep", &TextDiffOptions::default());
        let del_html = export_document_redline_html_localized("a.txt", "b.txt", &del_diff, "en");
        assert!(del_html.contains("rl-row rl-del"));
        assert!(del_html.contains("<del class=\"rl-del-inline\">removed line</del>"));

        let empty_diff = diff_texts("", "", &TextDiffOptions::default());
        let empty_html =
            export_document_redline_html_localized("empty1", "empty2", &empty_diff, "zh-CN");
        assert!(empty_html.contains("rl-empty"));
        assert!(empty_html.contains("文档内容为空"));
    }

    #[test]
    fn redline_html_escapes_all_xss_vectors_strictly() {
        let left = concat!(
            "<script>alert('eq')</script>\n",
            "Old <img src=x onerror=\"alert(1)\"> clause\n",
            "<svg onload=alert('del')>deleted</svg>\n",
            "Anchor line between delete and insert\n",
            "CASE <b onmouseover='x'>unimp</b>"
        );
        let right = concat!(
            "<script>alert('eq')</script>\n",
            "New <img src=y onerror=\"alert(2)\"> clause\n",
            "Anchor line between delete and insert\n",
            "<iframe src=\"javascript:alert(3)\">added</iframe>\n",
            "case <b onmouseover='x'>unimp</b>"
        );

        let diff = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignore_case: true,
                ..Default::default()
            },
        );
        let html = export_document_redline_html_localized(
            "\"><script>alert('leftTitle')</script>",
            "' onclick=\"alert('rightTitle')\"><img src=x>",
            &diff,
            "en",
        );

        assert!(!html.contains("<script>"));
        assert!(!html.contains("<img "));
        assert!(!html.contains("<svg "));
        assert!(!html.contains("<iframe "));
        assert!(html.contains("&lt;script&gt;alert(&#39;leftTitle&#39;)&lt;/script&gt;"));
        assert!(html.contains("&lt;script&gt;alert(&#39;eq&#39;)&lt;/script&gt;"));
        assert!(html.contains("&lt;svg onload=alert(&#39;del&#39;)&gt;deleted&lt;/svg&gt;"));
        assert!(html.contains("&lt;iframe src=&quot;javascript:alert(3)&quot;&gt;added&lt;/iframe&gt;"));
    }

    #[test]
    fn redline_html_localizes_all_17_locales_and_obeys_copy_policy() {
        let diff = diff_texts(
            "Line A\nOld term",
            "Line A\nNew term\nAdded term",
            &TextDiffOptions::default(),
        );
        let en_html = export_document_redline_html_localized("orig.docx", "rev.docx", &diff, "en");

        let canonical_locales: [(&str, &str, &str); 17] = [
            ("en", "en", "ltr"),
            ("zh-CN", "zh-CN", "ltr"),
            ("zh-TW", "zh-Hant", "ltr"),
            ("de", "de", "ltr"),
            ("ja", "ja", "ltr"),
            ("hi", "hi", "ltr"),
            ("fr", "fr", "ltr"),
            ("ru", "ru", "ltr"),
            ("it", "it", "ltr"),
            ("pt", "pt-BR", "ltr"),
            ("ko", "ko", "ltr"),
            ("es", "es", "ltr"),
            ("tr", "tr", "ltr"),
            ("id", "id", "ltr"),
            ("nl", "nl", "ltr"),
            ("ar", "ar", "rtl"),
            ("vi", "vi", "ltr"),
        ];

        let forbidden_terms = [
            concat!("git", "hub.com"),
            concat!("tau", "ri"),
            concat!("ru", "st"),
            concat!("v", "ue"),
            concat!("elec", "tron"),
            concat!("web", "view2"),
            concat!("beyond ", "compare"),
            concat!("win", "merge"),
            concat!("ara", "xis"),
            concat!("kaleido", "scope"),
        ];

        for (tag, expected_lang, expected_dir) in canonical_locales {
            let html = export_document_redline_html_localized("orig.docx", "rev.docx", &diff, tag);
            assert!(
                html.contains(&format!("<html lang=\"{expected_lang}\" dir=\"{expected_dir}\">")),
                "Locale {tag} missing expected lang/dir header"
            );
            if tag != "en" {
                assert!(
                    !html.contains("<h1>ClearDiff Document Redline Report</h1>"),
                    "Locale {tag} fell back to English heading"
                );
            } else {
                assert_eq!(html, en_html);
            }
            let lower = html.to_ascii_lowercase();
            for term in forbidden_terms {
                assert!(
                    !lower.contains(term),
                    "Locale {tag} redline HTML violated copy policy with forbidden term: {term}"
                );
            }
        }

        // Unknown locale safely falls back to English LTR
        let fallback = export_document_redline_html_localized("a", "b", &diff, "zz-UNKNOWN");
        assert!(fallback.contains("<html lang=\"en\" dir=\"ltr\">"));
        assert!(fallback.contains("ClearDiff Document Redline Report"));
    }

    #[test]
    fn text_diff_and_redline_html_embed_inline_review_comments_and_signoff_summary() {
        let left = "Clause 1: Scope\nClause 2: Fee is $1,000\nClause 3: Legacy";
        let right = "Clause 1: Scope\nClause 2: Fee is $1,500\nClause 3: Modern\nClause 4: Extra";
        let diff = diff_texts(left, right, &TextDiffOptions::default());

        let comments = vec![
            ReportReviewComment {
                id: "C-101".into(),
                side: "right".into(),
                line_no: 2,
                author: "Alice".into(),
                body: "Confirm updated fee schedule.\nSecond detail line.".into(),
                status: "open".into(),
                created_at: "2027-01-02 10:00".into(),
            },
            ReportReviewComment {
                id: "C-102".into(),
                side: "left".into(),
                line_no: 3,
                author: "Bob".into(),
                body: "Legacy wording superseded.".into(),
                status: "resolved".into(),
                created_at: "2027-01-02 10:15".into(),
            },
            ReportReviewComment {
                id: "C-103".into(),
                side: "both".into(),
                line_no: 1,
                author: "Carol".into(),
                body: "Header verified.".into(),
                status: "resolved".into(),
                created_at: "2027-01-02 10:30".into(),
            },
            ReportReviewComment {
                id: "C-999".into(),
                side: "right".into(),
                line_no: 99,
                author: "Dave".into(),
                body: "Unmatched trailing note stays in summary.".into(),
                status: "open".into(),
                created_at: "2027-01-02 11:00".into(),
            },
        ];

        // 1. Side-by-side HTML diff report with comments
        let diff_html = export_text_diff_html_with_comments(
            "contract_v1.txt",
            "contract_v2.txt",
            &diff,
            &comments,
            "en",
        );
        assert!(diff_html.contains("Review Comments Sign-Off"));
        assert!(diff_html.contains("Total: 4"));
        assert!(diff_html.contains("Open: 2"));
        assert!(diff_html.contains("Resolved: 2"));
        assert!(diff_html.contains("rc-summary-table"));
        assert!(diff_html.contains("href=\"#rc-inline-0\""));
        assert!(diff_html.contains("href=\"#rc-inline-1\""));
        assert!(diff_html.contains("href=\"#rc-inline-2\""));
        // Unmatched comment C-999 is in summary table but does not emit broken inline link
        assert!(diff_html.contains("C-999"));
        assert!(!diff_html.contains("href=\"#rc-inline-3\""));
        // Inline annotation rows placed under matching lines
        assert!(diff_html.contains("<tr class=\"review-row\">"));
        assert!(diff_html.contains("id=\"rc-inline-0\""));
        assert!(diff_html.contains("Confirm updated fee schedule.\nSecond detail line."));
        // `both` comment on equal line 1 renders once (deduplicated)
        assert_eq!(diff_html.matches("id=\"rc-inline-2\"").count(), 1);
        // Summary table precedes the diff table
        let summary_pos = diff_html.find("rc-summary-table").expect("summary table");
        let diff_table_pos = diff_html.find("<thead>\n    <tr><th style=\"width:52px\">").expect("diff table");
        assert!(summary_pos < diff_table_pos);

        // 2. Document Redline HTML report with comments
        let redline_html = export_document_redline_html_with_comments(
            "contract_v1.docx",
            "contract_v2.docx",
            &diff,
            &comments,
            "zh-CN",
        );
        assert!(redline_html.contains("审阅批注签核汇总"));
        assert!(redline_html.contains("批注总数: 4"));
        assert!(redline_html.contains("待处理: 2"));
        assert!(redline_html.contains("已解决: 2"));
        assert!(redline_html.contains("rl-review-summary"));
        assert!(redline_html.contains("rl-review-thread"));
        assert!(redline_html.contains("rl-review-card"));
        assert!(redline_html.contains("id=\"rc-inline-0\""));
        assert!(redline_html.contains("Alice"));
        assert!(redline_html.contains("C-999"));
        let rl_sum_pos = redline_html.find("rl-review-summary").expect("rl summary");
        let rl_body_pos = redline_html.find("<main class=\"rl-body\">").expect("rl body");
        assert!(rl_sum_pos < rl_body_pos);

        // Empty comments produces identical redline output to export_document_redline_html_localized
        assert_eq!(
            export_document_redline_html_with_comments("a", "b", &diff, &[], "en"),
            export_document_redline_html_localized("a", "b", &diff, "en")
        );

        // Serde camelCase round-trip for ReportReviewComment
        let json = serde_json::to_string(&comments[0]).expect("serialize comment");
        assert!(json.contains("\"lineNo\":2"));
        assert!(json.contains("\"createdAt\":\"2027-01-02 10:00\""));
        let parsed: ReportReviewComment =
            serde_json::from_str(&json).expect("deserialize comment");
        assert_eq!(parsed, comments[0]);
    }

    #[test]
    fn review_comment_reports_escape_xss_strictly_and_obey_copy_policy_all_locales() {
        let diff = diff_texts("line 1", "line 1 updated", &TextDiffOptions::default());
        let evil_comments = vec![ReportReviewComment {
            id: "\"><script>alert('id')</script>".into(),
            side: "right".into(),
            line_no: 1,
            author: "<img src=x onerror=\"alert('author')\">".into(),
            body: "<svg onload=alert('body')>Review & 'quotes' \"ok\"</svg>".into(),
            status: "<iframe src=javascript:alert('st')>".into(),
            created_at: "2027<script>alert('t')</script>".into(),
        }];

        let html_diff = export_text_diff_html_with_comments(
            "<script>alert('L')</script>",
            "<script>alert('R')</script>",
            &diff,
            &evil_comments,
            "en",
        );
        let html_redline = export_document_redline_html_with_comments(
            "<script>alert('L')</script>",
            "<script>alert('R')</script>",
            &diff,
            &evil_comments,
            "en",
        );

        for out in [&html_diff, &html_redline] {
            assert!(!out.contains("<script>"));
            assert!(!out.contains("<img "));
            assert!(!out.contains("<svg "));
            assert!(!out.contains("<iframe "));
            assert!(out.contains("&lt;script&gt;alert(&#39;id&#39;)&lt;/script&gt;"));
            assert!(out.contains("&lt;img src=x onerror=&quot;alert(&#39;author&#39;)&quot;&gt;"));
            assert!(out.contains("&lt;svg onload=alert(&#39;body&#39;)&gt;"));
            assert!(out.contains("&lt;iframe src=javascript:alert(&#39;st&#39;)&gt;"));
            assert!(out.contains("2027&lt;script&gt;alert(&#39;t&#39;)&lt;/script&gt;"));
        }

        // Verify all 17 canonical locales obey FWPT copy policy with embedded review comments
        let clean_comments = vec![ReportReviewComment {
            id: "R1".into(),
            side: "right".into(),
            line_no: 1,
            author: "Reviewer".into(),
            body: "Looks good".into(),
            status: "resolved".into(),
            created_at: "2027-01-02".into(),
        }];
        let forbidden_terms = [
            concat!("git", "hub.com"),
            concat!("tau", "ri"),
            concat!("ru", "st"),
            concat!("v", "ue"),
            concat!("elec", "tron"),
            concat!("web", "view2"),
            concat!("beyond ", "compare"),
            concat!("win", "merge"),
            concat!("ara", "xis"),
            concat!("kaleido", "scope"),
        ];
        for locale in [
            "en", "zh-CN", "zh-TW", "de", "ja", "hi", "fr", "ru", "it", "pt", "ko", "es", "tr",
            "id", "nl", "ar", "vi",
        ] {
            let td = export_text_diff_html_with_comments("a.txt", "b.txt", &diff, &clean_comments, locale);
            let rl = export_document_redline_html_with_comments("a.docx", "b.docx", &diff, &clean_comments, locale);
            for out in [&td, &rl] {
                let lower = out.to_ascii_lowercase();
                for term in forbidden_terms {
                    assert!(
                        !lower.contains(term),
                        "Locale {locale} review report violated copy policy with term: {term}"
                    );
                }
            }
        }
    }
}
