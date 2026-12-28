//! PDF page inspection, visual page rendering, and page-by-page visual comparison.
//!
//! Uses system rasterizers (`pdftoppm`, `mutool`, or macOS Quick Look) when available and
//! always falls back to a deterministic built-in vector/embedded-image SVG renderer so visual
//! page comparison works offline on every desktop platform with zero external tools required.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use base64::Engine as _;
use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId};
use serde::{Deserialize, Serialize};

use crate::document::PDF_ENCRYPTED_ERROR_TAG;
use crate::ocr::{find_executable_in_path, run_command_with_timeout, TempDirGuard};
use crate::{clean_display_path, sha256_hex, validate_path, CoreError, CoreResult};

const MAX_PDF_RENDER_FILE_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_RENDER_DPI: u32 = 144;
const MIN_RENDER_DPI: u32 = 72;
const MAX_RENDER_DPI: u32 = 300;
const EXTERNAL_RENDER_TIMEOUT_SECS: u64 = 20;
const MAX_RENDER_OUTPUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_EMBEDDED_IMAGE_PIXELS: usize = 4096 * 4096;
const MAX_SVG_TEXT_ITEMS: usize = 4000;
const MAX_SVG_IMAGES: usize = 32;

/// Metadata for a single PDF page.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPageInfo {
    /// Zero-based page index.
    pub page_index: usize,
    /// One-based page number.
    pub page_number: u32,
    /// Page width in PDF points (1 pt = 1/72 inch).
    pub width_pt: f64,
    /// Page height in PDF points.
    pub height_pt: f64,
    /// Page rotation in degrees (0, 90, 180, or 270).
    pub rotation: i32,
    /// Whether any extractable text layer was detected on this page.
    pub has_text_layer: bool,
    /// Approximate number of non-whitespace characters in the page text layer.
    pub text_char_count: usize,
    /// Number of embedded raster image XObjects referenced by this page.
    pub image_count: usize,
}

/// Structural summary of a PDF document's pages.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfDocumentInfo {
    pub path: String,
    pub page_count: usize,
    pub is_encrypted: bool,
    pub pdf_version: String,
    pub pages: Vec<PdfPageInfo>,
}

/// Rendering backend used to produce a visual PDF page image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PdfRenderBackend {
    Pdftoppm,
    Mutool,
    MacOsQuickLook,
    BuiltinVectorFallback,
}

/// A rendered PDF page encoded as a base64 PNG or SVG data URL.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderedPdfPage {
    pub page_index: usize,
    pub page_number: u32,
    pub width_px: u32,
    pub height_px: u32,
    pub width_pt: f64,
    pub height_pt: f64,
    pub dpi: u32,
    pub mime_type: String,
    pub data_url: String,
    pub backend: PdfRenderBackend,
    pub has_text_layer: bool,
    pub image_count: usize,
    pub text_preview: String,
    pub content_sha256: String,
}

/// Page-by-page visual comparison result between two PDF files.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPageVisualDiff {
    pub page_index: usize,
    pub left_page_count: usize,
    pub right_page_count: usize,
    pub left: Option<RenderedPdfPage>,
    pub right: Option<RenderedPdfPage>,
    pub dimensions_match: bool,
    pub visual_identical: bool,
    pub text_identical: bool,
    pub text_change_ratio: f64,
    pub left_text_summary: String,
    pub right_text_summary: String,
    pub summary: String,
}

struct LoadedPdf {
    doc: Document,
    was_encrypted: bool,
    decrypted_bytes: Option<Vec<u8>>,
}

fn read_pdf_file_bounded(path: &Path) -> CoreResult<Vec<u8>> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(format!(
            "PDF 文件不存在 / PDF file not found: {}",
            clean_display_path(path)
        )));
    }
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_PDF_RENDER_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "PDF 超过 64MB 视觉对比上限 / PDF exceeds 64MB visual comparison limit".into(),
        ));
    }
    let file = std::fs::File::open(path)?;
    let mut raw = Vec::with_capacity((meta.len() as usize).min(4 * 1024 * 1024));
    file.take(MAX_PDF_RENDER_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_PDF_RENDER_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "PDF 超过 64MB 视觉对比上限 / PDF exceeds 64MB visual comparison limit".into(),
        ));
    }
    Ok(raw)
}

fn load_pdf_document(raw: &[u8], password: Option<&str>) -> CoreResult<LoadedPdf> {
    let head = &raw[..raw.len().min(1024)];
    let Some(pdf_pos) = head.windows(5).position(|w| w == b"%PDF-") else {
        return Err(CoreError::ParseError(
            "不是有效的 PDF 文件 / Not a valid PDF document".into(),
        ));
    };
    let slice = &raw[pdf_pos..];
    let loaded = crate::with_suppressed_panic_hook(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Document::load_mem(slice)))
    });
    let mut doc = match loaded {
        Ok(Ok(d)) => d,
        Ok(Err(err)) => {
            return Err(CoreError::ParseError(format!(
                "无法解析 PDF 结构: {err} / Failed to parse PDF structure: {err}"
            )));
        }
        Err(_) => {
            return Err(CoreError::ParseError(
                "PDF 文件结构损坏，无法解析 / PDF structure is malformed and cannot be parsed"
                    .into(),
            ));
        }
    };

    let mut was_encrypted = false;
    let mut decrypted_bytes = None;
    if doc.is_encrypted() {
        was_encrypted = true;
        let pwd = password.unwrap_or("");
        let dec_res = crate::with_suppressed_panic_hook(|| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| doc.decrypt(pwd)))
        });
        match dec_res {
            Ok(Ok(())) => {
                let mut saved = Vec::new();
                if doc.save_to(&mut saved).is_ok() && !saved.is_empty() {
                    decrypted_bytes = Some(saved);
                }
            }
            _ => {
                if password.is_some_and(|p| !p.is_empty()) {
                    return Err(CoreError::ParseError(format!(
                        "{PDF_ENCRYPTED_ERROR_TAG} PDF 密码不正确，请重新输入 / Incorrect PDF password, please try again"
                    )));
                }
                return Err(CoreError::ParseError(format!(
                    "{PDF_ENCRYPTED_ERROR_TAG} PDF 已加密，请输入打开密码 / This PDF is encrypted; enter its password to unlock"
                )));
            }
        }
    }

    Ok(LoadedPdf {
        doc,
        was_encrypted,
        decrypted_bytes,
    })
}

fn parse_rect_box(doc: &Document, obj: &Object) -> Option<[f64; 4]> {
    let resolved = doc.dereference(obj).ok().map(|(_, o)| o).unwrap_or(obj);
    let arr = resolved.as_array().ok()?;
    if arr.len() < 4 {
        return None;
    }
    let mut coords = [0.0f64; 4];
    for (idx, item) in arr.iter().take(4).enumerate() {
        let deref = doc.dereference(item).ok().map(|(_, o)| o).unwrap_or(item);
        coords[idx] = f64::from(deref.as_float().ok()?);
    }
    let w = (coords[2] - coords[0]).abs();
    let h = (coords[3] - coords[1]).abs();
    if w > 1.0 && h > 1.0 && w.is_finite() && h.is_finite() {
        Some(coords)
    } else {
        None
    }
}

fn inherited_page_attr<'a>(doc: &'a Document, page_id: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut cur = page_id;
    let mut visited = HashSet::new();
    for _ in 0..32 {
        if !visited.insert(cur) {
            break;
        }
        let dict = doc.get_dictionary(cur).ok()?;
        if let Ok(val) = dict.get(key) {
            return Some(val);
        }
        match dict.get(b"Parent").and_then(Object::as_reference) {
            Ok(parent_id) => cur = parent_id,
            Err(_) => break,
        }
    }
    None
}

fn resolve_page_box_and_rotation(doc: &Document, page_id: ObjectId) -> ([f64; 4], i32) {
    let media_box = inherited_page_attr(doc, page_id, b"CropBox")
        .and_then(|o| parse_rect_box(doc, o))
        .or_else(|| {
            inherited_page_attr(doc, page_id, b"MediaBox").and_then(|o| parse_rect_box(doc, o))
        })
        .unwrap_or([0.0, 0.0, 612.0, 792.0]);

    let raw_rot = inherited_page_attr(doc, page_id, b"Rotate")
        .and_then(|o| doc.dereference(o).ok().map(|(_, v)| v))
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0);
    let rotation = ((raw_rot % 360) + 360) as i32 % 360;
    (media_box, rotation)
}

fn resolve_page_dimensions(media_box: [f64; 4], rotation: i32) -> (f64, f64) {
    let w = (media_box[2] - media_box[0]).abs().max(1.0);
    let h = (media_box[3] - media_box[1]).abs().max(1.0);
    if rotation == 90 || rotation == 270 {
        (h, w)
    } else {
        (w, h)
    }
}

struct PageImageEntry<'a> {
    name: String,
    width: u32,
    height: u32,
    color_space: Option<String>,
    bits_per_component: u8,
    filters: Vec<String>,
    stream: &'a lopdf::Stream,
}

fn collect_page_images<'a>(doc: &'a Document, page_id: ObjectId) -> Vec<PageImageEntry<'a>> {
    let mut out = Vec::new();
    let Ok((inline_res, inherited_ids)) = doc.get_page_resources(page_id) else {
        return out;
    };
    let mut resource_dicts: Vec<&Dictionary> = Vec::new();
    if let Some(d) = inline_res {
        resource_dicts.push(d);
    }
    for rid in inherited_ids {
        if let Ok(d) = doc.get_dictionary(rid) {
            resource_dicts.push(d);
        }
    }

    let mut seen_names = HashSet::new();
    for res in resource_dicts {
        let Ok(xobj_dict) = doc.get_dict_in_dict(res, b"XObject") else {
            continue;
        };
        for (raw_name, val) in xobj_dict.iter() {
            let name = String::from_utf8_lossy(raw_name).into_owned();
            if !seen_names.insert(name.clone()) {
                continue;
            }
            let Ok((_, resolved)) = doc.dereference(val) else {
                continue;
            };
            let Ok(stream) = resolved.as_stream() else {
                continue;
            };
            let is_image = stream
                .dict
                .get(b"Subtype")
                .and_then(Object::as_name)
                .is_ok_and(|s| s == b"Image");
            if !is_image {
                continue;
            }
            let width = stream
                .dict
                .get_deref(b"Width", doc)
                .and_then(Object::as_i64)
                .unwrap_or(0)
                .max(0) as u32;
            let height = stream
                .dict
                .get_deref(b"Height", doc)
                .and_then(Object::as_i64)
                .unwrap_or(0)
                .max(0) as u32;
            let bpc = stream
                .dict
                .get_deref(b"BitsPerComponent", doc)
                .and_then(Object::as_i64)
                .unwrap_or(8)
                .clamp(1, 16) as u8;
            let color_space = stream.dict.get_deref(b"ColorSpace", doc).ok().and_then(|o| match o {
                Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
                Object::Array(arr) => arr
                    .first()
                    .and_then(|item| item.as_name().ok())
                    .map(|n| String::from_utf8_lossy(n).into_owned()),
                _ => None,
            });
            let mut filters = Vec::new();
            if let Ok(fobj) = stream.dict.get_deref(b"Filter", doc) {
                match fobj {
                    Object::Name(n) => filters.push(String::from_utf8_lossy(n).into_owned()),
                    Object::Array(arr) => {
                        for item in arr {
                            if let Ok(n) = item.as_name() {
                                filters.push(String::from_utf8_lossy(n).into_owned());
                            }
                        }
                    }
                    _ => {}
                }
            }
            out.push(PageImageEntry {
                name,
                width,
                height,
                color_space,
                bits_per_component: bpc,
                filters,
                stream,
            });
        }
    }
    out
}

fn extract_page_plain_text(doc: &Document, page_number: u32, page_id: ObjectId) -> String {
    let direct = crate::with_suppressed_panic_hook(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            doc.extract_text(&[page_number])
        }))
    });
    if let Ok(Ok(t)) = direct {
        let trimmed = t.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    // Fallback: decode printable text operations directly from the page content stream.
    let positioned = extract_positioned_text_items(doc, page_id);
    positioned
        .into_iter()
        .map(|item| item.text)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Inspects a PDF document and returns page count, MediaBox dimensions, text-layer presence,
/// and embedded image counts for every page.
pub fn inspect_pdf_pages(path: &Path, password: Option<&str>) -> CoreResult<PdfDocumentInfo> {
    let raw = read_pdf_file_bounded(path)?;
    let loaded = load_pdf_document(&raw, password)?;
    let page_map = loaded.doc.get_pages();
    let mut pages = Vec::with_capacity(page_map.len());

    for (page_index, (page_number, page_id)) in page_map.into_iter().enumerate() {
        let (media_box, rotation) = resolve_page_box_and_rotation(&loaded.doc, page_id);
        let (width_pt, height_pt) = resolve_page_dimensions(media_box, rotation);
        let images = collect_page_images(&loaded.doc, page_id);
        let text = extract_page_plain_text(&loaded.doc, page_number, page_id);
        let text_char_count = text.chars().filter(|c| !c.is_whitespace()).count();
        pages.push(PdfPageInfo {
            page_index,
            page_number,
            width_pt,
            height_pt,
            rotation,
            has_text_layer: text_char_count > 0,
            text_char_count,
            image_count: images.len(),
        });
    }

    Ok(PdfDocumentInfo {
        path: clean_display_path(path),
        page_count: pages.len(),
        is_encrypted: loaded.was_encrypted,
        pdf_version: loaded.doc.version.clone(),
        pages,
    })
}

fn find_pdftoppm_binary() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        find_executable_in_path(&["pdftoppm.exe", "pdftoppm"], &[])
    }
    #[cfg(target_os = "macos")]
    {
        find_executable_in_path(
            &["pdftoppm"],
            &["/opt/homebrew/bin/pdftoppm", "/usr/local/bin/pdftoppm"],
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        find_executable_in_path(
            &["pdftoppm"],
            &["/usr/bin/pdftoppm", "/usr/local/bin/pdftoppm"],
        )
    }
}

fn find_mutool_binary() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        find_executable_in_path(&["mutool.exe", "mutool"], &[])
    }
    #[cfg(target_os = "macos")]
    {
        find_executable_in_path(
            &["mutool"],
            &["/opt/homebrew/bin/mutool", "/usr/local/bin/mutool"],
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        find_executable_in_path(&["mutool"], &["/usr/bin/mutool", "/usr/local/bin/mutool"])
    }
}

fn render_via_pdftoppm(
    input_pdf: &Path,
    page_number: u32,
    dpi: u32,
    out_dir: &Path,
) -> Option<PathBuf> {
    let bin = find_pdftoppm_binary()?;
    let prefix = out_dir.join(format!("page-{page_number}"));
    let mut cmd = Command::new(bin);
    cmd.args([
        "-png",
        "-r",
        &dpi.to_string(),
        "-f",
        &page_number.to_string(),
        "-l",
        &page_number.to_string(),
        "-singlefile",
    ])
    .arg(input_pdf)
    .arg(prefix);
    let out = run_command_with_timeout(
        cmd,
        None,
        Duration::from_secs(EXTERNAL_RENDER_TIMEOUT_SECS),
        1024 * 1024,
    )
    .ok()?;
    if !out.success {
        return None;
    }
    let expected = out_dir.join(format!("page-{page_number}.png"));
    if expected.is_file() {
        Some(expected)
    } else {
        None
    }
}

fn render_via_mutool(
    input_pdf: &Path,
    page_number: u32,
    dpi: u32,
    out_dir: &Path,
) -> Option<PathBuf> {
    let bin = find_mutool_binary()?;
    let target = out_dir.join(format!("mutool-page-{page_number}.png"));
    let mut cmd = Command::new(bin);
    cmd.args(["draw", "-F", "png", "-r", &dpi.to_string(), "-o"])
        .arg(&target)
        .arg(input_pdf)
        .arg(page_number.to_string());
    let out = run_command_with_timeout(
        cmd,
        None,
        Duration::from_secs(EXTERNAL_RENDER_TIMEOUT_SECS),
        1024 * 1024,
    )
    .ok()?;
    if !out.success {
        return None;
    }
    if target.is_file() {
        Some(target)
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn render_via_macos_qlmanage(
    doc: &Document,
    page_number: u32,
    max_dim_px: u32,
    out_dir: &Path,
) -> Option<PathBuf> {
    let ql = find_executable_in_path(&["qlmanage"], &["/usr/bin/qlmanage"])?;
    // Extract a single-page temporary PDF so Quick Look renders the exact requested page.
    let mut single_doc = doc.clone();
    let total_pages = single_doc.get_pages().len() as u32;
    let to_delete: Vec<u32> = (1..=total_pages).filter(|&p| p != page_number).collect();
    if !to_delete.is_empty() {
        single_doc.delete_pages(&to_delete);
    }
    let single_pdf = out_dir.join(format!("single-{page_number}.pdf"));
    if single_doc.save(&single_pdf).is_err() {
        return None;
    }
    let mut cmd = Command::new(ql);
    cmd.args(["-t", "-s", &max_dim_px.clamp(256, 2400).to_string(), "-o"])
        .arg(out_dir)
        .arg(single_pdf);
    let out = run_command_with_timeout(
        cmd,
        None,
        Duration::from_secs(EXTERNAL_RENDER_TIMEOUT_SECS),
        1024 * 1024,
    )
    .ok()?;
    if !out.success {
        return None;
    }
    let generated = out_dir.join(format!("single-{page_number}.pdf.png"));
    if generated.is_file() {
        if let Some(sips) = find_executable_in_path(&["sips"], &["/usr/bin/sips"]) {
            let normalized = out_dir.join(format!("ql-page-{page_number}.png"));
            let mut sips_cmd = Command::new(sips);
            sips_cmd
                .args(["-s", "format", "png"])
                .arg(&generated)
                .arg("--out")
                .arg(&normalized);
            if run_command_with_timeout(
                sips_cmd,
                None,
                Duration::from_secs(10),
                256 * 1024,
            )
            .is_ok_and(|r| r.success && normalized.is_file())
            {
                return Some(normalized);
            }
        }
        return Some(generated);
    }
    None
}

fn read_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if bytes.len() < 24 || bytes[0..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((w.max(1), h.max(1)))
}

// ---------- Minimal Zero-Dependency PNG Encoder (8-bit Grayscale / RGB) ----------

fn ieee_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(payload);
    let crc = ieee_crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn encode_stored_zlib(raw: &[u8]) -> Vec<u8> {
    // Valid RFC 1950 zlib stream containing stored (uncompressed) RFC 1951 DEFLATE blocks.
    let mut out = Vec::with_capacity(raw.len() + (raw.len() / 65535 + 1) * 5 + 6);
    out.push(0x78);
    out.push(0x01);
    let mut offset = 0usize;
    loop {
        let remaining = raw.len().saturating_sub(offset);
        let chunk_len = remaining.min(65535);
        let is_final = offset + chunk_len >= raw.len();
        out.push(if is_final { 0x01 } else { 0x00 });
        let len_u16 = chunk_len as u16;
        let nlen_u16 = !len_u16;
        out.extend_from_slice(&len_u16.to_le_bytes());
        out.extend_from_slice(&nlen_u16.to_le_bytes());
        out.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
        if is_final {
            break;
        }
    }
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

fn encode_raw_pixels_to_png(
    width: u32,
    height: u32,
    channels: usize,
    pixels: &[u8],
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || (channels != 1 && channels != 3) {
        return None;
    }
    let pixel_count = (width as usize).checked_mul(height as usize)?;
    if pixel_count > MAX_EMBEDDED_IMAGE_PIXELS {
        return None;
    }
    let row_bytes = (width as usize).checked_mul(channels)?;
    let expected = row_bytes.checked_mul(height as usize)?;
    if pixels.len() < expected {
        return None;
    }
    let mut scanlines = Vec::with_capacity((row_bytes + 1) * (height as usize));
    for y in 0..(height as usize) {
        scanlines.push(0u8); // Filter type 0 (None)
        let start = y * row_bytes;
        scanlines.extend_from_slice(&pixels[start..start + row_bytes]);
    }
    let color_type = if channels == 1 { 0u8 } else { 2u8 };
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(color_type);
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace

    let idat = encode_stored_zlib(&scanlines);
    let mut png = Vec::with_capacity(64 + idat.len());
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &idat);
    write_png_chunk(&mut png, b"IEND", &[]);
    Some(png)
}

fn extract_embedded_image_bytes(entry: &PageImageEntry<'_>) -> Option<(&'static str, Vec<u8>)> {
    if entry.width == 0 || entry.height == 0 {
        return None;
    }
    // Native JPEG embedded in PDF (/DCTDecode): embed/write directly!
    if entry.filters.len() == 1 && entry.filters[0] == "DCTDecode" {
        if !entry.stream.content.is_empty() && entry.stream.content.len() <= MAX_RENDER_OUTPUT_BYTES
        {
            return Some(("image/jpeg", entry.stream.content.clone()));
        }
        return None;
    }
    // Uncompressed or FlateDecode 8-bit RGB / Grayscale image -> encode to PNG.
    if entry.bits_per_component != 8 {
        return None;
    }
    let can_decode = entry.filters.is_empty()
        || (entry.filters.len() == 1 && entry.filters[0] == "FlateDecode");
    if !can_decode {
        return None;
    }
    let channels = match entry.color_space.as_deref() {
        Some("DeviceRGB") => 3,
        Some("DeviceGray") => 1,
        _ => return None,
    };
    let raw_pixels = if entry.filters.is_empty() {
        entry.stream.content.clone()
    } else {
        entry.stream.decompressed_content().ok()?
    };
    let png = encode_raw_pixels_to_png(entry.width, entry.height, channels, &raw_pixels)?;
    Some(("image/png", png))
}

/// Extracts a raster image file (`.png` or `.jpg`) for a single PDF page into `out_dir` for offline OCR.
/// Prefers external PDF rasterizers when installed; otherwise extracts the largest embedded scan
/// image directly from the PDF page so scanned PDFs work offline with zero external tools.
pub(crate) fn extract_pdf_page_raster_for_ocr(
    pdf_path: &Path,
    page_index: usize,
    dpi: u32,
    password: Option<&str>,
    out_dir: &Path,
) -> CoreResult<PathBuf> {
    let raw = read_pdf_file_bounded(pdf_path)?;
    let loaded = load_pdf_document(&raw, password)?;
    let page_map = loaded.doc.get_pages();
    let page_number = (page_index as u32).saturating_add(1);
    let Some(&page_id) = page_map.get(&page_number) else {
        return Err(CoreError::InvalidInput(format!(
            "页码超出范围: 第 {page_number} 页（共 {} 页） / Page {page_number} out of range (total {})",
            page_map.len(),
            page_map.len()
        )));
    };

    let effective_pdf: PathBuf = if let Some(ref dec_bytes) = loaded.decrypted_bytes {
        let dec_path = out_dir.join(format!("decrypted-{page_number}.pdf"));
        std::fs::write(&dec_path, dec_bytes)?;
        dec_path
    } else {
        pdf_path.to_path_buf()
    };

    let clamped_dpi = dpi.clamp(MIN_RENDER_DPI, 400);
    if let Some(png_path) = render_via_pdftoppm(&effective_pdf, page_number, clamped_dpi, out_dir) {
        return Ok(png_path);
    }
    if let Some(png_path) = render_via_mutool(&effective_pdf, page_number, clamped_dpi, out_dir) {
        return Ok(png_path);
    }
    #[cfg(target_os = "macos")]
    {
        let (media_box, rotation) = resolve_page_box_and_rotation(&loaded.doc, page_id);
        let (w_pt, h_pt) = resolve_page_dimensions(media_box, rotation);
        let max_dim = ((w_pt.max(h_pt) * f64::from(clamped_dpi)) / 72.0).round() as u32;
        if let Some(png_path) =
            render_via_macos_qlmanage(&loaded.doc, page_number, max_dim, out_dir)
        {
            return Ok(png_path);
        }
    }

    // Embedded scan image fallback: pick the largest decodable image XObject on the page.
    let images = collect_page_images(&loaded.doc, page_id);
    let mut best: Option<(u64, &'static str, Vec<u8>)> = None;
    for img in &images {
        let area = u64::from(img.width).saturating_mul(u64::from(img.height));
        if let Some((mime, data)) = extract_embedded_image_bytes(img) {
            if best.as_ref().is_none_or(|(best_area, _, _)| area > *best_area) {
                best = Some((area, mime, data));
            }
        }
    }
    if let Some((_, mime, data)) = best {
        let ext = if mime == "image/jpeg" { "jpg" } else { "png" };
        let out_file = out_dir.join(format!("embedded-page-{page_number}.{ext}"));
        std::fs::write(&out_file, data)?;
        return Ok(out_file);
    }

    Err(CoreError::ParseError(
        "无法将此 PDF 页面光栅化用于 OCR：未检测到 pdftoppm/mutool，且页面不包含可直接提取的扫描位图 / Cannot rasterize PDF page for OCR: neither pdftoppm/mutool nor extractable embedded scan images were found".into(),
    ))
}

// ---------- Positioned Text & Image Placement Extraction for Built-In Vector Fallback ----------

struct PositionedTextItem {
    x: f64,
    y: f64,
    font_size: f64,
    text: String,
}

struct ImagePlacement {
    name: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn mat_mul(a: [f64; 6], b: [f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn decode_pdf_string_fallback(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    bytes
        .iter()
        .map(|&b| {
            if b >= 0x20 && b != 0x7F {
                char::from(b)
            } else {
                ' '
            }
        })
        .collect()
}

fn extract_positioned_text_items(doc: &Document, page_id: ObjectId) -> Vec<PositionedTextItem> {
    let mut items = Vec::new();
    let Ok(content_bytes) = doc.get_page_content(page_id) else {
        return items;
    };
    let Ok(content) = Content::decode(&content_bytes) else {
        return items;
    };
    let fonts = doc.get_page_fonts(page_id).unwrap_or_default();
    let mut encodings: BTreeMap<Vec<u8>, lopdf::Encoding<'_>> = BTreeMap::new();
    for (name, font_dict) in fonts {
        if let Ok(enc) = font_dict.get_font_encoding(doc) {
            encodings.insert(name, enc);
        }
    }

    let mut cur_font: Option<Vec<u8>> = None;
    let mut font_size = 11.0f64;
    let mut leading = 14.0f64;
    let mut text_x = 48.0f64;
    let mut text_y = 720.0f64;
    let mut ctm = [1.0f64, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut ctm_stack: Vec<[f64; 6]> = Vec::new();

    let decode_str = |raw: &[u8], font_key: Option<&[u8]>| -> String {
        if let Some(fk) = font_key {
            if let Some(enc) = encodings.get(fk) {
                if let Ok(s) = Document::decode_text(enc, raw) {
                    return s;
                }
            }
        }
        decode_pdf_string_fallback(raw)
    };

    for op in &content.operations {
        if items.len() >= MAX_SVG_TEXT_ITEMS {
            break;
        }
        match op.operator.as_str() {
            "q" => {
                if ctm_stack.len() < 64 {
                    ctm_stack.push(ctm);
                }
            }
            "Q" => {
                if let Some(prev) = ctm_stack.pop() {
                    ctm = prev;
                }
            }
            "cm" if op.operands.len() >= 6 => {
                let mut m = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
                let mut ok = true;
                for (i, slot) in m.iter_mut().enumerate() {
                    if let Ok(v) = op.operands[i].as_float() {
                        *slot = f64::from(v);
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    ctm = mat_mul(m, ctm);
                }
            }
            "BT" => {
                text_x = 0.0;
                text_y = 0.0;
            }
            "Tf" if op.operands.len() >= 2 => {
                if let Ok(name) = op.operands[0].as_name() {
                    cur_font = Some(name.to_vec());
                }
                if let Ok(sz) = op.operands[1].as_float() {
                    let s = f64::from(sz).abs();
                    if s > 0.5 && s < 240.0 {
                        font_size = s;
                    }
                }
            }
            "TL" if !op.operands.is_empty() => {
                if let Ok(tl) = op.operands[0].as_float() {
                    leading = f64::from(tl);
                }
            }
            "Td" if op.operands.len() >= 2 => {
                let dx = op.operands[0].as_float().map(f64::from).unwrap_or(0.0);
                let dy = op.operands[1].as_float().map(f64::from).unwrap_or(0.0);
                text_x += dx;
                text_y += dy;
            }
            "TD" if op.operands.len() >= 2 => {
                let dx = op.operands[0].as_float().map(f64::from).unwrap_or(0.0);
                let dy = op.operands[1].as_float().map(f64::from).unwrap_or(0.0);
                leading = -dy;
                text_x += dx;
                text_y += dy;
            }
            "Tm" if op.operands.len() >= 6 => {
                let scale_y = op.operands[3].as_float().map(f64::from).unwrap_or(1.0).abs();
                text_x = op.operands[4].as_float().map(f64::from).unwrap_or(0.0);
                text_y = op.operands[5].as_float().map(f64::from).unwrap_or(0.0);
                if scale_y > 2.0 && scale_y < 144.0 && (font_size - 1.0).abs() < 0.1 {
                    font_size = scale_y;
                }
            }
            "T*" => {
                text_y -= leading;
            }
            "Tj" | "'" | "\"" => {
                if op.operator == "'" || op.operator == "\"" {
                    text_y -= leading;
                }
                if let Some(Object::String(bytes, _)) = op.operands.last() {
                    let txt = decode_str(bytes, cur_font.as_deref());
                    if !txt.trim().is_empty() {
                        let gx = ctm[0] * text_x + ctm[2] * text_y + ctm[4];
                        let gy = ctm[1] * text_x + ctm[3] * text_y + ctm[5];
                        items.push(PositionedTextItem {
                            x: gx,
                            y: gy,
                            font_size,
                            text: txt,
                        });
                    }
                }
            }
            "TJ" => {
                if let Some(Object::Array(arr)) = op.operands.first() {
                    let mut combined = String::new();
                    for elem in arr {
                        match elem {
                            Object::String(bytes, _) => {
                                combined.push_str(&decode_str(bytes, cur_font.as_deref()));
                            }
                            Object::Integer(n)
                                if *n <= -200 && !combined.ends_with(' ') && !combined.is_empty() =>
                            {
                                combined.push(' ');
                            }
                            Object::Real(n)
                                if *n <= -200.0
                                    && !combined.ends_with(' ')
                                    && !combined.is_empty() =>
                            {
                                combined.push(' ');
                            }
                            _ => {}
                        }
                    }
                    if !combined.trim().is_empty() {
                        let gx = ctm[0] * text_x + ctm[2] * text_y + ctm[4];
                        let gy = ctm[1] * text_x + ctm[3] * text_y + ctm[5];
                        items.push(PositionedTextItem {
                            x: gx,
                            y: gy,
                            font_size,
                            text: combined,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    items
}

fn extract_image_placements(doc: &Document, page_id: ObjectId) -> Vec<ImagePlacement> {
    let mut placements = Vec::new();
    let Ok(content_bytes) = doc.get_page_content(page_id) else {
        return placements;
    };
    let Ok(content) = Content::decode(&content_bytes) else {
        return placements;
    };
    let mut ctm = [1.0f64, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut stack: Vec<[f64; 6]> = Vec::new();

    for op in &content.operations {
        if placements.len() >= MAX_SVG_IMAGES {
            break;
        }
        match op.operator.as_str() {
            "q" => {
                if stack.len() < 64 {
                    stack.push(ctm);
                }
            }
            "Q" => {
                if let Some(prev) = stack.pop() {
                    ctm = prev;
                }
            }
            "cm" if op.operands.len() >= 6 => {
                let mut m = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
                let mut ok = true;
                for (i, slot) in m.iter_mut().enumerate() {
                    if let Ok(v) = op.operands[i].as_float() {
                        *slot = f64::from(v);
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    ctm = mat_mul(m, ctm);
                }
            }
            "Do" if !op.operands.is_empty() => {
                if let Ok(raw_name) = op.operands[0].as_name() {
                    let name = String::from_utf8_lossy(raw_name).into_owned();
                    let w = ctm[0].hypot(ctm[1]).abs();
                    let h = ctm[2].hypot(ctm[3]).abs();
                    if w > 1.0 && h > 1.0 {
                        placements.push(ImagePlacement {
                            name,
                            x: ctm[4],
                            y: ctm[5],
                            width: w,
                            height: h,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    placements
}

fn xml_escape_svg(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(' '),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

struct SvgPageGeometry {
    media_box: [f64; 4],
    width_pt: f64,
    height_pt: f64,
    width_px: u32,
    height_px: u32,
}

fn build_fallback_svg(
    doc: &Document,
    page_id: ObjectId,
    geom: &SvgPageGeometry,
    plain_text: &str,
) -> String {
    let media_box = geom.media_box;
    let width_pt = geom.width_pt;
    let height_pt = geom.height_pt;
    let width_px = geom.width_px;
    let height_px = geom.height_px;
    let mut svg = String::with_capacity(4096);
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width_px}\" height=\"{height_px}\" viewBox=\"0 0 {width_pt:.2} {height_pt:.2}\">"
    ));
    svg.push_str(&format!(
        "<rect x=\"0\" y=\"0\" width=\"{width_pt:.2}\" height=\"{height_pt:.2}\" fill=\"#FFFFFF\" stroke=\"#CBD5E1\" stroke-width=\"1\"/>"
    ));

    // 1. Render embedded raster images (JPEG / 8-bit RGB / Grayscale) at their PDF placements.
    let page_images = collect_page_images(doc, page_id);
    if !page_images.is_empty() {
        let placements = extract_image_placements(doc, page_id);
        let mut rendered_imgs = 0usize;
        for (idx, img) in page_images.iter().enumerate() {
            if rendered_imgs >= MAX_SVG_IMAGES {
                break;
            }
            let Some((mime, img_bytes)) = extract_embedded_image_bytes(img) else {
                continue;
            };
            let b64 = base64::engine::general_purpose::STANDARD.encode(img_bytes);
            let (svg_x, svg_y, draw_w, draw_h) = if let Some(pl) =
                placements.iter().find(|p| p.name == img.name)
            {
                let x = pl.x - media_box[0];
                let y = media_box[3] - (pl.y + pl.height);
                (x, y, pl.width, pl.height)
            } else {
                // Default neatly scaled placement if no explicit cm+Do matrix was found.
                let margin = 24.0;
                let max_w = (width_pt - margin * 2.0).max(32.0);
                let max_h = (height_pt - margin * 2.0).max(32.0);
                let scale = (max_w / f64::from(img.width)).min(max_h / f64::from(img.height));
                let dw = (f64::from(img.width) * scale).max(16.0);
                let dh = (f64::from(img.height) * scale).max(16.0);
                let y_off = margin + (idx as f64) * 16.0;
                (margin, y_off, dw, dh)
            };
            svg.push_str(&format!(
                "<image x=\"{svg_x:.2}\" y=\"{svg_y:.2}\" width=\"{draw_w:.2}\" height=\"{draw_h:.2}\" preserveAspectRatio=\"none\" href=\"data:{mime};base64,{b64}\"/>"
            ));
            rendered_imgs += 1;
        }
    }

    // 2. Render positioned text items (or cleanly laid-out fallback text lines).
    let positioned = extract_positioned_text_items(doc, page_id);
    if !positioned.is_empty() {
        svg.push_str("<g fill=\"#0F172A\" font-family=\"sans-serif\">");
        for item in positioned {
            let sx = (item.x - media_box[0]).clamp(8.0, (width_pt - 16.0).max(8.0));
            let sy = (media_box[3] - item.y).clamp(14.0, (height_pt - 8.0).max(14.0));
            let fs = item.font_size.clamp(6.0, 72.0);
            let escaped = xml_escape_svg(item.text.trim());
            if !escaped.is_empty() {
                svg.push_str(&format!(
                    "<text x=\"{sx:.2}\" y=\"{sy:.2}\" font-size=\"{fs:.1}\">{escaped}</text>"
                ));
            }
        }
        svg.push_str("</g>");
    } else if !plain_text.trim().is_empty() {
        svg.push_str("<g fill=\"#0F172A\" font-family=\"sans-serif\" font-size=\"11\">");
        let mut cursor_y = 36.0f64;
        for line in plain_text.lines().take(120) {
            let escaped = xml_escape_svg(line.trim());
            if !escaped.is_empty() {
                svg.push_str(&format!(
                    "<text x=\"32\" y=\"{cursor_y:.1}\">{escaped}</text>"
                ));
            }
            cursor_y += 15.0;
            if cursor_y > height_pt - 20.0 {
                break;
            }
        }
        svg.push_str("</g>");
    }

    svg.push_str("</svg>");
    svg
}

/// Renders a single PDF page (0-based `page_index`) into a base64 PNG or SVG data URL.
/// Uses `pdftoppm`, `mutool`, or macOS Quick Look when available and falls back to the built-in
/// vector/embedded-image SVG renderer so visual comparison is always available offline.
pub fn render_pdf_page_png(
    path: &Path,
    page_index: usize,
    dpi: u32,
    password: Option<&str>,
) -> CoreResult<RenderedPdfPage> {
    let raw = read_pdf_file_bounded(path)?;
    let loaded = load_pdf_document(&raw, password)?;
    let page_map = loaded.doc.get_pages();
    let page_number = (page_index as u32).saturating_add(1);
    let Some(&page_id) = page_map.get(&page_number) else {
        return Err(CoreError::InvalidInput(format!(
            "PDF 页码越界：请求第 {page_number} 页，文档共 {} 页 / Page {page_number} out of range (document has {} pages)",
            page_map.len(),
            page_map.len()
        )));
    };

    let effective_dpi = if dpi == 0 {
        DEFAULT_RENDER_DPI
    } else {
        dpi.clamp(MIN_RENDER_DPI, MAX_RENDER_DPI)
    };
    let (media_box, rotation) = resolve_page_box_and_rotation(&loaded.doc, page_id);
    let (width_pt, height_pt) = resolve_page_dimensions(media_box, rotation);
    let default_w_px = ((width_pt * f64::from(effective_dpi)) / 72.0)
        .round()
        .clamp(64.0, 4096.0) as u32;
    let default_h_px = ((height_pt * f64::from(effective_dpi)) / 72.0)
        .round()
        .clamp(64.0, 4096.0) as u32;

    let image_count = collect_page_images(&loaded.doc, page_id).len();
    let plain_text = extract_page_plain_text(&loaded.doc, page_number, page_id);
    let has_text_layer = plain_text.chars().any(|c| !c.is_whitespace());
    let text_preview: String = plain_text.chars().take(400).collect();

    // Try native external rasterizers inside an auto-cleaned temporary directory.
    if let Ok(temp_dir) = TempDirGuard::new("pdf-render") {
        let input_pdf: PathBuf = if let Some(ref dec_bytes) = loaded.decrypted_bytes {
            let dec_path = temp_dir.path().join("decrypted.pdf");
            let _ = std::fs::write(&dec_path, dec_bytes);
            dec_path
        } else {
            path.to_path_buf()
        };

        let rendered_external: Option<(PdfRenderBackend, PathBuf)> =
            render_via_pdftoppm(&input_pdf, page_number, effective_dpi, temp_dir.path())
                .map(|p| (PdfRenderBackend::Pdftoppm, p))
                .or_else(|| {
                    render_via_mutool(&input_pdf, page_number, effective_dpi, temp_dir.path())
                        .map(|p| (PdfRenderBackend::Mutool, p))
                })
                .or_else(|| {
                    #[cfg(target_os = "macos")]
                    {
                        render_via_macos_qlmanage(
                            &loaded.doc,
                            page_number,
                            default_w_px.max(default_h_px),
                            temp_dir.path(),
                        )
                        .map(|p| (PdfRenderBackend::MacOsQuickLook, p))
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        None
                    }
                });

        if let Some((backend, png_path)) = rendered_external {
            if let Ok(png_bytes) = std::fs::read(png_path) {
                if !png_bytes.is_empty() && png_bytes.len() <= MAX_RENDER_OUTPUT_BYTES {
                    let (width_px, height_px) =
                        read_png_dimensions(&png_bytes).unwrap_or((default_w_px, default_h_px));
                    let content_sha256 = sha256_hex(&png_bytes);
                    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
                    return Ok(RenderedPdfPage {
                        page_index,
                        page_number,
                        width_px,
                        height_px,
                        width_pt,
                        height_pt,
                        dpi: effective_dpi,
                        mime_type: "image/png".into(),
                        data_url: format!("data:image/png;base64,{b64}"),
                        backend,
                        has_text_layer,
                        image_count,
                        text_preview,
                        content_sha256,
                    });
                }
            }
        }
    }

    // Built-in deterministic SVG fallback (always works offline with zero external tools).
    let geom = SvgPageGeometry {
        media_box,
        width_pt,
        height_pt,
        width_px: default_w_px,
        height_px: default_h_px,
    };
    let svg = build_fallback_svg(&loaded.doc, page_id, &geom, &plain_text);
    let svg_bytes = svg.as_bytes();
    let content_sha256 = sha256_hex(svg_bytes);
    let b64 = base64::engine::general_purpose::STANDARD.encode(svg_bytes);

    Ok(RenderedPdfPage {
        page_index,
        page_number,
        width_px: default_w_px,
        height_px: default_h_px,
        width_pt,
        height_pt,
        dpi: effective_dpi,
        mime_type: "image/svg+xml".into(),
        data_url: format!("data:image/svg+xml;base64,{b64}"),
        backend: PdfRenderBackend::BuiltinVectorFallback,
        has_text_layer,
        image_count,
        text_preview,
        content_sha256,
    })
}

fn compute_text_change_ratio(left: &str, right: &str) -> f64 {
    let l_norm: Vec<&str> = left.split_whitespace().collect();
    let r_norm: Vec<&str> = right.split_whitespace().collect();
    if l_norm.is_empty() && r_norm.is_empty() {
        return 0.0;
    }
    if l_norm == r_norm {
        return 0.0;
    }
    if l_norm.is_empty() || r_norm.is_empty() {
        return 1.0;
    }
    // Multiset token overlap (Dice distance) — O(N), deterministic, handles Chinese/ASCII tokens cleanly.
    let mut left_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for tok in &l_norm {
        *left_counts.entry(*tok).or_insert(0) += 1;
    }
    let mut shared = 0usize;
    for tok in &r_norm {
        if let Some(cnt) = left_counts.get_mut(*tok) {
            if *cnt > 0 {
                *cnt -= 1;
                shared += 1;
            }
        }
    }
    let total = l_norm.len() + r_norm.len();
    (1.0 - (2.0 * shared as f64) / (total as f64)).clamp(0.0, 1.0)
}

/// Renders and visually compares the specified 0-based `page_index` of two PDF documents.
pub fn compare_pdf_pages_visual(
    left: &Path,
    right: &Path,
    page_index: usize,
    dpi: u32,
    left_pw: Option<&str>,
    right_pw: Option<&str>,
) -> CoreResult<PdfPageVisualDiff> {
    let left_info = inspect_pdf_pages(left, left_pw)?;
    let right_info = inspect_pdf_pages(right, right_pw)?;

    let left_rendered = if page_index < left_info.page_count {
        Some(render_pdf_page_png(left, page_index, dpi, left_pw)?)
    } else {
        None
    };
    let right_rendered = if page_index < right_info.page_count {
        Some(render_pdf_page_png(right, page_index, dpi, right_pw)?)
    } else {
        None
    };

    let (dimensions_match, visual_identical, text_identical, text_change_ratio, left_text, right_text, summary) =
        match (&left_rendered, &right_rendered) {
            (Some(l), Some(r)) => {
                let dim_match = (l.width_pt - r.width_pt).abs() <= 0.5
                    && (l.height_pt - r.height_pt).abs() <= 0.5;
                let vis_same = l.content_sha256 == r.content_sha256;
                let txt_same = l.text_preview == r.text_preview;
                let ratio = compute_text_change_ratio(&l.text_preview, &r.text_preview);
                let msg = if vis_same {
                    format!(
                        "第 {} 页视觉与内容完全一致 / Page {} is visually identical",
                        page_index + 1,
                        page_index + 1
                    )
                } else if !dim_match {
                    format!(
                        "第 {} 页页面尺寸存在差异 ({:.0}×{:.0}pt vs {:.0}×{:.0}pt) / Page {} dimensions differ",
                        page_index + 1,
                        l.width_pt,
                        l.height_pt,
                        r.width_pt,
                        r.height_pt,
                        page_index + 1
                    )
                } else {
                    format!(
                        "第 {} 页存在视觉或文本差异（文本变化约 {:.1}%） / Page {} differs (text delta ~{:.1}%)",
                        page_index + 1,
                        ratio * 100.0,
                        page_index + 1,
                        ratio * 100.0
                    )
                };
                (
                    dim_match,
                    vis_same,
                    txt_same,
                    ratio,
                    l.text_preview.clone(),
                    r.text_preview.clone(),
                    msg,
                )
            }
            (Some(l), None) => (
                false,
                false,
                false,
                1.0,
                l.text_preview.clone(),
                String::new(),
                format!(
                    "右侧 PDF 缺少第 {} 页（左 {} 页 / 右 {} 页） / Right PDF is missing page {}",
                    page_index + 1,
                    left_info.page_count,
                    right_info.page_count,
                    page_index + 1
                ),
            ),
            (None, Some(r)) => (
                false,
                false,
                false,
                1.0,
                String::new(),
                r.text_preview.clone(),
                format!(
                    "左侧 PDF 缺少第 {} 页（左 {} 页 / 右 {} 页） / Left PDF is missing page {}",
                    page_index + 1,
                    left_info.page_count,
                    right_info.page_count,
                    page_index + 1
                ),
            ),
            (None, None) => {
                return Err(CoreError::InvalidInput(format!(
                    "请求的第 {} 页超出两侧文档页数范围（左 {} 页 / 右 {} 页） / Requested page {} is out of range for both PDFs",
                    page_index + 1,
                    left_info.page_count,
                    right_info.page_count,
                    page_index + 1
                )));
            }
        };

    Ok(PdfPageVisualDiff {
        page_index,
        left_page_count: left_info.page_count,
        right_page_count: right_info.page_count,
        left: left_rendered,
        right: right_rendered,
        dimensions_match,
        visual_identical,
        text_identical,
        text_change_ratio,
        left_text_summary: left_text,
        right_text_summary: right_text,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_two_page_pdf(page1_text: &str, page2_text: &str, with_image: bool) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();

        let mut font_dict = Dictionary::new();
        font_dict.set("Type", "Font");
        font_dict.set("Subtype", "Type1");
        font_dict.set("BaseFont", "Helvetica");
        let font_id = doc.add_object(font_dict);

        let img_id = if with_image {
            let mut img_dict = Dictionary::new();
            img_dict.set("Type", "XObject");
            img_dict.set("Subtype", "Image");
            img_dict.set("Width", 2);
            img_dict.set("Height", 2);
            img_dict.set("ColorSpace", "DeviceRGB");
            img_dict.set("BitsPerComponent", 8);
            let pixels = vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
            Some(doc.add_object(lopdf::Stream::new(img_dict, pixels)))
        } else {
            None
        };

        let make_page = |doc: &mut Document, text: &str, include_img: bool| -> ObjectId {
            let mut stream_body = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET\n");
            let mut res_dict = Dictionary::new();
            let mut font_res = Dictionary::new();
            font_res.set("F1", font_id);
            res_dict.set("Font", font_res);
            if include_img {
                if let Some(iid) = img_id {
                    let mut xobj_res = Dictionary::new();
                    xobj_res.set("Im0", iid);
                    res_dict.set("XObject", xobj_res);
                    stream_body.push_str("q 100 0 0 80 72 560 cm /Im0 Do Q\n");
                }
            }
            let content_id = doc.add_object(lopdf::Stream::new(
                Dictionary::new(),
                stream_body.into_bytes(),
            ));
            let mut page_dict = Dictionary::new();
            page_dict.set("Type", "Page");
            page_dict.set("Parent", pages_id);
            page_dict.set("MediaBox", vec![0.into(), 0.into(), 612.into(), 792.into()]);
            page_dict.set("Contents", content_id);
            page_dict.set("Resources", res_dict);
            doc.add_object(page_dict)
        };

        let p1 = make_page(&mut doc, page1_text, with_image);
        let p2 = make_page(&mut doc, page2_text, false);

        let mut pages_dict = Dictionary::new();
        pages_dict.set("Type", "Pages");
        pages_dict.set("Kids", vec![p1.into(), p2.into()]);
        pages_dict.set("Count", 2);
        doc.objects.insert(pages_id, Object::Dictionary(pages_dict));

        let mut catalog = Dictionary::new();
        catalog.set("Type", "Catalog");
        catalog.set("Pages", pages_id);
        let catalog_id = doc.add_object(catalog);
        doc.trailer.set("Root", catalog_id);

        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    #[test]
    fn inspects_renders_and_compares_pdf_pages_with_embedded_images() {
        let tmp = TempDirGuard::new("pdf-render-test").unwrap();
        let left_path = tmp.path().join("left.pdf");
        let right_path = tmp.path().join("right.pdf");
        std::fs::write(&left_path, build_two_page_pdf("Contract Alpha", "Page Two", true)).unwrap();
        std::fs::write(&right_path, build_two_page_pdf("Contract Beta", "Page Two", true)).unwrap();

        let info = inspect_pdf_pages(&left_path, None).unwrap();
        assert_eq!(info.page_count, 2);
        assert!(!info.is_encrypted);
        assert!((info.pages[0].width_pt - 612.0).abs() < 1e-6);
        assert!((info.pages[0].height_pt - 792.0).abs() < 1e-6);
        assert!(info.pages[0].has_text_layer);
        assert_eq!(info.pages[0].image_count, 1);
        assert_eq!(info.pages[1].image_count, 0);

        let rendered = render_pdf_page_png(&left_path, 0, 144, None).unwrap();
        assert_eq!(rendered.page_number, 1);
        assert!(rendered.data_url.starts_with("data:image/"));
        assert!(!rendered.content_sha256.is_empty());

        let diff_p0 = compare_pdf_pages_visual(&left_path, &right_path, 0, 144, None, None).unwrap();
        assert!(diff_p0.dimensions_match);
        assert!(!diff_p0.visual_identical);
        assert!(!diff_p0.text_identical);
        assert!(diff_p0.text_change_ratio > 0.0);

        let diff_p1 = compare_pdf_pages_visual(&left_path, &right_path, 1, 144, None, None).unwrap();
        assert!(diff_p1.dimensions_match);
        assert!(diff_p1.text_identical);
        assert!(diff_p1.text_change_ratio.abs() < 1e-9);

        // Built-in PNG encoder produces a valid PNG header for embedded RGB images.
        let png = encode_raw_pixels_to_png(2, 2, 3, &[255; 12]).unwrap();
        assert_eq!(read_png_dimensions(&png), Some((2, 2)));
    }

    #[test]
    fn rejects_malformed_and_out_of_range_pdf_safely() {
        let tmp = TempDirGuard::new("pdf-bad-test").unwrap();
        let bad_path = tmp.path().join("malformed.pdf");
        std::fs::write(&bad_path, b"%PDF-1.4\n%%corrupted-truncated-stream").unwrap();
        assert!(inspect_pdf_pages(&bad_path, None).is_err());

        let ok_path = tmp.path().join("ok.pdf");
        std::fs::write(&ok_path, build_two_page_pdf("One", "Two", false)).unwrap();
        assert!(render_pdf_page_png(&ok_path, 9, 144, None).is_err());
    }
}
