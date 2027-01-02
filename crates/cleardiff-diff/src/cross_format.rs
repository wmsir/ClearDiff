//! Cross-format structured configuration comparison (JSON, YAML, TOML, INI).
//!
//! Parses each side independently into a canonical [`ConfigValue`] tree, renders both sides
//! into key-sorted canonical JSON for side-by-side text diffing, and emits a structured
//! path-level diff table distinguishing `Equal`, `Added`, `Removed`, `Modified`, and
//! `TypeChanged` entries.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::text::{diff_texts, TextDiffOptions, TextDiffResult};

const MAX_CONFIG_DEPTH: usize = 64;

/// Format-neutral canonical configuration value tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConfigValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<ConfigValue>),
    Object(BTreeMap<String, ConfigValue>),
}

impl ConfigValue {
    /// Returns the canonical type label for this value (`"null"`, `"boolean"`, `"number"`,
    /// `"string"`, `"array"`, or `"object"`).
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::String(_) => "string",
            Self::Array(_) => "array",
            Self::Object(_) => "object",
        }
    }
}

/// Kind of difference detected at a structured configuration path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CrossFormatChangeKind {
    Equal,
    Added,
    Removed,
    Modified,
    TypeChanged,
}

/// A single key/index path comparison entry in a cross-format configuration diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossFormatDiffEntry {
    pub path: String,
    pub kind: CrossFormatChangeKind,
    pub left_value: Option<String>,
    pub right_value: Option<String>,
    pub left_type: Option<String>,
    pub right_type: Option<String>,
}

/// Complete cross-format comparison result combining structured path-level entries and
/// a canonical key-sorted JSON side-by-side [`TextDiffResult`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossFormatCompareResult {
    pub left_format: String,
    pub right_format: String,
    pub canonical_left: String,
    pub canonical_right: String,
    pub equal_count: usize,
    pub added_count: usize,
    pub removed_count: usize,
    pub modified_count: usize,
    pub type_changed_count: usize,
    pub entries: Vec<CrossFormatDiffEntry>,
    pub text_diff: TextDiffResult,
}

/// Detects the configuration format (`"json"`, `"yaml"`, `"toml"`, or `"ini"`) from an
/// explicit format override, a file name/path hint, or content sniffing.
pub fn detect_config_format(
    text: &str,
    explicit_format: Option<&str>,
    file_hint: Option<&str>,
) -> Result<&'static str, String> {
    if let Some(raw) = explicit_format {
        let norm = raw.trim().to_ascii_lowercase();
        if !norm.is_empty() && norm != "auto" {
            return normalize_explicit_format(&norm);
        }
    }

    if let Some(hint) = file_hint {
        if let Some(fmt) = detect_format_from_hint(hint) {
            return Ok(fmt);
        }
    }

    sniff_config_format(text)
}

/// Parses a configuration document in the specified format (`"json"`, `"yaml"`, `"toml"`,
/// `"ini"`, or `"auto"`) into a canonical [`ConfigValue`] tree.
pub fn parse_config_value(
    text: &str,
    format: Option<&str>,
    file_hint: Option<&str>,
) -> Result<(&'static str, ConfigValue), String> {
    let resolved = detect_config_format(text, format, file_hint)?;
    let value = match resolved {
        "json" => parse_json_config(text)?,
        "yaml" => parse_yaml_config(text)?,
        "toml" => parse_toml_config(text)?,
        "ini" => parse_ini_config(text)?,
        other => return Err(format!("Unsupported config format: {other}")),
    };
    Ok((resolved, value))
}

/// Renders a [`ConfigValue`] into deterministic 2-space indented canonical JSON with
/// recursively sorted object keys.
pub fn render_canonical_json(value: &ConfigValue) -> Result<String, String> {
    let json_val = config_to_json_value(value);
    serde_json::to_string_pretty(&json_val)
        .map_err(|e| format!("Failed to render canonical JSON: {e}"))
}

/// Compares two structured configuration documents across any pair among JSON, YAML, TOML,
/// and INI. Both inputs are parsed independently into [`ConfigValue`] trees, normalized into
/// key-sorted canonical JSON for side-by-side text diffing, and compared path-by-path.
pub fn compare_cross_format_configs(
    left_text: &str,
    right_text: &str,
    left_format: Option<&str>,
    right_format: Option<&str>,
    left_hint: Option<&str>,
    right_hint: Option<&str>,
) -> Result<CrossFormatCompareResult, String> {
    let (resolved_left_fmt, left_val) = parse_config_value(left_text, left_format, left_hint)
        .map_err(|e| format!("Left config parse error: {e}"))?;
    let (resolved_right_fmt, right_val) = parse_config_value(right_text, right_format, right_hint)
        .map_err(|e| format!("Right config parse error: {e}"))?;

    let canonical_left = render_canonical_json(&left_val)?;
    let canonical_right = render_canonical_json(&right_val)?;

    let mut entries = Vec::new();
    diff_config_values("", &left_val, &right_val, 0, &mut entries);

    let mut equal_count = 0usize;
    let mut added_count = 0usize;
    let mut removed_count = 0usize;
    let mut modified_count = 0usize;
    let mut type_changed_count = 0usize;
    for entry in &entries {
        match entry.kind {
            CrossFormatChangeKind::Equal => equal_count += 1,
            CrossFormatChangeKind::Added => added_count += 1,
            CrossFormatChangeKind::Removed => removed_count += 1,
            CrossFormatChangeKind::Modified => modified_count += 1,
            CrossFormatChangeKind::TypeChanged => type_changed_count += 1,
        }
    }

    let text_diff = diff_texts(&canonical_left, &canonical_right, &TextDiffOptions::default());

    Ok(CrossFormatCompareResult {
        left_format: resolved_left_fmt.to_string(),
        right_format: resolved_right_fmt.to_string(),
        canonical_left,
        canonical_right,
        equal_count,
        added_count,
        removed_count,
        modified_count,
        type_changed_count,
        entries,
        text_diff,
    })
}

// ============================================================================
// Format Normalization & Auto-Detection
// ============================================================================

fn normalize_explicit_format(norm: &str) -> Result<&'static str, String> {
    match norm {
        "json" | "jsonc" => Ok("json"),
        "yaml" | "yml" => Ok("yaml"),
        "toml" => Ok("toml"),
        "ini" | "conf" | "cfg" | "properties" | "env" => Ok("ini"),
        other => Err(format!("Unsupported config format: {other}")),
    }
}

fn detect_format_from_hint(hint: &str) -> Option<&'static str> {
    let trimmed = hint.trim().trim_matches('"');
    let file_name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let (_, ext) = file_name.rsplit_once('.')?;
    match ext.to_ascii_lowercase().as_str() {
        "json" | "jsonc" => Some("json"),
        "yaml" | "yml" => Some("yaml"),
        "toml" => Some("toml"),
        "ini" | "conf" | "cfg" | "properties" | "env" => Some("ini"),
        _ => None,
    }
}

fn sniff_config_format(text: &str) -> Result<&'static str, String> {
    let sample = text.trim_start_matches('\u{feff}').trim();
    if sample.is_empty() {
        return Err("Empty configuration content".into());
    }

    // 1. JSON / JSONC starts with `{`, `[`, or block/line comments before JSON.
    if (sample.starts_with('{')
        || sample.starts_with('[')
        || sample.starts_with("//")
        || sample.starts_with("/*"))
        && parse_json_config(sample).is_ok()
    {
        return Ok("json");
    }

    let norm = sample.replace("\r\n", "\n").replace('\r', "\n");
    let mut semicolon_comments = 0usize;
    let mut toml_array_tables = 0usize;
    let mut section_headers = 0usize;
    let mut eq_lines = 0usize;
    let mut yaml_doc_marker = false;
    let mut yaml_seq = 0usize;
    let mut yaml_kv = 0usize;

    for raw_line in norm.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with(';') {
            semicolon_comments += 1;
            continue;
        }
        if trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "---" {
            yaml_doc_marker = true;
            continue;
        }
        if trimmed.starts_with("[[") && trimmed.ends_with("]]") && !trimmed.contains('=') {
            toml_array_tables += 1;
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.contains('=') {
            section_headers += 1;
            continue;
        }
        if trimmed == "-" || trimmed.starts_with("- ") {
            yaml_seq += 1;
            continue;
        }
        let eq_pos = find_unquoted_byte(trimmed, b'=', false);
        let colon_pos = find_yaml_colon_pos(trimmed, false);
        match (eq_pos, colon_pos) {
            (Some(e), Some(c)) => {
                if e < c {
                    eq_lines += 1;
                } else {
                    yaml_kv += 1;
                }
            }
            (Some(_), None) => eq_lines += 1,
            (None, Some(_)) => yaml_kv += 1,
            (None, None) => {}
        }
    }

    if (yaml_doc_marker || yaml_kv > 0 || yaml_seq > 0)
        && eq_lines == 0
        && section_headers == 0
        && toml_array_tables == 0
        && semicolon_comments == 0
        && parse_yaml_config(sample).is_ok()
    {
        return Ok("yaml");
    }

    if toml_array_tables > 0 && parse_toml_config(sample).is_ok() {
        return Ok("toml");
    }

    if semicolon_comments > 0 && parse_ini_config(sample).is_ok() {
        return Ok("ini");
    }

    if section_headers > 0 || eq_lines > 0 {
        if parse_toml_config(sample).is_ok() {
            return Ok("toml");
        }
        if parse_ini_config(sample).is_ok() {
            return Ok("ini");
        }
    }

    if (yaml_doc_marker || yaml_kv > 0 || yaml_seq > 0) && parse_yaml_config(sample).is_ok() {
        return Ok("yaml");
    }

    if parse_json_config(sample).is_ok() {
        return Ok("json");
    }
    if parse_toml_config(sample).is_ok() {
        return Ok("toml");
    }
    if parse_yaml_config(sample).is_ok() {
        return Ok("yaml");
    }
    if parse_ini_config(sample).is_ok() {
        return Ok("ini");
    }

    Err("Unable to detect configuration format (supported: json, yaml, toml, ini)".into())
}

// ============================================================================
// Shared String, Number & Path Helpers
// ============================================================================

fn config_to_json_value(value: &ConfigValue) -> JsonValue {
    match value {
        ConfigValue::Null => JsonValue::Null,
        ConfigValue::Bool(b) => JsonValue::Bool(*b),
        ConfigValue::Number(s) => serde_json::from_str::<serde_json::Number>(s)
            .map(JsonValue::Number)
            .unwrap_or_else(|_| JsonValue::String(s.clone())),
        ConfigValue::String(s) => JsonValue::String(s.clone()),
        ConfigValue::Array(items) => {
            JsonValue::Array(items.iter().map(config_to_json_value).collect())
        }
        ConfigValue::Object(map) => {
            let mut obj = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                obj.insert(k.clone(), config_to_json_value(v));
            }
            JsonValue::Object(obj)
        }
    }
}

fn json_to_config_value(value: JsonValue, depth: usize) -> Result<ConfigValue, String> {
    if depth > MAX_CONFIG_DEPTH {
        return Err(format!(
            "Configuration nesting depth exceeds safety limit ({MAX_CONFIG_DEPTH})"
        ));
    }
    match value {
        JsonValue::Null => Ok(ConfigValue::Null),
        JsonValue::Bool(b) => Ok(ConfigValue::Bool(b)),
        JsonValue::Number(n) => Ok(ConfigValue::Number(n.to_string())),
        JsonValue::String(s) => Ok(ConfigValue::String(s)),
        JsonValue::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(json_to_config_value(item, depth + 1)?);
            }
            Ok(ConfigValue::Array(out))
        }
        JsonValue::Object(map) => {
            let mut out = BTreeMap::new();
            for (k, v) in map {
                out.insert(k, json_to_config_value(v, depth + 1)?);
            }
            Ok(ConfigValue::Object(out))
        }
    }
}

fn config_value_preview(value: &ConfigValue) -> String {
    serde_json::to_string(&config_to_json_value(value)).unwrap_or_else(|_| "null".into())
}

fn is_simple_path_segment(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn join_object_path(parent: &str, key: &str) -> String {
    if is_simple_path_segment(key) {
        if parent.is_empty() {
            key.to_string()
        } else {
            format!("{parent}.{key}")
        }
    } else {
        let quoted = serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""));
        if parent.is_empty() {
            format!("[{quoted}]")
        } else {
            format!("{parent}[{quoted}]")
        }
    }
}

fn join_index_path(parent: &str, idx: usize) -> String {
    if parent.is_empty() {
        format!("[{idx}]")
    } else {
        format!("{parent}[{idx}]")
    }
}

fn display_path(path: &str) -> String {
    if path.is_empty() {
        "$".to_string()
    } else {
        path.to_string()
    }
}

fn diff_config_values(
    path: &str,
    left: &ConfigValue,
    right: &ConfigValue,
    depth: usize,
    entries: &mut Vec<CrossFormatDiffEntry>,
) {
    if depth >= MAX_CONFIG_DEPTH {
        let kind = if left == right {
            CrossFormatChangeKind::Equal
        } else if left.type_name() != right.type_name() {
            CrossFormatChangeKind::TypeChanged
        } else {
            CrossFormatChangeKind::Modified
        };
        entries.push(CrossFormatDiffEntry {
            path: display_path(path),
            kind,
            left_value: Some(config_value_preview(left)),
            right_value: Some(config_value_preview(right)),
            left_type: Some(left.type_name().to_string()),
            right_type: Some(right.type_name().to_string()),
        });
        return;
    }

    match (left, right) {
        (ConfigValue::Object(lmap), ConfigValue::Object(rmap)) => {
            if lmap.is_empty() && rmap.is_empty() {
                entries.push(CrossFormatDiffEntry {
                    path: display_path(path),
                    kind: CrossFormatChangeKind::Equal,
                    left_value: Some("{}".to_string()),
                    right_value: Some("{}".to_string()),
                    left_type: Some("object".to_string()),
                    right_type: Some("object".to_string()),
                });
                return;
            }
            let mut all_keys: BTreeSet<&String> = BTreeSet::new();
            all_keys.extend(lmap.keys());
            all_keys.extend(rmap.keys());
            for key in all_keys {
                let child_path = join_object_path(path, key);
                match (lmap.get(key), rmap.get(key)) {
                    (Some(lv), Some(rv)) => {
                        diff_config_values(&child_path, lv, rv, depth + 1, entries);
                    }
                    (Some(lv), None) => {
                        entries.push(CrossFormatDiffEntry {
                            path: child_path,
                            kind: CrossFormatChangeKind::Removed,
                            left_value: Some(config_value_preview(lv)),
                            right_value: None,
                            left_type: Some(lv.type_name().to_string()),
                            right_type: None,
                        });
                    }
                    (None, Some(rv)) => {
                        entries.push(CrossFormatDiffEntry {
                            path: child_path,
                            kind: CrossFormatChangeKind::Added,
                            left_value: None,
                            right_value: Some(config_value_preview(rv)),
                            left_type: None,
                            right_type: Some(rv.type_name().to_string()),
                        });
                    }
                    (None, None) => {}
                }
            }
        }
        (ConfigValue::Array(larr), ConfigValue::Array(rarr)) => {
            if larr.is_empty() && rarr.is_empty() {
                entries.push(CrossFormatDiffEntry {
                    path: display_path(path),
                    kind: CrossFormatChangeKind::Equal,
                    left_value: Some("[]".to_string()),
                    right_value: Some("[]".to_string()),
                    left_type: Some("array".to_string()),
                    right_type: Some("array".to_string()),
                });
                return;
            }
            let max_len = larr.len().max(rarr.len());
            for i in 0..max_len {
                let child_path = join_index_path(path, i);
                match (larr.get(i), rarr.get(i)) {
                    (Some(lv), Some(rv)) => {
                        diff_config_values(&child_path, lv, rv, depth + 1, entries);
                    }
                    (Some(lv), None) => {
                        entries.push(CrossFormatDiffEntry {
                            path: child_path,
                            kind: CrossFormatChangeKind::Removed,
                            left_value: Some(config_value_preview(lv)),
                            right_value: None,
                            left_type: Some(lv.type_name().to_string()),
                            right_type: None,
                        });
                    }
                    (None, Some(rv)) => {
                        entries.push(CrossFormatDiffEntry {
                            path: child_path,
                            kind: CrossFormatChangeKind::Added,
                            left_value: None,
                            right_value: Some(config_value_preview(rv)),
                            left_type: None,
                            right_type: Some(rv.type_name().to_string()),
                        });
                    }
                    (None, None) => {}
                }
            }
        }
        _ if left.type_name() != right.type_name() => {
            entries.push(CrossFormatDiffEntry {
                path: display_path(path),
                kind: CrossFormatChangeKind::TypeChanged,
                left_value: Some(config_value_preview(left)),
                right_value: Some(config_value_preview(right)),
                left_type: Some(left.type_name().to_string()),
                right_type: Some(right.type_name().to_string()),
            });
        }
        _ => {
            let kind = if left == right {
                CrossFormatChangeKind::Equal
            } else {
                CrossFormatChangeKind::Modified
            };
            entries.push(CrossFormatDiffEntry {
                path: display_path(path),
                kind,
                left_value: Some(config_value_preview(left)),
                right_value: Some(config_value_preview(right)),
                left_type: Some(left.type_name().to_string()),
                right_type: Some(right.type_name().to_string()),
            });
        }
    }
}

fn unescape_double_quoted(inner: &str) -> Result<String, String> {
    let mut out = String::with_capacity(inner.len());
    let chars: Vec<char> = inner.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] != '\\' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        i += 1;
        if i >= chars.len() {
            return Err("Trailing backslash in double-quoted string".into());
        }
        match chars[i] {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            '/' => out.push('/'),
            'b' => out.push('\u{0008}'),
            'f' => out.push('\u{000C}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            '0' => out.push('\0'),
            'u' => {
                if i + 4 >= chars.len() {
                    return Err("Incomplete \\uXXXX escape sequence".into());
                }
                let hex: String = chars[i + 1..=i + 4].iter().collect();
                let code = u32::from_str_radix(&hex, 16)
                    .map_err(|_| format!("Invalid \\u escape: \\u{hex}"))?;
                i += 4;
                if (0xD800..=0xDBFF).contains(&code)
                    && i + 6 < chars.len()
                    && chars[i + 1] == '\\'
                    && chars[i + 2] == 'u'
                {
                    let low_hex: String = chars[i + 3..=i + 6].iter().collect();
                    let low = u32::from_str_radix(&low_hex, 16)
                        .map_err(|_| format!("Invalid UTF-16 surrogate escape: \\u{low_hex}"))?;
                    if !(0xDC00..=0xDFFF).contains(&low) {
                        return Err("Invalid UTF-16 low surrogate".into());
                    }
                    let combined = 0x10000 + (((code - 0xD800) << 10) | (low - 0xDC00));
                    let ch = char::from_u32(combined)
                        .ok_or_else(|| "Invalid Unicode scalar from surrogate pair".to_string())?;
                    out.push(ch);
                    i += 6;
                } else {
                    let ch = char::from_u32(code)
                        .ok_or_else(|| format!("Invalid Unicode codepoint: \\u{hex}"))?;
                    out.push(ch);
                }
            }
            'U' => {
                if i + 8 >= chars.len() {
                    return Err("Incomplete \\UXXXXXXXX escape sequence".into());
                }
                let hex: String = chars[i + 1..=i + 8].iter().collect();
                let code = u32::from_str_radix(&hex, 16)
                    .map_err(|_| format!("Invalid \\U escape: \\U{hex}"))?;
                let ch = char::from_u32(code)
                    .ok_or_else(|| format!("Invalid Unicode codepoint: \\U{hex}"))?;
                out.push(ch);
                i += 8;
            }
            other => {
                out.push(other);
            }
        }
        i += 1;
    }
    Ok(out)
}

fn unquote_yaml_or_ini_string(raw: &str) -> Result<Option<String>, String> {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        return Ok(Some(unescape_double_quoted(&raw[1..raw.len() - 1])?));
    }
    if raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'') {
        let inner = &raw[1..raw.len() - 1];
        return Ok(Some(inner.replace("''", "'")));
    }
    Ok(None)
}

fn has_valid_underscores(s: &str, radix_hex: bool) -> bool {
    if s.is_empty() || s.starts_with('_') || s.ends_with('_') || s.contains("__") {
        return false;
    }
    let bytes = s.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'_' {
            let prev = bytes[idx - 1];
            let next = bytes[idx + 1];
            let ok = |c: u8| {
                if radix_hex {
                    c.is_ascii_hexdigit()
                } else {
                    c.is_ascii_digit()
                }
            };
            if !ok(prev) || !ok(next) {
                return false;
            }
        }
    }
    true
}

fn parse_canonical_number(
    raw: &str,
    allow_underscores: bool,
    allow_prefixed_radices: bool,
) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }

    let (sign, rest) = if let Some(r) = s.strip_prefix('-') {
        ("-", r)
    } else if let Some(r) = s.strip_prefix('+') {
        ("", r)
    } else {
        ("", s)
    };
    if rest.is_empty() {
        return None;
    }

    if allow_prefixed_radices && sign.is_empty() {
        if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            if !allow_underscores && hex.contains('_') {
                return None;
            }
            if !has_valid_underscores(hex, true) {
                return None;
            }
            let clean = hex.replace('_', "");
            let val = i128::from_str_radix(&clean, 16).ok()?;
            return Some(val.to_string());
        }
        if let Some(oct) = rest.strip_prefix("0o").or_else(|| rest.strip_prefix("0O")) {
            if !allow_underscores && oct.contains('_') {
                return None;
            }
            if !has_valid_underscores(oct, false) {
                return None;
            }
            let clean = oct.replace('_', "");
            let val = i128::from_str_radix(&clean, 8).ok()?;
            return Some(val.to_string());
        }
        if let Some(bin) = rest.strip_prefix("0b").or_else(|| rest.strip_prefix("0B")) {
            if !allow_underscores && bin.contains('_') {
                return None;
            }
            if !has_valid_underscores(bin, false) {
                return None;
            }
            let clean = bin.replace('_', "");
            let val = i128::from_str_radix(&clean, 2).ok()?;
            return Some(val.to_string());
        }
    }

    if !allow_underscores && rest.contains('_') {
        return None;
    }

    let is_float = rest.contains('.') || rest.contains('e') || rest.contains('E');
    if !is_float {
        if !has_valid_underscores(rest, false) {
            return None;
        }
        let clean = rest.replace('_', "");
        if !clean.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // Preserve leading-zero numeric codes (e.g. "007") as strings rather than integers.
        if clean.len() > 1 && clean.starts_with('0') {
            return None;
        }
        let full = if sign == "-" {
            format!("-{clean}")
        } else {
            clean
        };
        let val = full.parse::<i128>().ok()?;
        return Some(val.to_string());
    }

    if !has_valid_underscores(rest, false) {
        return None;
    }
    if rest.starts_with('.') || rest.ends_with('.') {
        return None;
    }
    let clean = rest.replace('_', "");
    let int_part = clean.split(['.', 'e', 'E']).next().unwrap_or("");
    if int_part.is_empty()
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || (int_part.len() > 1 && int_part.starts_with('0'))
    {
        return None;
    }
    if let Some((_, after_dot)) = clean.split_once('.') {
        let frac = after_dot.split(['e', 'E']).next().unwrap_or("");
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    let full = if sign == "-" {
        format!("-{clean}")
    } else {
        clean
    };
    let num = full.parse::<f64>().ok()?;
    if !num.is_finite() {
        return None;
    }
    serde_json::Number::from_f64(num).map(|n| n.to_string())
}

fn find_unquoted_byte(s: &str, target: u8, stop_on_semicolon: bool) -> Option<usize> {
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
                b';' if stop_on_semicolon => break,
                _ if b == target && bracket_depth == 0 => return Some(i),
                _ => {}
            }
        }
    }
    None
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
                        return Err("Unmatched closing bracket in inline collection".into());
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
        return Err("Unclosed quote or bracket in inline collection".into());
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        parts.push(tail.to_string());
    }
    Ok(parts)
}

fn bracket_balance(s: &str, hash_comment_requires_ws: bool) -> i32 {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    let mut depth = 0i32;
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
                b'#' if !hash_comment_requires_ws
                    || i == 0
                    || bytes[i - 1].is_ascii_whitespace() =>
                {
                    break
                }
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth -= 1,
                _ => {}
            }
        }
    }
    depth
}

// ============================================================================
// 1. JSON / JSONC Parser
// ============================================================================

fn strip_jsonc_comments_and_trailing_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut no_comments = String::with_capacity(len);
    let mut i = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    while i < len {
        let b = bytes[i];
        if in_string {
            if let Some(ch) = input[i..].chars().next() {
                no_comments.push(ch);
                i += ch.len_utf8();
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
            } else {
                break;
            }
            continue;
        }
        if b == b'"' {
            in_string = true;
            no_comments.push('"');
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
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        if let Some(ch) = input[i..].chars().next() {
            no_comments.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    // Strip trailing commas immediately before `]` or `}` outside strings.
    let nb = no_comments.as_bytes();
    let nlen = nb.len();
    let mut out = String::with_capacity(nlen);
    let mut j = 0usize;
    in_string = false;
    escaped = false;
    while j < nlen {
        let b = nb[j];
        if in_string {
            if let Some(ch) = no_comments[j..].chars().next() {
                out.push(ch);
                j += ch.len_utf8();
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
            } else {
                break;
            }
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push('"');
            j += 1;
            continue;
        }
        if b == b',' {
            let mut k = j + 1;
            while k < nlen && nb[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < nlen && (nb[k] == b'}' || nb[k] == b']') {
                j += 1;
                continue;
            }
        }
        if let Some(ch) = no_comments[j..].chars().next() {
            out.push(ch);
            j += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn parse_json_config(text: &str) -> Result<ConfigValue, String> {
    let cleaned = text.trim_start_matches('\u{feff}').trim();
    if cleaned.is_empty() {
        return Err("Empty JSON document".into());
    }
    let parsed: JsonValue = match serde_json::from_str(cleaned) {
        Ok(v) => v,
        Err(strict_err) => {
            let stripped = strip_jsonc_comments_and_trailing_commas(cleaned);
            serde_json::from_str(&stripped).map_err(|_| format!("Invalid JSON: {strict_err}"))?
        }
    };
    json_to_config_value(parsed, 0)
}

// ============================================================================
// 2. YAML Parser
// ============================================================================

fn find_yaml_colon_pos(s: &str, allow_tight_after_quote: bool) -> Option<usize> {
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
                    let prev_quote = allow_tight_after_quote
                        && i > 0
                        && (bytes[i - 1] == b'"' || bytes[i - 1] == b'\'');
                    if at_end || next_ws || prev_quote {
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

fn is_yaml_block_scalar_header(s: &str) -> bool {
    matches!(s, "|" | "|-" | "|+" | ">" | ">-" | ">+")
}

fn parse_yaml_scalar(raw: &str) -> Result<ConfigValue, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(ConfigValue::Null);
    }
    if let Some(unquoted) = unquote_yaml_or_ini_string(trimmed)? {
        return Ok(ConfigValue::String(unquoted));
    }
    match trimmed {
        "null" | "Null" | "NULL" | "~" => Ok(ConfigValue::Null),
        "true" | "True" | "TRUE" => Ok(ConfigValue::Bool(true)),
        "false" | "False" | "FALSE" => Ok(ConfigValue::Bool(false)),
        _ => {
            if let Some(num) = parse_canonical_number(trimmed, true, true) {
                Ok(ConfigValue::Number(num))
            } else {
                Ok(ConfigValue::String(trimmed.to_string()))
            }
        }
    }
}

fn parse_yaml_key(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Empty YAML mapping key".into());
    }
    if let Some(unquoted) = unquote_yaml_or_ini_string(trimmed)? {
        return Ok(unquoted);
    }
    Ok(trimmed.to_string())
}

fn parse_yaml_inline_value(raw: &str, depth: usize) -> Result<ConfigValue, String> {
    if depth > MAX_CONFIG_DEPTH {
        return Err(format!(
            "YAML nesting depth exceeds safety limit ({MAX_CONFIG_DEPTH})"
        ));
    }
    let trimmed = strip_yaml_inline_comment(raw)?.trim();
    if trimmed.is_empty() {
        return Ok(ConfigValue::Null);
    }
    if trimmed.starts_with('[') {
        if !trimmed.ends_with(']') {
            return Err("Unclosed YAML flow sequence".into());
        }
        let inner = trimmed[1..trimmed.len() - 1].trim();
        if inner.is_empty() {
            return Ok(ConfigValue::Array(Vec::new()));
        }
        let parts = split_flow_items(inner)?;
        let mut out = Vec::with_capacity(parts.len());
        for part in parts {
            out.push(parse_yaml_inline_value(&part, depth + 1)?);
        }
        return Ok(ConfigValue::Array(out));
    }
    if trimmed.starts_with('{') {
        if !trimmed.ends_with('}') {
            return Err("Unclosed YAML flow mapping".into());
        }
        let inner = trimmed[1..trimmed.len() - 1].trim();
        if inner.is_empty() {
            return Ok(ConfigValue::Object(BTreeMap::new()));
        }
        let parts = split_flow_items(inner)?;
        let mut map = BTreeMap::new();
        for part in parts {
            let colon = find_yaml_colon_pos(&part, true)
                .ok_or_else(|| format!("Invalid entry in YAML flow mapping: {part}"))?;
            let key = parse_yaml_key(&part[..colon])?;
            let val_raw = part[colon + 1..].trim();
            map.insert(key, parse_yaml_inline_value(val_raw, depth + 1)?);
        }
        return Ok(ConfigValue::Object(map));
    }
    parse_yaml_scalar(trimmed)
}

fn line_indent_spaces(raw: &str) -> Result<usize, String> {
    let mut count = 0usize;
    for ch in raw.chars() {
        if ch == ' ' {
            count += 1;
        } else if ch == '\t' {
            return Err("Invalid tab indentation in YAML".into());
        } else {
            break;
        }
    }
    Ok(count)
}

fn skip_yaml_trivia(raw_lines: &[&str], cursor: &mut usize) -> bool {
    while *cursor < raw_lines.len() {
        let t = raw_lines[*cursor].trim();
        if t.is_empty() || t.starts_with('#') {
            *cursor += 1;
            continue;
        }
        if t == "..." {
            *cursor = raw_lines.len();
            return false;
        }
        return true;
    }
    false
}

fn consume_yaml_block_scalar(
    raw_lines: &[&str],
    cursor: &mut usize,
    parent_indent: usize,
    header: &str,
) -> ConfigValue {
    let mut body: Vec<String> = Vec::new();
    let mut block_indent: Option<usize> = None;

    while *cursor < raw_lines.len() {
        let raw = raw_lines[*cursor];
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            body.push(String::new());
            *cursor += 1;
            continue;
        }
        let ind = raw.chars().take_while(|c| *c == ' ').count();
        if ind <= parent_indent {
            break;
        }
        let base_ind = *block_indent.get_or_insert(ind);
        let slice_start = base_ind.min(raw.len());
        body.push(raw[slice_start..].to_string());
        *cursor += 1;
    }

    // Trim trailing empty lines according to chomping indicator (`|-` / `>-` strip, `|+` / `>+` keep,
    // default clip keeps a single trailing newline if non-empty).
    let mut trailing_blanks = 0usize;
    while body.last().is_some_and(|l| l.is_empty()) {
        body.pop();
        trailing_blanks += 1;
    }

    let is_folded = header.starts_with('>');
    let mut text = if is_folded {
        let mut folded = String::new();
        for (idx, line) in body.iter().enumerate() {
            if idx > 0 {
                if line.is_empty() || body[idx - 1].is_empty() {
                    folded.push('\n');
                } else {
                    folded.push(' ');
                }
            }
            folded.push_str(line);
        }
        folded
    } else {
        body.join("\n")
    };

    if header.ends_with('+') {
        if !text.is_empty() || trailing_blanks > 0 {
            text.push('\n');
            for _ in 0..trailing_blanks {
                text.push('\n');
            }
        }
    } else if !header.ends_with('-') && !text.is_empty() {
        text.push('\n');
    }

    ConfigValue::String(text)
}

fn accumulate_yaml_flow_value(
    first_part: &str,
    raw_lines: &[&str],
    cursor: &mut usize,
) -> Result<String, String> {
    let mut buf = first_part.to_string();
    let mut bal = bracket_balance(&buf, true);
    while bal > 0 && *cursor < raw_lines.len() {
        let next_raw = raw_lines[*cursor].trim();
        *cursor += 1;
        if next_raw.is_empty() || next_raw.starts_with('#') {
            continue;
        }
        let clean = strip_yaml_inline_comment(next_raw)?.trim();
        if !clean.is_empty() {
            buf.push(' ');
            buf.push_str(clean);
            bal += bracket_balance(clean, true);
        }
    }
    if bal != 0 {
        return Err("Unbalanced brackets in YAML flow collection".into());
    }
    Ok(buf)
}

fn parse_yaml_config(text: &str) -> Result<ConfigValue, String> {
    let cleaned = text.trim_start_matches('\u{feff}');
    if cleaned.trim().is_empty() {
        return Err("Empty YAML document".into());
    }
    let norm = cleaned.replace("\r\n", "\n").replace('\r', "\n");
    let raw_lines: Vec<&str> = norm.split('\n').collect();
    let mut cursor = 0usize;

    // Skip leading trivia and optional single `---` document start marker.
    while cursor < raw_lines.len() {
        let t = raw_lines[cursor].trim();
        if t.is_empty() || t.starts_with('#') {
            cursor += 1;
            continue;
        }
        if t == "---" {
            cursor += 1;
            break;
        }
        break;
    }

    if !skip_yaml_trivia(&raw_lines, &mut cursor) {
        return Err("Empty YAML document".into());
    }

    let first_indent = line_indent_spaces(raw_lines[cursor])?;
    let root = parse_yaml_block(&raw_lines, &mut cursor, first_indent, 0)?;

    if skip_yaml_trivia(&raw_lines, &mut cursor) {
        let rem = raw_lines[cursor].trim();
        if rem != "---" {
            return Err(format!("Unexpected trailing YAML content: {rem}"));
        }
    }

    if !matches!(root, ConfigValue::Object(_) | ConfigValue::Array(_)) {
        return Err("YAML root must be a mapping or sequence".into());
    }
    Ok(root)
}

fn parse_yaml_block(
    raw_lines: &[&str],
    cursor: &mut usize,
    expected_indent: usize,
    depth: usize,
) -> Result<ConfigValue, String> {
    if depth > MAX_CONFIG_DEPTH {
        return Err(format!(
            "YAML nesting depth exceeds safety limit ({MAX_CONFIG_DEPTH})"
        ));
    }
    if !skip_yaml_trivia(raw_lines, cursor) {
        return Ok(ConfigValue::Null);
    }
    let trimmed = raw_lines[*cursor].trim();
    if trimmed == "-" || trimmed.starts_with("- ") {
        parse_yaml_sequence(raw_lines, cursor, expected_indent, depth)
    } else if find_yaml_colon_pos(trimmed, false).is_some() {
        parse_yaml_mapping(raw_lines, cursor, expected_indent, depth)
    } else if trimmed.starts_with('{') || trimmed.starts_with('[') {
        let first = strip_yaml_inline_comment(trimmed)?.trim().to_string();
        *cursor += 1;
        let combined = accumulate_yaml_flow_value(&first, raw_lines, cursor)?;
        parse_yaml_inline_value(&combined, depth + 1)
    } else {
        Err(format!("Invalid YAML syntax near: {trimmed}"))
    }
}

fn parse_yaml_mapping(
    raw_lines: &[&str],
    cursor: &mut usize,
    mapping_indent: usize,
    depth: usize,
) -> Result<ConfigValue, String> {
    if depth > MAX_CONFIG_DEPTH {
        return Err(format!(
            "YAML nesting depth exceeds safety limit ({MAX_CONFIG_DEPTH})"
        ));
    }
    let mut map = BTreeMap::new();

    while skip_yaml_trivia(raw_lines, cursor) {
        let raw = raw_lines[*cursor];
        let trimmed = raw.trim();
        if trimmed == "---" {
            break;
        }
        let indent = line_indent_spaces(raw)?;
        if indent < mapping_indent {
            break;
        }
        if indent > mapping_indent {
            return Err(format!("Unexpected YAML indentation at: {trimmed}"));
        }
        if trimmed == "-" || trimmed.starts_with("- ") {
            break;
        }

        let colon = find_yaml_colon_pos(trimmed, false)
            .ok_or_else(|| format!("Expected YAML key:value mapping near: {trimmed}"))?;
        let key = parse_yaml_key(&trimmed[..colon])?;
        let after_colon = trimmed[colon + 1..].trim();
        let val_stripped = strip_yaml_inline_comment(after_colon)?.trim().to_string();
        *cursor += 1;

        let value = if val_stripped.is_empty() {
            if skip_yaml_trivia(raw_lines, cursor) {
                let next_raw = raw_lines[*cursor];
                let next_trimmed = next_raw.trim();
                let next_indent = line_indent_spaces(next_raw)?;
                if next_indent > mapping_indent {
                    parse_yaml_block(raw_lines, cursor, next_indent, depth + 1)?
                } else if next_indent == mapping_indent
                    && (next_trimmed == "-" || next_trimmed.starts_with("- "))
                {
                    parse_yaml_sequence(raw_lines, cursor, mapping_indent, depth + 1)?
                } else {
                    ConfigValue::Null
                }
            } else {
                ConfigValue::Null
            }
        } else if is_yaml_block_scalar_header(&val_stripped) {
            consume_yaml_block_scalar(raw_lines, cursor, mapping_indent, &val_stripped)
        } else if val_stripped.starts_with('[') || val_stripped.starts_with('{') {
            let combined = accumulate_yaml_flow_value(&val_stripped, raw_lines, cursor)?;
            parse_yaml_inline_value(&combined, depth + 1)?
        } else {
            parse_yaml_inline_value(&val_stripped, depth + 1)?
        };

        map.insert(key, value);
    }

    Ok(ConfigValue::Object(map))
}

fn parse_yaml_sequence(
    raw_lines: &[&str],
    cursor: &mut usize,
    seq_indent: usize,
    depth: usize,
) -> Result<ConfigValue, String> {
    if depth > MAX_CONFIG_DEPTH {
        return Err(format!(
            "YAML nesting depth exceeds safety limit ({MAX_CONFIG_DEPTH})"
        ));
    }
    let mut items = Vec::new();

    while skip_yaml_trivia(raw_lines, cursor) {
        let raw = raw_lines[*cursor];
        let trimmed = raw.trim();
        if trimmed == "---" {
            break;
        }
        let indent = line_indent_spaces(raw)?;
        if indent < seq_indent {
            break;
        }
        if indent > seq_indent {
            return Err(format!("Unexpected indentation in YAML sequence: {trimmed}"));
        }
        if trimmed != "-" && !trimmed.starts_with("- ") {
            break;
        }

        let rest_raw = trimmed.strip_prefix('-').unwrap_or("");
        let extra_spaces = rest_raw.chars().take_while(|c| *c == ' ').count();
        let rest = rest_raw.trim();
        let content_indent = seq_indent + 1 + extra_spaces.max(1);
        *cursor += 1;

        if rest.is_empty() {
            if skip_yaml_trivia(raw_lines, cursor) {
                let next_indent = line_indent_spaces(raw_lines[*cursor])?;
                if next_indent > seq_indent {
                    items.push(parse_yaml_block(raw_lines, cursor, next_indent, depth + 1)?);
                    continue;
                }
            }
            items.push(ConfigValue::Null);
            continue;
        }

        if let Some(colon) = find_yaml_colon_pos(rest, false) {
            let first_key = parse_yaml_key(&rest[..colon])?;
            let after_colon = strip_yaml_inline_comment(rest[colon + 1..].trim())?
                .trim()
                .to_string();

            let first_val = if after_colon.is_empty() {
                if skip_yaml_trivia(raw_lines, cursor) {
                    let next_raw = raw_lines[*cursor];
                    let next_trimmed = next_raw.trim();
                    let next_indent = line_indent_spaces(next_raw)?;
                    if next_indent > content_indent {
                        parse_yaml_block(raw_lines, cursor, next_indent, depth + 2)?
                    } else if next_indent == content_indent
                        && (next_trimmed == "-" || next_trimmed.starts_with("- "))
                    {
                        parse_yaml_sequence(raw_lines, cursor, content_indent, depth + 2)?
                    } else {
                        ConfigValue::Null
                    }
                } else {
                    ConfigValue::Null
                }
            } else if is_yaml_block_scalar_header(&after_colon) {
                consume_yaml_block_scalar(raw_lines, cursor, content_indent, &after_colon)
            } else if after_colon.starts_with('[') || after_colon.starts_with('{') {
                let combined = accumulate_yaml_flow_value(&after_colon, raw_lines, cursor)?;
                parse_yaml_inline_value(&combined, depth + 2)?
            } else {
                parse_yaml_inline_value(&after_colon, depth + 2)?
            };

            let mut entry_map = BTreeMap::new();
            entry_map.insert(first_key, first_val);

            if skip_yaml_trivia(raw_lines, cursor) {
                let next_indent = line_indent_spaces(raw_lines[*cursor])?;
                let next_trimmed = raw_lines[*cursor].trim();
                if next_indent == content_indent
                    && next_trimmed != "-"
                    && !next_trimmed.starts_with("- ")
                {
                    if let ConfigValue::Object(more) =
                        parse_yaml_mapping(raw_lines, cursor, content_indent, depth + 1)?
                    {
                        entry_map.extend(more);
                    }
                }
            }
            items.push(ConfigValue::Object(entry_map));
        } else if is_yaml_block_scalar_header(rest) {
            items.push(consume_yaml_block_scalar(
                raw_lines, cursor, seq_indent, rest,
            ));
        } else if rest.starts_with('[') || rest.starts_with('{') {
            let clean = strip_yaml_inline_comment(rest)?.trim().to_string();
            let combined = accumulate_yaml_flow_value(&clean, raw_lines, cursor)?;
            items.push(parse_yaml_inline_value(&combined, depth + 1)?);
        } else {
            items.push(parse_yaml_inline_value(rest, depth + 1)?);
        }
    }

    Ok(ConfigValue::Array(items))
}

// ============================================================================
// 3. TOML Parser
// ============================================================================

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

fn parse_toml_key_path(raw: &str) -> Result<Vec<String>, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("Empty TOML key".into());
    }
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut segments = Vec::new();
    let mut i = 0usize;

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            return Err(format!("Trailing dot in TOML key path: {raw}"));
        }
        let seg = if bytes[i] == b'"' {
            i += 1;
            let start = i;
            let mut escaped = false;
            let mut end = None;
            while i < len {
                if escaped {
                    escaped = false;
                } else if bytes[i] == b'\\' {
                    escaped = true;
                } else if bytes[i] == b'"' {
                    end = Some(i);
                    i += 1;
                    break;
                }
                i += 1;
            }
            let close = end.ok_or_else(|| format!("Unclosed quote in TOML key: {raw}"))?;
            unescape_double_quoted(&s[start..close])?
        } else if bytes[i] == b'\'' {
            i += 1;
            let start = i;
            let mut end = None;
            while i < len {
                if bytes[i] == b'\'' {
                    end = Some(i);
                    i += 1;
                    break;
                }
                i += 1;
            }
            let close = end.ok_or_else(|| format!("Unclosed literal quote in TOML key: {raw}"))?;
            s[start..close].to_string()
        } else {
            let start = i;
            while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'.' {
                i += 1;
            }
            let bare = &s[start..i];
            if bare.is_empty()
                || !bare
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(format!("Invalid bare TOML key segment: {bare}"));
            }
            bare.to_string()
        };
        segments.push(seg);

        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < len {
            if bytes[i] == b'.' {
                i += 1;
                if i >= len {
                    return Err(format!("Trailing dot in TOML key path: {raw}"));
                }
            } else {
                return Err(format!("Unexpected token in TOML key path: {raw}"));
            }
        }
    }

    if segments.is_empty() {
        return Err("Empty TOML key path".into());
    }
    Ok(segments)
}

fn is_toml_datetime_literal(s: &str) -> bool {
    let b = s.as_bytes();
    // YYYY-MM-DD (optionally followed by T/t/space HH:MM:SS...)
    if b.len() >= 10
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
    {
        return true;
    }
    // Local time HH:MM:SS...
    if b.len() >= 8
        && b[0..2].iter().all(u8::is_ascii_digit)
        && b[2] == b':'
        && b[3..5].iter().all(u8::is_ascii_digit)
        && b[5] == b':'
        && b[6..8].iter().all(u8::is_ascii_digit)
    {
        return true;
    }
    false
}

fn unescape_toml_multiline_basic(inner: &str) -> Result<String, String> {
    let body = inner
        .strip_prefix("\r\n")
        .or_else(|| inner.strip_prefix('\n'))
        .unwrap_or(inner);
    // Handle line-ending backslash trimming whitespace/newlines.
    let mut pre = String::with_capacity(body.len());
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '\\' {
            let mut j = i + 1;
            let mut saw_newline = false;
            while j < chars.len() && matches!(chars[j], ' ' | '\t' | '\r' | '\n') {
                if chars[j] == '\n' {
                    saw_newline = true;
                }
                j += 1;
            }
            if saw_newline {
                i = j;
                continue;
            }
            if i + 1 < chars.len() {
                pre.push(chars[i]);
                pre.push(chars[i + 1]);
                i += 2;
                continue;
            }
        }
        pre.push(chars[i]);
        i += 1;
    }
    unescape_double_quoted(&pre)
}

fn parse_toml_value(raw: &str, depth: usize) -> Result<ConfigValue, String> {
    if depth > MAX_CONFIG_DEPTH {
        return Err(format!(
            "TOML nesting depth exceeds safety limit ({MAX_CONFIG_DEPTH})"
        ));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Empty TOML value".into());
    }

    if trimmed.starts_with("\"\"\"") {
        let Some(inner) = trimmed
            .strip_prefix("\"\"\"")
            .and_then(|s| s.strip_suffix("\"\"\""))
        else {
            return Err("Unclosed multi-line TOML basic string".into());
        };
        return Ok(ConfigValue::String(unescape_toml_multiline_basic(inner)?));
    }
    if trimmed.starts_with("'''") {
        let Some(inner) = trimmed
            .strip_prefix("'''")
            .and_then(|s| s.strip_suffix("'''"))
        else {
            return Err("Unclosed multi-line TOML literal string".into());
        };
        let body = inner
            .strip_prefix("\r\n")
            .or_else(|| inner.strip_prefix('\n'))
            .unwrap_or(inner);
        return Ok(ConfigValue::String(body.to_string()));
    }

    if trimmed.starts_with('[') {
        if !trimmed.ends_with(']') {
            return Err("Unclosed TOML array".into());
        }
        let inner = trimmed[1..trimmed.len() - 1].trim();
        if inner.is_empty() {
            return Ok(ConfigValue::Array(Vec::new()));
        }
        let parts = split_flow_items(inner)?;
        let mut items = Vec::with_capacity(parts.len());
        for part in parts {
            let clean = strip_toml_inline_comment(&part)?.trim();
            if !clean.is_empty() {
                items.push(parse_toml_value(clean, depth + 1)?);
            }
        }
        return Ok(ConfigValue::Array(items));
    }

    if trimmed.starts_with('{') {
        if !trimmed.ends_with('}') {
            return Err("Unclosed TOML inline table".into());
        }
        let inner = trimmed[1..trimmed.len() - 1].trim();
        if inner.is_empty() {
            return Ok(ConfigValue::Object(BTreeMap::new()));
        }
        let parts = split_flow_items(inner)?;
        let mut table = BTreeMap::new();
        for part in parts {
            let eq = find_unquoted_byte(&part, b'=', false)
                .ok_or_else(|| format!("Missing '=' in TOML inline table entry: {part}"))?;
            let key_path = parse_toml_key_path(&part[..eq])?;
            let val = parse_toml_value(part[eq + 1..].trim(), depth + 1)?;
            insert_nested_object_path(&mut table, &key_path, val)?;
        }
        return Ok(ConfigValue::Object(table));
    }

    let clean = strip_toml_inline_comment(trimmed)?.trim();
    if clean.is_empty() {
        return Err("Missing TOML value".into());
    }
    if clean.starts_with('"') {
        if clean.len() < 2 || !clean.ends_with('"') {
            return Err("Unclosed TOML basic string".into());
        }
        return Ok(ConfigValue::String(unescape_double_quoted(
            &clean[1..clean.len() - 1],
        )?));
    }
    if clean.starts_with('\'') {
        if clean.len() < 2 || !clean.ends_with('\'') {
            return Err("Unclosed TOML literal string".into());
        }
        return Ok(ConfigValue::String(clean[1..clean.len() - 1].to_string()));
    }
    if clean == "true" {
        return Ok(ConfigValue::Bool(true));
    }
    if clean == "false" {
        return Ok(ConfigValue::Bool(false));
    }
    if matches!(clean, "inf" | "+inf" | "-inf" | "nan" | "+nan" | "-nan") {
        return Ok(ConfigValue::String(clean.to_string()));
    }
    if let Some(num) = parse_canonical_number(clean, true, true) {
        return Ok(ConfigValue::Number(num));
    }
    if is_toml_datetime_literal(clean) {
        return Ok(ConfigValue::String(clean.to_string()));
    }

    Err(format!("Invalid TOML scalar value: {clean}"))
}

fn insert_nested_object_path(
    target: &mut BTreeMap<String, ConfigValue>,
    segments: &[String],
    value: ConfigValue,
) -> Result<(), String> {
    if segments.is_empty() {
        return Err("Empty key path".into());
    }
    if segments.len() > MAX_CONFIG_DEPTH {
        return Err(format!(
            "Nested key path exceeds safety limit ({MAX_CONFIG_DEPTH})"
        ));
    }
    let mut cur = target;
    for seg in &segments[..segments.len() - 1] {
        let entry = cur
            .entry(seg.clone())
            .or_insert_with(|| ConfigValue::Object(BTreeMap::new()));
        match entry {
            ConfigValue::Object(map) => cur = map,
            _ => {
                return Err(format!(
                    "Key path conflict: '{seg}' is not a table/object"
                ))
            }
        }
    }
    cur.insert(segments[segments.len() - 1].clone(), value);
    Ok(())
}

fn navigate_toml_table<'a>(
    root: &'a mut BTreeMap<String, ConfigValue>,
    segments: &[String],
    create_array_item: bool,
) -> Result<&'a mut BTreeMap<String, ConfigValue>, String> {
    if segments.is_empty() {
        return Ok(root);
    }
    if segments.len() > MAX_CONFIG_DEPTH {
        return Err(format!(
            "TOML table path exceeds safety limit ({MAX_CONFIG_DEPTH})"
        ));
    }
    let mut cur = root;
    for seg in &segments[..segments.len() - 1] {
        let entry = cur
            .entry(seg.clone())
            .or_insert_with(|| ConfigValue::Object(BTreeMap::new()));
        match entry {
            ConfigValue::Object(map) => cur = map,
            ConfigValue::Array(arr) => match arr.last_mut() {
                Some(ConfigValue::Object(map)) => cur = map,
                _ => {
                    return Err(format!(
                        "Cannot descend into non-table TOML array element at '{seg}'"
                    ))
                }
            },
            _ => {
                return Err(format!(
                    "TOML table conflict: '{seg}' is already defined as a scalar"
                ))
            }
        }
    }

    let last = &segments[segments.len() - 1];
    if create_array_item {
        let entry = cur
            .entry(last.clone())
            .or_insert_with(|| ConfigValue::Array(Vec::new()));
        match entry {
            ConfigValue::Array(arr) => {
                arr.push(ConfigValue::Object(BTreeMap::new()));
                match arr.last_mut() {
                    Some(ConfigValue::Object(map)) => Ok(map),
                    _ => unreachable!(),
                }
            }
            _ => Err(format!(
                "Cannot redefine TOML key '{last}' as array-of-tables [[{last}]]"
            )),
        }
    } else {
        let entry = cur
            .entry(last.clone())
            .or_insert_with(|| ConfigValue::Object(BTreeMap::new()));
        match entry {
            ConfigValue::Object(map) => Ok(map),
            _ => Err(format!(
                "Cannot redefine TOML key '{last}' as table [{last}]"
            )),
        }
    }
}

fn parse_toml_config(text: &str) -> Result<ConfigValue, String> {
    let cleaned = text.trim_start_matches('\u{feff}');
    if cleaned.trim().is_empty() {
        return Err("Empty TOML document".into());
    }
    let norm = cleaned.replace("\r\n", "\n").replace('\r', "\n");
    let raw_lines: Vec<&str> = norm.split('\n').collect();

    let mut root = BTreeMap::new();
    let mut active_table_path: Vec<String> = Vec::new();
    let mut active_is_array_tail = false;
    let mut has_any = false;
    let mut i = 0usize;

    while i < raw_lines.len() {
        let trimmed = raw_lines[i].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }

        if trimmed.starts_with("[[") {
            let clean_hdr = strip_toml_inline_comment(trimmed)?.trim();
            let Some(inner) = clean_hdr
                .strip_prefix("[[")
                .and_then(|s| s.strip_suffix("]]"))
            else {
                return Err(format!("Malformed TOML array-of-tables header: {trimmed}"));
            };
            let segments = parse_toml_key_path(inner)?;
            let _ = navigate_toml_table(&mut root, &segments, true)?;
            active_table_path = segments;
            active_is_array_tail = true;
            has_any = true;
            i += 1;
            continue;
        }

        if trimmed.starts_with('[') {
            let clean_hdr = strip_toml_inline_comment(trimmed)?.trim();
            let Some(inner) = clean_hdr
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
            else {
                return Err(format!("Malformed TOML table header: {trimmed}"));
            };
            let segments = parse_toml_key_path(inner)?;
            let _ = navigate_toml_table(&mut root, &segments, false)?;
            active_table_path = segments;
            active_is_array_tail = false;
            has_any = true;
            i += 1;
            continue;
        }

        let Some(eq) = find_unquoted_byte(trimmed, b'=', false) else {
            return Err(format!("Invalid TOML line (expected key = value): {trimmed}"));
        };
        let key_path = parse_toml_key_path(&trimmed[..eq])?;
        let mut val_buf = trimmed[eq + 1..].trim().to_string();
        if val_buf.is_empty() {
            return Err(format!(
                "Missing value for TOML key '{}'",
                key_path.join(".")
            ));
        }

        // Accumulate multi-line triple-quoted strings or multi-line `[...]` / `{...}` collections.
        if val_buf.starts_with("\"\"\"") || val_buf.starts_with("'''") {
            let delim = if val_buf.starts_with("\"\"\"") {
                "\"\"\""
            } else {
                "'''"
            };
            if let Some(close_rel) = val_buf[3..].find(delim) {
                val_buf.truncate(3 + close_rel + 3);
            } else {
                let mut closed = false;
                while i + 1 < raw_lines.len() {
                    i += 1;
                    val_buf.push('\n');
                    if let Some(close_pos) = raw_lines[i].find(delim) {
                        val_buf.push_str(&raw_lines[i][..close_pos + 3]);
                        closed = true;
                        break;
                    }
                    val_buf.push_str(raw_lines[i]);
                }
                if !closed {
                    return Err("Unclosed multi-line TOML string".into());
                }
            }
        } else {
            val_buf = strip_toml_inline_comment(&val_buf)?.trim().to_string();
            let mut bal = bracket_balance(&val_buf, false);
            while bal > 0 && i + 1 < raw_lines.len() {
                i += 1;
                let next_clean = strip_toml_inline_comment(raw_lines[i].trim())?.trim();
                if !next_clean.is_empty() {
                    val_buf.push(' ');
                    val_buf.push_str(next_clean);
                    bal += bracket_balance(next_clean, false);
                }
            }
            if bal != 0 {
                return Err(format!(
                    "Unbalanced brackets in TOML value for key '{}'",
                    key_path.join(".")
                ));
            }
        }

        let parsed_val = parse_toml_value(&val_buf, 0)?;
        let target_map = if active_table_path.is_empty() {
            &mut root
        } else if active_is_array_tail {
            navigate_existing_toml_array_tail(&mut root, &active_table_path)?
        } else {
            navigate_toml_table(&mut root, &active_table_path, false)?
        };
        insert_nested_object_path(target_map, &key_path, parsed_val)?;
        has_any = true;
        i += 1;
    }

    if !has_any {
        return Err("No TOML tables or key = value assignments found".into());
    }
    Ok(ConfigValue::Object(root))
}

fn navigate_existing_toml_array_tail<'a>(
    root: &'a mut BTreeMap<String, ConfigValue>,
    segments: &[String],
) -> Result<&'a mut BTreeMap<String, ConfigValue>, String> {
    let mut cur = root;
    for seg in &segments[..segments.len() - 1] {
        match cur.get_mut(seg) {
            Some(ConfigValue::Object(map)) => cur = map,
            Some(ConfigValue::Array(arr)) => match arr.last_mut() {
                Some(ConfigValue::Object(map)) => cur = map,
                _ => return Err(format!("Missing TOML array table element at '{seg}'")),
            },
            _ => return Err(format!("Missing TOML parent table '{seg}'")),
        }
    }
    let last = &segments[segments.len() - 1];
    match cur.get_mut(last) {
        Some(ConfigValue::Array(arr)) => match arr.last_mut() {
            Some(ConfigValue::Object(map)) => Ok(map),
            _ => Err(format!("Empty TOML array-of-tables '{last}'")),
        },
        _ => Err(format!("Missing TOML array-of-tables '{last}'")),
    }
}

// ============================================================================
// 4. INI Parser
// ============================================================================

fn strip_ini_inline_comment(val: &str) -> &str {
    let bytes = val.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    let mut saw_content = false;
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
            if b == b'"' || b == b'\'' {
                quote = Some(b);
                saw_content = true;
                continue;
            }
            // Only treat `;` or `#` as an inline comment when preceded by whitespace AND
            // after actual value content (so `color = #ff0000` stays intact).
            if saw_content
                && (b == b';' || b == b'#')
                && i > 0
                && bytes[i - 1].is_ascii_whitespace()
            {
                return val[..i].trim_end();
            }
            if !b.is_ascii_whitespace() {
                saw_content = true;
            }
        }
    }
    val.trim_end()
}

fn parse_ini_scalar(raw: &str) -> Result<ConfigValue, String> {
    let cleaned = strip_ini_inline_comment(raw).trim();
    if cleaned.is_empty() {
        return Ok(ConfigValue::String(String::new()));
    }
    if let Some(unquoted) = unquote_yaml_or_ini_string(cleaned)? {
        return Ok(ConfigValue::String(unquoted));
    }
    match cleaned.to_ascii_lowercase().as_str() {
        "null" | "~" => Ok(ConfigValue::Null),
        "true" => Ok(ConfigValue::Bool(true)),
        "false" => Ok(ConfigValue::Bool(false)),
        _ => {
            if let Some(num) = parse_canonical_number(cleaned, false, false) {
                Ok(ConfigValue::Number(num))
            } else {
                Ok(ConfigValue::String(cleaned.to_string()))
            }
        }
    }
}

fn parse_ini_section_segments(raw_section: &str) -> Result<Vec<String>, String> {
    let trimmed = raw_section.trim();
    if trimmed.is_empty() {
        return Err("Empty INI section header".into());
    }
    if let Some(unquoted) = unquote_yaml_or_ini_string(trimmed)? {
        return Ok(vec![unquoted]);
    }
    let parts: Vec<String> = trimmed
        .split('.')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return Err(format!("Invalid INI section header: [{trimmed}]"));
    }
    Ok(parts)
}

fn parse_ini_config(text: &str) -> Result<ConfigValue, String> {
    let cleaned = text.trim_start_matches('\u{feff}');
    if cleaned.trim().is_empty() {
        return Err("Empty INI document".into());
    }
    let norm = cleaned.replace("\r\n", "\n").replace('\r', "\n");

    let mut root = BTreeMap::new();
    let mut current_section: Vec<String> = Vec::new();
    let mut has_any = false;

    for raw_line in norm.split('\n') {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            let inner = &trimmed[1..trimmed.len() - 1];
            let segments = parse_ini_section_segments(inner)?;
            let _ = navigate_toml_table(&mut root, &segments, false)?;
            current_section = segments;
            has_any = true;
            continue;
        }

        let sep = find_unquoted_byte(trimmed, b'=', true)
            .or_else(|| find_unquoted_byte(trimmed, b':', true));
        let Some(pos) = sep else {
            return Err(format!("Invalid INI line (expected key = value): {trimmed}"));
        };
        let raw_key = trimmed[..pos].trim();
        if raw_key.is_empty() {
            return Err("Empty key in INI assignment".into());
        }
        let key = unquote_yaml_or_ini_string(raw_key)?.unwrap_or_else(|| raw_key.to_string());
        let val = parse_ini_scalar(trimmed[pos + 1..].trim())?;

        let target = if current_section.is_empty() {
            &mut root
        } else {
            navigate_toml_table(&mut root, &current_section, false)?
        };
        target.insert(key, val);
        has_any = true;
    }

    if !has_any {
        return Err("No INI sections or key = value assignments found".into());
    }
    Ok(ConfigValue::Object(root))
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_vs_json_key_order_invariant_and_nested_structures() {
        let yaml = r#"
# Service configuration
server:
  port: 8080
  host: "localhost"
  tags: [prod, eu-west]
features:
  - name: auth
    enabled: true
  - name: metrics
    enabled: false
meta: { owner: ops, tier: 1 }
optional: null
"#;
        let json = r#"{
  "optional": null,
  "meta": { "tier": 1, "owner": "ops" },
  "features": [
    { "enabled": true, "name": "auth" },
    { "enabled": false, "name": "metrics" }
  ],
  "server": {
    "host": "localhost",
    "tags": ["prod", "eu-west"],
    "port": 8080
  }
}"#;

        let res = compare_cross_format_configs(
            yaml,
            json,
            None,
            None,
            Some("service.yaml"),
            Some("service.json"),
        )
        .expect("YAML vs JSON compare should succeed");

        assert_eq!(res.left_format, "yaml");
        assert_eq!(res.right_format, "json");
        assert_eq!(res.canonical_left, res.canonical_right);
        assert_eq!(res.added_count, 0);
        assert_eq!(res.removed_count, 0);
        assert_eq!(res.modified_count, 0);
        assert_eq!(res.type_changed_count, 0);
        assert_eq!(res.equal_count, 11);
        assert_eq!(res.text_diff.stats.changed_lines, 0);
        assert_eq!(res.text_diff.stats.left_only_lines, 0);
        assert_eq!(res.text_diff.stats.right_only_lines, 0);
    }

    #[test]
    fn toml_vs_json_detects_type_change_nested_array_tables_and_modifications() {
        let toml = r#"
title = "ClearDiff"
retries = 1_000

[server]
host = "0.0.0.0"
port = 8080
tls.enabled = true

[[routes]]
path = "/api"
timeout = 30

[[routes]]
path = "/health"
timeout = 5
"#;
        let json = r#"{
  "title": "ClearDiff",
  "retries": 1000,
  "server": {
    "host": "127.0.0.1",
    "port": "8080",
    "tls": { "enabled": true },
    "workers": 4
  },
  "routes": [
    { "path": "/api", "timeout": 30 }
  ]
}"#;

        let res = compare_cross_format_configs(toml, json, None, None, None, None)
            .expect("TOML vs JSON auto-detect compare should succeed");

        assert_eq!(res.left_format, "toml");
        assert_eq!(res.right_format, "json");
        assert_eq!(res.type_changed_count, 1);
        assert_eq!(res.modified_count, 1);
        assert_eq!(res.added_count, 1);
        assert_eq!(res.removed_count, 1);
        assert_eq!(res.equal_count, 5);

        let port_entry = res
            .entries
            .iter()
            .find(|e| e.path == "server.port")
            .expect("server.port entry");
        assert_eq!(port_entry.kind, CrossFormatChangeKind::TypeChanged);
        assert_eq!(port_entry.left_type.as_deref(), Some("number"));
        assert_eq!(port_entry.right_type.as_deref(), Some("string"));
        assert_eq!(port_entry.left_value.as_deref(), Some("8080"));
        assert_eq!(port_entry.right_value.as_deref(), Some("\"8080\""));

        let host_entry = res
            .entries
            .iter()
            .find(|e| e.path == "server.host")
            .expect("server.host entry");
        assert_eq!(host_entry.kind, CrossFormatChangeKind::Modified);

        let workers_entry = res
            .entries
            .iter()
            .find(|e| e.path == "server.workers")
            .expect("server.workers entry");
        assert_eq!(workers_entry.kind, CrossFormatChangeKind::Added);

        let removed_route = res
            .entries
            .iter()
            .find(|e| e.path == "routes[1]")
            .expect("routes[1] entry");
        assert_eq!(removed_route.kind, CrossFormatChangeKind::Removed);
        assert_eq!(removed_route.left_type.as_deref(), Some("object"));

        assert!(res.text_diff.stats.changed_lines > 0 || res.text_diff.stats.left_only_lines > 0);
    }

    #[test]
    fn ini_vs_yaml_compares_sections_comments_and_scalars() {
        let ini = r#"
; Production database settings
[database]
host = 127.0.0.1 ; loopback
port = 5432 # default pg port
ssl = true
accent = #ff0000
code = "007"

[database.pool]
max_connections = 32
"#;
        let yaml = r##"
database:
  host: 127.0.0.1
  port: 5432
  ssl: false
  accent: "#ff0000"
  code: "007"
  pool:
    max_connections: 64
    idle_timeout: 120
"##;

        let res = compare_cross_format_configs(
            ini,
            yaml,
            None,
            None,
            Some("app.ini"),
            Some("app.yml"),
        )
        .expect("INI vs YAML compare should succeed");

        assert_eq!(res.left_format, "ini");
        assert_eq!(res.right_format, "yaml");
        assert_eq!(res.equal_count, 4);
        assert_eq!(res.modified_count, 2);
        assert_eq!(res.added_count, 1);
        assert_eq!(res.removed_count, 0);
        assert_eq!(res.type_changed_count, 0);

        let ssl = res
            .entries
            .iter()
            .find(|e| e.path == "database.ssl")
            .expect("database.ssl");
        assert_eq!(ssl.kind, CrossFormatChangeKind::Modified);
        assert_eq!(ssl.left_value.as_deref(), Some("true"));
        assert_eq!(ssl.right_value.as_deref(), Some("false"));

        let accent = res
            .entries
            .iter()
            .find(|e| e.path == "database.accent")
            .expect("database.accent");
        assert_eq!(accent.kind, CrossFormatChangeKind::Equal);
        assert_eq!(accent.left_value.as_deref(), Some("\"#ff0000\""));

        let timeout = res
            .entries
            .iter()
            .find(|e| e.path == "database.pool.idle_timeout")
            .expect("idle_timeout");
        assert_eq!(timeout.kind, CrossFormatChangeKind::Added);
    }

    #[test]
    fn supports_yaml_block_scalars_multiline_flow_and_explicit_formats() {
        let yaml = r#"
notes: |-
  line one
  line two
ports: [
  80,
  443
]
"#;
        let toml = r#"
notes = """
line one
line two"""
ports = [
  80, # http
  443, # https
]
"#;
        let res = compare_cross_format_configs(
            yaml,
            toml,
            Some("yaml"),
            Some("toml"),
            None,
            None,
        )
        .expect("YAML vs TOML compare should succeed");

        assert_eq!(res.left_format, "yaml");
        assert_eq!(res.right_format, "toml");
        assert_eq!(res.canonical_left, res.canonical_right);
        assert_eq!(res.equal_count, 3);
        assert_eq!(res.modified_count, 0);
        assert_eq!(res.type_changed_count, 0);
    }

    #[test]
    fn rejects_invalid_or_unsupported_configs_cleanly() {
        let err = compare_cross_format_configs(
            "{}",
            "{}",
            Some("unknown_fmt"),
            Some("json"),
            None,
            None,
        )
        .expect_err("unsupported format must fail");
        assert!(err.contains("Unsupported config format"));

        let err2 = compare_cross_format_configs(
            "   ",
            "{}",
            None,
            Some("json"),
            None,
            None,
        )
        .expect_err("empty content must fail");
        assert!(err2.contains("Empty"));
    }

    #[test]
    fn auto_detects_ini_without_extension_when_unquoted_strings_or_semicolons_present() {
        let ini_no_ext = "; header\n[app]\nname = ClearDiff\nport = 9000\n";
        let json_no_ext = r#"{"app":{"name":"ClearDiff","port":9000}}"#;
        let res = compare_cross_format_configs(ini_no_ext, json_no_ext, None, None, None, None)
            .expect("content sniffing INI vs JSON should succeed");
        assert_eq!(res.left_format, "ini");
        assert_eq!(res.right_format, "json");
        assert_eq!(res.equal_count, 2);
        assert_eq!(res.modified_count, 0);
    }

    #[test]
    fn handles_toml_first_line_array_comment_triple_quote_comment_and_jsonc() {
        let toml = r#"
desc = """hello""" # trailing comment
ports = [ # list header comment
  80,
  443,
]
"#;
        let jsonc = r#"{
  // JSONC line comment
  "ports": [80, 443,],
  /* block comment */
  "desc": "hello",
}"#;
        let res = compare_cross_format_configs(
            toml,
            jsonc,
            Some("toml"),
            Some("json"),
            None,
            None,
        )
        .expect("TOML vs JSONC compare should succeed");
        assert_eq!(res.canonical_left, res.canonical_right);
        assert_eq!(res.equal_count, 3);
        assert_eq!(res.modified_count, 0);
        assert_eq!(res.type_changed_count, 0);
    }
}
