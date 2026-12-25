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

/// Reads until `buf` is full or EOF is reached (handles OS short reads cleanly).
fn read_up_to(file: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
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

fn read_slice_at(path: &Path, offset: u64, len: usize) -> CoreResult<(u64, Vec<u8>)> {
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
}
