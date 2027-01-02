//! Standard binary diff patch export and application supporting IPS and BPS (`BPS1`).
//!
//! - **IPS**: `PATCH` header, 24-bit big-endian record offsets (max 16 MiB), 16-bit record lengths,
//!   RLE compression for runs of `>= 8` identical bytes, `0x454F46` ("EOF") sentinel avoidance,
//!   `EOF` footer, and optional 24-bit truncation size when `target < source`.
//! - **BPS (`BPS1`)**: bijective variable-length number encoding, `SourceRead` / `TargetRead` /
//!   `SourceCopy` / `TargetCopy` actions, and strict 3x little-endian CRC32 footer verification
//!   (source CRC32, target CRC32, and patch CRC32).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use cleardiff_core::{
    atomic_write_bytes, clean_display_path, sha256_hex, validate_path, CoreError, CoreResult,
};
use serde::{Deserialize, Serialize};

use crate::MAX_HEX_EDIT_FILE_BYTES;

const IPS_HEADER: &[u8; 5] = b"PATCH";
const IPS_EOF: &[u8; 3] = b"EOF";
const IPS_EOF_OFFSET: usize = 0x45_4F46;
const IPS_MAX_OFFSET: usize = 0xFF_FFFF;
const IPS_MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
const IPS_RLE_MIN_RUN: usize = 8;

const BPS_HEADER: &[u8; 4] = b"BPS1";
const BPS_FOOTER_LEN: usize = 12;
const BPS_MIN_COPY_LEN: usize = 5;

/// Summary returned after exporting a binary patch (`ips` or `bps`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryPatchReport {
    pub format: String,
    pub patch_path: String,
    pub source_size: u64,
    pub target_size: u64,
    pub patch_size: u64,
    pub hunk_count: usize,
    pub source_crc32: String,
    pub target_crc32: String,
    pub patch_crc32: String,
    pub patch_sha256: String,
}

/// Summary returned after applying an IPS or BPS binary patch to a source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryPatchApplyReport {
    pub format: String,
    pub output_path: String,
    pub source_size: u64,
    pub output_size: u64,
    pub applied_hunks: usize,
    pub crc_verified: bool,
    pub output_crc32: String,
    pub output_sha256: String,
}

fn read_bounded_bytes(path: &Path, limit: u64, label: &str) -> CoreResult<Vec<u8>> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(clean_display_path(path)));
    }
    let meta = std::fs::metadata(path)?;
    if meta.len() > limit {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过{label}大小上限 {} 字节 / Exceeds {label} size limit",
            clean_display_path(path),
            limit
        )));
    }
    let file = File::open(path)?;
    let mut data = Vec::with_capacity((meta.len() as usize).min(16 * 1024 * 1024));
    file.take(limit.saturating_add(1)).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过{label}大小上限 {} 字节 / Exceeds {label} size limit",
            clean_display_path(path),
            limit
        )));
    }
    Ok(data)
}

// ---------------------------------------------------------------------------
// IPS Encoder & Decoder
// ---------------------------------------------------------------------------

fn push_u24_be(out: &mut Vec<u8>, val: usize) {
    out.push(((val >> 16) & 0xFF) as u8);
    out.push(((val >> 8) & 0xFF) as u8);
    out.push((val & 0xFF) as u8);
}

fn read_u24_be(data: &[u8], pos: usize) -> Option<usize> {
    let b = data.get(pos..pos + 3)?;
    Some(((b[0] as usize) << 16) | ((b[1] as usize) << 8) | (b[2] as usize))
}

fn read_u16_be(data: &[u8], pos: usize) -> Option<u16> {
    let b: [u8; 2] = data.get(pos..pos + 2)?.try_into().ok()?;
    Some(u16::from_be_bytes(b))
}

fn emit_ips_normal_record(
    patch: &mut Vec<u8>,
    target: &[u8],
    mut start: usize,
    end: usize,
    hunk_count: &mut usize,
) -> CoreResult<()> {
    while start < end {
        if start == IPS_EOF_OFFSET {
            start -= 1;
        }
        if start > IPS_MAX_OFFSET {
            return Err(CoreError::FileTooLarge(
                "IPS 补丁偏移超出 24 位上限 (16 MiB) / IPS offset exceeds 24-bit limit".into(),
            ));
        }
        let chunk_len = (end - start).min(0xFFFF);
        push_u24_be(patch, start);
        patch.extend_from_slice(&(chunk_len as u16).to_be_bytes());
        patch.extend_from_slice(&target[start..start + chunk_len]);
        *hunk_count += 1;
        start += chunk_len;
    }
    Ok(())
}

fn emit_ips_rle_record(
    patch: &mut Vec<u8>,
    target: &[u8],
    mut start: usize,
    mut count: usize,
    byte: u8,
    hunk_count: &mut usize,
) -> CoreResult<()> {
    if start == IPS_EOF_OFFSET {
        // Avoid emitting the "EOF" sentinel as a record offset by absorbing the previous byte
        // plus the first run byte into a tiny 2-byte normal record.
        let prefix_end = (start + 1).min(target.len());
        emit_ips_normal_record(patch, target, start - 1, prefix_end, hunk_count)?;
        start = prefix_end;
        count = count.saturating_sub(1);
    }
    while count > 0 {
        if start > IPS_MAX_OFFSET {
            return Err(CoreError::FileTooLarge(
                "IPS 补丁偏移超出 24 位上限 (16 MiB) / IPS offset exceeds 24-bit limit".into(),
            ));
        }
        if start == IPS_EOF_OFFSET {
            let prefix_end = (start + 1).min(target.len());
            emit_ips_normal_record(patch, target, start - 1, prefix_end, hunk_count)?;
            start = prefix_end;
            count = count.saturating_sub(1);
            continue;
        }
        let run = count.min(0xFFFF);
        push_u24_be(patch, start);
        patch.extend_from_slice(&0u16.to_be_bytes()); // RLE marker
        patch.extend_from_slice(&(run as u16).to_be_bytes());
        patch.push(byte);
        *hunk_count += 1;
        start += run;
        count -= run;
    }
    Ok(())
}

fn encode_ips_bytes(source: &[u8], target: &[u8]) -> CoreResult<(Vec<u8>, usize)> {
    if source.len() > IPS_MAX_FILE_BYTES || target.len() > IPS_MAX_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "IPS 补丁仅支持不超过 16 MiB 的文件，大文件请使用 BPS 格式 / IPS supports files up to 16 MiB"
                .into(),
        ));
    }
    if target.len() < source.len() && target.len() > IPS_MAX_OFFSET {
        return Err(CoreError::FileTooLarge(
            "IPS 截断长度超出 24 位上限 / IPS truncation size exceeds 24-bit limit".into(),
        ));
    }

    let mut patch = Vec::with_capacity(256);
    patch.extend_from_slice(IPS_HEADER);
    let mut hunk_count = 0usize;

    // Collect contiguous differing spans across [0, target.len()).
    // Coalesce tiny equal gaps (<= 5 bytes) to avoid paying a 5-byte record header.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < target.len() {
        let differs = i >= source.len() || target[i] != source[i];
        if !differs {
            i += 1;
            continue;
        }
        let start = i;
        while i < target.len() && (i >= source.len() || target[i] != source[i]) {
            i += 1;
        }
        let end = i;
        if let Some(last) = spans.last_mut() {
            if start.saturating_sub(last.1) <= 5 {
                last.1 = end;
                continue;
            }
        }
        spans.push((start, end));
    }

    // Emit each span while splitting out RLE runs of >= IPS_RLE_MIN_RUN identical bytes.
    for (span_start, span_end) in spans {
        let mut cursor = span_start;
        let mut lit_start = span_start;
        while cursor < span_end {
            let b = target[cursor];
            let mut run_end = cursor + 1;
            while run_end < span_end && target[run_end] == b {
                run_end += 1;
            }
            let run_len = run_end - cursor;
            if run_len >= IPS_RLE_MIN_RUN {
                if lit_start < cursor {
                    emit_ips_normal_record(&mut patch, target, lit_start, cursor, &mut hunk_count)?;
                }
                emit_ips_rle_record(&mut patch, target, cursor, run_len, b, &mut hunk_count)?;
                cursor = run_end;
                lit_start = run_end;
            } else {
                cursor = run_end;
            }
        }
        if lit_start < span_end {
            emit_ips_normal_record(&mut patch, target, lit_start, span_end, &mut hunk_count)?;
        }
    }

    patch.extend_from_slice(IPS_EOF);
    if target.len() < source.len() {
        push_u24_be(&mut patch, target.len());
    }

    Ok((patch, hunk_count))
}

fn decode_ips_bytes(source: &[u8], patch: &[u8]) -> CoreResult<(Vec<u8>, usize)> {
    if patch.len() < IPS_HEADER.len() + IPS_EOF.len() || &patch[..5] != IPS_HEADER {
        return Err(CoreError::InvalidInput(
            "无效的 IPS 补丁头（缺少 PATCH 魔数）/ Invalid IPS header".into(),
        ));
    }

    let mut out = source.to_vec();
    let mut pos = 5usize;
    let mut applied_hunks = 0usize;

    while pos + 3 <= patch.len() {
        if &patch[pos..pos + 3] == IPS_EOF {
            pos += 3;
            if pos == patch.len() {
                return Ok((out, applied_hunks));
            }
            if pos + 3 == patch.len() {
                let trunc_size = read_u24_be(patch, pos).unwrap_or(0);
                if trunc_size as u64 > MAX_HEX_EDIT_FILE_BYTES {
                    return Err(CoreError::FileTooLarge(
                        "IPS 截断目标大小超过限制 / IPS truncated target exceeds size limit".into(),
                    ));
                }
                out.resize(trunc_size, 0);
                return Ok((out, applied_hunks));
            }
            return Err(CoreError::InvalidInput(
                "IPS 补丁 EOF 标记后存在无效尾部数据 / Trailing bytes after IPS EOF".into(),
            ));
        }

        let offset = read_u24_be(patch, pos).ok_or_else(|| {
            CoreError::InvalidInput("IPS 记录偏移截断 / Truncated IPS record offset".into())
        })?;
        pos += 3;

        let size = read_u16_be(patch, pos).ok_or_else(|| {
            CoreError::InvalidInput("IPS 记录长度截断 / Truncated IPS record size".into())
        })? as usize;
        pos += 2;

        if size == 0 {
            let rle_len = read_u16_be(patch, pos).ok_or_else(|| {
                CoreError::InvalidInput("IPS RLE 长度截断 / Truncated IPS RLE length".into())
            })? as usize;
            pos += 2;
            let &val = patch.get(pos).ok_or_else(|| {
                CoreError::InvalidInput("IPS RLE 字节截断 / Truncated IPS RLE value".into())
            })?;
            pos += 1;
            if rle_len == 0 {
                return Err(CoreError::InvalidInput(
                    "IPS RLE 记录长度不能为 0 / IPS RLE length cannot be zero".into(),
                ));
            }
            let end = offset.checked_add(rle_len).ok_or_else(|| {
                CoreError::InvalidInput("IPS RLE 范围溢出 / IPS RLE range overflow".into())
            })?;
            if end as u64 > MAX_HEX_EDIT_FILE_BYTES {
                return Err(CoreError::FileTooLarge(
                    "IPS 输出大小超过限制 / IPS output exceeds 128 MB limit".into(),
                ));
            }
            if end > out.len() {
                out.resize(end, 0);
            }
            out[offset..end].fill(val);
        } else {
            let payload_end = pos.checked_add(size).ok_or_else(|| {
                CoreError::InvalidInput("IPS 数据长度溢出 / IPS payload size overflow".into())
            })?;
            let payload = patch.get(pos..payload_end).ok_or_else(|| {
                CoreError::InvalidInput("IPS 记录数据截断 / Truncated IPS record payload".into())
            })?;
            pos = payload_end;
            let end = offset.checked_add(size).ok_or_else(|| {
                CoreError::InvalidInput("IPS 写入范围溢出 / IPS write range overflow".into())
            })?;
            if end as u64 > MAX_HEX_EDIT_FILE_BYTES {
                return Err(CoreError::FileTooLarge(
                    "IPS 输出大小超过限制 / IPS output exceeds 128 MB limit".into(),
                ));
            }
            if end > out.len() {
                out.resize(end, 0);
            }
            out[offset..end].copy_from_slice(payload);
        }
        applied_hunks += 1;
    }

    Err(CoreError::InvalidInput(
        "IPS 补丁缺少 EOF 结束标记 / Missing IPS EOF footer".into(),
    ))
}

// ---------------------------------------------------------------------------
// BPS (`BPS1`) Encoder & Decoder
// ---------------------------------------------------------------------------

fn bps_write_number(out: &mut Vec<u8>, mut data: u64) {
    loop {
        let x = (data & 0x7F) as u8;
        data >>= 7;
        if data == 0 {
            out.push(0x80 | x);
            break;
        }
        out.push(x);
        data -= 1;
    }
}

fn bps_read_number(data: &[u8], pos: &mut usize) -> CoreResult<u64> {
    let mut result = 0u64;
    let mut shift = 1u64;
    for _ in 0..10 {
        let &byte = data.get(*pos).ok_or_else(|| {
            CoreError::InvalidInput("BPS 变长整数截断 / Truncated BPS variable-length integer".into())
        })?;
        *pos += 1;
        let term = u64::from(byte & 0x7F).checked_mul(shift).ok_or_else(|| {
            CoreError::InvalidInput("BPS 变长整数溢出 / BPS variable-length integer overflow".into())
        })?;
        result = result.checked_add(term).ok_or_else(|| {
            CoreError::InvalidInput("BPS 变长整数溢出 / BPS variable-length integer overflow".into())
        })?;
        if (byte & 0x80) != 0 {
            return Ok(result);
        }
        shift = shift.checked_shl(7).ok_or_else(|| {
            CoreError::InvalidInput("BPS 变长整数溢出 / BPS variable-length integer overflow".into())
        })?;
        result = result.checked_add(shift).ok_or_else(|| {
            CoreError::InvalidInput("BPS 变长整数溢出 / BPS variable-length integer overflow".into())
        })?;
    }
    Err(CoreError::InvalidInput(
        "BPS 变长整数超出 64 位范围 / BPS variable-length integer too long".into(),
    ))
}

fn bps_encode_signed(delta: i64) -> u64 {
    if delta < 0 {
        ((delta.unsigned_abs()) << 1) | 1
    } else {
        (delta as u64) << 1
    }
}

fn bps_decode_signed(raw: u64) -> CoreResult<i64> {
    let mag = raw >> 1;
    if (raw & 1) != 0 {
        if mag == (i64::MAX as u64) + 1 {
            Ok(i64::MIN)
        } else if mag <= i64::MAX as u64 {
            Ok(-(mag as i64))
        } else {
            Err(CoreError::InvalidInput(
                "BPS 有符号偏移溢出 / BPS signed delta overflow".into(),
            ))
        }
    } else if mag <= i64::MAX as u64 {
        Ok(mag as i64)
    } else {
        Err(CoreError::InvalidInput(
            "BPS 有符号偏移溢出 / BPS signed delta overflow".into(),
        ))
    }
}

#[inline]
fn hash_four_bytes(slice: &[u8]) -> usize {
    let v = u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
    (v.wrapping_mul(2_654_435_761) >> 14) as usize
}

fn match_len_bytes(a: &[u8], b: &[u8]) -> usize {
    let max_len = a.len().min(b.len());
    let mut k = 0usize;
    while k + 32 <= max_len && a[k..k + 32] == b[k..k + 32] {
        k += 32;
    }
    while k < max_len && a[k] == b[k] {
        k += 1;
    }
    k
}

fn encode_bps_bytes(source: &[u8], target: &[u8]) -> (Vec<u8>, usize) {
    let mut patch = Vec::with_capacity(64 + target.len().min(64 * 1024));
    patch.extend_from_slice(BPS_HEADER);
    bps_write_number(&mut patch, source.len() as u64);
    bps_write_number(&mut patch, target.len() as u64);
    bps_write_number(&mut patch, 0); // metadata size = 0

    // Direct-mapped 4-byte index over `source` (262,144 slots = 1 MiB) for fast O(N) SourceCopy lookup.
    const TABLE_BITS: usize = 18;
    const TABLE_SIZE: usize = 1 << TABLE_BITS;
    const TABLE_MASK: usize = TABLE_SIZE - 1;
    let index: Vec<u32> = if source.len() >= 4 {
        let mut tbl = vec![u32::MAX; TABLE_SIZE];
        let stride = if source.len() > 8 * 1024 * 1024 { 4 } else { 1 };
        let mut pos = 0usize;
        let limit = source.len() - 3;
        while pos < limit {
            let h = hash_four_bytes(&source[pos..pos + 4]) & TABLE_MASK;
            tbl[h] = pos as u32;
            pos += stride;
        }
        tbl
    } else {
        Vec::new()
    };

    let mut out_pos = 0usize;
    let mut source_rel: i64 = 0;
    let mut literal_buf: Vec<u8> = Vec::new();
    let mut hunk_count = 0usize;

    let flush_literals = |patch: &mut Vec<u8>, literal_buf: &mut Vec<u8>, hunks: &mut usize| {
        if literal_buf.is_empty() {
            return;
        }
        let len = literal_buf.len() as u64;
        bps_write_number(patch, ((len - 1) << 2) | 1); // Action 1: TargetRead
        patch.extend_from_slice(literal_buf);
        literal_buf.clear();
        *hunks += 1;
    };

    while out_pos < target.len() {
        // 1. SourceRead at matching offset (action 0).
        let same_run = if out_pos < source.len() && source[out_pos] == target[out_pos] {
            match_len_bytes(&source[out_pos..], &target[out_pos..])
        } else {
            0
        };
        if same_run >= 4 || (same_run >= 1 && literal_buf.is_empty()) {
            flush_literals(&mut patch, &mut literal_buf, &mut hunk_count);
            bps_write_number(&mut patch, (same_run as u64 - 1) << 2); // Action 0: SourceRead
            out_pos += same_run;
            continue;
        }

        // 2. SourceCopy (action 2) for shifted / moved / duplicated source blocks.
        if !index.is_empty() && out_pos + BPS_MIN_COPY_LEN <= target.len() {
            let mut best_src: Option<usize> = None;
            let mut best_len = 0usize;

            // Candidate A: exact continuation of `source_rel` (common right after insert/delete).
            if source_rel >= 0 && (source_rel as usize) < source.len() {
                let cand = source_rel as usize;
                if source[cand] == target[out_pos] {
                    let m = match_len_bytes(&source[cand..], &target[out_pos..]);
                    if m > best_len {
                        best_len = m;
                        best_src = Some(cand);
                    }
                }
            }

            // Candidate B: 4-byte hash index lookup.
            let h = hash_four_bytes(&target[out_pos..out_pos + 4]) & TABLE_MASK;
            let cand_u32 = index[h];
            if cand_u32 != u32::MAX {
                let cand = cand_u32 as usize;
                if cand < source.len() && source[cand] == target[out_pos] {
                    let m = match_len_bytes(&source[cand..], &target[out_pos..]);
                    if m > best_len {
                        best_len = m;
                        best_src = Some(cand);
                    }
                }
            }

            if let Some(src_pos) = best_src {
                if best_len >= BPS_MIN_COPY_LEN && best_len > same_run {
                    flush_literals(&mut patch, &mut literal_buf, &mut hunk_count);
                    bps_write_number(&mut patch, ((best_len as u64 - 1) << 2) | 2); // Action 2: SourceCopy
                    let delta = (src_pos as i64) - source_rel;
                    bps_write_number(&mut patch, bps_encode_signed(delta));
                    source_rel = (src_pos + best_len) as i64;
                    out_pos += best_len;
                    hunk_count += 1;
                    continue;
                }
            }
        }

        // 3. Accumulate into TargetRead literal run (action 1).
        literal_buf.push(target[out_pos]);
        out_pos += 1;
    }

    flush_literals(&mut patch, &mut literal_buf, &mut hunk_count);

    // Append exact 3x little-endian CRC32 footer.
    let source_crc = crc32fast::hash(source);
    let target_crc = crc32fast::hash(target);
    patch.extend_from_slice(&source_crc.to_le_bytes());
    patch.extend_from_slice(&target_crc.to_le_bytes());
    let patch_crc = crc32fast::hash(&patch);
    patch.extend_from_slice(&patch_crc.to_le_bytes());

    (patch, hunk_count)
}

fn read_u32_le(data: &[u8], pos: usize) -> Option<u32> {
    let b: [u8; 4] = data.get(pos..pos + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

fn decode_bps_bytes(source: &[u8], patch: &[u8]) -> CoreResult<(Vec<u8>, usize)> {
    if patch.len() < BPS_HEADER.len() + BPS_FOOTER_LEN || &patch[..4] != BPS_HEADER {
        return Err(CoreError::InvalidInput(
            "无效的 BPS 补丁头（缺少 BPS1 魔数）/ Invalid BPS1 header".into(),
        ));
    }

    let footer_start = patch.len() - BPS_FOOTER_LEN;
    let expected_source_crc = read_u32_le(patch, footer_start).unwrap_or(0);
    let expected_target_crc = read_u32_le(patch, footer_start + 4).unwrap_or(0);
    let expected_patch_crc = read_u32_le(patch, footer_start + 8).unwrap_or(0);

    // 1. Strict patch CRC32 verification (covers everything before the last 4 bytes).
    let actual_patch_crc = crc32fast::hash(&patch[..patch.len() - 4]);
    if actual_patch_crc != expected_patch_crc {
        return Err(CoreError::InvalidInput(format!(
            "BPS 补丁文件 CRC32 校验失败（期望 {expected_patch_crc:08x}，实际 {actual_patch_crc:08x}）/ BPS patch CRC32 mismatch"
        )));
    }

    // 2. Strict source CRC32 verification.
    let actual_source_crc = crc32fast::hash(source);
    if actual_source_crc != expected_source_crc {
        return Err(CoreError::InvalidInput(format!(
            "BPS 源文件 CRC32 校验失败（期望 {expected_source_crc:08x}，实际 {actual_source_crc:08x}）/ BPS source CRC32 mismatch"
        )));
    }

    let body = &patch[..footer_start];
    let mut pos = 4usize;

    let expected_source_size = bps_read_number(body, &mut pos)?;
    if expected_source_size != source.len() as u64 {
        return Err(CoreError::InvalidInput(format!(
            "BPS 源文件大小不匹配（期望 {expected_source_size} B，实际 {} B）/ BPS source size mismatch",
            source.len()
        )));
    }

    let target_size_u64 = bps_read_number(body, &mut pos)?;
    if target_size_u64 > MAX_HEX_EDIT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "BPS 目标文件大小超过 128 MB 上限 / BPS target size exceeds 128 MB limit".into(),
        ));
    }
    let target_size = target_size_u64 as usize;

    let metadata_size_u64 = bps_read_number(body, &mut pos)?;
    let metadata_size = usize::try_from(metadata_size_u64).map_err(|_| {
        CoreError::InvalidInput("BPS 元数据长度溢出 / BPS metadata size overflow".into())
    })?;
    pos = pos.checked_add(metadata_size).ok_or_else(|| {
        CoreError::InvalidInput("BPS 元数据长度溢出 / BPS metadata offset overflow".into())
    })?;
    if pos > body.len() {
        return Err(CoreError::InvalidInput(
            "BPS 元数据越界截断 / Truncated BPS metadata".into(),
        ));
    }

    let mut output = Vec::with_capacity(target_size.min(16 * 1024 * 1024));
    let mut source_rel: i64 = 0;
    let mut target_rel: i64 = 0;
    let mut applied_hunks = 0usize;

    while pos < body.len() {
        let action_raw = bps_read_number(body, &mut pos)?;
        let command = action_raw & 3;
        let length_u64 = (action_raw >> 2).checked_add(1).ok_or_else(|| {
            CoreError::InvalidInput("BPS 指令长度溢出 / BPS action length overflow".into())
        })?;
        let length = usize::try_from(length_u64).map_err(|_| {
            CoreError::InvalidInput("BPS 指令长度越界 / BPS action length too large".into())
        })?;
        let new_out_len = output.len().checked_add(length).ok_or_else(|| {
            CoreError::InvalidInput("BPS 输出长度溢出 / BPS output length overflow".into())
        })?;
        if new_out_len > target_size {
            return Err(CoreError::InvalidInput(
                "BPS 指令输出超出声明的目标文件大小 / BPS output exceeds declared target size"
                    .into(),
            ));
        }

        match command {
            0 => {
                // SourceRead
                let start = output.len();
                let end = start.checked_add(length).ok_or_else(|| {
                    CoreError::InvalidInput("BPS SourceRead 范围溢出".into())
                })?;
                let slice = source.get(start..end).ok_or_else(|| {
                    CoreError::InvalidInput(
                        "BPS SourceRead 超出源文件范围 / BPS SourceRead out of bounds".into(),
                    )
                })?;
                output.extend_from_slice(slice);
            }
            1 => {
                // TargetRead
                let end = pos.checked_add(length).ok_or_else(|| {
                    CoreError::InvalidInput("BPS TargetRead 范围溢出".into())
                })?;
                let slice = body.get(pos..end).ok_or_else(|| {
                    CoreError::InvalidInput(
                        "BPS TargetRead 数据截断 / Truncated BPS TargetRead payload".into(),
                    )
                })?;
                pos = end;
                output.extend_from_slice(slice);
                applied_hunks += 1;
            }
            2 => {
                // SourceCopy
                let delta_raw = bps_read_number(body, &mut pos)?;
                let delta = bps_decode_signed(delta_raw)?;
                source_rel = source_rel.checked_add(delta).ok_or_else(|| {
                    CoreError::InvalidInput("BPS SourceCopy 相对偏移溢出".into())
                })?;
                if source_rel < 0 {
                    return Err(CoreError::InvalidInput(
                        "BPS SourceCopy 偏移为负 / Negative BPS SourceCopy offset".into(),
                    ));
                }
                let start = source_rel as usize;
                let end = start.checked_add(length).ok_or_else(|| {
                    CoreError::InvalidInput("BPS SourceCopy 范围溢出".into())
                })?;
                let slice = source.get(start..end).ok_or_else(|| {
                    CoreError::InvalidInput(
                        "BPS SourceCopy 超出源文件范围 / BPS SourceCopy out of bounds".into(),
                    )
                })?;
                output.extend_from_slice(slice);
                source_rel = end as i64;
                applied_hunks += 1;
            }
            3 => {
                // TargetCopy (byte-by-byte to support overlapping LZ77-style back-references)
                let delta_raw = bps_read_number(body, &mut pos)?;
                let delta = bps_decode_signed(delta_raw)?;
                target_rel = target_rel.checked_add(delta).ok_or_else(|| {
                    CoreError::InvalidInput("BPS TargetCopy 相对偏移溢出".into())
                })?;
                if target_rel < 0 || (target_rel as usize) >= output.len() {
                    return Err(CoreError::InvalidInput(
                        "BPS TargetCopy 偏移越界 / BPS TargetCopy offset out of bounds".into(),
                    ));
                }
                for _ in 0..length {
                    let idx = target_rel as usize;
                    if idx >= output.len() {
                        return Err(CoreError::InvalidInput(
                            "BPS TargetCopy 读取越界 / BPS TargetCopy read out of bounds".into(),
                        ));
                    }
                    let b = output[idx];
                    output.push(b);
                    target_rel += 1;
                }
                applied_hunks += 1;
            }
            _ => unreachable!(),
        }
    }

    if output.len() != target_size {
        return Err(CoreError::InvalidInput(format!(
            "BPS 输出大小与头部声明不一致（期望 {target_size} B，实际 {} B）/ BPS output size mismatch",
            output.len()
        )));
    }

    // 3. Strict target CRC32 verification.
    let actual_target_crc = crc32fast::hash(&output);
    if actual_target_crc != expected_target_crc {
        return Err(CoreError::InvalidInput(format!(
            "BPS 目标文件 CRC32 校验失败（期望 {expected_target_crc:08x}，实际 {actual_target_crc:08x}）/ BPS target CRC32 mismatch"
        )));
    }

    Ok((output, applied_hunks))
}

/// Exports a standard binary diff patch (`"ips"` or `"bps"`) transforming `source_path` into
/// `target_path`, writing the patch atomically to `patch_path`.
pub fn export_binary_patch(
    source_path: &str,
    target_path: &str,
    patch_path: &str,
    format: &str,
) -> CoreResult<BinaryPatchReport> {
    let fmt = format.trim().to_ascii_lowercase();
    if fmt != "ips" && fmt != "bps" {
        return Err(CoreError::InvalidInput(format!(
            "不支持的补丁格式 '{format}'，仅支持 ips 或 bps / Unsupported patch format '{format}'"
        )));
    }

    let source_p = Path::new(source_path);
    let target_p = Path::new(target_path);
    let patch_p = Path::new(patch_path);
    validate_path(patch_p)?;

    let limit = if fmt == "ips" {
        IPS_MAX_FILE_BYTES as u64
    } else {
        MAX_HEX_EDIT_FILE_BYTES
    };
    let source = read_bounded_bytes(source_p, limit, "补丁源文件")?;
    let target = read_bounded_bytes(target_p, limit, "补丁目标文件")?;

    let (patch_bytes, hunk_count) = if fmt == "ips" {
        encode_ips_bytes(&source, &target)?
    } else {
        encode_bps_bytes(&source, &target)
    };

    atomic_write_bytes(patch_p, &patch_bytes)?;

    let source_crc32 = format!("{:08x}", crc32fast::hash(&source));
    let target_crc32 = format!("{:08x}", crc32fast::hash(&target));
    let patch_crc32 = format!("{:08x}", crc32fast::hash(&patch_bytes));
    let patch_sha256 = sha256_hex(&patch_bytes);

    Ok(BinaryPatchReport {
        format: fmt,
        patch_path: clean_display_path(patch_p),
        source_size: source.len() as u64,
        target_size: target.len() as u64,
        patch_size: patch_bytes.len() as u64,
        hunk_count,
        source_crc32,
        target_crc32,
        patch_crc32,
        patch_sha256,
    })
}

/// Applies an IPS (`PATCH`) or BPS (`BPS1`) binary patch to `source_path` and atomically writes
/// the reconstructed output to `output_path`.
///
/// For BPS patches, source, target, and patch CRC32 checksums are strictly verified before writing
/// any bytes to `output_path`.
pub fn apply_binary_patch(
    source_path: &str,
    patch_path: &str,
    output_path: &str,
) -> CoreResult<BinaryPatchApplyReport> {
    let source_p = Path::new(source_path);
    let patch_p = Path::new(patch_path);
    let out_p = Path::new(output_path);
    validate_path(out_p)?;

    let source = read_bounded_bytes(source_p, MAX_HEX_EDIT_FILE_BYTES, "补丁源文件")?;
    let patch = read_bounded_bytes(patch_p, MAX_HEX_EDIT_FILE_BYTES, "二进制补丁文件")?;

    let (format, output, applied_hunks, crc_verified) = if patch.starts_with(BPS_HEADER) {
        let (out, hunks) = decode_bps_bytes(&source, &patch)?;
        ("bps".to_string(), out, hunks, true)
    } else if patch.starts_with(IPS_HEADER) {
        let (out, hunks) = decode_ips_bytes(&source, &patch)?;
        ("ips".to_string(), out, hunks, false)
    } else {
        return Err(CoreError::InvalidInput(
            "无法识别的二进制补丁格式（仅支持 PATCH/IPS 与 BPS1）/ Unrecognized binary patch header"
                .into(),
        ));
    };

    atomic_write_bytes(out_p, &output)?;
    let output_crc32 = format!("{:08x}", crc32fast::hash(&output));
    let output_sha256 = sha256_hex(&output);

    Ok(BinaryPatchApplyReport {
        format,
        output_path: clean_display_path(out_p),
        source_size: source.len() as u64,
        output_size: output.len() as u64,
        applied_hunks,
        crc_verified,
        output_crc32,
        output_sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_hex_patch_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ips_roundtrip_handles_normal_rle_extend_and_truncate() {
        let dir = tmp_dir("ips_rt");
        let src_p = dir.join("src.bin");
        let dst_p = dir.join("dst.bin");
        let patch_p = dir.join("diff.ips");
        let out_p = dir.join("out.bin");

        // 1. Replace + RLE (>= 8 identical bytes) + extend past source EOF
        let src: Vec<u8> = (0u8..64).collect();
        let mut dst = src.clone();
        dst[4..7].copy_from_slice(&[0xDE, 0xAD, 0xBE]);
        dst[20..40].fill(0xAA); // 20-byte run -> RLE record
        dst.extend_from_slice(&[0x55; 12]); // extend + RLE

        std::fs::write(&src_p, &src).unwrap();
        std::fs::write(&dst_p, &dst).unwrap();

        let exp = export_binary_patch(
            src_p.to_str().unwrap(),
            dst_p.to_str().unwrap(),
            patch_p.to_str().unwrap(),
            "ips",
        )
        .unwrap();
        assert_eq!(exp.format, "ips");
        assert!(exp.hunk_count >= 3);

        let raw_patch = std::fs::read(&patch_p).unwrap();
        assert!(raw_patch.starts_with(b"PATCH"));
        assert!(raw_patch.ends_with(b"EOF"));
        // Verify RLE record (0x0000 length) was actually emitted
        assert!(raw_patch.windows(5).any(|w| w[0] == 0 && w[1] == 0 && w[4] == 0xAA));

        let app = apply_binary_patch(
            src_p.to_str().unwrap(),
            patch_p.to_str().unwrap(),
            out_p.to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(app.format, "ips");
        assert!(!app.crc_verified);
        assert_eq!(std::fs::read(&out_p).unwrap(), dst);

        // 2. Truncation footer when target < source
        let short_dst = dst[..32].to_vec();
        std::fs::write(&dst_p, &short_dst).unwrap();
        export_binary_patch(
            src_p.to_str().unwrap(),
            dst_p.to_str().unwrap(),
            patch_p.to_str().unwrap(),
            "ips",
        )
        .unwrap();
        let trunc_patch = std::fs::read(&patch_p).unwrap();
        // Last 6 bytes must be "EOF" + 24-bit big-endian 32 (0x000020)
        assert_eq!(&trunc_patch[trunc_patch.len() - 6..], b"EOF\x00\x00\x20");

        apply_binary_patch(
            src_p.to_str().unwrap(),
            patch_p.to_str().unwrap(),
            out_p.to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(std::fs::read(&out_p).unwrap(), short_dst);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bps_roundtrip_uses_source_copy_and_rejects_crc32_tampering() {
        let dir = tmp_dir("bps_rt");
        let src_p = dir.join("src.bin");
        let dst_p = dir.join("dst.bin");
        let patch_p = dir.join("diff.bps");
        let out_p = dir.join("out.bin");

        // Build deterministic source and insert bytes in the middle so SourceCopy fires
        let mut src = Vec::with_capacity(4096);
        let mut x: u32 = 0x1234_5678;
        for _ in 0..4096 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            src.push((x & 0xFF) as u8);
        }
        let mut dst = src.clone();
        dst.splice(1000..1000, b"INSERTED_BLOCK_PAYLOAD".iter().copied());
        dst[2500] ^= 0xFF;
        dst.drain(3200..3216);

        std::fs::write(&src_p, &src).unwrap();
        std::fs::write(&dst_p, &dst).unwrap();

        let exp = export_binary_patch(
            src_p.to_str().unwrap(),
            dst_p.to_str().unwrap(),
            patch_p.to_str().unwrap(),
            "bps",
        )
        .unwrap();
        assert_eq!(exp.format, "bps");
        // Compact BPS patch with SourceCopy must be far smaller than target size
        assert!(exp.patch_size < 200, "expected compact BPS patch, got {} B", exp.patch_size);

        let app = apply_binary_patch(
            src_p.to_str().unwrap(),
            patch_p.to_str().unwrap(),
            out_p.to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(app.format, "bps");
        assert!(app.crc_verified);
        assert_eq!(std::fs::read(&out_p).unwrap(), dst);

        // Tamper 1: flip a bit inside the patch payload -> patch CRC32 mismatch rejected
        let mut tampered_patch = std::fs::read(&patch_p).unwrap();
        tampered_patch[6] ^= 0x01;
        let bad_patch_p = dir.join("tampered.bps");
        let bad_out_p = dir.join("bad_out.bin");
        std::fs::write(&bad_patch_p, &tampered_patch).unwrap();
        let err = apply_binary_patch(
            src_p.to_str().unwrap(),
            bad_patch_p.to_str().unwrap(),
            bad_out_p.to_str().unwrap(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("CRC32"));
        assert!(!bad_out_p.exists());

        // Tamper 2: wrong source file -> source CRC32 mismatch rejected
        let mut wrong_src = src.clone();
        wrong_src[0] ^= 0x80;
        let wrong_src_p = dir.join("wrong_src.bin");
        std::fs::write(&wrong_src_p, &wrong_src).unwrap();
        let err2 = apply_binary_patch(
            wrong_src_p.to_str().unwrap(),
            patch_p.to_str().unwrap(),
            bad_out_p.to_str().unwrap(),
        )
        .unwrap_err();
        assert!(err2.to_string().contains("CRC32"));
        assert!(!bad_out_p.exists());

        // Tamper 3: forge valid patch CRC32 with corrupted target CRC32 -> target CRC32 mismatch rejected
        let mut forged = std::fs::read(&patch_p).unwrap();
        let n = forged.len();
        forged[n - 8] ^= 0xFF; // corrupt target CRC32
        let new_patch_crc = crc32fast::hash(&forged[..n - 4]);
        forged[n - 4..].copy_from_slice(&new_patch_crc.to_le_bytes());
        let forged_p = dir.join("forged_target_crc.bps");
        std::fs::write(&forged_p, &forged).unwrap();
        let err3 = apply_binary_patch(
            src_p.to_str().unwrap(),
            forged_p.to_str().unwrap(),
            bad_out_p.to_str().unwrap(),
        )
        .unwrap_err();
        assert!(err3.to_string().contains("CRC32"));
        assert!(!bad_out_p.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bps_vlq_roundtrips_boundary_values() {
        for &v in &[0u64, 1, 127, 128, 129, 255, 256, 16383, 16384, 16512, 1_048_576, u32::MAX as u64] {
            let mut buf = Vec::new();
            bps_write_number(&mut buf, v);
            let mut pos = 0;
            let got = bps_read_number(&buf, &mut pos).unwrap();
            assert_eq!(got, v);
            assert_eq!(pos, buf.len());
        }
    }

    #[test]
    fn ips_avoids_eof_sentinel_offset_and_rejects_malformed_patches() {
        // Place differing bytes + RLE run starting exactly at offset 0x454F46 ("EOF").
        let len = IPS_EOF_OFFSET + 32;
        let source = vec![0x11u8; len];
        let mut target = source.clone();
        target[IPS_EOF_OFFSET..IPS_EOF_OFFSET + 16].fill(0x77);
        let (patch, hunks) = encode_ips_bytes(&source, &target).unwrap();
        assert!(hunks >= 2);
        let (rebuilt, _) = decode_ips_bytes(&source, &patch).unwrap();
        assert_eq!(rebuilt, target);

        // Missing EOF / bad header rejected
        assert!(decode_ips_bytes(&[1, 2, 3], b"NOTIPS").is_err());
        assert!(decode_ips_bytes(&[1, 2, 3], b"PATCH\x00\x00\x00\x00\x01\xFF").is_err());
    }

    #[test]
    fn bps_decoder_supports_overlapping_target_copy_and_empty_source() {
        // Build a valid BPS1 patch manually using TargetRead("AB") + overlapping TargetCopy(len=6, delta=0)
        // which produces "ABABABAB" from an empty source.
        let source: &[u8] = &[];
        let expected = b"ABABABAB";
        let mut patch = Vec::new();
        patch.extend_from_slice(BPS_HEADER);
        bps_write_number(&mut patch, 0); // source_size
        bps_write_number(&mut patch, expected.len() as u64); // target_size
        bps_write_number(&mut patch, 0); // metadata_size
        bps_write_number(&mut patch, ((2 - 1) << 2) | 1); // TargetRead len=2
        patch.extend_from_slice(b"AB");
        bps_write_number(&mut patch, ((6 - 1) << 2) | 3); // TargetCopy len=6
        bps_write_number(&mut patch, bps_encode_signed(0)); // delta=0 -> starts at target[0]
        patch.extend_from_slice(&crc32fast::hash(source).to_le_bytes());
        patch.extend_from_slice(&crc32fast::hash(expected).to_le_bytes());
        let pcrc = crc32fast::hash(&patch);
        patch.extend_from_slice(&pcrc.to_le_bytes());

        let (out, hunks) = decode_bps_bytes(source, &patch).unwrap();
        assert_eq!(out, expected);
        assert_eq!(hunks, 2);

        // Roundtrip empty -> nonempty and nonempty -> empty
        let (p1, _) = encode_bps_bytes(&[], b"hello world");
        assert_eq!(decode_bps_bytes(&[], &p1).unwrap().0, b"hello world");
        let (p2, _) = encode_bps_bytes(b"hello world", &[]);
        assert_eq!(decode_bps_bytes(b"hello world", &p2).unwrap().0, b"");
    }
}
