//! Batch visual image regression gallery engine and self-contained localized HTML report
//! generator for ClearDiff.
//!
//! Recursively scans two directories for supported image assets, matches pairs by normalized
//! relative path (NFC-normalized and case-normalized on Windows), computes full pixel diffs,
//! perceptual SSIM, PSNR, and compact resized PNG thumbnails in parallel, and exports a
//! print-friendly single-file HTML visual regression gallery supporting all 17 locales + RTL.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use cleardiff_core::{clean_display_path, resolve_user_path, CoreError, CoreResult};
use image::RgbaImage;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::report::{escape_html, is_safe_image_data_url};
use crate::{
    build_svg_overlay_preview, check_image_dimensions, compute_svg_diff_stats, decode_raster_frame,
    diff_rgba_images, encode_png_data_url, encode_svg_data_url, is_svg_path_or_bytes,
    parse_svg_dimensions, read_validated,
};

pub const DEFAULT_GALLERY_MAX_IMAGES: usize = 120;
pub const MAX_GALLERY_IMAGES: usize = 500;
pub const DEFAULT_GALLERY_THUMB_DIM: u32 = 220;
pub const MIN_GALLERY_THUMB_DIM: u32 = 64;
pub const MAX_GALLERY_THUMB_DIM: u32 = 360;

const MAX_SCAN_DEPTH: usize = 64;
const MAX_SCAN_FILES_PER_SIDE: usize = 50_000;
const MAX_SVG_THUMB_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImageGalleryItemStatus {
    Identical,
    Different,
    LeftOnly,
    RightOnly,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageGalleryItem {
    pub rel_path: String,
    pub left_path: Option<String>,
    pub right_path: Option<String>,
    pub status: ImageGalleryItemStatus,
    pub left_width: Option<u32>,
    pub left_height: Option<u32>,
    pub right_width: Option<u32>,
    pub right_height: Option<u32>,
    pub mismatch_percent: f64,
    pub ssim: Option<f64>,
    pub psnr_db: Option<f64>,
    pub left_thumb_url: Option<String>,
    pub right_thumb_url: Option<String>,
    pub diff_thumb_url: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageGalleryReport {
    pub left_dir: String,
    pub right_dir: String,
    pub total_items: usize,
    pub identical_count: usize,
    pub different_count: usize,
    pub left_only_count: usize,
    pub right_only_count: usize,
    pub error_count: usize,
    pub truncated: bool,
    pub avg_ssim: Option<f64>,
    pub items: Vec<ImageGalleryItem>,
}

#[inline]
fn is_supported_gallery_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "svg" | "ico" | "psd"
    )
}

#[inline]
fn is_gallery_image_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(is_supported_gallery_extension)
}

// ---------------------------------------------------------------------------
// Zero-dependency Unicode NFC normalizer for cross-platform filename matching
// (Hangul Jamo algorithmic composition + Kana dakuten/handakuten + Latin/
//  Vietnamese/Turkish/European/Cyrillic canonical ordering & composition)
// ---------------------------------------------------------------------------

#[inline]
fn combining_class(c: char) -> u8 {
    match c {
        '\u{3099}' | '\u{309A}' => 8,
        '\u{0326}'..='\u{0328}' => 202,
        '\u{031B}' => 216,
        '\u{0323}'..='\u{0325}' | '\u{032E}' | '\u{0331}' | '\u{0332}' => 220,
        '\u{0300}'..='\u{0314}' => 230,
        '\u{0345}' => 240,
        _ => 0,
    }
}

#[inline]
fn compose_hangul(a: char, b: char) -> Option<char> {
    const S_BASE: u32 = 0xAC00;
    const L_BASE: u32 = 0x1100;
    const V_BASE: u32 = 0x1161;
    const T_BASE: u32 = 0x11A7;
    const L_COUNT: u32 = 19;
    const V_COUNT: u32 = 21;
    const T_COUNT: u32 = 28;
    const N_COUNT: u32 = V_COUNT * T_COUNT;
    const S_COUNT: u32 = L_COUNT * N_COUNT;

    let ca = a as u32;
    let cb = b as u32;

    // L + V -> LV syllable
    if (L_BASE..L_BASE + L_COUNT).contains(&ca) && (V_BASE..V_BASE + V_COUNT).contains(&cb) {
        let l_idx = ca - L_BASE;
        let v_idx = cb - V_BASE;
        return char::from_u32(S_BASE + (l_idx * V_COUNT + v_idx) * T_COUNT);
    }

    // LV syllable + T -> LVT syllable
    if (S_BASE..S_BASE + S_COUNT).contains(&ca)
        && (ca - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&cb)
    {
        let t_idx = cb - T_BASE;
        return char::from_u32(ca + t_idx);
    }

    None
}

fn compose_canonical_pair(starter: char, mark: char) -> Option<char> {
    if let Some(h) = compose_hangul(starter, mark) {
        return Some(h);
    }
    match (starter, mark) {
        // Hiragana dakuten (U+3099) & handakuten (U+309A)
        ('う', '\u{3099}') => Some('ゔ'),
        ('か', '\u{3099}') => Some('が'),
        ('き', '\u{3099}') => Some('ぎ'),
        ('く', '\u{3099}') => Some('ぐ'),
        ('け', '\u{3099}') => Some('げ'),
        ('こ', '\u{3099}') => Some('ご'),
        ('さ', '\u{3099}') => Some('ざ'),
        ('し', '\u{3099}') => Some('じ'),
        ('す', '\u{3099}') => Some('ず'),
        ('せ', '\u{3099}') => Some('ぜ'),
        ('そ', '\u{3099}') => Some('ぞ'),
        ('た', '\u{3099}') => Some('だ'),
        ('ち', '\u{3099}') => Some('ぢ'),
        ('つ', '\u{3099}') => Some('づ'),
        ('て', '\u{3099}') => Some('で'),
        ('と', '\u{3099}') => Some('ど'),
        ('は', '\u{3099}') => Some('ば'),
        ('ひ', '\u{3099}') => Some('び'),
        ('ふ', '\u{3099}') => Some('ぶ'),
        ('へ', '\u{3099}') => Some('べ'),
        ('ほ', '\u{3099}') => Some('ぼ'),
        ('は', '\u{309A}') => Some('ぱ'),
        ('ひ', '\u{309A}') => Some('ぴ'),
        ('ふ', '\u{309A}') => Some('ぷ'),
        ('へ', '\u{309A}') => Some('ぺ'),
        ('ほ', '\u{309A}') => Some('ぽ'),
        ('ゝ', '\u{3099}') => Some('ゞ'),

        // Katakana dakuten (U+3099) & handakuten (U+309A)
        ('ウ', '\u{3099}') => Some('ヴ'),
        ('カ', '\u{3099}') => Some('ガ'),
        ('キ', '\u{3099}') => Some('ギ'),
        ('ク', '\u{3099}') => Some('グ'),
        ('ケ', '\u{3099}') => Some('ゲ'),
        ('コ', '\u{3099}') => Some('ゴ'),
        ('サ', '\u{3099}') => Some('ザ'),
        ('シ', '\u{3099}') => Some('ジ'),
        ('ス', '\u{3099}') => Some('ズ'),
        ('セ', '\u{3099}') => Some('ゼ'),
        ('ソ', '\u{3099}') => Some('ゾ'),
        ('タ', '\u{3099}') => Some('ダ'),
        ('チ', '\u{3099}') => Some('ヂ'),
        ('ツ', '\u{3099}') => Some('ヅ'),
        ('テ', '\u{3099}') => Some('デ'),
        ('ト', '\u{3099}') => Some('ド'),
        ('ハ', '\u{3099}') => Some('バ'),
        ('ヒ', '\u{3099}') => Some('ビ'),
        ('フ', '\u{3099}') => Some('ブ'),
        ('ヘ', '\u{3099}') => Some('ベ'),
        ('ホ', '\u{3099}') => Some('ボ'),
        ('ハ', '\u{309A}') => Some('パ'),
        ('ヒ', '\u{309A}') => Some('ピ'),
        ('フ', '\u{309A}') => Some('プ'),
        ('ヘ', '\u{309A}') => Some('ペ'),
        ('ホ', '\u{309A}') => Some('ポ'),
        ('ワ', '\u{3099}') => Some('ヷ'),
        ('ヰ', '\u{3099}') => Some('ヸ'),
        ('ヱ', '\u{3099}') => Some('ヹ'),
        ('ヲ', '\u{3099}') => Some('ヺ'),
        ('ヽ', '\u{3099}') => Some('ヾ'),

        // Latin-1 Supplement
        ('A', '\u{0300}') => Some('À'),
        ('A', '\u{0301}') => Some('Á'),
        ('A', '\u{0302}') => Some('Â'),
        ('A', '\u{0303}') => Some('Ã'),
        ('A', '\u{0308}') => Some('Ä'),
        ('A', '\u{030A}') => Some('Å'),
        ('C', '\u{0327}') => Some('Ç'),
        ('E', '\u{0300}') => Some('È'),
        ('E', '\u{0301}') => Some('É'),
        ('E', '\u{0302}') => Some('Ê'),
        ('E', '\u{0308}') => Some('Ë'),
        ('I', '\u{0300}') => Some('Ì'),
        ('I', '\u{0301}') => Some('Í'),
        ('I', '\u{0302}') => Some('Î'),
        ('I', '\u{0308}') => Some('Ï'),
        ('N', '\u{0303}') => Some('Ñ'),
        ('O', '\u{0300}') => Some('Ò'),
        ('O', '\u{0301}') => Some('Ó'),
        ('O', '\u{0302}') => Some('Ô'),
        ('O', '\u{0303}') => Some('Õ'),
        ('O', '\u{0308}') => Some('Ö'),
        ('U', '\u{0300}') => Some('Ù'),
        ('U', '\u{0301}') => Some('Ú'),
        ('U', '\u{0302}') => Some('Û'),
        ('U', '\u{0308}') => Some('Ü'),
        ('Y', '\u{0301}') => Some('Ý'),
        ('a', '\u{0300}') => Some('à'),
        ('a', '\u{0301}') => Some('á'),
        ('a', '\u{0302}') => Some('â'),
        ('a', '\u{0303}') => Some('ã'),
        ('a', '\u{0308}') => Some('ä'),
        ('a', '\u{030A}') => Some('å'),
        ('c', '\u{0327}') => Some('ç'),
        ('e', '\u{0300}') => Some('è'),
        ('e', '\u{0301}') => Some('é'),
        ('e', '\u{0302}') => Some('ê'),
        ('e', '\u{0308}') => Some('ë'),
        ('i', '\u{0300}') => Some('ì'),
        ('i', '\u{0301}') => Some('í'),
        ('i', '\u{0302}') => Some('î'),
        ('i', '\u{0308}') => Some('ï'),
        ('n', '\u{0303}') => Some('ñ'),
        ('o', '\u{0300}') => Some('ò'),
        ('o', '\u{0301}') => Some('ó'),
        ('o', '\u{0302}') => Some('ô'),
        ('o', '\u{0303}') => Some('õ'),
        ('o', '\u{0308}') => Some('ö'),
        ('u', '\u{0300}') => Some('ù'),
        ('u', '\u{0301}') => Some('ú'),
        ('u', '\u{0302}') => Some('û'),
        ('u', '\u{0308}') => Some('ü'),
        ('y', '\u{0301}') => Some('ý'),
        ('y', '\u{0308}') => Some('ÿ'),

        // Latin Extended-A / Extended-B (Turkish, Polish, Czech, Romanian, Pinyin, etc.)
        ('A', '\u{0304}') => Some('Ā'),
        ('a', '\u{0304}') => Some('ā'),
        ('A', '\u{0306}') => Some('Ă'),
        ('a', '\u{0306}') => Some('ă'),
        ('A', '\u{0328}') => Some('Ą'),
        ('a', '\u{0328}') => Some('ą'),
        ('C', '\u{0301}') => Some('Ć'),
        ('c', '\u{0301}') => Some('ć'),
        ('C', '\u{0302}') => Some('Ĉ'),
        ('c', '\u{0302}') => Some('ĉ'),
        ('C', '\u{0307}') => Some('Ċ'),
        ('c', '\u{0307}') => Some('ċ'),
        ('C', '\u{030C}') => Some('Č'),
        ('c', '\u{030C}') => Some('č'),
        ('D', '\u{030C}') => Some('Ď'),
        ('d', '\u{030C}') => Some('ď'),
        ('E', '\u{0304}') => Some('Ē'),
        ('e', '\u{0304}') => Some('ē'),
        ('E', '\u{0306}') => Some('Ĕ'),
        ('e', '\u{0306}') => Some('ĕ'),
        ('E', '\u{0307}') => Some('Ė'),
        ('e', '\u{0307}') => Some('ė'),
        ('E', '\u{0328}') => Some('Ę'),
        ('e', '\u{0328}') => Some('ę'),
        ('E', '\u{030C}') => Some('Ě'),
        ('e', '\u{030C}') => Some('ě'),
        ('G', '\u{0302}') => Some('Ĝ'),
        ('g', '\u{0302}') => Some('ĝ'),
        ('G', '\u{0306}') => Some('Ğ'),
        ('g', '\u{0306}') => Some('ğ'),
        ('G', '\u{0307}') => Some('Ġ'),
        ('g', '\u{0307}') => Some('ġ'),
        ('G', '\u{0327}') => Some('Ģ'),
        ('g', '\u{0327}') => Some('ģ'),
        ('I', '\u{0303}') => Some('Ĩ'),
        ('i', '\u{0303}') => Some('ĩ'),
        ('I', '\u{0304}') => Some('Ī'),
        ('i', '\u{0304}') => Some('ī'),
        ('I', '\u{0307}') => Some('İ'),
        ('N', '\u{0301}') => Some('Ń'),
        ('n', '\u{0301}') => Some('ń'),
        ('N', '\u{030C}') => Some('Ň'),
        ('n', '\u{030C}') => Some('ň'),
        ('O', '\u{0304}') => Some('Ō'),
        ('o', '\u{0304}') => Some('ō'),
        ('O', '\u{030B}') => Some('Ő'),
        ('o', '\u{030B}') => Some('ő'),
        ('O', '\u{031B}') => Some('Ơ'),
        ('o', '\u{031B}') => Some('ơ'),
        ('R', '\u{0301}') => Some('Ŕ'),
        ('r', '\u{0301}') => Some('ŕ'),
        ('R', '\u{030C}') => Some('Ř'),
        ('r', '\u{030C}') => Some('ř'),
        ('S', '\u{0301}') => Some('Ś'),
        ('s', '\u{0301}') => Some('ś'),
        ('S', '\u{0327}') => Some('Ş'),
        ('s', '\u{0327}') => Some('ş'),
        ('S', '\u{030C}') => Some('Š'),
        ('s', '\u{030C}') => Some('š'),
        ('S', '\u{0326}') => Some('Ș'),
        ('s', '\u{0326}') => Some('ș'),
        ('T', '\u{0327}') => Some('Ţ'),
        ('t', '\u{0327}') => Some('ţ'),
        ('T', '\u{030C}') => Some('Ť'),
        ('t', '\u{030C}') => Some('ť'),
        ('T', '\u{0326}') => Some('Ț'),
        ('t', '\u{0326}') => Some('ț'),
        ('U', '\u{0303}') => Some('Ũ'),
        ('u', '\u{0303}') => Some('ũ'),
        ('U', '\u{0304}') => Some('Ū'),
        ('u', '\u{0304}') => Some('ū'),
        ('U', '\u{030A}') => Some('Ů'),
        ('u', '\u{030A}') => Some('ů'),
        ('U', '\u{030B}') => Some('Ű'),
        ('u', '\u{030B}') => Some('ű'),
        ('U', '\u{031B}') => Some('Ư'),
        ('u', '\u{031B}') => Some('ư'),
        ('Y', '\u{0308}') => Some('Ÿ'),
        ('Z', '\u{0301}') => Some('Ź'),
        ('z', '\u{0301}') => Some('ź'),
        ('Z', '\u{0307}') => Some('Ż'),
        ('z', '\u{0307}') => Some('ż'),
        ('Z', '\u{030C}') => Some('Ž'),
        ('z', '\u{030C}') => Some('ž'),

        // Vietnamese Latin Extended Additional (single & multi-diacritic)
        ('A', '\u{0323}') => Some('Ạ'),
        ('a', '\u{0323}') => Some('ạ'),
        ('A', '\u{0309}') => Some('Ả'),
        ('a', '\u{0309}') => Some('ả'),
        ('Â', '\u{0301}') => Some('Ấ'),
        ('â', '\u{0301}') => Some('ấ'),
        ('Â', '\u{0300}') => Some('Ầ'),
        ('â', '\u{0300}') => Some('ầ'),
        ('Â', '\u{0309}') => Some('Ẩ'),
        ('â', '\u{0309}') => Some('ẩ'),
        ('Â', '\u{0303}') => Some('Ẫ'),
        ('â', '\u{0303}') => Some('ẫ'),
        ('Â', '\u{0323}') | ('Ạ', '\u{0302}') => Some('Ậ'),
        ('â', '\u{0323}') | ('ạ', '\u{0302}') => Some('ậ'),
        ('Ă', '\u{0301}') => Some('Ắ'),
        ('ă', '\u{0301}') => Some('ắ'),
        ('Ă', '\u{0300}') => Some('Ằ'),
        ('ă', '\u{0300}') => Some('ằ'),
        ('Ă', '\u{0309}') => Some('Ẳ'),
        ('ă', '\u{0309}') => Some('ẳ'),
        ('Ă', '\u{0303}') => Some('Ẵ'),
        ('ă', '\u{0303}') => Some('ẵ'),
        ('Ă', '\u{0323}') | ('Ạ', '\u{0306}') => Some('Ặ'),
        ('ă', '\u{0323}') | ('ạ', '\u{0306}') => Some('ặ'),
        ('E', '\u{0323}') => Some('Ẹ'),
        ('e', '\u{0323}') => Some('ẹ'),
        ('E', '\u{0309}') => Some('Ẻ'),
        ('e', '\u{0309}') => Some('ẻ'),
        ('E', '\u{0303}') => Some('Ẽ'),
        ('e', '\u{0303}') => Some('ẽ'),
        ('Ê', '\u{0301}') => Some('Ế'),
        ('ê', '\u{0301}') => Some('ế'),
        ('Ê', '\u{0300}') => Some('Ề'),
        ('ê', '\u{0300}') => Some('ề'),
        ('Ê', '\u{0309}') => Some('Ể'),
        ('ê', '\u{0309}') => Some('ể'),
        ('Ê', '\u{0303}') => Some('Ễ'),
        ('ê', '\u{0303}') => Some('ễ'),
        ('Ê', '\u{0323}') | ('Ẹ', '\u{0302}') => Some('Ệ'),
        ('ê', '\u{0323}') | ('ẹ', '\u{0302}') => Some('ệ'),
        ('I', '\u{0309}') => Some('Ỉ'),
        ('i', '\u{0309}') => Some('ỉ'),
        ('I', '\u{0323}') => Some('Ị'),
        ('i', '\u{0323}') => Some('ị'),
        ('O', '\u{0323}') => Some('Ọ'),
        ('o', '\u{0323}') => Some('ọ'),
        ('O', '\u{0309}') => Some('Ỏ'),
        ('o', '\u{0309}') => Some('ỏ'),
        ('Ô', '\u{0301}') => Some('Ố'),
        ('ô', '\u{0301}') => Some('ố'),
        ('Ô', '\u{0300}') => Some('Ồ'),
        ('ô', '\u{0300}') => Some('ồ'),
        ('Ô', '\u{0309}') => Some('Ổ'),
        ('ô', '\u{0309}') => Some('ổ'),
        ('Ô', '\u{0303}') => Some('Ỗ'),
        ('ô', '\u{0303}') => Some('ỗ'),
        ('Ô', '\u{0323}') | ('Ọ', '\u{0302}') => Some('Ộ'),
        ('ô', '\u{0323}') | ('ọ', '\u{0302}') => Some('ộ'),
        ('Ơ', '\u{0301}') => Some('Ớ'),
        ('ơ', '\u{0301}') => Some('ớ'),
        ('Ơ', '\u{0300}') => Some('Ờ'),
        ('ơ', '\u{0300}') => Some('ờ'),
        ('Ơ', '\u{0309}') => Some('Ở'),
        ('ơ', '\u{0309}') => Some('ở'),
        ('Ơ', '\u{0303}') => Some('Ỡ'),
        ('ơ', '\u{0303}') => Some('ỡ'),
        ('Ơ', '\u{0323}') => Some('Ợ'),
        ('ơ', '\u{0323}') => Some('ợ'),
        ('U', '\u{0323}') => Some('Ụ'),
        ('u', '\u{0323}') => Some('ụ'),
        ('U', '\u{0309}') => Some('Ủ'),
        ('u', '\u{0309}') => Some('ủ'),
        ('Ư', '\u{0301}') => Some('Ứ'),
        ('ư', '\u{0301}') => Some('ứ'),
        ('Ư', '\u{0300}') => Some('Ừ'),
        ('ư', '\u{0300}') => Some('ừ'),
        ('Ư', '\u{0309}') => Some('Ử'),
        ('ư', '\u{0309}') => Some('ử'),
        ('Ư', '\u{0303}') => Some('Ữ'),
        ('ư', '\u{0303}') => Some('ữ'),
        ('Ư', '\u{0323}') => Some('Ự'),
        ('ư', '\u{0323}') => Some('ự'),
        ('Y', '\u{0300}') => Some('Ỳ'),
        ('y', '\u{0300}') => Some('ỳ'),
        ('Y', '\u{0323}') => Some('Ỵ'),
        ('y', '\u{0323}') => Some('ỵ'),
        ('Y', '\u{0309}') => Some('Ỷ'),
        ('y', '\u{0309}') => Some('ỷ'),
        ('Y', '\u{0303}') => Some('Ỹ'),
        ('y', '\u{0303}') => Some('ỹ'),

        // Cyrillic
        ('И', '\u{0306}') => Some('Й'),
        ('и', '\u{0306}') => Some('й'),
        ('Е', '\u{0308}') => Some('Ё'),
        ('е', '\u{0308}') => Some('ё'),
        ('І', '\u{0308}') => Some('Ї'),
        ('і', '\u{0308}') => Some('ї'),
        ('У', '\u{0306}') => Some('Ў'),
        ('у', '\u{0306}') => Some('ў'),
        ('Г', '\u{0301}') => Some('Ѓ'),
        ('г', '\u{0301}') => Some('ѓ'),
        ('К', '\u{0301}') => Some('Ќ'),
        ('к', '\u{0301}') => Some('ќ'),
        _ => None,
    }
}

/// Normalizes a Unicode string to composed NFC form (fast zero-work path for pure ASCII).
fn normalize_nfc(input: &str) -> String {
    if input.is_ascii() {
        return input.to_string();
    }

    let mut chars: Vec<char> = input.chars().collect();

    // Step 1: Canonical ordering of adjacent non-zero combining marks.
    let mut i = 0usize;
    while i < chars.len() {
        if combining_class(chars[i]) == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && combining_class(chars[i]) != 0 {
            i += 1;
        }
        chars[start..i].sort_by_key(|&c| combining_class(c));
    }

    // Step 2: Canonical composition respecting Unicode blocking semantics.
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut starter_idx: Option<usize> = None;
    let mut last_ccc: u8 = 0;

    for ch in chars {
        let ccc = combining_class(ch);
        if let Some(s_idx) = starter_idx {
            let blocked = last_ccc != 0 && (ccc == 0 || last_ccc >= ccc);
            if !blocked {
                if let Some(composed) = compose_canonical_pair(out[s_idx], ch) {
                    out[s_idx] = composed;
                    continue;
                }
            }
        }
        if ccc == 0 {
            starter_idx = Some(out.len());
            last_ccc = 0;
        } else {
            last_ccc = ccc;
        }
        out.push(ch);
    }

    out.into_iter().collect()
}

fn normalize_rel_display(raw: &str) -> String {
    let slash = raw.replace('\\', "/");
    let trimmed = slash.trim_start_matches("./").trim_start_matches('/');
    normalize_nfc(trimmed)
}

fn normalize_rel_match_key(rel_nfc: &str, case_insensitive: bool) -> String {
    if case_insensitive {
        rel_nfc.to_lowercase()
    } else {
        rel_nfc.to_string()
    }
}

#[cfg(windows)]
const GALLERY_CASE_INSENSITIVE: bool = true;
#[cfg(not(windows))]
const GALLERY_CASE_INSENSITIVE: bool = false;

struct ScannedImage {
    rel_path: String,
    full_path: PathBuf,
}

fn is_entry_symlink(entry: &std::fs::DirEntry, path: &Path) -> bool {
    if entry.file_type().map(|ft| ft.is_symlink()).unwrap_or(true) {
        return true;
    }
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(true)
}

fn scan_image_dir(root: &Path) -> CoreResult<(BTreeMap<String, ScannedImage>, bool)> {
    let mut map: BTreeMap<String, ScannedImage> = BTreeMap::new();
    let mut truncated = false;
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];

    while let Some((dir, rel_prefix, depth)) = stack.pop() {
        if depth > MAX_SCAN_DEPTH {
            continue;
        }
        let read_dir = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if depth == 0 => return Err(CoreError::Io(e)),
            Err(_) => continue,
        };

        let mut entries: Vec<std::fs::DirEntry> = read_dir.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());

        let mut subdirs: Vec<(PathBuf, String, usize)> = Vec::new();
        for entry in entries {
            let full_path = entry.path();
            if is_entry_symlink(&entry, &full_path) {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().to_string();
            let child_rel = if rel_prefix.is_empty() {
                name
            } else {
                format!("{rel_prefix}/{name}")
            };

            if ft.is_dir() {
                subdirs.push((full_path, child_rel, depth + 1));
            } else if ft.is_file() && is_gallery_image_file(&full_path) {
                if map.len() >= MAX_SCAN_FILES_PER_SIDE {
                    truncated = true;
                    break;
                }
                let rel_nfc = normalize_rel_display(&child_rel);
                let key = normalize_rel_match_key(&rel_nfc, GALLERY_CASE_INSENSITIVE);
                map.entry(key).or_insert(ScannedImage {
                    rel_path: rel_nfc,
                    full_path,
                });
            }
        }
        if truncated {
            break;
        }
        // Push in reverse order so the stack pops in ascending alphabetical order.
        for sub in subdirs.into_iter().rev() {
            stack.push(sub);
        }
    }

    Ok((map, truncated))
}

fn compute_fit_dimensions(width: u32, height: u32, max_dim: u32) -> (u32, u32) {
    let max_dim = max_dim.max(1);
    if width == 0 || height == 0 {
        return (1, 1);
    }
    if width <= max_dim && height <= max_dim {
        return (width, height);
    }
    let scale = (f64::from(max_dim) / f64::from(width.max(height))).min(1.0);
    let tw = ((f64::from(width) * scale).round() as u32).clamp(1, max_dim);
    let th = ((f64::from(height) * scale).round() as u32).clamp(1, max_dim);
    (tw, th)
}

fn resize_thumb_rgba<'a>(img: &'a RgbaImage, max_dim: u32) -> Cow<'a, RgbaImage> {
    let (w, h) = img.dimensions();
    if w <= max_dim && h <= max_dim {
        return Cow::Borrowed(img);
    }
    let (tw, th) = compute_fit_dimensions(w, h, max_dim);
    Cow::Owned(image::imageops::resize(
        img,
        tw,
        th,
        image::imageops::FilterType::Triangle,
    ))
}

fn encode_thumb_png_data_url(img: &RgbaImage, thumb_max_dim: u32) -> CoreResult<String> {
    let resized = resize_thumb_rgba(img, thumb_max_dim);
    encode_png_data_url(resized.as_ref())
}

fn encode_bounded_svg_thumb(raw: &[u8]) -> Option<String> {
    (raw.len() <= MAX_SVG_THUMB_BYTES).then(|| encode_svg_data_url(raw))
}

struct PairCandidate {
    rel_path: String,
    left: Option<PathBuf>,
    right: Option<PathBuf>,
}

fn make_error_item(
    rel_path: String,
    left_path: Option<String>,
    right_path: Option<String>,
    err: impl Into<String>,
) -> ImageGalleryItem {
    ImageGalleryItem {
        rel_path,
        left_path,
        right_path,
        status: ImageGalleryItemStatus::Error,
        left_width: None,
        left_height: None,
        right_width: None,
        right_height: None,
        mismatch_percent: 0.0,
        ssim: None,
        psnr_db: None,
        left_thumb_url: None,
        right_thumb_url: None,
        diff_thumb_url: None,
        error: Some(err.into()),
    }
}

fn load_single_side_thumb(
    path: &Path,
    thumb_max_dim: u32,
) -> CoreResult<(u32, u32, Option<String>)> {
    let raw = read_validated(path)?;
    let display = clean_display_path(path);
    if is_svg_path_or_bytes(&display, &raw) {
        let (w, h) = parse_svg_dimensions(&raw);
        return Ok((w, h, encode_bounded_svg_thumb(&raw)));
    }
    let decoded = decode_raster_frame(&raw, &display, 0)?;
    let (w, h) = decoded.rgba.dimensions();
    let thumb = encode_thumb_png_data_url(&decoded.rgba, thumb_max_dim)?;
    Ok((w, h, Some(thumb)))
}

fn process_gallery_candidate(
    cand: &PairCandidate,
    tolerance: u8,
    ignore_alpha: bool,
    thumb_max_dim: u32,
) -> ImageGalleryItem {
    match (&cand.left, &cand.right) {
        (Some(lp), Some(rp)) => {
            let l_display = clean_display_path(lp);
            let r_display = clean_display_path(rp);
            let l_raw = match read_validated(lp) {
                Ok(b) => b,
                Err(e) => {
                    return make_error_item(
                        cand.rel_path.clone(),
                        Some(l_display),
                        Some(r_display),
                        e.to_string(),
                    );
                }
            };
            let r_raw = match read_validated(rp) {
                Ok(b) => b,
                Err(e) => {
                    return make_error_item(
                        cand.rel_path.clone(),
                        Some(l_display),
                        Some(r_display),
                        e.to_string(),
                    );
                }
            };

            let l_svg = is_svg_path_or_bytes(&l_display, &l_raw);
            let r_svg = is_svg_path_or_bytes(&r_display, &r_raw);

            if l_svg && r_svg {
                let (lw, lh) = parse_svg_dimensions(&l_raw);
                let (rw, rh) = parse_svg_dimensions(&r_raw);
                let svg_stats = compute_svg_diff_stats(&l_raw, &r_raw);
                let total_lines = svg_stats.left_lines.max(svg_stats.right_lines).max(1) as f64;
                let diff_lines = (svg_stats.added_lines + svg_stats.removed_lines) as f64;
                let identical = svg_stats.identical_markup && lw == rw && lh == rh;
                let mismatch_percent = if identical {
                    0.0
                } else {
                    ((diff_lines / total_lines) * 100.0).clamp(0.0, 100.0)
                };
                let left_thumb_url = encode_bounded_svg_thumb(&l_raw);
                let right_thumb_url = encode_bounded_svg_thumb(&r_raw);
                let diff_thumb_url = match (&left_thumb_url, &right_thumb_url) {
                    (Some(lu), Some(ru))
                        if l_raw.len().saturating_add(r_raw.len()) <= MAX_SVG_THUMB_BYTES =>
                    {
                        Some(build_svg_overlay_preview(lw, lh, rw, rh, lu, ru))
                    }
                    _ => None,
                };
                return ImageGalleryItem {
                    rel_path: cand.rel_path.clone(),
                    left_path: Some(l_display),
                    right_path: Some(r_display),
                    status: if identical {
                        ImageGalleryItemStatus::Identical
                    } else {
                        ImageGalleryItemStatus::Different
                    },
                    left_width: Some(lw),
                    left_height: Some(lh),
                    right_width: Some(rw),
                    right_height: Some(rh),
                    mismatch_percent,
                    ssim: None,
                    psnr_db: None,
                    left_thumb_url,
                    right_thumb_url,
                    diff_thumb_url,
                    error: None,
                };
            }

            if l_svg || r_svg {
                let (lw, lh, l_thumb) = if l_svg {
                    let (w, h) = parse_svg_dimensions(&l_raw);
                    (w, h, encode_bounded_svg_thumb(&l_raw))
                } else {
                    match decode_raster_frame(&l_raw, &l_display, 0).and_then(|d| {
                        let (w, h) = d.rgba.dimensions();
                        let t = encode_thumb_png_data_url(&d.rgba, thumb_max_dim)?;
                        Ok((w, h, Some(t)))
                    }) {
                        Ok(v) => v,
                        Err(e) => {
                            return make_error_item(
                                cand.rel_path.clone(),
                                Some(l_display),
                                Some(r_display),
                                e.to_string(),
                            );
                        }
                    }
                };
                let (rw, rh, r_thumb) = if r_svg {
                    let (w, h) = parse_svg_dimensions(&r_raw);
                    (w, h, encode_bounded_svg_thumb(&r_raw))
                } else {
                    match decode_raster_frame(&r_raw, &r_display, 0).and_then(|d| {
                        let (w, h) = d.rgba.dimensions();
                        let t = encode_thumb_png_data_url(&d.rgba, thumb_max_dim)?;
                        Ok((w, h, Some(t)))
                    }) {
                        Ok(v) => v,
                        Err(e) => {
                            return make_error_item(
                                cand.rel_path.clone(),
                                Some(l_display),
                                Some(r_display),
                                e.to_string(),
                            );
                        }
                    }
                };
                return ImageGalleryItem {
                    rel_path: cand.rel_path.clone(),
                    left_path: Some(l_display),
                    right_path: Some(r_display),
                    status: ImageGalleryItemStatus::Different,
                    left_width: Some(lw),
                    left_height: Some(lh),
                    right_width: Some(rw),
                    right_height: Some(rh),
                    mismatch_percent: 100.0,
                    ssim: None,
                    psnr_db: None,
                    left_thumb_url: l_thumb,
                    right_thumb_url: r_thumb,
                    diff_thumb_url: None,
                    error: None,
                };
            }

            let left_dec = match decode_raster_frame(&l_raw, &l_display, 0) {
                Ok(d) => d,
                Err(e) => {
                    return make_error_item(
                        cand.rel_path.clone(),
                        Some(l_display),
                        Some(r_display),
                        e.to_string(),
                    );
                }
            };
            let right_dec = match decode_raster_frame(&r_raw, &r_display, 0) {
                Ok(d) => d,
                Err(e) => {
                    return make_error_item(
                        cand.rel_path.clone(),
                        Some(l_display),
                        Some(r_display),
                        e.to_string(),
                    );
                }
            };

            let (lw, lh) = left_dec.rgba.dimensions();
            let (rw, rh) = right_dec.rgba.dimensions();
            let out_w = lw.max(rw).max(1);
            let out_h = lh.max(rh).max(1);
            if let Err(e) = check_image_dimensions(out_w, out_h, &cand.rel_path) {
                return make_error_item(
                    cand.rel_path.clone(),
                    Some(l_display),
                    Some(r_display),
                    e.to_string(),
                );
            }

            let (diff_img, stats) =
                diff_rgba_images(&left_dec.rgba, &right_dec.rgba, tolerance, ignore_alpha);

            let left_thumb_url = match encode_thumb_png_data_url(&left_dec.rgba, thumb_max_dim) {
                Ok(u) => Some(u),
                Err(e) => {
                    return make_error_item(
                        cand.rel_path.clone(),
                        Some(l_display),
                        Some(r_display),
                        e.to_string(),
                    );
                }
            };
            let right_thumb_url = match encode_thumb_png_data_url(&right_dec.rgba, thumb_max_dim) {
                Ok(u) => Some(u),
                Err(e) => {
                    return make_error_item(
                        cand.rel_path.clone(),
                        Some(l_display),
                        Some(r_display),
                        e.to_string(),
                    );
                }
            };
            let diff_thumb_url = match encode_thumb_png_data_url(&diff_img, thumb_max_dim) {
                Ok(u) => Some(u),
                Err(e) => {
                    return make_error_item(
                        cand.rel_path.clone(),
                        Some(l_display),
                        Some(r_display),
                        e.to_string(),
                    );
                }
            };

            let status = if stats.identical {
                ImageGalleryItemStatus::Identical
            } else {
                ImageGalleryItemStatus::Different
            };

            ImageGalleryItem {
                rel_path: cand.rel_path.clone(),
                left_path: Some(l_display),
                right_path: Some(r_display),
                status,
                left_width: Some(lw),
                left_height: Some(lh),
                right_width: Some(rw),
                right_height: Some(rh),
                mismatch_percent: stats.mismatch_percent,
                ssim: stats.ssim,
                psnr_db: stats.psnr_db,
                left_thumb_url,
                right_thumb_url,
                diff_thumb_url,
                error: None,
            }
        }
        (Some(lp), None) => {
            let l_display = clean_display_path(lp);
            match load_single_side_thumb(lp, thumb_max_dim) {
                Ok((lw, lh, l_thumb)) => ImageGalleryItem {
                    rel_path: cand.rel_path.clone(),
                    left_path: Some(l_display),
                    right_path: None,
                    status: ImageGalleryItemStatus::LeftOnly,
                    left_width: Some(lw),
                    left_height: Some(lh),
                    right_width: None,
                    right_height: None,
                    mismatch_percent: 0.0,
                    ssim: None,
                    psnr_db: None,
                    left_thumb_url: l_thumb,
                    right_thumb_url: None,
                    diff_thumb_url: None,
                    error: None,
                },
                Err(e) => make_error_item(cand.rel_path.clone(), Some(l_display), None, e.to_string()),
            }
        }
        (None, Some(rp)) => {
            let r_display = clean_display_path(rp);
            match load_single_side_thumb(rp, thumb_max_dim) {
                Ok((rw, rh, r_thumb)) => ImageGalleryItem {
                    rel_path: cand.rel_path.clone(),
                    left_path: None,
                    right_path: Some(r_display),
                    status: ImageGalleryItemStatus::RightOnly,
                    left_width: None,
                    left_height: None,
                    right_width: Some(rw),
                    right_height: Some(rh),
                    mismatch_percent: 0.0,
                    ssim: None,
                    psnr_db: None,
                    left_thumb_url: None,
                    right_thumb_url: r_thumb,
                    diff_thumb_url: None,
                    error: None,
                },
                Err(e) => make_error_item(cand.rel_path.clone(), None, Some(r_display), e.to_string()),
            }
        }
        (None, None) => make_error_item(
            cand.rel_path.clone(),
            None,
            None,
            "图片项缺少左右路径 / Missing both left and right paths",
        ),
    }
}

#[inline]
fn status_sort_rank(status: ImageGalleryItemStatus) -> u8 {
    match status {
        ImageGalleryItemStatus::Different => 0,
        ImageGalleryItemStatus::LeftOnly => 1,
        ImageGalleryItemStatus::RightOnly => 2,
        ImageGalleryItemStatus::Error => 3,
        ImageGalleryItemStatus::Identical => 4,
    }
}

fn sort_gallery_items(items: &mut [ImageGalleryItem]) {
    items.sort_by(|a, b| {
        let ra = status_sort_rank(a.status);
        let rb = status_sort_rank(b.status);
        if ra != rb {
            return ra.cmp(&rb);
        }
        if a.status == ImageGalleryItemStatus::Different {
            let ma = if a.mismatch_percent.is_finite() {
                a.mismatch_percent
            } else {
                -1.0
            };
            let mb = if b.mismatch_percent.is_finite() {
                b.mismatch_percent
            } else {
                -1.0
            };
            let cmp_mismatch = mb.total_cmp(&ma);
            if cmp_mismatch != std::cmp::Ordering::Equal {
                return cmp_mismatch;
            }
            let cmp_ssim = match (a.ssim, b.ssim) {
                (Some(sa), Some(sb)) => sa.total_cmp(&sb),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            };
            if cmp_ssim != std::cmp::Ordering::Equal {
                return cmp_ssim;
            }
        }
        a.rel_path.cmp(&b.rel_path)
    });
}

/// Recursively compares all image files in `left_dir` and `right_dir`, returning a batch
/// visual regression gallery report with pixel diffs, perceptual SSIM/PSNR metrics, and
/// compact PNG thumbnails sized to fit within `thumb_max_dim`.
///
/// - `max_images`: `0` uses [`DEFAULT_GALLERY_MAX_IMAGES`] (`120`); non-zero values are clamped
///   to `1..=500`.
/// - `thumb_max_dim`: `0` uses [`DEFAULT_GALLERY_THUMB_DIM`] (`220`); non-zero values are
///   clamped to `64..=360`.
pub fn compare_image_folders_gallery(
    left_dir: &str,
    right_dir: &str,
    tolerance: u8,
    ignore_alpha: bool,
    max_images: usize,
    thumb_max_dim: u32,
) -> CoreResult<ImageGalleryReport> {
    let left_root = resolve_user_path(left_dir)?;
    let right_root = resolve_user_path(right_dir)?;

    if !left_root.exists() {
        return Err(CoreError::NotFound(clean_display_path(&left_root)));
    }
    if !left_root.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "左侧路径不是有效文件夹 / Left path is not a directory: {}",
            clean_display_path(&left_root)
        )));
    }
    if !right_root.exists() {
        return Err(CoreError::NotFound(clean_display_path(&right_root)));
    }
    if !right_root.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "右侧路径不是有效文件夹 / Right path is not a directory: {}",
            clean_display_path(&right_root)
        )));
    }

    let effective_max = if max_images == 0 {
        DEFAULT_GALLERY_MAX_IMAGES
    } else {
        max_images.clamp(1, MAX_GALLERY_IMAGES)
    };
    let effective_thumb_dim = if thumb_max_dim == 0 {
        DEFAULT_GALLERY_THUMB_DIM
    } else {
        thumb_max_dim.clamp(MIN_GALLERY_THUMB_DIM, MAX_GALLERY_THUMB_DIM)
    };

    let (left_scan_res, right_scan_res) =
        rayon::join(|| scan_image_dir(&left_root), || scan_image_dir(&right_root));
    let (left_map, left_scan_truncated) = left_scan_res?;
    let (right_map, right_scan_truncated) = right_scan_res?;

    let mut merged: BTreeMap<String, PairCandidate> = BTreeMap::new();
    for (key, item) in left_map {
        merged.insert(
            key,
            PairCandidate {
                rel_path: item.rel_path,
                left: Some(item.full_path),
                right: None,
            },
        );
    }
    for (key, item) in right_map {
        match merged.get_mut(&key) {
            Some(existing) => {
                existing.right = Some(item.full_path);
            }
            None => {
                merged.insert(
                    key,
                    PairCandidate {
                        rel_path: item.rel_path,
                        left: None,
                        right: Some(item.full_path),
                    },
                );
            }
        }
    }

    let mut candidates: Vec<PairCandidate> = merged.into_values().collect();
    candidates.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));

    let truncated =
        candidates.len() > effective_max || left_scan_truncated || right_scan_truncated;
    if candidates.len() > effective_max {
        candidates.truncate(effective_max);
    }

    let mut items: Vec<ImageGalleryItem> = candidates
        .par_iter()
        .map(|cand| process_gallery_candidate(cand, tolerance, ignore_alpha, effective_thumb_dim))
        .collect();

    sort_gallery_items(&mut items);

    let mut identical_count = 0usize;
    let mut different_count = 0usize;
    let mut left_only_count = 0usize;
    let mut right_only_count = 0usize;
    let mut error_count = 0usize;
    let mut ssim_sum = 0.0_f64;
    let mut ssim_n = 0usize;

    for item in &items {
        match item.status {
            ImageGalleryItemStatus::Identical => identical_count += 1,
            ImageGalleryItemStatus::Different => different_count += 1,
            ImageGalleryItemStatus::LeftOnly => left_only_count += 1,
            ImageGalleryItemStatus::RightOnly => right_only_count += 1,
            ImageGalleryItemStatus::Error => error_count += 1,
        }
        if let Some(s) = item.ssim {
            if s.is_finite() {
                ssim_sum += s;
                ssim_n += 1;
            }
        }
    }

    let avg_ssim = if ssim_n > 0 {
        let raw_avg = (ssim_sum / (ssim_n as f64)).clamp(0.0, 1.0);
        Some((raw_avg * 10_000.0).round() / 10_000.0)
    } else {
        None
    };

    Ok(ImageGalleryReport {
        left_dir: clean_display_path(&left_root),
        right_dir: clean_display_path(&right_root),
        total_items: items.len(),
        identical_count,
        different_count,
        left_only_count,
        right_only_count,
        error_count,
        truncated,
        avg_ssim,
        items,
    })
}

// ---------------------------------------------------------------------------
// Self-contained localized Visual Regression Gallery HTML Report (17+ locales)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct GalleryReportLabels {
    html_lang: &'static str,
    html_dir: &'static str,
    title: &'static str,
    left_dir: &'static str,
    right_dir: &'static str,
    metric_total: &'static str,
    metric_different: &'static str,
    metric_identical: &'static str,
    metric_orphans: &'static str,
    metric_avg_ssim: &'static str,
    metric_errors: &'static str,
    filter_all: &'static str,
    filter_different: &'static str,
    filter_identical: &'static str,
    filter_orphans: &'static str,
    filter_errors: &'static str,
    status_identical: &'static str,
    status_different: &'static str,
    status_left_only: &'static str,
    status_right_only: &'static str,
    status_error: &'static str,
    col_left: &'static str,
    col_diff: &'static str,
    col_right: &'static str,
    pill_mismatch: &'static str,
    pill_ssim: &'static str,
    pill_psnr: &'static str,
    truncated_notice: &'static str,
    no_preview: &'static str,
    missing_side: &'static str,
    zoom_hint: &'static str,
    empty_gallery: &'static str,
    images_unit: &'static str,
    left_short: &'static str,
    right_short: &'static str,
    footer_note: &'static str,
}

impl GalleryReportLabels {
    fn for_locale(raw_locale: &str) -> Self {
        match cleardiff_core::resolve_report_locale(raw_locale) {
            "zh-CN" => Self {
                html_lang: "zh-CN",
                html_dir: "ltr",
                title: "ClearDiff 视觉回归画廊报告",
                left_dir: "左侧目录",
                right_dir: "右侧目录",
                metric_total: "图片总数",
                metric_different: "存在差异",
                metric_identical: "完全一致",
                metric_orphans: "单侧独有",
                metric_avg_ssim: "平均相似度 (SSIM)",
                metric_errors: "异常图片",
                filter_all: "全部",
                filter_different: "存在差异",
                filter_identical: "完全一致",
                filter_orphans: "单侧独有",
                filter_errors: "异常",
                status_identical: "完全一致",
                status_different: "存在差异",
                status_left_only: "仅左侧",
                status_right_only: "仅右侧",
                status_error: "解码失败",
                col_left: "左侧缩略图",
                col_diff: "差异叠加图",
                col_right: "右侧缩略图",
                pill_mismatch: "差异像素",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "已达到批量上限，结果已按路径顺序截断",
                no_preview: "无预览图",
                missing_side: "该侧无此文件",
                zoom_hint: "点击缩略图放大",
                empty_gallery: "未在两个目录中发现可对比的图片文件。",
                images_unit: "张",
                left_short: "左",
                right_short: "右",
                footer_note: "由 ClearDiff 生成 · 单文件离线视觉回归画廊报告",
            },
            "zh-TW" => Self {
                html_lang: "zh-Hant",
                html_dir: "ltr",
                title: "ClearDiff 視覺回歸畫廊報告",
                left_dir: "左側資料夾",
                right_dir: "右側資料夾",
                metric_total: "圖片總數",
                metric_different: "存在差異",
                metric_identical: "完全一致",
                metric_orphans: "單側獨有",
                metric_avg_ssim: "平均相似度 (SSIM)",
                metric_errors: "異常圖片",
                filter_all: "全部",
                filter_different: "存在差異",
                filter_identical: "完全一致",
                filter_orphans: "單側獨有",
                filter_errors: "異常",
                status_identical: "完全一致",
                status_different: "存在差異",
                status_left_only: "僅左側",
                status_right_only: "僅右側",
                status_error: "解碼失敗",
                col_left: "左側縮圖",
                col_diff: "差異疊加圖",
                col_right: "右側縮圖",
                pill_mismatch: "差異像素",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "已達批次上限，結果已依路徑順序截斷",
                no_preview: "無預覽圖",
                missing_side: "此側無該檔案",
                zoom_hint: "點擊縮圖放大",
                empty_gallery: "未在兩個資料夾中發現可比對的圖片檔案。",
                images_unit: "張",
                left_short: "左",
                right_short: "右",
                footer_note: "由 ClearDiff 產生 · 單檔離線視覺回歸畫廊報告",
            },
            "ja-JP" => Self {
                html_lang: "ja",
                html_dir: "ltr",
                title: "ClearDiff ビジュアル回帰ギャラリーレポート",
                left_dir: "左フォルダ",
                right_dir: "右フォルダ",
                metric_total: "合計画像数",
                metric_different: "差分あり",
                metric_identical: "完全一致",
                metric_orphans: "片側のみ",
                metric_avg_ssim: "平均 SSIM",
                metric_errors: "エラー",
                filter_all: "すべて",
                filter_different: "差分あり",
                filter_identical: "一致",
                filter_orphans: "片側のみ",
                filter_errors: "エラー",
                status_identical: "完全一致",
                status_different: "差分あり",
                status_left_only: "左のみ",
                status_right_only: "右のみ",
                status_error: "エラー",
                col_left: "左サムネイル",
                col_diff: "差分オーバーレイ",
                col_right: "右サムネイル",
                pill_mismatch: "差分率",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "上限枚数に達したため結果を切り詰めました",
                no_preview: "プレビューなし",
                missing_side: "ファイルなし",
                zoom_hint: "クリックして拡大",
                empty_gallery: "比較対象の画像ファイルが見つかりませんでした。",
                images_unit: "枚",
                left_short: "左",
                right_short: "右",
                footer_note: "ClearDiff により生成 · スタンドアロンビジュアル回帰レポート",
            },
            "ko-KR" => Self {
                html_lang: "ko",
                html_dir: "ltr",
                title: "ClearDiff 시각 회귀 갤러리 보고서",
                left_dir: "왼쪽 폴더",
                right_dir: "오른쪽 폴더",
                metric_total: "전체 이미지",
                metric_different: "차이 있음",
                metric_identical: "동일함",
                metric_orphans: "한쪽만 존재",
                metric_avg_ssim: "평균 SSIM",
                metric_errors: "오류",
                filter_all: "전체",
                filter_different: "차이 있음",
                filter_identical: "동일함",
                filter_orphans: "한쪽만",
                filter_errors: "오류",
                status_identical: "동일함",
                status_different: "차이 있음",
                status_left_only: "왼쪽만",
                status_right_only: "오른쪽만",
                status_error: "오류",
                col_left: "왼쪽 썸네일",
                col_diff: "차이 오버레이",
                col_right: "오른쪽 썸네일",
                pill_mismatch: "불일치",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "최대 이미지 수에 도달하여 결과가 잘렸습니다",
                no_preview: "미리보기 없음",
                missing_side: "파일 없음",
                zoom_hint: "클릭하여 확대",
                empty_gallery: "두 폴더에서 비교할 이미지 파일을 찾지 못했습니다.",
                images_unit: "개",
                left_short: "좌",
                right_short: "우",
                footer_note: "ClearDiff로 생성됨 · 독립 실행형 시각 회귀 갤러리 보고서",
            },
            "de-DE" => Self {
                html_lang: "de",
                html_dir: "ltr",
                title: "ClearDiff Visueller Regressions-Galeriebericht",
                left_dir: "Linker Ordner",
                right_dir: "Rechter Ordner",
                metric_total: "Bilder gesamt",
                metric_different: "Unterschiedlich",
                metric_identical: "Identisch",
                metric_orphans: "Einseitig",
                metric_avg_ssim: "Ø SSIM",
                metric_errors: "Fehler",
                filter_all: "Alle",
                filter_different: "Unterschiedlich",
                filter_identical: "Identisch",
                filter_orphans: "Einseitig",
                filter_errors: "Fehler",
                status_identical: "Identisch",
                status_different: "Unterschiedlich",
                status_left_only: "Nur links",
                status_right_only: "Nur rechts",
                status_error: "Fehler",
                col_left: "Links",
                col_diff: "Differenz",
                col_right: "Rechts",
                pill_mismatch: "Abweichung",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "Maximale Bildanzahl erreicht — Ergebnis gekürzt",
                no_preview: "Keine Vorschau",
                missing_side: "Auf dieser Seite fehlend",
                zoom_hint: "Zum Vergrößern klicken",
                empty_gallery: "Keine Bilddateien in beiden Ordnern gefunden.",
                images_unit: "Bilder",
                left_short: "L",
                right_short: "R",
                footer_note: "Erstellt mit ClearDiff · Eigenständiger visueller Regressionsbericht",
            },
            "fr-FR" => Self {
                html_lang: "fr",
                html_dir: "ltr",
                title: "Rapport galerie de régression visuelle — ClearDiff",
                left_dir: "Dossier gauche",
                right_dir: "Dossier droit",
                metric_total: "Total images",
                metric_different: "Différentes",
                metric_identical: "Identiques",
                metric_orphans: "Orphelines",
                metric_avg_ssim: "SSIM moyen",
                metric_errors: "Erreurs",
                filter_all: "Toutes",
                filter_different: "Différentes",
                filter_identical: "Identiques",
                filter_orphans: "Orphelines",
                filter_errors: "Erreurs",
                status_identical: "Identique",
                status_different: "Différent",
                status_left_only: "Gauche seul",
                status_right_only: "Droite seul",
                status_error: "Erreur",
                col_left: "Gauche",
                col_diff: "Différence",
                col_right: "Droite",
                pill_mismatch: "Écart",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "Limite maximale atteinte — résultats tronqués",
                no_preview: "Aucun aperçu",
                missing_side: "Absent de ce côté",
                zoom_hint: "Cliquer pour zoomer",
                empty_gallery: "Aucune image trouvée dans les deux dossiers.",
                images_unit: "images",
                left_short: "G",
                right_short: "D",
                footer_note: "Généré par ClearDiff · Rapport autonome de régression visuelle",
            },
            "es-ES" => Self {
                html_lang: "es",
                html_dir: "ltr",
                title: "Informe de galería de regresión visual — ClearDiff",
                left_dir: "Carpeta izquierda",
                right_dir: "Carpeta derecha",
                metric_total: "Total imágenes",
                metric_different: "Diferentes",
                metric_identical: "Idénticas",
                metric_orphans: "Huérfanas",
                metric_avg_ssim: "SSIM promedio",
                metric_errors: "Errores",
                filter_all: "Todas",
                filter_different: "Diferentes",
                filter_identical: "Idénticas",
                filter_orphans: "Huérfanas",
                filter_errors: "Errores",
                status_identical: "Idéntica",
                status_different: "Diferente",
                status_left_only: "Solo izquierda",
                status_right_only: "Solo derecha",
                status_error: "Error",
                col_left: "Izquierda",
                col_diff: "Diferencia",
                col_right: "Derecha",
                pill_mismatch: "Diferencia",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "Límite alcanzado — lista truncada",
                no_preview: "Sin vista previa",
                missing_side: "Ausente en este lado",
                zoom_hint: "Haz clic para ampliar",
                empty_gallery: "No se encontraron imágenes para comparar en las carpetas.",
                images_unit: "imágenes",
                left_short: "I",
                right_short: "D",
                footer_note: "Generado por ClearDiff · Informe autónomo de regresión visual",
            },
            "pt-BR" => Self {
                html_lang: "pt-BR",
                html_dir: "ltr",
                title: "Relatório de galeria de regressão visual — ClearDiff",
                left_dir: "Pasta esquerda",
                right_dir: "Pasta direita",
                metric_total: "Total de imagens",
                metric_different: "Diferentes",
                metric_identical: "Idênticas",
                metric_orphans: "Órfãs",
                metric_avg_ssim: "SSIM médio",
                metric_errors: "Erros",
                filter_all: "Todas",
                filter_different: "Diferentes",
                filter_identical: "Idênticas",
                filter_orphans: "Órfãs",
                filter_errors: "Erros",
                status_identical: "Idêntica",
                status_different: "Diferente",
                status_left_only: "Somente esquerda",
                status_right_only: "Somente direita",
                status_error: "Erro",
                col_left: "Esquerda",
                col_diff: "Diferença",
                col_right: "Direita",
                pill_mismatch: "Divergência",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "Limite de lote atingido — resultados truncados",
                no_preview: "Sem prévia",
                missing_side: "Ausente neste lado",
                zoom_hint: "Clique para ampliar",
                empty_gallery: "Nenhuma imagem encontrada nas duas pastas.",
                images_unit: "imagens",
                left_short: "E",
                right_short: "D",
                footer_note: "Gerado por ClearDiff · Relatório autônomo de regressão visual",
            },
            "ru-RU" => Self {
                html_lang: "ru",
                html_dir: "ltr",
                title: "Галерея визуальной регрессии — ClearDiff",
                left_dir: "Левая папка",
                right_dir: "Правая папка",
                metric_total: "Всего изображений",
                metric_different: "С различиями",
                metric_identical: "Идентичны",
                metric_orphans: "Только с одной стороны",
                metric_avg_ssim: "Средний SSIM",
                metric_errors: "Ошибки",
                filter_all: "Все",
                filter_different: "Различия",
                filter_identical: "Идентичны",
                filter_orphans: "Одиночные",
                filter_errors: "Ошибки",
                status_identical: "Идентично",
                status_different: "Отличается",
                status_left_only: "Только слева",
                status_right_only: "Только справа",
                status_error: "Ошибка",
                col_left: "Слева",
                col_diff: "Различия",
                col_right: "Справа",
                pill_mismatch: "Отличия",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "Достигнут лимит — список усечён",
                no_preview: "Нет превью",
                missing_side: "Отсутствует с этой стороны",
                zoom_hint: "Нажмите для увеличения",
                empty_gallery: "Изображения для сравнения не найдены.",
                images_unit: "шт.",
                left_short: "Л",
                right_short: "П",
                footer_note: "Создано ClearDiff · Автономный отчёт визуальной регрессии",
            },
            "ar-SA" => Self {
                html_lang: "ar",
                html_dir: "rtl",
                title: "تقرير معرض التراجع البصري — ClearDiff",
                left_dir: "المجلد الأيسر",
                right_dir: "المجلد الأيمن",
                metric_total: "إجمالي الصور",
                metric_different: "مختلفة",
                metric_identical: "متطابقة",
                metric_orphans: "منفردة",
                metric_avg_ssim: "متوسط SSIM",
                metric_errors: "أخطاء",
                filter_all: "الكل",
                filter_different: "مختلفة",
                filter_identical: "متطابقة",
                filter_orphans: "منفردة",
                filter_errors: "أخطاء",
                status_identical: "متطابقة",
                status_different: "مختلفة",
                status_left_only: "اليسار فقط",
                status_right_only: "اليمين فقط",
                status_error: "خطأ",
                col_left: "الصورة اليسرى",
                col_diff: "طبقة الفروقات",
                col_right: "الصورة اليمنى",
                pill_mismatch: "نسبة الاختلاف",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "تم الوصول إلى الحد الأقصى — تم اقتطاع النتائج",
                no_preview: "لا توجد معاينة",
                missing_side: "غير موجود في هذا الجانب",
                zoom_hint: "انقر للتكبير",
                empty_gallery: "لم يتم العثور على صور للمقارنة في المجلدين.",
                images_unit: "صورة",
                left_short: "يسار",
                right_short: "يمين",
                footer_note: "تم الإنشاء بواسطة ClearDiff · تقرير مستقل لمعرض التراجع البصري",
            },
            "hi-IN" => Self {
                html_lang: "hi",
                html_dir: "ltr",
                title: "ClearDiff विज़ुअल रिग्रेशन गैलरी रिपोर्ट",
                left_dir: "बायाँ फ़ोल्डर",
                right_dir: "दायाँ फ़ोल्डर",
                metric_total: "कुल छवियाँ",
                metric_different: "भिन्न",
                metric_identical: "समान",
                metric_orphans: "एकतरफ़ा",
                metric_avg_ssim: "औसत SSIM",
                metric_errors: "त्रुटियाँ",
                filter_all: "सभी",
                filter_different: "भिन्न",
                filter_identical: "समान",
                filter_orphans: "एकतरफ़ा",
                filter_errors: "त्रुटियाँ",
                status_identical: "समान",
                status_different: "भिन्न",
                status_left_only: "केवल बाएँ",
                status_right_only: "केवल दाएँ",
                status_error: "त्रुटि",
                col_left: "बाईं छवि",
                col_diff: "अंतर ओवरले",
                col_right: "दाईं छवि",
                pill_mismatch: "असमानता",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "अधिकतम सीमा पूरी हुई — परिणाम सीमित किए गए",
                no_preview: "कोई पूर्वावलोकन नहीं",
                missing_side: "इस ओर उपलब्ध नहीं",
                zoom_hint: "बड़ा करने के लिए क्लिक करें",
                empty_gallery: "दोनों फ़ोल्डरों में कोई छवि फ़ाइल नहीं मिली।",
                images_unit: "छवियाँ",
                left_short: "बाएँ",
                right_short: "दाएँ",
                footer_note: "ClearDiff द्वारा निर्मित · एकल-फ़ाइल विज़ुअल रिग्रेशन गैलरी रिपोर्ट",
            },
            "bn-BD" => Self {
                html_lang: "bn",
                html_dir: "ltr",
                title: "ClearDiff ভিজ্যুয়াল রিগ্রেশন গ্যালারি প্রতিবেদন",
                left_dir: "বাম ফোল্ডার",
                right_dir: "ডান ফোল্ডার",
                metric_total: "মোট ছবি",
                metric_different: "ভিন্ন",
                metric_identical: "অভিন্ন",
                metric_orphans: "একপক্ষীয়",
                metric_avg_ssim: "গড় SSIM",
                metric_errors: "ত্রুটি",
                filter_all: "সব",
                filter_different: "ভিন্ন",
                filter_identical: "অভিন্ন",
                filter_orphans: "একপক্ষীয়",
                filter_errors: "ত্রুটি",
                status_identical: "অভিন্ন",
                status_different: "ভিন্ন",
                status_left_only: "শুধু বাম",
                status_right_only: "শুধু ডান",
                status_error: "ত্রুটি",
                col_left: "বাম ছবি",
                col_diff: "পার্থক্য ওভারলে",
                col_right: "ডান ছবি",
                pill_mismatch: "অমিল",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "সর্বোচ্চ সীমায় পৌঁছেছে — তালিকা সংক্ষিপ্ত করা হয়েছে",
                no_preview: "প্রিভিউ নেই",
                missing_side: "এই পাশে অনুপস্থিত",
                zoom_hint: "বড় করে দেখতে ক্লিক করুন",
                empty_gallery: "উভয় ফোল্ডারে তুলনাযোগ্য কোনো ছবি পাওয়া যায়নি।",
                images_unit: "টি ছবি",
                left_short: "বাম",
                right_short: "ডান",
                footer_note: "ClearDiff দ্বারা তৈরি · একক-ফাইল ভিজ্যুয়াল রিগ্রেশন গ্যালারি প্রতিবেদন",
            },
            "id-ID" => Self {
                html_lang: "id",
                html_dir: "ltr",
                title: "Laporan Galeri Regresi Visual — ClearDiff",
                left_dir: "Folder Kiri",
                right_dir: "Folder Kanan",
                metric_total: "Total Gambar",
                metric_different: "Berbeda",
                metric_identical: "Identik",
                metric_orphans: "Satu Sisi",
                metric_avg_ssim: "Rata-rata SSIM",
                metric_errors: "Galat",
                filter_all: "Semua",
                filter_different: "Berbeda",
                filter_identical: "Identik",
                filter_orphans: "Satu Sisi",
                filter_errors: "Galat",
                status_identical: "Identik",
                status_different: "Berbeda",
                status_left_only: "Hanya Kiri",
                status_right_only: "Hanya Kanan",
                status_error: "Galat",
                col_left: "Gambar Kiri",
                col_diff: "Hamparan Perbedaan",
                col_right: "Gambar Kanan",
                pill_mismatch: "Selisih",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "Batas gambar tercapai — hasil dipotong",
                no_preview: "Tanpa pratinjau",
                missing_side: "Tidak ada di sisi ini",
                zoom_hint: "Klik untuk memperbesar",
                empty_gallery: "Tidak ada file gambar yang ditemukan di kedua folder.",
                images_unit: "gambar",
                left_short: "Kiri",
                right_short: "Kanan",
                footer_note: "Dibuat oleh ClearDiff · Laporan galeri regresi visual mandiri",
            },
            "it-IT" => Self {
                html_lang: "it",
                html_dir: "ltr",
                title: "Rapporto galleria di regressione visiva — ClearDiff",
                left_dir: "Cartella sinistra",
                right_dir: "Cartella destra",
                metric_total: "Totale immagini",
                metric_different: "Differenti",
                metric_identical: "Identiche",
                metric_orphans: "Orfane",
                metric_avg_ssim: "SSIM medio",
                metric_errors: "Errori",
                filter_all: "Tutte",
                filter_different: "Differenti",
                filter_identical: "Identiche",
                filter_orphans: "Orfane",
                filter_errors: "Errori",
                status_identical: "Identica",
                status_different: "Differente",
                status_left_only: "Solo sinistra",
                status_right_only: "Solo destra",
                status_error: "Errore",
                col_left: "Sinistra",
                col_diff: "Differenze",
                col_right: "Destra",
                pill_mismatch: "Scostamento",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "Limite massimo raggiunto — elenco troncato",
                no_preview: "Nessuna anteprima",
                missing_side: "Assente su questo lato",
                zoom_hint: "Clicca per ingrandire",
                empty_gallery: "Nessuna immagine trovata nelle due cartelle.",
                images_unit: "immagini",
                left_short: "S",
                right_short: "D",
                footer_note: "Generato da ClearDiff · Rapporto autonomo di regressione visiva",
            },
            "tr-TR" => Self {
                html_lang: "tr",
                html_dir: "ltr",
                title: "ClearDiff Görsel Regresyon Galeri Raporu",
                left_dir: "Sol Klasör",
                right_dir: "Sağ Klasör",
                metric_total: "Toplam Görsel",
                metric_different: "Farklı",
                metric_identical: "Aynı",
                metric_orphans: "Tek Taraflı",
                metric_avg_ssim: "Ort. SSIM",
                metric_errors: "Hatalar",
                filter_all: "Tümü",
                filter_different: "Farklı",
                filter_identical: "Aynı",
                filter_orphans: "Tek Taraflı",
                filter_errors: "Hatalar",
                status_identical: "Aynı",
                status_different: "Farklı",
                status_left_only: "Yalnızca Sol",
                status_right_only: "Yalnızca Sağ",
                status_error: "Hata",
                col_left: "Sol Görsel",
                col_diff: "Fark Katmanı",
                col_right: "Sağ Görsel",
                pill_mismatch: "Fark",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "Görsel sınırına ulaşıldı — sonuçlar kırpıldı",
                no_preview: "Önizleme yok",
                missing_side: "Bu tarafta yok",
                zoom_hint: "Yakınlaştırmak için tıklayın",
                empty_gallery: "İki klasörde karşılaştırılacak görsel bulunamadı.",
                images_unit: "görsel",
                left_short: "Sol",
                right_short: "Sağ",
                footer_note: "ClearDiff tarafından oluşturuldu · Bağımsız görsel regresyon raporu",
            },
            "vi-VN" => Self {
                html_lang: "vi",
                html_dir: "ltr",
                title: "Báo cáo thư viện hồi quy hình ảnh — ClearDiff",
                left_dir: "Thư mục trái",
                right_dir: "Thư mục phải",
                metric_total: "Tổng số ảnh",
                metric_different: "Có khác biệt",
                metric_identical: "Giống hệt",
                metric_orphans: "Chỉ một bên",
                metric_avg_ssim: "SSIM trung bình",
                metric_errors: "Lỗi",
                filter_all: "Tất cả",
                filter_different: "Khác biệt",
                filter_identical: "Giống hệt",
                filter_orphans: "Một bên",
                filter_errors: "Lỗi",
                status_identical: "Giống hệt",
                status_different: "Khác biệt",
                status_left_only: "Chỉ bên trái",
                status_right_only: "Chỉ bên phải",
                status_error: "Lỗi",
                col_left: "Ảnh trái",
                col_diff: "Lớp khác biệt",
                col_right: "Ảnh phải",
                pill_mismatch: "Sai lệch",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "Đã đạt giới hạn số lượng — kết quả đã được rút gọn",
                no_preview: "Không có xem trước",
                missing_side: "Không có ở bên này",
                zoom_hint: "Nhấp để phóng to",
                empty_gallery: "Không tìm thấy tệp hình ảnh nào trong hai thư mục.",
                images_unit: "ảnh",
                left_short: "Trái",
                right_short: "Phải",
                footer_note: "Được tạo bởi ClearDiff · Báo cáo thư viện hồi quy hình ảnh độc lập",
            },
            "nl-NL" => Self {
                html_lang: "nl",
                html_dir: "ltr",
                title: "ClearDiff Visueel Regressie-galerijrapport",
                left_dir: "Linkermap",
                right_dir: "Rechtermap",
                metric_total: "Totaal afbeeldingen",
                metric_different: "Verschillend",
                metric_identical: "Identiek",
                metric_orphans: "Eenzijdig",
                metric_avg_ssim: "Gem. SSIM",
                metric_errors: "Fouten",
                filter_all: "Alle",
                filter_different: "Verschillend",
                filter_identical: "Identiek",
                filter_orphans: "Eenzijdig",
                filter_errors: "Fouten",
                status_identical: "Identiek",
                status_different: "Verschillend",
                status_left_only: "Alleen links",
                status_right_only: "Alleen rechts",
                status_error: "Fout",
                col_left: "Links",
                col_diff: "Verschil",
                col_right: "Rechts",
                pill_mismatch: "Afwijking",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "Maximum aantal bereikt — resultaten ingekort",
                no_preview: "Geen voorbeeld",
                missing_side: "Ontbreekt aan deze kant",
                zoom_hint: "Klik om in te zoomen",
                empty_gallery: "Geen afbeeldingen gevonden in beide mappen.",
                images_unit: "afbeeldingen",
                left_short: "L",
                right_short: "R",
                footer_note: "Gegenereerd door ClearDiff · Zelfstandig visueel regressierapport",
            },
            _ => Self {
                html_lang: "en",
                html_dir: "ltr",
                title: "ClearDiff Visual Regression Gallery Report",
                left_dir: "Left Folder",
                right_dir: "Right Folder",
                metric_total: "Total Images",
                metric_different: "Different",
                metric_identical: "Identical",
                metric_orphans: "Orphans",
                metric_avg_ssim: "Avg SSIM",
                metric_errors: "Errors",
                filter_all: "All",
                filter_different: "Different",
                filter_identical: "Identical",
                filter_orphans: "Orphans",
                filter_errors: "Errors",
                status_identical: "Identical",
                status_different: "Different",
                status_left_only: "Left Only",
                status_right_only: "Right Only",
                status_error: "Error",
                col_left: "Left",
                col_diff: "Diff Overlay",
                col_right: "Right",
                pill_mismatch: "Mismatch",
                pill_ssim: "SSIM",
                pill_psnr: "PSNR",
                truncated_notice: "Batch limit reached — gallery results truncated",
                no_preview: "No preview",
                missing_side: "Absent on this side",
                zoom_hint: "Click thumbnail to zoom",
                empty_gallery: "No comparable image files were found in either folder.",
                images_unit: "images",
                left_short: "L",
                right_short: "R",
                footer_note: "Generated by ClearDiff · Self-contained visual regression gallery report",
            },
        }
    }
}

fn render_thumb_slot(
    zoom_id: &str,
    slot_label: &str,
    url: Option<&str>,
    alt_text: &str,
    empty_label: &str,
    zoom_hint: &str,
) -> String {
    let esc_slot = escape_html(slot_label);
    let esc_hint = escape_html(zoom_hint);
    let esc_alt = escape_html(alt_text);

    let stage = match url {
        Some(raw_url) if is_safe_image_data_url(raw_url) => {
            let esc_src = escape_html(raw_url.trim());
            format!(
                "<input type=\"checkbox\" id=\"{zoom_id}\" class=\"zoom-toggle\" />\
                 <label for=\"{zoom_id}\" class=\"thumb-stage\" title=\"{esc_hint}\">\
                   <img src=\"{esc_src}\" alt=\"{esc_alt}\" loading=\"lazy\" />\
                   <span class=\"zoom-tip\">{esc_hint}</span>\
                 </label>"
            )
        }
        _ => format!(
            "<div class=\"thumb-stage thumb-empty\"><span>{}</span></div>",
            escape_html(empty_label)
        ),
    };

    format!(
        "<div class=\"thumb-slot\">\
           <div class=\"thumb-slot-lbl\">{esc_slot}</div>\
           {stage}\
         </div>"
    )
}

fn render_gallery_item_card(
    idx: usize,
    item: &ImageGalleryItem,
    lbl: &GalleryReportLabels,
) -> String {
    let (status_cls, badge_cls, status_text) = match item.status {
        ImageGalleryItemStatus::Different => ("status-different", "badge-diff", lbl.status_different),
        ImageGalleryItemStatus::Identical => ("status-identical", "badge-ok", lbl.status_identical),
        ImageGalleryItemStatus::LeftOnly => ("status-left-only", "badge-orphan", lbl.status_left_only),
        ImageGalleryItemStatus::RightOnly => {
            ("status-right-only", "badge-orphan", lbl.status_right_only)
        }
        ImageGalleryItemStatus::Error => ("status-error", "badge-err", lbl.status_error),
    };

    let mut pills = Vec::new();
    match item.status {
        ImageGalleryItemStatus::Different | ImageGalleryItemStatus::Identical => {
            let mismatch_cls = if item.status == ImageGalleryItemStatus::Different {
                "pill pill-diff"
            } else {
                "pill pill-ok"
            };
            pills.push(format!(
                "<span class=\"{mismatch_cls}\">{}: {:.2}%</span>",
                escape_html(lbl.pill_mismatch),
                item.mismatch_percent
            ));
            if let Some(ssim) = item.ssim {
                pills.push(format!(
                    "<span class=\"pill\">{}: {:.4}</span>",
                    escape_html(lbl.pill_ssim),
                    ssim
                ));
            }
            if let Some(psnr) = item.psnr_db {
                pills.push(format!(
                    "<span class=\"pill\">{}: {:.2} dB</span>",
                    escape_html(lbl.pill_psnr),
                    psnr
                ));
            } else if item.status == ImageGalleryItemStatus::Identical || item.ssim == Some(1.0) {
                pills.push(format!(
                    "<span class=\"pill\">{}: ∞ dB</span>",
                    escape_html(lbl.pill_psnr)
                ));
            }
            if let (Some(lw), Some(lh), Some(rw), Some(rh)) = (
                item.left_width,
                item.left_height,
                item.right_width,
                item.right_height,
            ) {
                if lw == rw && lh == rh {
                    pills.push(format!("<span class=\"pill mono\">{lw} × {lh}</span>"));
                } else {
                    pills.push(format!(
                        "<span class=\"pill pill-warn mono\">{lw} × {lh} → {rw} × {rh}</span>"
                    ));
                }
            }
        }
        ImageGalleryItemStatus::LeftOnly => {
            if let (Some(lw), Some(lh)) = (item.left_width, item.left_height) {
                pills.push(format!("<span class=\"pill mono\">{lw} × {lh}</span>"));
            }
        }
        ImageGalleryItemStatus::RightOnly => {
            if let (Some(rw), Some(rh)) = (item.right_width, item.right_height) {
                pills.push(format!("<span class=\"pill mono\">{rw} × {rh}</span>"));
            }
        }
        ImageGalleryItemStatus::Error => {}
    }

    let left_empty = if item.status == ImageGalleryItemStatus::RightOnly {
        lbl.missing_side
    } else {
        lbl.no_preview
    };
    let right_empty = if item.status == ImageGalleryItemStatus::LeftOnly {
        lbl.missing_side
    } else {
        lbl.no_preview
    };
    let diff_empty = lbl.no_preview;

    let left_slot = render_thumb_slot(
        &format!("cd-gz-{idx}-l"),
        lbl.col_left,
        item.left_thumb_url.as_deref(),
        &format!("{} — {}", lbl.col_left, item.rel_path),
        left_empty,
        lbl.zoom_hint,
    );
    let diff_slot = render_thumb_slot(
        &format!("cd-gz-{idx}-d"),
        lbl.col_diff,
        item.diff_thumb_url.as_deref(),
        &format!("{} — {}", lbl.col_diff, item.rel_path),
        diff_empty,
        lbl.zoom_hint,
    );
    let right_slot = render_thumb_slot(
        &format!("cd-gz-{idx}-r"),
        lbl.col_right,
        item.right_thumb_url.as_deref(),
        &format!("{} — {}", lbl.col_right, item.rel_path),
        right_empty,
        lbl.zoom_hint,
    );

    let err_banner = match &item.error {
        Some(msg) if !msg.trim().is_empty() => format!(
            "<div class=\"err-banner mono\">{}</div>",
            escape_html(msg)
        ),
        _ => String::new(),
    };

    let esc_rel = escape_html(&item.rel_path);
    let esc_status = escape_html(status_text);
    let pills_html = pills.join("");

    format!(
        "<article class=\"g-card {status_cls}\">\
           <div class=\"g-card-head\">\
             <div class=\"g-card-title-row\">\
               <span class=\"status-badge {badge_cls}\">{esc_status}</span>\
               <span class=\"g-rel mono\" title=\"{esc_rel}\">{esc_rel}</span>\
             </div>\
             <div class=\"g-pills\">{pills_html}</div>\
           </div>\
           {err_banner}\
           <div class=\"thumb-grid\">\
             {left_slot}\
             {diff_slot}\
             {right_slot}\
           </div>\
         </article>\n"
    )
}

/// Exports a self-contained single-file HTML visual regression gallery report using `"auto"`
/// locale detection (falling back to English).
pub fn export_image_gallery_html(report: &ImageGalleryReport) -> String {
    export_image_gallery_html_localized(report, "auto")
}

/// Generates a polished, self-contained, print-friendly localized Visual Regression Gallery
/// HTML Report with summary metric cards, pure-CSS status filter bar, 3-up visual thumbnail
/// cards (Left | Diff | Right + SSIM/PSNR/mismatch pills), click-to-zoom lightbox, strict
/// HTML escaping + `data:image/*;base64,` validation, and RTL Arabic support.
pub fn export_image_gallery_html_localized(report: &ImageGalleryReport, locale: &str) -> String {
    let lbl = GalleryReportLabels::for_locale(locale);
    let orphans_count = report.left_only_count.saturating_add(report.right_only_count);

    let pct = |n: usize| -> String {
        if report.total_items == 0 {
            "0.0%".to_string()
        } else {
            format!("{:.1}%", (n as f64 / report.total_items as f64) * 100.0)
        }
    };

    let (avg_ssim_main, avg_ssim_sub) = match report.avg_ssim {
        Some(v) => (format!("{:.2}%", v * 100.0), format!("{v:.4}")),
        None => ("—".to_string(), "—".to_string()),
    };

    let truncated_html = if report.truncated {
        format!(
            "<div class=\"trunc-banner\">{}</div>",
            escape_html(lbl.truncated_notice)
        )
    } else {
        String::new()
    };

    let errors_metric_html = if report.error_count > 0 {
        format!(
            "<div class=\"metric-card\">\
               <div class=\"metric-lbl\">{}</div>\
               <div class=\"metric-val err\">{}</div>\
               <div class=\"metric-sub\">{}</div>\
             </div>",
            escape_html(lbl.metric_errors),
            report.error_count,
            pct(report.error_count)
        )
    } else {
        String::new()
    };

    let mut cards_html = String::with_capacity(report.items.len() * 1024 + 512);
    if report.items.is_empty() {
        let _ = writeln!(
            cards_html,
            "<div class=\"empty-state\">{}</div>",
            escape_html(lbl.empty_gallery)
        );
    } else {
        for (idx, item) in report.items.iter().enumerate() {
            cards_html.push_str(&render_gallery_item_card(idx, item, &lbl));
        }
    }

    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}" dir="{html_dir}">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>{page_title}</title>
<style>
  :root {{
    --bg: #12161d;
    --surface: #1b2029;
    --surface-2: #232936;
    --border: #313847;
    --text: #e6eaf2;
    --muted: #98a2b3;
    --accent: #38bdf8;
    --ok-bg: rgba(16, 185, 129, 0.16);
    --ok-fg: #34d399;
    --diff-bg: rgba(244, 63, 94, 0.16);
    --diff-fg: #fb7185;
    --warn-bg: rgba(245, 158, 11, 0.16);
    --warn-fg: #fbbf24;
    --err-bg: rgba(239, 68, 68, 0.18);
    --err-fg: #f87171;
    --checker-a: #181c24;
    --checker-b: #242a35;
  }}
  @media (prefers-color-scheme: light) {{
    :root {{
      --bg: #f4f7fb;
      --surface: #ffffff;
      --surface-2: #f0f3f8;
      --border: #d9e1ec;
      --text: #161e2b;
      --muted: #5a6679;
      --accent: #0284c7;
      --ok-bg: rgba(16, 185, 129, 0.12);
      --ok-fg: #059669;
      --diff-bg: rgba(225, 29, 72, 0.10);
      --diff-fg: #be123c;
      --warn-bg: rgba(217, 119, 6, 0.12);
      --warn-fg: #b45309;
      --err-bg: rgba(220, 38, 38, 0.11);
      --err-fg: #b91c1c;
      --checker-a: #eef2f6;
      --checker-b: #dde4ee;
    }}
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
    background: var(--bg);
    color: var(--text);
    line-height: 1.5;
    -webkit-font-smoothing: antialiased;
  }}
  .wrap {{ max-width: 1460px; margin: 0 auto; padding: 20px 24px 36px; }}
  .mono {{
    font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    direction: ltr;
    unicode-bidi: isolate;
  }}
  .report-header {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 12px;
    padding: 18px 22px;
    margin-bottom: 16px;
  }}
  .report-header h1 {{
    margin: 0 0 10px;
    font-size: 19px;
    font-weight: 700;
    letter-spacing: -0.01em;
  }}
  .dir-grid {{
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(280px, 1fr));
    gap: 8px 18px;
    font-size: 12.5px;
    color: var(--muted);
  }}
  .dir-row {{ display: flex; gap: 8px; align-items: baseline; min-width: 0; }}
  .dir-lbl {{ font-weight: 600; color: var(--text); flex-shrink: 0; }}
  .dir-val {{ overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }}
  .trunc-banner {{
    margin-top: 10px;
    padding: 8px 12px;
    border-radius: 8px;
    background: var(--warn-bg);
    color: var(--warn-fg);
    font-size: 12.5px;
    font-weight: 600;
  }}
  .metrics-grid {{
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(175px, 1fr));
    gap: 12px;
    margin-bottom: 16px;
  }}
  .metric-card {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 13px 15px;
    break-inside: avoid;
  }}
  .metric-lbl {{ font-size: 11.5px; color: var(--muted); font-weight: 600; margin-bottom: 4px; }}
  .metric-val {{ font-size: 20px; font-weight: 700; font-variant-numeric: tabular-nums; }}
  .metric-val.ok {{ color: var(--ok-fg); }}
  .metric-val.diff {{ color: var(--diff-fg); }}
  .metric-val.warn {{ color: var(--warn-fg); }}
  .metric-val.err {{ color: var(--err-fg); }}
  .metric-sub {{ font-size: 11.5px; color: var(--muted); margin-top: 2px; font-variant-numeric: tabular-nums; }}
  .flt-radio {{ position: absolute; opacity: 0; pointer-events: none; }}
  .filter-bar {{
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-bottom: 16px;
  }}
  .flt-btn {{
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 6px 13px;
    border-radius: 999px;
    font-size: 12.5px;
    font-weight: 600;
    background: var(--surface);
    color: var(--muted);
    border: 1px solid var(--border);
    cursor: pointer;
    user-select: none;
    transition: border-color 0.15s ease, color 0.15s ease, background 0.15s ease;
  }}
  .flt-btn:hover {{ color: var(--text); border-color: var(--accent); }}
  .flt-cnt {{
    font-size: 11px;
    padding: 1px 6px;
    border-radius: 999px;
    background: var(--surface-2);
    font-variant-numeric: tabular-nums;
  }}
  #cd-f-all:checked ~ .filter-bar label[for="cd-f-all"],
  #cd-f-diff:checked ~ .filter-bar label[for="cd-f-diff"],
  #cd-f-ident:checked ~ .filter-bar label[for="cd-f-ident"],
  #cd-f-orphan:checked ~ .filter-bar label[for="cd-f-orphan"],
  #cd-f-err:checked ~ .filter-bar label[for="cd-f-err"] {{
    background: rgba(56, 189, 248, 0.16);
    color: var(--accent);
    border-color: var(--accent);
  }}
  #cd-f-diff:checked ~ .gallery-list .g-card:not(.status-different) {{ display: none; }}
  #cd-f-ident:checked ~ .gallery-list .g-card:not(.status-identical) {{ display: none; }}
  #cd-f-orphan:checked ~ .gallery-list .g-card:not(.status-left-only):not(.status-right-only) {{ display: none; }}
  #cd-f-err:checked ~ .gallery-list .g-card:not(.status-error) {{ display: none; }}
  .gallery-list {{
    display: flex;
    flex-direction: column;
    gap: 14px;
  }}
  .g-card {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 12px;
    overflow: hidden;
    break-inside: avoid;
  }}
  .g-card.status-different {{ border-inline-start: 3px solid var(--diff-fg); }}
  .g-card.status-identical {{ border-inline-start: 3px solid var(--ok-fg); }}
  .g-card.status-left-only,
  .g-card.status-right-only {{ border-inline-start: 3px solid var(--warn-fg); }}
  .g-card.status-error {{ border-inline-start: 3px solid var(--err-fg); }}
  .g-card-head {{
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    padding: 11px 14px;
    border-bottom: 1px solid var(--border);
    background: var(--surface-2);
  }}
  .g-card-title-row {{
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }}
  .g-rel {{
    font-size: 13px;
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }}
  .status-badge {{
    display: inline-flex;
    align-items: center;
    padding: 2px 10px;
    border-radius: 999px;
    font-size: 11.5px;
    font-weight: 700;
    flex-shrink: 0;
  }}
  .badge-ok {{ background: var(--ok-bg); color: var(--ok-fg); }}
  .badge-diff {{ background: var(--diff-bg); color: var(--diff-fg); }}
  .badge-orphan {{ background: var(--warn-bg); color: var(--warn-fg); }}
  .badge-err {{ background: var(--err-bg); color: var(--err-fg); }}
  .g-pills {{ display: flex; flex-wrap: wrap; gap: 6px; }}
  .pill {{
    font-size: 11px;
    font-weight: 600;
    color: var(--muted);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 2px 8px;
    font-variant-numeric: tabular-nums;
  }}
  .pill-diff {{ background: var(--diff-bg); color: var(--diff-fg); border-color: transparent; }}
  .pill-ok {{ background: var(--ok-bg); color: var(--ok-fg); border-color: transparent; }}
  .pill-warn {{ background: var(--warn-bg); color: var(--warn-fg); border-color: transparent; }}
  .err-banner {{
    padding: 8px 14px;
    font-size: 12px;
    color: var(--err-fg);
    background: var(--err-bg);
    border-bottom: 1px solid var(--border);
    word-break: break-word;
  }}
  .thumb-grid {{
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 10px;
    padding: 12px 14px;
  }}
  @media (max-width: 760px) {{
    .thumb-grid {{ grid-template-columns: 1fr; }}
  }}
  .thumb-slot {{
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border);
    border-radius: 8px;
    overflow: hidden;
    background: var(--surface-2);
  }}
  .thumb-slot-lbl {{
    padding: 5px 9px;
    font-size: 11px;
    font-weight: 600;
    color: var(--muted);
    border-bottom: 1px solid var(--border);
  }}
  .zoom-toggle {{ position: absolute; opacity: 0; pointer-events: none; }}
  .thumb-stage {{
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    min-height: 150px;
    max-height: 240px;
    padding: 8px;
    cursor: zoom-in;
    background-image:
      linear-gradient(45deg, var(--checker-b) 25%, transparent 25%),
      linear-gradient(-45deg, var(--checker-b) 25%, transparent 25%),
      linear-gradient(45deg, transparent 75%, var(--checker-b) 75%),
      linear-gradient(-45deg, transparent 75%, var(--checker-b) 75%);
    background-size: 14px 14px;
    background-position: 0 0, 0 7px, 7px -7px, -7px 0;
    background-color: var(--checker-a);
  }}
  .thumb-stage img {{
    max-width: 100%;
    max-height: 220px;
    object-fit: contain;
    border-radius: 4px;
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.25);
  }}
  .thumb-empty {{ cursor: default; color: var(--muted); font-size: 12px; }}
  .zoom-tip {{
    position: absolute;
    inset-block-end: 6px;
    inset-inline-end: 6px;
    font-size: 10.5px;
    padding: 2px 7px;
    border-radius: 999px;
    background: rgba(15, 23, 42, 0.72);
    color: #e2e8f0;
    opacity: 0;
    transition: opacity 0.15s ease;
    pointer-events: none;
  }}
  .thumb-stage:hover .zoom-tip {{ opacity: 1; }}
  .zoom-toggle:checked + .thumb-stage {{
    position: fixed;
    inset: 0;
    z-index: 9999;
    min-height: 100vh;
    max-height: none;
    padding: 28px;
    background: rgba(10, 12, 18, 0.92);
    cursor: zoom-out;
  }}
  .zoom-toggle:checked + .thumb-stage img {{
    max-width: 92vw;
    max-height: 90vh;
    box-shadow: 0 12px 48px rgba(0, 0, 0, 0.6);
  }}
  .zoom-toggle:checked + .thumb-stage .zoom-tip {{ display: none; }}
  .empty-state {{
    background: var(--surface);
    border: 1px dashed var(--border);
    border-radius: 12px;
    padding: 36px 20px;
    text-align: center;
    color: var(--muted);
    font-size: 13.5px;
  }}
  footer {{
    text-align: center;
    font-size: 11.5px;
    color: var(--muted);
    margin-top: 18px;
  }}
  @media print {{
    :root {{
      --bg: #ffffff;
      --surface: #ffffff;
      --surface-2: #f6f8fa;
      --border: #d0d7de;
      --text: #111827;
      --muted: #4b5563;
      --checker-a: #f3f4f6;
      --checker-b: #e5e7eb;
    }}
    body {{ background: #ffffff; color: #111827; }}
    .wrap {{ padding: 0; max-width: none; }}
    .filter-bar, .zoom-tip {{ display: none !important; }}
    .gallery-list .g-card {{ display: block !important; break-inside: avoid; }}
    .thumb-stage {{ min-height: 110px; max-height: 180px; }}
    .thumb-stage img {{ max-height: 164px; box-shadow: none; }}
  }}
</style>
</head>
<body>
<div class="wrap">
  <header class="report-header">
    <h1>{heading}</h1>
    <div class="dir-grid">
      <div class="dir-row"><span class="dir-lbl">{left_dir_lbl}:</span><span class="dir-val mono" title="{left_dir}">{left_dir}</span></div>
      <div class="dir-row"><span class="dir-lbl">{right_dir_lbl}:</span><span class="dir-val mono" title="{right_dir}">{right_dir}</span></div>
    </div>
    {truncated_html}
  </header>

  <section class="metrics-grid">
    <div class="metric-card">
      <div class="metric-lbl">{metric_total}</div>
      <div class="metric-val">{total_items}</div>
      <div class="metric-sub">{total_items} {images_unit}</div>
    </div>
    <div class="metric-card">
      <div class="metric-lbl">{metric_different}</div>
      <div class="metric-val {diff_val_cls}">{different_count}</div>
      <div class="metric-sub">{different_pct}</div>
    </div>
    <div class="metric-card">
      <div class="metric-lbl">{metric_identical}</div>
      <div class="metric-val ok">{identical_count}</div>
      <div class="metric-sub">{identical_pct}</div>
    </div>
    <div class="metric-card">
      <div class="metric-lbl">{metric_orphans}</div>
      <div class="metric-val {orphan_val_cls}">{orphans_count}</div>
      <div class="metric-sub">{left_short}: {left_only_count} · {right_short}: {right_only_count}</div>
    </div>
    <div class="metric-card">
      <div class="metric-lbl">{metric_avg_ssim}</div>
      <div class="metric-val">{avg_ssim_main}</div>
      <div class="metric-sub">{avg_ssim_sub}</div>
    </div>
    {errors_metric_html}
  </section>

  <div class="gallery-scope">
    <input type="radio" name="cd-filter" id="cd-f-all" class="flt-radio" checked />
    <input type="radio" name="cd-filter" id="cd-f-diff" class="flt-radio" />
    <input type="radio" name="cd-filter" id="cd-f-ident" class="flt-radio" />
    <input type="radio" name="cd-filter" id="cd-f-orphan" class="flt-radio" />
    <input type="radio" name="cd-filter" id="cd-f-err" class="flt-radio" />

    <nav class="filter-bar">
      <label for="cd-f-all" class="flt-btn">{filter_all} <span class="flt-cnt">{total_items}</span></label>
      <label for="cd-f-diff" class="flt-btn">{filter_different} <span class="flt-cnt">{different_count}</span></label>
      <label for="cd-f-ident" class="flt-btn">{filter_identical} <span class="flt-cnt">{identical_count}</span></label>
      <label for="cd-f-orphan" class="flt-btn">{filter_orphans} <span class="flt-cnt">{orphans_count}</span></label>
      <label for="cd-f-err" class="flt-btn">{filter_errors} <span class="flt-cnt">{error_count}</span></label>
    </nav>

    <section class="gallery-list">
{cards_html}    </section>
  </div>

  <footer>{footer_note}</footer>
</div>
</body>
</html>"#,
        html_lang = lbl.html_lang,
        html_dir = lbl.html_dir,
        page_title = escape_html(lbl.title),
        heading = escape_html(lbl.title),
        left_dir_lbl = escape_html(lbl.left_dir),
        right_dir_lbl = escape_html(lbl.right_dir),
        left_dir = escape_html(&report.left_dir),
        right_dir = escape_html(&report.right_dir),
        truncated_html = truncated_html,
        metric_total = escape_html(lbl.metric_total),
        total_items = report.total_items,
        images_unit = escape_html(lbl.images_unit),
        metric_different = escape_html(lbl.metric_different),
        diff_val_cls = if report.different_count > 0 { "diff" } else { "" },
        different_count = report.different_count,
        different_pct = pct(report.different_count),
        metric_identical = escape_html(lbl.metric_identical),
        identical_count = report.identical_count,
        identical_pct = pct(report.identical_count),
        metric_orphans = escape_html(lbl.metric_orphans),
        orphan_val_cls = if orphans_count > 0 { "warn" } else { "" },
        orphans_count = orphans_count,
        left_short = escape_html(lbl.left_short),
        right_short = escape_html(lbl.right_short),
        left_only_count = report.left_only_count,
        right_only_count = report.right_only_count,
        metric_avg_ssim = escape_html(lbl.metric_avg_ssim),
        avg_ssim_main = escape_html(&avg_ssim_main),
        avg_ssim_sub = escape_html(&avg_ssim_sub),
        errors_metric_html = errors_metric_html,
        filter_all = escape_html(lbl.filter_all),
        filter_different = escape_html(lbl.filter_different),
        filter_identical = escape_html(lbl.filter_identical),
        filter_orphans = escape_html(lbl.filter_orphans),
        filter_errors = escape_html(lbl.filter_errors),
        error_count = report.error_count,
        cards_html = cards_html,
        footer_note = escape_html(lbl.footer_note),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_base64_bounded;
    use image::Rgba;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn make_temp_pair(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "cleardiff_gallery_{tag}_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&root);
        let left = root.join("left");
        let right = root.join("right");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        (root, left, right)
    }

    fn save_solid_png(path: &Path, w: u32, h: u32, color: [u8; 4]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        RgbaImage::from_pixel(w, h, Rgba(color)).save(path).unwrap();
    }

    fn decode_thumb_dimensions(data_url: &str) -> (u32, u32) {
        assert!(
            data_url.starts_with("data:image/png;base64,"),
            "expected PNG data URL, got: {}",
            &data_url[..data_url.len().min(40)]
        );
        let bytes = decode_base64_bounded(data_url, 8 * 1024 * 1024).unwrap();
        let img = image::load_from_memory(&bytes).unwrap();
        (img.width(), img.height())
    }

    #[test]
    fn batch_gallery_counts_sorting_thumbnails_and_avg_ssim() {
        let (root, left, right) = make_temp_pair("full");

        // 1. Identical PNG (nested directory)
        let base_img = RgbaImage::from_pixel(32, 32, Rgba([40, 110, 190, 255]));
        std::fs::create_dir_all(left.join("ui/buttons")).unwrap();
        std::fs::create_dir_all(right.join("ui/buttons")).unwrap();
        base_img.save(left.join("ui/buttons/identical.png")).unwrap();
        base_img
            .save(right.join("ui/buttons/identical.png"))
            .unwrap();

        // 2. Slightly modified PNG (1 pixel changed out of 1024 -> ~0.098% mismatch)
        let mut slight_r = base_img.clone();
        slight_r.put_pixel(10, 10, Rgba([255, 20, 20, 255]));
        base_img.save(left.join("slight.png")).unwrap();
        slight_r.save(right.join("slight.png")).unwrap();

        // 3. Heavily modified PNG (half pixels flipped -> 50% mismatch)
        let mut heavy_r = base_img.clone();
        for y in 0..16 {
            for x in 0..32 {
                heavy_r.put_pixel(x, y, Rgba([245, 240, 10, 255]));
            }
        }
        base_img.save(left.join("heavy.png")).unwrap();
        heavy_r.save(right.join("heavy.png")).unwrap();

        // 4. Left-only and Right-only orphans
        save_solid_png(&left.join("orphan_left.png"), 48, 24, [90, 180, 90, 255]);
        save_solid_png(&right.join("orphan_right.png"), 24, 48, [180, 90, 90, 255]);

        // 5. Corrupt PNG pair -> Error status without aborting batch
        std::fs::write(left.join("broken.png"), b"not-a-valid-png").unwrap();
        std::fs::write(right.join("broken.png"), b"also-invalid").unwrap();

        // 6. Non-image files must be ignored
        std::fs::write(left.join("notes.txt"), b"hello").unwrap();
        std::fs::write(right.join("config.json"), b"{}").unwrap();

        let report = compare_image_folders_gallery(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            0,
            false,
            120,
            220,
        )
        .unwrap();

        assert_eq!(report.total_items, 6);
        assert_eq!(report.different_count, 2);
        assert_eq!(report.identical_count, 1);
        assert_eq!(report.left_only_count, 1);
        assert_eq!(report.right_only_count, 1);
        assert_eq!(report.error_count, 1);
        assert!(!report.truncated);

        // Verify strict sorting order:
        // Different (mismatch desc: heavy -> slight), LeftOnly, RightOnly, Error, Identical
        let order: Vec<(&str, ImageGalleryItemStatus)> = report
            .items
            .iter()
            .map(|i| (i.rel_path.as_str(), i.status))
            .collect();
        assert_eq!(
            order,
            vec![
                ("heavy.png", ImageGalleryItemStatus::Different),
                ("slight.png", ImageGalleryItemStatus::Different),
                ("orphan_left.png", ImageGalleryItemStatus::LeftOnly),
                ("orphan_right.png", ImageGalleryItemStatus::RightOnly),
                ("broken.png", ImageGalleryItemStatus::Error),
                ("ui/buttons/identical.png", ImageGalleryItemStatus::Identical),
            ]
        );

        let heavy = &report.items[0];
        let slight = &report.items[1];
        let identical = &report.items[5];

        assert!((heavy.mismatch_percent - 50.0).abs() < 0.01);
        assert!(slight.mismatch_percent > 0.0 && slight.mismatch_percent < 1.0);
        assert_eq!(identical.mismatch_percent, 0.0);
        assert_eq!(identical.ssim, Some(1.0));
        assert_eq!(identical.psnr_db, None);
        assert!(heavy.ssim.unwrap() < slight.ssim.unwrap());
        assert!(slight.ssim.unwrap() < 1.0);
        assert!(heavy.psnr_db.is_some());
        assert!(slight.psnr_db.is_some());

        // Verify average SSIM equals rounded mean of paired raster SSIMs
        let expected_avg =
            (((heavy.ssim.unwrap() + slight.ssim.unwrap() + 1.0) / 3.0) * 10_000.0).round()
                / 10_000.0;
        assert_eq!(report.avg_ssim, Some(expected_avg));

        // Verify thumbnails exist for all non-error items and error message is set on Error item
        assert!(heavy.left_thumb_url.is_some());
        assert!(heavy.right_thumb_url.is_some());
        assert!(heavy.diff_thumb_url.is_some());
        assert!(report.items[2].left_thumb_url.is_some());
        assert!(report.items[2].right_thumb_url.is_none());
        assert!(report.items[3].left_thumb_url.is_none());
        assert!(report.items[3].right_thumb_url.is_some());
        assert!(report.items[4].error.is_some());

        // Verify camelCase serde serialization
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains("\"totalItems\":6"));
        assert!(json.contains("\"differentCount\":2"));
        assert!(json.contains("\"leftOnlyCount\":1"));
        assert!(json.contains("\"rightOnlyCount\":1"));
        assert!(json.contains("\"avgSsim\":"));
        assert!(json.contains("\"leftOnly\""));
        assert!(json.contains("\"rightOnly\""));
        assert!(json.contains("\"diffThumbUrl\""));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn thumbnail_resizing_preserves_aspect_ratio_clamps_bounds_and_never_upscales() {
        let (root, left, right) = make_temp_pair("thumbs");

        // Large wide screenshot 800x400 + small icon 40x30
        save_solid_png(&left.join("wide.png"), 800, 400, [30, 60, 90, 255]);
        save_solid_png(&right.join("wide.png"), 800, 400, [30, 60, 120, 255]);
        save_solid_png(&left.join("small.png"), 40, 30, [200, 200, 200, 255]);
        save_solid_png(&right.join("small.png"), 40, 30, [200, 200, 200, 255]);

        // Custom thumb_max_dim = 160 -> wide shrinks to 160x80, small stays 40x30
        let report = compare_image_folders_gallery(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            0,
            false,
            0, // default 120
            160,
        )
        .unwrap();

        let wide = report.items.iter().find(|i| i.rel_path == "wide.png").unwrap();
        assert_eq!((wide.left_width, wide.left_height), (Some(800), Some(400)));
        assert_eq!(
            decode_thumb_dimensions(wide.left_thumb_url.as_deref().unwrap()),
            (160, 80)
        );
        assert_eq!(
            decode_thumb_dimensions(wide.right_thumb_url.as_deref().unwrap()),
            (160, 80)
        );
        assert_eq!(
            decode_thumb_dimensions(wide.diff_thumb_url.as_deref().unwrap()),
            (160, 80)
        );

        let small = report.items.iter().find(|i| i.rel_path == "small.png").unwrap();
        assert_eq!(
            decode_thumb_dimensions(small.left_thumb_url.as_deref().unwrap()),
            (40, 30)
        );

        // Verify clamping: 10 -> 64, 999 -> 360, 0 -> default 220
        let clamped_min = compare_image_folders_gallery(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            0,
            false,
            10,
            10,
        )
        .unwrap();
        let wide_min = clamped_min
            .items
            .iter()
            .find(|i| i.rel_path == "wide.png")
            .unwrap();
        assert_eq!(
            decode_thumb_dimensions(wide_min.left_thumb_url.as_deref().unwrap()),
            (64, 32)
        );

        let clamped_max = compare_image_folders_gallery(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            0,
            false,
            10,
            999,
        )
        .unwrap();
        let wide_max = clamped_max
            .items
            .iter()
            .find(|i| i.rel_path == "wide.png")
            .unwrap();
        assert_eq!(
            decode_thumb_dimensions(wide_max.left_thumb_url.as_deref().unwrap()),
            (360, 180)
        );

        let default_dim = compare_image_folders_gallery(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            0,
            false,
            0,
            0,
        )
        .unwrap();
        let wide_def = default_dim
            .items
            .iter()
            .find(|i| i.rel_path == "wide.png")
            .unwrap();
        assert_eq!(
            decode_thumb_dimensions(wide_def.left_thumb_url.as_deref().unwrap()),
            (220, 110)
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn respects_max_images_truncation_tolerance_and_ignore_alpha() {
        let (root, left, right) = make_temp_pair("opts");

        // Create 5 image pairs; test max_images = 3 -> truncated = true
        for idx in 0..5 {
            let name = format!("img_{idx:02}.png");
            save_solid_png(&left.join(&name), 12, 12, [100, 100, 100, 255]);
            save_solid_png(&right.join(&name), 12, 12, [104, 100, 100, 200]);
        }

        let strict_trunc = compare_image_folders_gallery(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            0,
            false,
            3,
            100,
        )
        .unwrap();
        assert_eq!(strict_trunc.total_items, 3);
        assert!(strict_trunc.truncated);
        assert_eq!(strict_trunc.different_count, 3);

        // With tolerance=5 and ignore_alpha=true, delta RGB=4 is ignored -> all 5 identical
        let relaxed = compare_image_folders_gallery(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            5,
            true,
            10,
            100,
        )
        .unwrap();
        assert_eq!(relaxed.total_items, 5);
        assert!(!relaxed.truncated);
        assert_eq!(relaxed.identical_count, 5);
        assert_eq!(relaxed.different_count, 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nfc_and_case_normalization_align_unicode_and_windows_paths() {
        // NFD Latin acute, Hangul Jamo, Japanese Katakana voiced/semi-voiced, Vietnamese multi-mark
        assert_eq!(normalize_nfc("cafe\u{0301}.png"), "caf\u{00E9}.png");
        assert_eq!(
            normalize_nfc("\u{1112}\u{1161}\u{11AB}\u{1100}\u{1161}.png"),
            "한가.png"
        );
        assert_eq!(normalize_nfc("ヘ\u{309A}シ\u{3099}.png"), "ペジ.png");
        assert_eq!(normalize_nfc("o\u{0323}\u{031B}.png"), "ợ.png");
        assert_eq!(normalize_nfc("o\u{0302}\u{0323}.png"), "ộ.png");

        // Case-insensitive key alignment
        let k1 = normalize_rel_match_key(&normalize_rel_display("UI\\Cafe\u{0301}.PNG"), true);
        let k2 = normalize_rel_match_key(&normalize_rel_display("ui/caf\u{00E9}.png"), true);
        assert_eq!(k1, k2);

        // Real directory test with NFD vs NFC and (on Windows) differing case
        let (root, left, right) = make_temp_pair("norm");
        save_solid_png(&left.join("cafe\u{0301}.png"), 10, 10, [10, 20, 30, 255]);
        save_solid_png(&right.join("caf\u{00E9}.png"), 10, 10, [10, 20, 30, 255]);

        #[cfg(windows)]
        {
            save_solid_png(&left.join("Sub/Logo.PNG"), 10, 10, [40, 50, 60, 255]);
            save_solid_png(&right.join("sub/logo.png"), 10, 10, [40, 50, 60, 255]);
        }

        let report = compare_image_folders_gallery(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            0,
            false,
            120,
            128,
        )
        .unwrap();

        #[cfg(windows)]
        {
            assert_eq!(report.total_items, 2);
            assert_eq!(report.identical_count, 2);
        }
        #[cfg(not(windows))]
        {
            assert_eq!(report.total_items, 1);
            assert_eq!(report.identical_count, 1);
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn gallery_handles_svg_pairs_and_invalid_directory_inputs() {
        let (root, left, right) = make_temp_pair("svg");
        let svg_a = br#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="red"/></svg>"#;
        let svg_b = br#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="blue"/></svg>"#;
        std::fs::write(left.join("icon.svg"), svg_a).unwrap();
        std::fs::write(right.join("icon.svg"), svg_b).unwrap();
        std::fs::write(left.join("same.svg"), svg_a).unwrap();
        std::fs::write(right.join("same.svg"), svg_a).unwrap();

        let report = compare_image_folders_gallery(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            0,
            false,
            120,
            128,
        )
        .unwrap();
        assert_eq!(report.total_items, 2);
        assert_eq!(report.different_count, 1);
        assert_eq!(report.identical_count, 1);
        assert_eq!(report.items[0].rel_path, "icon.svg");
        assert!(report.items[0].mismatch_percent > 0.0);
        assert!(report.items[0]
            .diff_thumb_url
            .as_deref()
            .unwrap()
            .starts_with("data:image/svg+xml;base64,"));
        assert_eq!(report.avg_ssim, None);

        // Missing directory and traversal path are cleanly rejected
        assert!(compare_image_folders_gallery(
            root.join("nonexistent").to_str().unwrap(),
            right.to_str().unwrap(),
            0,
            false,
            120,
            128,
        )
        .is_err());
        assert!(compare_image_folders_gallery("../escape", right.to_str().unwrap(), 0, false, 120, 128).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn html_gallery_escapes_xss_validates_data_urls_and_localizes_all_17_locales() {
        let report = ImageGalleryReport {
            left_dir: r#"C:\shots\<script>alert("L")</script>&v1"#.into(),
            right_dir: r#"C:\shots\"><img src=x onerror=alert(1)>"#.into(),
            total_items: 3,
            identical_count: 1,
            different_count: 1,
            left_only_count: 0,
            right_only_count: 0,
            error_count: 1,
            truncated: true,
            avg_ssim: Some(0.9412),
            items: vec![
                ImageGalleryItem {
                    rel_path: r#"screens/<svg onload=alert(2)>&'hero'.png"#.into(),
                    left_path: Some(r#"C:\left\hero.png"#.into()),
                    right_path: Some(r#"C:\right\hero.png"#.into()),
                    status: ImageGalleryItemStatus::Different,
                    left_width: Some(1920),
                    left_height: Some(1080),
                    right_width: Some(1920),
                    right_height: Some(1080),
                    mismatch_percent: 4.25,
                    ssim: Some(0.8824),
                    psnr_db: Some(27.65),
                    left_thumb_url: Some("data:image/png;base64,iVBORw0KGgo=".into()),
                    right_thumb_url: Some("javascript:alert(3)".into()),
                    diff_thumb_url: Some(
                        "data:image/png;base64,\" onerror=\"alert(4)".into(),
                    ),
                    error: None,
                },
                ImageGalleryItem {
                    rel_path: "broken.png".into(),
                    left_path: Some(r#"C:\left\broken.png"#.into()),
                    right_path: Some(r#"C:\right\broken.png"#.into()),
                    status: ImageGalleryItemStatus::Error,
                    left_width: None,
                    left_height: None,
                    right_width: None,
                    right_height: None,
                    mismatch_percent: 0.0,
                    ssim: None,
                    psnr_db: None,
                    left_thumb_url: Some("data:text/html;base64,PHNjcmlwdD4=".into()),
                    right_thumb_url: None,
                    diff_thumb_url: None,
                    error: Some("<script>steal()</script> & \"corrupt\"".into()),
                },
                ImageGalleryItem {
                    rel_path: "clean.png".into(),
                    left_path: Some(r#"C:\left\clean.png"#.into()),
                    right_path: Some(r#"C:\right\clean.png"#.into()),
                    status: ImageGalleryItemStatus::Identical,
                    left_width: Some(100),
                    left_height: Some(100),
                    right_width: Some(100),
                    right_height: Some(100),
                    mismatch_percent: 0.0,
                    ssim: Some(1.0),
                    psnr_db: None,
                    left_thumb_url: Some("data:image/png;base64,AAAA".into()),
                    right_thumb_url: Some("data:image/png;base64,AAAA".into()),
                    diff_thumb_url: Some("data:image/png;base64,AAAA".into()),
                    error: None,
                },
            ],
        };

        let html = export_image_gallery_html_localized(&report, "en");
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(!html.contains("<script"));
        assert!(!html.contains("<img src=x"));
        assert!(!html.contains("javascript:alert"));
        assert!(!html.contains("onerror=\"alert"));
        assert!(!html.contains("<svg onload"));
        assert!(!html.contains("data:text/html"));
        assert!(!html.to_ascii_lowercase().contains("https://"));

        // Escaped strings & safe data URL preserved
        assert!(html.contains("&lt;script&gt;alert(&quot;L&quot;)&lt;/script&gt;"));
        assert!(html.contains("&lt;svg onload=alert(2)&gt;&amp;&#39;hero&#39;.png"));
        assert!(html.contains("&lt;script&gt;steal()&lt;/script&gt; &amp; &quot;corrupt&quot;"));
        assert!(html.contains("data:image/png;base64,iVBORw0KGgo="));
        assert!(html.contains("94.12%"));
        assert!(html.contains("0.9412"));
        assert!(html.contains("4.25%"));
        assert!(html.contains("27.65 dB"));
        assert!(html.contains("∞ dB"));
        assert!(html.contains("Batch limit reached"));

        // Verify all 17 canonical locales (+ nl-NL + RTL Arabic + fallback)
        let cases: [(&str, &str, &str, &str); 18] = [
            ("zh-CN", "zh-CN", "ltr", "ClearDiff 视觉回归画廊报告"),
            ("zh-TW", "zh-Hant", "ltr", "ClearDiff 視覺回歸畫廊報告"),
            ("en", "en", "ltr", "ClearDiff Visual Regression Gallery Report"),
            ("ja", "ja", "ltr", "ClearDiff ビジュアル回帰ギャラリーレポート"),
            ("ko", "ko", "ltr", "ClearDiff 시각 회귀 갤러리 보고서"),
            ("de", "de", "ltr", "ClearDiff Visueller Regressions-Galeriebericht"),
            ("fr", "fr", "ltr", "Rapport galerie de régression visuelle — ClearDiff"),
            ("es", "es", "ltr", "Informe de galería de regresión visual — ClearDiff"),
            ("pt", "pt-BR", "ltr", "Relatório de galeria de regressão visual — ClearDiff"),
            ("ru", "ru", "ltr", "Галерея визуальной регрессии — ClearDiff"),
            ("ar", "ar", "rtl", "تقرير معرض التراجع البصري — ClearDiff"),
            ("hi", "hi", "ltr", "ClearDiff विज़ुअल रिग्रेशन गैलरी रिपोर्ट"),
            ("bn", "bn", "ltr", "ClearDiff ভিজ্যুয়াল রিগ্রেশন গ্যালারি প্রতিবেদন"),
            ("id", "id", "ltr", "Laporan Galeri Regresi Visual — ClearDiff"),
            ("it", "it", "ltr", "Rapporto galleria di regressione visiva — ClearDiff"),
            ("tr", "tr", "ltr", "ClearDiff Görsel Regresyon Galeri Raporu"),
            ("vi", "vi", "ltr", "Báo cáo thư viện hồi quy hình ảnh — ClearDiff"),
            ("nl", "nl", "ltr", "ClearDiff Visueel Regressie-galerijrapport"),
        ];

        for (locale, expected_lang, expected_dir, expected_title) in cases {
            let out = export_image_gallery_html_localized(&report, locale);
            let root_tag = format!("<html lang=\"{expected_lang}\" dir=\"{expected_dir}\">");
            assert!(
                out.contains(&root_tag),
                "missing {root_tag} for locale {locale}"
            );
            assert!(
                out.contains(expected_title),
                "missing title '{expected_title}' for locale {locale}"
            );
            assert!(!out.to_ascii_lowercase().contains("https://"));
        }

        // Unknown locale cleanly falls back to English
        let fallback = export_image_gallery_html_localized(&report, "zz-UNKNOWN");
        assert!(fallback.contains("<html lang=\"en\" dir=\"ltr\">"));
        assert!(fallback.contains("ClearDiff Visual Regression Gallery Report"));

        // Auto wrapper & empty gallery state
        let empty = ImageGalleryReport {
            left_dir: "L".into(),
            right_dir: "R".into(),
            total_items: 0,
            identical_count: 0,
            different_count: 0,
            left_only_count: 0,
            right_only_count: 0,
            error_count: 0,
            truncated: false,
            avg_ssim: None,
            items: Vec::new(),
        };
        let empty_html = export_image_gallery_html_localized(&empty, "en");
        assert!(empty_html.contains("No comparable image files were found"));
        assert!(!export_image_gallery_html(&empty).is_empty());
    }
}
