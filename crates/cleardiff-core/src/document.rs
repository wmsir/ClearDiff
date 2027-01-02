//! Body-text extraction for office documents and PDFs.
//!
//! Comparison uses the extracted plain text. Pictures, layout, headers, and footers stay out of
//! the diff, and the original package is never overwritten with that plain text.

use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use encoding_rs::{Encoding, GB18030, UTF_8, WINDOWS_1252};
use zip::ZipArchive;

use crate::{CoreError, CoreResult};

const MAX_ZIP_ENTRIES: usize = 20_000;
const MAX_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_TOTAL_XML_BYTES: u64 = 64 * 1024 * 1024;
const MAX_EXTRACTED_CHARS: usize = 8_000_000;
const MAX_PDF_INPUT_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_PDF_TIMEOUT_SECS: u64 = 15;
const MAX_CONCURRENT_PDF_WORKERS: usize = 8;

static ACTIVE_PDF_WORKERS: AtomicUsize = AtomicUsize::new(0);

/// Machine-detectable prefix included in parse errors when an encrypted PDF needs a password.
pub const PDF_ENCRYPTED_ERROR_TAG: &str = "[CLEARDIFF_PDF_ENCRYPTED]";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DocumentExtractOptions {
    pub pdf_password: Option<String>,
    pub pdf_timeout_secs: u64,
    pub include_comments_and_headers: bool,
    pub include_formatting: bool,
    pub include_media_manifest: bool,
    pub enable_ocr_fallback: bool,
    pub ocr_language: Option<String>,
    pub ocr_binary_path: Option<String>,
}

impl Default for DocumentExtractOptions {
    fn default() -> Self {
        Self {
            pdf_password: None,
            pdf_timeout_secs: DEFAULT_PDF_TIMEOUT_SECS,
            include_comments_and_headers: true,
            include_formatting: false,
            include_media_manifest: false,
            enable_ocr_fallback: false,
            ocr_language: None,
            ocr_binary_path: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExtractedDocument {
    pub format_id: &'static str,
    pub note: String,
    pub text: String,
}

/// Returns `docx`, `doc`, `odt`, `pptx`, `ppt`, `odp`, `rtf`, `pdf`, `ofd`, or `epub` when the path should open as extracted text.
pub fn document_format_of_path(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?;
    document_format_of_name(name)
}

pub fn document_format_of_name(name: &str) -> Option<&'static str> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let ext = base.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "docx" | "docm" | "dotx" | "dotm" => Some("docx"),
        "doc" | "dot" => Some("doc"),
        "odt" | "ott" => Some("odt"),
        "pptx" | "pptm" | "potx" => Some("pptx"),
        "ppt" | "pps" | "pot" => Some("ppt"),
        "odp" | "otp" => Some("odp"),
        "rtf" => Some("rtf"),
        "pdf" => Some("pdf"),
        "ofd" => Some("ofd"),
        "epub" => Some("epub"),
        _ => None,
    }
}

/// Extracts comparable body text. `Ok(None)` means the file name is not a document format.
pub fn extract_document_bytes(
    file_name: &str,
    raw: &[u8],
) -> CoreResult<Option<ExtractedDocument>> {
    extract_document_bytes_with_options(file_name, raw, &DocumentExtractOptions::default())
}

/// Extracts comparable document text with optional PDF password, timeout, and comment/header extraction.
pub fn extract_document_bytes_with_options(
    file_name: &str,
    raw: &[u8],
    opts: &DocumentExtractOptions,
) -> CoreResult<Option<ExtractedDocument>> {
    let Some(format_id) = document_format_of_name(file_name) else {
        return Ok(None);
    };
    let text = match format_id {
        "docx" => extract_ooxml_package(raw, "word/document.xml", false, opts)?,
        "doc" => extract_legacy_doc(raw)?,
        "pptx" => extract_ooxml_package(raw, "", true, opts)?,
        "ppt" => extract_legacy_ppt(raw)?,
        "odt" | "odp" => extract_odf_package(raw)?,
        "rtf" => extract_rtf(raw)?,
        "pdf" => extract_pdf_with_options(raw, opts)?,
        "ofd" => extract_ofd_package(raw)?,
        "epub" => extract_epub_package(raw)?,
        _ => {
            return Err(CoreError::Internal(format!(
                "unhandled document format {format_id}"
            )))
        }
    };
    Ok(Some(finish_text(format_id, text, opts)))
}

fn finish_text(
    format_id: &'static str,
    raw: String,
    opts: &DocumentExtractOptions,
) -> ExtractedDocument {
    let mut text = normalize_extracted(&raw);
    if text.chars().count() > MAX_EXTRACTED_CHARS {
        text = text.chars().take(MAX_EXTRACTED_CHARS).collect();
        text.push_str("\n\n[截断：提取文本超过 800 万字符 / truncated at 8,000,000 characters]");
    }
    ExtractedDocument {
        format_id,
        note: note_for_with_options(format_id, opts),
        text,
    }
}

fn note_for_with_options(format_id: &str, opts: &DocumentExtractOptions) -> String {
    match format_id {
        "docx" if opts.include_formatting || opts.include_media_manifest => {
            "Word 富格式比对（含标题层级、样式变更、合并单元格结构与嵌入媒体清单，按接受修订处理） / Word rich diff (headings, styles, merged table cells & embedded media manifest; revisions accepted)".into()
        }
        "pptx" if opts.include_formatting || opts.include_media_manifest => {
            "演示文稿富格式比对（含幻灯片标题、样式变更、合并表格与嵌入媒体清单） / Slide rich diff (titles, styles, merged tables & embedded media manifest)".into()
        }
        "pdf" if opts.enable_ocr_fallback => {
            "PDF 文本层提取（支持密码解密与本地离线 OCR 扫描件兜底） / PDF text layer (supports password decryption & local offline OCR fallback for scans)".into()
        }
        _ => note_for(format_id),
    }
}

fn note_for(format_id: &str) -> String {
    match format_id {
        "docx" => "Word 正文（已提取表格、页眉页脚与批注，按接受修订处理，不含图片） / Word body (tables, headers/footers & comments included; revisions accepted; images excluded)".into(),
        "doc" => "Word 97-2003 (.doc) 正文（不含页眉页脚、批注与图片） / Legacy Word (.doc) body text; headers, footers, comments, and images are not included".into(),
        "pptx" => "演示文稿幻灯片正文与备注（不含图片与版式） / Slide text & speaker notes; pictures and layout are not included".into(),
        "ppt" => "PowerPoint 97-2003 (.ppt) 幻灯片正文（不含图片与版式） / Legacy PowerPoint (.ppt) slide text; pictures and layout are not included".into(),
        "odt" => "ODT 正文（不含图片） / ODT body text; images are not included".into(),
        "odp" => "ODP 幻灯片正文（不含图片） / ODP slide text; images are not included".into(),
        "rtf" => "RTF 正文（不含图片与页眉页脚） / RTF body text; images and headers are not included".into(),
        "pdf" => "PDF 文本层（支持输入密码解密；不含图片与版式；扫描件需先做 OCR） / PDF text layer (supports password decryption; scans require OCR first)".into(),
        "ofd" => "OFD 版式文档正文（按页提取文本，不含签章与图像） / OFD fixed-layout document text (extracted page by page; stamps and images excluded)".into(),
        "epub" => "EPUB 电子书正文（按目录阅读顺序提取章节标题与段落，不含图片） / EPUB e-book text (extracted in spine reading order; images excluded)".into(),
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

const MAX_TOTAL_MEDIA_BYTES: u64 = 64 * 1024 * 1024;

fn extract_ooxml_with_mode(xml: &str, include_formatting: bool) -> String {
    if include_formatting {
        extract_ooxml_rich(xml)
    } else {
        extract_ooxml(xml)
    }
}

fn collect_ooxml_media_manifest(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    media_prefix: &str,
) -> CoreResult<Vec<String>> {
    let prefix_lower = media_prefix.to_ascii_lowercase();
    let mut matched: Vec<(String, usize)> = Vec::new();
    for i in 0..archive.len() {
        let Some(raw_name) = archive.name_for_index(i) else {
            continue;
        };
        let norm = raw_name.replace('\\', "/");
        if norm.ends_with('/') {
            continue;
        }
        let lower = norm.to_ascii_lowercase();
        if lower.starts_with(&prefix_lower) && norm.len() > prefix_lower.len() {
            matched.push((norm, i));
        }
    }
    matched.sort_by(|a, b| a.0.cmp(&b.0));

    let mut lines = Vec::with_capacity(matched.len());
    let mut total_media_bytes = 0u64;
    for (norm, idx) in matched {
        let remaining = MAX_TOTAL_MEDIA_BYTES.saturating_sub(total_media_bytes);
        let bytes = {
            let mut file = archive.by_index(idx).map_err(zip_err)?;
            read_limited(&mut file, &norm, remaining)?
        };
        total_media_bytes = total_media_bytes.saturating_add(bytes.len() as u64);
        let full_hash = crate::sha256_hex(&bytes);
        let prefix16 = &full_hash[..16];
        lines.push(format!("[Media] {norm} ({}B, sha256={prefix16})", bytes.len()));
    }
    Ok(lines)
}

fn append_media_manifest(out: &mut String, manifest: &[String]) {
    if manifest.is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str("--- Embedded Media ---\n");
    out.push_str(&manifest.join("\n"));
}

fn extract_ooxml_package(
    raw: &[u8],
    single: &str,
    slides: bool,
    opts: &DocumentExtractOptions,
) -> CoreResult<String> {
    let include_extras = opts.include_comments_and_headers;
    let include_formatting = opts.include_formatting;
    let include_media_manifest = opts.include_media_manifest;
    let mut archive = open_zip(raw)?;
    let mut total_xml_bytes = 0u64;
    if slides {
        let mut slide_entries: Vec<(u32, usize, String)> = Vec::new();
        let mut name_to_idx: std::collections::HashMap<String, usize> =
            std::collections::HashMap::with_capacity(archive.len());
        for i in 0..archive.len() {
            let Some(raw_name) = archive.name_for_index(i) else {
                continue;
            };
            let name = raw_name.replace('\\', "/");
            if include_extras && name.starts_with("ppt/notesSlides/") {
                name_to_idx.insert(name.clone(), i);
            }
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
        for (slide_num, zip_idx, name) in slide_entries {
            let remaining = MAX_TOTAL_XML_BYTES.saturating_sub(total_xml_bytes);
            let bytes = {
                let mut file = archive.by_index(zip_idx).map_err(zip_err)?;
                read_limited(&mut file, &name, remaining)?
            };
            total_xml_bytes = total_xml_bytes.saturating_add(bytes.len() as u64);
            let xml = String::from_utf8_lossy(&bytes);
            let mut slide_text =
                normalize_extracted(&extract_ooxml_with_mode(&xml, include_formatting));
            if include_extras {
                let notes_name = format!("ppt/notesSlides/notesSlide{slide_num}.xml");
                if let Some(&notes_idx) = name_to_idx.get(&notes_name) {
                    let rem = MAX_TOTAL_XML_BYTES.saturating_sub(total_xml_bytes);
                    let notes_bytes = {
                        let mut nf = archive.by_index(notes_idx).map_err(zip_err)?;
                        read_limited(&mut nf, &notes_name, rem)?
                    };
                    total_xml_bytes = total_xml_bytes.saturating_add(notes_bytes.len() as u64);
                    let notes_txt = normalize_extracted(&extract_ooxml_with_mode(
                        &String::from_utf8_lossy(&notes_bytes),
                        include_formatting,
                    ));
                    if !notes_txt.is_empty() {
                        if !slide_text.is_empty() {
                            slide_text.push('\n');
                        }
                        slide_text.push_str("[Notes] ");
                        slide_text.push_str(&notes_txt);
                    }
                }
            }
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
        if include_media_manifest {
            let manifest = collect_ooxml_media_manifest(&mut archive, "ppt/media/")?;
            append_media_manifest(&mut out, &manifest);
        }
        return Ok(out);
    }
    let xml = read_zip_named(&mut archive, single, &mut total_xml_bytes)?.ok_or_else(|| {
        CoreError::ParseError(format!(
            "压缩包中缺少 {single} / Office package is missing {single}"
        ))
    })?;
    let mut out = normalize_extracted(&extract_ooxml_with_mode(
        &String::from_utf8_lossy(&xml),
        include_formatting,
    ));
    if include_extras && single.eq_ignore_ascii_case("word/document.xml") {
        let mut header_names = Vec::new();
        let mut footer_names = Vec::new();
        for i in 0..archive.len() {
            if let Some(raw_name) = archive.name_for_index(i) {
                let n = raw_name.replace('\\', "/");
                let low = n.to_ascii_lowercase();
                if low.starts_with("word/header") && low.ends_with(".xml") {
                    header_names.push(n);
                } else if low.starts_with("word/footer") && low.ends_with(".xml") {
                    footer_names.push(n);
                }
            }
        }
        header_names.sort();
        footer_names.sort();

        let mut headers_txt = Vec::new();
        for hn in &header_names {
            if let Some(b) = read_zip_named(&mut archive, hn, &mut total_xml_bytes)? {
                let t = normalize_extracted(&extract_ooxml_with_mode(
                    &String::from_utf8_lossy(&b),
                    include_formatting,
                ));
                if !t.is_empty() {
                    headers_txt.push(t);
                }
            }
        }
        if !headers_txt.is_empty() {
            out.push_str("\n\n--- Headers ---\n");
            out.push_str(&headers_txt.join("\n"));
        }

        let mut footers_txt = Vec::new();
        for fn_name in &footer_names {
            if let Some(b) = read_zip_named(&mut archive, fn_name, &mut total_xml_bytes)? {
                let t = normalize_extracted(&extract_ooxml_with_mode(
                    &String::from_utf8_lossy(&b),
                    include_formatting,
                ));
                if !t.is_empty() {
                    footers_txt.push(t);
                }
            }
        }
        if !footers_txt.is_empty() {
            out.push_str("\n\n--- Footers ---\n");
            out.push_str(&footers_txt.join("\n"));
        }

        if let Some(comments_bytes) =
            read_zip_named(&mut archive, "word/comments.xml", &mut total_xml_bytes)?
        {
            let comments_txt = normalize_extracted(&extract_ooxml_with_mode(
                &String::from_utf8_lossy(&comments_bytes),
                include_formatting,
            ));
            if !comments_txt.is_empty() {
                out.push_str("\n\n--- Comments ---\n");
                out.push_str(&comments_txt);
            }
        }
    }
    if include_media_manifest && single.eq_ignore_ascii_case("word/document.xml") {
        let manifest = collect_ooxml_media_manifest(&mut archive, "word/media/")?;
        append_media_manifest(&mut out, &manifest);
    }
    Ok(out)
}

fn extract_odf_package(raw: &[u8]) -> CoreResult<String> {
    let mut archive = open_zip(raw)?;
    let mut total_xml_bytes = 0u64;
    let xml =
        read_zip_named(&mut archive, "content.xml", &mut total_xml_bytes)?.ok_or_else(|| {
            CoreError::ParseError(
                "ODF 压缩包中缺少 content.xml / ODF package is missing content.xml".into(),
            )
        })?;
    Ok(extract_odf(&String::from_utf8_lossy(&xml)))
}

/// Extracts ordered per-slide text blocks from a `.pptx` archive for visual slide preview rendering.
pub(crate) fn extract_pptx_slide_texts(raw: &[u8], include_formatting: bool) -> CoreResult<Vec<String>> {
    let mut archive = open_zip(raw)?;
    let mut total_xml_bytes = 0u64;
    let mut slide_entries: Vec<(u32, usize, String)> = Vec::new();
    let mut notes_map: std::collections::HashMap<String, usize> =
        std::collections::HashMap::with_capacity(archive.len());
    for i in 0..archive.len() {
        let Some(raw_name) = archive.name_for_index(i) else {
            continue;
        };
        let name = raw_name.replace('\\', "/");
        if name.starts_with("ppt/notesSlides/") {
            notes_map.insert(name.clone(), i);
        }
        if let Some(idx) = slide_index(&name) {
            slide_entries.push((idx, i, name));
        }
    }
    if slide_entries.is_empty() {
        return Err(CoreError::ParseError(
            "演示文稿中没有幻灯片正文 / Presentation has no slide text".into(),
        ));
    }
    slide_entries.sort_by_key(|(idx, _, _)| *idx);
    let mut slides_out = Vec::with_capacity(slide_entries.len());
    let mut total_chars = 0usize;
    for (slide_num, zip_idx, name) in slide_entries {
        let remaining = MAX_TOTAL_XML_BYTES.saturating_sub(total_xml_bytes);
        let bytes = {
            let mut file = archive.by_index(zip_idx).map_err(zip_err)?;
            read_limited(&mut file, &name, remaining)?
        };
        total_xml_bytes = total_xml_bytes.saturating_add(bytes.len() as u64);
        let xml = String::from_utf8_lossy(&bytes);
        let mut slide_text = normalize_extracted(&extract_ooxml_with_mode(&xml, include_formatting));
        let notes_name = format!("ppt/notesSlides/notesSlide{slide_num}.xml");
        if let Some(&notes_idx) = notes_map.get(&notes_name) {
            let rem = MAX_TOTAL_XML_BYTES.saturating_sub(total_xml_bytes);
            let notes_bytes = {
                let mut nf = archive.by_index(notes_idx).map_err(zip_err)?;
                read_limited(&mut nf, &notes_name, rem)?
            };
            total_xml_bytes = total_xml_bytes.saturating_add(notes_bytes.len() as u64);
            let notes_txt = normalize_extracted(&extract_ooxml_with_mode(
                &String::from_utf8_lossy(&notes_bytes),
                include_formatting,
            ));
            if !notes_txt.is_empty() {
                if !slide_text.is_empty() {
                    slide_text.push('\n');
                }
                slide_text.push_str("[Notes] ");
                slide_text.push_str(&notes_txt);
            }
        }
        total_chars = total_chars.saturating_add(slide_text.chars().count());
        slides_out.push(slide_text);
        if total_chars > MAX_EXTRACTED_CHARS {
            break;
        }
    }
    Ok(slides_out)
}

const MAX_OFD_PAGES: usize = 10_000;
const MAX_EPUB_SPINE_ITEMS: usize = 5_000;

fn parent_zip_dir(entry_path: &str) -> &str {
    match entry_path.rsplit_once('/') {
        Some((dir, _)) => dir,
        None => "",
    }
}

fn percent_decode_uri_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Safely resolves a ZIP-internal relative or package-root (`/`) reference against `base_dir`,
/// returning `Err` if path traversal (`..`) attempts to escape the archive root.
fn resolve_zip_member_path(base_dir: &str, raw_ref: &str) -> CoreResult<String> {
    let without_frag = raw_ref.split('#').next().unwrap_or(raw_ref).trim();
    let decoded = percent_decode_uri_path(without_frag).replace('\\', "/");
    if decoded.is_empty() {
        return Err(CoreError::ParseError(
            "文档内部引用路径为空 / Empty internal package path reference".into(),
        ));
    }
    let combined = if let Some(abs) = decoded.strip_prefix('/') {
        abs.to_string()
    } else if base_dir.is_empty() {
        decoded
    } else {
        format!("{base_dir}/{decoded}")
    };

    let mut stack: Vec<&str> = Vec::new();
    for seg in combined.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if stack.pop().is_none() {
                return Err(CoreError::PermissionDenied(format!(
                    "文档内部引用路径包含非法越界跳转 / Document package reference escapes archive root: {raw_ref}"
                )));
            }
        } else {
            stack.push(seg);
        }
    }
    if stack.is_empty() {
        return Err(CoreError::ParseError(format!(
            "文档内部引用路径无效 / Invalid internal package reference: {raw_ref}"
        )));
    }
    Ok(stack.join("/"))
}

fn decode_xml_bytes(bytes: &[u8]) -> String {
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
    // Check declared XML encoding header (e.g. GB18030 / GBK in legacy Chinese OFD files).
    let head_ascii = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]).to_ascii_lowercase();
    if head_ascii.contains("gbk") || head_ascii.contains("gb2312") || head_ascii.contains("gb18030") {
        let (decoded, _, _) = GB18030.decode(bytes);
        return decoded.into_owned();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn take_until_close_local<'a>(rest: &'a str, want_local: &str) -> (&'a str, &'a str) {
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
            let Some((raw, after)) = split_tag(&rest[i..]) else {
                return (rest, "");
            };
            if local_name(raw.trim().trim_start_matches('/')).eq_ignore_ascii_case(want_local) {
                return (&rest[..i], after);
            }
        }
        i += 1;
    }
    (rest, "")
}

fn find_xml_attr_ci(tag_raw: &str, local_key: &str) -> Option<String> {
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

fn parse_ofd_doc_roots(ofd_xml: &str) -> Vec<String> {
    let mut roots = Vec::new();
    let mut rest = ofd_xml.trim_start_matches('\u{feff}');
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
        let Some((raw, after)) = split_tag(rest) else {
            break;
        };
        rest = after;
        if raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }
        let tag = parse_tag(raw);
        if !tag.closing && !tag.self_closing && tag.local.eq_ignore_ascii_case("DocRoot") {
            let (inner, next) = take_until_close_local(rest, "DocRoot");
            rest = next;
            let val = plain_inner(inner).trim().to_string();
            if !val.is_empty() {
                roots.push(val);
            }
        }
    }
    roots
}

fn parse_ofd_page_locations(doc_xml: &str) -> Vec<String> {
    let mut pages = Vec::new();
    let mut rest = doc_xml.trim_start_matches('\u{feff}');
    let mut in_pages_block = false;
    let mut saw_pages_block = false;
    let mut fallback_pages = Vec::new();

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
        let Some((raw, after)) = split_tag(rest) else {
            break;
        };
        rest = after;
        if raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }
        let tag = parse_tag(raw);
        if tag.local.eq_ignore_ascii_case("Pages") {
            if tag.closing {
                in_pages_block = false;
            } else if !tag.self_closing {
                in_pages_block = true;
                saw_pages_block = true;
            }
            continue;
        }
        if !tag.closing && tag.local.eq_ignore_ascii_case("Page") {
            if let Some(loc) = find_xml_attr_ci(tag.raw, "BaseLoc") {
                let trimmed = loc.trim().to_string();
                if !trimmed.is_empty() {
                    if in_pages_block {
                        pages.push(trimmed);
                    } else {
                        fallback_pages.push(trimmed);
                    }
                    if pages.len() >= MAX_OFD_PAGES {
                        break;
                    }
                }
            }
        }
    }

    if saw_pages_block || !pages.is_empty() {
        pages
    } else {
        fallback_pages
    }
}

fn extract_ofd_page_text(content_xml: &str) -> String {
    let mut out = String::new();
    let mut rest = content_xml.trim_start_matches('\u{feff}');
    let mut in_text_object = false;
    let mut last_y: Option<f64> = None;
    let mut wrote_in_object = false;
    const MAX_OUT_BYTES: usize = MAX_EXTRACTED_CHARS * 4;

    while !rest.is_empty() {
        if out.len() >= MAX_OUT_BYTES {
            break;
        }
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
        if tag.local.eq_ignore_ascii_case("TextObject") {
            if tag.closing {
                if wrote_in_object && !out.ends_with('\n') {
                    out.push('\n');
                }
                in_text_object = false;
                last_y = None;
                wrote_in_object = false;
            } else if !tag.self_closing {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                in_text_object = true;
                last_y = None;
                wrote_in_object = false;
            }
            continue;
        }
        if !tag.closing && !tag.self_closing && tag.local.eq_ignore_ascii_case("TextCode") {
            let cur_y = find_xml_attr_ci(tag.raw, "Y").and_then(|v| v.trim().parse::<f64>().ok());
            let (inner, next) = take_until_close_local(rest, "TextCode");
            rest = next;
            let text = plain_inner(inner);
            if text.is_empty() {
                continue;
            }
            if in_text_object {
                if wrote_in_object {
                    if let (Some(prev), Some(curr)) = (last_y, cur_y) {
                        if (curr - prev).abs() > 1.5 && !out.ends_with('\n') {
                            out.push('\n');
                        }
                    }
                }
                out.push_str(&text);
                wrote_in_object = true;
                if cur_y.is_some() {
                    last_y = cur_y;
                }
            } else {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&text);
                out.push('\n');
            }
        }
    }
    normalize_extracted(&out)
}

fn ofd_page_numeric_sort_key(path: &str) -> (String, u64, String) {
    let lower = path.to_ascii_lowercase();
    let num = lower
        .split('/')
        .find_map(|seg| {
            seg.strip_prefix("page_")
                .or_else(|| seg.strip_prefix("page"))
                .and_then(|s| s.parse::<u64>().ok())
        })
        .unwrap_or(u64::MAX);
    let prefix = lower
        .split('/')
        .next()
        .unwrap_or("")
        .to_string();
    (prefix, num, lower)
}

/// Extracts structured page-by-page text from an OFD (GB/T 33190) ZIP+XML document.
fn extract_ofd_package(raw: &[u8]) -> CoreResult<String> {
    let mut archive = open_zip(raw)?;
    let mut total_xml_bytes = 0u64;

    let mut page_paths: Vec<String> = Vec::new();
    if let Some(ofd_bytes) = read_zip_named(&mut archive, "OFD.xml", &mut total_xml_bytes)? {
        let ofd_xml = decode_xml_bytes(&ofd_bytes);
        let doc_roots = parse_ofd_doc_roots(&ofd_xml);
        for doc_root in doc_roots {
            let resolved_doc = resolve_zip_member_path("", &doc_root)?;
            let doc_dir = parent_zip_dir(&resolved_doc).to_string();
            let Some(doc_bytes) =
                read_zip_named(&mut archive, &resolved_doc, &mut total_xml_bytes)?
            else {
                continue;
            };
            let doc_xml = decode_xml_bytes(&doc_bytes);
            let locs = parse_ofd_page_locations(&doc_xml);
            for loc in locs {
                let candidate = resolve_zip_member_path(&doc_dir, &loc)?;
                page_paths.push(candidate);
                if page_paths.len() >= MAX_OFD_PAGES {
                    break;
                }
            }
            if page_paths.len() >= MAX_OFD_PAGES {
                break;
            }
        }
    }

    // Fallback when OFD.xml is missing or lacks DocRoot/BaseLoc entries: scan for Pages/Page_*/Content.xml.
    if page_paths.is_empty() {
        let mut discovered: Vec<String> = Vec::new();
        for i in 0..archive.len() {
            let Some(raw_name) = archive.name_for_index(i) else {
                continue;
            };
            let norm = raw_name.replace('\\', "/");
            let lower = norm.to_ascii_lowercase();
            if lower.ends_with("/content.xml") && lower.contains("page") {
                discovered.push(norm);
            }
        }
        discovered.sort_by_key(|p| ofd_page_numeric_sort_key(p));
        discovered.truncate(MAX_OFD_PAGES);
        page_paths = discovered;
    }

    if page_paths.is_empty() {
        return Err(CoreError::ParseError(
            "OFD 压缩包中缺少有效的 OFD.xml 或页面内容 / OFD package is missing valid OFD.xml or page content"
                .into(),
        ));
    }

    let mut out = String::new();
    let mut total_chars = 0usize;
    let mut found_any_page_xml = false;

    for (idx, page_path) in page_paths.iter().enumerate() {
        let page_bytes = read_zip_named(&mut archive, page_path, &mut total_xml_bytes)?;
        let Some(bytes) = page_bytes else {
            continue;
        };
        found_any_page_xml = true;
        let xml = decode_xml_bytes(&bytes);
        let page_text = extract_ofd_page_text(&xml);
        if !out.is_empty() {
            out.push_str("\n\n");
            total_chars += 2;
        }
        let header = format!("--- Page {} ---", idx + 1);
        out.push_str(&header);
        total_chars += header.len();
        if !page_text.is_empty() {
            out.push('\n');
            out.push_str(&page_text);
            total_chars = total_chars.saturating_add(1 + page_text.chars().count());
        }
        if total_chars > MAX_EXTRACTED_CHARS {
            break;
        }
    }

    if !found_any_page_xml {
        return Err(CoreError::ParseError(
            "OFD 页面引用的 Content.xml 不存在 / Referenced OFD page Content.xml entries are missing"
                .into(),
        ));
    }

    Ok(out)
}

fn parse_epub_container_rootfile(container_xml: &str) -> Option<String> {
    let mut rest = container_xml.trim_start_matches('\u{feff}');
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
        let Some((raw, after)) = split_tag(rest) else {
            break;
        };
        rest = after;
        if raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }
        let tag = parse_tag(raw);
        if !tag.closing && tag.local.eq_ignore_ascii_case("rootfile") {
            if let Some(path) = find_xml_attr_ci(tag.raw, "full-path") {
                let trimmed = path.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

fn is_epub_readable_media_type(media_type: &str, href: &str) -> bool {
    let mt = media_type.trim().to_ascii_lowercase();
    if matches!(
        mt.as_str(),
        "application/xhtml+xml" | "text/html" | "application/x-dtbook+xml" | "text/xml"
    ) {
        return true;
    }
    if mt.is_empty() {
        let lower = href.split('#').next().unwrap_or(href).to_ascii_lowercase();
        return lower.ends_with(".xhtml")
            || lower.ends_with(".html")
            || lower.ends_with(".htm")
            || lower.ends_with(".xml");
    }
    false
}

fn parse_epub_opf_chapter_hrefs(opf_xml: &str) -> Vec<String> {
    let mut manifest: std::collections::HashMap<String, (String, String)> =
        std::collections::HashMap::new();
    let mut manifest_order: Vec<(String, String)> = Vec::new();
    let mut spine_ids: Vec<String> = Vec::new();
    let mut in_manifest = false;
    let mut in_spine = false;

    let mut rest = opf_xml.trim_start_matches('\u{feff}');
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
        let Some((raw, after)) = split_tag(rest) else {
            break;
        };
        rest = after;
        if raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }
        let tag = parse_tag(raw);
        if tag.local.eq_ignore_ascii_case("manifest") {
            if tag.closing {
                in_manifest = false;
            } else if !tag.self_closing {
                in_manifest = true;
            }
            continue;
        }
        if tag.local.eq_ignore_ascii_case("spine") {
            if tag.closing {
                in_spine = false;
            } else if !tag.self_closing {
                in_spine = true;
            }
            continue;
        }
        if in_manifest && !tag.closing && tag.local.eq_ignore_ascii_case("item") {
            if let (Some(id), Some(href)) = (
                find_xml_attr_ci(tag.raw, "id"),
                find_xml_attr_ci(tag.raw, "href"),
            ) {
                let media_type = find_xml_attr_ci(tag.raw, "media-type").unwrap_or_default();
                let id_trim = id.trim().to_string();
                let href_trim = href.trim().to_string();
                if !id_trim.is_empty() && !href_trim.is_empty() {
                    manifest_order.push((href_trim.clone(), media_type.clone()));
                    manifest.insert(id_trim, (href_trim, media_type));
                }
            }
            continue;
        }
        if in_spine && !tag.closing && tag.local.eq_ignore_ascii_case("itemref") {
            if let Some(idref) = find_xml_attr_ci(tag.raw, "idref") {
                let trimmed = idref.trim().to_string();
                if !trimmed.is_empty() && spine_ids.len() < MAX_EPUB_SPINE_ITEMS {
                    spine_ids.push(trimmed);
                }
            }
        }
    }

    let mut hrefs = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    if !spine_ids.is_empty() {
        for idref in spine_ids {
            if let Some((href, media_type)) = manifest.get(&idref) {
                if is_epub_readable_media_type(media_type, href) {
                    let dedup_key = href.split('#').next().unwrap_or(href).to_string();
                    if seen.insert(dedup_key) {
                        hrefs.push(href.clone());
                    }
                }
            }
        }
    } else {
        for (href, media_type) in manifest_order {
            if is_epub_readable_media_type(&media_type, &href) {
                let dedup_key = href.split('#').next().unwrap_or(&href).to_string();
                if seen.insert(dedup_key) {
                    hrefs.push(href);
                    if hrefs.len() >= MAX_EPUB_SPINE_ITEMS {
                        break;
                    }
                }
            }
        }
    }
    hrefs
}

fn push_collapsed_html_text(out: &mut String, text: &str, preserve_ws: bool) {
    if preserve_ws {
        out.push_str(text);
        return;
    }
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space {
            if !out.is_empty() && !out.ends_with(['\n', '\t', ' ']) {
                out.push(' ');
            }
            pending_space = false;
        }
        out.push(ch);
    }
    if pending_space && !out.is_empty() && !out.ends_with(['\n', '\t', ' ']) {
        out.push(' ');
    }
}

fn ensure_line_break(out: &mut String, double: bool) {
    pop_trailing_spaces(out);
    if out.is_empty() {
        return;
    }
    if double {
        if !out.ends_with("\n\n") {
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push('\n');
        }
    } else if !out.ends_with('\n') {
        out.push('\n');
    }
}

#[allow(clippy::cognitive_complexity)]
fn extract_xhtml_chapter_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html.trim_start_matches('\u{feff}');
    let mut skip_depth = 0i32;
    let mut pre_depth = 0i32;
    let mut cell_depth = 0i32;
    const MAX_OUT_BYTES: usize = MAX_EXTRACTED_CHARS * 4;

    while !rest.is_empty() {
        if out.len() >= MAX_OUT_BYTES {
            break;
        }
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
                if skip_depth == 0 {
                    push_collapsed_html_text(&mut out, &after_open[..end], pre_depth > 0);
                }
                rest = &after_open[end + 3..];
                continue;
            }
            if skip_depth == 0 {
                push_collapsed_html_text(&mut out, after_open, pre_depth > 0);
            }
            break;
        }
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            if skip_depth == 0 {
                let decoded = html_unescape(&rest[..end]);
                push_collapsed_html_text(&mut out, &decoded, pre_depth > 0);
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
        let lower = tag.local.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "head" | "script" | "style" | "noscript" | "title"
        ) {
            if tag.closing {
                skip_depth = (skip_depth - 1).max(0);
            } else if !tag.self_closing {
                skip_depth += 1;
            }
            continue;
        }
        if skip_depth > 0 {
            continue;
        }
        match lower.as_str() {
            "pre" => {
                if tag.closing {
                    pre_depth = (pre_depth - 1).max(0);
                    ensure_line_break(&mut out, true);
                } else if !tag.self_closing {
                    ensure_line_break(&mut out, true);
                    pre_depth += 1;
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                if tag.closing || !tag.self_closing {
                    ensure_line_break(&mut out, true);
                }
            }
            "p" | "div" | "section" | "article" | "blockquote" | "header" | "footer"
            | "aside" | "dt" | "dd" | "figcaption" | "caption" | "ul" | "ol" | "dl"
            | "table" => {
                if cell_depth == 0 {
                    if tag.closing {
                        ensure_line_break(&mut out, lower == "p" || lower == "blockquote");
                    } else if !tag.self_closing {
                        ensure_line_break(&mut out, false);
                    }
                } else if tag.closing {
                    pop_trailing_spaces(&mut out);
                    if !out.ends_with(['\t', '\n', ' ']) {
                        out.push(' ');
                    }
                }
            }
            "li" => {
                if tag.closing {
                    ensure_line_break(&mut out, false);
                } else if !tag.self_closing {
                    ensure_line_break(&mut out, false);
                    out.push_str("- ");
                }
            }
            "td" | "th" => {
                if tag.closing {
                    cell_depth = (cell_depth - 1).max(0);
                    pop_trailing_spaces(&mut out);
                    out.push('\t');
                } else if !tag.self_closing {
                    cell_depth += 1;
                }
            }
            "tr" => {
                if tag.closing {
                    pop_trailing_spaces(&mut out);
                    if out.ends_with('\t') {
                        out.pop();
                    }
                    ensure_line_break(&mut out, false);
                }
            }
            "br" => {
                pop_trailing_spaces(&mut out);
                out.push('\n');
            }
            "hr" => {
                ensure_line_break(&mut out, false);
                out.push_str("---\n");
            }
            _ => {}
        }
    }
    normalize_extracted(&out)
}

/// Extracts readable chapter text in `<spine>` reading order from an EPUB (ZIP+XML) e-book.
fn extract_epub_package(raw: &[u8]) -> CoreResult<String> {
    let mut archive = open_zip(raw)?;
    let mut total_xml_bytes = 0u64;

    let mut opf_path: Option<String> = None;
    if let Some(container_bytes) =
        read_zip_named(&mut archive, "META-INF/container.xml", &mut total_xml_bytes)?
    {
        let container_xml = decode_xml_bytes(&container_bytes);
        if let Some(full_path) = parse_epub_container_rootfile(&container_xml) {
            opf_path = Some(resolve_zip_member_path("", &full_path)?);
        }
    }

    if opf_path.is_none() {
        let mut candidates: Vec<String> = Vec::new();
        for i in 0..archive.len() {
            if let Some(raw_name) = archive.name_for_index(i) {
                let norm = raw_name.replace('\\', "/");
                if norm.to_ascii_lowercase().ends_with(".opf") {
                    candidates.push(norm);
                }
            }
        }
        candidates.sort();
        opf_path = candidates.into_iter().next();
    }

    let opf_path = opf_path.ok_or_else(|| {
        CoreError::ParseError(
            "EPUB 压缩包中缺少 META-INF/container.xml 或 .opf 清单 / EPUB package is missing META-INF/container.xml or root .opf manifest"
                .into(),
        )
    })?;

    let opf_bytes = read_zip_named(&mut archive, &opf_path, &mut total_xml_bytes)?
        .ok_or_else(|| {
            CoreError::ParseError(format!(
                "EPUB 压缩包中缺少根清单文件 {opf_path} / EPUB package is missing root manifest {opf_path}"
            ))
        })?;
    let opf_dir = parent_zip_dir(&opf_path).to_string();
    let opf_xml = decode_xml_bytes(&opf_bytes);
    let chapter_hrefs = parse_epub_opf_chapter_hrefs(&opf_xml);

    if chapter_hrefs.is_empty() {
        return Err(CoreError::ParseError(
            "EPUB 清单中未找到可读章节 / EPUB manifest contains no readable chapters".into(),
        ));
    }

    let mut chapters: Vec<String> = Vec::new();
    let mut total_chars = 0usize;
    for href in &chapter_hrefs {
        let resolved = resolve_zip_member_path(&opf_dir, href)?;
        let Some(ch_bytes) = read_zip_named(&mut archive, &resolved, &mut total_xml_bytes)? else {
            continue;
        };
        let html = decode_xml_bytes(&ch_bytes);
        let text = extract_xhtml_chapter_text(&html);
        if !text.is_empty() {
            total_chars = total_chars.saturating_add(text.chars().count());
            chapters.push(text);
            if total_chars > MAX_EXTRACTED_CHARS {
                break;
            }
        }
    }

    if chapters.is_empty() {
        return Err(CoreError::ParseError(
            "EPUB 章节中没有可提取的正文文本 / EPUB chapters contain no extractable body text"
                .into(),
        ));
    }

    if chapters.len() == 1 {
        return Ok(chapters.remove(0));
    }

    let mut out = String::new();
    for (idx, chapter) in chapters.iter().enumerate() {
        if idx > 0 {
            out.push_str("\n\n");
        }
        out.push_str(&format!("--- Chapter {} ---\n", idx + 1));
        out.push_str(chapter);
    }
    Ok(out)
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
    const MAX_OUT_BYTES: usize = MAX_EXTRACTED_CHARS * 4;
    while !rest.is_empty() {
        if out.len() >= MAX_OUT_BYTES {
            break;
        }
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

fn find_xml_attr(tag_raw: &str, local_key: &str) -> Option<String> {
    let bytes = tag_raw.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < len && bytes[i] == b'/' {
        return None;
    }
    // Skip tag name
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
        if attr_local == local_key {
            return Some(xml_unescape(&tag_raw[val_start..val_end]));
        }
    }
    None
}

fn parse_ooxml_bool_default_true(tag_raw: &str) -> bool {
    match find_xml_attr(tag_raw, "val") {
        None => true,
        Some(v) => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "none"
        ),
    }
}

fn parse_ooxml_heading_style(val: &str) -> Option<u8> {
    let trimmed = val.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower == "title" {
        return Some(1);
    }
    if lower == "subtitle" {
        return Some(2);
    }
    if let Some(rest) = lower.strip_prefix("heading") {
        let num = rest.trim_start_matches([' ', '-', '_']);
        if num.len() == 1 {
            let b = num.as_bytes()[0];
            if (b'1'..=b'6').contains(&b) {
                return Some(b - b'0');
            }
        }
    }
    if lower.len() == 2 && lower.starts_with('h') {
        let b = lower.as_bytes()[1];
        if (b'1'..=b'6').contains(&b) {
            return Some(b - b'0');
        }
    }
    if let Some(rest) = trimmed.strip_prefix("标题") {
        let num = rest.trim_start_matches([' ', '-', '_']);
        if num.len() == 1 {
            let b = num.as_bytes()[0];
            if (b'1'..=b'6').contains(&b) {
                return Some(b - b'0');
            }
        }
    }
    None
}

fn normalize_ooxml_align(val: &str) -> Option<&'static str> {
    match val.trim().to_ascii_lowercase().as_str() {
        "left" | "start" | "l" => Some("left"),
        "center" | "ctr" => Some("center"),
        "right" | "end" | "r" => Some("right"),
        "both" | "distribute" | "justify" | "just" | "dist" => Some("justify"),
        _ => None,
    }
}

fn normalize_ooxml_hex_color(val: &str) -> Option<String> {
    let cleaned = val.trim().trim_start_matches('#');
    if cleaned.len() == 6 && cleaned.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(format!("#{}", cleaned.to_ascii_uppercase()))
    } else {
        None
    }
}

fn format_tenths_pt(tenths: u32) -> String {
    if tenths.is_multiple_of(10) {
        format!("{}pt", tenths / 10)
    } else {
        format!("{}.{}pt", tenths / 10, tenths % 10)
    }
}

#[derive(Default)]
struct CellMergeState {
    colspan: Option<u32>,
    vmerge: Option<&'static str>,
    markers_emitted: bool,
}

impl CellMergeState {
    fn format_markers(&self) -> String {
        let mut parts = Vec::new();
        if let Some(cs) = self.colspan {
            if cs > 1 {
                parts.push(format!("[colspan={cs}]"));
            }
        }
        if let Some(vm) = self.vmerge {
            parts.push(format!("[vMerge={vm}]"));
        }
        parts.join(" ")
    }
}

#[derive(Default, Clone)]
struct RunStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    font: Option<String>,
    size_tenths_pt: Option<u32>,
    color: Option<String>,
}

impl RunStyle {
    fn format(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if self.bold {
            parts.push("bold".into());
        }
        if self.italic {
            parts.push("italic".into());
        }
        if self.underline {
            parts.push("underline".into());
        }
        if self.strike {
            parts.push("strike".into());
        }
        if let Some(ref font) = self.font {
            if !font.is_empty() {
                parts.push(format!("font={font}"));
            }
        }
        if let Some(sz) = self.size_tenths_pt {
            if sz > 0 {
                parts.push(format!("size={}", format_tenths_pt(sz)));
            }
        }
        if let Some(ref color) = self.color {
            parts.push(format!("color={color}"));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(", "))
        }
    }
}

#[derive(Default)]
struct ParagraphState {
    heading: Option<u8>,
    align: Option<&'static str>,
    indent_tenths_pt: Option<u32>,
    buf: String,
    active_style: Option<String>,
    has_visible_text: bool,
}

fn apply_pptx_ppr_attrs(tag_raw: &str, para: &mut ParagraphState) {
    if let Some(algn) = find_xml_attr(tag_raw, "algn") {
        if let Some(norm) = normalize_ooxml_align(&algn) {
            para.align = Some(norm);
        }
    }
    let indent_emu = find_xml_attr(tag_raw, "marL")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&v| v > 0)
        .or_else(|| {
            find_xml_attr(tag_raw, "indent")
                .and_then(|s| s.trim().parse::<i64>().ok())
                .filter(|&v| v > 0)
        });
    if let Some(emu) = indent_emu {
        let tenths = ((emu as u64).saturating_mul(10).saturating_add(6350) / 12_700) as u32;
        if tenths > 0 {
            para.indent_tenths_pt = Some(tenths);
        }
    }
}

fn apply_pptx_rpr_attrs(tag_raw: &str, run: &mut RunStyle) {
    if let Some(b) = find_xml_attr(tag_raw, "b") {
        run.bold = matches!(b.trim().to_ascii_lowercase().as_str(), "1" | "true");
    }
    if let Some(i) = find_xml_attr(tag_raw, "i") {
        run.italic = matches!(i.trim().to_ascii_lowercase().as_str(), "1" | "true");
    }
    if let Some(u) = find_xml_attr(tag_raw, "u") {
        let low = u.trim().to_ascii_lowercase();
        run.underline = !low.is_empty() && low != "none" && low != "0" && low != "false";
    }
    if let Some(s) = find_xml_attr(tag_raw, "strike") {
        let low = s.trim().to_ascii_lowercase();
        run.strike = !low.is_empty() && low != "nostrike" && low != "none" && low != "0";
    }
    if let Some(sz) = find_xml_attr(tag_raw, "sz") {
        if let Ok(hundredths) = sz.trim().parse::<u32>() {
            if hundredths > 0 {
                run.size_tenths_pt = Some(hundredths.saturating_add(5) / 10);
            }
        }
    }
}

/// Rich WordprocessingML / DrawingML extraction emitting deterministic heading, alignment/indent,
/// run-style, and table-merge (`colspan`/`vMerge`) annotations. Mirrors `ui/src/utils/documentText.ts`.
#[allow(clippy::cognitive_complexity)]
fn extract_ooxml_rich(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml.trim_start_matches('\u{feff}');
    let mut del_depth = 0i32;
    let mut fallback_depth = 0i32;
    let mut shape_depth = 0i32;
    let mut shape_heading: Option<u8> = None;
    let mut cell_stack: Vec<CellMergeState> = Vec::new();
    let mut in_tc_pr = false;
    let mut in_para = false;
    let mut in_p_pr = false;
    let mut in_run = false;
    let mut in_r_pr = false;
    let mut in_solid_fill = false;
    let mut para = ParagraphState::default();
    let mut current_run = RunStyle::default();
    const MAX_OUT_BYTES: usize = MAX_EXTRACTED_CHARS * 4;

    while !rest.is_empty() {
        if out.len() >= MAX_OUT_BYTES {
            break;
        }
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
                in_tc_pr = false;
                let popped = cell_stack.pop();
                if del_depth == 0 && fallback_depth == 0 {
                    if let Some(cell) = popped {
                        if !cell.markers_emitted {
                            let markers = cell.format_markers();
                            if !markers.is_empty() {
                                out.push_str(&markers);
                            }
                        }
                    }
                    pop_trailing_spaces(&mut out);
                    out.push('\t');
                }
            } else if !tag.self_closing {
                let mut cell = CellMergeState::default();
                if let Some(gs) = find_xml_attr(tag.raw, "gridSpan")
                    .and_then(|v| v.trim().parse::<u32>().ok())
                {
                    if gs > 1 {
                        cell.colspan = Some(gs);
                    }
                }
                if let Some(rs) = find_xml_attr(tag.raw, "rowSpan")
                    .and_then(|v| v.trim().parse::<u32>().ok())
                {
                    if rs > 1 {
                        cell.vmerge = Some("start");
                    }
                }
                if let Some(vm) = find_xml_attr(tag.raw, "vMerge") {
                    if matches!(vm.trim().to_ascii_lowercase().as_str(), "1" | "true") {
                        cell.vmerge = Some("cont");
                    }
                }
                cell_stack.push(cell);
            }
            continue;
        }
        if del_depth > 0 || fallback_depth > 0 {
            continue;
        }

        // PowerPoint shape / placeholder heading detection
        if tag.local == "sp" {
            if tag.closing {
                shape_depth = (shape_depth - 1).max(0);
                if shape_depth == 0 {
                    shape_heading = None;
                }
            } else if !tag.self_closing {
                shape_depth += 1;
            }
            continue;
        }
        if !tag.closing && tag.local == "ph" && shape_depth > 0 {
            if let Some(ph_type) = find_xml_attr(tag.raw, "type") {
                match ph_type.trim().to_ascii_lowercase().as_str() {
                    "title" | "ctrtitle" => shape_heading = Some(1),
                    "subtitle" => shape_heading = Some(2),
                    _ => {}
                }
            }
            continue;
        }

        // Table cell properties (<w:tcPr>)
        if tag.local == "tcPr" {
            if tag.closing {
                in_tc_pr = false;
            } else if !tag.self_closing {
                in_tc_pr = true;
            }
            continue;
        }
        if in_tc_pr && !tag.closing {
            if let Some(cell) = cell_stack.last_mut() {
                if tag.local == "gridSpan" {
                    if let Some(n) = find_xml_attr(tag.raw, "val")
                        .and_then(|v| v.trim().parse::<u32>().ok())
                    {
                        if n > 1 {
                            cell.colspan = Some(n);
                        }
                    }
                } else if tag.local == "vMerge" {
                    let val = find_xml_attr(tag.raw, "val");
                    if val
                        .as_deref()
                        .is_some_and(|v| v.trim().eq_ignore_ascii_case("restart"))
                    {
                        cell.vmerge = Some("start");
                    } else {
                        cell.vmerge = Some("cont");
                    }
                }
            }
            continue;
        }

        if tag.closing && (tag.local == "tr" || tag.local == "table-row") {
            pop_trailing_spaces(&mut out);
            out.push('\n');
            continue;
        }

        // Paragraph boundaries (<w:p> / <a:p> / <h>)
        if tag.local == "p" || tag.local == "h" {
            if tag.closing {
                in_para = false;
                in_p_pr = false;
                in_run = false;
                in_r_pr = false;
                in_solid_fill = false;
                current_run = RunStyle::default();

                if para.has_visible_text || !para.buf.trim().is_empty() {
                    if let Some(cell) = cell_stack.last_mut() {
                        if !cell.markers_emitted {
                            let markers = cell.format_markers();
                            if !markers.is_empty() {
                                out.push_str(&markers);
                                out.push(' ');
                            }
                            cell.markers_emitted = true;
                        }
                    }
                    let mut prefixes: Vec<String> = Vec::new();
                    if let Some(lvl) = para.heading {
                        prefixes.push(format!("[H{lvl}]"));
                    }
                    let mut align_parts: Vec<String> = Vec::new();
                    if let Some(al) = para.align {
                        align_parts.push(al.to_string());
                    }
                    if let Some(ind) = para.indent_tenths_pt {
                        align_parts.push(format!("indent={}", format_tenths_pt(ind)));
                    }
                    if !align_parts.is_empty() {
                        prefixes.push(format!("[Align: {}]", align_parts.join(", ")));
                    }
                    if !prefixes.is_empty() {
                        out.push_str(&prefixes.join(" "));
                        out.push(' ');
                    }
                    out.push_str(&para.buf);
                    out.push(if !cell_stack.is_empty() { ' ' } else { '\n' });
                } else if cell_stack.is_empty() {
                    out.push('\n');
                }
                para = ParagraphState::default();
            } else if tag.self_closing {
                if cell_stack.is_empty() {
                    out.push('\n');
                }
            } else {
                in_para = true;
                in_p_pr = false;
                para = ParagraphState {
                    heading: shape_heading,
                    ..ParagraphState::default()
                };
            }
            continue;
        }

        // Paragraph properties (<w:pPr> / <a:pPr>)
        if tag.local == "pPr" {
            if tag.closing {
                in_p_pr = false;
            } else if in_para {
                apply_pptx_ppr_attrs(tag.raw, &mut para);
                if !tag.self_closing {
                    in_p_pr = true;
                }
            }
            continue;
        }
        if in_p_pr && !tag.closing {
            match tag.local {
                "pStyle" => {
                    if let Some(val) = find_xml_attr(tag.raw, "val") {
                        if let Some(lvl) = parse_ooxml_heading_style(&val) {
                            para.heading = Some(lvl);
                        }
                    }
                }
                "outlineLvl" => {
                    if para.heading.is_none() {
                        if let Some(n) = find_xml_attr(tag.raw, "val")
                            .and_then(|v| v.trim().parse::<u8>().ok())
                        {
                            if n <= 5 {
                                para.heading = Some(n + 1);
                            }
                        }
                    }
                }
                "jc" => {
                    if let Some(val) = find_xml_attr(tag.raw, "val") {
                        if let Some(norm) = normalize_ooxml_align(&val) {
                            para.align = Some(norm);
                        }
                    }
                }
                "ind" => {
                    let twips = find_xml_attr(tag.raw, "left")
                        .and_then(|s| s.trim().parse::<i64>().ok())
                        .filter(|&v| v > 0)
                        .or_else(|| {
                            find_xml_attr(tag.raw, "start")
                                .and_then(|s| s.trim().parse::<i64>().ok())
                                .filter(|&v| v > 0)
                        })
                        .or_else(|| {
                            find_xml_attr(tag.raw, "firstLine")
                                .and_then(|s| s.trim().parse::<i64>().ok())
                                .filter(|&v| v > 0)
                        })
                        .or_else(|| {
                            find_xml_attr(tag.raw, "hanging")
                                .and_then(|s| s.trim().parse::<i64>().ok())
                                .filter(|&v| v > 0)
                        });
                    if let Some(tw) = twips {
                        let tenths = ((tw as u64).saturating_mul(10).saturating_add(10) / 20) as u32;
                        if tenths > 0 {
                            para.indent_tenths_pt = Some(tenths);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }

        // Run boundaries (<w:r> / <a:r>)
        if tag.local == "r" {
            if tag.closing {
                in_run = false;
                in_r_pr = false;
                in_solid_fill = false;
                current_run = RunStyle::default();
            } else if !tag.self_closing {
                in_run = true;
                in_r_pr = false;
                in_solid_fill = false;
                current_run = RunStyle::default();
            }
            continue;
        }

        // Run properties (<w:rPr> / <a:rPr>) — only inside an active run (never paragraph-mark rPr in pPr)
        if tag.local == "rPr" {
            if tag.closing {
                in_r_pr = false;
                in_solid_fill = false;
            } else if in_run && !in_p_pr {
                apply_pptx_rpr_attrs(tag.raw, &mut current_run);
                if !tag.self_closing {
                    in_r_pr = true;
                }
            }
            continue;
        }
        if in_r_pr {
            if tag.local == "solidFill" {
                if tag.closing {
                    in_solid_fill = false;
                } else if !tag.self_closing {
                    in_solid_fill = true;
                }
                continue;
            }
            if !tag.closing {
                match tag.local {
                    "b" => current_run.bold = parse_ooxml_bool_default_true(tag.raw),
                    "i" => current_run.italic = parse_ooxml_bool_default_true(tag.raw),
                    "u" => {
                        let val = find_xml_attr(tag.raw, "val");
                        current_run.underline = match val {
                            None => true,
                            Some(v) => !matches!(
                                v.trim().to_ascii_lowercase().as_str(),
                                "none" | "0" | "false"
                            ),
                        };
                    }
                    "strike" | "dstrike" => {
                        current_run.strike = parse_ooxml_bool_default_true(tag.raw);
                    }
                    "rFonts" => {
                        let picked = find_xml_attr(tag.raw, "ascii")
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| {
                                find_xml_attr(tag.raw, "eastAsia").filter(|s| !s.trim().is_empty())
                            })
                            .or_else(|| {
                                find_xml_attr(tag.raw, "hAnsi").filter(|s| !s.trim().is_empty())
                            })
                            .or_else(|| {
                                find_xml_attr(tag.raw, "cs").filter(|s| !s.trim().is_empty())
                            });
                        if let Some(font) = picked {
                            current_run.font = Some(font.trim().to_string());
                        }
                    }
                    "latin" => {
                        if let Some(tf) = find_xml_attr(tag.raw, "typeface") {
                            let t = tf.trim();
                            if !t.is_empty() && !t.starts_with('+') {
                                current_run.font = Some(t.to_string());
                            }
                        }
                    }
                    "ea" => {
                        if current_run.font.is_none() {
                            if let Some(tf) = find_xml_attr(tag.raw, "typeface") {
                                let t = tf.trim();
                                if !t.is_empty() && !t.starts_with('+') {
                                    current_run.font = Some(t.to_string());
                                }
                            }
                        }
                    }
                    "sz" => {
                        if let Some(hp) = find_xml_attr(tag.raw, "val")
                            .and_then(|v| v.trim().parse::<u32>().ok())
                        {
                            if hp > 0 {
                                current_run.size_tenths_pt = Some(hp.saturating_mul(5));
                            }
                        }
                    }
                    "szCs" => {
                        if current_run.size_tenths_pt.is_none() {
                            if let Some(hp) = find_xml_attr(tag.raw, "val")
                                .and_then(|v| v.trim().parse::<u32>().ok())
                            {
                                if hp > 0 {
                                    current_run.size_tenths_pt = Some(hp.saturating_mul(5));
                                }
                            }
                        }
                    }
                    "color" => {
                        if let Some(val) = find_xml_attr(tag.raw, "val") {
                            if let Some(hex) = normalize_ooxml_hex_color(&val) {
                                current_run.color = Some(hex);
                            }
                        }
                    }
                    "srgbClr" if in_solid_fill => {
                        if let Some(val) = find_xml_attr(tag.raw, "val") {
                            if let Some(hex) = normalize_ooxml_hex_color(&val) {
                                current_run.color = Some(hex);
                            }
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }

        if !tag.closing && (tag.local == "tab" || tag.local == "br" || tag.local == "cr") {
            let ch = if tag.local == "tab" { '\t' } else { '\n' };
            if in_para {
                para.buf.push(ch);
            } else {
                out.push(ch);
            }
            continue;
        }
        if !tag.closing && tag.local == "t" && !tag.self_closing {
            let (inner, next) = take_until_close_t(rest);
            rest = next;
            let txt = plain_inner(inner);
            if txt.is_empty() {
                continue;
            }
            if in_para {
                if !txt.trim().is_empty() {
                    para.has_visible_text = true;
                    let run_style = current_run.format();
                    if run_style != para.active_style {
                        if !para.buf.is_empty() && !para.buf.ends_with([' ', '\t', '\n']) {
                            para.buf.push(' ');
                        }
                        match &run_style {
                            Some(s) => para.buf.push_str(&format!("[Style: {s}]")),
                            None => para.buf.push_str("[/Style]"),
                        }
                        if !txt.starts_with([' ', '\t', '\n']) {
                            para.buf.push(' ');
                        }
                        para.active_style = run_style;
                    }
                }
                para.buf.push_str(&txt);
            } else {
                out.push_str(&txt);
            }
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
            let Some((raw, after)) = split_tag(&rest[i..]) else {
                // No closing `>` anywhere in remainder — avoid O(N^2) rescanning repeated `</`.
                return (rest, "");
            };
            if local_name(raw.trim().trim_start_matches('/')) == "t" {
                return (&rest[..i], after);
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
    const MAX_OUT_BYTES: usize = MAX_EXTRACTED_CHARS * 4;
    while !rest.is_empty() {
        if out.len() >= MAX_OUT_BYTES {
            break;
        }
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
                .clamp(1, 200) as usize;
            let rem = MAX_OUT_BYTES.saturating_sub(out.len());
            let emit = count.min(rem);
            for _ in 0..emit {
                out.push(' ');
            }
        }
    }
    out
}

fn try_decrypt_pdf_if_needed(
    slice: &[u8],
    password: Option<&str>,
) -> Result<Option<Vec<u8>>, CoreError> {
    // Fast-path: per ISO 32000-1, encrypted PDFs declare `/Encrypt` in their trailer/xref dict.
    // Skipping `lopdf::Document::load_mem` on unencrypted PDFs avoids double-parsing every PDF.
    if password.is_none() && !slice.windows(8).any(|w| w == b"/Encrypt") {
        return Ok(None);
    }
    let load_res = crate::with_suppressed_panic_hook(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            lopdf::Document::load_mem(slice)
        }))
    });
    let Ok(Ok(mut doc)) = load_res else {
        return Ok(None);
    };
    if !doc.is_encrypted() {
        return Ok(None);
    }
    let pwd = password.unwrap_or("");
    let decrypt_res = crate::with_suppressed_panic_hook(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| doc.decrypt(pwd)))
    });
    match decrypt_res {
        Ok(Ok(())) => {
            let mut buf = Vec::new();
            if doc.save_to(&mut buf).is_ok() && !buf.is_empty() {
                Ok(Some(buf))
            } else {
                Ok(None)
            }
        }
        _ => {
            if password.is_some_and(|p| !p.is_empty()) {
                Err(CoreError::ParseError(format!(
                    "{PDF_ENCRYPTED_ERROR_TAG} PDF 密码不正确，请重新输入 / Incorrect PDF password, please try again"
                )))
            } else {
                Err(CoreError::ParseError(format!(
                    "{PDF_ENCRYPTED_ERROR_TAG} PDF 已加密，请输入打开密码 / This PDF is encrypted; enter its password to unlock"
                )))
            }
        }
    }
}

struct PdfWorkerSlot;
impl Drop for PdfWorkerSlot {
    fn drop(&mut self) {
        ACTIVE_PDF_WORKERS.fetch_sub(1, Ordering::SeqCst);
    }
}

#[allow(clippy::cognitive_complexity)]
fn extract_pdf_with_options(raw: &[u8], opts: &DocumentExtractOptions) -> CoreResult<String> {
    if raw.len() > MAX_PDF_INPUT_BYTES {
        return Err(CoreError::FileTooLarge(
            "PDF 超过 64MB 正文提取安全上限，请改用十六进制对比 / PDF exceeds 64MB extraction limit; use Hex Compare".into(),
        ));
    }
    let head = &raw[..raw.len().min(1024)];
    let Some(pdf_pos) = head.windows(5).position(|w| w == b"%PDF-") else {
        return Err(CoreError::ParseError(
            "不是有效的 PDF / Not a valid PDF".into(),
        ));
    };

    // Guard concurrent parser workers so malformed hanging PDFs (including `/Encrypt` decryption)
    // cannot exhaust thread/RAM budgets or run outside the 8 MB stack & timeout boundary.
    // Wait briefly if parallel callers burst past the slot cap before rejecting.
    let mut acquired = false;
    for attempt in 0..100 {
        let prev_workers = ACTIVE_PDF_WORKERS.fetch_add(1, Ordering::SeqCst);
        if prev_workers < MAX_CONCURRENT_PDF_WORKERS {
            acquired = true;
            break;
        }
        ACTIVE_PDF_WORKERS.fetch_sub(1, Ordering::SeqCst);
        if attempt < 99 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if !acquired {
        return Err(CoreError::ParseError(
            "当前有过多 PDF 正在后台解析，请稍后重试 / Too many PDF extractions in progress; please retry shortly".into(),
        ));
    }

    let raw_primary = raw[pdf_pos..].to_vec();
    let payload_fallback = if pdf_pos > 0 {
        Some(raw.to_vec())
    } else {
        None
    };
    let pdf_password = opts.pdf_password.clone();
    let timeout_secs = opts.pdf_timeout_secs.clamp(1, 120);

    let (tx, rx) = mpsc::channel::<CoreResult<String>>();
    let spawn_res = std::thread::Builder::new()
        .name("pdf-extract-worker".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let _slot = PdfWorkerSlot;
            // Decrypt password-protected PDFs inside the bounded worker thread.
            let payload_primary = match try_decrypt_pdf_if_needed(&raw_primary, pdf_password.as_deref()) {
                Ok(Some(buf)) => buf,
                Ok(None) => raw_primary,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            let run_one = |slice: &[u8]| {
                crate::with_suppressed_panic_hook(|| {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        pdf_extract::extract_text_from_mem(slice)
                    }))
                })
            };
            let mut caught = run_one(&payload_primary);
            if !matches!(caught, Ok(Ok(_))) {
                if let Some(fb) = payload_fallback.as_deref() {
                    let fallback = run_one(fb);
                    if matches!(fallback, Ok(Ok(_))) {
                        caught = fallback;
                    }
                }
            }
            let mapped = match caught {
                Ok(Ok(text)) => Ok(text.replace('\u{c}', "\n\n")),
                Ok(Err(err)) => {
                    let msg = err.to_string();
                    let lower = msg.to_ascii_lowercase();
                    if lower.contains("encrypt")
                        || lower.contains("password")
                        || lower.contains("decrypt")
                    {
                        Err(CoreError::ParseError(format!(
                            "{PDF_ENCRYPTED_ERROR_TAG} PDF 已加密，请输入打开密码 / This PDF is encrypted; enter its password to unlock"
                        )))
                    } else {
                        Err(CoreError::ParseError(format!(
                            "无法从 PDF 提取文本层（可能是扫描件或无文本）: {msg} / Could not extract a PDF text layer (it may be a scan)"
                        )))
                    }
                }
                Err(_) => Err(CoreError::ParseError(
                    "PDF 使用了当前引擎尚未支持的编码（例如部分中文预定义 CMap）。请另存为 DOCX，或改用十六进制对比。 / This PDF encoding is not supported yet. Save as DOCX or open Hex Compare."
                        .into(),
                )),
            };
            let _ = tx.send(mapped);
        });

    if let Err(err) = spawn_res {
        ACTIVE_PDF_WORKERS.fetch_sub(1, Ordering::SeqCst);
        return Err(CoreError::Internal(format!(
            "无法启动 PDF 解析线程 / Failed to spawn PDF worker: {err}"
        )));
    }

    let extracted_res = match rx.recv_timeout(Duration::from_secs(timeout_secs)) {
        Ok(res) => res,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            return Err(CoreError::ParseError(format!(
                "PDF 解析超时（超过 {timeout_secs} 秒，文件可能构造畸形或过于复杂）。请另存为 DOCX 或改用十六进制对比 / PDF extraction timed out after {timeout_secs}s (malformed or overly complex PDF). Save as DOCX or use Hex Compare."
            )));
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            return Err(CoreError::ParseError(
                "PDF 解析工作线程意外中止 / PDF worker terminated unexpectedly".into(),
            ));
        }
    };
    match extracted_res {
        Ok(text) if !text.trim().is_empty() => Ok(text),
        Ok(_) => {
            if opts.enable_ocr_fallback {
                return run_pdf_ocr_fallback(raw, opts);
            }
            Err(CoreError::ParseError(
                "PDF 中没有可提取的文本层，可能是扫描件。请开启本地离线 OCR 或改用视觉对比 / 十六进制对比。 / This PDF has no extractable text layer (it may be a scan). Enable local offline OCR or use visual comparison."
                    .into(),
            ))
        }
        Err(err) => {
            let msg = err.to_string();
            if opts.enable_ocr_fallback && !msg.contains(PDF_ENCRYPTED_ERROR_TAG) {
                if let Ok(ocr_text) = run_pdf_ocr_fallback(raw, opts) {
                    return Ok(ocr_text);
                }
            }
            Err(err)
        }
    }
}

fn run_pdf_ocr_fallback(raw: &[u8], opts: &DocumentExtractOptions) -> CoreResult<String> {
    let tmp = crate::ocr::TempDirGuard::new("doc-pdf-ocr")?;
    let tmp_pdf = tmp.path().join("scan.pdf");
    std::fs::write(&tmp_pdf, raw)?;
    let ocr_opts = crate::ocr::OcrOptions {
        language: opts.ocr_language.clone(),
        custom_binary_path: opts.ocr_binary_path.clone(),
        pdf_password: opts.pdf_password.clone(),
        ..crate::ocr::OcrOptions::default()
    };
    let res = crate::ocr::run_local_ocr_on_pdf(&tmp_pdf, &ocr_opts)?;
    if res.text.trim().is_empty() {
        return Err(CoreError::ParseError(
            "本地离线 OCR 未能从此扫描 PDF 识别出文字内容 / Local offline OCR did not recognize any text from this PDF"
                .into(),
        ));
    }
    Ok(res.text)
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
    const MAX_OUT_BYTES: usize = MAX_EXTRACTED_CHARS * 4;
    const MAX_RTF_STACK_DEPTH: usize = 2048;
    let mut i = 0usize;
    while i < data.len() {
        if out.len().saturating_add(pending.len()) >= MAX_OUT_BYTES {
            break;
        }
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
                if stack.len() >= MAX_RTF_STACK_DEPTH {
                    return Err(CoreError::ParseError(
                        "RTF 嵌套层级超过安全上限 / RTF nesting depth exceeds safety limit".into(),
                    ));
                }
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
            if let Ok(byte) =
                u8::from_str_radix(std::str::from_utf8(&data[j + 1..j + 3]).unwrap_or(""), 16)
            {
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
                        let scalar =
                            0x10000 + (((hi as u32) - 0xD800) << 10) + ((u as u32) - 0xDC00);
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

const CFBF_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const CFBF_MAX_REG_SECT: u32 = 0xFFFF_FFFA;
const CFBF_END_OF_CHAIN: u32 = 0xFFFF_FFFE;
const CFBF_FREE_SECT: u32 = 0xFFFF_FFFF;
const CFBF_MAX_DIFAT_SECTORS: usize = 4096;
const PPT_MAX_RECORD_DEPTH: usize = 32;

#[inline]
fn u16_le(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

#[inline]
fn u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
fn u64_le(buf: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        buf[off],
        buf[off + 1],
        buf[off + 2],
        buf[off + 3],
        buf[off + 4],
        buf[off + 5],
        buf[off + 6],
        buf[off + 7],
    ])
}

struct SectorBitSet(Vec<u64>);

impl SectorBitSet {
    fn new(len: usize) -> Self {
        Self(vec![0u64; len.div_ceil(64)])
    }

    /// Marks `idx` as visited; returns `false` if already visited or out of bounds.
    fn mark(&mut self, idx: usize) -> bool {
        let word = idx >> 6;
        let bit = 1u64 << (idx & 63);
        let Some(slot) = self.0.get_mut(word) else {
            return false;
        };
        if (*slot & bit) != 0 {
            return false;
        }
        *slot |= bit;
        true
    }
}

struct CfbfDirEntry {
    name: String,
    obj_type: u8,
    start_sector: u32,
    size: u64,
}

/// Pure-Rust, cycle-checked and size-capped OLE2 / CFBF (Compound File Binary Format) reader.
struct CfbfArchive<'a> {
    raw: &'a [u8],
    sector_size: usize,
    mini_sector_shift: u16,
    mini_stream_cutoff: u32,
    first_mini_fat_sector: u32,
    num_mini_fat_sectors: u32,
    total_sectors: usize,
    fat: Vec<u32>,
    entries: Vec<CfbfDirEntry>,
}

fn cfbf_sector_exact(raw: &[u8], sector_size: usize, sid: u32) -> CoreResult<&[u8]> {
    let off = (sid as usize)
        .checked_add(1)
        .and_then(|s| s.checked_mul(sector_size))
        .ok_or_else(|| {
            CoreError::ParseError("OLE2 扇区偏移溢出 / OLE2 sector offset overflow".into())
        })?;
    let end = off.checked_add(sector_size).ok_or_else(|| {
        CoreError::ParseError("OLE2 扇区偏移溢出 / OLE2 sector offset overflow".into())
    })?;
    raw.get(off..end).ok_or_else(|| {
        CoreError::ParseError("OLE2 文件被截断或扇区越界 / Truncated OLE2 compound file".into())
    })
}

impl<'a> CfbfArchive<'a> {
    fn parse(raw: &'a [u8]) -> CoreResult<Self> {
        if raw.len() < 512 || !raw.starts_with(&CFBF_MAGIC) {
            return Err(CoreError::ParseError(
                "不是有效的 OLE2/CFBF 复合文档 / Not a valid OLE2/CFBF compound file".into(),
            ));
        }
        if u16_le(raw, 0x1C) != 0xFFFE {
            return Err(CoreError::ParseError(
                "不支持的 OLE2 字节序 / Unsupported OLE2 byte order".into(),
            ));
        }
        let sector_shift = u16_le(raw, 0x1E);
        if sector_shift != 9 && sector_shift != 12 {
            return Err(CoreError::ParseError(format!(
                "无效的 OLE2 扇区大小位移: {sector_shift} / Invalid OLE2 sector shift: {sector_shift}"
            )));
        }
        let sector_size = 1usize << sector_shift;
        if raw.len() < sector_size {
            return Err(CoreError::ParseError(
                "OLE2 文件头不完整 / Incomplete OLE2 header".into(),
            ));
        }
        let mini_sector_shift = u16_le(raw, 0x20);
        if !(4..sector_shift).contains(&mini_sector_shift) {
            return Err(CoreError::ParseError(format!(
                "无效的 OLE2 Mini 扇区位移: {mini_sector_shift} / Invalid OLE2 mini-sector shift: {mini_sector_shift}"
            )));
        }

        let num_fat_sectors = u32_le(raw, 0x2C) as usize;
        let dir_first_sector = u32_le(raw, 0x30);
        let mini_stream_cutoff = u32_le(raw, 0x38);
        let first_mini_fat_sector = u32_le(raw, 0x3C);
        let num_mini_fat_sectors = u32_le(raw, 0x40);
        let first_difat_sector = u32_le(raw, 0x44);
        let num_difat_sectors = u32_le(raw, 0x48) as usize;

        let total_sectors = raw.len().saturating_sub(sector_size).div_ceil(sector_size);
        let mut fat_sector_ids: Vec<u32> = Vec::new();
        for i in 0..109 {
            let sid = u32_le(raw, 0x4C + i * 4);
            if sid <= CFBF_MAX_REG_SECT {
                fat_sector_ids.push(sid);
            }
        }

        if first_difat_sector <= CFBF_MAX_REG_SECT && num_difat_sectors > 0 {
            let max_difat = num_difat_sectors
                .min(CFBF_MAX_DIFAT_SECTORS)
                .min(total_sectors);
            let entries_per_difat = (sector_size / 4) - 1;
            let mut visited_difat = SectorBitSet::new(total_sectors);
            let mut cur = first_difat_sector;
            let mut steps = 0usize;
            while cur <= CFBF_MAX_REG_SECT && steps < max_difat {
                if (cur as usize) >= total_sectors {
                    return Err(CoreError::ParseError(
                        "OLE2 DIFAT 扇区越界 / OLE2 DIFAT sector out of bounds".into(),
                    ));
                }
                if !visited_difat.mark(cur as usize) {
                    return Err(CoreError::ParseError(
                        "OLE2 DIFAT 链存在循环 / Cycle detected in OLE2 DIFAT chain".into(),
                    ));
                }
                let sec = cfbf_sector_exact(raw, sector_size, cur)?;
                for i in 0..entries_per_difat {
                    let fsid = u32_le(sec, i * 4);
                    if fsid <= CFBF_MAX_REG_SECT {
                        fat_sector_ids.push(fsid);
                        if fat_sector_ids.len() > total_sectors {
                            return Err(CoreError::ParseError(
                                "OLE2 FAT 扇区数量超过文件上限 / OLE2 FAT sector count exceeds file size".into(),
                            ));
                        }
                    }
                }
                cur = u32_le(sec, entries_per_difat * 4);
                steps += 1;
            }
        }

        if num_fat_sectors > 0 && fat_sector_ids.len() > num_fat_sectors {
            fat_sector_ids.truncate(num_fat_sectors);
        }
        if fat_sector_ids.is_empty() || fat_sector_ids.len() > total_sectors {
            return Err(CoreError::ParseError(
                "OLE2 FAT 扇区表无效 / Invalid OLE2 FAT sector table".into(),
            ));
        }

        let entries_per_fat = sector_size / 4;
        let mut fat = Vec::with_capacity(fat_sector_ids.len().saturating_mul(entries_per_fat));
        for fsid in fat_sector_ids {
            let sec = cfbf_sector_exact(raw, sector_size, fsid)?;
            for chunk in sec.as_chunks::<4>().0 {
                fat.push(u32::from_le_bytes(*chunk));
            }
        }

        let mut archive = Self {
            raw,
            sector_size,
            mini_sector_shift,
            mini_stream_cutoff,
            first_mini_fat_sector,
            num_mini_fat_sectors,
            total_sectors,
            fat,
            entries: Vec::new(),
        };

        let dir_bytes = archive.read_fat_chain(dir_first_sector, None, MAX_ENTRY_BYTES as usize)?;
        let mut entries = Vec::with_capacity(dir_bytes.len() / 128);
        for chunk in dir_bytes.as_chunks::<128>().0 {
            let obj_type = chunk[0x42];
            if obj_type == 0 {
                continue;
            }
            let name_bytes = (u16_le(chunk, 0x40) as usize).min(64) & !1;
            let utf16_iter = chunk[..name_bytes]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c));
            let mut name: String = char::decode_utf16(utf16_iter)
                .map(|r| r.unwrap_or('\u{FFFD}'))
                .collect();
            while name.ends_with('\0') {
                name.pop();
            }
            let start_sector = u32_le(chunk, 0x74);
            let size = if sector_shift == 9 {
                u32_le(chunk, 0x78) as u64
            } else {
                u64_le(chunk, 0x78)
            };
            entries.push(CfbfDirEntry {
                name,
                obj_type,
                start_sector,
                size,
            });
        }
        archive.entries = entries;
        Ok(archive)
    }

    fn read_fat_chain(
        &self,
        start_sector: u32,
        expected_len: Option<usize>,
        max_bytes: usize,
    ) -> CoreResult<Vec<u8>> {
        if start_sector == CFBF_END_OF_CHAIN || start_sector == CFBF_FREE_SECT {
            return Ok(Vec::new());
        }
        if let Some(exp) = expected_len {
            if exp > max_bytes {
                return Err(CoreError::FileTooLarge(
                    "OLE2 内部流超过 32MB 安全上限 / OLE2 stream exceeds 32MB limit".into(),
                ));
            }
            if exp == 0 {
                return Ok(Vec::new());
            }
        }
        let mut visited = SectorBitSet::new(self.total_sectors);
        let init_cap = expected_len
            .unwrap_or(self.sector_size)
            .min(4 * 1024 * 1024);
        let mut out = Vec::with_capacity(init_cap);
        let mut cur = start_sector;
        while cur != CFBF_END_OF_CHAIN && cur != CFBF_FREE_SECT {
            if cur > CFBF_MAX_REG_SECT || (cur as usize) >= self.total_sectors {
                return Err(CoreError::ParseError(
                    "OLE2 扇区索引越界 / OLE2 sector index out of bounds".into(),
                ));
            }
            if !visited.mark(cur as usize) {
                return Err(CoreError::ParseError(
                    "OLE2 FAT 扇区链存在循环 / Cycle detected in OLE2 FAT chain".into(),
                ));
            }
            let off = (cur as usize + 1)
                .checked_mul(self.sector_size)
                .ok_or_else(|| {
                    CoreError::ParseError("OLE2 扇区偏移溢出 / OLE2 sector offset overflow".into())
                })?;
            if off >= self.raw.len() {
                return Err(CoreError::ParseError(
                    "OLE2 扇区数据被截断 / Truncated OLE2 sector data".into(),
                ));
            }
            let end = off.saturating_add(self.sector_size).min(self.raw.len());
            let chunk = &self.raw[off..end];
            if let Some(exp) = expected_len {
                let take = chunk.len().min(exp.saturating_sub(out.len()));
                out.extend_from_slice(&chunk[..take]);
                if out.len() >= exp {
                    break;
                }
            } else {
                if out.len().saturating_add(chunk.len()) > max_bytes {
                    return Err(CoreError::FileTooLarge(
                        "OLE2 内部流超过 32MB 安全上限 / OLE2 stream exceeds 32MB limit".into(),
                    ));
                }
                out.extend_from_slice(chunk);
            }
            cur = self
                .fat
                .get(cur as usize)
                .copied()
                .unwrap_or(CFBF_END_OF_CHAIN);
        }
        Ok(out)
    }

    fn read_mini_stream_entry(&self, start_mini: u32, size: usize) -> CoreResult<Vec<u8>> {
        if size == 0 {
            return Ok(Vec::new());
        }
        let root = self
            .entries
            .iter()
            .find(|e| e.obj_type == 5)
            .ok_or_else(|| {
                CoreError::ParseError("OLE2 缺少 Root Entry / Missing OLE2 Root Entry".into())
            })?;
        let minifat_expected = if self.num_mini_fat_sectors > 0 {
            Some(
                (self.num_mini_fat_sectors as usize)
                    .saturating_mul(self.sector_size)
                    .min(MAX_ENTRY_BYTES as usize),
            )
        } else {
            None
        };
        let minifat_bytes = self.read_fat_chain(
            self.first_mini_fat_sector,
            minifat_expected,
            MAX_ENTRY_BYTES as usize,
        )?;
        let mini_fat: Vec<u32> = minifat_bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect();
        let root_size = usize::try_from(root.size).map_err(|_| {
            CoreError::FileTooLarge(
                "OLE2 Mini-Stream 超过安全上限 / OLE2 mini-stream exceeds size limit".into(),
            )
        })?;
        let mini_stream =
            self.read_fat_chain(root.start_sector, Some(root_size), MAX_ENTRY_BYTES as usize)?;
        let mini_sector_size = 1usize << self.mini_sector_shift;
        let total_mini = mini_stream.len().div_ceil(mini_sector_size);
        let mut visited = SectorBitSet::new(total_mini);
        let mut out = Vec::with_capacity(size.min(4 * 1024 * 1024));
        let mut cur = start_mini;
        while out.len() < size && cur != CFBF_END_OF_CHAIN && cur != CFBF_FREE_SECT {
            if cur > CFBF_MAX_REG_SECT || (cur as usize) >= total_mini {
                return Err(CoreError::ParseError(
                    "OLE2 MiniFAT 扇区越界 / OLE2 MiniFAT sector out of bounds".into(),
                ));
            }
            if !visited.mark(cur as usize) {
                return Err(CoreError::ParseError(
                    "OLE2 MiniFAT 链存在循环 / Cycle detected in OLE2 MiniFAT chain".into(),
                ));
            }
            let off = (cur as usize).saturating_mul(mini_sector_size);
            let end = off.saturating_add(mini_sector_size).min(mini_stream.len());
            let need = size - out.len();
            let take = end.saturating_sub(off).min(need);
            out.extend_from_slice(&mini_stream[off..off + take]);
            cur = mini_fat
                .get(cur as usize)
                .copied()
                .unwrap_or(CFBF_END_OF_CHAIN);
        }
        Ok(out)
    }

    fn read_stream(&self, name: &str) -> CoreResult<Vec<u8>> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.obj_type == 2 && e.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| {
                CoreError::ParseError(format!(
                    "OLE2 容器中缺少 {name} 流 / OLE2 container is missing the {name} stream"
                ))
            })?;
        if entry.size > MAX_ENTRY_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "OLE2 内部流超过 32MB: {name} / OLE2 stream exceeds 32MB: {name}"
            )));
        }
        let size = entry.size as usize;
        if size == 0 {
            return Ok(Vec::new());
        }
        if entry.size < self.mini_stream_cutoff as u64 {
            self.read_mini_stream_entry(entry.start_sector, size)
        } else {
            self.read_fat_chain(entry.start_sector, Some(size), MAX_ENTRY_BYTES as usize)
        }
    }
}

fn trim_bom_and_ascii_ws(mut raw: &[u8]) -> &[u8] {
    loop {
        if let Some(rest) = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            raw = rest;
            continue;
        }
        let trimmed = raw.trim_ascii_start();
        if trimmed.len() == raw.len() {
            return raw;
        }
        raw = trimmed;
    }
}

fn starts_with_ascii_ci(bytes: &[u8], prefix: &[u8]) -> bool {
    bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() || hb.len() < nb.len() {
        return false;
    }
    hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
}

fn decode_html_entity(ent: &str) -> Option<char> {
    if let Some(ch) = decode_entity(ent) {
        return Some(ch);
    }
    match ent {
        "nbsp" | "ensp" | "emsp" | "thinsp" => Some(' '),
        "mdash" => Some('—'),
        "ndash" => Some('–'),
        "hellip" => Some('…'),
        "lsquo" => Some('‘'),
        "rsquo" => Some('’'),
        "ldquo" => Some('“'),
        "rdquo" => Some('”'),
        "laquo" => Some('«'),
        "raquo" => Some('»'),
        "copy" => Some('©'),
        "reg" => Some('®'),
        "trade" => Some('™'),
        "times" => Some('×'),
        "divide" => Some('÷'),
        "middot" => Some('·'),
        "bull" => Some('•'),
        "plusmn" => Some('±'),
        "deg" => Some('°'),
        _ => None,
    }
}

fn html_unescape(input: &str) -> String {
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
        if let Some(ch) = decode_html_entity(ent) {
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

#[allow(clippy::cognitive_complexity)]
fn extract_html_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut rest = html.trim_start_matches('\u{feff}');
    let mut skip_depth = 0i32;
    let mut in_head = false;
    let mut pre_depth = 0i32;
    const MAX_OUT_BYTES: usize = MAX_EXTRACTED_CHARS * 4;
    while !rest.is_empty() {
        if out.len() >= MAX_OUT_BYTES {
            break;
        }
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
                if skip_depth == 0 && !in_head {
                    out.push_str(&after_open[..end]);
                }
                rest = &after_open[end + 3..];
                continue;
            }
            break;
        }
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            if skip_depth == 0 && !in_head {
                let decoded = html_unescape(&rest[..end]);
                if pre_depth > 0 {
                    out.push_str(&decoded);
                } else {
                    let mut pending_ws = false;
                    for ch in decoded.chars() {
                        if ch.is_ascii_whitespace() {
                            pending_ws = true;
                        } else {
                            if pending_ws && !out.is_empty() && !out.ends_with(['\n', '\t', ' ']) {
                                out.push(' ');
                            }
                            pending_ws = false;
                            out.push(ch);
                        }
                    }
                    if pending_ws && !out.is_empty() && !out.ends_with(['\n', '\t', ' ']) {
                        out.push(' ');
                    }
                }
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
        let lower = tag.local.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "script" | "style" | "noscript" | "template" | "xml"
        ) {
            if tag.closing {
                skip_depth = (skip_depth - 1).max(0);
            } else if !tag.self_closing {
                skip_depth += 1;
            }
            continue;
        }
        if lower == "head" {
            if tag.closing {
                in_head = false;
            } else if !tag.self_closing {
                in_head = true;
            }
            continue;
        }
        if lower == "body" && !tag.closing {
            in_head = false;
            continue;
        }
        if lower == "pre" {
            if tag.closing {
                pre_depth = (pre_depth - 1).max(0);
                if skip_depth == 0 && !in_head {
                    out.push('\n');
                }
            } else if !tag.self_closing {
                pre_depth += 1;
            }
            continue;
        }
        if skip_depth > 0 || in_head {
            continue;
        }
        if !tag.closing && matches!(lower.as_str(), "br" | "hr") {
            pop_trailing_spaces(&mut out);
            out.push('\n');
            continue;
        }
        if tag.closing && matches!(lower.as_str(), "td" | "th") {
            pop_trailing_spaces(&mut out);
            out.push('\t');
            continue;
        }
        if tag.closing
            && matches!(
                lower.as_str(),
                "p" | "div"
                    | "tr"
                    | "li"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "blockquote"
                    | "section"
                    | "article"
                    | "dt"
                    | "dd"
            )
        {
            pop_trailing_spaces(&mut out);
            out.push('\n');
        }
    }
    out
}

fn clean_word_doc_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut field_stack: Vec<bool> = Vec::new();
    let mut chars = raw.chars().peekable();
    const MAX_FIELD_STACK_DEPTH: usize = 4096;
    let mut hidden_depth: usize = 0;
    while let Some(ch) = chars.next() {
        match ch {
            '\u{0013}' => {
                if field_stack.len() < MAX_FIELD_STACK_DEPTH {
                    field_stack.push(false);
                    hidden_depth += 1;
                }
                continue;
            }
            '\u{0014}' => {
                if let Some(top) = field_stack.last_mut() {
                    if !*top {
                        *top = true;
                        hidden_depth = hidden_depth.saturating_sub(1);
                    }
                }
                continue;
            }
            '\u{0015}' => {
                if let Some(in_result) = field_stack.pop() {
                    if !in_result {
                        hidden_depth = hidden_depth.saturating_sub(1);
                    }
                }
                continue;
            }
            _ => {}
        }
        if hidden_depth > 0 {
            continue;
        }
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\u{000B}' | '\u{000C}' => out.push('\n'),
            '\u{0007}' => {
                if chars.peek() == Some(&'\u{0007}') {
                    chars.next();
                    out.push('\n');
                } else if chars.peek().is_none() {
                    out.push('\n');
                } else {
                    out.push('\t');
                }
            }
            '\u{001E}' => out.push('-'),
            '\u{0000}'..='\u{0008}' | '\u{000E}'..='\u{001F}' => {}
            _ => out.push(ch),
        }
    }
    out
}

#[allow(clippy::cognitive_complexity)]
fn extract_legacy_doc(raw: &[u8]) -> CoreResult<String> {
    // Disguised format sniffing first (common for Chinese OA/WPS exports saved as `.doc`).
    let trimmed = trim_bom_and_ascii_ws(raw);
    if trimmed.starts_with(b"{\\rtf") {
        return extract_rtf(trimmed);
    }
    if trimmed.starts_with(b"PK\x03\x04") {
        return extract_ooxml_package(
            trimmed,
            "word/document.xml",
            false,
            &DocumentExtractOptions::default(),
        );
    }
    if starts_with_ascii_ci(trimmed, b"<html")
        || starts_with_ascii_ci(trimmed, b"<!doctype")
        || starts_with_ascii_ci(trimmed, b"<w:worddocument")
        || starts_with_ascii_ci(trimmed, b"<?xml")
    {
        let (decoded, _, _, _) = crate::decode_bytes(trimmed, None);
        if contains_ascii_ci(&decoded, "<w:worddocument")
            || (starts_with_ascii_ci(trimmed, b"<?xml") && contains_ascii_ci(&decoded, "<w:t"))
        {
            let ooxml = normalize_extracted(&extract_ooxml(&decoded));
            if !ooxml.is_empty() {
                return Ok(ooxml);
            }
        }
        return Ok(normalize_extracted(&extract_html_text(&decoded)));
    }

    let cfbf = CfbfArchive::parse(raw)?;
    let word_doc = cfbf.read_stream("WordDocument")?;
    if word_doc.len() < 0x01AA {
        return Err(CoreError::ParseError(
            "Word (.doc) FIB 文件头不完整 / Word (.doc) FIB header is truncated".into(),
        ));
    }
    let w_ident = u16_le(&word_doc, 0x00);
    if w_ident == 0xA5DC {
        return Err(CoreError::ParseError(
            "不支持 Word 6.0/95 旧版格式，请另存为 .docx / Word 6.0/95 format is not supported; please save as .docx"
                .into(),
        ));
    }
    if w_ident != 0xA5EC {
        return Err(CoreError::ParseError(
            "不是有效的 Word 97-2003 (.doc) 文档 / Not a valid Word 97-2003 (.doc) document".into(),
        ));
    }
    let flags = u16_le(&word_doc, 0x0A);
    if (flags & 0x0100) != 0 {
        return Err(CoreError::ParseError(
            "加密 Word (.doc) 文档，无法提取正文 / Encrypted Word (.doc) document cannot be extracted"
                .into(),
        ));
    }
    let table_name = if (flags & 0x0200) != 0 {
        "1Table"
    } else {
        "0Table"
    };
    let ccp_text = u32_le(&word_doc, 0x004C) as usize;
    let fc_clx = u32_le(&word_doc, 0x01A2) as usize;
    let lcb_clx = u32_le(&word_doc, 0x01A6) as usize;

    let table_stream = cfbf.read_stream(table_name)?;
    let clx_end = fc_clx.checked_add(lcb_clx).ok_or_else(|| {
        CoreError::ParseError("Word (.doc) Clx 偏移溢出 / Word (.doc) Clx offset overflow".into())
    })?;
    if clx_end > table_stream.len() {
        return Err(CoreError::ParseError(
            "Word (.doc) Clx 文本表超出流长度 / Word (.doc) Clx table exceeds table stream".into(),
        ));
    }
    let clx = &table_stream[fc_clx..clx_end];

    let mut pos = 0usize;
    let mut pcd_slice: Option<&[u8]> = None;
    while pos < clx.len() {
        match clx[pos] {
            0x01 => {
                if pos + 3 > clx.len() {
                    return Err(CoreError::ParseError(
                        "Word (.doc) Clx Prc 结构被截断 / Truncated Word (.doc) Clx Prc entry"
                            .into(),
                    ));
                }
                let prc_len = u16_le(clx, pos + 1) as usize;
                let next = pos
                    .checked_add(3)
                    .and_then(|p| p.checked_add(prc_len))
                    .ok_or_else(|| {
                        CoreError::ParseError(
                            "Word (.doc) Clx Prc 长度溢出 / Word (.doc) Clx Prc length overflow"
                                .into(),
                        )
                    })?;
                if next > clx.len() {
                    return Err(CoreError::ParseError(
                        "Word (.doc) Clx Prc 超出边界 / Word (.doc) Clx Prc out of bounds".into(),
                    ));
                }
                pos = next;
            }
            0x02 => {
                if pos + 5 > clx.len() {
                    return Err(CoreError::ParseError(
                        "Word (.doc) Clx Pcdt 结构被截断 / Truncated Word (.doc) Clx Pcdt header"
                            .into(),
                    ));
                }
                let lcb = u32_le(clx, pos + 1) as usize;
                let pcd_start = pos + 5;
                let pcd_end = pcd_start.checked_add(lcb).ok_or_else(|| {
                    CoreError::ParseError(
                        "Word (.doc) PlcPcd 长度溢出 / Word (.doc) PlcPcd length overflow".into(),
                    )
                })?;
                if pcd_end > clx.len() || lcb < 4 || !(lcb - 4).is_multiple_of(12) {
                    return Err(CoreError::ParseError(
                        "Word (.doc) PlcPcd 文本片表格式无效 / Invalid Word (.doc) PlcPcd piece table"
                            .into(),
                    ));
                }
                pcd_slice = Some(&clx[pcd_start..pcd_end]);
                break;
            }
            _ => {
                return Err(CoreError::ParseError(
                    "Word (.doc) Clx 文本表结构损坏 / Corrupt Word (.doc) Clx structure".into(),
                ));
            }
        }
    }

    let plc_pcd = pcd_slice.ok_or_else(|| {
        CoreError::ParseError(
            "Word (.doc) 中缺少文本片表 (Pcdt) / Missing piece table (Pcdt) in Word (.doc)".into(),
        )
    })?;
    if ccp_text == 0 {
        return Ok(String::new());
    }

    let piece_count = (plc_pcd.len() - 4) / 12;
    let pcd_array_off = (piece_count + 1) * 4;
    let mut raw_text = String::with_capacity(ccp_text.min(256 * 1024));
    let mut emitted_chars = 0usize;

    for i in 0..piece_count {
        let cp_start = u32_le(plc_pcd, i * 4) as usize;
        let cp_end = u32_le(plc_pcd, (i + 1) * 4) as usize;
        if cp_start >= ccp_text {
            break;
        }
        if cp_end <= cp_start {
            continue;
        }
        let clipped_end = cp_end.min(ccp_text);
        let budget = MAX_EXTRACTED_CHARS.saturating_sub(emitted_chars);
        if budget == 0 {
            break;
        }
        let cp_len = clipped_end.saturating_sub(cp_start).min(budget);
        let fc_raw = u32_le(plc_pcd, pcd_array_off + i * 8 + 2);
        let is_compressed = (fc_raw & 0x4000_0000) != 0;
        let fc_val = (fc_raw & 0x3FFF_FFFF) as usize;

        if is_compressed {
            let byte_off = fc_val / 2;
            if byte_off >= word_doc.len() {
                continue;
            }
            let byte_end = byte_off.saturating_add(cp_len).min(word_doc.len());
            let (decoded, _, _) = WINDOWS_1252.decode(&word_doc[byte_off..byte_end]);
            emitted_chars = emitted_chars.saturating_add(byte_end - byte_off);
            raw_text.push_str(&decoded);
        } else {
            let byte_off = fc_val;
            if byte_off >= word_doc.len() {
                continue;
            }
            let byte_len = cp_len.saturating_mul(2);
            let byte_end = byte_off.saturating_add(byte_len).min(word_doc.len());
            let slice = &word_doc[byte_off..byte_end];
            let iter = slice
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c));
            for ch in char::decode_utf16(iter).flatten() {
                raw_text.push(ch);
                emitted_chars += 1;
            }
        }
    }

    Ok(normalize_extracted(&clean_word_doc_text(&raw_text)))
}

struct PptExtractState {
    slides: Vec<String>,
    fallback_slides: Vec<String>,
    fallback_cur: String,
    total_chars: usize,
}

fn append_ppt_atom_text(dst: &mut String, text: &str, total_chars: &mut usize) {
    let cleaned = text.replace(['\r', '\u{000B}'], "\n").replace('\0', "");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return;
    }
    if !dst.is_empty() && !dst.ends_with('\n') {
        dst.push('\n');
    }
    let remaining = MAX_EXTRACTED_CHARS.saturating_sub(*total_chars);
    if remaining == 0 {
        return;
    }
    let count = cleaned.chars().count();
    if count <= remaining {
        dst.push_str(&cleaned);
        *total_chars = total_chars.saturating_add(count);
    } else {
        dst.extend(cleaned.chars().take(remaining));
        *total_chars = MAX_EXTRACTED_CHARS;
    }
}

fn walk_ppt_records(
    data: &[u8],
    depth: usize,
    active_slide_buf: Option<&mut String>,
    state: &mut PptExtractState,
) {
    if depth > PPT_MAX_RECORD_DEPTH || state.total_chars >= MAX_EXTRACTED_CHARS {
        return;
    }
    let mut slide_buf = active_slide_buf;
    let mut pos = 0usize;
    while pos + 8 <= data.len() && state.total_chars < MAX_EXTRACTED_CHARS {
        let ver_inst = u16_le(data, pos);
        let rec_type = u16_le(data, pos + 2);
        let rec_len = u32_le(data, pos + 4) as usize;
        let payload_start = pos + 8;
        let Some(payload_end) = payload_start.checked_add(rec_len) else {
            break;
        };
        if payload_end > data.len() {
            break;
        }
        let payload = &data[payload_start..payload_end];
        pos = payload_end;

        // Skip slide master (0x03F8), notes (0x03F0), and non-slide SlideListWithText (master/notes).
        if rec_type == 0x03F8 || rec_type == 0x03F0 || (rec_type == 0x0FF0 && (ver_inst >> 4) != 0)
        {
            continue;
        }
        if rec_type == 0x03EE {
            let mut local_buf = String::new();
            walk_ppt_records(payload, depth + 1, Some(&mut local_buf), state);
            let norm = normalize_extracted(&local_buf);
            if !norm.is_empty() {
                state.slides.push(norm);
            }
            continue;
        }
        if rec_type == 0x03F3 && slide_buf.is_none() {
            let norm = normalize_extracted(&state.fallback_cur);
            if !norm.is_empty() {
                state.fallback_slides.push(norm);
            }
            state.fallback_cur.clear();
            continue;
        }
        // Container record (recVer == 0xF), PPDrawing (0x040C), or OfficeArt ClientTextbox (0xF00D,
        // which MS PowerPoint encodes with recVer == 0x0 despite holding child text atoms).
        if (ver_inst & 0x000F) == 0x000F || rec_type == 0x040C || rec_type == 0xF00D {
            walk_ppt_records(payload, depth + 1, slide_buf.as_deref_mut(), state);
            continue;
        }
        match rec_type {
            0x0FA0 => {
                // TextCharsAtom (UTF-16LE)
                let max_units = MAX_EXTRACTED_CHARS
                    .saturating_sub(state.total_chars)
                    .saturating_mul(2);
                let slice = &payload[..payload.len().min(max_units)];
                let iter = slice
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c));
                let decoded: String = char::decode_utf16(iter).filter_map(Result::ok).collect();
                let target = slide_buf.as_deref_mut().unwrap_or(&mut state.fallback_cur);
                append_ppt_atom_text(target, &decoded, &mut state.total_chars);
            }
            0x0FA8 => {
                // TextBytesAtom (CP1252 / Latin-1)
                let max_bytes = MAX_EXTRACTED_CHARS.saturating_sub(state.total_chars);
                let slice = &payload[..payload.len().min(max_bytes)];
                let (decoded, _, _) = WINDOWS_1252.decode(slice);
                let target = slide_buf.as_deref_mut().unwrap_or(&mut state.fallback_cur);
                append_ppt_atom_text(target, &decoded, &mut state.total_chars);
            }
            _ => {}
        }
    }
}

fn format_ppt_slide_group(slides: &[String]) -> String {
    if slides.len() <= 1 {
        return slides.first().cloned().unwrap_or_default();
    }
    let mut out = String::new();
    for (idx, text) in slides.iter().enumerate() {
        if idx > 0 {
            out.push_str("\n\n");
        }
        out.push_str(&format!("--- Slide {} ---\n", idx + 1));
        out.push_str(text);
    }
    out
}

fn extract_legacy_ppt(raw: &[u8]) -> CoreResult<String> {
    let trimmed = trim_bom_and_ascii_ws(raw);
    if trimmed.starts_with(b"PK\x03\x04") {
        return extract_ooxml_package(trimmed, "", true, &DocumentExtractOptions::default());
    }
    let cfbf = CfbfArchive::parse(raw)?;
    let ppt_stream = cfbf.read_stream("PowerPoint Document")?;
    let mut state = PptExtractState {
        slides: Vec::new(),
        fallback_slides: Vec::new(),
        fallback_cur: String::new(),
        total_chars: 0,
    };
    walk_ppt_records(&ppt_stream, 0, None, &mut state);
    let tail = normalize_extracted(&state.fallback_cur);
    if !tail.is_empty() {
        state.fallback_slides.push(tail);
    }

    let mut out = String::new();
    if !state.fallback_slides.is_empty() {
        out.push_str(&format_ppt_slide_group(&state.fallback_slides));
    }
    if !state.slides.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format_ppt_slide_group(&state.slides));
    }
    let normalized = normalize_extracted(&out);
    if normalized.is_empty() {
        return Err(CoreError::ParseError(
            "演示文稿 (.ppt) 中没有可提取的幻灯片正文 / Legacy presentation (.ppt) has no extractable slide text"
                .into(),
        ));
    }
    Ok(normalized)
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
            (
                "ppt/slides/slide10.xml",
                r#"<p:sld><a:p><a:t>Tenth</a:t></a:p></p:sld>"#,
            ),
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
        assert!(doc.text.contains("Hello PDF"), "extracted={:?}", doc.text);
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
        let field =
            br#"{\rtf1\ansi See {\field{\*\fldinst HYPERLINK "https://a"}{\fldrslt Click}} here}"#;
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
        let doc = extract_document_bytes("textbox.docx", &bytes)
            .unwrap()
            .unwrap();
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
        let doc = extract_document_bytes("cdata.odt", &bytes)
            .unwrap()
            .unwrap();
        assert_eq!(doc.text, "Before a < b & c after & x > y");
        assert_eq!(
            plain_inner("L &lt; <![CDATA[<mid&>]]> &gt; R"),
            "L < <mid&> > R"
        );
        assert_eq!(
            xml_unescape("&unclosed &amp; &中文测试测试"),
            "&unclosed & &中文测试测试"
        );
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

    fn build_test_cfbf(streams: &[(&str, &[u8])]) -> Vec<u8> {
        const SECTOR_SIZE: usize = 512;
        const MINI_SECTOR_SIZE: usize = 64;
        const MINI_CUTOFF: usize = 4096;
        const FAT_SECT: u32 = 0xFFFF_FFFD;

        let mut sectors: Vec<[u8; SECTOR_SIZE]> = Vec::new();
        let mut fat: Vec<u32> = Vec::new();

        let alloc_chain =
            |data: &[u8], sectors: &mut Vec<[u8; SECTOR_SIZE]>, fat: &mut Vec<u32>| -> u32 {
                if data.is_empty() {
                    return CFBF_END_OF_CHAIN;
                }
                let first = sectors.len() as u32;
                let count = data.len().div_ceil(SECTOR_SIZE);
                for i in 0..count {
                    let mut sec = [0u8; SECTOR_SIZE];
                    let start = i * SECTOR_SIZE;
                    let end = (start + SECTOR_SIZE).min(data.len());
                    sec[..end - start].copy_from_slice(&data[start..end]);
                    sectors.push(sec);
                    let next = if i + 1 < count {
                        first + (i as u32) + 1
                    } else {
                        CFBF_END_OF_CHAIN
                    };
                    fat.push(next);
                }
                first
            };

        // Pack streams smaller than MINI_CUTOFF into the mini-stream + MiniFAT.
        let mut mini_stream_buf: Vec<u8> = Vec::new();
        let mut mini_fat: Vec<u32> = Vec::new();
        let mut entry_locs: Vec<(u32, usize)> = Vec::with_capacity(streams.len());

        for &(_, data) in streams {
            if data.is_empty() {
                entry_locs.push((CFBF_END_OF_CHAIN, 0));
            } else if data.len() < MINI_CUTOFF {
                let first_mini = mini_fat.len() as u32;
                let count = data.len().div_ceil(MINI_SECTOR_SIZE);
                for i in 0..count {
                    let start = i * MINI_SECTOR_SIZE;
                    let end = (start + MINI_SECTOR_SIZE).min(data.len());
                    mini_stream_buf.extend_from_slice(&data[start..end]);
                    mini_stream_buf
                        .resize(mini_stream_buf.len() + MINI_SECTOR_SIZE - (end - start), 0);
                    let next = if i + 1 < count {
                        first_mini + (i as u32) + 1
                    } else {
                        CFBF_END_OF_CHAIN
                    };
                    mini_fat.push(next);
                }
                entry_locs.push((first_mini, data.len()));
            } else {
                let first = alloc_chain(data, &mut sectors, &mut fat);
                entry_locs.push((first, data.len()));
            }
        }

        let root_mini_start = alloc_chain(&mini_stream_buf, &mut sectors, &mut fat);
        let root_mini_size = mini_stream_buf.len();

        let (first_mini_fat_sector, num_mini_fat_sectors) = if mini_fat.is_empty() {
            (CFBF_END_OF_CHAIN, 0u32)
        } else {
            let padded_len = mini_fat.len().div_ceil(SECTOR_SIZE / 4) * (SECTOR_SIZE / 4);
            mini_fat.resize(padded_len, CFBF_FREE_SECT);
            let mut bytes = Vec::with_capacity(padded_len * 4);
            for v in &mini_fat {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            let first = alloc_chain(&bytes, &mut sectors, &mut fat);
            (first, (bytes.len() / SECTOR_SIZE) as u32)
        };

        // Directory entries (128 bytes each): Root Entry + each stream.
        let mut dir_bytes: Vec<u8> = Vec::new();
        let push_dir = |dir_bytes: &mut Vec<u8>,
                        name: &str,
                        obj_type: u8,
                        child_did: u32,
                        right_did: u32,
                        start_sector: u32,
                        size: usize| {
            let mut ent = [0u8; 128];
            let units: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let byte_len = (units.len() * 2).min(64);
            for (idx, u) in units.iter().take(32).enumerate() {
                ent[idx * 2..idx * 2 + 2].copy_from_slice(&u.to_le_bytes());
            }
            ent[0x40..0x42].copy_from_slice(&(byte_len as u16).to_le_bytes());
            ent[0x42] = obj_type;
            ent[0x43] = 1; // black
            ent[0x44..0x48].copy_from_slice(&CFBF_FREE_SECT.to_le_bytes());
            ent[0x48..0x4C].copy_from_slice(&right_did.to_le_bytes());
            ent[0x4C..0x50].copy_from_slice(&child_did.to_le_bytes());
            ent[0x74..0x78].copy_from_slice(&start_sector.to_le_bytes());
            ent[0x78..0x7C].copy_from_slice(&(size as u32).to_le_bytes());
            dir_bytes.extend_from_slice(&ent);
        };

        let root_child = if streams.is_empty() {
            CFBF_FREE_SECT
        } else {
            1
        };
        push_dir(
            &mut dir_bytes,
            "Root Entry",
            5,
            root_child,
            CFBF_FREE_SECT,
            root_mini_start,
            root_mini_size,
        );
        for (i, &(name, _)) in streams.iter().enumerate() {
            let (start_sec, size) = entry_locs[i];
            let right_did = if i + 1 < streams.len() {
                (i + 2) as u32
            } else {
                CFBF_FREE_SECT
            };
            push_dir(
                &mut dir_bytes,
                name,
                2,
                CFBF_FREE_SECT,
                right_did,
                start_sec,
                size,
            );
        }
        let dir_first_sector = alloc_chain(&dir_bytes, &mut sectors, &mut fat);

        let mut n_fat = 1usize;
        while n_fat * (SECTOR_SIZE / 4) < sectors.len() + n_fat {
            n_fat += 1;
        }
        let fat_sector_ids: Vec<u32> = (sectors.len()..sectors.len() + n_fat)
            .map(|i| i as u32)
            .collect();
        fat.extend(std::iter::repeat_n(FAT_SECT, n_fat));
        fat.resize(n_fat * (SECTOR_SIZE / 4), CFBF_FREE_SECT);
        for chunk in fat.as_chunks::<{ SECTOR_SIZE / 4 }>().0 {
            let mut sec = [0u8; SECTOR_SIZE];
            for (idx, v) in chunk.iter().enumerate() {
                sec[idx * 4..idx * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            sectors.push(sec);
        }

        let mut header = [0u8; SECTOR_SIZE];
        header[0..8].copy_from_slice(&CFBF_MAGIC);
        header[0x18..0x1A].copy_from_slice(&0x003Eu16.to_le_bytes());
        header[0x1A..0x1C].copy_from_slice(&0x0003u16.to_le_bytes());
        header[0x1C..0x1E].copy_from_slice(&0xFFFEu16.to_le_bytes());
        header[0x1E..0x20].copy_from_slice(&9u16.to_le_bytes());
        header[0x20..0x22].copy_from_slice(&6u16.to_le_bytes());
        header[0x2C..0x30].copy_from_slice(&(n_fat as u32).to_le_bytes());
        header[0x30..0x34].copy_from_slice(&dir_first_sector.to_le_bytes());
        header[0x38..0x3C].copy_from_slice(&(MINI_CUTOFF as u32).to_le_bytes());
        header[0x3C..0x40].copy_from_slice(&first_mini_fat_sector.to_le_bytes());
        header[0x40..0x44].copy_from_slice(&num_mini_fat_sectors.to_le_bytes());
        header[0x44..0x48].copy_from_slice(&CFBF_END_OF_CHAIN.to_le_bytes());
        header[0x48..0x4C].copy_from_slice(&0u32.to_le_bytes());
        for i in 0..109 {
            let val = fat_sector_ids.get(i).copied().unwrap_or(CFBF_FREE_SECT);
            header[0x4C + i * 4..0x4C + i * 4 + 4].copy_from_slice(&val.to_le_bytes());
        }

        let mut out = Vec::with_capacity(SECTOR_SIZE * (1 + sectors.len()));
        out.extend_from_slice(&header);
        for sec in sectors {
            out.extend_from_slice(&sec);
        }
        out
    }

    fn build_ppt_record(ver_inst: u16, rec_type: u16, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&ver_inst.to_le_bytes());
        out.extend_from_slice(&rec_type.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn legacy_doc_extracts_utf16_chinese_ansi_cp1252_fields_and_tables() {
        // WordDocument >= 4096 bytes exercises regular FAT; 1Table < 4096 bytes exercises MiniFAT.
        let mut word_doc = vec![0u8; 4096];
        word_doc[0x00..0x02].copy_from_slice(&0xA5ECu16.to_le_bytes());
        word_doc[0x02..0x04].copy_from_slice(&0x00C1u16.to_le_bytes());
        word_doc[0x0A..0x0C].copy_from_slice(&0x0200u16.to_le_bytes()); // fWhichTblStm -> 1Table

        let p1_text = "合同正文：你好世界\r";
        let p1_utf16: Vec<u16> = p1_text.encode_utf16().collect();
        let p1_off = 0x0400usize;
        for (i, u) in p1_utf16.iter().enumerate() {
            word_doc[p1_off + i * 2..p1_off + i * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }

        let p2_ansi: &[u8] =
            b"Clause 1 \x97 \x13 HYPERLINK \"https://example.com\" \x14Visible Link\x15\rA1\x07B1\x07\x07";
        let p2_off = 0x0600usize;
        word_doc[p2_off..p2_off + p2_ansi.len()].copy_from_slice(p2_ansi);

        let cp1 = p1_utf16.len() as u32;
        let cp2 = cp1 + p2_ansi.len() as u32;
        word_doc[0x004C..0x0050].copy_from_slice(&cp2.to_le_bytes());

        // Build Clx with a Prc prefix (0x01) followed by Pcdt (0x02).
        let mut clx: Vec<u8> = Vec::new();
        clx.push(0x01);
        clx.extend_from_slice(&2u16.to_le_bytes());
        clx.extend_from_slice(&[0xAA, 0xBB]);
        clx.push(0x02);
        let lcb = (3 * 4 + 2 * 8) as u32;
        clx.extend_from_slice(&lcb.to_le_bytes());
        clx.extend_from_slice(&0u32.to_le_bytes());
        clx.extend_from_slice(&cp1.to_le_bytes());
        clx.extend_from_slice(&cp2.to_le_bytes());
        // PCD 0: UTF-16LE at p1_off
        clx.extend_from_slice(&[0, 0]);
        clx.extend_from_slice(&(p1_off as u32).to_le_bytes());
        clx.extend_from_slice(&[0, 0]);
        // PCD 1: Compressed CP1252 at p2_off (fc = byte_off * 2 | 0x4000_0000)
        clx.extend_from_slice(&[0, 0]);
        let fc2 = ((p2_off as u32) * 2) | 0x4000_0000;
        clx.extend_from_slice(&fc2.to_le_bytes());
        clx.extend_from_slice(&[0, 0]);

        let mut table_stream = vec![0u8; 16];
        let fc_clx = table_stream.len() as u32;
        table_stream.extend_from_slice(&clx);
        word_doc[0x01A2..0x01A6].copy_from_slice(&fc_clx.to_le_bytes());
        word_doc[0x01A6..0x01AA].copy_from_slice(&(clx.len() as u32).to_le_bytes());

        let cfbf_bytes = build_test_cfbf(&[("WordDocument", &word_doc), ("1Table", &table_stream)]);
        let doc = extract_document_bytes("legacy_contract.doc", &cfbf_bytes)
            .unwrap()
            .unwrap();
        assert_eq!(doc.format_id, "doc");
        assert!(doc.text.contains("合同正文：你好世界"), "{}", doc.text);
        assert!(doc.text.contains("Clause 1 — Visible Link"), "{}", doc.text);
        assert!(!doc.text.contains("HYPERLINK"), "{}", doc.text);
        assert!(!doc.text.contains("https://example.com"), "{}", doc.text);
        assert!(doc.text.contains("A1\tB1"), "{}", doc.text);
    }

    #[test]
    fn legacy_doc_rejects_encrypted_document_with_friendly_error() {
        let mut word_doc = vec![0u8; 512];
        word_doc[0x00..0x02].copy_from_slice(&0xA5ECu16.to_le_bytes());
        word_doc[0x0A..0x0C].copy_from_slice(&0x0100u16.to_le_bytes()); // fEncrypted
        let cfbf_bytes = build_test_cfbf(&[("WordDocument", &word_doc)]);
        let err = extract_document_bytes("secret.doc", &cfbf_bytes).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("加密") && msg.contains("Encrypted"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn legacy_doc_handles_disguised_rtf_html_and_docx() {
        let rtf_doc = br#"  {\rtf1\ansi\ansicpg936\uc1 OA \u20844?\u25991? \par Second line}"#;
        let extracted_rtf = extract_document_bytes("oa_notice.doc", rtf_doc)
            .unwrap()
            .unwrap();
        assert_eq!(extracted_rtf.format_id, "doc");
        assert!(
            extracted_rtf.text.contains("OA 公文"),
            "{}",
            extracted_rtf.text
        );
        assert!(
            extracted_rtf.text.contains("Second line"),
            "{}",
            extracted_rtf.text
        );

        let html_doc = concat!(
            "\u{feff}<!DOCTYPE html><html><head><title>Hidden</title>",
            "<style>body{font:12px}</style><script>alert('x')</script></head>",
            "<body><h1>审批单</h1><p>部门：研发部<br/>状态：通过 &amp; 归档</p>",
            "<table><tr><td>项目A</td><td>100&nbsp;元</td></tr></table></body></html>"
        );
        let extracted_html = extract_document_bytes("wps_export.doc", html_doc.as_bytes())
            .unwrap()
            .unwrap();
        assert_eq!(extracted_html.format_id, "doc");
        assert!(
            extracted_html.text.contains("审批单"),
            "{}",
            extracted_html.text
        );
        assert!(
            extracted_html.text.contains("部门：研发部"),
            "{}",
            extracted_html.text
        );
        assert!(
            extracted_html.text.contains("状态：通过 & 归档"),
            "{}",
            extracted_html.text
        );
        assert!(
            extracted_html.text.contains("项目A\t100 元"),
            "{}",
            extracted_html.text
        );
        assert!(
            !extracted_html.text.contains("Hidden"),
            "{}",
            extracted_html.text
        );
        assert!(
            !extracted_html.text.contains("alert"),
            "{}",
            extracted_html.text
        );
        assert!(
            !extracted_html.text.contains("font:12px"),
            "{}",
            extracted_html.text
        );

        let docx_bytes = zip_stored(&[(
            "word/document.xml",
            r#"<w:document><w:body><w:p><w:r><w:t>Renamed DOCX</w:t></w:r></w:p></w:body></w:document>"#,
        )]);
        let extracted_docx = extract_document_bytes("renamed.doc", &docx_bytes)
            .unwrap()
            .unwrap();
        assert_eq!(extracted_docx.format_id, "doc");
        assert_eq!(extracted_docx.text, "Renamed DOCX");
    }

    #[test]
    fn legacy_ppt_extracts_multislide_utf16_and_ansi_text() {
        let utf16_bytes =
            |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };

        let mut slide1_body = Vec::new();
        slide1_body.extend_from_slice(&build_ppt_record(
            0x0000,
            0x0FA0,
            &utf16_bytes("第一页标题\r核心指标"),
        ));
        slide1_body.extend_from_slice(&build_ppt_record(0x0000, 0x0FA8, b"Revenue +20%"));
        let slide1 = build_ppt_record(0x000F, 0x03EE, &slide1_body);

        let mut slide2_inner = Vec::new();
        slide2_inner.extend_from_slice(&build_ppt_record(
            0x0000,
            0x0FA0,
            &utf16_bytes("第二页总结\u{000B}下一步计划"),
        ));
        // Nest inside a PPDrawing (0x040C) -> ClientTextbox (0xF00D, recVer=0x0) to match real PPTs.
        let textbox = build_ppt_record(0x0000, 0xF00D, &slide2_inner);
        let drawing = build_ppt_record(0x0000, 0x040C, &textbox);
        let slide2 = build_ppt_record(0x000F, 0x03EE, &drawing);

        let mut ppt_stream = Vec::new();
        ppt_stream.extend_from_slice(&slide1);
        ppt_stream.extend_from_slice(&slide2);

        let cfbf_bytes = build_test_cfbf(&[("PowerPoint Document", &ppt_stream)]);
        let doc = extract_document_bytes("quarterly.ppt", &cfbf_bytes)
            .unwrap()
            .unwrap();
        assert_eq!(doc.format_id, "ppt");
        let s1 = doc.text.find("--- Slide 1 ---").unwrap();
        let s2 = doc.text.find("--- Slide 2 ---").unwrap();
        assert!(s1 < s2, "{}", doc.text);
        assert!(doc.text.contains("第一页标题\n核心指标"), "{}", doc.text);
        assert!(doc.text.contains("Revenue +20%"), "{}", doc.text);
        assert!(doc.text.contains("第二页总结\n下一步计划"), "{}", doc.text);
    }

    #[test]
    fn cfbf_rejects_fat_cycle_without_hanging() {
        let mut bytes = build_test_cfbf(&[("WordDocument", &vec![0u8; 4096])]);
        // Corrupt sector 0's FAT entry to point back to itself (cycle).
        // Locate the FAT sector from header DIFAT[0].
        let fat_sid = u32_le(&bytes, 0x4C) as usize;
        let fat_off = (fat_sid + 1) * 512;
        bytes[fat_off..fat_off + 4].copy_from_slice(&0u32.to_le_bytes());
        let err = extract_document_bytes("cyclic.doc", &bytes).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("循环") || msg.contains("Cycle"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn shared_cross_engine_golden_fixtures_match_expected() {
        let fixtures_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("documents");
        let expected_raw = std::fs::read_to_string(fixtures_dir.join("expected.json"))
            .expect("tests/fixtures/documents/expected.json must exist");
        let expected: serde_json::Value = serde_json::from_str(&expected_raw).unwrap();
        let map = expected.as_object().unwrap();
        assert!(map.len() >= 5);

        for (file_name, spec) in map {
            let bytes = std::fs::read(fixtures_dir.join(file_name))
                .unwrap_or_else(|e| panic!("failed reading fixture {file_name}: {e}"));
            let extracted = extract_document_bytes(file_name, &bytes)
                .unwrap_or_else(|e| panic!("Rust failed extracting {file_name}: {e}"))
                .unwrap_or_else(|| panic!("Rust did not recognize {file_name}"));
            if let Some(exact) = spec.get("exactNormalized").and_then(|v| v.as_str()) {
                assert_eq!(
                    extracted.text, exact,
                    "Rust exactNormalized mismatch on {file_name}"
                );
            }
            if let Some(arr) = spec.get("mustContain").and_then(|v| v.as_array()) {
                for needle in arr {
                    let s = needle.as_str().unwrap();
                    assert!(
                        extracted.text.contains(s),
                        "Rust output for {file_name} missing '{s}'; got:\n{}",
                        extracted.text
                    );
                }
            }
            if let Some(arr) = spec.get("mustNotContain").and_then(|v| v.as_array()) {
                for needle in arr {
                    let s = needle.as_str().unwrap();
                    assert!(
                        !extracted.text.contains(s),
                        "Rust output for {file_name} unexpectedly contained '{s}'"
                    );
                }
            }
        }
    }

    #[test]
    fn encrypted_pdf_returns_structured_tag_when_password_missing_or_wrong() {
        let mut doc = lopdf::Document::with_version("1.5");
        let pages_id = doc.new_object_id();

        let mut page_dict = lopdf::Dictionary::new();
        page_dict.set("Type", "Page");
        page_dict.set("Parent", pages_id);
        let page_id = doc.add_object(page_dict);

        let mut pages_dict = lopdf::Dictionary::new();
        pages_dict.set("Type", "Pages");
        pages_dict.set("Kids", vec![page_id.into()]);
        pages_dict.set("Count", 1);
        doc.objects
            .insert(pages_id, lopdf::Object::Dictionary(pages_dict));

        let mut catalog_dict = lopdf::Dictionary::new();
        catalog_dict.set("Type", "Catalog");
        catalog_dict.set("Pages", pages_id);
        let catalog_id = doc.add_object(catalog_dict);

        let mut encrypt_dict = lopdf::Dictionary::new();
        encrypt_dict.set("Filter", "Standard");
        encrypt_dict.set("V", 2);
        encrypt_dict.set("R", 3);
        encrypt_dict.set("Length", 128);
        encrypt_dict.set("P", -4i64);
        encrypt_dict.set("O", lopdf::Object::string_literal(vec![0u8; 32]));
        encrypt_dict.set("U", lopdf::Object::string_literal(vec![0u8; 32]));
        let encrypt_id = doc.add_object(encrypt_dict);

        doc.trailer.set("Root", catalog_id);
        doc.trailer.set("Encrypt", encrypt_id);
        doc.trailer.set(
            "ID",
            lopdf::Object::Array(vec![
                lopdf::Object::string_literal(vec![1u8; 16]),
                lopdf::Object::string_literal(vec![1u8; 16]),
            ]),
        );

        let mut bytes = Vec::new();
        doc.save_to(&mut bytes)
            .expect("save synthetic encrypted PDF");

        let err_missing = extract_document_bytes_with_options(
            "secret.pdf",
            &bytes,
            &DocumentExtractOptions::default(),
        )
        .unwrap_err();
        let msg_missing = err_missing.to_string();
        assert!(
            msg_missing.contains(PDF_ENCRYPTED_ERROR_TAG),
            "expected structured tag without password, got: {msg_missing}"
        );

        let err_wrong = extract_document_bytes_with_options(
            "secret.pdf",
            &bytes,
            &DocumentExtractOptions {
                pdf_password: Some("wrong-pass".into()),
                ..DocumentExtractOptions::default()
            },
        )
        .unwrap_err();
        let msg_wrong = err_wrong.to_string();
        assert!(
            msg_wrong.contains(PDF_ENCRYPTED_ERROR_TAG),
            "expected structured tag with wrong password, got: {msg_wrong}"
        );
    }

    #[test]
    fn shared_rich_golden_fixtures_match_rich_expected() {
        let fixtures_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("documents");
        let expected_raw = std::fs::read_to_string(fixtures_dir.join("rich_expected.json"))
            .expect("tests/fixtures/documents/rich_expected.json must exist");
        let expected: serde_json::Value = serde_json::from_str(&expected_raw).unwrap();
        let map = expected.as_object().unwrap();

        let rich_opts = DocumentExtractOptions {
            include_formatting: true,
            include_media_manifest: true,
            ..DocumentExtractOptions::default()
        };

        for (file_name, spec) in map {
            let bytes = std::fs::read(fixtures_dir.join(file_name))
                .unwrap_or_else(|e| panic!("failed reading fixture {file_name}: {e}"));

            if spec
                .get("expectError")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                let err = extract_document_bytes_with_options(
                    file_name,
                    &bytes,
                    &DocumentExtractOptions::default(),
                )
                .unwrap_err();
                if spec
                    .get("expectEncrypted")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    assert!(
                        err.to_string().contains(PDF_ENCRYPTED_ERROR_TAG),
                        "expected encrypted tag for {file_name}, got: {err}"
                    );
                }
                continue;
            }

            if let Some(plain_exact) = spec.get("plainExact").and_then(|v| v.as_str()) {
                let plain = extract_document_bytes(file_name, &bytes)
                    .unwrap_or_else(|e| panic!("plain extraction failed on {file_name}: {e}"))
                    .unwrap();
                assert_eq!(
                    plain.text, plain_exact,
                    "plain exact mismatch on {file_name}"
                );
            }

            if let Some(rich_exact) = spec.get("richExact").and_then(|v| v.as_str()) {
                let rich = extract_document_bytes_with_options(file_name, &bytes, &rich_opts)
                    .unwrap_or_else(|e| panic!("rich extraction failed on {file_name}: {e}"))
                    .unwrap();
                assert_eq!(rich.text, rich_exact, "rich exact mismatch on {file_name}");
                if let Some(forbidden) = spec.get("mustNotContain").and_then(|v| v.as_array()) {
                    for item in forbidden {
                        let needle = item.as_str().unwrap();
                        assert!(
                            !rich.text.contains(needle),
                            "rich output on {file_name} unexpectedly contained {needle}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn rich_ooxml_options_toggle_formatting_and_media_independently() {
        let xml = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:pPr><w:pStyle w:val="Heading2"/><w:jc w:val="right"/></w:pPr>
      <w:r><w:rPr><w:b/><w:sz w:val="21"/></w:rPr><w:t>Section</w:t></w:r>
    </w:p>
  </w:body>
</w:document>"#;
        let bytes = zip_stored(&[
            ("word/document.xml", xml),
            ("word/media/stamp.bin", "STAMP_PAYLOAD"),
        ]);

        let plain = extract_document_bytes("t.docx", &bytes).unwrap().unwrap();
        assert_eq!(plain.text, "Section");

        let fmt_only = extract_document_bytes_with_options(
            "t.docx",
            &bytes,
            &DocumentExtractOptions {
                include_formatting: true,
                include_media_manifest: false,
                ..DocumentExtractOptions::default()
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            fmt_only.text,
            "[H2] [Align: right] [Style: bold, size=10.5pt] Section"
        );
        assert!(!fmt_only.text.contains("[Media]"));

        let media_only = extract_document_bytes_with_options(
            "t.docx",
            &bytes,
            &DocumentExtractOptions {
                include_formatting: false,
                include_media_manifest: true,
                ..DocumentExtractOptions::default()
            },
        )
        .unwrap()
        .unwrap();
        assert!(media_only.text.starts_with("Section\n\n--- Embedded Media ---\n[Media] word/media/stamp.bin (13B, sha256="));
    }

    #[test]
    fn ofd_extracts_multipage_textcodes_with_separators_and_guards() {
        let ofd_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ofd:OFD xmlns:ofd="http://www.ofdspec.org/2016" Version="1.1" DocType="OFD">
  <ofd:DocBody>
    <ofd:DocRoot>Doc_0/Document.xml</ofd:DocRoot>
  </ofd:DocBody>
</ofd:OFD>"#;
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ofd:Document xmlns:ofd="http://www.ofdspec.org/2016">
  <ofd:CommonData>
    <ofd:TemplatePage ID="100" BaseLoc="Tpls/Tpl_0/Content.xml"/>
  </ofd:CommonData>
  <ofd:Pages>
    <ofd:Page ID="1" BaseLoc="Pages/Page_0/Content.xml"/>
    <ofd:Page ID="2" BaseLoc="Pages/Page_1/Content.xml"/>
  </ofd:Pages>
</ofd:Document>"#;
        let page0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<ofd:Page xmlns:ofd="http://www.ofdspec.org/2016">
  <ofd:Content>
    <ofd:Layer ID="10">
      <ofd:TextObject ID="11" Boundary="10 10 100 20">
        <ofd:TextCode X="0" Y="5">增值税电子普通发票</ofd:TextCode>
        <ofd:TextCode X="40" Y="5"> &amp; 校验码</ofd:TextCode>
      </ofd:TextObject>
      <ofd:TextObject ID="12" Boundary="10 30 100 20">
        <ofd:TextCode X="0" Y="5">金额: 1000.00</ofd:TextCode>
        <ofd:TextCode X="0" Y="12">税额: 60.00</ofd:TextCode>
      </ofd:TextObject>
    </ofd:Layer>
  </ofd:Content>
</ofd:Page>"#;
        // Second page uses unprefixed local-name <TextCode> as permitted by XML default namespaces.
        let page1 = r#"<?xml version="1.0" encoding="UTF-8"?>
<Page xmlns="http://www.ofdspec.org/2016">
  <Content>
    <Layer ID="20">
      <TextObject ID="21">
        <TextCode X="0" Y="5">第二页：商品明细 &lt;A&gt;</TextCode>
      </TextObject>
    </Layer>
  </Content>
</Page>"#;
        let bytes = zip_stored(&[
            ("OFD.xml", ofd_xml),
            ("Doc_0/Document.xml", doc_xml),
            ("Doc_0/Pages/Page_0/Content.xml", page0),
            ("Doc_0/Pages/Page_1/Content.xml", page1),
            (
                "Doc_0/Tpls/Tpl_0/Content.xml",
                r#"<ofd:Page><ofd:TextCode>TEMPLATE_SHOULD_NOT_APPEAR</ofd:TextCode></ofd:Page>"#,
            ),
        ]);

        assert_eq!(document_format_of_name("invoice.OFD"), Some("ofd"));
        assert_eq!(
            detect_session_kind(Path::new("a.ofd"), Path::new("b.ofd"), None),
            SessionKind::TextCompare
        );

        let extracted = extract_document_bytes("invoice.ofd", &bytes)
            .unwrap()
            .unwrap();
        assert_eq!(extracted.format_id, "ofd");
        let p1_pos = extracted.text.find("--- Page 1 ---").unwrap();
        let p2_pos = extracted.text.find("--- Page 2 ---").unwrap();
        assert!(p1_pos < p2_pos, "{}", extracted.text);
        assert!(extracted.text.contains("增值税电子普通发票 & 校验码"), "{}", extracted.text);
        assert!(extracted.text.contains("金额: 1000.00\n税额: 60.00"), "{}", extracted.text);
        assert!(extracted.text.contains("第二页：商品明细 <A>"), "{}", extracted.text);
        assert!(!extracted.text.contains("TEMPLATE_SHOULD_NOT_APPEAR"));

        // Rejects path traversal in DocRoot / BaseLoc.
        let evil_ofd = zip_stored(&[(
            "OFD.xml",
            r#"<ofd:OFD><ofd:DocBody><ofd:DocRoot>../../etc/passwd</ofd:DocRoot></ofd:DocBody></ofd:OFD>"#,
        )]);
        assert!(extract_document_bytes("evil.ofd", &evil_ofd).is_err());

        // Rejects empty/invalid OFD archive.
        let empty_ofd = zip_stored(&[("readme.txt", "not an ofd")]);
        assert!(extract_document_bytes("broken.ofd", &empty_ofd).is_err());
    }

    #[test]
    fn epub_extracts_spine_reading_order_chapters_and_strips_tags_safely() {
        let container_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
        let opf_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <manifest>
    <item id="ch2" href="Text/Chapter%202.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch1" href="Text/ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="css" href="Styles/book.css" media-type="text/css"/>
  </manifest>
  <spine>
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
  </spine>
</package>"#;
        let ch1 = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head>
    <title>Hidden Head Title</title>
    <style>body { color: red; }</style>
    <script>alert('xss');</script>
  </head>
  <body>
    <h1>第一章：开端</h1>
    <p>第一段正文包含 <em>强调词</em> &amp; 实体&mdash;破折号&nbsp;空格。</p>
    <ul><li>要点一</li><li>要点二</li></ul>
  </body>
</html>"#;
        let ch2 = r#"<html xmlns="http://www.w3.org/1999/xhtml">
  <body>
    <h2>Chapter 2: Tables</h2>
    <table>
      <tr><th>Item</th><th>Qty</th></tr>
      <tr><td>Alpha</td><td>42</td></tr>
    </table>
    <p>Final paragraph.</p>
  </body>
</html>"#;

        // Deliberately store ch2 before ch1 in ZIP to verify spine order is respected.
        let bytes = zip_stored(&[
            ("OEBPS/Text/Chapter 2.xhtml", ch2),
            ("META-INF/container.xml", container_xml),
            ("OEBPS/content.opf", opf_xml),
            ("OEBPS/Styles/book.css", "body { font-size: 12pt; }"),
            ("OEBPS/Text/ch1.xhtml", ch1),
        ]);

        assert_eq!(document_format_of_name("novel.EPUB"), Some("epub"));
        assert_eq!(
            detect_session_kind(Path::new("a.epub"), Path::new("b.epub"), None),
            SessionKind::TextCompare
        );

        let extracted = extract_document_bytes("novel.epub", &bytes)
            .unwrap()
            .unwrap();
        assert_eq!(extracted.format_id, "epub");
        let pos1 = extracted.text.find("第一章：开端").unwrap();
        let pos2 = extracted.text.find("Chapter 2: Tables").unwrap();
        assert!(pos1 < pos2, "spine order must place ch1 before ch2: {}", extracted.text);
        assert!(extracted.text.contains("第一段正文包含 强调词 & 实体—破折号 空格。"), "{}", extracted.text);
        assert!(extracted.text.contains("- 要点一"), "{}", extracted.text);
        assert!(extracted.text.contains("Alpha\t42"), "{}", extracted.text);
        assert!(!extracted.text.contains("Hidden Head Title"));
        assert!(!extracted.text.contains("alert('xss')"));
        assert!(!extracted.text.contains("color: red"));
        assert!(!extracted.text.contains("<h1>"));

        // Rejects path traversal in container.xml / manifest href.
        let evil_epub = zip_stored(&[(
            "META-INF/container.xml",
            r#"<container><rootfiles><rootfile full-path="../../../secret.opf"/></rootfiles></container>"#,
        )]);
        assert!(extract_document_bytes("evil.epub", &evil_epub).is_err());
    }

    #[test]
    fn ofd_and_epub_enforce_zip_bomb_entry_size_caps() {
        // Construct a highly compressible 33 MiB payload (> 32 MiB MAX_ENTRY_BYTES) that
        // deflates down to ~34 KB, verifying both OFD and EPUB reject ZIP bombs cleanly.
        let bomb_body = "A".repeat(33 * 1024 * 1024);

        let ofd_bomb = zip_stored(&[
            (
                "OFD.xml",
                r#"<ofd:OFD><ofd:DocBody><ofd:DocRoot>Doc_0/Document.xml</ofd:DocRoot></ofd:DocBody></ofd:OFD>"#,
            ),
            (
                "Doc_0/Document.xml",
                r#"<ofd:Document><ofd:Pages><ofd:Page ID="1" BaseLoc="Pages/Page_0/Content.xml"/></ofd:Pages></ofd:Document>"#,
            ),
            ("Doc_0/Pages/Page_0/Content.xml", &bomb_body),
        ]);
        let ofd_err = extract_document_bytes("bomb.ofd", &ofd_bomb).unwrap_err();
        assert!(matches!(ofd_err, CoreError::FileTooLarge(_)), "got {ofd_err:?}");

        let epub_bomb = zip_stored(&[
            (
                "META-INF/container.xml",
                r#"<container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#,
            ),
            (
                "OEBPS/content.opf",
                r#"<package><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#,
            ),
            ("OEBPS/ch1.xhtml", &bomb_body),
        ]);
        let epub_err = extract_document_bytes("bomb.epub", &epub_bomb).unwrap_err();
        assert!(matches!(epub_err, CoreError::FileTooLarge(_)), "got {epub_err:?}");
    }
}
