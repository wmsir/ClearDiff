pub mod audio_wave;
pub mod file_info;
pub mod gallery;
mod psd_heif;
pub mod report;

pub use audio_wave::{
    compare_audio_waveforms, compare_decoded_audio, decode_aiff_bytes, decode_ieee_extended_80,
    decode_wav_bytes, AudioDiffRegion, AudioWaveformBin, AudioWaveformCompareResult,
    AudioWaveformMeta, DecodedAudio, DEFAULT_WAVEFORM_BINS, MAX_WAVEFORM_BINS, MIN_WAVEFORM_BINS,
    SILENCE_DBFS,
};
pub use file_info::{
    build_file_info_compare, compare_file_info, inspect_file_info, inspect_file_info_bytes,
    is_version_or_audio_path, FileInfoCompare, FileInfoSummary,
};
pub use gallery::{
    compare_image_folders_gallery, export_image_gallery_html, export_image_gallery_html_localized,
    ImageGalleryItem, ImageGalleryItemStatus, ImageGalleryReport, DEFAULT_GALLERY_MAX_IMAGES,
    DEFAULT_GALLERY_THUMB_DIM, MAX_GALLERY_IMAGES, MAX_GALLERY_THUMB_DIM, MIN_GALLERY_THUMB_DIM,
};
pub use psd_heif::{
    decode_psd_bytes, decode_psd_layers_only, detect_heif_avif_format, is_psd_bytes,
};
pub use report::{export_image_diff_html, export_image_diff_html_localized};

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::{Cursor, Read as _};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use cleardiff_core::{sha256_hex, validate_path, CoreError, CoreResult};
use image::codecs::gif::GifDecoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPDecoder;
use image::{
    AnimationDecoder, DynamicImage, GenericImageView, ImageDecoder, ImageEncoder, ImageFormat,
    RgbaImage,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub const MAX_ANIMATION_FRAMES: usize = 256;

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
    /// Primary-IFD EXIF orientation tag (1..=8) when present.
    #[serde(default)]
    pub exif_orientation: Option<u32>,
    /// Embedded ICC color profile name or description when present (PNG `iCCP`, JPEG `APP2`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icc_profile: Option<String>,
    /// Bits per color channel (e.g. 8, 16, 32) detected from decoded image color type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_depth: Option<u8>,
}

/// Axis-aligned Region of Interest (ROI) crop rectangle in image pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageRoiRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// One rectangular region override used by 3-way image composite merge export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageCompositeRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Source image for this region: `"base"`, `"left"`, or `"right"`.
    pub source: String,
}

/// Structural text/element diff summary populated when comparing SVG vector graphics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SvgDiffStats {
    pub left_elements: usize,
    pub right_elements: usize,
    pub left_lines: usize,
    pub right_lines: usize,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub identical_markup: bool,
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
    /// Structural SVG markup comparison stats when comparing `.svg` vector files.
    #[serde(default)]
    pub svg_diff_stats: Option<SvgDiffStats>,
    /// Number of pixels matched & ignored via `ImageCompareOptions::replaced_colors`.
    #[serde(default)]
    pub ignored_replaced_pixels: u64,
    /// Mean Structural Similarity Index (`0.0..=1.0`, rounded to 4 decimals) computed over
    /// overlapping aligned pixels via Rec.709 luminance 8×8 blocks.
    #[serde(default)]
    pub ssim: Option<f64>,
    /// Peak Signal-to-Noise Ratio in dB (`10 * log10(255^2 / MSE)` over overlapping RGB channels,
    /// rounded to 2 decimals); `None` when MSE == 0 (identical / infinite) or no overlap exists.
    #[serde(default)]
    pub psnr_db: Option<f64>,
}

/// One expected color replacement pair (`left_hex` -> `right_hex` within `tolerance`)
/// treated as matching/ignored during pixel comparison (e.g. theme/brand color swaps).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorReplacementPair {
    pub left_hex: String,
    pub right_hex: String,
    #[serde(default)]
    pub tolerance: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImageDiffMode {
    #[default]
    Highlight,
    Heatmap,
    Grayscale,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// Optional 0-based frame / page index for animated GIF/WebP or multi-page TIFF files.
    #[serde(default)]
    pub frame_index: Option<usize>,
    /// Expected color swap pairs ignored during pixel comparison.
    #[serde(default)]
    pub replaced_colors: Vec<ColorReplacementPair>,
    /// Optional Region of Interest (ROI) crop rectangle applied to both sides (or Left only when
    /// `right_roi` is also provided), clamped cleanly to image bounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roi: Option<ImageRoiRect>,
    /// Optional independent ROI crop rectangle applied to the Right image so matching components
    /// can be compared across differently sized screenshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_roi: Option<ImageRoiRect>,
}

fn default_include_sources() -> bool {
    true
}

fn default_one() -> usize {
    1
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
            frame_index: None,
            replaced_colors: Vec::new(),
            roi: None,
            right_roi: None,
        }
    }
}

/// Parses a hex color (`#RGB`, `#RRGGBB`, `#RRGGBBAA`, with or without leading `#`) into
/// `([r, g, b, a], has_explicit_alpha)`.
pub fn parse_hex_color(hex: &str) -> Option<([u8; 4], bool)> {
    let trimmed = hex.trim();
    let s = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let bytes = s.as_bytes();
    let hex_nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let hex_byte = |hi: u8, lo: u8| -> Option<u8> {
        Some((hex_nibble(hi)? << 4) | hex_nibble(lo)?)
    };
    match bytes.len() {
        3 => {
            let r = hex_nibble(bytes[0])? * 17;
            let g = hex_nibble(bytes[1])? * 17;
            let b = hex_nibble(bytes[2])? * 17;
            Some(([r, g, b, 255], false))
        }
        6 => {
            let r = hex_byte(bytes[0], bytes[1])?;
            let g = hex_byte(bytes[2], bytes[3])?;
            let b = hex_byte(bytes[4], bytes[5])?;
            Some(([r, g, b, 255], false))
        }
        8 => {
            let r = hex_byte(bytes[0], bytes[1])?;
            let g = hex_byte(bytes[2], bytes[3])?;
            let b = hex_byte(bytes[4], bytes[5])?;
            let a = hex_byte(bytes[6], bytes[7])?;
            Some(([r, g, b, a], true))
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct ParsedColorPair {
    left: [u8; 4],
    left_has_alpha: bool,
    right: [u8; 4],
    right_has_alpha: bool,
    tolerance: u8,
}

impl ParsedColorPair {
    #[inline]
    fn matches(&self, l_px: [u8; 4], r_px: [u8; 4], ignore_alpha: bool) -> bool {
        let tol = self.tolerance;
        let left_ok = l_px[0].abs_diff(self.left[0]) <= tol
            && l_px[1].abs_diff(self.left[1]) <= tol
            && l_px[2].abs_diff(self.left[2]) <= tol
            && (ignore_alpha || !self.left_has_alpha || l_px[3].abs_diff(self.left[3]) <= tol);
        if !left_ok {
            return false;
        }
        r_px[0].abs_diff(self.right[0]) <= tol
            && r_px[1].abs_diff(self.right[1]) <= tol
            && r_px[2].abs_diff(self.right[2]) <= tol
            && (ignore_alpha || !self.right_has_alpha || r_px[3].abs_diff(self.right[3]) <= tol)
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
    /// Total frames/pages detected on the left image (capped at [`MAX_ANIMATION_FRAMES`]).
    #[serde(default = "default_one")]
    pub left_frame_count: usize,
    /// Total frames/pages detected on the right image (capped at [`MAX_ANIMATION_FRAMES`]).
    #[serde(default = "default_one")]
    pub right_frame_count: usize,
    /// Effective 0-based frame/page index rendered for this comparison.
    #[serde(default)]
    pub active_frame_index: usize,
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
    /// Primary-IFD EXIF orientation tag (1..=8) when present.
    #[serde(default)]
    pub exif_orientation: Option<u32>,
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

/// Alias for [`ImageMetadataCompare`] supporting callers using the `*Result` suffix.
pub type ImageMetadataCompareResult = ImageMetadataCompare;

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
    frame_index: usize,
}

#[derive(Clone)]
struct DecodedCacheEntry {
    key: DecodedCacheKey,
    meta: ImageMetaDto,
    rgba: Arc<RgbaImage>,
    frame_count: usize,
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

fn cache_key_for_path(path: &Path, frame_index: usize) -> Option<DecodedCacheKey> {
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
        frame_index,
    })
}

/// Reads the primary-IFD EXIF `Orientation` tag (1..=8) from JPEG/TIFF/WebP/PNG containers.
pub fn read_exif_orientation(raw: &[u8]) -> Option<u32> {
    let mut cursor = Cursor::new(raw);
    let exif = exif::Reader::new().read_from_container(&mut cursor).ok()?;
    let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    let val = field.value.get_uint(0)?;
    (1..=8).contains(&val).then_some(val)
}

/// Applies the exact EXIF Orientation (1..=8) pixel transform to a decoded image.
pub fn apply_exif_orientation(img: DynamicImage, orientation: Option<u32>) -> DynamicImage {
    match orientation {
        Some(2) => img.fliph(),
        Some(3) => img.rotate180(),
        Some(4) => img.flipv(),
        Some(5) => img.rotate90().fliph(),
        Some(6) => img.rotate90(),
        Some(7) => img.rotate270().fliph(),
        Some(8) => img.rotate270(),
        _ => img,
    }
}

fn apply_exif_orientation_rgba(rgba: RgbaImage, orientation: Option<u32>) -> RgbaImage {
    match orientation {
        Some(2) => image::imageops::flip_horizontal(&rgba),
        Some(3) => image::imageops::rotate180(&rgba),
        Some(4) => image::imageops::flip_vertical(&rgba),
        Some(5) => image::imageops::flip_horizontal(&image::imageops::rotate90(&rgba)),
        Some(6) => image::imageops::rotate90(&rgba),
        Some(7) => image::imageops::flip_horizontal(&image::imageops::rotate270(&rgba)),
        Some(8) => image::imageops::rotate270(&rgba),
        _ => rgba,
    }
}

fn tiff_read_u16(raw: &[u8], off: usize, big_endian: bool) -> Option<u16> {
    let b: [u8; 2] = raw.get(off..off + 2)?.try_into().ok()?;
    Some(if big_endian {
        u16::from_be_bytes(b)
    } else {
        u16::from_le_bytes(b)
    })
}

fn tiff_read_u32(raw: &[u8], off: usize, big_endian: bool) -> Option<u32> {
    let b: [u8; 4] = raw.get(off..off + 4)?.try_into().ok()?;
    Some(if big_endian {
        u32::from_be_bytes(b)
    } else {
        u32::from_le_bytes(b)
    })
}

fn tiff_read_u64(raw: &[u8], off: usize, big_endian: bool) -> Option<u64> {
    let b: [u8; 8] = raw.get(off..off + 8)?.try_into().ok()?;
    Some(if big_endian {
        u64::from_be_bytes(b)
    } else {
        u64::from_le_bytes(b)
    })
}

/// Walks the TIFF / BigTIFF IFD chain (cycle-guarded, capped at [`MAX_ANIMATION_FRAMES`])
/// returning `(big_endian, is_big_tiff, ifd_offsets)`.
fn scan_tiff_ifd_offsets(raw: &[u8]) -> Option<(bool, bool, Vec<u64>)> {
    if raw.len() < 8 {
        return None;
    }
    let big_endian = match &raw[0..2] {
        b"II" => false,
        b"MM" => true,
        _ => return None,
    };
    let magic = tiff_read_u16(raw, 2, big_endian)?;
    let mut offsets = Vec::new();
    let mut visited = HashSet::new();
    let len = raw.len() as u64;

    if magic == 42 {
        let mut off = u64::from(tiff_read_u32(raw, 4, big_endian)?);
        while off != 0 && offsets.len() < MAX_ANIMATION_FRAMES && visited.insert(off) {
            if off.saturating_add(2) > len {
                break;
            }
            let off_u = usize::try_from(off).ok()?;
            let count = u64::from(tiff_read_u16(raw, off_u, big_endian)?);
            let next_pos = off
                .checked_add(2)?
                .checked_add(count.checked_mul(12)?)?;
            offsets.push(off);
            if next_pos.saturating_add(4) > len {
                break;
            }
            let next_u = usize::try_from(next_pos).ok()?;
            off = u64::from(tiff_read_u32(raw, next_u, big_endian)?);
        }
        (!offsets.is_empty()).then_some((big_endian, false, offsets))
    } else if magic == 43 && raw.len() >= 16 {
        let mut off = tiff_read_u64(raw, 8, big_endian)?;
        while off != 0 && offsets.len() < MAX_ANIMATION_FRAMES && visited.insert(off) {
            if off.saturating_add(8) > len {
                break;
            }
            let off_u = usize::try_from(off).ok()?;
            let count = tiff_read_u64(raw, off_u, big_endian)?;
            let next_pos = off
                .checked_add(8)?
                .checked_add(count.checked_mul(20)?)?;
            offsets.push(off);
            if next_pos.saturating_add(8) > len {
                break;
            }
            let next_u = usize::try_from(next_pos).ok()?;
            off = tiff_read_u64(raw, next_u, big_endian)?;
        }
        (!offsets.is_empty()).then_some((big_endian, true, offsets))
    } else {
        None
    }
}

fn decode_animation_frame<'a, D: AnimationDecoder<'a>>(
    decoder: D,
    requested_frame: usize,
    display: &str,
) -> CoreResult<(RgbaImage, usize)> {
    let mut selected: Option<RgbaImage> = None;
    let mut frame_count = 0usize;
    for frame_res in decoder.into_frames() {
        let frame = frame_res
            .map_err(|e| CoreError::ParseError(format!("解码动图帧失败 ({display}): {e}")))?;
        if frame_count <= requested_frame || selected.is_none() {
            selected = Some(frame.into_buffer());
        }
        frame_count += 1;
        if frame_count >= MAX_ANIMATION_FRAMES {
            break;
        }
    }
    let rgba = selected.ok_or_else(|| {
        CoreError::ParseError(format!("动图不包含任何有效帧 ({display})"))
    })?;
    Ok((rgba, frame_count.max(1)))
}

/// Returns bits per color channel from `image::ColorType` (e.g. 8, 16, 32).
pub fn color_type_bit_depth(color: image::ColorType) -> u8 {
    match color {
        image::ColorType::L8
        | image::ColorType::La8
        | image::ColorType::Rgb8
        | image::ColorType::Rgba8 => 8,
        image::ColorType::L16
        | image::ColorType::La16
        | image::ColorType::Rgb16
        | image::ColorType::Rgba16 => 16,
        image::ColorType::Rgb32F | image::ColorType::Rgba32F => 32,
        other => {
            let ch = u16::from(other.channel_count().max(1));
            (other.bits_per_pixel() / ch).min(255) as u8
        }
    }
}

fn sanitize_icc_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|&c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(160)
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn parse_icc_desc_tag(icc: &[u8]) -> Option<String> {
    if icc.len() < 132 {
        return None;
    }
    let tag_count = u32::from_be_bytes([icc[128], icc[129], icc[130], icc[131]]).min(1024) as usize;
    let table_end = 132usize.checked_add(tag_count.checked_mul(12)?)?;
    if table_end > icc.len() {
        return None;
    }

    for i in 0..tag_count {
        let off = 132 + i * 12;
        if &icc[off..off + 4] != b"desc" {
            continue;
        }
        let data_off = u32::from_be_bytes([icc[off + 4], icc[off + 5], icc[off + 6], icc[off + 7]])
            as usize;
        let data_len = u32::from_be_bytes([icc[off + 8], icc[off + 9], icc[off + 10], icc[off + 11]])
            as usize;
        let data_end = data_off.checked_add(data_len)?;
        let tag = icc.get(data_off..data_end)?;
        if tag.len() < 12 {
            return None;
        }

        // ICC v2 textDescriptionType ("desc")
        if &tag[0..4] == b"desc" {
            let ascii_len = u32::from_be_bytes([tag[8], tag[9], tag[10], tag[11]]) as usize;
            let end = 12usize.saturating_add(ascii_len).min(tag.len());
            let slice = &tag[12..end];
            let nul_pos = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
            let text = String::from_utf8_lossy(&slice[..nul_pos]);
            return sanitize_icc_name(&text);
        }

        // ICC v4 multiLocalizedUnicodeType ("mluc")
        if &tag[0..4] == b"mluc" && tag.len() >= 16 {
            let record_count =
                u32::from_be_bytes([tag[8], tag[9], tag[10], tag[11]]).min(64) as usize;
            let record_size =
                u32::from_be_bytes([tag[12], tag[13], tag[14], tag[15]]).max(12) as usize;
            let mut fallback: Option<String> = None;
            for r in 0..record_count {
                let roff = 16usize.checked_add(r.checked_mul(record_size)?)?;
                let rec = tag.get(roff..roff + 12)?;
                let lang = &rec[0..2];
                let str_len =
                    u32::from_be_bytes([rec[4], rec[5], rec[6], rec[7]]).min(1024) as usize;
                let str_off = u32::from_be_bytes([rec[8], rec[9], rec[10], rec[11]]) as usize;
                let Some(str_end) = str_off.checked_add(str_len) else {
                    continue;
                };
                let Some(raw_utf16) = tag.get(str_off..str_end) else {
                    continue;
                };
                let units: Vec<u16> = raw_utf16
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&c| u16::from_be_bytes(c))
                    .take_while(|&u| u != 0)
                    .collect();
                let decoded = String::from_utf16_lossy(&units);
                if let Some(clean) = sanitize_icc_name(&decoded) {
                    if lang.eq_ignore_ascii_case(b"en") {
                        return Some(clean);
                    }
                    if fallback.is_none() {
                        fallback = Some(clean);
                    }
                }
            }
            return fallback;
        }
    }
    None
}

fn extract_png_icc_profile(raw: &[u8]) -> Option<String> {
    const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if raw.len() < 8 || raw[..8] != PNG_SIG {
        return None;
    }
    let mut pos = 8usize;
    let mut chunks = 0usize;
    while pos.saturating_add(12) <= raw.len() && chunks < 4096 {
        chunks += 1;
        let len = u32::from_be_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]) as usize;
        let chunk_type = &raw[pos + 4..pos + 8];
        let data_start = pos + 8;
        let Some(data_end) = data_start.checked_add(len) else {
            break;
        };
        let Some(next_pos) = data_end.checked_add(4) else {
            break;
        };
        if next_pos > raw.len() {
            break;
        }
        if chunk_type == b"iCCP" {
            let chunk_data = &raw[data_start..data_end];
            let search_end = chunk_data.len().min(80);
            let nul_pos = chunk_data[..search_end]
                .iter()
                .position(|&b| b == 0)?;
            let name: String = chunk_data[..nul_pos]
                .iter()
                .map(|&b| char::from(b))
                .collect();
            return sanitize_icc_name(&name);
        }
        if chunk_type == b"IEND" {
            break;
        }
        pos = next_pos;
    }
    None
}

fn extract_jpeg_icc_profile(raw: &[u8]) -> Option<String> {
    if raw.len() < 4 || raw[0] != 0xFF || raw[1] != 0xD8 {
        return None;
    }
    const ICC_MARKER: &[u8] = b"ICC_PROFILE\0";
    const MAX_ICC_BYTES: usize = 8 * 1024 * 1024;

    let mut chunks: BTreeMap<u8, &[u8]> = BTreeMap::new();
    let mut total_bytes = 0usize;
    let mut expected_count: Option<u8> = None;

    let mut pos = 2usize;
    let mut segments = 0usize;
    while pos + 1 < raw.len() && segments < 4096 {
        segments += 1;
        while pos < raw.len() && raw[pos] != 0xFF {
            pos += 1;
        }
        while pos < raw.len() && raw[pos] == 0xFF {
            pos += 1;
        }
        if pos >= raw.len() {
            break;
        }
        let marker = raw[pos];
        pos += 1;
        // Stop at End of Image (0xD9) or Start of Scan (0xDA)
        if marker == 0xD9 || marker == 0xDA || marker == 0x00 {
            break;
        }
        // Standalone markers with no payload length
        if matches!(marker, 0x01 | 0xD0..=0xD8) {
            continue;
        }
        if pos + 2 > raw.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([raw[pos], raw[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > raw.len() {
            break;
        }
        let payload = &raw[pos + 2..pos + seg_len];
        pos += seg_len;

        if marker == 0xE2 && payload.len() >= 14 && payload.starts_with(ICC_MARKER) {
            let seq_no = payload[12];
            let count = payload[13];
            if seq_no >= 1 && count >= 1 && seq_no <= count {
                let body = &payload[14..];
                if total_bytes.saturating_add(body.len()) <= MAX_ICC_BYTES {
                    expected_count.get_or_insert(count);
                    if chunks.insert(seq_no, body).is_none() {
                        total_bytes = total_bytes.saturating_add(body.len());
                    }
                }
            }
        }
    }

    if chunks.is_empty() {
        return None;
    }
    let count = expected_count.unwrap_or(1);
    let mut assembled = Vec::with_capacity(total_bytes);
    for seq in 1..=count {
        if let Some(part) = chunks.get(&seq) {
            assembled.extend_from_slice(part);
        }
    }
    if assembled.is_empty() {
        for part in chunks.values() {
            assembled.extend_from_slice(part);
        }
    }
    parse_icc_desc_tag(&assembled)
}

/// Extracts embedded ICC color profile description cleanly from PNG `iCCP` chunks and JPEG `APP2`
/// (`ICC_PROFILE\0`) `desc` / `mluc` tags.
pub fn extract_icc_profile(raw: &[u8]) -> Option<String> {
    if raw.len() >= 8 && raw[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return extract_png_icc_profile(raw);
    }
    if raw.len() >= 4 && raw[0] == 0xFF && raw[1] == 0xD8 {
        return extract_jpeg_icc_profile(raw);
    }
    None
}

/// Clamps an [`ImageRoiRect`] cleanly to `[0..img_w) × [0..img_h)` so width and height are always
/// at least 1 pixel whenever the image is non-empty.
pub fn clamp_roi_rect(roi: ImageRoiRect, img_w: u32, img_h: u32) -> ImageRoiRect {
    if img_w == 0 || img_h == 0 {
        return ImageRoiRect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
    }
    let x = roi.x.min(img_w.saturating_sub(1));
    let y = roi.y.min(img_h.saturating_sub(1));
    let max_w = img_w.saturating_sub(x).max(1);
    let max_h = img_h.saturating_sub(y).max(1);
    let width = roi.width.max(1).min(max_w);
    let height = roi.height.max(1).min(max_h);
    ImageRoiRect {
        x,
        y,
        width,
        height,
    }
}

/// Crops an `RgbaImage` to `roi` (clamped cleanly to image bounds via [`clamp_roi_rect`]).
pub fn crop_rgba_roi(img: &RgbaImage, roi: ImageRoiRect) -> RgbaImage {
    let (img_w, img_h) = img.dimensions();
    if img_w == 0 || img_h == 0 {
        return img.clone();
    }
    let r = clamp_roi_rect(roi, img_w, img_h);
    if r.x == 0 && r.y == 0 && r.width == img_w && r.height == img_h {
        return img.clone();
    }
    let src_raw = img.as_raw();
    let src_stride = (img_w as usize) * 4;
    let dst_stride = (r.width as usize) * 4;
    let mut dst = vec![0u8; dst_stride * (r.height as usize)];
    let x_byte = (r.x as usize) * 4;
    for row in 0..(r.height as usize) {
        let src_off = ((r.y as usize) + row) * src_stride + x_byte;
        let dst_off = row * dst_stride;
        dst[dst_off..dst_off + dst_stride]
            .copy_from_slice(&src_raw[src_off..src_off + dst_stride]);
    }
    RgbaImage::from_raw(r.width, r.height, dst).unwrap_or_else(|| RgbaImage::new(r.width, r.height))
}

struct DecodedRaster {
    rgba: RgbaImage,
    format: String,
    color_type: String,
    exif_orientation: Option<u32>,
    icc_profile: Option<String>,
    bit_depth: Option<u8>,
    frame_count: usize,
    /// True when pixel buffer differs from raw file bytes (rotated or non-primary frame).
    transformed_pixels: bool,
}

fn decode_raster_frame(raw: &[u8], display: &str, requested_frame: usize) -> CoreResult<DecodedRaster> {
    let icc_profile = extract_icc_profile(raw);

    // Native Photoshop PSD / PSB (8BPS v1/v2) composite image decoder
    if psd_heif::is_psd_bytes(raw) {
        let hdr = psd_heif::parse_psd_header(raw, display)?;
        let rgba = psd_heif::decode_psd_bytes(raw, display)?;
        let (color_type, _, _) = psd_heif::psd_color_type_info(&hdr);
        return Ok(DecodedRaster {
            rgba,
            format: psd_heif::psd_format_label(hdr.version).to_string(),
            color_type,
            exif_orientation: None,
            icc_profile,
            bit_depth: Some(hdr.depth.min(255) as u8),
            frame_count: 1,
            transformed_pixels: true,
        });
    }

    let heif_avif_hint = psd_heif::detect_heif_avif_format(display, raw);

    let reader_res = image::ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .map_err(|e| CoreError::ParseError(format!("识别图片格式失败 ({display}): {e}")));
    let mut reader = match reader_res {
        Ok(r) => r,
        Err(err) => {
            if let Some(fmt) = heif_avif_hint {
                let rgba = psd_heif::decode_heif_avif_fallback(raw, fmt, display)?;
                return Ok(DecodedRaster {
                    rgba,
                    format: fmt.to_string(),
                    color_type: "Rgba8".to_string(),
                    exif_orientation: read_exif_orientation(raw),
                    icc_profile,
                    bit_depth: Some(8),
                    frame_count: 1,
                    transformed_pixels: true,
                });
            }
            return Err(err);
        }
    };
    let detected_fmt = reader.format();
    let format = detected_fmt
        .map(format_name)
        .unwrap_or_else(|| "UNKNOWN".into());

    // Multi-frame GIF via GifDecoder + AnimationDecoder
    if detected_fmt == Some(ImageFormat::Gif) {
        let mut gif_dec = GifDecoder::new(Cursor::new(raw))
            .map_err(|e| CoreError::ParseError(format!("读取 GIF 头失败 ({display}): {e}")))?;
        let (hdr_w, hdr_h) = gif_dec.dimensions();
        check_image_dimensions(hdr_w, hdr_h, display)?;
        gif_dec
            .set_limits(image_limits())
            .map_err(|e| CoreError::FileTooLarge(format!("GIF 超出安全尺寸限制 ({display}): {e}")))?;
        let (rgba, frame_count) = decode_animation_frame(gif_dec, requested_frame, display)?;
        let (w, h) = rgba.dimensions();
        check_image_dimensions(w, h, display)?;
        return Ok(DecodedRaster {
            rgba,
            format,
            color_type: "Rgba8".to_string(),
            exif_orientation: None,
            icc_profile,
            bit_depth: Some(8),
            frame_count,
            transformed_pixels: frame_count > 1,
        });
    }

    // Animated WebP via WebPDecoder + AnimationDecoder
    if detected_fmt == Some(ImageFormat::WebP) {
        if let Ok(mut webp_dec) = WebPDecoder::new(Cursor::new(raw)) {
            if webp_dec.has_animation() {
                let (hdr_w, hdr_h) = webp_dec.dimensions();
                check_image_dimensions(hdr_w, hdr_h, display)?;
                webp_dec.set_limits(image_limits()).map_err(|e| {
                    CoreError::FileTooLarge(format!("WebP 超出安全尺寸限制 ({display}): {e}"))
                })?;
                let orientation = read_exif_orientation(raw);
                let (raw_rgba, frame_count) =
                    decode_animation_frame(webp_dec, requested_frame, display)?;
                let rgba = apply_exif_orientation_rgba(raw_rgba, orientation);
                let (w, h) = rgba.dimensions();
                check_image_dimensions(w, h, display)?;
                return Ok(DecodedRaster {
                    rgba,
                    format,
                    color_type: "Rgba8".to_string(),
                    exif_orientation: orientation,
                    icc_profile,
                    bit_depth: Some(8),
                    frame_count,
                    transformed_pixels: true,
                });
            }
        }
    }

    // Multi-page TIFF: walk IFD chain and retarget IFD0 pointer for requested page
    if detected_fmt == Some(ImageFormat::Tiff) {
        if let Some((big_endian, is_big_tiff, offsets)) = scan_tiff_ifd_offsets(raw) {
            let frame_count = offsets.len();
            let actual_idx = requested_frame.min(frame_count.saturating_sub(1));
            if frame_count > 1 && actual_idx > 0 {
                let mut patched = raw.to_vec();
                let target_off = offsets[actual_idx];
                if is_big_tiff {
                    let bytes = if big_endian {
                        target_off.to_be_bytes()
                    } else {
                        target_off.to_le_bytes()
                    };
                    patched[8..16].copy_from_slice(&bytes);
                } else {
                    let off32 = u32::try_from(target_off).map_err(|_| {
                        CoreError::ParseError(format!("TIFF 页偏移溢出 ({display})"))
                    })?;
                    let bytes = if big_endian {
                        off32.to_be_bytes()
                    } else {
                        off32.to_le_bytes()
                    };
                    patched[4..8].copy_from_slice(&bytes);
                }
                let mut p_reader =
                    image::ImageReader::with_format(Cursor::new(&patched), ImageFormat::Tiff);
                p_reader.limits(image_limits());
                let dec = p_reader.into_decoder().map_err(|e| {
                    CoreError::ParseError(format!("读取 TIFF 第 {} 页失败 ({display}): {e}", actual_idx + 1))
                })?;
                let (hdr_w, hdr_h) = dec.dimensions();
                check_image_dimensions(hdr_w, hdr_h, display)?;
                let dyn_img = DynamicImage::from_decoder(dec).map_err(|e| {
                    CoreError::ParseError(format!("解码 TIFF 第 {} 页失败 ({display}): {e}", actual_idx + 1))
                })?;
                let orientation = read_exif_orientation(&patched);
                let color = dyn_img.color();
                let color_type = format!("{color:?}");
                let bit_depth = Some(color_type_bit_depth(color));
                let oriented = apply_exif_orientation(dyn_img, orientation);
                let (w, h) = oriented.dimensions();
                check_image_dimensions(w, h, display)?;
                return Ok(DecodedRaster {
                    rgba: oriented.into_rgba8(),
                    format,
                    color_type,
                    exif_orientation: orientation,
                    icc_profile,
                    bit_depth,
                    frame_count,
                    transformed_pixels: true,
                });
            }
            // Page 0 of single- or multi-page TIFF
            reader.limits(image_limits());
            let dec = reader
                .into_decoder()
                .map_err(|e| CoreError::ParseError(format!("读取图片头失败 ({display}): {e}")))?;
            let (hdr_w, hdr_h) = dec.dimensions();
            check_image_dimensions(hdr_w, hdr_h, display)?;
            let dyn_img = DynamicImage::from_decoder(dec)
                .map_err(|e| CoreError::ParseError(format!("解码图片失败 ({display}): {e}")))?;
            let orientation = read_exif_orientation(raw);
            let color = dyn_img.color();
            let color_type = format!("{color:?}");
            let bit_depth = Some(color_type_bit_depth(color));
            let oriented = apply_exif_orientation(dyn_img, orientation);
            let (w, h) = oriented.dimensions();
            check_image_dimensions(w, h, display)?;
            return Ok(DecodedRaster {
                rgba: oriented.into_rgba8(),
                format,
                color_type,
                exif_orientation: orientation,
                icc_profile,
                bit_depth,
                frame_count,
                transformed_pixels: true,
            });
        }
    }

    // Standard single-frame raster (JPEG / PNG / BMP / ICO / static WebP / fallback)
    reader.limits(image_limits());
    let native_res: CoreResult<(DynamicImage, String, u8)> = (|| {
        let decoder = reader
            .into_decoder()
            .map_err(|e| CoreError::ParseError(format!("读取图片头失败 ({display}): {e}")))?;
        let (hdr_w, hdr_h) = decoder.dimensions();
        check_image_dimensions(hdr_w, hdr_h, display)?;
        let dyn_img = DynamicImage::from_decoder(decoder)
            .map_err(|e| CoreError::ParseError(format!("解码图片失败 ({display}): {e}")))?;
        let color = dyn_img.color();
        let color_type = format!("{color:?}");
        let bit_depth = color_type_bit_depth(color);
        Ok((dyn_img, color_type, bit_depth))
    })();

    let (dyn_img, color_type, bit_depth) = match native_res {
        Ok(ok) => ok,
        Err(err) => {
            if let Some(fmt) = heif_avif_hint {
                let rgba = psd_heif::decode_heif_avif_fallback(raw, fmt, display)?;
                return Ok(DecodedRaster {
                    rgba,
                    format: fmt.to_string(),
                    color_type: "Rgba8".to_string(),
                    exif_orientation: read_exif_orientation(raw),
                    icc_profile,
                    bit_depth: Some(8),
                    frame_count: 1,
                    transformed_pixels: true,
                });
            }
            return Err(err);
        }
    };
    let orientation = read_exif_orientation(raw);
    let rotated = orientation.is_some_and(|o| (2..=8).contains(&o));
    let oriented = apply_exif_orientation(dyn_img, orientation);
    let (width, height) = oriented.dimensions();
    check_image_dimensions(width, height, display)?;
    Ok(DecodedRaster {
        rgba: oriented.into_rgba8(),
        format,
        color_type,
        exif_orientation: orientation,
        icc_profile,
        bit_depth: Some(bit_depth),
        frame_count: 1,
        transformed_pixels: rotated,
    })
}

// ---------------------------------------------------------------------------
// Intrinsic SVG vector support
// ---------------------------------------------------------------------------

fn is_svg_path_or_bytes(path_or_name: &str, raw: &[u8]) -> bool {
    if Path::new(path_or_name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
    {
        return true;
    }
    let head = &raw[..raw.len().min(4096)];
    let head = head.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(head);
    let Ok(text) = std::str::from_utf8(head) else {
        return false;
    };
    let trimmed = text.trim_start();
    if !trimmed.starts_with('<') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.contains("<svg")
        && (lower.starts_with("<svg")
            || lower.starts_with("<?xml")
            || lower.starts_with("<!doctype")
            || lower.starts_with("<!--"))
}

fn parse_svg_length_px(raw: &str) -> Option<f64> {
    let t = raw.trim();
    if t.is_empty() || t.ends_with('%') {
        return None;
    }
    let (num_str, scale) = if let Some(v) = t.strip_suffix("px") {
        (v, 1.0)
    } else if let Some(v) = t.strip_suffix("pt") {
        (v, 96.0 / 72.0)
    } else if let Some(v) = t.strip_suffix("pc") {
        (v, 16.0)
    } else if let Some(v) = t.strip_suffix("in") {
        (v, 96.0)
    } else if let Some(v) = t.strip_suffix("cm") {
        (v, 96.0 / 2.54)
    } else if let Some(v) = t.strip_suffix("mm") {
        (v, 96.0 / 25.4)
    } else {
        (t, 1.0)
    };
    let n = num_str.trim().parse::<f64>().ok()?;
    (n.is_finite() && n > 0.0).then_some(n * scale)
}

fn extract_svg_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let key = &tag[key_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b'"' && bytes[i] != b'\'') {
            continue;
        }
        let q = bytes[i];
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != q {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let val = &tag[val_start..i];
        i += 1;
        if key.eq_ignore_ascii_case(name) {
            return Some(val);
        }
    }
    None
}

/// Parses intrinsic `(width, height)` from an SVG document's `<svg>` root element (`width`,
/// `height`, and `viewBox` attributes), falling back to `(300, 150)` per the SVG specification.
pub fn parse_svg_dimensions(raw: &[u8]) -> (u32, u32) {
    let head = &raw[..raw.len().min(16 * 1024)];
    let text = String::from_utf8_lossy(head);
    let lower = text.to_ascii_lowercase();
    let Some(svg_pos) = lower.find("<svg") else {
        return (300, 150);
    };
    let rest = &text[svg_pos..];
    let Some(end_pos) = rest.find('>') else {
        return (300, 150);
    };
    let tag = &rest[..=end_pos];

    let attr_w = extract_svg_attr(tag, "width").and_then(parse_svg_length_px);
    let attr_h = extract_svg_attr(tag, "height").and_then(parse_svg_length_px);
    let viewbox = extract_svg_attr(tag, "viewBox").and_then(|vb| {
        let nums: Vec<f64> = vb
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f64>().ok())
            .collect();
        if nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0 {
            Some((nums[2], nums[3]))
        } else {
            None
        }
    });

    let (wf, hf) = match (attr_w, attr_h, viewbox) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some((vw, vh))) => (w, w * vh / vw),
        (None, Some(h), Some((vw, vh))) => (h * vw / vh, h),
        (None, None, Some((vw, vh))) => (vw, vh),
        (Some(w), None, None) => (w, 150.0),
        (None, Some(h), None) => (300.0, h),
        (None, None, None) => (300.0, 150.0),
    };
    let w = (wf.round() as u32).clamp(1, MAX_IMAGE_DIMENSION);
    let h = (hf.round() as u32).clamp(1, MAX_IMAGE_DIMENSION);
    (w, h)
}

fn encode_svg_data_url(raw: &[u8]) -> String {
    const PREFIX: &str = "data:image/svg+xml;base64,";
    let mut out = String::with_capacity(PREFIX.len() + raw.len().div_ceil(3) * 4);
    out.push_str(PREFIX);
    base64::engine::general_purpose::STANDARD.encode_string(raw, &mut out);
    out
}

fn normalize_svg_structural_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Split minified adjacent tags (`><`) into individual structural elements.
        let mut start = 0usize;
        for (i, pair) in trimmed.as_bytes().windows(2).enumerate() {
            if pair == b"><" {
                let seg = trimmed[start..=i].trim();
                if !seg.is_empty() {
                    lines.push(seg.to_string());
                }
                start = i + 1;
            }
        }
        let tail = trimmed[start..].trim();
        if !tail.is_empty() {
            lines.push(tail.to_string());
        }
    }
    lines
}

fn count_svg_elements(text: &str) -> usize {
    text.as_bytes()
        .windows(2)
        .filter(|w| w[0] == b'<' && w[1].is_ascii_alphabetic())
        .count()
}

fn compute_svg_diff_stats(left_raw: &[u8], right_raw: &[u8]) -> SvgDiffStats {
    let left_text = String::from_utf8_lossy(left_raw);
    let right_text = String::from_utf8_lossy(right_raw);
    let left_elements = count_svg_elements(&left_text);
    let right_elements = count_svg_elements(&right_text);
    let left_lines = normalize_svg_structural_lines(&left_text);
    let right_lines = normalize_svg_structural_lines(&right_text);
    let identical_markup = left_lines == right_lines;

    if identical_markup {
        return SvgDiffStats {
            left_elements,
            right_elements,
            left_lines: left_lines.len(),
            right_lines: right_lines.len(),
            added_lines: 0,
            removed_lines: 0,
            identical_markup: true,
        };
    }

    // Multiset line-frequency diff (O(N), handles arbitrary large SVGs without O(N^2) LCS blowup).
    let mut left_freq: BTreeMap<&str, usize> = BTreeMap::new();
    for line in &left_lines {
        *left_freq.entry(line.as_str()).or_insert(0) += 1;
    }
    let mut right_freq: BTreeMap<&str, usize> = BTreeMap::new();
    for line in &right_lines {
        *right_freq.entry(line.as_str()).or_insert(0) += 1;
    }
    let mut removed_lines = 0usize;
    for (k, &lc) in &left_freq {
        let rc = right_freq.get(k).copied().unwrap_or(0);
        removed_lines += lc.saturating_sub(rc);
    }
    let mut added_lines = 0usize;
    for (k, &rc) in &right_freq {
        let lc = left_freq.get(k).copied().unwrap_or(0);
        added_lines += rc.saturating_sub(lc);
    }

    SvgDiffStats {
        left_elements,
        right_elements,
        left_lines: left_lines.len(),
        right_lines: right_lines.len(),
        added_lines,
        removed_lines,
        identical_markup: false,
    }
}

fn build_svg_meta(raw: &[u8], display: String, include_source: bool) -> ImageMetaDto {
    let (width, height) = parse_svg_dimensions(raw);
    let data_url = if include_source {
        encode_svg_data_url(raw)
    } else {
        String::new()
    };
    ImageMetaDto {
        path: display,
        width,
        height,
        format: "SVG".to_string(),
        color_type: "Vector".to_string(),
        file_size: raw.len() as u64,
        sha256: sha256_hex(raw),
        data_url,
        exif_orientation: None,
        icc_profile: None,
        bit_depth: None,
    }
}

fn build_svg_overlay_preview(
    left_w: u32,
    left_h: u32,
    right_w: u32,
    right_h: u32,
    left_url: &str,
    right_url: &str,
) -> String {
    let w = left_w.max(right_w).max(1);
    let h = left_h.max(right_h).max(1);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><rect width="100%" height="100%" fill="transparent"/><image href="{left_url}" width="{left_w}" height="{left_h}" opacity="0.55"/><image href="{right_url}" width="{right_w}" height="{right_h}" opacity="0.55"/></svg>"#
    );
    encode_svg_data_url(svg.as_bytes())
}

fn load_image_info(path: &Path, frame_index: usize) -> CoreResult<(ImageMetaDto, Arc<RgbaImage>, usize)> {
    let key_opt = cache_key_for_path(path, frame_index);
    if let Some(ref key) = key_opt {
        if let Ok(mut guard) = decoded_image_cache().lock() {
            if let Some(pos) = guard.iter().position(|e| &e.key == key) {
                if let Some(hit) = guard.remove(pos) {
                    let out = (hit.meta.clone(), Arc::clone(&hit.rgba), hit.frame_count);
                    guard.push_front(hit);
                    return Ok(out);
                }
            }
        }
    }

    let raw = read_validated(path)?;
    let display = cleardiff_core::clean_display_path(path);
    let decoded = decode_raster_frame(&raw, &display, frame_index)?;
    let (width, height) = decoded.rgba.dimensions();
    let rgba = Arc::new(decoded.rgba);
    let mime = match decoded.format.as_str() {
        "JPEG" => "image/jpeg",
        "GIF" => "image/gif",
        "WEBP" => "image/webp",
        "BMP" => "image/bmp",
        "ICO" => "image/x-icon",
        _ => "image/png",
    };
    let data_url = if !decoded.transformed_pixels
        && matches!(
            decoded.format.as_str(),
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
        format: decoded.format,
        color_type: decoded.color_type,
        file_size: raw.len() as u64,
        sha256: sha256_hex(&raw),
        data_url,
        exif_orientation: decoded.exif_orientation,
        icc_profile: decoded.icc_profile,
        bit_depth: decoded.bit_depth,
    };
    let frame_count = decoded.frame_count;

    if let Some(key) = key_opt {
        let entry = DecodedCacheEntry {
            key,
            meta: meta.clone(),
            rgba: Arc::clone(&rgba),
            frame_count,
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

    Ok((meta, rgba, frame_count))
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

const SSIM_C1: f64 = 6.5025; // (0.01 * 255)^2
const SSIM_C2: f64 = 58.5225; // (0.03 * 255)^2

#[derive(Default, Clone, Copy)]
struct SsimBlockAcc {
    sx: f64,
    sy: f64,
    sxx: f64,
    syy: f64,
    sxy: f64,
}

impl SsimBlockAcc {
    #[inline]
    fn finish_ssim(&self, n: f64) -> f64 {
        let mu_x = self.sx / n;
        let mu_y = self.sy / n;
        let var_x = (self.sxx / n - mu_x * mu_x).max(0.0);
        let var_y = (self.syy / n - mu_y * mu_y).max(0.0);
        let cov_xy = self.sxy / n - mu_x * mu_y;
        let num = (2.0 * mu_x * mu_y + SSIM_C1) * (2.0 * cov_xy + SSIM_C2);
        let den = (mu_x * mu_x + mu_y * mu_y + SSIM_C1) * (var_x + var_y + SSIM_C2);
        if den > 0.0 {
            num / den
        } else {
            1.0
        }
    }
}

#[inline]
fn rec709_luma(r: u8, g: u8, b: u8) -> f64 {
    0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)
}

#[allow(clippy::too_many_arguments)]
fn compute_band_ssim_psnr(
    l_raw: &[u8],
    r_raw: &[u8],
    lw_u: usize,
    rw_u: usize,
    lx0: usize,
    ly0: usize,
    rx0: usize,
    ry0: usize,
    ov_w: usize,
    ov_h: usize,
    by_idx: usize,
    accs: &mut [SsimBlockAcc],
) -> (f64, u64) {
    let by = by_idx * 8;
    let bh = (ov_h - by).min(8);
    let num_block_cols = ov_w.div_ceil(8);
    let mut band_sse_rgb = 0u64;

    for dy in 0..bh {
        let l_row_base = (ly0 + by + dy) * lw_u + lx0;
        let r_row_base = (ry0 + by + dy) * rw_u + rx0;
        for (bx_idx, acc) in accs.iter_mut().enumerate().take(num_block_cols) {
            let bx = bx_idx * 8;
            let bw = (ov_w - bx).min(8);
            let mut sx = 0.0f64;
            let mut sy = 0.0f64;
            let mut sxx = 0.0f64;
            let mut syy = 0.0f64;
            let mut sxy = 0.0f64;
            let l_start = (l_row_base + bx) * 4;
            let r_start = (r_row_base + bx) * 4;
            let l_seg = &l_raw[l_start..l_start + bw * 4];
            let r_seg = &r_raw[r_start..r_start + bw * 4];
            for (lp, rp) in l_seg.as_chunks::<4>().0.iter().zip(r_seg.as_chunks::<4>().0) {
                let dr = i32::from(lp[0]) - i32::from(rp[0]);
                let dg = i32::from(lp[1]) - i32::from(rp[1]);
                let db = i32::from(lp[2]) - i32::from(rp[2]);
                band_sse_rgb += (dr * dr + dg * dg + db * db) as u64;
                let lx = rec709_luma(lp[0], lp[1], lp[2]);
                let ly = rec709_luma(rp[0], rp[1], rp[2]);
                sx += lx;
                sy += ly;
                sxx += lx * lx;
                syy += ly * ly;
                sxy += lx * ly;
            }
            if dy == 0 {
                *acc = SsimBlockAcc {
                    sx,
                    sy,
                    sxx,
                    syy,
                    sxy,
                };
            } else {
                acc.sx += sx;
                acc.sy += sy;
                acc.sxx += sxx;
                acc.syy += syy;
                acc.sxy += sxy;
            }
        }
    }

    let mut band_weighted_ssim = 0.0f64;
    for (bx_idx, acc) in accs.iter().enumerate().take(num_block_cols) {
        let bw = (ov_w - bx_idx * 8).min(8);
        let n = (bw * bh) as f64;
        band_weighted_ssim += acc.finish_ssim(n) * n;
    }
    (band_weighted_ssim, band_sse_rgb)
}

/// Computes perceptual SSIM (`0.0..=1.0`, rounded to 4 decimals) and RGB PSNR in dB
/// (rounded to 2 decimals; `None` when MSE == 0) over the aligned overlapping region of two
/// RGBA images where `right` is shifted by `(offset_x, offset_y)` relative to `left`.
pub fn compute_image_quality_metrics(
    left: &RgbaImage,
    right: &RgbaImage,
    offset_x: i32,
    offset_y: i32,
) -> (Option<f64>, Option<f64>) {
    let (lw, lh) = left.dimensions();
    let (rw, rh) = right.dimensions();
    let ox_i = i64::from(offset_x);
    let oy_i = i64::from(offset_y);
    let x_start = ox_i.max(0);
    let x_end = i64::from(lw).min(i64::from(rw) + ox_i);
    let y_start = oy_i.max(0);
    let y_end = i64::from(lh).min(i64::from(rh) + oy_i);
    if x_end <= x_start || y_end <= y_start {
        return (None, None);
    }

    let ov_w = (x_end - x_start) as usize;
    let ov_h = (y_end - y_start) as usize;
    let lx0 = x_start as usize;
    let ly0 = y_start as usize;
    let rx0 = (x_start - ox_i) as usize;
    let ry0 = (y_start - oy_i) as usize;
    let lw_u = lw as usize;
    let rw_u = rw as usize;
    let l_raw = left.as_raw();
    let r_raw = right.as_raw();
    let total_overlap = (ov_w as u64) * (ov_h as u64);

    let (total_weighted_ssim, total_sse_rgb) = if ov_w < 8 || ov_h < 8 {
        let mut acc = SsimBlockAcc::default();
        let mut sse_rgb = 0u64;
        for dy in 0..ov_h {
            let l_start = ((ly0 + dy) * lw_u + lx0) * 4;
            let r_start = ((ry0 + dy) * rw_u + rx0) * 4;
            let l_seg = &l_raw[l_start..l_start + ov_w * 4];
            let r_seg = &r_raw[r_start..r_start + ov_w * 4];
            for (lp, rp) in l_seg.as_chunks::<4>().0.iter().zip(r_seg.as_chunks::<4>().0) {
                let dr = i32::from(lp[0]) - i32::from(rp[0]);
                let dg = i32::from(lp[1]) - i32::from(rp[1]);
                let db = i32::from(lp[2]) - i32::from(rp[2]);
                sse_rgb += (dr * dr + dg * dg + db * db) as u64;
                let lx = rec709_luma(lp[0], lp[1], lp[2]);
                let ly = rec709_luma(rp[0], rp[1], rp[2]);
                acc.sx += lx;
                acc.sy += ly;
                acc.sxx += lx * lx;
                acc.syy += ly * ly;
                acc.sxy += lx * ly;
            }
        }
        let n = total_overlap as f64;
        (acc.finish_ssim(n) * n, sse_rgb)
    } else {
        let num_block_rows = ov_h.div_ceil(8);
        let num_block_cols = ov_w.div_ceil(8);
        if total_overlap >= 16_384 {
            (0..num_block_rows)
                .into_par_iter()
                .map_init(
                    || vec![SsimBlockAcc::default(); num_block_cols],
                    |accs, by_idx| {
                        compute_band_ssim_psnr(
                            l_raw, r_raw, lw_u, rw_u, lx0, ly0, rx0, ry0, ov_w, ov_h, by_idx, accs,
                        )
                    },
                )
                .reduce(|| (0.0f64, 0u64), |(s1, e1), (s2, e2)| (s1 + s2, e1 + e2))
        } else {
            let mut accs = vec![SsimBlockAcc::default(); num_block_cols];
            let mut sum_ssim = 0.0f64;
            let mut sum_sse = 0u64;
            for by_idx in 0..num_block_rows {
                let (bs, be) = compute_band_ssim_psnr(
                    l_raw, r_raw, lw_u, rw_u, lx0, ly0, rx0, ry0, ov_w, ov_h, by_idx, &mut accs,
                );
                sum_ssim += bs;
                sum_sse += be;
            }
            (sum_ssim, sum_sse)
        }
    };

    if total_sse_rgb == 0 {
        return (Some(1.0), None);
    }

    let raw_ssim = (total_weighted_ssim / (total_overlap as f64)).clamp(0.0, 1.0);
    let ssim = Some((raw_ssim * 10_000.0).round() / 10_000.0);

    let mse = (total_sse_rgb as f64) / (3.0 * (total_overlap as f64));
    let raw_psnr = 10.0 * ((255.0_f64 * 255.0_f64) / mse).log10();
    let psnr_db = Some((raw_psnr.max(0.0) * 100.0).round() / 100.0);

    (ssim, psnr_db)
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
    let (ssim, psnr_db) = compute_image_quality_metrics(left, right, 0, 0);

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
            svg_diff_stats: None,
            ignored_replaced_pixels: 0,
            ssim,
            psnr_db,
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
    let left_cropped = opts.roi.map(|r| crop_rgba_roi(left, r));
    let right_cropped = opts.right_roi.or(opts.roi).map(|r| crop_rgba_roi(right, r));
    let left = left_cropped.as_ref().unwrap_or(left);
    let right = right_cropped.as_ref().unwrap_or(right);

    let ox = opts.offset_x.clamp(-2048, 2048);
    let oy = opts.offset_y.clamp(-2048, 2048);
    let parsed_pairs: Vec<ParsedColorPair> = opts
        .replaced_colors
        .iter()
        .filter_map(|p| {
            let (left_c, left_has_alpha) = parse_hex_color(&p.left_hex)?;
            let (right_c, right_has_alpha) = parse_hex_color(&p.right_hex)?;
            Some(ParsedColorPair {
                left: left_c,
                left_has_alpha,
                right: right_c,
                right_has_alpha,
                tolerance: p.tolerance,
            })
        })
        .collect();

    if ox == 0
        && oy == 0
        && !opts.perceptual
        && opts.diff_mode == ImageDiffMode::Highlight
        && parsed_pairs.is_empty()
    {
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

    let (bbox, max_channel_delta, ignored_replaced_pixels) = diff_buf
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
            let mut row_ignored_replaced = 0u64;

            for x in 0..out_w_u {
                let xi = x as i32;
                let r_x = xi - ox;
                let in_l = in_l_y && xi < lw_i;
                let in_r = in_r_y && r_x >= 0 && r_x < rw_i;
                let off = x * 4;
                if in_l && in_r {
                    let lo = (y_usize * lw_u + x) * 4;
                    let ro = ((r_y as usize) * rw_u + (r_x as usize)) * 4;
                    let l_px = [l_raw[lo], l_raw[lo + 1], l_raw[lo + 2], l_raw[lo + 3]];
                    let r_px = [r_raw[ro], r_raw[ro + 1], r_raw[ro + 2], r_raw[ro + 3]];
                    let (lr, lg, lb, la) = (l_px[0], l_px[1], l_px[2], l_px[3]);
                    let (rr, rg, rb, ra) = (r_px[0], r_px[1], r_px[2], r_px[3]);

                    let matched_replacement = !parsed_pairs.is_empty()
                        && parsed_pairs
                            .iter()
                            .any(|pair| pair.matches(l_px, r_px, opts.ignore_alpha));

                    if matched_replacement {
                        row_ignored_replaced += 1;
                        let lum = ((u16::from(lr) * 77 + u16::from(lg) * 150 + u16::from(lb) * 29)
                            >> 8) as u8;
                        let muted = match opts.diff_mode {
                            ImageDiffMode::Grayscale => lum,
                            ImageDiffMode::Heatmap => (u16::from(lum) / 3 + 12).min(255) as u8,
                            ImageDiffMode::Highlight => (u16::from(lum) / 2 + 24).min(255) as u8,
                        };
                        dst_row[off] = muted;
                        dst_row[off + 1] = muted;
                        dst_row[off + 2] = muted;
                        dst_row[off + 3] = 255;
                        continue;
                    }

                    let delta = if opts.perceptual {
                        perceptual_delta(l_px, r_px, opts.ignore_alpha)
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
            (row_bbox, row_max_delta, row_ignored_replaced)
        })
        .reduce(
            || (BboxAcc::default(), 0u8, 0u64),
            |(mut b1, d1, ir1), (b2, d2, ir2)| {
                b1.merge(b2);
                (b1, d1.max(d2), ir1.saturating_add(ir2))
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
    let (ssim, psnr_db) = compute_image_quality_metrics(left, right, ox, oy);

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
            svg_diff_stats: None,
            ignored_replaced_pixels,
            ssim,
            psnr_db,
        },
    )
}

/// Fast RGBA-only loader for auto-alignment: reuses the decoded cache on hit, and avoids
/// SHA-256 hashing & base64 PNG re-encoding on miss.
fn load_rgba_only(path: &Path) -> CoreResult<Arc<RgbaImage>> {
    let key_opt = cache_key_for_path(path, 0);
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
    let decoded = decode_raster_frame(&raw, &display, 0)?;
    Ok(Arc::new(decoded.rgba))
}

/// Extended image comparison supporting X/Y alignment offsets, perceptual color distance,
/// EXIF orientation auto-rotation, animated GIF/WebP & multi-page TIFF frames, intrinsic SVG,
/// and Highlight / Heatmap / Grayscale diff visualizations.
pub fn compare_images_with_options(
    left_path: &Path,
    right_path: &Path,
    opts: &ImageCompareOptions,
) -> CoreResult<ImageCompareResult> {
    let left_display = cleardiff_core::clean_display_path(left_path);
    let right_display = cleardiff_core::clean_display_path(right_path);
    let left_ext_svg = left_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    let right_ext_svg = right_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));

    // Check SVG cleanly (either by .svg extension or XML <svg> sniffing) before raster decode.
    if left_ext_svg || right_ext_svg {
        let left_raw = read_validated(left_path)?;
        let right_raw = read_validated(right_path)?;
        let l_svg = is_svg_path_or_bytes(&left_display, &left_raw);
        let r_svg = is_svg_path_or_bytes(&right_display, &right_raw);
        if l_svg && r_svg {
            let left_full_url = encode_svg_data_url(&left_raw);
            let right_full_url = encode_svg_data_url(&right_raw);
            let left_meta = build_svg_meta(&left_raw, left_display, opts.include_sources);
            let right_meta = build_svg_meta(&right_raw, right_display, opts.include_sources);
            let svg_stats = compute_svg_diff_stats(&left_raw, &right_raw);
            let total_lines = (svg_stats.left_lines.max(svg_stats.right_lines)).max(1) as u64;
            let diff_lines = (svg_stats.added_lines + svg_stats.removed_lines) as u64;
            let mismatch_percent = if svg_stats.identical_markup {
                0.0
            } else {
                ((diff_lines as f64 / total_lines as f64) * 100.0).min(100.0)
            };
            let same_dimensions =
                left_meta.width == right_meta.width && left_meta.height == right_meta.height;
            let identical = svg_stats.identical_markup && same_dimensions;
            let diff_data_url = build_svg_overlay_preview(
                left_meta.width,
                left_meta.height,
                right_meta.width,
                right_meta.height,
                &left_full_url,
                &right_full_url,
            );
            return Ok(ImageCompareResult {
                left: left_meta,
                right: right_meta,
                diff_data_url,
                stats: ImageDiffStats {
                    total_pixels: total_lines,
                    mismatched_pixels: diff_lines,
                    mismatch_percent,
                    max_channel_delta: if identical { 0 } else { 255 },
                    identical,
                    same_dimensions,
                    diff_bbox: None,
                    svg_diff_stats: Some(svg_stats),
                    ignored_replaced_pixels: 0,
                    ssim: None,
                    psnr_db: None,
                },
                left_frame_count: 1,
                right_frame_count: 1,
                active_frame_index: 0,
            });
        }
        if l_svg || r_svg {
            let req_frame = opts.frame_index.unwrap_or(0);
            let (left_meta, left_frames) = if l_svg {
                (build_svg_meta(&left_raw, left_display, opts.include_sources), 1)
            } else {
                let (mut m, _, fc) = load_image_info(left_path, req_frame)?;
                if !opts.include_sources {
                    m.data_url = String::new();
                }
                (m, fc)
            };
            let (right_meta, right_frames) = if r_svg {
                (build_svg_meta(&right_raw, right_display, opts.include_sources), 1)
            } else {
                let (mut m, _, fc) = load_image_info(right_path, req_frame)?;
                if !opts.include_sources {
                    m.data_url = String::new();
                }
                (m, fc)
            };
            let same_dimensions =
                left_meta.width == right_meta.width && left_meta.height == right_meta.height;
            let total_pixels = u64::from(left_meta.width.max(right_meta.width).max(1))
                * u64::from(left_meta.height.max(right_meta.height).max(1));
            let active_frame_index =
                req_frame.min(left_frames.max(right_frames).saturating_sub(1));
            let diff_data_url = build_svg_overlay_preview(
                left_meta.width,
                left_meta.height,
                right_meta.width,
                right_meta.height,
                &left_meta.data_url,
                &right_meta.data_url,
            );
            return Ok(ImageCompareResult {
                left: left_meta,
                right: right_meta,
                diff_data_url,
                stats: ImageDiffStats {
                    total_pixels,
                    mismatched_pixels: total_pixels,
                    mismatch_percent: 100.0,
                    max_channel_delta: 255,
                    identical: false,
                    same_dimensions,
                    diff_bbox: None,
                    svg_diff_stats: None,
                    ignored_replaced_pixels: 0,
                    ssim: None,
                    psnr_db: None,
                },
                left_frame_count: left_frames,
                right_frame_count: right_frames,
                active_frame_index,
            });
        }
    }

    let req_frame = opts.frame_index.unwrap_or(0);
    let (left_res, right_res) = rayon::join(
        || load_image_info(left_path, req_frame),
        || load_image_info(right_path, req_frame),
    );
    let (mut left_meta, left_img, left_frame_count) = left_res?;
    let (mut right_meta, right_img, right_frame_count) = right_res?;

    let left_roi = opts.roi;
    let right_roi = opts.right_roi.or(opts.roi);
    let left_cropped = left_roi.map(|r| crop_rgba_roi(&left_img, r));
    let right_cropped = right_roi.map(|r| crop_rgba_roi(&right_img, r));

    let left_eval: &RgbaImage = left_cropped.as_ref().unwrap_or(left_img.as_ref());
    let right_eval: &RgbaImage = right_cropped.as_ref().unwrap_or(right_img.as_ref());

    if let Some(ref lc) = left_cropped {
        left_meta.width = lc.width();
        left_meta.height = lc.height();
        if opts.include_sources {
            left_meta.data_url = encode_png_data_url(lc)?;
        }
    }
    if let Some(ref rc) = right_cropped {
        right_meta.width = rc.width();
        right_meta.height = rc.height();
        if opts.include_sources {
            right_meta.data_url = encode_png_data_url(rc)?;
        }
    }

    if !opts.include_sources {
        left_meta.data_url = String::new();
        right_meta.data_url = String::new();
    }
    let out_w = left_meta.width.max(right_meta.width).max(1);
    let out_h = left_meta.height.max(right_meta.height).max(1);
    check_image_dimensions(out_w, out_h, "diff canvas")?;

    // ROI has already been applied to `left_eval` / `right_eval`; clear ROI fields so
    // `diff_rgba_images_with_options` does not crop a second time.
    let mut diff_opts = opts.clone();
    diff_opts.roi = None;
    diff_opts.right_roi = None;
    let (diff_img, stats) = diff_rgba_images_with_options(left_eval, right_eval, &diff_opts);
    let diff_data_url = encode_png_data_url(&diff_img)?;
    let active_frame_index =
        req_frame.min(left_frame_count.max(right_frame_count).saturating_sub(1));

    Ok(ImageCompareResult {
        left: left_meta,
        right: right_meta,
        diff_data_url,
        stats,
        left_frame_count,
        right_frame_count,
        active_frame_index,
    })
}

#[derive(Clone, Copy)]
enum CompositeSource {
    Base,
    Left,
    Right,
}

fn parse_composite_source(raw: &str) -> CoreResult<CompositeSource> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "base" => Ok(CompositeSource::Base),
        "left" => Ok(CompositeSource::Left),
        "right" => Ok(CompositeSource::Right),
        other => Err(CoreError::InvalidInput(format!(
            "无效的图像合成来源 \"{other}\"，仅支持 base / left / right"
        ))),
    }
}

fn blit_rgba_region(
    dst: &mut RgbaImage,
    src: &RgbaImage,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
) {
    let dst_w = dst.width() as usize;
    let (src_w, src_h) = src.dimensions();
    let src_w_u = src_w as usize;
    let dst_raw = dst.as_mut();
    let src_raw = src.as_raw();

    for y in y0..y1 {
        let dst_row_base = (y as usize) * dst_w;
        if y < src_h {
            let copy_x1 = x1.min(src_w);
            if x0 < copy_x1 {
                let count_bytes = ((copy_x1 - x0) as usize) * 4;
                let src_off = ((y as usize) * src_w_u + (x0 as usize)) * 4;
                let dst_off = (dst_row_base + (x0 as usize)) * 4;
                dst_raw[dst_off..dst_off + count_bytes]
                    .copy_from_slice(&src_raw[src_off..src_off + count_bytes]);
            }
            // Clear overhang inside the region when `src` is narrower than the canvas.
            let clear_x0 = x0.max(src_w);
            if clear_x0 < x1 {
                let clear_bytes = ((x1 - clear_x0) as usize) * 4;
                let dst_off = (dst_row_base + (clear_x0 as usize)) * 4;
                dst_raw[dst_off..dst_off + clear_bytes].fill(0);
            }
        } else {
            let clear_bytes = ((x1 - x0) as usize) * 4;
            let dst_off = (dst_row_base + (x0 as usize)) * 4;
            dst_raw[dst_off..dst_off + clear_bytes].fill(0);
        }
    }
}

/// Composites chosen rectangular regions from `base`, `left`, and `right` images on top of
/// `default_source` (`"base" | "left" | "right"`) and saves the merged RGBA result atomically as
/// a PNG to `output_path`.
pub fn compose_three_way_image_merge(
    base_path: &str,
    left_path: &str,
    right_path: &str,
    default_source: &str,
    regions: &[ImageCompositeRegion],
    output_path: &str,
) -> CoreResult<ImageMetaDto> {
    let out_p = Path::new(output_path);
    validate_path(out_p)?;
    let default_src = parse_composite_source(default_source)?;
    let mut parsed_regions: Vec<(u32, u32, u32, u32, CompositeSource)> =
        Vec::with_capacity(regions.len());
    for reg in regions {
        let src = parse_composite_source(&reg.source)?;
        parsed_regions.push((reg.x, reg.y, reg.width, reg.height, src));
    }

    let bp = Path::new(base_path);
    let lp = Path::new(left_path);
    let rp = Path::new(right_path);
    validate_path(bp)?;
    validate_path(lp)?;
    validate_path(rp)?;

    let ((base_res, left_res), right_res) = rayon::join(
        || rayon::join(|| load_rgba_only(bp), || load_rgba_only(lp)),
        || load_rgba_only(rp),
    );
    let base_img = base_res?;
    let left_img = left_res?;
    let right_img = right_res?;

    let out_w = base_img
        .width()
        .max(left_img.width())
        .max(right_img.width())
        .max(1);
    let out_h = base_img
        .height()
        .max(left_img.height())
        .max(right_img.height())
        .max(1);
    check_image_dimensions(out_w, out_h, "composite canvas")?;

    let pick_src = |s: CompositeSource| -> &RgbaImage {
        match s {
            CompositeSource::Base => &base_img,
            CompositeSource::Left => &left_img,
            CompositeSource::Right => &right_img,
        }
    };

    let mut canvas = RgbaImage::new(out_w, out_h);
    blit_rgba_region(&mut canvas, pick_src(default_src), 0, 0, out_w, out_h);

    for (rx, ry, rw, rh, src) in parsed_regions {
        if rw == 0 || rh == 0 || rx >= out_w || ry >= out_h {
            continue;
        }
        let x1 = rx.saturating_add(rw).min(out_w);
        let y1 = ry.saturating_add(rh).min(out_h);
        blit_rgba_region(&mut canvas, pick_src(src), rx, ry, x1, y1);
    }

    let mut png_bytes = Vec::with_capacity((canvas.as_raw().len() / 4).max(1024));
    let encoder =
        PngEncoder::new_with_quality(&mut png_bytes, CompressionType::Default, FilterType::Adaptive);
    encoder
        .write_image(
            canvas.as_raw(),
            out_w,
            out_h,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| CoreError::Internal(format!("编码三方合成 PNG 失败: {e}")))?;

    cleardiff_core::atomic_write_bytes(out_p, &png_bytes)?;

    let mut data_url =
        String::with_capacity("data:image/png;base64,".len() + png_bytes.len().div_ceil(3) * 4);
    data_url.push_str("data:image/png;base64,");
    base64::engine::general_purpose::STANDARD.encode_string(&png_bytes, &mut data_url);

    Ok(ImageMetaDto {
        path: cleardiff_core::clean_display_path(out_p),
        width: out_w,
        height: out_h,
        format: "PNG".to_string(),
        color_type: "Rgba8".to_string(),
        file_size: png_bytes.len() as u64,
        sha256: sha256_hex(&png_bytes),
        data_url,
        exif_orientation: None,
        icc_profile: None,
        bit_depth: Some(8),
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
                if b.2 + 1e-6 < a.2
                    || ((b.2 - a.2).abs() <= 1e-6
                        && (b.0.abs() + b.1.abs()) < (a.0.abs() + a.1.abs()))
                {
                    b
                } else {
                    a
                }
            },
        );

    // Ensure (0, 0) ties are respected cleanly
    let zero_score = eval_offset(0, 0);
    if zero_score <= best_score + 1e-6 {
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
/// without decoding pixel data (with native SVG vector metadata fallback).
pub fn read_image_metadata_from_bytes(
    raw: &[u8],
    display_path: &str,
) -> CoreResult<ImageMetadataDto> {
    if is_svg_path_or_bytes(display_path, raw) {
        let (width, height) = parse_svg_dimensions(raw);
        return Ok(ImageMetadataDto {
            path: display_path.to_string(),
            format: "SVG".to_string(),
            width,
            height,
            color_type: "Vector".to_string(),
            bits_per_pixel: 0,
            has_alpha: true,
            file_size: raw.len() as u64,
            sha256: sha256_hex(raw),
            exif: Vec::new(),
            exif_orientation: None,
        });
    }

    if psd_heif::is_psd_bytes(raw) {
        let hdr = psd_heif::parse_psd_header(raw, display_path)?;
        let (color_type, bits_per_pixel, has_alpha) = psd_heif::psd_color_type_info(&hdr);
        return Ok(ImageMetadataDto {
            path: display_path.to_string(),
            format: psd_heif::psd_format_label(hdr.version).to_string(),
            width: hdr.width,
            height: hdr.height,
            color_type,
            bits_per_pixel,
            has_alpha,
            file_size: raw.len() as u64,
            sha256: sha256_hex(raw),
            exif: extract_exif_tags(raw),
            exif_orientation: read_exif_orientation(raw),
        });
    }

    let heif_avif_hint = psd_heif::detect_heif_avif_format(display_path, raw);
    let native_meta: CoreResult<(String, u32, u32, String, u16, bool)> = (|| {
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
        Ok((
            format,
            width,
            height,
            format!("{color:?}"),
            color.bits_per_pixel(),
            color.has_alpha(),
        ))
    })();

    let (format, width, height, color_type, bits_per_pixel, has_alpha) = match native_meta {
        Ok(ok) => ok,
        Err(err) => {
            if let Some(fmt) = heif_avif_hint {
                let (w, h) = psd_heif::parse_isobmff_ispe_dimensions(raw).unwrap_or((0, 0));
                if w > 0 && h > 0 {
                    check_image_dimensions(w, h, display_path)?;
                }
                (fmt.to_string(), w, h, "Rgb8".to_string(), 24, false)
            } else {
                return Err(err);
            }
        }
    };

    Ok(ImageMetadataDto {
        path: display_path.to_string(),
        format,
        width,
        height,
        color_type,
        bits_per_pixel,
        has_alpha,
        file_size: raw.len() as u64,
        sha256: sha256_hex(raw),
        exif: extract_exif_tags(raw),
        exif_orientation: read_exif_orientation(raw),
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
            exif_orientation: None,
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

    #[test]
    fn exif_orientation_transforms_all_eight_orientations_and_auto_rotates_jpeg() {
        // Asymmetric 3x2 image with unique corner colors:
        // (0,0)=Red, (2,0)=Green, (0,1)=Blue, (2,1)=White
        let mut src = RgbaImage::from_pixel(3, 2, Rgba([0, 0, 0, 255]));
        let red = Rgba([255, 0, 0, 255]);
        let green = Rgba([0, 255, 0, 255]);
        let blue = Rgba([0, 0, 255, 255]);
        let white = Rgba([255, 255, 255, 255]);
        src.put_pixel(0, 0, red);
        src.put_pixel(2, 0, green);
        src.put_pixel(0, 1, blue);
        src.put_pixel(2, 1, white);

        // Orientation 2: fliph -> (0,0)=Green, (2,0)=Red
        let o2 = apply_exif_orientation(DynamicImage::ImageRgba8(src.clone()), Some(2)).into_rgba8();
        assert_eq!(o2.dimensions(), (3, 2));
        assert_eq!(*o2.get_pixel(0, 0), green);
        assert_eq!(*o2.get_pixel(2, 0), red);

        // Orientation 3: rotate180 -> (0,0)=White, (2,1)=Red
        let o3 = apply_exif_orientation(DynamicImage::ImageRgba8(src.clone()), Some(3)).into_rgba8();
        assert_eq!(o3.dimensions(), (3, 2));
        assert_eq!(*o3.get_pixel(0, 0), white);
        assert_eq!(*o3.get_pixel(2, 1), red);

        // Orientation 4: flipv -> (0,0)=Blue, (0,1)=Red
        let o4 = apply_exif_orientation(DynamicImage::ImageRgba8(src.clone()), Some(4)).into_rgba8();
        assert_eq!(*o4.get_pixel(0, 0), blue);
        assert_eq!(*o4.get_pixel(0, 1), red);

        // Orientation 5: rotate90 + fliph (transpose) -> 2x3, (0,0)=Red, (1,0)=Blue, (0,2)=Green
        let o5 = apply_exif_orientation(DynamicImage::ImageRgba8(src.clone()), Some(5)).into_rgba8();
        assert_eq!(o5.dimensions(), (2, 3));
        assert_eq!(*o5.get_pixel(0, 0), red);
        assert_eq!(*o5.get_pixel(1, 0), blue);
        assert_eq!(*o5.get_pixel(0, 2), green);

        // Orientation 6: rotate90 CW -> 2x3, (1,0)=Red, (0,0)=Blue, (1,2)=Green
        let o6 = apply_exif_orientation(DynamicImage::ImageRgba8(src.clone()), Some(6)).into_rgba8();
        assert_eq!(o6.dimensions(), (2, 3));
        assert_eq!(*o6.get_pixel(1, 0), red);
        assert_eq!(*o6.get_pixel(0, 0), blue);
        assert_eq!(*o6.get_pixel(1, 2), green);

        // Orientation 7: rotate270 + fliph (transverse) -> 2x3, (0,0)=White, (1,2)=Red
        let o7 = apply_exif_orientation(DynamicImage::ImageRgba8(src.clone()), Some(7)).into_rgba8();
        assert_eq!(o7.dimensions(), (2, 3));
        assert_eq!(*o7.get_pixel(0, 0), white);
        assert_eq!(*o7.get_pixel(1, 2), red);

        // Orientation 8: rotate270 CW -> 2x3, (0,2)=Red, (0,0)=Green
        let o8 = apply_exif_orientation(DynamicImage::ImageRgba8(src), Some(8)).into_rgba8();
        assert_eq!(o8.dimensions(), (2, 3));
        assert_eq!(*o8.get_pixel(0, 2), red);
        assert_eq!(*o8.get_pixel(0, 0), green);

        // End-to-end JPEG with injected EXIF Orientation = 6 (90° CW):
        // Stored landscape 16x8 becomes portrait 8x16 after auto-rotation.
        let tmp = tmp_dir("exif_rot");
        let landscape_jpg = tmp.join("rot6.jpg");
        let portrait_png = tmp.join("expected.png");

        let mut rgb = image::RgbImage::from_pixel(16, 8, image::Rgb([30, 30, 30]));
        for y in 0..8 {
            for x in 0..8 {
                rgb.put_pixel(x, y, image::Rgb([220, 40, 40]));
            }
        }
        let mut raw_jpg = Vec::new();
        image::DynamicImage::ImageRgb8(rgb.clone())
            .write_to(&mut Cursor::new(&mut raw_jpg), ImageFormat::Jpeg)
            .unwrap();

        // Build APP1 Exif segment with IFD0 Orientation = 6 (SHORT)
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes()); // Tag::Orientation
        tiff.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&6u16.to_le_bytes());
        tiff.extend_from_slice(&0u16.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let mut with_exif = Vec::with_capacity(raw_jpg.len() + app1.len() + 4);
        with_exif.extend_from_slice(&raw_jpg[..2]); // SOI 0xFF 0xD8
        with_exif.extend_from_slice(&[0xFF, 0xE1]);
        with_exif.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        with_exif.extend_from_slice(&app1);
        with_exif.extend_from_slice(&raw_jpg[2..]);
        std::fs::write(&landscape_jpg, &with_exif).unwrap();

        assert_eq!(read_exif_orientation(&with_exif), Some(6));
        image::DynamicImage::ImageRgb8(rgb)
            .rotate90()
            .save(&portrait_png)
            .unwrap();

        let cmp = compare_images(&landscape_jpg, &portrait_png, 20, true).unwrap();
        assert_eq!((cmp.left.width, cmp.left.height), (8, 16));
        assert_eq!(cmp.left.exif_orientation, Some(6));
        assert!(cmp.stats.same_dimensions);
        assert!(cmp.stats.identical);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn decodes_animated_gif_frames_and_clamps_frame_index() {
        let tmp = tmp_dir("gif_anim");
        let p_left = tmp.join("anim_left.gif");
        let p_right = tmp.join("anim_right.gif");

        let make_gif = |path: &Path, colors: &[[u8; 4]]| {
            let mut out = Vec::new();
            {
                let mut enc = image::codecs::gif::GifEncoder::new(&mut out);
                for &px in colors {
                    let buf = RgbaImage::from_pixel(6, 6, Rgba(px));
                    let frame = image::Frame::from_parts(
                        buf,
                        0,
                        0,
                        image::Delay::from_numer_denom_ms(100, 1),
                    );
                    enc.encode_frame(frame).unwrap();
                }
            }
            std::fs::write(path, out).unwrap();
        };

        make_gif(
            &p_left,
            &[[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]],
        );
        make_gif(
            &p_right,
            &[[255, 0, 0, 255], [255, 255, 0, 255], [0, 0, 255, 255]],
        );

        // Frame 0: both red -> identical
        let f0 = compare_images_with_options(
            &p_left,
            &p_right,
            &ImageCompareOptions {
                tolerance: 4,
                frame_index: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(f0.left_frame_count, 3);
        assert_eq!(f0.right_frame_count, 3);
        assert_eq!(f0.active_frame_index, 0);
        assert!(f0.stats.identical);

        // Frame 1: green vs yellow -> differs
        let f1 = compare_images_with_options(
            &p_left,
            &p_right,
            &ImageCompareOptions {
                tolerance: 4,
                frame_index: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(f1.active_frame_index, 1);
        assert!(!f1.stats.identical);
        assert_eq!(f1.stats.mismatched_pixels, 36);

        // Out-of-bounds frame_index clamps cleanly to last frame (index 2: both blue -> identical)
        let f_clamp = compare_images_with_options(
            &p_left,
            &p_right,
            &ImageCompareOptions {
                tolerance: 4,
                frame_index: Some(99),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(f_clamp.active_frame_index, 2);
        assert!(f_clamp.stats.identical);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compares_svg_files_with_viewbox_dimensions_and_structural_stats() {
        let tmp = tmp_dir("svg");
        let svg_a = tmp.join("a.svg");
        let svg_b = tmp.join("b.svg");

        let a_xml = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 120"><rect x="0" y="0" width="240" height="120" fill="#111"/><circle cx="60" cy="60" r="24" fill="#0f0"/></svg>"##;
        let b_xml = r##"<svg xmlns="http://www.w3.org/2000/svg" width="240px" height="120px" viewBox="0 0 240 120"><rect x="0" y="0" width="240" height="120" fill="#111"/><circle cx="60" cy="60" r="24" fill="#f00"/><line x1="0" y1="0" x2="240" y2="120"/></svg>"##;
        std::fs::write(&svg_a, a_xml).unwrap();
        std::fs::write(&svg_b, b_xml).unwrap();

        let cmp_same = compare_images(&svg_a, &svg_a, 0, false).unwrap();
        assert_eq!(cmp_same.left.format, "SVG");
        assert_eq!((cmp_same.left.width, cmp_same.left.height), (240, 120));
        assert!(cmp_same.left.data_url.starts_with("data:image/svg+xml;base64,"));
        assert!(cmp_same.stats.identical);
        assert_eq!(
            cmp_same.stats.svg_diff_stats.as_ref().map(|s| s.identical_markup),
            Some(true)
        );

        let cmp_diff = compare_images(&svg_a, &svg_b, 0, false).unwrap();
        assert!(!cmp_diff.stats.identical);
        assert!(cmp_diff.stats.same_dimensions);
        let svg_st = cmp_diff.stats.svg_diff_stats.expect("svgDiffStats");
        assert!(!svg_st.identical_markup);
        assert_eq!(svg_st.left_elements, 3);
        assert_eq!(svg_st.right_elements, 4);
        assert!(svg_st.added_lines > 0);
        assert!(svg_st.removed_lines > 0);

        let meta = read_image_metadata(&svg_a).unwrap();
        assert_eq!(meta.format, "SVG");
        assert_eq!((meta.width, meta.height), (240, 120));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn decodes_multipage_tiff_pages_via_frame_index() {
        let tmp = tmp_dir("multipage_tiff");
        let tiff_a = tmp.join("a.tif");
        let tiff_b = tmp.join("b.tif");

        let build_two_page_gray_tiff = |p0: u8, p1: u8| -> Vec<u8> {
            let mut buf = Vec::with_capacity(224);
            let push_entry = |b: &mut Vec<u8>, tag: u16, ty: u16, cnt: u32, val: u32| {
                b.extend_from_slice(&tag.to_le_bytes());
                b.extend_from_slice(&ty.to_le_bytes());
                b.extend_from_slice(&cnt.to_le_bytes());
                if ty == 3 && cnt == 1 {
                    b.extend_from_slice(&(val as u16).to_le_bytes());
                    b.extend_from_slice(&0u16.to_le_bytes());
                } else {
                    b.extend_from_slice(&val.to_le_bytes());
                }
            };
            // Header: little-endian TIFF magic 42, IFD0 at 8
            buf.extend_from_slice(b"II");
            buf.extend_from_slice(&42u16.to_le_bytes());
            buf.extend_from_slice(&8u32.to_le_bytes());
            // IFD0 (offset 8..110), pixels at 110..114, IFD1 at 114
            buf.extend_from_slice(&8u16.to_le_bytes());
            push_entry(&mut buf, 256, 4, 1, 2);
            push_entry(&mut buf, 257, 4, 1, 2);
            push_entry(&mut buf, 258, 3, 1, 8);
            push_entry(&mut buf, 259, 3, 1, 1);
            push_entry(&mut buf, 262, 3, 1, 1);
            push_entry(&mut buf, 273, 4, 1, 110);
            push_entry(&mut buf, 277, 3, 1, 1);
            push_entry(&mut buf, 279, 4, 1, 4);
            buf.extend_from_slice(&114u32.to_le_bytes());
            buf.extend_from_slice(&[p0, p0, p0, p0]);
            // IFD1 (offset 114..216), pixels at 216..220, next IFD = 0
            buf.extend_from_slice(&8u16.to_le_bytes());
            push_entry(&mut buf, 256, 4, 1, 2);
            push_entry(&mut buf, 257, 4, 1, 2);
            push_entry(&mut buf, 258, 3, 1, 8);
            push_entry(&mut buf, 259, 3, 1, 1);
            push_entry(&mut buf, 262, 3, 1, 1);
            push_entry(&mut buf, 273, 4, 1, 216);
            push_entry(&mut buf, 277, 3, 1, 1);
            push_entry(&mut buf, 279, 4, 1, 4);
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&[p1, p1, p1, p1]);
            buf
        };

        std::fs::write(&tiff_a, build_two_page_gray_tiff(30, 50)).unwrap();
        std::fs::write(&tiff_b, build_two_page_gray_tiff(30, 220)).unwrap();

        let page0 = compare_images_with_options(
            &tiff_a,
            &tiff_b,
            &ImageCompareOptions {
                tolerance: 0,
                frame_index: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(page0.left_frame_count, 2);
        assert_eq!(page0.right_frame_count, 2);
        assert_eq!(page0.active_frame_index, 0);
        assert!(page0.stats.identical);

        let page1 = compare_images_with_options(
            &tiff_a,
            &tiff_b,
            &ImageCompareOptions {
                tolerance: 0,
                frame_index: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(page1.active_frame_index, 1);
        assert!(!page1.stats.identical);
        assert_eq!(page1.stats.mismatched_pixels, 4);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn replaced_color_pairs_ignore_expected_swaps_and_count_ignored_pixels() {
        assert_eq!(parse_hex_color("#f0a"), Some(([255, 0, 170, 255], false)));
        assert_eq!(parse_hex_color("102030"), Some(([16, 32, 48, 255], false)));
        assert_eq!(
            parse_hex_color("#10203080"),
            Some(([16, 32, 48, 128], true))
        );
        assert_eq!(parse_hex_color("not-a-color"), None);

        let mut left = RgbaImage::from_pixel(4, 2, Rgba([100, 100, 100, 255]));
        let mut right = RgbaImage::from_pixel(4, 2, Rgba([100, 100, 100, 255]));

        // Two brand-color swapped pixels: #FF0000 -> #0080FF (one exact, one within tol=4)
        left.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        right.put_pixel(0, 0, Rgba([0, 128, 255, 255]));
        left.put_pixel(1, 0, Rgba([252, 2, 1, 255]));
        right.put_pixel(1, 0, Rgba([3, 126, 253, 255]));

        // One real unexpected diff at (2, 1)
        left.put_pixel(2, 1, Rgba([10, 20, 30, 255]));
        right.put_pixel(2, 1, Rgba([200, 200, 200, 255]));

        let opts = ImageCompareOptions {
            tolerance: 0,
            replaced_colors: vec![ColorReplacementPair {
                left_hex: "#FF0000".into(),
                right_hex: "#0080FF".into(),
                tolerance: 4,
            }],
            ..Default::default()
        };
        let (diff, stats) = diff_rgba_images_with_options(&left, &right, &opts);
        assert_eq!(stats.ignored_replaced_pixels, 2);
        assert_eq!(stats.mismatched_pixels, 1);
        assert!(!stats.identical);
        assert_eq!(
            stats.diff_bbox,
            Some(DiffBoundingBox {
                x: 2,
                y: 1,
                width: 1,
                height: 1,
                pixel_count: 1,
            })
        );
        // Replaced pixels at (0,0) and (1,0) must NOT be highlighted in red; they are muted gray (r == g == b)
        let p00 = diff.get_pixel(0, 0).0;
        assert_eq!(p00[0], p00[1]);
        assert_eq!(p00[1], p00[2]);

        // Removing the unlisted diff makes the entire comparison identical with ignored_replaced_pixels == 2
        right.put_pixel(2, 1, Rgba([10, 20, 30, 255]));
        let (_, all_ignored) = diff_rgba_images_with_options(&left, &right, &opts);
        assert!(all_ignored.identical);
        assert_eq!(all_ignored.mismatched_pixels, 0);
        assert_eq!(all_ignored.ignored_replaced_pixels, 2);
        assert_eq!(all_ignored.diff_bbox, None);
    }

    fn build_test_psd(
        version: u16,
        width: u32,
        height: u32,
        depth: u16,
        color_mode: u16,
        planes: &[Vec<u8>],
        use_rle: bool,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"8BPS");
        out.extend_from_slice(&version.to_be_bytes());
        out.extend_from_slice(&[0u8; 6]);
        out.extend_from_slice(&(planes.len() as u16).to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&depth.to_be_bytes());
        out.extend_from_slice(&color_mode.to_be_bytes());
        // Section 2: Color Mode Data (empty)
        out.extend_from_slice(&0u32.to_be_bytes());
        // Section 3: Image Resources (empty)
        out.extend_from_slice(&0u32.to_be_bytes());
        // Section 4: Layer & Mask (u32 for v1, u64 for v2)
        if version == 2 {
            out.extend_from_slice(&0u64.to_be_bytes());
        } else {
            out.extend_from_slice(&0u32.to_be_bytes());
        }
        // Section 5: Merged Composite Image Data
        let row_bytes = (width as usize) * usize::from(depth / 8);
        if !use_rle {
            out.extend_from_slice(&0u16.to_be_bytes());
            for p in planes {
                out.extend_from_slice(p);
            }
        } else {
            out.extend_from_slice(&1u16.to_be_bytes());
            let mut rle_lines: Vec<Vec<u8>> = Vec::new();
            for p in planes {
                for y in 0..(height as usize) {
                    let row = &p[y * row_bytes..(y + 1) * row_bytes];
                    let mut enc = Vec::new();
                    // Emit a PackBits NOP (-128 / 0x80) plus repeat or literal encoding
                    enc.push(0x80u8);
                    if row.len() >= 2 && row.iter().all(|&b| b == row[0]) && row.len() <= 128 {
                        let ctrl = (1i32 - row.len() as i32) as i8 as u8;
                        enc.push(ctrl);
                        enc.push(row[0]);
                    } else {
                        assert!(row.len() <= 128);
                        enc.push((row.len() - 1) as u8);
                        enc.extend_from_slice(row);
                    }
                    rle_lines.push(enc);
                }
            }
            for line in &rle_lines {
                if version == 2 {
                    out.extend_from_slice(&(line.len() as u32).to_be_bytes());
                } else {
                    out.extend_from_slice(&(line.len() as u16).to_be_bytes());
                }
            }
            for line in &rle_lines {
                out.extend_from_slice(line);
            }
        }
        out
    }

    #[test]
    fn decodes_psd_v1_v2_8bit_16bit_gray_rgb_rgba_cmyk_raw_and_rle() {
        let tmp = tmp_dir("psd");

        // 1. PSD v1, 8-bit RGB, Raw (2x1: red, green)
        let rgb_raw = build_test_psd(
            1,
            2,
            1,
            8,
            3,
            &[vec![255, 0], vec![0, 255], vec![0, 0]],
            false,
        );
        assert!(is_psd_bytes(&rgb_raw));
        let img_rgb = decode_psd_bytes(&rgb_raw, "rgb.psd").unwrap();
        assert_eq!(img_rgb.dimensions(), (2, 1));
        assert_eq!(img_rgb.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img_rgb.get_pixel(1, 0).0, [0, 255, 0, 255]);

        // 2. PSD v1, 8-bit RGBA, PackBits RLE (4x2 solid semi-transparent blue)
        let rgba_rle = build_test_psd(
            1,
            4,
            2,
            8,
            3,
            &[
                vec![10; 8],
                vec![20; 8],
                vec![240; 8],
                vec![128; 8],
            ],
            true,
        );
        let img_rgba = decode_psd_bytes(&rgba_rle, "rgba_rle.psd").unwrap();
        assert_eq!(img_rgba.dimensions(), (4, 2));
        assert_eq!(img_rgba.get_pixel(3, 1).0, [10, 20, 240, 128]);

        // 3. PSD v1, 8-bit Grayscale + Alpha, Raw
        let gray_a = build_test_psd(
            1,
            2,
            1,
            8,
            1,
            &[vec![64, 200], vec![255, 90]],
            false,
        );
        let img_gray = decode_psd_bytes(&gray_a, "gray.psd").unwrap();
        assert_eq!(img_gray.get_pixel(0, 0).0, [64, 64, 64, 255]);
        assert_eq!(img_gray.get_pixel(1, 0).0, [200, 200, 200, 90]);

        // 4. PSD v1, 8-bit CMYK, Raw (4x1: White, Black, Pure Cyan, Pure Red)
        // Photoshop stores inverted ink values: 255 = 0% ink, 0 = 100% ink
        let cmyk_raw = build_test_psd(
            1,
            4,
            1,
            8,
            4,
            &[
                vec![255, 255, 0, 255],   // C
                vec![255, 255, 255, 0],   // M
                vec![255, 255, 255, 0],   // Y
                vec![255, 0, 255, 255],   // K
            ],
            false,
        );
        let img_cmyk = decode_psd_bytes(&cmyk_raw, "cmyk.psd").unwrap();
        assert_eq!(img_cmyk.get_pixel(0, 0).0, [255, 255, 255, 255]); // White
        assert_eq!(img_cmyk.get_pixel(1, 0).0, [0, 0, 0, 255]);       // Black
        assert_eq!(img_cmyk.get_pixel(2, 0).0, [0, 255, 255, 255]);   // Cyan
        assert_eq!(img_cmyk.get_pixel(3, 0).0, [255, 0, 0, 255]);     // Red

        // 5. PSB v2, 16-bit RGB, PackBits RLE (2x1)
        let psb_16 = build_test_psd(
            2,
            2,
            1,
            16,
            3,
            &[
                vec![0xFF, 0x00, 0x10, 0x00],
                vec![0x80, 0x00, 0x20, 0x00],
                vec![0x00, 0x00, 0xF0, 0x00],
            ],
            true,
        );
        let img_psb = decode_psd_bytes(&psb_16, "large.psb").unwrap();
        assert_eq!(img_psb.get_pixel(0, 0).0, [0xFF, 0x80, 0x00, 255]);
        assert_eq!(img_psb.get_pixel(1, 0).0, [0x10, 0x20, 0xF0, 255]);

        // 6. End-to-end compare_images & read_image_metadata on .psd files
        let p_left = tmp.join("a.psd");
        let p_right = tmp.join("b.psd");
        let rgb_mod = build_test_psd(
            1,
            2,
            1,
            8,
            3,
            &[vec![255, 255], vec![0, 255], vec![0, 0]],
            false,
        );
        std::fs::write(&p_left, &rgb_raw).unwrap();
        std::fs::write(&p_right, &rgb_mod).unwrap();

        let cmp = compare_images(&p_left, &p_right, 0, false).unwrap();
        assert_eq!(cmp.left.format, "PSD");
        assert!(cmp.left.data_url.starts_with("data:image/png;base64,"));
        assert_eq!(cmp.stats.mismatched_pixels, 1);

        let meta = read_image_metadata(&p_left).unwrap();
        assert_eq!(meta.format, "PSD");
        assert_eq!((meta.width, meta.height), (2, 1));
        assert_eq!(meta.color_type, "Rgb8");

        // Truncated PSD is cleanly rejected
        assert!(decode_psd_bytes(&rgb_raw[..20], "short.psd").is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    struct TestPsdLayerSpec<'a> {
        top: i32,
        left: i32,
        bottom: i32,
        right: i32,
        opacity: u8,
        flags: u8,
        use_rle: bool,
        /// `(channel_id, raw_plane_bytes)` where `-1 = Alpha, 0 = R, 1 = G, 2 = B`.
        channels: Vec<(i16, Vec<u8>)>,
        name: &'a str,
    }

    fn encode_packbits_plane(plane: &[u8], width: usize, height: usize) -> Vec<u8> {
        let mut rle_lines = Vec::with_capacity(height);
        for y in 0..height {
            let row = &plane[y * width..(y + 1) * width];
            let mut enc = Vec::new();
            if row.len() >= 2 && row.iter().all(|&b| b == row[0]) && row.len() <= 128 {
                let ctrl = (1i32 - row.len() as i32) as i8 as u8;
                enc.push(ctrl);
                enc.push(row[0]);
            } else {
                assert!(row.len() <= 128);
                enc.push((row.len() - 1) as u8);
                enc.extend_from_slice(row);
            }
            rle_lines.push(enc);
        }
        let mut out = Vec::new();
        out.extend_from_slice(&1u16.to_be_bytes());
        for line in &rle_lines {
            out.extend_from_slice(&(line.len() as u16).to_be_bytes());
        }
        for line in &rle_lines {
            out.extend_from_slice(line);
        }
        out
    }

    fn build_layered_psd_v1(
        width: u32,
        height: u32,
        layers: &[TestPsdLayerSpec<'_>],
        negative_layer_count: bool,
        section5_bytes: &[u8],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"8BPS");
        out.extend_from_slice(&1u16.to_be_bytes()); // v1 PSD
        out.extend_from_slice(&[0u8; 6]);
        out.extend_from_slice(&4u16.to_be_bytes()); // RGBA header channels
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&8u16.to_be_bytes()); // 8-bit
        out.extend_from_slice(&3u16.to_be_bytes()); // RGB color mode
        out.extend_from_slice(&0u32.to_be_bytes()); // Section 2: empty
        out.extend_from_slice(&0u32.to_be_bytes()); // Section 3: empty

        // Encode each channel payload first so layer records know exact data lengths
        let mut encoded_layers: Vec<Vec<(i16, Vec<u8>)>> = Vec::with_capacity(layers.len());
        for layer in layers {
            let lw = (layer.right - layer.left).max(0) as usize;
            let lh = (layer.bottom - layer.top).max(0) as usize;
            let mut ch_encoded = Vec::with_capacity(layer.channels.len());
            for (cid, plane) in &layer.channels {
                let data = if lw == 0 || lh == 0 {
                    0u16.to_be_bytes().to_vec()
                } else if layer.use_rle {
                    encode_packbits_plane(plane, lw, lh)
                } else {
                    let mut raw = Vec::with_capacity(2 + plane.len());
                    raw.extend_from_slice(&0u16.to_be_bytes());
                    raw.extend_from_slice(plane);
                    raw
                };
                ch_encoded.push((*cid, data));
            }
            encoded_layers.push(ch_encoded);
        }

        // Build Layer Info body
        let mut layer_info = Vec::new();
        let count_i16 = if negative_layer_count {
            -(layers.len() as i16)
        } else {
            layers.len() as i16
        };
        layer_info.extend_from_slice(&count_i16.to_be_bytes());

        for (layer, chs) in layers.iter().zip(&encoded_layers) {
            layer_info.extend_from_slice(&layer.top.to_be_bytes());
            layer_info.extend_from_slice(&layer.left.to_be_bytes());
            layer_info.extend_from_slice(&layer.bottom.to_be_bytes());
            layer_info.extend_from_slice(&layer.right.to_be_bytes());
            layer_info.extend_from_slice(&(chs.len() as u16).to_be_bytes());
            for (cid, data) in chs {
                layer_info.extend_from_slice(&cid.to_be_bytes());
                layer_info.extend_from_slice(&(data.len() as u32).to_be_bytes());
            }
            layer_info.extend_from_slice(b"8BIM");
            layer_info.extend_from_slice(b"norm");
            layer_info.push(layer.opacity);
            layer_info.push(0); // clipping
            layer_info.push(layer.flags);
            layer_info.push(0); // filler

            // Extra data: empty mask (4), empty blending ranges (4), Pascal layer name padded to 4
            let mut extra = Vec::new();
            extra.extend_from_slice(&0u32.to_be_bytes());
            extra.extend_from_slice(&0u32.to_be_bytes());
            let name_bytes = layer.name.as_bytes();
            let name_len = name_bytes.len().min(255);
            extra.push(name_len as u8);
            extra.extend_from_slice(&name_bytes[..name_len]);
            while !(extra.len() - 8).is_multiple_of(4) {
                extra.push(0);
            }
            layer_info.extend_from_slice(&(extra.len() as u32).to_be_bytes());
            layer_info.extend_from_slice(&extra);
        }

        // Channel image data for every layer in order
        for chs in &encoded_layers {
            for (_, data) in chs {
                layer_info.extend_from_slice(data);
            }
        }
        // Pad Layer Info length to a multiple of 2 per PSD specification
        if !layer_info.len().is_multiple_of(2) {
            layer_info.push(0);
        }

        // Section 4: Layer and Mask Information = layer_info_len(4) + layer_info + global_mask_len(4)
        let mut sec4 = Vec::new();
        sec4.extend_from_slice(&(layer_info.len() as u32).to_be_bytes());
        sec4.extend_from_slice(&layer_info);
        sec4.extend_from_slice(&0u32.to_be_bytes()); // empty global layer mask info

        out.extend_from_slice(&(sec4.len() as u32).to_be_bytes());
        out.extend_from_slice(&sec4);
        out.extend_from_slice(section5_bytes);
        out
    }

    #[test]
    fn psd_multilayer_alpha_compositor_fallback_and_direct_decode() {
        let tmp = tmp_dir("psd_layers");

        // 4x2 canvas, negative layer count (-3), NO Section 5 composite bytes:
        // - Layer 0 (bottom, visible, Raw): red [255,0,0] on x=0..3, channel alpha=204 (0.8), opacity=255
        // - Layer 1 (middle, visible, PackBits RLE): blue [0,0,255] on x=1..4, channel alpha=255, opacity=128
        // - Layer 2 (top, HIDDEN flags=0x02, Raw): opaque green [0,255,0] across full 4x2 (must be ignored!)
        let layers = vec![
            TestPsdLayerSpec {
                top: 0,
                left: 0,
                bottom: 2,
                right: 3,
                opacity: 255,
                flags: 0x00,
                use_rle: false,
                channels: vec![
                    (-1, vec![204; 6]),
                    (0, vec![255; 6]),
                    (1, vec![0; 6]),
                    (2, vec![0; 6]),
                ],
                name: "RedBase",
            },
            TestPsdLayerSpec {
                top: 0,
                left: 1,
                bottom: 2,
                right: 4,
                opacity: 128,
                flags: 0x00,
                use_rle: true,
                channels: vec![
                    (0, vec![0; 6]),
                    (1, vec![0; 6]),
                    (2, vec![255; 6]),
                    (-1, vec![255; 6]),
                ],
                name: "BlueOverlay",
            },
            TestPsdLayerSpec {
                top: 0,
                left: 0,
                bottom: 2,
                right: 4,
                opacity: 255,
                flags: 0x02, // hidden!
                use_rle: false,
                channels: vec![(0, vec![0; 8]), (1, vec![255; 8]), (2, vec![0; 8])],
                name: "HiddenGreen",
            },
        ];

        let psd_no_s5 = build_layered_psd_v1(4, 2, &layers, true, &[]);

        // Expected Porter-Duff Source-Over RGBA values:
        // x=0: only red (a=204) -> [255, 0, 0, 204]
        // x=1,2: blue (sa=128/255) over red (da=204/255):
        //   out_a = 128/255 + (204/255)*(127/255) = 229.6/255 -> 230
        //   out_r = (255 * 101.6) / 229.6 = 112.84 -> 113
        //   out_g = 0
        //   out_b = (255 * 128.0) / 229.6 = 142.16 -> 142
        // x=3: only blue (a=128) -> [0, 0, 255, 128]
        let assert_expected = |img: &RgbaImage| {
            assert_eq!(img.dimensions(), (4, 2));
            for y in 0..2 {
                assert_eq!(img.get_pixel(0, y).0, [255, 0, 0, 204]);
                assert_eq!(img.get_pixel(1, y).0, [113, 0, 142, 230]);
                assert_eq!(img.get_pixel(2, y).0, [113, 0, 142, 230]);
                assert_eq!(img.get_pixel(3, y).0, [0, 0, 255, 128]);
            }
        };

        // 1. Automatic fallback inside decode_psd_bytes when Section 5 is absent
        let img_fallback = decode_psd_bytes(&psd_no_s5, "no_compat.psd").unwrap();
        assert_expected(&img_fallback);

        // 2. Direct layer-only decoding via decode_psd_layers_only
        let img_direct = decode_psd_layers_only(&psd_no_s5, "no_compat.psd").unwrap();
        assert_expected(&img_direct);

        // 3. Truncated Section 5 (just compression header, missing pixel bytes) also falls back cleanly
        let psd_trunc_s5 = build_layered_psd_v1(4, 2, &layers, false, &[0x00, 0x00, 0x11]);
        let img_trunc = decode_psd_bytes(&psd_trunc_s5, "trunc_s5.psd").unwrap();
        assert_expected(&img_trunc);

        // 4. Negative/off-canvas layer coordinates clip cleanly without panicking
        let clipped_layers = vec![TestPsdLayerSpec {
            top: -1,
            left: -1,
            bottom: 1,
            right: 2,
            opacity: 255,
            flags: 0x00,
            use_rle: false,
            // 3x2 layer: only bottom row (ly=1) at lx=1,2 maps to canvas (0,0) and (1,0)
            channels: vec![
                (0, vec![10, 20, 30, 40, 200, 210]),
                (1, vec![0, 0, 0, 0, 50, 60]),
                (2, vec![0, 0, 0, 0, 70, 80]),
            ],
            name: "Clipped",
        }];
        let psd_clipped = build_layered_psd_v1(3, 2, &clipped_layers, false, &[]);
        let img_clipped = decode_psd_layers_only(&psd_clipped, "clipped.psd").unwrap();
        assert_eq!(img_clipped.get_pixel(0, 0).0, [200, 50, 70, 255]);
        assert_eq!(img_clipped.get_pixel(1, 0).0, [210, 60, 80, 255]);
        assert_eq!(img_clipped.get_pixel(2, 0).0, [0, 0, 0, 0]);
        assert_eq!(img_clipped.get_pixel(0, 1).0, [0, 0, 0, 0]);

        // 5. Safety caps: >64 layers and >8192 canvas dimension rejected cleanly
        let too_many_layers: Vec<TestPsdLayerSpec<'_>> = (0..65)
            .map(|_| TestPsdLayerSpec {
                top: 0,
                left: 0,
                bottom: 0,
                right: 0,
                opacity: 255,
                flags: 0,
                use_rle: false,
                channels: vec![],
                name: "L",
            })
            .collect();
        let psd_65 = build_layered_psd_v1(2, 2, &too_many_layers, false, &[]);
        assert!(matches!(
            decode_psd_layers_only(&psd_65, "too_many.psd"),
            Err(cleardiff_core::CoreError::FileTooLarge(_))
        ));

        let psd_oversize = build_layered_psd_v1(8_193, 2, &clipped_layers, false, &[]);
        assert!(matches!(
            decode_psd_layers_only(&psd_oversize, "oversize.psd"),
            Err(cleardiff_core::CoreError::FileTooLarge(_))
        ));

        // 6. End-to-end compare_images works seamlessly on layered PSD without Section 5
        let p_a = tmp.join("layer_a.psd");
        let p_b = tmp.join("layer_b.psd");
        std::fs::write(&p_a, &psd_no_s5).unwrap();
        std::fs::write(&p_b, &psd_no_s5).unwrap();
        let cmp = compare_images(&p_a, &p_b, 0, false).unwrap();
        assert_eq!(cmp.left.format, "PSD");
        assert!(cmp.stats.identical);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn heif_avif_magic_detection_ispe_metadata_and_clean_error_on_invalid_payload() {
        let make_isobmff = |major: &[u8; 4], compat: &[&[u8; 4]], dims: Option<(u32, u32)>| -> Vec<u8> {
            let ftyp_size = (16 + compat.len() * 4) as u32;
            let mut buf = Vec::new();
            buf.extend_from_slice(&ftyp_size.to_be_bytes());
            buf.extend_from_slice(b"ftyp");
            buf.extend_from_slice(major);
            buf.extend_from_slice(&0u32.to_be_bytes());
            for c in compat {
                buf.extend_from_slice(*c);
            }
            if let Some((w, h)) = dims {
                buf.extend_from_slice(&20u32.to_be_bytes());
                buf.extend_from_slice(b"ispe");
                buf.extend_from_slice(&0u32.to_be_bytes());
                buf.extend_from_slice(&w.to_be_bytes());
                buf.extend_from_slice(&h.to_be_bytes());
            }
            buf
        };

        let heic = make_isobmff(b"heic", &[b"mif1"], Some((1920, 1080)));
        let heif = make_isobmff(b"mif1", &[b"hevc"], Some((640, 480)));
        let avif_compat = make_isobmff(b"mif1", &[b"avif"], Some((800, 600)));
        let plain_mif1 = make_isobmff(b"mif1", &[], None);

        assert_eq!(detect_heif_avif_format("x.bin", &heic), Some("HEIC"));
        assert_eq!(detect_heif_avif_format("x.bin", &heif), Some("HEIC"));
        assert_eq!(detect_heif_avif_format("x.bin", &avif_compat), Some("AVIF"));
        assert_eq!(detect_heif_avif_format("x.bin", &plain_mif1), Some("HEIF"));
        assert_eq!(detect_heif_avif_format("x.png", b"\x89PNG\r\n\x1A\n"), None);

        let heic_meta = read_image_metadata_from_bytes(&heic, "photo.heic").unwrap();
        assert_eq!(heic_meta.format, "HEIC");
        assert_eq!((heic_meta.width, heic_meta.height), (1920, 1080));

        let avif_meta = read_image_metadata_from_bytes(&avif_compat, "pic.avif").unwrap();
        assert_eq!(avif_meta.format, "AVIF");
        assert_eq!((avif_meta.width, avif_meta.height), (800, 600));

        // Decoding a stub HEIC payload without valid compressed image data must fail gracefully
        // with a localized error (never panic, and never leak temp files).
        let err = decode_raster_frame(&heic, "stub.heic", 0);
        assert!(err.is_err());
    }

    #[test]
    fn ssim_and_psnr_identical_images_return_one_and_none() {
        let mut img = RgbaImage::new(32, 32);
        for y in 0..32 {
            for x in 0..32 {
                img.put_pixel(
                    x,
                    y,
                    Rgba([((x * 7) % 256) as u8, ((y * 11) % 256) as u8, 120, 255]),
                );
            }
        }
        let (_, stats) = diff_rgba_images(&img, &img.clone(), 0, false);
        assert!(stats.identical);
        assert_eq!(stats.ssim, Some(1.0));
        assert_eq!(stats.psnr_db, None);

        // Verify camelCase serialization and backward-compatible serde(default) deserialization
        let json = serde_json::to_string(&stats).unwrap();
        assert!(json.contains("\"ssim\":1.0"));
        assert!(json.contains("\"psnrDb\":null"));
        let legacy_json = r#"{"totalPixels":16,"mismatchedPixels":0,"mismatchPercent":0.0,"maxChannelDelta":0,"identical":true,"sameDimensions":true}"#;
        let parsed: ImageDiffStats = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.ssim, None);
        assert_eq!(parsed.psnr_db, None);
    }

    #[test]
    fn ssim_and_psnr_slight_change_matches_analytical_values() {
        // 16x16 textured gradient; add uniform +2 delta to every RGB channel on right.
        let mut left = RgbaImage::new(16, 16);
        let mut right = RgbaImage::new(16, 16);
        for y in 0..16 {
            for x in 0..16 {
                let r = (x * 12 + 20) as u8;
                let g = (y * 12 + 20) as u8;
                let b = ((x + y) * 6 + 30) as u8;
                left.put_pixel(x, y, Rgba([r, g, b, 255]));
                right.put_pixel(x, y, Rgba([r + 2, g + 2, b + 2, 255]));
            }
        }
        let (_, stats) = diff_rgba_images_with_options(
            &left,
            &right,
            &ImageCompareOptions {
                tolerance: 0,
                ..Default::default()
            },
        );
        let ssim = stats.ssim.expect("ssim");
        assert!(
            ssim > 0.99 && ssim < 1.0,
            "expected high SSIM for +2 luminance shift, got {ssim}"
        );
        // Exact analytical PSNR for uniform +2 delta per RGB channel:
        // MSE = 4.0 -> 10 * log10(255^2 / 4) = 42.1102... -> 42.11 dB
        assert_eq!(stats.psnr_db, Some(42.11));
    }

    #[test]
    fn ssim_and_psnr_inverted_images_yield_low_ssim_and_low_psnr() {
        // 1. Solid black vs solid white -> MSE = 255^2, PSNR = 0.0 dB, SSIM ~= 0.0001
        let black = RgbaImage::from_pixel(16, 16, Rgba([0, 0, 0, 255]));
        let white = RgbaImage::from_pixel(16, 16, Rgba([255, 255, 255, 255]));
        let (_, bw_stats) = diff_rgba_images(&black, &white, 0, false);
        assert_eq!(bw_stats.psnr_db, Some(0.0));
        let bw_ssim = bw_stats.ssim.expect("bw ssim");
        assert!(
            (0.0..=0.01).contains(&bw_ssim),
            "expected near-zero SSIM for black vs white, got {bw_ssim}"
        );

        // 2. Inverted high-contrast pattern -> negative raw covariance clamps cleanly to 0.0..=1.0
        let mut pat = RgbaImage::new(16, 16);
        let mut inv = RgbaImage::new(16, 16);
        for y in 0u32..16 {
            for x in 0u32..16 {
                let v = if (x + y).is_multiple_of(2) { 240u8 } else { 15u8 };
                pat.put_pixel(x, y, Rgba([v, v, v, 255]));
                inv.put_pixel(x, y, Rgba([255 - v, 255 - v, 255 - v, 255]));
            }
        }
        let (_, inv_stats) = diff_rgba_images(&pat, &inv, 0, false);
        let inv_ssim = inv_stats.ssim.expect("inv ssim");
        assert!(
            (0.0..=0.1).contains(&inv_ssim),
            "expected low clamped SSIM for inverted checkerboard, got {inv_ssim}"
        );
        let inv_psnr = inv_stats.psnr_db.expect("inv psnr");
        assert!(
            inv_psnr < 5.0,
            "expected very low PSNR for inverted pattern, got {inv_psnr}"
        );
    }

    #[test]
    fn ssim_and_psnr_handle_small_under_8x8_and_non_multiple_of_8_edges() {
        // 4x4 (< 8x8) uses single full-overlap block
        let a4 = RgbaImage::from_pixel(4, 4, Rgba([80, 120, 160, 255]));
        let mut b4 = a4.clone();
        let (_, same4) = diff_rgba_images(&a4, &b4, 0, false);
        assert_eq!(same4.ssim, Some(1.0));
        assert_eq!(same4.psnr_db, None);

        b4.put_pixel(2, 2, Rgba([200, 10, 10, 255]));
        let (_, diff4) = diff_rgba_images(&a4, &b4, 0, false);
        let s4 = diff4.ssim.expect("4x4 ssim");
        assert!((0.0..1.0).contains(&s4), "expected 0 <= ssim < 1, got {s4}");
        assert!(diff4.psnr_db.is_some());

        // 1x1 edge case: never panics or divides by zero
        let p1 = RgbaImage::from_pixel(1, 1, Rgba([10, 20, 30, 255]));
        let p2 = RgbaImage::from_pixel(1, 1, Rgba([200, 210, 220, 255]));
        let (_, one_same) = diff_rgba_images(&p1, &p1, 0, false);
        assert_eq!(one_same.ssim, Some(1.0));
        assert_eq!(one_same.psnr_db, None);
        let (_, one_diff) = diff_rgba_images(&p1, &p2, 0, false);
        assert!(one_diff.ssim.is_some_and(|v| (0.0..1.0).contains(&v)));
        assert!(one_diff.psnr_db.is_some());

        // 10x10 with change ONLY in right/bottom remainder corner (9, 9) must be detected!
        let a10 = RgbaImage::from_pixel(10, 10, Rgba([100, 100, 100, 255]));
        let mut b10 = a10.clone();
        b10.put_pixel(9, 9, Rgba([255, 0, 0, 255]));
        let (_, edge_diff) = diff_rgba_images(&a10, &b10, 0, false);
        assert!(edge_diff.ssim.is_some_and(|v| v < 1.0));
        assert!(edge_diff.psnr_db.is_some());
    }

    #[test]
    fn ssim_and_psnr_respect_alignment_offsets_and_parallel_path() {
        // 160x160 (> 16,384 px) exercises the rayon parallel path as well as offset alignment
        let mut left = RgbaImage::from_pixel(160, 160, Rgba([15, 25, 35, 255]));
        let mut right = RgbaImage::from_pixel(160, 160, Rgba([15, 25, 35, 255]));
        for y in 16..144 {
            for x in 16..144 {
                let px = Rgba([
                    ((x * 3 + y) % 256) as u8,
                    ((x + y * 5) % 256) as u8,
                    ((x * 7 + y * 2) % 256) as u8,
                    255,
                ]);
                left.put_pixel(x, y, px);
                right.put_pixel(x - 4, y - 3, px);
            }
        }

        // Unaligned (0, 0): shifted content -> lower SSIM and finite PSNR
        let (_, unaligned) = diff_rgba_images_with_options(&left, &right, &ImageCompareOptions::default());
        assert!(unaligned.ssim.is_some_and(|v| v < 0.9));
        assert!(unaligned.psnr_db.is_some());

        // Aligned (offset_x = 4, offset_y = 3): overlapping content matches identically -> SSIM = 1.0, PSNR = None
        let (_, aligned) = diff_rgba_images_with_options(
            &left,
            &right,
            &ImageCompareOptions {
                offset_x: 4,
                offset_y: 3,
                ..Default::default()
            },
        );
        assert_eq!(aligned.ssim, Some(1.0));
        assert_eq!(aligned.psnr_db, None);

        // Negative offset (-4, -3) with swapped left/right also recovers perfect overlap
        let (_, rev_aligned) = diff_rgba_images_with_options(
            &right,
            &left,
            &ImageCompareOptions {
                offset_x: -4,
                offset_y: -3,
                ..Default::default()
            },
        );
        assert_eq!(rev_aligned.ssim, Some(1.0));
        assert_eq!(rev_aligned.psnr_db, None);

        // Disjoint offset with zero overlapping pixels returns (None, None) cleanly
        let (no_ssim, no_psnr) = compute_image_quality_metrics(&left, &right, 500, 0);
        assert_eq!(no_ssim, None);
        assert_eq!(no_psnr, None);
    }

    #[test]
    fn roi_crop_same_rect_and_dual_independent_rects_across_different_sizes() {
        let tmp = tmp_dir("roi_crop");

        // 1. Same ROI crops matching inner region while ignoring noisy border differences
        let mut left = RgbaImage::from_pixel(64, 48, Rgba([20, 20, 20, 255]));
        let mut right = RgbaImage::from_pixel(64, 48, Rgba([240, 10, 10, 255])); // completely different border
        for y in 12..36 {
            for x in 16..48 {
                let px = Rgba([((x * 5) % 255) as u8, ((y * 7) % 255) as u8, 180, 255]);
                left.put_pixel(x, y, px);
                right.put_pixel(x, y, px);
            }
        }
        let p_l = tmp.join("same_roi_l.png");
        let p_r = tmp.join("same_roi_r.png");
        left.save(&p_l).unwrap();
        right.save(&p_r).unwrap();

        let full_cmp = compare_images(&p_l, &p_r, 0, false).unwrap();
        assert!(!full_cmp.stats.identical);

        let roi_cmp = compare_images_with_options(
            &p_l,
            &p_r,
            &ImageCompareOptions {
                tolerance: 0,
                roi: Some(ImageRoiRect {
                    x: 16,
                    y: 12,
                    width: 32,
                    height: 24,
                }),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(roi_cmp.stats.identical);
        assert!(roi_cmp.stats.same_dimensions);
        assert_eq!(roi_cmp.stats.mismatched_pixels, 0);
        assert_eq!(roi_cmp.stats.ssim, Some(1.0));
        assert_eq!((roi_cmp.left.width, roi_cmp.left.height), (32, 24));
        assert_eq!((roi_cmp.right.width, roi_cmp.right.height), (32, 24));

        // Clamping test: ROI extending past right/bottom edges clamps cleanly without panicking
        let clamped = clamp_roi_rect(
            ImageRoiRect {
                x: 50,
                y: 40,
                width: 100,
                height: 100,
            },
            64,
            48,
        );
        assert_eq!(
            clamped,
            ImageRoiRect {
                x: 50,
                y: 40,
                width: 14,
                height: 8,
            }
        );
        let oob = clamp_roi_rect(
            ImageRoiRect {
                x: 500,
                y: 500,
                width: 20,
                height: 20,
            },
            64,
            48,
        );
        assert_eq!(
            oob,
            ImageRoiRect {
                x: 63,
                y: 47,
                width: 1,
                height: 1,
            }
        );

        // 2. Dual independent ROI across two completely differently sized screenshots (120x80 vs 200x150)
        let mut shot_a = RgbaImage::from_pixel(120, 80, Rgba([15, 25, 35, 255]));
        let mut shot_b = RgbaImage::from_pixel(200, 150, Rgba([220, 210, 200, 255]));
        // Identical 24x18 UI button placed at (10, 14) in shot_a and at (130, 95) in shot_b
        for dy in 0..18u32 {
            for dx in 0..24u32 {
                let px = Rgba([(40 + dx * 6) as u8, (80 + dy * 8) as u8, 210, 255]);
                shot_a.put_pixel(10 + dx, 14 + dy, px);
                shot_b.put_pixel(130 + dx, 95 + dy, px);
            }
        }
        let p_a = tmp.join("shot_a.png");
        let p_b = tmp.join("shot_b.png");
        shot_a.save(&p_a).unwrap();
        shot_b.save(&p_b).unwrap();

        let dual_match = compare_images_with_options(
            &p_a,
            &p_b,
            &ImageCompareOptions {
                tolerance: 0,
                roi: Some(ImageRoiRect {
                    x: 10,
                    y: 14,
                    width: 24,
                    height: 18,
                }),
                right_roi: Some(ImageRoiRect {
                    x: 130,
                    y: 95,
                    width: 24,
                    height: 18,
                }),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(dual_match.stats.identical);
        assert!(dual_match.stats.same_dimensions);
        assert_eq!(dual_match.stats.total_pixels, 24 * 18);
        assert_eq!(dual_match.stats.ssim, Some(1.0));
        assert_eq!((dual_match.left.width, dual_match.left.height), (24, 18));
        assert_eq!((dual_match.right.width, dual_match.right.height), (24, 18));

        // Perturb one pixel inside right's UI component and verify diff_rgba_images_with_options detects it
        shot_b.put_pixel(135, 100, Rgba([255, 0, 0, 255]));
        let (_, dual_diff) = diff_rgba_images_with_options(
            &shot_a,
            &shot_b,
            &ImageCompareOptions {
                tolerance: 0,
                roi: Some(ImageRoiRect {
                    x: 10,
                    y: 14,
                    width: 24,
                    height: 18,
                }),
                right_roi: Some(ImageRoiRect {
                    x: 130,
                    y: 95,
                    width: 24,
                    height: 18,
                }),
                ..Default::default()
            },
        );
        assert!(!dual_diff.identical);
        assert_eq!(dual_diff.mismatched_pixels, 1);
        assert_eq!(
            dual_diff.diff_bbox,
            Some(DiffBoundingBox {
                x: 5,
                y: 5,
                width: 1,
                height: 1,
                pixel_count: 1,
            })
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn test_crc32_ieee(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn inject_png_iccp_chunk(png_bytes: &[u8], profile_name: &str) -> Vec<u8> {
        // Insert valid iCCP chunk right after PNG signature (8) + IHDR chunk (25) = offset 33.
        let mut payload = Vec::new();
        payload.extend_from_slice(profile_name.as_bytes());
        payload.push(0); // NUL terminator
        payload.push(0); // compression method = zlib
        // Valid 2-byte minimal zlib stream for empty payload (header 0x78 0x9C + raw empty block + Adler32)
        payload.extend_from_slice(&[0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]);

        let mut chunk = Vec::with_capacity(12 + payload.len());
        chunk.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        chunk.extend_from_slice(b"iCCP");
        chunk.extend_from_slice(&payload);
        let crc = test_crc32_ieee(&chunk[4..]);
        chunk.extend_from_slice(&crc.to_be_bytes());

        let mut out = Vec::with_capacity(png_bytes.len() + chunk.len());
        out.extend_from_slice(&png_bytes[..33]);
        out.extend_from_slice(&chunk);
        out.extend_from_slice(&png_bytes[33..]);
        out
    }

    fn build_icc_v2_profile(desc: &str) -> Vec<u8> {
        let mut icc = vec![0u8; 128];
        icc[36..40].copy_from_slice(b"acsp");
        // Tag table: 1 tag ("desc") at offset 144
        icc.extend_from_slice(&1u32.to_be_bytes());
        let mut desc_tag = Vec::new();
        desc_tag.extend_from_slice(b"desc");
        desc_tag.extend_from_slice(&0u32.to_be_bytes());
        let ascii_len = (desc.len() + 1) as u32;
        desc_tag.extend_from_slice(&ascii_len.to_be_bytes());
        desc_tag.extend_from_slice(desc.as_bytes());
        desc_tag.push(0);

        icc.extend_from_slice(b"desc");
        icc.extend_from_slice(&144u32.to_be_bytes());
        icc.extend_from_slice(&(desc_tag.len() as u32).to_be_bytes());
        icc.extend_from_slice(&desc_tag);
        let total = icc.len() as u32;
        icc[0..4].copy_from_slice(&total.to_be_bytes());
        icc
    }

    fn build_icc_v4_mluc_profile(desc: &str) -> Vec<u8> {
        let mut icc = vec![0u8; 128];
        icc[36..40].copy_from_slice(b"acsp");
        icc.extend_from_slice(&1u32.to_be_bytes());

        let utf16_bytes: Vec<u8> = desc
            .encode_utf16()
            .flat_map(|u| u.to_be_bytes())
            .collect();
        let mut mluc_tag = Vec::new();
        mluc_tag.extend_from_slice(b"mluc");
        mluc_tag.extend_from_slice(&0u32.to_be_bytes());
        mluc_tag.extend_from_slice(&1u32.to_be_bytes()); // record_count
        mluc_tag.extend_from_slice(&12u32.to_be_bytes()); // record_size
        mluc_tag.extend_from_slice(b"enUS");
        mluc_tag.extend_from_slice(&(utf16_bytes.len() as u32).to_be_bytes());
        mluc_tag.extend_from_slice(&28u32.to_be_bytes()); // string offset inside mluc tag
        mluc_tag.extend_from_slice(&utf16_bytes);

        icc.extend_from_slice(b"desc");
        icc.extend_from_slice(&144u32.to_be_bytes());
        icc.extend_from_slice(&(mluc_tag.len() as u32).to_be_bytes());
        icc.extend_from_slice(&mluc_tag);
        let total = icc.len() as u32;
        icc[0..4].copy_from_slice(&total.to_be_bytes());
        icc
    }

    fn inject_jpeg_app2_icc(jpeg_bytes: &[u8], icc: &[u8], split_chunks: usize) -> Vec<u8> {
        let parts = split_chunks.max(1);
        let chunk_sz = icc.len().div_ceil(parts).max(1);
        let slices: Vec<&[u8]> = icc.chunks(chunk_sz).collect();
        let count = slices.len() as u8;

        let mut out = Vec::with_capacity(jpeg_bytes.len() + icc.len() + slices.len() * 20);
        out.extend_from_slice(&jpeg_bytes[..2]); // SOI
        for (idx, part) in slices.iter().enumerate() {
            let mut seg = Vec::with_capacity(14 + part.len());
            seg.extend_from_slice(b"ICC_PROFILE\0");
            seg.push((idx + 1) as u8);
            seg.push(count);
            seg.extend_from_slice(part);
            out.extend_from_slice(&[0xFF, 0xE2]);
            out.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
            out.extend_from_slice(&seg);
        }
        out.extend_from_slice(&jpeg_bytes[2..]);
        out
    }

    #[test]
    fn detects_png_iccp_jpeg_app2_icc_and_image_bit_depth() {
        let tmp = tmp_dir("icc_bitdepth");

        // 1. Unit check for all bit depths from image::ColorType
        assert_eq!(color_type_bit_depth(image::ColorType::L8), 8);
        assert_eq!(color_type_bit_depth(image::ColorType::Rgba8), 8);
        assert_eq!(color_type_bit_depth(image::ColorType::Rgb16), 16);
        assert_eq!(color_type_bit_depth(image::ColorType::Rgba16), 16);
        assert_eq!(color_type_bit_depth(image::ColorType::Rgb32F), 32);
        assert_eq!(color_type_bit_depth(image::ColorType::Rgba32F), 32);

        // 2. PNG with embedded iCCP profile ("Display P3") + 16-bit RGB PNG bit depth detection
        let mut png8_buf = Vec::new();
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(8, 8, Rgba([100, 150, 200, 255])))
            .write_to(&mut Cursor::new(&mut png8_buf), ImageFormat::Png)
            .unwrap();
        let png_p3 = inject_png_iccp_chunk(&png8_buf, "Display P3");
        assert_eq!(extract_icc_profile(&png_p3).as_deref(), Some("Display P3"));
        assert_eq!(extract_icc_profile(&png8_buf), None);

        let p_png_p3 = tmp.join("p3.png");
        let p_png16 = tmp.join("deep16.png");
        std::fs::write(&p_png_p3, &png_p3).unwrap();
        let img16 =
            image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::from_pixel(8, 8, image::Rgb([30_000, 40_000, 50_000]));
        DynamicImage::ImageRgb16(img16).save(&p_png16).unwrap();

        let cmp_png = compare_images(&p_png_p3, &p_png16, 0, false).unwrap();
        assert_eq!(cmp_png.left.icc_profile.as_deref(), Some("Display P3"));
        assert_eq!(cmp_png.left.bit_depth, Some(8));
        assert_eq!(cmp_png.right.icc_profile, None);
        assert_eq!(cmp_png.right.bit_depth, Some(16));

        // Verify serde(skip_serializing_if = "Option::is_none") & camelCase
        let json_left = serde_json::to_string(&cmp_png.left).unwrap();
        assert!(json_left.contains("\"iccProfile\":\"Display P3\""));
        assert!(json_left.contains("\"bitDepth\":8"));
        let json_right = serde_json::to_string(&cmp_png.right).unwrap();
        assert!(!json_right.contains("\"iccProfile\""));
        assert!(json_right.contains("\"bitDepth\":16"));

        // 3. JPEG with ICC v2 `desc` tag (single APP2) & ICC v4 `mluc` tag (multi-segment APP2)
        let mut raw_jpg = Vec::new();
        DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            8,
            8,
            image::Rgb([80, 120, 160]),
        ))
        .write_to(&mut Cursor::new(&mut raw_jpg), ImageFormat::Jpeg)
        .unwrap();

        let jpg_v2 = inject_jpeg_app2_icc(&raw_jpg, &build_icc_v2_profile("Adobe RGB (1998)"), 1);
        let jpg_v4 =
            inject_jpeg_app2_icc(&raw_jpg, &build_icc_v4_mluc_profile("sRGB IEC61966-2.1"), 3);

        let p_jpg_v2 = tmp.join("v2.jpg");
        let p_jpg_v4 = tmp.join("v4.jpg");
        std::fs::write(&p_jpg_v2, &jpg_v2).unwrap();
        std::fs::write(&p_jpg_v4, &jpg_v4).unwrap();

        let cmp_jpg = compare_images(&p_jpg_v2, &p_jpg_v4, 0, false).unwrap();
        assert_eq!(
            cmp_jpg.left.icc_profile.as_deref(),
            Some("Adobe RGB (1998)")
        );
        assert_eq!(
            cmp_jpg.right.icc_profile.as_deref(),
            Some("sRGB IEC61966-2.1")
        );
        assert_eq!(cmp_jpg.left.bit_depth, Some(8));
        assert_eq!(cmp_jpg.right.bit_depth, Some(8));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn composes_three_way_image_merge_atomically_and_roundtrips_regions() {
        let tmp = tmp_dir("three_way_merge");
        let p_base = tmp.join("base.png");
        let p_left = tmp.join("left.png");
        let p_right = tmp.join("right.png");
        let p_out = tmp.join("merged.png");

        let c_base = Rgba([10, 10, 10, 255]);
        let c_left = Rgba([220, 40, 40, 255]);
        let c_right = Rgba([40, 80, 240, 255]);

        RgbaImage::from_pixel(16, 12, c_base).save(&p_base).unwrap();
        RgbaImage::from_pixel(16, 12, c_left).save(&p_left).unwrap();
        RgbaImage::from_pixel(20, 12, c_right).save(&p_right).unwrap(); // wider right image

        let regions = vec![
            ImageCompositeRegion {
                x: 0,
                y: 0,
                width: 6,
                height: 6,
                source: "left".into(),
            },
            ImageCompositeRegion {
                x: 10,
                y: 4,
                width: 15, // extends past 20 -> clamped cleanly
                height: 8,
                source: "right".into(),
            },
            // Overlapping override back to base inside left's box
            ImageCompositeRegion {
                x: 2,
                y: 2,
                width: 2,
                height: 2,
                source: "base".into(),
            },
        ];

        let meta = compose_three_way_image_merge(
            p_base.to_str().unwrap(),
            p_left.to_str().unwrap(),
            p_right.to_str().unwrap(),
            "base",
            &regions,
            p_out.to_str().unwrap(),
        )
        .unwrap();

        assert_eq!((meta.width, meta.height), (20, 12));
        assert_eq!(meta.format, "PNG");
        assert_eq!(meta.color_type, "Rgba8");
        assert_eq!(meta.bit_depth, Some(8));
        assert!(meta.data_url.starts_with("data:image/png;base64,"));
        let disk_bytes = std::fs::read(&p_out).unwrap();
        assert_eq!(meta.file_size, disk_bytes.len() as u64);
        assert_eq!(meta.sha256, sha256_hex(&disk_bytes));

        // Decode saved PNG back from disk and verify every region pixel
        let decoded = image::open(&p_out).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (20, 12));
        assert_eq!(*decoded.get_pixel(0, 0), c_left); // left region
        assert_eq!(*decoded.get_pixel(2, 2), c_base); // later overlapping base override wins
        assert_eq!(*decoded.get_pixel(8, 2), c_base); // untouched default base area
        assert_eq!(*decoded.get_pixel(12, 6), c_right); // right region
        assert_eq!(*decoded.get_pixel(19, 11), c_right); // right region in extended width
        assert_eq!(*decoded.get_pixel(18, 1), Rgba([0, 0, 0, 0])); // outside base width on untouched row

        // Invalid source & traversal output path are cleanly rejected
        assert!(compose_three_way_image_merge(
            p_base.to_str().unwrap(),
            p_left.to_str().unwrap(),
            p_right.to_str().unwrap(),
            "unknown",
            &[],
            p_out.to_str().unwrap(),
        )
        .is_err());
        assert!(compose_three_way_image_merge(
            p_base.to_str().unwrap(),
            p_left.to_str().unwrap(),
            p_right.to_str().unwrap(),
            "base",
            &[],
            "../evil.png",
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
