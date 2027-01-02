use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;

use cleardiff_core::{
    clean_display_path, decode_bytes, write_text_file, CoreError, CoreResult, LineEnding,
};
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    is_xlsx_plain_number, read_table_file_bounded, LoadedTable, TableCellEdit, TableEditResult,
    TableStructuralEdit, MAX_TABLE_CELLS, MAX_TABLE_COLS, MAX_TABLE_ROWS,
};

const MAX_MARKDOWN_TABLES: usize = 256;
const MAX_SQL_DUMP_TABLES: usize = 1_024;

/// One JSONL/NDJSON line deserialized while preserving the exact source key order of JSON objects
/// without requiring `serde_json/preserve_order`.
enum OrderedJsonLine {
    Object(Vec<(String, serde_json::Value)>),
    Array(Vec<serde_json::Value>),
    Scalar(serde_json::Value),
}

impl<'de> Deserialize<'de> for OrderedJsonLine {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct LineVisitor;

        impl<'de> Visitor<'de> for LineVisitor {
            type Value = OrderedJsonLine;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a valid JSON value")
            }

            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(OrderedJsonLine::Scalar(serde_json::Value::Bool(v)))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(OrderedJsonLine::Scalar(serde_json::Value::from(v)))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(OrderedJsonLine::Scalar(serde_json::Value::from(v)))
            }

            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                Ok(OrderedJsonLine::Scalar(serde_json::Value::from(v)))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(OrderedJsonLine::Scalar(serde_json::Value::String(
                    v.to_string(),
                )))
            }

            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(OrderedJsonLine::Scalar(serde_json::Value::String(v)))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(OrderedJsonLine::Scalar(serde_json::Value::Null))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(OrderedJsonLine::Scalar(serde_json::Value::Null))
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut items = Vec::new();
                while let Some(v) = seq.next_element::<serde_json::Value>()? {
                    if items.len() >= MAX_TABLE_COLS {
                        return Err(de::Error::custom(format!(
                            "JSONL array exceeds {MAX_TABLE_COLS} columns"
                        )));
                    }
                    items.push(v);
                }
                Ok(OrderedJsonLine::Array(items))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut entries = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, serde_json::Value>()? {
                    entries.push((k, v));
                }
                Ok(OrderedJsonLine::Object(entries))
            }
        }

        deserializer.deserialize_any(LineVisitor)
    }
}

/// One extracted Markdown GFM pipe table (`| col1 | col2 |`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedMarkdownTable {
    pub name: String,
    pub rows: Vec<Vec<String>>,
}

/// One table extracted from a `.sql` dump (`CREATE TABLE` column hints + `INSERT INTO ... VALUES`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedSqlTable {
    pub name: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

pub(crate) fn is_jsonl_ext(ext: &str) -> bool {
    matches!(ext, "jsonl" | "ndjson")
}

pub(crate) fn is_markdown_ext(ext: &str) -> bool {
    matches!(ext, "md" | "markdown")
}

pub(crate) fn is_sql_ext(ext: &str) -> bool {
    ext == "sql"
}

pub(crate) fn is_jsonl_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| is_jsonl_ext(&e.to_ascii_lowercase()))
}

pub(crate) fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| is_markdown_ext(&e.to_ascii_lowercase()))
}

// ---------------------------------------------------------------------------
// JSONL / NDJSON loader
// ---------------------------------------------------------------------------

/// Loads a newline-delimited JSON (`.jsonl` / `.ndjson`) table.
///
/// Each non-empty line is parsed as a JSON object (union of keys across all lines preserved in
/// first-seen insertion order) or a JSON array.
pub fn load_jsonl_table_from_text(text: &str) -> CoreResult<LoadedTable> {
    let mut parsed_lines: Vec<OrderedJsonLine> = Vec::new();
    for (line_idx, raw_line) in text.lines().enumerate() {
        let trimmed = raw_line.trim().trim_start_matches('\u{FEFF}');
        if trimmed.is_empty() {
            continue;
        }
        if parsed_lines.len() >= MAX_TABLE_ROWS {
            return Err(CoreError::FileTooLarge(format!(
                "JSONL 表格行数超过上限 {MAX_TABLE_ROWS} 行 (Table exceeds {MAX_TABLE_ROWS} rows)"
            )));
        }
        let val: OrderedJsonLine = serde_json::from_str(trimmed).map_err(|e| {
            CoreError::ParseError(format!(
                "JSONL 第 {} 行解析失败: {e} / Failed to parse JSONL line {}",
                line_idx + 1,
                line_idx + 1
            ))
        })?;
        parsed_lines.push(val);
    }

    if parsed_lines.is_empty() {
        return Ok(LoadedTable {
            headers: Vec::new(),
            rows: Vec::new(),
            sheets: Vec::new(),
            active_sheet: None,
        });
    }

    let mut header_order: Vec<String> = Vec::new();
    let mut header_seen: HashSet<String> = HashSet::new();
    for val in &parsed_lines {
        if let OrderedJsonLine::Object(entries) = val {
            for (k, _) in entries {
                if header_seen.insert(k.clone()) {
                    if header_order.len() >= MAX_TABLE_COLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "JSONL 表格列数超过上限 {MAX_TABLE_COLS} 列 (Table exceeds {MAX_TABLE_COLS} columns)"
                        )));
                    }
                    header_order.push(k.clone());
                }
            }
        }
    }

    let mut total_cells = 0usize;
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(parsed_lines.len());
    for val in &parsed_lines {
        match val {
            OrderedJsonLine::Object(entries) => {
                total_cells = total_cells.saturating_add(header_order.len());
                if total_cells > MAX_TABLE_CELLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "JSONL 表格单元格总数超过上限 {MAX_TABLE_CELLS} (Table exceeds {MAX_TABLE_CELLS} cells)"
                    )));
                }
                let mut map: HashMap<&str, &serde_json::Value> =
                    HashMap::with_capacity(entries.len());
                for (k, v) in entries {
                    map.insert(k.as_str(), v);
                }
                let row = header_order
                    .iter()
                    .map(|k| match map.get(k.as_str()).copied() {
                        None | Some(serde_json::Value::Null) => String::new(),
                        Some(serde_json::Value::String(s)) => s.clone(),
                        Some(other) => other.to_string(),
                    })
                    .collect();
                rows.push(row);
            }
            OrderedJsonLine::Array(arr) => {
                if arr.len() > MAX_TABLE_COLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "JSONL 表格列数 ({}) 超过上限 {MAX_TABLE_COLS} 列",
                        arr.len()
                    )));
                }
                total_cells = total_cells.saturating_add(arr.len());
                if total_cells > MAX_TABLE_CELLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "JSONL 表格单元格总数超过上限 {MAX_TABLE_CELLS}"
                    )));
                }
                let row = arr
                    .iter()
                    .map(|v| match v {
                        serde_json::Value::Null => String::new(),
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .collect();
                rows.push(row);
            }
            OrderedJsonLine::Scalar(other) => {
                total_cells = total_cells.saturating_add(1);
                if total_cells > MAX_TABLE_CELLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "JSONL 表格单元格总数超过上限 {MAX_TABLE_CELLS}"
                    )));
                }
                let s = match other {
                    serde_json::Value::Null => String::new(),
                    serde_json::Value::String(s) => s.clone(),
                    v => v.to_string(),
                };
                rows.push(vec![s]);
            }
        }
    }

    if header_order.is_empty() {
        let max_c = rows.iter().map(Vec::len).max().unwrap_or(0);
        header_order = (0..max_c).map(|i| format!("Col {}", i + 1)).collect();
    }

    Ok(LoadedTable {
        headers: header_order,
        rows,
        sheets: Vec::new(),
        active_sheet: None,
    })
}

// ---------------------------------------------------------------------------
// Markdown pipe table loader (.md / .markdown)
// ---------------------------------------------------------------------------

/// Splits a single Markdown pipe-table row into trimmed cells, honoring escaped pipes `\|`.
fn split_markdown_pipe_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // Strip at most one leading `|` and one unescaped trailing `|`.
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = strip_unescaped_trailing_pipe(inner);

    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next) = chars.peek() {
                if next == '|' || next == '\\' {
                    current.push(next);
                    chars.next();
                    continue;
                }
            }
            current.push(ch);
        } else if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());
    cells
}

fn strip_unescaped_trailing_pipe(s: &str) -> &str {
    if !s.ends_with('|') {
        return s;
    }
    let before = &s[..s.len() - 1];
    let backslashes = before.bytes().rev().take_while(|&b| b == b'\\').count();
    if backslashes % 2 == 1 {
        s
    } else {
        before
    }
}

fn is_markdown_separator_cell(cell: &str) -> bool {
    let t = cell.trim();
    if t.is_empty() {
        return false;
    }
    let core = t.strip_prefix(':').unwrap_or(t);
    let core = core.strip_suffix(':').unwrap_or(core);
    !core.is_empty() && core.bytes().all(|b| b == b'-')
}

fn is_markdown_separator_row(line: &str) -> Option<usize> {
    let trimmed = line.trim();
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return None;
    }
    let cells = split_markdown_pipe_row(trimmed);
    if cells.is_empty() {
        return None;
    }
    if cells.iter().all(|c| is_markdown_separator_cell(c)) {
        Some(cells.len())
    } else {
        None
    }
}

fn is_fence_delimiter(trimmed: &str) -> Option<char> {
    if trimmed.starts_with("```") {
        Some('`')
    } else if trimmed.starts_with("~~~") {
        Some('~')
    } else {
        None
    }
}

/// Returns `true` when `text` contains at least one valid GFM Markdown pipe table.
pub fn looks_like_markdown_table(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    let mut in_fence: Option<char> = None;
    let mut i = 0usize;
    while i + 1 < lines.len() {
        let trimmed = lines[i].trim();
        if let Some(fc) = is_fence_delimiter(trimmed) {
            if in_fence == Some(fc) {
                in_fence = None;
            } else if in_fence.is_none() {
                in_fence = Some(fc);
            }
            i += 1;
            continue;
        }
        if in_fence.is_some() {
            i += 1;
            continue;
        }
        if trimmed.contains('|') {
            if let Some(sep_cols) = is_markdown_separator_row(lines[i + 1]) {
                let hdr_cells = split_markdown_pipe_row(trimmed);
                if hdr_cells.len() == sep_cols && !hdr_cells.is_empty() {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

#[derive(Debug, Clone)]
struct LocatedMarkdownTable {
    name: String,
    start_line: usize,
    end_line_excl: usize,
    indent: String,
    alignments: Vec<String>,
    rows: Vec<Vec<String>>,
}

fn locate_markdown_tables(lines: &[&str]) -> CoreResult<Vec<LocatedMarkdownTable>> {
    let mut tables: Vec<LocatedMarkdownTable> = Vec::new();
    let mut in_fence: Option<char> = None;
    let mut i = 0usize;

    while i + 1 < lines.len() {
        let trimmed = lines[i].trim();
        if let Some(fc) = is_fence_delimiter(trimmed) {
            if in_fence == Some(fc) {
                in_fence = None;
            } else if in_fence.is_none() {
                in_fence = Some(fc);
            }
            i += 1;
            continue;
        }
        if in_fence.is_some() {
            i += 1;
            continue;
        }

        if trimmed.contains('|') {
            if let Some(sep_cols) = is_markdown_separator_row(lines[i + 1]) {
                let header_cells = split_markdown_pipe_row(trimmed);
                if header_cells.len() == sep_cols && !header_cells.is_empty() {
                    if tables.len() >= MAX_MARKDOWN_TABLES {
                        return Err(CoreError::FileTooLarge(format!(
                            "Markdown 文档表格数量超过上限 {MAX_MARKDOWN_TABLES}"
                        )));
                    }
                    if header_cells.len() > MAX_TABLE_COLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "Markdown 表格列数 ({}) 超过上限 {MAX_TABLE_COLS} 列",
                            header_cells.len()
                        )));
                    }

                    let indent_len = lines[i].len() - lines[i].trim_start().len();
                    let indent = lines[i][..indent_len].to_string();
                    let alignments = split_markdown_pipe_row(lines[i + 1]);

                    let mut rows: Vec<Vec<String>> = vec![header_cells];
                    let mut total_cells = rows[0].len();
                    let mut j = i + 2;
                    while j < lines.len() {
                        let row_line = lines[j].trim();
                        if row_line.is_empty()
                            || is_fence_delimiter(row_line).is_some()
                            || !row_line.contains('|')
                        {
                            break;
                        }
                        // Stop if a new heading or separator line starts unexpectedly
                        if row_line.starts_with('#') {
                            break;
                        }
                        if rows.len() > MAX_TABLE_ROWS {
                            return Err(CoreError::FileTooLarge(format!(
                                "Markdown 表格行数超过上限 {MAX_TABLE_ROWS} 行"
                            )));
                        }
                        let mut cells = split_markdown_pipe_row(row_line);
                        if cells.len() > MAX_TABLE_COLS {
                            return Err(CoreError::FileTooLarge(format!(
                                "Markdown 表格列数 ({}) 超过上限 {MAX_TABLE_COLS} 列",
                                cells.len()
                            )));
                        }
                        if cells.len() < sep_cols {
                            cells.resize(sep_cols, String::new());
                        }
                        total_cells = total_cells.saturating_add(cells.len());
                        if total_cells > MAX_TABLE_CELLS {
                            return Err(CoreError::FileTooLarge(format!(
                                "Markdown 表格单元格总数超过上限 {MAX_TABLE_CELLS}"
                            )));
                        }
                        rows.push(cells);
                        j += 1;
                    }

                    tables.push(LocatedMarkdownTable {
                        name: format!("Table {}", tables.len() + 1),
                        start_line: i,
                        end_line_excl: j,
                        indent,
                        alignments,
                        rows,
                    });
                    i = j;
                    continue;
                }
            }
        }
        i += 1;
    }

    Ok(tables)
}

/// Extracts all GFM Markdown pipe tables from `text`, naming them `Table 1`, `Table 2`, ...
pub fn parse_markdown_tables(text: &str) -> CoreResult<Vec<ParsedMarkdownTable>> {
    let lines: Vec<&str> = text.lines().collect();
    let located = locate_markdown_tables(&lines)?;
    Ok(located
        .into_iter()
        .map(|t| ParsedMarkdownTable {
            name: t.name,
            rows: t.rows,
        })
        .collect())
}

pub(crate) fn table_from_parsed_markdown(
    tables: &[ParsedMarkdownTable],
    sheet_opt: Option<&str>,
    has_header: bool,
) -> LoadedTable {
    if tables.is_empty() {
        return LoadedTable {
            headers: Vec::new(),
            rows: Vec::new(),
            sheets: Vec::new(),
            active_sheet: None,
        };
    }
    let sheets: Vec<String> = tables.iter().map(|t| t.name.clone()).collect();
    let selected = sheet_opt
        .and_then(|wanted| tables.iter().find(|t| t.name == wanted))
        .unwrap_or(&tables[0]);

    let all_rows = selected.rows.clone();
    if all_rows.is_empty() {
        return LoadedTable {
            headers: Vec::new(),
            rows: Vec::new(),
            sheets,
            active_sheet: Some(selected.name.clone()),
        };
    }

    let (headers, rows) = if has_header {
        let mut it = all_rows.into_iter();
        let h = it.next().unwrap_or_default();
        (h, it.collect())
    } else {
        let max_cols = all_rows.iter().map(Vec::len).max().unwrap_or(0);
        let h = (0..max_cols).map(|i| format!("Col {}", i + 1)).collect();
        (h, all_rows)
    };

    LoadedTable {
        headers,
        rows,
        sheets,
        active_sheet: Some(selected.name.clone()),
    }
}

/// Loads one named Markdown pipe table (`Table 1`, `Table 2`, ...) or the first table from text.
pub fn load_markdown_table_from_text(
    text: &str,
    sheet_opt: Option<&str>,
    has_header: bool,
) -> CoreResult<LoadedTable> {
    let tables = parse_markdown_tables(text)?;
    Ok(table_from_parsed_markdown(&tables, sheet_opt, has_header))
}

// ---------------------------------------------------------------------------
// Fixed-width column loader
// ---------------------------------------------------------------------------

/// Splits each non-empty line by character widths (`widths`) safely on UTF-8 char boundaries.
pub fn load_fixed_width_table_from_text(
    text: &str,
    widths: &[usize],
    has_header: bool,
) -> CoreResult<LoadedTable> {
    if widths.is_empty() {
        return Err(CoreError::InvalidInput(
            "固定列宽列表不能为空 / Fixed column widths must not be empty".into(),
        ));
    }
    if widths.len() > MAX_TABLE_COLS {
        return Err(CoreError::FileTooLarge(format!(
            "固定列宽列数 ({}) 超过上限 {MAX_TABLE_COLS} 列",
            widths.len()
        )));
    }

    let row_limit = MAX_TABLE_ROWS + usize::from(has_header);
    let mut all_rows: Vec<Vec<String>> = Vec::new();
    let mut total_cells = 0usize;

    for raw_line in text.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            continue;
        }
        if all_rows.len() >= row_limit {
            return Err(CoreError::FileTooLarge(format!(
                "表格行数超过上限 {MAX_TABLE_ROWS} 行 (Table exceeds {MAX_TABLE_ROWS} rows)"
            )));
        }
        total_cells = total_cells.saturating_add(widths.len());
        if total_cells > MAX_TABLE_CELLS {
            return Err(CoreError::FileTooLarge(format!(
                "表格单元格总数超过上限 {MAX_TABLE_CELLS} (Table exceeds {MAX_TABLE_CELLS} cells)"
            )));
        }

        let mut chars = line.chars();
        let mut row = Vec::with_capacity(widths.len());
        for &w in widths {
            let mut field = String::new();
            for _ in 0..w {
                if let Some(ch) = chars.next() {
                    field.push(ch);
                } else {
                    break;
                }
            }
            row.push(field.trim().to_string());
        }
        all_rows.push(row);
    }

    if all_rows.is_empty() {
        return Ok(LoadedTable {
            headers: Vec::new(),
            rows: Vec::new(),
            sheets: Vec::new(),
            active_sheet: None,
        });
    }

    let (headers, rows) = if has_header {
        let mut it = all_rows.into_iter();
        let h = it.next().unwrap_or_default();
        (h, it.collect())
    } else {
        let h = (0..widths.len())
            .map(|i| format!("Col {}", i + 1))
            .collect();
        (h, all_rows)
    };

    Ok(LoadedTable {
        headers,
        rows,
        sheets: Vec::new(),
        active_sheet: None,
    })
}

// ---------------------------------------------------------------------------
// SQL INSERT dump loader (.sql)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum SqlDumpTok {
    Ident(String, bool), // (text, was_quoted)
    Str(String),
    HexBlob(String),
    LParen,
    RParen,
    Comma,
    Dot,
    Semi,
    Other(String),
}

fn tokenize_sql_dump(text: &str) -> Vec<SqlDumpTok> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comments: `-- ...` or `# ...`
        if (b == b'-' && i + 1 < len && bytes[i + 1] == b'-') || b == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // PostgreSQL escape string `E'...'` or hex blob `X'...'`
        if matches!(b, b'E' | b'e' | b'X' | b'x') && i + 1 < len && bytes[i + 1] == b'\'' {
            let is_hex = matches!(b, b'X' | b'x');
            i += 2;
            let mut buf = String::new();
            while i < len {
                let c = bytes[i];
                if !is_hex && c == b'\\' && i + 1 < len {
                    match bytes[i + 1] {
                        b'n' => buf.push('\n'),
                        b'r' => buf.push('\r'),
                        b't' => buf.push('\t'),
                        b'\\' => buf.push('\\'),
                        b'\'' => buf.push('\''),
                        b'"' => buf.push('"'),
                        b'0' => buf.push('\0'),
                        other => buf.push(other as char),
                    }
                    i += 2;
                    continue;
                }
                if c == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        buf.push('\'');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let ch = text[i..].chars().next().unwrap_or('\0');
                buf.push(ch);
                i += ch.len_utf8();
            }
            if is_hex {
                tokens.push(SqlDumpTok::HexBlob(format!("0x{buf}")));
            } else {
                tokens.push(SqlDumpTok::Str(buf));
            }
            continue;
        }
        // Standard SQL single-quoted string `'...'` (with `''` and safe MySQL `\'` handling)
        if b == b'\'' {
            i += 1;
            let mut buf = String::new();
            while i < len {
                let c = bytes[i];
                if c == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        buf.push('\'');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                if c == b'\\' && i + 1 < len {
                    let next = bytes[i + 1];
                    // Handle MySQL-style `\'` when not immediately terminating a value
                    if next == b'\'' {
                        let after = bytes.get(i + 2).copied();
                        let looks_like_closing = matches!(
                            after,
                            None | Some(b',') | Some(b')') | Some(b';') | Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n')
                        );
                        if !looks_like_closing {
                            buf.push('\'');
                            i += 2;
                            continue;
                        }
                    } else if next == b'\\' {
                        buf.push('\\');
                        i += 2;
                        continue;
                    }
                }
                let ch = text[i..].chars().next().unwrap_or('\0');
                buf.push(ch);
                i += ch.len_utf8();
            }
            tokens.push(SqlDumpTok::Str(buf));
            continue;
        }
        // Quoted identifiers: `"..."` or `` `...` ``
        if b == b'"' || b == b'`' {
            let quote = b;
            i += 1;
            let mut buf = String::new();
            while i < len {
                if bytes[i] == quote {
                    if i + 1 < len && bytes[i + 1] == quote {
                        buf.push(quote as char);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let ch = text[i..].chars().next().unwrap_or('\0');
                buf.push(ch);
                i += ch.len_utf8();
            }
            tokens.push(SqlDumpTok::Ident(buf, true));
            continue;
        }
        // Bracket-quoted identifier `[...]`
        if b == b'[' {
            i += 1;
            let start = i;
            while i < len && bytes[i] != b']' {
                i += 1;
            }
            let inner = text[start..i].to_string();
            if i < len {
                i += 1;
            }
            tokens.push(SqlDumpTok::Ident(inner, true));
            continue;
        }
        match b {
            b'(' => {
                tokens.push(SqlDumpTok::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(SqlDumpTok::RParen);
                i += 1;
            }
            b',' => {
                tokens.push(SqlDumpTok::Comma);
                i += 1;
            }
            b'.' => {
                tokens.push(SqlDumpTok::Dot);
                i += 1;
            }
            b';' => {
                tokens.push(SqlDumpTok::Semi);
                i += 1;
            }
            _ => {
                // Signed number or bare word/operator
                let start = i;
                if matches!(b, b'+' | b'-')
                    && i + 1 < len
                    && (bytes[i + 1].is_ascii_digit() || bytes[i + 1] == b'.')
                {
                    i += 1;
                    while i < len
                        && (bytes[i].is_ascii_alphanumeric()
                            || bytes[i] == b'.'
                            || (matches!(bytes[i], b'+' | b'-')
                                && i > start + 1
                                && matches!(bytes[i - 1], b'e' | b'E')))
                    {
                        i += 1;
                    }
                    tokens.push(SqlDumpTok::Other(text[start..i].to_string()));
                } else if b.is_ascii_digit() {
                    while i < len
                        && (bytes[i].is_ascii_alphanumeric()
                            || bytes[i] == b'.'
                            || (matches!(bytes[i], b'+' | b'-')
                                && i > start
                                && matches!(bytes[i - 1], b'e' | b'E')))
                    {
                        i += 1;
                    }
                    tokens.push(SqlDumpTok::Other(text[start..i].to_string()));
                } else {
                    let first_ch = text[i..].chars().next().unwrap_or('\0');
                    if first_ch.is_alphabetic() || first_ch == '_' {
                        i += first_ch.len_utf8();
                        while i < len {
                            let c = text[i..].chars().next().unwrap_or('\0');
                            if c.is_alphanumeric() || c == '_' || c == '$' {
                                i += c.len_utf8();
                            } else {
                                break;
                            }
                        }
                        tokens.push(SqlDumpTok::Ident(text[start..i].to_string(), false));
                    } else {
                        i += first_ch.len_utf8();
                        tokens.push(SqlDumpTok::Other(first_ch.to_string()));
                    }
                }
            }
        }
    }

    tokens
}

fn tok_is_kw(tok: &SqlDumpTok, kw: &str) -> bool {
    matches!(tok, SqlDumpTok::Ident(s, false) if s.eq_ignore_ascii_case(kw))
}

fn parse_qualified_table_name(tokens: &[SqlDumpTok], pos: &mut usize) -> Option<String> {
    let first = match tokens.get(*pos)? {
        SqlDumpTok::Ident(s, _) => {
            *pos += 1;
            s.clone()
        }
        _ => return None,
    };
    let mut name = first;
    while matches!(tokens.get(*pos), Some(SqlDumpTok::Dot)) {
        *pos += 1;
        if let Some(SqlDumpTok::Ident(next, _)) = tokens.get(*pos) {
            name = next.clone();
            *pos += 1;
        } else {
            break;
        }
    }
    Some(name)
}

fn extract_sql_dump_create_table_columns(tokens: &[SqlDumpTok], open_paren: usize) -> Vec<String> {
    let mut depth = 0usize;
    let mut close_paren = None;
    for (idx, tok) in tokens.iter().enumerate().skip(open_paren) {
        match tok {
            SqlDumpTok::LParen => depth += 1,
            SqlDumpTok::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close_paren = Some(idx);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(close_idx) = close_paren else {
        return Vec::new();
    };
    let inner = &tokens[open_paren + 1..close_idx];
    let mut cols = Vec::new();
    let mut item_start = 0usize;
    let mut d = 0usize;
    for (idx, tok) in inner.iter().enumerate() {
        match tok {
            SqlDumpTok::LParen => d += 1,
            SqlDumpTok::RParen => d = d.saturating_sub(1),
            SqlDumpTok::Comma if d == 0 => {
                if let Some(col) = extract_col_name_from_slice(&inner[item_start..idx]) {
                    cols.push(col);
                }
                item_start = idx + 1;
            }
            _ => {}
        }
    }
    if item_start < inner.len() {
        if let Some(col) = extract_col_name_from_slice(&inner[item_start..]) {
            cols.push(col);
        }
    }
    cols
}

fn extract_col_name_from_slice(slice: &[SqlDumpTok]) -> Option<String> {
    let first = slice.first()?;
    match first {
        SqlDumpTok::Ident(name, quoted) => {
            if !quoted
                && matches!(
                    name.to_ascii_uppercase().as_str(),
                    "CONSTRAINT"
                        | "PRIMARY"
                        | "UNIQUE"
                        | "CHECK"
                        | "FOREIGN"
                        | "KEY"
                        | "INDEX"
                        | "FULLTEXT"
                        | "SPATIAL"
                )
            {
                return None;
            }
            Some(name.clone())
        }
        _ => None,
    }
}

fn format_sql_value_tokens(slice: &[SqlDumpTok]) -> String {
    if slice.is_empty() {
        return String::new();
    }
    if slice.len() == 1 {
        return match &slice[0] {
            SqlDumpTok::Str(s) => s.clone(),
            SqlDumpTok::HexBlob(h) => h.clone(),
            SqlDumpTok::Ident(s, false) if s.eq_ignore_ascii_case("NULL") => String::new(),
            SqlDumpTok::Ident(s, false) if s.eq_ignore_ascii_case("TRUE") => "true".to_string(),
            SqlDumpTok::Ident(s, false) if s.eq_ignore_ascii_case("FALSE") => "false".to_string(),
            SqlDumpTok::Ident(s, _) | SqlDumpTok::Other(s) => s.clone(),
            SqlDumpTok::LParen => "(".to_string(),
            SqlDumpTok::RParen => ")".to_string(),
            SqlDumpTok::Comma => ",".to_string(),
            SqlDumpTok::Dot => ".".to_string(),
            SqlDumpTok::Semi => ";".to_string(),
        };
    }
    // Handle unary `-` / `+` followed by a numeric token (when separated by whitespace)
    if slice.len() == 2 {
        if let (SqlDumpTok::Other(sign), SqlDumpTok::Other(num)) = (&slice[0], &slice[1]) {
            if (sign == "-" || sign == "+") && num.as_bytes().first().is_some_and(u8::is_ascii_digit)
            {
                return format!("{sign}{num}");
            }
        }
    }
    let mut out = String::new();
    for (idx, tok) in slice.iter().enumerate() {
        let s = match tok {
            SqlDumpTok::Str(v) => format!("'{}'", v.replace('\'', "''")),
            SqlDumpTok::HexBlob(h) => h.clone(),
            SqlDumpTok::Ident(v, _) | SqlDumpTok::Other(v) => v.clone(),
            SqlDumpTok::LParen => "(".to_string(),
            SqlDumpTok::RParen => ")".to_string(),
            SqlDumpTok::Comma => ",".to_string(),
            SqlDumpTok::Dot => ".".to_string(),
            SqlDumpTok::Semi => ";".to_string(),
        };
        if idx > 0
            && !matches!(
                tok,
                SqlDumpTok::LParen | SqlDumpTok::RParen | SqlDumpTok::Comma | SqlDumpTok::Dot
            )
            && !matches!(slice[idx - 1], SqlDumpTok::LParen | SqlDumpTok::Dot)
        {
            out.push(' ');
        }
        out.push_str(&s);
    }
    out.trim().to_string()
}

/// Parses a standard SQL dump file (`.sql`), extracting `CREATE TABLE` column hints and all
/// `INSERT INTO [schema.]tbl [(c1, c2)] VALUES (...), (...);` rows across multiple tables.
pub fn load_sql_dump_tables_from_text(text: &str) -> CoreResult<Vec<ParsedSqlTable>> {
    let tokens = tokenize_sql_dump(text);
    let mut tables: Vec<ParsedSqlTable> = Vec::new();
    let mut table_index_ci: HashMap<String, usize> = HashMap::new();
    let mut total_cells = 0usize;

    let get_or_create_table = |name: &str,
                               tables: &mut Vec<ParsedSqlTable>,
                               table_index_ci: &mut HashMap<String, usize>|
     -> CoreResult<usize> {
        let key = name.to_ascii_lowercase();
        if let Some(&idx) = table_index_ci.get(&key) {
            return Ok(idx);
        }
        if tables.len() >= MAX_SQL_DUMP_TABLES {
            return Err(CoreError::FileTooLarge(format!(
                "SQL 转储数据表数量超过上限 {MAX_SQL_DUMP_TABLES}"
            )));
        }
        let idx = tables.len();
        tables.push(ParsedSqlTable {
            name: name.to_string(),
            headers: Vec::new(),
            rows: Vec::new(),
        });
        table_index_ci.insert(key, idx);
        Ok(idx)
    };

    // Split token stream into `;`-delimited statements
    let mut stmt_start = 0usize;
    let total_toks = tokens.len();
    while stmt_start < total_toks {
        let mut stmt_end = stmt_start;
        while stmt_end < total_toks && !matches!(tokens[stmt_end], SqlDumpTok::Semi) {
            stmt_end += 1;
        }
        let stmt = &tokens[stmt_start..stmt_end];
        stmt_start = stmt_end + 1;
        if stmt.is_empty() {
            continue;
        }

        // 1. CREATE [TEMP|TEMPORARY] TABLE [IF NOT EXISTS] [schema.]tbl (...)
        if tok_is_kw(&stmt[0], "CREATE") {
            let mut p = 1usize;
            if stmt
                .get(p)
                .is_some_and(|t| tok_is_kw(t, "TEMP") || tok_is_kw(t, "TEMPORARY"))
            {
                p += 1;
            }
            if stmt.get(p).is_some_and(|t| tok_is_kw(t, "TABLE")) {
                p += 1;
                if stmt.get(p).is_some_and(|t| tok_is_kw(t, "IF"))
                    && stmt.get(p + 1).is_some_and(|t| tok_is_kw(t, "NOT"))
                    && stmt.get(p + 2).is_some_and(|t| tok_is_kw(t, "EXISTS"))
                {
                    p += 3;
                }
                if let Some(tbl_name) = parse_qualified_table_name(stmt, &mut p) {
                    if let Some(open_rel) =
                        stmt[p..].iter().position(|t| matches!(t, SqlDumpTok::LParen))
                    {
                        let cols = extract_sql_dump_create_table_columns(stmt, p + open_rel);
                        if cols.len() > MAX_TABLE_COLS {
                            return Err(CoreError::FileTooLarge(format!(
                                "SQL 表 {tbl_name} 列数 ({}) 超过上限 {MAX_TABLE_COLS} 列",
                                cols.len()
                            )));
                        }
                        let tidx = get_or_create_table(&tbl_name, &mut tables, &mut table_index_ci)?;
                        if tables[tidx].headers.is_empty() && !cols.is_empty() {
                            tables[tidx].headers = cols;
                        }
                    }
                }
            }
            continue;
        }

        // 2. INSERT [OR <conflict>|IGNORE] INTO [schema.]tbl [(cols)] VALUES (...), (...)
        //    or REPLACE INTO [schema.]tbl [(cols)] VALUES (...), (...)
        let is_insert = tok_is_kw(&stmt[0], "INSERT");
        let is_replace = tok_is_kw(&stmt[0], "REPLACE");
        if !is_insert && !is_replace {
            continue;
        }
        let mut p = 1usize;
        if is_insert {
            if stmt.get(p).is_some_and(|t| tok_is_kw(t, "OR")) {
                p += 2; // OR IGNORE / OR REPLACE / OR ABORT / ...
            } else if stmt.get(p).is_some_and(|t| tok_is_kw(t, "IGNORE")) {
                p += 1;
            }
        }
        if stmt.get(p).is_some_and(|t| tok_is_kw(t, "INTO")) {
            p += 1;
        }
        let Some(tbl_name) = parse_qualified_table_name(stmt, &mut p) else {
            continue;
        };

        // Optional column list: `(c1, c2, ...)`
        let mut explicit_cols: Option<Vec<String>> = None;
        if matches!(stmt.get(p), Some(SqlDumpTok::LParen)) {
            p += 1;
            let mut cols = Vec::new();
            while p < stmt.len() && !matches!(stmt[p], SqlDumpTok::RParen) {
                if let SqlDumpTok::Ident(c, _) = &stmt[p] {
                    cols.push(c.clone());
                }
                p += 1;
            }
            if matches!(stmt.get(p), Some(SqlDumpTok::RParen)) {
                p += 1;
            }
            if cols.len() > MAX_TABLE_COLS {
                return Err(CoreError::FileTooLarge(format!(
                    "SQL 表 {tbl_name} 列数 ({}) 超过上限 {MAX_TABLE_COLS} 列",
                    cols.len()
                )));
            }
            explicit_cols = Some(cols);
        }

        // Expect `VALUES` / `VALUE`
        if !stmt
            .get(p)
            .is_some_and(|t| tok_is_kw(t, "VALUES") || tok_is_kw(t, "VALUE"))
        {
            continue;
        }
        p += 1;

        let tidx = get_or_create_table(&tbl_name, &mut tables, &mut table_index_ci)?;

        // Map explicit column names into `tables[tidx].headers`
        let col_map: Option<Vec<usize>> = if let Some(ref cols) = explicit_cols {
            let tbl = &mut tables[tidx];
            let mut mapping = Vec::with_capacity(cols.len());
            for c in cols {
                if let Some(existing_pos) = tbl
                    .headers
                    .iter()
                    .position(|h| h.eq_ignore_ascii_case(c))
                {
                    mapping.push(existing_pos);
                } else {
                    if tbl.headers.len() >= MAX_TABLE_COLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "SQL 表 {tbl_name} 列数超过上限 {MAX_TABLE_COLS} 列"
                        )));
                    }
                    let new_pos = tbl.headers.len();
                    tbl.headers.push(c.clone());
                    mapping.push(new_pos);
                }
            }
            Some(mapping)
        } else {
            None
        };

        // Parse one or more `(...)` value tuples separated by `,`
        while p < stmt.len() {
            if !matches!(stmt[p], SqlDumpTok::LParen) {
                break;
            }
            p += 1; // consume `(`
            let mut values = Vec::new();
            let mut val_start = p;
            let mut depth = 1usize;
            while p < stmt.len() && depth > 0 {
                match stmt[p] {
                    SqlDumpTok::LParen => {
                        depth += 1;
                        p += 1;
                    }
                    SqlDumpTok::RParen => {
                        depth -= 1;
                        if depth == 0 {
                            values.push(format_sql_value_tokens(&stmt[val_start..p]));
                            p += 1;
                            break;
                        }
                        p += 1;
                    }
                    SqlDumpTok::Comma if depth == 1 => {
                        values.push(format_sql_value_tokens(&stmt[val_start..p]));
                        p += 1;
                        val_start = p;
                    }
                    _ => {
                        p += 1;
                    }
                }
            }

            let tbl = &mut tables[tidx];
            if tbl.rows.len() >= MAX_TABLE_ROWS {
                return Err(CoreError::FileTooLarge(format!(
                    "SQL 表 {} 行数超过上限 {MAX_TABLE_ROWS} 行",
                    tbl.name
                )));
            }

            let row = if let Some(ref mapping) = col_map {
                let mut r = vec![String::new(); tbl.headers.len()];
                for (vi, val) in values.into_iter().enumerate() {
                    if let Some(&col_idx) = mapping.get(vi) {
                        if col_idx < r.len() {
                            r[col_idx] = val;
                        }
                    }
                }
                r
            } else {
                if values.len() > MAX_TABLE_COLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "SQL 表 {} 列数 ({}) 超过上限 {MAX_TABLE_COLS} 列",
                        tbl.name,
                        values.len()
                    )));
                }
                while tbl.headers.len() < values.len() {
                    tbl.headers.push(format!("Col {}", tbl.headers.len() + 1));
                }
                let mut r = values;
                if r.len() < tbl.headers.len() {
                    r.resize(tbl.headers.len(), String::new());
                }
                r
            };

            total_cells = total_cells.saturating_add(row.len().max(1));
            if total_cells > MAX_TABLE_CELLS {
                return Err(CoreError::FileTooLarge(format!(
                    "SQL 转储单元格总数超过上限 {MAX_TABLE_CELLS}"
                )));
            }
            tbl.rows.push(row);

            if matches!(stmt.get(p), Some(SqlDumpTok::Comma)) {
                p += 1;
            } else {
                break;
            }
        }
    }

    // Pad any earlier rows if a subsequent INSERT introduced new columns
    for tbl in &mut tables {
        let width = tbl.headers.len();
        for row in &mut tbl.rows {
            if row.len() < width {
                row.resize(width, String::new());
            }
        }
    }

    Ok(tables)
}

pub(crate) fn table_from_parsed_sql(
    tables: &[ParsedSqlTable],
    sheet_opt: Option<&str>,
) -> LoadedTable {
    if tables.is_empty() {
        return LoadedTable {
            headers: Vec::new(),
            rows: Vec::new(),
            sheets: Vec::new(),
            active_sheet: None,
        };
    }
    let sheets: Vec<String> = tables.iter().map(|t| t.name.clone()).collect();
    let selected = sheet_opt
        .and_then(|wanted| {
            tables
                .iter()
                .find(|t| t.name == wanted || t.name.eq_ignore_ascii_case(wanted))
        })
        .unwrap_or(&tables[0]);
    LoadedTable {
        headers: selected.headers.clone(),
        rows: selected.rows.clone(),
        sheets,
        active_sheet: Some(selected.name.clone()),
    }
}

/// Loads one named table (or the first table) from a `.sql` dump into a [`LoadedTable`].
pub fn load_sql_dump_table_from_text(
    text: &str,
    sheet_opt: Option<&str>,
) -> CoreResult<LoadedTable> {
    let tables = load_sql_dump_tables_from_text(text)?;
    Ok(table_from_parsed_sql(&tables, sheet_opt))
}

// ---------------------------------------------------------------------------
// JSONL / NDJSON atomic edit & save write-back (preserves column order)
// ---------------------------------------------------------------------------

enum ParsedJsonlEditTable {
    Objects {
        headers: Vec<String>,
        rows: Vec<HashMap<String, Value>>,
    },
    Arrays {
        rows: Vec<Vec<Value>>,
    },
    Empty,
}

fn jsonl_value_to_cell_str(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn parse_jsonl_number_or_string(s: &str) -> Value {
    if is_xlsx_plain_number(s) {
        if let Ok(i) = s.parse::<i64>() {
            return Value::Number(serde_json::Number::from(i));
        }
        if let Ok(u) = s.parse::<u64>() {
            return Value::Number(serde_json::Number::from(u));
        }
        if let Ok(f) = s.parse::<f64>() {
            if let Some(num) = serde_json::Number::from_f64(f) {
                return Value::Number(num);
            }
        }
    }
    Value::String(s.to_string())
}

fn parse_jsonl_cell_value(new_val: &str, existing: Option<&Value>) -> Value {
    if new_val.is_empty() {
        return match existing {
            Some(Value::Null) => Value::Null,
            _ => Value::String(String::new()),
        };
    }
    match existing {
        Some(Value::String(_)) => Value::String(new_val.to_string()),
        Some(Value::Bool(_)) => match new_val {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => Value::String(new_val.to_string()),
        },
        Some(Value::Number(_)) => parse_jsonl_number_or_string(new_val),
        _ => {
            if new_val == "true" {
                Value::Bool(true)
            } else if new_val == "false" {
                Value::Bool(false)
            } else if is_xlsx_plain_number(new_val) {
                parse_jsonl_number_or_string(new_val)
            } else {
                Value::String(new_val.to_string())
            }
        }
    }
}

fn unique_jsonl_header(headers: &[String], candidate: &str, fallback_col: usize) -> String {
    let base = if candidate.trim().is_empty() {
        format!("Col {}", fallback_col + 1)
    } else {
        candidate.to_string()
    };
    if !headers.contains(&base) {
        return base;
    }
    let mut n = 2usize;
    loop {
        let next = format!("{base}_{n}");
        if !headers.contains(&next) {
            return next;
        }
        n += 1;
    }
}

fn parse_jsonl_table_for_edit(text: &str) -> CoreResult<ParsedJsonlEditTable> {
    let mut parsed_lines: Vec<OrderedJsonLine> = Vec::new();
    for (line_idx, raw_line) in text.lines().enumerate() {
        let trimmed = raw_line.trim().trim_start_matches('\u{FEFF}');
        if trimmed.is_empty() {
            continue;
        }
        if parsed_lines.len() >= MAX_TABLE_ROWS {
            return Err(CoreError::FileTooLarge(format!(
                "JSONL 表格行数超过上限 {MAX_TABLE_ROWS} 行"
            )));
        }
        let val: OrderedJsonLine = serde_json::from_str(trimmed).map_err(|e| {
            CoreError::ParseError(format!(
                "JSONL 第 {} 行解析失败: {e} / Failed to parse JSONL line {}",
                line_idx + 1,
                line_idx + 1
            ))
        })?;
        parsed_lines.push(val);
    }

    if parsed_lines.is_empty() {
        return Ok(ParsedJsonlEditTable::Empty);
    }

    let has_objects = parsed_lines
        .iter()
        .any(|l| matches!(l, OrderedJsonLine::Object(_)));
    let has_arrays = parsed_lines
        .iter()
        .any(|l| matches!(l, OrderedJsonLine::Array(_)));
    let has_scalars = parsed_lines
        .iter()
        .any(|l| matches!(l, OrderedJsonLine::Scalar(_)));

    if has_objects && !has_arrays && !has_scalars {
        let mut headers: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut rows: Vec<HashMap<String, Value>> = Vec::with_capacity(parsed_lines.len());
        for line in parsed_lines {
            if let OrderedJsonLine::Object(entries) = line {
                let mut row_map = HashMap::with_capacity(entries.len());
                for (k, v) in entries {
                    if seen.insert(k.clone()) {
                        if headers.len() >= MAX_TABLE_COLS {
                            return Err(CoreError::FileTooLarge(format!(
                                "JSONL 表格列数超过上限 {MAX_TABLE_COLS} 列"
                            )));
                        }
                        headers.push(k.clone());
                    }
                    row_map.insert(k, v);
                }
                rows.push(row_map);
            }
        }
        Ok(ParsedJsonlEditTable::Objects { headers, rows })
    } else if has_arrays && !has_objects && !has_scalars {
        let mut rows: Vec<Vec<Value>> = Vec::with_capacity(parsed_lines.len());
        for line in parsed_lines {
            if let OrderedJsonLine::Array(arr) = line {
                rows.push(arr);
            }
        }
        Ok(ParsedJsonlEditTable::Arrays { rows })
    } else {
        Err(CoreError::ParseError(
            "JSONL 编辑仅支持每行为 JSON 对象或 JSON 数组 / JSONL editing requires object or array lines"
                .into(),
        ))
    }
}

fn serialize_jsonl_table(
    table: &ParsedJsonlEditTable,
    trailing_newline: bool,
) -> CoreResult<String> {
    let mut lines: Vec<String> = Vec::new();
    match table {
        ParsedJsonlEditTable::Empty => {}
        ParsedJsonlEditTable::Arrays { rows } => {
            for row in rows {
                lines.push(serde_json::to_string(&Value::Array(row.clone()))?);
            }
        }
        ParsedJsonlEditTable::Objects { headers, rows } => {
            for row in rows {
                let mut s = String::with_capacity(headers.len().max(1) * 20 + 4);
                s.push('{');
                let mut first = true;
                for key in headers {
                    let Some(val) = row.get(key) else {
                        continue;
                    };
                    if !first {
                        s.push(',');
                    }
                    first = false;
                    s.push_str(&serde_json::to_string(key)?);
                    s.push(':');
                    s.push_str(&serde_json::to_string(val)?);
                }
                s.push('}');
                lines.push(s);
            }
        }
    }
    let mut out = lines.join("\n");
    if trailing_newline && !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}

fn line_ending_str(le: LineEnding) -> &'static str {
    match le {
        LineEnding::CrLf => "CRLF",
        LineEnding::Cr => "CR",
        LineEnding::Lf | LineEnding::Mixed => "LF",
    }
}

pub(crate) fn save_jsonl_cell_edits(path: &Path, edits: &[TableCellEdit]) -> CoreResult<usize> {
    if edits.is_empty() {
        return Ok(0);
    }
    let raw = read_table_file_bounded(path, "编辑")?;
    let (text, encoding, has_bom, line_ending) = decode_bytes(&raw, None);
    let trailing_newline = text.ends_with('\n');
    let mut table = parse_jsonl_table_for_edit(&text)?;

    let mut applied = 0usize;
    for e in edits {
        if e.row_no == 0 {
            return Err(CoreError::InvalidInput(
                "行号必须从 1 开始 (rowNo must be >= 1)".into(),
            ));
        }
        if e.column >= MAX_TABLE_COLS {
            return Err(CoreError::InvalidInput(format!(
                "列索引超出上限 {MAX_TABLE_COLS} (column {} out of bounds)",
                e.column
            )));
        }
        let row_idx = e.row_no - 1;
        match &mut table {
            ParsedJsonlEditTable::Objects { headers, rows } => {
                let Some(row) = rows.get_mut(row_idx) else {
                    return Err(CoreError::InvalidInput(format!(
                        "行 {} 不存在，文件可能已在外部修改 (row {} not found)",
                        e.row_no, e.row_no
                    )));
                };
                while headers.len() <= e.column {
                    let next_col = headers.len();
                    let new_key = unique_jsonl_header(headers, "", next_col);
                    headers.push(new_key);
                }
                let key = &headers[e.column];
                let old_val = row.get(key);
                let old_str = old_val.map(jsonl_value_to_cell_str).unwrap_or_default();
                if old_str != e.value {
                    let new_json = parse_jsonl_cell_value(&e.value, old_val);
                    row.insert(key.clone(), new_json);
                    applied += 1;
                }
            }
            ParsedJsonlEditTable::Arrays { rows } => {
                let Some(row) = rows.get_mut(row_idx) else {
                    return Err(CoreError::InvalidInput(format!(
                        "行 {} 不存在，文件可能已在外部修改 (row {} not found)",
                        e.row_no, e.row_no
                    )));
                };
                if row.len() <= e.column {
                    row.resize(e.column + 1, Value::String(String::new()));
                }
                let old_str = jsonl_value_to_cell_str(&row[e.column]);
                if old_str != e.value {
                    row[e.column] = parse_jsonl_cell_value(&e.value, Some(&row[e.column]));
                    applied += 1;
                }
            }
            ParsedJsonlEditTable::Empty => {
                return Err(CoreError::InvalidInput(format!(
                    "行 {} 不存在，JSONL 文件为空 (row {} not found)",
                    e.row_no, e.row_no
                )));
            }
        }
    }

    if applied > 0 {
        let out = serialize_jsonl_table(&table, trailing_newline)?;
        write_text_file(path, &out, &encoding, line_ending_str(line_ending), has_bom)?;
    }
    Ok(applied)
}

pub(crate) fn apply_structural_edits_to_jsonl(
    path: &Path,
    edits: &[TableStructuralEdit],
) -> CoreResult<TableEditResult> {
    let raw = read_table_file_bounded(path, "编辑")?;
    let (text, encoding, has_bom, line_ending) = decode_bytes(&raw, None);
    let trailing_newline = text.ends_with('\n') || text.is_empty();
    let mut table = parse_jsonl_table_for_edit(&text)?;

    let mut applied = 0usize;
    for edit in edits {
        match edit {
            TableStructuralEdit::UpdateCell { row, col, value } => {
                if *col >= MAX_TABLE_COLS {
                    return Err(CoreError::InvalidInput(format!(
                        "列索引 {col} 超出上限 {MAX_TABLE_COLS}"
                    )));
                }
                match &mut table {
                    ParsedJsonlEditTable::Objects { headers, rows } => {
                        if *row == 0 {
                            if *col >= headers.len() {
                                return Err(CoreError::InvalidInput(format!(
                                    "表头列 {col} 不存在 (当前列数 {})",
                                    headers.len()
                                )));
                            }
                            let old_key = headers[*col].clone();
                            let trimmed = value.trim();
                            if trimmed.is_empty() {
                                return Err(CoreError::InvalidInput(
                                    "JSONL 对象键名不能为空 / JSONL object key cannot be empty"
                                        .into(),
                                ));
                            }
                            if trimmed != old_key {
                                if headers.iter().any(|h| h == trimmed) {
                                    return Err(CoreError::InvalidInput(format!(
                                        "JSONL 对象键名重复: {trimmed}"
                                    )));
                                }
                                headers[*col] = trimmed.to_string();
                                for obj in rows.iter_mut() {
                                    if let Some(v) = obj.remove(&old_key) {
                                        obj.insert(trimmed.to_string(), v);
                                    }
                                }
                            }
                            applied += 1;
                        } else {
                            let data_idx = *row - 1;
                            let Some(obj) = rows.get_mut(data_idx) else {
                                return Err(CoreError::InvalidInput(format!(
                                    "行 {row} 不存在 (当前数据行数 {})",
                                    rows.len()
                                )));
                            };
                            while headers.len() <= *col {
                                let next_c = headers.len();
                                let new_key = unique_jsonl_header(headers, "", next_c);
                                headers.push(new_key);
                            }
                            let key = headers[*col].clone();
                            let existing = obj.get(&key);
                            let new_val = parse_jsonl_cell_value(value, existing);
                            obj.insert(key, new_val);
                            applied += 1;
                        }
                    }
                    ParsedJsonlEditTable::Arrays { rows } => {
                        let Some(target) = rows.get_mut(*row) else {
                            return Err(CoreError::InvalidInput(format!(
                                "行 {row} 不存在 (当前行数 {})",
                                rows.len()
                            )));
                        };
                        if target.len() <= *col {
                            target.resize(*col + 1, Value::String(String::new()));
                        }
                        target[*col] = parse_jsonl_cell_value(value, Some(&target[*col]));
                        applied += 1;
                    }
                    ParsedJsonlEditTable::Empty => {
                        return Err(CoreError::InvalidInput(format!(
                            "行 {row} 不存在 (JSONL 文件为空)"
                        )));
                    }
                }
            }
            TableStructuralEdit::InsertRow { at_row, values } => {
                if values.len() > MAX_TABLE_COLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "插入行列数 ({}) 超过上限 {MAX_TABLE_COLS} 列",
                        values.len()
                    )));
                }
                match &mut table {
                    ParsedJsonlEditTable::Empty => {
                        if *at_row > 1 {
                            return Err(CoreError::InvalidInput(format!(
                                "插入行位置 {at_row} 超出当前行数 0"
                            )));
                        }
                        let headers: Vec<String> = (0..values.len())
                            .map(|i| format!("Col {}", i + 1))
                            .collect();
                        let mut obj = HashMap::with_capacity(headers.len());
                        for (ci, key) in headers.iter().enumerate() {
                            obj.insert(key.clone(), parse_jsonl_cell_value(&values[ci], None));
                        }
                        table = ParsedJsonlEditTable::Objects {
                            headers,
                            rows: vec![obj],
                        };
                        applied += 1;
                    }
                    ParsedJsonlEditTable::Objects { headers, rows } => {
                        if rows.len() >= MAX_TABLE_ROWS {
                            return Err(CoreError::FileTooLarge(format!(
                                "JSONL 表格行数超过上限 {MAX_TABLE_ROWS} 行"
                            )));
                        }
                        let insert_idx = if *at_row == 0 {
                            0
                        } else if *at_row <= rows.len() + 1 {
                            *at_row - 1
                        } else {
                            return Err(CoreError::InvalidInput(format!(
                                "插入行位置 {at_row} 超出当前行数 {}",
                                rows.len() + 1
                            )));
                        };
                        while headers.len() < values.len() {
                            let next_c = headers.len();
                            let new_key = unique_jsonl_header(headers, "", next_c);
                            headers.push(new_key);
                        }
                        let mut obj = HashMap::with_capacity(headers.len());
                        for (ci, key) in headers.iter().enumerate() {
                            let raw_str = values.get(ci).map(String::as_str).unwrap_or("");
                            let col_sample = rows
                                .iter()
                                .find_map(|r| r.get(key).filter(|v| !v.is_null()));
                            obj.insert(key.clone(), parse_jsonl_cell_value(raw_str, col_sample));
                        }
                        rows.insert(insert_idx, obj);
                        applied += 1;
                    }
                    ParsedJsonlEditTable::Arrays { rows } => {
                        if *at_row > rows.len() {
                            return Err(CoreError::InvalidInput(format!(
                                "插入行位置 {at_row} 超出当前行数 {}",
                                rows.len()
                            )));
                        }
                        if rows.len() >= MAX_TABLE_ROWS {
                            return Err(CoreError::FileTooLarge(format!(
                                "JSONL 表格行数超过上限 {MAX_TABLE_ROWS} 行"
                            )));
                        }
                        let new_row = values
                            .iter()
                            .map(|v| parse_jsonl_cell_value(v, None))
                            .collect();
                        rows.insert(*at_row, new_row);
                        applied += 1;
                    }
                }
            }
            TableStructuralEdit::DeleteRow { row } => match &mut table {
                ParsedJsonlEditTable::Objects { rows, .. } => {
                    if *row == 0 || *row > rows.len() {
                        return Err(CoreError::InvalidInput(format!(
                            "删除行 {row} 不存在 (有效数据行范围为 1..={})",
                            rows.len()
                        )));
                    }
                    rows.remove(*row - 1);
                    applied += 1;
                }
                ParsedJsonlEditTable::Arrays { rows } => {
                    if *row >= rows.len() {
                        return Err(CoreError::InvalidInput(format!(
                            "删除行 {row} 不存在 (当前行数 {})",
                            rows.len()
                        )));
                    }
                    rows.remove(*row);
                    applied += 1;
                }
                ParsedJsonlEditTable::Empty => {
                    return Err(CoreError::InvalidInput(format!(
                        "删除行 {row} 不存在 (JSONL 文件为空)"
                    )));
                }
            },
            TableStructuralEdit::InsertCol {
                at_col,
                header,
                values,
            } => match &mut table {
                ParsedJsonlEditTable::Empty => {
                    if *at_col > 0 {
                        return Err(CoreError::InvalidInput(format!(
                            "插入列位置 {at_col} 超出当前列数 0"
                        )));
                    }
                    let key = unique_jsonl_header(&[], header, 0);
                    let mut rows = Vec::with_capacity(values.len());
                    for v in values {
                        let mut m = HashMap::new();
                        m.insert(key.clone(), parse_jsonl_cell_value(v, None));
                        rows.push(m);
                    }
                    table = ParsedJsonlEditTable::Objects {
                        headers: vec![key],
                        rows,
                    };
                    applied += 1;
                }
                ParsedJsonlEditTable::Objects { headers, rows } => {
                    if *at_col > headers.len() {
                        return Err(CoreError::InvalidInput(format!(
                            "插入列位置 {at_col} 超出当前列数 {}",
                            headers.len()
                        )));
                    }
                    if headers.len() >= MAX_TABLE_COLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "表格列数超过编辑上限 {MAX_TABLE_COLS} 列"
                        )));
                    }
                    let key = unique_jsonl_header(headers, header, *at_col);
                    headers.insert(*at_col, key.clone());
                    for (ri, obj) in rows.iter_mut().enumerate() {
                        let raw_val = values.get(ri).map(String::as_str).unwrap_or("");
                        obj.insert(key.clone(), parse_jsonl_cell_value(raw_val, None));
                    }
                    applied += 1;
                }
                ParsedJsonlEditTable::Arrays { rows } => {
                    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
                    if *at_col > max_cols {
                        return Err(CoreError::InvalidInput(format!(
                            "插入列位置 {at_col} 超出当前列数 {max_cols}"
                        )));
                    }
                    if max_cols >= MAX_TABLE_COLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "表格列数超过编辑上限 {MAX_TABLE_COLS} 列"
                        )));
                    }
                    for (ri, r) in rows.iter_mut().enumerate() {
                        if r.len() < *at_col {
                            r.resize(*at_col, Value::String(String::new()));
                        }
                        let raw_val = values.get(ri).map(String::as_str).unwrap_or("");
                        r.insert(*at_col, parse_jsonl_cell_value(raw_val, None));
                    }
                    applied += 1;
                }
            },
            TableStructuralEdit::DeleteCol { col } => match &mut table {
                ParsedJsonlEditTable::Objects { headers, rows } => {
                    if *col >= headers.len() {
                        return Err(CoreError::InvalidInput(format!(
                            "删除列 {col} 不存在 (当前列数 {})",
                            headers.len()
                        )));
                    }
                    let removed_key = headers.remove(*col);
                    for obj in rows.iter_mut() {
                        obj.remove(&removed_key);
                    }
                    applied += 1;
                }
                ParsedJsonlEditTable::Arrays { rows } => {
                    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
                    if *col >= max_cols {
                        return Err(CoreError::InvalidInput(format!(
                            "删除列 {col} 不存在 (当前列数 {max_cols})"
                        )));
                    }
                    for r in rows.iter_mut() {
                        if *col < r.len() {
                            r.remove(*col);
                        }
                    }
                    applied += 1;
                }
                ParsedJsonlEditTable::Empty => {
                    return Err(CoreError::InvalidInput(format!(
                        "删除列 {col} 不存在 (JSONL 文件为空)"
                    )));
                }
            },
        }
    }

    let (row_count, col_count) = match &table {
        ParsedJsonlEditTable::Empty => (0, 0),
        ParsedJsonlEditTable::Objects { headers, rows } => {
            let rc = if headers.is_empty() && rows.is_empty() {
                0
            } else {
                rows.len() + 1
            };
            (rc, headers.len())
        }
        ParsedJsonlEditTable::Arrays { rows } => {
            (rows.len(), rows.iter().map(Vec::len).max().unwrap_or(0))
        }
    };

    if applied > 0 {
        let out = serialize_jsonl_table(&table, trailing_newline)?;
        write_text_file(path, &out, &encoding, line_ending_str(line_ending), has_bom)?;
    }

    Ok(TableEditResult {
        path: clean_display_path(path),
        sheet_name: None,
        applied_edits: applied,
        row_count,
        col_count,
    })
}

// ---------------------------------------------------------------------------
// Markdown GFM pipe table in-place atomic edit & save write-back
// ---------------------------------------------------------------------------

fn escape_markdown_pipe_cell(s: &str) -> String {
    let single_line = s.replace("\r\n", "<br>").replace(['\n', '\r'], "<br>");
    let mut out = String::with_capacity(single_line.len());
    for ch in single_line.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '|' => out.push_str("\\|"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_markdown_table_lines(table: &LocatedMarkdownTable) -> Vec<String> {
    if table.rows.is_empty() {
        return Vec::new();
    }
    let col_count = table.rows.iter().map(Vec::len).max().unwrap_or(0);
    if col_count == 0 {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(table.rows.len() + 1);

    let format_row = |cells: &[String]| -> String {
        let mut line = String::from(&table.indent);
        line.push('|');
        for ci in 0..col_count {
            let val = cells.get(ci).map(String::as_str).unwrap_or("");
            line.push(' ');
            line.push_str(&escape_markdown_pipe_cell(val));
            line.push_str(" |");
        }
        line
    };

    // Header row
    out.push(format_row(&table.rows[0]));

    // Separator row (preserving original alignment tokens where present)
    let mut sep = String::from(&table.indent);
    sep.push('|');
    for ci in 0..col_count {
        let align = table
            .alignments
            .get(ci)
            .map(String::as_str)
            .filter(|a| is_markdown_separator_cell(a))
            .unwrap_or("---");
        sep.push(' ');
        sep.push_str(align);
        sep.push_str(" |");
    }
    out.push(sep);

    // Data rows
    for row in &table.rows[1..] {
        out.push(format_row(row));
    }

    out
}

fn splice_markdown_table_and_write(
    path: &Path,
    lines: &[&str],
    target: &LocatedMarkdownTable,
    trailing_newline: bool,
    encoding: &str,
    line_ending: LineEnding,
    has_bom: bool,
) -> CoreResult<()> {
    let rendered = render_markdown_table_lines(target);
    let mut rebuilt: Vec<&str> = Vec::with_capacity(
        lines
            .len()
            .saturating_sub(target.end_line_excl - target.start_line)
            + rendered.len(),
    );
    rebuilt.extend_from_slice(&lines[..target.start_line]);
    for r in &rendered {
        rebuilt.push(r.as_str());
    }
    rebuilt.extend_from_slice(&lines[target.end_line_excl..]);

    let mut out = rebuilt.join("\n");
    if trailing_newline && !out.is_empty() {
        out.push('\n');
    }
    write_text_file(path, &out, encoding, line_ending_str(line_ending), has_bom)?;
    Ok(())
}

fn select_located_markdown_table<'a>(
    tables: &'a mut [LocatedMarkdownTable],
    sheet_name: Option<&str>,
) -> CoreResult<&'a mut LocatedMarkdownTable> {
    if tables.is_empty() {
        return Err(CoreError::ParseError(
            "Markdown 文档中不包含可编辑的管道表格 / No Markdown pipe table found in document"
                .into(),
        ));
    }
    match sheet_name {
        Some(wanted) => tables
            .iter_mut()
            .find(|t| t.name == wanted)
            .ok_or_else(|| {
                CoreError::NotFound(format!(
                    "Markdown 文档中不存在表格 {wanted} / Markdown table not found: {wanted}"
                ))
            }),
        None => Ok(&mut tables[0]),
    }
}

fn split_lines_preserve_structure(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let trimmed_trailing = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    trimmed_trailing
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}

pub(crate) fn save_markdown_cell_edits(
    path: &Path,
    sheet_name: Option<&str>,
    has_header: bool,
    edits: &[TableCellEdit],
) -> CoreResult<usize> {
    if edits.is_empty() {
        return Ok(0);
    }
    let raw = read_table_file_bounded(path, "编辑")?;
    let (text, encoding, has_bom, line_ending) = decode_bytes(&raw, None);
    let trailing_newline = text.ends_with('\n');
    let lines = split_lines_preserve_structure(&text);
    let mut tables = locate_markdown_tables(&lines)?;
    let target = select_located_markdown_table(&mut tables, sheet_name)?;

    let header_offset = usize::from(has_header);
    let mut applied = 0usize;
    for e in edits {
        if e.row_no == 0 {
            return Err(CoreError::InvalidInput(
                "行号必须从 1 开始 (rowNo must be >= 1)".into(),
            ));
        }
        if e.column >= MAX_TABLE_COLS {
            return Err(CoreError::InvalidInput(format!(
                "列索引超出上限 {MAX_TABLE_COLS} (column {} out of bounds)",
                e.column
            )));
        }
        let idx = e.row_no - 1 + header_offset;
        if idx >= target.rows.len() {
            return Err(CoreError::InvalidInput(format!(
                "行 {} 不存在，文件可能已在外部修改 (row {} not found)",
                e.row_no, e.row_no
            )));
        }
        if target.rows[idx].len() <= e.column {
            let new_cols = e.column + 1;
            if let Some(hdr) = target.rows.first_mut() {
                while hdr.len() < new_cols {
                    hdr.push(format!("Col {}", hdr.len() + 1));
                }
            }
            while target.alignments.len() < new_cols {
                target.alignments.push("---".to_string());
            }
            target.rows[idx].resize(new_cols, String::new());
        }
        if target.rows[idx][e.column] != e.value {
            target.rows[idx][e.column] = e.value.clone();
            applied += 1;
        }
    }

    if applied > 0 {
        splice_markdown_table_and_write(
            path,
            &lines,
            target,
            trailing_newline,
            &encoding,
            line_ending,
            has_bom,
        )?;
    }
    Ok(applied)
}

pub(crate) fn apply_structural_edits_to_markdown(
    path: &Path,
    sheet_name: Option<&str>,
    edits: &[TableStructuralEdit],
) -> CoreResult<TableEditResult> {
    let raw = read_table_file_bounded(path, "编辑")?;
    let (text, encoding, has_bom, line_ending) = decode_bytes(&raw, None);
    let trailing_newline = text.ends_with('\n');
    let lines = split_lines_preserve_structure(&text);
    let mut tables = locate_markdown_tables(&lines)?;
    let target = select_located_markdown_table(&mut tables, sheet_name)?;

    let row_limit = MAX_TABLE_ROWS + 1;
    let mut applied = 0usize;
    for edit in edits {
        match edit {
            TableStructuralEdit::UpdateCell { row, col, value } => {
                if *col >= MAX_TABLE_COLS {
                    return Err(CoreError::InvalidInput(format!(
                        "列索引 {col} 超出上限 {MAX_TABLE_COLS}"
                    )));
                }
                if *row >= target.rows.len() {
                    return Err(CoreError::InvalidInput(format!(
                        "行 {row} 不存在 (当前行数 {})",
                        target.rows.len()
                    )));
                }
                if *col >= target.rows[*row].len() {
                    let new_cols = *col + 1;
                    if let Some(hdr) = target.rows.first_mut() {
                        while hdr.len() < new_cols {
                            hdr.push(format!("Col {}", hdr.len() + 1));
                        }
                    }
                    while target.alignments.len() < new_cols {
                        target.alignments.push("---".to_string());
                    }
                    target.rows[*row].resize(new_cols, String::new());
                }
                target.rows[*row][*col] = value.clone();
                applied += 1;
            }
            TableStructuralEdit::InsertRow { at_row, values } => {
                if *at_row > target.rows.len() {
                    return Err(CoreError::InvalidInput(format!(
                        "插入行位置 {at_row} 超出当前行数 {}",
                        target.rows.len()
                    )));
                }
                if target.rows.len() >= row_limit {
                    return Err(CoreError::FileTooLarge(format!(
                        "表格行数超过编辑上限 {MAX_TABLE_ROWS} 行"
                    )));
                }
                if values.len() > MAX_TABLE_COLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "插入行列数 ({}) 超过上限 {MAX_TABLE_COLS} 列",
                        values.len()
                    )));
                }
                let col_count = target
                    .rows
                    .iter()
                    .map(Vec::len)
                    .max()
                    .unwrap_or(0)
                    .max(values.len());
                let mut new_row = values.clone();
                if new_row.len() < col_count {
                    new_row.resize(col_count, String::new());
                }
                if let Some(hdr) = target.rows.first_mut() {
                    while hdr.len() < col_count {
                        hdr.push(format!("Col {}", hdr.len() + 1));
                    }
                }
                while target.alignments.len() < col_count {
                    target.alignments.push("---".to_string());
                }
                target.rows.insert(*at_row, new_row);
                applied += 1;
            }
            TableStructuralEdit::DeleteRow { row } => {
                if *row >= target.rows.len() {
                    return Err(CoreError::InvalidInput(format!(
                        "删除行 {row} 不存在 (当前行数 {})",
                        target.rows.len()
                    )));
                }
                target.rows.remove(*row);
                applied += 1;
            }
            TableStructuralEdit::InsertCol {
                at_col,
                header,
                values,
            } => {
                let max_cols = target.rows.iter().map(Vec::len).max().unwrap_or(0);
                if *at_col > max_cols {
                    return Err(CoreError::InvalidInput(format!(
                        "插入列位置 {at_col} 超出当前列数 {max_cols}"
                    )));
                }
                if max_cols >= MAX_TABLE_COLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "表格列数超过编辑上限 {MAX_TABLE_COLS} 列"
                    )));
                }
                while target.alignments.len() < max_cols {
                    target.alignments.push("---".to_string());
                }
                target.alignments.insert(*at_col, "---".to_string());
                for (ri, r) in target.rows.iter_mut().enumerate() {
                    if r.len() < *at_col {
                        r.resize(*at_col, String::new());
                    }
                    let cell = if ri == 0 {
                        header.clone()
                    } else {
                        values.get(ri - 1).cloned().unwrap_or_default()
                    };
                    r.insert(*at_col, cell);
                }
                applied += 1;
            }
            TableStructuralEdit::DeleteCol { col } => {
                let max_cols = target.rows.iter().map(Vec::len).max().unwrap_or(0);
                if *col >= max_cols {
                    return Err(CoreError::InvalidInput(format!(
                        "删除列 {col} 不存在 (当前列数 {max_cols})"
                    )));
                }
                for r in &mut target.rows {
                    if *col < r.len() {
                        r.remove(*col);
                    }
                }
                if *col < target.alignments.len() {
                    target.alignments.remove(*col);
                }
                applied += 1;
            }
        }
    }

    let row_count = target.rows.len();
    let col_count = target.rows.iter().map(Vec::len).max().unwrap_or(0);
    let resolved_name = target.name.clone();

    if applied > 0 {
        splice_markdown_table_and_write(
            path,
            &lines,
            target,
            trailing_newline,
            &encoding,
            line_ending,
            has_bom,
        )?;
    }

    Ok(TableEditResult {
        path: clean_display_path(path),
        sheet_name: Some(resolved_name),
        applied_edits: applied,
        row_count,
        col_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        compare_table_files, compare_workbook_sheets, load_table_file_with_options,
        load_table_from_text, load_table_from_text_with_options, TableCompareOptions,
    };

    #[test]
    fn loads_jsonl_preserving_key_insertion_order_and_heterogeneous_fields() {
        let input = "\n\
{\"id\": 1, \"name\": \"Alice\", \"score\": 95}\n\
   \n\
{\"name\": \"Bob\", \"city\": \"Tokyo\", \"id\": 2, \"active\": true}\n\
{\"id\": 3, \"name\": null, \"tags\": [\"a\", \"b\"]}\n";

        let tbl = load_jsonl_table_from_text(input).unwrap();
        assert_eq!(tbl.headers, vec!["id", "name", "score", "city", "active", "tags"]);
        assert_eq!(tbl.rows.len(), 3);
        assert_eq!(tbl.rows[0], vec!["1", "Alice", "95", "", "", ""]);
        assert_eq!(tbl.rows[1], vec!["2", "Bob", "", "Tokyo", "true", ""]);
        assert_eq!(tbl.rows[2], vec!["3", "", "", "", "", "[\"a\",\"b\"]"]);

        // Also works via load_table_from_text(is_json = true) fallback
        let via_text = load_table_from_text(input, true, None, true).unwrap();
        assert_eq!(via_text.headers, tbl.headers);
        assert_eq!(via_text.rows, tbl.rows);

        // Invalid JSONL line fails with clear error
        assert!(load_jsonl_table_from_text("{\"ok\":1}\n{bad json}\n").is_err());
    }

    #[test]
    fn parses_multiple_markdown_pipe_tables_and_ignores_fenced_code() {
        let md = r#"
# Report

```markdown
| Fake | Header |
| --- | --- |
| ignore | me |
```

| Item | Price | Note |
| :--- | ---: | :---: |
| Apple | $1.50 | A \| B |
| Banana | $0.75 | Fresh |

Some paragraph between tables.

## Second Table

| Key | Value |
| --- | --- |
| env | prod |
| ver | 1.11 |
"#;
        assert!(looks_like_markdown_table(md));
        let tables = parse_markdown_tables(md).unwrap();
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0].name, "Table 1");
        assert_eq!(tables[1].name, "Table 2");

        let t1 = load_markdown_table_from_text(md, None, true).unwrap();
        assert_eq!(t1.sheets, vec!["Table 1", "Table 2"]);
        assert_eq!(t1.active_sheet.as_deref(), Some("Table 1"));
        assert_eq!(t1.headers, vec!["Item", "Price", "Note"]);
        assert_eq!(t1.rows[0], vec!["Apple", "$1.50", "A | B"]);
        assert_eq!(t1.rows[1], vec!["Banana", "$0.75", "Fresh"]);

        let t2 = load_markdown_table_from_text(md, Some("Table 2"), true).unwrap();
        assert_eq!(t2.active_sheet.as_deref(), Some("Table 2"));
        assert_eq!(t2.headers, vec!["Key", "Value"]);
        assert_eq!(t2.rows, vec![vec!["env", "prod"], vec!["ver", "1.11"]]);

        // Auto-detected via load_table_from_text
        let auto = load_table_from_text(md, false, None, true).unwrap();
        assert_eq!(auto.headers, vec!["Item", "Price", "Note"]);
        assert_eq!(auto.sheets, vec!["Table 1", "Table 2"]);
    }

    #[test]
    fn splits_fixed_width_safely_on_utf8_boundaries() {
        let text = "ID  NAME    AMOUNT\n\
001 张三丰     1200.50\n\
002 🚀Rocket  85.00\n\
003 Short\n";
        let tbl = load_fixed_width_table_from_text(text, &[4, 8, 8], true).unwrap();
        assert_eq!(tbl.headers, vec!["ID", "NAME", "AMOUNT"]);
        assert_eq!(tbl.rows.len(), 3);
        assert_eq!(tbl.rows[0], vec!["001", "张三丰", "1200.50"]);
        assert_eq!(tbl.rows[1], vec!["002", "🚀Rocket", "85.00"]);
        assert_eq!(tbl.rows[2], vec!["003", "Short", ""]);

        let opts = TableCompareOptions {
            fixed_widths: vec![4, 8, 8],
            has_header: false,
            ..Default::default()
        };
        let no_hdr = load_table_from_text_with_options(text, false, &opts).unwrap();
        assert_eq!(no_hdr.headers, vec!["Col 1", "Col 2", "Col 3"]);
        assert_eq!(no_hdr.rows.len(), 4);
    }

    #[test]
    fn compares_jsonl_markdown_and_fixed_width_files_end_to_end() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_extra_formats_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. NDJSON / JSONL
        let j1 = tmp.join("a.jsonl");
        let j2 = tmp.join("b.ndjson");
        std::fs::write(&j1, "{\"id\":1,\"price\":10}\n{\"id\":2,\"price\":20}\n").unwrap();
        std::fs::write(&j2, "{\"id\":1,\"price\":10}\n{\"id\":2,\"price\":25}\n").unwrap();
        let j_cmp = compare_table_files(&j1, &j2, &TableCompareOptions::default()).unwrap();
        assert_eq!(j_cmp.stats.same_rows, 1);
        assert_eq!(j_cmp.stats.diff_rows, 1);
        assert_eq!(j_cmp.column_summaries[1].sum_delta, Some(5.0));

        // 2. Markdown multi-table + compare_workbook_sheets
        let m1 = tmp.join("a.md");
        let m2 = tmp.join("b.markdown");
        std::fs::write(
            &m1,
            "| k | v |\n|---|---|\n| a | 1 |\n\n| x | y |\n|---|---|\n| p | 10 |\n",
        )
        .unwrap();
        std::fs::write(
            &m2,
            "| k | v |\n|---|---|\n| a | 2 |\n\n| x | y |\n|---|---|\n| p | 10 |\n",
        )
        .unwrap();
        let m_overview =
            compare_workbook_sheets(&m1, &m2, &TableCompareOptions::default()).unwrap();
        assert_eq!(m_overview.len(), 2);
        assert_eq!(m_overview[0].sheet_name, "Table 1");
        assert_eq!(m_overview[0].status, "modified");
        assert_eq!(m_overview[1].sheet_name, "Table 2");
        assert_eq!(m_overview[1].status, "equal");

        let m_tbl2 =
            load_table_file_with_options(&m1, Some("Table 2"), None, true, false).unwrap();
        assert_eq!(m_tbl2.headers, vec!["x", "y"]);
        assert_eq!(m_tbl2.rows, vec![vec!["p", "10"]]);

        // 3. Fixed-width text files
        let f1 = tmp.join("fw_left.txt");
        let f2 = tmp.join("fw_right.txt");
        std::fs::write(&f1, "CODE NAME  QTY\nA01  苹果   10\nB02  香蕉   20\n").unwrap();
        std::fs::write(&f2, "CODE NAME  QTY\nA01  苹果   10\nB02  香蕉   35\n").unwrap();
        let fw_opts = TableCompareOptions {
            fixed_widths: vec![5, 5, 4],
            ..Default::default()
        };
        let fw_cmp = compare_table_files(&f1, &f2, &fw_opts).unwrap();
        assert_eq!(fw_cmp.headers, vec!["CODE", "NAME", "QTY"]);
        assert_eq!(fw_cmp.stats.same_rows, 1);
        assert_eq!(fw_cmp.stats.diff_rows, 1);
        assert_eq!(fw_cmp.column_summaries[2].sum_delta, Some(15.0));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_sql_insert_dump_with_multiple_tables_quotes_nulls_and_compares() {
        let left_sql = r#"
-- Database export
/* Multi-line
   header comment */
CREATE TABLE `public`.`users` (
    id INT PRIMARY KEY,
    name VARCHAR(100),
    bio TEXT,
    active BOOLEAN,
    KEY idx_name (name)
);

INSERT INTO public.users (id, name, bio, active) VALUES
    (1, 'O''Brien', 'Line 1; still here', TRUE),
    (2, 'Alice', NULL, FALSE);

INSERT INTO "orders" VALUES (101, 1, 99.50), (102, 2, -12.25);
"#;

        let right_sql = r#"
CREATE TABLE users (
    id INT PRIMARY KEY,
    name VARCHAR(100),
    bio TEXT,
    active BOOLEAN
);

INSERT INTO users (name, id, bio, active) VALUES
    ('O''Brien', 1, 'Line 1; still here', TRUE),
    ('Alice', 2, 'Updated bio', TRUE);

INSERT INTO orders VALUES (101, 1, 99.50), (102, 2, -12.25);
INSERT INTO audit_log (id, action) VALUES (1, 'login');
"#;

        let parsed = load_sql_dump_tables_from_text(left_sql).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "users");
        assert_eq!(parsed[0].headers, vec!["id", "name", "bio", "active"]);
        assert_eq!(parsed[0].rows.len(), 2);
        assert_eq!(
            parsed[0].rows[0],
            vec!["1", "O'Brien", "Line 1; still here", "true"]
        );
        assert_eq!(parsed[0].rows[1], vec!["2", "Alice", "", "false"]);

        assert_eq!(parsed[1].name, "orders");
        assert_eq!(parsed[1].headers, vec!["Col 1", "Col 2", "Col 3"]);
        assert_eq!(parsed[1].rows[0], vec!["101", "1", "99.50"]);
        assert_eq!(parsed[1].rows[1], vec!["102", "2", "-12.25"]);

        // End-to-end .sql file loading, table compare, and multi-table compare_workbook_sheets
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_sql_dump_e2e_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let p1 = tmp.join("left.sql");
        let p2 = tmp.join("right.sql");
        std::fs::write(&p1, left_sql).unwrap();
        std::fs::write(&p2, right_sql).unwrap();

        let loaded_orders =
            load_table_file_with_options(&p1, Some("orders"), None, true, false).unwrap();
        assert_eq!(loaded_orders.active_sheet.as_deref(), Some("orders"));
        assert_eq!(loaded_orders.sheets, vec!["users", "orders"]);
        assert_eq!(loaded_orders.rows.len(), 2);

        let cmp = compare_table_files(
            &p1,
            &p2,
            &TableCompareOptions {
                left_sheet: Some("users".into()),
                right_sheet: Some("users".into()),
                key_columns: vec![0],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cmp.left_sheets, vec!["users", "orders"]);
        assert_eq!(cmp.right_sheets, vec!["users", "orders", "audit_log"]);
        assert_eq!(cmp.stats.same_rows, 1);
        assert_eq!(cmp.stats.diff_rows, 1);

        let overview =
            compare_workbook_sheets(&p1, &p2, &TableCompareOptions::default()).unwrap();
        assert_eq!(overview.len(), 3);
        assert_eq!(overview[0].sheet_name, "users");
        assert_eq!(overview[0].status, "modified");
        assert_eq!(overview[1].sheet_name, "orders");
        assert_eq!(overview[1].status, "equal");
        assert_eq!(overview[2].sheet_name, "audit_log");
        assert_eq!(overview[2].status, "rightOnly");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn round_trips_jsonl_and_ndjson_cell_and_structural_edits_preserving_column_order() {
        use crate::{
            apply_table_structural_edits, is_table_editable, save_table_cell_edits_for_sheet,
        };

        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_jsonl_edit_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let p = tmp.join("records.jsonl");
        let p_nd = tmp.join("stream.ndjson");
        assert!(is_table_editable(&p));
        assert!(is_table_editable(&p_nd));

        std::fs::write(
            &p,
            "{\"z_id\":1,\"a_name\":\"Alice\",\"m_score\":95.5,\"active\":true}\n\
             {\"z_id\":2,\"a_name\":\"Bob\",\"m_score\":80,\"active\":false}\n",
        )
        .unwrap();

        // 1. Inline cell edits preserve numeric/boolean types and key order (z_id, a_name, m_score, active)
        let changed = save_table_cell_edits_for_sheet(
            &p,
            None,
            None,
            true,
            &[
                TableCellEdit {
                    row_no: 2,
                    column: 2,
                    value: "88.25".into(),
                },
                TableCellEdit {
                    row_no: 2,
                    column: 3,
                    value: "true".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(changed, 2);

        let raw_after = std::fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = raw_after.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[1],
            "{\"z_id\":2,\"a_name\":\"Bob\",\"m_score\":88.25,\"active\":true}"
        );

        // 2. Structural edits: InsertRow, InsertCol, UpdateCell header rename, DeleteRow, DeleteCol
        let res = apply_table_structural_edits(
            &p,
            None,
            &[
                TableStructuralEdit::InsertRow {
                    at_row: 3,
                    values: vec!["3".into(), "Carol".into(), "91".into(), "true".into()],
                },
                TableStructuralEdit::InsertCol {
                    at_col: 1,
                    header: "b_role".into(),
                    values: vec!["admin".into(), "user".into(), "mod".into()],
                },
                TableStructuralEdit::DeleteRow { row: 1 },
                TableStructuralEdit::DeleteCol { col: 4 }, // drops `active`
            ],
        )
        .unwrap();
        assert_eq!(res.applied_edits, 4);
        assert_eq!(res.row_count, 3); // header + 2 data rows
        assert_eq!(res.col_count, 4);

        let reloaded = load_table_file_with_options(&p, None, None, true, false).unwrap();
        assert_eq!(reloaded.headers, vec!["z_id", "b_role", "a_name", "m_score"]);
        assert_eq!(reloaded.rows.len(), 2);
        assert_eq!(reloaded.rows[0], vec!["2", "user", "Bob", "88.25"]);
        assert_eq!(reloaded.rows[1], vec!["3", "mod", "Carol", "91"]);

        // Verify raw file has valid JSONL with exact column order
        let final_raw = std::fs::read_to_string(&p).unwrap();
        assert!(final_raw.starts_with("{\"z_id\":2,\"b_role\":\"user\",\"a_name\":\"Bob\",\"m_score\":88.25}"));

        // Also verify .ndjson round-trip edit write-back
        std::fs::write(&p_nd, "{\"k\":1,\"v\":\"old\"}\n").unwrap();
        let nd_changed = save_table_cell_edits_for_sheet(
            &p_nd,
            None,
            None,
            true,
            &[TableCellEdit {
                row_no: 1,
                column: 1,
                value: "new".into(),
            }],
        )
        .unwrap();
        assert_eq!(nd_changed, 1);
        assert_eq!(
            std::fs::read_to_string(&p_nd).unwrap(),
            "{\"k\":1,\"v\":\"new\"}\n"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn round_trips_markdown_pipe_table_edits_without_clobbering_surrounding_prose() {
        use crate::{
            apply_table_structural_edits, is_table_editable, save_table_cell_edits_for_sheet,
        };

        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_md_edit_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let p = tmp.join("report.md");
        let p2 = tmp.join("notes.markdown");
        assert!(is_table_editable(&p));
        assert!(is_table_editable(&p2));

        let initial = "\
# Quarterly Report

Intro paragraph that must remain untouched.

| Item | Price | Note |
| :--- | ---: | :---: |
| Apple | 1.50 | Fresh |
| Banana | 0.75 | Sweet |

Middle prose between tables.

## Summary

| Key | Value |
| --- | ---: |
| env | prod |
| region | us-east |

Footer prose stays intact.
";
        std::fs::write(&p, initial).unwrap();

        // 1. Edit a cell with a pipe character in Table 1
        let changed = save_table_cell_edits_for_sheet(
            &p,
            Some("Table 1"),
            None,
            true,
            &[TableCellEdit {
                row_no: 1,
                column: 2,
                value: "Red | Crisp".into(),
            }],
        )
        .unwrap();
        assert_eq!(changed, 1);

        // 2. Structural edits on Table 2 (InsertRow + InsertCol + DeleteRow)
        let res = apply_table_structural_edits(
            &p,
            Some("Table 2"),
            &[
                TableStructuralEdit::InsertRow {
                    at_row: 3,
                    values: vec!["tier".into(), "gold".into()],
                },
                TableStructuralEdit::InsertCol {
                    at_col: 2,
                    header: "Owner".into(),
                    values: vec!["ops".into(), "infra".into(), "biz".into()],
                },
                TableStructuralEdit::DeleteRow { row: 1 }, // remove env=prod
            ],
        )
        .unwrap();
        assert_eq!(res.applied_edits, 3);
        assert_eq!(res.sheet_name.as_deref(), Some("Table 2"));
        assert_eq!(res.row_count, 3); // header + 2 data rows
        assert_eq!(res.col_count, 3);

        let updated = std::fs::read_to_string(&p).unwrap();
        // Surrounding prose and alignment markers are completely preserved!
        assert!(updated.contains("# Quarterly Report"));
        assert!(updated.contains("Intro paragraph that must remain untouched."));
        assert!(updated.contains("| :--- | ---: | :---: |"));
        assert!(updated.contains("Middle prose between tables."));
        assert!(updated.contains("## Summary"));
        assert!(updated.contains("Footer prose stays intact."));

        // Reload both tables and verify data integrity
        let t1 = load_table_file_with_options(&p, Some("Table 1"), None, true, false).unwrap();
        assert_eq!(t1.headers, vec!["Item", "Price", "Note"]);
        assert_eq!(t1.rows[0], vec!["Apple", "1.50", "Red | Crisp"]);
        assert_eq!(t1.rows[1], vec!["Banana", "0.75", "Sweet"]);

        let t2 = load_table_file_with_options(&p, Some("Table 2"), None, true, false).unwrap();
        assert_eq!(t2.headers, vec!["Key", "Value", "Owner"]);
        assert_eq!(
            t2.rows,
            vec![
                vec!["region", "us-east", "infra"],
                vec!["tier", "gold", "biz"],
            ]
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
