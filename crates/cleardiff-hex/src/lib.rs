use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use cleardiff_core::{validate_path, CoreError, CoreResult};
use serde::{Deserialize, Serialize};

pub const DEFAULT_HEX_PAGE_BYTES: usize = 4096; // 256 rows x 16 bytes
pub const MAX_HEX_PAGE_BYTES: usize = 64 * 1024;
const MAX_DIFF_RANGES_RECORDED: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexDiffRange {
    pub start_offset: u64,
    pub length: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexScanSummary {
    pub left_size: u64,
    pub right_size: u64,
    pub max_size: u64,
    pub diff_bytes: u64,
    pub diff_ranges: Vec<HexDiffRange>,
    pub truncated_ranges: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexPageResult {
    pub offset: u64,
    pub page_size: usize,
    pub left_size: u64,
    pub right_size: u64,
    pub left_bytes: Vec<u8>,
    pub right_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexBytePatch {
    pub offset: u64,
    pub value: u8,
}

/// Streams both binary files in 256KB chunks to compute exact byte diff stats and diff jump ranges
/// without loading multi-GB files into memory.
pub fn scan_hex_diff(left_path: &Path, right_path: &Path) -> CoreResult<HexScanSummary> {
    validate_path(left_path)?;
    validate_path(right_path)?;

    let left_size = if left_path.is_file() {
        std::fs::metadata(left_path)?.len()
    } else {
        0
    };
    let right_size = if right_path.is_file() {
        std::fs::metadata(right_path)?.len()
    } else {
        0
    };
    let max_size = left_size.max(right_size);

    let mut fl = if left_path.is_file() {
        Some(File::open(left_path)?)
    } else {
        None
    };
    let mut fr = if right_path.is_file() {
        Some(File::open(right_path)?)
    } else {
        None
    };

    const BUF_LEN: usize = 256 * 1024;
    let mut bl = vec![0u8; BUF_LEN];
    let mut br = vec![0u8; BUF_LEN];

    let mut offset = 0u64;
    let mut diff_bytes = 0u64;
    let mut diff_ranges: Vec<HexDiffRange> = Vec::new();
    let mut truncated_ranges = false;
    let mut active_range_start: Option<u64> = None;

    while offset < max_size {
        let nl = match fl.as_mut() {
            Some(f) => f.read(&mut bl)?,
            None => 0,
        };
        let nr = match fr.as_mut() {
            Some(f) => f.read(&mut br)?,
            None => 0,
        };
        let chunk_max = nl.max(nr);
        if chunk_max == 0 {
            break;
        }
        for i in 0..chunk_max {
            let lb = if i < nl { Some(bl[i]) } else { None };
            let rb = if i < nr { Some(br[i]) } else { None };
            let is_diff = lb != rb;
            let abs_off = offset + i as u64;
            if is_diff {
                diff_bytes += 1;
                if active_range_start.is_none() {
                    active_range_start = Some(abs_off);
                }
            } else if let Some(start) = active_range_start.take() {
                if diff_ranges.len() < MAX_DIFF_RANGES_RECORDED {
                    diff_ranges.push(HexDiffRange {
                        start_offset: start,
                        length: abs_off - start,
                    });
                } else {
                    truncated_ranges = true;
                }
            }
        }
        offset += chunk_max as u64;
    }

    if let Some(start) = active_range_start {
        if diff_ranges.len() < MAX_DIFF_RANGES_RECORDED {
            diff_ranges.push(HexDiffRange {
                start_offset: start,
                length: max_size.saturating_sub(start),
            });
        } else {
            truncated_ranges = true;
        }
    }

    Ok(HexScanSummary {
        left_size,
        right_size,
        max_size,
        diff_bytes,
        diff_ranges,
        truncated_ranges,
    })
}

/// Reads a single aligned page of bytes from both files at `offset`.
pub fn read_hex_page(
    left_path: &Path,
    right_path: &Path,
    offset: u64,
    page_size: usize,
) -> CoreResult<HexPageResult> {
    validate_path(left_path)?;
    validate_path(right_path)?;
    let clamped_size = page_size.clamp(16, MAX_HEX_PAGE_BYTES);

    let (left_size, left_bytes) = read_slice_at(left_path, offset, clamped_size)?;
    let (right_size, right_bytes) = read_slice_at(right_path, offset, clamped_size)?;

    Ok(HexPageResult {
        offset,
        page_size: clamped_size,
        left_size,
        right_size,
        left_bytes,
        right_bytes,
    })
}

fn read_slice_at(path: &Path, offset: u64, len: usize) -> CoreResult<(u64, Vec<u8>)> {
    if !path.is_file() {
        return Ok((0, Vec::new()));
    }
    let mut f = File::open(path)?;
    let total = f.metadata()?.len();
    if offset >= total {
        return Ok((total, Vec::new()));
    }
    f.seek(SeekFrom::Start(offset))?;
    let to_read = (total - offset).min(len as u64) as usize;
    let mut buf = vec![0u8; to_read];
    f.read_exact(&mut buf)?;
    Ok((total, buf))
}

/// Searches for a raw byte pattern starting at `start_offset`.
pub fn find_hex_pattern(path: &Path, pattern: &[u8], start_offset: u64) -> CoreResult<Option<u64>> {
    validate_path(path)?;
    if pattern.is_empty() {
        return Ok(None);
    }
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let mut f = File::open(path)?;
    let total = f.metadata()?.len();
    if start_offset >= total || pattern.len() as u64 > total - start_offset {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(start_offset))?;

    const CHUNK: usize = 256 * 1024;
    let overlap = pattern.len().saturating_sub(1);
    let mut buf = vec![0u8; CHUNK + overlap];
    let mut carried = 0usize;
    let mut file_pos = start_offset;

    loop {
        let n = f.read(&mut buf[carried..carried + CHUNK])?;
        if n == 0 {
            break;
        }
        let valid = carried + n;
        if let Some(pos) = buf[..valid].windows(pattern.len()).position(|w| w == pattern) {
            return Ok(Some(file_pos - carried as u64 + pos as u64));
        }
        file_pos += n as u64;
        if valid >= overlap && overlap > 0 {
            buf.copy_within(valid - overlap..valid, 0);
            carried = overlap;
        } else {
            carried = 0;
        }
    }
    Ok(None)
}

/// Applies surgical byte patches to a binary file (extending with zeroes if patching past EOF).
pub fn patch_hex_file(path: &Path, patches: &[HexBytePatch]) -> CoreResult<u64> {
    validate_path(path)?;
    if patches.is_empty() {
        return Ok(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0));
    }
    let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
    for p in patches {
        f.seek(SeekFrom::Start(p.offset))?;
        f.write_all(&[p.value])?;
    }
    f.flush()?;
    Ok(f.metadata()?.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_reads_searches_and_patches_binary() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_hex_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let l = tmp.join("a.bin");
        let r = tmp.join("b.bin");

        std::fs::write(&l, b"\x00\x01\x02\x03HELLO\xFF\xFE").unwrap();
        std::fs::write(&r, b"\x00\x01\x99\x03WORLD\xFF\xFE\xAA").unwrap();

        let summary = scan_hex_diff(&l, &r).unwrap();
        assert_eq!(summary.diff_bytes, 6); // idx 2, idx 4..6 ('HEL' vs 'WOR'), idx 8 ('O' vs 'D'), idx 11
        assert_eq!(summary.diff_ranges.len(), 4);

        let hit = find_hex_pattern(&l, b"HELLO", 0).unwrap();
        assert_eq!(hit, Some(4));

        patch_hex_file(&l, &[HexBytePatch { offset: 2, value: 0x99 }]).unwrap();
        let page = read_hex_page(&l, &r, 0, 64).unwrap();
        assert_eq!(page.left_bytes[2], 0x99);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
