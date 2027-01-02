use std::collections::{BTreeMap, HashSet};

use regex::{Captures, RegexBuilder};
use serde::{Deserialize, Serialize};

const MAX_REPLACE_QUERY_LEN: usize = 4_096;
const REPLACE_REGEX_SIZE_LIMIT: usize = 256 * 1024;
const MAX_REPLACE_PREVIEW_SAMPLES: usize = 20;

/// Output of [`replace_text_with_captures`], containing the transformed text, total replacement
/// match count, and up to 20 `(line_no, before, after)` preview samples (1-based line numbers).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegexReplaceResult {
    pub text: String,
    pub replacement_count: usize,
    pub preview_samples: Vec<(usize, String, String)>,
}

fn expand_capture_replacement(caps: &Captures<'_>, template: &str, out: &mut String) {
    let bytes = template.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        if bytes[i] != b'$' {
            if let Some(ch) = template[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
            continue;
        }

        if i + 1 >= len {
            out.push('$');
            break;
        }

        let next = bytes[i + 1];
        if next == b'$' {
            out.push('$');
            i += 2;
        } else if next == b'&' || next == b'0' {
            if let Some(m) = caps.get(0) {
                out.push_str(m.as_str());
            }
            i += 2;
        } else if next.is_ascii_digit() {
            let d1 = (next - b'0') as usize;
            if i + 2 < len && bytes[i + 2].is_ascii_digit() {
                let d2 = (bytes[i + 2] - b'0') as usize;
                let two_digit = d1 * 10 + d2;
                if two_digit < caps.len() {
                    if let Some(m) = caps.get(two_digit) {
                        out.push_str(m.as_str());
                    }
                    i += 3;
                    continue;
                }
            }
            if let Some(m) = caps.get(d1) {
                out.push_str(m.as_str());
            }
            i += 2;
        } else if next == b'{' {
            if let Some(rel_close) = template[i + 2..].find('}') {
                let inner = &template[i + 2..i + 2 + rel_close];
                if !inner.is_empty() {
                    if inner.bytes().all(|b| b.is_ascii_digit()) {
                        if let Ok(idx) = inner.parse::<usize>() {
                            if let Some(m) = caps.get(idx) {
                                out.push_str(m.as_str());
                            }
                        }
                    } else if let Some(m) = caps.name(inner) {
                        out.push_str(m.as_str());
                    }
                    i = i + 2 + rel_close + 1;
                    continue;
                }
            }
            out.push('$');
            i += 1;
        } else {
            out.push('$');
            i += 1;
        }
    }
}

fn line_start_offset(text: &str, pos: usize) -> usize {
    match text[..pos].rfind('\n') {
        Some(idx) => idx + 1,
        None => 0,
    }
}

fn line_end_offset(text: &str, pos: usize) -> usize {
    let rel = text[pos..]
        .find('\n')
        .map(|i| pos + i)
        .unwrap_or(text.len());
    if rel > pos && text.as_bytes()[rel - 1] == b'\r' {
        rel - 1
    } else {
        rel
    }
}

/// Replaces occurrences of `query` in `text` with `replacement`, supporting standard regex
/// capture-group expansion (`$1`..`$9`, `$0`/`$&`, `${1}`/`${name}`, `$$`) when `is_regex`
/// is `true`, ReDoS-bounded pattern compilation, whole-word and multiline matching, and up to
/// 20 `(line_no, before, after)` preview samples.
pub fn replace_text_with_captures(
    text: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
    is_regex: bool,
    whole_word: bool,
    multiline: bool,
) -> Result<RegexReplaceResult, String> {
    if query.is_empty() {
        return Err("Search pattern cannot be empty".into());
    }
    if query.len() > MAX_REPLACE_QUERY_LEN {
        return Err(format!(
            "Search pattern exceeds maximum length ({MAX_REPLACE_QUERY_LEN} bytes)"
        ));
    }

    let base_pattern = if is_regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let final_pattern = if whole_word {
        format!(r"\b(?:{base_pattern})\b")
    } else {
        base_pattern
    };

    let re = RegexBuilder::new(&final_pattern)
        .case_insensitive(!case_sensitive)
        .multi_line(multiline)
        .crlf(multiline)
        .size_limit(REPLACE_REGEX_SIZE_LIMIT)
        .dfa_size_limit(REPLACE_REGEX_SIZE_LIMIT)
        .nest_limit(64)
        .build()
        .map_err(|e| format!("Invalid search pattern: {e}"))?;

    if !re.is_match(text) {
        return Ok(RegexReplaceResult {
            text: text.to_string(),
            replacement_count: 0,
            preview_samples: Vec::new(),
        });
    }

    struct PreviewWindow {
        line_no: usize,
        in_start: usize,
        in_end: usize,
        out_start: usize,
    }

    let mut output = String::with_capacity(text.len());
    let mut preview_samples: Vec<(usize, String, String)> = Vec::new();
    let mut replacement_count = 0usize;
    let mut last_end = 0usize;
    let mut line_cursor = 0usize;
    let mut current_line_no = 1usize;
    let mut open_window: Option<PreviewWindow> = None;

    for caps in re.captures_iter(text) {
        let Some(m) = caps.get(0) else {
            continue;
        };
        let start = m.start();
        let end = m.end();
        replacement_count += 1;

        if open_window.as_ref().is_some_and(|win| start > win.in_end) {
            if let Some(win) = open_window.take() {
                output.push_str(&text[last_end..win.in_end]);
                last_end = win.in_end;
                preview_samples.push((
                    win.line_no,
                    text[win.in_start..win.in_end].to_string(),
                    output[win.out_start..output.len()].to_string(),
                ));
            }
        }

        if let Some(win) = open_window.as_mut() {
            let match_line_end = line_end_offset(text, end);
            if match_line_end > win.in_end {
                win.in_end = match_line_end;
            }
        } else if preview_samples.len() < MAX_REPLACE_PREVIEW_SAMPLES {
            let ls = line_start_offset(text, start).max(last_end);
            let le = line_end_offset(text, end);
            output.push_str(&text[last_end..ls]);
            last_end = ls;
            if ls > line_cursor {
                current_line_no += text[line_cursor..ls]
                    .bytes()
                    .filter(|&b| b == b'\n')
                    .count();
                line_cursor = ls;
            }
            open_window = Some(PreviewWindow {
                line_no: current_line_no,
                in_start: ls,
                in_end: le,
                out_start: output.len(),
            });
        }

        output.push_str(&text[last_end..start]);
        if is_regex {
            expand_capture_replacement(&caps, replacement, &mut output);
        } else {
            output.push_str(replacement);
        }
        last_end = end;
    }

    if let Some(win) = open_window.take() {
        output.push_str(&text[last_end..win.in_end]);
        last_end = win.in_end;
        preview_samples.push((
            win.line_no,
            text[win.in_start..win.in_end].to_string(),
            output[win.out_start..output.len()].to_string(),
        ));
    }
    output.push_str(&text[last_end..]);

    Ok(RegexReplaceResult {
        text: output,
        replacement_count,
        preview_samples,
    })
}

/// Formats or normalizes structured/plain text for cleaner semantic diffing.
///
/// Supported `kind` values:
/// - `"json"`: pretty-prints JSON with 2-space indent; when `sort_keys` is `true`,
///   recursively sorts all JSON object keys alphabetically.
/// - `"json-sort"`: alias for `"json"` with `sort_keys = true`.
/// - `"xml"`: pretty-prints XML tags with 2-space indentation (pure Rust); sorts tag attributes when `sort_keys` is `true`.
/// - `"xml-sort"`: pretty-prints XML and sorts tag attributes alphabetically.
/// - `"yaml"` / `"yaml-sort"`: normalizes indentation and recursively sorts YAML mapping keys alphabetically.
/// - `"toml"` / `"toml-sort"`: normalizes TOML tables and sorts sections & keys alphabetically.
/// - `"ini"` / `"ini-sort"`: normalizes INI / `.conf` / `.properties` sections and keys alphabetically.
/// - `"lines-sort"`: sorts lines alphabetically (deduplicates when `sort_keys` is `true`).
/// - `"lines-sort-ci"`: sorts lines case-insensitively (deduplicates when `sort_keys` is `true`).
/// - `"lines-sort-unique"`: sorts lines alphabetically and removes duplicate lines.
/// - `"lines-sort-ci-unique"`: sorts lines case-insensitively and removes duplicate lines.
/// - `"lines-reverse"`: reverses the order of lines.
/// - `"remove-blank-lines"`: strips empty / whitespace-only lines.
/// - `"trim-trailing"`: strips trailing whitespace on every line.
pub fn format_structured_text(text: &str, kind: &str, sort_keys: bool) -> Result<String, String> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "json" => format_json(text, sort_keys),
        "json-sort" => format_json(text, true),
        "xml" => {
            if sort_keys {
                format_xml_sorted_attrs(text)
            } else {
                format_xml(text)
            }
        }
        "xml-sort" => format_xml_sorted_attrs(text),
        "yaml" | "yml" => format_yaml(text, sort_keys),
        "yaml-sort" | "yml-sort" => format_yaml(text, true),
        "toml" => format_toml(text, sort_keys),
        "toml-sort" => format_toml(text, true),
        "ini" | "conf" | "properties" => format_ini(text, sort_keys),
        "ini-sort" | "conf-sort" | "properties-sort" => format_ini(text, true),
        "lines-sort" => Ok(sort_lines(text, false, sort_keys)),
        "lines-sort-ci" => Ok(sort_lines(text, true, sort_keys)),
        "lines-sort-unique" => Ok(sort_lines(text, false, true)),
        "lines-sort-ci-unique" => Ok(sort_lines(text, true, true)),
        "lines-dedupe" => Ok(dedupe_lines(text, false, !sort_keys)),
        "lines-dedupe-ci" => Ok(dedupe_lines(text, true, !sort_keys)),
        "lines-reverse" => Ok(reverse_lines(text)),
        "remove-blank-lines" => Ok(remove_blank_lines(text)),
        "trim-trailing" => Ok(trim_trailing_whitespace(text)),
        other => Err(format!("Unsupported format kind: {other}")),
    }
}

/// Pretty-prints JSON with 2-space indentation.
/// When `sort_keys` is `true`, recursively sorts all object keys alphabetically.
/// When `sort_keys` is `false`, validates the JSON and preserves original object key order.
pub fn format_json(text: &str, sort_keys: bool) -> Result<String, String> {
    let cleaned = text.trim_start_matches('\u{feff}');
    let parsed: serde_json::Value =
        serde_json::from_str(cleaned).map_err(|e| format!("Invalid JSON: {e}"))?;

    if sort_keys {
        let sorted = sort_json_value(parsed);
        serde_json::to_string_pretty(&sorted).map_err(|e| format!("Failed to serialize JSON: {e}"))
    } else {
        Ok(pretty_print_valid_json_preserving_order(cleaned))
    }
}

fn sort_json_value(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let ordered: BTreeMap<String, serde_json::Value> = map
                .into_iter()
                .map(|(k, v)| (k, sort_json_value(v)))
                .collect();
            let mut sorted_map = serde_json::Map::new();
            for (k, v) in ordered {
                sorted_map.insert(k, v);
            }
            serde_json::Value::Object(sorted_map)
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.into_iter().map(sort_json_value).collect())
        }
        other => other,
    }
}

enum JsonToken<'a> {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Colon,
    Comma,
    Atom(&'a str),
}

fn tokenize_valid_json(text: &str) -> Vec<JsonToken<'_>> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < len {
        match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => {
                i += 1;
            }
            b'{' => {
                tokens.push(JsonToken::LBrace);
                i += 1;
            }
            b'}' => {
                tokens.push(JsonToken::RBrace);
                i += 1;
            }
            b'[' => {
                tokens.push(JsonToken::LBracket);
                i += 1;
            }
            b']' => {
                tokens.push(JsonToken::RBracket);
                i += 1;
            }
            b':' => {
                tokens.push(JsonToken::Colon);
                i += 1;
            }
            b',' => {
                tokens.push(JsonToken::Comma);
                i += 1;
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < len {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(len);
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                tokens.push(JsonToken::Atom(&text[start..i]));
            }
            _ => {
                let start = i;
                while i < len
                    && !matches!(
                        bytes[i],
                        b' ' | b'\t' | b'\r' | b'\n' | b'{' | b'}' | b'[' | b']' | b':' | b','
                    )
                {
                    i += 1;
                }
                tokens.push(JsonToken::Atom(&text[start..i]));
            }
        }
    }

    tokens
}

fn push_indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn pretty_print_valid_json_preserving_order(text: &str) -> String {
    let tokens = tokenize_valid_json(text);
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    let mut depth: usize = 0;
    let mut idx: usize = 0;

    while idx < tokens.len() {
        match tokens[idx] {
            JsonToken::LBrace => {
                if matches!(tokens.get(idx + 1), Some(JsonToken::RBrace)) {
                    out.push_str("{}");
                    idx += 2;
                } else {
                    out.push_str("{\n");
                    depth += 1;
                    push_indent(&mut out, depth);
                    idx += 1;
                }
            }
            JsonToken::LBracket => {
                if matches!(tokens.get(idx + 1), Some(JsonToken::RBracket)) {
                    out.push_str("[]");
                    idx += 2;
                } else {
                    out.push_str("[\n");
                    depth += 1;
                    push_indent(&mut out, depth);
                    idx += 1;
                }
            }
            JsonToken::RBrace => {
                depth = depth.saturating_sub(1);
                out.push('\n');
                push_indent(&mut out, depth);
                out.push('}');
                idx += 1;
            }
            JsonToken::RBracket => {
                depth = depth.saturating_sub(1);
                out.push('\n');
                push_indent(&mut out, depth);
                out.push(']');
                idx += 1;
            }
            JsonToken::Colon => {
                out.push_str(": ");
                idx += 1;
            }
            JsonToken::Comma => {
                out.push_str(",\n");
                push_indent(&mut out, depth);
                idx += 1;
            }
            JsonToken::Atom(atom) => {
                out.push_str(atom);
                idx += 1;
            }
        }
    }

    out
}

enum XmlToken<'a> {
    OpenTag { raw: &'a str, name: &'a str },
    CloseTag { raw: &'a str, name: &'a str },
    SelfClosing(&'a str),
    Cdata(&'a str),
    Special(&'a str),
    Text(&'a str),
}

impl<'a> XmlToken<'a> {
    fn raw(&self) -> &'a str {
        match *self {
            XmlToken::OpenTag { raw, .. }
            | XmlToken::CloseTag { raw, .. }
            | XmlToken::SelfClosing(raw)
            | XmlToken::Cdata(raw)
            | XmlToken::Special(raw)
            | XmlToken::Text(raw) => raw,
        }
    }
}

fn tokenize_xml(input: &str) -> Result<Vec<XmlToken<'_>>, String> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < len {
        if bytes[i] == b'<' {
            let rest = &input[i..];
            if let Some(after_comment) = rest.strip_prefix("<!--") {
                let rel = after_comment
                    .find("-->")
                    .ok_or_else(|| "Invalid XML: unclosed comment".to_string())?;
                let end = i + 4 + rel + 3;
                tokens.push(XmlToken::Special(&input[i..end]));
                i = end;
            } else if let Some(after_cdata) = rest.strip_prefix("<![CDATA[") {
                let rel = after_cdata
                    .find("]]>")
                    .ok_or_else(|| "Invalid XML: unclosed CDATA section".to_string())?;
                let end = i + 9 + rel + 3;
                tokens.push(XmlToken::Cdata(&input[i..end]));
                i = end;
            } else if let Some(after_pi) = rest.strip_prefix("<?") {
                let rel = after_pi
                    .find("?>")
                    .ok_or_else(|| "Invalid XML: unclosed processing instruction".to_string())?;
                let end = i + 2 + rel + 2;
                tokens.push(XmlToken::Special(&input[i..end]));
                i = end;
            } else if rest.starts_with("<!") {
                let mut j = i + 2;
                let mut quote: Option<u8> = None;
                let mut bracket_depth: usize = 0;
                let mut found_end = None;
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
                                found_end = Some(j + 1);
                                break;
                            }
                            _ => {}
                        }
                    }
                    j += 1;
                }
                let end =
                    found_end.ok_or_else(|| "Invalid XML: unclosed declaration".to_string())?;
                tokens.push(XmlToken::Special(&input[i..end]));
                i = end;
            } else {
                let mut j = i + 1;
                let mut quote: Option<u8> = None;
                let mut found_end = None;
                while j < len {
                    let b = bytes[j];
                    if let Some(q) = quote {
                        if b == q {
                            quote = None;
                        }
                    } else if b == b'"' || b == b'\'' {
                        quote = Some(b);
                    } else if b == b'>' {
                        found_end = Some(j + 1);
                        break;
                    }
                    j += 1;
                }
                let end = found_end.ok_or_else(|| "Invalid XML: unclosed tag".to_string())?;
                let raw = &input[i..end];
                let inner = raw[1..raw.len() - 1].trim();
                if let Some(after_slash) = inner.strip_prefix('/') {
                    let name = after_slash.split_whitespace().next().unwrap_or("");
                    tokens.push(XmlToken::CloseTag { raw, name });
                } else if inner.ends_with('/') {
                    tokens.push(XmlToken::SelfClosing(raw));
                } else {
                    let name = inner
                        .split(|c: char| c.is_whitespace() || c == '/')
                        .next()
                        .unwrap_or("");
                    tokens.push(XmlToken::OpenTag { raw, name });
                }
                i = end;
            }
        } else {
            let end = match input[i..].find('<') {
                Some(rel) => i + rel,
                None => len,
            };
            let raw_chunk = &input[i..end];
            if !raw_chunk.trim().is_empty() {
                tokens.push(XmlToken::Text(raw_chunk));
            }
            i = end;
        }
    }

    Ok(tokens)
}

const MAX_XML_DEPTH: usize = 256;

/// Single-pass O(N) precomputation of inline mixed-content elements (e.g. `<p>Hello <b>world</b></p>`),
/// replacing the O(N^2) per-tag lookahead and enforcing `MAX_XML_DEPTH` against deeply-nested XML DoS.
fn compute_inline_mixed_closes(tokens: &[XmlToken<'_>]) -> Result<Vec<Option<usize>>, String> {
    struct OpenFrame {
        open_idx: usize,
        has_direct_text: bool,
        has_direct_child_tag: bool,
        has_direct_special: bool,
        has_newline: bool,
    }
    let mut closes = vec![None; tokens.len()];
    let mut stack: Vec<OpenFrame> = Vec::with_capacity(32);

    for (j, tok) in tokens.iter().enumerate() {
        match tok {
            XmlToken::OpenTag { .. } => {
                if let Some(parent) = stack.last_mut() {
                    parent.has_direct_child_tag = true;
                }
                if stack.len() >= MAX_XML_DEPTH {
                    return Err(format!(
                        "XML nesting depth exceeds safety limit ({MAX_XML_DEPTH})"
                    ));
                }
                stack.push(OpenFrame {
                    open_idx: j,
                    has_direct_text: false,
                    has_direct_child_tag: false,
                    has_direct_special: false,
                    has_newline: false,
                });
            }
            XmlToken::CloseTag { .. } => {
                if let Some(frame) = stack.pop() {
                    if !frame.has_newline
                        && !frame.has_direct_special
                        && frame.has_direct_text
                        && frame.has_direct_child_tag
                    {
                        closes[frame.open_idx] = Some(j);
                    }
                    if frame.has_newline {
                        if let Some(parent) = stack.last_mut() {
                            parent.has_newline = true;
                        }
                    }
                }
            }
            XmlToken::SelfClosing(_) => {
                if let Some(parent) = stack.last_mut() {
                    parent.has_direct_child_tag = true;
                }
            }
            XmlToken::Text(t) | XmlToken::Cdata(t) => {
                if let Some(parent) = stack.last_mut() {
                    if t.contains('\n') {
                        parent.has_newline = true;
                    } else {
                        parent.has_direct_text = true;
                    }
                }
            }
            XmlToken::Special(_) => {
                if let Some(parent) = stack.last_mut() {
                    parent.has_direct_special = true;
                }
            }
        }
    }
    Ok(closes)
}

/// Pretty-prints XML with 2-space indentation without external crate dependencies.
pub fn format_xml(text: &str) -> Result<String, String> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if !trimmed.contains('<') {
        return Err("Invalid XML: no XML tags found".to_string());
    }

    let tokens = tokenize_xml(trimmed)?;
    let inline_closes = compute_inline_mixed_closes(&tokens)?;
    let mut lines: Vec<String> = Vec::with_capacity(tokens.len());
    let mut depth: usize = 0;
    let mut idx: usize = 0;

    while idx < tokens.len() {
        match tokens[idx] {
            XmlToken::OpenTag { raw, name } => {
                // Keep empty elements like <empty></empty> on a single line.
                if let Some(XmlToken::CloseTag {
                    raw: close_raw,
                    name: close_name,
                }) = tokens.get(idx + 1)
                {
                    if name == *close_name {
                        let mut line =
                            String::with_capacity(depth * 2 + raw.len() + close_raw.len());
                        push_indent(&mut line, depth);
                        line.push_str(raw);
                        line.push_str(close_raw);
                        lines.push(line);
                        idx += 2;
                        continue;
                    }
                }

                // Keep single-line leaf text or CDATA elements inline without inserting whitespace/newlines.
                if let (
                    Some(XmlToken::Text(body) | XmlToken::Cdata(body)),
                    Some(XmlToken::CloseTag {
                        raw: close_raw,
                        name: close_name,
                    }),
                ) = (tokens.get(idx + 1), tokens.get(idx + 2))
                {
                    if name == *close_name && !body.contains('\n') {
                        let mut line = String::with_capacity(
                            depth * 2 + raw.len() + body.len() + close_raw.len(),
                        );
                        push_indent(&mut line, depth);
                        line.push_str(raw);
                        line.push_str(body);
                        line.push_str(close_raw);
                        lines.push(line);
                        idx += 3;
                        continue;
                    }
                }

                // Preserve mixed-content inline elements (e.g. `<p>Hello <b>world</b></p>`) verbatim.
                if let Some(close_idx) = inline_closes[idx] {
                    let mut line = String::with_capacity(depth * 2 + 64);
                    push_indent(&mut line, depth);
                    for tok in &tokens[idx..=close_idx] {
                        line.push_str(tok.raw());
                    }
                    lines.push(line);
                    idx = close_idx + 1;
                    continue;
                }

                let mut line = String::with_capacity(depth * 2 + raw.len());
                push_indent(&mut line, depth);
                line.push_str(raw);
                lines.push(line);
                depth = (depth + 1).min(MAX_XML_DEPTH);
                idx += 1;
            }
            XmlToken::CloseTag { raw, .. } => {
                depth = depth.saturating_sub(1);
                let mut line = String::with_capacity(depth * 2 + raw.len());
                push_indent(&mut line, depth);
                line.push_str(raw);
                lines.push(line);
                idx += 1;
            }
            XmlToken::SelfClosing(raw) | XmlToken::Special(raw) | XmlToken::Cdata(raw) => {
                let mut line = String::with_capacity(depth * 2 + raw.len());
                push_indent(&mut line, depth);
                line.push_str(raw);
                lines.push(line);
                idx += 1;
            }
            XmlToken::Text(raw) => {
                let mut line = String::with_capacity(depth * 2 + raw.len());
                push_indent(&mut line, depth);
                line.push_str(raw.trim());
                lines.push(line);
                idx += 1;
            }
        }
    }

    Ok(lines.join("\n"))
}

/// Sorts text lines alphabetically, with optional case-insensitive comparison and deduplication.
pub fn sort_lines(text: &str, case_insensitive: bool, deduplicate: bool) -> String {
    if text.is_empty() {
        return String::new();
    }

    let has_trailing_newline = text.ends_with('\n');
    let body = if has_trailing_newline {
        &text[..text.len() - 1]
    } else {
        text
    };

    let mut lines: Vec<String> = body
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect();

    if case_insensitive {
        lines.sort_by_cached_key(|line| (line.to_lowercase(), line.clone()));
        if deduplicate {
            lines.dedup_by(|a, b| a.to_lowercase() == b.to_lowercase());
        }
    } else {
        lines.sort();
        if deduplicate {
            lines.dedup();
        }
    }

    let mut out = lines.join("\n");
    if has_trailing_newline {
        out.push('\n');
    }
    out
}

/// Removes duplicate lines while preserving the dominant line-ending style (`\r\n` vs `\n`)
/// and trailing newline presence.
///
/// - When `preserve_order` is `true`, keeps the first occurrence of each line in original order.
/// - When `preserve_order` is `false`, outputs unique lines sorted alphabetically.
/// - When `case_insensitive` is `true`, compares lines case-insensitively (Unicode-aware).
pub fn dedupe_lines(text: &str, case_insensitive: bool, preserve_order: bool) -> String {
    if text.is_empty() {
        return String::new();
    }

    // Detect dominant line-ending style (CRLF vs LF).
    let mut crlf_count = 0usize;
    let mut lf_only_count = 0usize;
    let bytes = text.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            if idx > 0 && bytes[idx - 1] == b'\r' {
                crlf_count += 1;
            } else {
                lf_only_count += 1;
            }
        }
    }
    let eol = if crlf_count > 0 && crlf_count >= lf_only_count {
        "\r\n"
    } else {
        "\n"
    };

    let has_trailing_newline = text.ends_with('\n');
    let body = if let Some(stripped) = text.strip_suffix("\r\n") {
        stripped
    } else if let Some(stripped) = text.strip_suffix('\n') {
        stripped
    } else {
        text
    };

    let raw_lines: Vec<&str> = body
        .split('\n')
        .map(|line| line.trim_end_matches('\r'))
        .collect();

    let result_lines: Vec<&str> = if preserve_order {
        let mut kept = Vec::with_capacity(raw_lines.len());
        if case_insensitive {
            let mut seen: HashSet<String> = HashSet::with_capacity(raw_lines.len());
            for line in raw_lines {
                if seen.insert(line.to_lowercase()) {
                    kept.push(line);
                }
            }
        } else {
            let mut seen: HashSet<&str> = HashSet::with_capacity(raw_lines.len());
            for line in raw_lines {
                if seen.insert(line) {
                    kept.push(line);
                }
            }
        }
        kept
    } else if case_insensitive {
        let mut keyed: Vec<(String, &str)> = raw_lines
            .into_iter()
            .map(|line| (line.to_lowercase(), line))
            .collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        keyed.dedup_by(|a, b| a.0 == b.0);
        keyed.into_iter().map(|(_, line)| line).collect()
    } else {
        let mut sorted = raw_lines;
        sorted.sort_unstable();
        sorted.dedup();
        sorted
    };

    let mut out = result_lines.join(eol);
    if has_trailing_newline {
        out.push_str(eol);
    }
    out
}

/// Removes trailing whitespace from every line while preserving line breaks (LF / CRLF).
pub fn trim_trailing_whitespace(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }

    text.split('\n')
        .map(|line| {
            if let Some(stripped) = line.strip_suffix('\r') {
                format!("{}\r", stripped.trim_end())
            } else {
                line.trim_end().to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reverses line order while preserving a trailing newline if present.
pub fn reverse_lines(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let has_trailing = text.ends_with('\n');
    let body = if has_trailing {
        &text[..text.len() - 1]
    } else {
        text
    };
    let mut lines: Vec<&str> = body
        .split('\n')
        .map(|l| l.trim_end_matches('\r'))
        .collect();
    lines.reverse();
    let mut out = lines.join("\n");
    if has_trailing {
        out.push('\n');
    }
    out
}

/// Strips blank or whitespace-only lines.
pub fn remove_blank_lines(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let has_trailing = text.ends_with('\n');
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .collect();
    let mut out = lines.join("\n");
    if has_trailing && !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Pretty-prints XML and sorts attributes alphabetically within every start/self-closing tag.
pub fn format_xml_sorted_attrs(text: &str) -> Result<String, String> {
    let formatted = format_xml(text)?;
    let mut out = String::with_capacity(formatted.len());
    let bytes = formatted.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        if bytes[i] == b'<' {
            // Preserve comments, CDATA, PI, DOCTYPE, and closing tags verbatim.
            if formatted[i..].starts_with("<!--") {
                let end = formatted[i..]
                    .find("-->")
                    .map(|p| i + p + 3)
                    .unwrap_or(len);
                out.push_str(&formatted[i..end]);
                i = end;
                continue;
            }
            if formatted[i..].starts_with("<![CDATA[") {
                let end = formatted[i..]
                    .find("]]>")
                    .map(|p| i + p + 3)
                    .unwrap_or(len);
                out.push_str(&formatted[i..end]);
                i = end;
                continue;
            }
            if formatted[i..].starts_with("</")
                || formatted[i..].starts_with("<?")
                || formatted[i..].starts_with("<!")
            {
                let mut j = i + 2;
                let mut bracket_depth = 0usize;
                let mut quote: Option<u8> = None;
                while j < len {
                    let b = bytes[j];
                    if let Some(q) = quote {
                        if b == q {
                            quote = None;
                        }
                    } else if b == b'"' || b == b'\'' {
                        quote = Some(b);
                    } else if b == b'[' {
                        bracket_depth += 1;
                    } else if b == b']' && bracket_depth > 0 {
                        bracket_depth -= 1;
                    } else if b == b'>' && bracket_depth == 0 {
                        break;
                    }
                    j += 1;
                }
                let end = (j + 1).min(len);
                out.push_str(&formatted[i..end]);
                i = end;
                continue;
            }
            // Start or self-closing tag: scan respecting quotes.
            let mut j = i + 1;
            let mut quote: Option<u8> = None;
            while j < len {
                let b = bytes[j];
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    break;
                }
                j += 1;
            }
            if j < len {
                let raw_tag = &formatted[i..=j];
                out.push_str(&sort_single_xml_tag_attrs(raw_tag));
                i = j + 1;
                continue;
            }
        }
        let ch = formatted[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    Ok(out)
}

fn sort_single_xml_tag_attrs(raw_tag: &str) -> String {
    let inner = raw_tag
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or("");
    let (body, self_close) = match inner.strip_suffix('/') {
        Some(b) => (b.trim(), true),
        None => (inner.trim(), false),
    };
    let mut name_end = 0usize;
    for (idx, ch) in body.char_indices() {
        if ch.is_ascii_whitespace() {
            break;
        }
        name_end = idx + ch.len_utf8();
    }
    let tag_name = &body[..name_end];
    let rest = body[name_end..].trim();
    if rest.is_empty() {
        return raw_tag.to_string();
    }
    let mut attrs: Vec<(String, String)> = Vec::new();
    let bytes = rest.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        let key_start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let key = &rest[key_start..i];
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < len && bytes[i] == b'=' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < len && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                let val_start = i;
                i += 1;
                while i < len && bytes[i] != q {
                    i += 1;
                }
                if i < len {
                    i += 1;
                }
                let val = &rest[val_start..i];
                attrs.push((key.to_string(), format!("{key}={val}")));
            } else {
                let val_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let val = &rest[val_start..i];
                attrs.push((key.to_string(), format!("{key}={val}")));
            }
        } else if !key.is_empty() {
            attrs.push((key.to_string(), key.to_string()));
        }
    }
    if attrs.len() <= 1 {
        return raw_tag.to_string();
    }
    attrs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let joined = attrs
        .into_iter()
        .map(|(_, full)| full)
        .collect::<Vec<_>>()
        .join(" ");
    if self_close {
        format!("<{tag_name} {joined}/>")
    } else {
        format!("<{tag_name} {joined}>")
    }
}

/// Normalizes INI / `.conf` / `.properties` files: trims whitespace around `=` and optionally
/// sorts sections and keys alphabetically for clean semantic comparison.
pub fn format_ini(text: &str, sort_keys: bool) -> Result<String, String> {
    let cleaned = text.trim_start_matches('\u{feff}');
    if cleaned.trim().is_empty() {
        return Err("Empty INI/config document".into());
    }
    let mut sections: Vec<(String, Vec<(String, String)>)> = vec![(String::new(), Vec::new())];
    let mut has_kv = false;

    for raw_line in cleaned.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
            let name = line[1..line.len() - 1].trim().to_string();
            sections.push((name, Vec::new()));
            has_kv = true;
            continue;
        }
        let split_pos = line.find('=').or_else(|| line.find(':'));
        if let Some(pos) = split_pos {
            let k = line[..pos].trim().to_string();
            let v = line[pos + 1..].trim().to_string();
            if !k.is_empty() {
                has_kv = true;
                if let Some(cur) = sections.last_mut() {
                    cur.1.push((k, v));
                }
            }
        } else if let Some(cur) = sections.last_mut() {
            cur.1.push((line.to_string(), String::new()));
        }
    }

    if !has_kv {
        return Err("No INI sections or key=value pairs detected".into());
    }

    // Merge duplicate sections in O(S) using a section-name index map.
    let mut merged: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut sec_idx: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (sec, items) in sections {
        if sec.is_empty() && items.is_empty() {
            continue;
        }
        if let Some(&idx) = sec_idx.get(&sec) {
            merged[idx].1.extend(items);
        } else {
            let idx = merged.len();
            sec_idx.insert(sec.clone(), idx);
            merged.push((sec, items));
        }
    }

    if sort_keys {
        // Keep root (empty section) first, sort named sections alphabetically using cached lowercase keys.
        let root_idx = merged.iter().position(|(n, _)| n.is_empty());
        let root = root_idx.map(|idx| merged.remove(idx));
        merged.sort_by_cached_key(|a| (a.0.to_lowercase(), a.0.clone()));
        if let Some(mut r) = root {
            r.1.sort_by_cached_key(|a| (a.0.to_lowercase(), a.0.clone()));
            merged.insert(0, r);
        }
        for (_, items) in &mut merged {
            items.sort_by_cached_key(|a| (a.0.to_lowercase(), a.0.clone()));
        }
    }

    let mut out_blocks: Vec<String> = Vec::with_capacity(merged.len());
    for (sec, items) in merged {
        let mut lines = Vec::new();
        if !sec.is_empty() {
            lines.push(format!("[{sec}]"));
        }
        for (k, v) in items {
            if v.is_empty() {
                lines.push(k);
            } else {
                lines.push(format!("{k} = {v}"));
            }
        }
        out_blocks.push(lines.join("\n"));
    }
    Ok(out_blocks.join("\n\n"))
}

/// Normalizes TOML files: groups `[table]` headers and multi-line `[...]` values cleanly,
/// optionally sorting tables and keys alphabetically for canonical comparison.
pub fn format_toml(text: &str, sort_keys: bool) -> Result<String, String> {
    let cleaned = text.trim_start_matches('\u{feff}');
    if cleaned.trim().is_empty() {
        return Err("Empty TOML document".into());
    }
    let raw_lines: Vec<String> = cleaned
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(String::from)
        .collect();

    let mut sections: Vec<(String, Vec<(String, String)>)> = vec![(String::new(), Vec::new())];
    let mut has_toml = false;
    let mut i = 0usize;

    while i < raw_lines.len() {
        let trimmed = raw_lines[i].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        // Table or array-of-tables header
        if trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.contains('=') {
            sections.push((trimmed.to_string(), Vec::new()));
            has_toml = true;
            i += 1;
            continue;
        }
        if let Some(eq) = find_unquoted_char(trimmed, '=') {
            let key = trimmed[..eq].trim().to_string();
            let mut val = trimmed[eq + 1..].trim().to_string();
            has_toml = true;
            // Accumulate multi-line brackets or triple-quoted strings cleanly.
            let mut bracket_depth = net_bracket_delta(&val);
            while bracket_depth > 0 && i + 1 < raw_lines.len() {
                i += 1;
                let next_t = raw_lines[i].trim();
                val.push('\n');
                val.push_str("  ");
                val.push_str(next_t);
                bracket_depth += net_bracket_delta(next_t);
            }
            if let Some(cur) = sections.last_mut() {
                cur.1.push((key, val));
            }
            i += 1;
            continue;
        }
        i += 1;
    }

    if !has_toml {
        return Err("Invalid TOML: no tables or key = value assignments found".into());
    }

    let mut filtered: Vec<(String, Vec<(String, String)>)> = sections
        .into_iter()
        .filter(|(h, items)| !h.is_empty() || !items.is_empty())
        .collect();

    if sort_keys {
        let has_root = filtered.first().is_some_and(|(h, _)| h.is_empty());
        let root = if has_root {
            Some(filtered.remove(0))
        } else {
            None
        };
        // Only sort regular `[table]` sections; preserve `[[array]]` relative order within same header.
        let has_array_tables = filtered.iter().any(|(h, _)| h.starts_with("[["));
        if !has_array_tables {
            filtered.sort_by(|a, b| a.0.cmp(&b.0));
        }
        if let Some(mut r) = root {
            r.1.sort_by(|a, b| a.0.cmp(&b.0));
            filtered.insert(0, r);
        }
        for (_, items) in &mut filtered {
            items.sort_by(|a, b| a.0.cmp(&b.0));
        }
    }

    let mut blocks = Vec::with_capacity(filtered.len());
    for (header, items) in filtered {
        let mut out_lines = Vec::new();
        if !header.is_empty() {
            out_lines.push(header);
        }
        for (k, v) in items {
            out_lines.push(format!("{k} = {v}"));
        }
        blocks.push(out_lines.join("\n"));
    }
    Ok(blocks.join("\n\n"))
}

fn find_unquoted_char(s: &str, target: char) -> Option<usize> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '#' {
            break;
        } else if ch == target {
            return Some(idx);
        }
    }
    None
}

fn net_bracket_delta(s: &str) -> i32 {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in s.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '#' {
            break;
        } else if ch == '[' || ch == '{' {
            depth += 1;
        } else if ch == ']' || ch == '}' {
            depth -= 1;
        }
    }
    depth
}

#[derive(Debug, Clone)]
struct YamlBlock {
    key: Option<String>,
    header: String,
    children: Vec<YamlBlock>,
    is_sequence_item: bool,
}

/// Normalizes YAML documents with canonical 2-space indentation and (when `sort_keys` is true)
/// recursive alphabetical sorting of mapping keys at every nesting depth while preserving
/// sequence (`- item`) order and multi-document (`---`) boundaries.
pub fn format_yaml(text: &str, sort_keys: bool) -> Result<String, String> {
    let cleaned = text.trim_start_matches('\u{feff}');
    if cleaned.trim().is_empty() {
        return Err("Empty YAML document".into());
    }
    let norm = cleaned.replace("\r\n", "\n").replace('\r', "\n");

    // Split multi-document YAML on standalone `---` separator lines.
    let mut docs: Vec<Vec<(usize, String)>> = vec![Vec::new()];
    let mut has_yaml_mapping = false;
    for raw_line in norm.split('\n') {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "---" || trimmed == "..." {
            if docs.last().is_some_and(|d| !d.is_empty()) {
                docs.push(Vec::new());
            }
            continue;
        }
        let indent = raw_line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .map(|c| if c == '\t' { 2 } else { 1 })
            .sum::<usize>();
        if trimmed.starts_with("- ") || trimmed == "-" || find_unquoted_char(trimmed, ':').is_some()
        {
            has_yaml_mapping = true;
        }
        docs.last_mut().unwrap().push((indent, trimmed.to_string()));
    }

    if !has_yaml_mapping {
        return Err("Invalid YAML: no mappings or sequences detected".into());
    }

    let mut rendered_docs: Vec<String> = Vec::new();
    for doc_lines in docs {
        if doc_lines.is_empty() {
            continue;
        }
        let mut cursor = 0usize;
        let base_indent = doc_lines.iter().map(|(i, _)| *i).min().unwrap_or(0);
        let mut blocks = parse_yaml_blocks(&doc_lines, &mut cursor, base_indent, 0)?;
        if sort_keys {
            sort_yaml_blocks(&mut blocks);
        }
        let mut out = Vec::new();
        render_yaml_blocks(&blocks, 0, &mut out);
        rendered_docs.push(out.join("\n"));
    }

    Ok(rendered_docs.join("\n---\n"))
}

fn parse_yaml_blocks(
    lines: &[(usize, String)],
    cursor: &mut usize,
    min_indent: usize,
    depth: usize,
) -> Result<Vec<YamlBlock>, String> {
    if depth > 64 {
        return Err("YAML nesting depth exceeds safety limit (64 levels)".into());
    }
    let mut out = Vec::new();
    while *cursor < lines.len() {
        let (indent, ref content) = lines[*cursor];
        if indent < min_indent {
            break;
        }
        // Only consume items at this level (first item sets the exact level indent if greater).
        let level_indent = if out.is_empty() { indent } else { min_indent };
        if indent > level_indent && !out.is_empty() {
            break;
        }
        let is_seq = content == "-" || content.starts_with("- ");
        let key = if is_seq {
            None
        } else {
            find_unquoted_char(content, ':').map(|pos| content[..pos].trim().to_string())
        };
        let header = content.clone();
        *cursor += 1;

        let mut children = Vec::new();
        if *cursor < lines.len() && lines[*cursor].0 > indent {
            let child_indent = lines[*cursor].0;
            children = parse_yaml_blocks(lines, cursor, child_indent, depth + 1)?;
        }
        out.push(YamlBlock {
            key,
            header,
            children,
            is_sequence_item: is_seq,
        });
    }
    Ok(out)
}

fn sort_yaml_blocks(blocks: &mut [YamlBlock]) {
    for b in blocks.iter_mut() {
        if !b.children.is_empty() {
            sort_yaml_blocks(&mut b.children);
        }
    }
    let all_mappings = !blocks.is_empty()
        && blocks
            .iter()
            .all(|b| !b.is_sequence_item && b.key.is_some());
    if all_mappings {
        blocks.sort_by(|a, b| {
            let ka = a.key.as_deref().unwrap_or("");
            let kb = b.key.as_deref().unwrap_or("");
            ka.cmp(kb).then_with(|| a.header.cmp(&b.header))
        });
    }
}

fn render_yaml_blocks(blocks: &[YamlBlock], depth: usize, out: &mut Vec<String>) {
    let prefix = "  ".repeat(depth);
    for b in blocks {
        out.push(format!("{prefix}{}", b.header));
        if !b.children.is_empty() {
            render_yaml_blocks(&b.children, depth + 1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_sorts_json_keys_recursively() {
        let input = r#"{"z":1,"a":{"d":true,"b":[3,2,{"y":"ok","x":null}]},"empty":{},"arr":[]}"#;

        let sorted = format_structured_text(input, "json", true).expect("should sort json");
        let expected_sorted = concat!(
            "{\n",
            "  \"a\": {\n",
            "    \"b\": [\n",
            "      3,\n",
            "      2,\n",
            "      {\n",
            "        \"x\": null,\n",
            "        \"y\": \"ok\"\n",
            "      }\n",
            "    ],\n",
            "    \"d\": true\n",
            "  },\n",
            "  \"arr\": [],\n",
            "  \"empty\": {},\n",
            "  \"z\": 1\n",
            "}"
        );
        assert_eq!(sorted, expected_sorted);

        let preserved = format_structured_text(input, "json", false).expect("should format json");
        let z_pos = preserved.find("\"z\"").expect("has z");
        let a_pos = preserved.find("\"a\"").expect("has a");
        assert!(z_pos < a_pos, "sort_keys=false must preserve key order");
        assert!(preserved.contains("\"empty\": {}"));
        assert!(preserved.contains("\"arr\": []"));

        assert!(format_structured_text("{bad json", "json", true).is_err());
    }

    #[test]
    fn formats_xml_cleanly_with_attributes_comments_and_cdata() {
        let raw = r#"<?xml version="1.0" encoding="UTF-8"?><config><!-- main --><rule expr="a > b">enabled</rule><empty></empty><flag/><items><item id="1">alpha</item><item id="2"><![CDATA[<raw>]]></item></items></config>"#;

        let formatted = format_structured_text(raw, "xml", false).expect("should format xml");
        let expected = concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<config>\n",
            "  <!-- main -->\n",
            "  <rule expr=\"a > b\">enabled</rule>\n",
            "  <empty></empty>\n",
            "  <flag/>\n",
            "  <items>\n",
            "    <item id=\"1\">alpha</item>\n",
            "    <item id=\"2\"><![CDATA[<raw>]]></item>\n",
            "  </items>\n",
            "</config>"
        );
        assert_eq!(formatted, expected);

        let mixed = format_structured_text("<doc><p>Hello <b>world</b>!</p></doc>", "xml", false)
            .expect("mixed xml");
        assert_eq!(mixed, "<doc>\n  <p>Hello <b>world</b>!</p>\n</doc>");

        assert!(format_structured_text("plain text without tags", "xml", false).is_err());
        assert!(format_structured_text("<root><unclosed", "xml", false).is_err());
    }

    #[test]
    fn sorts_lines_and_trims_trailing_whitespace() {
        let raw = "cherry\napple\nbanana\napple\n";
        assert_eq!(
            format_structured_text(raw, "lines-sort", false).unwrap(),
            "apple\napple\nbanana\ncherry\n"
        );
        assert_eq!(
            format_structured_text(raw, "lines-sort", true).unwrap(),
            "apple\nbanana\ncherry\n"
        );
        assert_eq!(sort_lines("b\nA\na\nB", true, true), "A\nB");
        assert_eq!(
            format_structured_text("foo   \nbar\t\t\r\nbaz  ", "trim-trailing", false).unwrap(),
            "foo\nbar\r\nbaz"
        );
        assert!(format_structured_text("hello", "unknown-kind", false).is_err());
    }

    #[test]
    fn rejects_excessive_xml_nesting_depth() {
        let deep = format!("{}x{}", "<a>".repeat(300), "</a>".repeat(300));
        let err = format_structured_text(&deep, "xml", false)
            .expect_err("must reject nesting > MAX_XML_DEPTH");
        assert!(err.contains("depth"), "unexpected error: {err}");
    }

    #[test]
    fn formats_and_sorts_yaml_toml_ini_and_xml_attrs() {
        let yaml = "z_key: 1\na_map:\n  d: true\n  b:\n    - second\n    - first\n  a: ok\n";
        let y_sorted = format_structured_text(yaml, "yaml-sort", true).unwrap();
        assert!(
            y_sorted.find("a_map:").unwrap() < y_sorted.find("z_key:").unwrap(),
            "yaml root keys must be sorted: {y_sorted}"
        );
        assert!(
            y_sorted.find("a: ok").unwrap() < y_sorted.find("d: true").unwrap(),
            "nested yaml keys must be sorted: {y_sorted}"
        );
        // Sequence order must be preserved!
        assert!(
            y_sorted.find("- second").unwrap() < y_sorted.find("- first").unwrap(),
            "yaml list order must stay intact: {y_sorted}"
        );

        let toml = "z = 1\na = 2\n\n[zebra]\nk2 = \"b\"\nk1 = \"a\"\n\n[alpha]\nport = 8080\nhost = \"localhost\"\n";
        let t_sorted = format_structured_text(toml, "toml-sort", true).unwrap();
        assert!(t_sorted.find("a = 2").unwrap() < t_sorted.find("z = 1").unwrap());
        assert!(t_sorted.find("[alpha]").unwrap() < t_sorted.find("[zebra]").unwrap());
        assert!(t_sorted.find("host =").unwrap() < t_sorted.find("port =").unwrap());

        let ini = "[db]\nport=5432\nhost=127.0.0.1\n[app]\nname=ClearDiff\ndebug=false\n";
        let i_sorted = format_structured_text(ini, "ini-sort", true).unwrap();
        assert!(i_sorted.find("[app]").unwrap() < i_sorted.find("[db]").unwrap());
        assert!(i_sorted.find("debug = false").unwrap() < i_sorted.find("name = ClearDiff").unwrap());

        let xml = r#"<root><item z="1" a="2" m="3"/></root>"#;
        let x_sorted = format_structured_text(xml, "xml-sort", true).unwrap();
        assert!(x_sorted.contains(r#"<item a="2" m="3" z="1"/>"#), "{x_sorted}");

        assert_eq!(
            format_structured_text("a\n\n  \nb\n", "remove-blank-lines", false).unwrap(),
            "a\nb\n"
        );
        assert_eq!(
            format_structured_text("1\n2\n3\n", "lines-reverse", false).unwrap(),
            "3\n2\n1\n"
        );
    }

    #[test]
    fn dedupe_lines_handles_order_case_crlf_lf_and_trailing_newlines() {
        assert_eq!(dedupe_lines("", false, true), "");
        assert_eq!(dedupe_lines("", true, false), "");

        // Preserve order, case-sensitive (LF, no trailing newline)
        assert_eq!(
            dedupe_lines("banana\napple\nbanana\nApple\ncherry\napple", false, true),
            "banana\napple\nApple\ncherry"
        );

        // Preserve order, case-insensitive (keeps first occurrence's original casing + Unicode)
        assert_eq!(
            dedupe_lines("Banana\napple\nbanana\nAPPLE\nÄpfel\näpfel\ncherry", true, true),
            "Banana\napple\nÄpfel\ncherry"
        );

        // Sorted mode, case-sensitive & case-insensitive
        assert_eq!(
            dedupe_lines("cherry\napple\nbanana\napple\n", false, false),
            "apple\nbanana\ncherry\n"
        );
        assert_eq!(dedupe_lines("b\nA\na\nB", true, false), "A\nB");

        // CRLF preservation with and without trailing CRLF
        assert_eq!(
            dedupe_lines("beta\r\nalpha\r\nbeta\r\ngamma\r\n", false, true),
            "beta\r\nalpha\r\ngamma\r\n"
        );
        assert_eq!(
            dedupe_lines("beta\r\nalpha\r\nbeta\r\ngamma", false, true),
            "beta\r\nalpha\r\ngamma"
        );
        assert_eq!(
            dedupe_lines("beta\r\nalpha\r\nbeta\r\n", false, false),
            "alpha\r\nbeta\r\n"
        );

        // Duplicate blank lines preserve trailing EOL style cleanly
        assert_eq!(dedupe_lines("\n\n\n", false, true), "\n");
        assert_eq!(dedupe_lines("\r\n\r\n", false, true), "\r\n");

        // Dispatch via format_structured_text
        assert_eq!(
            format_structured_text("b\na\nb\n", "lines-dedupe", false).unwrap(),
            "b\na\n"
        );
        assert_eq!(
            format_structured_text("b\nA\na\nB\n", "lines-dedupe-ci", true).unwrap(),
            "A\nB\n"
        );
    }

    #[test]
    fn replace_text_with_captures_expands_numbered_whole_match_escaped_dollar_and_named() {
        let input = "user: alice_01 (admin)\nuser: bob_02 (editor)\nother line";
        let res = replace_text_with_captures(
            input,
            r"user: (\w+) \((\w+)\)",
            r"[$2] $1 -> $& / $0 (cost: $$5)",
            true,
            true,
            false,
            false,
        )
        .expect("capture replace should succeed");

        assert_eq!(res.replacement_count, 2);
        assert_eq!(
            res.text,
            "[admin] alice_01 -> user: alice_01 (admin) / user: alice_01 (admin) (cost: $5)\n\
             [editor] bob_02 -> user: bob_02 (editor) / user: bob_02 (editor) (cost: $5)\n\
             other line"
        );
        assert_eq!(res.preview_samples.len(), 2);
        assert_eq!(res.preview_samples[0].0, 1);
        assert_eq!(res.preview_samples[0].1, "user: alice_01 (admin)");
        assert_eq!(
            res.preview_samples[0].2,
            "[admin] alice_01 -> user: alice_01 (admin) / user: alice_01 (admin) (cost: $5)"
        );
        assert_eq!(res.preview_samples[1].0, 2);

        // Adjacent text after `$1` without braces (`$1_suffix`) and named `${group}`
        let named = replace_text_with_captures(
            "v1=42",
            r"(?P<k>\w+)=(\d+)",
            "${k}_next=$20",
            true,
            true,
            false,
            false,
        )
        .expect("named capture replace");
        assert_eq!(named.text, "v1_next=420");
        assert_eq!(named.replacement_count, 1);
    }

    #[test]
    fn replace_text_with_captures_supports_literal_whole_word_case_multiline_and_preview_cap() {
        // Literal mode must NOT expand `$1` or `$&`
        let lit = replace_text_with_captures(
            "cost is PRICE and PRICE_TAG",
            "PRICE",
            "$100 ($&)",
            true,
            false,
            true,
            false,
        )
        .expect("literal whole-word replace");
        assert_eq!(lit.replacement_count, 1);
        assert_eq!(lit.text, "cost is $100 ($&) and PRICE_TAG");
        assert_eq!(
            lit.preview_samples,
            vec![(
                1,
                "cost is PRICE and PRICE_TAG".to_string(),
                "cost is $100 ($&) and PRICE_TAG".to_string()
            )]
        );

        // Case-insensitive + multiline anchors + CRLF preservation
        let ml = replace_text_with_captures(
            "Foo=1\r\nbar=2\r\nFOO=3\r\n",
            r"^foo=(\d+)$",
            "bar=$1",
            false,
            true,
            false,
            true,
        )
        .expect("multiline replace");
        assert_eq!(ml.replacement_count, 2);
        assert_eq!(ml.text, "bar=1\r\nbar=2\r\nbar=3\r\n");
        assert_eq!(
            ml.preview_samples,
            vec![
                (1, "Foo=1".to_string(), "bar=1".to_string()),
                (3, "FOO=3".to_string(), "bar=3".to_string()),
            ]
        );

        // Multiple matches on the same line aggregate into a single line preview sample
        let same_line = replace_text_with_captures(
            "top\nfoo and foo and foo\nbottom",
            "foo",
            "bar",
            true,
            false,
            false,
            false,
        )
        .expect("same-line replace");
        assert_eq!(same_line.replacement_count, 3);
        assert_eq!(
            same_line.preview_samples,
            vec![(
                2,
                "foo and foo and foo".to_string(),
                "bar and bar and bar".to_string()
            )]
        );

        // Preview samples capped at 20 while all 30 lines are replaced
        let many_lines = (1..=30)
            .map(|i| format!("item_{i:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        let capped = replace_text_with_captures(
            &many_lines,
            r"item_(\d+)",
            "entry#$1",
            true,
            true,
            false,
            false,
        )
        .expect("capped preview replace");
        assert_eq!(capped.replacement_count, 30);
        assert_eq!(capped.preview_samples.len(), 20);
        assert_eq!(capped.preview_samples[0], (1, "item_01".into(), "entry#01".into()));
        assert_eq!(capped.preview_samples[19], (20, "item_20".into(), "entry#20".into()));
        assert!(capped.text.ends_with("entry#30"));

        // Invalid / empty / oversized patterns fail gracefully
        assert!(replace_text_with_captures("abc", "", "x", true, true, false, false).is_err());
        assert!(replace_text_with_captures("abc", "[unclosed", "x", true, true, false, false).is_err());
        let huge = "a".repeat(MAX_REPLACE_QUERY_LEN + 1);
        assert!(replace_text_with_captures("abc", &huge, "x", true, true, false, false).is_err());
    }
}
