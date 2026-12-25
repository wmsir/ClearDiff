pub mod file_info;

pub use file_info::{
    build_file_info_compare, compare_file_info, inspect_file_info, inspect_file_info_bytes,
    is_version_or_audio_path, FileInfoCompare, FileInfoSummary,
};

use std::collections::{BTreeMap, VecDeque};
use std::io::{Cursor, Read as _};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use cleardiff_core::{sha256_hex, validate_path, CoreError, CoreResult};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{GenericImageView, ImageDecoder, ImageEncoder, ImageFormat, RgbaImage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageMetaDto {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub color_type: String,
    pub file_size: u64,
    pub sha256: String,
    pub data_url: String,
}

/// Axis-aligned bounding box (image pixel coordinates, top-left origin) enclosing every
/// mismatched pixel, including dimension-overhang pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffBoundingBox {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Number of mismatched pixels inside the box (== `ImageDiffStats::mismatched_pixels`).
    pub pixel_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageDiffStats {
    pub total_pixels: u64,
    pub mismatched_pixels: u64,
    pub mismatch_percent: f64,
    pub max_channel_delta: u8,
    pub identical: bool,
    pub same_dimensions: bool,
    /// `None` when no pixel differs.
    #[serde(default)]
    pub diff_bbox: Option<DiffBoundingBox>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImageDiffMode {
    #[default]
    Highlight,
    Heatmap,
    Grayscale,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImageCompareOptions {
    pub tolerance: u8,
    pub ignore_alpha: bool,
    /// Horizontal offset applied to the right image relative to left (in pixels, clamped to ±2048).
    pub offset_x: i32,
    /// Vertical offset applied to the right image relative to left (in pixels, clamped to ±2048).
    pub offset_y: i32,
    /// Use perceptual Redmean color distance instead of raw channel max.
    pub perceptual: bool,
    /// Visualization style for the generated diff overlay PNG.
    pub diff_mode: ImageDiffMode,
    /// Whether to include full source `left.dataUrl` / `right.dataUrl` in the response.
    /// Frontend sets `false` when tweaking tolerance/offset/diffMode on an already-loaded pair
    /// to avoid cloning & JSON-serializing 10-30 MB of unchanged base64 source images across IPC.
    #[serde(default = "default_include_sources")]
    pub include_sources: bool,
}

fn default_include_sources() -> bool {
    true
}

impl Default for ImageCompareOptions {
    fn default() -> Self {
        Self {
            tolerance: 5,
            ignore_alpha: false,
            offset_x: 0,
            offset_y: 0,
            perceptual: false,
            diff_mode: ImageDiffMode::Highlight,
            include_sources: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageAlignResult {
    pub offset_x: i32,
    pub offset_y: i32,
    pub mismatch_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageCompareResult {
    pub left: ImageMetaDto,
    pub right: ImageMetaDto,
    pub diff_data_url: String,
    pub stats: ImageDiffStats,
}

/// One EXIF field of the primary image IFD (thumbnail IFD is skipped).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExifTagDto {
    /// Stable key `"<Group>.<TagName>"`, e.g. `"Exif.DateTimeOriginal"`, `"Tiff.Make"`, `"Gps.GPSLatitude"`.
    pub key: String,
    /// Tag name, e.g. `"DateTimeOriginal"`.
    pub name: String,
    /// `"Tiff" | "Exif" | "Gps" | "Interop"`.
    pub group: String,
    /// Human-readable value (with unit when known), truncated to 200 chars.
    pub value: String,
}

/// Header-level metadata of one image (no full pixel decode).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageMetadataDto {
    pub path: String,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub color_type: String,
    pub bits_per_pixel: u16,
    pub has_alpha: bool,
    pub file_size: u64,
    pub sha256: String,
    pub exif: Vec<ExifTagDto>,
}

/// One row of the left/right metadata comparison table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataRow {
    /// `"dimensions" | "format" | "colorType" | "bitsPerPixel" | "hasAlpha" | "fileSize" | "sha256"`
    /// for basic rows, or the EXIF key (`"Exif.DateTimeOriginal"`) for EXIF rows.
    pub key: String,
    /// `"basic"` or `"exif"`.
    pub group: String,
    /// English fallback label (UI may localize basic rows by `key`).
    pub label: String,
    pub left: Option<String>,
    pub right: Option<String>,
    pub differs: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageMetadataCompare {
    pub left: ImageMetadataDto,
    pub right: ImageMetadataDto,
    pub rows: Vec<MetadataRow>,
    pub differing_rows: u32,
}

fn encode_png_data_url(img: &RgbaImage) -> CoreResult<String> {
    let mut raw_png = Vec::with_capacity((img.as_raw().len() / 4).max(1024));
    let encoder =
        PngEncoder::new_with_quality(&mut raw_png, CompressionType::Fast, FilterType::Sub);
    encoder
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| CoreError::Internal(format!("编码对比 PNG 失败: {e}")))?;
    let mut out =
        String::with_capacity("data:image/png;base64,".len() + raw_png.len().div_ceil(3) * 4);
    out.push_str("data:image/png;base64,");
    base64::engine::general_purpose::STANDARD.encode_string(&raw_png, &mut out);
    Ok(out)
}

fn format_name(f: ImageFormat) -> String {
    format!("{f:?}").to_uppercase()
}

pub const MAX_IMAGE_FILE_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_IMAGE_DIMENSION: u32 = 32_768;
pub const MAX_IMAGE_PIXELS: u64 = 64_000_000;

fn check_image_dimensions(width: u32, height: u32, label: &str) -> CoreResult<()> {
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION || pixels > MAX_IMAGE_PIXELS {
        return Err(CoreError::FileTooLarge(format!(
            "图片尺寸过大 ({label}: {width}×{height}，超过上限 {MAX_IMAGE_DIMENSION}px 或 {MAX_IMAGE_PIXELS} 像素)"
        )));
    }
    Ok(())
}

fn image_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_PIXELS.saturating_mul(8));
    limits
}

fn read_validated(path: &Path) -> CoreResult<Vec<u8>> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_IMAGE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过图片对比大小上限 128 MB",
            path.display()
        )));
    }
    let file = std::fs::File::open(path)?;
    let mut raw = Vec::with_capacity((meta.len() as usize).min(8 * 1024 * 1024));
    file.take(MAX_IMAGE_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_IMAGE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过图片对比大小上限 128 MB",
            path.display()
        )));
    }
    Ok(raw)
}

#[derive(Clone, PartialEq, Eq)]
struct DecodedCacheKey {
    path: String,
    len: u64,
    mtime_nanos: u128,
}

#[derive(Clone)]
struct DecodedCacheEntry {
    key: DecodedCacheKey,
    meta: ImageMetaDto,
    rgba: Arc<RgbaImage>,
}

impl DecodedCacheEntry {
    fn approx_bytes(&self) -> usize {
        self.rgba
            .as_raw()
            .len()
            .saturating_add(self.meta.data_url.len())
    }
}

const DECODED_IMAGE_CACHE_CAP: usize = 4;
const DECODED_IMAGE_CACHE_MAX_BYTES: usize = 256 * 1024 * 1024;

/// Decodes standard Base64 (supporting optional `data:...;base64,` prefix and ASCII whitespace)
/// while strictly bounding the decoded byte length to `max_bytes`.
pub fn decode_base64_bounded(input: &str, max_bytes: usize) -> CoreResult<Vec<u8>> {
    let trimmed = input.trim();
    let payload = if let Some(rest) = trimmed.strip_prefix("data:") {
        rest.split_once(";base64,")
            .map(|(_, b64)| b64)
            .unwrap_or(trimmed)
    } else {
        trimmed
    };
    let max_encoded = (max_bytes / 3 + 2).saturating_mul(4);
    let max_raw_len = max_encoded
        .saturating_add(max_encoded / 8)
        .saturating_add(64);
    if payload.len() > max_raw_len {
        return Err(CoreError::FileTooLarge(format!(
            "二进制内容超过大小上限 ({} MB) / Binary payload exceeds size limit",
            max_bytes / (1024 * 1024)
        )));
    }
    let decoded = if payload.bytes().any(|b| b.is_ascii_whitespace()) {
        let compact: Vec<u8> = payload
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .collect();
        if compact.len() > max_encoded {
            return Err(CoreError::FileTooLarge(format!(
                "二进制内容超过大小上限 ({} MB) / Binary payload exceeds size limit",
                max_bytes / (1024 * 1024)
            )));
        }
        base64::engine::general_purpose::STANDARD
            .decode(&compact)
            .map_err(|e| {
                CoreError::InvalidInput(format!("无效的 Base64 数据 / Invalid Base64 payload: {e}"))
            })?
    } else {
        if payload.len() > max_encoded {
            return Err(CoreError::FileTooLarge(format!(
                "二进制内容超过大小上限 ({} MB) / Binary payload exceeds size limit",
                max_bytes / (1024 * 1024)
            )));
        }
        base64::engine::general_purpose::STANDARD
            .decode(payload)
            .map_err(|e| {
                CoreError::InvalidInput(format!("无效的 Base64 数据 / Invalid Base64 payload: {e}"))
            })?
    };
    if decoded.len() > max_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "二进制内容超过大小上限 ({} MB) / Binary payload exceeds size limit",
            max_bytes / (1024 * 1024)
        )));
    }
    Ok(decoded)
}

fn decoded_image_cache() -> &'static Mutex<VecDeque<DecodedCacheEntry>> {
    static CACHE: OnceLock<Mutex<VecDeque<DecodedCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(DECODED_IMAGE_CACHE_CAP)))
}

fn cache_key_for_path(path: &Path) -> Option<DecodedCacheKey> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(DecodedCacheKey {
        path: cleardiff_core::clean_display_path(path),
        len: meta.len(),
        mtime_nanos,
    })
}

fn load_image_info(path: &Path) -> CoreResult<(ImageMetaDto, Arc<RgbaImage>)> {
    let key_opt = cache_key_for_path(path);
    if let Some(ref key) = key_opt {
        if let Ok(mut guard) = decoded_image_cache().lock() {
            if let Some(pos) = guard.iter().position(|e| &e.key == key) {
                if let Some(hit) = guard.remove(pos) {
                    let out = (hit.meta.clone(), Arc::clone(&hit.rgba));
                    guard.push_front(hit);
                    return Ok(out);
                }
            }
        }
    }

    let raw = read_validated(path)?;
    let display = cleardiff_core::clean_display_path(path);
    let mut reader = image::ImageReader::new(Cursor::new(&raw))
        .with_guessed_format()
        .map_err(|e| CoreError::ParseError(format!("识别图片格式失败 ({display}): {e}")))?;
    let format = reader
        .format()
        .map(format_name)
        .unwrap_or_else(|| "UNKNOWN".into());
    reader.limits(image_limits());

    let decoder = reader
        .into_decoder()
        .map_err(|e| CoreError::ParseError(format!("读取图片头失败 ({display}): {e}")))?;
    let (hdr_w, hdr_h) = decoder.dimensions();
    check_image_dimensions(hdr_w, hdr_h, &display)?;

    let dyn_img = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| CoreError::ParseError(format!("解码图片失败 ({display}): {e}")))?;
    let (width, height) = dyn_img.dimensions();
    check_image_dimensions(width, height, &display)?;
    let color_type = format!("{:?}", dyn_img.color());
    let rgba = Arc::new(dyn_img.into_rgba8());
    let mime = match format.as_str() {
        "JPEG" => "image/jpeg",
        "GIF" => "image/gif",
        "WEBP" => "image/webp",
        "BMP" => "image/bmp",
        "ICO" => "image/x-icon",
        _ => "image/png",
    };
    let data_url = if matches!(
        format.as_str(),
        "PNG" | "JPEG" | "GIF" | "WEBP" | "BMP" | "ICO"
    ) {
        let prefix = format!("data:{mime};base64,");
        let mut out = String::with_capacity(prefix.len() + raw.len().div_ceil(3) * 4);
        out.push_str(&prefix);
        base64::engine::general_purpose::STANDARD.encode_string(&raw, &mut out);
        out
    } else {
        encode_png_data_url(&rgba)?
    };

    let meta = ImageMetaDto {
        path: display,
        width,
        height,
        format,
        color_type,
        file_size: raw.len() as u64,
        sha256: sha256_hex(&raw),
        data_url,
    };

    if let Some(key) = key_opt {
        let entry = DecodedCacheEntry {
            key,
            meta: meta.clone(),
            rgba: Arc::clone(&rgba),
        };
        let entry_bytes = entry.approx_bytes();
        if entry_bytes <= DECODED_IMAGE_CACHE_MAX_BYTES {
            if let Ok(mut guard) = decoded_image_cache().lock() {
                if let Some(pos) = guard.iter().position(|e| e.key == entry.key) {
                    guard.remove(pos);
                }
                let mut total_bytes: usize = guard
                    .iter()
                    .fold(0usize, |acc, e| acc.saturating_add(e.approx_bytes()));
                while !guard.is_empty()
                    && (guard.len() >= DECODED_IMAGE_CACHE_CAP
                        || total_bytes.saturating_add(entry_bytes) > DECODED_IMAGE_CACHE_MAX_BYTES)
                {
                    if let Some(evicted) = guard.pop_back() {
                        total_bytes = total_bytes.saturating_sub(evicted.approx_bytes());
                    }
                }
                guard.push_front(entry);
            }
        }
    }

    Ok((meta, rgba))
}

/// Incrementally tracks the bounding box of mismatched pixels.
#[derive(Default, Clone, Copy)]
struct BboxAcc {
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
    count: u64,
}

impl BboxAcc {
    #[inline]
    fn add(&mut self, x: u32, y: u32) {
        if self.count == 0 {
            self.min_x = x;
            self.max_x = x;
            self.min_y = y;
            self.max_y = y;
        } else {
            self.min_x = self.min_x.min(x);
            self.max_x = self.max_x.max(x);
            self.min_y = self.min_y.min(y);
            self.max_y = self.max_y.max(y);
        }
        self.count += 1;
    }

    #[inline]
    fn merge(&mut self, other: Self) {
        if other.count == 0 {
            return;
        }
        if self.count == 0 {
            *self = other;
        } else {
            self.min_x = self.min_x.min(other.min_x);
            self.max_x = self.max_x.max(other.max_x);
            self.min_y = self.min_y.min(other.min_y);
            self.max_y = self.max_y.max(other.max_y);
            self.count += other.count;
        }
    }

    fn finish(&self) -> Option<DiffBoundingBox> {
        (self.count > 0).then(|| DiffBoundingBox {
            x: self.min_x,
            y: self.min_y,
            width: (self.max_x - self.min_x).saturating_add(1),
            height: (self.max_y - self.min_y).saturating_add(1),
            pixel_count: self.count,
        })
    }
}

/// Pixel-diffs two decoded RGBA buffers (top-left aligned) in parallel across rows using raw
/// `&[u8]` slices with branch-free overlap vs overhang loops.
pub fn diff_rgba_images(
    left: &RgbaImage,
    right: &RgbaImage,
    tolerance: u8,
    ignore_alpha: bool,
) -> (RgbaImage, ImageDiffStats) {
    let (lw, lh) = left.dimensions();
    let (rw, rh) = right.dimensions();
    let out_w = lw.max(rw).max(1);
    let out_h = lh.max(rh).max(1);
    let min_w = lw.min(rw) as usize;
    let lw_usize = lw as usize;
    let rw_usize = rw as usize;
    let out_w_usize = out_w as usize;
    let l_raw = left.as_raw();
    let r_raw = right.as_raw();

    let mut diff_buf = vec![0u8; out_w_usize * (out_h as usize) * 4];
    let row_bytes = out_w_usize * 4;

    let (bbox, max_channel_delta) = diff_buf
        .par_chunks_mut(row_bytes)
        .enumerate()
        .map(|(y_usize, dst_row)| {
            let y = y_usize as u32;
            let in_l_row = y < lh;
            let in_r_row = y < rh;
            let mut row_bbox = BboxAcc::default();
            let mut row_max_delta = 0u8;

            if in_l_row && in_r_row {
                let l_row = &l_raw[y_usize * lw_usize * 4..(y_usize + 1) * lw_usize * 4];
                let r_row = &r_raw[y_usize * rw_usize * 4..(y_usize + 1) * rw_usize * 4];
                // Overlap [0..min_w]: zero bounds checks
                for x in 0..min_w {
                    let off = x * 4;
                    let lr = l_row[off];
                    let lg = l_row[off + 1];
                    let lb = l_row[off + 2];
                    let la = l_row[off + 3];
                    let dr = lr.abs_diff(r_row[off]);
                    let dg = lg.abs_diff(r_row[off + 1]);
                    let db = lb.abs_diff(r_row[off + 2]);
                    let da = if ignore_alpha {
                        0
                    } else {
                        la.abs_diff(r_row[off + 3])
                    };
                    let delta = dr.max(dg).max(db).max(da);
                    if delta > row_max_delta {
                        row_max_delta = delta;
                    }
                    if delta > tolerance {
                        row_bbox.add(x as u32, y);
                        let intensity = (160u16 + (u16::from(delta) * 95 / 255)).min(255) as u8;
                        dst_row[off] = intensity;
                        dst_row[off + 1] = 36;
                        dst_row[off + 2] = 56;
                        dst_row[off + 3] = 255;
                    } else {
                        let lum = ((u16::from(lr) * 77 + u16::from(lg) * 150 + u16::from(lb) * 29)
                            >> 8) as u8;
                        let muted = (u16::from(lum) / 2 + 24).min(255) as u8;
                        dst_row[off] = muted;
                        dst_row[off + 1] = muted;
                        dst_row[off + 2] = muted;
                        dst_row[off + 3] = 255;
                    }
                }
                // Overhang [min_w..out_w]: present on exactly one side
                for x in min_w..out_w_usize {
                    let off = x * 4;
                    row_bbox.add(x as u32, y);
                    row_max_delta = 255;
                    dst_row[off] = 56;
                    dst_row[off + 1] = 189;
                    dst_row[off + 2] = 248;
                    dst_row[off + 3] = 255;
                }
            } else if in_l_row || in_r_row {
                let active_w = if in_l_row { lw_usize } else { rw_usize };
                for x in 0..active_w {
                    let off = x * 4;
                    row_bbox.add(x as u32, y);
                    row_max_delta = 255;
                    dst_row[off] = 56;
                    dst_row[off + 1] = 189;
                    dst_row[off + 2] = 248;
                    dst_row[off + 3] = 255;
                }
                // Remaining dead corner [active_w..out_w] is already [0, 0, 0, 0]
            }
            (row_bbox, row_max_delta)
        })
        .reduce(
            || (BboxAcc::default(), 0u8),
            |(mut b1, d1), (b2, d2)| {
                b1.merge(b2);
                (b1, d1.max(d2))
            },
        );

    let diff_img =
        RgbaImage::from_raw(out_w, out_h, diff_buf).unwrap_or_else(|| RgbaImage::new(out_w, out_h));

    let mismatched_pixels = bbox.count;
    let total_pixels = u64::from(out_w) * u64::from(out_h);
    let mismatch_percent = if total_pixels == 0 {
        0.0
    } else {
        (mismatched_pixels as f64 / total_pixels as f64) * 100.0
    };
    let same_dimensions = lw == rw && lh == rh;
    let identical = same_dimensions && mismatched_pixels == 0;

    (
        diff_img,
        ImageDiffStats {
            total_pixels,
            mismatched_pixels,
            mismatch_percent,
            max_channel_delta,
            identical,
            same_dimensions,
            diff_bbox: bbox.finish(),
        },
    )
}

/// Compares two raster images pixel-by-pixel with configurable RGB tolerance & alpha handling,
/// returning rich metadata and a visual mismatch PNG overlay.
pub fn compare_images(
    left_path: &Path,
    right_path: &Path,
    tolerance: u8,
    ignore_alpha: bool,
) -> CoreResult<ImageCompareResult> {
    compare_images_with_options(
        left_path,
        right_path,
        &ImageCompareOptions {
            tolerance,
            ignore_alpha,
            ..Default::default()
        },
    )
}

#[inline]
fn perceptual_delta(left: [u8; 4], right: [u8; 4], ignore_alpha: bool) -> u8 {
    // Low-cost perceptual Redmean weighted RGB distance normalized to 0..=255.
    let [lr, lg, lb, la] = left;
    let [rr, rg, rb, ra] = right;
    let rmean = (i32::from(lr) + i32::from(rr)) / 2;
    let dr = i32::from(lr) - i32::from(rr);
    let dg = i32::from(lg) - i32::from(rg);
    let db = i32::from(lb) - i32::from(rb);
    let w_r = 512 + rmean;
    let w_g = 1024;
    let w_b = 767 - rmean;
    let dist_sq = ((w_r * dr * dr) >> 8) + ((w_g * dg * dg) >> 8) + ((w_b * db * db) >> 8);
    // Max possible dist_sq is roughly 9 * 255^2; divide by 9 before sqrt to map into 0..=255.
    let rgb_d = ((dist_sq as f64 / 9.0).sqrt().round() as i32).clamp(0, 255) as u8;
    if ignore_alpha {
        rgb_d
    } else {
        rgb_d.max(la.abs_diff(ra))
    }
}

#[inline]
fn heatmap_color(delta: u8) -> [u8; 4] {
    // Smooth perceptual heatmap: 0..85 blue->cyan, 85..170 cyan->yellow, 170..255 yellow->red
    let t = u16::from(delta);
    if t < 85 {
        let u = (t * 3) as u8;
        [24, u.max(60), 255, 255]
    } else if t < 170 {
        let u = ((t - 85) * 3) as u8;
        [u, 240, 255u8.saturating_sub(u), 255]
    } else {
        let u = ((t - 170) * 3).min(255) as u8;
        [255, 240u8.saturating_sub(u), 24, 255]
    }
}

/// Pixel-diffs two decoded RGBA buffers with full alignment offset, perceptual ΔE mode,
/// and visualization mode (Highlight / Heatmap / Grayscale).
pub fn diff_rgba_images_with_options(
    left: &RgbaImage,
    right: &RgbaImage,
    opts: &ImageCompareOptions,
) -> (RgbaImage, ImageDiffStats) {
    let ox = opts.offset_x.clamp(-2048, 2048);
    let oy = opts.offset_y.clamp(-2048, 2048);
    if ox == 0 && oy == 0 && !opts.perceptual && opts.diff_mode == ImageDiffMode::Highlight {
        return diff_rgba_images(left, right, opts.tolerance, opts.ignore_alpha);
    }

    let (lw, lh) = left.dimensions();
    let (rw, rh) = right.dimensions();
    let out_w = lw.max(rw).max(1);
    let out_h = lh.max(rh).max(1);
    let lw_i = lw as i32;
    let lh_i = lh as i32;
    let rw_i = rw as i32;
    let rh_i = rh as i32;
    let lw_u = lw as usize;
    let rw_u = rw as usize;
    let out_w_u = out_w as usize;
    let l_raw = left.as_raw();
    let r_raw = right.as_raw();

    let mut diff_buf = vec![0u8; out_w_u * (out_h as usize) * 4];
    let row_bytes = out_w_u * 4;

    let (bbox, max_channel_delta) = diff_buf
        .par_chunks_mut(row_bytes)
        .enumerate()
        .map(|(y_usize, dst_row)| {
            let y = y_usize as u32;
            let yi = y as i32;
            let r_y = yi - oy;
            let in_l_y = yi < lh_i;
            let in_r_y = r_y >= 0 && r_y < rh_i;
            let mut row_bbox = BboxAcc::default();
            let mut row_max_delta = 0u8;

            for x in 0..out_w_u {
                let xi = x as i32;
                let r_x = xi - ox;
                let in_l = in_l_y && xi < lw_i;
                let in_r = in_r_y && r_x >= 0 && r_x < rw_i;
                let off = x * 4;
                if in_l && in_r {
                    let lo = (y_usize * lw_u + x) * 4;
                    let ro = ((r_y as usize) * rw_u + (r_x as usize)) * 4;
                    let (lr, lg, lb, la) = (l_raw[lo], l_raw[lo + 1], l_raw[lo + 2], l_raw[lo + 3]);
                    let (rr, rg, rb, ra) = (r_raw[ro], r_raw[ro + 1], r_raw[ro + 2], r_raw[ro + 3]);
                    let delta = if opts.perceptual {
                        perceptual_delta([lr, lg, lb, la], [rr, rg, rb, ra], opts.ignore_alpha)
                    } else {
                        let dr = lr.abs_diff(rr);
                        let dg = lg.abs_diff(rg);
                        let db = lb.abs_diff(rb);
                        let da = if opts.ignore_alpha { 0 } else { la.abs_diff(ra) };
                        dr.max(dg).max(db).max(da)
                    };
                    if delta > row_max_delta {
                        row_max_delta = delta;
                    }
                    if delta > opts.tolerance {
                        row_bbox.add(x as u32, y);
                        match opts.diff_mode {
                            ImageDiffMode::Heatmap => {
                                let c = heatmap_color(delta);
                                dst_row[off..off + 4].copy_from_slice(&c);
                            }
                            ImageDiffMode::Grayscale => {
                                dst_row[off] = 239;
                                dst_row[off + 1] = 48;
                                dst_row[off + 2] = 64;
                                dst_row[off + 3] = 255;
                            }
                            ImageDiffMode::Highlight => {
                                let intensity = (160u16 + (u16::from(delta) * 95 / 255)).min(255) as u8;
                                dst_row[off] = intensity;
                                dst_row[off + 1] = 36;
                                dst_row[off + 2] = 56;
                                dst_row[off + 3] = 255;
                            }
                        }
                    } else {
                        let lum = ((u16::from(lr) * 77 + u16::from(lg) * 150 + u16::from(lb) * 29) >> 8) as u8;
                        let muted = match opts.diff_mode {
                            ImageDiffMode::Grayscale => lum,
                            ImageDiffMode::Heatmap => (u16::from(lum) / 3 + 12).min(255) as u8,
                            ImageDiffMode::Highlight => (u16::from(lum) / 2 + 24).min(255) as u8,
                        };
                        dst_row[off] = muted;
                        dst_row[off + 1] = muted;
                        dst_row[off + 2] = muted;
                        dst_row[off + 3] = 255;
                    }
                } else if in_l || in_r {
                    row_bbox.add(x as u32, y);
                    row_max_delta = 255;
                    dst_row[off] = 56;
                    dst_row[off + 1] = 189;
                    dst_row[off + 2] = 248;
                    dst_row[off + 3] = 255;
                }
            }
            (row_bbox, row_max_delta)
        })
        .reduce(
            || (BboxAcc::default(), 0u8),
            |(mut b1, d1), (b2, d2)| {
                b1.merge(b2);
                (b1, d1.max(d2))
            },
        );

    let diff_img =
        RgbaImage::from_raw(out_w, out_h, diff_buf).unwrap_or_else(|| RgbaImage::new(out_w, out_h));
    let mismatched_pixels = bbox.count;
    let total_pixels = u64::from(out_w) * u64::from(out_h);
    let mismatch_percent = if total_pixels == 0 {
        0.0
    } else {
        (mismatched_pixels as f64 / total_pixels as f64) * 100.0
    };
    let same_dimensions = lw == rw && lh == rh && ox == 0 && oy == 0;
    let identical = mismatched_pixels == 0 && lw == rw && lh == rh;

    (
        diff_img,
        ImageDiffStats {
            total_pixels,
            mismatched_pixels,
            mismatch_percent,
            max_channel_delta,
            identical,
            same_dimensions,
            diff_bbox: bbox.finish(),
        },
    )
}

/// Fast RGBA-only loader for auto-alignment: reuses the decoded cache on hit, and avoids
/// SHA-256 hashing & base64 PNG re-encoding on miss.
fn load_rgba_only(path: &Path) -> CoreResult<Arc<RgbaImage>> {
    let key_opt = cache_key_for_path(path);
    if let Some(ref key) = key_opt {
        if let Ok(mut guard) = decoded_image_cache().lock() {
            if let Some(pos) = guard.iter().position(|e| &e.key == key) {
                if let Some(hit) = guard.remove(pos) {
                    let rgba = Arc::clone(&hit.rgba);
                    guard.push_front(hit);
                    return Ok(rgba);
                }
            }
        }
    }
    let raw = read_validated(path)?;
    let display = cleardiff_core::clean_display_path(path);
    let mut reader = image::ImageReader::new(Cursor::new(&raw))
        .with_guessed_format()
        .map_err(|e| CoreError::ParseError(format!("识别图片格式失败 ({display}): {e}")))?;
    reader.limits(image_limits());
    let decoder = reader
        .into_decoder()
        .map_err(|e| CoreError::ParseError(format!("读取图片头失败 ({display}): {e}")))?;
    let (hdr_w, hdr_h) = decoder.dimensions();
    check_image_dimensions(hdr_w, hdr_h, &display)?;
    let dyn_img = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| CoreError::ParseError(format!("解码图片失败 ({display}): {e}")))?;
    let (width, height) = dyn_img.dimensions();
    check_image_dimensions(width, height, &display)?;
    Ok(Arc::new(dyn_img.into_rgba8()))
}

/// Extended image comparison supporting X/Y alignment offsets, perceptual color distance,
/// and Highlight / Heatmap / Grayscale diff visualizations.
pub fn compare_images_with_options(
    left_path: &Path,
    right_path: &Path,
    opts: &ImageCompareOptions,
) -> CoreResult<ImageCompareResult> {
    let (left_res, right_res) = rayon::join(
        || load_image_info(left_path),
        || load_image_info(right_path),
    );
    let (mut left_meta, left_img) = left_res?;
    let (mut right_meta, right_img) = right_res?;
    if !opts.include_sources {
        left_meta.data_url = String::new();
        right_meta.data_url = String::new();
    }
    let out_w = left_meta.width.max(right_meta.width).max(1);
    let out_h = left_meta.height.max(right_meta.height).max(1);
    check_image_dimensions(out_w, out_h, "diff canvas")?;
    let (diff_img, stats) = diff_rgba_images_with_options(&left_img, &right_img, opts);
    let diff_data_url = encode_png_data_url(&diff_img)?;

    Ok(ImageCompareResult {
        left: left_meta,
        right: right_meta,
        diff_data_url,
        stats,
    })
}

/// Estimates the best integer pixel alignment `(offset_x, offset_y)` to align `right` onto `left`
/// using fast coarse-to-fine luminance SAD search within `[-max_shift..=max_shift]`.
pub fn auto_align_images(
    left_path: &Path,
    right_path: &Path,
    max_shift: i32,
) -> CoreResult<ImageAlignResult> {
    let (left_res, right_res) = rayon::join(
        || load_rgba_only(left_path),
        || load_rgba_only(right_path),
    );
    let left_img = left_res?;
    let right_img = right_res?;
    Ok(auto_align_rgba(&left_img, &right_img, max_shift))
}

pub fn auto_align_rgba(left: &RgbaImage, right: &RgbaImage, max_shift: i32) -> ImageAlignResult {
    let limit = max_shift.clamp(1, 64);
    let (lw, lh) = (left.width() as i32, left.height() as i32);
    let (rw, rh) = (right.width() as i32, right.height() as i32);
    if lw < 8 || lh < 8 || rw < 8 || rh < 8 {
        return ImageAlignResult {
            offset_x: 0,
            offset_y: 0,
            mismatch_score: 0.0,
        };
    }

    // Pre-extract left's compact <= 64x64 sample grid into L1-friendly contiguous memory
    // and evaluate candidate offsets in parallel via rayon.
    let step_x = ((lw.min(rw) / 64).max(1)) as usize;
    let step_y = ((lh.min(rh) / 64).max(1)) as usize;
    let l_raw = left.as_raw();
    let r_raw = right.as_raw();
    let lw_u = left.width() as usize;
    let rw_u = right.width() as usize;
    let lh_u = left.height() as usize;

    let mut left_samples: Vec<(i32, i32, u8, u8, u8)> = Vec::with_capacity(4225);
    let mut sy = 0usize;
    while sy < lh_u {
        let row_off = sy * lw_u;
        let mut sx = 0usize;
        while sx < lw_u {
            let lo = (row_off + sx) * 4;
            left_samples.push((sx as i32, sy as i32, l_raw[lo], l_raw[lo + 1], l_raw[lo + 2]));
            sx += step_x;
        }
        sy += step_y;
    }

    let eval_offset = |dx: i32, dy: i32| -> f64 {
        let mut sum = 0u64;
        let mut count = 0u64;
        for &(lx, ly, lr, lg, lb) in &left_samples {
            let rx = lx - dx;
            let ry = ly - dy;
            if rx >= 0 && rx < rw && ry >= 0 && ry < rh {
                let ro = ((ry as usize) * rw_u + (rx as usize)) * 4;
                sum += u64::from(lr.abs_diff(r_raw[ro]))
                    + u64::from(lg.abs_diff(r_raw[ro + 1]))
                    + u64::from(lb.abs_diff(r_raw[ro + 2]));
                count += 1;
            }
        }
        if count == 0 {
            f64::INFINITY
        } else {
            sum as f64 / (count as f64 * 3.0)
        }
    };

    // Coarse search (stride 2) in parallel across dy rows, then fine refinement (±2 around winner).
    let coarse_step = if limit > 12 { 2usize } else { 1usize };
    let dys: Vec<i32> = (-limit..=limit).step_by(coarse_step).collect();
    let dxs: Vec<i32> = (-limit..=limit).step_by(coarse_step).collect();

    let (mut best_dx, mut best_dy, mut best_score) = dys
        .par_iter()
        .map(|&dy| {
            let mut row_dx = 0i32;
            let mut row_dy = dy;
            let mut row_best = f64::INFINITY;
            for &dx in &dxs {
                let s = eval_offset(dx, dy);
                if s + 1e-6 < row_best {
                    row_best = s;
                    row_dx = dx;
                    row_dy = dy;
                }
            }
            (row_dx, row_dy, row_best)
        })
        .reduce(
            || (0, 0, eval_offset(0, 0)),
            |a, b| {
                if b.2 + 1e-6 < a.2 {
                    b
                } else if (b.2 - a.2).abs() <= 1e-6 && (b.0.abs() + b.1.abs()) < (a.0.abs() + a.1.abs()) {
                    b
                } else {
                    a
                }
            },
        );

    // Ensure (0, 0) ties are respected cleanly
    let zero_score = eval_offset(0, 0);
    if zero_score <= best_score + 1e-6 && (best_dx != 0 || best_dy != 0) && zero_score + 1e-6 < best_score {
        best_dx = 0;
        best_dy = 0;
        best_score = zero_score;
    }

    if coarse_step > 1 {
        let (cx, cy) = (best_dx, best_dy);
        for fdy in (cy - 2).max(-limit)..=(cy + 2).min(limit) {
            for fdx in (cx - 2).max(-limit)..=(cx + 2).min(limit) {
                let s = eval_offset(fdx, fdy);
                if s + 1e-6 < best_score {
                    best_score = s;
                    best_dx = fdx;
                    best_dy = fdy;
                }
            }
        }
    }

    ImageAlignResult {
        offset_x: best_dx,
        offset_y: best_dy,
        mismatch_score: best_score,
    }
}

const EXIF_VALUE_MAX_CHARS: usize = 200;

fn truncate_chars(s: String, max: usize) -> String {
    if s.chars().count() <= max {
        return s;
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// Extracts primary-IFD EXIF fields from any container kamadak-exif understands
/// (JPEG, TIFF, PNG eXIf, WebP, HEIF). Returns an empty list when absent or malformed.
pub fn extract_exif_tags(raw: &[u8]) -> Vec<ExifTagDto> {
    let mut cursor = Cursor::new(raw);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut cursor) else {
        return Vec::new();
    };
    let mut seen = BTreeMap::new();
    for field in exif.fields() {
        if field.ifd_num != exif::In::PRIMARY {
            continue;
        }
        let group = format!("{:?}", field.tag.context());
        let name = field.tag.to_string();
        let value = match &field.value {
            exif::Value::Undefined(bytes, _)
                if bytes.len() > 64 || field.tag == exif::Tag::MakerNote =>
            {
                format!("<{} bytes>", bytes.len())
            }
            exif::Value::Byte(bytes) if bytes.len() > 64 => {
                format!("<{} bytes>", bytes.len())
            }
            _ => field.display_value().with_unit(&exif).to_string(),
        };
        let key = format!("{group}.{name}");
        seen.entry(key.clone()).or_insert(ExifTagDto {
            key,
            name,
            group,
            value: truncate_chars(value, EXIF_VALUE_MAX_CHARS),
        });
    }
    seen.into_values().collect()
}

/// Reads header-level metadata (format, dimensions, color type) + EXIF from in-memory bytes
/// without decoding pixel data.
pub fn read_image_metadata_from_bytes(
    raw: &[u8],
    display_path: &str,
) -> CoreResult<ImageMetadataDto> {
    let mut reader = image::ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .map_err(|e| CoreError::ParseError(format!("识别图片格式失败 ({display_path}): {e}")))?;
    reader.limits(image_limits());
    let format = reader
        .format()
        .map(format_name)
        .unwrap_or_else(|| "UNKNOWN".into());
    let decoder = reader
        .into_decoder()
        .map_err(|e| CoreError::ParseError(format!("读取图片头失败 ({display_path}): {e}")))?;
    let (width, height) = decoder.dimensions();
    check_image_dimensions(width, height, display_path)?;
    let color = decoder.color_type();
    drop(decoder);

    Ok(ImageMetadataDto {
        path: display_path.to_string(),
        format,
        width,
        height,
        color_type: format!("{color:?}"),
        bits_per_pixel: color.bits_per_pixel(),
        has_alpha: color.has_alpha(),
        file_size: raw.len() as u64,
        sha256: sha256_hex(raw),
        exif: extract_exif_tags(raw),
    })
}

/// Reads header-level metadata + EXIF summary of one image file.
pub fn read_image_metadata(path: &Path) -> CoreResult<ImageMetadataDto> {
    let raw = read_validated(path)?;
    read_image_metadata_from_bytes(&raw, &cleardiff_core::clean_display_path(path))
}

fn basic_row(key: &str, label: &str, left: String, right: String) -> MetadataRow {
    MetadataRow {
        key: key.into(),
        group: "basic".into(),
        label: label.into(),
        differs: left != right,
        left: Some(left),
        right: Some(right),
    }
}

/// Builds the aligned comparison table: basic rows first (fixed order), then the union of
/// EXIF keys sorted by key. A row differs when values differ or a tag exists on one side only.
pub fn build_metadata_rows(left: &ImageMetadataDto, right: &ImageMetadataDto) -> Vec<MetadataRow> {
    let mut rows = vec![
        basic_row(
            "dimensions",
            "Dimensions",
            format!("{} × {}", left.width, left.height),
            format!("{} × {}", right.width, right.height),
        ),
        basic_row(
            "format",
            "Format",
            left.format.clone(),
            right.format.clone(),
        ),
        basic_row(
            "colorType",
            "Color type",
            left.color_type.clone(),
            right.color_type.clone(),
        ),
        basic_row(
            "bitsPerPixel",
            "Bits per pixel",
            left.bits_per_pixel.to_string(),
            right.bits_per_pixel.to_string(),
        ),
        basic_row(
            "hasAlpha",
            "Alpha channel",
            left.has_alpha.to_string(),
            right.has_alpha.to_string(),
        ),
        basic_row(
            "fileSize",
            "File size",
            left.file_size.to_string(),
            right.file_size.to_string(),
        ),
        basic_row(
            "sha256",
            "SHA-256",
            left.sha256.clone(),
            right.sha256.clone(),
        ),
    ];

    let mut exif: BTreeMap<&str, (&ExifTagDto, Option<&str>, Option<&str>)> = BTreeMap::new();
    for t in &left.exif {
        exif.entry(t.key.as_str()).or_insert((t, None, None)).1 = Some(t.value.as_str());
    }
    for t in &right.exif {
        exif.entry(t.key.as_str()).or_insert((t, None, None)).2 = Some(t.value.as_str());
    }
    rows.extend(exif.into_iter().map(|(key, (tag, l, r))| MetadataRow {
        key: key.to_string(),
        group: "exif".into(),
        label: tag.name.clone(),
        differs: l != r,
        left: l.map(str::to_string),
        right: r.map(str::to_string),
    }));
    rows
}

/// Reads both images' metadata and returns the aligned, diff-flagged table.
pub fn compare_image_metadata(
    left_path: &Path,
    right_path: &Path,
) -> CoreResult<ImageMetadataCompare> {
    let left = read_image_metadata(left_path)?;
    let right = read_image_metadata(right_path)?;
    let rows = build_metadata_rows(&left, &right);
    let differing_rows = rows.iter().filter(|r| r.differs).count() as u32;
    Ok(ImageMetadataCompare {
        left,
        right,
        rows,
        differing_rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_media_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        tmp
    }

    #[test]
    fn compares_png_images_with_tolerance() {
        let tmp = tmp_dir("tol");

        let p1 = tmp.join("left.png");
        let p2 = tmp.join("right.png");

        let mut img1 = RgbaImage::from_pixel(10, 10, Rgba([100, 100, 100, 255]));
        let mut img2 = RgbaImage::from_pixel(10, 10, Rgba([100, 100, 100, 255]));
        img1.put_pixel(3, 3, Rgba([100, 100, 100, 255]));
        img2.put_pixel(3, 3, Rgba([105, 100, 100, 255])); // delta=5
        img2.put_pixel(7, 7, Rgba([255, 0, 0, 255])); // delta=155

        img1.save(&p1).unwrap();
        img2.save(&p2).unwrap();

        let strict = compare_images(&p1, &p2, 0, false).unwrap();
        assert_eq!(strict.stats.mismatched_pixels, 2);
        assert!(!strict.stats.identical);
        assert_eq!(
            strict.stats.diff_bbox,
            Some(DiffBoundingBox {
                x: 3,
                y: 3,
                width: 5,
                height: 5,
                pixel_count: 2,
            })
        );

        let tol10 = compare_images(&p1, &p2, 10, false).unwrap();
        assert_eq!(tol10.stats.mismatched_pixels, 1);
        assert_eq!(
            tol10.stats.diff_bbox,
            Some(DiffBoundingBox {
                x: 7,
                y: 7,
                width: 1,
                height: 1,
                pixel_count: 1,
            })
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn bbox_is_none_for_identical_images() {
        let a = RgbaImage::from_pixel(4, 3, Rgba([1, 2, 3, 255]));
        let (_, stats) = diff_rgba_images(&a, &a.clone(), 0, false);
        assert!(stats.identical);
        assert_eq!(stats.diff_bbox, None);
        let json = serde_json::to_string(&stats).unwrap();
        assert!(json.contains("\"diffBbox\":null"));
    }

    #[test]
    fn bbox_covers_dimension_overhang_and_respects_alpha_flag() {
        let left = RgbaImage::from_pixel(4, 4, Rgba([10, 10, 10, 255]));
        let mut right = RgbaImage::from_pixel(6, 4, Rgba([10, 10, 10, 255]));
        right.put_pixel(1, 2, Rgba([10, 10, 10, 0])); // alpha-only change
        let (diff, stats) = diff_rgba_images(&left, &right, 0, false);
        assert_eq!(diff.dimensions(), (6, 4));
        // overhang columns x=4..5 (8 px) + alpha pixel at (1,2)
        assert_eq!(stats.mismatched_pixels, 9);
        assert_eq!(
            stats.diff_bbox,
            Some(DiffBoundingBox {
                x: 1,
                y: 0,
                width: 5,
                height: 4,
                pixel_count: 9,
            })
        );

        let (_, ignore) = diff_rgba_images(&left, &right, 0, true);
        assert_eq!(
            ignore.diff_bbox,
            Some(DiffBoundingBox {
                x: 4,
                y: 0,
                width: 2,
                height: 4,
                pixel_count: 8,
            })
        );
        assert!(!ignore.same_dimensions);
    }

    #[test]
    fn asymmetric_dimensions_leave_dead_corner_uncounted() {
        // 6x2 vs 2x5: overlap 2x2 identical, left-only 4x2 (8 px), right-only 2x3 (6 px),
        // dead corner 4x3 (outside both) should stay transparent and uncounted.
        let left = RgbaImage::from_pixel(6, 2, Rgba([50, 50, 50, 255]));
        let right = RgbaImage::from_pixel(2, 5, Rgba([50, 50, 50, 255]));
        let (diff, stats) = diff_rgba_images(&left, &right, 0, false);
        assert_eq!(diff.dimensions(), (6, 5));
        assert_eq!(stats.mismatched_pixels, 14);
        assert_eq!(diff.get_pixel(5, 4).0, [0, 0, 0, 0]);
        assert_eq!(
            stats.diff_bbox,
            Some(DiffBoundingBox {
                x: 0,
                y: 0,
                width: 6,
                height: 5,
                pixel_count: 14,
            })
        );
    }

    #[test]
    fn reads_metadata_and_flags_differing_rows() {
        let tmp = tmp_dir("meta");
        let p1 = tmp.join("a.png");
        let p2 = tmp.join("b.jpg");
        RgbaImage::from_pixel(8, 5, Rgba([200, 10, 10, 128]))
            .save(&p1)
            .unwrap();
        image::RgbImage::from_pixel(8, 6, image::Rgb([200, 10, 10]))
            .save(&p2)
            .unwrap();

        let a = read_image_metadata(&p1).unwrap();
        assert_eq!((a.width, a.height), (8, 5));
        assert_eq!(a.format, "PNG");
        assert_eq!(a.color_type, "Rgba8");
        assert_eq!(a.bits_per_pixel, 32);
        assert!(a.has_alpha);
        assert!(a.exif.is_empty());
        assert_eq!(a.file_size, std::fs::metadata(&p1).unwrap().len());

        let cmp = compare_image_metadata(&p1, &p2).unwrap();
        assert_eq!(cmp.right.format, "JPEG");
        assert_eq!(cmp.right.color_type, "Rgb8");
        let row = |k: &str| cmp.rows.iter().find(|r| r.key == k).unwrap().clone();
        assert!(row("dimensions").differs);
        assert_eq!(row("dimensions").left.as_deref(), Some("8 × 5"));
        assert!(row("format").differs);
        assert!(row("hasAlpha").differs);
        assert_eq!(
            cmp.differing_rows as usize,
            cmp.rows.iter().filter(|r| r.differs).count()
        );

        let json = serde_json::to_string(&cmp).unwrap();
        assert!(json.contains("\"differingRows\""));
        assert!(json.contains("\"bitsPerPixel\""));
        assert!(json.contains("\"hasAlpha\""));

        let same = compare_image_metadata(&p1, &p1).unwrap();
        assert_eq!(same.differing_rows, 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn exif_rows_union_and_one_sided_tags_differ() {
        let base = ImageMetadataDto {
            path: "a".into(),
            format: "JPEG".into(),
            width: 1,
            height: 1,
            color_type: "Rgb8".into(),
            bits_per_pixel: 24,
            has_alpha: false,
            file_size: 10,
            sha256: "x".into(),
            exif: vec![
                ExifTagDto {
                    key: "Tiff.Make".into(),
                    name: "Make".into(),
                    group: "Tiff".into(),
                    value: "\"Canon\"".into(),
                },
                ExifTagDto {
                    key: "Tiff.Model".into(),
                    name: "Model".into(),
                    group: "Tiff".into(),
                    value: "\"R5\"".into(),
                },
            ],
        };
        let mut other = base.clone();
        other.exif = vec![
            ExifTagDto {
                key: "Tiff.Make".into(),
                name: "Make".into(),
                group: "Tiff".into(),
                value: "\"Canon\"".into(),
            },
            ExifTagDto {
                key: "Exif.ISOSpeed".into(),
                name: "ISOSpeed".into(),
                group: "Exif".into(),
                value: "100".into(),
            },
        ];
        let rows = build_metadata_rows(&base, &other);
        let exif_rows: Vec<_> = rows.iter().filter(|r| r.group == "exif").collect();
        assert_eq!(exif_rows.len(), 3);
        let make = exif_rows.iter().find(|r| r.key == "Tiff.Make").unwrap();
        assert!(!make.differs);
        let model = exif_rows.iter().find(|r| r.key == "Tiff.Model").unwrap();
        assert!(model.differs && model.right.is_none());
        let iso = exif_rows.iter().find(|r| r.key == "Exif.ISOSpeed").unwrap();
        assert!(iso.differs && iso.left.is_none());
        assert!(rows
            .iter()
            .filter(|r| r.group == "basic")
            .all(|r| !r.differs));
    }

    #[test]
    fn extracts_exif_from_minimal_tiff_header_jpeg() {
        // Minimal JPEG: SOI + APP1 "Exif\0\0" + little-endian TIFF with IFD0 { Make = "ACME" } + EOI.
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
        tiff.extend_from_slice(&1u16.to_le_bytes()); // 1 entry
        tiff.extend_from_slice(&0x010Fu16.to_le_bytes()); // Make
        tiff.extend_from_slice(&2u16.to_le_bytes()); // ASCII
        tiff.extend_from_slice(&5u32.to_le_bytes()); // count incl. NUL
        tiff.extend_from_slice(&26u32.to_le_bytes()); // value offset
        tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        tiff.extend_from_slice(b"ACME\0");
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        jpeg.extend_from_slice(&app1);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);

        let tags = extract_exif_tags(&jpeg);
        let make = tags
            .iter()
            .find(|t| t.key == "Tiff.Make")
            .expect("Make tag");
        assert_eq!(make.name, "Make");
        assert!(make.value.contains("ACME"));
        assert!(extract_exif_tags(b"not an image").is_empty());
    }

    #[test]
    fn rejects_oversized_dimensions_and_diff_canvas() {
        assert!(check_image_dimensions(MAX_IMAGE_DIMENSION + 1, 10, "wide").is_err());
        assert!(check_image_dimensions(10_000, 10_000, "canvas").is_err()); // 100 MP > 64 MP
        assert!(check_image_dimensions(8_000, 8_000, "ok").is_ok()); // 64 MP == cap
    }

    #[test]
    fn decodes_base64_bounded_and_enforces_limit() {
        let raw = decode_base64_bounded("data:image/png;base64,SGVsbG8gV29ybGQ=", 64).unwrap();
        assert_eq!(raw, b"Hello World");
        let with_ws = decode_base64_bounded("SGVs\nbG8=", 64).unwrap();
        assert_eq!(with_ws, b"Hello");
        assert!(decode_base64_bounded("SGVsbG8gV29ybGQ=", 5).is_err());
        assert!(decode_base64_bounded("!!!not-base64!!!", 64).is_err());
    }

    #[test]
    fn auto_align_and_offset_diff_recover_shifted_image() {
        let mut left = RgbaImage::from_pixel(48, 48, image::Rgba([20, 20, 20, 255]));
        let mut right = RgbaImage::from_pixel(48, 48, image::Rgba([20, 20, 20, 255]));
        // Draw a rich 28x28 checkerboard block in left, shifted by (-3, -2) in right.
        for y in 10..38 {
            for x in 10..38 {
                let px = if ((x + y) / 2) % 2 == 0 {
                    image::Rgba([240, 80, 30, 255])
                } else {
                    image::Rgba([40, 180, 230, 255])
                };
                left.put_pixel(x, y, px);
                right.put_pixel(x - 3, y - 2, px);
            }
        }
        let aligned = auto_align_rgba(&left, &right, 8);
        assert_eq!((aligned.offset_x, aligned.offset_y), (3, 2));

        let (_, unaligned_stats) = diff_rgba_images_with_options(
            &left,
            &right,
            &ImageCompareOptions {
                tolerance: 2,
                diff_mode: ImageDiffMode::Heatmap,
                perceptual: true,
                ..Default::default()
            },
        );
        let (_, aligned_stats) = diff_rgba_images_with_options(
            &left,
            &right,
            &ImageCompareOptions {
                tolerance: 2,
                offset_x: aligned.offset_x,
                offset_y: aligned.offset_y,
                diff_mode: ImageDiffMode::Heatmap,
                perceptual: true,
                ..Default::default()
            },
        );
        // Unaligned has >500 interior diffs; aligned has only the 3px left + 2px top border overhang (234 px).
        assert_eq!(aligned_stats.mismatched_pixels, 3 * 48 + 2 * 48 - 6);
        assert!(unaligned_stats.mismatched_pixels > aligned_stats.mismatched_pixels);
    }
}
