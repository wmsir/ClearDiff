//! Tree-aware structured 3-way semantic merge for JSON, YAML, XML, and TOML.
//!
//! Performs AST-level 3-way merging so key/attribute/section reorderings paired with
//! concurrent edits on distinct fields auto-merge cleanly with zero conflicts, while
//! divergent edits to the same node emit structured conflict records and readable
//! in-place conflict markers. Malformed or unsupported inputs fall back gracefully
//! to line-based [`crate::merge::merge_three_way`].

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use cleardiff_core::CoreResult;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use similar::{DiffOp, TextDiff};

use crate::merge::{merge_three_way, MergeHunkKind};

const MAX_NESTING_DEPTH: usize = 64;
const MAX_XML_DEPTH: usize = 128;

/// Target format for tree-aware structured 3-way merge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StructuredFormat {
    #[default]
    Auto,
    Json,
    Yaml,
    Xml,
    Toml,
}

impl StructuredFormat {
    /// Returns the lowercase canonical format name (`"auto"`, `"json"`, `"yaml"`, `"xml"`, `"toml"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Json => "json",
            Self::Yaml => "yaml",
            Self::Xml => "xml",
            Self::Toml => "toml",
        }
    }
}

/// A single structured conflict produced when Left and Right made divergent edits to the same node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredMergeConflict {
    pub path: String,
    pub base_value: Option<String>,
    pub left_value: Option<String>,
    pub right_value: Option<String>,
    pub reason: String,
}

/// Output of [`merge_three_way_structured`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredMergeResult {
    pub format: String,
    pub merged_text: String,
    pub auto_merged_paths: usize,
    pub conflict_count: usize,
    pub conflicts: Vec<StructuredMergeConflict>,
    pub used_structured_engine: bool,
}

struct MergeAccumulator {
    auto_merged_paths: usize,
    conflicts: Vec<StructuredMergeConflict>,
}

impl MergeAccumulator {
    fn new() -> Self {
        Self {
            auto_merged_paths: 0,
            conflicts: Vec::new(),
        }
    }

    fn record_conflict(
        &mut self,
        path: String,
        base_value: Option<String>,
        left_value: Option<String>,
        right_value: Option<String>,
        reason: impl Into<String>,
    ) {
        self.conflicts.push(StructuredMergeConflict {
            path,
            base_value,
            left_value,
            right_value,
            reason: reason.into(),
        });
    }
}

/// Detects the structured document format from `file_hint` extension or content sniffing.
/// Returns `None` if the input appears to be plain text or an unsupported format.
pub fn detect_structured_format(
    file_hint: Option<&str>,
    base: &str,
    left: &str,
    right: &str,
) -> Option<StructuredFormat> {
    if let Some(hint) = file_hint {
        if let Some(fmt) = detect_format_from_extension(hint) {
            return Some(fmt);
        }
    }
    let sample = [base, left, right]
        .into_iter()
        .map(|s| s.trim_start_matches('\u{feff}').trim())
        .find(|s| !s.is_empty())?;
    sniff_structured_format(sample)
}

fn detect_format_from_extension(hint: &str) -> Option<StructuredFormat> {
    let trimmed = hint.trim().trim_matches('"');
    let file_name = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed);
    let (_, ext) = file_name.rsplit_once('.')?;
    match ext.to_ascii_lowercase().as_str() {
        "json" | "jsonc" => Some(StructuredFormat::Json),
        "yaml" | "yml" => Some(StructuredFormat::Yaml),
        "xml" | "svg" | "plist" | "csproj" | "pom" | "xhtml" | "xaml" | "xsd" | "xsl" => {
            Some(StructuredFormat::Xml)
        }
        "toml" => Some(StructuredFormat::Toml),
        _ => None,
    }
}

fn sniff_structured_format(sample: &str) -> Option<StructuredFormat> {
    // 1. XML: starts with `<` and ends with `>` (excluding shell/script redirects).
    if sample.starts_with('<') && sample.ends_with('>') && parse_xml_doc(sample).is_ok() {
        return Some(StructuredFormat::Xml);
    }
    // 2. JSON / JSONC: starts with `{` or `[` and parses cleanly as JSON.
    if (sample.starts_with('{')
        || sample.starts_with('[')
        || sample.starts_with("//")
        || sample.starts_with("/*"))
        && parse_json_lenient(sample, true).is_ok()
    {
        return Some(StructuredFormat::Json);
    }

    // 3. Distinguish TOML vs YAML by inspecting non-comment lines.
    let norm = sample.replace("\r\n", "\n").replace('\r', "\n");
    let mut toml_headers = 0usize;
    let mut toml_kv = 0usize;
    let mut yaml_kv = 0usize;
    let mut yaml_seq = 0usize;
    let mut yaml_doc_marker = false;

    for raw_line in norm.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "---" {
            yaml_doc_marker = true;
            continue;
        }
        if is_toml_section_header(trimmed) {
            toml_headers += 1;
            continue;
        }
        if trimmed == "-" || trimmed.starts_with("- ") {
            yaml_seq += 1;
            continue;
        }
        let eq_pos = find_unquoted_byte(trimmed, b'=');
        let colon_pos = find_yaml_colon_pos(trimmed);
        match (eq_pos, colon_pos) {
            (Some(e), Some(c)) => {
                if e < c {
                    toml_kv += 1;
                } else {
                    yaml_kv += 1;
                }
            }
            (Some(_), None) => toml_kv += 1,
            (None, Some(_)) => yaml_kv += 1,
            (None, None) => {}
        }
    }

    if (toml_headers > 0 || toml_kv > 0)
        && yaml_kv == 0
        && yaml_seq == 0
        && !yaml_doc_marker
        && parse_toml_doc(sample).is_ok()
    {
        return Some(StructuredFormat::Toml);
    }
    if (yaml_doc_marker || yaml_kv > 0 || yaml_seq > 0) && parse_yaml_doc(sample).is_ok() {
        return Some(StructuredFormat::Yaml);
    }
    if (toml_headers > 0 || toml_kv > 0) && parse_toml_doc(sample).is_ok() {
        return Some(StructuredFormat::Toml);
    }
    None
}

/// Performs tree-aware 3-way semantic merge for JSON, YAML, XML, or TOML documents.
///
/// When `format` is [`StructuredFormat::Auto`], the format is inferred from `file_hint`
/// (extension) or content sniffing. If any input fails structured parsing or the format is
/// unrecognized, falls back cleanly to line-based [`crate::merge::merge_three_way`] with
/// `used_structured_engine: false`.
pub fn merge_three_way_structured(
    left: &str,
    base: &str,
    right: &str,
    format: StructuredFormat,
    file_hint: Option<&str>,
) -> CoreResult<StructuredMergeResult> {
    let resolved = match format {
        StructuredFormat::Auto => detect_structured_format(file_hint, base, left, right),
        explicit => Some(explicit),
    };

    let Some(target) = resolved else {
        return Ok(line_based_fallback(left, base, right, "plaintext"));
    };

    let allow_jsonc = file_hint.is_some_and(|h| h.trim().to_ascii_lowercase().ends_with(".jsonc"));

    let structured_attempt = match target {
        StructuredFormat::Json => merge_json_3way(left, base, right, allow_jsonc),
        StructuredFormat::Yaml => merge_yaml_3way(left, base, right),
        StructuredFormat::Xml => merge_xml_3way(left, base, right),
        StructuredFormat::Toml => merge_toml_3way(left, base, right),
        StructuredFormat::Auto => unreachable!(),
    };

    match structured_attempt {
        Ok(res) => Ok(res),
        Err(_) => Ok(line_based_fallback(left, base, right, target.as_str())),
    }
}

fn line_based_fallback(
    left: &str,
    base: &str,
    right: &str,
    format_name: &str,
) -> StructuredMergeResult {
    let fallback = merge_three_way(left, base, right);
    let mut conflicts = Vec::new();
    for hunk in &fallback.hunks {
        if hunk.kind == MergeHunkKind::Conflict {
            conflicts.push(StructuredMergeConflict {
                path: format!("line:{}", hunk.base_start),
                base_value: Some(hunk.base_lines.join("\n")),
                left_value: Some(hunk.left_lines.join("\n")),
                right_value: Some(hunk.right_lines.join("\n")),
                reason: "Line-based 3-way conflict (structured parse fallback)".into(),
            });
        }
    }
    StructuredMergeResult {
        format: format_name.to_string(),
        merged_text: fallback.merged_text,
        auto_merged_paths: fallback.auto_merged_count,
        conflict_count: fallback.conflict_count,
        conflicts,
        used_structured_engine: false,
    }
}

// ============================================================================
// Shared Generic 3-Way Sequence Merge (diff3 over Canonical Element Keys)
// ============================================================================

#[derive(Debug, Clone)]
struct SeqEdit {
    base_start: usize,
    base_end: usize,
    side_end: usize,
}

fn collect_seq_edits(base_keys: &[String], side_keys: &[String]) -> Vec<SeqEdit> {
    let b_refs: Vec<&str> = base_keys.iter().map(String::as_str).collect();
    let s_refs: Vec<&str> = side_keys.iter().map(String::as_str).collect();
    let ops = TextDiff::configure()
        .timeout(Duration::from_secs(2))
        .diff_slices(&b_refs, &s_refs)
        .ops()
        .to_vec();
    let mut edits = Vec::new();
    for op in ops {
        match op {
            DiffOp::Equal { .. } => {}
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => edits.push(SeqEdit {
                base_start: old_index,
                base_end: old_index + old_len,
                side_end: new_index,
            }),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => edits.push(SeqEdit {
                base_start: old_index,
                base_end: old_index,
                side_end: new_index + new_len,
            }),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => edits.push(SeqEdit {
                base_start: old_index,
                base_end: old_index + old_len,
                side_end: new_index + new_len,
            }),
        }
    }
    edits
}

struct SeqMergeHooks<Eq, Key, MergeOne, MakeConflict> {
    eq: Eq,
    key: Key,
    merge_one: MergeOne,
    make_conflict: MakeConflict,
}

fn merge_sequence_3way<T, Eq, Key, MergeOne, MakeConflict>(
    base: &[T],
    left: &[T],
    right: &[T],
    acc: &mut MergeAccumulator,
    hooks: &mut SeqMergeHooks<Eq, Key, MergeOne, MakeConflict>,
) -> Vec<T>
where
    T: Clone,
    Eq: Fn(&T, &T) -> bool,
    Key: Fn(&T) -> String,
    MergeOne: FnMut(usize, &T, &T, &T, &mut MergeAccumulator) -> T,
    MakeConflict: FnMut(usize, &[T], &[T], &[T], &mut MergeAccumulator) -> T,
{
    // Fast path: equal lengths -> merge positionally so concurrent index edits recurse cleanly.
    if base.len() == left.len() && base.len() == right.len() {
        let mut out = Vec::with_capacity(base.len());
        for i in 0..base.len() {
            let l_eq_b = (hooks.eq)(&left[i], &base[i]);
            let r_eq_b = (hooks.eq)(&right[i], &base[i]);
            if l_eq_b && r_eq_b {
                out.push(base[i].clone());
            } else if !l_eq_b && r_eq_b {
                acc.auto_merged_paths += 1;
                out.push(left[i].clone());
            } else if l_eq_b && !r_eq_b {
                acc.auto_merged_paths += 1;
                out.push(right[i].clone());
            } else if (hooks.eq)(&left[i], &right[i]) {
                acc.auto_merged_paths += 1;
                out.push(left[i].clone());
            } else {
                out.push((hooks.merge_one)(i, &base[i], &left[i], &right[i], acc));
            }
        }
        return out;
    }

    let base_keys: Vec<String> = base.iter().map(&hooks.key).collect();
    let left_keys: Vec<String> = left.iter().map(&hooks.key).collect();
    let right_keys: Vec<String> = right.iter().map(&hooks.key).collect();

    let left_edits = collect_seq_edits(&base_keys, &left_keys);
    let right_edits = collect_seq_edits(&base_keys, &right_keys);

    let mut out = Vec::new();
    let mut li = 0usize;
    let mut ri = 0usize;
    let mut base_pos = 0usize;
    let mut left_pos = 0usize;
    let mut right_pos = 0usize;

    while li < left_edits.len() || ri < right_edits.len() {
        let next_l = left_edits.get(li).map(|e| e.base_start).unwrap_or(usize::MAX);
        let next_r = right_edits.get(ri).map(|e| e.base_start).unwrap_or(usize::MAX);
        let next_start = next_l.min(next_r);

        if next_start > base_pos {
            let count = next_start - base_pos;
            out.extend_from_slice(&base[base_pos..next_start]);
            base_pos = next_start;
            left_pos = (left_pos + count).min(left.len());
            right_pos = (right_pos + count).min(right.len());
        }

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

        let b_len = span_base_end.saturating_sub(base_pos);
        if !has_left {
            span_left_end = (left_pos + b_len).min(left.len());
        }
        if !has_right {
            span_right_end = (right_pos + b_len).min(right.len());
        }

        let b_slice = &base[base_pos..span_base_end.min(base.len())];
        let l_slice = &left[left_pos..span_left_end.min(left.len())];
        let r_slice = &right[right_pos..span_right_end.min(right.len())];

        let l_eq_r = l_slice.len() == r_slice.len()
            && l_slice
                .iter()
                .zip(r_slice.iter())
                .all(|(a, b)| (hooks.eq)(a, b));

        if has_left && !has_right {
            acc.auto_merged_paths += 1;
            out.extend_from_slice(l_slice);
        } else if !has_left && has_right {
            acc.auto_merged_paths += 1;
            out.extend_from_slice(r_slice);
        } else if l_eq_r {
            acc.auto_merged_paths += 1;
            out.extend_from_slice(l_slice);
        } else if b_slice.len() == 1 && l_slice.len() == 1 && r_slice.len() == 1 {
            out.push((hooks.merge_one)(
                base_pos,
                &b_slice[0],
                &l_slice[0],
                &r_slice[0],
                acc,
            ));
        } else {
            out.push((hooks.make_conflict)(base_pos, b_slice, l_slice, r_slice, acc));
        }

        base_pos = span_base_end;
        left_pos = span_left_end;
        right_pos = span_right_end;
    }

    if base_pos < base.len() {
        out.extend_from_slice(&base[base_pos..]);
    }
    out
}

fn join_field_path(parent: &str, key: &str) -> String {
    if parent.is_empty() {
        key.to_string()
    } else {
        format!("{parent}.{key}")
    }
}

fn join_index_path(parent: &str, index: usize) -> String {
    if parent.is_empty() {
        format!("[{index}]")
    } else {
        format!("{parent}[{index}]")
    }
}

// ============================================================================
// 1. JSON Tree-Aware 3-Way Semantic Merge
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
enum MergedJson {
    Value(JsonValue),
    Object(Vec<(String, MergedJson)>),
    Array(Vec<MergedJson>),
    Conflict {
        left: Option<JsonValue>,
        right: Option<JsonValue>,
    },
    ArraySliceConflict {
        left: Vec<JsonValue>,
        right: Vec<JsonValue>,
    },
}

fn strip_jsonc_comments(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    while i < len {
        let b = bytes[i];
        if in_string {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("Unclosed JSONC block comment".into());
            }
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    Ok(out)
}

fn parse_json_lenient(input: &str, allow_comments: bool) -> Result<JsonValue, String> {
    let cleaned = input.trim_start_matches('\u{feff}');
    if let Ok(v) = serde_json::from_str::<JsonValue>(cleaned) {
        return Ok(v);
    }
    if allow_comments && (cleaned.contains("//") || cleaned.contains("/*")) {
        let stripped = strip_jsonc_comments(cleaned)?;
        return serde_json::from_str::<JsonValue>(&stripped).map_err(|e| e.to_string());
    }
    Err("Invalid JSON document".into())
}

fn json_summary(v: &JsonValue) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

fn detect_json_array_key_field(
    base: &[JsonValue],
    left: &[JsonValue],
    right: &[JsonValue],
) -> Option<&'static str> {
    if base.is_empty() && left.is_empty() && right.is_empty() {
        return None;
    }
    for candidate in ["id", "name", "key"] {
        let all_valid = [base, left, right].into_iter().all(|slice| {
            let mut seen = BTreeSet::new();
            slice.iter().all(|item| {
                let Some(obj) = item.as_object() else {
                    return false;
                };
                let Some(kval) = obj.get(candidate) else {
                    return false;
                };
                let key_str = match kval {
                    JsonValue::String(s) if !s.is_empty() => s.clone(),
                    JsonValue::Number(n) => n.to_string(),
                    _ => return false,
                };
                seen.insert(key_str)
            })
        });
        if all_valid {
            return Some(candidate);
        }
    }
    None
}

fn json_item_key(item: &JsonValue, field: &str) -> String {
    item.as_object()
        .and_then(|o| o.get(field))
        .map(|v| match v {
            JsonValue::String(s) => s.clone(),
            JsonValue::Number(n) => n.to_string(),
            other => json_summary(other),
        })
        .unwrap_or_default()
}

fn merge_json_keyed_arrays(
    path: &str,
    field: &str,
    base: &[JsonValue],
    left: &[JsonValue],
    right: &[JsonValue],
    depth: usize,
    acc: &mut MergeAccumulator,
) -> MergedJson {
    let b_map: BTreeMap<String, &JsonValue> =
        base.iter().map(|v| (json_item_key(v, field), v)).collect();
    let l_map: BTreeMap<String, &JsonValue> =
        left.iter().map(|v| (json_item_key(v, field), v)).collect();
    let r_map: BTreeMap<String, &JsonValue> =
        right.iter().map(|v| (json_item_key(v, field), v)).collect();

    let mut ordered_keys: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for item in base.iter().chain(left.iter()).chain(right.iter()) {
        let k = json_item_key(item, field);
        if seen.insert(k.clone()) {
            ordered_keys.push(k);
        }
    }

    let mut merged = Vec::with_capacity(ordered_keys.len());
    for key in ordered_keys {
        let child_path = format!("{path}[{field}={key}]");
        match (b_map.get(&key), l_map.get(&key), r_map.get(&key)) {
            (Some(&bv), Some(&lv), Some(&rv)) => {
                merged.push(merge_json_node(&child_path, bv, lv, rv, depth + 1, acc));
            }
            (None, Some(&lv), None) => {
                acc.auto_merged_paths += 1;
                merged.push(MergedJson::Value(lv.clone()));
            }
            (None, None, Some(&rv)) => {
                acc.auto_merged_paths += 1;
                merged.push(MergedJson::Value(rv.clone()));
            }
            (None, Some(&lv), Some(&rv)) => {
                if lv == rv {
                    acc.auto_merged_paths += 1;
                    merged.push(MergedJson::Value(lv.clone()));
                } else {
                    let empty_obj = JsonValue::Object(serde_json::Map::new());
                    merged.push(merge_json_node(&child_path, &empty_obj, lv, rv, depth + 1, acc));
                }
            }
            (Some(&bv), None, Some(&rv)) => {
                if bv == rv {
                    acc.auto_merged_paths += 1;
                } else {
                    acc.record_conflict(
                        child_path,
                        Some(json_summary(bv)),
                        None,
                        Some(json_summary(rv)),
                        "Left deleted array item while Right modified it",
                    );
                    merged.push(MergedJson::Conflict {
                        left: None,
                        right: Some(rv.clone()),
                    });
                }
            }
            (Some(&bv), Some(&lv), None) => {
                if bv == lv {
                    acc.auto_merged_paths += 1;
                } else {
                    acc.record_conflict(
                        child_path,
                        Some(json_summary(bv)),
                        Some(json_summary(lv)),
                        None,
                        "Right deleted array item while Left modified it",
                    );
                    merged.push(MergedJson::Conflict {
                        left: Some(lv.clone()),
                        right: None,
                    });
                }
            }
            (Some(_), None, None) => {
                acc.auto_merged_paths += 1;
            }
            (None, None, None) => {}
        }
    }
    MergedJson::Array(merged)
}

fn merge_json_node(
    path: &str,
    base: &JsonValue,
    left: &JsonValue,
    right: &JsonValue,
    depth: usize,
    acc: &mut MergeAccumulator,
) -> MergedJson {
    if left == base && right == base {
        return MergedJson::Value(base.clone());
    }

    if depth < MAX_NESTING_DEPTH {
        if let (JsonValue::Object(bm), JsonValue::Object(lm), JsonValue::Object(rm)) =
            (base, left, right)
        {
            let mut all_keys: BTreeSet<&String> = BTreeSet::new();
            all_keys.extend(bm.keys());
            all_keys.extend(lm.keys());
            all_keys.extend(rm.keys());

            let mut entries = Vec::with_capacity(all_keys.len());
            for key in all_keys {
                let child_path = join_field_path(path, key);
                match (bm.get(key), lm.get(key), rm.get(key)) {
                    (Some(bv), Some(lv), Some(rv)) => {
                        let node = merge_json_node(&child_path, bv, lv, rv, depth + 1, acc);
                        entries.push((key.clone(), node));
                    }
                    (None, Some(lv), None) => {
                        acc.auto_merged_paths += 1;
                        entries.push((key.clone(), MergedJson::Value(lv.clone())));
                    }
                    (None, None, Some(rv)) => {
                        acc.auto_merged_paths += 1;
                        entries.push((key.clone(), MergedJson::Value(rv.clone())));
                    }
                    (None, Some(lv), Some(rv)) => {
                        if lv == rv {
                            acc.auto_merged_paths += 1;
                            entries.push((key.clone(), MergedJson::Value(lv.clone())));
                        } else if lv.is_object() && rv.is_object() {
                            let empty = JsonValue::Object(serde_json::Map::new());
                            let node =
                                merge_json_node(&child_path, &empty, lv, rv, depth + 1, acc);
                            entries.push((key.clone(), node));
                        } else {
                            acc.record_conflict(
                                child_path,
                                None,
                                Some(json_summary(lv)),
                                Some(json_summary(rv)),
                                "Both sides added key with different values",
                            );
                            entries.push((
                                key.clone(),
                                MergedJson::Conflict {
                                    left: Some(lv.clone()),
                                    right: Some(rv.clone()),
                                },
                            ));
                        }
                    }
                    (Some(bv), None, Some(rv)) => {
                        if bv == rv {
                            acc.auto_merged_paths += 1;
                        } else {
                            acc.record_conflict(
                                child_path,
                                Some(json_summary(bv)),
                                None,
                                Some(json_summary(rv)),
                                "Left deleted key while Right modified it",
                            );
                            entries.push((
                                key.clone(),
                                MergedJson::Conflict {
                                    left: None,
                                    right: Some(rv.clone()),
                                },
                            ));
                        }
                    }
                    (Some(bv), Some(lv), None) => {
                        if bv == lv {
                            acc.auto_merged_paths += 1;
                        } else {
                            acc.record_conflict(
                                child_path,
                                Some(json_summary(bv)),
                                Some(json_summary(lv)),
                                None,
                                "Right deleted key while Left modified it",
                            );
                            entries.push((
                                key.clone(),
                                MergedJson::Conflict {
                                    left: Some(lv.clone()),
                                    right: None,
                                },
                            ));
                        }
                    }
                    (Some(_), None, None) => {
                        acc.auto_merged_paths += 1;
                    }
                    (None, None, None) => {}
                }
            }
            return MergedJson::Object(entries);
        }

        if let (JsonValue::Array(ba), JsonValue::Array(la), JsonValue::Array(ra)) =
            (base, left, right)
        {
            if let Some(key_field) = detect_json_array_key_field(ba, la, ra) {
                return merge_json_keyed_arrays(path, key_field, ba, la, ra, depth, acc);
            }
            let b_nodes: Vec<MergedJson> = ba.iter().cloned().map(MergedJson::Value).collect();
            let l_nodes: Vec<MergedJson> = la.iter().cloned().map(MergedJson::Value).collect();
            let r_nodes: Vec<MergedJson> = ra.iter().cloned().map(MergedJson::Value).collect();
            let mut hooks = SeqMergeHooks {
                eq: |a: &MergedJson, b: &MergedJson| a == b,
                key: |n: &MergedJson| match n {
                    MergedJson::Value(v) => json_summary(v),
                    _ => String::new(),
                },
                merge_one: |idx: usize,
                            b_item: &MergedJson,
                            l_item: &MergedJson,
                            r_item: &MergedJson,
                            a: &mut MergeAccumulator| {
                    let child_path = join_index_path(path, idx);
                    match (b_item, l_item, r_item) {
                        (
                            MergedJson::Value(bv),
                            MergedJson::Value(lv),
                            MergedJson::Value(rv),
                        ) => merge_json_node(&child_path, bv, lv, rv, depth + 1, a),
                        _ => l_item.clone(),
                    }
                },
                make_conflict: |idx: usize,
                                b_sl: &[MergedJson],
                                l_sl: &[MergedJson],
                                r_sl: &[MergedJson],
                                a: &mut MergeAccumulator| {
                    let child_path = join_index_path(path, idx);
                    let to_vals = |slice: &[MergedJson]| -> Vec<JsonValue> {
                        slice
                            .iter()
                            .filter_map(|m| match m {
                                MergedJson::Value(v) => Some(v.clone()),
                                _ => None,
                            })
                            .collect()
                    };
                    let bv = to_vals(b_sl);
                    let lv = to_vals(l_sl);
                    let rv = to_vals(r_sl);
                    a.record_conflict(
                        child_path,
                        Some(json_summary(&JsonValue::Array(bv))),
                        Some(json_summary(&JsonValue::Array(lv.clone()))),
                        Some(json_summary(&JsonValue::Array(rv.clone()))),
                        "Both sides made divergent edits to the same array slice",
                    );
                    MergedJson::ArraySliceConflict { left: lv, right: rv }
                },
            };
            let merged_items = merge_sequence_3way(&b_nodes, &l_nodes, &r_nodes, acc, &mut hooks);
            return MergedJson::Array(merged_items);
        }
    }

    if left == base {
        acc.auto_merged_paths += 1;
        return MergedJson::Value(right.clone());
    }
    if right == base {
        acc.auto_merged_paths += 1;
        return MergedJson::Value(left.clone());
    }
    if left == right {
        acc.auto_merged_paths += 1;
        return MergedJson::Value(left.clone());
    }

    let conflict_path = if path.is_empty() {
        "$".to_string()
    } else {
        path.to_string()
    };
    acc.record_conflict(
        conflict_path,
        Some(json_summary(base)),
        Some(json_summary(left)),
        Some(json_summary(right)),
        "Both sides modified the same value differently",
    );
    MergedJson::Conflict {
        left: Some(left.clone()),
        right: Some(right.clone()),
    }
}

fn render_json_value_indented(value: &JsonValue, indent: usize) -> String {
    let pretty = serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".into());
    if indent == 0 || !pretty.contains('\n') {
        return pretty;
    }
    let pad = "  ".repeat(indent);
    let mut lines = pretty.lines();
    let mut out = String::with_capacity(pretty.len() + indent * 8);
    if let Some(first) = lines.next() {
        out.push_str(first);
    }
    for line in lines {
        out.push('\n');
        out.push_str(&pad);
        out.push_str(line);
    }
    out
}

fn render_merged_json(node: &MergedJson, indent: usize) -> String {
    let pad = "  ".repeat(indent);
    let child_pad = "  ".repeat(indent + 1);
    match node {
        MergedJson::Value(v) => render_json_value_indented(v, indent),
        MergedJson::Object(entries) => {
            if entries.is_empty() {
                return "{}".into();
            }
            let mut out = String::from("{\n");
            let total = entries.len();
            for (idx, (k, v)) in entries.iter().enumerate() {
                let comma = if idx + 1 < total { "," } else { "" };
                let quoted_k = serde_json::to_string(k).unwrap_or_else(|_| format!("\"{k}\""));
                match v {
                    MergedJson::Conflict { left, right } => {
                        out.push_str("<<<<<<< LEFT\n");
                        if let Some(lv) = left {
                            let rendered = render_json_value_indented(lv, indent + 1);
                            out.push_str(&format!("{child_pad}{quoted_k}: {rendered}{comma}\n"));
                        }
                        out.push_str("=======\n");
                        if let Some(rv) = right {
                            let rendered = render_json_value_indented(rv, indent + 1);
                            out.push_str(&format!("{child_pad}{quoted_k}: {rendered}{comma}\n"));
                        }
                        out.push_str(">>>>>>> RIGHT\n");
                    }
                    other => {
                        let rendered = render_merged_json(other, indent + 1);
                        out.push_str(&format!("{child_pad}{quoted_k}: {rendered}{comma}\n"));
                    }
                }
            }
            out.push_str(&pad);
            out.push('}');
            out
        }
        MergedJson::Array(items) => {
            if items.is_empty() {
                return "[]".into();
            }
            let mut out = String::from("[\n");
            let total = items.len();
            for (idx, item) in items.iter().enumerate() {
                let comma = if idx + 1 < total { "," } else { "" };
                match item {
                    MergedJson::Conflict { left, right } => {
                        out.push_str("<<<<<<< LEFT\n");
                        if let Some(lv) = left {
                            let rendered = render_json_value_indented(lv, indent + 1);
                            out.push_str(&format!("{child_pad}{rendered}{comma}\n"));
                        }
                        out.push_str("=======\n");
                        if let Some(rv) = right {
                            let rendered = render_json_value_indented(rv, indent + 1);
                            out.push_str(&format!("{child_pad}{rendered}{comma}\n"));
                        }
                        out.push_str(">>>>>>> RIGHT\n");
                    }
                    MergedJson::ArraySliceConflict { left, right } => {
                        out.push_str("<<<<<<< LEFT\n");
                        for (i, lv) in left.iter().enumerate() {
                            let c = if i + 1 < left.len() || idx + 1 < total {
                                ","
                            } else {
                                ""
                            };
                            let rendered = render_json_value_indented(lv, indent + 1);
                            out.push_str(&format!("{child_pad}{rendered}{c}\n"));
                        }
                        out.push_str("=======\n");
                        for (i, rv) in right.iter().enumerate() {
                            let c = if i + 1 < right.len() || idx + 1 < total {
                                ","
                            } else {
                                ""
                            };
                            let rendered = render_json_value_indented(rv, indent + 1);
                            out.push_str(&format!("{child_pad}{rendered}{c}\n"));
                        }
                        out.push_str(">>>>>>> RIGHT\n");
                    }
                    other => {
                        let rendered = render_merged_json(other, indent + 1);
                        out.push_str(&format!("{child_pad}{rendered}{comma}\n"));
                    }
                }
            }
            out.push_str(&pad);
            out.push(']');
            out
        }
        MergedJson::Conflict { left, right } => {
            let mut out = String::from("<<<<<<< LEFT\n");
            if let Some(lv) = left {
                out.push_str(&render_json_value_indented(lv, indent));
                out.push('\n');
            }
            out.push_str("=======\n");
            if let Some(rv) = right {
                out.push_str(&render_json_value_indented(rv, indent));
                out.push('\n');
            }
            out.push_str(">>>>>>> RIGHT");
            out
        }
        MergedJson::ArraySliceConflict { left, right } => {
            let mut out = String::from("<<<<<<< LEFT\n");
            for lv in left {
                out.push_str(&render_json_value_indented(lv, indent));
                out.push('\n');
            }
            out.push_str("=======\n");
            for rv in right {
                out.push_str(&render_json_value_indented(rv, indent));
                out.push('\n');
            }
            out.push_str(">>>>>>> RIGHT");
            out
        }
    }
}

fn merge_json_3way(
    left: &str,
    base: &str,
    right: &str,
    allow_jsonc: bool,
) -> Result<StructuredMergeResult, String> {
    let b_val = parse_json_lenient(base, allow_jsonc)?;
    let l_val = parse_json_lenient(left, allow_jsonc)?;
    let r_val = parse_json_lenient(right, allow_jsonc)?;

    let mut acc = MergeAccumulator::new();
    let merged_node = merge_json_node("", &b_val, &l_val, &r_val, 0, &mut acc);
    let merged_text = render_merged_json(&merged_node, 0);
    let conflict_count = acc.conflicts.len();

    Ok(StructuredMergeResult {
        format: "json".into(),
        merged_text,
        auto_merged_paths: acc.auto_merged_paths,
        conflict_count,
        conflicts: acc.conflicts,
        used_structured_engine: true,
    })
}

// ============================================================================
// 2. YAML Pure-Rust AST Parser + Tree-Aware 3-Way Semantic Merge + Serializer
// ============================================================================

#[derive(Debug, Clone)]
enum YamlNode {
    Mapping(Vec<(String, YamlNode)>),
    Sequence(Vec<YamlNode>),
    Scalar(String),
    BlockScalar {
        header: String,
        lines: Vec<String>,
    },
    Null,
    Conflict {
        left: Option<Box<YamlNode>>,
        right: Option<Box<YamlNode>>,
    },
    SliceConflict {
        left: Vec<YamlNode>,
        right: Vec<YamlNode>,
    },
}

fn yaml_structurally_equal(a: &YamlNode, b: &YamlNode) -> bool {
    match (a, b) {
        (YamlNode::Null, YamlNode::Null) => true,
        (YamlNode::Scalar(sa), YamlNode::Scalar(sb)) => sa.trim() == sb.trim(),
        (
            YamlNode::BlockScalar {
                header: ha,
                lines: la,
            },
            YamlNode::BlockScalar {
                header: hb,
                lines: lb,
            },
        ) => ha == hb && la == lb,
        (YamlNode::Sequence(sa), YamlNode::Sequence(sb)) => {
            sa.len() == sb.len()
                && sa
                    .iter()
                    .zip(sb.iter())
                    .all(|(x, y)| yaml_structurally_equal(x, y))
        }
        (YamlNode::Mapping(ma), YamlNode::Mapping(mb)) => {
            if ma.len() != mb.len() {
                return false;
            }
            let map_b: BTreeMap<&str, &YamlNode> =
                mb.iter().map(|(k, v)| (k.as_str(), v)).collect();
            ma.iter().all(|(k, va)| {
                map_b
                    .get(k.as_str())
                    .is_some_and(|vb| yaml_structurally_equal(va, vb))
            })
        }
        _ => false,
    }
}

fn find_unquoted_byte(s: &str, target: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    let mut bracket_depth = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if b == b'\\' && q == b'"' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => quote = Some(b),
                b'[' | b'{' => bracket_depth += 1,
                b']' | b'}' => bracket_depth = bracket_depth.saturating_sub(1),
                b'#' => break,
                _ if b == target && bracket_depth == 0 => return Some(i),
                _ => {}
            }
        }
    }
    None
}

/// Finds the separating `:` of a YAML mapping key (`key: value` or `key:` at EOL).
fn find_yaml_colon_pos(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    let mut bracket_depth = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if b == b'\\' && q == b'"' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => quote = Some(b),
                b'[' | b'{' => bracket_depth += 1,
                b']' | b'}' => bracket_depth = bracket_depth.saturating_sub(1),
                b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => break,
                b':' if bracket_depth == 0 => {
                    let at_end = i + 1 >= bytes.len();
                    let next_ws = !at_end && bytes[i + 1].is_ascii_whitespace();
                    if at_end || next_ws {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn strip_yaml_inline_comment(s: &str) -> Result<&str, String> {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if b == b'\\' && q == b'"' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return Ok(s[..i].trim_end());
        }
    }
    if quote.is_some() {
        return Err("Unclosed quoted string in YAML".into());
    }
    Ok(s.trim_end())
}

fn split_flow_items(inner: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    let mut depth = 0i32;
    let bytes = inner.as_bytes();

    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if b == b'\\' && q == b'"' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => quote = Some(b),
                b'[' | b'{' => depth += 1,
                b']' | b'}' => {
                    depth -= 1;
                    if depth < 0 {
                        return Err("Unmatched closing bracket in YAML flow collection".into());
                    }
                }
                b',' if depth == 0 => {
                    let piece = inner[start..i].trim();
                    if !piece.is_empty() {
                        parts.push(piece.to_string());
                    }
                    start = i + 1;
                }
                _ => {}
            }
        }
    }
    if quote.is_some() || depth != 0 {
        return Err("Unclosed quote or bracket in YAML flow collection".into());
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        parts.push(tail.to_string());
    }
    Ok(parts)
}

fn parse_yaml_inline_value(raw: &str, depth: usize) -> Result<YamlNode, String> {
    if depth > MAX_NESTING_DEPTH {
        return Err("YAML nesting depth exceeded".into());
    }
    let trimmed = strip_yaml_inline_comment(raw)?.trim();
    if trimmed.is_empty() || trimmed == "null" || trimmed == "~" {
        return Ok(YamlNode::Null);
    }
    if trimmed.starts_with('[') {
        if !trimmed.ends_with(']') {
            return Err("Unclosed YAML flow sequence".into());
        }
        let inner = trimmed[1..trimmed.len() - 1].trim();
        if inner.is_empty() {
            return Ok(YamlNode::Sequence(Vec::new()));
        }
        let items = split_flow_items(inner)?;
        let mut parsed = Vec::with_capacity(items.len());
        for item in items {
            parsed.push(parse_yaml_inline_value(&item, depth + 1)?);
        }
        return Ok(YamlNode::Sequence(parsed));
    }
    if trimmed.starts_with('{') {
        if !trimmed.ends_with('}') {
            return Err("Unclosed YAML flow mapping".into());
        }
        let inner = trimmed[1..trimmed.len() - 1].trim();
        if inner.is_empty() {
            return Ok(YamlNode::Mapping(Vec::new()));
        }
        let items = split_flow_items(inner)?;
        let mut entries = Vec::with_capacity(items.len());
        for item in items {
            let colon = find_yaml_colon_pos(&item)
                .ok_or_else(|| "Invalid entry in YAML flow mapping".to_string())?;
            let k = item[..colon].trim().to_string();
            let v_raw = item[colon + 1..].trim();
            if k.is_empty() {
                return Err("Empty key in YAML flow mapping".into());
            }
            entries.push((k, parse_yaml_inline_value(v_raw, depth + 1)?));
        }
        return Ok(YamlNode::Mapping(entries));
    }
    Ok(YamlNode::Scalar(trimmed.to_string()))
}

struct YamlRawLine {
    indent: usize,
    raw: String,
    trimmed: String,
}

fn is_yaml_block_scalar_header(s: &str) -> bool {
    matches!(
        s,
        "|" | "|-" | "|+" | ">" | ">-" | ">+"
    )
}

fn parse_yaml_doc(text: &str) -> Result<YamlNode, String> {
    let cleaned = text.trim_start_matches('\u{feff}');
    if cleaned.trim().is_empty() {
        return Err("Empty YAML document".into());
    }
    let norm = cleaned.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<YamlRawLine> = Vec::new();
    let mut doc_started = false;

    for raw_line in norm.split('\n') {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "---" {
            if doc_started {
                return Err("Multi-document YAML stream uses line-based fallback".into());
            }
            doc_started = true;
            continue;
        }
        if trimmed == "..." {
            break;
        }
        let lead_ws: String = raw_line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        if lead_ws.contains('\t') {
            return Err("Invalid tab indentation in YAML".into());
        }
        lines.push(YamlRawLine {
            indent: lead_ws.len(),
            raw: raw_line.to_string(),
            trimmed: trimmed.to_string(),
        });
    }

    if lines.is_empty() {
        return Err("Empty YAML document".into());
    }

    let mut cursor = 0usize;
    let first_indent = lines[0].indent;
    let node = parse_yaml_block(&lines, &mut cursor, first_indent, 0)?;
    if cursor < lines.len() {
        return Err("Unexpected trailing lines in YAML document".into());
    }
    if !matches!(node, YamlNode::Mapping(_) | YamlNode::Sequence(_)) {
        return Err("YAML root must be a mapping or sequence".into());
    }
    Ok(node)
}

fn consume_yaml_block_scalar(
    lines: &[YamlRawLine],
    cursor: &mut usize,
    parent_indent: usize,
    header: &str,
) -> YamlNode {
    let mut body = Vec::new();
    let mut block_indent: Option<usize> = None;
    while *cursor < lines.len() && lines[*cursor].indent > parent_indent {
        let cur_indent = lines[*cursor].indent;
        let base_ind = *block_indent.get_or_insert(cur_indent);
        let raw = &lines[*cursor].raw;
        let slice_start = base_ind.min(raw.len());
        body.push(raw[slice_start..].to_string());
        *cursor += 1;
    }
    YamlNode::BlockScalar {
        header: header.to_string(),
        lines: body,
    }
}

fn parse_yaml_block(
    lines: &[YamlRawLine],
    cursor: &mut usize,
    expected_indent: usize,
    depth: usize,
) -> Result<YamlNode, String> {
    if depth > MAX_NESTING_DEPTH {
        return Err("YAML nesting depth exceeds safety limit".into());
    }
    if *cursor >= lines.len() {
        return Ok(YamlNode::Null);
    }
    let first = &lines[*cursor];
    if first.trimmed == "-" || first.trimmed.starts_with("- ") {
        parse_yaml_sequence(lines, cursor, expected_indent, depth)
    } else if find_yaml_colon_pos(&first.trimmed).is_some() {
        parse_yaml_mapping(lines, cursor, expected_indent, depth)
    } else if (first.trimmed.starts_with('{') || first.trimmed.starts_with('['))
        && *cursor + 1 == lines.len()
    {
        let val = parse_yaml_inline_value(&first.trimmed, depth + 1)?;
        *cursor += 1;
        Ok(val)
    } else {
        Err(format!("Invalid YAML syntax near: {}", first.trimmed))
    }
}

fn parse_yaml_mapping(
    lines: &[YamlRawLine],
    cursor: &mut usize,
    mapping_indent: usize,
    depth: usize,
) -> Result<YamlNode, String> {
    let mut entries: Vec<(String, YamlNode)> = Vec::new();
    let mut seen_keys: BTreeSet<String> = BTreeSet::new();

    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent < mapping_indent {
            break;
        }
        if line.indent > mapping_indent {
            return Err(format!("Unexpected YAML indentation at: {}", line.trimmed));
        }
        if line.trimmed == "-" || line.trimmed.starts_with("- ") {
            break;
        }
        let colon = find_yaml_colon_pos(&line.trimmed)
            .ok_or_else(|| format!("Expected YAML mapping key:value near: {}", line.trimmed))?;
        let key = line.trimmed[..colon].trim().to_string();
        if key.is_empty() {
            return Err("Empty YAML mapping key".into());
        }
        if !seen_keys.insert(key.clone()) {
            return Err(format!("Duplicate YAML mapping key: {key}"));
        }
        let after_colon = line.trimmed[colon + 1..].trim();
        let val_stripped = strip_yaml_inline_comment(after_colon)?.trim();
        *cursor += 1;

        let value = if val_stripped.is_empty() {
            if *cursor < lines.len() {
                let next = &lines[*cursor];
                if next.indent > mapping_indent {
                    parse_yaml_block(lines, cursor, next.indent, depth + 1)?
                } else if next.indent == mapping_indent
                    && (next.trimmed == "-" || next.trimmed.starts_with("- "))
                {
                    parse_yaml_sequence(lines, cursor, mapping_indent, depth + 1)?
                } else {
                    YamlNode::Null
                }
            } else {
                YamlNode::Null
            }
        } else if is_yaml_block_scalar_header(val_stripped) {
            consume_yaml_block_scalar(lines, cursor, mapping_indent, val_stripped)
        } else {
            parse_yaml_inline_value(val_stripped, depth + 1)?
        };
        entries.push((key, value));
    }

    Ok(YamlNode::Mapping(entries))
}

fn parse_yaml_sequence(
    lines: &[YamlRawLine],
    cursor: &mut usize,
    seq_indent: usize,
    depth: usize,
) -> Result<YamlNode, String> {
    let mut items: Vec<YamlNode> = Vec::new();
    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent < seq_indent {
            break;
        }
        if line.indent > seq_indent {
            return Err(format!(
                "Unexpected indentation in YAML sequence: {}",
                line.trimmed
            ));
        }
        if line.trimmed != "-" && !line.trimmed.starts_with("- ") {
            break;
        }
        let rest_raw = line.trimmed.strip_prefix('-').unwrap_or("");
        let extra_spaces = rest_raw.chars().take_while(|c| *c == ' ').count();
        let rest = rest_raw.trim();
        let content_indent = seq_indent + 1 + extra_spaces.max(1);
        *cursor += 1;

        if rest.is_empty() {
            if *cursor < lines.len() && lines[*cursor].indent > seq_indent {
                let child_indent = lines[*cursor].indent;
                items.push(parse_yaml_block(lines, cursor, child_indent, depth + 1)?);
            } else {
                items.push(YamlNode::Null);
            }
            continue;
        }

        // Compact mapping inside a sequence item: `- key: value` followed by sibling keys.
        if let Some(colon) = find_yaml_colon_pos(rest) {
            let first_key = rest[..colon].trim().to_string();
            let after_colon = strip_yaml_inline_comment(rest[colon + 1..].trim())?.trim();
            if first_key.is_empty() {
                return Err("Empty mapping key inside YAML sequence item".into());
            }
            let first_val = if after_colon.is_empty() {
                if *cursor < lines.len() && lines[*cursor].indent > content_indent {
                    let ci = lines[*cursor].indent;
                    parse_yaml_block(lines, cursor, ci, depth + 2)?
                } else {
                    YamlNode::Null
                }
            } else if is_yaml_block_scalar_header(after_colon) {
                consume_yaml_block_scalar(lines, cursor, content_indent, after_colon)
            } else {
                parse_yaml_inline_value(after_colon, depth + 2)?
            };

            let mut entries = vec![(first_key, first_val)];
            if *cursor < lines.len() && lines[*cursor].indent == content_indent {
                if let YamlNode::Mapping(more) =
                    parse_yaml_mapping(lines, cursor, content_indent, depth + 1)?
                {
                    entries.extend(more);
                }
            }
            items.push(YamlNode::Mapping(entries));
        } else if is_yaml_block_scalar_header(rest) {
            items.push(consume_yaml_block_scalar(lines, cursor, seq_indent, rest));
        } else {
            items.push(parse_yaml_inline_value(rest, depth + 1)?);
        }
    }
    Ok(YamlNode::Sequence(items))
}

fn yaml_scalar_preview(node: &YamlNode) -> String {
    render_yaml_node(node, 0).trim().to_string()
}

fn detect_yaml_seq_key_field(
    base: &[YamlNode],
    left: &[YamlNode],
    right: &[YamlNode],
) -> Option<&'static str> {
    if base.is_empty() && left.is_empty() && right.is_empty() {
        return None;
    }
    for candidate in ["id", "name", "key"] {
        let all_valid = [base, left, right].into_iter().all(|slice| {
            let mut seen = BTreeSet::new();
            slice.iter().all(|item| {
                let YamlNode::Mapping(entries) = item else {
                    return false;
                };
                let Some((_, YamlNode::Scalar(s))) =
                    entries.iter().find(|(k, _)| k == candidate)
                else {
                    return false;
                };
                let key = s.trim();
                !key.is_empty() && seen.insert(key.to_string())
            })
        });
        if all_valid {
            return Some(candidate);
        }
    }
    None
}

fn yaml_mapping_item_key(item: &YamlNode, field: &str) -> String {
    if let YamlNode::Mapping(entries) = item {
        if let Some((_, YamlNode::Scalar(s))) = entries.iter().find(|(k, _)| k == field) {
            return s.trim().to_string();
        }
    }
    String::new()
}

fn merge_yaml_node(
    path: &str,
    base: &YamlNode,
    left: &YamlNode,
    right: &YamlNode,
    depth: usize,
    acc: &mut MergeAccumulator,
) -> YamlNode {
    if yaml_structurally_equal(left, base) && yaml_structurally_equal(right, base) {
        return base.clone();
    }

    if depth < MAX_NESTING_DEPTH {
        if let (YamlNode::Mapping(bm), YamlNode::Mapping(lm), YamlNode::Mapping(rm)) =
            (base, left, right)
        {
            let b_map: BTreeMap<&str, &YamlNode> =
                bm.iter().map(|(k, v)| (k.as_str(), v)).collect();
            let l_map: BTreeMap<&str, &YamlNode> =
                lm.iter().map(|(k, v)| (k.as_str(), v)).collect();
            let r_map: BTreeMap<&str, &YamlNode> =
                rm.iter().map(|(k, v)| (k.as_str(), v)).collect();

            // Preserve Base key order first, then Left-added, then Right-added.
            let mut key_order: Vec<String> = Vec::new();
            let mut seen: BTreeSet<&str> = BTreeSet::new();
            for (k, _) in bm.iter().chain(lm.iter()).chain(rm.iter()) {
                if seen.insert(k.as_str()) {
                    key_order.push(k.clone());
                }
            }

            let mut merged = Vec::with_capacity(key_order.len());
            for key in key_order {
                let child_path = join_field_path(path, &key);
                match (
                    b_map.get(key.as_str()),
                    l_map.get(key.as_str()),
                    r_map.get(key.as_str()),
                ) {
                    (Some(&bv), Some(&lv), Some(&rv)) => {
                        merged.push((
                            key,
                            merge_yaml_node(&child_path, bv, lv, rv, depth + 1, acc),
                        ));
                    }
                    (None, Some(&lv), None) => {
                        acc.auto_merged_paths += 1;
                        merged.push((key, lv.clone()));
                    }
                    (None, None, Some(&rv)) => {
                        acc.auto_merged_paths += 1;
                        merged.push((key, rv.clone()));
                    }
                    (None, Some(&lv), Some(&rv)) => {
                        if yaml_structurally_equal(lv, rv) {
                            acc.auto_merged_paths += 1;
                            merged.push((key, lv.clone()));
                        } else if matches!(lv, YamlNode::Mapping(_))
                            && matches!(rv, YamlNode::Mapping(_))
                        {
                            let empty = YamlNode::Mapping(Vec::new());
                            merged.push((
                                key,
                                merge_yaml_node(&child_path, &empty, lv, rv, depth + 1, acc),
                            ));
                        } else {
                            acc.record_conflict(
                                child_path,
                                None,
                                Some(yaml_scalar_preview(lv)),
                                Some(yaml_scalar_preview(rv)),
                                "Both sides added YAML key with different values",
                            );
                            merged.push((
                                key,
                                YamlNode::Conflict {
                                    left: Some(Box::new(lv.clone())),
                                    right: Some(Box::new(rv.clone())),
                                },
                            ));
                        }
                    }
                    (Some(&bv), None, Some(&rv)) => {
                        if yaml_structurally_equal(bv, rv) {
                            acc.auto_merged_paths += 1;
                        } else {
                            acc.record_conflict(
                                child_path,
                                Some(yaml_scalar_preview(bv)),
                                None,
                                Some(yaml_scalar_preview(rv)),
                                "Left deleted YAML key while Right modified it",
                            );
                            merged.push((
                                key,
                                YamlNode::Conflict {
                                    left: None,
                                    right: Some(Box::new(rv.clone())),
                                },
                            ));
                        }
                    }
                    (Some(&bv), Some(&lv), None) => {
                        if yaml_structurally_equal(bv, lv) {
                            acc.auto_merged_paths += 1;
                        } else {
                            acc.record_conflict(
                                child_path,
                                Some(yaml_scalar_preview(bv)),
                                Some(yaml_scalar_preview(lv)),
                                None,
                                "Right deleted YAML key while Left modified it",
                            );
                            merged.push((
                                key,
                                YamlNode::Conflict {
                                    left: Some(Box::new(lv.clone())),
                                    right: None,
                                },
                            ));
                        }
                    }
                    (Some(_), None, None) => {
                        acc.auto_merged_paths += 1;
                    }
                    (None, None, None) => {}
                }
            }
            return YamlNode::Mapping(merged);
        }

        if let (YamlNode::Sequence(bs), YamlNode::Sequence(ls), YamlNode::Sequence(rs)) =
            (base, left, right)
        {
            if let Some(field) = detect_yaml_seq_key_field(bs, ls, rs) {
                let b_map: BTreeMap<String, &YamlNode> =
                    bs.iter().map(|n| (yaml_mapping_item_key(n, field), n)).collect();
                let l_map: BTreeMap<String, &YamlNode> =
                    ls.iter().map(|n| (yaml_mapping_item_key(n, field), n)).collect();
                let r_map: BTreeMap<String, &YamlNode> =
                    rs.iter().map(|n| (yaml_mapping_item_key(n, field), n)).collect();

                let mut order = Vec::new();
                let mut seen = BTreeSet::new();
                for item in bs.iter().chain(ls.iter()).chain(rs.iter()) {
                    let k = yaml_mapping_item_key(item, field);
                    if seen.insert(k.clone()) {
                        order.push(k);
                    }
                }
                let mut merged = Vec::with_capacity(order.len());
                for k in order {
                    let child_path = format!("{path}[{field}={k}]");
                    match (b_map.get(&k), l_map.get(&k), r_map.get(&k)) {
                        (Some(&bv), Some(&lv), Some(&rv)) => {
                            merged.push(merge_yaml_node(&child_path, bv, lv, rv, depth + 1, acc));
                        }
                        (None, Some(&lv), None) => {
                            acc.auto_merged_paths += 1;
                            merged.push(lv.clone());
                        }
                        (None, None, Some(&rv)) => {
                            acc.auto_merged_paths += 1;
                            merged.push(rv.clone());
                        }
                        (None, Some(&lv), Some(&rv)) => {
                            let empty = YamlNode::Mapping(Vec::new());
                            merged.push(merge_yaml_node(&child_path, &empty, lv, rv, depth + 1, acc));
                        }
                        (Some(&bv), None, Some(&rv)) => {
                            if yaml_structurally_equal(bv, rv) {
                                acc.auto_merged_paths += 1;
                            } else {
                                acc.record_conflict(
                                    child_path,
                                    Some(yaml_scalar_preview(bv)),
                                    None,
                                    Some(yaml_scalar_preview(rv)),
                                    "Left deleted YAML sequence item while Right modified it",
                                );
                                merged.push(YamlNode::Conflict {
                                    left: None,
                                    right: Some(Box::new(rv.clone())),
                                });
                            }
                        }
                        (Some(&bv), Some(&lv), None) => {
                            if yaml_structurally_equal(bv, lv) {
                                acc.auto_merged_paths += 1;
                            } else {
                                acc.record_conflict(
                                    child_path,
                                    Some(yaml_scalar_preview(bv)),
                                    Some(yaml_scalar_preview(lv)),
                                    None,
                                    "Right deleted YAML sequence item while Left modified it",
                                );
                                merged.push(YamlNode::Conflict {
                                    left: Some(Box::new(lv.clone())),
                                    right: None,
                                });
                            }
                        }
                        (Some(_), None, None) => {
                            acc.auto_merged_paths += 1;
                        }
                        (None, None, None) => {}
                    }
                }
                return YamlNode::Sequence(merged);
            }

            let mut hooks = SeqMergeHooks {
                eq: yaml_structurally_equal,
                key: yaml_scalar_preview,
                merge_one: |idx: usize,
                            bv: &YamlNode,
                            lv: &YamlNode,
                            rv: &YamlNode,
                            a: &mut MergeAccumulator| {
                    let child_path = join_index_path(path, idx);
                    merge_yaml_node(&child_path, bv, lv, rv, depth + 1, a)
                },
                make_conflict: |idx: usize,
                                b_sl: &[YamlNode],
                                l_sl: &[YamlNode],
                                r_sl: &[YamlNode],
                                a: &mut MergeAccumulator| {
                    let child_path = join_index_path(path, idx);
                    let fmt_slice = |sl: &[YamlNode]| -> String {
                        sl.iter()
                            .map(yaml_scalar_preview)
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    a.record_conflict(
                        child_path,
                        Some(fmt_slice(b_sl)),
                        Some(fmt_slice(l_sl)),
                        Some(fmt_slice(r_sl)),
                        "Both sides made divergent edits to the same YAML sequence slice",
                    );
                    YamlNode::SliceConflict {
                        left: l_sl.to_vec(),
                        right: r_sl.to_vec(),
                    }
                },
            };
            let merged_items = merge_sequence_3way(bs, ls, rs, acc, &mut hooks);
            return YamlNode::Sequence(merged_items);
        }
    }

    if yaml_structurally_equal(left, base) {
        acc.auto_merged_paths += 1;
        return right.clone();
    }
    if yaml_structurally_equal(right, base) {
        acc.auto_merged_paths += 1;
        return left.clone();
    }
    if yaml_structurally_equal(left, right) {
        acc.auto_merged_paths += 1;
        return left.clone();
    }

    let conflict_path = if path.is_empty() {
        "$".to_string()
    } else {
        path.to_string()
    };
    acc.record_conflict(
        conflict_path,
        Some(yaml_scalar_preview(base)),
        Some(yaml_scalar_preview(left)),
        Some(yaml_scalar_preview(right)),
        "Both sides modified the same YAML value differently",
    );
    YamlNode::Conflict {
        left: Some(Box::new(left.clone())),
        right: Some(Box::new(right.clone())),
    }
}

fn render_yaml_kv(key: &str, val: &YamlNode, indent: usize, out: &mut Vec<String>) {
    let pad = "  ".repeat(indent);
    match val {
        YamlNode::Null => out.push(format!("{pad}{key}: null")),
        YamlNode::Scalar(s) => out.push(format!("{pad}{key}: {s}")),
        YamlNode::BlockScalar { header, lines } => {
            out.push(format!("{pad}{key}: {header}"));
            let child_pad = "  ".repeat(indent + 1);
            for line in lines {
                out.push(format!("{child_pad}{line}"));
            }
        }
        YamlNode::Mapping(entries) if entries.is_empty() => {
            out.push(format!("{pad}{key}: {{}}"));
        }
        YamlNode::Sequence(items) if items.is_empty() => {
            out.push(format!("{pad}{key}: []"));
        }
        YamlNode::Mapping(_) | YamlNode::Sequence(_) => {
            out.push(format!("{pad}{key}:"));
            render_yaml_into(val, indent + 1, out);
        }
        YamlNode::Conflict { left, right } => {
            out.push("<<<<<<< LEFT".into());
            if let Some(lv) = left {
                render_yaml_kv(key, lv, indent, out);
            }
            out.push("=======".into());
            if let Some(rv) = right {
                render_yaml_kv(key, rv, indent, out);
            }
            out.push(">>>>>>> RIGHT".into());
        }
        YamlNode::SliceConflict { left, right } => {
            out.push(format!("{pad}{key}:"));
            out.push("<<<<<<< LEFT".into());
            for lv in left {
                render_yaml_seq_item(lv, indent + 1, out);
            }
            out.push("=======".into());
            for rv in right {
                render_yaml_seq_item(rv, indent + 1, out);
            }
            out.push(">>>>>>> RIGHT".into());
        }
    }
}

fn render_yaml_seq_item(item: &YamlNode, indent: usize, out: &mut Vec<String>) {
    let pad = "  ".repeat(indent);
    match item {
        YamlNode::Null => out.push(format!("{pad}- null")),
        YamlNode::Scalar(s) => out.push(format!("{pad}- {s}")),
        YamlNode::BlockScalar { header, lines } => {
            out.push(format!("{pad}- {header}"));
            let child_pad = "  ".repeat(indent + 1);
            for line in lines {
                out.push(format!("{child_pad}{line}"));
            }
        }
        YamlNode::Mapping(entries) if !entries.is_empty() => {
            let (first_k, first_v) = &entries[0];
            let mut first_lines = Vec::new();
            render_yaml_kv(first_k, first_v, 0, &mut first_lines);
            if let Some(head) = first_lines.first() {
                out.push(format!("{pad}- {head}"));
            }
            for tail in first_lines.iter().skip(1) {
                out.push(format!("{pad}  {tail}"));
            }
            for (k, v) in entries.iter().skip(1) {
                render_yaml_kv(k, v, indent + 1, out);
            }
        }
        YamlNode::Mapping(_) => out.push(format!("{pad}- {{}}")),
        YamlNode::Sequence(sub) if sub.is_empty() => out.push(format!("{pad}- []")),
        YamlNode::Sequence(_) => {
            out.push(format!("{pad}-"));
            render_yaml_into(item, indent + 1, out);
        }
        YamlNode::Conflict { left, right } => {
            out.push("<<<<<<< LEFT".into());
            if let Some(lv) = left {
                render_yaml_seq_item(lv, indent, out);
            }
            out.push("=======".into());
            if let Some(rv) = right {
                render_yaml_seq_item(rv, indent, out);
            }
            out.push(">>>>>>> RIGHT".into());
        }
        YamlNode::SliceConflict { left, right } => {
            out.push("<<<<<<< LEFT".into());
            for lv in left {
                render_yaml_seq_item(lv, indent, out);
            }
            out.push("=======".into());
            for rv in right {
                render_yaml_seq_item(rv, indent, out);
            }
            out.push(">>>>>>> RIGHT".into());
        }
    }
}

fn render_yaml_into(node: &YamlNode, indent: usize, out: &mut Vec<String>) {
    let pad = "  ".repeat(indent);
    match node {
        YamlNode::Mapping(entries) => {
            if entries.is_empty() {
                out.push(format!("{pad}{{}}"));
            } else {
                for (k, v) in entries {
                    render_yaml_kv(k, v, indent, out);
                }
            }
        }
        YamlNode::Sequence(items) => {
            if items.is_empty() {
                out.push(format!("{pad}[]"));
            } else {
                for item in items {
                    render_yaml_seq_item(item, indent, out);
                }
            }
        }
        YamlNode::Scalar(s) => out.push(format!("{pad}{s}")),
        YamlNode::BlockScalar { header, lines } => {
            out.push(format!("{pad}{header}"));
            let child_pad = "  ".repeat(indent + 1);
            for line in lines {
                out.push(format!("{child_pad}{line}"));
            }
        }
        YamlNode::Null => out.push(format!("{pad}null")),
        YamlNode::Conflict { left, right } => {
            out.push("<<<<<<< LEFT".into());
            if let Some(lv) = left {
                render_yaml_into(lv, indent, out);
            }
            out.push("=======".into());
            if let Some(rv) = right {
                render_yaml_into(rv, indent, out);
            }
            out.push(">>>>>>> RIGHT".into());
        }
        YamlNode::SliceConflict { left, right } => {
            out.push("<<<<<<< LEFT".into());
            for lv in left {
                render_yaml_into(lv, indent, out);
            }
            out.push("=======".into());
            for rv in right {
                render_yaml_into(rv, indent, out);
            }
            out.push(">>>>>>> RIGHT".into());
        }
    }
}

fn render_yaml_node(node: &YamlNode, indent: usize) -> String {
    let mut lines = Vec::new();
    render_yaml_into(node, indent, &mut lines);
    lines.join("\n")
}

fn merge_yaml_3way(left: &str, base: &str, right: &str) -> Result<StructuredMergeResult, String> {
    let b_node = parse_yaml_doc(base)?;
    let l_node = parse_yaml_doc(left)?;
    let r_node = parse_yaml_doc(right)?;

    let mut acc = MergeAccumulator::new();
    let merged = merge_yaml_node("", &b_node, &l_node, &r_node, 0, &mut acc);
    let merged_text = render_yaml_node(&merged, 0);
    let conflict_count = acc.conflicts.len();

    Ok(StructuredMergeResult {
        format: "yaml".into(),
        merged_text,
        auto_merged_paths: acc.auto_merged_paths,
        conflict_count,
        conflicts: acc.conflicts,
        used_structured_engine: true,
    })
}

// ============================================================================
// 3. XML Pure-Rust DOM Parser + Attribute/Element 3-Way Merge + Serializer
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlDocument {
    prolog: Vec<String>,
    root: XmlElement,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlAttrConflict {
    name: String,
    left: Option<String>,
    right: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlElement {
    name: String,
    attrs: Vec<(String, String)>,
    attr_conflicts: Vec<XmlAttrConflict>,
    children: Vec<XmlChild>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum XmlChild {
    Element(XmlElement),
    Text(String),
    Cdata(String),
    Comment(String),
    Conflict {
        left: Vec<XmlChild>,
        right: Vec<XmlChild>,
    },
}

enum XmlTok {
    Open {
        name: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    },
    Close(String),
    Text(String),
    Cdata(String),
    Comment(String),
    Prolog(String),
}

fn parse_xml_tag_header(inner: &str) -> Result<(String, Vec<(String, String)>), String> {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return Err("Empty XML tag".into());
    }
    let bytes = trimmed.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let name = trimmed[..i].to_string();
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
    {
        return Err(format!("Invalid XML tag name: {name}"));
    }

    let mut attrs = Vec::new();
    let mut seen = BTreeSet::new();
    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        let k_start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let key = trimmed[k_start..i].to_string();
        if key.is_empty() {
            return Err("Empty XML attribute name".into());
        }
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len || bytes[i] != b'=' {
            return Err(format!("Expected '=' after XML attribute {key}"));
        }
        i += 1;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len || (bytes[i] != b'"' && bytes[i] != b'\'') {
            return Err(format!("Expected quoted value for XML attribute {key}"));
        }
        let q = bytes[i];
        i += 1;
        let v_start = i;
        while i < len && bytes[i] != q {
            i += 1;
        }
        if i >= len {
            return Err(format!("Unclosed quote in XML attribute {key}"));
        }
        let val = trimmed[v_start..i].to_string();
        i += 1;
        if !seen.insert(key.clone()) {
            return Err(format!("Duplicate XML attribute: {key}"));
        }
        attrs.push((key, val));
    }
    Ok((name, attrs))
}

fn tokenize_xml_strict(input: &str) -> Result<Vec<XmlTok>, String> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let mut i = 0usize;

    while i < len {
        if bytes[i] == b'<' {
            let rest = &input[i..];
            if let Some(after_comment) = rest.strip_prefix("<!--") {
                let rel = after_comment
                    .find("-->")
                    .ok_or_else(|| "Unclosed XML comment".to_string())?;
                let end = i + 4 + rel + 3;
                tokens.push(XmlTok::Comment(input[i..end].to_string()));
                i = end;
            } else if let Some(after_cdata) = rest.strip_prefix("<![CDATA[") {
                let rel = after_cdata
                    .find("]]>")
                    .ok_or_else(|| "Unclosed XML CDATA".to_string())?;
                let end = i + 9 + rel + 3;
                tokens.push(XmlTok::Cdata(input[i..end].to_string()));
                i = end;
            } else if let Some(after_pi) = rest.strip_prefix("<?") {
                let rel = after_pi
                    .find("?>")
                    .ok_or_else(|| "Unclosed XML processing instruction".to_string())?;
                let end = i + 2 + rel + 2;
                tokens.push(XmlTok::Prolog(input[i..end].to_string()));
                i = end;
            } else if rest.starts_with("<!") {
                let mut j = i + 2;
                let mut quote: Option<u8> = None;
                let mut bracket_depth = 0usize;
                let mut found = None;
                while j < len {
                    let b = bytes[j];
                    if let Some(q) = quote {
                        if b == q {
                            quote = None;
                        }
                    } else {
                        match b {
                            b'"' | b'\'' => quote = Some(b),
                            b'[' => bracket_depth += 1,
                            b']' => bracket_depth = bracket_depth.saturating_sub(1),
                            b'>' if bracket_depth == 0 => {
                                found = Some(j + 1);
                                break;
                            }
                            _ => {}
                        }
                    }
                    j += 1;
                }
                let end = found.ok_or_else(|| "Unclosed XML declaration".to_string())?;
                tokens.push(XmlTok::Prolog(input[i..end].to_string()));
                i = end;
            } else {
                let mut j = i + 1;
                let mut quote: Option<u8> = None;
                let mut found = None;
                while j < len {
                    let b = bytes[j];
                    if let Some(q) = quote {
                        if b == q {
                            quote = None;
                        }
                    } else if b == b'"' || b == b'\'' {
                        quote = Some(b);
                    } else if b == b'<' {
                        return Err("Unexpected '<' inside XML tag".into());
                    } else if b == b'>' {
                        found = Some(j + 1);
                        break;
                    }
                    j += 1;
                }
                let end = found.ok_or_else(|| "Unclosed XML tag".to_string())?;
                let inner = input[i + 1..end - 1].trim();
                if let Some(after_slash) = inner.strip_prefix('/') {
                    let name = after_slash.trim().to_string();
                    if name.is_empty() || name.contains(char::is_whitespace) {
                        return Err(format!("Invalid XML closing tag: </{after_slash}>"));
                    }
                    tokens.push(XmlTok::Close(name));
                } else if let Some(body) = inner.strip_suffix('/') {
                    let (name, attrs) = parse_xml_tag_header(body)?;
                    tokens.push(XmlTok::Open {
                        name,
                        attrs,
                        self_closing: true,
                    });
                } else {
                    let (name, attrs) = parse_xml_tag_header(inner)?;
                    tokens.push(XmlTok::Open {
                        name,
                        attrs,
                        self_closing: false,
                    });
                }
                i = end;
            }
        } else {
            let end = match input[i..].find('<') {
                Some(rel) => i + rel,
                None => len,
            };
            let chunk = &input[i..end];
            if !chunk.trim().is_empty() {
                tokens.push(XmlTok::Text(chunk.trim().to_string()));
            }
            i = end;
        }
    }
    Ok(tokens)
}

fn parse_xml_doc(input: &str) -> Result<XmlDocument, String> {
    let cleaned = input.trim_start_matches('\u{feff}').trim();
    if cleaned.is_empty() || !cleaned.contains('<') {
        return Err("Empty or non-XML input".into());
    }
    let tokens = tokenize_xml_strict(cleaned)?;
    let mut prolog = Vec::new();
    let mut stack: Vec<XmlElement> = Vec::new();
    let mut root: Option<XmlElement> = None;

    for tok in tokens {
        match tok {
            XmlTok::Prolog(p) => {
                if root.is_some() || !stack.is_empty() {
                    return Err("Unexpected XML prolog after root element".into());
                }
                prolog.push(p);
            }
            XmlTok::Comment(c) => {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlChild::Comment(c));
                } else if root.is_none() {
                    prolog.push(c);
                }
            }
            XmlTok::Open {
                name,
                attrs,
                self_closing,
            } => {
                if root.is_some() && stack.is_empty() {
                    return Err("Multiple root elements in XML document".into());
                }
                let elem = XmlElement {
                    name,
                    attrs,
                    attr_conflicts: Vec::new(),
                    children: Vec::new(),
                };
                if self_closing {
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(XmlChild::Element(elem));
                    } else {
                        root = Some(elem);
                    }
                } else {
                    if stack.len() >= MAX_XML_DEPTH {
                        return Err("XML nesting depth exceeds safety limit".into());
                    }
                    stack.push(elem);
                }
            }
            XmlTok::Close(close_name) => {
                let Some(top) = stack.pop() else {
                    return Err(format!("Unexpected closing tag </{close_name}>"));
                };
                if top.name != close_name {
                    return Err(format!(
                        "Mismatched XML closing tag: expected </{}>, found </{close_name}>",
                        top.name
                    ));
                }
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlChild::Element(top));
                } else {
                    root = Some(top);
                }
            }
            XmlTok::Text(t) => {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlChild::Text(t));
                } else {
                    return Err("Unexpected text outside XML root element".into());
                }
            }
            XmlTok::Cdata(cd) => {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlChild::Cdata(cd));
                } else {
                    return Err("Unexpected CDATA outside XML root element".into());
                }
            }
        }
    }

    if !stack.is_empty() {
        return Err(format!("Unclosed XML element <{}>", stack[0].name));
    }
    let root = root.ok_or_else(|| "XML document has no root element".to_string())?;
    Ok(XmlDocument { prolog, root })
}

fn xml_attrs_equal(a: &[(String, String)], b: &[(String, String)]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let map_b: BTreeMap<&str, &str> = b.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    a.iter()
        .all(|(k, v)| map_b.get(k.as_str()).is_some_and(|vb| *vb == v.as_str()))
}

fn xml_element_key(elem: &XmlElement, use_attr: bool) -> String {
    if use_attr {
        for cand in ["id", "name", "key"] {
            if let Some((_, val)) = elem.attrs.iter().find(|(k, _)| k == cand) {
                return format!("{}@{cand}={val}", elem.name);
            }
        }
    }
    elem.name.clone()
}

fn detect_xml_children_key_mode(
    base: &[XmlChild],
    left: &[XmlChild],
    right: &[XmlChild],
) -> Option<bool> {
    // Only consider pure element containers (with optional comments ignored during keying).
    let lists = [base, left, right];
    let has_any = lists.iter().any(|l| !l.is_empty());
    if !has_any {
        return None;
    }
    let all_elements = lists
        .iter()
        .all(|l| l.iter().all(|c| matches!(c, XmlChild::Element(_))));
    if !all_elements {
        return None;
    }
    // Mode 1: all sibling elements have unique tag names within each document.
    let unique_by_tag = lists.iter().all(|l| {
        let mut seen = BTreeSet::new();
        l.iter().all(|c| match c {
            XmlChild::Element(e) => seen.insert(e.name.as_str()),
            _ => false,
        })
    });
    if unique_by_tag {
        return Some(false);
    }
    // Mode 2: repeated tags carry unique (tag, id/name/key) keys.
    let unique_by_attr = lists.iter().all(|l| {
        let mut seen = BTreeSet::new();
        l.iter().all(|c| match c {
            XmlChild::Element(e) => seen.insert(xml_element_key(e, true)),
            _ => false,
        })
    });
    if unique_by_attr {
        return Some(true);
    }
    None
}

fn xml_elements_structurally_equal(a: &XmlElement, b: &XmlElement) -> bool {
    if a.name != b.name || !xml_attrs_equal(&a.attrs, &b.attrs) {
        return false;
    }
    if a.children.len() != b.children.len() {
        return false;
    }
    if let Some(use_attr) = detect_xml_children_key_mode(&a.children, &b.children, &b.children) {
        let map_b: BTreeMap<String, &XmlElement> = b
            .children
            .iter()
            .filter_map(|c| match c {
                XmlChild::Element(e) => Some((xml_element_key(e, use_attr), e)),
                _ => None,
            })
            .collect();
        return a.children.iter().all(|c| match c {
            XmlChild::Element(ea) => map_b
                .get(&xml_element_key(ea, use_attr))
                .is_some_and(|eb| xml_elements_structurally_equal(ea, eb)),
            _ => false,
        });
    }
    a.children
        .iter()
        .zip(b.children.iter())
        .all(|(ca, cb)| xml_child_structurally_equal(ca, cb))
}

fn xml_child_structurally_equal(a: &XmlChild, b: &XmlChild) -> bool {
    match (a, b) {
        (XmlChild::Element(ea), XmlChild::Element(eb)) => xml_elements_structurally_equal(ea, eb),
        (XmlChild::Text(ta), XmlChild::Text(tb)) => ta == tb,
        (XmlChild::Cdata(ca), XmlChild::Cdata(cb)) => ca == cb,
        (XmlChild::Comment(ca), XmlChild::Comment(cb)) => ca == cb,
        _ => false,
    }
}

fn xml_child_preview(c: &XmlChild) -> String {
    let mut out = Vec::new();
    render_xml_child(c, 0, &mut out);
    out.join("\n")
}

fn merge_xml_element(
    path: &str,
    base: &XmlElement,
    left: &XmlElement,
    right: &XmlElement,
    depth: usize,
    acc: &mut MergeAccumulator,
) -> XmlElement {
    let elem_path = format!("{path}/{}", base.name);

    // 1. Merge attributes by name (order-independent!).
    let b_attrs: BTreeMap<&str, &str> = base
        .attrs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let l_attrs: BTreeMap<&str, &str> = left
        .attrs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let r_attrs: BTreeMap<&str, &str> = right
        .attrs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();

    let mut attr_order: Vec<String> = Vec::new();
    let mut seen_attrs: BTreeSet<&str> = BTreeSet::new();
    for (k, _) in base
        .attrs
        .iter()
        .chain(left.attrs.iter())
        .chain(right.attrs.iter())
    {
        if seen_attrs.insert(k.as_str()) {
            attr_order.push(k.clone());
        }
    }

    let mut merged_attrs: Vec<(String, String)> = Vec::new();
    let mut attr_conflicts: Vec<XmlAttrConflict> = Vec::new();

    for key in attr_order {
        let attr_path = format!("{elem_path}/@{key}");
        match (
            b_attrs.get(key.as_str()).copied(),
            l_attrs.get(key.as_str()).copied(),
            r_attrs.get(key.as_str()).copied(),
        ) {
            (Some(bv), Some(lv), Some(rv)) => {
                if lv == bv && rv == bv {
                    merged_attrs.push((key, bv.to_string()));
                } else if lv != bv && rv == bv {
                    acc.auto_merged_paths += 1;
                    merged_attrs.push((key, lv.to_string()));
                } else if lv == bv && rv != bv {
                    acc.auto_merged_paths += 1;
                    merged_attrs.push((key, rv.to_string()));
                } else if lv == rv {
                    acc.auto_merged_paths += 1;
                    merged_attrs.push((key, lv.to_string()));
                } else {
                    acc.record_conflict(
                        attr_path,
                        Some(bv.to_string()),
                        Some(lv.to_string()),
                        Some(rv.to_string()),
                        "Both sides modified the same XML attribute differently",
                    );
                    attr_conflicts.push(XmlAttrConflict {
                        name: key,
                        left: Some(lv.to_string()),
                        right: Some(rv.to_string()),
                    });
                }
            }
            (None, Some(lv), None) => {
                acc.auto_merged_paths += 1;
                merged_attrs.push((key, lv.to_string()));
            }
            (None, None, Some(rv)) => {
                acc.auto_merged_paths += 1;
                merged_attrs.push((key, rv.to_string()));
            }
            (None, Some(lv), Some(rv)) => {
                if lv == rv {
                    acc.auto_merged_paths += 1;
                    merged_attrs.push((key, lv.to_string()));
                } else {
                    acc.record_conflict(
                        attr_path,
                        None,
                        Some(lv.to_string()),
                        Some(rv.to_string()),
                        "Both sides added the same XML attribute with different values",
                    );
                    attr_conflicts.push(XmlAttrConflict {
                        name: key,
                        left: Some(lv.to_string()),
                        right: Some(rv.to_string()),
                    });
                }
            }
            (Some(bv), None, Some(rv)) => {
                if bv == rv {
                    acc.auto_merged_paths += 1;
                } else {
                    acc.record_conflict(
                        attr_path,
                        Some(bv.to_string()),
                        None,
                        Some(rv.to_string()),
                        "Left deleted XML attribute while Right modified it",
                    );
                    attr_conflicts.push(XmlAttrConflict {
                        name: key,
                        left: None,
                        right: Some(rv.to_string()),
                    });
                }
            }
            (Some(bv), Some(lv), None) => {
                if bv == lv {
                    acc.auto_merged_paths += 1;
                } else {
                    acc.record_conflict(
                        attr_path,
                        Some(bv.to_string()),
                        Some(lv.to_string()),
                        None,
                        "Right deleted XML attribute while Left modified it",
                    );
                    attr_conflicts.push(XmlAttrConflict {
                        name: key,
                        left: Some(lv.to_string()),
                        right: None,
                    });
                }
            }
            (Some(_), None, None) => {
                acc.auto_merged_paths += 1;
            }
            (None, None, None) => {}
        }
    }

    // 2. Merge children (keyed element merge when unique, else 3-way sequence merge).
    let merged_children = if depth < MAX_XML_DEPTH {
        if let Some(use_attr) =
            detect_xml_children_key_mode(&base.children, &left.children, &right.children)
        {
            merge_xml_keyed_children(
                &elem_path,
                use_attr,
                &base.children,
                &left.children,
                &right.children,
                depth + 1,
                acc,
            )
        } else {
            merge_xml_sequence_children(
                &elem_path,
                &base.children,
                &left.children,
                &right.children,
                depth + 1,
                acc,
            )
        }
    } else {
        base.children.clone()
    };

    XmlElement {
        name: base.name.clone(),
        attrs: merged_attrs,
        attr_conflicts,
        children: merged_children,
    }
}

fn merge_xml_keyed_children(
    parent_path: &str,
    use_attr: bool,
    base: &[XmlChild],
    left: &[XmlChild],
    right: &[XmlChild],
    depth: usize,
    acc: &mut MergeAccumulator,
) -> Vec<XmlChild> {
    fn xml_children_to_map(
        slice: &[XmlChild],
        use_attr: bool,
    ) -> BTreeMap<String, &XmlElement> {
        slice
            .iter()
            .filter_map(|c| match c {
                XmlChild::Element(e) => Some((xml_element_key(e, use_attr), e)),
                _ => None,
            })
            .collect()
    }
    let b_map = xml_children_to_map(base, use_attr);
    let l_map = xml_children_to_map(left, use_attr);
    let r_map = xml_children_to_map(right, use_attr);

    let mut order = Vec::new();
    let mut seen = BTreeSet::new();
    for c in base.iter().chain(left.iter()).chain(right.iter()) {
        if let XmlChild::Element(e) = c {
            let k = xml_element_key(e, use_attr);
            if seen.insert(k.clone()) {
                order.push(k);
            }
        }
    }

    let mut out = Vec::with_capacity(order.len());
    for key in order {
        match (b_map.get(&key), l_map.get(&key), r_map.get(&key)) {
            (Some(&be), Some(&le), Some(&re)) => {
                if xml_elements_structurally_equal(le, be)
                    && xml_elements_structurally_equal(re, be)
                {
                    out.push(XmlChild::Element(be.clone()));
                } else {
                    out.push(XmlChild::Element(merge_xml_element(
                        parent_path,
                        be,
                        le,
                        re,
                        depth,
                        acc,
                    )));
                }
            }
            (None, Some(&le), None) => {
                acc.auto_merged_paths += 1;
                out.push(XmlChild::Element(le.clone()));
            }
            (None, None, Some(&re)) => {
                acc.auto_merged_paths += 1;
                out.push(XmlChild::Element(re.clone()));
            }
            (None, Some(&le), Some(&re)) => {
                if xml_elements_structurally_equal(le, re) {
                    acc.auto_merged_paths += 1;
                    out.push(XmlChild::Element(le.clone()));
                } else if le.name == re.name {
                    let empty = XmlElement {
                        name: le.name.clone(),
                        attrs: Vec::new(),
                        attr_conflicts: Vec::new(),
                        children: Vec::new(),
                    };
                    out.push(XmlChild::Element(merge_xml_element(
                        parent_path,
                        &empty,
                        le,
                        re,
                        depth,
                        acc,
                    )));
                } else {
                    acc.record_conflict(
                        format!("{parent_path}/{key}"),
                        None,
                        Some(xml_child_preview(&XmlChild::Element(le.clone()))),
                        Some(xml_child_preview(&XmlChild::Element(re.clone()))),
                        "Both sides added conflicting XML child elements",
                    );
                    out.push(XmlChild::Conflict {
                        left: vec![XmlChild::Element(le.clone())],
                        right: vec![XmlChild::Element(re.clone())],
                    });
                }
            }
            (Some(&be), None, Some(&re)) => {
                if xml_elements_structurally_equal(be, re) {
                    acc.auto_merged_paths += 1;
                } else {
                    acc.record_conflict(
                        format!("{parent_path}/{key}"),
                        Some(xml_child_preview(&XmlChild::Element(be.clone()))),
                        None,
                        Some(xml_child_preview(&XmlChild::Element(re.clone()))),
                        "Left deleted XML element while Right modified it",
                    );
                    out.push(XmlChild::Conflict {
                        left: Vec::new(),
                        right: vec![XmlChild::Element(re.clone())],
                    });
                }
            }
            (Some(&be), Some(&le), None) => {
                if xml_elements_structurally_equal(be, le) {
                    acc.auto_merged_paths += 1;
                } else {
                    acc.record_conflict(
                        format!("{parent_path}/{key}"),
                        Some(xml_child_preview(&XmlChild::Element(be.clone()))),
                        Some(xml_child_preview(&XmlChild::Element(le.clone()))),
                        None,
                        "Right deleted XML element while Left modified it",
                    );
                    out.push(XmlChild::Conflict {
                        left: vec![XmlChild::Element(le.clone())],
                        right: Vec::new(),
                    });
                }
            }
            (Some(_), None, None) => {
                acc.auto_merged_paths += 1;
            }
            (None, None, None) => {}
        }
    }
    out
}

fn merge_xml_sequence_children(
    parent_path: &str,
    base: &[XmlChild],
    left: &[XmlChild],
    right: &[XmlChild],
    depth: usize,
    acc: &mut MergeAccumulator,
) -> Vec<XmlChild> {
    let mut hooks = SeqMergeHooks {
        eq: xml_child_structurally_equal,
        key: xml_child_preview,
        merge_one: |idx: usize,
                    bc: &XmlChild,
                    lc: &XmlChild,
                    rc: &XmlChild,
                    a: &mut MergeAccumulator| match (bc, lc, rc) {
            (XmlChild::Element(be), XmlChild::Element(le), XmlChild::Element(re))
                if be.name == le.name && be.name == re.name =>
            {
                XmlChild::Element(merge_xml_element(parent_path, be, le, re, depth, a))
            }
            _ => {
                let path = if matches!(bc, XmlChild::Text(_) | XmlChild::Cdata(_)) {
                    format!("{parent_path}/#text")
                } else {
                    format!("{parent_path}[{idx}]")
                };
                a.record_conflict(
                    path,
                    Some(xml_child_preview(bc)),
                    Some(xml_child_preview(lc)),
                    Some(xml_child_preview(rc)),
                    "Both sides modified the same XML node differently",
                );
                XmlChild::Conflict {
                    left: vec![lc.clone()],
                    right: vec![rc.clone()],
                }
            }
        },
        make_conflict: |idx: usize,
                        b_sl: &[XmlChild],
                        l_sl: &[XmlChild],
                        r_sl: &[XmlChild],
                        a: &mut MergeAccumulator| {
            let join_preview = |sl: &[XmlChild]| -> String {
                sl.iter()
                    .map(xml_child_preview)
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            a.record_conflict(
                format!("{parent_path}[{idx}]"),
                Some(join_preview(b_sl)),
                Some(join_preview(l_sl)),
                Some(join_preview(r_sl)),
                "Both sides made divergent edits to XML child nodes",
            );
            XmlChild::Conflict {
                left: l_sl.to_vec(),
                right: r_sl.to_vec(),
            }
        },
    };
    merge_sequence_3way(base, left, right, acc, &mut hooks)
}

fn format_xml_open_tag(name: &str, attrs: &[(String, String)], self_closing: bool) -> String {
    let mut s = format!("<{name}");
    for (k, v) in attrs {
        s.push(' ');
        s.push_str(k);
        s.push_str("=\"");
        s.push_str(v);
        s.push('"');
    }
    if self_closing {
        s.push_str("/>");
    } else {
        s.push('>');
    }
    s
}

fn render_xml_element(elem: &XmlElement, indent: usize, out: &mut Vec<String>) {
    let pad = "  ".repeat(indent);
    let is_empty = elem.children.is_empty();

    if !elem.attr_conflicts.is_empty() {
        let mut left_attrs = elem.attrs.clone();
        let mut right_attrs = elem.attrs.clone();
        for c in &elem.attr_conflicts {
            if let Some(ref lv) = c.left {
                left_attrs.push((c.name.clone(), lv.clone()));
            }
            if let Some(ref rv) = c.right {
                right_attrs.push((c.name.clone(), rv.clone()));
            }
        }
        out.push("<<<<<<< LEFT".into());
        out.push(format!(
            "{pad}{}",
            format_xml_open_tag(&elem.name, &left_attrs, is_empty)
        ));
        out.push("=======".into());
        out.push(format!(
            "{pad}{}",
            format_xml_open_tag(&elem.name, &right_attrs, is_empty)
        ));
        out.push(">>>>>>> RIGHT".into());
        if !is_empty {
            for child in &elem.children {
                render_xml_child(child, indent + 1, out);
            }
            out.push(format!("{pad}</{}>", elem.name));
        }
        return;
    }

    if is_empty {
        out.push(format!(
            "{pad}{}",
            format_xml_open_tag(&elem.name, &elem.attrs, true)
        ));
        return;
    }

    // Inline single leaf text/CDATA child cleanly: `<tag>text</tag>`.
    if elem.children.len() == 1 {
        if let XmlChild::Text(t) | XmlChild::Cdata(t) = &elem.children[0] {
            if !t.contains('\n') {
                out.push(format!(
                    "{pad}{}{t}</{}>",
                    format_xml_open_tag(&elem.name, &elem.attrs, false),
                    elem.name
                ));
                return;
            }
        }
    }

    out.push(format!(
        "{pad}{}",
        format_xml_open_tag(&elem.name, &elem.attrs, false)
    ));
    for child in &elem.children {
        render_xml_child(child, indent + 1, out);
    }
    out.push(format!("{pad}</{}>", elem.name));
}

fn render_xml_child(child: &XmlChild, indent: usize, out: &mut Vec<String>) {
    let pad = "  ".repeat(indent);
    match child {
        XmlChild::Element(e) => render_xml_element(e, indent, out),
        XmlChild::Text(t) => out.push(format!("{pad}{t}")),
        XmlChild::Cdata(c) => out.push(format!("{pad}{c}")),
        XmlChild::Comment(c) => out.push(format!("{pad}{c}")),
        XmlChild::Conflict { left, right } => {
            out.push("<<<<<<< LEFT".into());
            for c in left {
                render_xml_child(c, indent, out);
            }
            out.push("=======".into());
            for c in right {
                render_xml_child(c, indent, out);
            }
            out.push(">>>>>>> RIGHT".into());
        }
    }
}

fn merge_xml_3way(left: &str, base: &str, right: &str) -> Result<StructuredMergeResult, String> {
    let b_doc = parse_xml_doc(base)?;
    let l_doc = parse_xml_doc(left)?;
    let r_doc = parse_xml_doc(right)?;

    let mut acc = MergeAccumulator::new();
    let prolog = if l_doc.prolog == b_doc.prolog {
        r_doc.prolog.clone()
    } else {
        l_doc.prolog.clone()
    };

    let mut lines = prolog;
    if b_doc.root.name != l_doc.root.name && b_doc.root.name != r_doc.root.name
        && l_doc.root.name != r_doc.root.name
    {
        acc.record_conflict(
            "/".into(),
            Some(b_doc.root.name.clone()),
            Some(l_doc.root.name.clone()),
            Some(r_doc.root.name.clone()),
            "Both sides renamed XML root element differently",
        );
        lines.push("<<<<<<< LEFT".into());
        render_xml_element(&l_doc.root, 0, &mut lines);
        lines.push("=======".into());
        render_xml_element(&r_doc.root, 0, &mut lines);
        lines.push(">>>>>>> RIGHT".into());
    } else {
        let merged_root =
            merge_xml_element("", &b_doc.root, &l_doc.root, &r_doc.root, 0, &mut acc);
        render_xml_element(&merged_root, 0, &mut lines);
    }

    let conflict_count = acc.conflicts.len();
    Ok(StructuredMergeResult {
        format: "xml".into(),
        merged_text: lines.join("\n"),
        auto_merged_paths: acc.auto_merged_paths,
        conflict_count,
        conflicts: acc.conflicts,
        used_structured_engine: true,
    })
}

// ============================================================================
// 4. TOML Pure-Rust AST Parser + Section/Key/Array-Table 3-Way Merge + Serializer
// ============================================================================

#[derive(Debug, Clone)]
enum TomlValue {
    Scalar(String),
    Array(Vec<TomlValue>),
    InlineTable(Vec<(String, TomlValue)>),
    Conflict {
        left: Option<Box<TomlValue>>,
        right: Option<Box<TomlValue>>,
    },
    ArraySliceConflict {
        left: Vec<TomlValue>,
        right: Vec<TomlValue>,
    },
}

#[derive(Debug, Clone)]
enum TomlSection {
    Table(Vec<(String, TomlValue)>),
    ArrayOfTables(Vec<Vec<(String, TomlValue)>>),
    ArrayTableConflict {
        left: Vec<Vec<(String, TomlValue)>>,
        right: Vec<Vec<(String, TomlValue)>>,
    },
}

#[derive(Debug, Clone)]
struct TomlDoc {
    sections: Vec<(String, TomlSection)>,
}

fn is_toml_section_header(trimmed: &str) -> bool {
    if let Some(inner) = trimmed.strip_prefix("[[").and_then(|s| s.strip_suffix("]]")) {
        let t = inner.trim();
        !t.is_empty() && !t.contains('[') && !t.contains(']') && !t.contains('=')
    } else if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let t = inner.trim();
        !t.is_empty() && !t.contains('[') && !t.contains(']') && !t.contains('=')
    } else {
        false
    }
}

fn strip_toml_inline_comment(s: &str) -> Result<&str, String> {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if b == b'\\' && q == b'"' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'#' {
            return Ok(s[..i].trim_end());
        }
    }
    if quote.is_some() {
        return Err("Unclosed quoted string in TOML".into());
    }
    Ok(s.trim_end())
}

fn toml_bracket_balance(s: &str) -> i32 {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    let mut depth = 0i32;
    for &b in bytes {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if b == b'\\' && q == b'"' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => quote = Some(b),
                b'#' => break,
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth -= 1,
                _ => {}
            }
        }
    }
    depth
}

fn parse_toml_value(raw: &str, depth: usize) -> Result<TomlValue, String> {
    if depth > MAX_NESTING_DEPTH {
        return Err("TOML nesting depth exceeded".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Empty TOML value".into());
    }
    // Triple-quoted multiline string scalar.
    if (trimmed.starts_with("\"\"\"") && trimmed.ends_with("\"\"\"") && trimmed.len() >= 6)
        || (trimmed.starts_with("'''") && trimmed.ends_with("'''") && trimmed.len() >= 6)
    {
        return Ok(TomlValue::Scalar(trimmed.to_string()));
    }
    if trimmed.starts_with('[') {
        if !trimmed.ends_with(']') {
            return Err("Unclosed TOML array".into());
        }
        let inner = trimmed[1..trimmed.len() - 1].trim();
        if inner.is_empty() {
            return Ok(TomlValue::Array(Vec::new()));
        }
        let parts = split_flow_items(inner)?;
        let mut items = Vec::with_capacity(parts.len());
        for p in parts {
            let clean_p = strip_toml_inline_comment(&p)?.trim();
            if !clean_p.is_empty() {
                items.push(parse_toml_value(clean_p, depth + 1)?);
            }
        }
        return Ok(TomlValue::Array(items));
    }
    if trimmed.starts_with('{') {
        if !trimmed.ends_with('}') {
            return Err("Unclosed TOML inline table".into());
        }
        let inner = trimmed[1..trimmed.len() - 1].trim();
        if inner.is_empty() {
            return Ok(TomlValue::InlineTable(Vec::new()));
        }
        let parts = split_flow_items(inner)?;
        let mut entries = Vec::with_capacity(parts.len());
        let mut seen = BTreeSet::new();
        for p in parts {
            let eq = find_unquoted_byte(&p, b'=')
                .ok_or_else(|| "Missing '=' in TOML inline table entry".to_string())?;
            let k = p[..eq].trim().to_string();
            let v = p[eq + 1..].trim();
            if k.is_empty() || v.is_empty() {
                return Err("Empty key or value in TOML inline table".into());
            }
            if !seen.insert(k.clone()) {
                return Err(format!("Duplicate key '{k}' in TOML inline table"));
            }
            entries.push((k, parse_toml_value(v, depth + 1)?));
        }
        return Ok(TomlValue::InlineTable(entries));
    }
    let clean = strip_toml_inline_comment(trimmed)?.trim();
    if clean.is_empty() {
        return Err("Missing TOML value".into());
    }
    Ok(TomlValue::Scalar(clean.to_string()))
}

fn parse_toml_doc(input: &str) -> Result<TomlDoc, String> {
    let cleaned = input.trim_start_matches('\u{feff}');
    if cleaned.trim().is_empty() {
        return Err("Empty TOML document".into());
    }
    let norm = cleaned.replace("\r\n", "\n").replace('\r', "\n");
    let raw_lines: Vec<&str> = norm.split('\n').collect();

    let mut sections: Vec<(String, TomlSection)> = Vec::new();
    let mut section_idx: BTreeMap<String, usize> = BTreeMap::new();
    let mut current_sec_idx: Option<usize> = None;
    let mut has_any = false;
    let mut i = 0usize;

    while i < raw_lines.len() {
        let trimmed = raw_lines[i].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        if trimmed.starts_with("[[") {
            let header_clean = strip_toml_inline_comment(trimmed)?.trim();
            let Some(name_raw) = header_clean
                .strip_prefix("[[")
                .and_then(|s| s.strip_suffix("]]"))
            else {
                return Err(format!("Malformed TOML array-of-tables header: {trimmed}"));
            };
            let name = name_raw.trim().to_string();
            if name.is_empty() || name.contains('[') || name.contains(']') || name.contains('=') {
                return Err(format!("Invalid TOML array-of-tables name: {name}"));
            }
            has_any = true;
            if let Some(&idx) = section_idx.get(&name) {
                match &mut sections[idx].1 {
                    TomlSection::ArrayOfTables(list) => list.push(Vec::new()),
                    _ => {
                        return Err(format!(
                            "Cannot redefine TOML table [{name}] as [[{name}]]"
                        ))
                    }
                }
                current_sec_idx = Some(idx);
            } else {
                let idx = sections.len();
                section_idx.insert(name.clone(), idx);
                sections.push((name, TomlSection::ArrayOfTables(vec![Vec::new()])));
                current_sec_idx = Some(idx);
            }
            i += 1;
            continue;
        }
        if trimmed.starts_with('[') {
            let header_clean = strip_toml_inline_comment(trimmed)?.trim();
            let Some(name_raw) = header_clean
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
            else {
                return Err(format!("Malformed TOML table header: {trimmed}"));
            };
            let name = name_raw.trim().to_string();
            if name.is_empty() || name.contains('[') || name.contains(']') || name.contains('=') {
                return Err(format!("Invalid TOML table name: {name}"));
            }
            has_any = true;
            if let Some(&idx) = section_idx.get(&name) {
                if !matches!(sections[idx].1, TomlSection::Table(_)) {
                    return Err(format!(
                        "Cannot redefine TOML array-table [[{name}]] as [{name}]"
                    ));
                }
                current_sec_idx = Some(idx);
            } else {
                let idx = sections.len();
                section_idx.insert(name.clone(), idx);
                sections.push((name, TomlSection::Table(Vec::new())));
                current_sec_idx = Some(idx);
            }
            i += 1;
            continue;
        }

        let Some(eq) = find_unquoted_byte(trimmed, b'=') else {
            return Err(format!("Invalid TOML line (expected key = value): {trimmed}"));
        };
        let key = trimmed[..eq].trim().to_string();
        if key.is_empty() {
            return Err("Empty key in TOML assignment".into());
        }
        let mut val_buf = trimmed[eq + 1..].trim().to_string();
        if val_buf.is_empty() {
            return Err(format!("Missing value for TOML key '{key}'"));
        }

        // Accumulate multi-line triple-quoted strings or multi-line `[...]` / `{...}` values.
        if (val_buf.starts_with("\"\"\"") && !(val_buf.len() >= 6 && val_buf.ends_with("\"\"\"")))
            || (val_buf.starts_with("'''") && !(val_buf.len() >= 6 && val_buf.ends_with("'''")))
        {
            let delim = if val_buf.starts_with("\"\"\"") {
                "\"\"\""
            } else {
                "'''"
            };
            let mut closed = false;
            while i + 1 < raw_lines.len() {
                i += 1;
                val_buf.push('\n');
                val_buf.push_str(raw_lines[i]);
                if raw_lines[i].trim_end().ends_with(delim) {
                    closed = true;
                    break;
                }
            }
            if !closed {
                return Err("Unclosed multi-line TOML string".into());
            }
        } else {
            let mut balance = toml_bracket_balance(&val_buf);
            while balance > 0 && i + 1 < raw_lines.len() {
                i += 1;
                let next_clean = strip_toml_inline_comment(raw_lines[i].trim())?.trim();
                if !next_clean.is_empty() {
                    val_buf.push(' ');
                    val_buf.push_str(next_clean);
                    balance += toml_bracket_balance(next_clean);
                }
            }
            if balance != 0 {
                return Err(format!("Unbalanced brackets in TOML value for key '{key}'"));
            }
        }

        let parsed_val = parse_toml_value(&val_buf, 0)?;
        has_any = true;

        let target_idx = match current_sec_idx {
            Some(idx) => idx,
            None => {
                if let Some(&idx) = section_idx.get("") {
                    idx
                } else {
                    let idx = sections.len();
                    section_idx.insert(String::new(), idx);
                    sections.push((String::new(), TomlSection::Table(Vec::new())));
                    idx
                }
            }
        };

        let table_entries = match &mut sections[target_idx].1 {
            TomlSection::Table(entries) => entries,
            TomlSection::ArrayOfTables(list) => list.last_mut().unwrap(),
            TomlSection::ArrayTableConflict { .. } => unreachable!(),
        };
        if table_entries.iter().any(|(k, _)| k == &key) {
            return Err(format!("Duplicate TOML key '{key}' in same table"));
        }
        table_entries.push((key, parsed_val));
        i += 1;
    }

    if !has_any {
        return Err("No TOML tables or keys found".into());
    }
    Ok(TomlDoc { sections })
}

fn toml_val_equal(a: &TomlValue, b: &TomlValue) -> bool {
    match (a, b) {
        (TomlValue::Scalar(sa), TomlValue::Scalar(sb)) => sa.trim() == sb.trim(),
        (TomlValue::Array(aa), TomlValue::Array(ab)) => {
            aa.len() == ab.len() && aa.iter().zip(ab.iter()).all(|(x, y)| toml_val_equal(x, y))
        }
        (TomlValue::InlineTable(ta), TomlValue::InlineTable(tb)) => toml_table_equal(ta, tb),
        _ => false,
    }
}

fn toml_table_equal(a: &[(String, TomlValue)], b: &[(String, TomlValue)]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let map_b: BTreeMap<&str, &TomlValue> = b.iter().map(|(k, v)| (k.as_str(), v)).collect();
    a.iter()
        .all(|(k, va)| map_b.get(k.as_str()).is_some_and(|vb| toml_val_equal(va, vb)))
}

fn render_toml_value(val: &TomlValue) -> String {
    match val {
        TomlValue::Scalar(s) => s.clone(),
        TomlValue::Array(items) => {
            let inner: Vec<String> = items.iter().map(render_toml_value).collect();
            format!("[{}]", inner.join(", "))
        }
        TomlValue::InlineTable(entries) => {
            let inner: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{k} = {}", render_toml_value(v)))
                .collect();
            format!("{{ {} }}", inner.join(", "))
        }
        TomlValue::Conflict { left, right } => {
            let l = left.as_deref().map(render_toml_value).unwrap_or_default();
            let r = right.as_deref().map(render_toml_value).unwrap_or_default();
            format!("<<<<<<< LEFT\n{l}\n=======\n{r}\n>>>>>>> RIGHT")
        }
        TomlValue::ArraySliceConflict { left, right } => {
            let l = left.iter().map(render_toml_value).collect::<Vec<_>>().join(", ");
            let r = right.iter().map(render_toml_value).collect::<Vec<_>>().join(", ");
            format!("<<<<<<< LEFT\n{l}\n=======\n{r}\n>>>>>>> RIGHT")
        }
    }
}

fn render_toml_table_key(entries: &[(String, TomlValue)]) -> String {
    let mut sorted: Vec<(&str, String)> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), render_toml_value(v)))
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    sorted
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(";")
}

fn merge_toml_value(
    path: &str,
    base: &TomlValue,
    left: &TomlValue,
    right: &TomlValue,
    depth: usize,
    acc: &mut MergeAccumulator,
) -> TomlValue {
    if toml_val_equal(left, base) && toml_val_equal(right, base) {
        return base.clone();
    }

    if depth < MAX_NESTING_DEPTH {
        if let (
            TomlValue::InlineTable(bt),
            TomlValue::InlineTable(lt),
            TomlValue::InlineTable(rt),
        ) = (base, left, right)
        {
            return TomlValue::InlineTable(merge_toml_table_entries(
                path,
                bt,
                lt,
                rt,
                depth + 1,
                acc,
            ));
        }

        if let (TomlValue::Array(ba), TomlValue::Array(la), TomlValue::Array(ra)) =
            (base, left, right)
        {
            let mut hooks = SeqMergeHooks {
                eq: toml_val_equal,
                key: render_toml_value,
                merge_one: |idx: usize,
                            bv: &TomlValue,
                            lv: &TomlValue,
                            rv: &TomlValue,
                            a: &mut MergeAccumulator| {
                    let child_path = join_index_path(path, idx);
                    merge_toml_value(&child_path, bv, lv, rv, depth + 1, a)
                },
                make_conflict: |idx: usize,
                                b_sl: &[TomlValue],
                                l_sl: &[TomlValue],
                                r_sl: &[TomlValue],
                                a: &mut MergeAccumulator| {
                    let child_path = join_index_path(path, idx);
                    let fmt_sl = |sl: &[TomlValue]| -> String {
                        sl.iter()
                            .map(render_toml_value)
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    a.record_conflict(
                        child_path,
                        Some(fmt_sl(b_sl)),
                        Some(fmt_sl(l_sl)),
                        Some(fmt_sl(r_sl)),
                        "Both sides made divergent edits to the same TOML array slice",
                    );
                    TomlValue::ArraySliceConflict {
                        left: l_sl.to_vec(),
                        right: r_sl.to_vec(),
                    }
                },
            };
            return TomlValue::Array(merge_sequence_3way(ba, la, ra, acc, &mut hooks));
        }
    }

    if toml_val_equal(left, base) {
        acc.auto_merged_paths += 1;
        return right.clone();
    }
    if toml_val_equal(right, base) {
        acc.auto_merged_paths += 1;
        return left.clone();
    }
    if toml_val_equal(left, right) {
        acc.auto_merged_paths += 1;
        return left.clone();
    }

    acc.record_conflict(
        path.to_string(),
        Some(render_toml_value(base)),
        Some(render_toml_value(left)),
        Some(render_toml_value(right)),
        "Both sides modified the same TOML value differently",
    );
    TomlValue::Conflict {
        left: Some(Box::new(left.clone())),
        right: Some(Box::new(right.clone())),
    }
}

fn merge_toml_table_entries(
    section_path: &str,
    base: &[(String, TomlValue)],
    left: &[(String, TomlValue)],
    right: &[(String, TomlValue)],
    depth: usize,
    acc: &mut MergeAccumulator,
) -> Vec<(String, TomlValue)> {
    let b_map: BTreeMap<&str, &TomlValue> = base.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let l_map: BTreeMap<&str, &TomlValue> = left.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let r_map: BTreeMap<&str, &TomlValue> = right.iter().map(|(k, v)| (k.as_str(), v)).collect();

    let mut order = Vec::new();
    let mut seen = BTreeSet::new();
    for (k, _) in base.iter().chain(left.iter()).chain(right.iter()) {
        if seen.insert(k.as_str()) {
            order.push(k.clone());
        }
    }

    let mut out = Vec::with_capacity(order.len());
    for key in order {
        let child_path = join_field_path(section_path, &key);
        match (
            b_map.get(key.as_str()),
            l_map.get(key.as_str()),
            r_map.get(key.as_str()),
        ) {
            (Some(&bv), Some(&lv), Some(&rv)) => {
                out.push((
                    key,
                    merge_toml_value(&child_path, bv, lv, rv, depth, acc),
                ));
            }
            (None, Some(&lv), None) => {
                acc.auto_merged_paths += 1;
                out.push((key, lv.clone()));
            }
            (None, None, Some(&rv)) => {
                acc.auto_merged_paths += 1;
                out.push((key, rv.clone()));
            }
            (None, Some(&lv), Some(&rv)) => {
                if toml_val_equal(lv, rv) {
                    acc.auto_merged_paths += 1;
                    out.push((key, lv.clone()));
                } else {
                    acc.record_conflict(
                        child_path,
                        None,
                        Some(render_toml_value(lv)),
                        Some(render_toml_value(rv)),
                        "Both sides added the same TOML key with different values",
                    );
                    out.push((
                        key,
                        TomlValue::Conflict {
                            left: Some(Box::new(lv.clone())),
                            right: Some(Box::new(rv.clone())),
                        },
                    ));
                }
            }
            (Some(&bv), None, Some(&rv)) => {
                if toml_val_equal(bv, rv) {
                    acc.auto_merged_paths += 1;
                } else {
                    acc.record_conflict(
                        child_path,
                        Some(render_toml_value(bv)),
                        None,
                        Some(render_toml_value(rv)),
                        "Left deleted TOML key while Right modified it",
                    );
                    out.push((
                        key,
                        TomlValue::Conflict {
                            left: None,
                            right: Some(Box::new(rv.clone())),
                        },
                    ));
                }
            }
            (Some(&bv), Some(&lv), None) => {
                if toml_val_equal(bv, lv) {
                    acc.auto_merged_paths += 1;
                } else {
                    acc.record_conflict(
                        child_path,
                        Some(render_toml_value(bv)),
                        Some(render_toml_value(lv)),
                        None,
                        "Right deleted TOML key while Left modified it",
                    );
                    out.push((
                        key,
                        TomlValue::Conflict {
                            left: Some(Box::new(lv.clone())),
                            right: None,
                        },
                    ));
                }
            }
            (Some(_), None, None) => {
                acc.auto_merged_paths += 1;
            }
            (None, None, None) => {}
        }
    }
    out
}

fn detect_toml_array_table_key(
    base: &[Vec<(String, TomlValue)>],
    left: &[Vec<(String, TomlValue)>],
    right: &[Vec<(String, TomlValue)>],
) -> Option<&'static str> {
    if base.is_empty() && left.is_empty() && right.is_empty() {
        return None;
    }
    for cand in ["id", "name", "key"] {
        let valid = [base, left, right].into_iter().all(|list| {
            let mut seen = BTreeSet::new();
            list.iter().all(|table| {
                let Some((_, TomlValue::Scalar(s))) = table.iter().find(|(k, _)| k == cand) else {
                    return false;
                };
                let t = s.trim();
                !t.is_empty() && seen.insert(t.to_string())
            })
        });
        if valid {
            return Some(cand);
        }
    }
    None
}

fn toml_table_key_val(table: &[(String, TomlValue)], field: &str) -> String {
    table
        .iter()
        .find(|(k, _)| k == field)
        .map(|(_, v)| render_toml_value(v))
        .unwrap_or_default()
}

fn merge_toml_array_of_tables(
    sec_name: &str,
    base: &[Vec<(String, TomlValue)>],
    left: &[Vec<(String, TomlValue)>],
    right: &[Vec<(String, TomlValue)>],
    acc: &mut MergeAccumulator,
) -> TomlSection {
    if let Some(field) = detect_toml_array_table_key(base, left, right) {
        let b_map: BTreeMap<String, &Vec<(String, TomlValue)>> = base
            .iter()
            .map(|t| (toml_table_key_val(t, field), t))
            .collect();
        let l_map: BTreeMap<String, &Vec<(String, TomlValue)>> = left
            .iter()
            .map(|t| (toml_table_key_val(t, field), t))
            .collect();
        let r_map: BTreeMap<String, &Vec<(String, TomlValue)>> = right
            .iter()
            .map(|t| (toml_table_key_val(t, field), t))
            .collect();

        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        for t in base.iter().chain(left.iter()).chain(right.iter()) {
            let k = toml_table_key_val(t, field);
            if seen.insert(k.clone()) {
                order.push(k);
            }
        }

        let mut merged = Vec::new();
        for key in order {
            let item_path = format!("{sec_name}[{field}={key}]");
            match (b_map.get(&key), l_map.get(&key), r_map.get(&key)) {
                (Some(&bt), Some(&lt), Some(&rt)) => {
                    merged.push(merge_toml_table_entries(&item_path, bt, lt, rt, 1, acc));
                }
                (None, Some(&lt), None) => {
                    acc.auto_merged_paths += 1;
                    merged.push(lt.clone());
                }
                (None, None, Some(&rt)) => {
                    acc.auto_merged_paths += 1;
                    merged.push(rt.clone());
                }
                (None, Some(&lt), Some(&rt)) => {
                    merged.push(merge_toml_table_entries(&item_path, &[], lt, rt, 1, acc));
                }
                (Some(&bt), None, Some(&rt)) => {
                    if toml_table_equal(bt, rt) {
                        acc.auto_merged_paths += 1;
                    } else {
                        acc.record_conflict(
                            item_path,
                            Some(render_toml_table_key(bt)),
                            None,
                            Some(render_toml_table_key(rt)),
                            "Left deleted TOML array-table entry while Right modified it",
                        );
                        merged.push(rt.clone());
                    }
                }
                (Some(&bt), Some(&lt), None) => {
                    if toml_table_equal(bt, lt) {
                        acc.auto_merged_paths += 1;
                    } else {
                        acc.record_conflict(
                            item_path,
                            Some(render_toml_table_key(bt)),
                            Some(render_toml_table_key(lt)),
                            None,
                            "Right deleted TOML array-table entry while Left modified it",
                        );
                        merged.push(lt.clone());
                    }
                }
                (Some(_), None, None) => {
                    acc.auto_merged_paths += 1;
                }
                (None, None, None) => {}
            }
        }
        return TomlSection::ArrayOfTables(merged);
    }

    if base.len() == left.len() && base.len() == right.len() {
        let mut out = Vec::with_capacity(base.len());
        for i in 0..base.len() {
            let item_path = join_index_path(sec_name, i);
            out.push(merge_toml_table_entries(
                &item_path, &base[i], &left[i], &right[i], 1, acc,
            ));
        }
        return TomlSection::ArrayOfTables(out);
    }

    let l_eq_b = left.len() == base.len()
        && left
            .iter()
            .zip(base.iter())
            .all(|(a, b)| toml_table_equal(a, b));
    let r_eq_b = right.len() == base.len()
        && right
            .iter()
            .zip(base.iter())
            .all(|(a, b)| toml_table_equal(a, b));
    let l_eq_r = left.len() == right.len()
        && left
            .iter()
            .zip(right.iter())
            .all(|(a, b)| toml_table_equal(a, b));

    if l_eq_b && r_eq_b {
        TomlSection::ArrayOfTables(base.to_vec())
    } else if !l_eq_b && r_eq_b {
        acc.auto_merged_paths += 1;
        TomlSection::ArrayOfTables(left.to_vec())
    } else if l_eq_b && !r_eq_b {
        acc.auto_merged_paths += 1;
        TomlSection::ArrayOfTables(right.to_vec())
    } else if l_eq_r {
        acc.auto_merged_paths += 1;
        TomlSection::ArrayOfTables(left.to_vec())
    } else {
        acc.record_conflict(
            sec_name.to_string(),
            Some(format!("{} entries", base.len())),
            Some(format!("{} entries", left.len())),
            Some(format!("{} entries", right.len())),
            "Both sides made divergent edits to TOML array-of-tables",
        );
        TomlSection::ArrayTableConflict {
            left: left.to_vec(),
            right: right.to_vec(),
        }
    }
}

fn render_toml_kv_lines(key: &str, val: &TomlValue, out: &mut Vec<String>) {
    match val {
        TomlValue::Conflict { left, right } => {
            out.push("<<<<<<< LEFT".into());
            if let Some(lv) = left {
                out.push(format!("{key} = {}", render_toml_value(lv)));
            }
            out.push("=======".into());
            if let Some(rv) = right {
                out.push(format!("{key} = {}", render_toml_value(rv)));
            }
            out.push(">>>>>>> RIGHT".into());
        }
        TomlValue::Array(items)
            if items
                .iter()
                .any(|x| matches!(x, TomlValue::Conflict { .. } | TomlValue::ArraySliceConflict { .. })) =>
        {
            out.push(format!("{key} = ["));
            let total = items.len();
            for (idx, item) in items.iter().enumerate() {
                let comma = if idx + 1 < total { "," } else { "" };
                match item {
                    TomlValue::Conflict { left, right } => {
                        out.push("<<<<<<< LEFT".into());
                        if let Some(lv) = left {
                            out.push(format!("  {}{comma}", render_toml_value(lv)));
                        }
                        out.push("=======".into());
                        if let Some(rv) = right {
                            out.push(format!("  {}{comma}", render_toml_value(rv)));
                        }
                        out.push(">>>>>>> RIGHT".into());
                    }
                    TomlValue::ArraySliceConflict { left, right } => {
                        out.push("<<<<<<< LEFT".into());
                        for lv in left {
                            out.push(format!("  {},", render_toml_value(lv)));
                        }
                        out.push("=======".into());
                        for rv in right {
                            out.push(format!("  {},", render_toml_value(rv)));
                        }
                        out.push(">>>>>>> RIGHT".into());
                    }
                    other => out.push(format!("  {}{comma}", render_toml_value(other))),
                }
            }
            out.push("]".into());
        }
        TomlValue::InlineTable(entries)
            if entries
                .iter()
                .any(|(_, v)| matches!(v, TomlValue::Conflict { .. })) =>
        {
            let mut left_parts = Vec::new();
            let mut right_parts = Vec::new();
            for (ik, iv) in entries {
                match iv {
                    TomlValue::Conflict { left, right } => {
                        if let Some(lv) = left {
                            left_parts.push(format!("{ik} = {}", render_toml_value(lv)));
                        }
                        if let Some(rv) = right {
                            right_parts.push(format!("{ik} = {}", render_toml_value(rv)));
                        }
                    }
                    other => {
                        let s = format!("{ik} = {}", render_toml_value(other));
                        left_parts.push(s.clone());
                        right_parts.push(s);
                    }
                }
            }
            out.push("<<<<<<< LEFT".into());
            out.push(format!("{key} = {{ {} }}", left_parts.join(", ")));
            out.push("=======".into());
            out.push(format!("{key} = {{ {} }}", right_parts.join(", ")));
            out.push(">>>>>>> RIGHT".into());
        }
        other => out.push(format!("{key} = {}", render_toml_value(other))),
    }
}

fn render_toml_doc(doc: &TomlDoc) -> String {
    let mut blocks: Vec<String> = Vec::new();
    for (name, section) in &doc.sections {
        match section {
            TomlSection::Table(entries) => {
                if name.is_empty() && entries.is_empty() {
                    continue;
                }
                let mut lines = Vec::new();
                if !name.is_empty() {
                    lines.push(format!("[{name}]"));
                }
                for (k, v) in entries {
                    render_toml_kv_lines(k, v, &mut lines);
                }
                blocks.push(lines.join("\n"));
            }
            TomlSection::ArrayOfTables(tables) => {
                for table in tables {
                    let mut lines = vec![format!("[[{name}]]")];
                    for (k, v) in table {
                        render_toml_kv_lines(k, v, &mut lines);
                    }
                    blocks.push(lines.join("\n"));
                }
            }
            TomlSection::ArrayTableConflict { left, right } => {
                let mut lines = vec!["<<<<<<< LEFT".to_string()];
                for table in left {
                    lines.push(format!("[[{name}]]"));
                    for (k, v) in table {
                        render_toml_kv_lines(k, v, &mut lines);
                    }
                }
                lines.push("=======".into());
                for table in right {
                    lines.push(format!("[[{name}]]"));
                    for (k, v) in table {
                        render_toml_kv_lines(k, v, &mut lines);
                    }
                }
                lines.push(">>>>>>> RIGHT".into());
                blocks.push(lines.join("\n"));
            }
        }
    }
    blocks.join("\n\n")
}

fn merge_toml_3way(left: &str, base: &str, right: &str) -> Result<StructuredMergeResult, String> {
    let b_doc = parse_toml_doc(base)?;
    let l_doc = parse_toml_doc(left)?;
    let r_doc = parse_toml_doc(right)?;

    let b_map: BTreeMap<&str, &TomlSection> = b_doc
        .sections
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    let l_map: BTreeMap<&str, &TomlSection> = l_doc
        .sections
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    let r_map: BTreeMap<&str, &TomlSection> = r_doc
        .sections
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();

    // Keep root section (`""`) first if present anywhere, then Base order, Left-added, Right-added.
    let mut order: Vec<String> = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    if b_map.contains_key("") || l_map.contains_key("") || r_map.contains_key("") {
        seen.insert("");
        order.push(String::new());
    }
    for (k, _) in b_doc
        .sections
        .iter()
        .chain(l_doc.sections.iter())
        .chain(r_doc.sections.iter())
    {
        if seen.insert(k.as_str()) {
            order.push(k.clone());
        }
    }

    let mut acc = MergeAccumulator::new();
    let mut merged_sections: Vec<(String, TomlSection)> = Vec::new();

    for sec_name in order {
        match (
            b_map.get(sec_name.as_str()),
            l_map.get(sec_name.as_str()),
            r_map.get(sec_name.as_str()),
        ) {
            (
                Some(TomlSection::Table(bt)),
                Some(TomlSection::Table(lt)),
                Some(TomlSection::Table(rt)),
            ) => {
                let entries = merge_toml_table_entries(&sec_name, bt, lt, rt, 0, &mut acc);
                merged_sections.push((sec_name, TomlSection::Table(entries)));
            }
            (
                Some(TomlSection::ArrayOfTables(ba)),
                Some(TomlSection::ArrayOfTables(la)),
                Some(TomlSection::ArrayOfTables(ra)),
            ) => {
                let merged = merge_toml_array_of_tables(&sec_name, ba, la, ra, &mut acc);
                merged_sections.push((sec_name, merged));
            }
            (None, Some(&ls), None) => {
                acc.auto_merged_paths += 1;
                merged_sections.push((sec_name, ls.clone()));
            }
            (None, None, Some(&rs)) => {
                acc.auto_merged_paths += 1;
                merged_sections.push((sec_name, rs.clone()));
            }
            (None, Some(TomlSection::Table(lt)), Some(TomlSection::Table(rt))) => {
                let entries = merge_toml_table_entries(&sec_name, &[], lt, rt, 0, &mut acc);
                merged_sections.push((sec_name, TomlSection::Table(entries)));
            }
            (
                None,
                Some(TomlSection::ArrayOfTables(la)),
                Some(TomlSection::ArrayOfTables(ra)),
            ) => {
                let merged = merge_toml_array_of_tables(&sec_name, &[], la, ra, &mut acc);
                merged_sections.push((sec_name, merged));
            }
            (Some(TomlSection::Table(bt)), None, Some(TomlSection::Table(rt))) => {
                if toml_table_equal(bt, rt) {
                    acc.auto_merged_paths += 1;
                } else {
                    acc.record_conflict(
                        sec_name.clone(),
                        Some(render_toml_table_key(bt)),
                        None,
                        Some(render_toml_table_key(rt)),
                        "Left deleted TOML section while Right modified it",
                    );
                    merged_sections.push((sec_name, TomlSection::Table(rt.clone())));
                }
            }
            (Some(TomlSection::Table(bt)), Some(TomlSection::Table(lt)), None) => {
                if toml_table_equal(bt, lt) {
                    acc.auto_merged_paths += 1;
                } else {
                    acc.record_conflict(
                        sec_name.clone(),
                        Some(render_toml_table_key(bt)),
                        Some(render_toml_table_key(lt)),
                        None,
                        "Right deleted TOML section while Left modified it",
                    );
                    merged_sections.push((sec_name, TomlSection::Table(lt.clone())));
                }
            }
            (Some(_), None, None) => {
                acc.auto_merged_paths += 1;
            }
            (Some(_), Some(&ls), Some(&rs)) => {
                // Mismatched section kind (e.g. Table vs ArrayOfTables) -> record conflict.
                acc.record_conflict(
                    sec_name.clone(),
                    Some("table/array-table".into()),
                    Some("left".into()),
                    Some("right".into()),
                    "Incompatible TOML section kind change between Left and Right",
                );
                let _ = rs;
                merged_sections.push((sec_name, ls.clone()));
            }
            _ => {}
        }
    }

    let merged_text = render_toml_doc(&TomlDoc {
        sections: merged_sections,
    });
    let conflict_count = acc.conflicts.len();

    Ok(StructuredMergeResult {
        format: "toml".into(),
        merged_text,
        auto_merged_paths: acc.auto_merged_paths,
        conflict_count,
        conflicts: acc.conflicts,
        used_structured_engine: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- Auto Format Detection ----

    #[test]
    fn detects_formats_from_extension_and_content_sniffing() {
        assert_eq!(
            detect_structured_format(Some("config/app.json"), "", "", ""),
            Some(StructuredFormat::Json)
        );
        assert_eq!(
            detect_structured_format(Some("settings.jsonc"), "", "", ""),
            Some(StructuredFormat::Json)
        );
        assert_eq!(
            detect_structured_format(Some("deploy.yml"), "", "", ""),
            Some(StructuredFormat::Yaml)
        );
        assert_eq!(
            detect_structured_format(Some("App.csproj"), "", "", ""),
            Some(StructuredFormat::Xml)
        );
        assert_eq!(
            detect_structured_format(Some("Cargo.toml"), "", "", ""),
            Some(StructuredFormat::Toml)
        );

        // Sniff without extension.
        assert_eq!(
            detect_structured_format(None, r#"{"a": 1}"#, "", ""),
            Some(StructuredFormat::Json)
        );
        assert_eq!(
            detect_structured_format(None, "<root><a/></root>", "", ""),
            Some(StructuredFormat::Xml)
        );
        assert_eq!(
            detect_structured_format(None, "[server]\nhost = \"127.0.0.1\"\n", "", ""),
            Some(StructuredFormat::Toml)
        );
        assert_eq!(
            detect_structured_format(None, "server:\n  port: 8080\n", "", ""),
            Some(StructuredFormat::Yaml)
        );
        assert_eq!(
            detect_structured_format(None, "just plain prose text\nline two", "", ""),
            None
        );
    }

    // ---- JSON Tests ----

    #[test]
    fn json_reordered_keys_and_concurrent_distinct_edits_auto_merge_zero_conflicts() {
        let base = r#"{
  "host": "localhost",
  "port": 8080,
  "nested": {
    "alpha": 1,
    "beta": 2
  }
}"#;
        // Left completely reorders keys AND edits `host` + `nested.alpha`.
        let left = r#"{
  "nested": {
    "beta": 2,
    "alpha": 10
  },
  "port": 8080,
  "host": "0.0.0.0"
}"#;
        // Right edits `port` + `nested.beta` + adds `tls`.
        let right = r#"{
  "host": "localhost",
  "port": 9443,
  "tls": true,
  "nested": {
    "alpha": 1,
    "beta": 20
  }
}"#;

        let res =
            merge_three_way_structured(left, base, right, StructuredFormat::Auto, Some("cfg.json"))
                .unwrap();
        assert!(res.used_structured_engine);
        assert_eq!(res.format, "json");
        assert_eq!(res.conflict_count, 0);
        assert!(res.conflicts.is_empty());
        assert_eq!(res.auto_merged_paths, 5);

        let merged: JsonValue = serde_json::from_str(&res.merged_text).unwrap();
        assert_eq!(merged["host"], "0.0.0.0");
        assert_eq!(merged["port"], 9443);
        assert_eq!(merged["tls"], true);
        assert_eq!(merged["nested"]["alpha"], 10);
        assert_eq!(merged["nested"]["beta"], 20);
    }

    #[test]
    fn json_identical_edits_auto_merge_and_divergent_edits_emit_conflict() {
        let base = r#"{"a": 1, "b": 2, "c": 3}"#;
        let left = r#"{"c": 30, "a": 100, "b": 99}"#;
        let right = r#"{"a": 100, "b": 77, "c": 3}"#;

        let res = merge_three_way_structured(left, base, right, StructuredFormat::Json, None).unwrap();
        assert!(res.used_structured_engine);
        assert_eq!(res.conflict_count, 1);
        assert_eq!(res.conflicts.len(), 1);
        assert_eq!(res.conflicts[0].path, "b");
        assert_eq!(res.conflicts[0].base_value.as_deref(), Some("2"));
        assert_eq!(res.conflicts[0].left_value.as_deref(), Some("99"));
        assert_eq!(res.conflicts[0].right_value.as_deref(), Some("77"));
        assert!(res.auto_merged_paths >= 2);
        assert!(res.merged_text.contains("<<<<<<< LEFT"));
        assert!(res.merged_text.contains("\"a\": 100"));
        assert!(res.merged_text.contains("\"c\": 30"));
    }

    #[test]
    fn json_malformed_input_falls_back_gracefully() {
        let base = "{\n  \"a\": 1\n}";
        let left = "{\n  \"a\": 2\n"; // missing closing brace
        let right = "{\n  \"a\": 1\n}";

        let res =
            merge_three_way_structured(left, base, right, StructuredFormat::Json, Some("bad.json"))
                .unwrap();
        assert!(!res.used_structured_engine);
        assert_eq!(res.format, "json");
        assert_eq!(res.conflict_count, 0);
        assert!(res.merged_text.contains("\"a\": 2"));
    }

    // ---- YAML Tests ----

    #[test]
    fn yaml_reordered_keys_and_concurrent_edits_auto_merge_zero_conflicts() {
        let base = "\
server:
  host: localhost
  port: 8080
features:
  - name: auth
    enabled: true
  - name: cache
    enabled: false
";
        // Left reorders top-level keys, reorders server keys, and updates host + cache.
        let left = "\
features:
  - name: cache
    enabled: true
  - name: auth
    enabled: true
server:
  port: 8080
  host: 127.0.0.1
";
        // Right edits port and adds timeout.
        let right = "\
server:
  host: localhost
  port: 9090
  timeout: 30
features:
  - name: auth
    enabled: true
  - name: cache
    enabled: false
";

        let res =
            merge_three_way_structured(left, base, right, StructuredFormat::Auto, Some("app.yaml"))
                .unwrap();
        assert!(res.used_structured_engine);
        assert_eq!(res.format, "yaml");
        assert_eq!(res.conflict_count, 0);
        assert!(res.auto_merged_paths >= 4);
        assert!(res.merged_text.contains("host: 127.0.0.1"));
        assert!(res.merged_text.contains("port: 9090"));
        assert!(res.merged_text.contains("timeout: 30"));
        assert!(res.merged_text.contains("name: cache"));
        assert!(!res.merged_text.contains("<<<<<<< LEFT"));
    }

    #[test]
    fn yaml_identical_and_divergent_edits_and_malformed_fallback() {
        let base = "env: prod\nreplicas: 2\n";
        let left = "replicas: 4\nenv: staging\n";
        let right = "env: staging\nreplicas: 6\n";

        let res = merge_three_way_structured(left, base, right, StructuredFormat::Yaml, None).unwrap();
        assert!(res.used_structured_engine);
        assert_eq!(res.conflict_count, 1);
        assert_eq!(res.conflicts[0].path, "replicas");
        assert_eq!(res.auto_merged_paths, 1); // env -> staging identical edit
        assert!(res.merged_text.contains("env: staging"));
        assert!(res.merged_text.contains("<<<<<<< LEFT"));

        // Malformed YAML (unclosed quote) gracefully falls back.
        let bad_left = "env: \"unclosed\nreplicas: 4\n";
        let fb =
            merge_three_way_structured(bad_left, base, right, StructuredFormat::Yaml, None).unwrap();
        assert!(!fb.used_structured_engine);
        assert_eq!(fb.format, "yaml");
    }

    // ---- XML Tests ----

    #[test]
    fn xml_reordered_attributes_and_elements_auto_merge_zero_conflicts() {
        let base = r#"<?xml version="1.0" encoding="UTF-8"?>
<config env="dev" version="1">
  <host>localhost</host>
  <port>8080</port>
  <items>
    <item id="1" label="alpha"/>
    <item id="2" label="beta"/>
  </items>
</config>"#;

        // Left reorders attributes, reorders <port>/<host>, updates env & <host> & item 2.
        let left = r#"<?xml version="1.0" encoding="UTF-8"?>
<config version="1" env="prod">
  <port>8080</port>
  <host>api.fwpt.cn</host>
  <items>
    <item id="2" label="beta-left"/>
    <item id="1" label="alpha"/>
  </items>
</config>"#;

        // Right updates version attribute, <port>, and item 1.
        let right = r#"<?xml version="1.0" encoding="UTF-8"?>
<config env="dev" version="2">
  <host>localhost</host>
  <port>443</port>
  <items>
    <item id="1" label="alpha-right"/>
    <item id="2" label="beta"/>
  </items>
</config>"#;

        let res =
            merge_three_way_structured(left, base, right, StructuredFormat::Auto, Some("cfg.xml"))
                .unwrap();
        assert!(res.used_structured_engine);
        assert_eq!(res.format, "xml");
        assert_eq!(res.conflict_count, 0);
        assert!(res.auto_merged_paths >= 6);
        assert!(res.merged_text.contains("env=\"prod\""));
        assert!(res.merged_text.contains("version=\"2\""));
        assert!(res.merged_text.contains("<host>api.fwpt.cn</host>"));
        assert!(res.merged_text.contains("<port>443</port>"));
        assert!(res.merged_text.contains("label=\"alpha-right\""));
        assert!(res.merged_text.contains("label=\"beta-left\""));
    }

    #[test]
    fn xml_divergent_attr_and_text_conflicts_and_malformed_fallback() {
        let base = r#"<server host="a" port="80"><mode>sync</mode><retries>3</retries></server>"#;
        let left = r#"<server port="8080" host="b"><mode>async</mode><retries>5</retries></server>"#;
        let right = r#"<server host="b" port="9090"><mode>async</mode><retries>7</retries></server>"#;

        let res = merge_three_way_structured(left, base, right, StructuredFormat::Xml, None).unwrap();
        assert!(res.used_structured_engine);
        assert_eq!(res.conflict_count, 2);
        assert!(res.conflicts.iter().any(|c| c.path == "/server/@port"));
        assert!(res
            .conflicts
            .iter()
            .any(|c| c.path == "/server/retries/#text"));
        assert!(res.merged_text.contains("host=\"b\""));
        assert!(res.merged_text.contains("<mode>async</mode>"));
        assert!(res.merged_text.contains("<<<<<<< LEFT"));

        // Malformed XML (mismatched closing tag) falls back cleanly.
        let bad = "<server><mode>sync</wrong></server>";
        let fb = merge_three_way_structured(bad, base, right, StructuredFormat::Xml, None).unwrap();
        assert!(!fb.used_structured_engine);
        assert_eq!(fb.format, "xml");
    }

    // ---- TOML Tests ----

    #[test]
    fn toml_reordered_sections_and_keys_auto_merge_zero_conflicts() {
        let base = r#"title = "ClearDiff"

[server]
host = "localhost"
port = 8080

[database]
pool = 8
ssl = false

[[plugins]]
name = "git"
enabled = true

[[plugins]]
name = "ocr"
enabled = false
"#;

        // Left reorders sections & keys, edits server.host and ocr plugin.
        let left = r#"title = "ClearDiff"

[database]
ssl = false
pool = 8

[server]
port = 8080
host = "127.0.0.1"

[[plugins]]
name = "ocr"
enabled = true

[[plugins]]
name = "git"
enabled = true
"#;

        // Right edits server.port, database.pool, and adds database.timeout.
        let right = r#"title = "ClearDiff"

[server]
host = "localhost"
port = 9443

[database]
pool = 16
ssl = false
timeout = 30

[[plugins]]
name = "git"
enabled = true

[[plugins]]
name = "ocr"
enabled = false
"#;

        let res = merge_three_way_structured(
            left,
            base,
            right,
            StructuredFormat::Auto,
            Some("settings.toml"),
        )
        .unwrap();
        assert!(res.used_structured_engine);
        assert_eq!(res.format, "toml");
        assert_eq!(res.conflict_count, 0);
        assert!(res.auto_merged_paths >= 5);
        assert!(res.merged_text.contains("host = \"127.0.0.1\""));
        assert!(res.merged_text.contains("port = 9443"));
        assert!(res.merged_text.contains("pool = 16"));
        assert!(res.merged_text.contains("timeout = 30"));
        assert!(!res.merged_text.contains("<<<<<<< LEFT"));
    }

    #[test]
    fn toml_identical_and_divergent_edits_and_malformed_fallback() {
        let base = "[app]\nname = \"v1\"\nworkers = 4\n";
        let left = "[app]\nworkers = 8\nname = \"v2\"\n";
        let right = "[app]\nname = \"v2\"\nworkers = 12\n";

        let res = merge_three_way_structured(left, base, right, StructuredFormat::Toml, None).unwrap();
        assert!(res.used_structured_engine);
        assert_eq!(res.conflict_count, 1);
        assert_eq!(res.conflicts[0].path, "app.workers");
        assert_eq!(res.conflicts[0].base_value.as_deref(), Some("4"));
        assert_eq!(res.conflicts[0].left_value.as_deref(), Some("8"));
        assert_eq!(res.conflicts[0].right_value.as_deref(), Some("12"));
        assert_eq!(res.auto_merged_paths, 1);
        assert!(res.merged_text.contains("name = \"v2\""));
        assert!(res.merged_text.contains("<<<<<<< LEFT"));

        // Malformed TOML (unclosed bracket header) falls back gracefully.
        let bad = "[app\nname = \"v2\"\n";
        let fb = merge_three_way_structured(bad, base, right, StructuredFormat::Toml, None).unwrap();
        assert!(!fb.used_structured_engine);
        assert_eq!(fb.format, "toml");
    }

    #[test]
    fn jsonc_keyed_arrays_and_delete_vs_modify_conflict() {
        let base = r#"{
  // Base configuration
  "items": [
    {"id": "a", "val": 1},
    {"id": "b", "val": 2}
  ],
  "keep": "orig"
}"#;
        // Left reorders array items by id, updates item "b", and deletes "keep".
        let left = r#"{
  /* Left edits */
  "items": [
    {"id": "b", "val": 20},
    {"id": "a", "val": 1}
  ]
}"#;
        // Right updates item "a", adds item "c", and modifies "keep" (delete-vs-modify conflict!).
        let right = r#"{
  "items": [
    {"id": "a", "val": 10},
    {"id": "b", "val": 2},
    {"id": "c", "val": 3}
  ],
  "keep": "updated"
}"#;

        let res = merge_three_way_structured(
            left,
            base,
            right,
            StructuredFormat::Auto,
            Some("settings.jsonc"),
        )
        .unwrap();
        assert!(res.used_structured_engine);
        assert_eq!(res.format, "json");
        assert_eq!(res.conflict_count, 1);
        assert_eq!(res.conflicts[0].path, "keep");
        assert_eq!(res.conflicts[0].left_value, None);
        assert_eq!(res.conflicts[0].right_value.as_deref(), Some("\"updated\""));
        assert!(res.merged_text.contains("\"val\": 10"));
        assert!(res.merged_text.contains("\"val\": 20"));
        assert!(res.merged_text.contains("\"id\": \"c\""));
    }

    #[test]
    fn toml_inline_tables_and_multiline_arrays_merge_cleanly() {
        let base = "\
[dependencies]
serde = { version = \"1.0\", features = [\"derive\"] }
tags = [
  \"alpha\",
  \"beta\"
]
";
        // Left reorders inline table keys and changes version.
        let left = "\
[dependencies]
serde = { features = [\"derive\"], version = \"1.1\" }
tags = [\"alpha\", \"beta\", \"gamma\"]
";
        // Right adds default-features to inline table and leaves tags unchanged.
        let right = "\
[dependencies]
serde = { version = \"1.0\", features = [\"derive\"], default-features = false }
tags = [\"alpha\", \"beta\"]
";

        let res = merge_three_way_structured(
            left,
            base,
            right,
            StructuredFormat::Toml,
            Some("Cargo.toml"),
        )
        .unwrap();
        assert!(res.used_structured_engine);
        assert_eq!(res.conflict_count, 0);
        assert!(res.merged_text.contains("version = \"1.1\""));
        assert!(res.merged_text.contains("default-features = false"));
        assert!(res.merged_text.contains("\"gamma\""));
    }

    #[test]
    fn plaintext_falls_back_gracefully_with_auto_format() {
        let base = "alpha\nbeta\ngamma";
        let left = "alpha-left\nbeta\ngamma";
        let right = "alpha\nbeta\ngamma-right";

        let res = merge_three_way_structured(left, base, right, StructuredFormat::Auto, Some("notes.txt"))
            .unwrap();
        assert!(!res.used_structured_engine);
        assert_eq!(res.format, "plaintext");
        assert_eq!(res.conflict_count, 0);
        assert_eq!(res.merged_text, "alpha-left\nbeta\ngamma-right");
    }
}
