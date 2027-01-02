//! Document structural metadata inspection and structural diff engine.
//!
//! Extracts rich structural metadata (word/character/line/paragraph/page/table/image/comment
//! counts, author/title properties, heading outline trees, hyperlinks, and embedded media SHA-256
//! digests) across `.docx`, `.pptx`, `.ofd`, `.epub`, `.pdf`, `.odt`, `.odp`, `.rtf`, and `.md`,
//! and computes deterministic side-by-side structural diffs for document review workflows.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use encoding_rs::GB18030;
use lopdf::{Dictionary, Document as PdfDocument, Object, ObjectId};
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use crate::document::{
    document_format_of_path, extract_document_bytes_with_options, DocumentExtractOptions,
};
use crate::encoding::decode_bytes;
use crate::{clean_display_path, resolve_user_path, sha256_hex, CoreError, CoreResult};

const MAX_STRUCT_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 20_000;
const MAX_XML_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_TOTAL_XML_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOTAL_MEDIA_BYTES: u64 = 64 * 1024 * 1024;
const MAX_HEADINGS: usize = 5_000;
const MAX_HYPERLINKS: usize = 5_000;
const MAX_MEDIA_HASHES: usize = 4_000;
const LINES_PER_ESTIMATED_PAGE: usize = 45;

/// A single structural heading entry discovered in a document.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentHeading {
    pub level: u8,
    pub text: String,
}

/// Complete structural metadata snapshot of a single document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentStructureInfo {
    pub path: String,
    pub format: String,
    pub word_count: usize,
    pub char_count: usize,
    pub line_count: usize,
    pub paragraph_count: usize,
    pub page_count: usize,
    pub table_count: usize,
    pub image_count: usize,
    pub comment_count: usize,
    pub author: Option<String>,
    pub title: Option<String>,
    pub headings: Vec<DocumentHeading>,
    pub hyperlinks: Vec<String>,
    pub image_hashes: Vec<String>,
}

/// Side-by-side comparison of a single structural metric or metadata property.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentMetricDiff {
    pub key: String,
    pub left_value: String,
    pub right_value: String,
    pub changed: bool,
}

/// Full structural metadata comparison between two documents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentStructureCompare {
    pub left: DocumentStructureInfo,
    pub right: DocumentStructureInfo,
    pub metrics: Vec<DocumentMetricDiff>,
    pub added_headings: Vec<DocumentHeading>,
    pub removed_headings: Vec<DocumentHeading>,
    pub added_links: Vec<String>,
    pub removed_links: Vec<String>,
    pub added_images: Vec<String>,
    pub removed_images: Vec<String>,
}

fn read_file_bounded(path: &Path) -> CoreResult<Vec<u8>> {
    if !path.is_file() {
        return Err(CoreError::NotFound(format!(
            "文档文件不存在 / Document file not found: {}",
            clean_display_path(path)
        )));
    }
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_STRUCT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "文档超过 64MB 结构解析上限 / Document exceeds 64MB structural inspection limit".into(),
        ));
    }
    let file = File::open(path)?;
    let mut raw = Vec::with_capacity((meta.len() as usize).min(4 * 1024 * 1024));
    file.take(MAX_STRUCT_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_STRUCT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "文档超过 64MB 结构解析上限 / Document exceeds 64MB structural inspection limit".into(),
        ));
    }
    Ok(raw)
}

fn detect_structure_format(path: &Path) -> CoreResult<&'static str> {
    if let Some(fmt) = document_format_of_path(path) {
        return Ok(fmt);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "md" | "markdown" | "mdx" => Ok("md"),
        "txt" | "text" | "rst" | "adoc" => Ok("txt"),
        _ => Err(CoreError::Unsupported(format!(
            "不支持该文件格式的结构解析 / Unsupported format for structural inspection: {}",
            clean_display_path(path)
        ))),
    }
}

fn is_cjk_word_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
            | 0x20000..=0x2FA1F
    )
}

/// Counts words across both Latin/numeric scripts and CJK ideographs.
fn count_words_cjk_aware(text: &str) -> usize {
    let mut words = 0usize;
    let mut in_token = false;
    for ch in text.chars() {
        if is_cjk_word_char(ch) {
            if in_token {
                words += 1;
                in_token = false;
            }
            words += 1;
        } else if ch.is_alphanumeric() || (in_token && matches!(ch, '\'' | '-' | '_')) {
            in_token = true;
        } else if in_token {
            words += 1;
            in_token = false;
        }
    }
    if in_token {
        words += 1;
    }
    words
}

fn compute_basic_text_metrics(text: &str) -> (usize, usize, usize, usize) {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let word_count = count_words_cjk_aware(&normalized);
    let char_count = normalized.chars().count();
    let line_count = if normalized.is_empty() {
        0
    } else {
        normalized.lines().count()
    };
    let mut paragraph_count = 0usize;
    let mut in_para = false;
    for line in normalized.lines() {
        if line.trim().is_empty() {
            in_para = false;
        } else if !in_para {
            paragraph_count += 1;
            in_para = true;
        }
    }
    (word_count, char_count, line_count, paragraph_count)
}

fn estimate_pages_from_lines(line_count: usize) -> usize {
    if line_count == 0 {
        0
    } else {
        line_count.div_ceil(LINES_PER_ESTIMATED_PAGE).max(1)
    }
}

fn push_unique_link(links: &mut Vec<String>, seen: &mut HashSet<String>, raw: &str) {
    if links.len() >= MAX_HYPERLINKS {
        return;
    }
    let cleaned = raw
        .trim()
        .trim_matches(['<', '>', '"', '\''])
        .trim_end_matches(['.', ',', ';', ')', ']', '}']);
    if cleaned.is_empty() || cleaned == "#" {
        return;
    }
    if seen.insert(cleaned.to_string()) {
        links.push(cleaned.to_string());
    }
}

fn collect_plain_urls(text: &str, links: &mut Vec<String>, seen: &mut HashSet<String>) {
    for prefix in ["https://", "http://", "mailto:"] {
        let mut cursor = text;
        while let Some(pos) = cursor.find(prefix) {
            let tail = &cursor[pos..];
            let end = tail
                .find(|c: char| {
                    c.is_whitespace()
                        || matches!(c, '<' | '>' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}')
                })
                .unwrap_or(tail.len());
            let candidate = &tail[..end];
            if candidate.len() > prefix.len() {
                push_unique_link(links, seen, candidate);
            }
            let advance = end.max(prefix.len());
            cursor = &tail[advance..];
        }
    }
}

fn push_heading(headings: &mut Vec<DocumentHeading>, level: u8, raw: &str) {
    if headings.len() >= MAX_HEADINGS {
        return;
    }
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return;
    }
    headings.push(DocumentHeading {
        level: level.clamp(1, 6),
        text,
    });
}

fn normalize_opt_string(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

// ---------- Bounded XML / ZIP helpers ----------

fn open_zip_bounded(raw: &[u8]) -> CoreResult<ZipArchive<Cursor<&[u8]>>> {
    let archive = ZipArchive::new(Cursor::new(raw)).map_err(|e| {
        CoreError::ParseError(format!(
            "无法打开文档压缩包 / Failed to open document archive: {e}"
        ))
    })?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(CoreError::InvalidInput(format!(
            "文档压缩包条目数超过安全上限 {MAX_ZIP_ENTRIES} / Archive entry count exceeds safety limit"
        )));
    }
    Ok(archive)
}

fn read_zip_named_bounded(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    want: &str,
    total_xml_bytes: &mut u64,
) -> CoreResult<Option<Vec<u8>>> {
    let mut matched_idx = None;
    for i in 0..archive.len() {
        if let Some(name) = archive.name_for_index(i) {
            if name.replace('\\', "/").eq_ignore_ascii_case(want) {
                matched_idx = Some(i);
                break;
            }
        }
    }
    let Some(idx) = matched_idx else {
        return Ok(None);
    };
    let remaining = MAX_TOTAL_XML_BYTES.saturating_sub(*total_xml_bytes);
    let cap = MAX_XML_ENTRY_BYTES.min(remaining);
    let mut file = archive.by_index(idx).map_err(|e| {
        CoreError::ParseError(format!("无法读取文档条目 {want}: {e}"))
    })?;
    let mut buf = Vec::new();
    file.by_ref()
        .take(cap.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > cap {
        return Err(CoreError::FileTooLarge(format!(
            "文档内部 XML 超过安全上限: {want} / Internal XML entry exceeds size limit: {want}"
        )));
    }
    *total_xml_bytes = total_xml_bytes.saturating_add(buf.len() as u64);
    Ok(Some(buf))
}

fn decode_xml_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]).to_ascii_lowercase();
    if head.contains("gbk") || head.contains("gb2312") || head.contains("gb18030") {
        return GB18030.decode(bytes).0.into_owned();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn xml_unescape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let win = &rest.as_bytes()[..rest.len().min(16)];
        let Some(end) = win.iter().position(|&b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let decoded = if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(dec) = ent.strip_prefix('#') {
            dec.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => None,
            }
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = &rest[end + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

struct XmlTag<'a> {
    raw: &'a str,
    local: &'a str,
    closing: bool,
    self_closing: bool,
}

fn split_xml_tag(rest: &str) -> Option<(&str, &str)> {
    let bytes = rest.as_bytes();
    if !bytes.starts_with(b"<") {
        return None;
    }
    let mut quote = 0u8;
    let mut i = 1usize;
    while i < bytes.len() {
        let c = bytes[i];
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
        } else if c == b'"' || c == b'\'' {
            quote = c;
        } else if c == b'>' {
            return Some((&rest[1..i], &rest[i + 1..]));
        }
        i += 1;
    }
    None
}

fn xml_local_name(tag_body: &str) -> &str {
    let name = tag_body.split_whitespace().next().unwrap_or(tag_body);
    let name = name.trim_start_matches('/').trim_end_matches('/');
    name.rsplit(':').next().unwrap_or(name)
}

fn parse_xml_tag(raw: &str) -> XmlTag<'_> {
    let trimmed = raw.trim();
    XmlTag {
        raw,
        local: xml_local_name(trimmed),
        closing: trimmed.starts_with('/'),
        self_closing: trimmed.ends_with('/'),
    }
}

fn find_attr_ci(tag_raw: &str, local_key: &str) -> Option<String> {
    let bytes = tag_raw.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < len && bytes[i] == b'/' {
        return None;
    }
    while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
        i += 1;
    }
    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len || bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < len && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
            i += 1;
        }
        let name_end = i;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
                i += 1;
            }
            continue;
        }
        i += 1;
        let val_start = i;
        while i < len && bytes[i] != quote {
            i += 1;
        }
        let val_end = i;
        if i < len && bytes[i] == quote {
            i += 1;
        }
        let attr_name = &tag_raw[name_start..name_end];
        let attr_local = attr_name.rsplit(':').next().unwrap_or(attr_name);
        if attr_local.eq_ignore_ascii_case(local_key) {
            return Some(xml_unescape(&tag_raw[val_start..val_end]));
        }
    }
    None
}

fn take_until_close_tag<'a>(rest: &'a str, target_local: &str) -> (&'a str, &'a str) {
    let bytes = rest.as_bytes();
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i..].starts_with(b"<![CDATA[") {
            if let Some(end) = rest[i + 9..].find("]]>") {
                i = i + 9 + end + 3;
                continue;
            }
            return (rest, "");
        }
        if bytes[i..].starts_with(b"<!--") {
            if let Some(end) = rest[i + 4..].find("-->") {
                i = i + 4 + end + 3;
                continue;
            }
            return (rest, "");
        }
        if bytes[i] == b'<' && bytes[i + 1] == b'/' {
            let Some((raw, after)) = split_xml_tag(&rest[i..]) else {
                return (rest, "");
            };
            if xml_local_name(raw.trim().trim_start_matches('/')).eq_ignore_ascii_case(target_local)
            {
                return (&rest[..i], after);
            }
        }
        i += 1;
    }
    (rest, "")
}

fn strip_tags_plain(fragment: &str) -> String {
    let mut out = String::new();
    let mut rest = fragment;
    while !rest.is_empty() {
        if rest.starts_with("<![CDATA[") {
            let after = &rest[9..];
            if let Some(end) = after.find("]]>") {
                out.push_str(&after[..end]);
                rest = &after[end + 3..];
                continue;
            }
            out.push_str(after);
            break;
        }
        if rest.starts_with("<!--") {
            if let Some(end) = rest.find("-->") {
                rest = &rest[end + 3..];
                continue;
            }
            break;
        }
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            out.push_str(&xml_unescape(&rest[..end]));
            rest = &rest[end..];
            continue;
        }
        let Some((_, after)) = split_xml_tag(rest) else {
            break;
        };
        rest = after;
    }
    out
}

fn find_first_element_text(xml: &str, want_local: &str) -> Option<String> {
    let mut rest = xml.trim_start_matches('\u{feff}');
    while !rest.is_empty() {
        if rest.starts_with("<!--") {
            if let Some(end) = rest.find("-->") {
                rest = &rest[end + 3..];
                continue;
            }
            break;
        }
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            rest = &rest[end..];
            continue;
        }
        let Some((raw, after)) = split_xml_tag(rest) else {
            break;
        };
        rest = after;
        if raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }
        let tag = parse_xml_tag(raw);
        if !tag.closing && !tag.self_closing && tag.local.eq_ignore_ascii_case(want_local) {
            let (inner, next) = take_until_close_tag(rest, want_local);
            rest = next;
            let val = strip_tags_plain(inner).trim().to_string();
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    None
}

fn parse_ooxml_core_props(xml: &str) -> (Option<String>, Option<String>) {
    let title = normalize_opt_string(find_first_element_text(xml, "title"));
    let author = normalize_opt_string(
        find_first_element_text(xml, "creator")
            .or_else(|| find_first_element_text(xml, "lastModifiedBy")),
    );
    (author, title)
}

fn parse_rels_hyperlinks(rels_xml: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut rest = rels_xml.trim_start_matches('\u{feff}');
    while !rest.is_empty() {
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            rest = &rest[end..];
            continue;
        }
        let Some((raw, after)) = split_xml_tag(rest) else {
            break;
        };
        rest = after;
        if raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }
        let tag = parse_xml_tag(raw);
        if !tag.closing && tag.local.eq_ignore_ascii_case("Relationship") {
            let rel_type = find_attr_ci(tag.raw, "Type").unwrap_or_default();
            if rel_type.to_ascii_lowercase().contains("hyperlink") {
                if let (Some(id), Some(target)) = (
                    find_attr_ci(tag.raw, "Id"),
                    find_attr_ci(tag.raw, "Target"),
                ) {
                    if !id.is_empty() && !target.trim().is_empty() {
                        map.insert(id, target.trim().to_string());
                    }
                }
            }
        }
    }
    map
}

fn parse_ooxml_heading_level(style_val: &str) -> Option<u8> {
    let trimmed = style_val.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower == "title" {
        return Some(1);
    }
    if lower == "subtitle" {
        return Some(2);
    }
    if let Some(rest) = lower.strip_prefix("heading") {
        let num = rest.trim_start_matches([' ', '-', '_']);
        if num.len() == 1 && (b'1'..=b'6').contains(&num.as_bytes()[0]) {
            return Some(num.as_bytes()[0] - b'0');
        }
    }
    if lower.len() == 2 && lower.starts_with('h') && (b'1'..=b'6').contains(&lower.as_bytes()[1]) {
        return Some(lower.as_bytes()[1] - b'0');
    }
    if let Some(rest) = trimmed.strip_prefix("标题") {
        let num = rest.trim_start_matches([' ', '-', '_']);
        if num.len() == 1 && (b'1'..=b'6').contains(&num.as_bytes()[0]) {
            return Some(num.as_bytes()[0] - b'0');
        }
    }
    None
}

fn hash_zip_entries_matching<F>(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    predicate: F,
) -> CoreResult<Vec<String>>
where
    F: Fn(&str) -> bool,
{
    let mut matched: Vec<(String, usize)> = Vec::new();
    for i in 0..archive.len() {
        let Some(raw_name) = archive.name_for_index(i) else {
            continue;
        };
        let norm = raw_name.replace('\\', "/");
        if norm.ends_with('/') {
            continue;
        }
        if predicate(&norm) {
            matched.push((norm, i));
        }
    }
    matched.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hashes = Vec::with_capacity(matched.len().min(MAX_MEDIA_HASHES));
    let mut total_bytes = 0u64;
    for (name, idx) in matched.into_iter().take(MAX_MEDIA_HASHES) {
        let remaining = MAX_TOTAL_MEDIA_BYTES.saturating_sub(total_bytes);
        if remaining == 0 {
            break;
        }
        let mut file = archive.by_index(idx).map_err(|e| {
            CoreError::ParseError(format!("无法读取内嵌媒体 {name}: {e}"))
        })?;
        let mut buf = Vec::new();
        file.by_ref()
            .take(remaining.min(MAX_XML_ENTRY_BYTES))
            .read_to_end(&mut buf)?;
        total_bytes = total_bytes.saturating_add(buf.len() as u64);
        hashes.push(sha256_hex(&buf));
    }
    hashes.sort();
    Ok(hashes)
}

fn is_image_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    matches!(
        lower.rsplit_once('.').map(|(_, e)| e),
        Some("png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "tif" | "tiff" | "emf" | "wmf" | "jb2")
    )
}

fn count_xml_elements_local(xml: &str, want_local: &str) -> usize {
    let mut count = 0usize;
    let mut rest = xml.trim_start_matches('\u{feff}');
    while !rest.is_empty() {
        if rest.starts_with("<!--") {
            if let Some(end) = rest.find("-->") {
                rest = &rest[end + 3..];
                continue;
            }
            break;
        }
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            rest = &rest[end..];
            continue;
        }
        let Some((raw, after)) = split_xml_tag(rest) else {
            break;
        };
        rest = after;
        if raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }
        let tag = parse_xml_tag(raw);
        if !tag.closing && tag.local.eq_ignore_ascii_case(want_local) {
            count += 1;
        }
    }
    count
}

fn extract_hyperlink_from_instr(instr: &str) -> Option<String> {
    let upper = instr.to_ascii_uppercase();
    let pos = upper.find("HYPERLINK")?;
    let after = instr[pos + "HYPERLINK".len()..].trim_start();
    if let Some(quoted) = after.strip_prefix('"') {
        let end = quoted.find('"')?;
        let url = quoted[..end].trim();
        return (!url.is_empty()).then(|| url.to_string());
    }
    let token = after.split_whitespace().next()?;
    let cleaned = token.trim_matches('"');
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

// ---------- Format-Specific Inspectors ----------

#[allow(clippy::cognitive_complexity)]
fn inspect_docx(path: &Path, raw: &[u8]) -> CoreResult<DocumentStructureInfo> {
    let mut archive = open_zip_bounded(raw)?;
    let mut total_xml = 0u64;

    let (author, title) = read_zip_named_bounded(&mut archive, "docProps/core.xml", &mut total_xml)?
        .map(|b| parse_ooxml_core_props(&decode_xml_text(&b)))
        .unwrap_or((None, None));

    let app_pages = read_zip_named_bounded(&mut archive, "docProps/app.xml", &mut total_xml)?
        .and_then(|b| find_first_element_text(&decode_xml_text(&b), "Pages"))
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&p| p > 0);

    let rel_links =
        read_zip_named_bounded(&mut archive, "word/_rels/document.xml.rels", &mut total_xml)?
            .map(|b| parse_rels_hyperlinks(&decode_xml_text(&b)))
            .unwrap_or_default();

    let doc_bytes = read_zip_named_bounded(&mut archive, "word/document.xml", &mut total_xml)?
        .ok_or_else(|| {
            CoreError::ParseError(
                "DOCX 压缩包中缺少 word/document.xml / DOCX archive is missing word/document.xml"
                    .into(),
            )
        })?;
    let doc_xml = decode_xml_text(&doc_bytes);

    let mut headings: Vec<DocumentHeading> = Vec::new();
    let mut hyperlinks: Vec<String> = Vec::new();
    let mut seen_links: HashSet<String> = HashSet::new();
    let mut table_count = 0usize;
    let mut paragraph_count = 0usize;
    let mut explicit_page_breaks = 0usize;

    let mut rest = doc_xml.trim_start_matches('\u{feff}');
    let mut del_depth = 0i32;
    let mut fallback_depth = 0i32;
    let mut in_para = false;
    let mut in_ppr = false;
    let mut para_heading: Option<u8> = None;
    let mut para_text = String::new();

    while !rest.is_empty() {
        if rest.starts_with("<!--") {
            if let Some(end) = rest.find("-->") {
                rest = &rest[end + 3..];
                continue;
            }
            break;
        }
        if rest.starts_with("<![CDATA[") {
            if let Some(end) = rest[9..].find("]]>") {
                rest = &rest[9 + end + 3..];
                continue;
            }
            break;
        }
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            rest = &rest[end..];
            continue;
        }
        let Some((raw_tag, after)) = split_xml_tag(rest) else {
            break;
        };
        rest = after;
        if raw_tag.starts_with('?') || raw_tag.starts_with('!') {
            continue;
        }
        let tag = parse_xml_tag(raw_tag);

        if tag.local == "del" {
            if tag.closing {
                del_depth = (del_depth - 1).max(0);
            } else if !tag.self_closing {
                del_depth += 1;
            }
            continue;
        }
        if tag.local == "Fallback" {
            if tag.closing {
                fallback_depth = (fallback_depth - 1).max(0);
            } else if !tag.self_closing {
                fallback_depth += 1;
            }
            continue;
        }
        if del_depth > 0 || fallback_depth > 0 {
            continue;
        }

        match tag.local {
            "tbl" if !tag.closing => {
                table_count += 1;
            }
            "hyperlink" if !tag.closing => {
                if let Some(rid) = find_attr_ci(tag.raw, "id") {
                    if let Some(target) = rel_links.get(&rid) {
                        push_unique_link(&mut hyperlinks, &mut seen_links, target);
                    }
                }
            }
            "br" if !tag.closing => {
                if find_attr_ci(tag.raw, "type")
                    .is_some_and(|v| v.eq_ignore_ascii_case("page"))
                {
                    explicit_page_breaks += 1;
                }
            }
            "lastRenderedPageBreak" if !tag.closing => {
                explicit_page_breaks += 1;
            }
            "p" => {
                if tag.closing {
                    in_para = false;
                    in_ppr = false;
                    let trimmed = para_text.trim();
                    if !trimmed.is_empty() {
                        paragraph_count += 1;
                        if let Some(level) = para_heading {
                            push_heading(&mut headings, level, trimmed);
                        }
                        collect_plain_urls(trimmed, &mut hyperlinks, &mut seen_links);
                    }
                    para_text.clear();
                    para_heading = None;
                } else if !tag.self_closing {
                    in_para = true;
                    in_ppr = false;
                    para_heading = None;
                    para_text.clear();
                }
            }
            "pPr" if in_para => {
                if tag.closing {
                    in_ppr = false;
                } else if !tag.self_closing {
                    in_ppr = true;
                }
            }
            "pStyle" if in_ppr && !tag.closing => {
                if let Some(val) = find_attr_ci(tag.raw, "val") {
                    if let Some(lvl) = parse_ooxml_heading_level(&val) {
                        para_heading = Some(lvl);
                    }
                }
            }
            "outlineLvl" if in_ppr && !tag.closing && para_heading.is_none() => {
                if let Some(n) = find_attr_ci(tag.raw, "val").and_then(|v| v.trim().parse::<u8>().ok()) {
                    if n <= 5 {
                        para_heading = Some(n + 1);
                    }
                }
            }
            "instrText" if !tag.closing && !tag.self_closing => {
                let (inner, next) = take_until_close_tag(rest, "instrText");
                rest = next;
                let txt = strip_tags_plain(inner);
                if let Some(url) = extract_hyperlink_from_instr(&txt) {
                    push_unique_link(&mut hyperlinks, &mut seen_links, &url);
                }
            }
            "t" if !tag.closing && !tag.self_closing => {
                let (inner, next) = take_until_close_tag(rest, "t");
                rest = next;
                if in_para {
                    para_text.push_str(&strip_tags_plain(inner));
                }
            }
            "tab" if !tag.closing && in_para => {
                para_text.push('\t');
            }
            _ => {}
        }
    }

    let comment_count = read_zip_named_bounded(&mut archive, "word/comments.xml", &mut total_xml)?
        .map(|b| count_xml_elements_local(&decode_xml_text(&b), "comment"))
        .unwrap_or(0);

    let image_hashes = hash_zip_entries_matching(&mut archive, |norm| {
        let lower = norm.to_ascii_lowercase();
        lower.starts_with("word/media/") && lower.len() > "word/media/".len()
    })?;
    let image_count = image_hashes.len();

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.docx");
    let opts = DocumentExtractOptions {
        include_comments_and_headers: false,
        ..DocumentExtractOptions::default()
    };
    let extracted_text = extract_document_bytes_with_options(file_name, raw, &opts)?
        .map(|d| d.text)
        .unwrap_or_default();
    let (word_count, char_count, line_count, fallback_paras) =
        compute_basic_text_metrics(&extracted_text);
    let final_paragraph_count = if paragraph_count > 0 {
        paragraph_count
    } else {
        fallback_paras
    };
    let page_count = app_pages
        .or_else(|| (explicit_page_breaks > 0).then_some(explicit_page_breaks + 1))
        .unwrap_or_else(|| estimate_pages_from_lines(line_count));

    Ok(DocumentStructureInfo {
        path: clean_display_path(path),
        format: "docx".to_string(),
        word_count,
        char_count,
        line_count,
        paragraph_count: final_paragraph_count,
        page_count,
        table_count,
        image_count,
        comment_count,
        author,
        title,
        headings,
        hyperlinks,
        image_hashes,
    })
}

fn pptx_slide_number(norm: &str) -> Option<u32> {
    let lower = norm.to_ascii_lowercase();
    let rest = lower.strip_prefix("ppt/slides/slide")?;
    let num = rest.strip_suffix(".xml")?;
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    num.parse().ok()
}

#[allow(clippy::cognitive_complexity)]
fn inspect_pptx(path: &Path, raw: &[u8]) -> CoreResult<DocumentStructureInfo> {
    let mut archive = open_zip_bounded(raw)?;
    let mut total_xml = 0u64;

    let (author, title) = read_zip_named_bounded(&mut archive, "docProps/core.xml", &mut total_xml)?
        .map(|b| parse_ooxml_core_props(&decode_xml_text(&b)))
        .unwrap_or((None, None));

    let mut slide_entries: Vec<(u32, String)> = Vec::new();
    let mut comment_entries: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        let Some(raw_name) = archive.name_for_index(i) else {
            continue;
        };
        let norm = raw_name.replace('\\', "/");
        if let Some(num) = pptx_slide_number(&norm) {
            slide_entries.push((num, norm));
        } else {
            let lower = norm.to_ascii_lowercase();
            if lower.starts_with("ppt/comments/comment") && lower.ends_with(".xml") {
                comment_entries.push(norm);
            }
        }
    }
    slide_entries.sort_by_key(|(num, _)| *num);
    comment_entries.sort();

    let mut headings: Vec<DocumentHeading> = Vec::new();
    let mut hyperlinks: Vec<String> = Vec::new();
    let mut seen_links: HashSet<String> = HashSet::new();
    let mut table_count = 0usize;
    let mut paragraph_count = 0usize;

    for (slide_num, slide_name) in &slide_entries {
        let rels_name = format!("ppt/slides/_rels/slide{slide_num}.xml.rels");
        let rel_links = read_zip_named_bounded(&mut archive, &rels_name, &mut total_xml)?
            .map(|b| parse_rels_hyperlinks(&decode_xml_text(&b)))
            .unwrap_or_default();

        let Some(bytes) = read_zip_named_bounded(&mut archive, slide_name, &mut total_xml)? else {
            continue;
        };
        let xml = decode_xml_text(&bytes);
        let mut rest = xml.trim_start_matches('\u{feff}');
        let mut shape_depth = 0i32;
        let mut shape_heading: Option<u8> = None;
        let mut in_para = false;
        let mut para_text = String::new();
        let mut slide_had_heading = false;
        let mut slide_first_text: Option<String> = None;

        while !rest.is_empty() {
            if rest.starts_with("<!--") {
                if let Some(end) = rest.find("-->") {
                    rest = &rest[end + 3..];
                    continue;
                }
                break;
            }
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                rest = &rest[end..];
                continue;
            }
            let Some((raw_tag, after)) = split_xml_tag(rest) else {
                break;
            };
            rest = after;
            if raw_tag.starts_with('?') || raw_tag.starts_with('!') {
                continue;
            }
            let tag = parse_xml_tag(raw_tag);

            match tag.local {
                "tbl" if !tag.closing => {
                    table_count += 1;
                }
                "hlinkClick" | "hlinkMouseOver" if !tag.closing => {
                    if let Some(rid) = find_attr_ci(tag.raw, "id") {
                        if let Some(target) = rel_links.get(&rid) {
                            push_unique_link(&mut hyperlinks, &mut seen_links, target);
                        }
                    }
                }
                "sp" => {
                    if tag.closing {
                        shape_depth = (shape_depth - 1).max(0);
                        if shape_depth == 0 {
                            shape_heading = None;
                        }
                    } else if !tag.self_closing {
                        shape_depth += 1;
                    }
                }
                "ph" if !tag.closing && shape_depth > 0 => {
                    if let Some(ph_type) = find_attr_ci(tag.raw, "type") {
                        match ph_type.trim().to_ascii_lowercase().as_str() {
                            "title" | "ctrtitle" => shape_heading = Some(1),
                            "subtitle" => shape_heading = Some(2),
                            _ => {}
                        }
                    }
                }
                "p" => {
                    if tag.closing {
                        in_para = false;
                        let trimmed = para_text.trim();
                        if !trimmed.is_empty() {
                            paragraph_count += 1;
                            if slide_first_text.is_none() {
                                slide_first_text = Some(trimmed.to_string());
                            }
                            if let Some(lvl) = shape_heading {
                                push_heading(&mut headings, lvl, trimmed);
                                slide_had_heading = true;
                            }
                            collect_plain_urls(trimmed, &mut hyperlinks, &mut seen_links);
                        }
                        para_text.clear();
                    } else if !tag.self_closing {
                        in_para = true;
                        para_text.clear();
                    }
                }
                "t" if !tag.closing && !tag.self_closing => {
                    let (inner, next) = take_until_close_tag(rest, "t");
                    rest = next;
                    if in_para {
                        para_text.push_str(&strip_tags_plain(inner));
                    }
                }
                _ => {}
            }
        }

        if !slide_had_heading {
            if let Some(first) = slide_first_text {
                push_heading(&mut headings, 1, &first);
            }
        }
    }

    let mut comment_count = 0usize;
    for cname in &comment_entries {
        if let Some(bytes) = read_zip_named_bounded(&mut archive, cname, &mut total_xml)? {
            comment_count += count_xml_elements_local(&decode_xml_text(&bytes), "cm");
        }
    }

    let image_hashes = hash_zip_entries_matching(&mut archive, |norm| {
        let lower = norm.to_ascii_lowercase();
        lower.starts_with("ppt/media/") && lower.len() > "ppt/media/".len()
    })?;
    let image_count = image_hashes.len();

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("presentation.pptx");
    let opts = DocumentExtractOptions {
        include_comments_and_headers: true,
        ..DocumentExtractOptions::default()
    };
    let extracted_text = extract_document_bytes_with_options(file_name, raw, &opts)?
        .map(|d| d.text)
        .unwrap_or_default();
    let (word_count, char_count, line_count, fallback_paras) =
        compute_basic_text_metrics(&extracted_text);

    Ok(DocumentStructureInfo {
        path: clean_display_path(path),
        format: "pptx".to_string(),
        word_count,
        char_count,
        line_count,
        paragraph_count: if paragraph_count > 0 {
            paragraph_count
        } else {
            fallback_paras
        },
        page_count: slide_entries.len(),
        table_count,
        image_count,
        comment_count,
        author,
        title,
        headings,
        hyperlinks,
        image_hashes,
    })
}

fn resolve_zip_member(base_dir: &str, raw_ref: &str) -> Option<String> {
    let without_frag = raw_ref.split('#').next().unwrap_or(raw_ref).trim();
    if without_frag.is_empty() {
        return None;
    }
    let norm = without_frag.replace('\\', "/");
    let combined = if let Some(abs) = norm.strip_prefix('/') {
        abs.to_string()
    } else if base_dir.is_empty() {
        norm
    } else {
        format!("{base_dir}/{norm}")
    };
    let mut stack = Vec::new();
    for seg in combined.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            stack.pop()?;
        } else {
            stack.push(seg);
        }
    }
    (!stack.is_empty()).then(|| stack.join("/"))
}

fn parse_ofd_outlines(doc_xml: &str, headings: &mut Vec<DocumentHeading>) {
    let mut rest = doc_xml.trim_start_matches('\u{feff}');
    let mut depth = 0u8;
    while !rest.is_empty() {
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            rest = &rest[end..];
            continue;
        }
        let Some((raw_tag, after)) = split_xml_tag(rest) else {
            break;
        };
        rest = after;
        if raw_tag.starts_with('?') || raw_tag.starts_with('!') {
            continue;
        }
        let tag = parse_xml_tag(raw_tag);
        if tag.local.eq_ignore_ascii_case("OutlineElem") {
            if tag.closing {
                depth = depth.saturating_sub(1);
            } else {
                let lvl = depth.saturating_add(1).clamp(1, 6);
                if let Some(title) = find_attr_ci(tag.raw, "Title") {
                    push_heading(headings, lvl, &title);
                }
                if !tag.self_closing {
                    depth = depth.saturating_add(1);
                }
            }
        }
    }
}

fn inspect_ofd(path: &Path, raw: &[u8]) -> CoreResult<DocumentStructureInfo> {
    let mut archive = open_zip_bounded(raw)?;
    let mut total_xml = 0u64;

    let mut author = None;
    let mut title = None;
    let mut page_paths: Vec<String> = Vec::new();
    let mut headings: Vec<DocumentHeading> = Vec::new();
    let mut comment_count = 0usize;

    if let Some(ofd_bytes) = read_zip_named_bounded(&mut archive, "OFD.xml", &mut total_xml)? {
        let ofd_xml = decode_xml_text(&ofd_bytes);
        title = normalize_opt_string(find_first_element_text(&ofd_xml, "Title"));
        author = normalize_opt_string(find_first_element_text(&ofd_xml, "Author"));

        let mut doc_roots = Vec::new();
        let mut rest = ofd_xml.as_str();
        while !rest.is_empty() {
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                rest = &rest[end..];
                continue;
            }
            let Some((raw_tag, after)) = split_xml_tag(rest) else {
                break;
            };
            rest = after;
            let tag = parse_xml_tag(raw_tag);
            if !tag.closing && !tag.self_closing && tag.local.eq_ignore_ascii_case("DocRoot") {
                let (inner, next) = take_until_close_tag(rest, "DocRoot");
                rest = next;
                let v = strip_tags_plain(inner).trim().to_string();
                if !v.is_empty() {
                    doc_roots.push(v);
                }
            }
        }

        for root_ref in doc_roots {
            let Some(resolved_doc) = resolve_zip_member("", &root_ref) else {
                continue;
            };
            let doc_dir = resolved_doc
                .rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_default();
            let Some(doc_bytes) =
                read_zip_named_bounded(&mut archive, &resolved_doc, &mut total_xml)?
            else {
                continue;
            };
            let doc_xml = decode_xml_text(&doc_bytes);
            parse_ofd_outlines(&doc_xml, &mut headings);

            let mut rest = doc_xml.as_str();
            while !rest.is_empty() {
                if !rest.starts_with('<') {
                    let end = rest.find('<').unwrap_or(rest.len());
                    rest = &rest[end..];
                    continue;
                }
                let Some((raw_tag, after)) = split_xml_tag(rest) else {
                    break;
                };
                rest = after;
                let tag = parse_xml_tag(raw_tag);
                if !tag.closing && tag.local.eq_ignore_ascii_case("Page") {
                    if let Some(loc) = find_attr_ci(tag.raw, "BaseLoc") {
                        if let Some(resolved_page) = resolve_zip_member(&doc_dir, &loc) {
                            page_paths.push(resolved_page);
                        }
                    }
                }
            }
        }
    }

    if page_paths.is_empty() {
        for i in 0..archive.len() {
            if let Some(raw_name) = archive.name_for_index(i) {
                let norm = raw_name.replace('\\', "/");
                let low = norm.to_ascii_lowercase();
                if low.ends_with("/content.xml") && low.contains("page") {
                    page_paths.push(norm);
                }
            }
        }
        page_paths.sort();
    }

    let mut image_object_count = 0usize;
    for pp in &page_paths {
        if let Some(bytes) = read_zip_named_bounded(&mut archive, pp, &mut total_xml)? {
            image_object_count += count_xml_elements_local(&decode_xml_text(&bytes), "ImageObject");
        }
    }

    let mut annot_entries = Vec::new();
    for i in 0..archive.len() {
        if let Some(raw_name) = archive.name_for_index(i) {
            let norm = raw_name.replace('\\', "/");
            let low = norm.to_ascii_lowercase();
            if low.ends_with(".xml") && low.contains("annot") {
                annot_entries.push(norm);
            }
        }
    }
    for an in &annot_entries {
        if let Some(bytes) = read_zip_named_bounded(&mut archive, an, &mut total_xml)? {
            comment_count += count_xml_elements_local(&decode_xml_text(&bytes), "Annot");
        }
    }

    let image_hashes = hash_zip_entries_matching(&mut archive, is_image_extension)?;
    let image_count = image_hashes.len().max(image_object_count);

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.ofd");
    let extracted_text =
        extract_document_bytes_with_options(file_name, raw, &DocumentExtractOptions::default())?
            .map(|d| d.text)
            .unwrap_or_default();
    let (word_count, char_count, line_count, paragraph_count) =
        compute_basic_text_metrics(&extracted_text);

    let mut hyperlinks = Vec::new();
    let mut seen_links = HashSet::new();
    collect_plain_urls(&extracted_text, &mut hyperlinks, &mut seen_links);

    Ok(DocumentStructureInfo {
        path: clean_display_path(path),
        format: "ofd".to_string(),
        word_count,
        char_count,
        line_count,
        paragraph_count,
        page_count: page_paths.len(),
        table_count: 0,
        image_count,
        comment_count,
        author,
        title,
        headings,
        hyperlinks,
        image_hashes,
    })
}

fn parse_epub_xhtml_structure(
    xhtml: &str,
    headings: &mut Vec<DocumentHeading>,
    hyperlinks: &mut Vec<String>,
    seen_links: &mut HashSet<String>,
    table_count: &mut usize,
    paragraph_count: &mut usize,
) {
    let mut rest = xhtml.trim_start_matches('\u{feff}');
    let mut skip_depth = 0i32;

    while !rest.is_empty() {
        if rest.starts_with("<!--") {
            if let Some(end) = rest.find("-->") {
                rest = &rest[end + 3..];
                continue;
            }
            break;
        }
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            if skip_depth == 0 {
                collect_plain_urls(&xml_unescape(&rest[..end]), hyperlinks, seen_links);
            }
            rest = &rest[end..];
            continue;
        }
        let Some((raw_tag, after)) = split_xml_tag(rest) else {
            break;
        };
        rest = after;
        if raw_tag.starts_with('?') || raw_tag.starts_with('!') {
            continue;
        }
        let tag = parse_xml_tag(raw_tag);
        let lower = tag.local.to_ascii_lowercase();

        if matches!(lower.as_str(), "head" | "script" | "style" | "noscript") {
            if tag.closing {
                skip_depth = (skip_depth - 1).max(0);
            } else if !tag.self_closing {
                skip_depth += 1;
            }
            continue;
        }
        if skip_depth > 0 || tag.closing {
            continue;
        }

        match lower.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if !tag.self_closing => {
                let level = lower.as_bytes()[1] - b'0';
                let (inner, next) = take_until_close_tag(rest, &lower);
                rest = next;
                let text = strip_tags_plain(inner);
                push_heading(headings, level, &text);
            }
            "table" => {
                *table_count += 1;
            }
            "p" if !tag.self_closing => {
                let (inner, next) = take_until_close_tag(rest, "p");
                rest = next;
                // Preserve nested anchor tags inside `<p>` for hyperlink extraction.
                extract_anchors_from_fragment(inner, hyperlinks, seen_links);
                let text = strip_tags_plain(inner);
                if !text.trim().is_empty() {
                    *paragraph_count += 1;
                    collect_plain_urls(&text, hyperlinks, seen_links);
                }
            }
            "a" => {
                if let Some(href) = find_attr_ci(tag.raw, "href") {
                    push_unique_link(hyperlinks, seen_links, &href);
                }
            }
            _ => {}
        }
    }
}

fn extract_anchors_from_fragment(
    fragment: &str,
    hyperlinks: &mut Vec<String>,
    seen_links: &mut HashSet<String>,
) {
    let mut rest = fragment;
    while !rest.is_empty() {
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            rest = &rest[end..];
            continue;
        }
        let Some((raw_tag, after)) = split_xml_tag(rest) else {
            break;
        };
        rest = after;
        let tag = parse_xml_tag(raw_tag);
        if !tag.closing && tag.local.eq_ignore_ascii_case("a") {
            if let Some(href) = find_attr_ci(tag.raw, "href") {
                push_unique_link(hyperlinks, seen_links, &href);
            }
        }
    }
}

fn inspect_epub(path: &Path, raw: &[u8]) -> CoreResult<DocumentStructureInfo> {
    let mut archive = open_zip_bounded(raw)?;
    let mut total_xml = 0u64;

    let mut opf_path: Option<String> = None;
    if let Some(container_bytes) =
        read_zip_named_bounded(&mut archive, "META-INF/container.xml", &mut total_xml)?
    {
        let container_xml = decode_xml_text(&container_bytes);
        let mut rest = container_xml.as_str();
        while !rest.is_empty() {
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                rest = &rest[end..];
                continue;
            }
            let Some((raw_tag, after)) = split_xml_tag(rest) else {
                break;
            };
            rest = after;
            let tag = parse_xml_tag(raw_tag);
            if !tag.closing && tag.local.eq_ignore_ascii_case("rootfile") {
                if let Some(fp) = find_attr_ci(tag.raw, "full-path") {
                    if let Some(resolved) = resolve_zip_member("", &fp) {
                        opf_path = Some(resolved);
                        break;
                    }
                }
            }
        }
    }
    if opf_path.is_none() {
        for i in 0..archive.len() {
            if let Some(raw_name) = archive.name_for_index(i) {
                let norm = raw_name.replace('\\', "/");
                if norm.to_ascii_lowercase().ends_with(".opf") {
                    opf_path = Some(norm);
                    break;
                }
            }
        }
    }

    let opf_path = opf_path.ok_or_else(|| {
        CoreError::ParseError(
            "EPUB 压缩包缺少根清单 (.opf) / EPUB package is missing root .opf manifest".into(),
        )
    })?;
    let opf_dir = opf_path
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default();
    let opf_bytes = read_zip_named_bounded(&mut archive, &opf_path, &mut total_xml)?
        .ok_or_else(|| {
            CoreError::ParseError(format!(
                "EPUB 缺少根清单文件 {opf_path} / EPUB missing root manifest {opf_path}"
            ))
        })?;
    let opf_xml = decode_xml_text(&opf_bytes);

    let title = normalize_opt_string(find_first_element_text(&opf_xml, "title"));
    let author = normalize_opt_string(find_first_element_text(&opf_xml, "creator"));

    let mut manifest: HashMap<String, (String, String)> = HashMap::new();
    let mut spine_ids: Vec<String> = Vec::new();
    let mut image_targets: HashSet<String> = HashSet::new();

    let mut rest = opf_xml.as_str();
    while !rest.is_empty() {
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            rest = &rest[end..];
            continue;
        }
        let Some((raw_tag, after)) = split_xml_tag(rest) else {
            break;
        };
        rest = after;
        let tag = parse_xml_tag(raw_tag);
        if tag.closing {
            continue;
        }
        if tag.local.eq_ignore_ascii_case("item") {
            if let (Some(id), Some(href)) =
                (find_attr_ci(tag.raw, "id"), find_attr_ci(tag.raw, "href"))
            {
                let mt = find_attr_ci(tag.raw, "media-type").unwrap_or_default();
                if mt.to_ascii_lowercase().starts_with("image/") || is_image_extension(&href) {
                    if let Some(resolved) = resolve_zip_member(&opf_dir, &href) {
                        image_targets.insert(resolved.to_ascii_lowercase());
                    }
                }
                manifest.insert(id, (href, mt));
            }
        } else if tag.local.eq_ignore_ascii_case("itemref") {
            if let Some(idref) = find_attr_ci(tag.raw, "idref") {
                spine_ids.push(idref);
            }
        }
    }

    let mut chapter_paths: Vec<String> = Vec::new();
    let mut seen_chapters: HashSet<String> = HashSet::new();
    for idref in spine_ids {
        if let Some((href, mt)) = manifest.get(&idref) {
            let mt_low = mt.to_ascii_lowercase();
            let readable = matches!(
                mt_low.as_str(),
                "application/xhtml+xml" | "text/html" | "application/x-dtbook+xml" | ""
            );
            if readable {
                if let Some(resolved) = resolve_zip_member(&opf_dir, href) {
                    if seen_chapters.insert(resolved.to_ascii_lowercase()) {
                        chapter_paths.push(resolved);
                    }
                }
            }
        }
    }

    let mut headings = Vec::new();
    let mut hyperlinks = Vec::new();
    let mut seen_links = HashSet::new();
    let mut table_count = 0usize;
    let mut paragraph_count = 0usize;

    for ch_path in &chapter_paths {
        if let Some(bytes) = read_zip_named_bounded(&mut archive, ch_path, &mut total_xml)? {
            let xhtml = decode_xml_text(&bytes);
            parse_epub_xhtml_structure(
                &xhtml,
                &mut headings,
                &mut hyperlinks,
                &mut seen_links,
                &mut table_count,
                &mut paragraph_count,
            );
        }
    }

    let image_hashes = hash_zip_entries_matching(&mut archive, |norm| {
        let lower = norm.to_ascii_lowercase();
        image_targets.contains(&lower) || is_image_extension(norm)
    })?;
    let image_count = image_hashes.len();

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("book.epub");
    let extracted_text =
        extract_document_bytes_with_options(file_name, raw, &DocumentExtractOptions::default())?
            .map(|d| d.text)
            .unwrap_or_default();
    let (word_count, char_count, line_count, fallback_paras) =
        compute_basic_text_metrics(&extracted_text);

    Ok(DocumentStructureInfo {
        path: clean_display_path(path),
        format: "epub".to_string(),
        word_count,
        char_count,
        line_count,
        paragraph_count: if paragraph_count > 0 {
            paragraph_count
        } else {
            fallback_paras
        },
        page_count: chapter_paths.len(),
        table_count,
        image_count,
        comment_count: 0,
        author,
        title,
        headings,
        hyperlinks,
        image_hashes,
    })
}

fn decode_pdf_string_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    bytes.iter().map(|&b| char::from(b)).collect()
}

fn extract_pdf_dict_string(doc: &PdfDocument, dict: &Dictionary, key: &[u8]) -> Option<String> {
    let obj = dict.get(key).ok()?;
    let resolved = doc.dereference(obj).ok().map(|(_, o)| o).unwrap_or(obj);
    match resolved {
        Object::String(bytes, _) => normalize_opt_string(Some(decode_pdf_string_bytes(bytes))),
        _ => None,
    }
}

fn walk_pdf_outlines(
    doc: &PdfDocument,
    first_id: ObjectId,
    level: u8,
    visited: &mut HashSet<ObjectId>,
    headings: &mut Vec<DocumentHeading>,
) {
    if level > 6 || headings.len() >= MAX_HEADINGS {
        return;
    }
    let mut cur = Some(first_id);
    let mut steps = 0usize;
    while let Some(id) = cur {
        if steps >= 512 || headings.len() >= MAX_HEADINGS || !visited.insert(id) {
            break;
        }
        steps += 1;
        let Ok(dict) = doc.get_dictionary(id) else {
            break;
        };
        if let Some(title) = extract_pdf_dict_string(doc, dict, b"Title") {
            push_heading(headings, level, &title);
        }
        if let Ok(child) = dict.get(b"First").and_then(Object::as_reference) {
            walk_pdf_outlines(doc, child, level.saturating_add(1), visited, headings);
        }
        cur = dict.get(b"Next").and_then(Object::as_reference).ok();
    }
}

fn inspect_pdf(path: &Path, raw: &[u8]) -> CoreResult<DocumentStructureInfo> {
    let head = &raw[..raw.len().min(1024)];
    let Some(pdf_pos) = head.windows(5).position(|w| w == b"%PDF-") else {
        return Err(CoreError::ParseError(
            "不是有效的 PDF 文档 / Not a valid PDF document".into(),
        ));
    };
    let slice = &raw[pdf_pos..];
    let loaded = crate::with_suppressed_panic_hook(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| PdfDocument::load_mem(slice)))
    });
    let doc = match loaded {
        Ok(Ok(d)) => d,
        Ok(Err(e)) => {
            return Err(CoreError::ParseError(format!(
                "无法解析 PDF 结构: {e} / Failed to parse PDF structure: {e}"
            )));
        }
        Err(_) => {
            return Err(CoreError::ParseError(
                "PDF 文件结构损坏，无法解析 / PDF structure is malformed".into(),
            ));
        }
    };

    let page_map = doc.get_pages();
    let page_count = page_map.len();

    let (author, title) = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| doc.dereference(o).ok().map(|(_, v)| v))
        .and_then(|o| o.as_dict().ok())
        .map(|info_dict| {
            (
                extract_pdf_dict_string(&doc, info_dict, b"Author"),
                extract_pdf_dict_string(&doc, info_dict, b"Title"),
            )
        })
        .unwrap_or((None, None));

    let mut headings = Vec::new();
    if let Ok(catalog_ref) = doc.trailer.get(b"Root").and_then(Object::as_reference) {
        if let Ok(catalog) = doc.get_dictionary(catalog_ref) {
            if let Ok(outlines_ref) = catalog.get(b"Outlines").and_then(Object::as_reference) {
                if let Ok(outlines_dict) = doc.get_dictionary(outlines_ref) {
                    if let Ok(first_ref) =
                        outlines_dict.get(b"First").and_then(Object::as_reference)
                    {
                        let mut visited = HashSet::new();
                        walk_pdf_outlines(&doc, first_ref, 1, &mut visited, &mut headings);
                    }
                }
            }
        }
    }

    let mut hyperlinks = Vec::new();
    let mut seen_links = HashSet::new();
    let mut comment_count = 0usize;
    let mut image_hashes = Vec::new();
    let mut seen_image_ids: HashSet<ObjectId> = HashSet::new();
    let mut fallback_page_texts = Vec::new();

    for (&page_num, &page_id) in &page_map {
        // Inspect annotations (links & comments)
        if let Ok(page_dict) = doc.get_dictionary(page_id) {
            if let Ok(annots_obj) = page_dict.get(b"Annots") {
                let resolved_annots = doc
                    .dereference(annots_obj)
                    .ok()
                    .map(|(_, o)| o)
                    .unwrap_or(annots_obj);
                if let Ok(arr) = resolved_annots.as_array() {
                    for item in arr.iter().take(500) {
                        let resolved = doc.dereference(item).ok().map(|(_, o)| o).unwrap_or(item);
                        let Ok(adict) = resolved.as_dict() else {
                            continue;
                        };
                        let subtype = adict
                            .get(b"Subtype")
                            .and_then(Object::as_name)
                            .ok()
                            .map(|n| String::from_utf8_lossy(n).into_owned())
                            .unwrap_or_default();
                        match subtype.as_str() {
                            "Text" | "FreeText" | "Highlight" | "Underline" | "StrikeOut" => {
                                comment_count += 1;
                            }
                            "Link" => {
                                if let Ok(action_obj) = adict.get(b"A") {
                                    let resolved_act = doc
                                        .dereference(action_obj)
                                        .ok()
                                        .map(|(_, o)| o)
                                        .unwrap_or(action_obj);
                                    if let Ok(act_dict) = resolved_act.as_dict() {
                                        if let Some(uri) =
                                            extract_pdf_dict_string(&doc, act_dict, b"URI")
                                        {
                                            push_unique_link(&mut hyperlinks, &mut seen_links, &uri);
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        // Inspect embedded image XObjects
        if let Ok((inline_res, inherited_ids)) = doc.get_page_resources(page_id) {
            let mut dicts = Vec::new();
            if let Some(d) = inline_res {
                dicts.push(d);
            }
            for rid in inherited_ids {
                if let Ok(d) = doc.get_dictionary(rid) {
                    dicts.push(d);
                }
            }
            for res in dicts {
                let Ok(xobjs) = doc.get_dict_in_dict(res, b"XObject") else {
                    continue;
                };
                for (_, val) in xobjs.iter() {
                    if image_hashes.len() >= MAX_MEDIA_HASHES {
                        break;
                    }
                    let obj_id = val.as_reference().ok();
                    if let Some(oid) = obj_id {
                        if !seen_image_ids.insert(oid) {
                            continue;
                        }
                    }
                    let Ok((_, resolved)) = doc.dereference(val) else {
                        continue;
                    };
                    let Ok(stream) = resolved.as_stream() else {
                        continue;
                    };
                    let is_img = stream
                        .dict
                        .get(b"Subtype")
                        .and_then(Object::as_name)
                        .is_ok_and(|s| s == b"Image");
                    if is_img {
                        image_hashes.push(sha256_hex(&stream.content));
                    }
                }
            }
        }

        let page_txt = crate::with_suppressed_panic_hook(|| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                doc.extract_text(&[page_num])
            }))
        });
        if let Ok(Ok(t)) = page_txt {
            if !t.trim().is_empty() {
                fallback_page_texts.push(t);
            }
        }
    }

    image_hashes.sort();
    let image_count = image_hashes.len();

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.pdf");
    let extracted_text =
        match extract_document_bytes_with_options(file_name, raw, &DocumentExtractOptions::default())
        {
            Ok(Some(doc_ext)) if !doc_ext.text.trim().is_empty() => doc_ext.text,
            _ => fallback_page_texts.join("\n\n"),
        };

    let (word_count, char_count, line_count, paragraph_count) =
        compute_basic_text_metrics(&extracted_text);
    collect_plain_urls(&extracted_text, &mut hyperlinks, &mut seen_links);
    if headings.is_empty() {
        extract_heuristic_headings_from_text(&extracted_text, &mut headings);
    }

    Ok(DocumentStructureInfo {
        path: clean_display_path(path),
        format: "pdf".to_string(),
        word_count,
        char_count,
        line_count,
        paragraph_count,
        page_count,
        table_count: 0,
        image_count,
        comment_count,
        author,
        title,
        headings,
        hyperlinks,
        image_hashes,
    })
}

fn inspect_odf(path: &Path, raw: &[u8], format: &'static str) -> CoreResult<DocumentStructureInfo> {
    let mut archive = open_zip_bounded(raw)?;
    let mut total_xml = 0u64;

    let mut author = None;
    let mut title = None;
    let mut meta_pages = None;
    if let Some(meta_bytes) = read_zip_named_bounded(&mut archive, "meta.xml", &mut total_xml)? {
        let meta_xml = decode_xml_text(&meta_bytes);
        title = normalize_opt_string(find_first_element_text(&meta_xml, "title"));
        author = normalize_opt_string(
            find_first_element_text(&meta_xml, "creator")
                .or_else(|| find_first_element_text(&meta_xml, "initial-creator")),
        );
        let mut rest = meta_xml.as_str();
        while !rest.is_empty() {
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                rest = &rest[end..];
                continue;
            }
            let Some((raw_tag, after)) = split_xml_tag(rest) else {
                break;
            };
            rest = after;
            let tag = parse_xml_tag(raw_tag);
            if !tag.closing && tag.local.eq_ignore_ascii_case("document-statistic") {
                if let Some(p) = find_attr_ci(tag.raw, "page-count")
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .filter(|&n| n > 0)
                {
                    meta_pages = Some(p);
                }
            }
        }
    }

    let content_bytes = read_zip_named_bounded(&mut archive, "content.xml", &mut total_xml)?
        .ok_or_else(|| {
            CoreError::ParseError(
                "ODF 压缩包缺少 content.xml / ODF package is missing content.xml".into(),
            )
        })?;
    let content_xml = decode_xml_text(&content_bytes);

    let mut headings = Vec::new();
    let mut hyperlinks = Vec::new();
    let mut seen_links = HashSet::new();
    let mut table_count = 0usize;
    let mut paragraph_count = 0usize;
    let mut comment_count = 0usize;
    let mut draw_pages = 0usize;

    let mut rest = content_xml.trim_start_matches('\u{feff}');
    let mut del_depth = 0i32;

    while !rest.is_empty() {
        if rest.starts_with("<!--") {
            if let Some(end) = rest.find("-->") {
                rest = &rest[end + 3..];
                continue;
            }
            break;
        }
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            rest = &rest[end..];
            continue;
        }
        let Some((raw_tag, after)) = split_xml_tag(rest) else {
            break;
        };
        rest = after;
        if raw_tag.starts_with('?') || raw_tag.starts_with('!') {
            continue;
        }
        let tag = parse_xml_tag(raw_tag);
        if tag.local == "deletion" || tag.local == "tracked-deletion" {
            if tag.closing {
                del_depth = (del_depth - 1).max(0);
            } else if !tag.self_closing {
                del_depth += 1;
            }
            continue;
        }
        if del_depth > 0 || tag.closing {
            continue;
        }

        match tag.local {
            "h" if !tag.self_closing => {
                let level = find_attr_ci(tag.raw, "outline-level")
                    .and_then(|v| v.trim().parse::<u8>().ok())
                    .unwrap_or(1);
                let (inner, next) = take_until_close_tag(rest, "h");
                rest = next;
                let txt = strip_tags_plain(inner);
                push_heading(&mut headings, level, &txt);
            }
            "p" if !tag.self_closing => {
                let (inner, next) = take_until_close_tag(rest, "p");
                rest = next;
                extract_odf_links(inner, &mut hyperlinks, &mut seen_links);
                let txt = strip_tags_plain(inner);
                if !txt.trim().is_empty() {
                    paragraph_count += 1;
                    collect_plain_urls(&txt, &mut hyperlinks, &mut seen_links);
                }
            }
            "a" => {
                if let Some(href) = find_attr_ci(tag.raw, "href") {
                    push_unique_link(&mut hyperlinks, &mut seen_links, &href);
                }
            }
            "table" => {
                table_count += 1;
            }
            "annotation" => {
                comment_count += 1;
            }
            "page" => {
                draw_pages += 1;
            }
            _ => {}
        }
    }

    let image_hashes = hash_zip_entries_matching(&mut archive, |norm| {
        let lower = norm.to_ascii_lowercase();
        lower.starts_with("pictures/") && lower.len() > "pictures/".len()
    })?;
    let image_count = image_hashes.len();

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.odt");
    let extracted_text =
        extract_document_bytes_with_options(file_name, raw, &DocumentExtractOptions::default())?
            .map(|d| d.text)
            .unwrap_or_default();
    let (word_count, char_count, line_count, fallback_paras) =
        compute_basic_text_metrics(&extracted_text);
    let page_count = if format == "odp" && draw_pages > 0 {
        draw_pages
    } else {
        meta_pages.unwrap_or_else(|| estimate_pages_from_lines(line_count))
    };

    Ok(DocumentStructureInfo {
        path: clean_display_path(path),
        format: format.to_string(),
        word_count,
        char_count,
        line_count,
        paragraph_count: if paragraph_count > 0 {
            paragraph_count
        } else {
            fallback_paras
        },
        page_count,
        table_count,
        image_count,
        comment_count,
        author,
        title,
        headings,
        hyperlinks,
        image_hashes,
    })
}

fn extract_odf_links(
    fragment: &str,
    hyperlinks: &mut Vec<String>,
    seen_links: &mut HashSet<String>,
) {
    let mut rest = fragment;
    while !rest.is_empty() {
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            rest = &rest[end..];
            continue;
        }
        let Some((raw_tag, after)) = split_xml_tag(rest) else {
            break;
        };
        rest = after;
        let tag = parse_xml_tag(raw_tag);
        if !tag.closing && tag.local == "a" {
            if let Some(href) = find_attr_ci(tag.raw, "href") {
                push_unique_link(hyperlinks, seen_links, &href);
            }
        }
    }
}

fn extract_rtf_info_field(raw_str: &str, field: &str) -> Option<String> {
    let needle = format!("{{\\{field}");
    let start = raw_str.find(&needle)?;
    let mut rest = &raw_str[start + needle.len()..];
    if rest.starts_with(' ') {
        rest = &rest[1..];
    }
    let mut depth = 1i32;
    let mut buf = String::new();
    let bytes = rest.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i < bytes.len() && matches!(bytes[i], b'\\' | b'{' | b'}') {
                    buf.push(bytes[i] as char);
                    i += 1;
                } else {
                    while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                        i += 1;
                    }
                    if i < bytes.len() && bytes[i] == b' ' {
                        i += 1;
                    }
                }
            }
            b'\r' | b'\n' => i += 1,
            b => {
                buf.push(b as char);
                i += 1;
            }
        }
    }
    normalize_opt_string(Some(buf))
}

fn inspect_rtf(path: &Path, raw: &[u8]) -> CoreResult<DocumentStructureInfo> {
    if !raw.starts_with(b"{\\rtf") {
        return Err(CoreError::ParseError(
            "不是有效的 RTF 文档 / Not a valid RTF document".into(),
        ));
    }
    let lossy = String::from_utf8_lossy(raw);
    let title = extract_rtf_info_field(&lossy, "title");
    let author = extract_rtf_info_field(&lossy, "author");

    // Count distinct tables (transitions into `\trowd`), page breaks (`\page`), comments, and `\pict`.
    let mut table_count = 0usize;
    let mut in_table = false;
    for line in lossy.split("\\par") {
        let has_row = line.contains("\\trowd");
        if has_row && !in_table {
            table_count += 1;
        }
        in_table = has_row;
    }

    let page_breaks = lossy.matches("\\page ").count()
        + lossy.matches("\\page\r").count()
        + lossy.matches("\\page\n").count()
        + lossy.matches("\\page\\").count();
    let comment_count = lossy.matches("{\\*\\annotation").count()
        + lossy.matches("{\\annotation").count();

    let mut image_hashes = Vec::new();
    let mut pict_cursor = lossy.as_ref();
    while let Some(pos) = pict_cursor.find("{\\pict") {
        if image_hashes.len() >= MAX_MEDIA_HASHES {
            break;
        }
        let tail = &pict_cursor[pos + 6..];
        let mut depth = 1i32;
        let mut end = tail.len();
        for (idx, b) in tail.bytes().enumerate() {
            if b == b'{' {
                depth += 1;
            } else if b == b'}' {
                depth -= 1;
                if depth == 0 {
                    end = idx;
                    break;
                }
            }
        }
        image_hashes.push(sha256_hex(&tail.as_bytes()[..end]));
        pict_cursor = &tail[end.min(tail.len())..];
    }
    image_hashes.sort();
    let image_count = image_hashes.len();

    let mut hyperlinks = Vec::new();
    let mut seen_links = HashSet::new();
    let mut h_cursor = lossy.as_ref();
    while let Some(pos) = h_cursor.find("HYPERLINK \"") {
        let tail = &h_cursor[pos + "HYPERLINK \"".len()..];
        if let Some(end) = tail.find('"') {
            push_unique_link(&mut hyperlinks, &mut seen_links, &tail[..end]);
            h_cursor = &tail[end + 1..];
        } else {
            break;
        }
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.rtf");
    let extracted_text =
        extract_document_bytes_with_options(file_name, raw, &DocumentExtractOptions::default())?
            .map(|d| d.text)
            .unwrap_or_default();
    let (word_count, char_count, line_count, paragraph_count) =
        compute_basic_text_metrics(&extracted_text);
    collect_plain_urls(&extracted_text, &mut hyperlinks, &mut seen_links);

    let mut headings = Vec::new();
    extract_heuristic_headings_from_text(&extracted_text, &mut headings);
    let page_count = if page_breaks > 0 {
        page_breaks + 1
    } else {
        estimate_pages_from_lines(line_count)
    };

    Ok(DocumentStructureInfo {
        path: clean_display_path(path),
        format: "rtf".to_string(),
        word_count,
        char_count,
        line_count,
        paragraph_count,
        page_count,
        table_count,
        image_count,
        comment_count,
        author,
        title,
        headings,
        hyperlinks,
        image_hashes,
    })
}

fn is_md_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.contains('-') || !trimmed.contains('|') {
        return false;
    }
    let cells: Vec<&str> = trimmed
        .trim_matches('|')
        .split('|')
        .map(str::trim)
        .collect();
    !cells.is_empty()
        && cells.iter().all(|cell| {
            !cell.is_empty()
                && cell.bytes().all(|b| matches!(b, b'-' | b':' | b' '))
                && cell.contains('-')
        })
}

fn parse_markdown_frontmatter(text: &str) -> (Option<String>, Option<String>, &str) {
    let rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    if !rest.starts_with("---\n") && !rest.starts_with("---\r\n") {
        return (None, None, text);
    }
    let after_open = if let Some(s) = rest.strip_prefix("---\r\n") {
        s
    } else {
        &rest[4..]
    };
    let mut author = None;
    let mut title = None;
    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim();
        offset += line.len();
        if trimmed == "---" || trimmed == "..." {
            return (author, title, &after_open[offset..]);
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().trim_matches(|c| c == '"' || c == '\'').trim();
            if !val.is_empty() {
                if key == "title" && title.is_none() {
                    title = Some(val.to_string());
                } else if key == "author" && author.is_none() {
                    author = Some(val.to_string());
                }
            }
        }
    }
    (None, None, text)
}

fn extract_markdown_links_and_images(
    line: &str,
    base_dir: Option<&Path>,
    links: &mut Vec<String>,
    seen_links: &mut HashSet<String>,
    image_hashes: &mut Vec<String>,
) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let is_img = bytes[i] == b'!' && i + 1 < bytes.len() && bytes[i + 1] == b'[';
        let is_link = bytes[i] == b'[';
        if is_img || is_link {
            let bracket_start = if is_img { i + 1 } else { i };
            if let Some(rel_close) = line[bracket_start + 1..].find(']') {
                let after_bracket = bracket_start + 1 + rel_close + 1;
                if line.as_bytes().get(after_bracket) == Some(&b'(') {
                    if let Some(rel_paren) = line[after_bracket + 1..].find(')') {
                        let raw_target = line[after_bracket + 1..after_bracket + 1 + rel_paren].trim();
                        let target = raw_target
                            .split_whitespace()
                            .next()
                            .unwrap_or("")
                            .trim_matches(|c| c == '<' || c == '>');
                        if !target.is_empty() {
                            if is_img {
                                if image_hashes.len() < MAX_MEDIA_HASHES {
                                    image_hashes.push(hash_markdown_image_ref(base_dir, target));
                                }
                            } else {
                                push_unique_link(links, seen_links, target);
                            }
                        }
                        i = after_bracket + 1 + rel_paren + 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }

    // Also catch HTML `<img src="...">` tags embedded inside Markdown.
    let mut cur = line;
    while let Some(pos) = cur.to_ascii_lowercase().find("<img") {
        let tail = &cur[pos..];
        if let Some((raw_tag, after)) = split_xml_tag(tail) {
            if let Some(src) = find_attr_ci(raw_tag, "src") {
                if !src.trim().is_empty() && image_hashes.len() < MAX_MEDIA_HASHES {
                    image_hashes.push(hash_markdown_image_ref(base_dir, src.trim()));
                }
            }
            cur = after;
        } else {
            break;
        }
    }

    collect_plain_urls(line, links, seen_links);
}

fn hash_markdown_image_ref(base_dir: Option<&Path>, target: &str) -> String {
    if !target.starts_with("http://")
        && !target.starts_with("https://")
        && !target.starts_with("data:")
        && !target.contains("..")
    {
        if let Some(dir) = base_dir {
            let candidate = dir.join(target);
            if candidate.is_file() {
                if let Ok(meta) = std::fs::metadata(&candidate) {
                    if meta.len() <= 16 * 1024 * 1024 {
                        if let Ok(bytes) = std::fs::read(&candidate) {
                            return sha256_hex(&bytes);
                        }
                    }
                }
            }
        }
    }
    sha256_hex(target.as_bytes())
}

fn inspect_markdown(path: &Path, raw: &[u8]) -> CoreResult<DocumentStructureInfo> {
    let decoded = decode_bytes(raw, None).0;
    let (author, title, body) = parse_markdown_frontmatter(&decoded);
    let normalized = body.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();

    let mut headings = Vec::new();
    let mut hyperlinks = Vec::new();
    let mut seen_links = HashSet::new();
    let mut image_hashes = Vec::new();
    let mut table_count = 0usize;
    let mut in_fence = false;
    let mut fence_marker = "";
    let mut in_table = false;
    let base_dir = path.parent();

    for (idx, &line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let marker = &trimmed[..3];
            if !in_fence {
                in_fence = true;
                fence_marker = marker;
                in_table = false;
                continue;
            } else if marker == fence_marker {
                in_fence = false;
                fence_marker = "";
                continue;
            }
        }
        if in_fence {
            continue;
        }

        // ATX heading (`# ` .. `###### `)
        if trimmed.starts_with('#') {
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes)
                && trimmed.as_bytes().get(hashes).is_some_and(|&b| b == b' ' || b == b'\t')
            {
                let htext = trimmed[hashes..].trim().trim_end_matches('#').trim();
                push_heading(&mut headings, hashes as u8, htext);
                in_table = false;
                continue;
            }
        }

        // Setext heading underline (`===` or `---`)
        if idx > 0
            && !trimmed.is_empty()
            && ((trimmed.bytes().all(|b| b == b'=') && trimmed.len() >= 3)
                || (trimmed.bytes().all(|b| b == b'-') && trimmed.len() >= 3))
        {
            let prev = lines[idx - 1].trim();
            if !prev.is_empty() && !prev.starts_with('#') && !prev.starts_with('|') {
                let level = if trimmed.starts_with('=') { 1 } else { 2 };
                push_heading(&mut headings, level, prev);
                in_table = false;
                continue;
            }
        }

        // GFM pipe table detection (header row followed by `| --- | --- |`)
        if !in_table
            && trimmed.contains('|')
            && lines.get(idx + 1).is_some_and(|next| is_md_table_separator(next))
        {
            table_count += 1;
            in_table = true;
        } else if in_table && !trimmed.contains('|') {
            in_table = false;
        }

        extract_markdown_links_and_images(
            line,
            base_dir,
            &mut hyperlinks,
            &mut seen_links,
            &mut image_hashes,
        );
    }

    let comment_count = normalized.matches("<!--").count();
    image_hashes.sort();
    let image_count = image_hashes.len();
    let (word_count, char_count, line_count, paragraph_count) =
        compute_basic_text_metrics(&normalized);
    let page_count = estimate_pages_from_lines(line_count);

    Ok(DocumentStructureInfo {
        path: clean_display_path(path),
        format: "md".to_string(),
        word_count,
        char_count,
        line_count,
        paragraph_count,
        page_count,
        table_count,
        image_count,
        comment_count,
        author,
        title,
        headings,
        hyperlinks,
        image_hashes,
    })
}

fn extract_heuristic_headings_from_text(text: &str, headings: &mut Vec<DocumentHeading>) {
    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.len() > 140 {
            continue;
        }
        if trimmed.starts_with('#') {
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
                push_heading(headings, hashes as u8, trimmed[hashes + 1..].trim());
                continue;
            }
        }
        if let Some(inner) = trimmed
            .strip_prefix("--- ")
            .and_then(|s| s.strip_suffix(" ---"))
        {
            let lower = inner.to_ascii_lowercase();
            if lower.starts_with("chapter ") || lower.starts_with("slide ") {
                push_heading(headings, 2, inner);
            }
        }
    }
}

fn inspect_fallback_extracted(
    path: &Path,
    raw: &[u8],
    format: &'static str,
) -> CoreResult<DocumentStructureInfo> {
    let text = if format == "txt" {
        decode_bytes(raw, None).0
    } else {
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("document");
        extract_document_bytes_with_options(file_name, raw, &DocumentExtractOptions::default())?
            .map(|d| d.text)
            .unwrap_or_default()
    };
    let (word_count, char_count, line_count, paragraph_count) = compute_basic_text_metrics(&text);
    let mut headings = Vec::new();
    extract_heuristic_headings_from_text(&text, &mut headings);
    let mut hyperlinks = Vec::new();
    let mut seen_links = HashSet::new();
    collect_plain_urls(&text, &mut hyperlinks, &mut seen_links);

    Ok(DocumentStructureInfo {
        path: clean_display_path(path),
        format: format.to_string(),
        word_count,
        char_count,
        line_count,
        paragraph_count,
        page_count: estimate_pages_from_lines(line_count),
        table_count: 0,
        image_count: 0,
        comment_count: 0,
        author: None,
        title: None,
        headings,
        hyperlinks,
        image_hashes: Vec::new(),
    })
}

/// Inspects a document at `path` and returns its structural metadata snapshot (word/char/line/
/// paragraph/page/table/image/comment counts, author/title, headings, hyperlinks, and media hashes).
pub fn inspect_document_structure(path: &str) -> CoreResult<DocumentStructureInfo> {
    let resolved = resolve_user_path(path)?;
    let format = detect_structure_format(&resolved)?;
    let raw = read_file_bounded(&resolved)?;

    match format {
        "docx" => inspect_docx(&resolved, &raw),
        "pptx" => inspect_pptx(&resolved, &raw),
        "ofd" => inspect_ofd(&resolved, &raw),
        "epub" => inspect_epub(&resolved, &raw),
        "pdf" => inspect_pdf(&resolved, &raw),
        "odt" | "odp" => inspect_odf(&resolved, &raw, format),
        "rtf" => inspect_rtf(&resolved, &raw),
        "md" => inspect_markdown(&resolved, &raw),
        other => inspect_fallback_extracted(&resolved, &raw, other),
    }
}

fn multiset_diff<T: Clone + Eq + std::hash::Hash>(left: &[T], right: &[T]) -> (Vec<T>, Vec<T>) {
    let mut left_counts: HashMap<&T, usize> = HashMap::new();
    for item in left {
        *left_counts.entry(item).or_insert(0) += 1;
    }
    let mut added = Vec::new();
    for item in right {
        if let Some(cnt) = left_counts.get_mut(item) {
            if *cnt > 0 {
                *cnt -= 1;
                continue;
            }
        }
        added.push(item.clone());
    }

    let mut right_counts: HashMap<&T, usize> = HashMap::new();
    for item in right {
        *right_counts.entry(item).or_insert(0) += 1;
    }
    let mut removed = Vec::new();
    for item in left {
        if let Some(cnt) = right_counts.get_mut(item) {
            if *cnt > 0 {
                *cnt -= 1;
                continue;
            }
        }
        removed.push(item.clone());
    }

    (added, removed)
}

fn metric_row(key: &str, left: impl Into<String>, right: impl Into<String>) -> DocumentMetricDiff {
    let left_value = left.into();
    let right_value = right.into();
    let changed = left_value != right_value;
    DocumentMetricDiff {
        key: key.to_string(),
        left_value,
        right_value,
        changed,
    }
}

/// Inspects two documents and produces a complete structural metadata comparison detailing metric
/// deltas alongside added/removed headings, hyperlinks, and embedded media digests.
pub fn compare_document_structures(
    left_path: &str,
    right_path: &str,
) -> CoreResult<DocumentStructureCompare> {
    let left = inspect_document_structure(left_path)?;
    let right = inspect_document_structure(right_path)?;

    let metrics = vec![
        metric_row("format", &left.format, &right.format),
        metric_row(
            "title",
            left.title.as_deref().unwrap_or(""),
            right.title.as_deref().unwrap_or(""),
        ),
        metric_row(
            "author",
            left.author.as_deref().unwrap_or(""),
            right.author.as_deref().unwrap_or(""),
        ),
        metric_row(
            "pageCount",
            left.page_count.to_string(),
            right.page_count.to_string(),
        ),
        metric_row(
            "wordCount",
            left.word_count.to_string(),
            right.word_count.to_string(),
        ),
        metric_row(
            "charCount",
            left.char_count.to_string(),
            right.char_count.to_string(),
        ),
        metric_row(
            "lineCount",
            left.line_count.to_string(),
            right.line_count.to_string(),
        ),
        metric_row(
            "paragraphCount",
            left.paragraph_count.to_string(),
            right.paragraph_count.to_string(),
        ),
        metric_row(
            "headingCount",
            left.headings.len().to_string(),
            right.headings.len().to_string(),
        ),
        metric_row(
            "tableCount",
            left.table_count.to_string(),
            right.table_count.to_string(),
        ),
        metric_row(
            "imageCount",
            left.image_count.to_string(),
            right.image_count.to_string(),
        ),
        metric_row(
            "hyperlinkCount",
            left.hyperlinks.len().to_string(),
            right.hyperlinks.len().to_string(),
        ),
        metric_row(
            "commentCount",
            left.comment_count.to_string(),
            right.comment_count.to_string(),
        ),
    ];

    let (added_headings, removed_headings) = multiset_diff(&left.headings, &right.headings);
    let (added_links, removed_links) = multiset_diff(&left.hyperlinks, &right.hyperlinks);
    let (added_images, removed_images) = multiset_diff(&left.image_hashes, &right.image_hashes);

    // Keep deterministic ordering on unique hash diffs.
    let mut sorted_added_imgs = added_images;
    let mut sorted_removed_imgs = removed_images;
    sorted_added_imgs.sort();
    sorted_removed_imgs.sort();

    // Ensure metric lookup keys stay unique (defensive invariant).
    let _unique_keys: BTreeMap<&str, bool> = metrics
        .iter()
        .map(|m| (m.key.as_str(), m.changed))
        .collect();

    Ok(DocumentStructureCompare {
        left,
        right,
        metrics,
        added_headings,
        removed_headings,
        added_links,
        removed_links,
        added_images: sorted_added_imgs,
        removed_images: sorted_removed_imgs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    fn build_zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cur = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut cur);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            for (name, body) in entries {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(body).unwrap();
            }
            zw.finish().unwrap();
        }
        cur.into_inner()
    }

    fn metric_by_key<'a>(
        cmp: &'a DocumentStructureCompare,
        key: &str,
    ) -> &'a DocumentMetricDiff {
        cmp.metrics
            .iter()
            .find(|m| m.key == key)
            .unwrap_or_else(|| panic!("missing metric {key}"))
    }

    #[test]
    fn compares_docx_structures_with_core_props_headings_tables_links_comments_and_media() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_struct_docx_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        let img_logo = b"\x89PNG\r\n\x1a\nFAKE_LOGO_V1";
        let img_chart = b"\x89PNG\r\n\x1a\nFAKE_CHART_V2";
        let logo_hash = sha256_hex(img_logo);
        let chart_hash = sha256_hex(img_chart);

        let left_docx = tmp.join("contract_v1.docx");
        std::fs::write(
            &left_docx,
            build_zip_bytes(&[
                (
                    "docProps/core.xml",
                    br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Supply Agreement v1</dc:title><dc:creator>Alice Chen</dc:creator></cp:coreProperties>"#,
                ),
                (
                    "docProps/app.xml",
                    br#"<Properties><Pages>3</Pages></Properties>"#,
                ),
                (
                    "word/_rels/document.xml.rels",
                    br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://fwpt.cn/terms" TargetMode="External"/></Relationships>"#,
                ),
                (
                    "word/document.xml",
                    br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                      <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>1. Overview</w:t></w:r></w:p>
                      <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>1.1 Legacy Pricing</w:t></w:r></w:p>
                      <w:p><w:r><w:t>See terms at </w:t></w:r><w:hyperlink r:id="rId5"><w:r><w:t>portal</w:t></w:r></w:hyperlink></w:p>
                      <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    </w:body></w:document>"#,
                ),
                (
                    "word/comments.xml",
                    br#"<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:comment w:id="1"><w:p><w:r><w:t>Check clause</w:t></w:r></w:p></w:comment></w:comments>"#,
                ),
                ("word/media/image1.png", img_logo),
            ]),
        )
        .unwrap();

        let right_docx = tmp.join("contract_v2.docx");
        std::fs::write(
            &right_docx,
            build_zip_bytes(&[
                (
                    "docProps/core.xml",
                    br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Supply Agreement v2</dc:title><dc:creator>Bob Li</dc:creator></cp:coreProperties>"#,
                ),
                (
                    "docProps/app.xml",
                    br#"<Properties><Pages>4</Pages></Properties>"#,
                ),
                (
                    "word/_rels/document.xml.rels",
                    br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                      <Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://fwpt.cn/terms" TargetMode="External"/>
                      <Relationship Id="rId6" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://fwpt.cn/sla" TargetMode="External"/>
                    </Relationships>"#,
                ),
                (
                    "word/document.xml",
                    br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                      <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>1. Overview</w:t></w:r></w:p>
                      <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>1.2 Revised SLA</w:t></w:r></w:p>
                      <w:p><w:hyperlink r:id="rId5"><w:r><w:t>terms</w:t></w:r></w:hyperlink><w:r><w:t> and </w:t></w:r><w:hyperlink r:id="rId6"><w:r><w:t>sla</w:t></w:r></w:hyperlink></w:p>
                      <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                      <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Schedule</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    </w:body></w:document>"#,
                ),
                (
                    "word/comments.xml",
                    br#"<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
                      <w:comment w:id="1"><w:p><w:r><w:t>Check clause</w:t></w:r></w:p></w:comment>
                      <w:comment w:id="2"><w:p><w:r><w:t>Signed off</w:t></w:r></w:p></w:comment>
                    </w:comments>"#,
                ),
                ("word/media/image1.png", img_logo),
                ("word/media/image2.png", img_chart),
            ]),
        )
        .unwrap();

        let cmp = compare_document_structures(
            left_docx.to_str().unwrap(),
            right_docx.to_str().unwrap(),
        )
        .unwrap();

        assert_eq!(cmp.left.format, "docx");
        assert_eq!(cmp.right.format, "docx");
        assert_eq!(cmp.left.author.as_deref(), Some("Alice Chen"));
        assert_eq!(cmp.right.author.as_deref(), Some("Bob Li"));
        assert_eq!(cmp.left.title.as_deref(), Some("Supply Agreement v1"));
        assert_eq!(cmp.right.title.as_deref(), Some("Supply Agreement v2"));
        assert_eq!(cmp.left.page_count, 3);
        assert_eq!(cmp.right.page_count, 4);
        assert_eq!(cmp.left.table_count, 1);
        assert_eq!(cmp.right.table_count, 2);
        assert_eq!(cmp.left.comment_count, 1);
        assert_eq!(cmp.right.comment_count, 2);
        assert_eq!(cmp.left.image_count, 1);
        assert_eq!(cmp.right.image_count, 2);
        assert_eq!(cmp.left.image_hashes, vec![logo_hash]);

        assert!(metric_by_key(&cmp, "title").changed);
        assert!(metric_by_key(&cmp, "author").changed);
        assert!(metric_by_key(&cmp, "tableCount").changed);
        assert!(metric_by_key(&cmp, "commentCount").changed);
        assert!(!metric_by_key(&cmp, "format").changed);

        assert_eq!(
            cmp.added_headings,
            vec![DocumentHeading {
                level: 2,
                text: "1.2 Revised SLA".into()
            }]
        );
        assert_eq!(
            cmp.removed_headings,
            vec![DocumentHeading {
                level: 2,
                text: "1.1 Legacy Pricing".into()
            }]
        );
        assert_eq!(cmp.added_links, vec!["https://fwpt.cn/sla".to_string()]);
        assert!(cmp.removed_links.is_empty());
        assert_eq!(cmp.added_images, vec![chart_hash]);
        assert!(cmp.removed_images.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compares_markdown_documents_with_frontmatter_headings_tables_links_and_images() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_struct_md_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        let md_left = tmp.join("spec_v1.md");
        let md_right = tmp.join("spec_v2.md");

        std::fs::write(
            &md_left,
            "---\ntitle: Release Guide\nauthor: Docs Team\n---\n\n\
             # Release Guide\n\n\
             ## Quick Start\n\n\
             Visit [Portal](https://fwpt.cn/cleardiff) for details.\n\n\
             ![Banner](banner-v1.png)\n\n\
             | Field | Type |\n\
             | --- | --- |\n\
             | id | string |\n\n\
             <!-- draft note -->\n",
        )
        .unwrap();

        std::fs::write(
            &md_right,
            "---\ntitle: Release Guide v2\nauthor: Docs Team\n---\n\n\
             # Release Guide\n\n\
             ## Quick Start\n\n\
             ### Security Audit\n\n\
             Visit [Portal](https://fwpt.cn/cleardiff) and [Changelog](https://fwpt.cn/cleardiff-changelog.html).\n\n\
             ![Banner](banner-v2.png)\n\n\
             | Field | Type |\n\
             | --- | --- |\n\
             | id | string |\n\n\
             ```bash\n# not a heading inside code fence\n```\n",
        )
        .unwrap();

        let cmp = compare_document_structures(
            md_left.to_str().unwrap(),
            md_right.to_str().unwrap(),
        )
        .unwrap();

        assert_eq!(cmp.left.format, "md");
        assert_eq!(cmp.left.title.as_deref(), Some("Release Guide"));
        assert_eq!(cmp.right.title.as_deref(), Some("Release Guide v2"));
        assert_eq!(cmp.left.author.as_deref(), Some("Docs Team"));
        assert_eq!(cmp.left.table_count, 1);
        assert_eq!(cmp.right.table_count, 1);
        assert_eq!(cmp.left.comment_count, 1);
        assert_eq!(cmp.right.comment_count, 0);
        assert_eq!(cmp.left.image_count, 1);
        assert_eq!(cmp.right.image_count, 1);

        // Code fence `# not a heading` must NOT be counted as a heading!
        assert_eq!(cmp.right.headings.len(), 3);
        assert_eq!(
            cmp.added_headings,
            vec![DocumentHeading {
                level: 3,
                text: "Security Audit".into()
            }]
        );
        assert!(cmp.removed_headings.is_empty());
        assert_eq!(
            cmp.added_links,
            vec!["https://fwpt.cn/cleardiff-changelog.html".to_string()]
        );
        assert_eq!(cmp.added_images.len(), 1);
        assert_eq!(cmp.removed_images.len(), 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn inspects_and_compares_ofd_epub_pptx_odt_rtf_and_pdf_structures() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_struct_multi_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. OFD (2 pages + outlines + DocInfo)
        let ofd_path = tmp.join("voucher.ofd");
        std::fs::write(
            &ofd_path,
            build_zip_bytes(&[
                (
                    "OFD.xml",
                    r#"<ofd:OFD xmlns:ofd="http://www.ofdspec.org/2016"><ofd:DocBody><ofd:DocInfo><ofd:Title>电子凭证</ofd:Title><ofd:Author>财务部</ofd:Author></ofd:DocInfo><ofd:DocRoot>Doc_0/Document.xml</ofd:DocRoot></ofd:DocBody></ofd:OFD>"#.as_bytes(),
                ),
                (
                    "Doc_0/Document.xml",
                    r#"<ofd:Document><ofd:Outlines><ofd:OutlineElem Title="封面摘要"/></ofd:Outlines><ofd:Pages><ofd:Page ID="1" BaseLoc="Pages/Page_0/Content.xml"/><ofd:Page ID="2" BaseLoc="Pages/Page_1/Content.xml"/></ofd:Pages></ofd:Document>"#.as_bytes(),
                ),
                (
                    "Doc_0/Pages/Page_0/Content.xml",
                    r#"<ofd:Page><ofd:Content><ofd:Layer><ofd:TextObject><ofd:TextCode X="10" Y="20">第一页正文 https://fwpt.cn/verify</ofd:TextCode></ofd:TextObject><ofd:ImageObject ID="9"/></ofd:Layer></ofd:Content></ofd:Page>"#.as_bytes(),
                ),
                (
                    "Doc_0/Pages/Page_1/Content.xml",
                    r#"<ofd:Page><ofd:Content><ofd:Layer><ofd:TextObject><ofd:TextCode X="10" Y="20">第二页明细</ofd:TextCode></ofd:TextObject></ofd:Layer></ofd:Content></ofd:Page>"#.as_bytes(),
                ),
            ]),
        )
        .unwrap();

        let ofd_info = inspect_document_structure(ofd_path.to_str().unwrap()).unwrap();
        assert_eq!(ofd_info.format, "ofd");
        assert_eq!(ofd_info.page_count, 2);
        assert_eq!(ofd_info.title.as_deref(), Some("电子凭证"));
        assert_eq!(ofd_info.author.as_deref(), Some("财务部"));
        assert_eq!(ofd_info.image_count, 1);
        assert!(ofd_info.word_count >= 6);
        assert!(ofd_info
            .headings
            .iter()
            .any(|h| h.level == 1 && h.text == "封面摘要"));
        assert!(ofd_info
            .hyperlinks
            .iter()
            .any(|u| u == "https://fwpt.cn/verify"));

        // 2. EPUB (2 chapters + headings + links + embedded image)
        let epub_path = tmp.join("handbook.epub");
        let epub_img = b"FAKE_EPUB_COVER_PNG";
        std::fs::write(
            &epub_path,
            build_zip_bytes(&[
                (
                    "META-INF/container.xml",
                    br#"<container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#,
                ),
                (
                    "OEBPS/content.opf",
                    br#"<package><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Engineering Handbook</dc:title><dc:creator>Editorial Board</dc:creator></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="ch2.xhtml" media-type="application/xhtml+xml"/><item id="img1" href="cover.png" media-type="image/png"/></manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#,
                ),
                (
                    "OEBPS/ch1.xhtml",
                    br#"<html><body><h1>Chapter One</h1><p>Welcome to <a href="https://fwpt.cn/docs">documentation</a>.</p></body></html>"#,
                ),
                (
                    "OEBPS/ch2.xhtml",
                    br#"<html><body><h2>Chapter Two</h2><table><tr><td>A</td><td>B</td></tr></table><p>Appendix notes.</p></body></html>"#,
                ),
                ("OEBPS/cover.png", epub_img),
            ]),
        )
        .unwrap();

        let epub_info = inspect_document_structure(epub_path.to_str().unwrap()).unwrap();
        assert_eq!(epub_info.format, "epub");
        assert_eq!(epub_info.page_count, 2);
        assert_eq!(epub_info.title.as_deref(), Some("Engineering Handbook"));
        assert_eq!(epub_info.author.as_deref(), Some("Editorial Board"));
        assert_eq!(epub_info.table_count, 1);
        assert_eq!(epub_info.image_count, 1);
        assert_eq!(epub_info.image_hashes, vec![sha256_hex(epub_img)]);
        assert_eq!(epub_info.headings.len(), 2);
        assert_eq!(epub_info.headings[0].level, 1);
        assert_eq!(epub_info.headings[1].level, 2);
        assert_eq!(epub_info.hyperlinks, vec!["https://fwpt.cn/docs".to_string()]);

        // Cross-format comparison OFD vs EPUB works seamlessly!
        let cross = compare_document_structures(
            ofd_path.to_str().unwrap(),
            epub_path.to_str().unwrap(),
        )
        .unwrap();
        assert!(metric_by_key(&cross, "format").changed);
        assert!(!cross.added_headings.is_empty());
        assert!(!cross.removed_headings.is_empty());

        // 3. PPTX, ODT, RTF, PDF smoke checks
        let pptx_path = tmp.join("roadmap.pptx");
        std::fs::write(
            &pptx_path,
            build_zip_bytes(&[
                (
                    "docProps/core.xml",
                    br#"<cp:coreProperties xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Q1 Roadmap</dc:title><dc:creator>PM</dc:creator></cp:coreProperties>"#,
                ),
                (
                    "ppt/slides/slide1.xml",
                    br#"<p:sld><p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><a:p><a:r><a:t>Executive Summary</a:t></a:r></a:p></p:sp><a:tbl><a:tr><a:tc><a:p><a:r><a:t>OKR</a:t></a:r></a:p></a:tc></a:tr></a:tbl></p:sld>"#,
                ),
                ("ppt/media/slide_img.png", b"SLIDE_MEDIA_1"),
            ]),
        )
        .unwrap();
        let pptx_info = inspect_document_structure(pptx_path.to_str().unwrap()).unwrap();
        assert_eq!(pptx_info.format, "pptx");
        assert_eq!(pptx_info.page_count, 1);
        assert_eq!(pptx_info.table_count, 1);
        assert_eq!(pptx_info.image_count, 1);
        assert_eq!(pptx_info.title.as_deref(), Some("Q1 Roadmap"));

        let odt_path = tmp.join("policy.odt");
        std::fs::write(
            &odt_path,
            build_zip_bytes(&[
                (
                    "meta.xml",
                    br#"<office:document-meta xmlns:dc="http://purl.org/dc/elements/1.1/"><office:meta><dc:title>Policy</dc:title><dc:creator>Admin</dc:creator></office:meta></office:document-meta>"#,
                ),
                (
                    "content.xml",
                    br#"<office:document-content xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:xlink="http://www.w3.org/1999/xlink"><office:body><text:h text:outline-level="1">Data Governance</text:h><text:p>Read <text:a xlink:href="https://fwpt.cn/privacy">policy</text:a></text:p><table:table><table:table-row><table:table-cell><text:p>Rule</text:p></table:table-cell></table:table-row></table:table></office:body></office:document-content>"#,
                ),
            ]),
        )
        .unwrap();
        let odt_info = inspect_document_structure(odt_path.to_str().unwrap()).unwrap();
        assert_eq!(odt_info.format, "odt");
        assert_eq!(odt_info.table_count, 1);
        assert_eq!(odt_info.headings.len(), 1);
        assert_eq!(odt_info.hyperlinks, vec!["https://fwpt.cn/privacy".to_string()]);

        let rtf_path = tmp.join("brief.rtf");
        std::fs::write(
            &rtf_path,
            br#"{\rtf1\ansi{\info{\title Legal Brief}{\author Counsel}}See https://fwpt.cn/brief for clause details.\par Second paragraph.}"#,
        )
        .unwrap();
        let rtf_info = inspect_document_structure(rtf_path.to_str().unwrap()).unwrap();
        assert_eq!(rtf_info.format, "rtf");
        assert_eq!(rtf_info.title.as_deref(), Some("Legal Brief"));
        assert_eq!(rtf_info.author.as_deref(), Some("Counsel"));
        assert_eq!(rtf_info.hyperlinks, vec!["https://fwpt.cn/brief".to_string()]);

        // 4. Synthetic PDF with /Info Title/Author + text + URL
        let mut pdf = PdfDocument::with_version("1.5");
        let pages_id = pdf.new_object_id();
        let mut font = Dictionary::new();
        font.set("Type", "Font");
        font.set("Subtype", "Type1");
        font.set("BaseFont", "Helvetica");
        let font_id = pdf.add_object(font);
        let mut font_res = Dictionary::new();
        font_res.set("F1", font_id);
        let mut res = Dictionary::new();
        res.set("Font", font_res);
        let content_id = pdf.add_object(lopdf::Stream::new(
            Dictionary::new(),
            b"BT /F1 12 Tf 72 720 Td (Visit https://fwpt.cn/pdf-test now) Tj ET".to_vec(),
        ));
        let mut page = Dictionary::new();
        page.set("Type", "Page");
        page.set("Parent", pages_id);
        page.set("MediaBox", vec![0.into(), 0.into(), 612.into(), 792.into()]);
        page.set("Contents", content_id);
        page.set("Resources", res);
        let p1 = pdf.add_object(page);
        let mut pages = Dictionary::new();
        pages.set("Type", "Pages");
        pages.set("Kids", vec![p1.into()]);
        pages.set("Count", 1);
        pdf.objects.insert(pages_id, Object::Dictionary(pages));
        let mut catalog = Dictionary::new();
        catalog.set("Type", "Catalog");
        catalog.set("Pages", pages_id);
        let cat_id = pdf.add_object(catalog);
        pdf.trailer.set("Root", cat_id);
        let mut info_dict = Dictionary::new();
        info_dict.set("Title", Object::string_literal("Quarterly PDF Report"));
        info_dict.set("Author", Object::string_literal("Finance Desk"));
        let info_id = pdf.add_object(info_dict);
        pdf.trailer.set("Info", info_id);
        let pdf_path = tmp.join("quarterly.pdf");
        let mut pdf_bytes = Vec::new();
        pdf.save_to(&mut pdf_bytes).unwrap();
        std::fs::write(&pdf_path, &pdf_bytes).unwrap();

        let pdf_info = inspect_document_structure(pdf_path.to_str().unwrap()).unwrap();
        assert_eq!(pdf_info.format, "pdf");
        assert_eq!(pdf_info.page_count, 1);
        assert_eq!(pdf_info.title.as_deref(), Some("Quarterly PDF Report"));
        assert_eq!(pdf_info.author.as_deref(), Some("Finance Desk"));
        assert!(pdf_info.word_count >= 4);
        assert!(pdf_info
            .hyperlinks
            .iter()
            .any(|u| u == "https://fwpt.cn/pdf-test"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
