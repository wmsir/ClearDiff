//! PDF page inspection, visual page rendering, and page-by-page visual comparison.
//!
//! Uses a user-configured custom renderer or system rasterizers (`pdftoppm`, `mutool`, `gs`,
//! or macOS Quick Look) when available, and always falls back to a deterministic built-in
//! pure-Rust RGBA page rasterizer + PNG encoder so pixel-accurate visual page comparison
//! works offline on every desktop platform with zero external binaries installed.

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
const MAX_FALLBACK_CANVAS_PX: u32 = 2400;
const EXTERNAL_RENDER_TIMEOUT_SECS: u64 = 20;
const MAX_RENDER_OUTPUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_EMBEDDED_IMAGE_PIXELS: usize = 4096 * 4096;
const MAX_FALLBACK_TEXT_ITEMS: usize = 4000;
const MAX_FALLBACK_IMAGES: usize = 32;
const MAX_PATH_SEGMENTS: usize = 16_384;
const MAX_GRAPHICS_STACK_DEPTH: usize = 64;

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
    Ghostscript,
    MacOsQuickLook,
    Custom,
    BuiltinVectorFallback,
}

impl PdfRenderBackend {
    /// Returns the stable kebab-case renderer identifier reported to callers and UI.
    pub fn as_renderer_name(self) -> &'static str {
        match self {
            Self::Pdftoppm => "pdftoppm",
            Self::Mutool => "mutool",
            Self::Ghostscript => "gs",
            Self::MacOsQuickLook => "macos-quicklook",
            Self::Custom => "custom",
            Self::BuiltinVectorFallback => "builtin-vector-fallback",
        }
    }
}

/// A rendered PDF page encoded as a base64 PNG data URL.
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
    /// Stable renderer identifier (e.g. `"pdftoppm"`, `"mutool"`, `"gs"`, `"builtin-vector-fallback"`).
    #[serde(default)]
    pub renderer: String,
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
    /// Stable renderer identifier used for this visual comparison.
    #[serde(default)]
    pub renderer: String,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustomRendererFlavor {
    Pdftoppm,
    Mutool,
    Ghostscript,
}

fn detect_custom_renderer_flavor(path: &Path) -> Option<CustomRendererFlavor> {
    let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
    if stem == "pdftoppm" || stem.starts_with("pdftoppm-") || stem.starts_with("pdftoppm_") {
        Some(CustomRendererFlavor::Pdftoppm)
    } else if stem == "mutool" || stem.starts_with("mutool-") || stem.starts_with("mutool_") {
        Some(CustomRendererFlavor::Mutool)
    } else if matches!(stem.as_str(), "gs" | "gswin64c" | "gswin32c" | "ghostscript")
        || stem.starts_with("gs-")
        || stem.starts_with("gs_")
    {
        Some(CustomRendererFlavor::Ghostscript)
    } else {
        None
    }
}

/// Validates a user-configured external PDF renderer binary path (`pdftoppm`, `mutool`, or `gs`).
/// Rejects empty paths, traversal (`..`), NUL bytes, non-files, and unrecognized executables.
pub fn validate_custom_pdf_renderer(raw: &str) -> CoreResult<PathBuf> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "自定义 PDF 渲染器路径不能为空 / Custom PDF renderer path cannot be empty".into(),
        ));
    }
    let path = PathBuf::from(trimmed);
    validate_path(&path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(format!(
            "自定义 PDF 渲染器不存在或不是常规文件 / Custom PDF renderer binary not found: {}",
            clean_display_path(&path)
        )));
    }
    if detect_custom_renderer_flavor(&path).is_none() {
        return Err(CoreError::InvalidInput(format!(
            "不支持的自定义 PDF 渲染器程序（仅支持 pdftoppm / mutool / gs） / Unsupported custom PDF renderer executable (expected pdftoppm, mutool, or gs): {}",
            clean_display_path(&path)
        )));
    }
    Ok(path)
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

fn compute_proportional_canvas_px(width_pt: f64, height_pt: f64, dpi: u32) -> (u32, u32) {
    let raw_w = (width_pt * f64::from(dpi)) / 72.0;
    let raw_h = (height_pt * f64::from(dpi)) / 72.0;
    let max_raw = raw_w.max(raw_h).max(1.0);
    let max_px = f64::from(MAX_FALLBACK_CANVAS_PX);
    let scale = if max_raw > max_px {
        max_px / max_raw
    } else {
        1.0
    };
    let w = (raw_w * scale).round().clamp(32.0, max_px) as u32;
    let h = (raw_h * scale).round().clamp(32.0, max_px) as u32;
    (w, h)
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
            let color_space = stream
                .dict
                .get_deref(b"ColorSpace", doc)
                .ok()
                .and_then(|o| match o {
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

fn find_gs_binary() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        find_executable_in_path(&["gswin64c.exe", "gswin32c.exe", "gs.exe"], &[])
    }
    #[cfg(target_os = "macos")]
    {
        find_executable_in_path(&["gs"], &["/opt/homebrew/bin/gs", "/usr/local/bin/gs"])
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        find_executable_in_path(&["gs"], &["/usr/bin/gs", "/usr/local/bin/gs"])
    }
}

fn run_pdftoppm_binary(
    bin: &Path,
    input_pdf: &Path,
    page_number: u32,
    dpi: u32,
    out_dir: &Path,
) -> Option<PathBuf> {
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
    expected.is_file().then_some(expected)
}

fn run_mutool_binary(
    bin: &Path,
    input_pdf: &Path,
    page_number: u32,
    dpi: u32,
    out_dir: &Path,
) -> Option<PathBuf> {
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
    target.is_file().then_some(target)
}

fn run_gs_binary(
    bin: &Path,
    input_pdf: &Path,
    page_number: u32,
    dpi: u32,
    out_dir: &Path,
) -> Option<PathBuf> {
    let target = out_dir.join(format!("gs-page-{page_number}.png"));
    let mut out_arg = std::ffi::OsString::from("-sOutputFile=");
    out_arg.push(&target);
    let mut cmd = Command::new(bin);
    cmd.args([
        "-dSAFER",
        "-dBATCH",
        "-dNOPAUSE",
        "-dQUIET",
        "-sDEVICE=png16m",
        &format!("-r{dpi}"),
        &format!("-dFirstPage={page_number}"),
        &format!("-dLastPage={page_number}"),
    ])
    .arg(out_arg)
    .arg("--")
    .arg(input_pdf);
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
    target.is_file().then_some(target)
}

fn render_via_custom_renderer(
    bin: &Path,
    input_pdf: &Path,
    page_number: u32,
    dpi: u32,
    out_dir: &Path,
) -> Option<(PdfRenderBackend, String, PathBuf)> {
    match detect_custom_renderer_flavor(bin)? {
        CustomRendererFlavor::Pdftoppm => {
            run_pdftoppm_binary(bin, input_pdf, page_number, dpi, out_dir)
                .map(|p| (PdfRenderBackend::Pdftoppm, "pdftoppm".to_string(), p))
        }
        CustomRendererFlavor::Mutool => {
            run_mutool_binary(bin, input_pdf, page_number, dpi, out_dir)
                .map(|p| (PdfRenderBackend::Mutool, "mutool".to_string(), p))
        }
        CustomRendererFlavor::Ghostscript => {
            run_gs_binary(bin, input_pdf, page_number, dpi, out_dir)
                .map(|p| (PdfRenderBackend::Ghostscript, "gs".to_string(), p))
        }
    }
}

fn render_via_pdftoppm(
    input_pdf: &Path,
    page_number: u32,
    dpi: u32,
    out_dir: &Path,
) -> Option<PathBuf> {
    let bin = find_pdftoppm_binary()?;
    run_pdftoppm_binary(&bin, input_pdf, page_number, dpi, out_dir)
}

fn render_via_mutool(
    input_pdf: &Path,
    page_number: u32,
    dpi: u32,
    out_dir: &Path,
) -> Option<PathBuf> {
    let bin = find_mutool_binary()?;
    run_mutool_binary(&bin, input_pdf, page_number, dpi, out_dir)
}

fn render_via_gs(
    input_pdf: &Path,
    page_number: u32,
    dpi: u32,
    out_dir: &Path,
) -> Option<PathBuf> {
    let bin = find_gs_binary()?;
    run_gs_binary(&bin, input_pdf, page_number, dpi, out_dir)
}

#[cfg(target_os = "macos")]
fn render_via_macos_qlmanage(
    doc: &Document,
    page_number: u32,
    max_dim_px: u32,
    out_dir: &Path,
) -> Option<PathBuf> {
    let ql = find_executable_in_path(&["qlmanage"], &["/usr/bin/qlmanage"])?;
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
            if run_command_with_timeout(sips_cmd, None, Duration::from_secs(10), 256 * 1024)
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

// ---------- Zero-Dependency PNG Encoder (8-bit Grayscale / RGB / RGBA + Fixed-Huffman RLE Zlib) ----------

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

struct DeflateBitWriter {
    out: Vec<u8>,
    bit_buf: u64,
    bit_len: u8,
}

impl DeflateBitWriter {
    fn new(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            bit_buf: 0,
            bit_len: 0,
        }
    }

    #[inline]
    fn write_bits_lsb(&mut self, value: u32, nbits: u8) {
        self.bit_buf |= u64::from(value) << self.bit_len;
        self.bit_len += nbits;
        while self.bit_len >= 8 {
            self.out.push((self.bit_buf & 0xFF) as u8);
            self.bit_buf >>= 8;
            self.bit_len -= 8;
        }
    }

    #[inline]
    fn write_huffman_msb(&mut self, code: u16, nbits: u8) {
        let mut rev = 0u32;
        for i in 0..nbits {
            if ((code >> (nbits - 1 - i)) & 1) != 0 {
                rev |= 1 << i;
            }
        }
        self.write_bits_lsb(rev, nbits);
    }

    #[inline]
    fn write_literal(&mut self, b: u8) {
        if b <= 143 {
            self.write_huffman_msb(0x30 + u16::from(b), 8);
        } else {
            self.write_huffman_msb(0x190 + (u16::from(b) - 144), 9);
        }
    }

    #[inline]
    fn write_length_sym(&mut self, sym: u16) {
        if sym <= 279 {
            self.write_huffman_msb(sym - 256, 7);
        } else {
            self.write_huffman_msb(0xC0 + (sym - 280), 8);
        }
    }

    fn write_rle_match_dist1(&mut self, len: usize) {
        // RFC 1951 Section 3.2.5 length codes for len in 3..=258 at distance 1 (code 0).
        let (sym, extra_bits, extra_val): (u16, u8, u32) = match len {
            3..=10 => (257 + (len - 3) as u16, 0, 0),
            11..=18 => {
                let d = len - 11;
                (265 + (d / 2) as u16, 1, (d % 2) as u32)
            }
            19..=34 => {
                let d = len - 19;
                (269 + (d / 4) as u16, 2, (d % 4) as u32)
            }
            35..=66 => {
                let d = len - 35;
                (273 + (d / 8) as u16, 3, (d % 8) as u32)
            }
            67..=130 => {
                let d = len - 67;
                (277 + (d / 16) as u16, 4, (d % 16) as u32)
            }
            131..=257 => {
                let d = len - 131;
                (281 + (d / 32) as u16, 5, (d % 32) as u32)
            }
            _ => (285, 0, 0),
        };
        self.write_length_sym(sym);
        if extra_bits > 0 {
            self.write_bits_lsb(extra_val, extra_bits);
        }
        // Distance code 0 (distance = 1 byte back, 5 bits all zero, 0 extra bits).
        self.write_bits_lsb(0, 5);
    }

    fn finish(mut self) -> Vec<u8> {
        // End-of-block symbol 256 -> 7 zero bits.
        self.write_huffman_msb(0, 7);
        if self.bit_len > 0 {
            self.out.push((self.bit_buf & 0xFF) as u8);
        }
        self.out
    }
}

/// Encodes `raw` into a valid RFC 1950 zlib stream using RFC 1951 fixed-Huffman DEFLATE
/// with fast run-length matching (distance = 1). Compresses filtered PDF pages 50x–150x
/// smaller than uncompressed stored blocks with zero external crate dependencies.
fn encode_rle_zlib(raw: &[u8]) -> Vec<u8> {
    let mut writer = DeflateBitWriter::new((raw.len() / 8).max(64));
    // Zlib header: CMF = 0x78 (DEFLATE, 32K window), FLG = 0x01 (check bits valid).
    writer.out.push(0x78);
    writer.out.push(0x01);
    // Single final fixed-Huffman DEFLATE block: BFINAL = 1, BTYPE = 01.
    writer.write_bits_lsb(1, 1);
    writer.write_bits_lsb(1, 2);

    let mut i = 0usize;
    let len = raw.len();
    while i < len {
        let byte = raw[i];
        writer.write_literal(byte);
        i += 1;
        // Compress consecutive runs of identical bytes via distance-1 matches.
        let mut run = 0usize;
        while i + run < len && raw[i + run] == byte {
            run += 1;
        }
        if run >= 3 {
            let mut remaining = run;
            while remaining >= 3 {
                let take = remaining.min(258);
                writer.write_rle_match_dist1(take);
                i += take;
                remaining -= take;
            }
            while remaining > 0 {
                writer.write_literal(byte);
                i += 1;
                remaining -= 1;
            }
        }
    }

    let mut out = writer.finish();
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

pub(crate) fn encode_raw_pixels_to_png(
    width: u32,
    height: u32,
    channels: usize,
    pixels: &[u8],
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || !matches!(channels, 1 | 3 | 4) {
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

    // Apply PNG Sub filter (type 1) so flat/white rows become long zero runs for RLE-DEFLATE.
    let mut scanlines = Vec::with_capacity((row_bytes + 1) * (height as usize));
    for y in 0..(height as usize) {
        scanlines.push(1u8); // Filter type 1 (Sub)
        let row = &pixels[y * row_bytes..(y + 1) * row_bytes];
        for x in 0..row_bytes {
            let left = if x >= channels { row[x - channels] } else { 0 };
            scanlines.push(row[x].wrapping_sub(left));
        }
    }

    let color_type = match channels {
        1 => 0u8,
        3 => 2u8,
        _ => 6u8,
    };
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(color_type);
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace

    let idat = encode_rle_zlib(&scanlines);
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
    if entry.filters.len() == 1 && entry.filters[0] == "DCTDecode" {
        if !entry.stream.content.is_empty() && entry.stream.content.len() <= MAX_RENDER_OUTPUT_BYTES
        {
            return Some(("image/jpeg", entry.stream.content.clone()));
        }
        return None;
    }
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

struct EmbeddedRgbaImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn decode_embedded_image_rgba(entry: &PageImageEntry<'_>) -> Option<EmbeddedRgbaImage> {
    if entry.width == 0 || entry.height == 0 {
        return None;
    }
    let pixel_count = (entry.width as usize).checked_mul(entry.height as usize)?;
    if pixel_count > MAX_EMBEDDED_IMAGE_PIXELS {
        return None;
    }
    if entry.bits_per_component == 8
        && (entry.filters.is_empty()
            || (entry.filters.len() == 1 && entry.filters[0] == "FlateDecode"))
    {
        let raw_pixels = if entry.filters.is_empty() {
            entry.stream.content.clone()
        } else {
            entry.stream.decompressed_content().ok()?
        };
        match entry.color_space.as_deref() {
            Some("DeviceRGB") if raw_pixels.len() >= pixel_count * 3 => {
                let mut rgba = Vec::with_capacity(pixel_count * 4);
                for rgb in raw_pixels[..pixel_count * 3].as_chunks::<3>().0 {
                    rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                }
                return Some(EmbeddedRgbaImage {
                    width: entry.width,
                    height: entry.height,
                    rgba,
                });
            }
            Some("DeviceGray") if raw_pixels.len() >= pixel_count => {
                let mut rgba = Vec::with_capacity(pixel_count * 4);
                for &g in &raw_pixels[..pixel_count] {
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
                return Some(EmbeddedRgbaImage {
                    width: entry.width,
                    height: entry.height,
                    rgba,
                });
            }
            Some("DeviceCMYK") if raw_pixels.len() >= pixel_count * 4 => {
                let mut rgba = Vec::with_capacity(pixel_count * 4);
                for cmyk in raw_pixels[..pixel_count * 4].as_chunks::<4>().0 {
                    let c = f32::from(cmyk[0]) / 255.0;
                    let m = f32::from(cmyk[1]) / 255.0;
                    let y = f32::from(cmyk[2]) / 255.0;
                    let k = f32::from(cmyk[3]) / 255.0;
                    let r = ((1.0 - c) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8;
                    let g = ((1.0 - m) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8;
                    let b = ((1.0 - y) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8;
                    rgba.extend_from_slice(&[r, g, b, 255]);
                }
                return Some(EmbeddedRgbaImage {
                    width: entry.width,
                    height: entry.height,
                    rgba,
                });
            }
            _ => {}
        }
    }
    None
}

/// Extracts a raster image file (`.png` or `.jpg`) for a single PDF page into `out_dir` for offline OCR.
/// Prefers external PDF rasterizers when installed; otherwise extracts the largest embedded scan
/// image directly from the PDF page or falls back to the built-in pure-Rust page rasterizer.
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
    if let Some(png_path) = render_via_gs(&effective_pdf, page_number, clamped_dpi, out_dir) {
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
            if best
                .as_ref()
                .is_none_or(|(best_area, _, _)| area > *best_area)
            {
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

    // Final pure-Rust RGBA page raster fallback so OCR always gets a crisp PNG even without external tools.
    let (media_box, rotation) = resolve_page_box_and_rotation(&loaded.doc, page_id);
    let (width_pt, height_pt) = resolve_page_dimensions(media_box, rotation);
    let (width_px, height_px) =
        compute_proportional_canvas_px(width_pt, height_pt, clamped_dpi.min(MAX_RENDER_DPI));
    let plain_text = extract_page_plain_text(&loaded.doc, page_number, page_id);
    let geom = PageRasterGeometry {
        media_box,
        rotation,
        width_pt,
        height_pt,
        width_px,
        height_px,
    };
    let png = rasterize_page_to_png(&loaded.doc, page_id, &geom, &plain_text).ok_or_else(|| {
        CoreError::ParseError(
            "无法将此 PDF 页面光栅化用于 OCR / Failed to rasterize PDF page for OCR".into(),
        )
    })?;
    let out_file = out_dir.join(format!("fallback-page-{page_number}.png"));
    std::fs::write(&out_file, png)?;
    Ok(out_file)
}

// ---------- Compact 8x16 Bitmap Font (ASCII 0x20..=0x7E + Deterministic CJK/Unicode Glyph Boxes) ----------

/// Crisp 8x8 pixel bitmaps for printable ASCII 0x20 (' ') through 0x7E ('~').
/// Expanded into 8x16 cells during rasterization (2px per scan row, baseline at row 14, descenders at row 15).
const ASCII_FONT_8X8: [[u8; 8]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x20 ' '
    [0x18, 0x3C, 0x3C, 0x18, 0x18, 0x00, 0x18, 0x00], // 0x21 '!'
    [0x66, 0x66, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x22 '"'
    [0x6C, 0x6C, 0xFE, 0x6C, 0xFE, 0x6C, 0x6C, 0x00], // 0x23 '#'
    [0x18, 0x3E, 0x60, 0x3C, 0x06, 0x7C, 0x18, 0x00], // 0x24 '$'
    [0x00, 0xC6, 0xCC, 0x18, 0x30, 0x66, 0xC6, 0x00], // 0x25 '%'
    [0x38, 0x6C, 0x38, 0x76, 0xDC, 0xCC, 0x76, 0x00], // 0x26 '&'
    [0x18, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x27 '\''
    [0x0C, 0x18, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00], // 0x28 '('
    [0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00], // 0x29 ')'
    [0x00, 0x66, 0x3C, 0xFF, 0x3C, 0x66, 0x00, 0x00], // 0x2A '*'
    [0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00], // 0x2B '+'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30], // 0x2C ','
    [0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00], // 0x2D '-'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00], // 0x2E '.'
    [0x06, 0x0C, 0x18, 0x30, 0x60, 0xC0, 0x80, 0x00], // 0x2F '/'
    [0x3C, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x3C, 0x00], // 0x30 '0'
    [0x18, 0x38, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00], // 0x31 '1'
    [0x3C, 0x66, 0x06, 0x1C, 0x30, 0x60, 0x7E, 0x00], // 0x32 '2'
    [0x3C, 0x66, 0x06, 0x1C, 0x06, 0x66, 0x3C, 0x00], // 0x33 '3'
    [0x0E, 0x1E, 0x36, 0x66, 0x7F, 0x06, 0x06, 0x00], // 0x34 '4'
    [0x7E, 0x60, 0x7C, 0x06, 0x06, 0x66, 0x3C, 0x00], // 0x35 '5'
    [0x1C, 0x30, 0x60, 0x7C, 0x66, 0x66, 0x3C, 0x00], // 0x36 '6'
    [0x7E, 0x66, 0x0C, 0x18, 0x18, 0x18, 0x18, 0x00], // 0x37 '7'
    [0x3C, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x3C, 0x00], // 0x38 '8'
    [0x3C, 0x66, 0x66, 0x3E, 0x06, 0x0C, 0x38, 0x00], // 0x39 '9'
    [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00], // 0x3A ':'
    [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x30, 0x00], // 0x3B ';'
    [0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x00], // 0x3C '<'
    [0x00, 0x00, 0x7E, 0x00, 0x7E, 0x00, 0x00, 0x00], // 0x3D '='
    [0x30, 0x18, 0x0C, 0x06, 0x0C, 0x18, 0x30, 0x00], // 0x3E '>'
    [0x3C, 0x66, 0x06, 0x1C, 0x18, 0x00, 0x18, 0x00], // 0x3F '?'
    [0x3C, 0x66, 0x6E, 0x6E, 0x6C, 0x60, 0x3C, 0x00], // 0x40 '@'
    [0x18, 0x3C, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x00], // 0x41 'A'
    [0x7C, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x7C, 0x00], // 0x42 'B'
    [0x3C, 0x66, 0x60, 0x60, 0x60, 0x66, 0x3C, 0x00], // 0x43 'C'
    [0x78, 0x6C, 0x66, 0x66, 0x66, 0x6C, 0x78, 0x00], // 0x44 'D'
    [0x7E, 0x60, 0x60, 0x78, 0x60, 0x60, 0x7E, 0x00], // 0x45 'E'
    [0x7E, 0x60, 0x60, 0x78, 0x60, 0x60, 0x60, 0x00], // 0x46 'F'
    [0x3C, 0x66, 0x60, 0x6E, 0x66, 0x66, 0x3E, 0x00], // 0x47 'G'
    [0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x00], // 0x48 'H'
    [0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00], // 0x49 'I'
    [0x1E, 0x0C, 0x0C, 0x0C, 0x6C, 0x6C, 0x38, 0x00], // 0x4A 'J'
    [0x66, 0x6C, 0x78, 0x70, 0x78, 0x6C, 0x66, 0x00], // 0x4B 'K'
    [0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00], // 0x4C 'L'
    [0xC6, 0xEE, 0xFE, 0xD6, 0xC6, 0xC6, 0xC6, 0x00], // 0x4D 'M'
    [0x66, 0x76, 0x7E, 0x7E, 0x6E, 0x66, 0x66, 0x00], // 0x4E 'N'
    [0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00], // 0x4F 'O'
    [0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x00], // 0x50 'P'
    [0x3C, 0x66, 0x66, 0x66, 0x6A, 0x6C, 0x36, 0x00], // 0x51 'Q'
    [0x7C, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x00], // 0x52 'R'
    [0x3C, 0x66, 0x60, 0x3C, 0x06, 0x66, 0x3C, 0x00], // 0x53 'S'
    [0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00], // 0x54 'T'
    [0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00], // 0x55 'U'
    [0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00], // 0x56 'V'
    [0xC6, 0xC6, 0xC6, 0xD6, 0xFE, 0xEE, 0xC6, 0x00], // 0x57 'W'
    [0x66, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x66, 0x00], // 0x58 'X'
    [0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x00], // 0x59 'Y'
    [0x7E, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x7E, 0x00], // 0x5A 'Z'
    [0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00], // 0x5B '['
    [0xC0, 0x60, 0x30, 0x18, 0x0C, 0x06, 0x02, 0x00], // 0x5C '\'
    [0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00], // 0x5D ']'
    [0x18, 0x3C, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x5E '^'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF], // 0x5F '_'
    [0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x60 '`'
    [0x00, 0x00, 0x3C, 0x06, 0x3E, 0x66, 0x3E, 0x00], // 0x61 'a'
    [0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x00], // 0x62 'b'
    [0x00, 0x00, 0x3C, 0x60, 0x60, 0x60, 0x3C, 0x00], // 0x63 'c'
    [0x06, 0x06, 0x3E, 0x66, 0x66, 0x66, 0x3E, 0x00], // 0x64 'd'
    [0x00, 0x00, 0x3C, 0x66, 0x7E, 0x60, 0x3C, 0x00], // 0x65 'e'
    [0x1C, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x30, 0x00], // 0x66 'f'
    [0x00, 0x00, 0x3E, 0x66, 0x66, 0x3E, 0x06, 0x3C], // 0x67 'g'
    [0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x00], // 0x68 'h'
    [0x18, 0x00, 0x38, 0x18, 0x18, 0x18, 0x3C, 0x00], // 0x69 'i'
    [0x0C, 0x00, 0x1C, 0x0C, 0x0C, 0x0C, 0x6C, 0x38], // 0x6A 'j'
    [0x60, 0x60, 0x66, 0x6C, 0x78, 0x6C, 0x66, 0x00], // 0x6B 'k'
    [0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00], // 0x6C 'l'
    [0x00, 0x00, 0xEC, 0xFE, 0xD6, 0xC6, 0xC6, 0x00], // 0x6D 'm'
    [0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x00], // 0x6E 'n'
    [0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x3C, 0x00], // 0x6F 'o'
    [0x00, 0x00, 0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60], // 0x70 'p'
    [0x00, 0x00, 0x3E, 0x66, 0x66, 0x3E, 0x06, 0x06], // 0x71 'q'
    [0x00, 0x00, 0x7C, 0x66, 0x60, 0x60, 0x60, 0x00], // 0x72 'r'
    [0x00, 0x00, 0x3E, 0x60, 0x3C, 0x06, 0x7C, 0x00], // 0x73 's'
    [0x30, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x1C, 0x00], // 0x74 't'
    [0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x00], // 0x75 'u'
    [0x00, 0x00, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00], // 0x76 'v'
    [0x00, 0x00, 0xC6, 0xC6, 0xD6, 0xFE, 0x6C, 0x00], // 0x77 'w'
    [0x00, 0x00, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x00], // 0x78 'x'
    [0x00, 0x00, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x3C], // 0x79 'y'
    [0x00, 0x00, 0x7E, 0x0C, 0x18, 0x30, 0x7E, 0x00], // 0x7A 'z'
    [0x0E, 0x18, 0x18, 0x70, 0x18, 0x18, 0x0E, 0x00], // 0x7B '{'
    [0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00], // 0x7C '|'
    [0x70, 0x18, 0x18, 0x0E, 0x18, 0x18, 0x70, 0x00], // 0x7D '}'
    [0x76, 0xDC, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x7E '~'
];

fn expand_ascii_glyph_8x16(ch: char) -> [u8; 16] {
    let idx = ((ch as u32).saturating_sub(0x20) as usize).min(ASCII_FONT_8X8.len() - 1);
    let src = ASCII_FONT_8X8[idx];
    let mut rows = [0u8; 16];
    for (r, &bits) in src.iter().enumerate() {
        let base = 1 + r * 2;
        if base < 16 {
            rows[base] = bits;
        }
        if base + 1 < 16 {
            rows[base + 1] = bits;
        }
    }
    rows
}

#[inline]
fn is_wide_unicode(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x3FFFD
    )
}

#[inline]
fn mix_u32(mut x: u32) -> u32 {
    x = x.wrapping_add(0x9E37_79B9);
    x = (x ^ (x >> 16)).wrapping_mul(0x85EB_CA6B);
    x = (x ^ (x >> 13)).wrapping_mul(0xC2B2_AE35);
    x ^ (x >> 16)
}

/// Builds a crisp, deterministic 12x16 (CJK fullwidth) or 8x16 (other Unicode) glyph bitmap
/// with a subtle frame and codepoint-seeded stroke bars so every distinct rune produces a
/// readable, unique pixel pattern for visual PDF diffs.
fn build_unicode_glyph_rows(ch: char) -> (usize, [u16; 16]) {
    let wide = is_wide_unicode(ch);
    let cell_w = if wide { 12usize } else { 8usize };
    let mut rows = [0u16; 16];
    let cp = ch as u32;
    let h1 = mix_u32(cp);
    let h2 = mix_u32(cp ^ 0xA5A5_5A5A);

    let border_mask: u16 = if wide { 0x0FFE } else { 0x00FE };
    let sides_mask: u16 = if wide { 0x0802 } else { 0x0082 };
    // Subtle frame rows (top = row 2, bottom = row 14) with inner 1px margin.
    rows[2] = border_mask;
    rows[14] = border_mask;
    for row in &mut rows[3..14] {
        *row = sides_mask;
    }

    // Seed interior stroke bars & pixels uniquely from codepoint hash.
    let inner_cols = if wide { 8u32 } else { 4u32 };
    let col_shift = 2u32;
    // Two horizontal stroke bars at deterministic heights inside the frame.
    let bar1_y = 4 + ((h1 & 0x3) as usize);
    let bar2_y = 9 + (((h1 >> 2) & 0x3) as usize);
    let bar_mask = ((1u16 << inner_cols) - 1) << col_shift;
    rows[bar1_y] |= bar_mask;
    rows[bar2_y] |= bar_mask;

    // One or two vertical strokes inside the frame.
    let vcol1 = col_shift + ((h1 >> 4) % inner_cols);
    let vcol2 = col_shift + ((h2 >> 4) % inner_cols);
    for (idx, row) in rows[4..13].iter_mut().enumerate() {
        let bit_row = (h2 >> ((idx * 3) % 24)) & 0xFF;
        let inner_bits = (bit_row as u16 & ((1u16 << inner_cols) - 1)) << col_shift;
        *row |= inner_bits;
        if idx.is_multiple_of(2) || wide {
            *row |= 1u16 << vcol1;
        }
        if wide && (2..=7).contains(&idx) {
            *row |= 1u16 << vcol2;
        }
    }
    (cell_w, rows)
}

// ---------- Pure-Rust RGBA Page Canvas & Graphics Primitives ----------

pub(crate) struct RgbaCanvas {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<u8>,
}

impl RgbaCanvas {
    pub(crate) fn new_white(width: u32, height: u32) -> Self {
        let len = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        Self {
            width,
            height,
            pixels: vec![255u8; len],
        }
    }

    #[inline]
    pub(crate) fn blend_pixel(&mut self, x: i32, y: i32, rgba: [u8; 4]) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let a = rgba[3];
        if a == 0 {
            return;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        if a == 255 {
            self.pixels[idx] = rgba[0];
            self.pixels[idx + 1] = rgba[1];
            self.pixels[idx + 2] = rgba[2];
            self.pixels[idx + 3] = 255;
            return;
        }
        let alpha = u32::from(a);
        let inv = 255 - alpha;
        self.pixels[idx] =
            ((u32::from(rgba[0]) * alpha + u32::from(self.pixels[idx]) * inv + 127) / 255) as u8;
        self.pixels[idx + 1] =
            ((u32::from(rgba[1]) * alpha + u32::from(self.pixels[idx + 1]) * inv + 127) / 255)
                as u8;
        self.pixels[idx + 2] =
            ((u32::from(rgba[2]) * alpha + u32::from(self.pixels[idx + 2]) * inv + 127) / 255)
                as u8;
        self.pixels[idx + 3] = 255;
    }

    pub(crate) fn fill_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, rgba: [u8; 4]) {
        let min_x = x0.min(x1).max(0);
        let max_x = x0.max(x1).min(self.width as i32);
        let min_y = y0.min(y1).max(0);
        let max_y = y0.max(y1).min(self.height as i32);
        if min_x >= max_x || min_y >= max_y {
            return;
        }
        for y in min_y..max_y {
            for x in min_x..max_x {
                self.blend_pixel(x, y, rgba);
            }
        }
    }

    pub(crate) fn draw_rect_border(&mut self, x: i32, y: i32, w: i32, h: i32, thickness: i32, rgba: [u8; 4]) {
        let t = thickness.max(1);
        if w <= 0 || h <= 0 {
            return;
        }
        self.fill_rect(x, y, x + w, y + t, rgba);
        self.fill_rect(x, y + h - t, x + w, y + h, rgba);
        self.fill_rect(x, y, x + t, y + h, rgba);
        self.fill_rect(x + w - t, y, x + w, y + h, rgba);
    }

    pub(crate) fn draw_line(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, line_width: f64, rgba: [u8; 4]) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let steps = dx.abs().max(dy.abs()).ceil().clamp(1.0, 8192.0) as i32;
        let radius = ((line_width - 1.0) * 0.5).clamp(0.0, 12.0).round() as i32;
        for s in 0..=steps {
            let t = f64::from(s) / f64::from(steps);
            let px = (x0 + dx * t).round() as i32;
            let py = (y0 + dy * t).round() as i32;
            if radius == 0 {
                self.blend_pixel(px, py, rgba);
            } else {
                self.fill_rect(px - radius, py - radius, px + radius + 1, py + radius + 1, rgba);
            }
        }
    }

    fn fill_polygon(&mut self, points: &[(f64, f64)], rgba: [u8; 4]) {
        if points.len() < 3 {
            return;
        }
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for &(_, y) in points {
            if y < min_y {
                min_y = y;
            }
            if y > max_y {
                max_y = y;
            }
        }
        let y_start = (min_y.floor() as i32).max(0);
        let y_end = (max_y.ceil() as i32).min(self.height as i32 - 1);
        if y_start > y_end {
            return;
        }
        let mut intersections: Vec<f64> = Vec::with_capacity(16);
        for y in y_start..=y_end {
            let scan_y = f64::from(y) + 0.5;
            intersections.clear();
            let n = points.len();
            for i in 0..n {
                let (x1, y1) = points[i];
                let (x2, y2) = points[(i + 1) % n];
                if (y1 <= scan_y && y2 > scan_y) || (y2 <= scan_y && y1 > scan_y) {
                    let t = (scan_y - y1) / (y2 - y1);
                    intersections.push(x1 + t * (x2 - x1));
                }
            }
            intersections.sort_by(|a, b| a.total_cmp(b));
            for pair in intersections.as_chunks::<2>().0 {
                let x_start = (pair[0].floor() as i32).max(0);
                let x_end = (pair[1].ceil() as i32).min(self.width as i32 - 1);
                for x in x_start..=x_end {
                    self.blend_pixel(x, y, rgba);
                }
            }
        }
    }

    fn composite_image(
        &mut self,
        img: &EmbeddedRgbaImage,
        dst_x: f64,
        dst_y: f64,
        dst_w: f64,
        dst_h: f64,
    ) {
        if img.width == 0 || img.height == 0 || dst_w < 1.0 || dst_h < 1.0 {
            return;
        }
        let x0 = dst_x.round() as i32;
        let y0 = dst_y.round() as i32;
        let x1 = (dst_x + dst_w).round() as i32;
        let y1 = (dst_y + dst_h).round() as i32;
        let clip_x0 = x0.max(0);
        let clip_y0 = y0.max(0);
        let clip_x1 = x1.min(self.width as i32);
        let clip_y1 = y1.min(self.height as i32);
        if clip_x0 >= clip_x1 || clip_y0 >= clip_y1 {
            return;
        }
        let span_w = f64::from((x1 - x0).max(1));
        let span_h = f64::from((y1 - y0).max(1));
        for py in clip_y0..clip_y1 {
            let sy = (((f64::from(py - y0) + 0.5) / span_h) * f64::from(img.height))
                .floor()
                .clamp(0.0, f64::from(img.height - 1)) as usize;
            for px in clip_x0..clip_x1 {
                let sx = (((f64::from(px - x0) + 0.5) / span_w) * f64::from(img.width))
                    .floor()
                    .clamp(0.0, f64::from(img.width - 1)) as usize;
                let sidx = (sy * (img.width as usize) + sx) * 4;
                let rgba = [
                    img.rgba[sidx],
                    img.rgba[sidx + 1],
                    img.rgba[sidx + 2],
                    img.rgba[sidx + 3],
                ];
                self.blend_pixel(px, py, rgba);
            }
        }
    }

    /// Draws a deterministic visual placeholder box for compressed embedded images (e.g. JPEG)
    /// that cannot be decoded without external image decoders, hashing stream bytes so visual
    /// diffs still detect image replacements or position shifts accurately.
    fn draw_image_placeholder(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        label: &str,
        stream_bytes: &[u8],
    ) {
        let x0 = x.round() as i32;
        let y0 = y.round() as i32;
        let iw = w.round().max(8.0) as i32;
        let ih = h.round().max(8.0) as i32;
        let digest = sha256_hex(&stream_bytes[..stream_bytes.len().min(4096)]);
        let b0 = u8::from_str_radix(&digest[0..2], 16).unwrap_or(180);
        let b1 = u8::from_str_radix(&digest[2..4], 16).unwrap_or(195);
        let b2 = u8::from_str_radix(&digest[4..6], 16).unwrap_or(210);
        let tint = [
            210 + (b0 / 6),
            215 + (b1 / 7),
            220 + (b2 / 8),
            255,
        ];
        self.fill_rect(x0, y0, x0 + iw, y0 + ih, tint);
        self.draw_rect_border(x0, y0, iw, ih, 1, [100, 116, 139, 255]);
        self.draw_line(
            f64::from(x0),
            f64::from(y0),
            f64::from(x0 + iw),
            f64::from(y0 + ih),
            1.0,
            [148, 163, 184, 255],
        );
        self.draw_line(
            f64::from(x0 + iw),
            f64::from(y0),
            f64::from(x0),
            f64::from(y0 + ih),
            1.0,
            [148, 163, 184, 255],
        );
        if iw >= 48 && ih >= 20 {
            self.draw_text(
                f64::from(x0 + 4),
                f64::from(y0 + 14),
                11.0,
                label,
                [51, 65, 85, 255],
            );
        }
    }

    pub(crate) fn draw_text(
        &mut self,
        start_x: f64,
        baseline_y: f64,
        font_size_px: f64,
        text: &str,
        rgba: [u8; 4],
    ) {
        let clamped_px = font_size_px.clamp(8.0, 96.0);
        let scale = clamped_px / 16.0;
        let top_y = baseline_y - (14.0 * scale);
        let mut cursor_x = start_x;

        for ch in text.chars() {
            if ch == '\r' || ch == '\n' {
                continue;
            }
            if ch == '\t' {
                cursor_x += 32.0 * scale;
                continue;
            }
            if cursor_x > f64::from(self.width) {
                break;
            }
            if ch.is_ascii() && (ch as u32) >= 0x20 && (ch as u32) <= 0x7E {
                let rows = expand_ascii_glyph_8x16(ch);
                if ch != ' ' {
                    for (ry, &row_bits) in rows.iter().enumerate() {
                        if row_bits == 0 {
                            continue;
                        }
                        let py0 = (top_y + (ry as f64) * scale).floor() as i32;
                        let py1 = (top_y + ((ry + 1) as f64) * scale).ceil().max(f64::from(py0 + 1)) as i32;
                        for rx in 0..8usize {
                            if (row_bits & (0x80u8 >> rx)) != 0 {
                                let px0 = (cursor_x + (rx as f64) * scale).floor() as i32;
                                let px1 = (cursor_x + ((rx + 1) as f64) * scale)
                                    .ceil()
                                    .max(f64::from(px0 + 1))
                                    as i32;
                                self.fill_rect(px0, py0, px1, py1, rgba);
                            }
                        }
                    }
                }
                cursor_x += 8.0 * scale;
            } else if !ch.is_whitespace() {
                let (cell_w, rows) = build_unicode_glyph_rows(ch);
                for (ry, &row_bits) in rows.iter().enumerate() {
                    if row_bits == 0 {
                        continue;
                    }
                    let py0 = (top_y + (ry as f64) * scale).floor() as i32;
                    let py1 = (top_y + ((ry + 1) as f64) * scale)
                        .ceil()
                        .max(f64::from(py0 + 1)) as i32;
                    for rx in 0..cell_w {
                        let bit = 1u16 << (cell_w - 1 - rx);
                        if (row_bits & bit) != 0 {
                            let px0 = (cursor_x + (rx as f64) * scale).floor() as i32;
                            let px1 = (cursor_x + ((rx + 1) as f64) * scale)
                                .ceil()
                                .max(f64::from(px0 + 1)) as i32;
                            self.fill_rect(px0, py0, px1, py1, rgba);
                        }
                    }
                }
                cursor_x += (cell_w as f64 + 1.0) * scale;
            } else {
                cursor_x += 8.0 * scale;
            }
        }
    }
}

// ---------- PDF Content Stream Graphics + Text Rasterizer ----------

struct PositionedTextItem {
    x: f64,
    y: f64,
    font_size: f64,
    color: [u8; 4],
    text: String,
}

#[derive(Clone, Copy)]
struct GraphicsState {
    ctm: [f64; 6],
    fill_rgba: [u8; 4],
    stroke_rgba: [u8; 4],
    line_width: f64,
}

impl Default for GraphicsState {
    fn default() -> Self {
        Self {
            ctm: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            fill_rgba: [15, 23, 42, 255],
            stroke_rgba: [15, 23, 42, 255],
            line_width: 1.0,
        }
    }
}

struct PageRasterGeometry {
    media_box: [f64; 4],
    rotation: i32,
    width_pt: f64,
    height_pt: f64,
    width_px: u32,
    height_px: u32,
}

impl PageRasterGeometry {
    fn pt_to_px(&self, x_pt: f64, y_pt: f64) -> (f64, f64) {
        let box_w = (self.media_box[2] - self.media_box[0]).abs().max(1.0);
        let box_h = (self.media_box[3] - self.media_box[1]).abs().max(1.0);
        let nx = (x_pt - self.media_box[0]) / box_w;
        let ny = (self.media_box[3] - y_pt) / box_h;
        let (rx, ry) = match self.rotation {
            90 => (1.0 - ny, nx),
            180 => (1.0 - nx, 1.0 - ny),
            270 => (ny, 1.0 - nx),
            _ => (nx, ny),
        };
        (rx * f64::from(self.width_px), ry * f64::from(self.height_px))
    }

    fn scale_pt_to_px(&self, len_pt: f64) -> f64 {
        let sx = f64::from(self.width_px) / self.width_pt.max(1.0);
        let sy = f64::from(self.height_px) / self.height_pt.max(1.0);
        len_pt * sx.min(sy)
    }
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

#[inline]
fn apply_ctm(ctm: [f64; 6], x: f64, y: f64) -> (f64, f64) {
    (
        ctm[0] * x + ctm[2] * y + ctm[4],
        ctm[1] * x + ctm[3] * y + ctm[5],
    )
}

#[inline]
fn op_f64(operands: &[Object], idx: usize) -> Option<f64> {
    operands.get(idx)?.as_float().ok().map(f64::from)
}

#[inline]
fn color_comp_u8(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn cmyk_to_rgba(c: f64, m: f64, y: f64, k: f64) -> [u8; 4] {
    let c = c.clamp(0.0, 1.0);
    let m = m.clamp(0.0, 1.0);
    let y = y.clamp(0.0, 1.0);
    let k = k.clamp(0.0, 1.0);
    [
        color_comp_u8((1.0 - c) * (1.0 - k)),
        color_comp_u8((1.0 - m) * (1.0 - k)),
        color_comp_u8((1.0 - y) * (1.0 - k)),
        255,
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
    let mut gstate = GraphicsState::default();
    let mut stack: Vec<GraphicsState> = Vec::new();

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
        if items.len() >= MAX_FALLBACK_TEXT_ITEMS {
            break;
        }
        match op.operator.as_str() {
            "q" => {
                if stack.len() < MAX_GRAPHICS_STACK_DEPTH {
                    stack.push(gstate);
                }
            }
            "Q" => {
                if let Some(prev) = stack.pop() {
                    gstate = prev;
                }
            }
            "cm" if op.operands.len() >= 6 => {
                if let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = (
                    op_f64(&op.operands, 0),
                    op_f64(&op.operands, 1),
                    op_f64(&op.operands, 2),
                    op_f64(&op.operands, 3),
                    op_f64(&op.operands, 4),
                    op_f64(&op.operands, 5),
                ) {
                    gstate.ctm = mat_mul([a, b, c, d, e, f], gstate.ctm);
                }
            }
            "rg" if op.operands.len() >= 3 => {
                if let (Some(r), Some(g), Some(b)) = (
                    op_f64(&op.operands, 0),
                    op_f64(&op.operands, 1),
                    op_f64(&op.operands, 2),
                ) {
                    gstate.fill_rgba = [color_comp_u8(r), color_comp_u8(g), color_comp_u8(b), 255];
                }
            }
            "g" if !op.operands.is_empty() => {
                if let Some(gray) = op_f64(&op.operands, 0) {
                    let v = color_comp_u8(gray);
                    gstate.fill_rgba = [v, v, v, 255];
                }
            }
            "k" if op.operands.len() >= 4 => {
                if let (Some(c), Some(m), Some(y), Some(k)) = (
                    op_f64(&op.operands, 0),
                    op_f64(&op.operands, 1),
                    op_f64(&op.operands, 2),
                    op_f64(&op.operands, 3),
                ) {
                    gstate.fill_rgba = cmyk_to_rgba(c, m, y, k);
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
                if let Some(sz) = op_f64(&op.operands, 1) {
                    let s = sz.abs();
                    if s > 0.5 && s < 240.0 {
                        font_size = s;
                    }
                }
            }
            "TL" if !op.operands.is_empty() => {
                if let Some(tl) = op_f64(&op.operands, 0) {
                    leading = tl;
                }
            }
            "Td" if op.operands.len() >= 2 => {
                text_x += op_f64(&op.operands, 0).unwrap_or(0.0);
                text_y += op_f64(&op.operands, 1).unwrap_or(0.0);
            }
            "TD" if op.operands.len() >= 2 => {
                let dx = op_f64(&op.operands, 0).unwrap_or(0.0);
                let dy = op_f64(&op.operands, 1).unwrap_or(0.0);
                leading = -dy;
                text_x += dx;
                text_y += dy;
            }
            "Tm" if op.operands.len() >= 6 => {
                let scale_y = op_f64(&op.operands, 3).unwrap_or(1.0).abs();
                text_x = op_f64(&op.operands, 4).unwrap_or(0.0);
                text_y = op_f64(&op.operands, 5).unwrap_or(0.0);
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
                        let (gx, gy) = apply_ctm(gstate.ctm, text_x, text_y);
                        let ctm_scale = gstate.ctm[0].hypot(gstate.ctm[1]).abs().max(0.25);
                        items.push(PositionedTextItem {
                            x: gx,
                            y: gy,
                            font_size: (font_size * ctm_scale).clamp(6.0, 144.0),
                            color: gstate.fill_rgba,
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
                                if *n <= -200
                                    && !combined.ends_with(' ')
                                    && !combined.is_empty() =>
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
                        let (gx, gy) = apply_ctm(gstate.ctm, text_x, text_y);
                        let ctm_scale = gstate.ctm[0].hypot(gstate.ctm[1]).abs().max(0.25);
                        items.push(PositionedTextItem {
                            x: gx,
                            y: gy,
                            font_size: (font_size * ctm_scale).clamp(6.0, 144.0),
                            color: gstate.fill_rgba,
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

struct Subpath {
    points: Vec<(f64, f64)>,
    closed: bool,
}

fn paint_subpaths(
    canvas: &mut RgbaCanvas,
    subpaths: &[Subpath],
    fill: bool,
    stroke: bool,
    close_before_stroke: bool,
    gstate: &GraphicsState,
    geom: &PageRasterGeometry,
) {
    if fill {
        for sp in subpaths {
            if sp.points.len() >= 3 {
                canvas.fill_polygon(&sp.points, gstate.fill_rgba);
            }
        }
    }
    if stroke {
        let ctm_scale = gstate.ctm[0].hypot(gstate.ctm[1]).abs().max(0.25);
        let stroke_px = geom
            .scale_pt_to_px(gstate.line_width * ctm_scale)
            .clamp(1.0, 24.0);
        for sp in subpaths {
            if sp.points.len() < 2 {
                continue;
            }
            for win in sp.points.windows(2) {
                canvas.draw_line(
                    win[0].0,
                    win[0].1,
                    win[1].0,
                    win[1].1,
                    stroke_px,
                    gstate.stroke_rgba,
                );
            }
            if (sp.closed || close_before_stroke) && sp.points.len() >= 3 {
                let first = sp.points[0];
                let last = sp.points[sp.points.len() - 1];
                canvas.draw_line(last.0, last.1, first.0, first.1, stroke_px, gstate.stroke_rgba);
            }
        }
    }
}

fn rasterize_page_to_rgba(
    doc: &Document,
    page_id: ObjectId,
    geom: &PageRasterGeometry,
    plain_text: &str,
) -> RgbaCanvas {
    let mut canvas = RgbaCanvas::new_white(geom.width_px, geom.height_px);
    // Subtle crisp 1px page border so white pages remain clearly framed.
    canvas.draw_rect_border(
        0,
        0,
        geom.width_px as i32,
        geom.height_px as i32,
        1,
        [203, 213, 225, 255],
    );

    // Pre-collect embedded page image XObjects for `Do` compositing and fallback placement.
    let page_images = collect_page_images(doc, page_id);
    let mut decoded_images: BTreeMap<String, EmbeddedRgbaImage> = BTreeMap::new();
    let mut raw_image_meta: BTreeMap<String, (u32, u32, &[u8])> = BTreeMap::new();
    for img in page_images.iter().take(MAX_FALLBACK_IMAGES) {
        raw_image_meta.insert(
            img.name.clone(),
            (img.width, img.height, img.stream.content.as_slice()),
        );
        if let Some(rgba) = decode_embedded_image_rgba(img) {
            decoded_images.insert(img.name.clone(), rgba);
        }
    }

    let mut placed_images: HashSet<String> = HashSet::new();

    // 1. Interpret PDF content stream vector graphics & `Do` image placements in painter's order.
    if let Ok(content_bytes) = doc.get_page_content(page_id) {
        if let Ok(content) = Content::decode(&content_bytes) {
            let mut gstate = GraphicsState::default();
            let mut stack: Vec<GraphicsState> = Vec::new();
            let mut subpaths: Vec<Subpath> = Vec::new();
            let mut total_segments = 0usize;

            for op in &content.operations {
                match op.operator.as_str() {
                    "q" => {
                        if stack.len() < MAX_GRAPHICS_STACK_DEPTH {
                            stack.push(gstate);
                        }
                    }
                    "Q" => {
                        if let Some(prev) = stack.pop() {
                            gstate = prev;
                        }
                    }
                    "cm" if op.operands.len() >= 6 => {
                        if let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = (
                            op_f64(&op.operands, 0),
                            op_f64(&op.operands, 1),
                            op_f64(&op.operands, 2),
                            op_f64(&op.operands, 3),
                            op_f64(&op.operands, 4),
                            op_f64(&op.operands, 5),
                        ) {
                            gstate.ctm = mat_mul([a, b, c, d, e, f], gstate.ctm);
                        }
                    }
                    "w" if !op.operands.is_empty() => {
                        if let Some(lw) = op_f64(&op.operands, 0) {
                            if lw.is_finite() && lw >= 0.0 {
                                gstate.line_width = lw.clamp(0.25, 48.0);
                            }
                        }
                    }
                    "rg" if op.operands.len() >= 3 => {
                        if let (Some(r), Some(g), Some(b)) = (
                            op_f64(&op.operands, 0),
                            op_f64(&op.operands, 1),
                            op_f64(&op.operands, 2),
                        ) {
                            gstate.fill_rgba =
                                [color_comp_u8(r), color_comp_u8(g), color_comp_u8(b), 255];
                        }
                    }
                    "RG" if op.operands.len() >= 3 => {
                        if let (Some(r), Some(g), Some(b)) = (
                            op_f64(&op.operands, 0),
                            op_f64(&op.operands, 1),
                            op_f64(&op.operands, 2),
                        ) {
                            gstate.stroke_rgba =
                                [color_comp_u8(r), color_comp_u8(g), color_comp_u8(b), 255];
                        }
                    }
                    "g" if !op.operands.is_empty() => {
                        if let Some(gray) = op_f64(&op.operands, 0) {
                            let v = color_comp_u8(gray);
                            gstate.fill_rgba = [v, v, v, 255];
                        }
                    }
                    "G" if !op.operands.is_empty() => {
                        if let Some(gray) = op_f64(&op.operands, 0) {
                            let v = color_comp_u8(gray);
                            gstate.stroke_rgba = [v, v, v, 255];
                        }
                    }
                    "k" if op.operands.len() >= 4 => {
                        if let (Some(c), Some(m), Some(y), Some(k)) = (
                            op_f64(&op.operands, 0),
                            op_f64(&op.operands, 1),
                            op_f64(&op.operands, 2),
                            op_f64(&op.operands, 3),
                        ) {
                            gstate.fill_rgba = cmyk_to_rgba(c, m, y, k);
                        }
                    }
                    "K" if op.operands.len() >= 4 => {
                        if let (Some(c), Some(m), Some(y), Some(k)) = (
                            op_f64(&op.operands, 0),
                            op_f64(&op.operands, 1),
                            op_f64(&op.operands, 2),
                            op_f64(&op.operands, 3),
                        ) {
                            gstate.stroke_rgba = cmyk_to_rgba(c, m, y, k);
                        }
                    }
                    "m" if op.operands.len() >= 2 && total_segments < MAX_PATH_SEGMENTS => {
                        if let (Some(x), Some(y)) =
                            (op_f64(&op.operands, 0), op_f64(&op.operands, 1))
                        {
                            let (gx, gy) = apply_ctm(gstate.ctm, x, y);
                            subpaths.push(Subpath {
                                points: vec![geom.pt_to_px(gx, gy)],
                                closed: false,
                            });
                            total_segments += 1;
                        }
                    }
                    "l" if op.operands.len() >= 2 && total_segments < MAX_PATH_SEGMENTS => {
                        if let (Some(x), Some(y)) =
                            (op_f64(&op.operands, 0), op_f64(&op.operands, 1))
                        {
                            let (gx, gy) = apply_ctm(gstate.ctm, x, y);
                            let pt = geom.pt_to_px(gx, gy);
                            if let Some(sp) = subpaths.last_mut() {
                                sp.points.push(pt);
                            } else {
                                subpaths.push(Subpath {
                                    points: vec![pt],
                                    closed: false,
                                });
                            }
                            total_segments += 1;
                        }
                    }
                    "c" if op.operands.len() >= 6 && total_segments < MAX_PATH_SEGMENTS => {
                        if let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x3), Some(y3)) = (
                            op_f64(&op.operands, 0),
                            op_f64(&op.operands, 1),
                            op_f64(&op.operands, 2),
                            op_f64(&op.operands, 3),
                            op_f64(&op.operands, 4),
                            op_f64(&op.operands, 5),
                        ) {
                            if let Some(sp) = subpaths.last_mut() {
                                if let Some(&p0) = sp.points.last() {
                                    let p1 = {
                                        let (gx, gy) = apply_ctm(gstate.ctm, x1, y1);
                                        geom.pt_to_px(gx, gy)
                                    };
                                    let p2 = {
                                        let (gx, gy) = apply_ctm(gstate.ctm, x2, y2);
                                        geom.pt_to_px(gx, gy)
                                    };
                                    let p3 = {
                                        let (gx, gy) = apply_ctm(gstate.ctm, x3, y3);
                                        geom.pt_to_px(gx, gy)
                                    };
                                    const STEPS: usize = 8;
                                    for step in 1..=STEPS {
                                        let t = (step as f64) / (STEPS as f64);
                                        let mt = 1.0 - t;
                                        let bx = mt * mt * mt * p0.0
                                            + 3.0 * mt * mt * t * p1.0
                                            + 3.0 * mt * t * t * p2.0
                                            + t * t * t * p3.0;
                                        let by = mt * mt * mt * p0.1
                                            + 3.0 * mt * mt * t * p1.1
                                            + 3.0 * mt * t * t * p2.1
                                            + t * t * t * p3.1;
                                        sp.points.push((bx, by));
                                    }
                                    total_segments += STEPS;
                                }
                            }
                        }
                    }
                    "v" | "y" if op.operands.len() >= 4 && total_segments < MAX_PATH_SEGMENTS => {
                        if let (Some(x3), Some(y3)) =
                            (op_f64(&op.operands, 2), op_f64(&op.operands, 3))
                        {
                            let (gx, gy) = apply_ctm(gstate.ctm, x3, y3);
                            let pt = geom.pt_to_px(gx, gy);
                            if let Some(sp) = subpaths.last_mut() {
                                sp.points.push(pt);
                            }
                            total_segments += 1;
                        }
                    }
                    "h" => {
                        if let Some(sp) = subpaths.last_mut() {
                            sp.closed = true;
                        }
                    }
                    "re" if op.operands.len() >= 4 && total_segments < MAX_PATH_SEGMENTS => {
                        if let (Some(x), Some(y), Some(w), Some(h)) = (
                            op_f64(&op.operands, 0),
                            op_f64(&op.operands, 1),
                            op_f64(&op.operands, 2),
                            op_f64(&op.operands, 3),
                        ) {
                            let corners_pt = [
                                apply_ctm(gstate.ctm, x, y),
                                apply_ctm(gstate.ctm, x + w, y),
                                apply_ctm(gstate.ctm, x + w, y + h),
                                apply_ctm(gstate.ctm, x, y + h),
                            ];
                            let corners_px: Vec<(f64, f64)> = corners_pt
                                .into_iter()
                                .map(|(gx, gy)| geom.pt_to_px(gx, gy))
                                .collect();
                            subpaths.push(Subpath {
                                points: corners_px,
                                closed: true,
                            });
                            total_segments += 4;
                        }
                    }
                    "S" => {
                        paint_subpaths(&mut canvas, &subpaths, false, true, false, &gstate, geom);
                        subpaths.clear();
                    }
                    "s" => {
                        paint_subpaths(&mut canvas, &subpaths, false, true, true, &gstate, geom);
                        subpaths.clear();
                    }
                    "f" | "F" | "f*" => {
                        paint_subpaths(&mut canvas, &subpaths, true, false, false, &gstate, geom);
                        subpaths.clear();
                    }
                    "B" | "B*" => {
                        paint_subpaths(&mut canvas, &subpaths, true, true, false, &gstate, geom);
                        subpaths.clear();
                    }
                    "b" | "b*" => {
                        paint_subpaths(&mut canvas, &subpaths, true, true, true, &gstate, geom);
                        subpaths.clear();
                    }
                    "n" => {
                        subpaths.clear();
                    }
                    "Do" if !op.operands.is_empty() => {
                        if let Ok(raw_name) = op.operands[0].as_name() {
                            let name = String::from_utf8_lossy(raw_name).into_owned();
                            let c00 = apply_ctm(gstate.ctm, 0.0, 0.0);
                            let c10 = apply_ctm(gstate.ctm, 1.0, 0.0);
                            let c01 = apply_ctm(gstate.ctm, 0.0, 1.0);
                            let c11 = apply_ctm(gstate.ctm, 1.0, 1.0);
                            let pts = [
                                geom.pt_to_px(c00.0, c00.1),
                                geom.pt_to_px(c10.0, c10.1),
                                geom.pt_to_px(c01.0, c01.1),
                                geom.pt_to_px(c11.0, c11.1),
                            ];
                            let min_x = pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
                            let max_x = pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
                            let min_y = pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
                            let max_y = pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
                            let dst_w = max_x - min_x;
                            let dst_h = max_y - min_y;
                            if dst_w >= 1.0 && dst_h >= 1.0 {
                                if let Some(img) = decoded_images.get(&name) {
                                    canvas.composite_image(img, min_x, min_y, dst_w, dst_h);
                                    placed_images.insert(name);
                                } else if let Some(&(iw, ih, bytes)) = raw_image_meta.get(&name) {
                                    let label = format!("IMG {iw}x{ih}");
                                    canvas.draw_image_placeholder(
                                        min_x, min_y, dst_w, dst_h, &label, bytes,
                                    );
                                    placed_images.insert(name);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // 2. Composite any embedded page XObject images that lacked an explicit `cm + Do` placement.
    let unplaced: Vec<&PageImageEntry<'_>> = page_images
        .iter()
        .take(MAX_FALLBACK_IMAGES)
        .filter(|img| !placed_images.contains(&img.name))
        .collect();
    if !unplaced.is_empty() {
        let margin = (f64::from(geom.width_px) * 0.05).max(8.0);
        let avail_w = (f64::from(geom.width_px) - margin * 2.0).max(32.0);
        let slot_h = ((f64::from(geom.height_px) - margin * 2.0) / (unplaced.len() as f64)).max(24.0);
        for (idx, img_entry) in unplaced.iter().enumerate() {
            let slot_y = margin + (idx as f64) * slot_h;
            let iw = f64::from(img_entry.width.max(1));
            let ih = f64::from(img_entry.height.max(1));
            let scale = (avail_w / iw).min((slot_h * 0.92) / ih);
            let dw = (iw * scale).max(16.0);
            let dh = (ih * scale).max(16.0);
            if let Some(rgba) = decoded_images.get(&img_entry.name) {
                canvas.composite_image(rgba, margin, slot_y, dw, dh);
            } else {
                let label = format!("IMG {}x{}", img_entry.width, img_entry.height);
                canvas.draw_image_placeholder(
                    margin,
                    slot_y,
                    dw,
                    dh,
                    &label,
                    &img_entry.stream.content,
                );
            }
        }
    }

    // 3. Render positioned text runs (or clean wrapped plain-text fallback) with our 8x16 bitmap font.
    let positioned = extract_positioned_text_items(doc, page_id);
    if !positioned.is_empty() {
        for item in positioned {
            let trimmed = item.text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let (px_x, px_y) = geom.pt_to_px(item.x, item.y);
            let font_px = geom.scale_pt_to_px(item.font_size).clamp(8.0, 96.0);
            // Keep pure-white text visible if no non-white background was painted behind it.
            let color = if item.color[0] > 245 && item.color[1] > 245 && item.color[2] > 245 {
                [15, 23, 42, 255]
            } else {
                item.color
            };
            canvas.draw_text(
                px_x.clamp(4.0, (f64::from(geom.width_px) - 8.0).max(4.0)),
                px_y.clamp(font_px, (f64::from(geom.height_px) - 4.0).max(font_px)),
                font_px,
                trimmed,
                color,
            );
        }
    } else if !plain_text.trim().is_empty() {
        let margin_x = geom.scale_pt_to_px(32.0).max(12.0);
        let font_px = geom.scale_pt_to_px(11.0).clamp(10.0, 32.0);
        let line_step = (font_px * 1.4).max(14.0);
        let max_chars = (((f64::from(geom.width_px) - margin_x * 2.0) / (font_px * 0.55))
            .floor() as usize)
            .max(16);
        let mut cursor_y = geom.scale_pt_to_px(36.0).max(font_px + 8.0);
        'outer: for raw_line in plain_text.lines().take(200) {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                cursor_y += line_step * 0.7;
                continue;
            }
            let chars: Vec<char> = trimmed.chars().collect();
            let mut offset = 0usize;
            while offset < chars.len() {
                let end = (offset + max_chars).min(chars.len());
                let chunk: String = chars[offset..end].iter().collect();
                canvas.draw_text(margin_x, cursor_y, font_px, &chunk, [15, 23, 42, 255]);
                cursor_y += line_step;
                offset = end;
                if cursor_y > f64::from(geom.height_px) - 12.0 {
                    break 'outer;
                }
            }
        }
    }

    canvas
}

fn rasterize_page_to_png(
    doc: &Document,
    page_id: ObjectId,
    geom: &PageRasterGeometry,
    plain_text: &str,
) -> Option<Vec<u8>> {
    let canvas = rasterize_page_to_rgba(doc, page_id, geom, plain_text);
    encode_raw_pixels_to_png(canvas.width, canvas.height, 4, &canvas.pixels)
}

fn render_loaded_page_fallback(
    loaded: &LoadedPdf,
    page_index: usize,
    page_number: u32,
    page_id: ObjectId,
    effective_dpi: u32,
) -> CoreResult<RenderedPdfPage> {
    let (media_box, rotation) = resolve_page_box_and_rotation(&loaded.doc, page_id);
    let (width_pt, height_pt) = resolve_page_dimensions(media_box, rotation);
    let (width_px, height_px) = compute_proportional_canvas_px(width_pt, height_pt, effective_dpi);

    let image_count = collect_page_images(&loaded.doc, page_id).len();
    let plain_text = extract_page_plain_text(&loaded.doc, page_number, page_id);
    let has_text_layer = plain_text.chars().any(|c| !c.is_whitespace());
    let text_preview: String = plain_text.chars().take(400).collect();

    let geom = PageRasterGeometry {
        media_box,
        rotation,
        width_pt,
        height_pt,
        width_px,
        height_px,
    };
    let png_bytes =
        rasterize_page_to_png(&loaded.doc, page_id, &geom, &plain_text).ok_or_else(|| {
            CoreError::Internal(
                "内置 PDF 光栅化编码 PNG 失败 / Built-in PDF fallback rasterizer failed to encode PNG"
                    .into(),
            )
        })?;
    let content_sha256 = sha256_hex(&png_bytes);
    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);

    Ok(RenderedPdfPage {
        page_index,
        page_number,
        width_px,
        height_px,
        width_pt,
        height_pt,
        dpi: effective_dpi,
        mime_type: "image/png".into(),
        data_url: format!("data:image/png;base64,{b64}"),
        backend: PdfRenderBackend::BuiltinVectorFallback,
        renderer: PdfRenderBackend::BuiltinVectorFallback
            .as_renderer_name()
            .to_string(),
        has_text_layer,
        image_count,
        text_preview,
        content_sha256,
    })
}

/// Renders a single PDF page (0-based `page_index`) directly with the built-in zero-dependency
/// pure-Rust RGBA rasterizer, returning a crisp base64 PNG data URL with
/// `renderer: "builtin-vector-fallback"`.
pub fn render_pdf_page_fallback_png(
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
    render_loaded_page_fallback(&loaded, page_index, page_number, page_id, effective_dpi)
}

/// Renders a single PDF page (0-based `page_index`) into a base64 PNG data URL.
/// Uses `pdftoppm`, `mutool`, `gs`, or macOS Quick Look when available and falls back to the
/// built-in pure-Rust RGBA page rasterizer so visual comparison is always available offline.
pub fn render_pdf_page_png(
    path: &Path,
    page_index: usize,
    dpi: u32,
    password: Option<&str>,
) -> CoreResult<RenderedPdfPage> {
    render_pdf_page_png_with_renderer(path, page_index, dpi, password, None)
}

/// Renders a single PDF page (0-based `page_index`) into a base64 PNG data URL, optionally
/// preferring a user-configured external PDF renderer binary (`pdftoppm` / `mutool` / `gs`).
pub fn render_pdf_page_png_with_renderer(
    path: &Path,
    page_index: usize,
    dpi: u32,
    password: Option<&str>,
    custom_renderer_path: Option<&str>,
) -> CoreResult<RenderedPdfPage> {
    // Reject unsafe traversal / NUL bytes in custom renderer path immediately.
    let validated_custom = match custom_renderer_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            validate_path(Path::new(raw.trim_matches('"')))?;
            validate_custom_pdf_renderer(raw).ok()
        }
        None => None,
    };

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
    let (default_w_px, default_h_px) =
        compute_proportional_canvas_px(width_pt, height_pt, effective_dpi);

    let image_count = collect_page_images(&loaded.doc, page_id).len();
    let plain_text = extract_page_plain_text(&loaded.doc, page_number, page_id);
    let has_text_layer = plain_text.chars().any(|c| !c.is_whitespace());
    let text_preview: String = plain_text.chars().take(400).collect();

    // Try configured custom or system external rasterizers inside an auto-cleaned temporary dir.
    if let Ok(temp_dir) = TempDirGuard::new("pdf-render") {
        let input_pdf: PathBuf = if let Some(ref dec_bytes) = loaded.decrypted_bytes {
            let dec_path = temp_dir.path().join("decrypted.pdf");
            let _ = std::fs::write(&dec_path, dec_bytes);
            dec_path
        } else {
            path.to_path_buf()
        };

        let mut rendered_external: Option<(PdfRenderBackend, String, PathBuf)> =
            validated_custom.as_deref().and_then(|bin| {
                render_via_custom_renderer(
                    bin,
                    &input_pdf,
                    page_number,
                    effective_dpi,
                    temp_dir.path(),
                )
            });

        if rendered_external.is_none() {
            rendered_external =
                render_via_pdftoppm(&input_pdf, page_number, effective_dpi, temp_dir.path())
                    .map(|p| {
                        (
                            PdfRenderBackend::Pdftoppm,
                            PdfRenderBackend::Pdftoppm.as_renderer_name().to_string(),
                            p,
                        )
                    })
                    .or_else(|| {
                        render_via_mutool(&input_pdf, page_number, effective_dpi, temp_dir.path())
                            .map(|p| {
                                (
                                    PdfRenderBackend::Mutool,
                                    PdfRenderBackend::Mutool.as_renderer_name().to_string(),
                                    p,
                                )
                            })
                    })
                    .or_else(|| {
                        render_via_gs(&input_pdf, page_number, effective_dpi, temp_dir.path()).map(
                            |p| {
                                (
                                    PdfRenderBackend::Ghostscript,
                                    PdfRenderBackend::Ghostscript.as_renderer_name().to_string(),
                                    p,
                                )
                            },
                        )
                    });
        }

        #[cfg(target_os = "macos")]
        if rendered_external.is_none() {
            rendered_external = render_via_macos_qlmanage(
                &loaded.doc,
                page_number,
                default_w_px.max(default_h_px),
                temp_dir.path(),
            )
            .map(|p| {
                (
                    PdfRenderBackend::MacOsQuickLook,
                    PdfRenderBackend::MacOsQuickLook
                        .as_renderer_name()
                        .to_string(),
                    p,
                )
            });
        }

        if let Some((backend, renderer, png_path)) = rendered_external {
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
                        renderer,
                        has_text_layer,
                        image_count,
                        text_preview,
                        content_sha256,
                    });
                }
            }
        }
    }

    // Built-in deterministic pure-Rust RGBA page rasterizer fallback.
    render_loaded_page_fallback(&loaded, page_index, page_number, page_id, effective_dpi)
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
    compare_pdf_pages_visual_with_renderer(left, right, page_index, dpi, left_pw, right_pw, None)
}

/// Renders and visually compares the specified 0-based `page_index` of two PDF documents,
/// optionally preferring a custom external PDF renderer binary (`pdftoppm` / `mutool` / `gs`).
pub fn compare_pdf_pages_visual_with_renderer(
    left: &Path,
    right: &Path,
    page_index: usize,
    dpi: u32,
    left_pw: Option<&str>,
    right_pw: Option<&str>,
    custom_renderer_path: Option<&str>,
) -> CoreResult<PdfPageVisualDiff> {
    let left_info = inspect_pdf_pages(left, left_pw)?;
    let right_info = inspect_pdf_pages(right, right_pw)?;

    let left_rendered = if page_index < left_info.page_count {
        Some(render_pdf_page_png_with_renderer(
            left,
            page_index,
            dpi,
            left_pw,
            custom_renderer_path,
        )?)
    } else {
        None
    };
    let right_rendered = if page_index < right_info.page_count {
        Some(render_pdf_page_png_with_renderer(
            right,
            page_index,
            dpi,
            right_pw,
            custom_renderer_path,
        )?)
    } else {
        None
    };

    let renderer = match (&left_rendered, &right_rendered) {
        (Some(l), Some(r)) => {
            if l.renderer == r.renderer {
                l.renderer.clone()
            } else {
                format!("{}/{}", l.renderer, r.renderer)
            }
        }
        (Some(l), None) => l.renderer.clone(),
        (None, Some(r)) => r.renderer.clone(),
        (None, None) => PdfRenderBackend::BuiltinVectorFallback
            .as_renderer_name()
            .to_string(),
    };

    let (
        dimensions_match,
        visual_identical,
        text_identical,
        text_change_ratio,
        left_text,
        right_text,
        summary,
    ) = match (&left_rendered, &right_rendered) {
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
        renderer,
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

    fn build_vector_and_image_pdf(
        media_box: [i64; 4],
        stream_body: &str,
        rgb_image: Option<(i64, i64, Vec<u8>)>,
    ) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();

        let mut font_dict = Dictionary::new();
        font_dict.set("Type", "Font");
        font_dict.set("Subtype", "Type1");
        font_dict.set("BaseFont", "Helvetica");
        let font_id = doc.add_object(font_dict);

        let mut res_dict = Dictionary::new();
        let mut font_res = Dictionary::new();
        font_res.set("F1", font_id);
        res_dict.set("Font", font_res);

        if let Some((iw, ih, pixels)) = rgb_image {
            let mut img_dict = Dictionary::new();
            img_dict.set("Type", "XObject");
            img_dict.set("Subtype", "Image");
            img_dict.set("Width", iw);
            img_dict.set("Height", ih);
            img_dict.set("ColorSpace", "DeviceRGB");
            img_dict.set("BitsPerComponent", 8);
            let iid = doc.add_object(lopdf::Stream::new(img_dict, pixels));
            let mut xobj_res = Dictionary::new();
            xobj_res.set("Im0", iid);
            res_dict.set("XObject", xobj_res);
        }

        let content_id = doc.add_object(lopdf::Stream::new(
            Dictionary::new(),
            stream_body.as_bytes().to_vec(),
        ));
        let mut page_dict = Dictionary::new();
        page_dict.set("Type", "Page");
        page_dict.set("Parent", pages_id);
        page_dict.set(
            "MediaBox",
            vec![
                media_box[0].into(),
                media_box[1].into(),
                media_box[2].into(),
                media_box[3].into(),
            ],
        );
        page_dict.set("Contents", content_id);
        page_dict.set("Resources", res_dict);
        let p1 = doc.add_object(page_dict);

        let mut pages_dict = Dictionary::new();
        pages_dict.set("Type", "Pages");
        pages_dict.set("Kids", vec![p1.into()]);
        pages_dict.set("Count", 1);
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
    fn rle_zlib_encoder_roundtrips_via_real_flate_decoder() {
        let mut sample = Vec::new();
        sample.extend_from_slice(&[0u8; 600]);
        sample.extend_from_slice(b"Hello ClearDiff PDF fallback 12345!");
        sample.extend_from_slice(&[255u8; 300]);
        for i in 0u8..=255 {
            sample.push(i);
            if i % 17 == 0 {
                sample.extend_from_slice(&[i; 9]);
            }
        }
        let compressed = encode_rle_zlib(&sample);
        assert!(compressed.len() < sample.len());

        let mut dict = Dictionary::new();
        dict.set("Filter", "FlateDecode");
        let stream = lopdf::Stream::new(dict, compressed);
        let decompressed = stream.decompressed_content().unwrap();
        assert_eq!(decompressed, sample);
    }

    #[test]
    fn inspects_renders_and_compares_pdf_pages_with_embedded_images() {
        let tmp = TempDirGuard::new("pdf-render-test").unwrap();
        let left_path = tmp.path().join("left.pdf");
        let right_path = tmp.path().join("right.pdf");
        std::fs::write(
            &left_path,
            build_two_page_pdf("Contract Alpha", "Page Two", true),
        )
        .unwrap();
        std::fs::write(
            &right_path,
            build_two_page_pdf("Contract Beta", "Page Two", true),
        )
        .unwrap();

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
        assert_eq!(rendered.mime_type, "image/png");
        assert!(rendered.data_url.starts_with("data:image/png;base64,"));
        assert!(!rendered.renderer.is_empty());
        assert!(!rendered.content_sha256.is_empty());

        let diff_p0 =
            compare_pdf_pages_visual(&left_path, &right_path, 0, 144, None, None).unwrap();
        assert!(diff_p0.dimensions_match);
        assert!(!diff_p0.visual_identical);
        assert!(!diff_p0.text_identical);
        assert!(diff_p0.text_change_ratio > 0.0);
        assert!(!diff_p0.renderer.is_empty());

        let diff_p1 =
            compare_pdf_pages_visual(&left_path, &right_path, 1, 144, None, None).unwrap();
        assert!(diff_p1.dimensions_match);
        assert!(diff_p1.text_identical);
        assert!(diff_p1.text_change_ratio.abs() < 1e-9);

        // Built-in PNG encoder produces a valid PNG header for RGB and RGBA buffers.
        let png_rgb = encode_raw_pixels_to_png(2, 2, 3, &[255; 12]).unwrap();
        assert_eq!(read_png_dimensions(&png_rgb), Some((2, 2)));
        let png_rgba = encode_raw_pixels_to_png(4, 3, 4, &[255; 48]).unwrap();
        assert_eq!(read_png_dimensions(&png_rgba), Some((4, 3)));
    }

    #[test]
    fn builtin_fallback_rasterizes_mediabox_vectors_images_and_text_deterministically() {
        let tmp = TempDirGuard::new("pdf-fallback-rgba-test").unwrap();
        let left_path = tmp.path().join("vec-left.pdf");
        let right_path = tmp.path().join("vec-right.pdf");
        let tall_path = tmp.path().join("tall.pdf");

        // Red filled rect + blue stroked line + embedded green 2x2 image + text.
        let left_stream = "\
            1 0 0 rg 20 120 80 40 re f\n\
            0 0 1 RG 2 w 10 20 m 180 20 l S\n\
            q 40 0 0 40 130 120 cm /Im0 Do Q\n\
            0 0 0 rg BT /F1 14 Tf 20 80 Td (Invoice #1001) Tj ET\n";
        let right_stream = "\
            1 0 0 rg 20 120 80 40 re f\n\
            0 0 1 RG 2 w 10 20 m 180 20 l S\n\
            q 40 0 0 40 130 120 cm /Im0 Do Q\n\
            0 0 0 rg BT /F1 14 Tf 20 80 Td (Invoice #1002) Tj ET\n";
        let green_img = vec![0, 200, 0, 0, 200, 0, 0, 200, 0, 0, 200, 0];

        std::fs::write(
            &left_path,
            build_vector_and_image_pdf([0, 0, 200, 200], left_stream, Some((2, 2, green_img.clone()))),
        )
        .unwrap();
        std::fs::write(
            &right_path,
            build_vector_and_image_pdf([0, 0, 200, 200], right_stream, Some((2, 2, green_img))),
        )
        .unwrap();

        let page_l = render_pdf_page_fallback_png(&left_path, 0, 72, None).unwrap();
        let page_l2 = render_pdf_page_fallback_png(&left_path, 0, 72, None).unwrap();
        let page_r = render_pdf_page_fallback_png(&right_path, 0, 72, None).unwrap();

        assert_eq!(page_l.backend, PdfRenderBackend::BuiltinVectorFallback);
        assert_eq!(page_l.renderer, "builtin-vector-fallback");
        assert_eq!(page_l.mime_type, "image/png");
        assert!(page_l.data_url.starts_with("data:image/png;base64,"));
        assert_eq!(page_l.width_px, 200);
        assert_eq!(page_l.height_px, 200);
        // 100% deterministic across runs.
        assert_eq!(page_l.content_sha256, page_l2.content_sha256);
        // Changing a single text character produces a crisp distinct PNG digest.
        assert_ne!(page_l.content_sha256, page_r.content_sha256);

        // Verify actual RGBA canvas pixels contain red rect, blue line, green image, and dark text!
        let loaded = load_pdf_document(&std::fs::read(&left_path).unwrap(), None).unwrap();
        let page_id = *loaded.doc.get_pages().get(&1).unwrap();
        let geom = PageRasterGeometry {
            media_box: [0.0, 0.0, 200.0, 200.0],
            rotation: 0,
            width_pt: 200.0,
            height_pt: 200.0,
            width_px: 200,
            height_px: 200,
        };
        let canvas = rasterize_page_to_rgba(&loaded.doc, page_id, &geom, "Invoice #1001");
        // Center of red rect (PDF y=120..160 -> canvas y=40..80, x=20..100).
        let red_idx = (60 * 200 + 60) * 4;
        assert_eq!(canvas.pixels[red_idx], 255);
        assert_eq!(canvas.pixels[red_idx + 1], 0);
        assert_eq!(canvas.pixels[red_idx + 2], 0);
        // Center of green embedded image (PDF y=120..160 -> canvas y=40..80, x=130..170).
        let green_idx = (60 * 200 + 150) * 4;
        assert_eq!(canvas.pixels[green_idx], 0);
        assert_eq!(canvas.pixels[green_idx + 1], 200);
        assert_eq!(canvas.pixels[green_idx + 2], 0);
        // Blue horizontal stroke (PDF y=20 -> canvas y=180, x=90).
        let blue_idx = (180 * 200 + 90) * 4;
        assert_eq!(canvas.pixels[blue_idx], 0);
        assert_eq!(canvas.pixels[blue_idx + 1], 0);
        assert_eq!(canvas.pixels[blue_idx + 2], 255);

        // High-DPI large page clamps safely <= 2400px while preserving aspect ratio (1:2).
        std::fs::write(
            &tall_path,
            build_vector_and_image_pdf([0, 0, 500, 1000], "BT /F1 12 Tf 20 900 Td (Tall) Tj ET", None),
        )
        .unwrap();
        let tall_page = render_pdf_page_fallback_png(&tall_path, 0, 300, None).unwrap();
        assert_eq!(tall_page.height_px, MAX_FALLBACK_CANVAS_PX);
        assert_eq!(tall_page.width_px, MAX_FALLBACK_CANVAS_PX / 2);
    }

    #[test]
    fn unicode_and_cjk_glyph_boxes_produce_distinct_pixels() {
        let mut c1 = RgbaCanvas::new_white(120, 40);
        let mut c2 = RgbaCanvas::new_white(120, 40);
        c1.draw_text(8.0, 28.0, 16.0, "合同甲方", [15, 23, 42, 255]);
        c2.draw_text(8.0, 28.0, 16.0, "合同乙方", [15, 23, 42, 255]);
        assert_ne!(c1.pixels, c2.pixels);
        // Both canvases actually drew dark ink pixels on the white background.
        assert!(c1.pixels.iter().any(|&b| b < 100));
        assert!(c2.pixels.iter().any(|&b| b < 100));
    }

    #[test]
    fn validates_custom_pdf_renderer_paths_strictly() {
        assert!(validate_custom_pdf_renderer("").is_err());
        assert!(validate_custom_pdf_renderer("../pdftoppm").is_err());
        assert!(validate_custom_pdf_renderer("/nonexistent/pdftoppm").is_err());

        let tmp = TempDirGuard::new("pdf-custom-bin-test").unwrap();
        // Directory rejected.
        assert!(validate_custom_pdf_renderer(&tmp.path().to_string_lossy()).is_err());

        // Unrecognized binary name rejected for command safety.
        let unknown = tmp.path().join("arbitrary_tool.exe");
        std::fs::write(&unknown, b"stub").unwrap();
        assert!(validate_custom_pdf_renderer(&unknown.to_string_lossy()).is_err());

        // Recognized pdftoppm / mutool / gswin64c files accepted.
        for name in ["pdftoppm.exe", "mutool", "gswin64c.exe", "gs"] {
            let bin = tmp.path().join(name);
            std::fs::write(&bin, b"stub").unwrap();
            assert_eq!(
                validate_custom_pdf_renderer(&bin.to_string_lossy()).unwrap(),
                bin
            );
        }

        // Passing traversal path to render_pdf_page_png_with_renderer is rejected.
        let sample_pdf = tmp.path().join("sample.pdf");
        std::fs::write(&sample_pdf, build_two_page_pdf("A", "B", false)).unwrap();
        assert!(
            render_pdf_page_png_with_renderer(&sample_pdf, 0, 72, None, Some("../pdftoppm"))
                .is_err()
        );

        // Nonexistent custom renderer falls back cleanly and produces a valid PNG.
        let fallback_res = render_pdf_page_png_with_renderer(
            &sample_pdf,
            0,
            72,
            None,
            Some("Z:/nonexistent_dir_xyz/pdftoppm.exe"),
        )
        .unwrap();
        assert_eq!(fallback_res.mime_type, "image/png");
        assert!(!fallback_res.renderer.is_empty());
    }

    #[test]
    fn fallback_handles_cropbox_rotation_unplaced_xobject_and_pure_text_visual_diff() {
        let tmp = TempDirGuard::new("pdf-edge-test").unwrap();

        // Pure-text synthetic PDF comparison (identical vs changed) is 100% deterministic.
        let text_a = tmp.path().join("pure-a.pdf");
        let text_a_copy = tmp.path().join("pure-a-copy.pdf");
        let text_b = tmp.path().join("pure-b.pdf");
        std::fs::write(&text_a, build_two_page_pdf("Release v1.10.0", "Footer", false)).unwrap();
        std::fs::write(
            &text_a_copy,
            build_two_page_pdf("Release v1.10.0", "Footer", false),
        )
        .unwrap();
        std::fs::write(&text_b, build_two_page_pdf("Release v1.11.0", "Footer", false)).unwrap();

        let same_diff = compare_pdf_pages_visual(&text_a, &text_a_copy, 0, 72, None, None).unwrap();
        assert!(same_diff.visual_identical);
        assert!(same_diff.text_identical);
        assert!(!same_diff.renderer.is_empty());

        let diff = compare_pdf_pages_visual(&text_a, &text_b, 0, 72, None, None).unwrap();
        assert!(!diff.visual_identical);
        assert!(!diff.text_identical);

        // Page with /CropBox smaller than /MediaBox, 90-degree /Rotate, and an embedded XObject
        // without an explicit `Do` command (rendered via proportional fallback slot).
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut img_dict = Dictionary::new();
        img_dict.set("Type", "XObject");
        img_dict.set("Subtype", "Image");
        img_dict.set("Width", 2);
        img_dict.set("Height", 2);
        img_dict.set("ColorSpace", "DeviceGray");
        img_dict.set("BitsPerComponent", 8);
        let iid = doc.add_object(lopdf::Stream::new(img_dict, vec![40, 80, 120, 160]));
        let mut xobj_res = Dictionary::new();
        xobj_res.set("Im0", iid);
        let mut res_dict = Dictionary::new();
        res_dict.set("XObject", xobj_res);
        let content_id = doc.add_object(lopdf::Stream::new(Dictionary::new(), Vec::new()));

        let mut page_dict = Dictionary::new();
        page_dict.set("Type", "Page");
        page_dict.set("Parent", pages_id);
        page_dict.set("MediaBox", vec![0.into(), 0.into(), 600.into(), 800.into()]);
        page_dict.set("CropBox", vec![0.into(), 0.into(), 100.into(), 200.into()]);
        page_dict.set("Rotate", 90);
        page_dict.set("Contents", content_id);
        page_dict.set("Resources", res_dict);
        let p1 = doc.add_object(page_dict);

        let mut pages_dict = Dictionary::new();
        pages_dict.set("Type", "Pages");
        pages_dict.set("Kids", vec![p1.into()]);
        pages_dict.set("Count", 1);
        doc.objects.insert(pages_id, Object::Dictionary(pages_dict));
        let mut catalog = Dictionary::new();
        catalog.set("Type", "Catalog");
        catalog.set("Pages", pages_id);
        let catalog_id = doc.add_object(catalog);
        doc.trailer.set("Root", catalog_id);

        let crop_path = tmp.path().join("crop-rot.pdf");
        let mut buf = Vec::new();
        doc.save_to(&mut buf).unwrap();
        std::fs::write(&crop_path, buf).unwrap();

        let rendered = render_pdf_page_fallback_png(&crop_path, 0, 72, None).unwrap();
        // CropBox 100x200 rotated 90 degrees -> 200x100 at 72 DPI.
        assert_eq!(rendered.width_px, 200);
        assert_eq!(rendered.height_px, 100);
        assert_eq!(rendered.image_count, 1);
        assert_eq!(rendered.renderer, "builtin-vector-fallback");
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
