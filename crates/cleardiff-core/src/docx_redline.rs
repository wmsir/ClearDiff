//! Native WordprocessingML (`.docx`) Tracked-Changes Redline & Review Comment exporter.
//!
//! Produces a standards-compliant ECMA-376 `.docx` ZIP package containing
//! `[Content_Types].xml`, `_rels/.rels`, `word/_rels/document.xml.rels`,
//! `word/document.xml`, `word/styles.xml`, `word/settings.xml` (with `<w:trackRevisions/>`),
//! optional `word/comments.xml`, and `docProps/core.xml`.

use std::collections::BTreeMap;
use std::io::{Cursor, Write};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::{atomic_write_bytes, resolve_user_path, CoreError, CoreResult};

/// A single inline diff run inside a redline paragraph (`"equal"`, `"insert"`, or `"delete"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocxRedlineRun {
    /// Run revision kind: `"equal"`, `"insert"`, or `"delete"`.
    pub kind: String,
    pub text: String,
}

/// A single logical paragraph with optional 1-based line anchor and ordered diff runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocxRedlineParagraph {
    pub line_no: Option<usize>,
    pub runs: Vec<DocxRedlineRun>,
}

/// A review comment anchored to a diff line and exported into `word/comments.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffReviewComment {
    pub id: String,
    pub side: String,
    pub line_no: usize,
    pub author: String,
    pub body: String,
    pub status: String,
    pub created_at: String,
}

/// Strictly escapes a string for XML 1.0 text nodes and attribute values, stripping illegal
/// XML 1.0 control characters so office suites open the generated package without repair prompts.
fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(ch),
            // Strip illegal XML 1.0 control chars and non-characters.
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

fn author_initials(author: &str) -> String {
    let cleaned: Vec<char> = author
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect();
    if cleaned.is_empty() {
        return "CD".to_string();
    }
    let words: Vec<&str> = author.split_whitespace().collect();
    if words.len() >= 2 {
        let mut s = String::new();
        for w in words.iter().take(2) {
            if let Some(ch) = w.chars().next() {
                for up in ch.to_uppercase() {
                    s.push(up);
                }
            }
        }
        if !s.is_empty() {
            return s;
        }
    }
    cleaned.into_iter().take(2).collect()
}

fn normalize_iso_timestamp(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 19
        && trimmed.as_bytes()[4] == b'-'
        && trimmed.as_bytes()[7] == b'-'
        && (trimmed.as_bytes()[10] == b'T' || trimmed.as_bytes()[10] == b't')
        && trimmed.as_bytes()[13] == b':'
        && trimmed.as_bytes()[16] == b':'
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'.' | b'+' | b'Z'))
    {
        trimmed.to_string()
    } else {
        fallback.to_string()
    }
}

/// Emits `<w:t>` / `<w:delText>` nodes inside an open `<w:r>`, splitting `\n` into `<w:br/>`
/// and `\t` into `<w:tab/>` so multi-line or tabbed runs stay valid WordprocessingML.
fn write_run_text_elements(out: &mut String, text: &str, is_deletion: bool) {
    let tag_name = if is_deletion { "w:delText" } else { "w:t" };
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    for (line_idx, line) in lines.iter().enumerate() {
        if line_idx > 0 {
            out.push_str("<w:br/>");
        }
        let segments: Vec<&str> = line.split('\t').collect();
        for (seg_idx, seg) in segments.iter().enumerate() {
            if seg_idx > 0 {
                out.push_str("<w:tab/>");
            }
            if !seg.is_empty() || (lines.len() == 1 && segments.len() == 1) {
                out.push('<');
                out.push_str(tag_name);
                out.push_str(" xml:space=\"preserve\">");
                out.push_str(&xml_escape(seg));
                out.push_str("</");
                out.push_str(tag_name);
                out.push('>');
            }
        }
    }
}

fn build_content_types_xml(has_comments: bool) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
  <Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>
"#,
    );
    if has_comments {
        xml.push_str(
            "  <Override PartName=\"/word/comments.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml\"/>\n",
        );
    }
    xml.push_str(
        r#"  <Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
</Types>
"#,
    );
    xml
}

fn build_root_rels_xml() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>
</Relationships>
"#
}

fn build_document_rels_xml(has_comments: bool) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
"#,
    );
    if has_comments {
        xml.push_str(
            "  <Relationship Id=\"rId3\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments\" Target=\"comments.xml\"/>\n",
        );
    }
    xml.push_str("</Relationships>\n");
    xml
}

fn build_core_props_xml(title: &str, author: &str, timestamp: &str) -> String {
    let esc_title = xml_escape(title);
    let esc_author = xml_escape(author);
    let esc_ts = xml_escape(timestamp);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:dcmitype="http://purl.org/dc/dcmitype/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <dc:title>{esc_title}</dc:title>
  <dc:creator>{esc_author}</dc:creator>
  <cp:lastModifiedBy>{esc_author}</cp:lastModifiedBy>
  <dcterms:created xsi:type="dcterms:W3CDTF">{esc_ts}</dcterms:created>
  <dcterms:modified xsi:type="dcterms:W3CDTF">{esc_ts}</dcterms:modified>
</cp:coreProperties>
"#
    )
}

fn build_settings_xml() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:trackRevisions/>
  <w:defaultTabStop w:val="720"/>
  <w:characterSpacingControl w:val="doNotCompress"/>
</w:settings>
"#
}

fn build_styles_xml() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults>
    <w:rPrDefault>
      <w:rPr>
        <w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Microsoft YaHei" w:cs="Calibri"/>
        <w:sz w:val="22"/>
        <w:szCs w:val="22"/>
        <w:color w:val="1E293B"/>
      </w:rPr>
    </w:rPrDefault>
    <w:pPrDefault>
      <w:pPr>
        <w:spacing w:after="100" w:line="276" w:lineRule="auto"/>
      </w:pPr>
    </w:pPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/>
    <w:qFormat/>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Title">
    <w:name w:val="Title"/>
    <w:basedOn w:val="Normal"/>
    <w:qFormat/>
    <w:pPr>
      <w:spacing w:before="0" w:after="200"/>
    </w:pPr>
    <w:rPr>
      <w:b/>
      <w:sz w:val="36"/>
      <w:szCs w:val="36"/>
      <w:color w:val="0F172A"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading1">
    <w:name w:val="heading 1"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:qFormat/>
    <w:pPr>
      <w:keepNext/>
      <w:keepLines/>
      <w:spacing w:before="280" w:after="120"/>
      <w:pBdr>
        <w:bottom w:val="single" w:sz="6" w:space="4" w:color="CBD5E1"/>
      </w:pBdr>
      <w:outlineLvl w:val="0"/>
    </w:pPr>
    <w:rPr>
      <w:b/>
      <w:bCs/>
      <w:sz w:val="32"/>
      <w:szCs w:val="32"/>
      <w:color w:val="0F172A"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading2">
    <w:name w:val="heading 2"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:qFormat/>
    <w:pPr>
      <w:keepNext/>
      <w:keepLines/>
      <w:spacing w:before="220" w:after="100"/>
      <w:outlineLvl w:val="1"/>
    </w:pPr>
    <w:rPr>
      <w:b/>
      <w:bCs/>
      <w:sz w:val="26"/>
      <w:szCs w:val="26"/>
      <w:color w:val="1E3A8A"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading3">
    <w:name w:val="heading 3"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:qFormat/>
    <w:pPr>
      <w:keepNext/>
      <w:keepLines/>
      <w:spacing w:before="160" w:after="80"/>
      <w:outlineLvl w:val="2"/>
    </w:pPr>
    <w:rPr>
      <w:b/>
      <w:bCs/>
      <w:sz w:val="24"/>
      <w:szCs w:val="24"/>
      <w:color w:val="334155"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="ListBullet">
    <w:name w:val="List Bullet"/>
    <w:basedOn w:val="Normal"/>
    <w:qFormat/>
    <w:pPr>
      <w:spacing w:before="40" w:after="60"/>
      <w:ind w:left="540" w:hanging="240"/>
    </w:pPr>
    <w:rPr>
      <w:sz w:val="22"/>
      <w:szCs w:val="22"/>
      <w:color w:val="1E293B"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="CommentText">
    <w:name w:val="annotation text"/>
    <w:basedOn w:val="Normal"/>
    <w:rPr>
      <w:sz w:val="20"/>
      <w:szCs w:val="20"/>
    </w:rPr>
  </w:style>
  <w:style w:type="character" w:styleId="CommentReference">
    <w:name w:val="annotation reference"/>
    <w:rPr>
      <w:sz w:val="16"/>
      <w:szCs w:val="16"/>
    </w:rPr>
  </w:style>
</w:styles>
"#
}

fn build_comments_xml(
    comments: &[DiffReviewComment],
    fallback_author: &str,
    fallback_timestamp: &str,
) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
"#,
    );
    for (idx, comment) in comments.iter().enumerate() {
        let cid = idx + 1;
        let effective_author = if comment.author.trim().is_empty() {
            fallback_author
        } else {
            comment.author.trim()
        };
        let esc_author = xml_escape(effective_author);
        let esc_initials = xml_escape(&author_initials(effective_author));
        let ts = normalize_iso_timestamp(&comment.created_at, fallback_timestamp);
        let esc_ts = xml_escape(&ts);

        xml.push_str(&format!(
            "  <w:comment w:id=\"{cid}\" w:author=\"{esc_author}\" w:date=\"{esc_ts}\" w:initials=\"{esc_initials}\">\n"
        ));

        let mut meta_parts: Vec<String> = Vec::new();
        if !comment.side.trim().is_empty() {
            meta_parts.push(comment.side.trim().to_string());
        }
        if comment.line_no > 0 {
            meta_parts.push(format!("L{}", comment.line_no));
        }
        if !comment.status.trim().is_empty() {
            meta_parts.push(comment.status.trim().to_string());
        }
        if !meta_parts.is_empty() {
            let meta_line = format!("[{}]", meta_parts.join(" · "));
            xml.push_str("    <w:p><w:pPr><w:pStyle w:val=\"CommentText\"/></w:pPr><w:r><w:rPr><w:b/><w:color w:val=\"475569\"/></w:rPr><w:t xml:space=\"preserve\">");
            xml.push_str(&xml_escape(&meta_line));
            xml.push_str("</w:t></w:r></w:p>\n");
        }

        let body_norm = comment.body.replace("\r\n", "\n").replace('\r', "\n");
        for line in body_norm.split('\n') {
            xml.push_str("    <w:p><w:pPr><w:pStyle w:val=\"CommentText\"/></w:pPr><w:r>");
            write_run_text_elements(&mut xml, line, false);
            xml.push_str("</w:r></w:p>\n");
        }

        xml.push_str("  </w:comment>\n");
    }
    xml.push_str("</w:comments>\n");
    xml
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunKind {
    Equal,
    Insert,
    Delete,
}

fn classify_run_kind(raw: &str) -> RunKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "insert" | "ins" | "add" | "added" => RunKind::Insert,
        "delete" | "del" | "remove" | "removed" => RunKind::Delete,
        _ => RunKind::Equal,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct RedlineSummaryCounts {
    inserted: usize,
    deleted: usize,
    modified: usize,
    comments: usize,
}

fn compute_redline_summary_counts(
    paragraphs: &[DocxRedlineParagraph],
    comments: &[DiffReviewComment],
) -> RedlineSummaryCounts {
    let mut inserted = 0usize;
    let mut deleted = 0usize;
    let mut modified = 0usize;

    for para in paragraphs {
        let mut has_ins = false;
        let mut has_del = false;
        let mut has_eq = false;
        for run in &para.runs {
            if run.text.is_empty() {
                continue;
            }
            match classify_run_kind(&run.kind) {
                RunKind::Insert => has_ins = true,
                RunKind::Delete => has_del = true,
                RunKind::Equal => has_eq = true,
            }
        }
        match (has_ins, has_del, has_eq) {
            (true, false, false) => inserted += 1,
            (false, true, false) => deleted += 1,
            (true, true, _) | (true, false, true) | (false, true, true) => modified += 1,
            (false, false, _) => {}
        }
    }

    RedlineSummaryCounts {
        inserted,
        deleted,
        modified,
        comments: comments.len(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetectedParagraphStyle {
    Normal,
    Heading1,
    Heading2,
    Heading3,
    ListBullet,
}

impl DetectedParagraphStyle {
    fn style_id(self) -> Option<&'static str> {
        match self {
            Self::Normal => None,
            Self::Heading1 => Some("Heading1"),
            Self::Heading2 => Some("Heading2"),
            Self::Heading3 => Some("Heading3"),
            Self::ListBullet => Some("ListBullet"),
        }
    }
}

fn is_page_or_slide_marker(line: &str) -> bool {
    let trimmed = line.trim();
    let Some(inner) = trimmed
        .strip_prefix("--- ")
        .and_then(|s| s.strip_suffix(" ---"))
    else {
        return false;
    };
    let lower = inner.trim().to_ascii_lowercase();
    (lower.starts_with("page ") && lower.len() > 5)
        || (lower.starts_with("slide ") && lower.len() > 6)
}

fn match_heading_or_bullet_prefix(sample: &str) -> (DetectedParagraphStyle, Option<&'static str>) {
    if is_page_or_slide_marker(sample) {
        return (DetectedParagraphStyle::Heading2, None);
    }
    let trimmed = sample.trim_start();
    if trimmed.starts_with("### ") {
        (DetectedParagraphStyle::Heading3, Some("### "))
    } else if trimmed.starts_with("## ") {
        (DetectedParagraphStyle::Heading2, Some("## "))
    } else if trimmed.starts_with("# ") {
        (DetectedParagraphStyle::Heading1, Some("# "))
    } else if trimmed.starts_with("[H3] ") {
        (DetectedParagraphStyle::Heading3, Some("[H3] "))
    } else if trimmed.starts_with("[H2] ") {
        (DetectedParagraphStyle::Heading2, Some("[H2] "))
    } else if trimmed.starts_with("[H1] ") {
        (DetectedParagraphStyle::Heading1, Some("[H1] "))
    } else if trimmed.starts_with("- ") {
        (DetectedParagraphStyle::ListBullet, Some("- "))
    } else if trimmed.starts_with("* ") {
        (DetectedParagraphStyle::ListBullet, Some("* "))
    } else if trimmed.starts_with("• ") {
        (DetectedParagraphStyle::ListBullet, Some("• "))
    } else {
        (DetectedParagraphStyle::Normal, None)
    }
}

fn rewrite_leading_prefix_in_text(
    text: &str,
    prefix: &str,
    replacement: &str,
) -> Option<String> {
    let trimmed = text.trim_start();
    let rest = trimmed.strip_prefix(prefix)?;
    Some(format!("{replacement}{rest}"))
}

fn detect_paragraph_style_and_prepare_runs(
    runs: &[DocxRedlineRun],
) -> (DetectedParagraphStyle, Vec<DocxRedlineRun>) {
    let mut accepted = String::new();
    let mut all_text = String::new();
    for run in runs {
        all_text.push_str(&run.text);
        if classify_run_kind(&run.kind) != RunKind::Delete {
            accepted.push_str(&run.text);
        }
    }
    let sample = if !accepted.trim().is_empty() {
        accepted.as_str()
    } else {
        all_text.as_str()
    };

    let (style, matched_prefix) = match_heading_or_bullet_prefix(sample);
    if style == DetectedParagraphStyle::Normal {
        return (style, runs.to_vec());
    }
    let Some(prefix) = matched_prefix else {
        return (style, runs.to_vec());
    };
    let replacement = if style == DetectedParagraphStyle::ListBullet {
        "• "
    } else {
        ""
    };
    if prefix == replacement {
        return (style, runs.to_vec());
    }

    let mut prepared = runs.to_vec();
    // Apply clean prefix normalization to the first non-empty run of each leading side
    // (preserving `<w:ins>` / `<w:del>` tracked changes without erasing prefix-only level edits).
    let mut stripped_equal_or_insert = false;
    let mut stripped_delete = false;
    for run in &mut prepared {
        if run.text.is_empty() {
            continue;
        }
        let kind = classify_run_kind(&run.kind);
        match kind {
            RunKind::Equal => {
                if !stripped_equal_or_insert {
                    if let Some(updated) =
                        rewrite_leading_prefix_in_text(&run.text, prefix, replacement)
                    {
                        run.text = updated;
                    }
                }
                break;
            }
            RunKind::Insert => {
                if !stripped_equal_or_insert {
                    if let Some(updated) =
                        rewrite_leading_prefix_in_text(&run.text, prefix, replacement)
                    {
                        if !updated.trim().is_empty() || runs.len() == 1 {
                            run.text = updated;
                        }
                    }
                    stripped_equal_or_insert = true;
                }
            }
            RunKind::Delete => {
                if !stripped_delete {
                    if let Some(updated) =
                        rewrite_leading_prefix_in_text(&run.text, prefix, replacement)
                    {
                        if !updated.trim().is_empty() || runs.len() == 1 {
                            run.text = updated;
                        }
                    }
                    stripped_delete = true;
                }
            }
        }
        if stripped_equal_or_insert && stripped_delete {
            break;
        }
    }

    // Never leave a paragraph with zero non-empty text if it originally had text.
    if prepared.iter().all(|r| r.text.is_empty()) && runs.iter().any(|r| !r.text.is_empty()) {
        return (style, runs.to_vec());
    }
    prepared.retain(|r| !r.text.is_empty());
    (style, prepared)
}

#[allow(clippy::too_many_arguments)]
fn append_summary_cell(
    xml: &mut String,
    width_dxa: u32,
    grid_span: Option<u32>,
    fill_hex: &str,
    text_color_hex: &str,
    bold: bool,
    size_half_pt: u32,
    align: Option<&str>,
    text: &str,
) {
    xml.push_str("<w:tc><w:tcPr>");
    xml.push_str(&format!("<w:tcW w:w=\"{width_dxa}\" w:type=\"dxa\"/>"));
    if let Some(span) = grid_span {
        if span > 1 {
            xml.push_str(&format!("<w:gridSpan w:val=\"{span}\"/>"));
        }
    }
    xml.push_str(&format!(
        "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{fill_hex}\"/>"
    ));
    xml.push_str("<w:vAlign w:val=\"center\"/></w:tcPr><w:p><w:pPr><w:spacing w:before=\"40\" w:after=\"40\"/>");
    if let Some(jc) = align {
        xml.push_str(&format!("<w:jc w:val=\"{jc}\"/>"));
    }
    xml.push_str("</w:pPr><w:r><w:rPr>");
    if bold {
        xml.push_str("<w:b/><w:bCs/>");
    }
    xml.push_str(&format!(
        "<w:color w:val=\"{text_color_hex}\"/><w:sz w:val=\"{size_half_pt}\"/><w:szCs w:val=\"{size_half_pt}\"/>"
    ));
    xml.push_str("</w:rPr>");
    write_run_text_elements(xml, text, false);
    xml.push_str("</w:r></w:p></w:tc>");
}

fn build_redline_summary_table_xml(
    title: &str,
    author: &str,
    timestamp: &str,
    counts: RedlineSummaryCounts,
) -> String {
    let mut xml = String::with_capacity(2048);
    xml.push_str("    <w:tbl>\n");
    xml.push_str(
        "      <w:tblPr>\n\
         \x20       <w:tblW w:w=\"9026\" w:type=\"dxa\"/>\n\
         \x20       <w:tblBorders>\n\
         \x20         <w:top w:val=\"single\" w:sz=\"6\" w:space=\"0\" w:color=\"CBD5E1\"/>\n\
         \x20         <w:left w:val=\"single\" w:sz=\"6\" w:space=\"0\" w:color=\"CBD5E1\"/>\n\
         \x20         <w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"0\" w:color=\"CBD5E1\"/>\n\
         \x20         <w:right w:val=\"single\" w:sz=\"6\" w:space=\"0\" w:color=\"CBD5E1\"/>\n\
         \x20         <w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"E2E8F0\"/>\n\
         \x20         <w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"E2E8F0\"/>\n\
         \x20       </w:tblBorders>\n\
         \x20       <w:tblCellMar>\n\
         \x20         <w:top w:w=\"80\" w:type=\"dxa\"/>\n\
         \x20         <w:left w:w=\"140\" w:type=\"dxa\"/>\n\
         \x20         <w:bottom w:w=\"80\" w:type=\"dxa\"/>\n\
         \x20         <w:right w:w=\"140\" w:type=\"dxa\"/>\n\
         \x20       </w:tblCellMar>\n\
         \x20     </w:tblPr>\n\
         \x20     <w:tblGrid>\n\
         \x20       <w:gridCol w:w=\"2256\"/>\n\
         \x20       <w:gridCol w:w=\"2257\"/>\n\
         \x20       <w:gridCol w:w=\"2256\"/>\n\
         \x20       <w:gridCol w:w=\"2257\"/>\n\
         \x20     </w:tblGrid>\n",
    );

    // Row 1: Shaded banner header
    xml.push_str("      <w:tr><w:trPr><w:tblHeader/></w:trPr>");
    append_summary_cell(
        &mut xml,
        9026,
        Some(4),
        "1E293B",
        "FFFFFF",
        true,
        24,
        None,
        "Redline Summary",
    );
    xml.push_str("</w:tr>\n");

    // Row 2: Document Title
    xml.push_str("      <w:tr>");
    append_summary_cell(
        &mut xml,
        2256,
        None,
        "F1F5F9",
        "334155",
        true,
        20,
        None,
        "Document Title",
    );
    append_summary_cell(
        &mut xml,
        6770,
        Some(3),
        "FFFFFF",
        "0F172A",
        true,
        20,
        None,
        title,
    );
    xml.push_str("</w:tr>\n");

    // Row 3: Author & Timestamp
    xml.push_str("      <w:tr>");
    append_summary_cell(
        &mut xml,
        2256,
        None,
        "F1F5F9",
        "334155",
        true,
        20,
        None,
        "Author",
    );
    append_summary_cell(
        &mut xml,
        2257,
        None,
        "FFFFFF",
        "1E293B",
        false,
        20,
        None,
        author,
    );
    append_summary_cell(
        &mut xml,
        2256,
        None,
        "F1F5F9",
        "334155",
        true,
        20,
        None,
        "Generated",
    );
    append_summary_cell(
        &mut xml,
        2257,
        None,
        "FFFFFF",
        "475569",
        false,
        18,
        None,
        timestamp,
    );
    xml.push_str("</w:tr>\n");

    // Row 4: Change metric labels
    xml.push_str("      <w:tr>");
    append_summary_cell(
        &mut xml,
        2256,
        None,
        "F8FAFC",
        "475569",
        true,
        18,
        Some("center"),
        "Inserted",
    );
    append_summary_cell(
        &mut xml,
        2257,
        None,
        "F8FAFC",
        "475569",
        true,
        18,
        Some("center"),
        "Deleted",
    );
    append_summary_cell(
        &mut xml,
        2256,
        None,
        "F8FAFC",
        "475569",
        true,
        18,
        Some("center"),
        "Modified",
    );
    append_summary_cell(
        &mut xml,
        2257,
        None,
        "F8FAFC",
        "475569",
        true,
        18,
        Some("center"),
        "Comments",
    );
    xml.push_str("</w:tr>\n");

    // Row 5: Color-coded metric counts
    let ins_str = counts.inserted.to_string();
    let del_str = counts.deleted.to_string();
    let mod_str = counts.modified.to_string();
    let cmt_str = counts.comments.to_string();
    xml.push_str("      <w:tr>");
    append_summary_cell(
        &mut xml,
        2256,
        None,
        "ECFDF5",
        "047857",
        true,
        24,
        Some("center"),
        &ins_str,
    );
    append_summary_cell(
        &mut xml,
        2257,
        None,
        "FEF2F2",
        "B91C1C",
        true,
        24,
        Some("center"),
        &del_str,
    );
    append_summary_cell(
        &mut xml,
        2256,
        None,
        "FFFBEB",
        "B45309",
        true,
        24,
        Some("center"),
        &mod_str,
    );
    append_summary_cell(
        &mut xml,
        2257,
        None,
        "EFF6FF",
        "1D4ED8",
        true,
        24,
        Some("center"),
        &cmt_str,
    );
    xml.push_str("</w:tr>\n");

    xml.push_str("    </w:tbl>\n");
    xml
}

fn build_document_xml(
    title: &str,
    effective_title: &str,
    author: &str,
    timestamp: &str,
    paragraphs: &[DocxRedlineParagraph],
    comments: &[DiffReviewComment],
) -> String {
    let esc_author = xml_escape(author);
    let esc_ts = xml_escape(timestamp);
    let summary_counts = compute_redline_summary_counts(paragraphs, comments);

    // Map each comment (numeric id = idx + 1) to a paragraph index, anchoring unmatched comments
    // on the final paragraph (or title/fallback paragraph) so no comment ID is ever orphaned.
    let mut line_to_para: BTreeMap<usize, usize> = BTreeMap::new();
    for (p_idx, p) in paragraphs.iter().enumerate() {
        if let Some(ln) = p.line_no {
            line_to_para.entry(ln).or_insert(p_idx);
        }
    }

    let mut para_comments: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut trailing_comments: Vec<usize> = Vec::new();
    for (idx, comment) in comments.iter().enumerate() {
        let cid = idx + 1;
        if let Some(&p_idx) = line_to_para.get(&comment.line_no) {
            para_comments.entry(p_idx).or_default().push(cid);
        } else if !paragraphs.is_empty() {
            para_comments
                .entry(paragraphs.len() - 1)
                .or_default()
                .push(cid);
        } else {
            trailing_comments.push(cid);
        }
    }

    // Revision w:id starts strictly after comment IDs to guarantee global uniqueness per ECMA-376.
    let mut next_rev_id: u64 = (comments.len() as u64).saturating_add(1);

    let mut xml = String::with_capacity(4096 + paragraphs.len() * 144);
    xml.push_str(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <w:body>
"#,
    );

    // Prepend shaded executive Redline Summary Table right at the top of the deliverable.
    xml.push_str(&build_redline_summary_table_xml(
        effective_title,
        author,
        timestamp,
        summary_counts,
    ));

    if !title.trim().is_empty() {
        xml.push_str("    <w:p><w:pPr><w:pStyle w:val=\"Title\"/></w:pPr>");
        if paragraphs.is_empty() {
            for &cid in &trailing_comments {
                xml.push_str(&format!("<w:commentRangeStart w:id=\"{cid}\"/>"));
            }
        }
        xml.push_str("<w:r>");
        write_run_text_elements(&mut xml, title.trim(), false);
        xml.push_str("</w:r>");
        if paragraphs.is_empty() {
            for &cid in &trailing_comments {
                xml.push_str(&format!(
                    "<w:commentRangeEnd w:id=\"{cid}\"/><w:r><w:rPr><w:rStyle w:val=\"CommentReference\"/></w:rPr><w:commentReference w:id=\"{cid}\"/></w:r>"
                ));
            }
        }
        xml.push_str("</w:p>\n");
    } else if paragraphs.is_empty() {
        xml.push_str("    <w:p>");
        for &cid in &trailing_comments {
            xml.push_str(&format!("<w:commentRangeStart w:id=\"{cid}\"/>"));
        }
        xml.push_str("<w:r><w:t xml:space=\"preserve\"></w:t></w:r>");
        for &cid in &trailing_comments {
            xml.push_str(&format!(
                "<w:commentRangeEnd w:id=\"{cid}\"/><w:r><w:rPr><w:rStyle w:val=\"CommentReference\"/></w:rPr><w:commentReference w:id=\"{cid}\"/></w:r>"
            ));
        }
        xml.push_str("</w:p>\n");
    } else {
        // Subtle spacing paragraph between the summary table and the first body paragraph.
        xml.push_str("    <w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"100\"/></w:pPr></w:p>\n");
    }

    for (p_idx, para) in paragraphs.iter().enumerate() {
        let attached = para_comments.get(&p_idx).map(Vec::as_slice).unwrap_or(&[]);
        let (detected_style, prepared_runs) = detect_paragraph_style_and_prepare_runs(&para.runs);

        xml.push_str("    <w:p>");
        if let Some(style_id) = detected_style.style_id() {
            xml.push_str(&format!("<w:pPr><w:pStyle w:val=\"{style_id}\"/></w:pPr>"));
        }
        for &cid in attached {
            xml.push_str(&format!("<w:commentRangeStart w:id=\"{cid}\"/>"));
        }

        for run in &prepared_runs {
            match classify_run_kind(&run.kind) {
                RunKind::Insert => {
                    let rid = next_rev_id;
                    next_rev_id = next_rev_id.saturating_add(1);
                    xml.push_str(&format!(
                        "<w:ins w:id=\"{rid}\" w:author=\"{esc_author}\" w:date=\"{esc_ts}\"><w:r>"
                    ));
                    write_run_text_elements(&mut xml, &run.text, false);
                    xml.push_str("</w:r></w:ins>");
                }
                RunKind::Delete => {
                    let rid = next_rev_id;
                    next_rev_id = next_rev_id.saturating_add(1);
                    xml.push_str(&format!(
                        "<w:del w:id=\"{rid}\" w:author=\"{esc_author}\" w:date=\"{esc_ts}\"><w:r>"
                    ));
                    write_run_text_elements(&mut xml, &run.text, true);
                    xml.push_str("</w:r></w:del>");
                }
                RunKind::Equal => {
                    xml.push_str("<w:r>");
                    write_run_text_elements(&mut xml, &run.text, false);
                    xml.push_str("</w:r>");
                }
            }
        }

        for &cid in attached {
            xml.push_str(&format!(
                "<w:commentRangeEnd w:id=\"{cid}\"/><w:r><w:rPr><w:rStyle w:val=\"CommentReference\"/></w:rPr><w:commentReference w:id=\"{cid}\"/></w:r>"
            ));
        }
        xml.push_str("</w:p>\n");
    }

    xml.push_str(
        r#"    <w:sectPr>
      <w:pgSz w:w="11906" w:h="16838"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
    </w:sectPr>
  </w:body>
</w:document>
"#,
    );
    xml
}

/// Builds a standards-compliant `.docx` ZIP package with native Tracked Changes (`<w:ins>` /
/// `<w:del>`, `<w:trackRevisions/>`) and optional anchored review comments (`word/comments.xml`).
pub fn export_docx_redline_bytes(
    title: &str,
    author: &str,
    paragraphs: &[DocxRedlineParagraph],
    comments: &[DiffReviewComment],
) -> CoreResult<Vec<u8>> {
    let effective_author = if author.trim().is_empty() {
        "ClearDiff"
    } else {
        author.trim()
    };
    let effective_title = if title.trim().is_empty() {
        "ClearDiff Redline"
    } else {
        title.trim()
    };
    let timestamp = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let has_comments = !comments.is_empty();

    let content_types = build_content_types_xml(has_comments);
    let root_rels = build_root_rels_xml();
    let doc_rels = build_document_rels_xml(has_comments);
    let core_props = build_core_props_xml(effective_title, effective_author, &timestamp);
    let styles = build_styles_xml();
    let settings = build_settings_xml();
    let document_xml = build_document_xml(
        title,
        effective_title,
        effective_author,
        &timestamp,
        paragraphs,
        comments,
    );
    let comments_xml = has_comments.then(|| {
        build_comments_xml(comments, effective_author, &timestamp)
    });

    let mut cursor = Cursor::new(Vec::with_capacity(8192));
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        let write_entry =
            |w: &mut ZipWriter<&mut Cursor<Vec<u8>>>, name: &str, body: &str| -> CoreResult<()> {
                w.start_file(name, opts).map_err(|e| {
                    CoreError::Internal(format!("写入 DOCX 条目 {name} 失败 / Failed writing DOCX entry {name}: {e}"))
                })?;
                w.write_all(body.as_bytes())?;
                Ok(())
            };

        write_entry(&mut writer, "[Content_Types].xml", &content_types)?;
        write_entry(&mut writer, "_rels/.rels", root_rels)?;
        write_entry(&mut writer, "word/_rels/document.xml.rels", &doc_rels)?;
        write_entry(&mut writer, "word/document.xml", &document_xml)?;
        write_entry(&mut writer, "word/styles.xml", styles)?;
        write_entry(&mut writer, "word/settings.xml", settings)?;
        write_entry(&mut writer, "docProps/core.xml", &core_props)?;
        if let Some(ref cxml) = comments_xml {
            write_entry(&mut writer, "word/comments.xml", cxml)?;
        }

        writer.finish().map_err(|e| {
            CoreError::Internal(format!("封装 DOCX 压缩包失败 / Failed finalizing DOCX package: {e}"))
        })?;
    }

    Ok(cursor.into_inner())
}

/// Atomically writes a native Tracked-Changes `.docx` redline package to `output_path` and returns
/// the number of bytes written.
pub fn export_docx_redline_file(
    output_path: &str,
    title: &str,
    author: &str,
    paragraphs: &[DocxRedlineParagraph],
    comments: &[DiffReviewComment],
) -> CoreResult<usize> {
    let target = resolve_user_path(output_path)?;
    let bytes = export_docx_redline_bytes(title, author, paragraphs, comments)?;
    let len = bytes.len();
    atomic_write_bytes(&target, &bytes)?;
    Ok(len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use zip::ZipArchive;

    use crate::document::extract_document_bytes;

    fn read_zip_entry(bytes: &[u8], name: &str) -> Option<String> {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut file = archive.by_name(name).ok()?;
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        Some(text)
    }

    #[test]
    fn exports_valid_docx_redline_package_with_track_revisions_comments_and_roundtrip() {
        let paragraphs = vec![
            DocxRedlineParagraph {
                line_no: Some(1),
                runs: vec![
                    DocxRedlineRun {
                        kind: "equal".into(),
                        text: "甲方 & 乙方同意付款期限为 ".into(),
                    },
                    DocxRedlineRun {
                        kind: "delete".into(),
                        text: "30 <工作日>".into(),
                    },
                    DocxRedlineRun {
                        kind: "insert".into(),
                        text: "15 \"自然日\"".into(),
                    },
                    DocxRedlineRun {
                        kind: "equal".into(),
                        text: "。".into(),
                    },
                ],
            },
            DocxRedlineParagraph {
                line_no: Some(2),
                runs: vec![DocxRedlineRun {
                    kind: "equal".into(),
                    text: "包含控制字符\u{0000}\u{000B}和\t制表符\n换行".into(),
                }],
            },
        ];
        let comments = vec![DiffReviewComment {
            id: "c-1".into(),
            side: "right".into(),
            line_no: 1,
            author: "法务审核 <Legal>".into(),
            body: "请确认缩短至 15 自然日是否已获财务批准 & 盖章。".into(),
            status: "open".into(),
            created_at: "2027-01-02T07:00:00Z".into(),
        }];

        let bytes = export_docx_redline_bytes(
            "服务协议修订稿 <v2>",
            "张审核 & 李法务",
            &paragraphs,
            &comments,
        )
        .unwrap();

        // Verify all required OOXML parts exist.
        let ct = read_zip_entry(&bytes, "[Content_Types].xml").unwrap();
        let root_rels = read_zip_entry(&bytes, "_rels/.rels").unwrap();
        let doc_rels = read_zip_entry(&bytes, "word/_rels/document.xml.rels").unwrap();
        let doc_xml = read_zip_entry(&bytes, "word/document.xml").unwrap();
        let styles_xml = read_zip_entry(&bytes, "word/styles.xml").unwrap();
        let settings_xml = read_zip_entry(&bytes, "word/settings.xml").unwrap();
        let comments_xml = read_zip_entry(&bytes, "word/comments.xml").unwrap();
        let core_xml = read_zip_entry(&bytes, "docProps/core.xml").unwrap();

        assert!(ct.contains("/word/document.xml"));
        assert!(ct.contains("/word/comments.xml"));
        assert!(root_rels.contains("word/document.xml"));
        assert!(doc_rels.contains("comments.xml"));
        assert!(styles_xml.contains("w:styleId=\"Title\""));
        assert!(settings_xml.contains("<w:trackRevisions/>"));
        assert!(core_xml.contains("服务协议修订稿 &lt;v2&gt;"));
        assert!(core_xml.contains("张审核 &amp; 李法务"));

        // Verify strict XML escaping, control-char removal, and native Track Changes markup.
        assert!(!doc_xml.contains('\u{0000}'));
        assert!(!doc_xml.contains('\u{000B}'));
        assert!(doc_xml.contains("<w:del w:id=\"2\""));
        assert!(doc_xml.contains("<w:delText xml:space=\"preserve\">30 &lt;工作日&gt;</w:delText>"));
        assert!(doc_xml.contains("<w:ins w:id=\"3\""));
        assert!(doc_xml.contains("15 &quot;自然日&quot;"));
        assert!(doc_xml.contains("<w:commentRangeStart w:id=\"1\"/>"));
        assert!(doc_xml.contains("<w:commentRangeEnd w:id=\"1\"/>"));
        assert!(doc_xml.contains("<w:commentReference w:id=\"1\"/>"));
        assert!(doc_xml.contains("<w:tab/>"));
        assert!(doc_xml.contains("<w:br/>"));
        assert!(comments_xml.contains("w:id=\"1\""));
        assert!(comments_xml.contains("法务审核 &lt;Legal&gt;"));
        assert!(comments_xml.contains("&amp; 盖章"));

        // Round-trip re-extraction via ClearDiff's own DOCX extractor:
        // accepted state keeps equal + inserted runs, drops deleted runs, and extracts comments!
        let extracted = extract_document_bytes("redline.docx", &bytes)
            .unwrap()
            .unwrap();
        assert_eq!(extracted.format_id, "docx");
        assert!(extracted.text.contains("服务协议修订稿 <v2>"));
        assert!(extracted.text.contains("甲方 & 乙方同意付款期限为 15 \"自然日\"。"));
        assert!(
            !extracted.text.contains("30 <工作日>"),
            "deleted redline run must be dropped in accepted-revision extraction: {}",
            extracted.text
        );
        assert!(extracted.text.contains("--- Comments ---"));
        assert!(extracted
            .text
            .contains("请确认缩短至 15 自然日是否已获财务批准 & 盖章。"));
    }

    #[test]
    fn omits_comments_part_when_empty_and_writes_file_atomically() {
        let paragraphs = vec![DocxRedlineParagraph {
            line_no: None,
            runs: vec![
                DocxRedlineRun {
                    kind: "equal".into(),
                    text: "Clean text".into(),
                },
                DocxRedlineRun {
                    kind: "insert".into(),
                    text: " + addition".into(),
                },
            ],
        }];

        let tmp = std::env::temp_dir().join(format!("cleardiff_redline_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let out_file = tmp.join("contract-redline.docx");
        let written = export_docx_redline_file(
            out_file.to_str().unwrap(),
            "",
            "",
            &paragraphs,
            &[],
        )
        .unwrap();
        assert!(written > 400);

        let disk_bytes = std::fs::read(&out_file).unwrap();
        assert_eq!(disk_bytes.len(), written);
        assert!(read_zip_entry(&disk_bytes, "word/comments.xml").is_none());
        let ct = read_zip_entry(&disk_bytes, "[Content_Types].xml").unwrap();
        assert!(!ct.contains("/word/comments.xml"));

        let extracted = extract_document_bytes("contract-redline.docx", &disk_bytes)
            .unwrap()
            .unwrap();
        assert!(extracted.text.contains("Redline Summary"));
        assert!(extracted.text.contains("Clean text + addition"));

        // Rejects path traversal.
        assert!(export_docx_redline_file("../escape.docx", "t", "a", &paragraphs, &[]).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn generates_rich_heading_bullet_styles_and_shaded_redline_summary_table() {
        let paragraphs = vec![
            DocxRedlineParagraph {
                line_no: Some(1),
                runs: vec![
                    DocxRedlineRun {
                        kind: "equal".into(),
                        text: "# Master Services ".into(),
                    },
                    DocxRedlineRun {
                        kind: "delete".into(),
                        text: "Draft".into(),
                    },
                    DocxRedlineRun {
                        kind: "insert".into(),
                        text: "Agreement".into(),
                    },
                ],
            },
            DocxRedlineParagraph {
                line_no: Some(2),
                runs: vec![DocxRedlineRun {
                    kind: "equal".into(),
                    text: "## Scope of Deliverables".into(),
                }],
            },
            DocxRedlineParagraph {
                line_no: Some(3),
                runs: vec![DocxRedlineRun {
                    kind: "insert".into(),
                    text: "### Milestone Acceptance".into(),
                }],
            },
            DocxRedlineParagraph {
                line_no: Some(4),
                runs: vec![DocxRedlineRun {
                    kind: "equal".into(),
                    text: "--- Page 2 ---".into(),
                }],
            },
            DocxRedlineParagraph {
                line_no: Some(5),
                runs: vec![DocxRedlineRun {
                    kind: "equal".into(),
                    text: "--- Slide 3 ---".into(),
                }],
            },
            DocxRedlineParagraph {
                line_no: Some(6),
                runs: vec![
                    DocxRedlineRun {
                        kind: "equal".into(),
                        text: "- Deliver monthly ".into(),
                    },
                    DocxRedlineRun {
                        kind: "delete".into(),
                        text: "CSV".into(),
                    },
                    DocxRedlineRun {
                        kind: "insert".into(),
                        text: "audit".into(),
                    },
                    DocxRedlineRun {
                        kind: "equal".into(),
                        text: " reports".into(),
                    },
                ],
            },
            DocxRedlineParagraph {
                line_no: Some(7),
                runs: vec![DocxRedlineRun {
                    kind: "insert".into(),
                    text: "* 99.95% uptime SLA".into(),
                }],
            },
            DocxRedlineParagraph {
                line_no: Some(8),
                runs: vec![DocxRedlineRun {
                    kind: "delete".into(),
                    text: "• Legacy waiver clause".into(),
                }],
            },
        ];
        let comments = vec![
            DiffReviewComment {
                id: "r1".into(),
                side: "right".into(),
                line_no: 1,
                author: "General Counsel".into(),
                body: "Approved updated title.".into(),
                status: "resolved".into(),
                created_at: "2027-01-02T09:00:00Z".into(),
            },
            DiffReviewComment {
                id: "r2".into(),
                side: "right".into(),
                line_no: 6,
                author: "Security".into(),
                body: "Audit report format confirmed.".into(),
                status: "open".into(),
                created_at: "2027-01-02T09:15:00Z".into(),
            },
        ];

        let bytes = export_docx_redline_bytes(
            "Enterprise MSA Redline",
            "Legal Review Team",
            &paragraphs,
            &comments,
        )
        .unwrap();

        let styles_xml = read_zip_entry(&bytes, "word/styles.xml").unwrap();
        let doc_xml = read_zip_entry(&bytes, "word/document.xml").unwrap();

        // 1. Native OOXML styles defined in word/styles.xml
        assert!(styles_xml.contains("w:styleId=\"Heading1\""));
        assert!(styles_xml.contains("w:styleId=\"Heading2\""));
        assert!(styles_xml.contains("w:styleId=\"Heading3\""));
        assert!(styles_xml.contains("w:styleId=\"ListBullet\""));

        // 2. Shaded executive Redline Summary Table prepended at top of <w:body>
        let tbl_pos = doc_xml.find("<w:tbl>").expect("summary table missing");
        let title_pos = doc_xml
            .find("<w:pStyle w:val=\"Title\"/>")
            .expect("title paragraph missing");
        assert!(
            tbl_pos < title_pos,
            "summary table must be prepended at top of document body"
        );
        assert!(doc_xml.contains("Redline Summary"));
        assert!(doc_xml.contains("Document Title"));
        assert!(doc_xml.contains("Enterprise MSA Redline"));
        assert!(doc_xml.contains("Author"));
        assert!(doc_xml.contains("Legal Review Team"));
        assert!(doc_xml.contains("w:fill=\"1E293B\""));
        assert!(doc_xml.contains("w:fill=\"ECFDF5\""));
        assert!(doc_xml.contains("w:fill=\"FEF2F2\""));
        assert!(doc_xml.contains("w:fill=\"FFFBEB\""));
        assert!(doc_xml.contains("w:fill=\"EFF6FF\""));

        // Verify exact counts: 2 pure inserts (lines 3 & 7), 1 pure delete (line 8),
        // 2 modified (lines 1 & 6), 2 comments!
        let counts = compute_redline_summary_counts(&paragraphs, &comments);
        assert_eq!(counts.inserted, 2);
        assert_eq!(counts.deleted, 1);
        assert_eq!(counts.modified, 2);
        assert_eq!(counts.comments, 2);

        // 3. Auto-detected Heading1/Heading2/Heading3/ListBullet with preserved <w:ins>/<w:del>
        assert!(doc_xml.contains("<w:pStyle w:val=\"Heading1\"/>"));
        assert!(doc_xml.contains("<w:pStyle w:val=\"Heading2\"/>"));
        assert!(doc_xml.contains("<w:pStyle w:val=\"Heading3\"/>"));
        assert!(doc_xml.contains("<w:pStyle w:val=\"ListBullet\"/>"));
        assert!(doc_xml.contains("<w:delText xml:space=\"preserve\">Draft</w:delText>"));
        assert!(doc_xml.contains(">Agreement</w:t></w:r></w:ins>"));
        assert!(doc_xml.contains(">Milestone Acceptance</w:t></w:r></w:ins>"));
        assert!(doc_xml.contains("--- Page 2 ---"));
        assert!(doc_xml.contains("--- Slide 3 ---"));
        assert!(doc_xml.contains("• Deliver monthly "));
        assert!(doc_xml.contains("• 99.95% uptime SLA"));
        assert!(doc_xml.contains("• Legacy waiver clause"));

        // 4. Round-trip inspection via Document Structural Metadata Diff Engine!
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_redline_struct_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let out_docx = tmp.join("styled-redline.docx");
        std::fs::write(&out_docx, &bytes).unwrap();
        let info = crate::document_struct::inspect_document_structure(out_docx.to_str().unwrap())
            .unwrap();
        assert_eq!(info.format, "docx");
        assert_eq!(info.title.as_deref(), Some("Enterprise MSA Redline"));
        assert_eq!(info.author.as_deref(), Some("Legal Review Team"));
        assert_eq!(info.table_count, 1);
        assert_eq!(info.comment_count, 2);
        assert!(info
            .headings
            .iter()
            .any(|h| h.level == 1 && h.text.contains("Master Services Agreement")));
        assert!(info
            .headings
            .iter()
            .any(|h| h.level == 2 && h.text == "Scope of Deliverables"));
        assert!(info
            .headings
            .iter()
            .any(|h| h.level == 3 && h.text == "Milestone Acceptance"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
