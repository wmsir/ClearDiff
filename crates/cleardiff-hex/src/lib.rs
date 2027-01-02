pub mod analysis;
pub mod binary_patch;
pub mod disasm;
pub mod search_ext;
pub mod templates_ext;
pub mod three_way;

pub use analysis::{
    compute_hex_checksums, compute_hex_entropy_profile, extract_and_compare_strings,
    HexChecksumReport, HexEntropyBin, HexEntropyProfile, HexExtractedString, HexStringStatus,
    HexStringsCompareResult, DEFAULT_HEX_ENTROPY_BINS, DEFAULT_HEX_STRINGS_MAX_ITEMS,
    HARD_MAX_HEX_STRINGS_ITEMS, MAX_HEX_ENTROPY_BINS, MAX_HEX_ENTROPY_SCAN_BYTES,
    MAX_HEX_STRINGS_SCAN_BYTES, MAX_HEX_STRING_LEN_PARAM, MIN_HEX_ENTROPY_BINS, MIN_HEX_STRING_LEN,
};
pub use binary_patch::{
    apply_binary_patch, export_binary_patch, BinaryPatchApplyReport, BinaryPatchReport,
};
pub use disasm::{disassemble_hex_slice, DisasmInstruction};
pub use search_ext::{
    export_hex_slice_as_code, find_hex_regex_ascii, find_hex_wildcard_pattern,
    inspect_hex_extended_types, parse_wildcard_hex_pattern, HexExtendedInspector,
    HexPatternSearchResult, HexWildcardMatch, MAX_EXPORT_SLICE_BYTES, MAX_HEX_PATTERN_MATCHES,
    MAX_HEX_PATTERN_SCAN_BYTES, MAX_WILDCARD_PATTERN_BYTES,
};
pub use templates_ext::{parse_binary_with_custom_template, MAX_CUSTOM_TEMPLATE_FIELDS};
pub use three_way::{
    merge_hex_three_way_file, read_hex_three_way_page, HexThreeWayByteStatus,
    HexThreeWayMergeReport, HexThreeWayPage,
};

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use cleardiff_core::{
    atomic_write_bytes, clean_display_path, sha256_hex, validate_path, CoreError, CoreResult,
};
use serde::{Deserialize, Serialize};

pub const DEFAULT_HEX_PAGE_BYTES: usize = 4096; // 256 rows x 16 bytes
pub const MAX_HEX_PAGE_BYTES: usize = 64 * 1024;
pub const MAX_HEX_EDIT_FILE_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_HEX_DIFF_ONLY_SCAN_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_HEX_DIFF_ONLY_CONTEXT_ROWS: usize = 8;
pub const MAX_HEX_DIFF_ONLY_PAGE_ROWS: usize = 1024;
const MAX_DIFF_RANGES_RECORDED: usize = 20_000;
const MAX_STRUCTURE_HEAD_BYTES: usize = 4 * 1024 * 1024;
const MAX_STRUCTURE_TAIL_BYTES: usize = 64 * 1024;
const MAX_HEX_SEARCH_PATTERN_BYTES: usize = 1024 * 1024;
const DEFAULT_MAX_HEX_REPLACEMENTS: usize = 100_000;
const HARD_MAX_HEX_REPLACEMENTS: usize = 1_000_000;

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

/// Independent byte slices read from each side (used when alignment resync shifts left/right offsets).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexDualSlice {
    pub left_offset: u64,
    pub right_offset: u64,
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

/// Structural hex editing operation supporting byte replacement, insertion, and deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HexEditOp {
    Replace { offset: u64, bytes: Vec<u8> },
    Insert { offset: u64, bytes: Vec<u8> },
    Delete { offset: u64, length: usize },
}

/// Result returned after atomically applying [`HexEditOp`] mutations to a binary file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexEditResult {
    pub path: String,
    pub old_size: u64,
    pub new_size: u64,
    pub applied_ops: usize,
    pub sha256: String,
}

/// Interpretation mode for find/replace patterns in [`find_and_replace_hex`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HexSearchMode {
    #[default]
    Hex,
    Ascii,
    Utf8,
}

/// Summary returned by [`find_and_replace_hex`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexReplaceReport {
    pub replaced_count: usize,
    pub first_offset: Option<u64>,
    pub old_size: u64,
    pub new_size: u64,
    pub sha256: String,
}

/// One visible hex row in the "Only Show Diff Rows" fold view returned by [`read_hex_diff_only_page`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexDiffOnlyRow {
    pub offset: u64,
    pub left_bytes: Vec<u8>,
    pub right_bytes: Vec<u8>,
    pub has_diff: bool,
    /// Number of equal rows collapsed immediately before this row (`0` when adjacent to previous visible row).
    pub skipped_equal_rows: u64,
    /// Start byte offset of the collapsed equal gap immediately before this row (`0` when `skipped_equal_rows == 0`).
    pub gap_start_offset: u64,
}

/// Paginated "Only Show Diff Rows" fold view returned by [`read_hex_diff_only_page`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexDiffOnlyPage {
    pub bytes_per_row: usize,
    pub context_rows: usize,
    pub page_index: usize,
    pub max_rows_per_page: usize,
    pub left_size: u64,
    pub right_size: u64,
    pub scanned_bytes: u64,
    pub truncated_scan: bool,
    pub total_diff_rows: u64,
    pub total_visible_rows: u64,
    pub total_pages: usize,
    pub trailing_skipped_equal_rows: u64,
    pub trailing_gap_start_offset: u64,
    pub rows: Vec<HexDiffOnlyRow>,
}

/// One parsed structural field inside a binary file header/container template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryFieldNode {
    pub name: String,
    pub offset: u64,
    pub length: u64,
    pub value_display: String,
    pub field_type: String,
    #[serde(default)]
    pub children: Vec<BinaryFieldNode>,
}

/// Complete structural inspection report for a binary file (PE, ELF, Mach-O, PNG, ZIP, PDF, Protobuf).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryStructureReport {
    pub format_name: String,
    pub file_size: u64,
    pub nodes: Vec<BinaryFieldNode>,
}

/// Reads until `buf` is full or EOF is reached (handles OS short reads cleanly).
pub(crate) fn read_up_to(file: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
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
            Some(f) => read_up_to(f, &mut bl)?,
            None => 0,
        };
        let nr = match fr.as_mut() {
            Some(f) => read_up_to(f, &mut br)?,
            None => 0,
        };
        let chunk_max = nl.max(nr);
        if chunk_max == 0 {
            break;
        }
        // SIMD memcmp fast-path for identical 256 KB blocks
        if nl == nr && bl[..nl] == br[..nr] {
            if let Some(start) = active_range_start.take() {
                if diff_ranges.len() < MAX_DIFF_RANGES_RECORDED {
                    diff_ranges.push(HexDiffRange {
                        start_offset: start,
                        length: offset - start,
                    });
                } else {
                    truncated_ranges = true;
                }
            }
            offset += nl as u64;
            continue;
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
                length: offset.saturating_sub(start),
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

/// Reads independent byte windows from left and right files (clamped to `MAX_HEX_PAGE_BYTES` each).
pub fn read_hex_dual_slice(
    left_path: &Path,
    left_offset: u64,
    left_len: usize,
    right_path: &Path,
    right_offset: u64,
    right_len: usize,
) -> CoreResult<HexDualSlice> {
    validate_path(left_path)?;
    validate_path(right_path)?;
    let ll = left_len.min(MAX_HEX_PAGE_BYTES);
    let rl = right_len.min(MAX_HEX_PAGE_BYTES);
    let (left_size, left_bytes) = if ll == 0 {
        let sz = if left_path.is_file() {
            std::fs::metadata(left_path)?.len()
        } else {
            0
        };
        (sz, Vec::new())
    } else {
        read_slice_at(left_path, left_offset, ll)?
    };
    let (right_size, right_bytes) = if rl == 0 {
        let sz = if right_path.is_file() {
            std::fs::metadata(right_path)?.len()
        } else {
            0
        };
        (sz, Vec::new())
    } else {
        read_slice_at(right_path, right_offset, rl)?
    };
    Ok(HexDualSlice {
        left_offset,
        right_offset,
        left_size,
        right_size,
        left_bytes,
        right_bytes,
    })
}

pub(crate) fn read_slice_at(path: &Path, offset: u64, len: usize) -> CoreResult<(u64, Vec<u8>)> {
    if !path.is_file() {
        return Ok((0, Vec::new()));
    }
    let mut f = File::open(path)?;
    let total = f.metadata()?.len();
    if offset >= total || len == 0 {
        return Ok((total, Vec::new()));
    }
    f.seek(SeekFrom::Start(offset))?;
    let to_read = (total - offset).min(len as u64) as usize;
    let mut buf = vec![0u8; to_read];
    let n = read_up_to(&mut f, &mut buf)?;
    buf.truncate(n);
    Ok((total, buf))
}

/// Searches for a raw byte pattern starting at `start_offset`.
pub fn find_hex_pattern(path: &Path, pattern: &[u8], start_offset: u64) -> CoreResult<Option<u64>> {
    validate_path(path)?;
    if pattern.is_empty() {
        return Ok(None);
    }
    const MAX_PATTERN_BYTES: usize = 1024 * 1024;
    if pattern.len() > MAX_PATTERN_BYTES {
        return Err(CoreError::InvalidInput(format!(
            "搜索字节模式不能超过 {MAX_PATTERN_BYTES} 字节"
        )));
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

    let plen = pattern.len();
    // Precompute KMP prefix table once for guaranteed O(N + M) byte pattern search even on
    // repetitive inputs (e.g. 0x00 runs with a long pattern up to MAX_PATTERN_BYTES).
    let lps: Vec<usize> = if plen > 1 {
        let mut tbl = vec![0usize; plen];
        let mut len = 0usize;
        let mut idx = 1usize;
        while idx < plen {
            if pattern[idx] == pattern[len] {
                len += 1;
                tbl[idx] = len;
                idx += 1;
            } else if len > 0 {
                len = tbl[len - 1];
            } else {
                tbl[idx] = 0;
                idx += 1;
            }
        }
        tbl
    } else {
        Vec::new()
    };

    let chunk = (256 * 1024).max(plen);
    let overlap = plen.saturating_sub(1);
    let mut buf = vec![0u8; chunk + overlap];
    let mut carried = 0usize;
    let mut file_pos = start_offset;

    loop {
        let n = read_up_to(&mut f, &mut buf[carried..carried + chunk])?;
        if n == 0 {
            break;
        }
        let valid = carried + n;
        let hay = &buf[..valid];
        if plen == 1 {
            if let Some(pos) = hay.iter().position(|&b| b == pattern[0]) {
                return Ok(Some(file_pos - carried as u64 + pos as u64));
            }
        } else {
            let mut i = 0usize;
            let mut j = 0usize;
            while i < valid {
                if hay[i] == pattern[j] {
                    i += 1;
                    j += 1;
                    if j == plen {
                        let pos = i - plen;
                        return Ok(Some(file_pos - carried as u64 + pos as u64));
                    }
                } else if j > 0 {
                    j = lps[j - 1];
                } else {
                    i += 1;
                }
            }
        }
        file_pos += n as u64;
        if overlap > 0 {
            let keep = valid.min(overlap);
            buf.copy_within(valid - keep..valid, 0);
            carried = keep;
        } else {
            carried = 0;
        }
    }
    Ok(None)
}

/// Applies surgical byte patches to an existing binary file (extending up to 16 MB past EOF if needed).
/// Snapshots overwritten ranges beforehand and rolls back best-effort if any write or `sync_data` fails.
pub fn patch_hex_file(path: &Path, patches: &[HexBytePatch]) -> CoreResult<u64> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    if patches.is_empty() {
        return Ok(std::fs::metadata(path)?.len());
    }
    let mut f = OpenOptions::new().read(true).write(true).open(path)?;
    let current_len = f.metadata()?.len();
    const MAX_PATCH_EXTEND_BYTES: u64 = 16 * 1024 * 1024;
    let max_allowed = current_len.saturating_add(MAX_PATCH_EXTEND_BYTES);
    for p in patches {
        if p.offset > max_allowed {
            return Err(CoreError::InvalidInput(format!(
                "补丁偏移 0x{:X} 超出文件末尾允许范围 (offset exceeds file length + 16 MB)",
                p.offset
            )));
        }
    }
    // Coalesce contiguous byte patches (last write wins on duplicate offset) to minimize syscalls.
    let mut by_offset: std::collections::BTreeMap<u64, u8> = std::collections::BTreeMap::new();
    for p in patches {
        by_offset.insert(p.offset, p.value);
    }
    let mut runs: Vec<(u64, Vec<u8>)> = Vec::new();
    for (off, val) in by_offset {
        if let Some((start, buf)) = runs.last_mut() {
            if *start + buf.len() as u64 == off {
                buf.push(val);
                continue;
            }
        }
        runs.push((off, vec![val]));
    }

    // Snapshot original bytes for every run overlapping `[0, current_len)` before modifying disk.
    let mut snapshots: Vec<(u64, Vec<u8>)> = Vec::with_capacity(runs.len());
    for (start, data) in &runs {
        if *start < current_len {
            let orig_len = (current_len - *start).min(data.len() as u64) as usize;
            let mut orig_buf = vec![0u8; orig_len];
            f.seek(SeekFrom::Start(*start))?;
            let got = read_up_to(&mut f, &mut orig_buf)?;
            orig_buf.truncate(got);
            snapshots.push((*start, orig_buf));
        }
    }

    let apply_res: std::io::Result<()> = (|| {
        for (start, data) in &runs {
            f.seek(SeekFrom::Start(*start))?;
            f.write_all(data)?;
        }
        f.sync_data()?;
        Ok(())
    })();

    if let Err(err) = apply_res {
        for (start, orig) in &snapshots {
            if f.seek(SeekFrom::Start(*start)).is_ok() {
                let _ = f.write_all(orig);
            }
        }
        let _ = f.set_len(current_len);
        let _ = f.sync_data();
        return Err(err.into());
    }

    Ok(f.metadata()?.len())
}

/// Applies an ordered list of [`HexEditOp`] edits (`Replace`, `Insert`, `Delete`) to a binary
/// file with strict bounds validation, writes the resulting bytes atomically via
/// [`atomic_write_bytes`], and returns updated file size & SHA-256 digest.
pub fn apply_hex_edits(path: &Path, ops: &[HexEditOp]) -> CoreResult<HexEditResult> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_HEX_EDIT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过二进制结构化编辑大小上限 128 MB / Exceeds 128 MB hex edit limit",
            clean_display_path(path)
        )));
    }
    let file = File::open(path)?;
    let mut data = Vec::with_capacity((meta.len() as usize).min(16 * 1024 * 1024));
    file.take(MAX_HEX_EDIT_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut data)?;
    if data.len() as u64 > MAX_HEX_EDIT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过二进制结构化编辑大小上限 128 MB / Exceeds 128 MB hex edit limit",
            clean_display_path(path)
        )));
    }
    let old_size = data.len() as u64;

    for op in ops {
        match op {
            HexEditOp::Replace { offset, bytes } => {
                let off = usize::try_from(*offset).map_err(|_| {
                    CoreError::InvalidInput(format!("替换偏移越界: 0x{offset:X}"))
                })?;
                let end = off.checked_add(bytes.len()).ok_or_else(|| {
                    CoreError::InvalidInput(format!("替换范围溢出: 0x{offset:X}"))
                })?;
                if end > data.len() {
                    return Err(CoreError::InvalidInput(format!(
                        "替换范围 [0x{offset:X}..0x{end:X}) 超出当前文件大小 0x{:X}",
                        data.len()
                    )));
                }
                data[off..end].copy_from_slice(bytes);
            }
            HexEditOp::Insert { offset, bytes } => {
                let off = usize::try_from(*offset).map_err(|_| {
                    CoreError::InvalidInput(format!("插入偏移越界: 0x{offset:X}"))
                })?;
                if off > data.len() {
                    return Err(CoreError::InvalidInput(format!(
                        "插入偏移 0x{offset:X} 超出当前文件大小 0x{:X}",
                        data.len()
                    )));
                }
                let new_len = data.len().checked_add(bytes.len()).ok_or_else(|| {
                    CoreError::FileTooLarge("插入后文件大小溢出 / Inserted file size overflow".into())
                })?;
                if new_len as u64 > MAX_HEX_EDIT_FILE_BYTES {
                    return Err(CoreError::FileTooLarge(
                        "插入后文件体积超过 128 MB 上限 / Resulting file exceeds 128 MB limit".into(),
                    ));
                }
                data.splice(off..off, bytes.iter().copied());
            }
            HexEditOp::Delete { offset, length } => {
                let off = usize::try_from(*offset).map_err(|_| {
                    CoreError::InvalidInput(format!("删除偏移越界: 0x{offset:X}"))
                })?;
                let end = off.checked_add(*length).ok_or_else(|| {
                    CoreError::InvalidInput(format!("删除范围溢出: 0x{offset:X}"))
                })?;
                if end > data.len() {
                    return Err(CoreError::InvalidInput(format!(
                        "删除范围 [0x{offset:X}..0x{end:X}) 超出当前文件大小 0x{:X}",
                        data.len()
                    )));
                }
                data.drain(off..end);
            }
        }
    }

    if !ops.is_empty() {
        atomic_write_bytes(path, &data)?;
    }
    let sha256 = sha256_hex(&data);
    Ok(HexEditResult {
        path: clean_display_path(path),
        old_size,
        new_size: data.len() as u64,
        applied_ops: ops.len(),
        sha256,
    })
}

/// Parses a find/replace pattern string into raw bytes according to [`HexSearchMode`].
///
/// In [`HexSearchMode::Hex`], accepts whitespace/comma/colon/hyphen-separated byte tokens,
/// optional `0x` / `\x` prefixes, or even-length concatenated hex strings (e.g. `"4D 5A 90"` or
/// `"4d5a90"`). Empty input returns `Ok(Vec::new())`.
pub fn parse_hex_pattern_bytes(pattern: &str, mode: HexSearchMode) -> CoreResult<Vec<u8>> {
    let bytes = match mode {
        HexSearchMode::Utf8 => pattern.as_bytes().to_vec(),
        HexSearchMode::Ascii => {
            if !pattern.is_ascii() {
                return Err(CoreError::InvalidInput(
                    "ASCII 模式仅支持 ASCII 字符，非 ASCII 文本请使用 UTF-8 模式 / ASCII mode requires ASCII characters"
                        .into(),
                ));
            }
            pattern.as_bytes().to_vec()
        }
        HexSearchMode::Hex => {
            let trimmed = pattern.trim();
            if trimmed.is_empty() {
                return Ok(Vec::new());
            }
            let normalized = trimmed
                .replace("\\x", " ")
                .replace("\\X", " ");
            let mut out = Vec::new();
            for raw_tok in normalized.split([' ', '\t', '\r', '\n', ',', ';', ':', '-']) {
                if raw_tok.is_empty() {
                    continue;
                }
                let tok = raw_tok
                    .strip_prefix("0x")
                    .or_else(|| raw_tok.strip_prefix("0X"))
                    .unwrap_or(raw_tok);
                if tok.is_empty() || tok.len() % 2 != 0 {
                    return Err(CoreError::InvalidInput(format!(
                        "十六进制字节序列长度必须为偶数 (Invalid hex token: {raw_tok:?})"
                    )));
                }
                let tb = tok.as_bytes();
                let mut i = 0usize;
                while i < tb.len() {
                    let hi = hex_nibble(tb[i]).ok_or_else(|| {
                        CoreError::InvalidInput(format!(
                            "无效的十六进制字符 (Invalid hex token: {raw_tok:?})"
                        ))
                    })?;
                    let lo = hex_nibble(tb[i + 1]).ok_or_else(|| {
                        CoreError::InvalidInput(format!(
                            "无效的十六进制字符 (Invalid hex token: {raw_tok:?})"
                        ))
                    })?;
                    out.push((hi << 4) | lo);
                    i += 2;
                }
            }
            out
        }
    };
    if bytes.len() > MAX_HEX_SEARCH_PATTERN_BYTES {
        return Err(CoreError::InvalidInput(format!(
            "搜索/替换模式不能超过 {MAX_HEX_SEARCH_PATTERN_BYTES} 字节"
        )));
    }
    Ok(bytes)
}

#[inline]
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn find_non_overlapping_kmp(haystack: &[u8], needle: &[u8], limit: usize) -> Vec<usize> {
    let mut hits = Vec::new();
    if needle.is_empty() || limit == 0 || needle.len() > haystack.len() {
        return hits;
    }
    let m = needle.len();
    if m == 1 {
        let target = needle[0];
        for (i, &b) in haystack.iter().enumerate() {
            if b == target {
                hits.push(i);
                if hits.len() >= limit {
                    break;
                }
            }
        }
        return hits;
    }

    let mut lps = vec![0usize; m];
    let mut len = 0usize;
    let mut idx = 1usize;
    while idx < m {
        if needle[idx] == needle[len] {
            len += 1;
            lps[idx] = len;
            idx += 1;
        } else if len > 0 {
            len = lps[len - 1];
        } else {
            lps[idx] = 0;
            idx += 1;
        }
    }

    let mut i = 0usize;
    let mut j = 0usize;
    while i < haystack.len() {
        if haystack[i] == needle[j] {
            i += 1;
            j += 1;
            if j == m {
                hits.push(i - m);
                if hits.len() >= limit {
                    break;
                }
                j = 0; // non-overlapping match
            }
        } else if j > 0 {
            j = lps[j - 1];
        } else {
            i += 1;
        }
    }
    hits
}

/// Finds and replaces a hex byte sequence or ASCII/UTF-8 pattern inside a binary file.
///
/// Supports both same-length fast in-place replacement and unequal-length expansion/shrinking,
/// optional `.bak` backup creation before overwriting, and atomic write-back.
pub fn find_and_replace_hex(
    path: &Path,
    find_pattern: &str,
    replace_pattern: &str,
    mode: HexSearchMode,
    replace_all: bool,
    max_replacements: usize,
    create_bak: bool,
) -> CoreResult<HexReplaceReport> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }

    let find_bytes = parse_hex_pattern_bytes(find_pattern, mode)?;
    if find_bytes.is_empty() {
        return Err(CoreError::InvalidInput(
            "查找模式不能为空 / Find pattern cannot be empty".into(),
        ));
    }
    let replace_bytes = parse_hex_pattern_bytes(replace_pattern, mode)?;

    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_HEX_EDIT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过二进制查找替换大小上限 128 MB / Exceeds 128 MB hex edit limit",
            clean_display_path(path)
        )));
    }
    let file = File::open(path)?;
    let mut data = Vec::with_capacity((meta.len() as usize).min(16 * 1024 * 1024));
    file.take(MAX_HEX_EDIT_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut data)?;
    if data.len() as u64 > MAX_HEX_EDIT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过二进制查找替换大小上限 128 MB / Exceeds 128 MB hex edit limit",
            clean_display_path(path)
        )));
    }
    let old_size = data.len() as u64;

    let effective_limit = if !replace_all {
        1
    } else if max_replacements == 0 {
        DEFAULT_MAX_HEX_REPLACEMENTS
    } else {
        max_replacements.min(HARD_MAX_HEX_REPLACEMENTS)
    };

    let matches = find_non_overlapping_kmp(&data, &find_bytes, effective_limit);
    if matches.is_empty() {
        return Ok(HexReplaceReport {
            replaced_count: 0,
            first_offset: None,
            old_size,
            new_size: old_size,
            sha256: sha256_hex(&data),
        });
    }

    let first_offset = Some(matches[0] as u64);
    let find_len = find_bytes.len();
    let rep_len = replace_bytes.len();
    let count = matches.len();

    let removed_total = (count as u64)
        .checked_mul(find_len as u64)
        .ok_or_else(|| CoreError::FileTooLarge("替换大小计算溢出".into()))?;
    let added_total = (count as u64)
        .checked_mul(rep_len as u64)
        .ok_or_else(|| CoreError::FileTooLarge("替换大小计算溢出".into()))?;
    let expected_new_size = old_size
        .checked_sub(removed_total)
        .and_then(|v| v.checked_add(added_total))
        .ok_or_else(|| CoreError::FileTooLarge("替换后文件大小溢出".into()))?;
    if expected_new_size > MAX_HEX_EDIT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "替换后文件体积超过 128 MB 上限 / Resulting file exceeds 128 MB limit".into(),
        ));
    }

    if create_bak {
        cleardiff_core::create_bak_backup_if_enabled(path, true)?;
    }

    let final_data = if find_len == rep_len {
        for &off in &matches {
            data[off..off + find_len].copy_from_slice(&replace_bytes);
        }
        data
    } else {
        let mut rebuilt = Vec::with_capacity(expected_new_size as usize);
        let mut cursor = 0usize;
        for &off in &matches {
            rebuilt.extend_from_slice(&data[cursor..off]);
            rebuilt.extend_from_slice(&replace_bytes);
            cursor = off + find_len;
        }
        rebuilt.extend_from_slice(&data[cursor..]);
        rebuilt
    };

    atomic_write_bytes(path, &final_data)?;
    let sha256 = sha256_hex(&final_data);
    Ok(HexReplaceReport {
        replaced_count: count,
        first_offset,
        old_size,
        new_size: final_data.len() as u64,
        sha256,
    })
}

fn push_merged_row_interval(intervals: &mut Vec<(u64, u64)>, start: u64, end_incl: u64) {
    if let Some(last) = intervals.last_mut() {
        if start <= last.1.saturating_add(1) {
            if end_incl > last.1 {
                last.1 = end_incl;
            }
            return;
        }
    }
    intervals.push((start, end_incl));
}

fn interval_contains_row(sorted_intervals: &[(u64, u64)], row: u64) -> bool {
    let idx = sorted_intervals.partition_point(|&(s, _)| s <= row);
    idx > 0 && row <= sorted_intervals[idx - 1].1
}

/// Streams both binary files (up to [`MAX_HEX_DIFF_ONLY_SCAN_BYTES`], 64 MiB), collects only rows
/// containing byte differences plus `context_rows` (`0..=8`) before/after each hunk, records
/// collapsed equal-row gaps (`skipped_equal_rows`, `gap_start_offset`) between non-adjacent hunks,
/// and returns the requested page.
pub fn read_hex_diff_only_page(
    left_path: &Path,
    right_path: &Path,
    bytes_per_row: usize,
    context_rows: usize,
    page_index: usize,
    max_rows_per_page: usize,
) -> CoreResult<HexDiffOnlyPage> {
    validate_path(left_path)?;
    validate_path(right_path)?;

    let bpr = if bytes_per_row == 0 {
        16
    } else {
        bytes_per_row.min(64)
    };
    let ctx = context_rows.min(MAX_HEX_DIFF_ONLY_CONTEXT_ROWS) as u64;
    let page_cap = max_rows_per_page.clamp(1, MAX_HEX_DIFF_ONLY_PAGE_ROWS);

    let (mut fl, left_size) = open_opt(left_path)?;
    let (mut fr, right_size) = open_opt(right_path)?;
    let max_size = left_size.max(right_size);
    let scan_limit = max_size.min(MAX_HEX_DIFF_ONLY_SCAN_BYTES);
    let truncated_scan = max_size > MAX_HEX_DIFF_ONLY_SCAN_BYTES;

    let bpr_u64 = bpr as u64;
    let total_scanned_rows = scan_limit.div_ceil(bpr_u64);

    if total_scanned_rows == 0 {
        return Ok(HexDiffOnlyPage {
            bytes_per_row: bpr,
            context_rows: ctx as usize,
            page_index,
            max_rows_per_page: page_cap,
            left_size,
            right_size,
            scanned_bytes: 0,
            truncated_scan,
            total_diff_rows: 0,
            total_visible_rows: 0,
            total_pages: 0,
            trailing_skipped_equal_rows: 0,
            trailing_gap_start_offset: 0,
            rows: Vec::new(),
        });
    }

    // Pass 1: streaming 256 KB chunk scan (chunk size aligned to `bpr`) collecting compact row intervals.
    let chunk_bytes = (256 * 1024 / bpr).max(1) * bpr;
    let mut bl = vec![0u8; chunk_bytes];
    let mut br = vec![0u8; chunk_bytes];

    let mut diff_intervals: Vec<(u64, u64)> = Vec::new();
    let mut vis_intervals: Vec<(u64, u64)> = Vec::new();
    let mut total_diff_rows = 0u64;
    let mut offset = 0u64;

    while offset < scan_limit {
        let want = chunk_bytes.min((scan_limit - offset) as usize);
        let nl = match fl.as_mut() {
            Some(f) => read_up_to(f, &mut bl[..want])?,
            None => 0,
        };
        let nr = match fr.as_mut() {
            Some(f) => read_up_to(f, &mut br[..want])?,
            None => 0,
        };
        let chunk_max = nl.max(nr);
        if chunk_max == 0 {
            break;
        }
        // SIMD fast-path when full aligned blocks are identical.
        if nl == nr && bl[..nl] == br[..nr] {
            offset += nl as u64;
            continue;
        }
        let rows_in_chunk = chunk_max.div_ceil(bpr);
        let base_row = offset / bpr_u64;
        for r_rel in 0..rows_in_chunk {
            let s = r_rel * bpr;
            let l_end = (s + bpr).min(nl);
            let r_end = (s + bpr).min(nr);
            let l_slice = if s < nl { &bl[s..l_end] } else { &[] };
            let r_slice = if s < nr { &br[s..r_end] } else { &[] };
            if l_slice != r_slice {
                let row_idx = base_row + r_rel as u64;
                total_diff_rows += 1;
                push_merged_row_interval(&mut diff_intervals, row_idx, row_idx);
                let vis_s = row_idx.saturating_sub(ctx);
                let vis_e = row_idx.saturating_add(ctx).min(total_scanned_rows - 1);
                push_merged_row_interval(&mut vis_intervals, vis_s, vis_e);
            }
        }
        offset += chunk_max as u64;
    }

    let total_visible_rows: u64 = vis_intervals.iter().map(|&(s, e)| e - s + 1).sum();
    let total_pages = if total_visible_rows == 0 {
        0
    } else {
        (total_visible_rows as usize).div_ceil(page_cap)
    };

    let (trailing_skipped_equal_rows, trailing_gap_start_offset) = match vis_intervals.last() {
        Some(&(_, last_e)) if last_e + 1 < total_scanned_rows => {
            (total_scanned_rows - (last_e + 1), (last_e + 1) * bpr_u64)
        }
        Some(_) => (0, 0),
        None => (total_scanned_rows, 0),
    };

    // Pass 2: materialize ONLY the rows belonging to `page_index` using coalesced interval reads.
    let page_start_vis = (page_index as u64).saturating_mul(page_cap as u64);
    let page_end_vis = page_start_vis.saturating_add(page_cap as u64);
    let mut rows = Vec::new();

    if page_start_vis < total_visible_rows {
        rows.reserve(page_cap.min((total_visible_rows - page_start_vis) as usize));
        let mut vis_cursor = 0u64;
        let mut prev_end_excl = 0u64;
        let mut l_win = Vec::new();
        let mut r_win = Vec::new();

        for &(s, e) in &vis_intervals {
            let iv_len = e - s + 1;
            let iv_vis_start = vis_cursor;
            let iv_vis_end = vis_cursor + iv_len;
            vis_cursor = iv_vis_end;

            if iv_vis_end <= page_start_vis {
                prev_end_excl = e + 1;
                continue;
            }
            if iv_vis_start >= page_end_vis {
                break;
            }

            let take_from_offset = page_start_vis.saturating_sub(iv_vis_start);
            let take_to_offset = page_end_vis.min(iv_vis_end) - iv_vis_start;
            let first_row = s + take_from_offset;
            let last_row_excl = s + take_to_offset;
            let row_span = (last_row_excl - first_row) as usize;

            let byte_start = first_row * bpr_u64;
            let byte_len = row_span.saturating_mul(bpr);
            let _ = read_block_into(&mut fl, left_size.min(scan_limit), byte_start, byte_len, &mut l_win)?;
            let _ = read_block_into(&mut fr, right_size.min(scan_limit), byte_start, byte_len, &mut r_win)?;

            for k in 0..row_span {
                let row_idx = first_row + k as u64;
                let rel = k * bpr;
                let left_bytes = if rel < l_win.len() {
                    l_win[rel..(rel + bpr).min(l_win.len())].to_vec()
                } else {
                    Vec::new()
                };
                let right_bytes = if rel < r_win.len() {
                    r_win[rel..(rel + bpr).min(r_win.len())].to_vec()
                } else {
                    Vec::new()
                };
                let (skipped_equal_rows, gap_start_offset) =
                    if row_idx == s && s > prev_end_excl {
                        (s - prev_end_excl, prev_end_excl * bpr_u64)
                    } else {
                        (0, 0)
                    };
                rows.push(HexDiffOnlyRow {
                    offset: row_idx * bpr_u64,
                    left_bytes,
                    right_bytes,
                    has_diff: interval_contains_row(&diff_intervals, row_idx),
                    skipped_equal_rows,
                    gap_start_offset,
                });
            }
            prev_end_excl = e + 1;
        }
    }

    Ok(HexDiffOnlyPage {
        bytes_per_row: bpr,
        context_rows: ctx as usize,
        page_index,
        max_rows_per_page: page_cap,
        left_size,
        right_size,
        scanned_bytes: scan_limit,
        truncated_scan,
        total_diff_rows,
        total_visible_rows,
        total_pages,
        trailing_skipped_equal_rows,
        trailing_gap_start_offset,
        rows,
    })
}

// ---------------------------------------------------------------------------
// Binary Structure Templates Parser (PE / ELF / Mach-O / PNG / ZIP / PDF / Protobuf)
// ---------------------------------------------------------------------------

pub(crate) fn read_u16_le(d: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = d.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(b))
}

pub(crate) fn read_u16_be(d: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = d.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_be_bytes(b))
}

pub(crate) fn read_u32_le(d: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = d.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

pub(crate) fn read_u32_be(d: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = d.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(b))
}

fn read_u64_le(d: &[u8], off: usize) -> Option<u64> {
    let b: [u8; 8] = d.get(off..off + 8)?.try_into().ok()?;
    Some(u64::from_le_bytes(b))
}

pub(crate) fn read_u64_be(d: &[u8], off: usize) -> Option<u64> {
    let b: [u8; 8] = d.get(off..off + 8)?.try_into().ok()?;
    Some(u64::from_be_bytes(b))
}

pub(crate) fn read_u16_endian(d: &[u8], off: usize, big_endian: bool) -> Option<u16> {
    if big_endian {
        read_u16_be(d, off)
    } else {
        read_u16_le(d, off)
    }
}

pub(crate) fn read_u32_endian(d: &[u8], off: usize, big_endian: bool) -> Option<u32> {
    if big_endian {
        read_u32_be(d, off)
    } else {
        read_u32_le(d, off)
    }
}

fn read_u64_endian(d: &[u8], off: usize, big_endian: bool) -> Option<u64> {
    if big_endian {
        read_u64_be(d, off)
    } else {
        read_u64_le(d, off)
    }
}

pub(crate) fn field_node(
    name: impl Into<String>,
    offset: u64,
    length: u64,
    value_display: impl Into<String>,
    field_type: impl Into<String>,
    children: Vec<BinaryFieldNode>,
) -> BinaryFieldNode {
    BinaryFieldNode {
        name: name.into(),
        offset,
        length,
        value_display: value_display.into(),
        field_type: field_type.into(),
        children,
    }
}

pub(crate) fn format_hex_preview(bytes: &[u8], max_bytes: usize) -> String {
    use std::fmt::Write as _;
    let shown = bytes.len().min(max_bytes);
    let mut out = String::with_capacity(shown * 3 + 4);
    for (i, &b) in bytes[..shown].iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{b:02X}");
    }
    if bytes.len() > shown {
        out.push_str(" ...");
    }
    out
}

fn parse_pe_structure(data: &[u8]) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    if data.len() < 64 || &data[0..2] != b"MZ" {
        return None;
    }
    let e_lfanew = read_u32_le(data, 0x3C)? as usize;
    if e_lfanew.checked_add(24)? > data.len() || &data[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return None;
    }

    let dos_node = field_node(
        "DOS Header",
        0,
        64,
        format!("MZ (e_lfanew=0x{e_lfanew:X})"),
        "struct",
        vec![
            field_node("e_magic", 0, 2, "MZ (0x5A4D)", "char[2]", Vec::new()),
            field_node(
                "e_lfanew",
                0x3C,
                4,
                format!("0x{e_lfanew:08X}"),
                "u32",
                Vec::new(),
            ),
        ],
    );

    let pe_sig = field_node(
        "PE Signature",
        e_lfanew as u64,
        4,
        "PE\\0\\0",
        "bytes[4]",
        Vec::new(),
    );

    let coff_off = e_lfanew + 4;
    let machine = read_u16_le(data, coff_off)?;
    let num_sections = read_u16_le(data, coff_off + 2)?;
    let timestamp = read_u32_le(data, coff_off + 4)?;
    let size_of_opt = read_u16_le(data, coff_off + 16)?;
    let characteristics = read_u16_le(data, coff_off + 18)?;

    let machine_name = match machine {
        0x014C => "x86 (I386)",
        0x8664 => "x86_64 (AMD64)",
        0xAA64 => "ARM64",
        0x01C0 => "ARM",
        0x01C4 => "ARMNT",
        0x5064 => "RISC-V 64",
        _ => "Unknown",
    };

    let coff_node = field_node(
        "COFF File Header",
        coff_off as u64,
        20,
        format!("{machine_name}, {num_sections} section(s)"),
        "struct",
        vec![
            field_node(
                "Machine",
                coff_off as u64,
                2,
                format!("{machine_name} (0x{machine:04X})"),
                "u16",
                Vec::new(),
            ),
            field_node(
                "NumberOfSections",
                (coff_off + 2) as u64,
                2,
                num_sections.to_string(),
                "u16",
                Vec::new(),
            ),
            field_node(
                "TimeDateStamp",
                (coff_off + 4) as u64,
                4,
                format!("0x{timestamp:08X}"),
                "u32",
                Vec::new(),
            ),
            field_node(
                "SizeOfOptionalHeader",
                (coff_off + 16) as u64,
                2,
                format!("{size_of_opt} B"),
                "u16",
                Vec::new(),
            ),
            field_node(
                "Characteristics",
                (coff_off + 18) as u64,
                2,
                format!("0x{characteristics:04X}"),
                "u16",
                Vec::new(),
            ),
        ],
    );

    let mut nodes = vec![dos_node, pe_sig, coff_node];

    let opt_off = coff_off + 20;
    let opt_len = usize::from(size_of_opt);
    let mut format_label = "PE (Portable Executable)";
    if opt_len >= 24 && opt_off + opt_len <= data.len() {
        let opt_magic = read_u16_le(data, opt_off)?;
        let is_pe32_plus = opt_magic == 0x020B;
        let magic_label = match opt_magic {
            0x010B => {
                format_label = "PE32 (Portable Executable)";
                "PE32 (0x010B)"
            }
            0x020B => {
                format_label = "PE32+ (64-bit Portable Executable)";
                "PE32+ (0x020B)"
            }
            _ => "Unknown",
        };
        let entry_rva = read_u32_le(data, opt_off + 16).unwrap_or(0);
        let mut opt_children = vec![
            field_node(
                "Magic",
                opt_off as u64,
                2,
                magic_label,
                "u16",
                Vec::new(),
            ),
            field_node(
                "AddressOfEntryPoint",
                (opt_off + 16) as u64,
                4,
                format!("0x{entry_rva:08X}"),
                "u32",
                Vec::new(),
            ),
        ];
        if is_pe32_plus && opt_len >= 32 {
            let img_base = read_u64_le(data, opt_off + 24).unwrap_or(0);
            opt_children.push(field_node(
                "ImageBase",
                (opt_off + 24) as u64,
                8,
                format!("0x{img_base:016X}"),
                "u64",
                Vec::new(),
            ));
        } else if !is_pe32_plus && opt_len >= 32 {
            let img_base = read_u32_le(data, opt_off + 28).unwrap_or(0);
            opt_children.push(field_node(
                "ImageBase",
                (opt_off + 28) as u64,
                4,
                format!("0x{img_base:08X}"),
                "u32",
                Vec::new(),
            ));
        }
        if opt_len >= 70 {
            let subsystem = read_u16_le(data, opt_off + 68).unwrap_or(0);
            let sub_name = match subsystem {
                1 => "Native",
                2 => "Windows GUI",
                3 => "Windows CUI",
                10 => "EFI Application",
                _ => "Other",
            };
            opt_children.push(field_node(
                "Subsystem",
                (opt_off + 68) as u64,
                2,
                format!("{sub_name} ({subsystem})"),
                "u16",
                Vec::new(),
            ));
        }
        nodes.push(field_node(
            "Optional Header",
            opt_off as u64,
            opt_len as u64,
            magic_label,
            "struct",
            opt_children,
        ));
    }

    let sec_off = opt_off + opt_len;
    let sec_count = usize::from(num_sections).min(96);
    let mut sec_children = Vec::new();
    for s in 0..sec_count {
        let entry_off = sec_off + s * 40;
        if entry_off + 40 > data.len() {
            break;
        }
        let raw_name = &data[entry_off..entry_off + 8];
        let end_nul = raw_name.iter().position(|&b| b == 0).unwrap_or(8);
        let name = String::from_utf8_lossy(&raw_name[..end_nul]).into_owned();
        let vsize = read_u32_le(data, entry_off + 8).unwrap_or(0);
        let vaddr = read_u32_le(data, entry_off + 12).unwrap_or(0);
        let raw_sz = read_u32_le(data, entry_off + 16).unwrap_or(0);
        let raw_ptr = read_u32_le(data, entry_off + 20).unwrap_or(0);
        let sec_chars = read_u32_le(data, entry_off + 36).unwrap_or(0);
        sec_children.push(field_node(
            if name.is_empty() {
                format!("Section #{s}")
            } else {
                name
            },
            entry_off as u64,
            40,
            format!("VA=0x{vaddr:X}, RawSize={raw_sz} B"),
            "section",
            vec![
                field_node(
                    "VirtualSize",
                    (entry_off + 8) as u64,
                    4,
                    format!("0x{vsize:08X}"),
                    "u32",
                    Vec::new(),
                ),
                field_node(
                    "VirtualAddress",
                    (entry_off + 12) as u64,
                    4,
                    format!("0x{vaddr:08X}"),
                    "u32",
                    Vec::new(),
                ),
                field_node(
                    "SizeOfRawData",
                    (entry_off + 16) as u64,
                    4,
                    format!("{raw_sz} B"),
                    "u32",
                    Vec::new(),
                ),
                field_node(
                    "PointerToRawData",
                    (entry_off + 20) as u64,
                    4,
                    format!("0x{raw_ptr:08X}"),
                    "u32",
                    Vec::new(),
                ),
                field_node(
                    "Characteristics",
                    (entry_off + 36) as u64,
                    4,
                    format!("0x{sec_chars:08X}"),
                    "u32",
                    Vec::new(),
                ),
            ],
        ));
    }
    if !sec_children.is_empty() {
        let total_sec_bytes = (sec_children.len() * 40) as u64;
        let count_disp = format!("{} section(s)", sec_children.len());
        nodes.push(field_node(
            "Section Table",
            sec_off as u64,
            total_sec_bytes,
            count_disp,
            "array",
            sec_children,
        ));
    }

    Some((format_label, nodes))
}

fn parse_elf_structure(data: &[u8]) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    if data.len() < 52 || &data[0..4] != b"\x7FELF" {
        return None;
    }
    let class = data[4];
    let endian = data[5];
    let version = data[6];
    let osabi = data[7];
    let is_64 = match class {
        1 => false,
        2 => true,
        _ => return None,
    };
    let big_endian = match endian {
        1 => false,
        2 => true,
        _ => return None,
    };
    let hdr_len = if is_64 { 64 } else { 52 };
    if data.len() < hdr_len {
        return None;
    }

    let e_type = read_u16_endian(data, 16, big_endian)?;
    let e_machine = read_u16_endian(data, 18, big_endian)?;
    let (e_entry, e_phoff, e_shoff, e_phentsize, e_phnum, e_shentsize, e_shnum, e_shstrndx) =
        if is_64 {
            (
                read_u64_endian(data, 24, big_endian)?,
                read_u64_endian(data, 32, big_endian)?,
                read_u64_endian(data, 40, big_endian)?,
                read_u16_endian(data, 54, big_endian)?,
                read_u16_endian(data, 56, big_endian)?,
                read_u16_endian(data, 58, big_endian)?,
                read_u16_endian(data, 60, big_endian)?,
                read_u16_endian(data, 62, big_endian)?,
            )
        } else {
            (
                u64::from(read_u32_endian(data, 24, big_endian)?),
                u64::from(read_u32_endian(data, 28, big_endian)?),
                u64::from(read_u32_endian(data, 32, big_endian)?),
                read_u16_endian(data, 42, big_endian)?,
                read_u16_endian(data, 44, big_endian)?,
                read_u16_endian(data, 46, big_endian)?,
                read_u16_endian(data, 48, big_endian)?,
                read_u16_endian(data, 50, big_endian)?,
            )
        };

    let type_name = match e_type {
        1 => "Relocatable (ET_REL)",
        2 => "Executable (ET_EXEC)",
        3 => "Shared Object / PIE (ET_DYN)",
        4 => "Core Dump (ET_CORE)",
        _ => "Other",
    };
    let arch_name = match e_machine {
        0x03 => "x86",
        0x28 => "ARM",
        0x3E => "x86_64",
        0xB7 => "AArch64",
        0xF3 => "RISC-V",
        _ => "Unknown",
    };

    let ident_node = field_node(
        "ELF Identification (e_ident)",
        0,
        16,
        format!(
            "{} {}",
            if is_64 { "ELF64" } else { "ELF32" },
            if big_endian { "Big-Endian" } else { "Little-Endian" }
        ),
        "struct",
        vec![
            field_node("Magic", 0, 4, "7F 45 4C 46 (\\x7FELF)", "bytes[4]", Vec::new()),
            field_node(
                "Class",
                4,
                1,
                if is_64 { "64-bit (2)" } else { "32-bit (1)" },
                "u8",
                Vec::new(),
            ),
            field_node(
                "Data",
                5,
                1,
                if big_endian {
                    "Big-Endian (2)"
                } else {
                    "Little-Endian (1)"
                },
                "u8",
                Vec::new(),
            ),
            field_node("Version", 6, 1, version.to_string(), "u8", Vec::new()),
            field_node("OS/ABI", 7, 1, format!("0x{osabi:02X}"), "u8", Vec::new()),
        ],
    );

    let header_node = field_node(
        "ELF Header",
        0,
        hdr_len as u64,
        format!("{type_name}, {arch_name}"),
        "struct",
        vec![
            field_node("e_type", 16, 2, type_name, "u16", Vec::new()),
            field_node(
                "e_machine",
                18,
                2,
                format!("{arch_name} (0x{e_machine:04X})"),
                "u16",
                Vec::new(),
            ),
            field_node(
                "e_entry",
                24,
                if is_64 { 8 } else { 4 },
                format!("0x{e_entry:X}"),
                if is_64 { "u64" } else { "u32" },
                Vec::new(),
            ),
            field_node(
                "e_phoff",
                if is_64 { 32 } else { 28 },
                if is_64 { 8 } else { 4 },
                format!("0x{e_phoff:X} ({e_phnum} entries)"),
                if is_64 { "u64" } else { "u32" },
                Vec::new(),
            ),
            field_node(
                "e_shoff",
                if is_64 { 40 } else { 32 },
                if is_64 { 8 } else { 4 },
                format!("0x{e_shoff:X} ({e_shnum} entries)"),
                if is_64 { "u64" } else { "u32" },
                Vec::new(),
            ),
        ],
    );

    let mut nodes = vec![ident_node, header_node];

    // Program Headers
    let ph_ent = usize::from(e_phentsize);
    let min_ph = if is_64 { 56 } else { 32 };
    if e_phoff > 0 && ph_ent >= min_ph && e_phnum > 0 {
        if let Ok(ph_base) = usize::try_from(e_phoff) {
            let mut ph_children = Vec::new();
            for i in 0..usize::from(e_phnum).min(64) {
                let Some(off) = ph_base.checked_add(i.saturating_mul(ph_ent)) else {
                    break;
                };
                if off + min_ph > data.len() {
                    break;
                }
                let p_type = read_u32_endian(data, off, big_endian).unwrap_or(0);
                let p_type_name = match p_type {
                    0 => "PT_NULL",
                    1 => "PT_LOAD",
                    2 => "PT_DYNAMIC",
                    3 => "PT_INTERP",
                    4 => "PT_NOTE",
                    6 => "PT_PHDR",
                    7 => "PT_TLS",
                    0x6474_E551 => "PT_GNU_STACK",
                    0x6474_E552 => "PT_GNU_RELRO",
                    _ => "PT_OTHER",
                };
                let (p_offset, p_vaddr, p_filesz) = if is_64 {
                    (
                        read_u64_endian(data, off + 8, big_endian).unwrap_or(0),
                        read_u64_endian(data, off + 16, big_endian).unwrap_or(0),
                        read_u64_endian(data, off + 32, big_endian).unwrap_or(0),
                    )
                } else {
                    (
                        u64::from(read_u32_endian(data, off + 4, big_endian).unwrap_or(0)),
                        u64::from(read_u32_endian(data, off + 8, big_endian).unwrap_or(0)),
                        u64::from(read_u32_endian(data, off + 16, big_endian).unwrap_or(0)),
                    )
                };
                ph_children.push(field_node(
                    format!("PHDR #{i} ({p_type_name})"),
                    off as u64,
                    ph_ent as u64,
                    format!("Off=0x{p_offset:X}, VAddr=0x{p_vaddr:X}, FileSz={p_filesz} B"),
                    "program_header",
                    Vec::new(),
                ));
            }
            if !ph_children.is_empty() {
                let total = (ph_children.len() * ph_ent) as u64;
                let disp = format!("{} header(s)", ph_children.len());
                nodes.push(field_node("Program Headers", e_phoff, total, disp, "array", ph_children));
            }
        }
    }

    // Section Headers (resolving names from `.shstrtab` when resident in buffer)
    let sh_ent = usize::from(e_shentsize);
    let min_sh = if is_64 { 64 } else { 40 };
    if e_shoff > 0 && sh_ent >= min_sh && e_shnum > 0 {
        if let Ok(sh_base) = usize::try_from(e_shoff) {
            let shstrtab: Option<&[u8]> = if e_shstrndx < e_shnum {
                sh_base
                    .checked_add(usize::from(e_shstrndx).saturating_mul(sh_ent))
                    .filter(|&o| o + min_sh <= data.len())
                    .and_then(|o| {
                        let (str_off, str_sz) = if is_64 {
                            (
                                usize::try_from(read_u64_endian(data, o + 24, big_endian)?).ok()?,
                                usize::try_from(read_u64_endian(data, o + 32, big_endian)?).ok()?,
                            )
                        } else {
                            (
                                read_u32_endian(data, o + 16, big_endian)? as usize,
                                read_u32_endian(data, o + 20, big_endian)? as usize,
                            )
                        };
                        data.get(str_off..str_off.checked_add(str_sz)?)
                    })
            } else {
                None
            };

            let mut sh_children = Vec::new();
            for i in 0..usize::from(e_shnum).min(64) {
                let Some(off) = sh_base.checked_add(i.saturating_mul(sh_ent)) else {
                    break;
                };
                if off + min_sh > data.len() {
                    break;
                }
                let sh_name_off = read_u32_endian(data, off, big_endian).unwrap_or(0) as usize;
                let sh_type = read_u32_endian(data, off + 4, big_endian).unwrap_or(0);
                let (sh_offset, sh_size) = if is_64 {
                    (
                        read_u64_endian(data, off + 24, big_endian).unwrap_or(0),
                        read_u64_endian(data, off + 32, big_endian).unwrap_or(0),
                    )
                } else {
                    (
                        u64::from(read_u32_endian(data, off + 16, big_endian).unwrap_or(0)),
                        u64::from(read_u32_endian(data, off + 20, big_endian).unwrap_or(0)),
                    )
                };
                let sec_name = shstrtab
                    .and_then(|tbl| tbl.get(sh_name_off..))
                    .map(|slice| {
                        let nul = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
                        String::from_utf8_lossy(&slice[..nul]).into_owned()
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("Section #{i}"));
                sh_children.push(field_node(
                    sec_name,
                    off as u64,
                    sh_ent as u64,
                    format!("Type={sh_type}, Off=0x{sh_offset:X}, Size={sh_size} B"),
                    "section_header",
                    Vec::new(),
                ));
            }
            if !sh_children.is_empty() {
                let total = (sh_children.len() * sh_ent) as u64;
                let disp = format!("{} section(s)", sh_children.len());
                nodes.push(field_node("Section Headers", e_shoff, total, disp, "array", sh_children));
            }
        }
    }

    let label = if is_64 {
        "ELF64 (Executable and Linkable Format)"
    } else {
        "ELF32 (Executable and Linkable Format)"
    };
    Some((label, nodes))
}

fn macho_cpu_name(cputype: u32) -> &'static str {
    match cputype {
        0x0000_0007 => "x86",
        0x0100_0007 => "x86_64",
        0x0000_000C => "ARM",
        0x0100_000C => "ARM64",
        0x0000_0012 => "PowerPC",
        0x0100_0012 => "PowerPC64",
        _ => "Unknown",
    }
}

fn parse_macho_structure(data: &[u8]) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    if data.len() < 8 {
        return None;
    }
    let magic_be = read_u32_be(data, 0)?;
    // Universal / Fat Mach-O (`0xCAFEBABE`): guard against Java `.class` files (major version >= 45).
    if magic_be == 0xCAFE_BABE {
        let nfat_arch = read_u32_be(data, 4)?;
        if nfat_arch == 0 || nfat_arch > 32 || data.len() < 8 + (nfat_arch as usize) * 20 {
            return None;
        }
        let mut arch_nodes = Vec::new();
        for i in 0..(nfat_arch as usize) {
            let off = 8 + i * 20;
            let cputype = read_u32_be(data, off)?;
            let slice_off = read_u32_be(data, off + 8)?;
            let slice_sz = read_u32_be(data, off + 12)?;
            arch_nodes.push(field_node(
                format!("Arch #{i} ({})", macho_cpu_name(cputype)),
                off as u64,
                20,
                format!("Offset=0x{slice_off:X}, Size={slice_sz} B"),
                "fat_arch",
                Vec::new(),
            ));
        }
        let header = field_node(
            "Fat Header",
            0,
            8,
            format!("0xCAFEBABE ({nfat_arch} architecture(s))"),
            "struct",
            vec![
                field_node("magic", 0, 4, "0xCAFEBABE", "u32", Vec::new()),
                field_node("nfat_arch", 4, 4, nfat_arch.to_string(), "u32", Vec::new()),
            ],
        );
        return Some((
            "Mach-O Universal (Fat Binary)",
            vec![
                header,
                field_node(
                    "Fat Architectures",
                    8,
                    (arch_nodes.len() * 20) as u64,
                    format!("{nfat_arch} slice(s)"),
                    "array",
                    arch_nodes,
                ),
            ],
        ));
    }

    let (is_64, big_endian) = match magic_be {
        0xFEED_FACE => (false, true),
        0xCEFA_EDFE => (false, false),
        0xFEED_FACF => (true, true),
        0xCFFA_EDFE => (true, false),
        _ => return None,
    };
    let hdr_len = if is_64 { 32 } else { 28 };
    if data.len() < hdr_len {
        return None;
    }
    let cputype = read_u32_endian(data, 4, big_endian)?;
    let cpusubtype = read_u32_endian(data, 8, big_endian)?;
    let filetype = read_u32_endian(data, 12, big_endian)?;
    let ncmds = read_u32_endian(data, 16, big_endian)?;
    let sizeofcmds = read_u32_endian(data, 20, big_endian)?;
    let flags = read_u32_endian(data, 24, big_endian)?;

    let cpu_label = macho_cpu_name(cputype);
    let ft_label = match filetype {
        1 => "MH_OBJECT",
        2 => "MH_EXECUTE",
        6 => "MH_DYLIB",
        7 => "MH_DYLINKER",
        8 => "MH_BUNDLE",
        _ => "MH_OTHER",
    };

    let header_node = field_node(
        "Mach-O Header",
        0,
        hdr_len as u64,
        format!("{cpu_label}, {ft_label}, {ncmds} load cmd(s)"),
        "struct",
        vec![
            field_node("magic", 0, 4, format!("0x{magic_be:08X}"), "u32", Vec::new()),
            field_node(
                "cputype",
                4,
                4,
                format!("{cpu_label} (0x{cputype:08X})"),
                "u32",
                Vec::new(),
            ),
            field_node(
                "cpusubtype",
                8,
                4,
                format!("0x{cpusubtype:08X}"),
                "u32",
                Vec::new(),
            ),
            field_node(
                "filetype",
                12,
                4,
                format!("{ft_label} ({filetype})"),
                "u32",
                Vec::new(),
            ),
            field_node("ncmds", 16, 4, ncmds.to_string(), "u32", Vec::new()),
            field_node(
                "sizeofcmds",
                20,
                4,
                format!("{sizeofcmds} B"),
                "u32",
                Vec::new(),
            ),
            field_node("flags", 24, 4, format!("0x{flags:08X}"), "u32", Vec::new()),
        ],
    );

    let mut lc_children = Vec::new();
    let mut pos = hdr_len;
    let lc_limit = hdr_len.saturating_add(sizeofcmds as usize).min(data.len());
    for i in 0..(ncmds as usize).min(64) {
        if pos + 8 > lc_limit {
            break;
        }
        let cmd = read_u32_endian(data, pos, big_endian).unwrap_or(0);
        let cmdsize = read_u32_endian(data, pos + 4, big_endian).unwrap_or(0) as usize;
        if cmdsize < 8 || pos + cmdsize > data.len() {
            break;
        }
        let cmd_name = match cmd {
            0x01 => "LC_SEGMENT",
            0x02 => "LC_SYMTAB",
            0x0B => "LC_DYSYMTAB",
            0x0C => "LC_LOAD_DYLIB",
            0x0D => "LC_ID_DYLIB",
            0x0E => "LC_LOAD_DYLINKER",
            0x19 => "LC_SEGMENT_64",
            0x1B => "LC_UUID",
            0x1D => "LC_CODE_SIGNATURE",
            0x8000_0028 => "LC_MAIN",
            0x32 => "LC_BUILD_VERSION",
            _ => "LC_OTHER",
        };
        let extra = if (cmd == 0x01 || cmd == 0x19) && cmdsize >= 24 {
            let seg_raw = &data[pos + 8..pos + 24];
            let nul = seg_raw.iter().position(|&b| b == 0).unwrap_or(16);
            let seg = String::from_utf8_lossy(&seg_raw[..nul]);
            format!(" {seg}")
        } else {
            String::new()
        };
        lc_children.push(field_node(
            format!("Cmd #{i} {cmd_name}{extra}"),
            pos as u64,
            cmdsize as u64,
            format!("cmd=0x{cmd:X}, size={cmdsize} B"),
            "load_command",
            Vec::new(),
        ));
        pos += cmdsize;
    }

    let mut nodes = vec![header_node];
    if !lc_children.is_empty() {
        let disp = format!("{} command(s)", lc_children.len());
        nodes.push(field_node(
            "Load Commands",
            hdr_len as u64,
            u64::from(sizeofcmds),
            disp,
            "array",
            lc_children,
        ));
    }
    let label = if is_64 {
        "Mach-O 64-bit"
    } else {
        "Mach-O 32-bit"
    };
    Some((label, nodes))
}

fn parse_png_structure(data: &[u8]) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1A\n";
    if data.len() < 8 || &data[0..8] != PNG_SIG {
        return None;
    }
    let sig_node = field_node(
        "PNG Signature",
        0,
        8,
        "89 50 4E 47 0D 0A 1A 0A",
        "bytes[8]",
        Vec::new(),
    );
    let mut chunks = Vec::new();
    let mut pos = 8usize;
    while pos + 12 <= data.len() && chunks.len() < 128 {
        let chunk_len = read_u32_be(data, pos)? as usize;
        let chunk_type = std::str::from_utf8(&data[pos + 4..pos + 8])
            .unwrap_or("????")
            .to_string();
        let data_start = pos + 8;
        let Some(crc_off) = data_start.checked_add(chunk_len) else {
            break;
        };
        let total_len = 12u64.saturating_add(chunk_len as u64);
        let crc_opt = if crc_off + 4 <= data.len() {
            read_u32_be(data, crc_off)
        } else {
            None
        };
        let mut children = vec![
            field_node("Length", pos as u64, 4, format!("{chunk_len} B"), "u32", Vec::new()),
            field_node("Type", (pos + 4) as u64, 4, &chunk_type, "char[4]", Vec::new()),
        ];
        if chunk_type == "IHDR" && chunk_len == 13 && data_start + 13 <= data.len() {
            let w = read_u32_be(data, data_start).unwrap_or(0);
            let h = read_u32_be(data, data_start + 4).unwrap_or(0);
            let bit_depth = data[data_start + 8];
            let color_type = data[data_start + 9];
            let color_name = match color_type {
                0 => "Grayscale",
                2 => "RGB",
                3 => "Indexed",
                4 => "Grayscale+Alpha",
                6 => "RGBA",
                _ => "Unknown",
            };
            let interlace = data[data_start + 12];
            children.push(field_node("Width", data_start as u64, 4, format!("{w} px"), "u32", Vec::new()));
            children.push(field_node("Height", (data_start + 4) as u64, 4, format!("{h} px"), "u32", Vec::new()));
            children.push(field_node("BitDepth", (data_start + 8) as u64, 1, bit_depth.to_string(), "u8", Vec::new()));
            children.push(field_node(
                "ColorType",
                (data_start + 9) as u64,
                1,
                format!("{color_name} ({color_type})"),
                "u8",
                Vec::new(),
            ));
            children.push(field_node("Interlace", (data_start + 12) as u64, 1, interlace.to_string(), "u8", Vec::new()));
        }
        let crc_disp = match crc_opt {
            Some(crc) => {
                children.push(field_node(
                    "CRC-32",
                    crc_off as u64,
                    4,
                    format!("0x{crc:08X}"),
                    "u32",
                    Vec::new(),
                ));
                format!("{chunk_len} B, CRC=0x{crc:08X}")
            }
            None => format!("{chunk_len} B (truncated)"),
        };
        chunks.push(field_node(
            format!("Chunk {chunk_type}"),
            pos as u64,
            total_len,
            crc_disp,
            "chunk",
            children,
        ));
        if chunk_type == "IEND" || crc_opt.is_none() {
            break;
        }
        pos = crc_off + 4;
    }

    let mut nodes = vec![sig_node];
    if !chunks.is_empty() {
        let disp = format!("{} chunk(s)", chunks.len());
        nodes.push(field_node(
            "PNG Chunks",
            8,
            data.len().saturating_sub(8) as u64,
            disp,
            "array",
            chunks,
        ));
    }
    Some(("PNG Image", nodes))
}

fn find_zip_eocd(tail: &[u8]) -> Option<usize> {
    if tail.len() < 22 {
        return None;
    }
    let mut i = tail.len() - 22;
    loop {
        if &tail[i..i + 4] == b"PK\x05\x06" {
            let comment_len = read_u16_le(tail, i + 20)? as usize;
            if i + 22 + comment_len == tail.len() {
                return Some(i);
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }
    None
}

fn parse_zip_structure(
    head: &[u8],
    tail: &[u8],
    tail_offset: u64,
) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    let starts_with_pk = head.len() >= 4
        && (&head[0..4] == b"PK\x03\x04" || &head[0..4] == b"PK\x05\x06");
    let eocd_rel = find_zip_eocd(tail);
    if !starts_with_pk && eocd_rel.is_none() {
        return None;
    }

    let mut nodes = Vec::new();
    // Parse contiguous Local File Headers from offset 0 (up to 64 entries)
    let mut local_entries = Vec::new();
    let mut pos = 0usize;
    while pos + 30 <= head.len() && &head[pos..pos + 4] == b"PK\x03\x04" && local_entries.len() < 64
    {
        let flags = read_u16_le(head, pos + 6).unwrap_or(0);
        let method = read_u16_le(head, pos + 8).unwrap_or(0);
        let crc = read_u32_le(head, pos + 14).unwrap_or(0);
        let comp_sz = read_u32_le(head, pos + 18).unwrap_or(0) as usize;
        let uncomp_sz = read_u32_le(head, pos + 22).unwrap_or(0);
        let name_len = read_u16_le(head, pos + 26).unwrap_or(0) as usize;
        let extra_len = read_u16_le(head, pos + 28).unwrap_or(0) as usize;
        let hdr_end = pos + 30 + name_len + extra_len;
        if hdr_end > head.len() {
            break;
        }
        let name = String::from_utf8_lossy(&head[pos + 30..pos + 30 + name_len]).into_owned();
        let method_name = match method {
            0 => "Stored",
            8 => "Deflate",
            9 => "Deflate64",
            12 => "BZip2",
            14 => "LZMA",
            93 => "Zstd",
            _ => "Other",
        };
        local_entries.push(field_node(
            if name.is_empty() {
                format!("Entry #{}", local_entries.len())
            } else {
                name
            },
            pos as u64,
            (30 + name_len + extra_len) as u64,
            format!("{method_name}, {comp_sz} -> {uncomp_sz} B, CRC=0x{crc:08X}"),
            "local_file_header",
            vec![
                field_node(
                    "CompressionMethod",
                    (pos + 8) as u64,
                    2,
                    format!("{method_name} ({method})"),
                    "u16",
                    Vec::new(),
                ),
                field_node(
                    "CRC-32",
                    (pos + 14) as u64,
                    4,
                    format!("0x{crc:08X}"),
                    "u32",
                    Vec::new(),
                ),
                field_node(
                    "CompressedSize",
                    (pos + 18) as u64,
                    4,
                    format!("{comp_sz} B"),
                    "u32",
                    Vec::new(),
                ),
                field_node(
                    "UncompressedSize",
                    (pos + 22) as u64,
                    4,
                    format!("{uncomp_sz} B"),
                    "u32",
                    Vec::new(),
                ),
            ],
        ));
        // If data-descriptor bit (bit 3) is set and compressed size is 0, cannot skip blindly.
        if (flags & 0x0008) != 0 && comp_sz == 0 {
            break;
        }
        let Some(next) = hdr_end.checked_add(comp_sz) else {
            break;
        };
        pos = next;
    }

    if !local_entries.is_empty() {
        let disp = format!("{} entry header(s)", local_entries.len());
        nodes.push(field_node(
            "Local File Headers",
            0,
            pos as u64,
            disp,
            "array",
            local_entries,
        ));
    }

    if let Some(eocd_pos) = eocd_rel {
        let disk_no = read_u16_le(tail, eocd_pos + 4).unwrap_or(0);
        let disk_entries = read_u16_le(tail, eocd_pos + 8).unwrap_or(0);
        let total_entries = read_u16_le(tail, eocd_pos + 10).unwrap_or(0);
        let cd_size = read_u32_le(tail, eocd_pos + 12).unwrap_or(0);
        let cd_offset = read_u32_le(tail, eocd_pos + 16).unwrap_or(0);
        let comment_len = read_u16_le(tail, eocd_pos + 20).unwrap_or(0);
        let abs_eocd = tail_offset + eocd_pos as u64;
        nodes.push(field_node(
            "End of Central Directory (EOCD)",
            abs_eocd,
            22 + u64::from(comment_len),
            format!("{total_entries} entries, CD @ 0x{cd_offset:X} ({cd_size} B)"),
            "struct",
            vec![
                field_node("DiskNumber", abs_eocd + 4, 2, disk_no.to_string(), "u16", Vec::new()),
                field_node("EntriesOnDisk", abs_eocd + 8, 2, disk_entries.to_string(), "u16", Vec::new()),
                field_node("TotalEntries", abs_eocd + 10, 2, total_entries.to_string(), "u16", Vec::new()),
                field_node("CentralDirSize", abs_eocd + 12, 4, format!("{cd_size} B"), "u32", Vec::new()),
                field_node("CentralDirOffset", abs_eocd + 16, 4, format!("0x{cd_offset:08X}"), "u32", Vec::new()),
                field_node("CommentLength", abs_eocd + 20, 2, format!("{comment_len} B"), "u16", Vec::new()),
            ],
        ));
    }

    Some(("ZIP Archive", nodes))
}

fn parse_pdf_structure(
    head: &[u8],
    tail: &[u8],
    tail_offset: u64,
) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    let scan_len = head.len().min(1024);
    let hdr_pos = head[..scan_len]
        .windows(5)
        .position(|w| w == b"%PDF-")?;
    let line_end = head[hdr_pos..head.len().min(hdr_pos + 32)]
        .iter()
        .position(|&b| b == b'\r' || b == b'\n')
        .unwrap_or(head.len().min(hdr_pos + 16) - hdr_pos);
    let hdr_text = String::from_utf8_lossy(&head[hdr_pos..hdr_pos + line_end]).into_owned();
    let version = hdr_text.strip_prefix("%PDF-").unwrap_or("").trim().to_string();

    let header_node = field_node(
        "PDF Header",
        hdr_pos as u64,
        line_end as u64,
        format!("PDF {version}"),
        "header",
        vec![field_node(
            "Version",
            (hdr_pos + 5) as u64,
            line_end.saturating_sub(5) as u64,
            version,
            "ascii",
            Vec::new(),
        )],
    );

    let mut nodes = vec![header_node];

    // Count indirect object markers ` obj` in head buffer as a structural overview
    let obj_count = head.windows(4).filter(|w| *w == b" obj").count();
    nodes.push(field_node(
        "Indirect Objects (Scanned)",
        hdr_pos as u64,
        head.len().saturating_sub(hdr_pos) as u64,
        format!("{obj_count} object(s) in inspected window"),
        "summary",
        Vec::new(),
    ));

    // Parse trailer / startxref / %%EOF from tail
    let tail_str = String::from_utf8_lossy(tail);
    let mut trailer_children = Vec::new();
    let mut trailer_start_rel: Option<usize> = None;

    if let Some(tpos) = tail_str.rfind("trailer") {
        trailer_start_rel = Some(tpos);
        let tslice = &tail_str[tpos..];
        for key in ["/Size", "/Root", "/Info", "/Encrypt"] {
            if let Some(kpos) = tslice.find(key) {
                let after = tslice[kpos + key.len()..].trim_start();
                let val_end = after
                    .find(['/', '>', '\r', '\n'])
                    .unwrap_or(after.len().min(40));
                let val = after[..val_end].trim();
                if !val.is_empty() {
                    trailer_children.push(field_node(
                        key,
                        tail_offset + (tpos + kpos) as u64,
                        (key.len() + val_end) as u64,
                        val,
                        "pdf_dict_entry",
                        Vec::new(),
                    ));
                }
            }
        }
    }
    if let Some(spos) = tail_str.rfind("startxref") {
        trailer_start_rel = Some(trailer_start_rel.map_or(spos, |prev| prev.min(spos)));
        let after = tail_str[spos + "startxref".len()..].trim_start();
        let xref_off = after
            .lines()
            .next()
            .unwrap_or("")
            .trim();
        if !xref_off.is_empty() {
            trailer_children.push(field_node(
                "startxref",
                tail_offset + spos as u64,
                ("startxref".len() + xref_off.len() + 1) as u64,
                xref_off,
                "u64",
                Vec::new(),
            ));
        }
    }
    if let Some(epos) = tail_str.rfind("%%EOF") {
        trailer_children.push(field_node(
            "EOF Marker",
            tail_offset + epos as u64,
            5,
            "%%EOF",
            "ascii",
            Vec::new(),
        ));
    }
    if let Some(t_rel) = trailer_start_rel {
        nodes.push(field_node(
            "PDF Trailer",
            tail_offset + t_rel as u64,
            (tail.len() - t_rel) as u64,
            format!("{} trailer field(s)", trailer_children.len()),
            "trailer",
            trailer_children,
        ));
    }

    Some(("PDF Document", nodes))
}

fn read_protobuf_varint(data: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    for _ in 0..10 {
        let &b = data.get(*pos)?;
        *pos += 1;
        result |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

fn parse_protobuf_fields(
    data: &[u8],
    base_offset: u64,
    depth: usize,
) -> Option<Vec<BinaryFieldNode>> {
    if data.is_empty() || depth > 4 {
        return None;
    }
    let mut pos = 0usize;
    let mut fields = Vec::new();
    while pos < data.len() && fields.len() < 128 {
        let field_start = pos;
        let tag = read_protobuf_varint(data, &mut pos)?;
        let field_num = tag >> 3;
        let wire_type = (tag & 0x07) as u8;
        if field_num == 0 || field_num > 536_870_911 {
            return None;
        }
        let (field_type, value_display, children) = match wire_type {
            0 => {
                let val = read_protobuf_varint(data, &mut pos)?;
                ("varint", format!("{val} (0x{val:X})"), Vec::new())
            }
            1 => {
                let val = read_u64_le(data, pos)?;
                pos += 8;
                (
                    "fixed64",
                    format!("0x{val:016X} (f64={:.4})", f64::from_bits(val)),
                    Vec::new(),
                )
            }
            2 => {
                let len_u64 = read_protobuf_varint(data, &mut pos)?;
                let len = usize::try_from(len_u64).ok()?;
                let end = pos.checked_add(len)?;
                if end > data.len() {
                    return None;
                }
                let payload = &data[pos..end];
                let payload_abs = base_offset + pos as u64;
                pos = end;
                let printable_utf8 = std::str::from_utf8(payload).ok().filter(|s| {
                    !s.is_empty()
                        && s.chars()
                            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
                });
                if let Some(text) = printable_utf8 {
                    let preview: String = text.chars().take(48).collect();
                    let suffix = if text.chars().count() > 48 { "..." } else { "" };
                    (
                        "length-delimited",
                        format!("\"{preview}{suffix}\" ({len} B)"),
                        Vec::new(),
                    )
                } else if depth < 4 && payload.len() >= 2 {
                    if let Some(nested) = parse_protobuf_fields(payload, payload_abs, depth + 1) {
                        (
                            "length-delimited",
                            format!("{len} B (nested message, {} field(s))", nested.len()),
                            nested,
                        )
                    } else {
                        (
                            "length-delimited",
                            format!("{len} B [{}]", format_hex_preview(payload, 12)),
                            Vec::new(),
                        )
                    }
                } else {
                    (
                        "length-delimited",
                        format!("{len} B [{}]", format_hex_preview(payload, 12)),
                        Vec::new(),
                    )
                }
            }
            5 => {
                let val = read_u32_le(data, pos)?;
                pos += 4;
                (
                    "fixed32",
                    format!("0x{val:08X} (f32={:.4})", f32::from_bits(val)),
                    Vec::new(),
                )
            }
            _ => return None,
        };
        fields.push(field_node(
            format!("Field #{field_num}"),
            base_offset + field_start as u64,
            (pos - field_start) as u64,
            value_display,
            field_type,
            children,
        ));
    }
    if fields.is_empty() {
        return None;
    }
    // Require exact coverage (or cap reached after consuming most of buffer) so arbitrary noise does not false-positive.
    if pos == data.len() || (fields.len() == 128 && pos * 5 >= data.len() * 4) {
        Some(fields)
    } else {
        None
    }
}

fn inspect_binary_structure_with_tail(
    head: &[u8],
    tail: &[u8],
    tail_offset: u64,
    file_size: u64,
) -> BinaryStructureReport {
    if let Some((fmt, nodes)) = parse_pe_structure(head)
        .or_else(|| parse_elf_structure(head))
        .or_else(|| parse_macho_structure(head))
        .or_else(|| parse_png_structure(head))
        .or_else(|| parse_zip_structure(head, tail, tail_offset))
        .or_else(|| parse_pdf_structure(head, tail, tail_offset))
        .or_else(|| templates_ext::inspect_extended_binary_structure(head))
    {
        return BinaryStructureReport {
            format_name: fmt.to_string(),
            file_size,
            nodes,
        };
    }

    if head.len() >= 2 && (head.len() as u64) == file_size {
        if let Some(proto_nodes) = parse_protobuf_fields(head, 0, 0) {
            return BinaryStructureReport {
                format_name: "Protobuf (Wire Format)".to_string(),
                file_size,
                nodes: proto_nodes,
            };
        }
    }

    let nodes = if head.is_empty() {
        Vec::new()
    } else {
        let preview_len = head.len().min(16);
        vec![field_node(
            "Header Bytes",
            0,
            preview_len as u64,
            format_hex_preview(head, 16),
            "bytes",
            Vec::new(),
        )]
    };
    BinaryStructureReport {
        format_name: "Raw Binary".to_string(),
        file_size,
        nodes,
    }
}

/// Inspects an in-memory binary buffer against built-in structure templates
/// (PE, ELF, Mach-O, PNG, ZIP, PDF, and Protobuf wire format).
pub fn inspect_binary_structure_bytes(data: &[u8], file_size: u64) -> BinaryStructureReport {
    let tail_start = data.len().saturating_sub(MAX_STRUCTURE_TAIL_BYTES);
    inspect_binary_structure_with_tail(data, &data[tail_start..], tail_start as u64, file_size)
}

/// Inspects a binary file on disk against built-in structure templates
/// (PE, ELF, Mach-O, PNG, ZIP, PDF, and Protobuf wire format) using bounded head/tail reads.
pub fn inspect_binary_structure(path: &Path) -> CoreResult<BinaryStructureReport> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let mut f = File::open(path)?;
    let file_size = f.metadata()?.len();
    let head_len = (file_size as usize).min(MAX_STRUCTURE_HEAD_BYTES);
    let mut head = vec![0u8; head_len];
    let got_head = read_up_to(&mut f, &mut head)?;
    head.truncate(got_head);

    if file_size <= MAX_STRUCTURE_HEAD_BYTES as u64 {
        let tail_start = head.len().saturating_sub(MAX_STRUCTURE_TAIL_BYTES);
        return Ok(inspect_binary_structure_with_tail(
            &head,
            &head[tail_start..],
            tail_start as u64,
            file_size,
        ));
    }

    let tail_offset = file_size.saturating_sub(MAX_STRUCTURE_TAIL_BYTES as u64);
    f.seek(SeekFrom::Start(tail_offset))?;
    let tail_len = (file_size - tail_offset) as usize;
    let mut tail = vec![0u8; tail_len];
    let got_tail = read_up_to(&mut f, &mut tail)?;
    tail.truncate(got_tail);

    Ok(inspect_binary_structure_with_tail(
        &head,
        &tail,
        tail_offset,
        file_size,
    ))
}

// ---------------------------------------------------------------------------
// Streaming next/previous difference search (works beyond the recorded range cap)
// ---------------------------------------------------------------------------

fn open_opt(path: &Path) -> CoreResult<(Option<File>, u64)> {
    if path.is_file() {
        let f = File::open(path)?;
        let len = f.metadata()?.len();
        Ok((Some(f), len))
    } else {
        Ok((None, 0))
    }
}

fn read_block_into(
    f: &mut Option<File>,
    size: u64,
    offset: u64,
    len: usize,
    buf: &mut Vec<u8>,
) -> CoreResult<usize> {
    buf.clear();
    let Some(file) = f.as_mut() else {
        return Ok(0);
    };
    if offset >= size || len == 0 {
        return Ok(0);
    }
    let n = (size - offset).min(len as u64) as usize;
    buf.resize(n, 0);
    file.seek(SeekFrom::Start(offset))?;
    let got = read_up_to(file, buf)?;
    buf.truncate(got);
    Ok(got)
}

/// Finds the next (`backward == false`) or previous (`backward == true`) positional difference range
/// relative to the cursor `from_offset`, streaming the files in 256KB blocks.
///
/// * forward: the first range that **starts after** `from_offset` (`None` = search from offset 0).
/// * backward: the range containing the nearest differing byte **before** `from_offset`
///   (`None` = search from the end of the files).
///
/// Returns the whole contiguous differing range.
pub fn find_next_hex_diff(
    left_path: &Path,
    right_path: &Path,
    from_offset: Option<u64>,
    backward: bool,
) -> CoreResult<Option<HexDiffRange>> {
    validate_path(left_path)?;
    validate_path(right_path)?;
    let (mut fl, ls) = open_opt(left_path)?;
    let (mut fr, rs) = open_opt(right_path)?;
    let max = ls.max(rs);
    const BLOCK: u64 = 256 * 1024;
    let mut l_buf = Vec::with_capacity(BLOCK as usize);
    let mut r_buf = Vec::with_capacity(BLOCK as usize);

    let differs = |l: &[u8], r: &[u8], i: usize| l.get(i) != r.get(i);

    let mut cursor = from_offset;
    loop {
        // 1. Locate a differing byte (reusing 256 KB buffers + SIMD memcmp fast-path).
        let mut hit: Option<u64> = None;
        if !backward {
            let mut pos = cursor.map_or(0, |c| c.saturating_add(1));
            while pos < max && hit.is_none() {
                let len = BLOCK.min(max - pos) as usize;
                let nl = read_block_into(&mut fl, ls, pos, len, &mut l_buf)?;
                let nr = read_block_into(&mut fr, rs, pos, len, &mut r_buf)?;
                if nl == len && nr == len && l_buf == r_buf {
                    pos += len as u64;
                    continue;
                }
                if let Some(i) = (0..len).find(|&i| differs(&l_buf, &r_buf, i)) {
                    hit = Some(pos + i as u64);
                }
                pos += len as u64;
            }
        } else {
            let mut end = cursor.unwrap_or(max).min(max);
            while end > 0 && hit.is_none() {
                let start = end.saturating_sub(BLOCK);
                let len = (end - start) as usize;
                let nl = read_block_into(&mut fl, ls, start, len, &mut l_buf)?;
                let nr = read_block_into(&mut fr, rs, start, len, &mut r_buf)?;
                if nl == len && nr == len && l_buf == r_buf {
                    end = start;
                    continue;
                }
                if let Some(i) = (0..len).rev().find(|&i| differs(&l_buf, &r_buf, i)) {
                    hit = Some(start + i as u64);
                }
                end = start;
            }
        }
        let Some(hit) = hit else {
            return Ok(None);
        };

        // 2. Expand to the full contiguous range around the hit.
        let mut start = hit;
        while start > 0 {
            let s = start.saturating_sub(BLOCK);
            let len = (start - s) as usize;
            let _ = read_block_into(&mut fl, ls, s, len, &mut l_buf)?;
            let _ = read_block_into(&mut fr, rs, s, len, &mut r_buf)?;
            match (0..len).rev().find(|&i| !differs(&l_buf, &r_buf, i)) {
                Some(i) => {
                    start = s + i as u64 + 1;
                    break;
                }
                None => start = s,
            }
        }
        let mut end = hit + 1;
        while end < max {
            let len = BLOCK.min(max - end) as usize;
            let _ = read_block_into(&mut fl, ls, end, len, &mut l_buf)?;
            let _ = read_block_into(&mut fr, rs, end, len, &mut r_buf)?;
            match (0..len).find(|&i| !differs(&l_buf, &r_buf, i)) {
                Some(i) => {
                    end += i as u64;
                    break;
                }
                None => end += len as u64,
            }
        }
        // Forward search hit the range the cursor is already inside: continue after it.
        if !backward && cursor.is_some_and(|c| start <= c) {
            cursor = Some(end - 1);
            continue;
        }
        return Ok(Some(HexDiffRange {
            start_offset: start,
            length: end - start,
        }));
    }
}

// ---------------------------------------------------------------------------
// Alignment resync (insertions / deletions)
// ---------------------------------------------------------------------------

pub const DEFAULT_RESYNC_WINDOW: usize = 1024;
pub const MAX_RESYNC_WINDOW: usize = 64 * 1024;
pub const DEFAULT_RESYNC_MIN_MATCH: usize = 8;
const MAX_ALIGN_SEGMENTS: usize = 50_000;
const STREAM_CHUNK: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexResyncOptions {
    /// Maximum look-ahead (bytes) on each side when searching for a resync point.
    #[serde(default = "default_window")]
    pub window: usize,
    /// Number of consecutive equal bytes required to accept a resync point.
    #[serde(default = "default_min_match")]
    pub min_match: usize,
}

fn default_window() -> usize {
    DEFAULT_RESYNC_WINDOW
}
fn default_min_match() -> usize {
    DEFAULT_RESYNC_MIN_MATCH
}

impl Default for HexResyncOptions {
    fn default() -> Self {
        Self {
            window: DEFAULT_RESYNC_WINDOW,
            min_match: DEFAULT_RESYNC_MIN_MATCH,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HexSegmentKind {
    /// Identical bytes on both sides (`left_len == right_len`).
    Equal,
    /// Bytes differ on both sides (lengths may differ).
    Replace,
    /// Bytes present only on the right (`left_len == 0`).
    Insert,
    /// Bytes present only on the left (`right_len == 0`).
    Delete,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexAlignSegment {
    pub kind: HexSegmentKind,
    pub left_offset: u64,
    pub left_len: u64,
    pub right_offset: u64,
    pub right_len: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexAlignedScan {
    pub left_size: u64,
    pub right_size: u64,
    /// Ordered, gap-free segments covering both files completely.
    pub segments: Vec<HexAlignSegment>,
    /// Number of non-equal segments.
    pub diff_segments: usize,
    pub left_diff_bytes: u64,
    pub right_diff_bytes: u64,
    /// Number of resync points found (insertions/deletions/replacements recovered from).
    pub resync_points: usize,
    /// True when the segment cap was reached; the tail is reported as one `Replace` segment.
    pub truncated: bool,
}

/// Sliding read window over an optional file.
struct StreamWindow {
    file: Option<File>,
    size: u64,
    buf: Vec<u8>,
    scratch: Vec<u8>,
    base: u64,
}

impl StreamWindow {
    fn open(path: &Path) -> CoreResult<Self> {
        let (file, size) = open_opt(path)?;
        Ok(Self {
            file,
            size,
            buf: Vec::new(),
            scratch: Vec::new(),
            base: 0,
        })
    }

    /// Makes `[pos, pos + need)` resident (clamped to EOF). `pos` must be monotonically non-decreasing.
    fn ensure(&mut self, pos: u64, need: usize) -> CoreResult<()> {
        let want_end = pos.saturating_add(need as u64).min(self.size);
        if pos >= self.base + self.buf.len() as u64 || pos < self.base {
            self.buf.clear();
            self.base = pos;
        } else if pos - self.base > STREAM_CHUNK as u64 {
            let drop = (pos - self.base) as usize;
            self.buf.drain(..drop);
            self.base = pos;
        }
        let have_end = self.base + self.buf.len() as u64;
        if have_end < want_end {
            let read_len = ((want_end - have_end) as usize).max(STREAM_CHUNK);
            self.scratch.clear();
            let got = read_block_into(
                &mut self.file,
                self.size,
                have_end,
                read_len,
                &mut self.scratch,
            )?;
            if got == 0 {
                // File was truncated concurrently on disk; clamp logical size so readers never spin.
                self.size = have_end;
            } else {
                self.buf.extend_from_slice(&self.scratch);
            }
        }
        Ok(())
    }

    fn get(&self, pos: u64) -> Option<u8> {
        if pos < self.base {
            return None;
        }
        self.buf.get((pos - self.base) as usize).copied()
    }

    fn slice(&self, pos: u64, len: usize) -> Option<&[u8]> {
        if pos < self.base {
            return None;
        }
        let s = (pos - self.base) as usize;
        self.buf.get(s..s + len)
    }
}

/// Finds the cheapest resync point `(a, b)` (minimising `a + b`, ties prefer `a == b`) such that
/// `left[i + a ..][..m] == right[j + b ..][..m]` with `a, b <= window`.
/// Because `b` is scanned in strictly ascending order, for any fixed `a` only the smallest `b`
/// (or the 2nd smallest when `a == 0 && b0 == 0`) can ever be optimal — storing `(b0, Option<b1>)`
/// guarantees strict O(window) worst-case time even on all-zero files with zero inner Vec allocs.
fn find_resync(
    lw: &StreamWindow,
    rw: &StreamWindow,
    i: u64,
    j: u64,
    window: usize,
    m: usize,
) -> Option<(u64, u64)> {
    let mut index: std::collections::HashMap<&[u8], (u64, Option<u64>)> =
        std::collections::HashMap::with_capacity(window.min(4096));
    for b in 0..=window as u64 {
        match rw.slice(j + b, m) {
            Some(gram) => {
                index
                    .entry(gram)
                    .and_modify(|slot| {
                        if slot.0 == 0 && slot.1.is_none() {
                            slot.1 = Some(b);
                        }
                    })
                    .or_insert((b, None));
            }
            None => break,
        }
    }
    if index.is_empty() {
        return None;
    }
    let mut best: Option<(u64, u64)> = None;
    for a in 0..=window as u64 {
        if let Some((ba, bb)) = best {
            if a > ba + bb {
                break;
            }
        }
        let Some(gram) = lw.slice(i + a, m) else {
            break;
        };
        if let Some(&(b0, b1)) = index.get(gram) {
            let b_opt = if a == 0 && b0 == 0 { b1 } else { Some(b0) };
            if let Some(b) = b_opt {
                let better = match best {
                    None => true,
                    Some((ba, bb)) => {
                        let (c, bc) = (a + b, ba + bb);
                        c < bc || (c == bc && a.abs_diff(b) < ba.abs_diff(bb))
                    }
                };
                if better {
                    best = Some((a, b));
                }
            }
        }
    }
    best
}

fn push_segment(
    out: &mut Vec<HexAlignSegment>,
    kind: HexSegmentKind,
    lo: u64,
    ll: u64,
    ro: u64,
    rl: u64,
) {
    if ll == 0 && rl == 0 {
        return;
    }
    let kind = match kind {
        HexSegmentKind::Replace if ll == 0 => HexSegmentKind::Insert,
        HexSegmentKind::Replace if rl == 0 => HexSegmentKind::Delete,
        k => k,
    };
    if let Some(last) = out.last_mut() {
        let mergeable = last.kind == kind
            && last.left_offset + last.left_len == lo
            && last.right_offset + last.right_len == ro;
        if mergeable {
            last.left_len += ll;
            last.right_len += rl;
            return;
        }
    }
    out.push(HexAlignSegment {
        kind,
        left_offset: lo,
        left_len: ll,
        right_offset: ro,
        right_len: rl,
    });
}

/// Folds chance matches shorter than `min_len` that sit between two differing segments into one
/// `Replace`, so unrelated regions are reported as a single block instead of thousands of fragments.
fn coalesce_noise(segs: Vec<HexAlignSegment>, min_len: u64) -> Vec<HexAlignSegment> {
    let n = segs.len();
    let mut out: Vec<HexAlignSegment> = Vec::with_capacity(n);
    for (idx, s) in segs.iter().enumerate() {
        let is_noise = s.kind == HexSegmentKind::Equal
            && s.left_len < min_len
            && idx > 0
            && idx + 1 < n
            && segs[idx - 1].kind != HexSegmentKind::Equal
            && segs[idx + 1].kind != HexSegmentKind::Equal;
        let as_diff = is_noise || s.kind != HexSegmentKind::Equal;
        if as_diff {
            if let Some(last) = out.last_mut().filter(|l| l.kind != HexSegmentKind::Equal) {
                last.left_len += s.left_len;
                last.right_len += s.right_len;
                last.kind = match (last.left_len, last.right_len) {
                    (0, _) => HexSegmentKind::Insert,
                    (_, 0) => HexSegmentKind::Delete,
                    _ => HexSegmentKind::Replace,
                };
                continue;
            }
            let mut c = s.clone();
            if is_noise {
                c.kind = HexSegmentKind::Replace;
            }
            out.push(c);
        } else {
            out.push(s.clone());
        }
    }
    out
}

/// Compares two binary files with insertion/deletion resynchronisation: when bytes stop matching,
/// a bounded look-ahead (`window` bytes on each side, `min_match` bytes of agreement) finds where the
/// streams line up again. Files are streamed, so memory stays O(window + 256KB).
pub fn scan_hex_aligned(
    left_path: &Path,
    right_path: &Path,
    opts: &HexResyncOptions,
) -> CoreResult<HexAlignedScan> {
    validate_path(left_path)?;
    validate_path(right_path)?;
    let window = opts.window.clamp(16, MAX_RESYNC_WINDOW);
    let m = opts.min_match.clamp(2, 256);
    let mut lw = StreamWindow::open(left_path)?;
    let mut rw = StreamWindow::open(right_path)?;

    let mut segs: Vec<HexAlignSegment> = Vec::new();
    let mut resync_points = 0usize;
    let mut truncated = false;
    let (mut i, mut j) = (0u64, 0u64);
    let align_deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);

    while i < lw.size && j < rw.size {
        if segs.len() >= MAX_ALIGN_SEGMENTS || std::time::Instant::now() >= align_deadline {
            truncated = true;
            break;
        }
        // Fast path: run of equal bytes compared via SIMD slice `==` in chunks.
        lw.ensure(i, STREAM_CHUNK)?;
        rw.ensure(j, STREAM_CHUNK)?;
        let start = (i, j);
        while i < lw.size && j < rw.size {
            let avail_l = (lw.base + lw.buf.len() as u64).saturating_sub(i) as usize;
            let avail_r = (rw.base + rw.buf.len() as u64).saturating_sub(j) as usize;
            let avail = avail_l.min(avail_r);
            if avail == 0 {
                lw.ensure(i, STREAM_CHUNK)?;
                rw.ensure(j, STREAM_CHUNK)?;
                if lw.get(i).is_none() || rw.get(j).is_none() {
                    break;
                }
                continue;
            }
            let ls = lw.slice(i, avail).unwrap_or(&[]);
            let rs = rw.slice(j, avail).unwrap_or(&[]);
            if ls == rs {
                i += avail as u64;
                j += avail as u64;
            } else {
                let mut k = 0usize;
                while k + 64 <= avail && ls[k..k + 64] == rs[k..k + 64] {
                    k += 64;
                }
                while k < avail && ls[k] == rs[k] {
                    k += 1;
                }
                i += k as u64;
                j += k as u64;
                break;
            }
        }
        push_segment(
            &mut segs,
            HexSegmentKind::Equal,
            start.0,
            i - start.0,
            start.1,
            j - start.1,
        );
        if i >= lw.size || j >= rw.size {
            break;
        }
        // Mismatch at (i, j): search for a resync point.
        lw.ensure(i, window + m + 1)?;
        rw.ensure(j, window + m + 1)?;
        if i >= lw.size || j >= rw.size {
            break;
        }
        match find_resync(&lw, &rw, i, j, window, m) {
            Some((a, b)) => {
                push_segment(&mut segs, HexSegmentKind::Replace, i, a, j, b);
                resync_points += 1;
                i += a;
                j += b;
            }
            None => {
                // No anchor within the window on either side: consume a window-sized substitution so
                // the total work stays linear (O(window) search per `window` bytes consumed).
                let step = (window as u64)
                    .min(lw.size.saturating_sub(i))
                    .min(rw.size.saturating_sub(j))
                    .max(1);
                push_segment(&mut segs, HexSegmentKind::Replace, i, step, j, step);
                i += step;
                j += step;
            }
        }
    }
    if truncated {
        push_segment(
            &mut segs,
            HexSegmentKind::Replace,
            i,
            lw.size.saturating_sub(i),
            j,
            rw.size.saturating_sub(j),
        );
    } else {
        push_segment(
            &mut segs,
            HexSegmentKind::Delete,
            i,
            lw.size.saturating_sub(i),
            j,
            0,
        );
        push_segment(
            &mut segs,
            HexSegmentKind::Insert,
            i,
            0,
            j,
            rw.size.saturating_sub(j),
        );
    }
    let segs = coalesce_noise(segs, m as u64);

    let mut diff_segments = 0usize;
    let mut left_diff_bytes = 0u64;
    let mut right_diff_bytes = 0u64;
    for s in segs.iter().filter(|s| s.kind != HexSegmentKind::Equal) {
        diff_segments += 1;
        left_diff_bytes += s.left_len;
        right_diff_bytes += s.right_len;
    }
    Ok(HexAlignedScan {
        left_size: lw.size,
        right_size: rw.size,
        segments: segs,
        diff_segments,
        left_diff_bytes,
        right_diff_bytes,
        resync_points,
        truncated,
    })
}

fn escape_html_hex(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Exports a localized, color-coded side-by-side HTML Hex & ASCII diff report covering a bounded
/// byte window starting at `start_offset` (default cap 64 KB so exported HTML stays lightweight).
pub fn export_hex_diff_html_localized(
    left_path: &Path,
    right_path: &Path,
    start_offset: u64,
    max_bytes: usize,
    bytes_per_row: usize,
    locale: &str,
) -> CoreResult<String> {
    use std::fmt::Write as _;
    const HEX_DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    const FULL_SCAN_THRESHOLD: u64 = 8 * 1024 * 1024;

    let bpr = match bytes_per_row {
        8 | 16 | 32 => bytes_per_row,
        _ => 16,
    };
    let cap = max_bytes.clamp(bpr, MAX_HEX_PAGE_BYTES);
    let page = read_hex_page(left_path, right_path, start_offset, cap)?;

    // Avoid scanning multi-GB binaries from 0 to EOF just to display header counts for a 64 KB window.
    let (diff_bytes_total, range_count) =
        if page.left_size.max(page.right_size) <= FULL_SCAN_THRESHOLD {
            let summary = scan_hex_diff(left_path, right_path)?;
            (summary.diff_bytes, summary.diff_ranges.len())
        } else {
            let mut win_diffs = 0u64;
            let mut win_ranges = 0usize;
            let mut in_diff = false;
            let max_len = page.left_bytes.len().max(page.right_bytes.len());
            for idx in 0..max_len {
                let d = page.left_bytes.get(idx) != page.right_bytes.get(idx);
                if d {
                    win_diffs += 1;
                    if !in_diff {
                        win_ranges += 1;
                        in_diff = true;
                    }
                } else {
                    in_diff = false;
                }
            }
            (win_diffs, win_ranges)
        };

    let lbl = cleardiff_core::ReportLabels::for_locale(locale);
    let row_count = page
        .left_bytes
        .len()
        .max(page.right_bytes.len())
        .div_ceil(bpr);

    let mut rows_html = String::with_capacity(row_count * 260);
    let mut l_hex = String::with_capacity(bpr * 24);
    let mut l_asc = String::with_capacity(bpr * 24);
    let mut r_hex = String::with_capacity(bpr * 24);
    let mut r_asc = String::with_capacity(bpr * 24);

    let push_ascii_escaped = |out: &mut String, byte_opt: Option<u8>| match byte_opt {
        None => out.push(' '),
        Some(b) if (0x20..=0x7E).contains(&b) => match b {
            b'&' => out.push_str("&amp;"),
            b'<' => out.push_str("&lt;"),
            b'>' => out.push_str("&gt;"),
            b'"' => out.push_str("&quot;"),
            b'\'' => out.push_str("&#39;"),
            _ => out.push(b as char),
        },
        Some(_) => out.push('.'),
    };
    let push_hex_byte = |out: &mut String, byte_opt: Option<u8>| match byte_opt {
        Some(b) => {
            out.push(HEX_DIGITS[(b >> 4) as usize] as char);
            out.push(HEX_DIGITS[(b & 0x0F) as usize] as char);
        }
        None => out.push_str("  "),
    };

    for r in 0..row_count {
        let base = r * bpr;
        let abs_off = page.offset + base as u64;
        l_hex.clear();
        l_asc.clear();
        r_hex.clear();
        r_asc.clear();
        let mut row_diff = false;
        for c in 0..bpr {
            let idx = base + c;
            let lb = page.left_bytes.get(idx).copied();
            let rb = page.right_bytes.get(idx).copied();
            let differs = lb != rb;
            if differs {
                row_diff = true;
            }
            if c > 0 && c % 4 == 0 {
                l_hex.push(' ');
                r_hex.push(' ');
            }
            if differs {
                l_hex.push_str("<mark class=\"dl\">");
                push_hex_byte(&mut l_hex, lb);
                l_hex.push_str("</mark> ");
                r_hex.push_str("<mark class=\"dr\">");
                push_hex_byte(&mut r_hex, rb);
                r_hex.push_str("</mark> ");
                l_asc.push_str("<mark class=\"dl\">");
                push_ascii_escaped(&mut l_asc, lb);
                l_asc.push_str("</mark>");
                r_asc.push_str("<mark class=\"dr\">");
                push_ascii_escaped(&mut r_asc, rb);
                r_asc.push_str("</mark>");
            } else {
                push_hex_byte(&mut l_hex, lb);
                l_hex.push(' ');
                push_hex_byte(&mut r_hex, rb);
                r_hex.push(' ');
                push_ascii_escaped(&mut l_asc, lb);
                push_ascii_escaped(&mut r_asc, rb);
            }
        }
        let tr_cls = if row_diff { " class=\"diff-row\"" } else { "" };
        let _ = writeln!(
            rows_html,
            "<tr{tr_cls}><td class=\"off\">0x{abs_off:08X}</td>\
             <td class=\"hex\">{l_hex}</td><td class=\"asc\">{l_asc}</td>\
             <td class=\"hex\">{r_hex}</td><td class=\"asc\">{r_asc}</td></tr>"
        );
    }

    let left_label = escape_html_hex(&cleardiff_core::clean_display_path(left_path));
    let right_label = escape_html_hex(&cleardiff_core::clean_display_path(right_path));
    Ok(format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}" dir="{html_dir}">
<head>
<meta charset="UTF-8" />
<title>ClearDiff Hex Diff Report</title>
<style>
  body {{ margin: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif; background: #1e1f22; color: #dfe1e5; }}
  header {{ padding: 14px 20px; background: #2b2d30; border-bottom: 1px solid #393b40; }}
  h1 {{ margin: 0 0 6px 0; font-size: 16px; }}
  .meta {{ font-size: 12px; color: #9da1a8; display: flex; gap: 16px; flex-wrap: wrap; }}
  table {{ width: 100%; border-collapse: collapse; font-family: "JetBrains Mono", Consolas, monospace; font-size: 11.5px; }}
  th {{ background: #25272b; color: #cfd3da; padding: 6px 8px; text-align: left; border-bottom: 1px solid #393b40; }}
  td {{ padding: 2px 8px; border-bottom: 1px solid #2a2c31; white-space: pre; direction: ltr; }}
  td.off {{ color: #6f737a; background: #232529; }}
  td.asc {{ color: #a7adb8; border-right: 1px solid #393b40; }}
  tr.diff-row {{ background: rgba(239, 68, 68, 0.06); }}
  mark.dl {{ background: rgba(239, 68, 68, 0.42); color: #fff; border-radius: 2px; padding: 0 1px; }}
  mark.dr {{ background: rgba(16, 185, 129, 0.42); color: #fff; border-radius: 2px; padding: 0 1px; }}
</style>
</head>
<body>
<header>
  <h1>ClearDiff — Hex Compare Report</h1>
  <div class="meta">
    <span>L: {left_label} ({left_sz} B)</span>
    <span>R: {right_label} ({right_sz} B)</span>
    <span>Diff Bytes: {diff_bytes} ({ranges} ranges)</span>
    <span>Window: 0x{off:08X} ({rows} rows)</span>
  </div>
</header>
<table>
  <thead>
    <tr><th>Offset</th><th>Left Hex</th><th>Left ASCII</th><th>Right Hex</th><th>Right ASCII</th></tr>
  </thead>
  <tbody>
{rows_html}
  </tbody>
</table>
</body>
</html>"#,
        html_lang = lbl.html_lang,
        html_dir = lbl.html_dir,
        left_sz = page.left_size,
        right_sz = page.right_size,
        diff_bytes = diff_bytes_total,
        ranges = range_count,
        off = page.offset,
        rows = row_count,
    ))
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

        patch_hex_file(
            &l,
            &[HexBytePatch {
                offset: 2,
                value: 0x99,
            }],
        )
        .unwrap();
        let page = read_hex_page(&l, &r, 0, 64).unwrap();
        assert_eq!(page.left_bytes[2], 0x99);

        let html = export_hex_diff_html_localized(&l, &r, 0, 256, 16, "en").unwrap();
        assert!(html.contains("0x00000000"));
        assert!(html.contains("<mark class=\"dl\">"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn noise(n: usize, seed: u32) -> Vec<u8> {
        let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 7) as u8
            })
            .collect()
    }

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let tmp = std::env::temp_dir().join(format!("cleardiff_hex_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        tmp
    }

    fn assert_covering(scan: &HexAlignedScan) {
        let (mut lo, mut ro) = (0u64, 0u64);
        for s in &scan.segments {
            assert_eq!(s.left_offset, lo);
            assert_eq!(s.right_offset, ro);
            if s.kind == HexSegmentKind::Equal {
                assert_eq!(s.left_len, s.right_len);
            }
            lo += s.left_len;
            ro += s.right_len;
        }
        assert_eq!(lo, scan.left_size);
        assert_eq!(ro, scan.right_size);
    }

    #[test]
    fn resync_recovers_from_insertions_and_deletions() {
        let tmp = tmp_dir("resync");
        let base = noise(600_000, 7);
        let mut right = base.clone();
        right.splice(1000..1000, [0xAA, 0xBB, 0xCC]); // insert 3 bytes
        right.drain(300_003..300_008); // delete 5 bytes (left 300_000..300_005)
        right[500_000] ^= 0xFF; // one substitution
        let (l, r) = (tmp.join("l.bin"), tmp.join("r.bin"));
        std::fs::write(&l, &base).unwrap();
        std::fs::write(&r, &right).unwrap();

        // Positional comparison sees almost the whole file as different.
        assert!(scan_hex_diff(&l, &r).unwrap().diff_bytes > 500_000);

        let scan = scan_hex_aligned(&l, &r, &HexResyncOptions::default()).unwrap();
        assert_covering(&scan);
        assert!(!scan.truncated);
        let diffs: Vec<_> = scan
            .segments
            .iter()
            .filter(|s| s.kind != HexSegmentKind::Equal)
            .collect();
        assert_eq!(diffs.len(), 3, "{diffs:?}");
        assert_eq!(diffs[0].kind, HexSegmentKind::Insert);
        assert_eq!(
            (
                diffs[0].left_offset,
                diffs[0].right_offset,
                diffs[0].right_len
            ),
            (1000, 1000, 3)
        );
        assert_eq!(diffs[1].kind, HexSegmentKind::Delete);
        assert_eq!((diffs[1].left_offset, diffs[1].left_len), (300_000, 5));
        assert_eq!(diffs[2].kind, HexSegmentKind::Replace);
        assert_eq!((diffs[2].left_len, diffs[2].right_len), (1, 1));
        assert_eq!(scan.left_diff_bytes, 6);
        assert_eq!(scan.right_diff_bytes, 4);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resync_handles_tails_empty_files_and_unrelated_data() {
        let tmp = tmp_dir("tails");
        let (l, r, e) = (tmp.join("l.bin"), tmp.join("r.bin"), tmp.join("e.bin"));
        let mut right = b"HEADER-0123456789".to_vec();
        std::fs::write(&l, &right).unwrap();
        right.extend_from_slice(b"TAIL");
        std::fs::write(&r, &right).unwrap();
        std::fs::write(&e, b"").unwrap();

        let scan = scan_hex_aligned(&l, &r, &HexResyncOptions::default()).unwrap();
        assert_covering(&scan);
        assert_eq!(scan.segments.len(), 2);
        assert_eq!(scan.segments[1].kind, HexSegmentKind::Insert);
        assert_eq!(scan.segments[1].right_len, 4);

        let empty = scan_hex_aligned(&e, &l, &HexResyncOptions::default()).unwrap();
        assert_covering(&empty);
        assert_eq!(empty.segments.len(), 1);
        assert_eq!(empty.segments[0].kind, HexSegmentKind::Insert);

        // Completely unrelated data: bounded search, still a full covering, finishes quickly.
        std::fs::write(&l, noise(400_000, 1)).unwrap();
        std::fs::write(&r, noise(400_000, 2)).unwrap();
        let t0 = std::time::Instant::now();
        let unrelated = scan_hex_aligned(
            &l,
            &r,
            &HexResyncOptions {
                window: 4096,
                min_match: 8,
            },
        )
        .unwrap();
        assert!(t0.elapsed().as_secs() < 20);
        assert_covering(&unrelated);
        assert_eq!(unrelated.left_diff_bytes, 400_000);
        assert_eq!(unrelated.segments.len(), 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn finds_next_and_previous_diff_ranges() {
        let tmp = tmp_dir("nextdiff");
        let mut a = vec![0u8; 700_000];
        let mut b = a.clone();
        b[10..14].copy_from_slice(&[1, 1, 1, 1]);
        b[300_000] = 9;
        b[600_000..600_002].copy_from_slice(&[5, 5]);
        a.extend_from_slice(&[7, 7]); // left longer: tail differs
        let (l, r) = (tmp.join("a.bin"), tmp.join("b.bin"));
        std::fs::write(&l, &a).unwrap();
        std::fs::write(&r, &b).unwrap();

        let n1 = find_next_hex_diff(&l, &r, None, false).unwrap().unwrap();
        assert_eq!((n1.start_offset, n1.length), (10, 4));
        // From the start or the inside of a range, "next" moves on to the following range.
        let n2 = find_next_hex_diff(&l, &r, Some(10), false)
            .unwrap()
            .unwrap();
        assert_eq!((n2.start_offset, n2.length), (300_000, 1));
        assert_eq!(
            find_next_hex_diff(&l, &r, Some(12), false)
                .unwrap()
                .unwrap()
                .start_offset,
            300_000
        );
        let n3 = find_next_hex_diff(&l, &r, Some(300_000), false)
            .unwrap()
            .unwrap();
        assert_eq!((n3.start_offset, n3.length), (600_000, 2));
        let n4 = find_next_hex_diff(&l, &r, Some(600_001), false)
            .unwrap()
            .unwrap();
        assert_eq!((n4.start_offset, n4.length), (700_000, 2));
        assert!(find_next_hex_diff(&l, &r, Some(700_000), false)
            .unwrap()
            .is_none());

        let p0 = find_next_hex_diff(&l, &r, None, true).unwrap().unwrap();
        assert_eq!((p0.start_offset, p0.length), (700_000, 2));
        let p1 = find_next_hex_diff(&l, &r, Some(600_000), true)
            .unwrap()
            .unwrap();
        assert_eq!((p1.start_offset, p1.length), (300_000, 1));
        let p2 = find_next_hex_diff(&l, &r, Some(300_000), true)
            .unwrap()
            .unwrap();
        assert_eq!((p2.start_offset, p2.length), (10, 4));
        assert!(find_next_hex_diff(&l, &r, Some(10), true)
            .unwrap()
            .is_none());

        // A difference at offset 0 is found when searching from the beginning.
        b[0] = 0xEE;
        std::fs::write(&r, &b).unwrap();
        assert_eq!(
            find_next_hex_diff(&l, &r, None, false)
                .unwrap()
                .unwrap()
                .start_offset,
            0
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn reads_dual_slice_and_rejects_missing_patch_target() {
        let tmp = tmp_dir("dual");
        let (l, r, missing) = (tmp.join("l.bin"), tmp.join("r.bin"), tmp.join("nope.bin"));
        std::fs::write(&l, b"0123456789").unwrap();
        std::fs::write(&r, b"ABCDEFGHIJKL").unwrap();

        let dual = read_hex_dual_slice(&l, 2, 4, &r, 5, 3).unwrap();
        assert_eq!(dual.left_offset, 2);
        assert_eq!(dual.right_offset, 5);
        assert_eq!(dual.left_size, 10);
        assert_eq!(dual.right_size, 12);
        assert_eq!(dual.left_bytes, b"2345");
        assert_eq!(dual.right_bytes, b"FGH");

        let zero = read_hex_dual_slice(&l, 0, 0, &r, 0, 2).unwrap();
        assert!(zero.left_bytes.is_empty());
        assert_eq!(zero.right_bytes, b"AB");

        assert!(patch_hex_file(
            &missing,
            &[HexBytePatch {
                offset: 0,
                value: 1
            }]
        )
        .is_err());
        assert!(!missing.exists());
        assert!(patch_hex_file(
            &l,
            &[HexBytePatch {
                offset: 100 * 1024 * 1024,
                value: 1,
            }]
        )
        .is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resync_stays_linear_on_repetitive_zero_blocks() {
        let tmp = tmp_dir("linear_zeros");
        let (l, r) = (tmp.join("l.bin"), tmp.join("r.bin"));
        let mut a = vec![0u8; 64 * 1024];
        let mut b = vec![0u8; 64 * 1024];
        // Insert periodic mismatches inside uniform 0x00 regions to stress find_resync
        for k in (0..a.len()).step_by(2048) {
            a[k] = 0xAA;
            b[k] = 0x55;
        }
        std::fs::write(&l, &a).unwrap();
        std::fs::write(&r, &b).unwrap();

        let started = std::time::Instant::now();
        let scan = scan_hex_aligned(
            &l,
            &r,
            &HexResyncOptions {
                window: 2048,
                min_match: 8,
            },
        )
        .unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "find_resync regressed from O(window): took {:?}",
            started.elapsed()
        );
        assert_eq!(scan.left_size, a.len() as u64);
        assert_eq!(scan.right_size, b.len() as u64);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn applies_hex_replace_insert_delete_atomically_with_bounds_checks() {
        let tmp = tmp_dir("hex_edits");
        let p = tmp.join("payload.bin");
        std::fs::write(&p, b"ABCDEF").unwrap();

        let res = apply_hex_edits(
            &p,
            &[
                HexEditOp::Replace {
                    offset: 1,
                    bytes: b"bc".to_vec(),
                },
                HexEditOp::Insert {
                    offset: 3,
                    bytes: b"123".to_vec(),
                },
                HexEditOp::Delete {
                    offset: 0,
                    length: 1,
                },
            ],
        )
        .unwrap();
        // ABCDEF -> AbcDEF -> Abc123DEF -> bc123DEF
        assert_eq!(res.old_size, 6);
        assert_eq!(res.new_size, 8);
        assert_eq!(res.applied_ops, 3);
        let final_bytes = std::fs::read(&p).unwrap();
        assert_eq!(final_bytes, b"bc123DEF");
        assert_eq!(res.sha256, sha256_hex(&final_bytes));

        // Out-of-bounds Replace / Insert / Delete must be rejected without modifying file
        assert!(apply_hex_edits(
            &p,
            &[HexEditOp::Replace {
                offset: 7,
                bytes: vec![0xAA, 0xBB],
            }]
        )
        .is_err());
        assert!(apply_hex_edits(
            &p,
            &[HexEditOp::Insert {
                offset: 99,
                bytes: vec![0x01],
            }]
        )
        .is_err());
        assert!(apply_hex_edits(
            &p,
            &[HexEditOp::Delete {
                offset: 5,
                length: 10,
            }]
        )
        .is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b"bc123DEF");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn inspects_pe_elf_macho_png_zip_pdf_and_protobuf_structures() {
        let tmp = tmp_dir("bin_struct");

        // 1. Minimal PE32+ (DOS + PE signature + COFF + Optional Header + 1 Section ".text")
        let mut pe = vec![0u8; 0x160];
        pe[0..2].copy_from_slice(b"MZ");
        pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        pe[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
        pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // 1 section
        pe[0x94..0x96].copy_from_slice(&0x70u16.to_le_bytes()); // SizeOfOptionalHeader
        pe[0x98..0x9A].copy_from_slice(&0x020Bu16.to_le_bytes()); // PE32+
        pe[0xA8..0xAC].copy_from_slice(&0x1000u32.to_le_bytes()); // EntryPoint
        pe[0xDC..0xDE].copy_from_slice(&3u16.to_le_bytes()); // Windows CUI
        let sec0 = 0x98 + 0x70;
        pe[sec0..sec0 + 5].copy_from_slice(b".text");
        pe[sec0 + 16..sec0 + 20].copy_from_slice(&512u32.to_le_bytes());
        let pe_path = tmp.join("sample.exe");
        std::fs::write(&pe_path, &pe).unwrap();
        let pe_rep = inspect_binary_structure(&pe_path).unwrap();
        assert!(pe_rep.format_name.contains("PE32+"));
        assert!(pe_rep.nodes.iter().any(|n| n.name == "COFF File Header"));
        assert!(pe_rep.nodes.iter().any(|n| n.name == "Section Table"));

        // 2. Minimal ELF64 LE
        let mut elf = vec![0u8; 64];
        elf[0..4].copy_from_slice(b"\x7FELF");
        elf[4] = 2; // 64-bit
        elf[5] = 1; // LE
        elf[6] = 1;
        elf[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
        elf[18..20].copy_from_slice(&0x3Eu16.to_le_bytes()); // x86_64
        let elf_rep = inspect_binary_structure_bytes(&elf, elf.len() as u64);
        assert!(elf_rep.format_name.contains("ELF64"));
        assert!(elf_rep.nodes.iter().any(|n| n.name == "ELF Header"));

        // 3. Minimal Mach-O 64-bit LE with one LC_SEGMENT_64
        let mut macho = vec![0u8; 32 + 24];
        macho[0..4].copy_from_slice(&0xFEED_FACFu32.to_le_bytes());
        macho[4..8].copy_from_slice(&0x0100_000Cu32.to_le_bytes()); // ARM64
        macho[12..16].copy_from_slice(&2u32.to_le_bytes()); // MH_EXECUTE
        macho[16..20].copy_from_slice(&1u32.to_le_bytes()); // 1 cmd
        macho[20..24].copy_from_slice(&24u32.to_le_bytes());
        macho[32..36].copy_from_slice(&0x19u32.to_le_bytes()); // LC_SEGMENT_64
        macho[36..40].copy_from_slice(&24u32.to_le_bytes());
        macho[40..46].copy_from_slice(b"__TEXT");
        let macho_rep = inspect_binary_structure_bytes(&macho, macho.len() as u64);
        assert!(macho_rep.format_name.contains("Mach-O 64-bit"));
        assert!(macho_rep.nodes.iter().any(|n| n.name == "Load Commands"));

        // 4. Minimal PNG (Signature + IHDR + IEND)
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1A\n");
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&0x1234_5678u32.to_be_bytes());
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&0xAE42_6082u32.to_be_bytes());
        let png_rep = inspect_binary_structure_bytes(&png, png.len() as u64);
        assert_eq!(png_rep.format_name, "PNG Image");
        let chunks = png_rep.nodes.iter().find(|n| n.name == "PNG Chunks").unwrap();
        assert_eq!(chunks.children.len(), 2);
        assert!(chunks.children[0]
            .children
            .iter()
            .any(|c| c.name == "Width" && c.value_display == "640 px"));

        // 5. Minimal ZIP (1 Local File Header + EOCD)
        let mut zip_bytes = Vec::new();
        zip_bytes.extend_from_slice(b"PK\x03\x04");
        zip_bytes.extend_from_slice(&20u16.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // Stored
        zip_bytes.extend_from_slice(&[0u8; 4]); // time/date
        zip_bytes.extend_from_slice(&0xAABB_CCDDu32.to_le_bytes());
        zip_bytes.extend_from_slice(&5u32.to_le_bytes());
        zip_bytes.extend_from_slice(&5u32.to_le_bytes());
        zip_bytes.extend_from_slice(&5u16.to_le_bytes()); // "a.txt"
        zip_bytes.extend_from_slice(&0u16.to_le_bytes());
        zip_bytes.extend_from_slice(b"a.txt");
        zip_bytes.extend_from_slice(b"hello");
        let cd_off = zip_bytes.len() as u32;
        zip_bytes.extend_from_slice(b"PK\x05\x06");
        zip_bytes.extend_from_slice(&[0u8; 4]);
        zip_bytes.extend_from_slice(&1u16.to_le_bytes());
        zip_bytes.extend_from_slice(&1u16.to_le_bytes());
        zip_bytes.extend_from_slice(&0u32.to_le_bytes());
        zip_bytes.extend_from_slice(&cd_off.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes());
        let zip_rep = inspect_binary_structure_bytes(&zip_bytes, zip_bytes.len() as u64);
        assert_eq!(zip_rep.format_name, "ZIP Archive");
        assert!(zip_rep.nodes.iter().any(|n| n.name == "Local File Headers"));
        assert!(zip_rep
            .nodes
            .iter()
            .any(|n| n.name.contains("End of Central Directory")));

        // 6. Minimal PDF
        let pdf = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n50\n%%EOF\n";
        let pdf_rep = inspect_binary_structure_bytes(pdf, pdf.len() as u64);
        assert_eq!(pdf_rep.format_name, "PDF Document");
        assert!(pdf_rep.nodes.iter().any(|n| n.name == "PDF Trailer"));

        // 7. Protobuf wire format: Field #1 varint=150 (0x08 0x96 0x01), Field #2 string="testing" (0x12 0x07 ...)
        let mut proto = vec![0x08, 0x96, 0x01, 0x12, 0x07];
        proto.extend_from_slice(b"testing");
        let proto_rep = inspect_binary_structure_bytes(&proto, proto.len() as u64);
        assert_eq!(proto_rep.format_name, "Protobuf (Wire Format)");
        assert_eq!(proto_rep.nodes.len(), 2);
        assert_eq!(proto_rep.nodes[0].name, "Field #1");
        assert!(proto_rep.nodes[0].value_display.contains("150"));
        assert_eq!(proto_rep.nodes[1].name, "Field #2");
        assert!(proto_rep.nodes[1].value_display.contains("testing"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn find_and_replace_hex_supports_hex_ascii_utf8_unequal_len_and_bak() {
        let tmp = tmp_dir("find_replace");
        let p = tmp.join("sample.bin");

        // 1. Same-length hex replacement with .bak backup
        let orig = vec![0x4D, 0x5A, 0x90, 0x00, 0x4D, 0x5A, 0x90, 0xFF];
        std::fs::write(&p, &orig).unwrap();
        let rep1 = find_and_replace_hex(
            &p,
            "4D 5A 90",
            "0xAA, 0xBB, 0xCC",
            HexSearchMode::Hex,
            false,
            0,
            true,
        )
        .unwrap();
        assert_eq!(rep1.replaced_count, 1);
        assert_eq!(rep1.first_offset, Some(0));
        assert_eq!(rep1.old_size, 8);
        assert_eq!(rep1.new_size, 8);
        let after1 = std::fs::read(&p).unwrap();
        assert_eq!(after1, vec![0xAA, 0xBB, 0xCC, 0x00, 0x4D, 0x5A, 0x90, 0xFF]);
        assert_eq!(rep1.sha256, sha256_hex(&after1));
        let bak_path = tmp.join("sample.bin.bak");
        assert_eq!(std::fs::read(&bak_path).unwrap(), orig);

        // 2. Unequal-length ASCII expansion with max_replacements cap (2 of 3)
        let p2 = tmp.join("text.bin");
        std::fs::write(&p2, b"foo-foo-foo").unwrap();
        let rep2 = find_and_replace_hex(
            &p2,
            "foo",
            "foobar",
            HexSearchMode::Ascii,
            true,
            2,
            false,
        )
        .unwrap();
        assert_eq!(rep2.replaced_count, 2);
        assert_eq!(rep2.first_offset, Some(0));
        assert_eq!(rep2.old_size, 11);
        assert_eq!(rep2.new_size, 17);
        assert_eq!(std::fs::read(&p2).unwrap(), b"foobar-foobar-foo");
        assert!(!tmp.join("text.bin.bak").exists());

        // 3. UTF-8 shrink / delete with empty replacement + non-overlapping check
        let p3 = tmp.join("utf8.bin");
        std::fs::write(&p3, "测试AAAA测试".as_bytes()).unwrap();
        let rep3 = find_and_replace_hex(
            &p3,
            "测试",
            "",
            HexSearchMode::Utf8,
            true,
            0,
            false,
        )
        .unwrap();
        assert_eq!(rep3.replaced_count, 2);
        assert_eq!(std::fs::read(&p3).unwrap(), b"AAAA");
        let rep_non_overlap = find_and_replace_hex(
            &p3,
            "AA",
            "B",
            HexSearchMode::Ascii,
            true,
            0,
            false,
        )
        .unwrap();
        assert_eq!(rep_non_overlap.replaced_count, 2);
        assert_eq!(std::fs::read(&p3).unwrap(), b"BB");

        // 4. No match leaves file untouched and skips creating .bak
        let p4 = tmp.join("nomatch.bin");
        std::fs::write(&p4, b"HELLO").unwrap();
        let rep4 = find_and_replace_hex(
            &p4,
            "DE AD BE EF",
            "00 00 00 00",
            HexSearchMode::Hex,
            true,
            0,
            true,
        )
        .unwrap();
        assert_eq!(rep4.replaced_count, 0);
        assert_eq!(rep4.first_offset, None);
        assert!(!tmp.join("nomatch.bin.bak").exists());

        // 5. Validation errors
        assert!(find_and_replace_hex(&p4, "", "AA", HexSearchMode::Hex, true, 0, false).is_err());
        assert!(find_and_replace_hex(&p4, "4D 5", "00 00", HexSearchMode::Hex, true, 0, false).is_err());
        assert!(find_and_replace_hex(&p4, "中文", "x", HexSearchMode::Ascii, true, 0, false).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn read_hex_diff_only_page_folds_equal_rows_with_context_and_pagination() {
        let tmp = tmp_dir("diff_only_page");
        let l = tmp.join("left.bin");
        let r = tmp.join("right.bin");

        // 20 rows x 16 bytes = 320 bytes; diffs at row 5 (offset 80) and row 15 (offset 240)
        let left_data: Vec<u8> = (0u32..320).map(|i| (i % 251) as u8).collect();
        let mut right_data = left_data.clone();
        right_data[80] ^= 0xFF;
        right_data[245] ^= 0xFF;
        std::fs::write(&l, &left_data).unwrap();
        std::fs::write(&r, &right_data).unwrap();

        // Context = 1 -> visible rows [4,5,6] and [14,15,16]
        let p0 = read_hex_diff_only_page(&l, &r, 16, 1, 0, 10).unwrap();
        assert_eq!(p0.total_diff_rows, 2);
        assert_eq!(p0.total_visible_rows, 6);
        assert_eq!(p0.total_pages, 1);
        assert!(!p0.truncated_scan);
        assert_eq!(p0.rows.len(), 6);
        assert_eq!(p0.rows[0].offset, 64);
        assert!(!p0.rows[0].has_diff);
        assert_eq!(p0.rows[0].skipped_equal_rows, 4);
        assert_eq!(p0.rows[0].gap_start_offset, 0);
        assert_eq!(p0.rows[1].offset, 80);
        assert!(p0.rows[1].has_diff);
        assert_eq!(p0.rows[1].skipped_equal_rows, 0);
        assert_eq!(p0.rows[3].offset, 224);
        assert!(!p0.rows[3].has_diff);
        assert_eq!(p0.rows[3].skipped_equal_rows, 7);
        assert_eq!(p0.rows[3].gap_start_offset, 112);
        assert_eq!(p0.rows[4].offset, 240);
        assert!(p0.rows[4].has_diff);
        assert_eq!(p0.trailing_skipped_equal_rows, 3);
        assert_eq!(p0.trailing_gap_start_offset, 272);

        // Pagination with max_rows_per_page = 4 -> 2 pages ([4,5,6,14] and [15,16])
        let pg0 = read_hex_diff_only_page(&l, &r, 16, 1, 0, 4).unwrap();
        let pg1 = read_hex_diff_only_page(&l, &r, 16, 1, 1, 4).unwrap();
        let pg2 = read_hex_diff_only_page(&l, &r, 16, 1, 2, 4).unwrap();
        assert_eq!(pg0.total_pages, 2);
        assert_eq!(pg0.rows.len(), 4);
        assert_eq!(pg0.rows[3].offset, 224);
        assert_eq!(pg0.rows[3].skipped_equal_rows, 7);
        assert_eq!(pg1.rows.len(), 2);
        assert_eq!(pg1.rows[0].offset, 240);
        assert_eq!(pg1.rows[0].skipped_equal_rows, 0);
        assert!(pg2.rows.is_empty());

        // Larger context merges both hunks into one contiguous region (0 middle gap)
        let merged = read_hex_diff_only_page(&l, &r, 16, 6, 0, 64).unwrap();
        assert_eq!(merged.rows[0].offset, 0);
        assert_eq!(merged.rows[0].skipped_equal_rows, 0);
        assert!(merged.rows.iter().all(|row| row.skipped_equal_rows == 0));
        assert_eq!(merged.rows.len(), 20);
        assert_eq!(merged.trailing_skipped_equal_rows, 0);

        // Identical files return 0 visible rows and full trailing skipped rows
        let same = read_hex_diff_only_page(&l, &l, 16, 2, 0, 16).unwrap();
        assert_eq!(same.total_diff_rows, 0);
        assert_eq!(same.total_visible_rows, 0);
        assert_eq!(same.total_pages, 0);
        assert!(same.rows.is_empty());
        assert_eq!(same.trailing_skipped_equal_rows, 20);

        // Unequal lengths: tail rows flagged as diff with partial/empty right_bytes
        let short_r = tmp.join("short.bin");
        std::fs::write(&short_r, &left_data[..20]).unwrap();
        let tail_page = read_hex_diff_only_page(&l, &short_r, 16, 0, 0, 64).unwrap();
        assert_eq!(tail_page.rows[0].offset, 16);
        assert_eq!(tail_page.rows[0].skipped_equal_rows, 1);
        assert_eq!(tail_page.rows[0].left_bytes.len(), 16);
        assert_eq!(tail_page.rows[0].right_bytes.len(), 4);
        assert_eq!(tail_page.rows[1].offset, 32);
        assert!(tail_page.rows[1].right_bytes.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
