use std::collections::{HashMap, HashSet};
use std::fmt;

use cleardiff_core::{CoreError, CoreResult};
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

use crate::{LoadedTable, MAX_TABLE_CELLS, MAX_TABLE_COLS, MAX_TABLE_ROWS};

const MAX_MARKDOWN_TABLES: usize = 256;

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

pub(crate) fn is_jsonl_ext(ext: &str) -> bool {
    matches!(ext, "jsonl" | "ndjson")
}

pub(crate) fn is_markdown_ext(ext: &str) -> bool {
    matches!(ext, "md" | "markdown")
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

/// Extracts all GFM Markdown pipe tables from `text`, naming them `Table 1`, `Table 2`, ...
pub fn parse_markdown_tables(text: &str) -> CoreResult<Vec<ParsedMarkdownTable>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut tables: Vec<ParsedMarkdownTable> = Vec::new();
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

                    tables.push(ParsedMarkdownTable {
                        name: format!("Table {}", tables.len() + 1),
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
}
