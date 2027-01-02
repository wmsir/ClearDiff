//! Visual page preview renderer and page-by-page pixel diff comparator for Office
//! and fixed-layout documents (`.docx`, `.doc`, `.pptx`, `.ppt`, `.xlsx`, `.ofd`, `.epub`, `.odt`, `.odp`, `.rtf`).
//!
//! When LibreOffice (`soffice`) is installed locally, Office formats are converted headlessly
//! inside an isolated temporary profile with a strict 20s timeout and rasterized via the PDF
//! page renderer (`renderer: "libreoffice-pdf"`). Whenever LibreOffice is absent or conversion
//! fails, rendering falls back seamlessly to the built-in zero-dependency RGBA visual page card
//! (`renderer: "builtin-office-card"`).

use std::ffi::OsStr;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use crate::document::{
    document_format_of_path, extract_document_bytes_with_options, extract_pptx_slide_texts,
    DocumentExtractOptions,
};
use crate::ocr::{run_command_with_timeout, TempDirGuard};
use crate::pdf_render::{
    encode_raw_pixels_to_png, inspect_pdf_pages, render_pdf_page_png, RgbaCanvas,
};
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
const OFFICE_RENDERER_ID: &str = "builtin-office-card";
const LIBREOFFICE_PDF_RENDERER_ID: &str = "libreoffice-pdf";
const LIBREOFFICE_TIMEOUT_SECS: u64 = 20;
const LIBREOFFICE_DEFAULT_DPI: u32 = 144;
const MAX_LIBREOFFICE_STDIO_BYTES: usize = 512 * 1024;
const MAX_PNG_DECODE_PIXELS: usize = 4096 * 4096;
const MAX_XLSX_PREVIEW_ROWS: usize = 600;
const MAX_XLSX_XML_BYTES: u64 = 16 * 1024 * 1024;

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
        "docx" | "doc" | "pptx" | "ppt" | "xlsx" | "ofd" | "epub" | "odt" | "odp" | "rtf"
    )
}

fn is_libreoffice_convertible_format(fmt: &str) -> bool {
    matches!(
        fmt,
        "docx" | "doc" | "pptx" | "ppt" | "xlsx" | "odt" | "odp" | "rtf"
    )
}

fn office_render_format_of_path(path: &Path) -> Option<&'static str> {
    if let Some(fmt) = document_format_of_path(path) {
        if is_supported_office_format(fmt) {
            return Some(fmt);
        }
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "xlsx" | "xlsm" => Some("xlsx"),
        _ => None,
    }
}

fn default_libreoffice_install_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    #[cfg(target_os = "windows")]
    {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = std::env::var_os(var) {
                if !base.is_empty() {
                    paths.push(
                        PathBuf::from(base)
                            .join("LibreOffice")
                            .join("program")
                            .join("soffice.exe"),
                    );
                }
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            if !local.is_empty() {
                paths.push(
                    PathBuf::from(local)
                        .join("Programs")
                        .join("LibreOffice")
                        .join("program")
                        .join("soffice.exe"),
                );
            }
        }
        paths.push(PathBuf::from(
            r"C:\Program Files\LibreOffice\program\soffice.exe",
        ));
        paths.push(PathBuf::from(
            r"C:\Program Files (x86)\LibreOffice\program\soffice.exe",
        ));
    }
    #[cfg(target_os = "macos")]
    {
        paths.push(PathBuf::from(
            "/Applications/LibreOffice.app/Contents/MacOS/soffice",
        ));
        if let Some(home) = std::env::var_os("HOME") {
            if !home.is_empty() {
                paths.push(
                    PathBuf::from(home)
                        .join("Applications")
                        .join("LibreOffice.app")
                        .join("Contents")
                        .join("MacOS")
                        .join("soffice"),
                );
            }
        }
        paths.push(PathBuf::from("/opt/homebrew/bin/soffice"));
        paths.push(PathBuf::from("/opt/homebrew/bin/libreoffice"));
        paths.push(PathBuf::from("/usr/local/bin/soffice"));
        paths.push(PathBuf::from("/usr/local/bin/libreoffice"));
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        paths.push(PathBuf::from("/usr/bin/soffice"));
        paths.push(PathBuf::from("/usr/bin/libreoffice"));
        paths.push(PathBuf::from("/usr/local/bin/soffice"));
        paths.push(PathBuf::from("/usr/local/bin/libreoffice"));
        paths.push(PathBuf::from("/snap/bin/libreoffice"));
        paths.push(PathBuf::from("/opt/libreoffice/program/soffice"));
        paths.push(PathBuf::from(
            "/var/lib/flatpak/exports/bin/org.libreoffice.LibreOffice",
        ));
    }
    paths
}

fn detect_libreoffice_binary_in(
    path_env: Option<&OsStr>,
    extra_candidates: &[PathBuf],
) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    const NAMES: &[&str] = &[
        "soffice.exe",
        "soffice.com",
        "libreoffice.exe",
        "soffice",
        "libreoffice",
    ];
    #[cfg(not(target_os = "windows"))]
    const NAMES: &[&str] = &["soffice", "libreoffice"];

    if let Some(raw_path) = path_env {
        // Bound PATH directory scanning to prevent pathological env lists.
        for dir in std::env::split_paths(raw_path).take(256) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            for name in NAMES {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    for candidate in extra_candidates.iter().take(32) {
        if candidate.is_file() {
            return Some(candidate.clone());
        }
    }
    None
}

/// Detects an installed LibreOffice headless binary (`soffice` / `libreoffice`) by checking
/// `PATH` and platform-standard installation directories without invoking any shell.
pub fn detect_libreoffice_binary() -> Option<PathBuf> {
    let path_env = std::env::var_os("PATH");
    let extras = default_libreoffice_install_paths();
    detect_libreoffice_binary_in(path_env.as_deref(), &extras)
}

fn path_to_file_uri(path: &Path) -> String {
    let raw = clean_display_path(path).replace('\\', "/");
    let mut encoded = String::with_capacity(raw.len() + 16);
    if raw.starts_with("//") {
        encoded.push_str("file:");
    } else if raw.starts_with('/') {
        encoded.push_str("file://");
    } else {
        encoded.push_str("file:///");
    }
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'~'
            | b'/'
            | b':' => encoded.push(b as char),
            _ => {
                use std::fmt::Write as _;
                let _ = write!(&mut encoded, "%{b:02X}");
            }
        }
    }
    encoded
}

fn convert_office_to_pdf_via_libreoffice(
    soffice_bin: &Path,
    input_path: &Path,
    work_dir: &Path,
) -> Option<PathBuf> {
    let profile_dir = work_dir.join("profile");
    let out_dir = work_dir.join("out");
    std::fs::create_dir_all(&profile_dir).ok()?;
    std::fs::create_dir_all(&out_dir).ok()?;

    // Ensure the input file path is absolute so filenames starting with '-' are never parsed as flags.
    let abs_input = if input_path.is_absolute() {
        input_path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(input_path))
            .unwrap_or_else(|_| input_path.to_path_buf())
    };
    let user_inst = format!("-env:UserInstallation={}", path_to_file_uri(&profile_dir));

    let mut cmd = Command::new(soffice_bin);
    cmd.arg(user_inst)
        .arg("--headless")
        .arg("--norestore")
        .arg("--nofirststartwizard")
        .arg("--convert-to")
        .arg("pdf")
        .arg("--outdir")
        .arg(&out_dir)
        .arg(&abs_input);

    let output = run_command_with_timeout(
        cmd,
        None,
        Duration::from_secs(LIBREOFFICE_TIMEOUT_SECS),
        MAX_LIBREOFFICE_STDIO_BYTES,
    )
    .ok()?;
    if !output.success {
        return None;
    }

    if let Some(stem) = abs_input.file_stem() {
        let mut expected = out_dir.join(stem);
        expected.set_extension("pdf");
        if expected.is_file() {
            let len = std::fs::metadata(&expected).ok()?.len();
            if len > 0 && len <= MAX_OFFICE_RENDER_FILE_BYTES {
                return Some(expected);
            }
        }
    }

    // Fallback scan inside the isolated output directory for the generated PDF.
    let entries = std::fs::read_dir(&out_dir).ok()?;
    for entry in entries.flatten().take(32) {
        let candidate = entry.path();
        if candidate.is_file()
            && candidate
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            let len = std::fs::metadata(&candidate).ok()?.len();
            if len > 0 && len <= MAX_OFFICE_RENDER_FILE_BYTES {
                return Some(candidate);
            }
        }
    }
    None
}

fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let a = i32::from(a);
    let b = i32::from(b);
    let c = i32::from(c);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

/// Decodes a standard 8-bit non-interlaced PNG image into an `RgbaCanvas` using the workspace's
/// built-in zlib decompressor so LibreOffice-rendered PDF PNGs produce exact pixel diff overlays.
fn decode_png_to_rgba_canvas(bytes: &[u8]) -> Option<RgbaCanvas> {
    const PNG_SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if bytes.len() < 33 || bytes[0..8] != PNG_SIG {
        return None;
    }

    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut color_type = 0u8;
    let mut saw_ihdr = false;
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();

    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([
            bytes[pos],
            bytes[pos + 1],
            bytes[pos + 2],
            bytes[pos + 3],
        ]) as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start.checked_add(len)?;
        let next_pos = data_end.checked_add(4)?;
        if next_pos > bytes.len() {
            return None;
        }
        let data = &bytes[data_start..data_end];
        match chunk_type {
            b"IHDR" => {
                if len < 13 {
                    return None;
                }
                width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
                let bit_depth = data[8];
                color_type = data[9];
                let compression = data[10];
                let filter = data[11];
                let interlace = data[12];
                if width == 0
                    || height == 0
                    || bit_depth != 8
                    || compression != 0
                    || filter != 0
                    || interlace != 0
                {
                    return None;
                }
                if (width as usize).checked_mul(height as usize)? > MAX_PNG_DECODE_PIXELS {
                    return None;
                }
                saw_ihdr = true;
            }
            b"PLTE" => {
                for &rgb in data.as_chunks::<3>().0 {
                    palette.push(rgb);
                }
            }
            b"tRNS" => {
                trns.extend_from_slice(data);
            }
            b"IDAT" => {
                if idat.len().saturating_add(len) > 32 * 1024 * 1024 {
                    return None;
                }
                idat.extend_from_slice(data);
            }
            b"IEND" => break,
            _ => {}
        }
        pos = next_pos;
    }

    if !saw_ihdr || idat.is_empty() {
        return None;
    }
    let bpp: usize = match color_type {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return None,
    };

    let mut dict = lopdf::Dictionary::new();
    dict.set("Filter", "FlateDecode");
    let stream = lopdf::Stream::new(dict, idat);
    let raw = stream.decompressed_content().ok()?;

    let row_bytes = (width as usize).checked_mul(bpp)?;
    let stride = row_bytes.checked_add(1)?;
    let expected = stride.checked_mul(height as usize)?;
    if raw.len() < expected {
        return None;
    }

    let mut prev_row = vec![0u8; row_bytes];
    let mut cur_row = vec![0u8; row_bytes];
    let mut canvas = RgbaCanvas::new_white(width, height);

    for y in 0..height as usize {
        let src = &raw[y * stride..(y + 1) * stride];
        let filter_type = src[0];
        let line = &src[1..];
        for x in 0..row_bytes {
            let left = if x >= bpp { cur_row[x - bpp] } else { 0 };
            let up = prev_row[x];
            let up_left = if x >= bpp { prev_row[x - bpp] } else { 0 };
            cur_row[x] = match filter_type {
                0 => line[x],
                1 => line[x].wrapping_add(left),
                2 => line[x].wrapping_add(up),
                3 => line[x].wrapping_add(((u16::from(left) + u16::from(up)) / 2) as u8),
                4 => line[x].wrapping_add(paeth_predictor(left, up, up_left)),
                _ => return None,
            };
        }

        let row_out_base = y * (width as usize) * 4;
        for x in 0..width as usize {
            let dst = row_out_base + x * 4;
            let px = match color_type {
                0 => {
                    let g = cur_row[x];
                    [g, g, g, 255]
                }
                2 => [cur_row[x * 3], cur_row[x * 3 + 1], cur_row[x * 3 + 2], 255],
                3 => {
                    let idx = usize::from(cur_row[x]);
                    let [r, g, b] = palette.get(idx).copied().unwrap_or([255, 255, 255]);
                    let a = trns.get(idx).copied().unwrap_or(255);
                    [r, g, b, a]
                }
                4 => {
                    let g = cur_row[x * 2];
                    let a = cur_row[x * 2 + 1];
                    [g, g, g, a]
                }
                6 => [
                    cur_row[x * 4],
                    cur_row[x * 4 + 1],
                    cur_row[x * 4 + 2],
                    cur_row[x * 4 + 3],
                ],
                _ => return None,
            };
            canvas.pixels[dst..dst + 4].copy_from_slice(&px);
        }
        std::mem::swap(&mut prev_row, &mut cur_row);
    }

    Some(canvas)
}

fn decode_data_url_to_rgba_canvas(data_url: &str) -> Option<RgbaCanvas> {
    let b64 = data_url.strip_prefix("data:image/png;base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    decode_png_to_rgba_canvas(&bytes)
}

fn xml_unescape_basic(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let win = &rest.as_bytes()[..rest.len().min(12)];
        let Some(end) = win.iter().position(|&b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let decoded = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
            }
            _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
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

fn read_zip_entry_capped(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    name: &str,
    budget: &mut u64,
) -> Option<String> {
    let mut idx_match = None;
    for i in 0..archive.len() {
        if let Some(raw_name) = archive.name_for_index(i) {
            if raw_name.replace('\\', "/").eq_ignore_ascii_case(name) {
                idx_match = Some(i);
                break;
            }
        }
    }
    let idx = idx_match?;
    if *budget == 0 {
        return None;
    }
    let mut file = archive.by_index(idx).ok()?;
    let mut buf = Vec::new();
    file.by_ref().take((*budget).min(8 * 1024 * 1024)).read_to_end(&mut buf).ok()?;
    *budget = budget.saturating_sub(buf.len() as u64);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn extract_xlsx_shared_strings(xml: &str) -> Vec<String> {
    let mut strings = Vec::new();
    let mut rest = xml;
    while let Some(si_start) = rest.find("<si") {
        let after_si = &rest[si_start + 3..];
        let Some(gt) = after_si.find('>') else {
            break;
        };
        let body_start = &after_si[gt + 1..];
        let Some(si_end) = body_start.find("</si>") else {
            break;
        };
        let block = &body_start[..si_end];
        let mut cell_text = String::new();
        let mut cur = block;
        while let Some(t_pos) = cur.find("<t") {
            let after_t = &cur[t_pos + 2..];
            if !after_t.starts_with(['>', ' ', '\t', '\r', '\n']) {
                cur = after_t;
                continue;
            }
            let Some(t_gt) = after_t.find('>') else {
                break;
            };
            let inner = &after_t[t_gt + 1..];
            let Some(t_end) = inner.find("</t>") else {
                break;
            };
            cell_text.push_str(&xml_unescape_basic(&inner[..t_end]));
            cur = &inner[t_end + 4..];
        }
        strings.push(cell_text);
        rest = &body_start[si_end + 5..];
    }
    strings
}

fn extract_xlsx_sheet_rows(xml: &str, shared: &[String]) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut rest = xml;
    while let Some(row_pos) = rest.find("<row") {
        if lines.len() >= MAX_XLSX_PREVIEW_ROWS {
            break;
        }
        let after_row = &rest[row_pos + 4..];
        let Some(row_gt) = after_row.find('>') else {
            break;
        };
        let row_body = &after_row[row_gt + 1..];
        let Some(row_end) = row_body.find("</row>") else {
            break;
        };
        let row_slice = &row_body[..row_end];
        let mut cells: Vec<String> = Vec::new();
        let mut c_cur = row_slice;
        while let Some(c_pos) = c_cur.find("<c") {
            let after_c = &c_cur[c_pos + 2..];
            if !after_c.starts_with(['>', ' ', '\t', '\r', '\n']) {
                c_cur = after_c;
                continue;
            }
            let Some(c_gt) = after_c.find('>') else {
                break;
            };
            let tag_header = &after_c[..c_gt];
            let is_self_closing = tag_header.trim_end().ends_with('/');
            if is_self_closing {
                c_cur = &after_c[c_gt + 1..];
                continue;
            }
            let c_body = &after_c[c_gt + 1..];
            let Some(c_end) = c_body.find("</c>") else {
                break;
            };
            let inner = &c_body[..c_end];
            let cell_type = if tag_header.contains("t=\"s\"") || tag_header.contains("t='s'") {
                "s"
            } else if tag_header.contains("t=\"inlineStr\"") || tag_header.contains("t='inlineStr'")
            {
                "inlineStr"
            } else {
                ""
            };
            let value = if cell_type == "inlineStr" {
                if let Some(ts) = inner.find("<t") {
                    let after_ts = &inner[ts + 2..];
                    after_ts
                        .find('>')
                        .and_then(|g| {
                            let b = &after_ts[g + 1..];
                            b.find("</t>").map(|e| xml_unescape_basic(&b[..e]))
                        })
                        .unwrap_or_default()
                } else {
                    String::new()
                }
            } else if let Some(vs) = inner.find("<v>") {
                let after_v = &inner[vs + 3..];
                let raw_v = after_v
                    .find("</v>")
                    .map(|e| xml_unescape_basic(&after_v[..e]))
                    .unwrap_or_default();
                if cell_type == "s" {
                    raw_v
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| shared.get(i))
                        .cloned()
                        .unwrap_or(raw_v)
                } else {
                    raw_v
                }
            } else {
                String::new()
            };
            cells.push(value.replace(['\r', '\n', '\t'], " "));
            c_cur = &c_body[c_end + 4..];
        }
        if cells.iter().any(|c| !c.trim().is_empty()) {
            lines.push(cells.join("\t"));
        }
        rest = &row_body[row_end + 6..];
    }
    lines.join("\n")
}

fn extract_xlsx_sections_for_visual_card(raw: &[u8]) -> CoreResult<Vec<(Option<String>, String, bool)>> {
    let mut archive = ZipArchive::new(Cursor::new(raw)).map_err(|e| {
        CoreError::ParseError(format!(
            "无法读取电子表格压缩包 / Failed to read spreadsheet package: {e}"
        ))
    })?;
    let mut budget = MAX_XLSX_XML_BYTES;
    let shared = read_zip_entry_capped(&mut archive, "xl/sharedStrings.xml", &mut budget)
        .map(|xml| extract_xlsx_shared_strings(&xml))
        .unwrap_or_default();

    let mut sheet_names: Vec<(u32, String)> = Vec::new();
    for i in 0..archive.len() {
        let Some(raw_name) = archive.name_for_index(i) else {
            continue;
        };
        let norm = raw_name.replace('\\', "/");
        let lower = norm.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("xl/worksheets/sheet") {
            if let Some(num) = rest.strip_suffix(".xml") {
                if let Ok(idx) = num.parse::<u32>() {
                    sheet_names.push((idx, norm));
                }
            }
        }
    }
    sheet_names.sort_by_key(|(idx, _)| *idx);
    if sheet_names.is_empty() {
        return Err(CoreError::ParseError(
            "电子表格中缺少工作表内容 / Spreadsheet contains no worksheet entries".into(),
        ));
    }

    let mut sections = Vec::with_capacity(sheet_names.len());
    for (idx, path) in sheet_names.into_iter().take(64) {
        if let Some(xml) = read_zip_entry_capped(&mut archive, &path, &mut budget) {
            let text = extract_xlsx_sheet_rows(&xml, &shared);
            sections.push((Some(format!("Sheet {idx}")), text, false));
        }
    }
    if sections.is_empty() {
        sections.push((Some("Sheet 1".to_string()), String::new(), false));
    }
    Ok(sections)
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
    let fmt = office_render_format_of_path(path).ok_or_else(|| {
        CoreError::Unsupported(format!(
            "不支持的文档视觉预览格式 / Unsupported format for office visual preview: {}",
            clean_display_path(path)
        ))
    })?;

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
    } else if fmt == "xlsx" {
        extract_xlsx_sections_for_visual_card(&raw)?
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

fn validate_office_input_file(path: &Path) -> CoreResult<&'static str> {
    let fmt = office_render_format_of_path(path).ok_or_else(|| {
        CoreError::Unsupported(format!(
            "不支持的文档视觉预览格式 / Unsupported format for office visual preview: {}",
            clean_display_path(path)
        ))
    })?;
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
    Ok(fmt)
}

fn target_dpi_for_dimensions(width: u32, height: u32) -> u32 {
    if width == 0 && height == 0 {
        return LIBREOFFICE_DEFAULT_DPI;
    }
    let (w, _) = normalize_dimensions(width, height);
    ((f64::from(w) * 72.0 / 595.0).round() as u32).clamp(72, 240)
}

fn try_render_office_page_via_libreoffice(
    soffice_bin: &Path,
    resolved: &Path,
    page_index: usize,
    width: u32,
    height: u32,
) -> Option<CoreResult<OfficeVisualPageResult>> {
    let temp = TempDirGuard::new("office-lo").ok()?;
    let pdf_path = convert_office_to_pdf_via_libreoffice(soffice_bin, resolved, temp.path())?;
    let info = inspect_pdf_pages(&pdf_path, None).ok()?;
    if info.page_count == 0 {
        return None;
    }
    if page_index >= info.page_count {
        return Some(Err(CoreError::InvalidInput(format!(
            "文档页码越界：请求第 {} 页，共 {} 页 / Page {} out of range (total {})",
            page_index + 1,
            info.page_count,
            page_index + 1,
            info.page_count
        ))));
    }
    let dpi = target_dpi_for_dimensions(width, height);
    let rendered = render_pdf_page_png(&pdf_path, page_index, dpi, None).ok()?;
    Some(Ok(OfficeVisualPageResult {
        page_index,
        total_pages: info.page_count,
        width: rendered.width_px,
        height: rendered.height_px,
        data_url: rendered.data_url,
        renderer: LIBREOFFICE_PDF_RENDERER_ID.to_string(),
    }))
}

fn render_office_document_page_png_with_soffice(
    path: &str,
    page_index: usize,
    width: u32,
    height: u32,
    soffice_bin: Option<&Path>,
) -> CoreResult<OfficeVisualPageResult> {
    let resolved = resolve_user_path(path)?;
    let fmt = validate_office_input_file(&resolved)?;

    if is_libreoffice_convertible_format(fmt) {
        if let Some(bin) = soffice_bin {
            if let Some(result) =
                try_render_office_page_via_libreoffice(bin, &resolved, page_index, width, height)
            {
                return result;
            }
        }
    }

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

/// Renders a single visual page (`0`-based `page_index`) of an Office / OFD / EPUB document
/// into a crisp RGBA PNG returned as `data:image/png;base64,...`.
///
/// Prefers LibreOffice headless PDF conversion + PDF rasterization (`renderer: "libreoffice-pdf"`)
/// for Office formats when available, seamlessly falling back to the built-in zero-dependency
/// visual page card (`renderer: "builtin-office-card"`).
pub fn render_office_document_page_png(
    path: &str,
    page_index: usize,
    width: u32,
    height: u32,
) -> CoreResult<OfficeVisualPageResult> {
    let soffice = detect_libreoffice_binary();
    render_office_document_page_png_with_soffice(
        path,
        page_index,
        width,
        height,
        soffice.as_deref(),
    )
}

fn build_pixel_diff_overlay(
    left: &RgbaCanvas,
    right: &RgbaCanvas,
) -> (RgbaCanvas, u64, u64) {
    let w = left.width.max(right.width);
    let h = left.height.max(right.height);
    let mut overlay = RgbaCanvas::new_white(w, h);
    let total_pixels = u64::from(w).saturating_mul(u64::from(h));
    let mut mismatch_pixels = 0u64;

    let sample_rgb = |canvas: &RgbaCanvas, x: usize, y: usize| -> [u8; 3] {
        if x < canvas.width as usize && y < canvas.height as usize {
            let idx = (y * canvas.width as usize + x) * 4;
            [
                canvas.pixels[idx],
                canvas.pixels[idx + 1],
                canvas.pixels[idx + 2],
            ]
        } else {
            [255, 255, 255]
        }
    };

    for y in 0..h as usize {
        for x in 0..w as usize {
            let [lr, lg, lb] = sample_rgb(left, x, y);
            let [rr, rg, rb] = sample_rgb(right, x, y);
            let o_idx = (y * w as usize + x) * 4;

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

#[allow(clippy::too_many_arguments)]
fn format_visual_compare_summary(
    page_index: usize,
    left_present: bool,
    right_present: bool,
    left_total_pages: usize,
    right_total_pages: usize,
    visual_identical: bool,
    mismatch_pixels: u64,
    mismatch_percent: f64,
) -> String {
    match (left_present, right_present) {
        (true, true) if visual_identical => format!(
            "第 {} 页视觉渲染完全一致（差异像素 0.00%） / Page {} is visually identical (0.00% pixel diff)",
            page_index + 1,
            page_index + 1
        ),
        (true, true) => format!(
            "第 {} 页存在视觉差异（差异像素 {mismatch_pixels}，占比 {mismatch_percent:.2}%） / Page {} differs visually ({mismatch_pixels} px, {mismatch_percent:.2}%)",
            page_index + 1,
            page_index + 1
        ),
        (true, false) => format!(
            "右侧文档缺少第 {} 页（左 {left_total_pages} 页 / 右 {right_total_pages} 页） / Right document is missing page {}",
            page_index + 1,
            page_index + 1
        ),
        (false, true) => format!(
            "左侧文档缺少第 {} 页（左 {left_total_pages} 页 / 右 {right_total_pages} 页） / Left document is missing page {}",
            page_index + 1,
            page_index + 1
        ),
        (false, false) => unreachable!(),
    }
}

fn try_compare_office_pages_via_libreoffice(
    soffice_bin: &Path,
    left_resolved: &Path,
    right_resolved: &Path,
    page_index: usize,
) -> Option<CoreResult<OfficeVisualPageCompare>> {
    let temp = TempDirGuard::new("office-lo-cmp").ok()?;
    let left_work = temp.path().join("left");
    let right_work = temp.path().join("right");
    let left_pdf = convert_office_to_pdf_via_libreoffice(soffice_bin, left_resolved, &left_work)?;
    let right_pdf =
        convert_office_to_pdf_via_libreoffice(soffice_bin, right_resolved, &right_work)?;

    let left_info = inspect_pdf_pages(&left_pdf, None).ok()?;
    let right_info = inspect_pdf_pages(&right_pdf, None).ok()?;
    let left_total_pages = left_info.page_count;
    let right_total_pages = right_info.page_count;
    if left_total_pages == 0 || right_total_pages == 0 {
        return None;
    }

    if page_index >= left_total_pages && page_index >= right_total_pages {
        return Some(Err(CoreError::InvalidInput(format!(
            "请求的第 {} 页超出两侧文档页数范围（左 {left_total_pages} 页 / 右 {right_total_pages} 页） / Requested page {} is out of range for both documents",
            page_index + 1,
            page_index + 1
        ))));
    }

    let left_rendered = if page_index < left_total_pages {
        let r = render_pdf_page_png(&left_pdf, page_index, LIBREOFFICE_DEFAULT_DPI, None).ok()?;
        let canvas = decode_data_url_to_rgba_canvas(&r.data_url)?;
        let res = OfficeVisualPageResult {
            page_index,
            total_pages: left_total_pages,
            width: r.width_px,
            height: r.height_px,
            data_url: r.data_url,
            renderer: LIBREOFFICE_PDF_RENDERER_ID.to_string(),
        };
        Some((canvas, res))
    } else {
        None
    };

    let right_rendered = if page_index < right_total_pages {
        let r = render_pdf_page_png(&right_pdf, page_index, LIBREOFFICE_DEFAULT_DPI, None).ok()?;
        let canvas = decode_data_url_to_rgba_canvas(&r.data_url)?;
        let res = OfficeVisualPageResult {
            page_index,
            total_pages: right_total_pages,
            width: r.width_px,
            height: r.height_px,
            data_url: r.data_url,
            renderer: LIBREOFFICE_PDF_RENDERER_ID.to_string(),
        };
        Some((canvas, res))
    } else {
        None
    };

    let (width, height) = match (&left_rendered, &right_rendered) {
        (Some((lc, _)), Some((rc, _))) => (lc.width.max(rc.width), lc.height.max(rc.height)),
        (Some((lc, _)), None) => (lc.width, lc.height),
        (None, Some((rc, _))) => (rc.width, rc.height),
        (None, None) => unreachable!(),
    };

    let (left_canvas, left_result) = match left_rendered {
        Some((c, res)) => (c, Some(res)),
        None => (RgbaCanvas::new_white(width, height), None),
    };
    let (right_canvas, right_result) = match right_rendered {
        Some((c, res)) => (c, Some(res)),
        None => (RgbaCanvas::new_white(width, height), None),
    };

    let (overlay_canvas, mismatch_pixels, total_pixels) =
        build_pixel_diff_overlay(&left_canvas, &right_canvas);
    let diff_overlay_data_url = match encode_canvas_to_data_url(&overlay_canvas) {
        Ok(u) => u,
        Err(e) => return Some(Err(e)),
    };
    let mismatch_percent = if total_pixels == 0 {
        0.0
    } else {
        ((mismatch_pixels as f64) / (total_pixels as f64) * 100.0).clamp(0.0, 100.0)
    };
    let visual_identical =
        mismatch_pixels == 0 && left_result.is_some() && right_result.is_some();
    let summary = format_visual_compare_summary(
        page_index,
        left_result.is_some(),
        right_result.is_some(),
        left_total_pages,
        right_total_pages,
        visual_identical,
        mismatch_pixels,
        mismatch_percent,
    );

    Some(Ok(OfficeVisualPageCompare {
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
        renderer: LIBREOFFICE_PDF_RENDERER_ID.to_string(),
        summary,
    }))
}

fn compare_office_pages_visual_with_soffice(
    left_path: &str,
    right_path: &str,
    page_index: usize,
    soffice_bin: Option<&Path>,
) -> CoreResult<OfficeVisualPageCompare> {
    let left_resolved = resolve_user_path(left_path)?;
    let right_resolved = resolve_user_path(right_path)?;
    let left_fmt = validate_office_input_file(&left_resolved)?;
    let right_fmt = validate_office_input_file(&right_resolved)?;

    if is_libreoffice_convertible_format(left_fmt) && is_libreoffice_convertible_format(right_fmt) {
        if let Some(bin) = soffice_bin {
            if let Some(result) = try_compare_office_pages_via_libreoffice(
                bin,
                &left_resolved,
                &right_resolved,
                page_index,
            ) {
                return result;
            }
        }
    }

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

    let summary = format_visual_compare_summary(
        page_index,
        left_result.is_some(),
        right_result.is_some(),
        left_total_pages,
        right_total_pages,
        visual_identical,
        mismatch_pixels,
        mismatch_percent,
    );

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

/// Renders and visually compares the specified `0`-based `page_index` of two Office / OFD / EPUB
/// documents side-by-side, producing both rendered PNGs, a pixel diff overlay PNG, and the exact
/// pixel mismatch percentage.
pub fn compare_office_pages_visual(
    left_path: &str,
    right_path: &str,
    page_index: usize,
) -> CoreResult<OfficeVisualPageCompare> {
    let soffice = detect_libreoffice_binary();
    compare_office_pages_visual_with_soffice(left_path, right_path, page_index, soffice.as_deref())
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

        let p0 = render_office_document_page_png_with_soffice(
            docx_path.to_str().unwrap(),
            0,
            720,
            1020,
            None,
        )
        .unwrap();
        assert!(p0.total_pages >= 2, "expected pagination into >=2 pages");
        assert_eq!(p0.page_index, 0);
        assert_eq!(p0.width, 720);
        assert_eq!(p0.height, 1020);
        assert_eq!(p0.renderer, "builtin-office-card");
        let p0_png = decode_data_url_png(&p0.data_url);
        assert_eq!(png_dims(&p0_png), (720, 1020));

        let p1 = render_office_document_page_png_with_soffice(
            docx_path.to_str().unwrap(),
            1,
            720,
            1020,
            None,
        )
        .unwrap();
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
        let s1 = render_office_document_page_png_with_soffice(
            pptx_path.to_str().unwrap(),
            1,
            640,
            480,
            None,
        )
        .unwrap();
        assert_eq!(s1.total_pages, 2);
        assert_eq!(s1.renderer, "builtin-office-card");
        assert_eq!(png_dims(&decode_data_url_png(&s1.data_url)), (640, 480));

        // 3. OFD with 2 pages (always builtin-office-card)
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
        assert_eq!(ofd_res.renderer, "builtin-office-card");
        assert_eq!(
            png_dims(&decode_data_url_png(&ofd_res.data_url)),
            (DEFAULT_OFFICE_PAGE_WIDTH, DEFAULT_OFFICE_PAGE_HEIGHT)
        );

        // 4. EPUB, ODT, RTF, XLSX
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
        let epub_res =
            render_office_document_page_png(epub_path.to_str().unwrap(), 0, 600, 800).unwrap();
        assert_eq!(epub_res.total_pages, 1);
        assert_eq!(epub_res.renderer, "builtin-office-card");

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
        let rtf_res =
            render_office_document_page_png(rtf_path.to_str().unwrap(), 0, 600, 800).unwrap();
        assert!(
            rtf_res.renderer == "builtin-office-card" || rtf_res.renderer == "libreoffice-pdf"
        );
        assert_eq!(
            png_dims(&decode_data_url_png(&rtf_res.data_url)),
            (rtf_res.width, rtf_res.height)
        );

        let xlsx_path = tmp.join("budget.xlsx");
        std::fs::write(
            &xlsx_path,
            build_zip(&[
                (
                    "xl/sharedStrings.xml",
                    r#"<sst><si><t>Department</t></si><si><t>Budget</t></si><si><t>Engineering</t></si></sst>"#,
                ),
                (
                    "xl/worksheets/sheet1.xml",
                    r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row><row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>450000</v></c></row></sheetData></worksheet>"#,
                ),
            ]),
        )
        .unwrap();
        let xlsx_res = render_office_document_page_png_with_soffice(
            xlsx_path.to_str().unwrap(),
            0,
            700,
            900,
            None,
        )
        .unwrap();
        assert_eq!(xlsx_res.total_pages, 1);
        assert_eq!(xlsx_res.renderer, "builtin-office-card");
        assert_eq!(png_dims(&decode_data_url_png(&xlsx_res.data_url)), (700, 900));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detects_libreoffice_binary_bounded_and_falls_back_cleanly_when_missing_or_failing() {
        // Public probe must never panic and, if it returns a path, that path must be an existing file.
        if let Some(found) = detect_libreoffice_binary() {
            assert!(found.is_file());
        }

        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_lo_detect_{}",
            uuid::Uuid::new_v4()
        ));
        let bin_dir = tmp.join("bin");
        let extra_dir = tmp.join("extra");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::create_dir_all(&extra_dir).unwrap();

        // Empty PATH + nonexistent extras -> None
        assert_eq!(
            detect_libreoffice_binary_in(
                Some(OsStr::new("")),
                &[tmp.join("does-not-exist-soffice")]
            ),
            None
        );

        // Directory with matching name is ignored (only regular files accepted).
        #[cfg(target_os = "windows")]
        let fake_name = "soffice.exe";
        #[cfg(not(target_os = "windows"))]
        let fake_name = "soffice";

        let dir_impostor = bin_dir.join(fake_name);
        std::fs::create_dir_all(&dir_impostor).unwrap();
        assert_eq!(
            detect_libreoffice_binary_in(Some(bin_dir.as_os_str()), &[]),
            None
        );
        std::fs::remove_dir_all(&dir_impostor).unwrap();

        // Fallback extra candidate located when PATH has no match.
        let extra_bin = extra_dir.join(fake_name);
        std::fs::write(&extra_bin, b"stub").unwrap();
        assert_eq!(
            detect_libreoffice_binary_in(Some(bin_dir.as_os_str()), std::slice::from_ref(&extra_bin)),
            Some(extra_bin.clone())
        );

        // PATH takes precedence over fallback install path.
        let path_bin = bin_dir.join(fake_name);
        std::fs::write(&path_bin, b"stub").unwrap();
        assert_eq!(
            detect_libreoffice_binary_in(Some(bin_dir.as_os_str()), &[extra_bin]),
            Some(path_bin.clone())
        );

        // Verify file:// URI encoding for isolated LibreOffice user profiles.
        let uri_win = path_to_file_uri(Path::new(r"C:\Temp\my profile #1\lo"));
        assert_eq!(uri_win, "file:///C:/Temp/my%20profile%20%231/lo");
        let uri_unix = path_to_file_uri(Path::new("/tmp/my profile/lo"));
        assert_eq!(uri_unix, "file:///tmp/my%20profile/lo");

        // When soffice binary fails (non-executable stub or missing binary), rendering and
        // visual comparison seamlessly fall back to builtin-office-card!
        let docx_a = tmp.join("a.docx");
        let docx_b = tmp.join("b.docx");
        let xml_a = r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Fallback Clause Alpha</w:t></w:r></w:p></w:body></w:document>"#;
        let xml_b = r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Fallback Clause Beta</w:t></w:r></w:p></w:body></w:document>"#;
        std::fs::write(&docx_a, build_zip(&[("word/document.xml", xml_a)])).unwrap();
        std::fs::write(&docx_b, build_zip(&[("word/document.xml", xml_b)])).unwrap();

        let missing_bin = tmp.join("missing_soffice.exe");
        let single_fb = render_office_document_page_png_with_soffice(
            docx_a.to_str().unwrap(),
            0,
            640,
            900,
            Some(&missing_bin),
        )
        .unwrap();
        assert_eq!(single_fb.renderer, "builtin-office-card");
        assert_eq!(png_dims(&decode_data_url_png(&single_fb.data_url)), (640, 900));

        let stub_fb = render_office_document_page_png_with_soffice(
            docx_a.to_str().unwrap(),
            0,
            640,
            900,
            Some(&path_bin),
        )
        .unwrap();
        assert_eq!(stub_fb.renderer, "builtin-office-card");

        let cmp_fb = compare_office_pages_visual_with_soffice(
            docx_a.to_str().unwrap(),
            docx_b.to_str().unwrap(),
            0,
            Some(&missing_bin),
        )
        .unwrap();
        assert_eq!(cmp_fb.renderer, "builtin-office-card");
        assert!(!cmp_fb.visual_identical);
        assert!(cmp_fb.mismatch_pixels > 0);

        // Verify built-in PNG decoder round-trips RGBA & RGB buffers pixel-accurately.
        let mut src_canvas = RgbaCanvas::new_white(6, 4);
        src_canvas.fill_rect(1, 1, 5, 3, [220, 40, 90, 255]);
        let png_bytes =
            encode_raw_pixels_to_png(src_canvas.width, src_canvas.height, 4, &src_canvas.pixels)
                .unwrap();
        let decoded = decode_png_to_rgba_canvas(&png_bytes).unwrap();
        assert_eq!(decoded.width, 6);
        assert_eq!(decoded.height, 4);
        assert_eq!(decoded.pixels, src_canvas.pixels);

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
        assert_eq!(png_dims(&same_overlay), (same.width, same.height));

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
