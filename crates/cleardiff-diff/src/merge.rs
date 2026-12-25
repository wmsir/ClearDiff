use std::time::Duration;

use serde::{Deserialize, Serialize};
use similar::{DiffOp, TextDiff};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MergeHunkKind {
    Equal,
    LeftChanged,
    RightChanged,
    BothSame,
    Conflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MergeResolution {
    AutoMerged,
    Unresolved,
    TakeLeft,
    TakeRight,
    TakeBase,
    TakeLeftRight,
    TakeRightLeft,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeHunk {
    pub id: usize,
    pub kind: MergeHunkKind,
    pub resolution: MergeResolution,
    pub base_start: usize,
    pub left_start: usize,
    pub right_start: usize,
    pub base_lines: Vec<String>,
    pub left_lines: Vec<String>,
    pub right_lines: Vec<String>,
    pub merged_lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreeWayMergeResult {
    pub hunks: Vec<MergeHunk>,
    pub merged_text: String,
    pub conflict_count: usize,
    pub auto_merged_count: usize,
}

/// Comparison options controlling how 3-way merge matches lines against the base ancestor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MergeOptions {
    pub ignore_case: bool,
    pub ignore_whitespace: bool,
}

#[derive(Debug, Clone)]
struct EditRange {
    base_start: usize,
    base_end: usize,
    side_end: usize,
}

fn normalize_merge_line(line: &str, opts: &MergeOptions) -> String {
    let mut s = if opts.ignore_whitespace {
        line.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        line.to_string()
    };
    if opts.ignore_case {
        s = s.to_lowercase();
    }
    s
}

fn collect_edits(base: &[String], side: &[String]) -> Vec<EditRange> {
    let base_refs: Vec<&str> = base.iter().map(String::as_str).collect();
    let side_refs: Vec<&str> = side.iter().map(String::as_str).collect();
    let diff = TextDiff::configure()
        .timeout(Duration::from_secs(3))
        .diff_slices(&base_refs, &side_refs);
    let mut edits = Vec::new();
    for op in diff.ops() {
        match *op {
            DiffOp::Equal { .. } => {}
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => edits.push(EditRange {
                base_start: old_index,
                base_end: old_index + old_len,
                side_end: new_index,
            }),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => edits.push(EditRange {
                base_start: old_index,
                base_end: old_index,
                side_end: new_index + new_len,
            }),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => edits.push(EditRange {
                base_start: old_index,
                base_end: old_index + old_len,
                side_end: new_index + new_len,
            }),
        }
    }
    edits
}

fn to_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(String::from)
        .collect()
}

/// Performs classic 3-way merge (diff3) aligning Left (ours), Base (ancestor), and Right (theirs).
pub fn merge_three_way(left: &str, base: &str, right: &str) -> ThreeWayMergeResult {
    merge_three_way_with_options(left, base, right, &MergeOptions::default())
}

/// Performs 3-way merge (diff3) with optional case-insensitive and whitespace-insensitive matching.
pub fn merge_three_way_with_options(
    left: &str,
    base: &str,
    right: &str,
    opts: &MergeOptions,
) -> ThreeWayMergeResult {
    let left_lines = to_lines(left);
    let base_lines = to_lines(base);
    let right_lines = to_lines(right);

    let use_norm = opts.ignore_case || opts.ignore_whitespace;
    let (norm_vecs, (left_edits, right_edits)) = if use_norm {
        let base_norm: Vec<String> = base_lines
            .iter()
            .map(|l| normalize_merge_line(l, opts))
            .collect();
        let left_norm: Vec<String> = left_lines
            .iter()
            .map(|l| normalize_merge_line(l, opts))
            .collect();
        let right_norm: Vec<String> = right_lines
            .iter()
            .map(|l| normalize_merge_line(l, opts))
            .collect();
        let edits = if base_norm.len() >= 1000 {
            std::thread::scope(|s| {
                let lh = s.spawn(|| collect_edits(&base_norm, &left_norm));
                let r = collect_edits(&base_norm, &right_norm);
                let l = lh.join().unwrap_or_else(|_| collect_edits(&base_norm, &left_norm));
                (l, r)
            })
        } else {
            (
                collect_edits(&base_norm, &left_norm),
                collect_edits(&base_norm, &right_norm),
            )
        };
        (Some((left_norm, right_norm)), edits)
    } else {
        let edits = if base_lines.len() >= 1000 {
            std::thread::scope(|s| {
                let lh = s.spawn(|| collect_edits(&base_lines, &left_lines));
                let r = collect_edits(&base_lines, &right_lines);
                let l = lh.join().unwrap_or_else(|_| collect_edits(&base_lines, &left_lines));
                (l, r)
            })
        } else {
            (
                collect_edits(&base_lines, &left_lines),
                collect_edits(&base_lines, &right_lines),
            )
        };
        (None, edits)
    };

    let mut hunks: Vec<MergeHunk> = Vec::new();
    let mut conflict_count = 0usize;
    let mut auto_merged_count = 0usize;

    let mut li = 0usize;
    let mut ri = 0usize;
    let mut base_pos = 0usize;
    let mut left_pos = 0usize;
    let mut right_pos = 0usize;

    while li < left_edits.len() || ri < right_edits.len() {
        let next_l = left_edits
            .get(li)
            .map(|e| e.base_start)
            .unwrap_or(usize::MAX);
        let next_r = right_edits
            .get(ri)
            .map(|e| e.base_start)
            .unwrap_or(usize::MAX);
        let next_start = next_l.min(next_r);

        // Emit unchanged region before next edit
        if next_start > base_pos {
            let count = next_start - base_pos;
            let b_slice = base_lines[base_pos..next_start].to_vec();
            let l_end = (left_pos + count).min(left_lines.len());
            let r_end = (right_pos + count).min(right_lines.len());
            hunks.push(MergeHunk {
                id: hunks.len(),
                kind: MergeHunkKind::Equal,
                resolution: MergeResolution::AutoMerged,
                base_start: base_pos + 1,
                left_start: left_pos + 1,
                right_start: right_pos + 1,
                base_lines: b_slice.clone(),
                left_lines: left_lines[left_pos..l_end].to_vec(),
                right_lines: right_lines[right_pos..r_end].to_vec(),
                merged_lines: b_slice,
            });
            base_pos = next_start;
            left_pos = l_end;
            right_pos = r_end;
        }

        // Gather all overlapping edits from left and right
        let mut span_base_end = next_start;
        let mut has_left = false;
        let mut has_right = false;
        let mut span_left_end = left_pos;
        let mut span_right_end = right_pos;

        if next_l == next_start {
            span_base_end = span_base_end.max(left_edits[li].base_end);
        }
        if next_r == next_start {
            span_base_end = span_base_end.max(right_edits[ri].base_end);
        }

        loop {
            let mut extended = false;
            while li < left_edits.len() {
                let e = &left_edits[li];
                let overlaps = e.base_start < span_base_end
                    || (e.base_start == span_base_end
                        && (e.base_start == next_start || !has_left && e.base_start == e.base_end));
                if overlaps {
                    has_left = true;
                    if e.base_end > span_base_end {
                        span_base_end = e.base_end;
                        extended = true;
                    }
                    span_left_end = e.side_end;
                    li += 1;
                } else {
                    break;
                }
            }
            while ri < right_edits.len() {
                let e = &right_edits[ri];
                let overlaps = e.base_start < span_base_end
                    || (e.base_start == span_base_end
                        && (e.base_start == next_start
                            || !has_right && e.base_start == e.base_end));
                if overlaps {
                    has_right = true;
                    if e.base_end > span_base_end {
                        span_base_end = e.base_end;
                        extended = true;
                    }
                    span_right_end = e.side_end;
                    ri += 1;
                } else {
                    break;
                }
            }
            if !extended {
                break;
            }
        }

        // Advance unmodified side cursor proportionally to base span
        let base_delta = span_base_end - base_pos;
        if !has_left {
            span_left_end = (left_pos + base_delta).min(left_lines.len());
        } else if let Some(prev_l) = li.checked_sub(1).and_then(|idx| left_edits.get(idx)) {
            if span_base_end > prev_l.base_end {
                span_left_end =
                    (prev_l.side_end + (span_base_end - prev_l.base_end)).min(left_lines.len());
            }
        }

        if !has_right {
            span_right_end = (right_pos + base_delta).min(right_lines.len());
        } else if let Some(prev_r) = ri.checked_sub(1).and_then(|idx| right_edits.get(idx)) {
            if span_base_end > prev_r.base_end {
                span_right_end =
                    (prev_r.side_end + (span_base_end - prev_r.base_end)).min(right_lines.len());
            }
        }

        let b_seg = base_lines[base_pos..span_base_end].to_vec();
        let l_seg = left_lines[left_pos..span_left_end].to_vec();
        let r_seg = right_lines[right_pos..span_right_end].to_vec();

        let sides_equivalent = if let Some((ref ln, ref rn)) = norm_vecs {
            ln[left_pos..span_left_end] == rn[right_pos..span_right_end]
        } else {
            l_seg == r_seg
        };

        let (kind, resolution, merged_seg) = if has_left && !has_right {
            auto_merged_count += 1;
            (
                MergeHunkKind::LeftChanged,
                MergeResolution::AutoMerged,
                l_seg.clone(),
            )
        } else if !has_left && has_right {
            auto_merged_count += 1;
            (
                MergeHunkKind::RightChanged,
                MergeResolution::AutoMerged,
                r_seg.clone(),
            )
        } else if sides_equivalent {
            auto_merged_count += 1;
            (
                MergeHunkKind::BothSame,
                MergeResolution::AutoMerged,
                l_seg.clone(),
            )
        } else {
            conflict_count += 1;
            let mut markers = Vec::with_capacity(l_seg.len() + r_seg.len() + 3);
            markers.push("<<<<<<< LEFT".to_string());
            markers.extend(l_seg.iter().cloned());
            markers.push("=======".to_string());
            markers.extend(r_seg.iter().cloned());
            markers.push(">>>>>>> RIGHT".to_string());
            (
                MergeHunkKind::Conflict,
                MergeResolution::Unresolved,
                markers,
            )
        };

        hunks.push(MergeHunk {
            id: hunks.len(),
            kind,
            resolution,
            base_start: base_pos + 1,
            left_start: left_pos + 1,
            right_start: right_pos + 1,
            base_lines: b_seg,
            left_lines: l_seg,
            right_lines: r_seg,
            merged_lines: merged_seg,
        });

        base_pos = span_base_end;
        left_pos = span_left_end;
        right_pos = span_right_end;
    }

    // Trailing equal lines
    if base_pos < base_lines.len() {
        let b_slice = base_lines[base_pos..].to_vec();
        let l_slice = if left_pos <= left_lines.len() {
            left_lines[left_pos..].to_vec()
        } else {
            Vec::new()
        };
        let r_slice = if right_pos <= right_lines.len() {
            right_lines[right_pos..].to_vec()
        } else {
            Vec::new()
        };
        hunks.push(MergeHunk {
            id: hunks.len(),
            kind: MergeHunkKind::Equal,
            resolution: MergeResolution::AutoMerged,
            base_start: base_pos + 1,
            left_start: left_pos + 1,
            right_start: right_pos + 1,
            base_lines: b_slice.clone(),
            left_lines: l_slice,
            right_lines: r_slice,
            merged_lines: b_slice,
        });
    }

    let merged_text = hunks
        .iter()
        .flat_map(|h| h.merged_lines.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n");

    ThreeWayMergeResult {
        hunks,
        merged_text,
        conflict_count,
        auto_merged_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_merges_non_overlapping_and_flags_conflicts() {
        let base = "line1\nline2\nline3\nline4\nline5";
        let left = "line1_left\nline2\nline3_conflict_L\nline4\nline5";
        let right = "line1\nline2\nline3_conflict_R\nline4\nline5_right";

        let res = merge_three_way(left, base, right);
        assert_eq!(res.conflict_count, 1);
        assert_eq!(res.auto_merged_count, 2);
        assert!(res.merged_text.contains("line1_left"));
        assert!(res.merged_text.contains("line5_right"));
        assert!(res.merged_text.contains("<<<<<<< LEFT"));
    }

    #[test]
    fn handles_bare_cr_line_endings() {
        let base = "a\rb\rc";
        let left = "a_l\rb\rc";
        let right = "a\rb\rc_r";
        let res = merge_three_way(left, base, right);
        assert_eq!(res.conflict_count, 0);
        assert_eq!(res.merged_text, "a_l\nb\nc_r");
    }

    #[test]
    fn merge_options_ignore_whitespace_and_case_prevent_false_conflicts() {
        let base = "let x = 1;\nlet y = 2;\n";
        let left = "  let   x  =  1;\nlet y = 20;\n";
        let right = "LET X = 1;\nlet y = 2;\n";
        let strict = merge_three_way(left, base, right);
        assert_eq!(strict.conflict_count, 1);

        let relaxed = merge_three_way_with_options(
            left,
            base,
            right,
            &MergeOptions {
                ignore_case: true,
                ignore_whitespace: true,
            },
        );
        assert_eq!(relaxed.conflict_count, 0);
        assert!(relaxed.merged_text.contains("let y = 20;"));
    }
}
