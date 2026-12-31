use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Write as _};
use std::path::Path;

use calamine::{open_workbook_auto, Reader};
use cleardiff_core::{atomic_write_bytes, clean_display_path, decode_bytes, validate_path, CoreError, CoreResult};
use serde_json::Value;

use crate::{
    cell_data_to_string, col_index_to_a1, extract_xml_attr, find_matching_close_tag,
    find_xml_tag_end, find_zip_entry_name_ci, is_spreadsheet_ext, is_xlsx_plain_number,
    load_table_file_with_options, read_table_file_bounded, read_zip_entry_utf8,
    render_updated_xlsx_cell, verify_zip_spreadsheet_budget, xml_escape, xml_unescape_attr,
    TableCellEdit, TableEditResult, TableStructuralEdit, MAX_TABLE_CELLS, MAX_TABLE_COLS,
    MAX_TABLE_FILE_BYTES, MAX_TABLE_ROWS,
};

const MAX_TABLE_ROWS_WITH_HEADER: usize = MAX_TABLE_ROWS + 1;

pub(crate) fn is_ods_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ods"))
}

pub(crate) fn is_json_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
}

// ---------------------------------------------------------------------------
// Surgical OpenDocument Spreadsheet (.ods) write-back
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum OdsCellXml {
    Raw {
        style_name: Option<String>,
        raw_xml: String,
        is_empty: bool,
    },
    Updated {
        style_name: Option<String>,
        value: String,
    },
}

impl OdsCellXml {
    fn style_name(&self) -> Option<&str> {
        match self {
            Self::Raw { style_name, .. } | Self::Updated { style_name, .. } => {
                style_name.as_deref()
            }
        }
    }

    fn is_empty_cell(&self) -> bool {
        match self {
            Self::Raw { is_empty, .. } => *is_empty,
            Self::Updated { value, .. } => value.is_empty(),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct OdsRowXml {
    extra_attrs: String,
    cells: Vec<OdsCellXml>,
}

struct ParsedOdsTableXml {
    prefix: String,
    suffix: String,
    sheet_name: String,
    rows: Vec<OdsRowXml>,
}

fn tag_full_name(tag: &str) -> &str {
    let trimmed = tag.trim_start_matches('<').trim_start_matches('/');
    let bytes = trimmed.as_bytes();
    let mut end = 0usize;
    while end < bytes.len()
        && !bytes[end].is_ascii_whitespace()
        && bytes[end] != b'/'
        && bytes[end] != b'>'
    {
        end += 1;
    }
    &trimmed[..end]
}

fn strip_xml_attr(opening_tag: &str, attr_to_drop: &str) -> String {
    let is_self_closing = opening_tag.ends_with("/>");
    let inner = opening_tag
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim_end_matches('/')
        .trim();
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let name = &inner[..i];
    let mut out = String::with_capacity(opening_tag.len());
    out.push('<');
    out.push_str(name);
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let attr_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let key = &inner[attr_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b'"' && bytes[i] != b'\'') {
            continue;
        }
        let q = bytes[i];
        i += 1;
        while i < bytes.len() && bytes[i] != q {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        i += 1;
        if key != attr_to_drop {
            out.push(' ');
            out.push_str(&inner[attr_start..i]);
        }
    }
    if is_self_closing {
        out.push_str("/>");
    } else {
        out.push('>');
    }
    out
}

fn strip_ods_row_repeat_attrs(opening_tag: &str) -> String {
    let cleaned = strip_xml_attr(opening_tag, "table:number-rows-repeated");
    let inner = cleaned
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim_end_matches('/')
        .trim();
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    inner[i..].to_string()
}

fn strip_cell_repeat_attr(raw_cell_xml: &str) -> String {
    let Some(open_end) = find_xml_tag_end(raw_cell_xml, 0) else {
        return raw_cell_xml.to_string();
    };
    let open_tag = &raw_cell_xml[..=open_end];
    if extract_xml_attr(open_tag, "table:number-columns-repeated").is_none() {
        return raw_cell_xml.to_string();
    }
    let patched_open = strip_xml_attr(open_tag, "table:number-columns-repeated");
    format!("{patched_open}{}", &raw_cell_xml[open_end + 1..])
}

fn ods_cell_xml_is_empty(open_tag: &str, body: &str) -> bool {
    if extract_xml_attr(open_tag, "office:value").is_some()
        || extract_xml_attr(open_tag, "office:date-value").is_some()
        || extract_xml_attr(open_tag, "office:boolean-value").is_some()
        || extract_xml_attr(open_tag, "office:string-value").is_some()
        || extract_xml_attr(open_tag, "table:formula").is_some()
    {
        return false;
    }
    body.trim().is_empty()
}

/// Finds the byte span `(start, end_excl, sheet_name)` of each top-level `<table:table>` in `content.xml`.
fn locate_ods_tables(xml: &str) -> CoreResult<Vec<(usize, usize, String)>> {
    let mut tables = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = xml[pos..].find('<') {
        let tag_start = pos + rel;
        let Some(tag_end) = find_xml_tag_end(xml, tag_start) else {
            break;
        };
        let tag = &xml[tag_start..=tag_end];
        let is_close = tag.starts_with("</");
        let name = tag_full_name(tag);
        if !is_close && name == "table:table" {
            let sheet_name = extract_xml_attr(tag, "table:name")
                .map(xml_unescape_attr)
                .unwrap_or_else(|| format!("Sheet{}", tables.len() + 1));
            if tag.ends_with("/>") {
                tables.push((tag_start, tag_end + 1, sheet_name));
                pos = tag_end + 1;
                continue;
            }
            // Walk with nesting depth to locate matching `</table:table>`.
            let mut depth = 1usize;
            let mut scan = tag_end + 1;
            let mut close_end = None;
            while let Some(r2) = xml[scan..].find('<') {
                let ts = scan + r2;
                let Some(te) = find_xml_tag_end(xml, ts) else {
                    break;
                };
                let t2 = &xml[ts..=te];
                let t2_close = t2.starts_with("</");
                let t2_name = tag_full_name(t2);
                if t2_name == "table:table" {
                    if t2_close {
                        depth -= 1;
                        if depth == 0 {
                            close_end = Some(te + 1);
                            break;
                        }
                    } else if !t2.ends_with("/>") {
                        depth += 1;
                    }
                }
                scan = te + 1;
            }
            let Some(end_excl) = close_end else {
                return Err(CoreError::ParseError(
                    "ODS content.xml 存在未闭合的 <table:table> 标签 / Unclosed <table:table> element"
                        .into(),
                ));
            };
            tables.push((tag_start, end_excl, sheet_name));
            pos = end_excl;
            continue;
        }
        pos = tag_end + 1;
    }
    Ok(tables)
}

fn parse_ods_row_cells(row_body: &str) -> CoreResult<Vec<OdsCellXml>> {
    let mut raw_entries: Vec<(OdsCellXml, usize)> = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = row_body[pos..].find('<') {
        let c_start = pos + rel;
        let Some(c_open_end) = find_xml_tag_end(row_body, c_start) else {
            break;
        };
        let open_tag = &row_body[c_start..=c_open_end];
        if open_tag.starts_with("</") {
            pos = c_open_end + 1;
            continue;
        }
        let name = tag_full_name(open_tag);
        if name != "table:table-cell" && name != "table:covered-table-cell" {
            pos = c_open_end + 1;
            continue;
        }
        let (cell_end, cell_body, full_xml) = if open_tag.ends_with("/>") {
            (c_open_end + 1, "", &row_body[c_start..=c_open_end])
        } else if let Some((cc_start, cc_end)) =
            find_matching_close_tag(row_body, c_open_end + 1, name)
        {
            (
                cc_end,
                &row_body[c_open_end + 1..cc_start],
                &row_body[c_start..cc_end],
            )
        } else {
            return Err(CoreError::ParseError(
                "ODS 行内存在未闭合的单元格标签 / Unclosed <table:table-cell> element".into(),
            ));
        };
        let repeat = extract_xml_attr(open_tag, "table:number-columns-repeated")
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(1);
        let style_name = extract_xml_attr(open_tag, "table:style-name").map(xml_unescape_attr);
        let is_empty = ods_cell_xml_is_empty(open_tag, cell_body);
        let single_xml = if repeat > 1 {
            strip_cell_repeat_attr(full_xml)
        } else {
            full_xml.to_string()
        };
        raw_entries.push((
            OdsCellXml::Raw {
                style_name,
                raw_xml: single_xml,
                is_empty,
            },
            repeat,
        ));
        pos = cell_end;
    }

    // Drop trailing empty repeated padding cells (LibreOffice often pads to column 1024/16384).
    while raw_entries
        .last()
        .is_some_and(|(cell, _)| cell.is_empty_cell())
    {
        raw_entries.pop();
    }

    let mut cells = Vec::new();
    for (cell, repeat) in raw_entries {
        if cells.len().saturating_add(repeat) > MAX_TABLE_COLS {
            return Err(CoreError::FileTooLarge(format!(
                "ODS 工作表列数超过安全上限 {MAX_TABLE_COLS} 列 / ODS sheet exceeds {MAX_TABLE_COLS} columns"
            )));
        }
        for _ in 0..repeat {
            cells.push(cell.clone());
        }
    }
    Ok(cells)
}

fn parse_ods_target_table(
    content_xml: &str,
    sheet_name: Option<&str>,
) -> CoreResult<ParsedOdsTableXml> {
    let tables = locate_ods_tables(content_xml)?;
    if tables.is_empty() {
        return Err(CoreError::ParseError(
            "ODS 工作簿中不包含任何工作表 / ODS workbook contains no sheets".into(),
        ));
    }
    let (tbl_start, tbl_end, resolved_name) = match sheet_name {
        Some(wanted) => tables
            .into_iter()
            .find(|(_, _, n)| n == wanted)
            .ok_or_else(|| {
                CoreError::NotFound(format!(
                    "ODS 工作簿中不存在工作表 {wanted} / ODS sheet not found: {wanted}"
                ))
            })?,
        None => tables.into_iter().next().ok_or_else(|| {
            CoreError::ParseError("ODS 工作簿中不包含任何工作表".into())
        })?,
    };

    let tbl_xml = &content_xml[tbl_start..tbl_end];
    let Some(tbl_open_end) = find_xml_tag_end(tbl_xml, 0) else {
        return Err(CoreError::ParseError("无效的 ODS <table:table> 标签".into()));
    };

    if tbl_xml[..=tbl_open_end].ends_with("/>") {
        let open_non_self = format!("{}>", tbl_xml[..tbl_open_end].trim_end_matches('/'));
        return Ok(ParsedOdsTableXml {
            prefix: format!("{}{open_non_self}", &content_xml[..tbl_start]),
            suffix: format!("</table:table>{}", &content_xml[tbl_end..]),
            sheet_name: resolved_name,
            rows: Vec::new(),
        });
    }

    let close_tbl_len = "</table:table>".len();
    let body_start_rel = tbl_open_end + 1;
    let body_end_rel = tbl_xml.len().saturating_sub(close_tbl_len);
    let body = &tbl_xml[body_start_rel..body_end_rel];

    // Scan `<table:table-row>` elements (including inside `<table:table-header-rows>` / `<table:table-rows>`).
    let mut raw_rows: Vec<(OdsRowXml, usize)> = Vec::new();
    let mut first_row_span: Option<usize> = None;
    let mut last_row_end: usize = 0;
    let mut pos = 0usize;
    let mut in_row_wrapper = false;

    while let Some(rel) = body[pos..].find('<') {
        let ts = pos + rel;
        let Some(te) = find_xml_tag_end(body, ts) else {
            break;
        };
        let tag = &body[ts..=te];
        let is_close = tag.starts_with("</");
        let name = tag_full_name(tag);

        if matches!(name, "table:table-header-rows" | "table:table-rows") {
            if !is_close {
                if first_row_span.is_none() {
                    first_row_span = Some(ts);
                }
                in_row_wrapper = true;
            } else {
                in_row_wrapper = false;
                last_row_end = te + 1;
            }
            pos = te + 1;
            continue;
        }

        if !is_close && name == "table:table-row" {
            if first_row_span.is_none() {
                first_row_span = Some(ts);
            }
            let (row_end, row_body) = if tag.ends_with("/>") {
                (te + 1, "")
            } else if let Some((rc_start, rc_end)) =
                find_matching_close_tag(body, te + 1, "table:table-row")
            {
                (rc_end, &body[te + 1..rc_start])
            } else {
                return Err(CoreError::ParseError(
                    "ODS 工作表存在未闭合的 <table:table-row> 标签 / Unclosed <table:table-row>"
                        .into(),
                ));
            };
            let repeat = extract_xml_attr(tag, "table:number-rows-repeated")
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|&n| n > 0)
                .unwrap_or(1);
            let extra_attrs = strip_ods_row_repeat_attrs(tag);
            let cells = parse_ods_row_cells(row_body)?;
            raw_rows.push((OdsRowXml { extra_attrs, cells }, repeat));
            if !in_row_wrapper {
                last_row_end = row_end;
            } else {
                last_row_end = last_row_end.max(row_end);
            }
            pos = row_end;
            continue;
        }
        pos = te + 1;
    }

    // Drop trailing empty repeated padding rows (LibreOffice pads to 1,048,576 rows).
    while raw_rows
        .last()
        .is_some_and(|(row, _)| row.cells.iter().all(OdsCellXml::is_empty_cell))
    {
        raw_rows.pop();
    }

    let mut rows: Vec<OdsRowXml> = Vec::new();
    let mut total_cells = 0usize;
    for (row, repeat) in raw_rows {
        let next_len = rows.len().saturating_add(repeat);
        if next_len > MAX_TABLE_ROWS_WITH_HEADER {
            return Err(CoreError::FileTooLarge(format!(
                "ODS 工作表行数 ({next_len}) 超过安全上限 {MAX_TABLE_ROWS} 行"
            )));
        }
        total_cells = total_cells.saturating_add(row.cells.len().saturating_mul(repeat));
        if total_cells > MAX_TABLE_CELLS {
            return Err(CoreError::FileTooLarge(format!(
                "ODS 工作表单元格总数超过安全上限 {MAX_TABLE_CELLS}"
            )));
        }
        for _ in 0..repeat {
            rows.push(row.clone());
        }
    }

    let (prefix_abs_end, suffix_abs_start) = match first_row_span {
        Some(first_rel) => (
            tbl_start + body_start_rel + first_rel,
            tbl_start + body_start_rel + last_row_end,
        ),
        None => (tbl_start + body_end_rel, tbl_start + body_end_rel),
    };

    Ok(ParsedOdsTableXml {
        prefix: content_xml[..prefix_abs_end].to_string(),
        suffix: content_xml[suffix_abs_start..].to_string(),
        sheet_name: resolved_name,
        rows,
    })
}

fn render_updated_ods_cell(style_name: Option<&str>, value: &str) -> String {
    let style_part = match style_name {
        Some(s) if !s.is_empty() => format!(" table:style-name=\"{}\"", xml_escape(s)),
        _ => String::new(),
    };
    if value.is_empty() {
        return format!("<table:table-cell{style_part}/>");
    }
    if is_xlsx_plain_number(value) {
        return format!(
            "<table:table-cell{style_part} office:value-type=\"float\" office:value=\"{value}\"><text:p>{value}</text:p></table:table-cell>"
        );
    }
    let mut paragraphs = String::with_capacity(value.len() + 32);
    for line in value.split('\n') {
        paragraphs.push_str("<text:p>");
        paragraphs.push_str(&xml_escape(line));
        paragraphs.push_str("</text:p>");
    }
    format!(
        "<table:table-cell{style_part} office:value-type=\"string\">{paragraphs}</table:table-cell>"
    )
}

fn serialize_ods_content_xml(parsed: &ParsedOdsTableXml) -> (String, usize, usize) {
    let mut out = String::with_capacity(
        parsed.prefix.len() + parsed.suffix.len() + parsed.rows.len() * 128 + 64,
    );
    out.push_str(&parsed.prefix);
    let mut max_cols = 0usize;
    for row in &parsed.rows {
        max_cols = max_cols.max(row.cells.len());
        out.push_str("<table:table-row");
        out.push_str(&row.extra_attrs);
        out.push('>');
        for cell in &row.cells {
            match cell {
                OdsCellXml::Raw { raw_xml, .. } => out.push_str(raw_xml),
                OdsCellXml::Updated { style_name, value } => {
                    out.push_str(&render_updated_ods_cell(style_name.as_deref(), value));
                }
            }
        }
        out.push_str("</table:table-row>");
    }
    out.push_str(&parsed.suffix);
    (out, parsed.rows.len(), max_cols)
}

fn rewrite_ods_zip_content_xml(
    path: &Path,
    raw_zip: &[u8],
    content_entry_name: &str,
    patched_xml: &str,
) -> CoreResult<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(raw_zip))
        .map_err(|e| CoreError::ParseError(format!("打开 ODS ZIP 失败: {e}")))?;
    let mut out_cursor = Cursor::new(Vec::with_capacity(raw_zip.len() + 4096));
    {
        let mut writer = zip::ZipWriter::new(&mut out_cursor);
        for i in 0..archive.len() {
            let entry = archive
                .by_index_raw(i)
                .map_err(|e| CoreError::ParseError(format!("读取 ODS ZIP 成员失败: {e}")))?;
            if entry.name() == content_entry_name {
                drop(entry);
                let options = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                writer
                    .start_file(content_entry_name, options)
                    .map_err(|e| CoreError::Internal(format!("写入 ODS content.xml 失败: {e}")))?;
                writer
                    .write_all(patched_xml.as_bytes())
                    .map_err(|e| CoreError::Internal(format!("写入 ODS content.xml 内容失败: {e}")))?;
            } else {
                writer
                    .raw_copy_file(entry)
                    .map_err(|e| CoreError::Internal(format!("复制 ODS 未修改成员失败: {e}")))?;
            }
        }
        writer
            .finish()
            .map_err(|e| CoreError::Internal(format!("封装 ODS ZIP 失败: {e}")))?;
    }
    atomic_write_bytes(path, &out_cursor.into_inner())?;
    Ok(())
}

pub(crate) fn apply_structural_edits_to_ods(
    path: &Path,
    sheet_name: Option<&str>,
    edits: &[TableStructuralEdit],
) -> CoreResult<TableEditResult> {
    verify_zip_spreadsheet_budget(path)?;
    let raw_zip = read_table_file_bounded(path, "编辑")?;
    let mut archive = zip::ZipArchive::new(Cursor::new(raw_zip.as_slice()))
        .map_err(|e| CoreError::ParseError(format!("打开 ODS ZIP 失败: {e}")))?;
    let content_entry = find_zip_entry_name_ci(&archive, "content.xml").ok_or_else(|| {
        CoreError::ParseError("ODS 工作簿缺少 content.xml / ODS archive missing content.xml".into())
    })?;
    let content_xml = read_zip_entry_utf8(&mut archive, &content_entry)?;
    drop(archive);

    let mut parsed = parse_ods_target_table(&content_xml, sheet_name)?;
    let mut applied = 0usize;

    for edit in edits {
        match edit {
            TableStructuralEdit::UpdateCell { row, col, value } => {
                if *row > MAX_TABLE_ROWS {
                    return Err(CoreError::InvalidInput(format!(
                        "行索引 {row} 超出上限 {MAX_TABLE_ROWS}"
                    )));
                }
                if *col >= MAX_TABLE_COLS {
                    return Err(CoreError::InvalidInput(format!(
                        "列索引 {col} 超出上限 {MAX_TABLE_COLS}"
                    )));
                }
                if *row >= parsed.rows.len() {
                    parsed.rows.resize_with(*row + 1, OdsRowXml::default);
                }
                let target_row = &mut parsed.rows[*row];
                if *col >= target_row.cells.len() {
                    target_row.cells.resize(
                        *col + 1,
                        OdsCellXml::Updated {
                            style_name: None,
                            value: String::new(),
                        },
                    );
                }
                let style_name = target_row.cells[*col].style_name().map(String::from);
                target_row.cells[*col] = OdsCellXml::Updated {
                    style_name,
                    value: value.clone(),
                };
                applied += 1;
            }
            TableStructuralEdit::InsertRow { at_row, values } => {
                if *at_row > parsed.rows.len() {
                    return Err(CoreError::InvalidInput(format!(
                        "插入行位置 {at_row} 超出当前行数 {}",
                        parsed.rows.len()
                    )));
                }
                if parsed.rows.len() > MAX_TABLE_ROWS {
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
                let cells = values
                    .iter()
                    .map(|v| OdsCellXml::Updated {
                        style_name: None,
                        value: v.clone(),
                    })
                    .collect();
                parsed.rows.insert(
                    *at_row,
                    OdsRowXml {
                        extra_attrs: String::new(),
                        cells,
                    },
                );
                applied += 1;
            }
            TableStructuralEdit::DeleteRow { row } => {
                if *row >= parsed.rows.len() {
                    return Err(CoreError::InvalidInput(format!(
                        "删除行 {row} 不存在 (当前行数 {})",
                        parsed.rows.len()
                    )));
                }
                parsed.rows.remove(*row);
                applied += 1;
            }
            TableStructuralEdit::InsertCol {
                at_col,
                header,
                values,
            } => {
                let max_cols = parsed.rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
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
                let needed_rows = if header.is_empty() && values.is_empty() {
                    parsed.rows.len()
                } else {
                    parsed.rows.len().max(values.len() + 1)
                };
                if needed_rows > MAX_TABLE_ROWS_WITH_HEADER {
                    return Err(CoreError::FileTooLarge(format!(
                        "表格行数超过编辑上限 {MAX_TABLE_ROWS} 行"
                    )));
                }
                if parsed.rows.len() < needed_rows {
                    parsed.rows.resize_with(needed_rows, OdsRowXml::default);
                }
                for (ri, r) in parsed.rows.iter_mut().enumerate() {
                    if r.cells.len() < *at_col {
                        r.cells.resize(
                            *at_col,
                            OdsCellXml::Updated {
                                style_name: None,
                                value: String::new(),
                            },
                        );
                    }
                    let val = if ri == 0 {
                        header.clone()
                    } else {
                        values.get(ri - 1).cloned().unwrap_or_default()
                    };
                    r.cells.insert(
                        *at_col,
                        OdsCellXml::Updated {
                            style_name: None,
                            value: val,
                        },
                    );
                }
                applied += 1;
            }
            TableStructuralEdit::DeleteCol { col } => {
                let max_cols = parsed.rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
                if *col >= max_cols {
                    return Err(CoreError::InvalidInput(format!(
                        "删除列 {col} 不存在 (当前列数 {max_cols})"
                    )));
                }
                for r in &mut parsed.rows {
                    if *col < r.cells.len() {
                        r.cells.remove(*col);
                    }
                }
                applied += 1;
            }
        }
    }

    let (patched_xml, row_count, col_count) = serialize_ods_content_xml(&parsed);
    if applied > 0 {
        rewrite_ods_zip_content_xml(path, &raw_zip, &content_entry, &patched_xml)?;
    }

    Ok(TableEditResult {
        path: clean_display_path(path),
        sheet_name: Some(parsed.sheet_name),
        applied_edits: applied,
        row_count,
        col_count,
    })
}

pub(crate) fn save_ods_cell_edits(
    path: &Path,
    sheet_name: Option<&str>,
    has_header: bool,
    edits: &[TableCellEdit],
) -> CoreResult<usize> {
    if edits.is_empty() {
        return Ok(0);
    }
    verify_zip_spreadsheet_budget(path)?;
    let loaded = load_table_file_with_options(path, sheet_name, None, has_header, false)?;
    let resolved_sheet = loaded.active_sheet.clone();
    let header_offset = usize::from(has_header);

    let mut structural: Vec<TableStructuralEdit> = Vec::new();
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
        let Some(existing_row) = loaded.rows.get(e.row_no - 1) else {
            return Err(CoreError::InvalidInput(format!(
                "行 {} 不存在，文件可能已在外部修改 (row {} not found)",
                e.row_no, e.row_no
            )));
        };
        let old_val = existing_row
            .get(e.column)
            .map(String::as_str)
            .unwrap_or("");
        if old_val != e.value {
            structural.push(TableStructuralEdit::UpdateCell {
                row: e.row_no - 1 + header_offset,
                col: e.column,
                value: e.value.clone(),
            });
        }
    }
    if structural.is_empty() {
        return Ok(0);
    }
    let res = apply_structural_edits_to_ods(path, resolved_sheet.as_deref(), &structural)?;
    Ok(res.applied_edits)
}

// ---------------------------------------------------------------------------
// JSON array-of-objects and array-of-arrays write-back
// ---------------------------------------------------------------------------

enum ParsedJsonTable {
    Objects {
        headers: Vec<String>,
        rows: Vec<HashMap<String, Value>>,
    },
    Arrays {
        rows: Vec<Vec<Value>>,
    },
    Empty,
}

fn json_value_to_cell_str(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn parse_json_cell_value(new_val: &str, existing: Option<&Value>) -> Value {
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
        Some(Value::Number(_)) => parse_json_number_or_string(new_val),
        _ => {
            if new_val == "true" {
                Value::Bool(true)
            } else if new_val == "false" {
                Value::Bool(false)
            } else if is_xlsx_plain_number(new_val) {
                parse_json_number_or_string(new_val)
            } else {
                Value::String(new_val.to_string())
            }
        }
    }
}

fn parse_json_number_or_string(s: &str) -> Value {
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

fn parse_json_table_for_edit(text: &str) -> CoreResult<ParsedJsonTable> {
    let val: Value = serde_json::from_str(text)
        .map_err(|e| CoreError::ParseError(format!("JSON 解析失败: {e}")))?;
    let Some(arr) = val.as_array() else {
        return Err(CoreError::ParseError(
            "JSON 表格数据必须是数组格式 [...]".into(),
        ));
    };
    if arr.len() > MAX_TABLE_ROWS {
        return Err(CoreError::FileTooLarge(format!(
            "JSON 表格行数超过上限 {MAX_TABLE_ROWS} 行"
        )));
    }
    if arr.is_empty() {
        return Ok(ParsedJsonTable::Empty);
    }

    let has_objects = arr.iter().any(Value::is_object);
    let has_arrays = arr.iter().any(Value::is_array);
    if has_objects && !has_arrays {
        let mut headers: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut rows: Vec<HashMap<String, Value>> = Vec::with_capacity(arr.len());
        for item in arr {
            let Some(obj) = item.as_object() else {
                return Err(CoreError::ParseError(
                    "JSON 对象数组中包含非对象元素 / Mixed non-object entry in JSON object array"
                        .into(),
                ));
            };
            let mut row_map = HashMap::with_capacity(obj.len());
            for (k, v) in obj {
                if seen.insert(k.clone()) {
                    if headers.len() >= MAX_TABLE_COLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "JSON 表格列数超过上限 {MAX_TABLE_COLS} 列"
                        )));
                    }
                    headers.push(k.clone());
                }
                row_map.insert(k.clone(), v.clone());
            }
            rows.push(row_map);
        }
        Ok(ParsedJsonTable::Objects { headers, rows })
    } else if has_arrays && !has_objects {
        let mut rows: Vec<Vec<Value>> = Vec::with_capacity(arr.len());
        for item in arr {
            let Some(sub) = item.as_array() else {
                return Err(CoreError::ParseError(
                    "JSON 二维数组中包含非数组元素 / Mixed non-array entry in JSON 2D array".into(),
                ));
            };
            if sub.len() > MAX_TABLE_COLS {
                return Err(CoreError::FileTooLarge(format!(
                    "JSON 表格列数超过上限 {MAX_TABLE_COLS} 列"
                )));
            }
            rows.push(sub.clone());
        }
        Ok(ParsedJsonTable::Arrays { rows })
    } else {
        Err(CoreError::ParseError(
            "JSON 表格仅支持对象数组 [{...}] 或二维数组 [[...]] / JSON table must be an array of objects or 2D array"
                .into(),
        ))
    }
}

fn serialize_json_table_pretty(
    table: &ParsedJsonTable,
    trailing_newline: bool,
) -> CoreResult<String> {
    let mut out = match table {
        ParsedJsonTable::Empty => "[]".to_string(),
        ParsedJsonTable::Arrays { rows } => {
            let val = Value::Array(rows.iter().cloned().map(Value::Array).collect());
            serde_json::to_string_pretty(&val)?
        }
        ParsedJsonTable::Objects { headers, rows } => {
            if rows.is_empty() {
                "[]".to_string()
            } else {
                let mut s = String::with_capacity(rows.len() * headers.len().max(1) * 24 + 16);
                s.push_str("[\n");
                for (ri, row) in rows.iter().enumerate() {
                    s.push_str("  {\n");
                    let mut first = true;
                    for key in headers {
                        let Some(val) = row.get(key) else {
                            continue;
                        };
                        if !first {
                            s.push_str(",\n");
                        }
                        first = false;
                        s.push_str("    ");
                        s.push_str(&serde_json::to_string(key)?);
                        s.push_str(": ");
                        s.push_str(&serde_json::to_string(val)?);
                    }
                    if !first {
                        s.push('\n');
                    }
                    s.push_str("  }");
                    if ri + 1 < rows.len() {
                        s.push(',');
                    }
                    s.push('\n');
                }
                s.push(']');
                s
            }
        }
    };
    if trailing_newline && !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn unique_json_header(headers: &[String], candidate: &str, fallback_col: usize) -> String {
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

pub(crate) fn save_json_cell_edits(path: &Path, edits: &[TableCellEdit]) -> CoreResult<usize> {
    if edits.is_empty() {
        return Ok(0);
    }
    let raw = read_table_file_bounded(path, "编辑")?;
    let (text, _, _, _) = decode_bytes(&raw, None);
    let trailing_newline = text.ends_with('\n');
    let mut table = parse_json_table_for_edit(&text)?;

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
            ParsedJsonTable::Objects { headers, rows } => {
                let Some(row) = rows.get_mut(row_idx) else {
                    return Err(CoreError::InvalidInput(format!(
                        "行 {} 不存在，文件可能已在外部修改 (row {} not found)",
                        e.row_no, e.row_no
                    )));
                };
                while headers.len() <= e.column {
                    let next_col = headers.len();
                    let new_key = unique_json_header(headers, "", next_col);
                    headers.push(new_key);
                }
                let key = &headers[e.column];
                let old_val = row.get(key);
                let old_str = old_val.map(json_value_to_cell_str).unwrap_or_default();
                if old_str != e.value {
                    let new_json = parse_json_cell_value(&e.value, old_val);
                    row.insert(key.clone(), new_json);
                    applied += 1;
                }
            }
            ParsedJsonTable::Arrays { rows } => {
                let Some(row) = rows.get_mut(row_idx) else {
                    return Err(CoreError::InvalidInput(format!(
                        "行 {} 不存在，文件可能已在外部修改 (row {} not found)",
                        e.row_no, e.row_no
                    )));
                };
                if row.len() <= e.column {
                    row.resize(e.column + 1, Value::String(String::new()));
                }
                let old_str = json_value_to_cell_str(&row[e.column]);
                if old_str != e.value {
                    let new_json = parse_json_cell_value(&e.value, Some(&row[e.column]));
                    row[e.column] = new_json;
                    applied += 1;
                }
            }
            ParsedJsonTable::Empty => {
                return Err(CoreError::InvalidInput(format!(
                    "行 {} 不存在，JSON 数组为空 (row {} not found)",
                    e.row_no, e.row_no
                )));
            }
        }
    }

    if applied > 0 {
        let out = serialize_json_table_pretty(&table, trailing_newline)?;
        atomic_write_bytes(path, out.as_bytes())?;
    }
    Ok(applied)
}

pub(crate) fn apply_structural_edits_to_json(
    path: &Path,
    edits: &[TableStructuralEdit],
) -> CoreResult<TableEditResult> {
    let raw = read_table_file_bounded(path, "编辑")?;
    let (text, _, _, _) = decode_bytes(&raw, None);
    let trailing_newline = text.ends_with('\n');
    let mut table = parse_json_table_for_edit(&text)?;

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
                    ParsedJsonTable::Objects { headers, rows } => {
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
                                    "JSON 对象键名不能为空 / JSON object key cannot be empty".into(),
                                ));
                            }
                            if trimmed != old_key {
                                if headers.iter().any(|h| h == trimmed) {
                                    return Err(CoreError::InvalidInput(format!(
                                        "JSON 对象键名重复: {trimmed}"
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
                                let new_key = unique_json_header(headers, "", next_c);
                                headers.push(new_key);
                            }
                            let key = headers[*col].clone();
                            let existing = obj.get(&key);
                            let new_val = parse_json_cell_value(value, existing);
                            obj.insert(key, new_val);
                            applied += 1;
                        }
                    }
                    ParsedJsonTable::Arrays { rows } => {
                        let Some(target) = rows.get_mut(*row) else {
                            return Err(CoreError::InvalidInput(format!(
                                "行 {row} 不存在 (当前行数 {})",
                                rows.len()
                            )));
                        };
                        if target.len() <= *col {
                            target.resize(*col + 1, Value::String(String::new()));
                        }
                        target[*col] = parse_json_cell_value(value, Some(&target[*col]));
                        applied += 1;
                    }
                    ParsedJsonTable::Empty => {
                        return Err(CoreError::InvalidInput(format!(
                            "行 {row} 不存在 (JSON 数组为空)"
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
                    ParsedJsonTable::Empty => {
                        if *at_row > 0 {
                            return Err(CoreError::InvalidInput(format!(
                                "插入行位置 {at_row} 超出当前行数 0"
                            )));
                        }
                        let row_vals = values
                            .iter()
                            .map(|v| parse_json_cell_value(v, None))
                            .collect();
                        table = ParsedJsonTable::Arrays {
                            rows: vec![row_vals],
                        };
                        applied += 1;
                    }
                    ParsedJsonTable::Objects { headers, rows } => {
                        if rows.len() >= MAX_TABLE_ROWS {
                            return Err(CoreError::FileTooLarge(format!(
                                "JSON 表格行数超过上限 {MAX_TABLE_ROWS} 行"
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
                            let new_key = unique_json_header(headers, "", next_c);
                            headers.push(new_key);
                        }
                        let mut obj = HashMap::with_capacity(headers.len());
                        for (ci, key) in headers.iter().enumerate() {
                            let raw_str = values.get(ci).map(String::as_str).unwrap_or("");
                            // Infer existing column type from first non-null sample if present.
                            let col_sample = rows
                                .iter()
                                .find_map(|r| r.get(key).filter(|v| !v.is_null()));
                            obj.insert(key.clone(), parse_json_cell_value(raw_str, col_sample));
                        }
                        rows.insert(insert_idx, obj);
                        applied += 1;
                    }
                    ParsedJsonTable::Arrays { rows } => {
                        if *at_row > rows.len() {
                            return Err(CoreError::InvalidInput(format!(
                                "插入行位置 {at_row} 超出当前行数 {}",
                                rows.len()
                            )));
                        }
                        if rows.len() >= MAX_TABLE_ROWS {
                            return Err(CoreError::FileTooLarge(format!(
                                "JSON 表格行数超过上限 {MAX_TABLE_ROWS} 行"
                            )));
                        }
                        let new_row = values
                            .iter()
                            .enumerate()
                            .map(|(ci, v)| {
                                let sample = if *at_row > 0 && rows.len() > 1 {
                                    rows.iter()
                                        .skip(1)
                                        .find_map(|r| r.get(ci).filter(|x| !x.is_null()))
                                } else {
                                    None
                                };
                                parse_json_cell_value(v, sample)
                            })
                            .collect();
                        rows.insert(*at_row, new_row);
                        applied += 1;
                    }
                }
            }
            TableStructuralEdit::DeleteRow { row } => match &mut table {
                ParsedJsonTable::Objects { rows, .. } => {
                    if *row == 0 || *row > rows.len() {
                        return Err(CoreError::InvalidInput(format!(
                            "删除行 {row} 不存在 (有效数据行范围为 1..={})",
                            rows.len()
                        )));
                    }
                    rows.remove(*row - 1);
                    applied += 1;
                }
                ParsedJsonTable::Arrays { rows } => {
                    if *row >= rows.len() {
                        return Err(CoreError::InvalidInput(format!(
                            "删除行 {row} 不存在 (当前行数 {})",
                            rows.len()
                        )));
                    }
                    rows.remove(*row);
                    applied += 1;
                }
                ParsedJsonTable::Empty => {
                    return Err(CoreError::InvalidInput(format!(
                        "删除行 {row} 不存在 (JSON 数组为空)"
                    )));
                }
            },
            TableStructuralEdit::InsertCol {
                at_col,
                header,
                values,
            } => match &mut table {
                ParsedJsonTable::Empty => {
                    if *at_col > 0 {
                        return Err(CoreError::InvalidInput(format!(
                            "插入列位置 {at_col} 超出当前列数 0"
                        )));
                    }
                    let key = unique_json_header(&[], header, 0);
                    let mut rows = Vec::with_capacity(values.len());
                    for v in values {
                        let mut m = HashMap::new();
                        m.insert(key.clone(), parse_json_cell_value(v, None));
                        rows.push(m);
                    }
                    table = ParsedJsonTable::Objects {
                        headers: vec![key],
                        rows,
                    };
                    applied += 1;
                }
                ParsedJsonTable::Objects { headers, rows } => {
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
                    let key = unique_json_header(headers, header, *at_col);
                    headers.insert(*at_col, key.clone());
                    for (ri, obj) in rows.iter_mut().enumerate() {
                        let raw_val = values.get(ri).map(String::as_str).unwrap_or("");
                        obj.insert(key.clone(), parse_json_cell_value(raw_val, None));
                    }
                    applied += 1;
                }
                ParsedJsonTable::Arrays { rows } => {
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
                    let use_all_values = header.is_empty() && values.len() == rows.len();
                    for (ri, r) in rows.iter_mut().enumerate() {
                        if r.len() < *at_col {
                            r.resize(*at_col, Value::String(String::new()));
                        }
                        let raw_val = if use_all_values {
                            values.get(ri).map(String::as_str).unwrap_or("")
                        } else if ri == 0 {
                            header.as_str()
                        } else {
                            values.get(ri - 1).map(String::as_str).unwrap_or("")
                        };
                        r.insert(*at_col, parse_json_cell_value(raw_val, None));
                    }
                    applied += 1;
                }
            },
            TableStructuralEdit::DeleteCol { col } => match &mut table {
                ParsedJsonTable::Objects { headers, rows } => {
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
                ParsedJsonTable::Arrays { rows } => {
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
                ParsedJsonTable::Empty => {
                    return Err(CoreError::InvalidInput(format!(
                        "删除列 {col} 不存在 (JSON 数组为空)"
                    )));
                }
            },
        }
    }

    let (row_count, col_count) = match &table {
        ParsedJsonTable::Empty => (0, 0),
        ParsedJsonTable::Objects { headers, rows } => {
            let rc = if headers.is_empty() && rows.is_empty() {
                0
            } else {
                rows.len() + 1
            };
            (rc, headers.len())
        }
        ParsedJsonTable::Arrays { rows } => {
            (rows.len(), rows.iter().map(Vec::len).max().unwrap_or(0))
        }
    };

    if applied > 0 {
        let out = serialize_json_table_pretty(&table, trailing_newline)?;
        atomic_write_bytes(path, out.as_bytes())?;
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
// Export any table (especially legacy binary .xls / .xlsb) as a clean .xlsx
// ---------------------------------------------------------------------------

fn apply_structural_edits_to_grid(
    rows: &mut Vec<Vec<String>>,
    edits: &[TableStructuralEdit],
) -> CoreResult<usize> {
    let row_limit = MAX_TABLE_ROWS_WITH_HEADER;
    let mut applied = 0usize;
    for edit in edits {
        match edit {
            TableStructuralEdit::UpdateCell { row, col, value } => {
                if *row > MAX_TABLE_ROWS {
                    return Err(CoreError::InvalidInput(format!(
                        "行索引 {row} 超出上限 {MAX_TABLE_ROWS}"
                    )));
                }
                if *col >= MAX_TABLE_COLS {
                    return Err(CoreError::InvalidInput(format!(
                        "列索引 {col} 超出上限 {MAX_TABLE_COLS}"
                    )));
                }
                if *row >= rows.len() {
                    rows.resize_with(*row + 1, Vec::new);
                }
                let target = &mut rows[*row];
                if target.len() <= *col {
                    target.resize(*col + 1, String::new());
                }
                target[*col] = value.clone();
                applied += 1;
            }
            TableStructuralEdit::InsertRow { at_row, values } => {
                if *at_row > rows.len() {
                    return Err(CoreError::InvalidInput(format!(
                        "插入行位置 {at_row} 超出当前行数 {}",
                        rows.len()
                    )));
                }
                if rows.len() >= row_limit {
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
                rows.insert(*at_row, values.clone());
                applied += 1;
            }
            TableStructuralEdit::DeleteRow { row } => {
                if *row >= rows.len() {
                    return Err(CoreError::InvalidInput(format!(
                        "删除行 {row} 不存在 (当前行数 {})",
                        rows.len()
                    )));
                }
                rows.remove(*row);
                applied += 1;
            }
            TableStructuralEdit::InsertCol {
                at_col,
                header,
                values,
            } => {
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
                if rows.is_empty() && (!header.is_empty() || !values.is_empty()) {
                    rows.push(vec![header.clone()]);
                    for v in values {
                        rows.push(vec![v.clone()]);
                    }
                } else {
                    let needed = rows.len().max(if header.is_empty() && values.is_empty() {
                        0
                    } else {
                        values.len() + 1
                    });
                    if needed > row_limit {
                        return Err(CoreError::FileTooLarge(format!(
                            "表格行数超过编辑上限 {MAX_TABLE_ROWS} 行"
                        )));
                    }
                    if rows.len() < needed {
                        rows.resize_with(needed, Vec::new);
                    }
                    for (ri, r) in rows.iter_mut().enumerate() {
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
                }
                applied += 1;
            }
            TableStructuralEdit::DeleteCol { col } => {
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
        }
    }
    Ok(applied)
}

fn sanitize_xlsx_sheet_name(raw: &str, fallback_idx: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':'))
        .take(31)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        format!("Sheet{fallback_idx}")
    } else {
        trimmed.to_string()
    }
}

fn build_xlsx_sheet_xml(rows: &[Vec<String>]) -> String {
    use std::fmt::Write as _;
    let max_r = rows.len();
    let max_c = rows.iter().map(Vec::len).max().unwrap_or(0);
    let dim = if max_r > 0 && max_c > 0 {
        format!("A1:{}{max_r}", col_index_to_a1(max_c - 1))
    } else {
        "A1".to_string()
    };
    let mut xml = String::with_capacity(rows.len() * max_c.max(1) * 40 + 256);
    let _ = write!(
        xml,
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
<dimension ref=\"{dim}\"/><sheetData>"
    );
    for (ri, row) in rows.iter().enumerate() {
        let r1 = ri + 1;
        let _ = write!(xml, "<row r=\"{r1}\">");
        for (ci, val) in row.iter().enumerate() {
            if !val.is_empty() {
                xml.push_str(&render_updated_xlsx_cell("", r1, ci, None, val));
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    xml
}

fn write_xlsx_workbook_bytes(sheets: &[(String, Vec<Vec<String>>)]) -> CoreResult<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::with_capacity(8192));
    {
        let mut w = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);

        let mut overrides = String::new();
        let mut wb_sheets = String::new();
        let mut wb_rels = String::new();

        for (idx, (name, _)) in sheets.iter().enumerate() {
            let n = idx + 1;
            overrides.push_str(&format!(
                "<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
            ));
            wb_sheets.push_str(&format!(
                "<sheet name=\"{}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>",
                xml_escape(name)
            ));
            wb_rels.push_str(&format!(
                "<Relationship Id=\"rId{n}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"
            ));
        }
        let styles_rid = sheets.len() + 1;
        overrides.push_str(
            "<Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>",
        );
        wb_rels.push_str(&format!(
            "<Relationship Id=\"rId{styles_rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>"
        ));

        let content_types = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
{overrides}</Types>"
        );
        let root_rels = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>\
</Relationships>";
        let workbook = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\
<sheets>{wb_sheets}</sheets></workbook>"
        );
        let workbook_rels = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
{wb_rels}</Relationships>"
        );
        let styles_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
<fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts>\
<fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills>\
<borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>\
<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>\
<cellXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/></cellXfs>\
</styleSheet>";

        let write_entry = |zip_w: &mut zip::ZipWriter<&mut Cursor<Vec<u8>>>,
                           name: &str,
                           body: &str|
         -> CoreResult<()> {
            zip_w
                .start_file(name, opts)
                .map_err(|e| CoreError::Internal(format!("写入 XLSX 成员 {name} 失败: {e}")))?;
            zip_w
                .write_all(body.as_bytes())
                .map_err(|e| CoreError::Internal(format!("写入 XLSX 内容 {name} 失败: {e}")))?;
            Ok(())
        };

        write_entry(&mut w, "[Content_Types].xml", &content_types)?;
        write_entry(&mut w, "_rels/.rels", root_rels)?;
        write_entry(&mut w, "xl/workbook.xml", &workbook)?;
        write_entry(&mut w, "xl/_rels/workbook.xml.rels", &workbook_rels)?;
        write_entry(&mut w, "xl/styles.xml", styles_xml)?;

        for (idx, (_, rows)) in sheets.iter().enumerate() {
            let sheet_xml = build_xlsx_sheet_xml(rows);
            write_entry(
                &mut w,
                &format!("xl/worksheets/sheet{}.xml", idx + 1),
                &sheet_xml,
            )?;
        }
        w.finish()
            .map_err(|e| CoreError::Internal(format!("封装 XLSX 失败: {e}")))?;
    }
    Ok(cursor.into_inner())
}

/// Writes a 2D cell grid directly to a single-sheet `.xlsx` file atomically.
pub(crate) fn export_grid_as_xlsx(
    output_xlsx_path: &Path,
    sheet_name: Option<&str>,
    rows: &[Vec<String>],
) -> CoreResult<usize> {
    validate_path(output_xlsx_path)?;
    let sname = sanitize_xlsx_sheet_name(sheet_name.unwrap_or("Sheet1"), 1);
    let sheets_data = vec![(sname, rows.to_vec())];
    let xlsx_bytes = write_xlsx_workbook_bytes(&sheets_data)?;
    atomic_write_bytes(output_xlsx_path, &xlsx_bytes)?;
    Ok(rows.len())
}

/// Loads any supported table (including legacy binary `.xls` / `.xlsb`, multi-sheet workbooks,
/// `.ods`, `.html`, `.csv`, `.tsv`, `.json`), applies `edits` to the target sheet, and writes
/// a clean `.xlsx` workbook atomically to `output_xlsx_path`.
///
/// Returns the total number of rows written to the target worksheet.
pub fn export_table_as_xlsx(
    source_path: &Path,
    sheet_name: Option<&str>,
    edits: &[TableStructuralEdit],
    output_xlsx_path: &Path,
) -> CoreResult<usize> {
    validate_path(source_path)?;
    validate_path(output_xlsx_path)?;
    if !source_path.is_file() {
        return Err(CoreError::NotFound(source_path.display().to_string()));
    }
    let meta = std::fs::metadata(source_path)?;
    if meta.len() > MAX_TABLE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过表格导出文件大小上限 128 MB",
            source_path.display()
        )));
    }

    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut sheets_data: Vec<(String, Vec<Vec<String>>)> = Vec::new();
    let target_idx: usize;

    if is_spreadsheet_ext(&ext) {
        if matches!(ext.as_str(), "xlsx" | "xlsm" | "xlsb" | "ods") {
            verify_zip_spreadsheet_budget(source_path)?;
        }
        let mut wb = open_workbook_auto(source_path)
            .map_err(|e| CoreError::ParseError(format!("打开工作簿失败: {e}")))?;
        let names = wb.sheet_names().to_vec();
        if names.is_empty() {
            sheets_data.push(("Sheet1".to_string(), Vec::new()));
            target_idx = 0;
        } else {
            target_idx = match sheet_name {
                Some(wanted) => names
                    .iter()
                    .position(|n| n == wanted)
                    .ok_or_else(|| {
                        CoreError::NotFound(format!(
                            "工作簿中不存在工作表 {wanted} / Worksheet not found: {wanted}"
                        ))
                    })?,
                None => 0,
            };
            for (idx, name) in names.iter().enumerate() {
                let range = wb
                    .worksheet_range(name)
                    .map_err(|e| CoreError::ParseError(format!("读取工作表 {name} 失败: {e}")))?;
                if range.height() > MAX_TABLE_ROWS_WITH_HEADER {
                    return Err(CoreError::FileTooLarge(format!(
                        "工作表 {name} 行数 ({}) 超过上限 {MAX_TABLE_ROWS} 行",
                        range.height()
                    )));
                }
                if range.width() > MAX_TABLE_COLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "工作表 {name} 列数 ({}) 超过上限 {MAX_TABLE_COLS} 列",
                        range.width()
                    )));
                }
                let rows: Vec<Vec<String>> = range
                    .rows()
                    .map(|r| r.iter().map(cell_data_to_string).collect())
                    .collect();
                sheets_data.push((sanitize_xlsx_sheet_name(name, idx + 1), rows));
            }
        }
    } else if crate::html_table::is_html_ext(&ext) {
        let raw = read_table_file_bounded(source_path, "导出")?;
        let (text, _, _, _) = decode_bytes(&raw, None);
        let parsed = crate::html_table::parse_html_tables(&text)?;
        if parsed.is_empty() {
            sheets_data.push(("Sheet1".to_string(), Vec::new()));
            target_idx = 0;
        } else {
            target_idx = match sheet_name {
                Some(wanted) => parsed
                    .iter()
                    .position(|t| t.name == wanted)
                    .ok_or_else(|| {
                        CoreError::NotFound(format!(
                            "HTML 文档中不存在表格 {wanted} / HTML table not found: {wanted}"
                        ))
                    })?,
                None => 0,
            };
            for (idx, tbl) in parsed.into_iter().enumerate() {
                sheets_data.push((sanitize_xlsx_sheet_name(&tbl.name, idx + 1), tbl.rows));
            }
        }
    } else if ext == "json" {
        let raw = read_table_file_bounded(source_path, "导出")?;
        let (text, _, _, _) = decode_bytes(&raw, None);
        let parsed = parse_json_table_for_edit(&text)?;
        let rows = match parsed {
            ParsedJsonTable::Empty => Vec::new(),
            ParsedJsonTable::Objects { headers, rows } => {
                let mut grid = Vec::with_capacity(rows.len() + 1);
                grid.push(headers.clone());
                for obj in rows {
                    let row = headers
                        .iter()
                        .map(|k| obj.get(k).map(json_value_to_cell_str).unwrap_or_default())
                        .collect();
                    grid.push(row);
                }
                grid
            }
            ParsedJsonTable::Arrays { rows } => rows
                .into_iter()
                .map(|r| r.iter().map(json_value_to_cell_str).collect())
                .collect(),
        };
        let sname = sanitize_xlsx_sheet_name(sheet_name.unwrap_or("Sheet1"), 1);
        sheets_data.push((sname, rows));
        target_idx = 0;
    } else if crate::sqlite_reader::is_sqlite_ext(&ext) {
        let raw = read_table_file_bounded(source_path, "导出")?;
        let db = crate::sqlite_reader::SqliteDatabase::parse(raw)?;
        let names = db.table_names();
        if names.is_empty() {
            sheets_data.push(("Sheet1".to_string(), Vec::new()));
            target_idx = 0;
        } else {
            target_idx = match sheet_name {
                Some(wanted) => names
                    .iter()
                    .position(|n| n == wanted)
                    .ok_or_else(|| {
                        CoreError::NotFound(format!(
                            "SQLite 数据库中不存在表 {wanted} / SQLite table not found: {wanted}"
                        ))
                    })?,
                None => 0,
            };
            for (idx, name) in names.iter().enumerate() {
                let tbl = db.load_table(Some(name))?;
                let mut grid = Vec::with_capacity(tbl.rows.len() + usize::from(!tbl.headers.is_empty()));
                if !tbl.headers.is_empty() {
                    grid.push(tbl.headers);
                }
                grid.extend(tbl.rows);
                sheets_data.push((sanitize_xlsx_sheet_name(name, idx + 1), grid));
            }
        }
    } else if crate::extra_formats::is_markdown_ext(&ext) {
        let raw = read_table_file_bounded(source_path, "导出")?;
        let (text, _, _, _) = decode_bytes(&raw, None);
        let parsed = crate::extra_formats::parse_markdown_tables(&text)?;
        if parsed.is_empty() {
            sheets_data.push(("Sheet1".to_string(), Vec::new()));
            target_idx = 0;
        } else {
            target_idx = match sheet_name {
                Some(wanted) => parsed
                    .iter()
                    .position(|t| t.name == wanted)
                    .ok_or_else(|| {
                        CoreError::NotFound(format!(
                            "Markdown 文档中不存在表格 {wanted} / Markdown table not found: {wanted}"
                        ))
                    })?,
                None => 0,
            };
            for (idx, tbl) in parsed.into_iter().enumerate() {
                sheets_data.push((sanitize_xlsx_sheet_name(&tbl.name, idx + 1), tbl.rows));
            }
        }
    } else if crate::extra_formats::is_jsonl_ext(&ext) {
        let raw = read_table_file_bounded(source_path, "导出")?;
        let (text, _, _, _) = decode_bytes(&raw, None);
        let loaded = crate::extra_formats::load_jsonl_table_from_text(&text)?;
        let mut grid = Vec::with_capacity(loaded.rows.len() + usize::from(!loaded.headers.is_empty()));
        if !loaded.headers.is_empty() {
            grid.push(loaded.headers);
        }
        grid.extend(loaded.rows);
        let sname = sanitize_xlsx_sheet_name(sheet_name.unwrap_or("Sheet1"), 1);
        sheets_data.push((sname, grid));
        target_idx = 0;
    } else {
        let loaded = load_table_file_with_options(source_path, sheet_name, None, false, false)?;
        let sname = sanitize_xlsx_sheet_name(
            sheet_name
                .or(loaded.active_sheet.as_deref())
                .unwrap_or("Sheet1"),
            1,
        );
        sheets_data.push((sname, loaded.rows));
        target_idx = 0;
    }

    // Deduplicate sanitized Excel sheet names (case-insensitive per OOXML spec).
    let mut seen_lower: HashSet<String> = HashSet::new();
    for (idx, (name, _)) in sheets_data.iter_mut().enumerate() {
        let base = name.clone();
        if !seen_lower.insert(base.to_ascii_lowercase()) {
            let mut n = 2usize;
            loop {
                let suffix = format!(" ({n})");
                let prefix_len = 31usize.saturating_sub(suffix.len());
                let prefix: String = base.chars().take(prefix_len).collect();
                let candidate = format!("{prefix}{suffix}");
                if seen_lower.insert(candidate.to_ascii_lowercase()) {
                    *name = candidate;
                    break;
                }
                n += 1;
                if n > 999 {
                    *name = format!("Sheet{}", idx + 1);
                    break;
                }
            }
        }
    }

    apply_structural_edits_to_grid(&mut sheets_data[target_idx].1, edits)?;
    let written_rows = sheets_data[target_idx].1.len();
    let xlsx_bytes = write_xlsx_workbook_bytes(&sheets_data)?;
    atomic_write_bytes(output_xlsx_path, &xlsx_bytes)?;
    Ok(written_rows)
}
