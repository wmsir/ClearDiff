use std::collections::BTreeMap;

/// Formats or normalizes structured/plain text for cleaner semantic diffing.
///
/// Supported `kind` values:
/// - `"json"`: pretty-prints JSON with 2-space indent; when `sort_keys` is `true`,
///   recursively sorts all JSON object keys alphabetically.
/// - `"json-sort"`: alias for `"json"` with `sort_keys = true`.
/// - `"xml"`: pretty-prints XML tags with 2-space indentation (pure Rust).
/// - `"lines-sort"`: sorts lines alphabetically (deduplicates when `sort_keys` is `true`).
/// - `"lines-sort-ci"`: sorts lines case-insensitively (deduplicates when `sort_keys` is `true`).
/// - `"lines-sort-unique"`: sorts lines alphabetically and removes duplicate lines.
/// - `"lines-sort-ci-unique"`: sorts lines case-insensitively and removes duplicate lines.
/// - `"trim-trailing"`: strips trailing whitespace on every line.
pub fn format_structured_text(text: &str, kind: &str, sort_keys: bool) -> Result<String, String> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "json" => format_json(text, sort_keys),
        "json-sort" => format_json(text, true),
        "xml" => format_xml(text),
        "lines-sort" => Ok(sort_lines(text, false, sort_keys)),
        "lines-sort-ci" => Ok(sort_lines(text, true, sort_keys)),
        "lines-sort-unique" => Ok(sort_lines(text, false, true)),
        "lines-sort-ci-unique" => Ok(sort_lines(text, true, true)),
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
        serde_json::to_string_pretty(&sorted)
            .map_err(|e| format!("Failed to serialize JSON: {e}"))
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
                let end = found_end
                    .ok_or_else(|| "Invalid XML: unclosed declaration".to_string())?;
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
                        let mut line = String::with_capacity(depth * 2 + raw.len() + close_raw.len());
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
        assert_eq!(
            sort_lines("b\nA\na\nB", true, true),
            "A\nB"
        );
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
}
