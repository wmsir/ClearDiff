use std::borrow::Cow;
use std::io::Read;
use std::path::Path;

use chardetng::EncodingDetector;
use encoding_rs::{Encoding, GB18030, GBK, UTF_16BE, UTF_16LE, UTF_8, WINDOWS_1252};
use serde::{Deserialize, Serialize};

use crate::{clean_display_path, detect_language_from_path, validate_path, CoreError, CoreResult};

pub const MAX_TEXT_FILE_BYTES: u64 = 64 * 1024 * 1024; // 64 MB

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
    Mixed,
}

impl LineEnding {
    pub fn as_str(&self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
            LineEnding::Cr => "CR",
            LineEnding::Mixed => "MIXED",
        }
    }

    pub fn from_label(label: &str) -> Self {
        match label.trim().to_ascii_uppercase().as_str() {
            "CRLF" | "WINDOWS" => LineEnding::CrLf,
            "CR" | "MAC" => LineEnding::Cr,
            _ => LineEnding::Lf,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextFileDocument {
    pub path: String,
    pub file_name: String,
    pub content: String,
    pub encoding: String,
    pub has_bom: bool,
    pub line_ending: String,
    pub byte_size: u64,
    pub line_count: usize,
    pub language: String,
    pub is_binary: bool,
    pub read_only: bool,
    pub modified_ms: Option<i64>,
    /// `docx` / `pdf` / `pptx` / `odt` / `odp` / `rtf` when `content` is extracted body text.
    #[serde(default)]
    pub source_format: String,
    /// Bilingual note describing what the extraction included and left out.
    #[serde(default)]
    pub extraction_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextFileStats {
    pub path: String,
    pub byte_size: u64,
    pub line_count: usize,
    pub encoding: String,
    pub has_bom: bool,
    pub line_ending: String,
}

pub fn is_probably_binary(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    // Check UTF-16 BOM first — UTF-16 legitimately contains NUL bytes
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return false;
    }
    let sample_len = bytes.len().min(8192);
    let sample = &bytes[..sample_len];
    let mut nul_count = 0usize;
    let mut ctrl_count = 0usize;
    for &b in sample {
        if b == 0 {
            nul_count += 1;
        } else if b < 0x09 || (b > 0x0D && b < 0x20 && b != 0x1B) {
            ctrl_count += 1;
        }
    }
    nul_count > 0 || (ctrl_count * 100 / sample_len) > 15
}

pub fn detect_line_ending(text: &str) -> LineEnding {
    let mut crlf = 0usize;
    let mut lf = 0usize;
    let mut cr = 0usize;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    crlf += 1;
                    i += 2;
                    continue;
                } else {
                    cr += 1;
                }
            }
            b'\n' => {
                lf += 1;
            }
            _ => {}
        }
        i += 1;
    }
    let kinds = usize::from(crlf > 0) + usize::from(lf > 0) + usize::from(cr > 0);
    if kinds > 1 {
        LineEnding::Mixed
    } else if crlf > 0 {
        LineEnding::CrLf
    } else if cr > 0 {
        LineEnding::Cr
    } else {
        LineEnding::Lf
    }
}

fn resolve_encoding(name: &str) -> (&'static Encoding, &'static str, bool) {
    match name.trim().to_ascii_uppercase().as_str() {
        "UTF-8 BOM" | "UTF-8-BOM" | "UTF8-BOM" => (UTF_8, "UTF-8", true),
        "UTF-8" | "UTF8" => (UTF_8, "UTF-8", false),
        "GBK" | "GB18030" | "GB2312" => (GB18030, "GB18030", false),
        "UTF-16LE" | "UTF-16 LE" => (UTF_16LE, "UTF-16 LE", false),
        "UTF-16BE" | "UTF-16 BE" => (UTF_16BE, "UTF-16 BE", false),
        "WINDOWS-1252" | "CP1252" | "ISO-8859-1" | "LATIN1" => {
            (WINDOWS_1252, "Windows-1252", false)
        }
        _ => {
            if let Some(enc) = Encoding::for_label(name.trim().as_bytes()) {
                (enc, enc.name(), false)
            } else {
                (UTF_8, "UTF-8", false)
            }
        }
    }
}

/// Decodes raw bytes preserving the original line endings (`\r\n`, `\r`, `\n`),
/// along with detected encoding, BOM flag, and line-ending classification.
pub fn decode_bytes_raw(
    raw: &[u8],
    encoding_override: Option<&str>,
) -> (String, String, bool, LineEnding) {
    let (enc, label, has_bom, slice) = if let Some(ov) = encoding_override {
        let (e, lbl, wants_bom) = resolve_encoding(ov);
        let stripped = if e == UTF_8 && raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
            &raw[3..]
        } else if (e == UTF_16LE && raw.starts_with(&[0xFF, 0xFE]))
            || (e == UTF_16BE && raw.starts_with(&[0xFE, 0xFF]))
        {
            &raw[2..]
        } else {
            raw
        };
        (
            e,
            lbl.to_string(),
            wants_bom || stripped.len() != raw.len(),
            stripped,
        )
    } else if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (UTF_8, "UTF-8".to_string(), true, &raw[3..])
    } else if raw.starts_with(&[0xFF, 0xFE]) {
        (UTF_16LE, "UTF-16 LE".to_string(), true, &raw[2..])
    } else if raw.starts_with(&[0xFE, 0xFF]) {
        (UTF_16BE, "UTF-16 BE".to_string(), true, &raw[2..])
    } else if std::str::from_utf8(raw).is_ok() {
        (UTF_8, "UTF-8".to_string(), false, raw)
    } else {
        let mut detector = EncodingDetector::new();
        detector.feed(raw, true);
        let guessed = detector.guess(None, true);
        let lbl = if guessed == GB18030 || guessed == GBK {
            "GB18030"
        } else if guessed == WINDOWS_1252 {
            "Windows-1252"
        } else {
            guessed.name()
        };
        (guessed, lbl.to_string(), false, raw)
    };

    let (decoded, _, _) = enc.decode(slice);
    let line_ending = detect_line_ending(&decoded);
    (decoded.into_owned(), label, has_bom, line_ending)
}

/// Decodes raw bytes into normalized LF text along with detected encoding & BOM metadata.
pub fn decode_bytes(
    raw: &[u8],
    encoding_override: Option<&str>,
) -> (String, String, bool, LineEnding) {
    let (decoded, label, has_bom, line_ending) = decode_bytes_raw(raw, encoding_override);
    // Avoid 2x full-file String clones when the file is already pure LF (most source files).
    let normalized = match line_ending {
        LineEnding::Lf => decoded,
        LineEnding::CrLf => decoded.replace("\r\n", "\n"),
        LineEnding::Cr => decoded.replace('\r', "\n"),
        LineEnding::Mixed => decoded.replace("\r\n", "\n").replace('\r', "\n"),
    };
    (normalized, label, has_bom, line_ending)
}

/// Encodes text back to raw bytes with specified encoding, BOM, and line endings.
pub fn encode_text(text: &str, encoding: &str, line_ending: &str, with_bom: bool) -> Vec<u8> {
    let eol = LineEnding::from_label(line_ending);
    let canonical_lf: Cow<'_, str> = if !text.contains('\r') {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    };
    let formatted: Cow<'_, str> = match eol {
        LineEnding::CrLf => Cow::Owned(canonical_lf.replace('\n', "\r\n")),
        LineEnding::Cr => Cow::Owned(canonical_lf.replace('\n', "\r")),
        LineEnding::Lf | LineEnding::Mixed => canonical_lf,
    };

    let (enc, _, _) = resolve_encoding(encoding);
    let mut out = Vec::with_capacity(formatted.len() + 4);
    if enc == UTF_16LE {
        if with_bom {
            out.extend_from_slice(&[0xFF, 0xFE]);
        }
        for u in formatted.encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        return out;
    }
    if enc == UTF_16BE {
        if with_bom {
            out.extend_from_slice(&[0xFE, 0xFF]);
        }
        for u in formatted.encode_utf16() {
            out.extend_from_slice(&u.to_be_bytes());
        }
        return out;
    }

    if enc == UTF_8 && with_bom {
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    let (encoded, _, _) = enc.encode(&formatted);
    out.extend_from_slice(&encoded);
    out
}

fn count_text_lines_fast(content: &str) -> usize {
    if content.is_empty() {
        return 0;
    }
    let bytes = content.as_bytes();
    let mut breaks = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                breaks += 1;
                i += 1;
            }
            b'\r' => {
                breaks += 1;
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    breaks + 1
}

#[derive(Debug, Clone, Default)]
pub struct TextReadOptions {
    pub encoding_override: Option<String>,
    /// Override for max file bytes (defaults to `MAX_TEXT_FILE_BYTES` = 64 MB).
    pub max_bytes: Option<u64>,
    /// Optional password for opening encrypted PDF documents.
    pub pdf_password: Option<String>,
}

pub fn read_text_file(
    path: &Path,
    encoding_override: Option<&str>,
) -> CoreResult<TextFileDocument> {
    read_text_file_with_options(
        path,
        &TextReadOptions {
            encoding_override: encoding_override.map(str::to_string),
            max_bytes: None,
            pdf_password: None,
        },
    )
}

pub fn read_text_file_with_options(
    path: &Path,
    opts: &TextReadOptions,
) -> CoreResult<TextFileDocument> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let max_bytes = opts
        .max_bytes
        .unwrap_or(MAX_TEXT_FILE_BYTES)
        .clamp(16 * 1024 * 1024, 512 * 1024 * 1024);
    let max_mb = max_bytes / (1024 * 1024);
    let meta = std::fs::metadata(path)?;
    if meta.len() > max_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过文本对比上限 {max_mb}MB，请调大偏好设置上限或改用十六进制比较 / exceeds {max_mb}MB text limit",
            path.display()
        )));
    }
    // Bounded read avoids TOCTOU growth or special-file OOM even if file grows after stat().
    let file = std::fs::File::open(path)?;
    let mut raw = Vec::with_capacity((meta.len() as usize).min(4 * 1024 * 1024));
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > max_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过文本对比上限 {max_mb}MB，请调大偏好设置上限或改用十六进制比较 / exceeds {max_mb}MB text limit",
            path.display()
        )));
    }
    let display = clean_display_path(path);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);

    // Extract Office/PDF/RTF documents directly from raw bytes without wasting RAM
    // running encoding detection and decoding binary containers into garbage UTF-8.
    if crate::document::document_format_of_name(&file_name).is_some() {
        let mut doc = TextFileDocument {
            language: "plaintext".to_string(),
            path: display,
            file_name,
            content: String::new(),
            encoding: "UTF-8".to_string(),
            has_bom: false,
            line_ending: LineEnding::Lf.as_str().to_string(),
            byte_size: raw.len() as u64,
            line_count: 0,
            is_binary: false,
            read_only: true,
            modified_ms,
            source_format: String::new(),
            extraction_note: String::new(),
        };
        let doc_opts = crate::document::DocumentExtractOptions {
            pdf_password: opts.pdf_password.clone(),
            ..Default::default()
        };
        apply_document_extraction_with_options(&mut doc, &raw, &doc_opts)?;
        return Ok(doc);
    }

    let is_binary = is_probably_binary(&raw);
    let (content, encoding, has_bom, line_ending) =
        decode_bytes(&raw, opts.encoding_override.as_deref());
    let line_count = if content.is_empty() {
        0
    } else {
        content.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1
    };

    Ok(TextFileDocument {
        language: detect_language_from_path(&display),
        path: display,
        file_name,
        content,
        encoding,
        has_bom,
        line_ending: line_ending.as_str().to_string(),
        byte_size: raw.len() as u64,
        line_count,
        is_binary,
        read_only: meta.permissions().readonly(),
        modified_ms,
        source_format: String::new(),
        extraction_note: String::new(),
    })
}

/// Replaces decoded bytes with extracted document body text when `file_name` is Word, PDF,
/// PowerPoint, ODT/ODP, or RTF. Extracted documents are forced read-only so plain text cannot
/// be written back over the original package.
pub fn apply_document_extraction(doc: &mut TextFileDocument, raw: &[u8]) -> CoreResult<()> {
    apply_document_extraction_with_options(
        doc,
        raw,
        &crate::document::DocumentExtractOptions::default(),
    )
}

pub fn apply_document_extraction_with_options(
    doc: &mut TextFileDocument,
    raw: &[u8],
    opts: &crate::document::DocumentExtractOptions,
) -> CoreResult<()> {
    let Some(extracted) =
        crate::document::extract_document_bytes_with_options(&doc.file_name, raw, opts)?
    else {
        return Ok(());
    };
    doc.content = extracted.text;
    doc.encoding = "UTF-8".to_string();
    doc.has_bom = false;
    doc.line_ending = LineEnding::Lf.as_str().to_string();
    doc.line_count = if doc.content.is_empty() {
        0
    } else {
        doc.content.split('\n').count()
    };
    doc.is_binary = false;
    doc.read_only = true;
    doc.language = "plaintext".to_string();
    doc.source_format = extracted.format_id.to_string();
    doc.extraction_note = extracted.note;
    Ok(())
}

pub fn write_text_file(
    path: &Path,
    content: &str,
    encoding: &str,
    line_ending: &str,
    with_bom: bool,
) -> CoreResult<TextFileStats> {
    validate_path(path)?;
    if crate::document::document_format_of_path(path).is_some() {
        return Err(CoreError::PermissionDenied(
            "不能把提取出的纯文本覆盖回 Word / PDF / 演示文稿原文件，请另存为 .txt 或 .md / Cannot overwrite the original document with extracted plain text; save as .txt or .md"
                .into(),
        ));
    }
    let (_, resolved_label, _) = resolve_encoding(encoding);
    let bytes = encode_text(content, encoding, line_ending, with_bom);
    crate::atomic_write_bytes(path, &bytes)?;
    let line_count = count_text_lines_fast(content);
    Ok(TextFileStats {
        path: clean_display_path(path),
        byte_size: bytes.len() as u64,
        line_count,
        encoding: resolved_label.to_string(),
        has_bom: with_bom,
        line_ending: LineEnding::from_label(line_ending).as_str().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_gb18030_and_utf16() {
        let sample = "第一行：明镜比对 ClearDiff\n第二行：专业对比工具";
        let gbk = encode_text(sample, "GB18030", "CRLF", false);
        let (decoded, enc, bom, eol) = decode_bytes(&gbk, None);
        assert_eq!(decoded, sample);
        assert_eq!(enc, "GB18030");
        assert!(!bom);
        assert_eq!(eol, LineEnding::CrLf);

        let u16 = encode_text(sample, "UTF-16 LE", "LF", true);
        let (decoded16, enc16, bom16, _) = decode_bytes(&u16, None);
        assert_eq!(decoded16, sample);
        assert_eq!(enc16, "UTF-16 LE");
        assert!(bom16);
    }

    #[test]
    fn roundtrips_chardetng_encodings_and_utf16_no_bom_override() {
        // Shift_JIS must round-trip without falling back to UTF-8.
        let jp = "こんにちは世界\nテスト";
        let sjis = encode_text(jp, "Shift_JIS", "LF", false);
        assert_ne!(sjis, jp.as_bytes());
        let (decoded_jp, enc_jp, bom_jp, _) = decode_bytes(&sjis, Some("Shift_JIS"));
        assert_eq!(decoded_jp, jp);
        assert_eq!(enc_jp, "Shift_JIS");
        assert!(!bom_jp);

        // UTF-16 LE override on BOM-less bytes must not fabricate has_bom=true.
        let u16_no_bom = encode_text("hello", "UTF-16 LE", "LF", false);
        assert!(!u16_no_bom.starts_with(&[0xFF, 0xFE]));
        let (decoded, enc, bom, _) = decode_bytes(&u16_no_bom, Some("UTF-16 LE"));
        assert_eq!(decoded, "hello");
        assert_eq!(enc, "UTF-16 LE");
        assert!(!bom);

        // decode_bytes_raw preserves CRLF for ignore_line_endings: false comparisons.
        let (raw_text, _, _, eol) = decode_bytes_raw(b"a\r\nb\r\n", None);
        assert_eq!(raw_text, "a\r\nb\r\n");
        assert_eq!(eol, LineEnding::CrLf);
    }

    #[test]
    fn detects_binary_properly() {
        assert!(!is_probably_binary(b"Hello World\r\nLine 2\n"));
        assert!(is_probably_binary(&[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00
        ]));
    }
}
