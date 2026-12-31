//! Binary forensic & comparison analysis helpers for Hex Compare:
//! - Streaming selection/file checksums (CRC32, MD5, SHA-1, SHA-256) in O(1) RAM
//! - Streaming block-wise & overall Shannon entropy profile comparison (`0.0..=8.0` bits/byte)
//! - Printable ASCII & optional UTF-16LE readable strings extractor and diff classifier

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use cleardiff_core::{clean_display_path, validate_path, CoreError, CoreResult};
use md5::{Digest as _, Md5};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::Sha256;

const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const PARALLEL_THRESHOLD_BYTES: u64 = 256 * 1024;

pub const DEFAULT_HEX_ENTROPY_BINS: usize = 64;
pub const MIN_HEX_ENTROPY_BINS: usize = 8;
pub const MAX_HEX_ENTROPY_BINS: usize = 256;
pub const MAX_HEX_ENTROPY_SCAN_BYTES: u64 = 128 * 1024 * 1024;

pub const MIN_HEX_STRING_LEN: usize = 3;
pub const MAX_HEX_STRING_LEN_PARAM: usize = 64;
pub const MAX_HEX_STRINGS_SCAN_BYTES: u64 = 32 * 1024 * 1024;
pub const DEFAULT_HEX_STRINGS_MAX_ITEMS: usize = 5_000;
pub const HARD_MAX_HEX_STRINGS_ITEMS: usize = 50_000;
const MAX_SINGLE_STRING_CHARS: usize = 1024;
const MAX_TRACKED_UNIQUE_STRINGS: usize = 100_000;

/// Multi-algorithm checksum report for a binary file or byte slice selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexChecksumReport {
    pub path: String,
    pub start_offset: u64,
    pub byte_len: u64,
    pub crc32: String,
    pub md5: String,
    pub sha1: String,
    pub sha256: String,
}

/// One aligned block bin in a side-by-side Shannon entropy profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexEntropyBin {
    pub index: usize,
    pub start_offset: u64,
    pub length: u64,
    pub left_entropy: Option<f64>,
    pub right_entropy: Option<f64>,
}

/// Side-by-side Shannon entropy profile (`0.0..=8.0` bits/byte) across two binary files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexEntropyProfile {
    pub left_size: u64,
    pub right_size: u64,
    pub left_overall_entropy: f64,
    pub right_overall_entropy: f64,
    pub bins: Vec<HexEntropyBin>,
}

/// Presence classification for an extracted readable string across left/right binaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HexStringStatus {
    Equal,
    LeftOnly,
    RightOnly,
}

/// One deduplicated readable string discovered in the left and/or right binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexExtractedString {
    pub value: String,
    pub encoding: String,
    pub status: HexStringStatus,
    pub left_offset: Option<u64>,
    pub right_offset: Option<u64>,
    pub left_count: usize,
    pub right_count: usize,
}

/// Diff summary and list of readable ASCII / UTF-16LE strings extracted from two binaries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexStringsCompareResult {
    pub total_left: usize,
    pub total_right: usize,
    pub equal_count: usize,
    pub left_only_count: usize,
    pub right_only_count: usize,
    pub truncated: bool,
    pub items: Vec<HexExtractedString>,
}

fn read_chunk_exact_or_eof(file: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

fn bytes_to_lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Computes CRC32, MD5, SHA-1, and SHA-256 checksums for a file or byte slice in a single
/// 64 KiB streaming pass (O(1) RAM even on multi-GB files).
///
/// When `length` is `None`, hashes from `start_offset` through EOF. When `start_offset` is at
/// or past EOF (or `length == Some(0)`), returns empty-slice digests with `byte_len == 0`.
pub fn compute_hex_checksums(
    path: &str,
    start_offset: u64,
    length: Option<u64>,
) -> CoreResult<HexChecksumReport> {
    let file_path = Path::new(path);
    validate_path(file_path)?;
    if !file_path.is_file() {
        return Err(CoreError::NotFound(clean_display_path(file_path)));
    }

    let mut file = File::open(file_path)?;
    let file_size = file.metadata()?.len();

    let mut crc_hasher = crc32fast::Hasher::new();
    let mut md5_hasher = Md5::new();
    let mut sha1_hasher = Sha1::new();
    let mut sha256_hasher = Sha256::new();
    let mut byte_len = 0u64;

    if start_offset < file_size && length != Some(0) {
        file.seek(SeekFrom::Start(start_offset))?;
        let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
        loop {
            let max_this = match length {
                Some(limit) => limit.saturating_sub(byte_len).min(buf.len() as u64) as usize,
                None => buf.len(),
            };
            if max_this == 0 {
                break;
            }
            let n = read_chunk_exact_or_eof(&mut file, &mut buf[..max_this])?;
            if n == 0 {
                break;
            }
            let chunk = &buf[..n];
            crc_hasher.update(chunk);
            md5_hasher.update(chunk);
            sha1_hasher.update(chunk);
            sha256_hasher.update(chunk);
            byte_len += n as u64;
        }
    }

    Ok(HexChecksumReport {
        path: clean_display_path(file_path),
        start_offset,
        byte_len,
        crc32: format!("{:08x}", crc_hasher.finalize()),
        md5: bytes_to_lower_hex(&md5_hasher.finalize()),
        sha1: bytes_to_lower_hex(&sha1_hasher.finalize()),
        sha256: bytes_to_lower_hex(&sha256_hasher.finalize()),
    })
}

fn validate_optional_side_paths<'a>(
    left_path: &'a str,
    right_path: &'a str,
) -> CoreResult<(Option<&'a Path>, Option<&'a Path>)> {
    let left_empty = left_path.trim().is_empty();
    let right_empty = right_path.trim().is_empty();
    if left_empty && right_empty {
        return Err(CoreError::InvalidInput(
            "路径不能为空 / Path cannot be empty".into(),
        ));
    }
    let left = if left_empty {
        None
    } else {
        let p = Path::new(left_path);
        validate_path(p)?;
        Some(p)
    };
    let right = if right_empty {
        None
    } else {
        let p = Path::new(right_path);
        validate_path(p)?;
        Some(p)
    };
    Ok((left, right))
}

fn file_size_or_zero(path: Option<&Path>) -> CoreResult<u64> {
    let Some(p) = path else {
        return Ok(0);
    };
    if !p.is_file() {
        return Ok(0);
    }
    Ok(std::fs::metadata(p)?.len())
}

fn shannon_entropy(counts: &[u64; 256], total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let total_f = total as f64;
    let mut entropy = 0.0f64;
    for &count in counts {
        if count > 0 {
            let p = (count as f64) / total_f;
            entropy -= p * p.log2();
        }
    }
    entropy.clamp(0.0, 8.0)
}

fn compute_side_entropy(
    path: Option<&Path>,
    scan_limit: u64,
    bin_bounds: &[(u64, u64)],
) -> CoreResult<(f64, Vec<Option<f64>>)> {
    let mut bin_entropies = vec![None; bin_bounds.len()];
    let Some(p) = path else {
        return Ok((0.0, bin_entropies));
    };
    if scan_limit == 0 || !p.is_file() {
        return Ok((0.0, bin_entropies));
    }

    let mut file = File::open(p)?;
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    let mut overall_counts = [0u64; 256];
    let mut overall_total = 0u64;
    let mut bin_counts = [0u64; 256];
    let mut bin_total = 0u64;
    let mut cur_bin = 0usize;
    let mut file_pos = 0u64;

    while file_pos < scan_limit {
        let to_read = (scan_limit - file_pos).min(buf.len() as u64) as usize;
        let n = read_chunk_exact_or_eof(&mut file, &mut buf[..to_read])?;
        if n == 0 {
            break;
        }
        let mut chunk_idx = 0usize;
        while chunk_idx < n && cur_bin < bin_bounds.len() {
            let abs_pos = file_pos + chunk_idx as u64;
            let (bin_start, bin_end) = bin_bounds[cur_bin];
            if abs_pos >= bin_end {
                if bin_total > 0 {
                    bin_entropies[cur_bin] = Some(shannon_entropy(&bin_counts, bin_total));
                    bin_counts = [0u64; 256];
                    bin_total = 0;
                }
                cur_bin += 1;
                continue;
            }
            debug_assert!(abs_pos >= bin_start);
            let take = (bin_end - abs_pos).min((n - chunk_idx) as u64) as usize;
            for &b in &buf[chunk_idx..chunk_idx + take] {
                let idx = usize::from(b);
                bin_counts[idx] += 1;
                overall_counts[idx] += 1;
            }
            bin_total += take as u64;
            overall_total += take as u64;
            chunk_idx += take;

            if abs_pos + take as u64 == bin_end {
                bin_entropies[cur_bin] = if bin_total > 0 {
                    Some(shannon_entropy(&bin_counts, bin_total))
                } else {
                    None
                };
                bin_counts = [0u64; 256];
                bin_total = 0;
                cur_bin += 1;
            }
        }
        // Any remaining bytes beyond the last bin boundary still contribute to overall entropy.
        if chunk_idx < n {
            for &b in &buf[chunk_idx..n] {
                overall_counts[usize::from(b)] += 1;
            }
            overall_total += (n - chunk_idx) as u64;
        }
        file_pos += n as u64;
    }

    if bin_total > 0 && cur_bin < bin_bounds.len() {
        bin_entropies[cur_bin] = Some(shannon_entropy(&bin_counts, bin_total));
    }

    Ok((shannon_entropy(&overall_counts, overall_total), bin_entropies))
}

/// Streams both binary files in 64 KiB chunks (capped at 128 MiB per side) and computes exact
/// per-block and overall Shannon entropy (`0.0..=8.0` bits/byte).
///
/// `num_bins` defaults to `64` when `0`, and is otherwise clamped to `8..=256`.
pub fn compute_hex_entropy_profile(
    left_path: &str,
    right_path: &str,
    num_bins: usize,
) -> CoreResult<HexEntropyProfile> {
    let (left, right) = validate_optional_side_paths(left_path, right_path)?;
    let requested_bins = if num_bins == 0 {
        DEFAULT_HEX_ENTROPY_BINS
    } else {
        num_bins.clamp(MIN_HEX_ENTROPY_BINS, MAX_HEX_ENTROPY_BINS)
    };

    let left_size = file_size_or_zero(left)?;
    let right_size = file_size_or_zero(right)?;
    let left_scan = left_size.min(MAX_HEX_ENTROPY_SCAN_BYTES);
    let right_scan = right_size.min(MAX_HEX_ENTROPY_SCAN_BYTES);
    let max_scan = left_scan.max(right_scan);

    if max_scan == 0 {
        return Ok(HexEntropyProfile {
            left_size,
            right_size,
            left_overall_entropy: 0.0,
            right_overall_entropy: 0.0,
            bins: Vec::new(),
        });
    }

    let effective_bins = requested_bins.min(max_scan as usize);
    let mut bin_bounds = Vec::with_capacity(effective_bins);
    for i in 0..effective_bins {
        let start = ((i as u128) * (max_scan as u128) / (effective_bins as u128)) as u64;
        let end = (((i + 1) as u128) * (max_scan as u128) / (effective_bins as u128)) as u64;
        bin_bounds.push((start, end));
    }

    let ((left_overall_entropy, left_bins), (right_overall_entropy, right_bins)) =
        if left_scan > 0 && right_scan > 0 && max_scan >= PARALLEL_THRESHOLD_BYTES {
            std::thread::scope(|s| {
                let h_left = s.spawn(|| compute_side_entropy(left, left_scan, &bin_bounds));
                let right_res = compute_side_entropy(right, right_scan, &bin_bounds);
                let left_res = h_left.join().unwrap_or_else(|_| {
                    Err(CoreError::Internal(
                        "熵分析工作线程异常中断 / Entropy worker thread panicked".into(),
                    ))
                });
                match (left_res, right_res) {
                    (Ok(l), Ok(r)) => Ok((l, r)),
                    (Err(e), _) | (_, Err(e)) => Err(e),
                }
            })?
        } else {
            (
                compute_side_entropy(left, left_scan, &bin_bounds)?,
                compute_side_entropy(right, right_scan, &bin_bounds)?,
            )
        };

    let bins = bin_bounds
        .iter()
        .enumerate()
        .map(|(index, &(start_offset, end_offset))| HexEntropyBin {
            index,
            start_offset,
            length: end_offset.saturating_sub(start_offset),
            left_entropy: left_bins[index],
            right_entropy: right_bins[index],
        })
        .collect();

    Ok(HexEntropyProfile {
        left_size,
        right_size,
        left_overall_entropy,
        right_overall_entropy,
        bins,
    })
}

#[inline]
fn is_printable_ascii(b: u8) -> bool {
    (0x20..=0x7E).contains(&b)
}

#[derive(Debug, Clone)]
struct SideStringAcc {
    first_offset: u64,
    count: usize,
    has_ascii: bool,
    has_utf16le: bool,
}

struct SideStringsScan {
    strings: HashMap<String, SideStringAcc>,
    truncated: bool,
}

fn record_extracted_string(
    map: &mut HashMap<String, SideStringAcc>,
    truncated: &mut bool,
    buf: &[u8],
    start_offset: u64,
    min_len: usize,
    is_utf16le: bool,
) {
    if buf.len() < min_len || !buf.iter().any(|&b| b != b' ') {
        return;
    }
    let Ok(val) = std::str::from_utf8(buf) else {
        return;
    };
    if let Some(entry) = map.get_mut(val) {
        entry.count = entry.count.saturating_add(1);
        if start_offset < entry.first_offset {
            entry.first_offset = start_offset;
        }
        if is_utf16le {
            entry.has_utf16le = true;
        } else {
            entry.has_ascii = true;
        }
        return;
    }
    if map.len() >= MAX_TRACKED_UNIQUE_STRINGS {
        *truncated = true;
        return;
    }
    map.insert(
        val.to_string(),
        SideStringAcc {
            first_offset: start_offset,
            count: 1,
            has_ascii: !is_utf16le,
            has_utf16le: is_utf16le,
        },
    );
}

#[derive(Default)]
struct Utf16LeState {
    pending_lo: Option<u8>,
    buf: Vec<u8>,
    start_offset: u64,
    capped: bool,
}

impl Utf16LeState {
    fn push_pair(
        &mut self,
        lo: u8,
        hi: u8,
        pair_offset: u64,
        min_len: usize,
        map: &mut HashMap<String, SideStringAcc>,
        truncated: &mut bool,
    ) {
        if hi == 0x00 && is_printable_ascii(lo) {
            if self.buf.is_empty() && !self.capped {
                self.start_offset = pair_offset;
            }
            if self.buf.len() < MAX_SINGLE_STRING_CHARS {
                self.buf.push(lo);
            } else {
                self.capped = true;
            }
        } else {
            self.flush(min_len, map, truncated);
        }
    }

    fn flush(
        &mut self,
        min_len: usize,
        map: &mut HashMap<String, SideStringAcc>,
        truncated: &mut bool,
    ) {
        if !self.buf.is_empty() {
            record_extracted_string(
                map,
                truncated,
                &self.buf,
                self.start_offset,
                min_len,
                true,
            );
            self.buf.clear();
        }
        self.capped = false;
    }
}

fn scan_side_strings(
    path: Option<&Path>,
    min_len: usize,
    include_utf16le: bool,
) -> CoreResult<SideStringsScan> {
    let mut map: HashMap<String, SideStringAcc> = HashMap::new();
    let Some(p) = path else {
        return Ok(SideStringsScan {
            strings: map,
            truncated: false,
        });
    };
    if !p.is_file() {
        return Ok(SideStringsScan {
            strings: map,
            truncated: false,
        });
    }

    let mut file = File::open(p)?;
    let file_size = file.metadata()?.len();
    let scan_limit = file_size.min(MAX_HEX_STRINGS_SCAN_BYTES);
    let mut truncated = file_size > MAX_HEX_STRINGS_SCAN_BYTES;

    let mut chunk = vec![0u8; STREAM_CHUNK_BYTES];
    let mut ascii_buf: Vec<u8> = Vec::with_capacity(128);
    let mut ascii_start = 0u64;
    let mut ascii_capped = false;

    let mut utf16_even = Utf16LeState::default();
    let mut utf16_odd = Utf16LeState::default();

    let mut file_pos = 0u64;
    while file_pos < scan_limit {
        let to_read = (scan_limit - file_pos).min(chunk.len() as u64) as usize;
        let n = read_chunk_exact_or_eof(&mut file, &mut chunk[..to_read])?;
        if n == 0 {
            break;
        }
        for (i, &b) in chunk[..n].iter().enumerate() {
            let abs_off = file_pos + i as u64;

            // Printable ASCII state machine
            if is_printable_ascii(b) {
                if ascii_buf.is_empty() && !ascii_capped {
                    ascii_start = abs_off;
                }
                if ascii_buf.len() < MAX_SINGLE_STRING_CHARS {
                    ascii_buf.push(b);
                } else {
                    ascii_capped = true;
                }
            } else {
                if !ascii_buf.is_empty() {
                    record_extracted_string(
                        &mut map,
                        &mut truncated,
                        &ascii_buf,
                        ascii_start,
                        min_len,
                        false,
                    );
                    ascii_buf.clear();
                }
                ascii_capped = false;
            }

            // Optional UTF-16LE state machines (both even and odd byte alignments)
            if include_utf16le {
                if (abs_off & 1) == 0 {
                    utf16_even.pending_lo = Some(b);
                    if let Some(lo) = utf16_odd.pending_lo.take() {
                        utf16_odd.push_pair(
                            lo,
                            b,
                            abs_off - 1,
                            min_len,
                            &mut map,
                            &mut truncated,
                        );
                    }
                } else {
                    if let Some(lo) = utf16_even.pending_lo.take() {
                        utf16_even.push_pair(
                            lo,
                            b,
                            abs_off - 1,
                            min_len,
                            &mut map,
                            &mut truncated,
                        );
                    }
                    utf16_odd.pending_lo = Some(b);
                }
            }
        }
        file_pos += n as u64;
    }

    if !ascii_buf.is_empty() {
        record_extracted_string(
            &mut map,
            &mut truncated,
            &ascii_buf,
            ascii_start,
            min_len,
            false,
        );
    }
    if include_utf16le {
        utf16_even.flush(min_len, &mut map, &mut truncated);
        utf16_odd.flush(min_len, &mut map, &mut truncated);
    }

    Ok(SideStringsScan {
        strings: map,
        truncated,
    })
}

fn format_encoding(has_ascii: bool, has_utf16le: bool) -> String {
    match (has_ascii, has_utf16le) {
        (true, true) => "ascii+utf16le".to_string(),
        (false, true) => "utf16le".to_string(),
        _ => "ascii".to_string(),
    }
}

/// Extracts printable ASCII and optional UTF-16LE strings from both binary files (scanning up to
/// 32 MiB per side in streaming 64 KiB chunks), deduplicates by string value, and classifies each
/// entry as [`HexStringStatus::Equal`], [`HexStringStatus::LeftOnly`], or
/// [`HexStringStatus::RightOnly`].
///
/// `min_len` is clamped to `3..=64`. `max_items` defaults to `5000` when `0`, and is clamped to
/// `1..=50_000`. Differences (`LeftOnly` / `RightOnly`) are prioritized ahead of `Equal` entries.
pub fn extract_and_compare_strings(
    left_path: &str,
    right_path: &str,
    min_len: usize,
    include_utf16le: bool,
    max_items: usize,
) -> CoreResult<HexStringsCompareResult> {
    let (left, right) = validate_optional_side_paths(left_path, right_path)?;
    let clamped_min = min_len.clamp(MIN_HEX_STRING_LEN, MAX_HEX_STRING_LEN_PARAM);
    let clamped_max_items = if max_items == 0 {
        DEFAULT_HEX_STRINGS_MAX_ITEMS
    } else {
        max_items.clamp(1, HARD_MAX_HEX_STRINGS_ITEMS)
    };

    let left_size = file_size_or_zero(left)?;
    let right_size = file_size_or_zero(right)?;
    let (left_scan, right_scan) =
        if left_size > 0 && right_size > 0 && left_size.max(right_size) >= PARALLEL_THRESHOLD_BYTES
        {
            std::thread::scope(|s| {
                let h_left = s.spawn(|| scan_side_strings(left, clamped_min, include_utf16le));
                let right_res = scan_side_strings(right, clamped_min, include_utf16le);
                let left_res = h_left.join().unwrap_or_else(|_| {
                    Err(CoreError::Internal(
                        "字符串提取工作线程异常中断 / Strings extractor thread panicked".into(),
                    ))
                });
                match (left_res, right_res) {
                    (Ok(l), Ok(r)) => Ok((l, r)),
                    (Err(e), _) | (_, Err(e)) => Err(e),
                }
            })?
        } else {
            (
                scan_side_strings(left, clamped_min, include_utf16le)?,
                scan_side_strings(right, clamped_min, include_utf16le)?,
            )
        };

    let mut truncated = left_scan.truncated || right_scan.truncated;
    let total_left = left_scan.strings.len();
    let total_right = right_scan.strings.len();

    let mut right_map = right_scan.strings;
    let mut equal_count = 0usize;
    let mut left_only_count = 0usize;
    let mut right_only_count = 0usize;
    let mut items = Vec::with_capacity(total_left.saturating_add(total_right));

    for (value, l_acc) in left_scan.strings {
        if let Some(r_acc) = right_map.remove(&value) {
            equal_count += 1;
            items.push(HexExtractedString {
                value,
                encoding: format_encoding(
                    l_acc.has_ascii || r_acc.has_ascii,
                    l_acc.has_utf16le || r_acc.has_utf16le,
                ),
                status: HexStringStatus::Equal,
                left_offset: Some(l_acc.first_offset),
                right_offset: Some(r_acc.first_offset),
                left_count: l_acc.count,
                right_count: r_acc.count,
            });
        } else {
            left_only_count += 1;
            items.push(HexExtractedString {
                value,
                encoding: format_encoding(l_acc.has_ascii, l_acc.has_utf16le),
                status: HexStringStatus::LeftOnly,
                left_offset: Some(l_acc.first_offset),
                right_offset: None,
                left_count: l_acc.count,
                right_count: 0,
            });
        }
    }

    for (value, r_acc) in right_map {
        right_only_count += 1;
        items.push(HexExtractedString {
            value,
            encoding: format_encoding(r_acc.has_ascii, r_acc.has_utf16le),
            status: HexStringStatus::RightOnly,
            left_offset: None,
            right_offset: Some(r_acc.first_offset),
            left_count: 0,
            right_count: r_acc.count,
        });
    }

    // Prioritize differences first, then natural file offset, then lexicographical order.
    items.sort_by(|a, b| {
        let rank = |status: HexStringStatus| -> u8 {
            match status {
                HexStringStatus::LeftOnly => 0,
                HexStringStatus::RightOnly => 1,
                HexStringStatus::Equal => 2,
            }
        };
        rank(a.status)
            .cmp(&rank(b.status))
            .then_with(|| {
                a.left_offset
                    .or(a.right_offset)
                    .unwrap_or(u64::MAX)
                    .cmp(&b.left_offset.or(b.right_offset).unwrap_or(u64::MAX))
            })
            .then_with(|| a.value.cmp(&b.value))
    });

    if items.len() > clamped_max_items {
        items.truncate(clamped_max_items);
        truncated = true;
    }

    Ok(HexStringsCompareResult {
        total_left,
        total_right,
        equal_count,
        left_only_count,
        right_only_count,
        truncated,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static ANALYSIS_TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

    fn tmp_dir(tag: &str) -> PathBuf {
        let seq = ANALYSIS_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_hex_analysis_{}_{}_{}",
            tag,
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn encode_utf16le_ascii(s: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(s.len() * 2);
        for b in s.bytes() {
            out.push(b);
            out.push(0x00);
        }
        out
    }

    #[test]
    fn checksums_match_known_vectors_for_full_files_slices_empty_and_multichunk() {
        let tmp = tmp_dir("checksums");

        // 1. Standard empty-file vector
        let empty = tmp.join("empty.bin");
        std::fs::write(&empty, b"").unwrap();
        let rep_empty = compute_hex_checksums(empty.to_str().unwrap(), 0, None).unwrap();
        assert_eq!(rep_empty.byte_len, 0);
        assert_eq!(rep_empty.crc32, "00000000");
        assert_eq!(rep_empty.md5, "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(rep_empty.sha1, "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            rep_empty.sha256,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );

        // 2. Standard "123456789" vector on a full file
        let digits = tmp.join("digits.bin");
        std::fs::write(&digits, b"123456789").unwrap();
        let rep_digits = compute_hex_checksums(digits.to_str().unwrap(), 0, None).unwrap();
        assert_eq!(rep_digits.start_offset, 0);
        assert_eq!(rep_digits.byte_len, 9);
        assert_eq!(rep_digits.crc32, "cbf43926");
        assert_eq!(rep_digits.md5, "25f9e794323b453885f5181f1b624d0b");
        assert_eq!(rep_digits.sha1, "f7c3bc1d808e04732adf679965ccc34ca7ae3441");
        assert_eq!(
            rep_digits.sha256,
            "15e2b0d3c33891ebb0f1ef609ec419420c20e320ce94c65fbc8c3312448eb225"
        );

        // 3. Slice inside a larger file (spanning > 64 KiB prefix) matching "The quick brown fox..."
        let fox = b"The quick brown fox jumps over the lazy dog";
        let big = tmp.join("big.bin");
        let mut big_bytes = vec![0xAAu8; STREAM_CHUNK_BYTES + 17];
        let slice_off = big_bytes.len() as u64;
        big_bytes.extend_from_slice(fox);
        big_bytes.extend_from_slice(&vec![0x55u8; STREAM_CHUNK_BYTES + 9]);
        std::fs::write(&big, &big_bytes).unwrap();

        let rep_slice = compute_hex_checksums(
            big.to_str().unwrap(),
            slice_off,
            Some(fox.len() as u64),
        )
        .unwrap();
        assert_eq!(rep_slice.start_offset, slice_off);
        assert_eq!(rep_slice.byte_len, fox.len() as u64);
        assert_eq!(rep_slice.crc32, "414fa339");
        assert_eq!(rep_slice.md5, "9e107d9d372bb6826bd81d3542a419d6");
        assert_eq!(rep_slice.sha1, "2fd4e1c67a2d28fced849ee1bb76e7391b93eb12");
        assert_eq!(
            rep_slice.sha256,
            "d7a8fbb307d7809469ca9abcb0082e4f8d5651e46d3cdb762d02d0bf37c9e592"
        );

        // 4. Multi-chunk streaming (200 KiB > 3x 64 KiB chunks) matches direct full-slice hashes
        let rep_full = compute_hex_checksums(big.to_str().unwrap(), 0, None).unwrap();
        assert_eq!(rep_full.byte_len, big_bytes.len() as u64);
        assert_eq!(rep_full.sha256, cleardiff_core::sha256_hex(&big_bytes));

        // 5. Past-EOF offset & zero-length return empty digests cleanly; traversal / missing rejected
        let rep_eof = compute_hex_checksums(digits.to_str().unwrap(), 999, Some(10)).unwrap();
        assert_eq!(rep_eof.byte_len, 0);
        assert_eq!(rep_eof.crc32, "00000000");

        assert!(compute_hex_checksums("../escape.bin", 0, None).is_err());
        assert!(compute_hex_checksums(tmp.join("missing.bin").to_str().unwrap(), 0, None).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn entropy_profile_distinguishes_zero_half_and_full_entropy_and_clamps_bins() {
        let tmp = tmp_dir("entropy");
        let low = tmp.join("zero.bin");
        let high = tmp.join("uniform.bin");
        let mixed = tmp.join("mixed.bin");

        // Zero entropy: 4096 identical bytes
        std::fs::write(&low, vec![0x00u8; 4096]).unwrap();

        // Maximum entropy (8.0 bits/byte): exact uniform 0..=255 repeated 16x
        let uniform: Vec<u8> = (0u8..=255).cycle().take(4096).collect();
        std::fs::write(&high, &uniform).unwrap();

        // Half zero-entropy, half maximum-entropy (16384 bytes -> 256 bytes/bin at 64 bins)
        let mut mixed_bytes = vec![0x42u8; 8192];
        let uniform_8k: Vec<u8> = (0u8..=255).cycle().take(8192).collect();
        mixed_bytes.extend_from_slice(&uniform_8k);
        std::fs::write(&mixed, &mixed_bytes).unwrap();

        // Exact 1.0-bit entropy file (50% 0x00, 50% 0xFF)
        let half_bits = tmp.join("one_bit.bin");
        let one_bit_bytes: Vec<u8> = (0..2048)
            .map(|i| if (i & 1) == 0 { 0x00 } else { 0xFF })
            .collect();
        std::fs::write(&half_bits, &one_bit_bytes).unwrap();

        let prof = compute_hex_entropy_profile(
            low.to_str().unwrap(),
            high.to_str().unwrap(),
            16,
        )
        .unwrap();
        assert_eq!(prof.left_size, 4096);
        assert_eq!(prof.right_size, 4096);
        assert!(prof.left_overall_entropy.abs() < 1e-9);
        assert!((prof.right_overall_entropy - 8.0).abs() < 1e-9);
        assert_eq!(prof.bins.len(), 16);
        for (i, b) in prof.bins.iter().enumerate() {
            assert_eq!(b.index, i);
            assert_eq!(b.length, 256);
            assert!(b.left_entropy.unwrap().abs() < 1e-9);
            assert!((b.right_entropy.unwrap() - 8.0).abs() < 1e-9);
        }

        // Exact 1.0 bits/byte check
        let p_one_bit = compute_hex_entropy_profile(
            half_bits.to_str().unwrap(),
            low.to_str().unwrap(),
            8,
        )
        .unwrap();
        assert!((p_one_bit.left_overall_entropy - 1.0).abs() < 1e-9);
        assert!((p_one_bit.bins[0].left_entropy.unwrap() - 1.0).abs() < 1e-9);

        // Clamping checks: 0 -> default 64, 2 -> clamped to 8, 999 -> clamped to 256
        let p_default = compute_hex_entropy_profile(
            mixed.to_str().unwrap(),
            low.to_str().unwrap(),
            0,
        )
        .unwrap();
        assert_eq!(p_default.bins.len(), DEFAULT_HEX_ENTROPY_BINS);
        assert!(p_default.bins[0].left_entropy.unwrap().abs() < 1e-9);
        assert!((p_default.bins[63].left_entropy.unwrap() - 8.0).abs() < 1e-9);

        let p_min = compute_hex_entropy_profile(
            mixed.to_str().unwrap(),
            low.to_str().unwrap(),
            2,
        )
        .unwrap();
        assert_eq!(p_min.bins.len(), MIN_HEX_ENTROPY_BINS);

        let p_max = compute_hex_entropy_profile(
            mixed.to_str().unwrap(),
            low.to_str().unwrap(),
            999,
        )
        .unwrap();
        assert_eq!(p_max.bins.len(), MAX_HEX_ENTROPY_BINS);

        // Unequal lengths: right shorter than left leaves trailing bins with right_entropy = None
        let short_r = tmp.join("short.bin");
        std::fs::write(&short_r, &uniform[..1024]).unwrap();
        let p_unequal = compute_hex_entropy_profile(
            high.to_str().unwrap(),
            short_r.to_str().unwrap(),
            8,
        )
        .unwrap();
        assert_eq!(p_unequal.bins.len(), 8);
        assert!(p_unequal.bins[0].right_entropy.is_some());
        assert!(p_unequal.bins[1].right_entropy.is_some());
        assert!(p_unequal.bins[2].right_entropy.is_none());
        assert!(p_unequal.bins[7].right_entropy.is_none());

        // Reject traversal & both-empty
        assert!(compute_hex_entropy_profile("../a.bin", low.to_str().unwrap(), 16).is_err());
        assert!(compute_hex_entropy_profile("", "", 16).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn extracts_and_diffs_ascii_and_utf16le_strings_with_counts_and_truncation() {
        let tmp = tmp_dir("strings");
        let left = tmp.join("left.bin");
        let right = tmp.join("right.bin");

        let mut left_bytes = Vec::new();
        left_bytes.extend_from_slice(&[0x00, 0xFF]);
        let shared_ascii_off = left_bytes.len() as u64;
        left_bytes.extend_from_slice(b"SharedSymbol");
        left_bytes.extend_from_slice(&[0x00, 0x01, 0x02]);
        left_bytes.extend_from_slice(b"LeftOnlyToken");
        left_bytes.extend_from_slice(&[0x00]);
        // Duplicate occurrence of SharedSymbol on left
        left_bytes.extend_from_slice(b"SharedSymbol");
        left_bytes.extend_from_slice(&[0x00, 0x00]);
        // Pure spaces should be ignored
        left_bytes.extend_from_slice(b"        ");
        left_bytes.extend_from_slice(&[0x00]);
        // Short 2-char noise (below clamped min_len=3)
        left_bytes.extend_from_slice(b"ab");
        left_bytes.extend_from_slice(&[0x00]);
        // Even-aligned UTF-16LE string
        if (left_bytes.len() & 1) == 1 {
            left_bytes.push(0x00);
        }
        let left_u16_off = left_bytes.len() as u64;
        left_bytes.extend_from_slice(&encode_utf16le_ascii("WideLeftOnly"));
        left_bytes.extend_from_slice(&[0x00, 0x00]);
        // Shared UTF-16LE string at odd offset!
        if (left_bytes.len() & 1) == 0 {
            left_bytes.push(0xFE);
        }
        let odd_u16_off = left_bytes.len() as u64;
        left_bytes.extend_from_slice(&encode_utf16le_ascii("WideSharedOdd"));
        left_bytes.extend_from_slice(&[0x00, 0x00]);

        let mut right_bytes = Vec::new();
        right_bytes.extend_from_slice(&[0x7F, 0x00]);
        right_bytes.extend_from_slice(b"SharedSymbol");
        right_bytes.extend_from_slice(&[0x00, 0x00]);
        right_bytes.extend_from_slice(b"RightOnlyApi");
        right_bytes.extend_from_slice(&[0x00, 0x00]);
        right_bytes.extend_from_slice(&encode_utf16le_ascii("WideSharedOdd"));
        right_bytes.extend_from_slice(&[0x00, 0x00]);
        right_bytes.extend_from_slice(&encode_utf16le_ascii("WideRightOnly"));
        right_bytes.extend_from_slice(&[0x00, 0x00]);

        std::fs::write(&left, &left_bytes).unwrap();
        std::fs::write(&right, &right_bytes).unwrap();

        // 1. With UTF-16LE enabled (and min_len=1 clamped to 3)
        let res = extract_and_compare_strings(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            1,
            true,
            100,
        )
        .unwrap();
        assert!(!res.truncated);
        assert_eq!(res.equal_count, 2); // SharedSymbol + WideSharedOdd
        assert_eq!(res.left_only_count, 2); // LeftOnlyToken + WideLeftOnly
        assert_eq!(res.right_only_count, 2); // RightOnlyApi + WideRightOnly
        assert_eq!(res.total_left, 4);
        assert_eq!(res.total_right, 4);
        assert_eq!(res.items.len(), 6);

        // Diffs are ordered ahead of Equal items
        assert_eq!(res.items[0].status, HexStringStatus::LeftOnly);
        assert_eq!(res.items[2].status, HexStringStatus::RightOnly);
        assert_eq!(res.items[4].status, HexStringStatus::Equal);

        let shared = res.items.iter().find(|s| s.value == "SharedSymbol").unwrap();
        assert_eq!(shared.status, HexStringStatus::Equal);
        assert_eq!(shared.encoding, "ascii");
        assert_eq!(shared.left_offset, Some(shared_ascii_off));
        assert_eq!(shared.left_count, 2);
        assert_eq!(shared.right_count, 1);

        let wide_left = res.items.iter().find(|s| s.value == "WideLeftOnly").unwrap();
        assert_eq!(wide_left.status, HexStringStatus::LeftOnly);
        assert_eq!(wide_left.encoding, "utf16le");
        assert_eq!(wide_left.left_offset, Some(left_u16_off));
        assert_eq!(wide_left.right_offset, None);

        let wide_odd = res
            .items
            .iter()
            .find(|s| s.value == "WideSharedOdd")
            .unwrap();
        assert_eq!(wide_odd.status, HexStringStatus::Equal);
        assert_eq!(wide_odd.encoding, "utf16le");
        assert_eq!(wide_odd.left_offset, Some(odd_u16_off));

        // 2. With UTF-16LE disabled, only ASCII strings appear
        let ascii_only = extract_and_compare_strings(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            4,
            false,
            100,
        )
        .unwrap();
        assert_eq!(ascii_only.equal_count, 1);
        assert_eq!(ascii_only.left_only_count, 1);
        assert_eq!(ascii_only.right_only_count, 1);
        assert!(ascii_only.items.iter().all(|s| s.encoding == "ascii"));

        // 3. Truncation cap preserves exact summary counts and keeps diffs first
        let capped = extract_and_compare_strings(
            left.to_str().unwrap(),
            right.to_str().unwrap(),
            4,
            true,
            3,
        )
        .unwrap();
        assert!(capped.truncated);
        assert_eq!(capped.items.len(), 3);
        assert_eq!(capped.equal_count, 2);
        assert_eq!(capped.left_only_count, 2);
        assert_eq!(capped.right_only_count, 2);
        assert!(capped
            .items
            .iter()
            .all(|s| s.status != HexStringStatus::Equal));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
