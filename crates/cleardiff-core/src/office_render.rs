//! Built-in visual page preview renderer and page-by-page pixel diff comparator for Office
//! and fixed-layout documents (`.docx`, `.doc`, `.pptx`, `.ppt`, `.ofd`, `.epub`, `.odt`, `.odp`, `.rtf`).
//!
//! Paginates extracted document content cleanly into visual pages (~45 lines or slide/page
//! boundaries per page), renders crisp RGBA PNG page cards with clean margins, headers/footers,
//! heading typography, and table cell borders, and computes side-by-side visual comparisons with
//! a pixel diff overlay PNG and exact mismatch percentage.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::document::{
    document_format_of_path, extract_document_bytes_with_options, extract_pptx_slide_texts,
    DocumentExtractOptions,
};
use crate::pdf_render::{encode_raw_pixels_to_png, RgbaCanvas};
use crate::{clean_display_path, resolve_user_path, CoreError, CoreResult};

const MAX_OFFICE_RENDER_FILE_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_OFFICE_PAGE_WIDTH: u32 = 820;
const DEFAULT_OFFICE_PAGE_HEIGHT: u32 = 1160;
const MIN_OFFICE_PAGE_WIDTH: u32 = 320;
const MAX_OFFICE_PAGE_WIDTH: u32 = 2400;
const MIN_OFFICE_PAGE_HEIGHT: u32 = 400;
const MAX_OFFICE_PAGE_HEIGHT: u32 = 2400;
const LINES_PER_VISUAL_PAGE: usize = 45;
const MAX_VISUAL_PAGES: usize = 2_000;
const MAX_TABLE_COLUMNS: usize = 8;
const OFFICE_RENDERER_ID: &str = "builtin-office-page-renderer";

/// A single rendered visual page of an Office / OFD / EPUB document encoded as a PNG data URL.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeVisualPageResult {
    pub page_index: usize,
    pub total_pages: usize,
    pub width: u32,
    pub height: u32,
    pub data_url: String,
    pub renderer: String,
}

/// Side-by-side visual comparison result for one page of two Office / OFD / EPUB documents,
/// including a pixel diff overlay PNG and mismatch percentage.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeVisualPageCompare {
    pub page_index: usize,
    pub left_total_pages: usize,
    pub right_total_pages: usize,
    pub width: u32,
    pub height: u32,
    pub left: Option<OfficeVisualPageResult>,
    pub right: Option<OfficeVisualPageResult>,
    pub diff_overlay_data_url: String,
    pub mismatch_pixels: u64,
    pub total_pixels: u64,
    pub mismatch_percent: f64,
    pub visual_identical: bool,
    pub renderer: String,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone)]
enum VisualLine {
    Heading {
        level: u8,
        text: String,
        align: TextAlign,
    },
    SectionDivider {
        label: String,
    },
    TableRow {
        cells: Vec<String>,
        row_in_table: usize,
    },
    Bullet {
        text: String,
        bold: bool,
    },
    Paragraph {
        text: String,
        bold: bool,
        align: TextAlign,
    },
    Blank,
}

impl VisualLine {
    fn visual_weight(&self) -> usize {
        match self {
            Self::Heading { level, .. } => {
                if *level <= 2 {
                    2
                } else {
                    1
                }
            }
            Self::SectionDivider { .. } => 2,
            Self::TableRow { .. } => 2,
            Self::Bullet { .. } | Self::Paragraph { .. } | Self::Blank => 1,
        }
    }
}

#[derive(Debug, Clone)]
struct VisualPage {
    section_label: Option<String>,
    lines: Vec<VisualLine>,
}

struct LoadedOfficePages {
    file_name: String,
    format_badge: String,
    pages: Vec<VisualPage>,
}

fn is_supported_office_format(fmt: &str) -> bool {
    matches!(
        fmt,
        "docx" | "doc" | "pptx" | "ppt" | "ofd" | "epub" | "odt" | "odp" | "rtf"
    )
}

fn read_office_file_bounded(path: &Path) -> CoreResult<Vec<u8>> {
    if !path.is_file() {
        return Err(CoreError::NotFound(format!(
            "文档文件不存在 / Document file not found: {}",
            clean_display_path(path)
        )));
    }
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_OFFICE_RENDER_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "文档超过 64MB 视觉预览上限 / Document exceeds 64MB visual preview limit".into(),
        ));
    }
    let file = File::open(path)?;
    let mut raw = Vec::with_capacity((meta.len() as usize).min(4 * 1024 * 1024));
    file.take(MAX_OFFICE_RENDER_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_OFFICE_RENDER_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "文档超过 64MB 视觉预览上限 / Document exceeds 64MB visual preview limit".into(),
        ));
    }
    Ok(raw)
}

fn parse_explicit_page_marker(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if let Some(inner) = trimmed
        .strip_prefix("--- ")
        .and_then(|s| s.strip_suffix(" ---"))
    {
        let low = inner.to_ascii_lowercase();
        if low.starts_with("page ") || low.starts_with("slide ") || low.starts_with("chapter ") {
            return Some(inner.to_string());
        }
    }
    None
}

fn parse_section_divider(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed == "---" {
        return Some(String::new());
    }
    trimmed
        .strip_prefix("--- ")
        .and_then(|s| s.strip_suffix(" ---"))
        .map(str::to_string)
}

/// Strips internal rich-format annotation tokens (`[H1]`, `[Align: ...]`, `[Style: ...]`,
/// `[/Style]`, `[colspan=...]`, `[vMerge=...]`) while preserving structural typography hints.
fn parse_styled_line_metadata(raw: &str) -> (Option<u8>, TextAlign, bool, String) {
    let mut rest = raw.trim();
    let mut heading: Option<u8> = None;
    let mut align = TextAlign::Left;
    let mut bold = false;

    loop {
        if rest.starts_with("[H") && rest.len() >= 4 && rest.as_bytes()[3] == b']' {
            let lvl_b = rest.as_bytes()[2];
            if (b'1'..=b'6').contains(&lvl_b) {
                heading = Some(lvl_b - b'0');
                rest = rest[4..].trim_start();
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix("[Align:") {
            if let Some(end) = after.find(']') {
                let inner = after[..end].to_ascii_lowercase();
                if inner.contains("center") {
                    align = TextAlign::Center;
                } else if inner.contains("right") {
                    align = TextAlign::Right;
                }
                rest = after[end + 1..].trim_start();
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix("[colspan=") {
            if let Some(end) = after.find(']') {
                rest = after[end + 1..].trim_start();
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix("[vMerge=") {
            if let Some(end) = after.find(']') {
                rest = after[end + 1..].trim_start();
                continue;
            }
        }
        break;
    }

    // Markdown heading prefix fallback (e.g. `# Title`, `## Section`).
    if heading.is_none() && rest.starts_with('#') {
        let hashes = rest.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && rest.as_bytes().get(hashes) == Some(&b' ') {
            heading = Some(hashes as u8);
            rest = rest[hashes + 1..].trim_start();
        }
    }

    // Strip inline `[Style: ...]` / `[/Style]` markers cleanly while capturing bold hints.
    let mut cleaned = String::with_capacity(rest.len());
    let mut cursor = rest;
    while let Some(pos) = cursor.find('[') {
        cleaned.push_str(&cursor[..pos]);
        let tail = &cursor[pos..];
        if let Some(after_style) = tail.strip_prefix("[Style:") {
            if let Some(end) = after_style.find(']') {
                let spec = after_style[..end].to_ascii_lowercase();
                if spec.contains("bold") {
                    bold = true;
                }
                cursor = after_style[end + 1..].trim_start_matches(' ');
                continue;
            }
        } else if let Some(after_end) = tail.strip_prefix("[/Style]") {
            cursor = after_end.trim_start_matches(' ');
            continue;
        }
        cleaned.push('[');
        cursor = &tail[1..];
    }
    cleaned.push_str(cursor);

    (heading, align, bold, cleaned.trim().to_string())
}

fn char_visual_units(ch: char) -> usize {
    let cp = ch as u32;
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x3FFFD
    ) {
        2
    } else {
        1
    }
}

fn wrap_text_by_units(text: &str, max_units: usize) -> Vec<String> {
    let limit = max_units.max(12);
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut cur_units = 0usize;

    for ch in text.chars() {
        let u = char_visual_units(ch);
        if cur_units + u > limit && !cur.is_empty() {
            // Prefer breaking at last ASCII space for clean English word wrapping.
            if let Some(sp_idx) = cur.rfind(' ') {
                if sp_idx > cur.len() / 2 {
                    let tail = cur[sp_idx + 1..].to_string();
                    cur.truncate(sp_idx);
                    lines.push(cur);
                    cur = tail;
                    cur_units = cur.chars().map(char_visual_units).sum();
                } else {
                    lines.push(std::mem::take(&mut cur));
                    cur_units = 0;
                }
            } else {
                lines.push(std::mem::take(&mut cur));
                cur_units = 0;
            }
        }
        if cur.is_empty() && ch == ' ' {
            continue;
        }
        cur.push(ch);
        cur_units += u;
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn truncate_to_units(text: &str, max_units: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let u = char_visual_units(ch);
        if used + u > max_units {
            if max_units >= 3 && !out.is_empty() {
                out.pop();
                out.push('…');
            }
            break;
        }
        out.push(ch);
        used += u;
    }
    out
}

fn section_text_to_visual_lines(
    section_text: &str,
    wrap_units: usize,
    treat_first_line_as_title: bool,
) -> Vec<VisualLine> {
    let mut result = Vec::new();
    let mut table_row_counter = 0usize;
    let mut saw_first_content = false;

    for raw_line in section_text.split('\n') {
        let trimmed_end = raw_line.trim_end();
        if trimmed_end.trim().is_empty() {
            table_row_counter = 0;
            if !matches!(result.last(), Some(VisualLine::Blank) | None) {
                result.push(VisualLine::Blank);
            }
            continue;
        }

        if let Some(div_label) = parse_section_divider(trimmed_end) {
            table_row_counter = 0;
            result.push(VisualLine::SectionDivider { label: div_label });
            saw_first_content = true;
            continue;
        }

        if trimmed_end.contains('\t') {
            let cells: Vec<String> = trimmed_end
                .split('\t')
                .take(MAX_TABLE_COLUMNS)
                .map(|c| {
                    let (_, _, _, clean) = parse_styled_line_metadata(c);
                    clean
                })
                .collect();
            result.push(VisualLine::TableRow {
                cells,
                row_in_table: table_row_counter,
            });
            table_row_counter += 1;
            saw_first_content = true;
            continue;
        }

        table_row_counter = 0;
        let (mut heading, align, bold, clean) = parse_styled_line_metadata(trimmed_end);
        if clean.is_empty() {
            continue;
        }

        if treat_first_line_as_title && !saw_first_content && heading.is_none() {
            heading = Some(1);
        }
        saw_first_content = true;

        if let Some(level) = heading {
            let h_units = if level <= 2 {
                (wrap_units * 7 / 10).max(20)
            } else {
                (wrap_units * 8 / 10).max(24)
            };
            for seg in wrap_text_by_units(&clean, h_units) {
                result.push(VisualLine::Heading {
                    level,
                    text: seg,
                    align,
                });
            }
            continue;
        }

        if let Some(bullet_body) = clean
            .strip_prefix("- ")
            .or_else(|| clean.strip_prefix("• "))
            .or_else(|| clean.strip_prefix("* "))
        {
            let b_units = wrap_units.saturating_sub(4).max(16);
            for (idx, seg) in wrap_text_by_units(bullet_body.trim(), b_units)
                .into_iter()
                .enumerate()
            {
                if idx == 0 {
                    result.push(VisualLine::Bullet { text: seg, bold });
                } else {
                    result.push(VisualLine::Paragraph {
                        text: format!("  {seg}"),
                        bold,
                        align: TextAlign::Left,
                    });
                }
            }
            continue;
        }

        for seg in wrap_text_by_units(&clean, wrap_units) {
            result.push(VisualLine::Paragraph {
                text: seg,
                bold,
                align,
            });
        }
    }

    result
}

fn paginate_sections(
    sections: Vec<(Option<String>, String, bool)>,
    wrap_units: usize,
) -> Vec<VisualPage> {
    let mut pages: Vec<VisualPage> = Vec::new();
    for (section_label, text, is_slide) in sections {
        let lines = section_text_to_visual_lines(&text, wrap_units, is_slide);
        if lines.is_empty() {
            pages.push(VisualPage {
                section_label,
                lines: Vec::new(),
            });
            if pages.len() >= MAX_VISUAL_PAGES {
                break;
            }
            continue;
        }

        let mut current: Vec<VisualLine> = Vec::new();
        let mut weight_used = 0usize;
        for line in lines {
            let w = line.visual_weight();
            if weight_used + w > LINES_PER_VISUAL_PAGE && !current.is_empty() {
                pages.push(VisualPage {
                    section_label: section_label.clone(),
                    lines: std::mem::take(&mut current),
                });
                weight_used = 0;
                if pages.len() >= MAX_VISUAL_PAGES {
                    break;
                }
                if matches!(line, VisualLine::Blank) {
                    continue;
                }
            }
            weight_used += w;
            current.push(line);
        }
        if !current.is_empty() && pages.len() < MAX_VISUAL_PAGES {
            pages.push(VisualPage {
                section_label,
                lines: current,
            });
        }
        if pages.len() >= MAX_VISUAL_PAGES {
            break;
        }
    }

    if pages.is_empty() {
        pages.push(VisualPage {
            section_label: None,
            lines: Vec::new(),
        });
    }
    pages
}

fn split_text_by_explicit_markers(text: &str) -> Vec<(Option<String>, String, bool)> {
    let mut sections: Vec<(Option<String>, String, bool)> = Vec::new();
    let mut cur_label: Option<String> = None;
    let mut cur_buf = String::new();

    for raw_line in text.replace("\r\n", "\n").split('\n') {
        if raw_line.contains('\x0c') {
            for (idx, part) in raw_line.split('\x0c').enumerate() {
                if idx > 0 {
                    sections.push((cur_label.take(), std::mem::take(&mut cur_buf), false));
                }
                if !part.is_empty() {
                    if !cur_buf.is_empty() {
                        cur_buf.push('\n');
                    }
                    cur_buf.push_str(part);
                }
            }
            continue;
        }
        if let Some(marker) = parse_explicit_page_marker(raw_line) {
            if !cur_buf.trim().is_empty() || cur_label.is_some() {
                let prev_is_slide = cur_label
                    .as_deref()
                    .is_some_and(|l| l.to_ascii_lowercase().starts_with("slide "));
                sections.push((cur_label.take(), std::mem::take(&mut cur_buf), prev_is_slide));
            }
            cur_label = Some(marker);
            continue;
        }
        if !cur_buf.is_empty() {
            cur_buf.push('\n');
        }
        cur_buf.push_str(raw_line);
    }

    if !cur_buf.trim().is_empty() || cur_label.is_some() || sections.is_empty() {
        let is_slide = cur_label
            .as_deref()
            .is_some_and(|l| l.to_ascii_lowercase().starts_with("slide "));
        sections.push((cur_label, cur_buf, is_slide));
    }

    sections
}

fn load_office_pages(path: &Path, width: u32) -> CoreResult<LoadedOfficePages> {
    let fmt = document_format_of_path(path).ok_or_else(|| {
        CoreError::Unsupported(format!(
            "不支持的文档视觉预览格式 / Unsupported format for office visual preview: {}",
            clean_display_path(path)
        ))
    })?;
    if !is_supported_office_format(fmt) {
        return Err(CoreError::Unsupported(format!(
            "格式 .{fmt} 不在 Office 视觉预览支持范围内 / Format .{fmt} is not supported by office visual preview"
        )));
    }

    let raw = read_office_file_bounded(path)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document")
        .to_string();

    // Estimate comfortable wrap width in ASCII character units based on target canvas width.
    let usable_px = f64::from(width) * 0.80;
    let body_font_px = (f64::from(width) / 68.0).clamp(11.0, 18.0);
    let char_px = body_font_px * 0.54;
    let wrap_units = ((usable_px / char_px).floor() as usize).clamp(32, 120);

    let sections: Vec<(Option<String>, String, bool)> = if fmt == "pptx" {
        let slides = extract_pptx_slide_texts(&raw, true)?;
        slides
            .into_iter()
            .enumerate()
            .map(|(idx, text)| (Some(format!("Slide {}", idx + 1)), text, true))
            .collect()
    } else {
        let opts = DocumentExtractOptions {
            include_formatting: fmt == "docx",
            include_comments_and_headers: true,
            ..DocumentExtractOptions::default()
        };
        let extracted = extract_document_bytes_with_options(&file_name, &raw, &opts)?
            .ok_or_else(|| {
                CoreError::Unsupported(format!(
                    "无法提取文档正文进行视觉预览 / Unable to extract text for visual preview: {file_name}"
                ))
            })?;
        split_text_by_explicit_markers(&extracted.text)
    };

    let pages = paginate_sections(sections, wrap_units);
    Ok(LoadedOfficePages {
        file_name,
        format_badge: fmt.to_ascii_uppercase(),
        pages,
    })
}

fn estimate_text_px(text: &str, font_px: f64) -> f64 {
    let scale = font_px.clamp(8.0, 96.0) / 16.0;
    let mut width = 0.0f64;
    for ch in text.chars() {
        if ch.is_ascii() {
            width += 8.0 * scale;
        } else {
            let units = char_visual_units(ch);
            width += if units >= 2 { 13.0 } else { 9.0 } * scale;
        }
    }
    width
}

fn draw_text_styled(
    canvas: &mut RgbaCanvas,
    x: f64,
    baseline_y: f64,
    font_px: f64,
    text: &str,
    rgba: [u8; 4],
    bold: bool,
) {
    canvas.draw_text(x, baseline_y, font_px, text, rgba);
    if bold {
        canvas.draw_text(x + 1.0, baseline_y, font_px, text, rgba);
    }
}

fn render_visual_page_canvas(
    doc: &LoadedOfficePages,
    page_index: usize,
    width: u32,
    height: u32,
) -> RgbaCanvas {
    let mut canvas = RgbaCanvas::new_white(width, height);
    let w_i = width as i32;
    let h_i = height as i32;

    // Soft slate stage backdrop.
    canvas.fill_rect(0, 0, w_i, h_i, [241, 245, 249, 255]);

    // Paper sheet card geometry with subtle drop shadow.
    let outer_pad_x = ((width as f64) * 0.035).round().clamp(10.0, 42.0) as i32;
    let outer_pad_y = ((height as f64) * 0.025).round().clamp(10.0, 36.0) as i32;
    let card_x = outer_pad_x;
    let card_y = outer_pad_y;
    let card_w = (w_i - outer_pad_x * 2).max(120);
    let card_h = (h_i - outer_pad_y * 2).max(160);

    // Subtle elevation shadow beneath paper sheet.
    canvas.fill_rect(
        card_x + 4,
        card_y + 5,
        card_x + card_w + 4,
        card_y + card_h + 5,
        [203, 213, 225, 140],
    );
    // Crisp white paper body + border.
    canvas.fill_rect(
        card_x,
        card_y,
        card_x + card_w,
        card_y + card_h,
        [255, 255, 255, 255],
    );
    canvas.draw_rect_border(card_x, card_y, card_w, card_h, 1, [203, 213, 225, 255]);

    let header_h = ((card_h as f64) * 0.055).round().clamp(36.0, 64.0) as i32;
    let footer_h = ((card_h as f64) * 0.045).round().clamp(30.0, 52.0) as i32;
    let margin_x = ((card_w as f64) * 0.065).round().clamp(18.0, 68.0);
    let content_x0 = f64::from(card_x) + margin_x;
    let content_x1 = f64::from(card_x + card_w) - margin_x;
    let content_w = (content_x1 - content_x0).max(80.0);

    // Header band.
    canvas.fill_rect(
        card_x + 1,
        card_y + 1,
        card_x + card_w - 1,
        card_y + header_h,
        [248, 250, 252, 255],
    );
    canvas.draw_line(
        f64::from(card_x + 1),
        f64::from(card_y + header_h),
        f64::from(card_x + card_w - 1),
        f64::from(card_y + header_h),
        1.0,
        [226, 232, 240, 255],
    );

    // Format badge pill inside header.
    let badge_font = (f64::from(header_h) * 0.28).clamp(10.0, 14.0);
    let badge_w = (estimate_text_px(&doc.format_badge, badge_font) + 14.0).round() as i32;
    let badge_h = (badge_font + 8.0).round() as i32;
    let badge_x = content_x0.round() as i32;
    let badge_y = card_y + (header_h - badge_h) / 2;
    canvas.fill_rect(
        badge_x,
        badge_y,
        badge_x + badge_w,
        badge_y + badge_h,
        [37, 99, 235, 255],
    );
    draw_text_styled(
        &mut canvas,
        f64::from(badge_x + 7),
        f64::from(badge_y + badge_h - 5),
        badge_font,
        &doc.format_badge,
        [255, 255, 255, 255],
        true,
    );

    // Header filename & page badge.
    let header_font = (f64::from(header_h) * 0.30).clamp(10.0, 15.0);
    let header_base_y = f64::from(card_y) + f64::from(header_h) * 0.65;
    let page = &doc.pages[page_index];
    let right_label = match &page.section_label {
        Some(lbl) => format!("{lbl}  ({}/{})", page_index + 1, doc.pages.len()),
        None => format!("Page {} / {}", page_index + 1, doc.pages.len()),
    };
    let right_w = estimate_text_px(&right_label, header_font);
    let right_x = (content_x1 - right_w).max(f64::from(badge_x + badge_w) + 12.0);
    let title_space_px = (right_x - f64::from(badge_x + badge_w) - 18.0).max(40.0);
    let max_title_units = ((title_space_px / (header_font * 0.55)).floor() as usize).max(8);
    let truncated_name = truncate_to_units(&doc.file_name, max_title_units);
    draw_text_styled(
        &mut canvas,
        f64::from(badge_x + badge_w + 10),
        header_base_y,
        header_font,
        &truncated_name,
        [51, 65, 85, 255],
        false,
    );
    draw_text_styled(
        &mut canvas,
        right_x,
        header_base_y,
        header_font,
        &right_label,
        [100, 116, 139, 255],
        false,
    );

    // Footer band.
    let footer_top = card_y + card_h - footer_h;
    canvas.fill_rect(
        card_x + 1,
        footer_top,
        card_x + card_w - 1,
        card_y + card_h - 1,
        [248, 250, 252, 255],
    );
    canvas.draw_line(
        f64::from(card_x + 1),
        f64::from(footer_top),
        f64::from(card_x + card_w - 1),
        f64::from(footer_top),
        1.0,
        [226, 232, 240, 255],
    );
    let footer_font = (f64::from(footer_h) * 0.30).clamp(10.0, 13.0);
    let footer_base_y = f64::from(footer_top) + f64::from(footer_h) * 0.65;
    let footer_left = format!("{} Preview", doc.format_badge);
    let footer_right = format!("{} / {}", page_index + 1, doc.pages.len());
    canvas.draw_text(
        content_x0,
        footer_base_y,
        footer_font,
        &footer_left,
        [148, 163, 184, 255],
    );
    let fr_w = estimate_text_px(&footer_right, footer_font);
    canvas.draw_text(
        (content_x1 - fr_w).max(content_x0),
        footer_base_y,
        footer_font,
        &footer_right,
        [100, 116, 139, 255],
    );

    // Body layout metrics.
    let body_top = f64::from(card_y + header_h) + 20.0;
    let body_bottom = f64::from(footer_top) - 16.0;
    let body_h = (body_bottom - body_top).max(60.0);
    let base_line_step = (body_h / (LINES_PER_VISUAL_PAGE as f64 + 1.0)).clamp(14.0, 32.0);
    let body_font = (base_line_step * 0.64).clamp(10.0, 18.0);
    let mut cursor_y = body_top + body_font;

    if page.lines.is_empty() {
        let placeholder = "(Empty Page)";
        let pw = estimate_text_px(placeholder, body_font + 2.0);
        canvas.draw_text(
            content_x0 + ((content_w - pw) * 0.5).max(0.0),
            body_top + body_h * 0.45,
            body_font + 2.0,
            placeholder,
            [148, 163, 184, 255],
        );
        return canvas;
    }

    for line in &page.lines {
        if cursor_y > body_bottom {
            break;
        }
        match line {
            VisualLine::Blank => {
                cursor_y += base_line_step * 0.65;
            }
            VisualLine::Heading { level, text, align } => {
                let h_font = match *level {
                    1 => (body_font * 1.55).clamp(14.0, 28.0),
                    2 => (body_font * 1.32).clamp(13.0, 24.0),
                    _ => (body_font * 1.15).clamp(12.0, 20.0),
                };
                cursor_y += h_font * 0.35;
                if cursor_y > body_bottom {
                    break;
                }
                let text_w = estimate_text_px(text, h_font);
                let draw_x = match align {
                    TextAlign::Center => content_x0 + ((content_w - text_w) * 0.5).max(0.0),
                    TextAlign::Right => (content_x1 - text_w).max(content_x0),
                    TextAlign::Left => {
                        if *level <= 2 {
                            content_x0 + 8.0
                        } else {
                            content_x0
                        }
                    }
                };
                if *level <= 2 && *align == TextAlign::Left {
                    // Crisp blue vertical accent indicator next to H1/H2 headings.
                    canvas.fill_rect(
                        content_x0.round() as i32,
                        (cursor_y - h_font * 0.90).round() as i32,
                        (content_x0 + 3.0).round() as i32,
                        (cursor_y + 2.0).round() as i32,
                        [37, 99, 235, 255],
                    );
                }
                draw_text_styled(
                    &mut canvas,
                    draw_x,
                    cursor_y,
                    h_font,
                    text,
                    [15, 23, 42, 255],
                    true,
                );
                if *level == 1 {
                    let rule_y = cursor_y + 5.0;
                    canvas.draw_line(
                        content_x0,
                        rule_y,
                        content_x1,
                        rule_y,
                        1.0,
                        [203, 213, 225, 255],
                    );
                    cursor_y += base_line_step * 1.25;
                } else {
                    cursor_y += base_line_step * 1.15;
                }
            }
            VisualLine::SectionDivider { label } => {
                let mid_y = cursor_y - body_font * 0.35;
                if label.is_empty() {
                    canvas.draw_line(
                        content_x0,
                        mid_y,
                        content_x1,
                        mid_y,
                        1.0,
                        [203, 213, 225, 255],
                    );
                } else {
                    let tag_font = (body_font * 0.88).clamp(9.0, 14.0);
                    let pill_w = (estimate_text_px(label, tag_font) + 16.0).min(content_w);
                    let pill_h = (tag_font + 8.0).round() as i32;
                    let pill_x = content_x0.round() as i32;
                    let pill_y = (cursor_y - tag_font - 2.0).round() as i32;
                    canvas.fill_rect(
                        pill_x,
                        pill_y,
                        pill_x + pill_w.round() as i32,
                        pill_y + pill_h,
                        [241, 245, 249, 255],
                    );
                    canvas.draw_rect_border(
                        pill_x,
                        pill_y,
                        pill_w.round() as i32,
                        pill_h,
                        1,
                        [203, 213, 225, 255],
                    );
                    canvas.draw_text(
                        f64::from(pill_x + 8),
                        f64::from(pill_y + pill_h - 5),
                        tag_font,
                        label,
                        [71, 85, 105, 255],
                    );
                    let line_start = f64::from(pill_x) + pill_w + 8.0;
                    if line_start < content_x1 {
                        canvas.draw_line(
                            line_start,
                            f64::from(pill_y + pill_h / 2),
                            content_x1,
                            f64::from(pill_y + pill_h / 2),
                            1.0,
                            [226, 232, 240, 255],
                        );
                    }
                }
                cursor_y += base_line_step * 1.25;
            }
            VisualLine::TableRow {
                cells,
                row_in_table,
            } => {
                let col_count = cells.len().clamp(1, MAX_TABLE_COLUMNS);
                let row_h = (base_line_step * 1.35).round().max(18.0);
                let row_top = (cursor_y - body_font).round() as i32;
                let row_h_i = row_h.round() as i32;
                if f64::from(row_top + row_h_i) > body_bottom {
                    break;
                }
                let col_w = content_w / (col_count as f64);
                let cell_font = (body_font * 0.90).clamp(9.0, 15.0);
                let cell_units = (((col_w - 10.0) / (cell_font * 0.55)).floor() as usize).max(4);

                let bg = if *row_in_table == 0 {
                    [241, 245, 249, 255]
                } else if row_in_table.is_multiple_of(2) {
                    [248, 250, 252, 255]
                } else {
                    [255, 255, 255, 255]
                };
                canvas.fill_rect(
                    content_x0.round() as i32,
                    row_top,
                    content_x1.round() as i32,
                    row_top + row_h_i,
                    bg,
                );
                canvas.draw_rect_border(
                    content_x0.round() as i32,
                    row_top,
                    content_w.round() as i32,
                    row_h_i,
                    1,
                    [203, 213, 225, 255],
                );
                for (ci, cell) in cells.iter().take(col_count).enumerate() {
                    let cx = content_x0 + (ci as f64) * col_w;
                    if ci > 0 {
                        canvas.draw_line(
                            cx,
                            f64::from(row_top),
                            cx,
                            f64::from(row_top + row_h_i),
                            1.0,
                            [203, 213, 225, 255],
                        );
                    }
                    let clipped = truncate_to_units(cell, cell_units);
                    draw_text_styled(
                        &mut canvas,
                        cx + 5.0,
                        f64::from(row_top) + (row_h + cell_font * 0.72) * 0.5,
                        cell_font,
                        &clipped,
                        [30, 41, 59, 255],
                        *row_in_table == 0,
                    );
                }
                cursor_y = f64::from(row_top + row_h_i) + body_font;
            }
            VisualLine::Bullet { text, bold } => {
                let dot_x = (content_x0 + 4.0).round() as i32;
                let dot_y = (cursor_y - body_font * 0.45).round() as i32;
                canvas.fill_rect(dot_x, dot_y, dot_x + 4, dot_y + 4, [59, 130, 246, 255]);
                draw_text_styled(
                    &mut canvas,
                    content_x0 + 14.0,
                    cursor_y,
                    body_font,
                    text,
                    [30, 41, 59, 255],
                    *bold,
                );
                cursor_y += base_line_step;
            }
            VisualLine::Paragraph { text, bold, align } => {
                let text_w = estimate_text_px(text, body_font);
                let draw_x = match align {
                    TextAlign::Center => content_x0 + ((content_w - text_w) * 0.5).max(0.0),
                    TextAlign::Right => (content_x1 - text_w).max(content_x0),
                    TextAlign::Left => content_x0,
                };
                draw_text_styled(
                    &mut canvas,
                    draw_x,
                    cursor_y,
                    body_font,
                    text,
                    [30, 41, 59, 255],
                    *bold,
                );
                cursor_y += base_line_step;
            }
        }
    }

    canvas
}

fn encode_canvas_to_data_url(canvas: &RgbaCanvas) -> CoreResult<String> {
    let png = encode_raw_pixels_to_png(canvas.width, canvas.height, 4, &canvas.pixels).ok_or_else(
        || {
            CoreError::Internal(
                "文档视觉页面 PNG 编码失败 / Failed to encode rendered office page to PNG".into(),
            )
        },
    )?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    Ok(format!("data:image/png;base64,{b64}"))
}

fn normalize_dimensions(width: u32, height: u32) -> (u32, u32) {
    let w = if width == 0 {
        DEFAULT_OFFICE_PAGE_WIDTH
    } else {
        width.clamp(MIN_OFFICE_PAGE_WIDTH, MAX_OFFICE_PAGE_WIDTH)
    };
    let h = if height == 0 {
        DEFAULT_OFFICE_PAGE_HEIGHT
    } else {
        height.clamp(MIN_OFFICE_PAGE_HEIGHT, MAX_OFFICE_PAGE_HEIGHT)
    };
    (w, h)
}

/// Renders a single visual page (`0`-based `page_index`) of an Office / OFD / EPUB document
/// into a crisp RGBA PNG page card returned as `data:image/png;base64,...`.
pub fn render_office_document_page_png(
    path: &str,
    page_index: usize,
    width: u32,
    height: u32,
) -> CoreResult<OfficeVisualPageResult> {
    let resolved = resolve_user_path(path)?;
    let (w, h) = normalize_dimensions(width, height);
    let doc = load_office_pages(&resolved, w)?;
    let total_pages = doc.pages.len();
    if page_index >= total_pages {
        return Err(CoreError::InvalidInput(format!(
            "文档页码越界：请求第 {} 页，共 {total_pages} 页 / Page {} out of range (total {total_pages})",
            page_index + 1,
            page_index + 1
        )));
    }
    let canvas = render_visual_page_canvas(&doc, page_index, w, h);
    let data_url = encode_canvas_to_data_url(&canvas)?;
    Ok(OfficeVisualPageResult {
        page_index,
        total_pages,
        width: w,
        height: h,
        data_url,
        renderer: OFFICE_RENDERER_ID.to_string(),
    })
}

fn build_pixel_diff_overlay(
    left: &RgbaCanvas,
    right: &RgbaCanvas,
) -> (RgbaCanvas, u64, u64) {
    let w = left.width.min(right.width);
    let h = left.height.min(right.height);
    let mut overlay = RgbaCanvas::new_white(w, h);
    let total_pixels = u64::from(w).saturating_mul(u64::from(h));
    let mut mismatch_pixels = 0u64;

    for y in 0..h as usize {
        for x in 0..w as usize {
            let l_idx = (y * left.width as usize + x) * 4;
            let r_idx = (y * right.width as usize + x) * 4;
            let o_idx = (y * w as usize + x) * 4;

            let lr = left.pixels[l_idx];
            let lg = left.pixels[l_idx + 1];
            let lb = left.pixels[l_idx + 2];
            let rr = right.pixels[r_idx];
            let rg = right.pixels[r_idx + 1];
            let rb = right.pixels[r_idx + 2];

            if lr == rr && lg == rg && lb == rb {
                let luma = (u32::from(lr) * 299 + u32::from(lg) * 587 + u32::from(lb) * 114) / 1000;
                let faded = ((luma * 35 + 255 * 65) / 100).min(255) as u8;
                overlay.pixels[o_idx] = faded;
                overlay.pixels[o_idx + 1] = faded;
                overlay.pixels[o_idx + 2] = faded;
                overlay.pixels[o_idx + 3] = 255;
            } else {
                mismatch_pixels += 1;
                let l_luma = u32::from(lr) + u32::from(lg) + u32::from(lb);
                let r_luma = u32::from(rr) + u32::from(rg) + u32::from(rb);
                let highlight = if l_luma + 18 < r_luma {
                    // Darker on left -> removed / left-only visual ink (crimson red)
                    [239, 68, 68, 255]
                } else if r_luma + 18 < l_luma {
                    // Darker on right -> added / right-only visual ink (emerald green)
                    [16, 185, 129, 255]
                } else {
                    // Similar luminance chromatic change (amber)
                    [245, 158, 11, 255]
                };
                overlay.pixels[o_idx..o_idx + 4].copy_from_slice(&highlight);
            }
        }
    }

    (overlay, mismatch_pixels, total_pixels)
}

/// Renders and visually compares the specified `0`-based `page_index` of two Office / OFD / EPUB
/// documents side-by-side, producing both rendered PNGs, a pixel diff overlay PNG, and the exact
/// pixel mismatch percentage.
pub fn compare_office_pages_visual(
    left_path: &str,
    right_path: &str,
    page_index: usize,
) -> CoreResult<OfficeVisualPageCompare> {
    let left_resolved = resolve_user_path(left_path)?;
    let right_resolved = resolve_user_path(right_path)?;
    let width = DEFAULT_OFFICE_PAGE_WIDTH;
    let height = DEFAULT_OFFICE_PAGE_HEIGHT;

    let left_doc = load_office_pages(&left_resolved, width)?;
    let right_doc = load_office_pages(&right_resolved, width)?;
    let left_total_pages = left_doc.pages.len();
    let right_total_pages = right_doc.pages.len();

    if page_index >= left_total_pages && page_index >= right_total_pages {
        return Err(CoreError::InvalidInput(format!(
            "请求的第 {} 页超出两侧文档页数范围（左 {left_total_pages} 页 / 右 {right_total_pages} 页） / Requested page {} is out of range for both documents",
            page_index + 1,
            page_index + 1
        )));
    }

    let (left_canvas, left_result) = if page_index < left_total_pages {
        let canvas = render_visual_page_canvas(&left_doc, page_index, width, height);
        let data_url = encode_canvas_to_data_url(&canvas)?;
        let res = OfficeVisualPageResult {
            page_index,
            total_pages: left_total_pages,
            width,
            height,
            data_url,
            renderer: OFFICE_RENDERER_ID.to_string(),
        };
        (canvas, Some(res))
    } else {
        (RgbaCanvas::new_white(width, height), None)
    };

    let (right_canvas, right_result) = if page_index < right_total_pages {
        let canvas = render_visual_page_canvas(&right_doc, page_index, width, height);
        let data_url = encode_canvas_to_data_url(&canvas)?;
        let res = OfficeVisualPageResult {
            page_index,
            total_pages: right_total_pages,
            width,
            height,
            data_url,
            renderer: OFFICE_RENDERER_ID.to_string(),
        };
        (canvas, Some(res))
    } else {
        (RgbaCanvas::new_white(width, height), None)
    };

    let (overlay_canvas, mismatch_pixels, total_pixels) =
        build_pixel_diff_overlay(&left_canvas, &right_canvas);
    let diff_overlay_data_url = encode_canvas_to_data_url(&overlay_canvas)?;
    let mismatch_percent = if total_pixels == 0 {
        0.0
    } else {
        ((mismatch_pixels as f64) / (total_pixels as f64) * 100.0).clamp(0.0, 100.0)
    };
    let visual_identical =
        mismatch_pixels == 0 && left_result.is_some() && right_result.is_some();

    let summary = match (&left_result, &right_result) {
        (Some(_), Some(_)) if visual_identical => format!(
            "第 {} 页视觉渲染完全一致（差异像素 0.00%） / Page {} is visually identical (0.00% pixel diff)",
            page_index + 1,
            page_index + 1
        ),
        (Some(_), Some(_)) => format!(
            "第 {} 页存在视觉差异（差异像素 {mismatch_pixels}，占比 {mismatch_percent:.2}%） / Page {} differs visually ({mismatch_pixels} px, {mismatch_percent:.2}%)",
            page_index + 1,
            page_index + 1
        ),
        (Some(_), None) => format!(
            "右侧文档缺少第 {} 页（左 {left_total_pages} 页 / 右 {right_total_pages} 页） / Right document is missing page {}",
            page_index + 1,
            page_index + 1
        ),
        (None, Some(_)) => format!(
            "左侧文档缺少第 {} 页（左 {left_total_pages} 页 / 右 {right_total_pages} 页） / Left document is missing page {}",
            page_index + 1,
            page_index + 1
        ),
        (None, None) => unreachable!(),
    };

    Ok(OfficeVisualPageCompare {
        page_index,
        left_total_pages,
        right_total_pages,
        width,
        height,
        left: left_result,
        right: right_result,
        diff_overlay_data_url,
        mismatch_pixels,
        total_pixels,
        mismatch_percent,
        visual_identical,
        renderer: OFFICE_RENDERER_ID.to_string(),
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn build_zip(files: &[(&str, &str)]) -> Vec<u8> {
        let mut cur = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cur);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, body) in files {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(body.as_bytes()).unwrap();
            }
            zw.finish().unwrap();
        }
        cur.into_inner()
    }

    fn decode_data_url_png(url: &str) -> Vec<u8> {
        let b64 = url
            .strip_prefix("data:image/png;base64,")
            .expect("expected PNG data URL prefix");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .expect("valid base64");
        assert_eq!(&bytes[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        bytes
    }

    fn png_dims(bytes: &[u8]) -> (u32, u32) {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        (w, h)
    }

    #[test]
    fn renders_docx_pptx_ofd_epub_odt_and_rtf_into_valid_png_page_cards() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_office_vis_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. DOCX with heading + table + multi-page body (>50 lines)
        let mut body_paras = String::from(
            r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Quarterly Report</w:t></w:r></w:p>
            <w:tbl>
              <w:tr><w:tc><w:p><w:r><w:t>Metric</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Value</w:t></w:r></w:p></w:tc></w:tr>
              <w:tr><w:tc><w:p><w:r><w:t>Revenue</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>$12.4M</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#,
        );
        for i in 1..=55 {
            body_paras.push_str(&format!(
                "<w:p><w:r><w:t>Body paragraph line {i} verifying clean pagination.</w:t></w:r></w:p>"
            ));
        }
        let docx_xml = format!(
            r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body_paras}</w:body></w:document>"#
        );
        let docx_path = tmp.join("report.docx");
        std::fs::write(&docx_path, build_zip(&[("word/document.xml", &docx_xml)])).unwrap();

        let p0 = render_office_document_page_png(docx_path.to_str().unwrap(), 0, 720, 1020).unwrap();
        assert!(p0.total_pages >= 2, "expected pagination into >=2 pages");
        assert_eq!(p0.page_index, 0);
        assert_eq!(p0.width, 720);
        assert_eq!(p0.height, 1020);
        assert_eq!(p0.renderer, OFFICE_RENDERER_ID);
        let p0_png = decode_data_url_png(&p0.data_url);
        assert_eq!(png_dims(&p0_png), (720, 1020));

        let p1 = render_office_document_page_png(docx_path.to_str().unwrap(), 1, 720, 1020).unwrap();
        assert_eq!(p1.page_index, 1);
        assert_ne!(p0.data_url, p1.data_url);

        // 2. PPTX with 2 slides -> 2 visual slide pages
        let pptx_path = tmp.join("deck.pptx");
        std::fs::write(
            &pptx_path,
            build_zip(&[
                (
                    "ppt/slides/slide1.xml",
                    r#"<p:sld><a:p><a:r><a:t>Slide One Title</a:t></a:r></a:p></p:sld>"#,
                ),
                (
                    "ppt/slides/slide2.xml",
                    r#"<p:sld><a:p><a:r><a:t>Slide Two Roadmap</a:t></a:r></a:p></p:sld>"#,
                ),
            ]),
        )
        .unwrap();
        let s1 = render_office_document_page_png(pptx_path.to_str().unwrap(), 1, 640, 480).unwrap();
        assert_eq!(s1.total_pages, 2);
        assert_eq!(png_dims(&decode_data_url_png(&s1.data_url)), (640, 480));

        // 3. OFD with 2 pages
        let ofd_path = tmp.join("invoice.ofd");
        std::fs::write(
            &ofd_path,
            build_zip(&[
                (
                    "OFD.xml",
                    r#"<ofd:OFD xmlns:ofd="http://www.ofdspec.org/2016"><ofd:DocBody><ofd:DocRoot>Doc_0/Document.xml</ofd:DocRoot></ofd:DocBody></ofd:OFD>"#,
                ),
                (
                    "Doc_0/Document.xml",
                    r#"<ofd:Document><ofd:Pages><ofd:Page ID="1" BaseLoc="Pages/Page_0/Content.xml"/><ofd:Page ID="2" BaseLoc="Pages/Page_1/Content.xml"/></ofd:Pages></ofd:Document>"#,
                ),
                (
                    "Doc_0/Pages/Page_0/Content.xml",
                    r#"<ofd:Page><ofd:Content><ofd:Layer><ofd:TextObject><ofd:TextCode X="10" Y="20">电子发票第一页</ofd:TextCode></ofd:TextObject></ofd:Layer></ofd:Content></ofd:Page>"#,
                ),
                (
                    "Doc_0/Pages/Page_1/Content.xml",
                    r#"<ofd:Page><ofd:Content><ofd:Layer><ofd:TextObject><ofd:TextCode X="10" Y="20">明细附件第二页</ofd:TextCode></ofd:TextObject></ofd:Layer></ofd:Content></ofd:Page>"#,
                ),
            ]),
        )
        .unwrap();
        let ofd_res =
            render_office_document_page_png(ofd_path.to_str().unwrap(), 1, 0, 0).unwrap();
        assert_eq!(ofd_res.total_pages, 2);
        assert_eq!(
            png_dims(&decode_data_url_png(&ofd_res.data_url)),
            (DEFAULT_OFFICE_PAGE_WIDTH, DEFAULT_OFFICE_PAGE_HEIGHT)
        );

        // 4. EPUB, ODT, RTF
        let epub_path = tmp.join("book.epub");
        std::fs::write(
            &epub_path,
            build_zip(&[
                (
                    "META-INF/container.xml",
                    r#"<container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#,
                ),
                (
                    "OEBPS/content.opf",
                    r#"<package><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#,
                ),
                (
                    "OEBPS/ch1.xhtml",
                    r#"<html><body><h1>Chapter 1</h1><p>Visual preview of EPUB text.</p></body></html>"#,
                ),
            ]),
        )
        .unwrap();
        assert_eq!(
            render_office_document_page_png(epub_path.to_str().unwrap(), 0, 600, 800)
                .unwrap()
                .total_pages,
            1
        );

        let odt_path = tmp.join("memo.odt");
        std::fs::write(
            &odt_path,
            build_zip(&[(
                "content.xml",
                r#"<office:document><office:body><text:h>ODT Heading</text:h><text:p>ODT body line.</text:p></office:body></office:document>"#,
            )]),
        )
        .unwrap();
        assert!(render_office_document_page_png(odt_path.to_str().unwrap(), 0, 600, 800).is_ok());

        let rtf_path = tmp.join("note.rtf");
        std::fs::write(&rtf_path, br#"{\rtf1\ansi Hello RTF Visual Card\par Second line}"#).unwrap();
        assert!(render_office_document_page_png(rtf_path.to_str().unwrap(), 0, 600, 800).is_ok());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compares_office_pages_visually_with_overlay_png_and_mismatch_percentage() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_office_cmp_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();

        let left_docx = tmp.join("v1.docx");
        let left_clone = tmp.join("v1_copy.docx");
        let right_docx = tmp.join("v2.docx");

        let xml_v1 = r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Agreement v1</w:t></w:r></w:p><w:p><w:r><w:t>Amount: $10,000 USD</w:t></w:r></w:p></w:body></w:document>"#;
        let xml_v2 = r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Agreement v2</w:t></w:r></w:p><w:p><w:r><w:t>Amount: $25,500 USD (Revised)</w:t></w:r></w:p></w:body></w:document>"#;

        let bytes_v1 = build_zip(&[("word/document.xml", xml_v1)]);
        let bytes_v2 = build_zip(&[("word/document.xml", xml_v2)]);
        std::fs::write(&left_docx, &bytes_v1).unwrap();
        std::fs::write(&left_clone, &bytes_v1).unwrap();
        std::fs::write(&right_docx, &bytes_v2).unwrap();

        // Identical files -> 0% mismatch (comparing file against itself ensures identical header filename too)
        let same = compare_office_pages_visual(
            left_docx.to_str().unwrap(),
            left_docx.to_str().unwrap(),
            0,
        )
        .unwrap();
        assert!(same.visual_identical);
        assert_eq!(same.mismatch_pixels, 0);
        assert_eq!(same.mismatch_percent, 0.0);
        assert!(same.left.is_some());
        assert!(same.right.is_some());
        let same_overlay = decode_data_url_png(&same.diff_overlay_data_url);
        assert_eq!(
            png_dims(&same_overlay),
            (DEFAULT_OFFICE_PAGE_WIDTH, DEFAULT_OFFICE_PAGE_HEIGHT)
        );

        // Differing documents -> non-zero mismatch percentage + valid overlay PNG
        let diff = compare_office_pages_visual(
            left_docx.to_str().unwrap(),
            right_docx.to_str().unwrap(),
            0,
        )
        .unwrap();
        assert!(!diff.visual_identical);
        assert!(diff.mismatch_pixels > 0);
        assert!(diff.mismatch_percent > 0.0 && diff.mismatch_percent < 100.0);
        assert_eq!(diff.total_pixels, u64::from(diff.width) * u64::from(diff.height));
        let diff_overlay = decode_data_url_png(&diff.diff_overlay_data_url);
        assert_eq!(png_dims(&diff_overlay), (diff.width, diff.height));

        // Out-of-range page -> error
        assert!(compare_office_pages_visual(
            left_docx.to_str().unwrap(),
            right_docx.to_str().unwrap(),
            5,
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
