use std::io::Cursor;
use std::path::Path;

use base64::Engine as _;
use cleardiff_core::{sha256_hex, validate_path, CoreError, CoreResult};
use image::{GenericImageView, ImageFormat, Rgba, RgbaImage};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageDiffStats {
    pub total_pixels: u64,
    pub mismatched_pixels: u64,
    pub mismatch_percent: f64,
    pub max_channel_delta: u8,
    pub identical: bool,
    pub same_dimensions: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageCompareResult {
    pub left: ImageMetaDto,
    pub right: ImageMetaDto,
    pub diff_data_url: String,
    pub stats: ImageDiffStats,
}

fn encode_png_data_url(img: &RgbaImage) -> CoreResult<String> {
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png)
        .map_err(|e| CoreError::Internal(format!("编码对比 PNG 失败: {e}")))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(buf.into_inner());
    Ok(format!("data:image/png;base64,{b64}"))
}

fn load_image_info(path: &Path) -> CoreResult<(ImageMetaDto, RgbaImage)> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let raw = std::fs::read(path)?;
    let format = image::guess_format(&raw)
        .map(|f| format!("{f:?}").to_uppercase())
        .unwrap_or_else(|_| "UNKNOWN".into());
    let dyn_img = image::load_from_memory(&raw)
        .map_err(|e| CoreError::ParseError(format!("解码图片失败 ({}): {e}", path.display())))?;
    let (width, height) = dyn_img.dimensions();
    let color_type = format!("{:?}", dyn_img.color());
    let rgba = dyn_img.to_rgba8();
    let mime = match format.as_str() {
        "JPEG" => "image/jpeg",
        "GIF" => "image/gif",
        "WEBP" => "image/webp",
        "BMP" => "image/bmp",
        "ICO" => "image/x-icon",
        _ => "image/png",
    };
    let data_url = if matches!(format.as_str(), "PNG" | "JPEG" | "GIF" | "WEBP" | "BMP" | "ICO") {
        let b64 = base64::engine::general_purpose::STANDARD.encode(&raw);
        format!("data:{mime};base64,{b64}")
    } else {
        encode_png_data_url(&rgba)?
    };

    Ok((
        ImageMetaDto {
            path: cleardiff_core::clean_display_path(path),
            width,
            height,
            format,
            color_type,
            file_size: raw.len() as u64,
            sha256: sha256_hex(&raw),
            data_url,
        },
        rgba,
    ))
}

/// Compares two raster images pixel-by-pixel with configurable RGB tolerance & alpha handling,
/// returning rich metadata + Beyond Compare-style visual mismatch PNG overlay.
pub fn compare_images(
    left_path: &Path,
    right_path: &Path,
    tolerance: u8,
    ignore_alpha: bool,
) -> CoreResult<ImageCompareResult> {
    let (left_meta, left_img) = load_image_info(left_path)?;
    let (right_meta, right_img) = load_image_info(right_path)?;

    let out_w = left_meta.width.max(right_meta.width).max(1);
    let out_h = left_meta.height.max(right_meta.height).max(1);
    let mut diff_img = RgbaImage::new(out_w, out_h);

    let mut mismatched_pixels = 0u64;
    let mut max_channel_delta = 0u8;

    for y in 0..out_h {
        for x in 0..out_w {
            let in_l = x < left_meta.width && y < left_meta.height;
            let in_r = x < right_meta.width && y < right_meta.height;

            match (in_l, in_r) {
                (true, true) => {
                    let lp = left_img.get_pixel(x, y).0;
                    let rp = right_img.get_pixel(x, y).0;
                    let dr = lp[0].abs_diff(rp[0]);
                    let dg = lp[1].abs_diff(rp[1]);
                    let db = lp[2].abs_diff(rp[2]);
                    let da = if ignore_alpha { 0 } else { lp[3].abs_diff(rp[3]) };
                    let delta = dr.max(dg).max(db).max(da);
                    if delta > max_channel_delta {
                        max_channel_delta = delta;
                    }
                    if delta > tolerance {
                        mismatched_pixels += 1;
                        // Vivid red-to-amber intensity scaled by delta
                        let intensity = (160u16 + (u16::from(delta) * 95 / 255)).min(255) as u8;
                        diff_img.put_pixel(x, y, Rgba([intensity, 36, 56, 255]));
                    } else {
                        // Subtle dimmed grayscale context so visual landmarks remain recognizable
                        let lum = ((u16::from(lp[0]) * 77 + u16::from(lp[1]) * 150 + u16::from(lp[2]) * 29) >> 8) as u8;
                        let muted = (u16::from(lum) / 2 + 24).min(255) as u8;
                        diff_img.put_pixel(x, y, Rgba([muted, muted, muted, 255]));
                    }
                }
                _ => {
                    // Dimension overhang highlighted in vivid cyan-blue (classic BC picture mismatch)
                    mismatched_pixels += 1;
                    max_channel_delta = 255;
                    diff_img.put_pixel(x, y, Rgba([56, 189, 248, 255]));
                }
            }
        }
    }

    let total_pixels = u64::from(out_w) * u64::from(out_h);
    let mismatch_percent = if total_pixels == 0 {
        0.0
    } else {
        (mismatched_pixels as f64 / total_pixels as f64) * 100.0
    };
    let same_dimensions = left_meta.width == right_meta.width && left_meta.height == right_meta.height;
    let identical = same_dimensions && mismatched_pixels == 0;

    let diff_data_url = encode_png_data_url(&diff_img)?;

    Ok(ImageCompareResult {
        left: left_meta,
        right: right_meta,
        diff_data_url,
        stats: ImageDiffStats {
            total_pixels,
            mismatched_pixels,
            mismatch_percent,
            max_channel_delta,
            identical,
            same_dimensions,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_png_images_with_tolerance() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_media_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let p1 = tmp.join("left.png");
        let p2 = tmp.join("right.png");

        let mut img1 = RgbaImage::from_pixel(10, 10, Rgba([100, 100, 100, 255]));
        let mut img2 = RgbaImage::from_pixel(10, 10, Rgba([100, 100, 100, 255]));
        img1.put_pixel(3, 3, Rgba([100, 100, 100, 255]));
        img2.put_pixel(3, 3, Rgba([105, 100, 100, 255])); // delta=5
        img2.put_pixel(7, 7, Rgba([255, 0, 0, 255]));     // delta=155

        img1.save(&p1).unwrap();
        img2.save(&p2).unwrap();

        let strict = compare_images(&p1, &p2, 0, false).unwrap();
        assert_eq!(strict.stats.mismatched_pixels, 2);
        assert!(!strict.stats.identical);

        let tol10 = compare_images(&p1, &p2, 10, false).unwrap();
        assert_eq!(tol10.stats.mismatched_pixels, 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
