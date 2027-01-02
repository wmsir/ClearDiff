//! 3-Way Hex / Binary comparison and byte-level auto-merge.
//!
//! Compares a common `base` binary against `left` and `right` variants at matching byte offsets,
//! classifying every byte position as equal, cleanly auto-merged from one or both sides, or
//! conflicting, and supports atomic full-file merging with configurable conflict policy and
//! manual byte overrides.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use cleardiff_core::{
    atomic_write_bytes, clean_display_path, sha256_hex, validate_path, CoreError, CoreResult,
};
use serde::{Deserialize, Serialize};

use crate::{
    read_slice_at, HexBytePatch, MAX_HEX_EDIT_FILE_BYTES, MAX_HEX_PAGE_BYTES,
};

/// Per-byte classification in a 3-way binary comparison (`base` vs `left` vs `right`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HexThreeWayByteStatus {
    /// `base == left == right`.
    Equal,
    /// Only `left` diverged from `base` (`right == base`); auto-picks `left`.
    AutoLeft,
    /// Only `right` diverged from `base` (`left == base`); auto-picks `right`.
    AutoRight,
    /// Both `left` and `right` diverged from `base` to the exact same value (`left == right != base`).
    AutoBothSame,
    /// Both `left` and `right` diverged from `base` differently (`left != right`).
    Conflict,
}

/// Paginated 3-way hex comparison window with merged preview and per-byte conflict metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexThreeWayPage {
    pub offset: u64,
    pub page_size: usize,
    pub base_size: u64,
    pub left_size: u64,
    pub right_size: u64,
    pub base_bytes: Vec<u8>,
    pub left_bytes: Vec<u8>,
    pub right_bytes: Vec<u8>,
    pub merged_bytes: Vec<u8>,
    pub statuses: Vec<HexThreeWayByteStatus>,
    pub conflict_offsets: Vec<u64>,
}

/// Summary returned after atomically writing a 3-way merged binary file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexThreeWayMergeReport {
    pub output_path: String,
    pub output_size: u64,
    pub equal_bytes: u64,
    pub auto_left_bytes: u64,
    pub auto_right_bytes: u64,
    pub conflict_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConflictPolicy {
    Left,
    Right,
    Base,
}

impl ConflictPolicy {
    fn parse(raw: &str) -> CoreResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "base" => Ok(Self::Base),
            other => Err(CoreError::InvalidInput(format!(
                "无效的冲突策略 '{other}'，仅支持 left / right / base / Invalid conflict policy '{other}'"
            ))),
        }
    }
}

#[inline]
fn classify_three_way_byte(
    b: Option<u8>,
    l: Option<u8>,
    r: Option<u8>,
    policy: ConflictPolicy,
) -> (HexThreeWayByteStatus, Option<u8>) {
    if l == r {
        if l == b {
            (HexThreeWayByteStatus::Equal, l)
        } else {
            (HexThreeWayByteStatus::AutoBothSame, l)
        }
    } else if r == b {
        (HexThreeWayByteStatus::AutoLeft, l)
    } else if l == b {
        (HexThreeWayByteStatus::AutoRight, r)
    } else {
        let picked = match policy {
            ConflictPolicy::Left => l,
            ConflictPolicy::Right => r,
            ConflictPolicy::Base => b,
        };
        (HexThreeWayByteStatus::Conflict, picked)
    }
}

fn finalize_merged_opt_bytes(mut merged_opt: Vec<Option<u8>>) -> Vec<u8> {
    while matches!(merged_opt.last(), Some(None)) {
        merged_opt.pop();
    }
    merged_opt.into_iter().map(|v| v.unwrap_or(0)).collect()
}

fn validate_existing_file(raw: &str) -> CoreResult<&Path> {
    let path = Path::new(raw);
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(clean_display_path(path)));
    }
    Ok(path)
}

fn read_bounded_file(path: &Path) -> CoreResult<Vec<u8>> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_HEX_EDIT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过三向二进制合并大小上限 128 MB / Exceeds 128 MB 3-way hex merge limit",
            clean_display_path(path)
        )));
    }
    let file = File::open(path)?;
    let mut buf = Vec::with_capacity((meta.len() as usize).min(16 * 1024 * 1024));
    file.take(MAX_HEX_EDIT_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_HEX_EDIT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过三向二进制合并大小上限 128 MB / Exceeds 128 MB 3-way hex merge limit",
            clean_display_path(path)
        )));
    }
    Ok(buf)
}

/// Reads an aligned page from `base_path`, `left_path`, and `right_path` at `offset`,
/// classifies every byte position, records all conflict offsets in the page, and returns
/// a merged preview (defaulting conflicts to `left`).
pub fn read_hex_three_way_page(
    base_path: &str,
    left_path: &str,
    right_path: &str,
    offset: u64,
    page_size: usize,
) -> CoreResult<HexThreeWayPage> {
    let base_p = validate_existing_file(base_path)?;
    let left_p = validate_existing_file(left_path)?;
    let right_p = validate_existing_file(right_path)?;
    let clamped_size = page_size.clamp(16, MAX_HEX_PAGE_BYTES);

    let (base_size, base_bytes) = read_slice_at(base_p, offset, clamped_size)?;
    let (left_size, left_bytes) = read_slice_at(left_p, offset, clamped_size)?;
    let (right_size, right_bytes) = read_slice_at(right_p, offset, clamped_size)?;

    let page_len = base_bytes
        .len()
        .max(left_bytes.len())
        .max(right_bytes.len());

    let mut statuses = Vec::with_capacity(page_len);
    let mut conflict_offsets = Vec::new();
    let mut merged_opt = Vec::with_capacity(page_len);

    for i in 0..page_len {
        let b = base_bytes.get(i).copied();
        let l = left_bytes.get(i).copied();
        let r = right_bytes.get(i).copied();
        let (status, picked) = classify_three_way_byte(b, l, r, ConflictPolicy::Left);
        if status == HexThreeWayByteStatus::Conflict {
            conflict_offsets.push(offset.saturating_add(i as u64));
        }
        statuses.push(status);
        merged_opt.push(picked);
    }

    let merged_bytes = finalize_merged_opt_bytes(merged_opt);

    Ok(HexThreeWayPage {
        offset,
        page_size: clamped_size,
        base_size,
        left_size,
        right_size,
        base_bytes,
        left_bytes,
        right_bytes,
        merged_bytes,
        statuses,
        conflict_offsets,
    })
}

/// Performs a full byte-level 3-way merge of `base_path`, `left_path`, and `right_path`,
/// resolving conflicts via `conflict_policy` (`"left"` | `"right"` | `"base"`), applying any
/// `manual_overrides` on top (last override wins on duplicate offsets), and atomically writing
/// the merged output to `output_path`.
///
/// Input and output sizes are strictly capped at [`MAX_HEX_EDIT_FILE_BYTES`] (128 MiB).
/// Convergent edits (`AutoBothSame`, where `left == right != base`) are counted under
/// `equal_bytes` in the returned report so the four byte counters sum to `max(base, left, right)`.
pub fn merge_hex_three_way_file(
    base_path: &str,
    left_path: &str,
    right_path: &str,
    output_path: &str,
    conflict_policy: &str,
    manual_overrides: &[HexBytePatch],
) -> CoreResult<HexThreeWayMergeReport> {
    let base_p = validate_existing_file(base_path)?;
    let left_p = validate_existing_file(left_path)?;
    let right_p = validate_existing_file(right_path)?;
    let out_p = Path::new(output_path);
    validate_path(out_p)?;

    let policy = ConflictPolicy::parse(conflict_policy)?;

    // Validate manual override offsets before allocating or reading large inputs.
    let mut overrides = BTreeMap::new();
    for patch in manual_overrides {
        if patch.offset >= MAX_HEX_EDIT_FILE_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "手动覆盖偏移 0x{:X} 超出 128 MB 上限 / Manual override offset exceeds 128 MB limit",
                patch.offset
            )));
        }
        overrides.insert(patch.offset as usize, patch.value);
    }

    let base_data = read_bounded_file(base_p)?;
    let left_data = read_bounded_file(left_p)?;
    let right_data = read_bounded_file(right_p)?;

    let max_len = base_data.len().max(left_data.len()).max(right_data.len());
    let mut equal_bytes = 0u64;
    let mut auto_left_bytes = 0u64;
    let mut auto_right_bytes = 0u64;
    let mut conflict_bytes = 0u64;

    let mut merged_opt = Vec::with_capacity(max_len);
    for i in 0..max_len {
        let b = base_data.get(i).copied();
        let l = left_data.get(i).copied();
        let r = right_data.get(i).copied();
        let (status, picked) = classify_three_way_byte(b, l, r, policy);
        match status {
            HexThreeWayByteStatus::Equal | HexThreeWayByteStatus::AutoBothSame => {
                equal_bytes += 1;
            }
            HexThreeWayByteStatus::AutoLeft => auto_left_bytes += 1,
            HexThreeWayByteStatus::AutoRight => auto_right_bytes += 1,
            HexThreeWayByteStatus::Conflict => conflict_bytes += 1,
        }
        merged_opt.push(picked);
    }

    for (off, val) in overrides {
        if off >= merged_opt.len() {
            merged_opt.resize(off + 1, None);
        }
        merged_opt[off] = Some(val);
    }

    let merged_bytes = finalize_merged_opt_bytes(merged_opt);
    if merged_bytes.len() as u64 > MAX_HEX_EDIT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "合并输出超过 128 MB 上限 / Merged output exceeds 128 MB limit".into(),
        ));
    }

    atomic_write_bytes(out_p, &merged_bytes)?;
    let sha256 = sha256_hex(&merged_bytes);

    Ok(HexThreeWayMergeReport {
        output_path: clean_display_path(out_p),
        output_size: merged_bytes.len() as u64,
        equal_bytes,
        auto_left_bytes,
        auto_right_bytes,
        conflict_bytes,
        sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_hex_3way_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn three_way_page_classifies_all_five_statuses_and_conflict_offsets() {
        let dir = tmp_dir("page_statuses");
        let base_p = dir.join("base.bin");
        let left_p = dir.join("left.bin");
        let right_p = dir.join("right.bin");

        // Offset 0: Equal (0x10)
        // Offset 1: AutoLeft (base 0x20, left 0xAA, right 0x20)
        // Offset 2: AutoRight (base 0x30, left 0x30, right 0xBB)
        // Offset 3: AutoBothSame (base 0x40, left 0xCC, right 0xCC)
        // Offset 4: Conflict (base 0x50, left 0x11, right 0x22)
        // Offset 5: AutoLeft extend (base None, left 0x99, right None)
        std::fs::write(&base_p, [0x10, 0x20, 0x30, 0x40, 0x50]).unwrap();
        std::fs::write(&left_p, [0x10, 0xAA, 0x30, 0xCC, 0x11, 0x99]).unwrap();
        std::fs::write(&right_p, [0x10, 0x20, 0xBB, 0xCC, 0x22]).unwrap();

        let page = read_hex_three_way_page(
            base_p.to_str().unwrap(),
            left_p.to_str().unwrap(),
            right_p.to_str().unwrap(),
            0,
            64,
        )
        .unwrap();

        assert_eq!(page.offset, 0);
        assert_eq!(page.base_size, 5);
        assert_eq!(page.left_size, 6);
        assert_eq!(page.right_size, 5);
        assert_eq!(
            page.statuses,
            vec![
                HexThreeWayByteStatus::Equal,
                HexThreeWayByteStatus::AutoLeft,
                HexThreeWayByteStatus::AutoRight,
                HexThreeWayByteStatus::AutoBothSame,
                HexThreeWayByteStatus::Conflict,
                HexThreeWayByteStatus::AutoLeft,
            ]
        );
        assert_eq!(page.conflict_offsets, vec![4]);
        assert_eq!(page.merged_bytes, vec![0x10, 0xAA, 0xBB, 0xCC, 0x11, 0x99]);

        // Non-zero offset page reports absolute conflict offsets.
        let page_off = read_hex_three_way_page(
            base_p.to_str().unwrap(),
            left_p.to_str().unwrap(),
            right_p.to_str().unwrap(),
            2,
            16,
        )
        .unwrap();
        assert_eq!(page_off.offset, 2);
        assert_eq!(page_off.conflict_offsets, vec![4]);
        assert_eq!(
            page_off.statuses,
            vec![
                HexThreeWayByteStatus::AutoRight,
                HexThreeWayByteStatus::AutoBothSame,
                HexThreeWayByteStatus::Conflict,
                HexThreeWayByteStatus::AutoLeft,
            ]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn three_way_merge_respects_policies_overrides_and_tail_truncation() {
        let dir = tmp_dir("merge_policies");
        let base_p = dir.join("base.bin");
        let left_p = dir.join("left.bin");
        let right_p = dir.join("right.bin");
        let out_left = dir.join("out_left.bin");
        let out_right = dir.join("out_right.bin");
        let out_base = dir.join("out_base.bin");

        std::fs::write(&base_p, [0x01, 0x02, 0x03, 0x04, 0x05, 0x06]).unwrap();
        // Left edits idx 1 & 3, and truncates idx 5
        std::fs::write(&left_p, [0x01, 0xA2, 0x03, 0xA4, 0xEE]).unwrap();
        // Right edits idx 2 & 3 & 4 (idx 4 matches left 0xEE -> AutoBothSame; idx 5 unchanged -> AutoLeft deletes it)
        std::fs::write(&right_p, [0x01, 0x02, 0xB3, 0xB4, 0xEE, 0x06]).unwrap();

        let rep_l = merge_hex_three_way_file(
            base_p.to_str().unwrap(),
            left_p.to_str().unwrap(),
            right_p.to_str().unwrap(),
            out_left.to_str().unwrap(),
            "left",
            &[],
        )
        .unwrap();
        assert_eq!(rep_l.output_size, 5);
        assert_eq!(rep_l.equal_bytes, 2); // idx 0 (Equal) + idx 4 (AutoBothSame)
        assert_eq!(rep_l.auto_left_bytes, 2); // idx 1 + idx 5 (truncation)
        assert_eq!(rep_l.auto_right_bytes, 1); // idx 2
        assert_eq!(rep_l.conflict_bytes, 1); // idx 3
        let merged_l = std::fs::read(&out_left).unwrap();
        assert_eq!(merged_l, vec![0x01, 0xA2, 0xB3, 0xA4, 0xEE]);
        assert_eq!(rep_l.sha256, sha256_hex(&merged_l));

        let rep_r = merge_hex_three_way_file(
            base_p.to_str().unwrap(),
            left_p.to_str().unwrap(),
            right_p.to_str().unwrap(),
            out_right.to_str().unwrap(),
            "right",
            &[HexBytePatch {
                offset: 3,
                value: 0x77,
            }],
        )
        .unwrap();
        assert_eq!(rep_r.output_size, 5);
        assert_eq!(
            std::fs::read(&out_right).unwrap(),
            vec![0x01, 0xA2, 0xB3, 0x77, 0xEE]
        );

        let rep_b = merge_hex_three_way_file(
            base_p.to_str().unwrap(),
            left_p.to_str().unwrap(),
            right_p.to_str().unwrap(),
            out_base.to_str().unwrap(),
            "base",
            &[],
        )
        .unwrap();
        assert_eq!(rep_b.output_size, 5);
        assert_eq!(
            std::fs::read(&out_base).unwrap(),
            vec![0x01, 0xA2, 0xB3, 0x04, 0xEE]
        );

        // Invalid conflict policy rejected
        assert!(merge_hex_three_way_file(
            base_p.to_str().unwrap(),
            left_p.to_str().unwrap(),
            right_p.to_str().unwrap(),
            out_base.to_str().unwrap(),
            "invalid",
            &[],
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn three_way_handles_empty_files_override_extend_and_path_validation() {
        let dir = tmp_dir("edge_cases");
        let empty = dir.join("empty.bin");
        let out = dir.join("merged.bin");
        std::fs::write(&empty, []).unwrap();

        let page = read_hex_three_way_page(
            empty.to_str().unwrap(),
            empty.to_str().unwrap(),
            empty.to_str().unwrap(),
            0,
            64,
        )
        .unwrap();
        assert!(page.statuses.is_empty());
        assert!(page.merged_bytes.is_empty());
        assert!(page.conflict_offsets.is_empty());

        // Manual override past EOF zero-fills gap and writes target byte cleanly.
        let rep = merge_hex_three_way_file(
            empty.to_str().unwrap(),
            empty.to_str().unwrap(),
            empty.to_str().unwrap(),
            out.to_str().unwrap(),
            "left",
            &[
                HexBytePatch { offset: 3, value: 0xAB },
                HexBytePatch { offset: 3, value: 0xCD }, // last write wins
            ],
        )
        .unwrap();
        assert_eq!(rep.output_size, 4);
        assert_eq!(std::fs::read(&out).unwrap(), vec![0x00, 0x00, 0x00, 0xCD]);

        // Missing file & parent-dir traversal rejected.
        assert!(read_hex_three_way_page(
            dir.join("missing.bin").to_str().unwrap(),
            empty.to_str().unwrap(),
            empty.to_str().unwrap(),
            0,
            64,
        )
        .is_err());
        assert!(merge_hex_three_way_file(
            "../escape.bin",
            empty.to_str().unwrap(),
            empty.to_str().unwrap(),
            out.to_str().unwrap(),
            "left",
            &[],
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
