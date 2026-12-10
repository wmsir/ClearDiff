//! Body-text extraction for office documents and PDFs.
//!
//! Comparison uses the extracted plain text. Pictures, layout, headers, and footers stay out of
//! the diff, and the original package is never overwritten with that plain text.

use std::io::{Cursor, Read};
use std::path::Path;

use encoding_rs::{Encoding, GB18030, UTF_8, WINDOWS_1252};
use zip::ZipArchive;

use crate::{CoreError, CoreResult};

const MAX_ZIP_ENTRIES: usize = 20_000;
const MAX_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_TOTAL_XML_BYTES: u64 = 64 * 1024 * 1024;
const MAX_EXTRACTED_CHARS: usize = 8_000_000;

#[derive(Debug, Clone)]
pub struct ExtractedDocument {
    pub format_id: &'static str,
    pub note: String,
    pub text: String,
}

/// Returns `docx`, `odt`, `pptx`, `odp`, `rtf`, or `pdf` when the path should open as extracted text.
pub fn document_format_of_path(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?;
    document_format_of_name(name)
}

pub fn document_format_of_name(name: &str) -> Option<&'static str> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let ext = base.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "docx" | "docm" | "dotx" | "dotm" => Some("docx"),
        "odt" | "ott" => Some("odt"),
        "pptx" | "pptm" | "potx" => Some("pptx"),
        "odp" | "otp" => Some("odp"),
        "rtf" => Some("rtf"),
        "pdf" => Some("pdf"),
        _ => None,
    }
}

/// Extracts comparable body text. `Ok(None)` means the file name is not a document format.
pub fn extract_document_bytes(file_name: &str, raw: &[u8]) -> CoreResult<Option<ExtractedDocument>> {
    let Some(format_id) = document_format_of_name(file_name) else {
        return Ok(None);
    };
    let text = match format_id {
        "docx" => extract_ooxml_package(raw, "word/document.xml", false)?,
        "pptx" => extract_ooxml_package(raw, "", true)?,
        "odt" | "odp" => extract_odf_package(raw)?,
        "rtf" => extract_rtf(raw)?,
        "pdf" => extract_pdf(raw)?,
        _ => {
            return Err(CoreError::Internal(format!(
                "unhandled document format {format_id}"
            )))
        }
    };
    Ok(Some(finish_text(format_id, text)))
}

fn finish_text(format_id: &'static str, raw: String) -> ExtractedDocument {
    let mut text = normalize_extracted(&raw);
    if text.chars().count() > MAX_EXTRACTED_CHARS {
        text = text.chars().take(MAX_EXTRACTED_CHARS).collect();
        text.push_str(
            "\n\n[截断：提取文本超过 800 万字符 / truncated at 8,000,000 characters]",
        );
    }
    ExtractedDocument {
        format_id,
        note: note_for(format_id),
        text,
    }
}

fn note_for(format_id: &str) -> String {
    match format_id {
        "docx" => "Word 正文（已按接受全部修订处理，不含页眉页脚与图片） / Word body with revisions accepted; headers, footers, and images are not included".into(),
        "pptx" => "演示文稿幻灯片正文（不含图片与版式） / Slide text only; pictures and layout are not included".into(),
        "odt" => "ODT 正文（不含图片） / ODT body text; images are not included".into(),
        "odp" => "ODP 幻灯片正文（不含图片） / ODP slide text; images are not included".into(),
        "rtf" => "RTF 正文（不含图片与页眉页脚） / RTF body text; images and headers are not included".into(),
        "pdf" => "PDF 文本层（不含图片与版式；扫描件、加密文件和部分中文编码可能无法提取） / PDF text layer; scans, encrypted files, and some CJK encodings may not extract".into(),
        _ => "文档正文提取 / Extracted document text".into(),
    }
}

fn normalize_extracted(text: &str) -> String {
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(unified.len());
    let mut blank_run = 0u32;
    for line in unified.split('\n') {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run <= 2 {
                out.push('\n');
            }
            continue;
        }
        blank_run = 0;
        out.push_str(trimmed);
        out.push('\n');
    }
    out.trim().to_string()
}

fn extract_ooxml_package(raw: &[u8], single: &str, slides: bool) -> CoreResult<String> {
    let mut archive = open_zip(raw)?;
    let mut total_xml_bytes = 0u64;
    if slides {
        let mut slide_entries: Vec<(u32, usize, String)> = Vec::new();
        for i in 0..archive.len() {
            let Some(raw_name) = archive.name_for_index(i) else {
                continue;
            };
            let name = raw_name.replace('\\', "/");
            let Some(idx) = slide_index(&name) else {
                continue;
            };
            slide_entries.push((idx, i, name));
        }
        if slide_entries.is_empty() {
            return Err(CoreError::ParseError(
                "演示文稿中没有幻灯片正文 / Presentation has no slide text".into(),
            ));
        }
        slide_entries.sort_by_key(|(idx, _, _)| *idx);
        let mut out = String::new();
        let mut total_chars = 0usize;
        for (_, zip_idx, name) in slide_entries {
            let remaining = MAX_TOTAL_XML_BYTES.saturating_sub(total_xml_bytes);
            let mut file = archive.by_index(zip_idx).map_err(zip_err)?;
            let bytes = read_limited(&mut file, &name, remaining)?;
            total_xml_bytes = total_xml_bytes.saturating_add(bytes.len() as u64);
            let xml = String::from_utf8_lossy(&bytes);
            let slide_text = normalize_extracted(&extract_ooxml(&xml));
            if !slide_text.is_empty() {
                if !out.is_empty() {
                    out.push('\n');
                    total_chars += 1;
                }
                total_chars = total_chars.saturating_add(slide_text.chars().count());
                out.push_str(&slide_text);
                if total_chars > MAX_EXTRACTED_CHARS {
                    break;
                }
            }
        }
        return Ok(out);
    }
    let xml = read_zip_named(&mut archive, single, &mut total_xml_bytes)?.ok_or_else(|| {
        CoreError::ParseError(format!(
            "压缩包中缺少 {single} / Office package is missing {single}"
        ))
    })?;
    Ok(extract_ooxml(&String::from_utf8_lossy(&xml)))
}

fn extract_odf_package(raw: &[u8]) -> CoreResult<String> {
    let mut archive = open_zip(raw)?;
    let mut total_xml_bytes = 0u64;
    let xml = read_zip_named(&mut archive, "content.xml", &mut total_xml_bytes)?.ok_or_else(|| {
        CoreError::ParseError("ODF 压缩包中缺少 content.xml / ODF package is missing content.xml".into())
    })?;
    Ok(extract_odf(&String::from_utf8_lossy(&xml)))
}

fn slide_index(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let rest = lower.strip_prefix("ppt/slides/slide")?;
    let num = rest.strip_suffix(".xml")?;
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    num.parse().ok()
}

fn open_zip(raw: &[u8]) -> CoreResult<ZipArchive<Cursor<&[u8]>>> {
    let archive = ZipArchive::new(Cursor::new(raw)).map_err(zip_err)?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(CoreError::InvalidInput(format!(
            "文档压缩包条目数超过安全上限 {MAX_ZIP_ENTRIES} / Document package has too many entries"
        )));
    }
    Ok(archive)
}

fn zip_err(err: zip::result::ZipError) -> CoreError {
    CoreError::ParseError(format!(
        "无法读取文档压缩包 / Cannot read document package: {err}"
    ))
}

fn read_zip_named(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    want: &str,
    total_xml_bytes: &mut u64,
) -> CoreResult<Option<Vec<u8>>> {
    let mut matched: Option<(usize, String)> = None;
    for i in 0..archive.len() {
        let Some(raw_name) = archive.name_for_index(i) else {
            continue;
        };
        let name = raw_name.replace('\\', "/");
        if name.eq_ignore_ascii_case(want) {
            matched = Some((i, name));
            break;
        }
    }
    let Some((idx, name)) = matched else {
        return Ok(None);
    };
    let remaining = MAX_TOTAL_XML_BYTES.saturating_sub(*total_xml_bytes);
    let mut file = archive.by_index(idx).map_err(zip_err)?;
    let bytes = read_limited(&mut file, &name, remaining)?;
    *total_xml_bytes = total_xml_bytes.saturating_add(bytes.len() as u64);
    Ok(Some(bytes))
}

fn read_limited<R: Read>(reader: &mut R, label: &str, remaining_total: u64) -> CoreResult<Vec<u8>> {
    let limit = MAX_ENTRY_BYTES.min(remaining_total);
    let mut limited = reader.take(limit.saturating_add(1));
    let mut buf = Vec::new();
    limited.read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_ENTRY_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "文档内部文件超过 32MB: {label} / Document entry exceeds 32MB: {label}"
        )));
    }
    if buf.len() as u64 > remaining_total {
        return Err(CoreError::FileTooLarge(format!(
            "文档解压后 XML 总大小超过 64MB 安全上限 ({label}) / Total decompressed XML exceeds 64MB limit ({label})"
        )));
    }
    Ok(buf)
}

struct Tag<'a> {
    raw: &'a str,
    local: &'a str,
    closing: bool,
    self_closing: bool,
}

fn split_tag(rest: &str) -> Option<(&str, &str)> {
    let bytes = rest.as_bytes();
    if !bytes.starts_with(b"<") {
        return None;
    }
    let mut quote = 0u8;
    let mut i = 1;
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

fn local_name(tag_body: &str) -> &str {
    let name = tag_body.split_whitespace().next().unwrap_or(tag_body);
    let name = name.trim_start_matches('/').trim_end_matches('/');
    name.rsplit(':').next().unwrap_or(name)
}

fn parse_tag(raw: &str) -> Tag<'_> {
    let trimmed = raw.trim();
    let closing = trimmed.starts_with('/');
    let self_closing = trimmed.ends_with('/');
    Tag {
        raw,
        local: local_name(trimmed),
        closing,
        self_closing,
    }
}

fn xml_unescape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let window = &rest.as_bytes()[..rest.len().min(16)];
        let Some(end) = window.iter().position(|&b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        if let Some(ch) = decode_entity(ent) {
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

fn decode_entity(ent: &str) -> Option<char> {
    if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
        return u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
    }
    if let Some(dec) = ent.strip_prefix('#') {
        return dec.parse::<u32>().ok().and_then(char::from_u32);
    }
    match ent {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
}

fn attr_u32(tag: &str, key: &str) -> Option<u32> {
    let keys = [format!("{key}=\""), format!("{key}='")];
    for probe in keys {
        let Some(pos) = tag.find(&probe) else {
            continue;
        };
        let after = &tag[pos + probe.len()..];
        let quote = probe.as_bytes().last().copied().unwrap_or(b'"');
        let end = after.find(quote as char)?;
        return after[..end].parse().ok();
    }
    None
}

/// WordprocessingML / DrawingML body text. Deletions and `mc:Fallback` blocks are dropped; insertions are kept.
#[allow(clippy::cognitive_complexity)]
fn extract_ooxml(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml.trim_start_matches('\u{feff}');
    let mut del_depth = 0i32;
    let mut fallback_depth = 0i32;
    let mut cell_depth = 0i32;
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
        let Some((raw, after)) = split_tag(rest) else {
            break;
        };
        rest = after;
        if raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }
        let tag = parse_tag(raw);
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
        if tag.local == "tc" || tag.local == "table-cell" {
            if tag.closing {
                cell_depth = (cell_depth - 1).max(0);
                if del_depth == 0 && fallback_depth == 0 {
                    pop_trailing_spaces(&mut out);
                    out.push('\t');
                }
            } else if !tag.self_closing {
                cell_depth += 1;
            }
            continue;
        }
        if del_depth > 0 || fallback_depth > 0 {
            continue;
        }
        if tag.closing && (tag.local == "tr" || tag.local == "table-row") {
            pop_trailing_spaces(&mut out);
            out.push('\n');
            continue;
        }
        if tag.closing && (tag.local == "p" || tag.local == "h") {
            out.push(if cell_depth > 0 { ' ' } else { '\n' });
            continue;
        }
        if !tag.closing && (tag.local == "tab" || tag.local == "br" || tag.local == "cr") {
            out.push(if tag.local == "tab" { '\t' } else { '\n' });
            continue;
        }
        if !tag.closing && tag.local == "t" && !tag.self_closing {
            let (inner, next) = take_until_close_t(rest);
            rest = next;
            out.push_str(&plain_inner(inner));
        }
    }
    out
}

fn take_until_close_t(rest: &str) -> (&str, &str) {
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i..].starts_with(b"<![CDATA[") {
            if let Some(end) = rest[i + 9..].find("]]>") {
                i = i + 9 + end + 3;
                continue;
            }
            return (rest, "");
        }
        if bytes[i] == b'<' && bytes[i + 1] == b'/' {
            if let Some((raw, after)) = split_tag(&rest[i..]) {
                if local_name(raw.trim().trim_start_matches('/')) == "t" {
                    return (&rest[..i], after);
                }
            }
        }
        i += 1;
    }
    (rest, "")
}

fn pop_trailing_spaces(out: &mut String) {
    while out.ends_with(' ') {
        out.pop();
    }
}

fn plain_inner(inner: &str) -> String {
    let mut rest = inner.trim_matches('\u{feff}');
    if !rest.contains("<![CDATA[") {
        return xml_unescape(rest);
    }
    let mut out = String::with_capacity(rest.len());
    while let Some(start) = rest.find("<![CDATA[") {
        if start > 0 {
            out.push_str(&xml_unescape(&rest[..start]));
        }
        let after_open = &rest[start + 9..];
        if let Some(end) = after_open.find("]]>") {
            out.push_str(&after_open[..end]);
            rest = &after_open[end + 3..];
        } else {
            out.push_str(after_open);
            rest = "";
            break;
        }
    }
    if !rest.is_empty() {
        out.push_str(&xml_unescape(rest));
    }
    out
}

#[allow(clippy::cognitive_complexity)]
fn extract_odf(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml.trim_start_matches('\u{feff}');
    let mut block_depth = 0i32;
    let mut del_depth = 0i32;
    let mut cell_depth = 0i32;
    while !rest.is_empty() {
        if rest.starts_with("<!--") {
            if let Some(end) = rest.find("-->") {
                rest = &rest[end + 3..];
                continue;
            }
            break;
        }
        if rest.starts_with("<![CDATA[") {
            let after_open = &rest[9..];
            if let Some(end) = after_open.find("]]>") {
                if block_depth > 0 && del_depth == 0 {
                    out.push_str(&after_open[..end]);
                }
                rest = &after_open[end + 3..];
                continue;
            }
            if block_depth > 0 && del_depth == 0 {
                out.push_str(after_open);
            }
            break;
        }
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            if block_depth > 0 && del_depth == 0 {
                out.push_str(&xml_unescape(&rest[..end]));
            }
            rest = &rest[end..];
            continue;
        }
        let Some((raw, after)) = split_tag(rest) else {
            break;
        };
        rest = after;
        if raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }
        let tag = parse_tag(raw);
        if tag.local == "deletion" || tag.local == "tracked-deletion" {
            if tag.closing {
                del_depth = (del_depth - 1).max(0);
            } else if !tag.self_closing {
                del_depth += 1;
            }
            continue;
        }
        if del_depth > 0 {
            continue;
        }
        if tag.local == "table-cell" {
            if tag.closing {
                cell_depth = (cell_depth - 1).max(0);
                pop_trailing_spaces(&mut out);
                out.push('\t');
            } else if !tag.self_closing {
                cell_depth += 1;
            }
            continue;
        }
        if tag.closing && tag.local == "table-row" {
            pop_trailing_spaces(&mut out);
            out.push('\n');
            continue;
        }
        if !tag.closing && (tag.local == "p" || tag.local == "h") && !tag.self_closing {
            block_depth += 1;
            continue;
        }
        if tag.closing && (tag.local == "p" || tag.local == "h") {
            block_depth = (block_depth - 1).max(0);
            out.push(if cell_depth > 0 { ' ' } else { '\n' });
            continue;
        }
        if !tag.closing && tag.local == "tab" {
            out.push('\t');
            continue;
        }
        if !tag.closing && tag.local == "line-break" {
            out.push('\n');
            continue;
        }
        if !tag.closing && tag.local == "s" {
            let count = attr_u32(tag.raw, "text:c")
                .or_else(|| attr_u32(tag.raw, "c"))
                .unwrap_or(1)
                .clamp(1, 200);
            out.push_str(&" ".repeat(count as usize));
        }
    }
    out
}

#[allow(clippy::cognitive_complexity)]
fn extract_pdf(raw: &[u8]) -> CoreResult<String> {
    let head = &raw[..raw.len().min(1024)];
    let Some(pdf_pos) = head.windows(5).position(|w| w == b"%PDF-") else {
        return Err(CoreError::ParseError(
            "不是有效的 PDF / Not a valid PDF".into(),
        ));
    };
    let try_extract = |slice: &[u8]| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pdf_extract::extract_text_from_mem(slice)
        }))
    };
    let mut caught = try_extract(&raw[pdf_pos..]);
    if pdf_pos > 0 && !matches!(caught, Ok(Ok(_))) {
        let fallback = try_extract(raw);
        if matches!(fallback, Ok(Ok(_))) {
            caught = fallback;
        }
    }
    let text = match caught {
        Ok(Ok(text)) => text.replace('\u{c}', "\n\n"),
        Ok(Err(err)) => {
            let msg = err.to_string();
            let lower = msg.to_ascii_lowercase();
            if lower.contains("encrypt") || lower.contains("password") || lower.contains("decrypt")
            {
                return Err(CoreError::ParseError(
                    "PDF 已加密，当前版本不能输入打开密码 / This PDF is encrypted and password entry is not supported yet"
                        .into(),
                ));
            }
            return Err(CoreError::ParseError(format!(
                "无法从 PDF 提取文本层（可能是扫描件或无文本）: {msg} / Could not extract a PDF text layer (it may be a scan)"
            )));
        }
        Err(_) => {
            return Err(CoreError::ParseError(
                "PDF 使用了当前引擎尚未支持的编码（例如部分中文预定义 CMap）。请另存为 DOCX，或改用十六进制对比。 / This PDF encoding is not supported yet. Save as DOCX or open Hex Compare."
                    .into(),
            ));
        }
    };
    if text.trim().is_empty() {
        return Err(CoreError::ParseError(
            "PDF 中没有可提取的文本层，可能是扫描件。请改用十六进制对比，或先做 OCR / 另存为 DOCX。 / This PDF has no extractable text layer (it may be a scan)."
                .into(),
        ));
    }
    Ok(text)
}

fn is_skip_destination(word: &str) -> bool {
    matches!(
        word,
        "fonttbl"
            | "colortbl"
            | "stylesheet"
            | "info"
            | "pict"
            | "object"
            | "objdata"
            | "datastore"
            | "themedata"
            | "latentstyles"
            | "listtable"
            | "listoverridetable"
            | "revtbl"
            | "xmlnstbl"
            | "colorschememapping"
            | "wgrffmtfilter"
            | "pnseclvl"
            | "fldinst"
            | "generator"
            | "header"
            | "footer"
            | "headerf"
            | "headerl"
            | "headerr"
            | "footerf"
            | "footerl"
            | "footerr"
            | "footnote"
            | "nonshppict"
            | "shppict"
    )
}

fn peek_skip_group(data: &[u8], mut i: usize) -> bool {
    while i < data.len() && matches!(data[i], b' ' | b'\r' | b'\n' | b'\t') {
        i += 1;
    }
    if i >= data.len() || data[i] != b'\\' {
        return false;
    }
    i += 1;
    if i < data.len() && data[i] == b'*' {
        return true;
    }
    let start = i;
    while i < data.len() && data[i].is_ascii_alphabetic() {
        i += 1;
    }
    let word = std::str::from_utf8(&data[start..i]).unwrap_or("");
    is_skip_destination(word)
}

fn rtf_codepage(data: &[u8]) -> &'static Encoding {
    let head = &data[..data.len().min(4096)];
    let needle = b"\\ansicpg";
    let Some(pos) = head.windows(needle.len()).position(|w| w == needle) else {
        return WINDOWS_1252;
    };
    let mut j = pos + needle.len();
    let mut n: u32 = 0;
    let mut saw = false;
    while j < head.len() && head[j].is_ascii_digit() {
        saw = true;
        n = n.saturating_mul(10).saturating_add((head[j] - b'0') as u32);
        j += 1;
    }
    if !saw {
        return WINDOWS_1252;
    }
    match n {
        936 | 54936 => GB18030,
        65001 => UTF_8,
        950 => encoding_rs::BIG5,
        932 => encoding_rs::SHIFT_JIS,
        949 => encoding_rs::EUC_KR,
        _ => WINDOWS_1252,
    }
}

fn flush_pending(out: &mut String, pending: &mut Vec<u8>, cp: &'static Encoding) {
    if pending.is_empty() {
        return;
    }
    let (decoded, _, _) = cp.decode(pending);
    out.push_str(&decoded);
    pending.clear();
}

fn skip_rtf_replacement_chars(bytes: &[u8], pos: usize, uc: usize) -> usize {
    let mut j = pos;
    let mut skipped = 0usize;
    while skipped < uc && j < bytes.len() {
        match bytes[j] {
            b'{' | b'}' => break,
            b'\r' | b'\n' => {
                j += 1;
            }
            b'\\' => {
                if j + 1 >= bytes.len() {
                    return bytes.len();
                }
                let next = bytes[j + 1];
                if next == b'\'' {
                    j = (j + 4).min(bytes.len());
                    skipped += 1;
                } else if matches!(next, b'\\' | b'{' | b'}' | b'~' | b'-' | b'_') {
                    j += 2;
                    skipped += 1;
                } else if next.is_ascii_alphabetic() {
                    let word_start = j + 1;
                    let mut k = word_start;
                    while k < bytes.len() && bytes[k].is_ascii_alphabetic() {
                        k += 1;
                    }
                    let word = &bytes[word_start..k];
                    let is_unicode_escape = word == b"u"
                        && k < bytes.len()
                        && (bytes[k].is_ascii_digit()
                            || (bytes[k] == b'-'
                                && k + 1 < bytes.len()
                                && bytes[k + 1].is_ascii_digit()));
                    if is_unicode_escape {
                        break;
                    }
                    if k < bytes.len() && bytes[k] == b'-' {
                        k += 1;
                    }
                    while k < bytes.len() && bytes[k].is_ascii_digit() {
                        k += 1;
                    }
                    if k < bytes.len() && bytes[k] == b' ' {
                        k += 1;
                    }
                    j = k;
                    skipped += 1;
                } else {
                    j += 2;
                    skipped += 1;
                }
            }
            _ => {
                j += 1;
                skipped += 1;
            }
        }
    }
    j
}

fn extract_rtf(data: &[u8]) -> CoreResult<String> {
    if !data.starts_with(b"{\\rtf") {
        return Err(CoreError::ParseError(
            "不是有效的 RTF / Not a valid RTF document".into(),
        ));
    }
    let cp = rtf_codepage(data);
    let mut out = String::new();
    let mut pending: Vec<u8> = Vec::new();
    let mut pending_high_surrogate: Option<u16> = None;
    let mut stack: Vec<(bool, usize)> = Vec::new();
    let mut skipping = false;
    let mut uc = 1usize;
    let mut i = 0usize;
    while i < data.len() {
        match data[i] {
            b'\\' => {
                let (next, next_uc) = consume_rtf_control(
                    data,
                    i,
                    skipping,
                    uc,
                    &mut pending,
                    &mut pending_high_surrogate,
                    &mut out,
                    cp,
                );
                i = next;
                uc = next_uc;
            }
            b'{' => {
                pending_high_surrogate = None;
                stack.push((skipping, uc));
                i += 1;
                if peek_skip_group(data, i) {
                    skipping = true;
                }
            }
            b'}' => {
                pending_high_surrogate = None;
                if let Some((prev_skip, prev_uc)) = stack.pop() {
                    skipping = prev_skip;
                    uc = prev_uc;
                }
                i += 1;
            }
            b'\r' | b'\n' => i += 1,
            _ if !skipping => {
                pending_high_surrogate = None;
                pending.push(data[i]);
                i += 1;
            }
            _ => i += 1,
        }
    }
    flush_pending(&mut out, &mut pending, cp);
    Ok(out)
}

#[allow(clippy::cognitive_complexity, clippy::too_many_arguments)]
fn consume_rtf_control(
    data: &[u8],
    i: usize,
    skipping: bool,
    uc: usize,
    pending: &mut Vec<u8>,
    pending_high_surrogate: &mut Option<u16>,
    out: &mut String,
    cp: &'static Encoding,
) -> (usize, usize) {
    let mut j = i + 1;
    if j >= data.len() {
        return (data.len(), uc);
    }
    let sym = data[j];
    if sym == b'\'' {
        if j + 2 >= data.len() {
            return (data.len(), uc);
        }
        if !skipping {
            *pending_high_surrogate = None;
            if let Ok(byte) = u8::from_str_radix(
                std::str::from_utf8(&data[j + 1..j + 3]).unwrap_or(""),
                16,
            ) {
                pending.push(byte);
            }
        }
        return (j + 3, uc);
    }
    if !sym.is_ascii_alphabetic() {
        if !skipping {
            match sym {
                b'\\' => {
                    *pending_high_surrogate = None;
                    pending.push(b'\\');
                }
                b'{' => {
                    *pending_high_surrogate = None;
                    pending.push(b'{');
                }
                b'}' => {
                    *pending_high_surrogate = None;
                    pending.push(b'}');
                }
                b'~' => {
                    *pending_high_surrogate = None;
                    flush_pending(out, pending, cp);
                    out.push('\u{00a0}');
                }
                b'-' | b'_' => {
                    *pending_high_surrogate = None;
                    flush_pending(out, pending, cp);
                    out.push('-');
                }
                _ => {}
            }
        }
        return (j + 1, uc);
    }
    let start = j;
    while j < data.len() && data[j].is_ascii_alphabetic() {
        j += 1;
    }
    let word = std::str::from_utf8(&data[start..j]).unwrap_or("");
    let mut negative = false;
    if j < data.len() && data[j] == b'-' {
        negative = true;
        j += 1;
    }
    let num_start = j;
    while j < data.len() && data[j].is_ascii_digit() {
        j += 1;
    }
    let has_num = negative || j > num_start;
    let mut number: i32 = if j > num_start {
        std::str::from_utf8(&data[num_start..j])
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    } else {
        0
    };
    if negative {
        number = number.saturating_neg();
    }
    if j < data.len() && data[j] == b' ' {
        j += 1;
    }
    if word == "bin" {
        let n = number.max(0) as usize;
        return (j.saturating_add(n).min(data.len()), uc);
    }
    if word == "uc" && has_num {
        return (j, number.max(0) as usize);
    }
    if skipping {
        return (j, uc);
    }
    match word {
        "par" | "line" | "row" => {
            *pending_high_surrogate = None;
            flush_pending(out, pending, cp);
            out.push('\n');
        }
        "tab" => {
            *pending_high_surrogate = None;
            flush_pending(out, pending, cp);
            out.push('\t');
        }
        "u" if has_num => {
            flush_pending(out, pending, cp);
            let code = if number < 0 {
                number.saturating_add(65536)
            } else {
                number
            };
            if (0..=0xFFFF).contains(&code) {
                let u = code as u16;
                if (0xD800..=0xDBFF).contains(&u) {
                    *pending_high_surrogate = Some(u);
                } else if (0xDC00..=0xDFFF).contains(&u) {
                    if let Some(hi) = pending_high_surrogate.take() {
                        let scalar = 0x10000
                            + (((hi as u32) - 0xD800) << 10)
                            + ((u as u32) - 0xDC00);
                        if let Some(ch) = char::from_u32(scalar) {
                            out.push(ch);
                        }
                    }
                } else {
                    *pending_high_surrogate = None;
                    if let Some(ch) = char::from_u32(u as u32) {
                        out.push(ch);
                    }
                }
            } else {
                *pending_high_surrogate = None;
                if let Ok(u) = u32::try_from(code) {
                    if let Some(ch) = char::from_u32(u) {
                        out.push(ch);
                    }
                }
            }
            j = skip_rtf_replacement_chars(data, j, uc);
            return (j, uc);
        }
        _ => {}
    }
    (j, uc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::Path;

    use crate::{detect_session_kind, write_text_file, SessionKind};

    fn zip_stored(files: &[(&str, &str)]) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, body) in files {
                writer.start_file(*name, opts).unwrap();
                writer.write_all(body.as_bytes()).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn word_docx_keeps_insertions_drops_deletions_and_aligns_cells() {
        let xml = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>Hello &amp; Co</w:t></w:r></w:p>
    <w:p><w:r><w:t>Keep</w:t></w:r><w:del><w:r><w:delText>Gone</w:delText></w:r></w:del><w:ins><w:r><w:t>New</w:t></w:r></w:ins></w:p>
    <w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
  </w:body>
</w:document>"#;
        let bytes = zip_stored(&[("word/document.xml", xml)]);
        let doc = extract_document_bytes("Contract.DOCX", &bytes)
            .unwrap()
            .unwrap();
        assert_eq!(doc.format_id, "docx");
        assert!(doc.text.contains("Hello & Co"), "{}", doc.text);
        assert!(doc.text.contains("KeepNew"), "{}", doc.text);
        assert!(!doc.text.contains("Gone"), "{}", doc.text);
        assert!(doc.text.contains("A1\tB1"), "{}", doc.text);
    }

    #[test]
    fn odf_and_pptx_extract_body_in_order() {
        let odt = r#"<office:document><office:body><text:p>Hello &amp; Co</text:p><text:h>Title</text:h></office:body></office:document>"#;
        let bytes = zip_stored(&[("content.xml", odt)]);
        let doc = extract_document_bytes("note.odt", &bytes).unwrap().unwrap();
        assert!(doc.text.contains("Hello & Co"), "{}", doc.text);
        assert!(doc.text.contains("Title"), "{}", doc.text);

        let slide1 = r#"<p:sld><a:p><a:r><a:t>First</a:t></a:r></a:p></p:sld>"#;
        let slide2 = r#"<p:sld><a:p><a:r><a:t>Second</a:t></a:r></a:p></p:sld>"#;
        let ppt = zip_stored(&[
            ("ppt/slides/slide2.xml", slide2),
            ("ppt/slides/slide1.xml", slide1),
            ("ppt/slides/slide10.xml", r#"<p:sld><a:p><a:t>Tenth</a:t></a:p></p:sld>"#),
        ]);
        let slides = extract_document_bytes("deck.pptx", &ppt).unwrap().unwrap();
        let first = slides.text.find("First").unwrap();
        let second = slides.text.find("Second").unwrap();
        let tenth = slides.text.find("Tenth").unwrap();
        assert!(first < second && second < tenth, "{}", slides.text);
    }

    #[test]
    fn rtf_unicode_and_codepage_bytes() {
        let rtf = br#"{\rtf1\ansi\ansicpg1252\uc1 Hello \u20320? world\par Next \{ok\}}"#;
        let doc = extract_document_bytes("memo.rtf", rtf).unwrap().unwrap();
        assert!(doc.text.contains("Hello"), "{}", doc.text);
        assert!(doc.text.contains('你'), "{}", doc.text);
        assert!(doc.text.contains("world"), "{}", doc.text);
        assert!(doc.text.contains("Next"), "{}", doc.text);
        assert!(doc.text.contains("{ok}"), "{}", doc.text);
        assert!(!doc.text.contains("fonttbl"));
    }

    #[test]
    fn routes_documents_to_text_compare_and_refuses_overwrite() {
        assert_eq!(
            detect_session_kind(Path::new("a.pdf"), Path::new("b.pdf"), None),
            SessionKind::TextCompare
        );
        assert_eq!(
            detect_session_kind(Path::new("a.docx"), Path::new("b.docx"), None),
            SessionKind::TextCompare
        );
        assert_eq!(
            detect_session_kind(Path::new("a.exe"), Path::new("b.bin"), None),
            SessionKind::HexCompare
        );
        let err = write_text_file(Path::new("contract.docx"), "plain", "UTF-8", "LF", false);
        assert!(err.is_err(), "{err:?}");
    }

    #[test]
    fn simple_pdf_text_layer_is_extracted_without_panic() {
        let pdf = build_simple_pdf("Hello PDF");
        let doc = extract_document_bytes("scan.pdf", &pdf).unwrap().unwrap();
        assert_eq!(doc.format_id, "pdf");
        assert!(
            doc.text.contains("Hello PDF"),
            "extracted={:?}",
            doc.text
        );
    }

    #[test]
    fn rtf_cjk_fallback_surrogate_pairs_and_field_results() {
        // CJK with \uc2 and two \'xx hex fallback characters must not leak raw hex text.
        let cjk = br#"{\rtf1\ansi\ansicpg936\uc2\u20013\'d6\'d0\u25991\'ce\'c4}"#;
        let doc_cjk = extract_document_bytes("cn.rtf", cjk).unwrap().unwrap();
        assert_eq!(doc_cjk.text, "中文");

        // UTF-16 surrogate pair (U+1F600 😀 = 0xD83D 0xDE00 = -10179 / -8704).
        let emoji = br#"{\rtf1\ansi\uc1 Hi \u-10179?\u-8704?!}"#;
        let doc_emoji = extract_document_bytes("emoji.rtf", emoji).unwrap().unwrap();
        assert_eq!(doc_emoji.text, "Hi 😀!");

        // Also support unsigned surrogate code units with \uc0.
        let emoji_uc0 = br#"{\rtf1\ansi\uc0\u55357\u56832}"#;
        let doc_emoji_uc0 = extract_document_bytes("emoji0.rtf", emoji_uc0)
            .unwrap()
            .unwrap();
        assert_eq!(doc_emoji_uc0.text, "😀");

        // RTF field destination preserves \fldrslt while still skipping \fldinst.
        let field = br#"{\rtf1\ansi See {\field{\*\fldinst HYPERLINK "https://a"}{\fldrslt Click}} here}"#;
        let doc_field = extract_document_bytes("link.rtf", field).unwrap().unwrap();
        assert!(doc_field.text.contains("Click"), "{}", doc_field.text);
        assert!(!doc_field.text.contains("HYPERLINK"), "{}", doc_field.text);
        assert!(!doc_field.text.contains("https://a"), "{}", doc_field.text);
        assert_eq!(doc_field.text, "See Click here");
    }

    #[test]
    fn ooxml_skips_mc_fallback_to_avoid_duplicate_text() {
        let xml = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">
  <w:body>
    <w:p>
      <mc:AlternateContent>
        <mc:Choice Requires="wps"><w:r><w:t>SmartArt Primary</w:t></w:r></mc:Choice>
        <mc:Fallback><w:r><w:t>SmartArt Fallback Duplicate</w:t></w:r></mc:Fallback>
      </mc:AlternateContent>
    </w:p>
    <w:p><w:r><w:t>Prefix <![CDATA[A & B]]> &amp; <![CDATA[C < D]]> Suffix</w:t></w:r></w:p>
  </w:body>
</w:document>"#;
        let bytes = zip_stored(&[("word/document.xml", xml)]);
        let doc = extract_document_bytes("textbox.docx", &bytes).unwrap().unwrap();
        assert!(doc.text.contains("SmartArt Primary"), "{}", doc.text);
        assert!(
            !doc.text.contains("SmartArt Fallback Duplicate"),
            "{}",
            doc.text
        );
        assert!(
            doc.text.contains("Prefix A & B & C < D Suffix"),
            "{}",
            doc.text
        );
    }

    #[test]
    fn odf_preserves_cdata_and_plain_inner_mixes_text_with_cdata() {
        let odt = r#"<office:document><office:body><text:p>Before <![CDATA[a < b & c]]> after &amp; <![CDATA[x > y]]></text:p></office:body></office:document>"#;
        let bytes = zip_stored(&[("content.xml", odt)]);
        let doc = extract_document_bytes("cdata.odt", &bytes).unwrap().unwrap();
        assert_eq!(doc.text, "Before a < b & c after & x > y");
        assert_eq!(
            plain_inner("L &lt; <![CDATA[<mid&>]]> &gt; R"),
            "L < <mid&> > R"
        );
        assert_eq!(xml_unescape("&unclosed &amp; &中文测试测试"), "&unclosed & &中文测试测试");
    }

    #[test]
    fn pdf_with_leading_whitespace_before_header_extracts_cleanly() {
        let mut pdf = b"  \r\n\t  ".to_vec();
        pdf.extend_from_slice(&build_simple_pdf("Leading WS PDF"));
        let doc = extract_document_bytes("padded.pdf", &pdf).unwrap().unwrap();
        assert_eq!(doc.format_id, "pdf");
        assert!(
            doc.text.contains("Leading WS PDF"),
            "extracted={:?}",
            doc.text
        );
    }

    fn build_simple_pdf(text: &str) -> Vec<u8> {
        let stream_body = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
            format!(
                "<< /Length {} >>\nstream\n{stream_body}\nendstream",
                stream_body.len()
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        let mut body = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (idx, obj) in objects.iter().enumerate() {
            offsets.push(body.len());
            body.push_str(&format!("{} 0 obj\n{obj}\nendobj\n", idx + 1));
        }
        let xref = body.len();
        body.push_str(&format!("xref\n0 {}\n", objects.len() + 1));
        body.push_str("0000000000 65535 f \n");
        for off in offsets {
            body.push_str(&format!("{off:010} 00000 n \n"));
        }
        body.push_str(&format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        ));
        body.into_bytes()
    }
}
