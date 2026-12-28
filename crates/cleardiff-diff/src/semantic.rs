//! Structural semantic code diff engine.
//!
//! Extracts hierarchical code symbols (functions, methods, classes, structs,
//! interfaces, traits, impl blocks, enums, rules, sections, statements) across
//! major programming, markup, stylesheet, configuration, and query languages,
//! then compares two documents structurally to classify each symbol as
//! unchanged, cosmetic-only, modified, moved, moved-and-modified, renamed,
//! added, or deleted.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Structural category of an extracted symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SemanticSymbolKind {
    Function,
    Method,
    Class,
    Struct,
    Interface,
    Trait,
    Impl,
    Enum,
    Rule,
    Section,
    Statement,
}

impl SemanticSymbolKind {
    fn tag(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::Class => "class",
            Self::Struct => "struct",
            Self::Interface => "interface",
            Self::Trait => "trait",
            Self::Impl => "impl",
            Self::Enum => "enum",
            Self::Rule => "rule",
            Self::Section => "section",
            Self::Statement => "statement",
        }
    }
}

/// Structural classification of a symbol comparison result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SemanticChangeKind {
    Unchanged,
    CosmeticOnly,
    Modified,
    Moved,
    MovedAndModified,
    Renamed,
    Added,
    Deleted,
}

/// 1-based inclusive line span inside a source document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticLineRange {
    pub start_line: usize,
    pub end_line: usize,
}

/// A structural symbol extracted from a source document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticSymbol {
    pub id: String,
    pub kind: SemanticSymbolKind,
    pub name: String,
    pub qualified_name: String,
    pub signature: String,
    pub start_line: usize,
    pub end_line: usize,
    pub body_hash: String,
    pub raw_hash: String,
    pub children: Vec<SemanticSymbol>,
}

/// A compared symbol entry in the semantic outline tree or flat list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticDiffEntry {
    pub id: String,
    pub kind: SemanticSymbolKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_name: Option<String>,
    pub qualified_name: String,
    pub signature: String,
    pub change: SemanticChangeKind,
    pub left_range: Option<SemanticLineRange>,
    pub right_range: Option<SemanticLineRange>,
    pub left_body_hash: Option<String>,
    pub right_body_hash: Option<String>,
    pub depth: usize,
    pub children: Vec<SemanticDiffEntry>,
}

/// Aggregate counts across all compared semantic symbols.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticDiffSummary {
    pub total_symbols: usize,
    pub unchanged: usize,
    pub cosmetic_only: usize,
    pub modified: usize,
    pub moved: usize,
    pub moved_and_modified: usize,
    pub renamed: usize,
    pub added: usize,
    pub deleted: usize,
    pub meaningful_changes: usize,
}

/// Complete structural semantic comparison output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticDiffResult {
    pub language: String,
    pub left_symbols: Vec<SemanticSymbol>,
    pub right_symbols: Vec<SemanticSymbol>,
    pub entries: Vec<SemanticDiffEntry>,
    pub flat_entries: Vec<SemanticDiffEntry>,
    pub summary: SemanticDiffSummary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
enum CommentStyle {
    CStyle,
    RustStyle,
    HashStyle,
    SqlStyle,
    HtmlStyle,
}

#[derive(Debug, Clone)]
struct BraceEvent {
    line: usize,
    delta: i32,
}

#[derive(Debug, Clone)]
struct ScannedFile {
    code_lines: Vec<String>,
    line_start_depths: Vec<i32>,
    brace_events: Vec<BraceEvent>,
}

/// Normalizes a language name or file extension into a canonical semantic language key.
pub fn normalize_semantic_language(language: &str) -> &'static str {
    let lower = language.trim().to_ascii_lowercase();
    let trimmed = lower.strip_prefix('.').unwrap_or(&lower);
    match trimmed {
        "typescript" | "ts" | "mts" | "cts" | "ets" => "typescript",
        "tsx" => "tsx",
        "javascript" | "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "rust" | "rs" => "rust",
        "python" | "py" | "pyw" => "python",
        "go" | "golang" => "go",
        "java" => "java",
        "csharp" | "cs" | "c#" => "csharp",
        "cpp" | "c" | "cc" | "cxx" | "c++" | "h" | "hpp" | "hh" => "cpp",
        "vue" => "vue",
        "html" | "htm" => "html",
        "css" | "scss" | "less" => "css",
        "json" | "jsonc" | "json5" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "sql" => "sql",
        _ => "generic",
    }
}

/// Extracts hierarchical structural symbols from a single source document.
pub fn extract_semantic_symbols(text: &str, language: &str) -> Vec<SemanticSymbol> {
    let lang = normalize_semantic_language(language);
    let lines = split_lines(text);
    if lines.is_empty() {
        return Vec::new();
    }

    let mut symbols = match lang {
        "typescript" | "tsx" | "javascript" | "jsx" => extract_js_ts_symbols(&lines, lang, 0, None),
        "rust" => extract_rust_symbols(&lines, 0, None),
        "python" => extract_python_symbols(&lines, 0, lines.len(), 0, None, false),
        "go" => extract_go_symbols(&lines),
        "java" | "csharp" => extract_java_csharp_symbols(&lines, lang),
        "cpp" => extract_cpp_symbols(&lines),
        "vue" | "html" => extract_vue_html_symbols(&lines, lang),
        "css" => extract_css_symbols(&lines, 0, None),
        "json" => extract_json_symbols(&lines),
        "yaml" => extract_yaml_symbols(&lines),
        "toml" => extract_toml_symbols(&lines),
        "sql" => extract_sql_symbols(&lines),
        _ => extract_generic_symbols(&lines),
    };

    assign_symbol_ids(&mut symbols, "");
    symbols
}

/// Compares two source documents structurally and classifies all semantic symbol changes.
pub fn compare_semantic(left_text: &str, right_text: &str, language: &str) -> SemanticDiffResult {
    let lang = normalize_semantic_language(language);
    let left_symbols = extract_semantic_symbols(left_text, lang);
    let right_symbols = extract_semantic_symbols(right_text, lang);
    let entries = diff_symbol_lists(&left_symbols, &right_symbols, 0);
    let mut flat_entries = Vec::new();
    flatten_entries(&entries, &mut flat_entries);
    let summary = summarize_entries(&flat_entries);

    SemanticDiffResult {
        language: lang.to_string(),
        left_symbols,
        right_symbols,
        entries,
        flat_entries,
        summary,
    }
}

fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = normalized.split('\n').map(str::to_string).collect();
    if matches!(lines.last(), Some(last) if last.is_empty()) {
        lines.pop();
    }
    lines
}

fn fnv1a_64_hex(input: &str) -> String {
    let mut hash = FNV_OFFSET_BASIS;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    format!("{hash:016x}")
}

fn comment_style_for(lang: &str) -> CommentStyle {
    match lang {
        "rust" => CommentStyle::RustStyle,
        "python" | "yaml" | "toml" => CommentStyle::HashStyle,
        "sql" => CommentStyle::SqlStyle,
        "html" | "vue" => CommentStyle::HtmlStyle,
        _ => CommentStyle::CStyle,
    }
}

fn allows_backtick_string(lang: &str) -> bool {
    matches!(lang, "typescript" | "tsx" | "javascript" | "jsx" | "go")
}

fn is_rust_char_literal(chars: &[char], idx: usize) -> Option<usize> {
    if idx + 2 >= chars.len() || chars[idx] != '\'' {
        return None;
    }
    if chars[idx + 1] == '\\' {
        if idx + 3 < chars.len() && chars[idx + 2] == 'u' && chars[idx + 3] == '{' {
            let mut j = idx + 4;
            while j < chars.len() && chars[j] != '}' && j - idx < 16 {
                j += 1;
            }
            if j + 1 < chars.len() && chars[j] == '}' && chars[j + 1] == '\'' {
                return Some(j + 1);
            }
            return None;
        }
        if idx + 3 < chars.len() && chars[idx + 3] == '\'' {
            return Some(idx + 3);
        }
        return None;
    }
    if chars[idx + 1] != '\'' && chars[idx + 1] != '\n' && chars[idx + 2] == '\'' {
        return Some(idx + 2);
    }
    None
}

fn strip_comments_preserve_lines(text: &str, lang: &str) -> String {
    let style = comment_style_for(lang);
    let backtick = allows_backtick_string(lang);
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;

    while i < len {
        let ch = chars[i];
        match style {
            CommentStyle::CStyle | CommentStyle::RustStyle => {
                if ch == '/' && i + 1 < len && chars[i + 1] == '/' {
                    i += 2;
                    while i < len && chars[i] != '\n' {
                        i += 1;
                    }
                    continue;
                }
                if ch == '/' && i + 1 < len && chars[i + 1] == '*' {
                    let mut depth = 1usize;
                    i += 2;
                    while i < len && depth > 0 {
                        if chars[i] == '\n' {
                            out.push('\n');
                            i += 1;
                        } else if style == CommentStyle::RustStyle
                            && chars[i] == '/'
                            && i + 1 < len
                            && chars[i + 1] == '*'
                        {
                            depth += 1;
                            i += 2;
                        } else if chars[i] == '*' && i + 1 < len && chars[i + 1] == '/' {
                            depth -= 1;
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                    out.push(' ');
                    continue;
                }
                if ch == '"' || (backtick && ch == '`') {
                    let quote = ch;
                    out.push(ch);
                    i += 1;
                    while i < len {
                        let c = chars[i];
                        out.push(c);
                        i += 1;
                        if c == '\\' && quote != '`' && i < len {
                            out.push(chars[i]);
                            i += 1;
                        } else if c == quote {
                            break;
                        }
                    }
                    continue;
                }
                if ch == '\'' {
                    if style == CommentStyle::RustStyle {
                        if let Some(end_idx) = is_rust_char_literal(&chars, i) {
                            for c in &chars[i..=end_idx] {
                                out.push(*c);
                            }
                            i = end_idx + 1;
                            continue;
                        }
                        out.push(ch);
                        i += 1;
                        continue;
                    }
                    out.push(ch);
                    i += 1;
                    while i < len {
                        let c = chars[i];
                        out.push(c);
                        i += 1;
                        if c == '\\' && i < len {
                            out.push(chars[i]);
                            i += 1;
                        } else if c == '\'' || c == '\n' {
                            break;
                        }
                    }
                    continue;
                }
                out.push(ch);
                i += 1;
            }
            CommentStyle::HashStyle => {
                if (ch == '"' || ch == '\'')
                    && i + 2 < len
                    && chars[i + 1] == ch
                    && chars[i + 2] == ch
                {
                    let q = ch;
                    out.push(q);
                    out.push(q);
                    out.push(q);
                    i += 3;
                    while i < len {
                        if chars[i] == '\\' && i + 1 < len {
                            out.push(chars[i]);
                            out.push(chars[i + 1]);
                            i += 2;
                        } else if chars[i] == q
                            && i + 2 < len
                            && chars[i + 1] == q
                            && chars[i + 2] == q
                        {
                            out.push(q);
                            out.push(q);
                            out.push(q);
                            i += 3;
                            break;
                        } else {
                            out.push(chars[i]);
                            i += 1;
                        }
                    }
                    continue;
                }
                if ch == '"' || ch == '\'' {
                    let quote = ch;
                    out.push(ch);
                    i += 1;
                    while i < len {
                        let c = chars[i];
                        out.push(c);
                        i += 1;
                        if c == '\\' && i < len {
                            out.push(chars[i]);
                            i += 1;
                        } else if c == quote || c == '\n' {
                            break;
                        }
                    }
                    continue;
                }
                if ch == '#' {
                    while i < len && chars[i] != '\n' {
                        i += 1;
                    }
                    continue;
                }
                out.push(ch);
                i += 1;
            }
            CommentStyle::SqlStyle => {
                if ch == '-' && i + 1 < len && chars[i + 1] == '-' {
                    i += 2;
                    while i < len && chars[i] != '\n' {
                        i += 1;
                    }
                    continue;
                }
                if ch == '/' && i + 1 < len && chars[i + 1] == '*' {
                    i += 2;
                    while i < len {
                        if chars[i] == '\n' {
                            out.push('\n');
                            i += 1;
                        } else if chars[i] == '*' && i + 1 < len && chars[i + 1] == '/' {
                            i += 2;
                            break;
                        } else {
                            i += 1;
                        }
                    }
                    out.push(' ');
                    continue;
                }
                if ch == '\'' || ch == '"' {
                    let quote = ch;
                    out.push(ch);
                    i += 1;
                    while i < len {
                        let c = chars[i];
                        out.push(c);
                        i += 1;
                        if c == quote {
                            if i < len && chars[i] == quote {
                                out.push(chars[i]);
                                i += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    continue;
                }
                out.push(ch);
                i += 1;
            }
            CommentStyle::HtmlStyle => {
                if ch == '<'
                    && i + 3 < len
                    && chars[i + 1] == '!'
                    && chars[i + 2] == '-'
                    && chars[i + 3] == '-'
                {
                    i += 4;
                    while i < len {
                        if chars[i] == '\n' {
                            out.push('\n');
                            i += 1;
                        } else if chars[i] == '-'
                            && i + 2 < len
                            && chars[i + 1] == '-'
                            && chars[i + 2] == '>'
                        {
                            i += 3;
                            break;
                        } else {
                            i += 1;
                        }
                    }
                    out.push(' ');
                    continue;
                }
                if ch == '"' || ch == '\'' {
                    let quote = ch;
                    out.push(ch);
                    i += 1;
                    while i < len {
                        let c = chars[i];
                        out.push(c);
                        i += 1;
                        if c == quote || c == '\n' {
                            break;
                        }
                    }
                    continue;
                }
                out.push(ch);
                i += 1;
            }
        }
    }

    out
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

fn lex_canonical_tokens(stripped: &str, lang: &str) -> Vec<String> {
    let chars: Vec<char> = stripped.chars().collect();
    let len = chars.len();
    let style = comment_style_for(lang);
    let backtick = allows_backtick_string(lang);
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < len {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if style == CommentStyle::HashStyle
            && (ch == '"' || ch == '\'')
            && i + 2 < len
            && chars[i + 1] == ch
            && chars[i + 2] == ch
        {
            let q = ch;
            let mut lit = String::new();
            lit.push(q);
            lit.push(q);
            lit.push(q);
            i += 3;
            while i < len {
                if chars[i] == '\\' && i + 1 < len {
                    lit.push(chars[i]);
                    lit.push(chars[i + 1]);
                    i += 2;
                } else if chars[i] == q && i + 2 < len && chars[i + 1] == q && chars[i + 2] == q {
                    lit.push(q);
                    lit.push(q);
                    lit.push(q);
                    i += 3;
                    break;
                } else {
                    lit.push(chars[i]);
                    i += 1;
                }
            }
            tokens.push(lit);
            continue;
        }
        if ch == '"' || (backtick && ch == '`') {
            let quote = ch;
            let mut lit = String::new();
            lit.push(ch);
            i += 1;
            while i < len {
                let c = chars[i];
                lit.push(c);
                i += 1;
                if c == '\\' && quote != '`' && i < len {
                    lit.push(chars[i]);
                    i += 1;
                } else if c == quote {
                    break;
                }
            }
            tokens.push(lit);
            continue;
        }
        if ch == '\'' {
            if style == CommentStyle::RustStyle {
                if let Some(end_idx) = is_rust_char_literal(&chars, i) {
                    let lit: String = chars[i..=end_idx].iter().collect();
                    tokens.push(lit);
                    i = end_idx + 1;
                    continue;
                }
                tokens.push("'".to_string());
                i += 1;
                continue;
            }
            let mut lit = String::new();
            lit.push(ch);
            i += 1;
            while i < len {
                let c = chars[i];
                lit.push(c);
                i += 1;
                let is_escaped_next = (style == CommentStyle::SqlStyle
                    && c == '\''
                    && i < len
                    && chars[i] == '\'')
                    || (style != CommentStyle::SqlStyle && c == '\\' && i < len);
                if is_escaped_next {
                    lit.push(chars[i]);
                    i += 1;
                } else if c == '\'' || c == '\n' {
                    break;
                }
            }
            tokens.push(lit);
            continue;
        }
        if is_word_char(ch) {
            let start = i;
            i += 1;
            while i < len && is_word_char(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            tokens.push(word);
            continue;
        }
        tokens.push(ch.to_string());
        i += 1;
    }

    tokens
}

fn measure_indent(line: &str) -> usize {
    let mut indent = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => indent += 1,
            '\t' => indent += 4,
            _ => break,
        }
    }
    indent
}

fn normalize_symbol_header_tokens(
    tokens: &mut Vec<String>,
    symbol_name: &str,
    lang: &str,
    kind: SemanticSymbolKind,
) {
    if symbol_name.is_empty() || tokens.is_empty() {
        return;
    }
    if lang == "css" && kind == SemanticSymbolKind::Rule && !symbol_name.starts_with('@') {
        if let Some(brace_pos) = tokens.iter().position(|tok| tok == "{") {
            tokens.splice(0..brace_pos, std::iter::once("$SYM".to_string()));
        }
        return;
    }

    let leaf_name = symbol_name
        .rsplit(['.', ':', ' '])
        .next()
        .unwrap_or(symbol_name);

    let mut limit = tokens.len();
    for (idx, tok) in tokens.iter().enumerate() {
        if tok == "{" || tok == ";" {
            limit = idx;
            break;
        }
    }
    let quoted_name = format!("\"{leaf_name}\"");
    for tok in &mut tokens[..limit] {
        if tok == symbol_name || tok == leaf_name || tok == &quoted_name {
            *tok = "$SYM".to_string();
            break;
        }
    }
}

fn compute_hashes(
    lines: &[String],
    start_idx: usize,
    end_idx: usize,
    symbol_name: &str,
    lang: &str,
    kind: SemanticSymbolKind,
) -> (String, String) {
    let raw_slice = lines[start_idx..=end_idx].join("\n");
    let raw_hash = fnv1a_64_hex(&raw_slice);
    let stripped = strip_comments_preserve_lines(&raw_slice, lang);

    if lang == "python" {
        let stripped_lines = split_lines(&stripped);
        let mut all_tokens: Vec<String> = Vec::new();
        let mut indent_stack: Vec<usize> = Vec::new();
        let mut header_done = false;
        for sline in &stripped_lines {
            if sline.trim().is_empty() {
                continue;
            }
            let indent = measure_indent(sline);
            let mut line_tokens = lex_canonical_tokens(sline, lang);
            if line_tokens.is_empty() {
                continue;
            }
            if !header_done {
                normalize_symbol_header_tokens(&mut line_tokens, symbol_name, lang, kind);
                indent_stack.push(indent);
                header_done = true;
            } else {
                let top = *indent_stack.last().unwrap_or(&0);
                if indent > top {
                    indent_stack.push(indent);
                    all_tokens.push("$INDENT".to_string());
                } else {
                    while indent_stack.len() > 1 && indent < *indent_stack.last().unwrap_or(&0) {
                        indent_stack.pop();
                        all_tokens.push("$DEDENT".to_string());
                    }
                }
            }
            all_tokens.extend(line_tokens);
        }
        while indent_stack.len() > 1 {
            indent_stack.pop();
            all_tokens.push("$DEDENT".to_string());
        }
        let body_hash = fnv1a_64_hex(&all_tokens.join("\x1f"));
        return (body_hash, raw_hash);
    }

    let mut tokens = lex_canonical_tokens(&stripped, lang);
    normalize_symbol_header_tokens(&mut tokens, symbol_name, lang, kind);
    let body_hash = fnv1a_64_hex(&tokens.join("\x1f"));
    (body_hash, raw_hash)
}

fn clean_signature(line: &str) -> String {
    let trimmed = line.trim();
    let without_brace = trimmed.trim_end_matches('{').trim();
    let mut out = String::with_capacity(without_brace.len());
    let mut prev_ws = false;
    for ch in without_brace.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

fn scan_brace_file(lines: &[String], lang: &str) -> ScannedFile {
    let style = comment_style_for(lang);
    let backtick = allows_backtick_string(lang);
    let mut code_lines = Vec::with_capacity(lines.len());
    let mut line_start_depths = Vec::with_capacity(lines.len());
    let mut brace_events = Vec::new();
    let mut block_comment_depth = 0usize;
    let mut in_backtick = false;
    let mut depth = 0i32;

    for (line_idx, line) in lines.iter().enumerate() {
        line_start_depths.push(depth);
        let chars: Vec<char> = line.chars().collect();
        let len = chars.len();
        let mut code = String::with_capacity(line.len());
        let mut i = 0;

        while i < len {
            let ch = chars[i];
            if block_comment_depth > 0 {
                if style == CommentStyle::RustStyle
                    && ch == '/'
                    && i + 1 < len
                    && chars[i + 1] == '*'
                {
                    block_comment_depth += 1;
                    i += 2;
                } else if ch == '*' && i + 1 < len && chars[i + 1] == '/' {
                    block_comment_depth -= 1;
                    i += 2;
                    code.push(' ');
                } else {
                    i += 1;
                }
                continue;
            }
            if in_backtick {
                if ch == '\\' && i + 1 < len {
                    i += 2;
                } else if ch == '`' {
                    in_backtick = false;
                    code.push('`');
                    i += 1;
                } else {
                    i += 1;
                }
                continue;
            }
            if ch == '/' && i + 1 < len && chars[i + 1] == '/' {
                break;
            }
            if ch == '/' && i + 1 < len && chars[i + 1] == '*' {
                block_comment_depth = 1;
                i += 2;
                continue;
            }
            if backtick && ch == '`' {
                in_backtick = true;
                code.push('`');
                i += 1;
                continue;
            }
            if ch == '"' {
                code.push('"');
                i += 1;
                while i < len {
                    let c = chars[i];
                    i += 1;
                    if c == '\\' && i < len {
                        i += 1;
                    } else if c == '"' {
                        code.push('"');
                        break;
                    }
                }
                continue;
            }
            if ch == '\'' {
                if style == CommentStyle::RustStyle {
                    if let Some(end_idx) = is_rust_char_literal(&chars, i) {
                        code.push_str("''");
                        i = end_idx + 1;
                        continue;
                    }
                    code.push('\'');
                    i += 1;
                    continue;
                }
                code.push('\'');
                i += 1;
                while i < len {
                    let c = chars[i];
                    i += 1;
                    if c == '\\' && i < len {
                        i += 1;
                    } else if c == '\'' {
                        code.push('\'');
                        break;
                    }
                }
                continue;
            }
            if ch == '{' {
                depth += 1;
                brace_events.push(BraceEvent {
                    line: line_idx,
                    delta: 1,
                });
            } else if ch == '}' {
                depth -= 1;
                brace_events.push(BraceEvent {
                    line: line_idx,
                    delta: -1,
                });
            }
            code.push(ch);
            i += 1;
        }
        code_lines.push(code);
    }

    ScannedFile {
        code_lines,
        line_start_depths,
        brace_events,
    }
}

fn find_brace_block_end(scanned: &ScannedFile, start_line: usize, limit_line: usize) -> Option<(usize, usize)> {
    let mut open_line = None;
    let mut open_event_idx = None;

    for (idx, ev) in scanned.brace_events.iter().enumerate() {
        if ev.line < start_line {
            continue;
        }
        if ev.line > limit_line {
            break;
        }
        if ev.delta == 1 {
            // Check no top-level semicolon terminates the declaration before the opening brace.
            let mut has_semi_before = false;
            for (l, code) in scanned
                .code_lines
                .iter()
                .enumerate()
                .take(ev.line + 1)
                .skip(start_line)
            {
                let segment = if l == ev.line {
                    code.split('{').next().unwrap_or("")
                } else {
                    code.as_str()
                };
                if segment.contains(';') {
                    has_semi_before = true;
                    break;
                }
            }
            if has_semi_before {
                return None;
            }
            open_line = Some(ev.line);
            open_event_idx = Some(idx);
            break;
        }
    }

    let (open_l, ev_start) = (open_line?, open_event_idx?);
    let mut depth = 0i32;
    for ev in &scanned.brace_events[ev_start..] {
        if ev.line > limit_line {
            break;
        }
        depth += ev.delta;
        if depth == 0 {
            return Some((open_l, ev.line));
        }
    }
    Some((open_l, limit_line))
}

fn find_statement_end(scanned: &ScannedFile, start_line: usize, limit_line: usize) -> usize {
    let base_depth = scanned.line_start_depths[start_line];
    let mut paren_depth = 0i32;
    let mut brace_depth = base_depth;
    for (idx, code) in scanned
        .code_lines
        .iter()
        .enumerate()
        .take(limit_line + 1)
        .skip(start_line)
    {
        for ch in code.chars() {
            match ch {
                '(' => paren_depth += 1,
                ')' => paren_depth = (paren_depth - 1).max(0),
                '{' => brace_depth += 1,
                '}' => brace_depth -= 1,
                ';' if paren_depth == 0 && brace_depth <= base_depth => return idx,
                _ => {}
            }
        }
    }
    start_line
}

fn first_ident_in(s: &str) -> Option<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_alphabetic() || ch == '_' || ch == '$' {
            let start = i;
            i += 1;
            while i < chars.len() && is_word_char(chars[i]) {
                i += 1;
            }
            return Some(chars[start..i].iter().collect());
        }
        i += 1;
    }
    None
}

fn strip_leading_keywords<'a>(mut s: &'a str, keywords: &[&str]) -> &'a str {
    loop {
        s = s.trim_start();
        let mut matched = false;
        for kw in keywords {
            if let Some(rest) = s.strip_prefix(kw) {
                let boundary = match rest.chars().next() {
                    Some(c) => !is_word_char(c),
                    None => true,
                };
                if boundary {
                    s = rest;
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            break;
        }
    }
    s.trim_start()
}

fn strip_rust_visibility(mut s: &str) -> &str {
    s = s.trim_start();
    if let Some(rest) = s.strip_prefix("pub") {
        let rest_trimmed = rest.trim_start();
        if let Some(after_paren) = rest_trimmed.strip_prefix('(') {
            if let Some(close) = after_paren.find(')') {
                return after_paren[close + 1..].trim_start();
            }
        }
        if matches!(rest.chars().next(), Some(c) if c.is_whitespace()) {
            return rest.trim_start();
        }
    }
    s
}

fn strip_rust_extern(s: &str) -> &str {
    let s = s.trim_start();
    if let Some(rest) = s.strip_prefix("extern") {
        let boundary = match rest.chars().next() {
            Some(c) => !is_word_char(c),
            None => true,
        };
        if boundary {
            let rest = rest.trim_start();
            if let Some(after_q) = rest.strip_prefix('"') {
                if let Some(close) = after_q.find('"') {
                    return after_q[close + 1..].trim_start();
                }
            }
            return rest;
        }
    }
    s
}

fn is_control_keyword(name: &str) -> bool {
    matches!(
        name,
        "if" | "else"
            | "for"
            | "foreach"
            | "while"
            | "do"
            | "switch"
            | "case"
            | "catch"
            | "try"
            | "finally"
            | "return"
            | "throw"
            | "new"
            | "delete"
            | "typeof"
            | "sizeof"
            | "lock"
            | "using"
            | "match"
            | "loop"
            | "yield"
            | "await"
            | "with"
    )
}

struct SymbolBuild<'a> {
    lines: &'a [String],
    start_idx: usize,
    end_idx: usize,
    line_offset: usize,
    kind: SemanticSymbolKind,
    name: String,
    parent_qual: Option<&'a str>,
    lang: &'a str,
    children: Vec<SemanticSymbol>,
}

fn make_symbol(spec: SymbolBuild<'_>) -> SemanticSymbol {
    let qualified_name = match spec.parent_qual {
        Some(p) if !p.is_empty() => format!("{p}.{}", spec.name),
        _ => spec.name.clone(),
    };
    let signature = clean_signature(&spec.lines[spec.start_idx]);
    let (body_hash, raw_hash) = compute_hashes(
        spec.lines,
        spec.start_idx,
        spec.end_idx,
        &spec.name,
        spec.lang,
        spec.kind,
    );
    SemanticSymbol {
        id: String::new(),
        kind: spec.kind,
        name: spec.name,
        qualified_name,
        signature,
        start_line: spec.start_idx + 1 + spec.line_offset,
        end_line: spec.end_idx + 1 + spec.line_offset,
        body_hash,
        raw_hash,
        children: spec.children,
    }
}

fn extract_js_ts_symbols(
    lines: &[String],
    lang: &str,
    line_offset: usize,
    parent_qual: Option<&str>,
) -> Vec<SemanticSymbol> {
    let scanned = scan_brace_file(lines, lang);
    extract_js_ts_range(
        lines,
        &scanned,
        lang,
        0,
        lines.len().saturating_sub(1),
        0,
        line_offset,
        parent_qual,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn extract_js_ts_range(
    lines: &[String],
    scanned: &ScannedFile,
    lang: &str,
    start_line: usize,
    end_line: usize,
    target_depth: i32,
    line_offset: usize,
    parent_qual: Option<&str>,
    inside_class: bool,
) -> Vec<SemanticSymbol> {
    let mut out = Vec::new();
    if start_line > end_line || start_line >= lines.len() {
        return out;
    }
    let modifiers = [
        "export",
        "default",
        "declare",
        "abstract",
        "async",
        "public",
        "private",
        "protected",
        "static",
        "readonly",
        "override",
        "const",
    ];
    let mut i = start_line;
    while i <= end_line {
        if scanned.line_start_depths[i] != target_depth {
            i += 1;
            continue;
        }
        let code = scanned.code_lines[i].trim();
        if code.is_empty() || code.starts_with('}') || code.starts_with('@') {
            i += 1;
            continue;
        }
        let stripped = strip_leading_keywords(code, &modifiers);

        if let Some(rest) = strip_keyword(stripped, "class") {
            if let Some(name) = first_ident_in(rest) {
                if let Some((open_l, close_l)) = find_brace_block_end(scanned, i, end_line) {
                    let qual = join_qual(parent_qual, &name);
                    let children = if close_l > open_l + 1 {
                        extract_js_ts_range(
                            lines,
                            scanned,
                            lang,
                            open_l + 1,
                            close_l - 1,
                            target_depth + 1,
                            line_offset,
                            Some(&qual),
                            true,
                        )
                    } else {
                        Vec::new()
                    };
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: close_l,
                        line_offset,
                        kind: SemanticSymbolKind::Class,
                        name,
                        parent_qual,
                        lang,
                        children,
                    }));
                    i = close_l + 1;
                    continue;
                }
            }
        }

        if let Some(rest) = strip_keyword(stripped, "interface") {
            if let Some(name) = first_ident_in(rest) {
                if let Some((_, close_l)) = find_brace_block_end(scanned, i, end_line) {
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: close_l,
                        line_offset,
                        kind: SemanticSymbolKind::Interface,
                        name,
                        parent_qual,
                        lang,
                        children: Vec::new(),
                    }));
                    i = close_l + 1;
                    continue;
                }
            }
        }

        if let Some(rest) = strip_keyword(stripped, "enum") {
            if let Some(name) = first_ident_in(rest) {
                if let Some((_, close_l)) = find_brace_block_end(scanned, i, end_line) {
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: close_l,
                        line_offset,
                        kind: SemanticSymbolKind::Enum,
                        name,
                        parent_qual,
                        lang,
                        children: Vec::new(),
                    }));
                    i = close_l + 1;
                    continue;
                }
            }
        }

        if let Some(rest) = strip_keyword(stripped, "function") {
            let rest = rest.trim_start().trim_start_matches('*').trim_start();
            let name = first_ident_in(rest).unwrap_or_else(|| "default".to_string());
            if let Some((_, close_l)) = find_brace_block_end(scanned, i, end_line) {
                out.push(make_symbol(SymbolBuild {
                    lines,
                    start_idx: i,
                    end_idx: close_l,
                    line_offset,
                    kind: if inside_class {
                        SemanticSymbolKind::Method
                    } else {
                        SemanticSymbolKind::Function
                    },
                    name,
                    parent_qual,
                    lang,
                    children: Vec::new(),
                }));
                i = close_l + 1;
                continue;
            }
        }

        if !inside_class {
            if let Some(rest) = strip_keyword(stripped, "type") {
                if let Some(name) = first_ident_in(rest) {
                    if code.contains('=') {
                        let close_l = find_brace_block_end(scanned, i, end_line)
                            .map(|(_, c)| c)
                            .unwrap_or_else(|| find_statement_end(scanned, i, end_line));
                        out.push(make_symbol(SymbolBuild {
                            lines,
                            start_idx: i,
                            end_idx: close_l,
                            line_offset,
                            kind: SemanticSymbolKind::Statement,
                            name,
                            parent_qual,
                            lang,
                            children: Vec::new(),
                        }));
                        i = close_l + 1;
                        continue;
                    }
                }
            }

            // Arrow function or function expression: [export] const|let|var name = ... => { ... }
            let decl_stripped = strip_leading_keywords(code, &["export", "default"]);
            if let Some(after_var) = strip_keyword(decl_stripped, "const")
                .or_else(|| strip_keyword(decl_stripped, "let"))
                .or_else(|| strip_keyword(decl_stripped, "var"))
            {
                if let Some(name) = first_ident_in(after_var) {
                    let lookahead_end = (i + 3).min(end_line);
                    let header_window = scanned.code_lines[i..=lookahead_end].join(" ");
                    let is_fn_expr = header_window.contains("=>")
                        || header_window.contains("= function")
                        || header_window.contains("= async function");
                    if is_fn_expr {
                        let wants_brace_body = if let Some((_, after_arrow)) =
                            header_window.split_once("=>")
                        {
                            after_arrow.trim_start().starts_with('{')
                        } else {
                            true
                        };
                        let close_l = if wants_brace_body {
                            find_brace_block_end(scanned, i, end_line)
                                .map(|(_, c)| c)
                                .unwrap_or_else(|| find_statement_end(scanned, i, end_line))
                        } else {
                            find_statement_end(scanned, i, end_line)
                        };
                        out.push(make_symbol(SymbolBuild {
                            lines,
                            start_idx: i,
                            end_idx: close_l,
                            line_offset,
                            kind: SemanticSymbolKind::Function,
                            name,
                            parent_qual,
                            lang,
                            children: Vec::new(),
                        }));
                        i = close_l + 1;
                        continue;
                    }
                }
            }
        } else {
            // Class member method: [modifiers] [get|set] name(...) { ... }
            let member_stripped = strip_leading_keywords(
                code,
                &[
                    "public",
                    "private",
                    "protected",
                    "static",
                    "async",
                    "override",
                    "readonly",
                    "abstract",
                    "get",
                    "set",
                ],
            );
            let member_stripped = member_stripped.trim_start_matches('*').trim_start();
            if let Some(name) = extract_method_name_before_paren(member_stripped) {
                if !is_control_keyword(&name) {
                    if let Some((_, close_l)) = find_brace_block_end(scanned, i, end_line) {
                        out.push(make_symbol(SymbolBuild {
                            lines,
                            start_idx: i,
                            end_idx: close_l,
                            line_offset,
                            kind: SemanticSymbolKind::Method,
                            name,
                            parent_qual,
                            lang,
                            children: Vec::new(),
                        }));
                        i = close_l + 1;
                        continue;
                    }
                }
            }
        }

        i += 1;
    }
    out
}

fn extract_method_name_before_paren(s: &str) -> Option<String> {
    let paren = s.find('(')?;
    let before = s[..paren].trim();
    // Strip optional generic params `foo<T>`
    let before_gen = before.split('<').next().unwrap_or(before).trim();
    if before_gen.is_empty() || before_gen.contains('=') || before_gen.contains(' ') {
        return None;
    }
    let name = before_gen.trim_start_matches('#');
    if !name.is_empty() && name.chars().all(is_word_char) {
        Some(before_gen.to_string())
    } else {
        None
    }
}

fn strip_keyword<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(kw)?;
    let boundary = match rest.chars().next() {
        Some(c) => !is_word_char(c),
        None => true,
    };
    if boundary {
        Some(rest.trim_start())
    } else {
        None
    }
}

fn join_qual(parent: Option<&str>, name: &str) -> String {
    match parent {
        Some(p) if !p.is_empty() => format!("{p}.{name}"),
        _ => name.to_string(),
    }
}

fn extract_rust_symbols(
    lines: &[String],
    line_offset: usize,
    parent_qual: Option<&str>,
) -> Vec<SemanticSymbol> {
    let scanned = scan_brace_file(lines, "rust");
    extract_rust_range(
        lines,
        &scanned,
        0,
        lines.len().saturating_sub(1),
        0,
        line_offset,
        parent_qual,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn extract_rust_range(
    lines: &[String],
    scanned: &ScannedFile,
    start_line: usize,
    end_line: usize,
    target_depth: i32,
    line_offset: usize,
    parent_qual: Option<&str>,
    inside_container: bool,
) -> Vec<SemanticSymbol> {
    let mut out = Vec::new();
    if start_line > end_line || start_line >= lines.len() {
        return out;
    }
    let mut i = start_line;
    while i <= end_line {
        if scanned.line_start_depths[i] != target_depth {
            i += 1;
            continue;
        }
        let code = scanned.code_lines[i].trim();
        if code.is_empty() || code.starts_with('#') || code.starts_with('}') {
            i += 1;
            continue;
        }
        let s = strip_rust_visibility(code);
        let s = strip_leading_keywords(s, &["default", "async", "unsafe", "const"]);
        let s = strip_rust_extern(s);

        if let Some(rest) = strip_keyword(s, "fn") {
            if let Some(name) = first_ident_in(rest) {
                let close_l = find_brace_block_end(scanned, i, end_line)
                    .map(|(_, c)| c)
                    .unwrap_or_else(|| find_statement_end(scanned, i, end_line));
                out.push(make_symbol(SymbolBuild {
                    lines,
                    start_idx: i,
                    end_idx: close_l,
                    line_offset,
                    kind: if inside_container {
                        SemanticSymbolKind::Method
                    } else {
                        SemanticSymbolKind::Function
                    },
                    name,
                    parent_qual,
                    lang: "rust",
                    children: Vec::new(),
                }));
                i = close_l + 1;
                continue;
            }
        }

        if let Some(rest) = strip_keyword(s, "struct") {
            if let Some(name) = first_ident_in(rest) {
                let close_l = find_brace_block_end(scanned, i, end_line)
                    .map(|(_, c)| c)
                    .unwrap_or_else(|| find_statement_end(scanned, i, end_line));
                out.push(make_symbol(SymbolBuild {
                    lines,
                    start_idx: i,
                    end_idx: close_l,
                    line_offset,
                    kind: SemanticSymbolKind::Struct,
                    name,
                    parent_qual,
                    lang: "rust",
                    children: Vec::new(),
                }));
                i = close_l + 1;
                continue;
            }
        }

        if let Some(rest) = strip_keyword(s, "enum") {
            if let Some(name) = first_ident_in(rest) {
                if let Some((_, close_l)) = find_brace_block_end(scanned, i, end_line) {
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: close_l,
                        line_offset,
                        kind: SemanticSymbolKind::Enum,
                        name,
                        parent_qual,
                        lang: "rust",
                        children: Vec::new(),
                    }));
                    i = close_l + 1;
                    continue;
                }
            }
        }

        if let Some(rest) = strip_keyword(s, "trait") {
            if let Some(name) = first_ident_in(rest) {
                if let Some((open_l, close_l)) = find_brace_block_end(scanned, i, end_line) {
                    let qual = join_qual(parent_qual, &name);
                    let children = if close_l > open_l + 1 {
                        extract_rust_range(
                            lines,
                            scanned,
                            open_l + 1,
                            close_l - 1,
                            target_depth + 1,
                            line_offset,
                            Some(&qual),
                            true,
                        )
                    } else {
                        Vec::new()
                    };
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: close_l,
                        line_offset,
                        kind: SemanticSymbolKind::Trait,
                        name,
                        parent_qual,
                        lang: "rust",
                        children,
                    }));
                    i = close_l + 1;
                    continue;
                }
            }
        }

        if let Some(rest) = strip_keyword(s, "impl") {
            if let Some((open_l, close_l)) = find_brace_block_end(scanned, i, end_line) {
                let name = parse_rust_impl_target(rest);
                let qual = join_qual(parent_qual, &name);
                let children = if close_l > open_l + 1 {
                    extract_rust_range(
                        lines,
                        scanned,
                        open_l + 1,
                        close_l - 1,
                        target_depth + 1,
                        line_offset,
                        Some(&qual),
                        true,
                    )
                } else {
                    Vec::new()
                };
                out.push(make_symbol(SymbolBuild {
                    lines,
                    start_idx: i,
                    end_idx: close_l,
                    line_offset,
                    kind: SemanticSymbolKind::Impl,
                    name,
                    parent_qual,
                    lang: "rust",
                    children,
                }));
                i = close_l + 1;
                continue;
            }
        }

        if let Some(rest) = strip_keyword(s, "mod") {
            if let Some(name) = first_ident_in(rest) {
                if let Some((open_l, close_l)) = find_brace_block_end(scanned, i, end_line) {
                    let qual = join_qual(parent_qual, &name);
                    let children = if close_l > open_l + 1 {
                        extract_rust_range(
                            lines,
                            scanned,
                            open_l + 1,
                            close_l - 1,
                            target_depth + 1,
                            line_offset,
                            Some(&qual),
                            false,
                        )
                    } else {
                        Vec::new()
                    };
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: close_l,
                        line_offset,
                        kind: SemanticSymbolKind::Section,
                        name,
                        parent_qual,
                        lang: "rust",
                        children,
                    }));
                    i = close_l + 1;
                    continue;
                }
            }
        }

        if !inside_container {
            let after_vis = strip_rust_visibility(code);
            if let Some(rest) = strip_keyword(after_vis, "const")
                .or_else(|| strip_keyword(after_vis, "static"))
                .or_else(|| strip_keyword(after_vis, "type"))
            {
                if let Some(name) = first_ident_in(rest) {
                    let close_l = find_statement_end(scanned, i, end_line);
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: close_l,
                        line_offset,
                        kind: SemanticSymbolKind::Statement,
                        name,
                        parent_qual,
                        lang: "rust",
                        children: Vec::new(),
                    }));
                    i = close_l + 1;
                    continue;
                }
            }
        }

        i += 1;
    }
    out
}

fn parse_rust_impl_target(rest: &str) -> String {
    let mut s = rest.trim();
    if s.starts_with('<') {
        let mut angle = 0usize;
        for (byte_idx, ch) in s.char_indices() {
            if ch == '<' {
                angle += 1;
            } else if ch == '>' {
                angle = angle.saturating_sub(1);
                if angle == 0 {
                    s = s[byte_idx + 1..].trim();
                    break;
                }
            }
        }
    }
    let before_brace = s.split('{').next().unwrap_or(s);
    let before_where = before_brace.split(" where ").next().unwrap_or(before_brace);
    let cleaned = clean_signature(before_where);
    if cleaned.is_empty() {
        "impl".to_string()
    } else {
        cleaned
    }
}

fn extract_python_symbols(
    lines: &[String],
    start_line: usize,
    end_excl: usize,
    min_indent: usize,
    parent_qual: Option<&str>,
    inside_class: bool,
) -> Vec<SemanticSymbol> {
    let mut out = Vec::new();
    let mut in_triple: Option<char> = None;
    let mut i = start_line;

    while i < end_excl {
        let line = &lines[i];
        if let Some(q) = in_triple {
            if line_toggles_triple(line, q) {
                in_triple = None;
            }
            i += 1;
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        if let Some(q) = starts_unclosed_triple(trimmed) {
            in_triple = Some(q);
            i += 1;
            continue;
        }

        let indent = measure_indent(line);
        if indent < min_indent {
            i += 1;
            continue;
        }

        let is_class = strip_keyword(trimmed, "class").is_some();
        let def_rest = strip_keyword(trimmed, "async")
            .and_then(|r| strip_keyword(r, "def"))
            .or_else(|| strip_keyword(trimmed, "def"));

        if is_class || def_rest.is_some() {
            let name = if let Some(rest) = strip_keyword(trimmed, "class") {
                first_ident_in(rest).unwrap_or_else(|| "AnonymousClass".to_string())
            } else if let Some(rest) = def_rest {
                first_ident_in(rest).unwrap_or_else(|| "anonymous".to_string())
            } else {
                i += 1;
                continue;
            };

            let block_end = find_python_block_end(lines, i, end_excl, indent);
            let kind = if is_class {
                SemanticSymbolKind::Class
            } else if inside_class {
                SemanticSymbolKind::Method
            } else {
                SemanticSymbolKind::Function
            };

            let children = if is_class && block_end > i {
                let qual = join_qual(parent_qual, &name);
                extract_python_symbols(lines, i + 1, block_end + 1, indent + 1, Some(&qual), true)
            } else {
                Vec::new()
            };

            out.push(make_symbol(SymbolBuild {
                lines,
                start_idx: i,
                end_idx: block_end,
                line_offset: 0,
                kind,
                name,
                parent_qual,
                lang: "python",
                children,
            }));
            i = block_end + 1;
            continue;
        }

        i += 1;
    }

    out
}

fn line_toggles_triple(line: &str, quote: char) -> bool {
    let needle = if quote == '"' { "\"\"\"" } else { "'''" };
    line.matches(needle).count() % 2 == 1
}

fn starts_unclosed_triple(trimmed: &str) -> Option<char> {
    ['"', '\''].into_iter().find(|&q| line_toggles_triple(trimmed, q))
}

fn find_python_block_end(
    lines: &[String],
    header_line: usize,
    end_excl: usize,
    header_indent: usize,
) -> usize {
    // Advance past multi-line header signature ending with ':'
    let mut j = header_line;
    let mut in_triple: Option<char> = None;
    let mut paren_depth = 0i32;
    while j < end_excl {
        let code = strip_comments_preserve_lines(&lines[j], "python");
        for ch in code.chars() {
            match ch {
                '(' | '[' | '{' => paren_depth += 1,
                ')' | ']' | '}' => paren_depth = (paren_depth - 1).max(0),
                _ => {}
            }
        }
        if paren_depth == 0 && code.trim_end().ends_with(':') {
            break;
        }
        j += 1;
    }
    let body_start = (j + 1).min(end_excl);
    let mut last_content = j.min(end_excl.saturating_sub(1));
    let mut k = body_start;

    while k < end_excl {
        let line = &lines[k];
        if let Some(q) = in_triple {
            last_content = k;
            if line_toggles_triple(line, q) {
                in_triple = None;
            }
            k += 1;
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            k += 1;
            continue;
        }
        let indent = measure_indent(line);
        if indent <= header_indent && !trimmed.starts_with('#') {
            break;
        }
        if indent > header_indent {
            last_content = k;
            if let Some(q) = starts_unclosed_triple(trimmed) {
                in_triple = Some(q);
            }
        }
        k += 1;
    }

    last_content
}

fn extract_go_symbols(lines: &[String]) -> Vec<SemanticSymbol> {
    let scanned = scan_brace_file(lines, "go");
    let mut out = Vec::new();
    let end_line = lines.len().saturating_sub(1);
    let mut i = 0;

    while i <= end_line {
        if scanned.line_start_depths[i] != 0 {
            i += 1;
            continue;
        }
        let code = scanned.code_lines[i].trim();
        if code.is_empty() {
            i += 1;
            continue;
        }

        if let Some(rest) = strip_keyword(code, "func") {
            let (kind, name, parent_qual) = if let Some(after_open) = rest.strip_prefix('(') {
                if let Some(close_idx) = after_open.find(')') {
                    let recv = after_open[..close_idx].trim();
                    let recv_type = recv
                        .split_whitespace()
                        .last()
                        .unwrap_or("")
                        .trim_start_matches('*');
                    let recv_type = recv_type.split('[').next().unwrap_or(recv_type);
                    let method_name = first_ident_in(&after_open[close_idx + 1..])
                        .unwrap_or_else(|| "method".to_string());
                    (
                        SemanticSymbolKind::Method,
                        method_name,
                        if recv_type.is_empty() {
                            None
                        } else {
                            Some(recv_type.to_string())
                        },
                    )
                } else {
                    i += 1;
                    continue;
                }
            } else if let Some(fn_name) = first_ident_in(rest) {
                (SemanticSymbolKind::Function, fn_name, None)
            } else {
                i += 1;
                continue;
            };

            if let Some((_, close_l)) = find_brace_block_end(&scanned, i, end_line) {
                out.push(make_symbol(SymbolBuild {
                    lines,
                    start_idx: i,
                    end_idx: close_l,
                    line_offset: 0,
                    kind,
                    name,
                    parent_qual: parent_qual.as_deref(),
                    lang: "go",
                    children: Vec::new(),
                }));
                i = close_l + 1;
                continue;
            }
        }

        if let Some(rest) = strip_keyword(code, "type") {
            if let Some(name) = first_ident_in(rest) {
                let after_name = rest
                    .strip_prefix(&name)
                    .unwrap_or(rest)
                    .trim_start();
                let after_gen = if after_name.starts_with('[') {
                    after_name
                        .find(']')
                        .map(|p| after_name[p + 1..].trim_start())
                        .unwrap_or(after_name)
                } else {
                    after_name
                };
                if strip_keyword(after_gen, "struct").is_some() {
                    if let Some((_, close_l)) = find_brace_block_end(&scanned, i, end_line) {
                        out.push(make_symbol(SymbolBuild {
                            lines,
                            start_idx: i,
                            end_idx: close_l,
                            line_offset: 0,
                            kind: SemanticSymbolKind::Struct,
                            name,
                            parent_qual: None,
                            lang: "go",
                            children: Vec::new(),
                        }));
                        i = close_l + 1;
                        continue;
                    }
                } else if strip_keyword(after_gen, "interface").is_some() {
                    if let Some((_, close_l)) = find_brace_block_end(&scanned, i, end_line) {
                        out.push(make_symbol(SymbolBuild {
                            lines,
                            start_idx: i,
                            end_idx: close_l,
                            line_offset: 0,
                            kind: SemanticSymbolKind::Interface,
                            name,
                            parent_qual: None,
                            lang: "go",
                            children: Vec::new(),
                        }));
                        i = close_l + 1;
                        continue;
                    }
                } else {
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: i,
                        line_offset: 0,
                        kind: SemanticSymbolKind::Statement,
                        name,
                        parent_qual: None,
                        lang: "go",
                        children: Vec::new(),
                    }));
                    i += 1;
                    continue;
                }
            }
        }

        i += 1;
    }

    out
}

fn extract_java_csharp_symbols(lines: &[String], lang: &str) -> Vec<SemanticSymbol> {
    let scanned = scan_brace_file(lines, lang);
    extract_java_csharp_range(
        lines,
        &scanned,
        lang,
        0,
        lines.len().saturating_sub(1),
        0,
        None,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn extract_java_csharp_range(
    lines: &[String],
    scanned: &ScannedFile,
    lang: &str,
    start_line: usize,
    end_line: usize,
    target_depth: i32,
    parent_qual: Option<&str>,
    inside_type: bool,
) -> Vec<SemanticSymbol> {
    let mut out = Vec::new();
    if start_line > end_line || start_line >= lines.len() {
        return out;
    }
    let modifiers = [
        "public",
        "private",
        "protected",
        "internal",
        "static",
        "final",
        "abstract",
        "sealed",
        "partial",
        "virtual",
        "override",
        "async",
        "synchronized",
        "extern",
        "unsafe",
        "readonly",
        "new",
        "strictfp",
        "native",
    ];

    let mut i = start_line;
    while i <= end_line {
        if scanned.line_start_depths[i] != target_depth {
            i += 1;
            continue;
        }
        let code = scanned.code_lines[i].trim();
        if code.is_empty()
            || code.starts_with('@')
            || code.starts_with('[')
            || code.starts_with('}')
        {
            i += 1;
            continue;
        }
        let stripped = strip_leading_keywords(code, &modifiers);

        if let Some(rest) = strip_keyword(stripped, "namespace") {
            if let Some(name) = rest.split(['{', ';']).next().map(str::trim) {
                if !name.is_empty() {
                    if let Some((open_l, close_l)) = find_brace_block_end(scanned, i, end_line) {
                        let qual = join_qual(parent_qual, name);
                        let children = if close_l > open_l + 1 {
                            extract_java_csharp_range(
                                lines,
                                scanned,
                                lang,
                                open_l + 1,
                                close_l - 1,
                                target_depth + 1,
                                Some(&qual),
                                false,
                            )
                        } else {
                            Vec::new()
                        };
                        out.push(make_symbol(SymbolBuild {
                            lines,
                            start_idx: i,
                            end_idx: close_l,
                            line_offset: 0,
                            kind: SemanticSymbolKind::Section,
                            name: name.to_string(),
                            parent_qual,
                            lang,
                            children,
                        }));
                        i = close_l + 1;
                        continue;
                    }
                }
            }
        }

        let type_decl = strip_keyword(stripped, "class")
            .map(|r| (SemanticSymbolKind::Class, r))
            .or_else(|| strip_keyword(stripped, "record").map(|r| (SemanticSymbolKind::Class, r)))
            .or_else(|| strip_keyword(stripped, "struct").map(|r| (SemanticSymbolKind::Struct, r)))
            .or_else(|| {
                strip_keyword(stripped, "interface").map(|r| (SemanticSymbolKind::Interface, r))
            })
            .or_else(|| strip_keyword(stripped, "enum").map(|r| (SemanticSymbolKind::Enum, r)));

        if let Some((kind, rest)) = type_decl {
            if let Some(name) = first_ident_in(rest) {
                if let Some((open_l, close_l)) = find_brace_block_end(scanned, i, end_line) {
                    let qual = join_qual(parent_qual, &name);
                    let children = if kind != SemanticSymbolKind::Enum && close_l > open_l + 1 {
                        extract_java_csharp_range(
                            lines,
                            scanned,
                            lang,
                            open_l + 1,
                            close_l - 1,
                            target_depth + 1,
                            Some(&qual),
                            true,
                        )
                    } else {
                        Vec::new()
                    };
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: close_l,
                        line_offset: 0,
                        kind,
                        name,
                        parent_qual,
                        lang,
                        children,
                    }));
                    i = close_l + 1;
                    continue;
                }
            }
        }

        if inside_type {
            if let Some(name) = extract_c_family_callable_name(stripped) {
                if !is_control_keyword(&name) {
                    if let Some((_, close_l)) = find_brace_block_end(scanned, i, end_line) {
                        out.push(make_symbol(SymbolBuild {
                            lines,
                            start_idx: i,
                            end_idx: close_l,
                            line_offset: 0,
                            kind: SemanticSymbolKind::Method,
                            name,
                            parent_qual,
                            lang,
                            children: Vec::new(),
                        }));
                        i = close_l + 1;
                        continue;
                    }
                }
            }
        }

        i += 1;
    }

    out
}

fn extract_c_family_callable_name(s: &str) -> Option<String> {
    let paren = s.find('(')?;
    let before = s[..paren].trim();
    if before.is_empty() || before.contains('=') || before.contains(';') {
        return None;
    }
    let before_gen = strip_trailing_angle_group(before);
    let candidate = before_gen
        .split(|c: char| c.is_whitespace() || c == '*' || c == '&')
        .rfind(|seg| !seg.is_empty())?;
    let clean = candidate.trim_start_matches('~');
    if clean.is_empty() {
        return None;
    }
    if candidate
        .chars()
        .all(|c| is_word_char(c) || c == ':' || c == '~')
    {
        Some(candidate.to_string())
    } else {
        None
    }
}

fn strip_trailing_angle_group(s: &str) -> &str {
    let trimmed = s.trim_end();
    if !trimmed.ends_with('>') {
        return trimmed;
    }
    let mut depth = 0usize;
    for (idx, ch) in trimmed.char_indices().rev() {
        if ch == '>' {
            depth += 1;
        } else if ch == '<' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return trimmed[..idx].trim_end();
            }
        }
    }
    trimmed
}

fn extract_cpp_symbols(lines: &[String]) -> Vec<SemanticSymbol> {
    let scanned = scan_brace_file(lines, "cpp");
    extract_cpp_range(
        lines,
        &scanned,
        0,
        lines.len().saturating_sub(1),
        0,
        None,
        false,
    )
}

fn extract_cpp_range(
    lines: &[String],
    scanned: &ScannedFile,
    start_line: usize,
    end_line: usize,
    target_depth: i32,
    parent_qual: Option<&str>,
    inside_type: bool,
) -> Vec<SemanticSymbol> {
    let mut out = Vec::new();
    if start_line > end_line || start_line >= lines.len() {
        return out;
    }
    let mut i = start_line;
    while i <= end_line {
        if scanned.line_start_depths[i] != target_depth {
            i += 1;
            continue;
        }
        let code = scanned.code_lines[i].trim();
        if code.is_empty()
            || code.starts_with('#')
            || code.starts_with('}')
            || code.ends_with(':')
        {
            i += 1;
            continue;
        }
        let stripped = strip_leading_keywords(
            code,
            &[
                "inline",
                "static",
                "virtual",
                "explicit",
                "constexpr",
                "consteval",
                "extern",
                "friend",
                "typename",
            ],
        );

        if let Some(rest) = strip_keyword(stripped, "namespace") {
            let name = first_ident_in(rest).unwrap_or_else(|| "anonymous".to_string());
            if let Some((open_l, close_l)) = find_brace_block_end(scanned, i, end_line) {
                let qual = join_qual(parent_qual, &name);
                let children = if close_l > open_l + 1 {
                    extract_cpp_range(
                        lines,
                        scanned,
                        open_l + 1,
                        close_l - 1,
                        target_depth + 1,
                        Some(&qual),
                        false,
                    )
                } else {
                    Vec::new()
                };
                out.push(make_symbol(SymbolBuild {
                    lines,
                    start_idx: i,
                    end_idx: close_l,
                    line_offset: 0,
                    kind: SemanticSymbolKind::Section,
                    name,
                    parent_qual,
                    lang: "cpp",
                    children,
                }));
                i = close_l + 1;
                continue;
            }
        }

        if let Some(rest) = strip_keyword(stripped, "class")
            .map(|r| (SemanticSymbolKind::Class, r))
            .or_else(|| strip_keyword(stripped, "struct").map(|r| (SemanticSymbolKind::Struct, r)))
        {
            if let Some(name) = first_ident_in(rest.1) {
                if let Some((open_l, close_l)) = find_brace_block_end(scanned, i, end_line) {
                    let qual = join_qual(parent_qual, &name);
                    let children = if close_l > open_l + 1 {
                        extract_cpp_range(
                            lines,
                            scanned,
                            open_l + 1,
                            close_l - 1,
                            target_depth + 1,
                            Some(&qual),
                            true,
                        )
                    } else {
                        Vec::new()
                    };
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: close_l,
                        line_offset: 0,
                        kind: rest.0,
                        name,
                        parent_qual,
                        lang: "cpp",
                        children,
                    }));
                    i = close_l + 1;
                    continue;
                }
            }
        }

        if let Some(rest) = strip_keyword(stripped, "enum") {
            let rest = strip_keyword(rest, "class").unwrap_or(rest);
            if let Some(name) = first_ident_in(rest) {
                if let Some((_, close_l)) = find_brace_block_end(scanned, i, end_line) {
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: close_l,
                        line_offset: 0,
                        kind: SemanticSymbolKind::Enum,
                        name,
                        parent_qual,
                        lang: "cpp",
                        children: Vec::new(),
                    }));
                    i = close_l + 1;
                    continue;
                }
            }
        }

        if let Some(raw_name) = extract_c_family_callable_name(stripped) {
            let short = raw_name.rsplit("::").next().unwrap_or(&raw_name);
            if !is_control_keyword(short) {
                if let Some((_, close_l)) = find_brace_block_end(scanned, i, end_line) {
                    let is_method = inside_type || raw_name.contains("::");
                    out.push(make_symbol(SymbolBuild {
                        lines,
                        start_idx: i,
                        end_idx: close_l,
                        line_offset: 0,
                        kind: if is_method {
                            SemanticSymbolKind::Method
                        } else {
                            SemanticSymbolKind::Function
                        },
                        name: raw_name,
                        parent_qual,
                        lang: "cpp",
                        children: Vec::new(),
                    }));
                    i = close_l + 1;
                    continue;
                }
            }
        }

        i += 1;
    }

    out
}

fn extract_vue_html_symbols(lines: &[String], lang: &str) -> Vec<SemanticSymbol> {
    let mut out = Vec::new();
    let total = lines.len();
    let mut i = 0;

    let tracked_tags: &[&str] = if lang == "vue" {
        &["template", "script", "style"]
    } else {
        &[
            "head", "body", "header", "nav", "main", "section", "article", "aside", "footer",
            "form", "script", "style",
        ]
    };

    while i < total {
        let trimmed = lines[i].trim();
        if !trimmed.starts_with('<')
            || trimmed.starts_with("</")
            || trimmed.starts_with("<!")
            || trimmed.starts_with("<?")
        {
            i += 1;
            continue;
        }
        let after_lt = &trimmed[1..];
        let tag_end = after_lt
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(after_lt.len());
        let tag = after_lt[..tag_end].to_ascii_lowercase();
        if !tracked_tags.contains(&tag.as_str()) {
            i += 1;
            continue;
        }

        let open_needle = format!("<{tag}");
        let close_needle = format!("</{tag}>");
        let mut depth = 0i32;
        let mut end_idx = i;

        for (j, line) in lines.iter().enumerate().skip(i) {
            let lower = line.to_ascii_lowercase();
            let opens = count_tag_opens(&lower, &open_needle);
            let closes = lower.matches(&close_needle).count();
            depth += opens as i32;
            depth -= closes as i32;
            if depth <= 0 && closes > 0 {
                end_idx = j;
                break;
            }
        }

        let label = format_html_tag_name(trimmed, &tag);
        let children = if end_idx > i + 1 {
            let inner: Vec<String> = lines[i + 1..end_idx].to_vec();
            if tag == "script" {
                let script_lang = if trimmed.to_ascii_lowercase().contains("ts") {
                    "typescript"
                } else {
                    "javascript"
                };
                extract_js_ts_symbols(&inner, script_lang, i + 1, Some(&label))
            } else if tag == "style" {
                extract_css_symbols(&inner, i + 1, Some(&label))
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        out.push(make_symbol(SymbolBuild {
            lines,
            start_idx: i,
            end_idx,
            line_offset: 0,
            kind: SemanticSymbolKind::Section,
            name: label,
            parent_qual: None,
            lang,
            children,
        }));
        i = end_idx + 1;
    }

    out
}

fn count_tag_opens(lower_line: &str, open_needle: &str) -> usize {
    let mut count = 0usize;
    let mut rest = lower_line;
    while let Some(pos) = rest.find(open_needle) {
        let after = &rest[pos + open_needle.len()..];
        let boundary = match after.chars().next() {
            Some(c) => c.is_whitespace() || c == '>' || c == '/',
            None => true,
        };
        if boundary {
            count += 1;
        }
        rest = after;
    }
    count
}

fn format_html_tag_name(trimmed: &str, tag: &str) -> String {
    if let Some(id_pos) = trimmed.find("id=\"") {
        let rest = &trimmed[id_pos + 4..];
        if let Some(end_q) = rest.find('"') {
            let id_val = &rest[..end_q];
            if !id_val.is_empty() {
                return format!("{tag}#{id_val}");
            }
        }
    }
    if tag == "script" && trimmed.contains("setup") {
        return "script[setup]".to_string();
    }
    if tag == "style" && trimmed.contains("scoped") {
        return "style[scoped]".to_string();
    }
    tag.to_string()
}

fn extract_css_symbols(
    lines: &[String],
    line_offset: usize,
    parent_qual: Option<&str>,
) -> Vec<SemanticSymbol> {
    let scanned = scan_brace_file(lines, "css");
    extract_css_range(
        lines,
        &scanned,
        0,
        lines.len().saturating_sub(1),
        0,
        line_offset,
        parent_qual,
    )
}

fn extract_css_range(
    lines: &[String],
    scanned: &ScannedFile,
    start_line: usize,
    end_line: usize,
    target_depth: i32,
    line_offset: usize,
    parent_qual: Option<&str>,
) -> Vec<SemanticSymbol> {
    let mut out = Vec::new();
    if start_line > end_line || start_line >= lines.len() {
        return out;
    }
    let mut i = start_line;
    while i <= end_line {
        if scanned.line_start_depths[i] != target_depth {
            i += 1;
            continue;
        }
        let code = scanned.code_lines[i].trim();
        if code.is_empty() || code.starts_with('}') {
            i += 1;
            continue;
        }
        if let Some((open_l, close_l)) = find_brace_block_end(scanned, i, end_line) {
            let mut header_parts = Vec::new();
            for (l, code_line) in scanned
                .code_lines
                .iter()
                .enumerate()
                .take(open_l + 1)
                .skip(i)
            {
                let part = if l == open_l {
                    code_line.split('{').next().unwrap_or("")
                } else {
                    code_line.as_str()
                };
                let t = part.trim();
                if !t.is_empty() {
                    header_parts.push(t);
                }
            }
            let selector = clean_signature(&header_parts.join(" "));
            if !selector.is_empty() {
                let is_nested_at = selector.starts_with("@media")
                    || selector.starts_with("@supports")
                    || selector.starts_with("@layer")
                    || selector.starts_with("@container");
                let children = if is_nested_at && close_l > open_l + 1 {
                    let qual = join_qual(parent_qual, &selector);
                    extract_css_range(
                        lines,
                        scanned,
                        open_l + 1,
                        close_l - 1,
                        target_depth + 1,
                        line_offset,
                        Some(&qual),
                    )
                } else {
                    Vec::new()
                };
                out.push(make_symbol(SymbolBuild {
                    lines,
                    start_idx: i,
                    end_idx: close_l,
                    line_offset,
                    kind: SemanticSymbolKind::Rule,
                    name: selector,
                    parent_qual,
                    lang: "css",
                    children,
                }));
                i = close_l + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn extract_json_symbols(lines: &[String]) -> Vec<SemanticSymbol> {
    let scanned = scan_brace_file(lines, "json");
    extract_json_object_keys(
        lines,
        &scanned,
        0,
        lines.len().saturating_sub(1),
        1,
        None,
        true,
    )
}

fn extract_json_object_keys(
    lines: &[String],
    scanned: &ScannedFile,
    start_line: usize,
    end_line: usize,
    target_depth: i32,
    parent_qual: Option<&str>,
    recurse: bool,
) -> Vec<SemanticSymbol> {
    let mut out = Vec::new();
    if start_line > end_line || start_line >= lines.len() {
        return out;
    }
    let mut i = start_line;
    while i <= end_line {
        if scanned.line_start_depths[i] != target_depth {
            i += 1;
            continue;
        }
        let trimmed = lines[i].trim();
        if let Some(key) = extract_json_key_name(trimmed) {
            let after_colon = match trimmed.split_once(':') {
                Some((_, r)) => r.trim(),
                None => "",
            };
            let (close_l, is_object) = if after_colon.starts_with('{') {
                if let Some((_, close_l)) = find_brace_block_end(scanned, i, end_line) {
                    (close_l, true)
                } else {
                    (i, false)
                }
            } else if after_colon.starts_with('[') {
                (find_bracket_block_end(&scanned.code_lines, i, end_line), false)
            } else {
                (i, false)
            };

            let children = if recurse && is_object && close_l > i + 1 {
                let qual = join_qual(parent_qual, &key);
                extract_json_object_keys(
                    lines,
                    scanned,
                    i + 1,
                    close_l - 1,
                    target_depth + 1,
                    Some(&qual),
                    false,
                )
            } else {
                Vec::new()
            };

            out.push(make_symbol(SymbolBuild {
                lines,
                start_idx: i,
                end_idx: close_l,
                line_offset: 0,
                kind: SemanticSymbolKind::Section,
                name: key,
                parent_qual,
                lang: "json",
                children,
            }));
            i = close_l + 1;
            continue;
        }
        i += 1;
    }
    out
}

fn extract_json_key_name(trimmed: &str) -> Option<String> {
    if !trimmed.starts_with('"') {
        return None;
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let mut i = 1;
    let mut key = String::new();
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            key.push(chars[i + 1]);
            i += 2;
        } else if ch == '"' {
            let rest: String = chars[i + 1..].iter().collect();
            if rest.trim_start().starts_with(':') {
                return Some(key);
            }
            return None;
        } else {
            key.push(ch);
            i += 1;
        }
    }
    None
}

fn find_bracket_block_end(code_lines: &[String], start_line: usize, end_line: usize) -> usize {
    let mut depth = 0i32;
    let mut opened = false;
    for (idx, code) in code_lines
        .iter()
        .enumerate()
        .take(end_line + 1)
        .skip(start_line)
    {
        for ch in code.chars() {
            if ch == '[' {
                depth += 1;
                opened = true;
            } else if ch == ']' {
                depth -= 1;
                if opened && depth == 0 {
                    return idx;
                }
            }
        }
    }
    start_line
}

fn extract_yaml_symbols(lines: &[String]) -> Vec<SemanticSymbol> {
    extract_yaml_level(lines, 0, lines.len(), 0, None, true)
}

fn extract_yaml_level(
    lines: &[String],
    start_line: usize,
    end_excl: usize,
    expected_indent: usize,
    parent_qual: Option<&str>,
    recurse: bool,
) -> Vec<SemanticSymbol> {
    let mut out = Vec::new();
    let mut i = start_line;
    while i < end_excl {
        let trimmed = lines[i].trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed == "---"
            || trimmed == "..."
        {
            i += 1;
            continue;
        }
        let indent = measure_indent(&lines[i]);
        if indent != expected_indent {
            i += 1;
            continue;
        }
        if let Some(key) = extract_yaml_key(trimmed) {
            let mut end_idx = i;
            let mut j = i + 1;
            while j < end_excl {
                let t = lines[j].trim();
                if t.is_empty() {
                    j += 1;
                    continue;
                }
                let ind = measure_indent(&lines[j]);
                if ind <= expected_indent && !t.starts_with('#') {
                    break;
                }
                if ind > expected_indent {
                    end_idx = j;
                }
                j += 1;
            }

            let children = if recurse && end_idx > i {
                if let Some(child_indent) = find_first_child_indent(lines, i + 1, end_idx + 1, expected_indent) {
                    let qual = join_qual(parent_qual, &key);
                    extract_yaml_level(lines, i + 1, end_idx + 1, child_indent, Some(&qual), false)
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };

            out.push(make_symbol(SymbolBuild {
                lines,
                start_idx: i,
                end_idx,
                line_offset: 0,
                kind: SemanticSymbolKind::Section,
                name: key,
                parent_qual,
                lang: "yaml",
                children,
            }));
            i = end_idx + 1;
            continue;
        }
        i += 1;
    }
    out
}

fn find_first_child_indent(
    lines: &[String],
    start_line: usize,
    end_excl: usize,
    parent_indent: usize,
) -> Option<usize> {
    for line in &lines[start_line..end_excl] {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with('-') {
            continue;
        }
        let ind = measure_indent(line);
        if ind > parent_indent && extract_yaml_key(t).is_some() {
            return Some(ind);
        }
    }
    None
}

fn extract_yaml_key(trimmed: &str) -> Option<String> {
    if trimmed.starts_with('-') {
        return None;
    }
    let colon = trimmed.find(':')?;
    let after = &trimmed[colon + 1..];
    let valid_colon = after.is_empty() || after.starts_with(' ') || after.starts_with('\t');
    if !valid_colon {
        return None;
    }
    let raw_key = trimmed[..colon].trim().trim_matches(['"', '\'']);
    if raw_key.is_empty() {
        None
    } else {
        Some(raw_key.to_string())
    }
}

fn extract_toml_symbols(lines: &[String]) -> Vec<SemanticSymbol> {
    let mut out = Vec::new();
    let total = lines.len();
    let mut i = 0;

    while i < total {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        if trimmed.starts_with('[') {
            let name = trimmed
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            let mut end_idx = i;
            let mut j = i + 1;
            while j < total {
                let t = lines[j].trim();
                if t.starts_with('[') {
                    break;
                }
                if !t.is_empty() && !t.starts_with('#') {
                    end_idx = j;
                }
                j += 1;
            }
            if !name.is_empty() {
                out.push(make_symbol(SymbolBuild {
                    lines,
                    start_idx: i,
                    end_idx,
                    line_offset: 0,
                    kind: SemanticSymbolKind::Section,
                    name,
                    parent_qual: None,
                    lang: "toml",
                    children: Vec::new(),
                }));
            }
            i = end_idx + 1;
            continue;
        }
        if let Some((k, _)) = trimmed.split_once('=') {
            let key = k.trim().trim_matches(['"', '\'']).to_string();
            if !key.is_empty() {
                out.push(make_symbol(SymbolBuild {
                    lines,
                    start_idx: i,
                    end_idx: i,
                    line_offset: 0,
                    kind: SemanticSymbolKind::Statement,
                    name: key,
                    parent_qual: None,
                    lang: "toml",
                    children: Vec::new(),
                }));
            }
        }
        i += 1;
    }

    out
}

fn extract_sql_symbols(lines: &[String]) -> Vec<SemanticSymbol> {
    let mut out = Vec::new();
    let full_text = lines.join("\n");
    let stripped = strip_comments_preserve_lines(&full_text, "sql");
    let stripped_lines = split_lines(&stripped);

    let mut stmt_start: Option<usize> = None;
    let mut last_non_empty: usize = 0;
    let mut begin_depth: i32 = 0;

    for (line_idx, sline) in stripped_lines.iter().enumerate() {
        let trimmed = sline.trim();
        if trimmed.is_empty() {
            continue;
        }
        if stmt_start.is_none() {
            stmt_start = Some(line_idx);
        }
        last_non_empty = line_idx;

        let upper_words: Vec<String> = lex_canonical_tokens(trimmed, "sql")
            .into_iter()
            .map(|t| t.to_ascii_uppercase())
            .collect();
        for w in &upper_words {
            if w == "BEGIN" {
                begin_depth += 1;
            } else if w == "END" && begin_depth > 0 {
                begin_depth -= 1;
            }
        }

        if begin_depth == 0 && trimmed.ends_with(';') {
            if let Some(start_idx) = stmt_start.take() {
                let stmt_stripped = stripped_lines[start_idx..=line_idx].join(" ");
                let (kind, name) = classify_sql_statement(&stmt_stripped);
                out.push(make_symbol(SymbolBuild {
                    lines,
                    start_idx,
                    end_idx: line_idx,
                    line_offset: 0,
                    kind,
                    name,
                    parent_qual: None,
                    lang: "sql",
                    children: Vec::new(),
                }));
            }
        }
    }

    if let Some(start_idx) = stmt_start {
        let stmt_stripped = stripped_lines[start_idx..=last_non_empty].join(" ");
        let (kind, name) = classify_sql_statement(&stmt_stripped);
        out.push(make_symbol(SymbolBuild {
            lines,
            start_idx,
            end_idx: last_non_empty,
            line_offset: 0,
            kind,
            name,
            parent_qual: None,
            lang: "sql",
            children: Vec::new(),
        }));
    }

    out
}

fn classify_sql_statement(stripped_stmt: &str) -> (SemanticSymbolKind, String) {
    let tokens = lex_canonical_tokens(stripped_stmt, "sql");
    let words: Vec<String> = tokens
        .into_iter()
        .filter(|t| t.chars().any(is_word_char))
        .collect();
    if words.is_empty() {
        return (SemanticSymbolKind::Statement, "statement".to_string());
    }
    let upper: Vec<String> = words.iter().map(|w| w.to_ascii_uppercase()).collect();

    if upper[0] == "CREATE" {
        let mut idx = 1;
        while idx < upper.len()
            && matches!(
                upper[idx].as_str(),
                "OR" | "REPLACE" | "TEMP" | "TEMPORARY" | "UNIQUE" | "MATERIALIZED"
            )
        {
            idx += 1;
        }
        if idx < upper.len() {
            let obj_kind = upper[idx].as_str();
            let sym_kind = match obj_kind {
                "TABLE" => SemanticSymbolKind::Struct,
                "VIEW" => SemanticSymbolKind::Section,
                "FUNCTION" | "PROCEDURE" | "TRIGGER" => SemanticSymbolKind::Function,
                _ => SemanticSymbolKind::Statement,
            };
            idx += 1;
            if idx + 2 < upper.len()
                && upper[idx] == "IF"
                && upper[idx + 1] == "NOT"
                && upper[idx + 2] == "EXISTS"
            {
                idx += 3;
            }
            let name = words
                .get(idx)
                .cloned()
                .unwrap_or_else(|| obj_kind.to_string());
            return (sym_kind, name);
        }
    }

    if upper[0] == "ALTER" && words.len() >= 3 {
        return (
            SemanticSymbolKind::Statement,
            format!("ALTER {} {}", upper[1], words[2]),
        );
    }

    if upper[0] == "SELECT" {
        if let Some(from_pos) = upper.iter().position(|w| w == "FROM") {
            if let Some(tbl) = words.get(from_pos + 1) {
                return (SemanticSymbolKind::Statement, format!("SELECT {tbl}"));
            }
        }
    }

    if upper[0] == "INSERT" && words.len() >= 3 && upper[1] == "INTO" {
        return (
            SemanticSymbolKind::Statement,
            format!("INSERT INTO {}", words[2]),
        );
    }

    if (upper[0] == "UPDATE" || upper[0] == "DELETE") && words.len() >= 2 {
        let target = if upper[1] == "FROM" {
            words.get(2).cloned().unwrap_or_default()
        } else {
            words[1].clone()
        };
        if !target.is_empty() {
            return (
                SemanticSymbolKind::Statement,
                format!("{} {target}", upper[0]),
            );
        }
    }

    let fallback = if words.len() >= 2 {
        format!("{} {}", upper[0], words[1])
    } else {
        upper[0].clone()
    };
    (SemanticSymbolKind::Statement, fallback)
}

fn extract_generic_symbols(lines: &[String]) -> Vec<SemanticSymbol> {
    let scanned = scan_brace_file(lines, "generic");
    let mut out = Vec::new();
    let end_line = lines.len().saturating_sub(1);
    let mut i = 0;
    while i <= end_line {
        if scanned.line_start_depths[i] != 0 {
            i += 1;
            continue;
        }
        let code = scanned.code_lines[i].trim();
        if code.is_empty() || code.starts_with('}') {
            i += 1;
            continue;
        }
        if let Some((_, close_l)) = find_brace_block_end(&scanned, i, end_line) {
            let name = first_ident_in(code).unwrap_or_else(|| format!("block_{}", i + 1));
            out.push(make_symbol(SymbolBuild {
                lines,
                start_idx: i,
                end_idx: close_l,
                line_offset: 0,
                kind: SemanticSymbolKind::Section,
                name,
                parent_qual: None,
                lang: "generic",
                children: Vec::new(),
            }));
            i = close_l + 1;
            continue;
        }
        i += 1;
    }
    out
}

fn assign_symbol_ids(symbols: &mut [SemanticSymbol], prefix: &str) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    for sym in symbols.iter_mut() {
        let key = format!("{}:{}", sym.kind.tag(), sym.name);
        let entry = seen.entry(key.clone()).or_insert(0);
        let ordinal = *entry;
        *entry += 1;
        let id = if prefix.is_empty() {
            format!("{key}#{ordinal}")
        } else {
            format!("{prefix}/{key}#{ordinal}")
        };
        sym.id = id.clone();
        if !sym.children.is_empty() {
            assign_symbol_ids(&mut sym.children, &id);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairMatchOrigin {
    ExactName,
    RenamedBody,
}

fn diff_symbol_lists(
    left: &[SemanticSymbol],
    right: &[SemanticSymbol],
    depth: usize,
) -> Vec<SemanticDiffEntry> {
    let mut matched_left: Vec<Option<usize>> = vec![None; left.len()];
    let mut matched_right: Vec<Option<usize>> = vec![None; right.len()];
    let mut left_origin: Vec<Option<PairMatchOrigin>> = vec![None; left.len()];

    // Pass 1: Match by identical (kind, name)
    let mut left_buckets: HashMap<(SemanticSymbolKind, &str), Vec<usize>> = HashMap::new();
    let mut right_buckets: HashMap<(SemanticSymbolKind, &str), Vec<usize>> = HashMap::new();

    for (li, sym) in left.iter().enumerate() {
        left_buckets
            .entry((sym.kind, sym.name.as_str()))
            .or_default()
            .push(li);
    }
    for (ri, sym) in right.iter().enumerate() {
        right_buckets
            .entry((sym.kind, sym.name.as_str()))
            .or_default()
            .push(ri);
    }

    // Iterate in left encounter order for deterministic matching.
    let mut visited_keys: HashSet<(SemanticSymbolKind, &str)> = HashSet::new();
    for sym in left {
        let key = (sym.kind, sym.name.as_str());
        if !visited_keys.insert(key) {
            continue;
        }
        let Some(l_indices) = left_buckets.get(&key) else {
            continue;
        };
        let Some(r_indices) = right_buckets.get(&key) else {
            continue;
        };

        let mut used_r: HashSet<usize> = HashSet::new();
        // 1a. Exact raw_hash match first
        for &li in l_indices {
            if let Some(&ri) = r_indices
                .iter()
                .find(|&&r| !used_r.contains(&r) && right[r].raw_hash == left[li].raw_hash)
            {
                matched_left[li] = Some(ri);
                matched_right[ri] = Some(li);
                left_origin[li] = Some(PairMatchOrigin::ExactName);
                used_r.insert(ri);
            }
        }
        // 1b. Exact body_hash match next
        for &li in l_indices {
            if matched_left[li].is_some() {
                continue;
            }
            if let Some(&ri) = r_indices
                .iter()
                .find(|&&r| !used_r.contains(&r) && right[r].body_hash == left[li].body_hash)
            {
                matched_left[li] = Some(ri);
                matched_right[ri] = Some(li);
                left_origin[li] = Some(PairMatchOrigin::ExactName);
                used_r.insert(ri);
            }
        }
        // 1c. Remaining positional pairing within the same (kind, name) bucket
        for &li in l_indices {
            if matched_left[li].is_some() {
                continue;
            }
            if let Some(&ri) = r_indices.iter().find(|&&r| !used_r.contains(&r)) {
                matched_left[li] = Some(ri);
                matched_right[ri] = Some(li);
                left_origin[li] = Some(PairMatchOrigin::ExactName);
                used_r.insert(ri);
            }
        }
    }

    // Pass 2: Match unmatched left & right with identical (kind, body_hash) -> Renamed
    let mut right_by_hash: HashMap<(SemanticSymbolKind, &str), Vec<usize>> = HashMap::new();
    for (ri, sym) in right.iter().enumerate() {
        if matched_right[ri].is_none() {
            right_by_hash
                .entry((sym.kind, sym.body_hash.as_str()))
                .or_default()
                .push(ri);
        }
    }
    for (li, sym) in left.iter().enumerate() {
        if matched_left[li].is_some() {
            continue;
        }
        let key = (sym.kind, sym.body_hash.as_str());
        if let Some(candidates) = right_by_hash.get(&key) {
            if let Some(&ri) = candidates.iter().find(|&&r| matched_right[r].is_none()) {
                matched_left[li] = Some(ri);
                matched_right[ri] = Some(li);
                left_origin[li] = Some(PairMatchOrigin::RenamedBody);
            }
        }
    }

    // Pass 3: Compute LIS on right_index sequence of ExactName-matched pairs in left order
    let mut exact_pairs: Vec<(usize, usize)> = Vec::new();
    for (li, ri_opt) in matched_left.iter().enumerate() {
        if let (Some(ri), Some(PairMatchOrigin::ExactName)) = (*ri_opt, left_origin[li]) {
            exact_pairs.push((li, ri));
        }
    }
    let lis_indices = longest_increasing_subsequence_indices(&exact_pairs);
    let mut moved_left_set: HashSet<usize> = HashSet::new();
    for (pair_idx, &(li, _)) in exact_pairs.iter().enumerate() {
        if !lis_indices.contains(&pair_idx) {
            moved_left_set.insert(li);
        }
    }

    // Pass 4: Emit interleaved outline entries in natural reading order
    let mut entries: Vec<SemanticDiffEntry> = Vec::new();
    let mut emitted_left: Vec<bool> = vec![false; left.len()];
    let mut next_unmatched_left = 0usize;

    for (ri, r_sym) in right.iter().enumerate() {
        if let Some(li) = matched_right[ri] {
            // Emit any preceding deleted left symbols that came before `li`
            while next_unmatched_left < li {
                if !emitted_left[next_unmatched_left] && matched_left[next_unmatched_left].is_none()
                {
                    entries.push(make_deleted_entry(&left[next_unmatched_left], depth));
                    emitted_left[next_unmatched_left] = true;
                }
                next_unmatched_left += 1;
            }
            emitted_left[li] = true;

            let l_sym = &left[li];
            let origin = left_origin[li].unwrap_or(PairMatchOrigin::ExactName);
            let change = match origin {
                PairMatchOrigin::RenamedBody => SemanticChangeKind::Renamed,
                PairMatchOrigin::ExactName => {
                    let is_moved = moved_left_set.contains(&li);
                    let same_body = l_sym.body_hash == r_sym.body_hash;
                    let same_raw = l_sym.raw_hash == r_sym.raw_hash;
                    if is_moved {
                        if same_body {
                            SemanticChangeKind::Moved
                        } else {
                            SemanticChangeKind::MovedAndModified
                        }
                    } else if same_raw {
                        SemanticChangeKind::Unchanged
                    } else if same_body {
                        SemanticChangeKind::CosmeticOnly
                    } else {
                        SemanticChangeKind::Modified
                    }
                }
            };

            let children = if !l_sym.children.is_empty() || !r_sym.children.is_empty() {
                diff_symbol_lists(&l_sym.children, &r_sym.children, depth + 1)
            } else {
                Vec::new()
            };

            entries.push(SemanticDiffEntry {
                id: r_sym.id.clone(),
                kind: r_sym.kind,
                name: r_sym.name.clone(),
                left_name: Some(l_sym.name.clone()),
                right_name: Some(r_sym.name.clone()),
                qualified_name: r_sym.qualified_name.clone(),
                signature: r_sym.signature.clone(),
                change,
                left_range: Some(SemanticLineRange {
                    start_line: l_sym.start_line,
                    end_line: l_sym.end_line,
                }),
                right_range: Some(SemanticLineRange {
                    start_line: r_sym.start_line,
                    end_line: r_sym.end_line,
                }),
                left_body_hash: Some(l_sym.body_hash.clone()),
                right_body_hash: Some(r_sym.body_hash.clone()),
                depth,
                children,
            });
        } else {
            entries.push(make_added_entry(r_sym, depth));
        }
    }

    // Emit any remaining deleted left symbols
    for (li, l_sym) in left.iter().enumerate() {
        if !emitted_left[li] && matched_left[li].is_none() {
            entries.push(make_deleted_entry(l_sym, depth));
        }
    }

    entries
}

fn make_added_entry(sym: &SemanticSymbol, depth: usize) -> SemanticDiffEntry {
    let children = sym
        .children
        .iter()
        .map(|c| make_added_entry(c, depth + 1))
        .collect();
    SemanticDiffEntry {
        id: sym.id.clone(),
        kind: sym.kind,
        name: sym.name.clone(),
        left_name: None,
        right_name: Some(sym.name.clone()),
        qualified_name: sym.qualified_name.clone(),
        signature: sym.signature.clone(),
        change: SemanticChangeKind::Added,
        left_range: None,
        right_range: Some(SemanticLineRange {
            start_line: sym.start_line,
            end_line: sym.end_line,
        }),
        left_body_hash: None,
        right_body_hash: Some(sym.body_hash.clone()),
        depth,
        children,
    }
}

fn make_deleted_entry(sym: &SemanticSymbol, depth: usize) -> SemanticDiffEntry {
    let children = sym
        .children
        .iter()
        .map(|c| make_deleted_entry(c, depth + 1))
        .collect();
    SemanticDiffEntry {
        id: sym.id.clone(),
        kind: sym.kind,
        name: sym.name.clone(),
        left_name: Some(sym.name.clone()),
        right_name: None,
        qualified_name: sym.qualified_name.clone(),
        signature: sym.signature.clone(),
        change: SemanticChangeKind::Deleted,
        left_range: Some(SemanticLineRange {
            start_line: sym.start_line,
            end_line: sym.end_line,
        }),
        right_range: None,
        left_body_hash: Some(sym.body_hash.clone()),
        right_body_hash: None,
        depth,
        children,
    }
}

fn longest_increasing_subsequence_indices(pairs: &[(usize, usize)]) -> HashSet<usize> {
    let n = pairs.len();
    if n == 0 {
        return HashSet::new();
    }
    let mut tails: Vec<usize> = Vec::with_capacity(n);
    let mut prev: Vec<Option<usize>> = vec![None; n];

    for (i, &(_, val)) in pairs.iter().enumerate() {
        let mut lo = 0usize;
        let mut hi = tails.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if pairs[tails[mid]].1 < val {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo > 0 {
            prev[i] = Some(tails[lo - 1]);
        }
        if lo == tails.len() {
            tails.push(i);
        } else {
            tails[lo] = i;
        }
    }

    let mut result = HashSet::new();
    let mut cur = tails.last().copied();
    while let Some(idx) = cur {
        result.insert(idx);
        cur = prev[idx];
    }
    result
}

fn flatten_entries(entries: &[SemanticDiffEntry], out: &mut Vec<SemanticDiffEntry>) {
    for entry in entries {
        let mut shallow = entry.clone();
        shallow.children = Vec::new();
        out.push(shallow);
        if !entry.children.is_empty() {
            flatten_entries(&entry.children, out);
        }
    }
}

fn summarize_entries(flat: &[SemanticDiffEntry]) -> SemanticDiffSummary {
    let mut summary = SemanticDiffSummary {
        total_symbols: flat.len(),
        ..SemanticDiffSummary::default()
    };
    for entry in flat {
        match entry.change {
            SemanticChangeKind::Unchanged => summary.unchanged += 1,
            SemanticChangeKind::CosmeticOnly => summary.cosmetic_only += 1,
            SemanticChangeKind::Modified => summary.modified += 1,
            SemanticChangeKind::Moved => summary.moved += 1,
            SemanticChangeKind::MovedAndModified => summary.moved_and_modified += 1,
            SemanticChangeKind::Renamed => summary.renamed += 1,
            SemanticChangeKind::Added => summary.added += 1,
            SemanticChangeKind::Deleted => summary.deleted += 1,
        }
    }
    summary.meaningful_changes = summary.modified
        + summary.moved
        + summary.moved_and_modified
        + summary.renamed
        + summary.added
        + summary.deleted;
    summary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_detects_cosmetic_rename_move_modify_add_delete() {
        let left = r#"
export interface Order {
    id: string;
    total: number;
}

export function calculateTax(amount: number): number {
    return amount * 0.08;
}

export function formatOrder(order: Order): string {
    return `${order.id}: ${order.total}`;
}

export function legacyHelper(x: number): number {
    return x * 2;
}

export class PaymentService {
    charge(amount: number): boolean {
        return amount > 0;
    }
}
"#;

        let right = r#"
export interface Order {
    // formatting and comment only
    id: string;
    total: number;
}

export function formatOrder(order: Order): string {
    return `${order.id}: ${order.total}`;
}

export function computeTax(amount: number): number {
    return amount * 0.08;
}

export class PaymentService {
    charge(amount: number): boolean {
        return amount >= 1;
    }

    refund(id: string): boolean {
        return id.length > 0;
    }
}
"#;

        let res = compare_semantic(left, right, "typescript");
        assert_eq!(res.language, "typescript");

        let find = |name: &str| {
            res.flat_entries
                .iter()
                .find(|e| e.name == name)
                .unwrap_or_else(|| panic!("missing symbol {name}"))
        };

        assert_eq!(find("Order").change, SemanticChangeKind::CosmeticOnly);
        assert_eq!(find("formatOrder").change, SemanticChangeKind::Unchanged);
        assert_eq!(find("computeTax").change, SemanticChangeKind::Renamed);
        assert_eq!(find("computeTax").left_name.as_deref(), Some("calculateTax"));
        assert_eq!(find("legacyHelper").change, SemanticChangeKind::Deleted);
        assert_eq!(find("PaymentService").change, SemanticChangeKind::Modified);
        assert_eq!(find("charge").change, SemanticChangeKind::Modified);
        assert_eq!(find("refund").change, SemanticChangeKind::Added);
        assert_eq!(res.summary.cosmetic_only, 1);
        assert_eq!(res.summary.renamed, 1);
        assert_eq!(res.summary.deleted, 1);
        assert_eq!(res.summary.added, 1);
    }

    #[test]
    fn rust_detects_moved_and_moved_modified_with_impl_children() {
        let left = r#"
pub struct Counter {
    value: i32,
}

impl Counter {
    pub fn inc(&mut self) {
        self.value += 1;
    }

    pub fn value(&self) -> i32 {
        self.value
    }
}

pub fn alpha(x: i32) -> i32 {
    x + 1
}

pub fn beta(y: i32) -> i32 {
    y * 2
}

pub fn gamma(z: i32) -> i32 {
    z - 3
}
"#;

        let right = r#"
pub struct Counter {
    value: i32,
}

impl Counter {
    pub fn value(&self) -> i32 {
        self.value
    }

    pub fn inc(&mut self) {
        // cosmetic note
        self.value += 1;
    }
}

pub fn beta(y: i32) -> i32 {
    y * 2
}

pub fn gamma(z: i32) -> i32 {
    z - 3
}

pub fn alpha(x: i32) -> i32 {
    x + 10
}
"#;

        let res = compare_semantic(left, right, "rust");
        let by_name = |name: &str| {
            res.flat_entries
                .iter()
                .find(|e| e.name == name)
                .unwrap_or_else(|| panic!("missing {name}"))
        };
        assert_eq!(by_name("Counter").change, SemanticChangeKind::Unchanged);
        assert_eq!(by_name("beta").change, SemanticChangeKind::Unchanged);
        assert_eq!(by_name("gamma").change, SemanticChangeKind::Unchanged);
        assert_eq!(by_name("alpha").change, SemanticChangeKind::MovedAndModified);
        assert_eq!(by_name("inc").change, SemanticChangeKind::Moved);
        assert_eq!(by_name("value").change, SemanticChangeKind::Unchanged);
    }

    #[test]
    fn python_indent_blocks_and_cosmetic_reindent() {
        let left = "def compute(items):\n  total = 0\n  for x in items:\n    total += x\n  return total\n\nclass Worker:\n  def run(self):\n    return 1\n";
        let right = "def compute(items):\n    # 4-space reindent only\n    total = 0\n    for x in items:\n        total += x\n    return total\n\nclass Worker:\n    def run(self):\n        return 2\n";
        let res = compare_semantic(left, right, "python");
        let compute = res.flat_entries.iter().find(|e| e.name == "compute").unwrap();
        let run = res.flat_entries.iter().find(|e| e.name == "run").unwrap();
        assert_eq!(compute.change, SemanticChangeKind::CosmeticOnly);
        assert_eq!(run.change, SemanticChangeKind::Modified);
    }

    #[test]
    fn go_css_sql_extraction_and_diff() {
        let go_left = "type Svc struct {\n    Port int\n}\nfunc (s *Svc) Run() int {\n    return s.Port\n}\n";
        let go_right = "type Svc struct {\n    Port int\n}\nfunc (s *Svc) Serve() int {\n    return s.Port\n}\n";
        let go_res = compare_semantic(go_left, go_right, "go");
        assert!(go_res
            .flat_entries
            .iter()
            .any(|e| e.kind == SemanticSymbolKind::Method
                && e.name == "Serve"
                && e.change == SemanticChangeKind::Renamed));

        let css_left = ".btn {\n  color: red;\n  padding: 4px;\n}\n";
        let css_right = ".btn {\n  /* primary color */\n  color:red;\n  padding:4px;\n}\n";
        let css_res = compare_semantic(css_left, css_right, "css");
        assert_eq!(css_res.flat_entries.len(), 1);
        assert_eq!(css_res.flat_entries[0].change, SemanticChangeKind::CosmeticOnly);

        let sql_left = "CREATE TABLE users (\n  id INT PRIMARY KEY,\n  name TEXT\n);\nSELECT id FROM users;\n";
        let sql_right = "CREATE TABLE users (\n  id INT PRIMARY KEY,\n  name TEXT,\n  email TEXT\n);\nSELECT id FROM users;\n";
        let sql_res = compare_semantic(sql_left, sql_right, "sql");
        assert_eq!(sql_res.flat_entries.len(), 2);
        assert_eq!(sql_res.flat_entries[0].name, "users");
        assert_eq!(sql_res.flat_entries[0].change, SemanticChangeKind::Modified);
        assert_eq!(sql_res.flat_entries[1].change, SemanticChangeKind::Unchanged);
    }

    #[test]
    fn json_yaml_toml_and_vue_sections() {
        let json_l = "{\n  \"name\": \"app\",\n  \"scripts\": {\n    \"test\": \"node --test\"\n  }\n}\n";
        let json_r = "{\n  \"name\": \"app\",\n  \"scripts\": {\n    \"test\": \"node --test\",\n    \"lint\": \"eslint\"\n  }\n}\n";
        let jres = compare_semantic(json_l, json_r, "json");
        assert!(jres.flat_entries.iter().any(|e| e.name == "lint" && e.change == SemanticChangeKind::Added));

        let vue_l = "<template>\n  <div>Hi</div>\n</template>\n<script setup lang=\"ts\">\nfunction greet() {\n  return 'hi';\n}\n</script>\n<style scoped>\n.box {\n  color: blue;\n}\n</style>\n";
        let vue_r = "<template>\n  <div>Hi</div>\n</template>\n<script setup lang=\"ts\">\nfunction greet() {\n  return 'hello';\n}\n</script>\n<style scoped>\n.box {\n  color: blue;\n}\n</style>\n";
        let vres = compare_semantic(vue_l, vue_r, "vue");
        assert!(vres.flat_entries.iter().any(|e| e.name == "greet" && e.change == SemanticChangeKind::Modified));
        assert!(vres.flat_entries.iter().any(|e| e.name == ".box" && e.change == SemanticChangeKind::Unchanged));
    }
}
