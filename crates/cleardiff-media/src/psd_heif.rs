use std::io::{Cursor, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cleardiff_core::{CoreError, CoreResult};
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageFormat, RgbaImage};

use crate::{check_image_dimensions, image_limits, MAX_IMAGE_DIMENSION, MAX_IMAGE_FILE_BYTES};

const PSD_MAX_CHANNELS: u16 = 56;
const PSD_MAX_LAYERS: usize = 64;
const PSD_LAYER_MAX_CANVAS_DIM: u32 = 8_192;
const PSD_LAYER_MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;
const HEIF_CONVERTER_TIMEOUT: Duration = Duration::from_secs(15);
static HEIF_TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// Photoshop PSD / PSB (8BPS v1 & v2) decoder
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PsdHeader {
    pub version: u16,
    pub channels: u16,
    pub width: u32,
    pub height: u32,
    pub depth: u16,
    pub color_mode: u16,
}

/// Returns `true` when `raw` begins with the Photoshop `8BPS` header magic.
pub fn is_psd_bytes(raw: &[u8]) -> bool {
    raw.len() >= 26 && &raw[0..4] == b"8BPS"
}

fn read_u16_be(raw: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = raw.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_be_bytes(b))
}

fn read_i16_be(raw: &[u8], off: usize) -> Option<i16> {
    let b: [u8; 2] = raw.get(off..off + 2)?.try_into().ok()?;
    Some(i16::from_be_bytes(b))
}

fn read_u32_be(raw: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = raw.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(b))
}

fn read_i32_be(raw: &[u8], off: usize) -> Option<i32> {
    let b: [u8; 4] = raw.get(off..off + 4)?.try_into().ok()?;
    Some(i32::from_be_bytes(b))
}

fn read_u64_be(raw: &[u8], off: usize) -> Option<u64> {
    let b: [u8; 8] = raw.get(off..off + 8)?.try_into().ok()?;
    Some(u64::from_be_bytes(b))
}

pub(crate) fn parse_psd_header(raw: &[u8], display: &str) -> CoreResult<PsdHeader> {
    if !is_psd_bytes(raw) {
        return Err(CoreError::ParseError(format!(
            "不是有效的 PSD/PSB 文件头 ({display})"
        )));
    }
    let version = read_u16_be(raw, 4)
        .ok_or_else(|| CoreError::ParseError(format!("PSD 文件头截断 ({display})")))?;
    if version != 1 && version != 2 {
        return Err(CoreError::ParseError(format!(
            "不支持的 PSD 版本 {version} ({display})"
        )));
    }
    let channels = read_u16_be(raw, 12).unwrap_or(0);
    let height = read_u32_be(raw, 14).unwrap_or(0);
    let width = read_u32_be(raw, 18).unwrap_or(0);
    let depth = read_u16_be(raw, 22).unwrap_or(0);
    let color_mode = read_u16_be(raw, 24).unwrap_or(0);

    if width == 0 || height == 0 {
        return Err(CoreError::ParseError(format!(
            "PSD 尺寸无效 ({width}×{height}, {display})"
        )));
    }
    if channels == 0 || channels > PSD_MAX_CHANNELS {
        return Err(CoreError::ParseError(format!(
            "PSD 通道数无效 ({channels}, {display})"
        )));
    }
    check_image_dimensions(width, height, display)?;
    Ok(PsdHeader {
        version,
        channels,
        width,
        height,
        depth,
        color_mode,
    })
}

pub(crate) fn psd_format_label(version: u16) -> &'static str {
    if version == 2 {
        "PSB"
    } else {
        "PSD"
    }
}

pub(crate) fn psd_color_type_info(h: &PsdHeader) -> (String, u16, bool) {
    let (label, has_alpha, active_ch): (&str, bool, u16) = match h.color_mode {
        1 => {
            if h.channels >= 2 {
                ("La", true, 2)
            } else {
                ("L", false, 1)
            }
        }
        2 => ("Indexed", false, 1),
        3 => {
            if h.channels >= 4 {
                ("Rgba", true, 4)
            } else {
                ("Rgb", false, 3)
            }
        }
        4 => {
            if h.channels >= 5 {
                ("Cmyka", true, 5)
            } else {
                ("Cmyk", false, 4)
            }
        }
        _ => ("Other", false, h.channels.min(4)),
    };
    let bpp = h.depth.saturating_mul(active_ch);
    (format!("{label}{}", h.depth), bpp, has_alpha)
}

fn decode_packbits_line(src: &[u8], expected_len: usize, display: &str) -> CoreResult<Vec<u8>> {
    let mut out = Vec::with_capacity(expected_len);
    let mut i = 0usize;
    while i < src.len() && out.len() < expected_len {
        let control = src[i] as i8;
        i += 1;
        if control >= 0 {
            let count = usize::from(control as u8) + 1;
            let end = i.checked_add(count).ok_or_else(|| {
                CoreError::ParseError(format!("PSD RLE 数据溢出 ({display})"))
            })?;
            if end > src.len() {
                return Err(CoreError::ParseError(format!(
                    "PSD RLE 字面量数据截断 ({display})"
                )));
            }
            let take = count.min(expected_len - out.len());
            out.extend_from_slice(&src[i..i + take]);
            i = end;
        } else if control != -128 {
            let count = (1i32 - i32::from(control)) as usize;
            let &val = src.get(i).ok_or_else(|| {
                CoreError::ParseError(format!("PSD RLE 重复字节截断 ({display})"))
            })?;
            i += 1;
            let take = count.min(expected_len - out.len());
            out.resize(out.len() + take, val);
        }
    }
    if out.len() < expected_len {
        out.resize(expected_len, 0);
    }
    Ok(out)
}

#[inline]
fn sample_to_u8(plane: &[u8], pixel_idx: usize, depth: u16) -> u8 {
    if depth == 16 {
        plane.get(pixel_idx * 2).copied().unwrap_or(0)
    } else {
        plane.get(pixel_idx).copied().unwrap_or(0)
    }
}

struct PsdSections<'a> {
    hdr: PsdHeader,
    color_mode_data: &'a [u8],
    layer_section: &'a [u8],
    composite_section: &'a [u8],
}

fn parse_psd_sections<'a>(raw: &'a [u8], display: &str) -> CoreResult<PsdSections<'a>> {
    let hdr = parse_psd_header(raw, display)?;
    if hdr.depth != 8 && hdr.depth != 16 {
        return Err(CoreError::ParseError(format!(
            "暂不支持 {} 位色深的 PSD 图像，仅支持 8/16 位 ({display})",
            hdr.depth
        )));
    }

    // Section 2: Color Mode Data
    let mut pos = 26usize;
    let color_mode_len = read_u32_be(raw, pos)
        .ok_or_else(|| CoreError::ParseError(format!("PSD 色彩数据段截断 ({display})")))?
        as usize;
    pos = pos
        .checked_add(4)
        .ok_or_else(|| CoreError::ParseError(format!("PSD 偏移溢出 ({display})")))?;
    let color_mode_end = pos
        .checked_add(color_mode_len)
        .filter(|&e| e <= raw.len())
        .ok_or_else(|| CoreError::ParseError(format!("PSD 色彩数据段越界 ({display})")))?;
    let color_mode_data = &raw[pos..color_mode_end];
    pos = color_mode_end;

    // Section 3: Image Resources
    let res_len = read_u32_be(raw, pos)
        .ok_or_else(|| CoreError::ParseError(format!("PSD 图像资源段截断 ({display})")))?
        as usize;
    pos = pos
        .checked_add(4)
        .and_then(|p| p.checked_add(res_len))
        .filter(|&e| e <= raw.len())
        .ok_or_else(|| CoreError::ParseError(format!("PSD 图像资源段越界 ({display})")))?;

    // Section 4: Layer and Mask Information (u32 for v1 PSD, u64 for v2 PSB)
    let layer_len_u64 = if hdr.version == 2 {
        let v = read_u64_be(raw, pos)
            .ok_or_else(|| CoreError::ParseError(format!("PSB 图层段截断 ({display})")))?;
        pos = pos
            .checked_add(8)
            .ok_or_else(|| CoreError::ParseError(format!("PSB 偏移溢出 ({display})")))?;
        v
    } else {
        let v = read_u32_be(raw, pos)
            .ok_or_else(|| CoreError::ParseError(format!("PSD 图层段截断 ({display})")))?;
        pos = pos
            .checked_add(4)
            .ok_or_else(|| CoreError::ParseError(format!("PSD 偏移溢出 ({display})")))?;
        u64::from(v)
    };
    let layer_len = usize::try_from(layer_len_u64)
        .map_err(|_| CoreError::ParseError(format!("PSD 图层段长度越界 ({display})")))?;
    let layer_end = pos
        .checked_add(layer_len)
        .filter(|&e| e <= raw.len())
        .ok_or_else(|| CoreError::ParseError(format!("PSD 图层段越界 ({display})")))?;
    let layer_section = &raw[pos..layer_end];
    let composite_section = &raw[layer_end..];

    Ok(PsdSections {
        hdr,
        color_mode_data,
        layer_section,
        composite_section,
    })
}

fn decode_psd_composite_section(
    hdr: &PsdHeader,
    color_mode_data: &[u8],
    composite: &[u8],
    display: &str,
) -> CoreResult<RgbaImage> {
    let needed_channels: usize = match hdr.color_mode {
        1 => {
            if hdr.channels >= 2 {
                2
            } else {
                1
            }
        }
        2 => {
            if hdr.depth != 8 {
                return Err(CoreError::ParseError(format!(
                    "PSD 索引色模式仅支持 8 位 ({display})"
                )));
            }
            1
        }
        3 => {
            if hdr.channels < 3 {
                return Err(CoreError::ParseError(format!(
                    "PSD RGB 图像通道数不足 ({}, {display})",
                    hdr.channels
                )));
            }
            if hdr.channels >= 4 {
                4
            } else {
                3
            }
        }
        4 => {
            if hdr.channels < 4 {
                return Err(CoreError::ParseError(format!(
                    "PSD CMYK 图像通道数不足 ({}, {display})",
                    hdr.channels
                )));
            }
            if hdr.channels >= 5 {
                5
            } else {
                4
            }
        }
        mode => {
            return Err(CoreError::ParseError(format!(
                "暂不支持该 PSD 色彩模式 ({mode})，支持灰度/索引/RGB/RGBA/CMYK ({display})"
            )));
        }
    };

    // Section 5: Merged Composite Image Data
    let compression = read_u16_be(composite, 0)
        .ok_or_else(|| CoreError::ParseError(format!("PSD 合成图像数据缺失 ({display})")))?;
    let mut pos = 2usize;

    let width = hdr.width as usize;
    let height = hdr.height as usize;
    let bytes_per_sample = usize::from(hdr.depth / 8);
    let row_bytes = width
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CoreError::FileTooLarge(format!("PSD 行宽溢出 ({display})")))?;
    let plane_bytes = height
        .checked_mul(row_bytes)
        .ok_or_else(|| CoreError::FileTooLarge(format!("PSD 通道大小溢出 ({display})")))?;

    let mut planes: Vec<Vec<u8>> = Vec::with_capacity(needed_channels);

    match compression {
        0 => {
            // Raw planar image data
            for _ in 0..needed_channels {
                let end = pos
                    .checked_add(plane_bytes)
                    .filter(|&e| e <= composite.len())
                    .ok_or_else(|| {
                        CoreError::ParseError(format!("PSD 原始像素数据截断 ({display})"))
                    })?;
                planes.push(composite[pos..end].to_vec());
                pos = end;
            }
        }
        1 => {
            // PackBits RLE: scanline byte-count table covers ALL `hdr.channels * height` scanlines.
            let total_scanlines = usize::from(hdr.channels)
                .checked_mul(height)
                .ok_or_else(|| CoreError::FileTooLarge(format!("PSD 扫描线数溢出 ({display})")))?;
            let count_entry_bytes = if hdr.version == 2 { 4usize } else { 2usize };
            let table_bytes = total_scanlines
                .checked_mul(count_entry_bytes)
                .ok_or_else(|| CoreError::FileTooLarge(format!("PSD RLE 长度表溢出 ({display})")))?;
            let data_start = pos
                .checked_add(table_bytes)
                .filter(|&e| e <= composite.len())
                .ok_or_else(|| {
                    CoreError::ParseError(format!("PSD RLE 扫描线长度表截断 ({display})"))
                })?;

            let needed_lines = needed_channels.saturating_mul(height);
            let mut scanline_lens = Vec::with_capacity(needed_lines);
            for line_idx in 0..needed_lines {
                let off = pos + line_idx * count_entry_bytes;
                let line_len = if hdr.version == 2 {
                    read_u32_be(composite, off).unwrap_or(0) as usize
                } else {
                    usize::from(read_u16_be(composite, off).unwrap_or(0))
                };
                scanline_lens.push(line_len);
            }

            let mut rle_pos = data_start;
            for ch in 0..needed_channels {
                let mut plane = Vec::with_capacity(plane_bytes);
                for y in 0..height {
                    let line_len = scanline_lens[ch * height + y];
                    let line_end = rle_pos
                        .checked_add(line_len)
                        .filter(|&e| e <= composite.len())
                        .ok_or_else(|| {
                            CoreError::ParseError(format!("PSD RLE 扫描线数据截断 ({display})"))
                        })?;
                    let decoded =
                        decode_packbits_line(&composite[rle_pos..line_end], row_bytes, display)?;
                    plane.extend_from_slice(&decoded);
                    rle_pos = line_end;
                }
                planes.push(plane);
            }
        }
        other => {
            return Err(CoreError::ParseError(format!(
                "暂不支持该 PSD 压缩方式 ({other})，支持未压缩与 PackBits RLE ({display})"
            )));
        }
    }

    let pixel_count = width
        .checked_mul(height)
        .ok_or_else(|| CoreError::FileTooLarge(format!("PSD 像素总数溢出 ({display})")))?;
    let mut rgba_buf = vec![0u8; pixel_count * 4];

    match hdr.color_mode {
        1 => {
            // Grayscale (+ optional alpha)
            let g_plane = &planes[0];
            let a_plane = planes.get(1);
            for idx in 0..pixel_count {
                let g = sample_to_u8(g_plane, idx, hdr.depth);
                let a = a_plane
                    .map(|p| sample_to_u8(p, idx, hdr.depth))
                    .unwrap_or(255);
                let out = idx * 4;
                rgba_buf[out] = g;
                rgba_buf[out + 1] = g;
                rgba_buf[out + 2] = g;
                rgba_buf[out + 3] = a;
            }
        }
        2 => {
            // Indexed (768-byte non-interleaved R[256], G[256], B[256] palette)
            if color_mode_data.len() < 768 {
                return Err(CoreError::ParseError(format!(
                    "PSD 索引回调色板长度不足 ({}, {display})",
                    color_mode_data.len()
                )));
            }
            let idx_plane = &planes[0];
            for (idx, &palette_idx) in idx_plane.iter().enumerate().take(pixel_count) {
                let pi = usize::from(palette_idx);
                let out = idx * 4;
                rgba_buf[out] = color_mode_data[pi];
                rgba_buf[out + 1] = color_mode_data[256 + pi];
                rgba_buf[out + 2] = color_mode_data[512 + pi];
                rgba_buf[out + 3] = 255;
            }
        }
        3 => {
            // RGB (+ optional alpha)
            let r_plane = &planes[0];
            let g_plane = &planes[1];
            let b_plane = &planes[2];
            let a_plane = planes.get(3);
            for idx in 0..pixel_count {
                let out = idx * 4;
                rgba_buf[out] = sample_to_u8(r_plane, idx, hdr.depth);
                rgba_buf[out + 1] = sample_to_u8(g_plane, idx, hdr.depth);
                rgba_buf[out + 2] = sample_to_u8(b_plane, idx, hdr.depth);
                rgba_buf[out + 3] = a_plane
                    .map(|p| sample_to_u8(p, idx, hdr.depth))
                    .unwrap_or(255);
            }
        }
        4 => {
            // CMYK (+ optional alpha). Photoshop stores CMYK channels inverted (255 = 0% ink, 0 = 100% ink).
            let c_plane = &planes[0];
            let m_plane = &planes[1];
            let y_plane = &planes[2];
            let k_plane = &planes[3];
            let a_plane = planes.get(4);
            for idx in 0..pixel_count {
                let c = u16::from(sample_to_u8(c_plane, idx, hdr.depth));
                let m = u16::from(sample_to_u8(m_plane, idx, hdr.depth));
                let y = u16::from(sample_to_u8(y_plane, idx, hdr.depth));
                let k = u16::from(sample_to_u8(k_plane, idx, hdr.depth));
                let out = idx * 4;
                rgba_buf[out] = ((c * k + 127) / 255) as u8;
                rgba_buf[out + 1] = ((m * k + 127) / 255) as u8;
                rgba_buf[out + 2] = ((y * k + 127) / 255) as u8;
                rgba_buf[out + 3] = a_plane
                    .map(|p| sample_to_u8(p, idx, hdr.depth))
                    .unwrap_or(255);
            }
        }
        _ => unreachable!(),
    }

    RgbaImage::from_raw(hdr.width, hdr.height, rgba_buf)
        .ok_or_else(|| CoreError::Internal(format!("构建 PSD 像素缓冲区失败 ({display})")))
}

#[derive(Debug, Clone)]
struct PsdLayerChannelInfo {
    channel_id: i16,
    data_len: usize,
}

#[derive(Debug, Clone)]
struct PsdLayerRecord {
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
    channels: Vec<PsdLayerChannelInfo>,
    opacity: u8,
    flags: u8,
}

impl PsdLayerRecord {
    #[inline]
    fn is_visible(&self) -> bool {
        (self.flags & 0x02) == 0
    }
}

fn decode_psd_layer_channel(
    ch_data: &[u8],
    version: u16,
    layer_w: usize,
    layer_h: usize,
    depth: u16,
    display: &str,
) -> CoreResult<Vec<u8>> {
    let compression = read_u16_be(ch_data, 0)
        .ok_or_else(|| CoreError::ParseError(format!("PSD 图层通道数据截断 ({display})")))?;
    let bytes_per_sample = usize::from(depth / 8);
    let row_bytes = layer_w
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CoreError::FileTooLarge(format!("PSD 图层行宽溢出 ({display})")))?;
    let plane_bytes = layer_h
        .checked_mul(row_bytes)
        .ok_or_else(|| CoreError::FileTooLarge(format!("PSD 图层通道缓冲区溢出 ({display})")))?;

    match compression {
        0 => {
            let end = 2usize
                .checked_add(plane_bytes)
                .filter(|&e| e <= ch_data.len())
                .ok_or_else(|| {
                    CoreError::ParseError(format!("PSD 图层原始通道数据截断 ({display})"))
                })?;
            Ok(ch_data[2..end].to_vec())
        }
        1 => {
            let count_entry_bytes = if version == 2 { 4usize } else { 2usize };
            let table_bytes = layer_h
                .checked_mul(count_entry_bytes)
                .ok_or_else(|| {
                    CoreError::FileTooLarge(format!("PSD 图层 RLE 长度表溢出 ({display})"))
                })?;
            let data_start = 2usize
                .checked_add(table_bytes)
                .filter(|&e| e <= ch_data.len())
                .ok_or_else(|| {
                    CoreError::ParseError(format!("PSD 图层 RLE 扫描线长度表截断 ({display})"))
                })?;

            let mut plane = Vec::with_capacity(plane_bytes);
            let mut rle_pos = data_start;
            for y in 0..layer_h {
                let off = 2 + y * count_entry_bytes;
                let line_len = if version == 2 {
                    read_u32_be(ch_data, off).unwrap_or(0) as usize
                } else {
                    usize::from(read_u16_be(ch_data, off).unwrap_or(0))
                };
                let line_end = rle_pos
                    .checked_add(line_len)
                    .filter(|&e| e <= ch_data.len())
                    .ok_or_else(|| {
                        CoreError::ParseError(format!("PSD 图层 RLE 扫描线数据截断 ({display})"))
                    })?;
                let decoded =
                    decode_packbits_line(&ch_data[rle_pos..line_end], row_bytes, display)?;
                plane.extend_from_slice(&decoded);
                rle_pos = line_end;
            }
            Ok(plane)
        }
        other => Err(CoreError::ParseError(format!(
            "暂不支持该 PSD 图层通道压缩方式 ({other})，支持未压缩与 PackBits RLE ({display})"
        ))),
    }
}

fn layer_channel_needed(color_mode: u16, channel_id: i16) -> bool {
    match color_mode {
        1 => matches!(channel_id, -1 | 0),
        3 => matches!(channel_id, -1..=2),
        4 => matches!(channel_id, -1..=3),
        _ => false,
    }
}

fn decode_psd_layers_composite(
    hdr: &PsdHeader,
    layer_section: &[u8],
    display: &str,
) -> CoreResult<RgbaImage> {
    if !matches!(hdr.color_mode, 1 | 3 | 4) {
        return Err(CoreError::ParseError(format!(
            "PSD 多图层合成暂不支持色彩模式 {}，支持灰度/RGB/CMYK ({display})",
            hdr.color_mode
        )));
    }
    if hdr.width > PSD_LAYER_MAX_CANVAS_DIM || hdr.height > PSD_LAYER_MAX_CANVAS_DIM {
        return Err(CoreError::FileTooLarge(format!(
            "PSD 图层合成画布尺寸 ({}×{}) 超出安全上限 {PSD_LAYER_MAX_CANVAS_DIM}×{PSD_LAYER_MAX_CANVAS_DIM} ({display})",
            hdr.width, hdr.height
        )));
    }
    if layer_section.is_empty() {
        return Err(CoreError::ParseError(format!(
            "PSD 不包含图层信息段 ({display})"
        )));
    }

    let mut pos = 0usize;
    let layer_info_len_u64 = if hdr.version == 2 {
        let v = read_u64_be(layer_section, pos)
            .ok_or_else(|| CoreError::ParseError(format!("PSB 图层信息长度截断 ({display})")))?;
        pos += 8;
        v
    } else {
        let v = read_u32_be(layer_section, pos)
            .ok_or_else(|| CoreError::ParseError(format!("PSD 图层信息长度截断 ({display})")))?;
        pos += 4;
        u64::from(v)
    };
    let layer_info_len = usize::try_from(layer_info_len_u64)
        .map_err(|_| CoreError::ParseError(format!("PSD 图层信息长度越界 ({display})")))?;
    if layer_info_len < 2 {
        return Err(CoreError::ParseError(format!(
            "PSD 图层信息为空 ({display})"
        )));
    }
    let layer_info_end = pos
        .checked_add(layer_info_len)
        .filter(|&e| e <= layer_section.len())
        .ok_or_else(|| CoreError::ParseError(format!("PSD 图层信息段越界 ({display})")))?;

    let raw_layer_count = read_i16_be(layer_section, pos)
        .ok_or_else(|| CoreError::ParseError(format!("PSD 图层数量字段截断 ({display})")))?;
    pos += 2;
    let layer_count = usize::from(raw_layer_count.unsigned_abs());
    if layer_count == 0 {
        return Err(CoreError::ParseError(format!(
            "PSD 图层数量为 0 ({display})"
        )));
    }
    if layer_count > PSD_MAX_LAYERS {
        return Err(CoreError::FileTooLarge(format!(
            "PSD 图层数量 ({layer_count}) 超出安全上限 {PSD_MAX_LAYERS} ({display})"
        )));
    }

    // Parse all Layer Records first
    let mut records = Vec::with_capacity(layer_count);
    for _ in 0..layer_count {
        if pos.checked_add(18).is_none_or(|e| e > layer_info_end) {
            return Err(CoreError::ParseError(format!(
                "PSD 图层记录头截断 ({display})"
            )));
        }
        let top = read_i32_be(layer_section, pos).unwrap_or(0);
        let left = read_i32_be(layer_section, pos + 4).unwrap_or(0);
        let bottom = read_i32_be(layer_section, pos + 8).unwrap_or(0);
        let right = read_i32_be(layer_section, pos + 12).unwrap_or(0);
        let num_channels = read_u16_be(layer_section, pos + 16).unwrap_or(0);
        pos += 18;

        if num_channels > PSD_MAX_CHANNELS {
            return Err(CoreError::ParseError(format!(
                "PSD 图层通道数无效 ({num_channels}, {display})"
            )));
        }
        let mut channels = Vec::with_capacity(usize::from(num_channels));
        let ch_entry_size = if hdr.version == 2 { 10usize } else { 6usize };
        for _ in 0..num_channels {
            if pos
                .checked_add(ch_entry_size)
                .is_none_or(|e| e > layer_info_end)
            {
                return Err(CoreError::ParseError(format!(
                    "PSD 图层通道描述截断 ({display})"
                )));
            }
            let channel_id = read_i16_be(layer_section, pos).unwrap_or(0);
            let data_len_u64 = if hdr.version == 2 {
                read_u64_be(layer_section, pos + 2).unwrap_or(0)
            } else {
                u64::from(read_u32_be(layer_section, pos + 2).unwrap_or(0))
            };
            let data_len = usize::try_from(data_len_u64).map_err(|_| {
                CoreError::ParseError(format!("PSD 图层通道长度越界 ({display})"))
            })?;
            pos += ch_entry_size;
            channels.push(PsdLayerChannelInfo {
                channel_id,
                data_len,
            });
        }

        // Blend mode signature ("8BIM") + blend mode key (4) + opacity (1) + clipping (1)
        // + flags (1) + filler (1) + extra data length (4) = 16 bytes
        if pos.checked_add(16).is_none_or(|e| e > layer_info_end) {
            return Err(CoreError::ParseError(format!(
                "PSD 图层混合模式与标志段截断 ({display})"
            )));
        }
        if &layer_section[pos..pos + 4] != b"8BIM" {
            return Err(CoreError::ParseError(format!(
                "PSD 图层混合模式签名无效 ({display})"
            )));
        }
        let opacity = layer_section[pos + 8];
        let flags = layer_section[pos + 10];
        let extra_len = read_u32_be(layer_section, pos + 12).unwrap_or(0) as usize;
        pos = pos
            .checked_add(16)
            .and_then(|p| p.checked_add(extra_len))
            .filter(|&e| e <= layer_info_end)
            .ok_or_else(|| {
                CoreError::ParseError(format!("PSD 图层扩展数据越界 ({display})"))
            })?;

        records.push(PsdLayerRecord {
            top,
            left,
            bottom,
            right,
            channels,
            opacity,
            flags,
        });
    }

    let canvas_w = hdr.width as usize;
    let canvas_h = hdr.height as usize;
    let pixel_count = canvas_w
        .checked_mul(canvas_h)
        .ok_or_else(|| CoreError::FileTooLarge(format!("PSD 画布像素总数溢出 ({display})")))?;
    let mut canvas = vec![0u8; pixel_count * 4];
    let bytes_per_sample = usize::from(hdr.depth / 8);
    let mut total_layer_bytes = 0usize;

    // Decode & Porter-Duff Source-Over composite each layer bottom-to-top
    for layer in &records {
        let layer_w_i64 = i64::from(layer.right) - i64::from(layer.left);
        let layer_h_i64 = i64::from(layer.bottom) - i64::from(layer.top);

        let x_start = i64::from(layer.left).max(0);
        let x_end = i64::from(layer.right).min(i64::from(hdr.width));
        let y_start = i64::from(layer.top).max(0);
        let y_end = i64::from(layer.bottom).min(i64::from(hdr.height));

        let should_composite = layer.is_visible()
            && layer.opacity > 0
            && layer_w_i64 > 0
            && layer_h_i64 > 0
            && x_start < x_end
            && y_start < y_end;

        let mut ch_alpha: Option<Vec<u8>> = None;
        let mut ch_0: Option<Vec<u8>> = None;
        let mut ch_1: Option<Vec<u8>> = None;
        let mut ch_2: Option<Vec<u8>> = None;
        let mut ch_3: Option<Vec<u8>> = None;

        for ch in &layer.channels {
            let ch_end = pos
                .checked_add(ch.data_len)
                .filter(|&e| e <= layer_info_end)
                .ok_or_else(|| {
                    CoreError::ParseError(format!("PSD 图层像素通道数据越界 ({display})"))
                })?;
            let ch_slice = &layer_section[pos..ch_end];
            pos = ch_end;

            if !should_composite || !layer_channel_needed(hdr.color_mode, ch.channel_id) {
                continue;
            }

            let layer_w = usize::try_from(layer_w_i64).map_err(|_| {
                CoreError::FileTooLarge(format!("PSD 图层宽度越界 ({display})"))
            })?;
            let layer_h = usize::try_from(layer_h_i64).map_err(|_| {
                CoreError::FileTooLarge(format!("PSD 图层高度越界 ({display})"))
            })?;
            let plane_bytes = layer_w
                .checked_mul(layer_h)
                .and_then(|px| px.checked_mul(bytes_per_sample))
                .ok_or_else(|| {
                    CoreError::FileTooLarge(format!("PSD 图层通道内存溢出 ({display})"))
                })?;
            total_layer_bytes = total_layer_bytes
                .checked_add(plane_bytes)
                .filter(|&tot| tot <= PSD_LAYER_MAX_TOTAL_BYTES)
                .ok_or_else(|| {
                    CoreError::FileTooLarge(format!(
                        "PSD 图层解码总内存超出安全上限 256 MiB ({display})"
                    ))
                })?;

            let decoded =
                decode_psd_layer_channel(ch_slice, hdr.version, layer_w, layer_h, hdr.depth, display)?;
            match ch.channel_id {
                -1 => ch_alpha = Some(decoded),
                0 => ch_0 = Some(decoded),
                1 => ch_1 = Some(decoded),
                2 => ch_2 = Some(decoded),
                3 => ch_3 = Some(decoded),
                _ => {}
            }
        }

        if !should_composite {
            continue;
        }
        let has_color = match hdr.color_mode {
            1 => ch_0.is_some(),
            3 => ch_0.is_some() && ch_1.is_some() && ch_2.is_some(),
            4 => ch_0.is_some() && ch_1.is_some() && ch_2.is_some() && ch_3.is_some(),
            _ => false,
        };
        if !has_color {
            continue;
        }

        let layer_w = layer_w_i64 as usize;
        let opacity_norm = f64::from(layer.opacity) / 255.0;

        for cy in y_start..y_end {
            let ly = (cy - i64::from(layer.top)) as usize;
            let cy_u = cy as usize;
            for cx in x_start..x_end {
                let lx = (cx - i64::from(layer.left)) as usize;
                let l_idx = ly * layer_w + lx;

                let ch_a = ch_alpha
                    .as_deref()
                    .map_or(1.0, |p| f64::from(sample_to_u8(p, l_idx, hdr.depth)) / 255.0);
                let sa = ch_a * opacity_norm;
                if sa <= 0.0 {
                    continue;
                }

                let (sr, sg, sb) = match hdr.color_mode {
                    1 => {
                        let g = f64::from(sample_to_u8(
                            ch_0.as_deref().unwrap_or(&[]),
                            l_idx,
                            hdr.depth,
                        ));
                        (g, g, g)
                    }
                    3 => (
                        f64::from(sample_to_u8(
                            ch_0.as_deref().unwrap_or(&[]),
                            l_idx,
                            hdr.depth,
                        )),
                        f64::from(sample_to_u8(
                            ch_1.as_deref().unwrap_or(&[]),
                            l_idx,
                            hdr.depth,
                        )),
                        f64::from(sample_to_u8(
                            ch_2.as_deref().unwrap_or(&[]),
                            l_idx,
                            hdr.depth,
                        )),
                    ),
                    4 => {
                        let c = u16::from(sample_to_u8(
                            ch_0.as_deref().unwrap_or(&[]),
                            l_idx,
                            hdr.depth,
                        ));
                        let m = u16::from(sample_to_u8(
                            ch_1.as_deref().unwrap_or(&[]),
                            l_idx,
                            hdr.depth,
                        ));
                        let y = u16::from(sample_to_u8(
                            ch_2.as_deref().unwrap_or(&[]),
                            l_idx,
                            hdr.depth,
                        ));
                        let k = u16::from(sample_to_u8(
                            ch_3.as_deref().unwrap_or(&[]),
                            l_idx,
                            hdr.depth,
                        ));
                        (
                            f64::from((c * k + 127) / 255),
                            f64::from((m * k + 127) / 255),
                            f64::from((y * k + 127) / 255),
                        )
                    }
                    _ => unreachable!(),
                };

                let dst_off = (cy_u * canvas_w + cx as usize) * 4;
                let da = f64::from(canvas[dst_off + 3]) / 255.0;
                let one_minus_sa = 1.0 - sa;
                let out_a = sa + da * one_minus_sa;
                if out_a <= 0.0 {
                    canvas[dst_off..dst_off + 4].fill(0);
                    continue;
                }
                let dr = f64::from(canvas[dst_off]);
                let dg = f64::from(canvas[dst_off + 1]);
                let db = f64::from(canvas[dst_off + 2]);
                let da_rem = da * one_minus_sa;

                canvas[dst_off] = ((sr * sa + dr * da_rem) / out_a)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                canvas[dst_off + 1] = ((sg * sa + dg * da_rem) / out_a)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                canvas[dst_off + 2] = ((sb * sa + db * da_rem) / out_a)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                canvas[dst_off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    RgbaImage::from_raw(hdr.width, hdr.height, canvas)
        .ok_or_else(|| CoreError::Internal(format!("构建 PSD 图层合成像素缓冲区失败 ({display})")))
}

/// Decodes and alpha-composites visible Photoshop `.psd` / `.psb` layers directly from Section 4
/// (Layer and Mask Information) in bottom-to-top Porter-Duff Source-Over order, ignoring Section 5
/// composite image data. Enforces strict bounds (max 64 layers, max 8192×8192 canvas, max 256 MiB
/// total layer buffer).
pub fn decode_psd_layers_only(raw: &[u8], display: &str) -> CoreResult<RgbaImage> {
    let sections = parse_psd_sections(raw, display)?;
    decode_psd_layers_composite(&sections.hdr, sections.layer_section, display)
}

/// Decodes a Photoshop `.psd` / `.psb` (`8BPS` v1/v2) merged composite image section into an
/// `RgbaImage`, automatically falling back to bottom-to-top multi-layer alpha compositing from
/// Section 4 when Section 5 composite image data is missing, empty, or truncated (e.g., files
/// saved without "Maximize Compatibility"). Supports 8-bit and 16-bit Grayscale, Indexed, RGB,
/// RGBA, CMYK, and CMYKA with Raw (0) or PackBits RLE (1) compression.
pub fn decode_psd_bytes(raw: &[u8], display: &str) -> CoreResult<RgbaImage> {
    let sections = parse_psd_sections(raw, display)?;
    match decode_psd_composite_section(
        &sections.hdr,
        sections.color_mode_data,
        sections.composite_section,
        display,
    ) {
        Ok(img) => Ok(img),
        Err(composite_err) => {
            if !sections.layer_section.is_empty() {
                match decode_psd_layers_composite(&sections.hdr, sections.layer_section, display) {
                    Ok(img) => return Ok(img),
                    Err(layer_err) if sections.composite_section.is_empty() => {
                        return Err(layer_err);
                    }
                    Err(_) => {}
                }
            }
            Err(composite_err)
        }
    }
}

// ---------------------------------------------------------------------------
// HEIC / HEIF / AVIF detection, ISOBMFF metadata & bounded OS converter fallback
// ---------------------------------------------------------------------------

/// Detects HEIC / HEIF / AVIF containers via ISOBMFF `ftyp` brands (`ftypheic`, `ftypmif1`,
/// `ftypavif`, etc.) or file extension.
pub fn detect_heif_avif_format(path_or_name: &str, raw: &[u8]) -> Option<&'static str> {
    if raw.len() >= 12 && &raw[4..8] == b"ftyp" {
        let box_size = read_u32_be(raw, 0).unwrap_or(0) as usize;
        let box_end = if box_size >= 12 {
            box_size.min(raw.len()).min(512)
        } else {
            raw.len().min(64)
        };
        let major = &raw[8..12];
        let mut saw_avif = matches!(major, b"avif" | b"avis");
        let mut saw_heic = matches!(
            major,
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"hevm" | b"hevs"
        );
        let mut saw_heif = matches!(major, b"mif1" | b"msf1");

        let mut off = 16usize;
        while off + 4 <= box_end {
            let brand = &raw[off..off + 4];
            if matches!(brand, b"avif" | b"avis") {
                saw_avif = true;
            } else if matches!(
                brand,
                b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"hevm" | b"hevs"
            ) {
                saw_heic = true;
            } else if matches!(brand, b"mif1" | b"msf1") {
                saw_heif = true;
            }
            off += 4;
        }
        if saw_avif {
            return Some("AVIF");
        }
        if saw_heic {
            return Some("HEIC");
        }
        if saw_heif {
            return Some("HEIF");
        }
    }

    let ext = Path::new(path_or_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "avif" => Some("AVIF"),
        "heic" => Some("HEIC"),
        "heif" => Some("HEIF"),
        _ => None,
    }
}

/// Extracts `(width, height)` from an ISOBMFF `ispe` (Image Spatial Extents) property box
/// without requiring external codecs.
pub(crate) fn parse_isobmff_ispe_dimensions(raw: &[u8]) -> Option<(u32, u32)> {
    let scan_end = raw.len().min(512 * 1024);
    if scan_end < 20 {
        return None;
    }
    let slice = &raw[..scan_end];
    let mut best: Option<(u32, u32)> = None;
    let mut i = 4usize;
    while i + 16 <= slice.len() {
        if &slice[i..i + 4] == b"ispe" {
            let size = read_u32_be(slice, i - 4).unwrap_or(0);
            let version_flags = read_u32_be(slice, i + 4).unwrap_or(u32::MAX);
            if size == 20 && version_flags == 0 {
                let w = read_u32_be(slice, i + 8).unwrap_or(0);
                let h = read_u32_be(slice, i + 12).unwrap_or(0);
                if w > 0 && h > 0 && w <= MAX_IMAGE_DIMENSION && h <= MAX_IMAGE_DIMENSION {
                    // Prefer the primary image over smaller embedded thumbnails.
                    let area = u64::from(w).saturating_mul(u64::from(h));
                    let best_area = best
                        .map(|(bw, bh)| u64::from(bw).saturating_mul(u64::from(bh)))
                        .unwrap_or(0);
                    if area > best_area {
                        best = Some((w, h));
                    }
                }
            }
        }
        i += 1;
    }
    best
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create() -> CoreResult<Self> {
        let pid = std::process::id();
        let seq = HEIF_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("cleardiff_media_conv_{pid}_{seq}"));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

enum ToolRunOutcome {
    NotInstalled,
    Converted,
    Failed(String),
    TimedOut,
}

fn run_converter_bounded(program: &str, args: &[&std::ffi::OsStr], out_path: &Path) -> ToolRunOutcome {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ToolRunOutcome::NotInstalled,
        Err(e) => return ToolRunOutcome::Failed(format!("{program}: {e}")),
    };

    let deadline = Instant::now() + HEIF_CONVERTER_TIMEOUT;
    let mut sleep_ms = 10u64;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() && out_path.is_file() {
                    return ToolRunOutcome::Converted;
                }
                return ToolRunOutcome::Failed(format!(
                    "{program} 退出码 {:?}",
                    status.code()
                ));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return ToolRunOutcome::TimedOut;
                }
                std::thread::sleep(Duration::from_millis(sleep_ms));
                sleep_ms = (sleep_ms + 10).min(50);
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return ToolRunOutcome::Failed(format!("{program}: {e}"));
            }
        }
    }
}

/// Attempts bounded OS-tool conversion for HEIC / HEIF / AVIF to PNG (timeout <= 15s,
/// automatic temp directory cleanup) when built-in decoding does not support the container.
pub(crate) fn decode_heif_avif_fallback(
    raw: &[u8],
    format: &str,
    display: &str,
) -> CoreResult<RgbaImage> {
    let guard = TempDirGuard::create()?;
    let ext = match format {
        "AVIF" => "avif",
        "HEIF" => "heif",
        _ => "heic",
    };
    let in_path = guard.path().join(format!("input.{ext}"));
    let out_path = guard.path().join("output.png");
    std::fs::write(&in_path, raw)?;

    let in_os = in_path.as_os_str();
    let out_os = out_path.as_os_str();

    let mut candidates: Vec<(&str, Vec<&std::ffi::OsStr>)> = Vec::new();
    #[cfg(target_os = "macos")]
    {
        candidates.push((
            "sips",
            vec![
                std::ffi::OsStr::new("-s"),
                std::ffi::OsStr::new("format"),
                std::ffi::OsStr::new("png"),
                in_os,
                std::ffi::OsStr::new("--out"),
                out_os,
            ],
        ));
    }
    if format == "AVIF" {
        candidates.push(("avifdec", vec![in_os, out_os]));
        candidates.push((
            "ffmpeg",
            vec![
                std::ffi::OsStr::new("-hide_banner"),
                std::ffi::OsStr::new("-loglevel"),
                std::ffi::OsStr::new("error"),
                std::ffi::OsStr::new("-y"),
                std::ffi::OsStr::new("-i"),
                in_os,
                std::ffi::OsStr::new("-frames:v"),
                std::ffi::OsStr::new("1"),
                out_os,
            ],
        ));
        candidates.push(("heif-convert", vec![in_os, out_os]));
    } else {
        candidates.push(("heif-convert", vec![in_os, out_os]));
        candidates.push((
            "ffmpeg",
            vec![
                std::ffi::OsStr::new("-hide_banner"),
                std::ffi::OsStr::new("-loglevel"),
                std::ffi::OsStr::new("error"),
                std::ffi::OsStr::new("-y"),
                std::ffi::OsStr::new("-i"),
                in_os,
                std::ffi::OsStr::new("-frames:v"),
                std::ffi::OsStr::new("1"),
                out_os,
            ],
        ));
    }

    let mut any_installed = false;
    let mut last_failure: Option<String> = None;
    for (prog, args) in &candidates {
        let _ = std::fs::remove_file(&out_path);
        match run_converter_bounded(prog, args, &out_path) {
            ToolRunOutcome::Converted => {
                let file = std::fs::File::open(&out_path)?;
                let mut png_bytes = Vec::new();
                file.take(MAX_IMAGE_FILE_BYTES.saturating_add(1))
                    .read_to_end(&mut png_bytes)?;
                if png_bytes.len() as u64 > MAX_IMAGE_FILE_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "{format} 转换结果超出大小上限 128 MB ({display})"
                    )));
                }
                let mut reader =
                    image::ImageReader::with_format(Cursor::new(&png_bytes), ImageFormat::Png);
                reader.limits(image_limits());
                let dec = reader.into_decoder().map_err(|e| {
                    CoreError::ParseError(format!("读取转换后的 {format} PNG 失败 ({display}): {e}"))
                })?;
                let (w, h) = dec.dimensions();
                check_image_dimensions(w, h, display)?;
                let img = DynamicImage::from_decoder(dec).map_err(|e| {
                    CoreError::ParseError(format!("解码转换后的 {format} 图像失败 ({display}): {e}"))
                })?;
                let (dw, dh) = img.dimensions();
                check_image_dimensions(dw, dh, display)?;
                return Ok(img.into_rgba8());
            }
            ToolRunOutcome::NotInstalled => continue,
            ToolRunOutcome::TimedOut => {
                any_installed = true;
                last_failure = Some(format!("{prog} 转换超时 (> 15s)"));
            }
            ToolRunOutcome::Failed(msg) => {
                any_installed = true;
                last_failure = Some(msg);
            }
        }
    }

    if !any_installed {
        return Err(CoreError::Unsupported(format!(
            "当前系统未检测到可用的 {format} 解码器，请安装系统编解码组件（如 libheif / avifdec / ffmpeg）后重试 / No system {format} codec found ({display})"
        )));
    }
    let detail = last_failure.unwrap_or_else(|| "转换失败".to_string());
    Err(CoreError::ParseError(format!(
        "无法解码 {format} 图像 ({display}): {detail}"
    )))
}
