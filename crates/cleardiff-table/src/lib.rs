mod extra_formats;
mod html_table;
mod live_db;
mod ods_json_edit;
mod parquet_reader;
mod query;
mod sqlite_reader;
mod table_merge;

pub use extra_formats::{
    load_fixed_width_table_from_text, load_jsonl_table_from_text, load_markdown_table_from_text,
    load_sql_dump_table_from_text, load_sql_dump_tables_from_text, looks_like_markdown_table,
    parse_markdown_tables, ParsedMarkdownTable, ParsedSqlTable,
};
pub use html_table::{
    decode_html_entities, load_html_table_from_text, parse_html_tables, ParsedHtmlTable,
};
pub use live_db::{
    compare_live_db_schemas, compare_live_db_tables, diff_live_db_table_infos,
    list_live_db_tables, load_live_db_table, test_live_db_connection, validate_sql_identifier,
    LiveDbColumnInfo, LiveDbConfig, LiveDbConnectionStatus, LiveDbKind, LiveDbSchemaDiffItem,
    LiveDbSchemaDiffKind, LiveDbSchemaDiffResult, LiveDbTableInfo, DEFAULT_LIVE_DB_MAX_ROWS,
    DEFAULT_LIVE_DB_TIMEOUT_SECS, MAX_LIVE_DB_ROWS, MAX_LIVE_DB_TIMEOUT_SECS,
};
pub use ods_json_edit::export_table_as_xlsx;
pub use parquet_reader::{
    inspect_parquet_metadata, is_parquet_magic, load_parquet_table_file,
    load_parquet_table_from_bytes, ParquetColumnInfo, ParquetCompression, ParquetFileMetaInfo,
    ParquetPhysicalType,
};
pub use query::{
    compile_table_filter_expr, compute_table_group_by, evaluate_table_filter_expr,
    CompiledTableFilter, TableGroupByEntry, TableGroupByResult, MAX_GROUP_BY_GROUPS,
};
pub use sqlite_reader::{
    compare_sqlite_database_schemas, compare_sqlite_schemas, is_sqlite_magic, list_sqlite_tables,
    load_sqlite_table_from_bytes, parse_create_table_columns, SqliteDatabase,
    SqliteSchemaDiffItem, SqliteSchemaDiffKind, SqliteSchemaDiffResult, SqliteSchemaObject,
    SqliteTableSchema, SqliteTextEncoding,
};
pub use table_merge::{
    export_merged_table_file, merge_loaded_tables_three_way, merge_tables_three_way,
    TableMergeCell, TableMergeResult, TableMergeRow, TableMergeRowKind, TableMergeSummary,
};

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{Cursor, Read as _, Write as _};
use std::path::Path;

use calamine::{open_workbook_auto, Data, Range, Reader};
use cleardiff_core::{
    atomic_write_bytes, clean_display_path, decode_bytes, validate_path, write_text_file,
    CoreError, CoreResult, LineEnding,
};
use serde::{Deserialize, Serialize};

pub const MAX_TABLE_FILE_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_TABLE_ROWS: usize = 500_000;
pub const MAX_TABLE_COLS: usize = 4_096;
pub const MAX_TABLE_CELLS: usize = 10_000_000;
const MAX_SPREADSHEET_UNCOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_SPREADSHEET_ZIP_ENTRIES: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TableColumnType {
    #[default]
    Auto,
    Text,
    Number,
    Date,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TableColumnRule {
    pub col_index: usize,
    pub col_type: TableColumnType,
    pub numeric_tolerance: Option<f64>,
    pub ignore_case: Option<bool>,
    pub hidden: bool,
}

/// One column sort priority entry used by [`TableCompareOptions::sort_specs`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableSortSpec {
    pub col_index: usize,
    #[serde(default)]
    pub descending: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCompareOptions {
    #[serde(default)]
    pub delimiter: Option<String>,
    #[serde(default = "default_true")]
    pub has_header: bool,
    #[serde(default)]
    pub key_columns: Vec<usize>,
    #[serde(default)]
    pub ignore_case: bool,
    #[serde(default)]
    pub ignore_whitespace: bool,
    #[serde(default)]
    pub numeric_tolerance: Option<f64>,
    #[serde(default)]
    pub left_sheet: Option<String>,
    #[serde(default)]
    pub right_sheet: Option<String>,
    /// Match columns by header name instead of by position (only effective when `has_header`).
    #[serde(default)]
    pub align_by_header: bool,
    /// Indices into the merged result columns (`TableCompareResult::columns`) whose values are not compared.
    #[serde(default)]
    pub ignored_columns: Vec<usize>,
    /// Optional per-column comparison type, tolerance, case rule, and visibility override.
    #[serde(default)]
    pub column_rules: Vec<TableColumnRule>,
    /// Optional custom column display/export order (indices into the base merged columns).
    #[serde(default)]
    pub column_order: Vec<usize>,
    /// When `true` on `.xlsx`/`.xlsm`/`.xls`/`.xlsb`/`.ods`, compare cell formulas (prefixed with `=`)
    /// instead of cached evaluated values, falling back to the cell value when no formula is present.
    #[serde(default)]
    pub compare_formulas: bool,
    /// When `true`, deterministically sorts rows on both sides before diffing (by key columns if
    /// specified, else lexicographically across all non-ignored columns; case-insensitive when
    /// `ignore_case`) so reordered exports align cleanly.
    #[serde(default)]
    pub sort_before_compare: bool,
    /// Optional fixed character widths per column; when non-empty, plain text files are split by
    /// character width safely on UTF-8 boundaries instead of delimiter-based parsing.
    #[serde(default)]
    pub fixed_widths: Vec<usize>,
    /// Canonicalizes common date strings (`2026/1/2`, `2026-01-02`, `2026.01.02`, `01/02/2026`)
    /// to `YYYY-MM-DD` during cell comparison.
    #[serde(default)]
    pub normalize_dates: bool,
    /// Ignores currency symbols (`$`/`¥`/`￥`/`€`/`£`), `%`, and thousands commas when comparing
    /// numeric cells.
    #[serde(default)]
    pub normalize_currency: bool,
    /// Multi-column priority sort specifications applied to both sides before comparison.
    #[serde(default)]
    pub sort_specs: Vec<TableSortSpec>,
}

fn default_true() -> bool {
    true
}

impl Default for TableCompareOptions {
    fn default() -> Self {
        Self {
            delimiter: None,
            has_header: true,
            key_columns: Vec::new(),
            ignore_case: false,
            ignore_whitespace: false,
            numeric_tolerance: None,
            left_sheet: None,
            right_sheet: None,
            align_by_header: false,
            ignored_columns: Vec::new(),
            column_rules: Vec::new(),
            column_order: Vec::new(),
            compare_formulas: false,
            sort_before_compare: false,
            fixed_widths: Vec::new(),
            normalize_dates: false,
            normalize_currency: false,
            sort_specs: Vec::new(),
        }
    }
}

/// How one merged result column maps onto the source columns of each side.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableColumnInfo {
    pub name: String,
    /// Source column index in the left table (`None` when the column only exists on the right).
    pub left_index: Option<usize>,
    /// Source column index in the right table (`None` when the column only exists on the left).
    pub right_index: Option<usize>,
    pub ignored: bool,
    pub is_key: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub col_type: TableColumnType,
    #[serde(default)]
    pub diff_cells: usize,
}

/// A single edited cell to write back into a CSV/TSV/XLSX file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCellEdit {
    /// 1-based data row number (same numbering as `leftRowNo` / `rightRowNo`).
    pub row_no: usize,
    /// 0-based source column index in that file (`leftIndex` / `rightIndex`).
    pub column: usize,
    pub value: String,
}

/// Structural edit operation supporting cell updates, row insertion/deletion,
/// and column insertion/deletion across CSV, TSV, and XLSX/XLSM files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TableStructuralEdit {
    #[serde(rename_all = "camelCase")]
    UpdateCell {
        row: usize,
        col: usize,
        value: String,
    },
    #[serde(rename_all = "camelCase")]
    InsertRow {
        at_row: usize,
        #[serde(default)]
        values: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    DeleteRow { row: usize },
    #[serde(rename_all = "camelCase")]
    InsertCol {
        at_col: usize,
        #[serde(default)]
        header: String,
        #[serde(default)]
        values: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    DeleteCol { col: usize },
}

/// Summary returned after applying structural edits to a table file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableEditResult {
    pub path: String,
    pub sheet_name: Option<String>,
    pub applied_edits: usize,
    pub row_count: usize,
    pub col_count: usize,
}

/// Per-sheet overview produced by [`compare_workbook_sheets`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetDiffSummary {
    pub sheet_name: String,
    /// `"equal" | "modified" | "leftOnly" | "rightOnly"`
    pub status: String,
    pub diff_rows: usize,
    pub left_rows: usize,
    pub right_rows: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TableRowStatus {
    Same,
    Diff,
    LeftOnly,
    RightOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCellDiff {
    pub left: Option<String>,
    pub right: Option<String>,
    pub equal: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableAlignedRow {
    pub row_index: usize,
    pub left_row_no: Option<usize>,
    pub right_row_no: Option<usize>,
    pub status: TableRowStatus,
    pub key_label: Option<String>,
    pub cells: Vec<TableCellDiff>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCompareStats {
    pub total_rows: usize,
    pub same_rows: usize,
    pub diff_rows: usize,
    pub left_only_rows: usize,
    pub right_only_rows: usize,
    pub diff_cells: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableColumnSummary {
    pub col_index: usize,
    pub name: String,
    pub left_non_empty: usize,
    pub right_non_empty: usize,
    pub left_numeric_count: usize,
    pub right_numeric_count: usize,
    pub left_sum: Option<f64>,
    pub right_sum: Option<f64>,
    pub sum_delta: Option<f64>,
    pub left_avg: Option<f64>,
    pub right_avg: Option<f64>,
    pub left_min: Option<f64>,
    pub right_min: Option<f64>,
    pub left_max: Option<f64>,
    pub right_max: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCompareResult {
    pub headers: Vec<String>,
    /// Per merged column mapping (same length/order as `headers` and each row's `cells`).
    #[serde(default)]
    pub columns: Vec<TableColumnInfo>,
    /// True when columns were matched by header name.
    #[serde(default)]
    pub aligned_by_header: bool,
    pub left_sheets: Vec<String>,
    pub right_sheets: Vec<String>,
    pub active_left_sheet: Option<String>,
    pub active_right_sheet: Option<String>,
    pub rows: Vec<TableAlignedRow>,
    pub stats: TableCompareStats,
    /// Per-column non-empty & numeric aggregate statistics across left and right tables.
    #[serde(default)]
    pub column_summaries: Vec<TableColumnSummary>,
}

#[derive(Debug, Clone)]
pub struct LoadedTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub sheets: Vec<String>,
    pub active_sheet: Option<String>,
}

fn detect_delimiter(sample: &str, explicit: Option<&str>) -> CoreResult<u8> {
    if let Some(d) = explicit {
        if !d.is_empty() {
            return match d {
                "\\t" | "tab" | "\t" => Ok(b'\t'),
                ";" => Ok(b';'),
                "|" => Ok(b'|'),
                "," => Ok(b','),
                other => {
                    let bytes = other.as_bytes();
                    if bytes.len() == 1 && bytes[0].is_ascii() {
                        Ok(bytes[0])
                    } else {
                        Err(CoreError::InvalidInput(format!(
                            "自定义分隔符必须是单个 ASCII 字符 (Custom delimiter must be a single ASCII byte, got {other:?})"
                        )))
                    }
                }
            };
        }
    }
    let first_line = sample.lines().next().unwrap_or("");
    let tabs = first_line.matches('\t').count();
    let semis = first_line.matches(';').count();
    let commas = first_line.matches(',').count();
    if tabs > commas && tabs >= semis {
        Ok(b'\t')
    } else if semis > commas {
        Ok(b';')
    } else {
        Ok(b',')
    }
}

pub(crate) fn cell_data_to_string(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{:.0}", f)
            } else {
                f.to_string()
            }
        }
        Data::Int(i) => i.to_string(),
        Data::Bool(b) => b.to_string(),
        Data::DateTime(dt) => dt.to_string(),
        Data::DateTimeIso(s) => s.clone(),
        Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("#{e:?}"),
    }
}

pub fn load_table_from_text(
    text: &str,
    is_json: bool,
    delimiter: Option<&str>,
    has_header: bool,
) -> CoreResult<LoadedTable> {
    if is_json {
        return load_json_table(text)
            .or_else(|json_err| extra_formats::load_jsonl_table_from_text(text).map_err(|_| json_err));
    }
    if delimiter.is_none() && extra_formats::looks_like_markdown_table(text) {
        return extra_formats::load_markdown_table_from_text(text, None, has_header);
    }
    let delim = detect_delimiter(text, delimiter)?;
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delim)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());

    let mut all_rows: Vec<Vec<String>> = Vec::new();
    let row_limit = MAX_TABLE_ROWS + usize::from(has_header);
    let mut total_cells = 0usize;
    let mut rec = csv::StringRecord::new();
    while rdr
        .read_record(&mut rec)
        .map_err(|e| CoreError::ParseError(format!("CSV 解析失败: {e}")))?
    {
        if all_rows.len() >= row_limit {
            return Err(CoreError::FileTooLarge(format!(
                "表格行数超过上限 {MAX_TABLE_ROWS} 行 (Table exceeds {MAX_TABLE_ROWS} rows)"
            )));
        }
        if rec.len() > MAX_TABLE_COLS {
            return Err(CoreError::FileTooLarge(format!(
                "表格列数 ({}) 超过上限 {MAX_TABLE_COLS} 列 (Table exceeds {MAX_TABLE_COLS} columns)",
                rec.len()
            )));
        }
        total_cells = total_cells.saturating_add(rec.len());
        if total_cells > MAX_TABLE_CELLS {
            return Err(CoreError::FileTooLarge(format!(
                "表格单元格总数超过上限 {MAX_TABLE_CELLS} (Table exceeds {MAX_TABLE_CELLS} cells)"
            )));
        }
        all_rows.push(rec.iter().map(String::from).collect());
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
        let max_cols = all_rows.iter().map(Vec::len).max().unwrap_or(0);
        let h = (0..max_cols).map(|i| format!("Col {}", i + 1)).collect();
        (h, all_rows)
    };

    Ok(LoadedTable {
        headers,
        rows,
        sheets: Vec::new(),
        active_sheet: None,
    })
}

fn load_json_table(text: &str) -> CoreResult<LoadedTable> {
    let val: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| CoreError::ParseError(format!("JSON 解析失败: {e}")))?;
    let Some(arr) = val.as_array() else {
        return Err(CoreError::ParseError(
            "JSON 表格数据必须是数组格式 [...]".into(),
        ));
    };
    if arr.len() > MAX_TABLE_ROWS {
        return Err(CoreError::FileTooLarge(format!(
            "JSON 表格行数超过上限 {MAX_TABLE_ROWS} 行 (Table exceeds {MAX_TABLE_ROWS} rows)"
        )));
    }
    let mut header_order: Vec<String> = Vec::new();
    let mut header_seen: HashSet<&str> = HashSet::new();
    for item in arr {
        if let Some(obj) = item.as_object() {
            for k in obj.keys() {
                if header_seen.insert(k.as_str()) {
                    if header_order.len() >= MAX_TABLE_COLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "JSON 表格列数超过上限 {MAX_TABLE_COLS} 列 (Table exceeds {MAX_TABLE_COLS} columns)"
                        )));
                    }
                    header_order.push(k.clone());
                }
            }
        }
    }
    if header_order.len() > MAX_TABLE_COLS {
        return Err(CoreError::FileTooLarge(format!(
            "JSON 表格列数 ({}) 超过上限 {MAX_TABLE_COLS} 列 (Table exceeds {MAX_TABLE_COLS} columns)",
            header_order.len()
        )));
    }
    let est_obj_cells = arr.len().saturating_mul(header_order.len());
    if est_obj_cells > MAX_TABLE_CELLS {
        return Err(CoreError::FileTooLarge(format!(
            "JSON 表格单元格总数 ({est_obj_cells}) 超过上限 {MAX_TABLE_CELLS} (Table exceeds {MAX_TABLE_CELLS} cells)"
        )));
    }
    let mut total_cells = 0usize;
    let mut rows = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(obj) = item.as_object() {
            total_cells = total_cells.saturating_add(header_order.len());
            if total_cells > MAX_TABLE_CELLS {
                return Err(CoreError::FileTooLarge(format!(
                    "JSON 表格单元格总数超过上限 {MAX_TABLE_CELLS} (Table exceeds {MAX_TABLE_CELLS} cells)"
                )));
            }
            let row = header_order
                .iter()
                .map(|k| match obj.get(k) {
                    None | Some(serde_json::Value::Null) => String::new(),
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                })
                .collect();
            rows.push(row);
        } else if let Some(sub) = item.as_array() {
            if sub.len() > MAX_TABLE_COLS {
                return Err(CoreError::FileTooLarge(format!(
                    "JSON 表格列数 ({}) 超过上限 {MAX_TABLE_COLS} 列 (Table exceeds {MAX_TABLE_COLS} columns)",
                    sub.len()
                )));
            }
            total_cells = total_cells.saturating_add(sub.len());
            if total_cells > MAX_TABLE_CELLS {
                return Err(CoreError::FileTooLarge(format!(
                    "JSON 表格单元格总数超过上限 {MAX_TABLE_CELLS} (Table exceeds {MAX_TABLE_CELLS} cells)"
                )));
            }
            rows.push(
                sub.iter()
                    .map(|v| match v {
                        serde_json::Value::String(s) => s.clone(),
                        serde_json::Value::Null => String::new(),
                        other => other.to_string(),
                    })
                    .collect(),
            );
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

pub(crate) fn read_table_file_bounded(path: &Path, label: &str) -> CoreResult<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut raw = Vec::new();
    file.take(MAX_TABLE_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_TABLE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过表格{label}文件大小上限 128 MB",
            path.display()
        )));
    }
    Ok(raw)
}

fn parse_a1_cell_ref(s: &str) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut col = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        let digit = (bytes[i].to_ascii_uppercase() - b'A') as usize + 1;
        col = col.checked_mul(26)?.checked_add(digit)?;
        i += 1;
    }
    if col == 0 || i == bytes.len() {
        return None;
    }
    let row = std::str::from_utf8(&bytes[i..]).ok()?.parse::<usize>().ok()?;
    if row == 0 {
        return None;
    }
    Some((col, row))
}

fn check_xlsx_sheet_bounds(xml_head: &str) -> CoreResult<()> {
    // Guard against sparse-coordinate OOM bombs (e.g., single cell at XFD1048576) before calamine
    // allocates a dense bounding-box matrix.
    if let Some(dim_pos) = xml_head.find("<dimension") {
        let rest = &xml_head[dim_pos..xml_head.len().min(dim_pos + 256)];
        if let Some(ref_pos) = rest.find("ref=\"") {
            let val_rest = &rest[ref_pos + 5..];
            if let Some(end_q) = val_rest.find('"') {
                let dim_ref = &val_rest[..end_q];
                if let Some((start_s, end_s)) = dim_ref.split_once(':') {
                    if let (Some((c1, r1)), Some((c2, r2))) =
                        (parse_a1_cell_ref(start_s), parse_a1_cell_ref(end_s))
                    {
                        let cols = c2.saturating_sub(c1).saturating_add(1);
                        let rows = r2.saturating_sub(r1).saturating_add(1);
                        if rows > MAX_TABLE_ROWS + 1
                            || cols > MAX_TABLE_COLS
                            || rows.saturating_mul(cols) > MAX_TABLE_CELLS
                        {
                            return Err(CoreError::FileTooLarge(format!(
                                "工作表坐标范围 ({rows} 行 × {cols} 列) 超过安全上限，已中止加载以防内存溢出 / Sheet dimension exceeds safety bounds"
                            )));
                        }
                    }
                }
            }
        }
    }
    // Also inspect any explicit `<c r="...">` cell refs in the head slice for sheets without `<dimension>`
    let mut min_c = usize::MAX;
    let mut max_c = 0usize;
    let mut min_r = usize::MAX;
    let mut max_r = 0usize;
    let mut scan = xml_head;
    while let Some(pos) = scan.find("<c ") {
        scan = &scan[pos + 3..];
        let tag_end = scan.find('>').unwrap_or(scan.len().min(128));
        let tag = &scan[..tag_end];
        if let Some(rp) = tag.find("r=\"") {
            let v = &tag[rp + 3..];
            if let Some(eq) = v.find('"') {
                if let Some((c, r)) = parse_a1_cell_ref(&v[..eq]) {
                    min_c = min_c.min(c);
                    max_c = max_c.max(c);
                    min_r = min_r.min(r);
                    max_r = max_r.max(r);
                }
            }
        }
    }
    if max_c >= min_c && max_r >= min_r {
        let cols = max_c - min_c + 1;
        let rows = max_r - min_r + 1;
        if rows > MAX_TABLE_ROWS + 1
            || cols > MAX_TABLE_COLS
            || rows.saturating_mul(cols) > MAX_TABLE_CELLS
        {
            return Err(CoreError::FileTooLarge(format!(
                "工作表单元格跨度 ({rows} 行 × {cols} 列) 超过安全上限 / Sheet cell span exceeds safety bounds"
            )));
        }
    }
    Ok(())
}

/// Guards ZIP-based spreadsheet containers (`.xlsx`, `.xlsm`, `.xlsb`, `.ods`) against forged
/// central-directory ZIP bombs and sparse-coordinate OOM sheets by streaming actual decompressed
/// bytes and inspecting worksheet bounds before `calamine` allocates.
pub(crate) fn verify_zip_spreadsheet_budget(path: &Path) -> CoreResult<()> {
    let file = std::fs::File::open(path)?;
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return Ok(());
    };
    if archive.len() > MAX_SPREADSHEET_ZIP_ENTRIES {
        return Err(CoreError::FileTooLarge(format!(
            "工作簿内部成员数量 ({}) 超过安全上限 ({MAX_SPREADSHEET_ZIP_ENTRIES})",
            archive.len()
        )));
    }
    let mut total_uncompressed = 0u64;
    let mut buf = [0u8; 64 * 1024];
    for i in 0..archive.len() {
        let Ok(mut entry) = archive.by_index(i) else {
            continue;
        };
        if entry.size() > MAX_SPREADSHEET_UNCOMPRESSED_BYTES {
            return Err(CoreError::FileTooLarge(
                "工作簿解压体积超过安全上限 (512 MB)，疑似压缩炸弹 / Spreadsheet exceeds uncompressed safety budget"
                    .to_string(),
            ));
        }
        let is_worksheet_xml = {
            let lower = entry.name().to_ascii_lowercase();
            lower.starts_with("xl/worksheets/sheet") && lower.ends_with(".xml")
        };
        let mut xml_head = if is_worksheet_xml {
            Vec::with_capacity(64 * 1024)
        } else {
            Vec::new()
        };
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if is_worksheet_xml && xml_head.len() < 64 * 1024 {
                let want = (64 * 1024 - xml_head.len()).min(n);
                xml_head.extend_from_slice(&buf[..want]);
            }
            total_uncompressed = total_uncompressed.saturating_add(n as u64);
            if total_uncompressed > MAX_SPREADSHEET_UNCOMPRESSED_BYTES {
                return Err(CoreError::FileTooLarge(
                    "工作簿解压体积超过安全上限 (512 MB)，疑似压缩炸弹 / Spreadsheet exceeds uncompressed safety budget"
                        .to_string(),
                ));
            }
        }
        if is_worksheet_xml && !xml_head.is_empty() {
            let head_str = String::from_utf8_lossy(&xml_head);
            check_xlsx_sheet_bounds(&head_str)?;
        }
    }
    Ok(())
}

fn extract_sheet_rows_from_ranges(
    target_sheet: &str,
    range: &Range<Data>,
    formula_range: Option<&Range<String>>,
    has_header: bool,
) -> CoreResult<Vec<Vec<String>>> {
    let row_limit = MAX_TABLE_ROWS + usize::from(has_header);

    let Some(formulas) = formula_range else {
        if range.height() > row_limit {
            return Err(CoreError::FileTooLarge(format!(
                "工作表 {target_sheet} 行数 ({}) 超过上限 {MAX_TABLE_ROWS} 行",
                range.height()
            )));
        }
        if range.width() > MAX_TABLE_COLS {
            return Err(CoreError::FileTooLarge(format!(
                "工作表 {target_sheet} 列数 ({}) 超过上限 {MAX_TABLE_COLS} 列",
                range.width()
            )));
        }
        let total_cells = range.height().saturating_mul(range.width());
        if total_cells > MAX_TABLE_CELLS {
            return Err(CoreError::FileTooLarge(format!(
                "工作表 {target_sheet} 单元格总数 ({total_cells}) 超过上限 {MAX_TABLE_CELLS}"
            )));
        }
        return Ok(range
            .rows()
            .map(|r| r.iter().map(cell_data_to_string).collect())
            .collect());
    };

    let (min_r, min_c, max_r, max_c) = match (
        range.start().zip(range.end()),
        formulas.start().zip(formulas.end()),
    ) {
        (Some(((r1, c1), (r2, c2))), Some(((fr1, fc1), (fr2, fc2)))) => {
            (r1.min(fr1), c1.min(fc1), r2.max(fr2), c2.max(fc2))
        }
        (Some(((r1, c1), (r2, c2))), None) | (None, Some(((r1, c1), (r2, c2)))) => (r1, c1, r2, c2),
        (None, None) => return Ok(Vec::new()),
    };

    let height = (max_r - min_r) as usize + 1;
    let width = (max_c - min_c) as usize + 1;
    if height > row_limit {
        return Err(CoreError::FileTooLarge(format!(
            "工作表 {target_sheet} 行数 ({height}) 超过上限 {MAX_TABLE_ROWS} 行"
        )));
    }
    if width > MAX_TABLE_COLS {
        return Err(CoreError::FileTooLarge(format!(
            "工作表 {target_sheet} 列数 ({width}) 超过上限 {MAX_TABLE_COLS} 列"
        )));
    }
    let total_cells = height.saturating_mul(width);
    if total_cells > MAX_TABLE_CELLS {
        return Err(CoreError::FileTooLarge(format!(
            "工作表 {target_sheet} 单元格总数 ({total_cells}) 超过上限 {MAX_TABLE_CELLS}"
        )));
    }

    let mut all_rows = Vec::with_capacity(height);
    for r in min_r..=max_r {
        let mut row = Vec::with_capacity(width);
        for c in min_c..=max_c {
            let cell_str = formulas
                .get_value((r, c))
                .filter(|f| !f.is_empty())
                .map(|f| {
                    if f.starts_with('=') {
                        f.clone()
                    } else {
                        format!("={f}")
                    }
                })
                .unwrap_or_else(|| {
                    range
                        .get_value((r, c))
                        .map(cell_data_to_string)
                        .unwrap_or_default()
                });
            row.push(cell_str);
        }
        all_rows.push(row);
    }
    Ok(all_rows)
}

fn load_sheet_from_workbook<RS: std::io::Read + std::io::Seek>(
    wb: &mut calamine::Sheets<RS>,
    target_sheet: &str,
    sheets: Vec<String>,
    has_header: bool,
    compare_formulas: bool,
) -> CoreResult<LoadedTable> {
    let range = wb
        .worksheet_range(target_sheet)
        .map_err(|e| CoreError::ParseError(format!("读取工作表 {target_sheet} 失败: {e}")))?;
    let formula_range = if compare_formulas {
        wb.worksheet_formula(target_sheet).ok()
    } else {
        None
    };

    let all_rows =
        extract_sheet_rows_from_ranges(target_sheet, &range, formula_range.as_ref(), has_header)?;

    if all_rows.is_empty() {
        return Ok(LoadedTable {
            headers: Vec::new(),
            rows: Vec::new(),
            sheets,
            active_sheet: Some(target_sheet.to_string()),
        });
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

    Ok(LoadedTable {
        headers,
        rows,
        sheets,
        active_sheet: Some(target_sheet.to_string()),
    })
}

pub(crate) fn is_spreadsheet_ext(ext: &str) -> bool {
    matches!(ext, "xlsx" | "xls" | "xlsm" | "xlsb" | "ods")
}

/// Loads a table from raw text honoring all [`TableCompareOptions`] (including `fixed_widths`,
/// Markdown pipe tables, JSON/JSONL, and CSV/TSV).
pub fn load_table_from_text_with_options(
    text: &str,
    is_json: bool,
    opts: &TableCompareOptions,
) -> CoreResult<LoadedTable> {
    if !is_json && !opts.fixed_widths.is_empty() {
        return extra_formats::load_fixed_width_table_from_text(
            text,
            &opts.fixed_widths,
            opts.has_header,
        );
    }
    if !is_json && opts.delimiter.is_none() && extra_formats::looks_like_markdown_table(text) {
        return extra_formats::load_markdown_table_from_text(
            text,
            opts.left_sheet.as_deref(),
            opts.has_header,
        );
    }
    load_table_from_text(text, is_json, opts.delimiter.as_deref(), opts.has_header)
}

pub fn load_table_file(
    path: &Path,
    sheet_opt: Option<&str>,
    delimiter: Option<&str>,
    has_header: bool,
) -> CoreResult<LoadedTable> {
    load_table_file_with_options(path, sheet_opt, delimiter, has_header, false)
}

/// Loads a CSV, TSV, JSON, JSONL/NDJSON, Markdown pipe table, HTML table, SQLite 3 database,
/// Apache Parquet file, or spreadsheet table file, optionally reading spreadsheet formulas
/// (prefixed with `=`) instead of cached values when `compare_formulas` is `true`.
pub fn load_table_file_with_options(
    path: &Path,
    sheet_opt: Option<&str>,
    delimiter: Option<&str>,
    has_header: bool,
    compare_formulas: bool,
) -> CoreResult<LoadedTable> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_TABLE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过表格对比文件大小上限 128 MB",
            path.display()
        )));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if is_spreadsheet_ext(&ext) {
        if matches!(ext.as_str(), "xlsx" | "xlsm" | "xlsb" | "ods") {
            verify_zip_spreadsheet_budget(path)?;
        }
        let mut wb = open_workbook_auto(path)
            .map_err(|e| CoreError::ParseError(format!("打开 Excel 工作簿失败: {e}")))?;
        let sheets = wb.sheet_names().to_vec();
        if sheets.is_empty() {
            return Ok(LoadedTable {
                headers: Vec::new(),
                rows: Vec::new(),
                sheets,
                active_sheet: None,
            });
        }
        let target_sheet = sheet_opt
            .filter(|s| sheets.iter().any(|name| name == s))
            .map(String::from)
            .unwrap_or_else(|| sheets[0].clone());

        return load_sheet_from_workbook(
            &mut wb,
            &target_sheet,
            sheets,
            has_header,
            compare_formulas,
        );
    }

    let raw = read_table_file_bounded(path, "对比")?;
    if parquet_reader::is_parquet_ext(&ext) || parquet_reader::is_parquet_magic(&raw) {
        return parquet_reader::load_parquet_table_from_bytes(&raw);
    }
    if sqlite_reader::is_sqlite_ext(&ext) || sqlite_reader::is_sqlite_magic(&raw) {
        return sqlite_reader::load_sqlite_table_from_bytes(&raw, sheet_opt);
    }

    let (text, _, _, _) = decode_bytes(&raw, None);
    if html_table::is_html_ext(&ext) {
        return html_table::load_html_table_from_text(&text, sheet_opt, has_header);
    }
    if extra_formats::is_jsonl_ext(&ext) {
        return extra_formats::load_jsonl_table_from_text(&text);
    }
    if extra_formats::is_markdown_ext(&ext) {
        return extra_formats::load_markdown_table_from_text(&text, sheet_opt, has_header);
    }
    if extra_formats::is_sql_ext(&ext) {
        return extra_formats::load_sql_dump_table_from_text(&text, sheet_opt);
    }
    load_table_from_text(&text, ext == "json", delimiter, has_header)
}

/// Loads a table file honoring full [`TableCompareOptions`], including fixed-width column parsing.
pub fn load_table_file_with_compare_options(
    path: &Path,
    sheet_opt: Option<&str>,
    opts: &TableCompareOptions,
) -> CoreResult<LoadedTable> {
    if !opts.fixed_widths.is_empty() {
        validate_path(path)?;
        if !path.is_file() {
            return Err(CoreError::NotFound(path.display().to_string()));
        }
        let meta = std::fs::metadata(path)?;
        if meta.len() > MAX_TABLE_FILE_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "{} 超过表格对比文件大小上限 128 MB",
                path.display()
            )));
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !is_spreadsheet_ext(&ext)
            && !sqlite_reader::is_sqlite_ext(&ext)
            && !parquet_reader::is_parquet_ext(&ext)
        {
            let raw = read_table_file_bounded(path, "对比")?;
            if parquet_reader::is_parquet_magic(&raw) {
                return parquet_reader::load_parquet_table_from_bytes(&raw);
            }
            if sqlite_reader::is_sqlite_magic(&raw) {
                return sqlite_reader::load_sqlite_table_from_bytes(&raw, sheet_opt);
            }
            let (text, _, _, _) = decode_bytes(&raw, None);
            return extra_formats::load_fixed_width_table_from_text(
                &text,
                &opts.fixed_widths,
                opts.has_header,
            );
        }
    }
    load_table_file_with_options(
        path,
        sheet_opt,
        opts.delimiter.as_deref(),
        opts.has_header,
        opts.compare_formulas,
    )
}

pub(crate) fn parse_flexible_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(v) = t.parse::<f64>() {
        return v.is_finite().then_some(if v == 0.0 { 0.0 } else { v });
    }

    let mut rest = t;
    let mut neg = false;
    if let Some(after) = rest.strip_prefix('-') {
        neg = true;
        rest = after.trim_start();
    } else if let Some(after) = rest.strip_prefix('+') {
        rest = after.trim_start();
    }

    // Strip optional leading currency symbol (`$`, `¥`, `￥`, `€`, `£`, `₹`)
    let mut chars = rest.chars();
    if let Some(first) = chars.next() {
        if matches!(first, '$' | '¥' | '￥' | '€' | '£' | '₹') {
            rest = chars.as_str().trim_start();
            if !neg {
                if let Some(after) = rest.strip_prefix('-') {
                    neg = true;
                    rest = after.trim_start();
                } else if let Some(after) = rest.strip_prefix('+') {
                    rest = after.trim_start();
                }
            }
        }
    }

    // Strip optional trailing `%` or currency symbol
    rest = rest.trim_end();
    if let Some(before) = rest.strip_suffix('%') {
        rest = before.trim_end();
    } else if let Some(last) = rest.chars().next_back() {
        if matches!(last, '$' | '¥' | '￥' | '€' | '£' | '₹') {
            rest = rest[..rest.len() - last.len_utf8()].trim_end();
        }
    }

    if rest.is_empty() || rest.len() > 64 || !rest.is_ascii() {
        return None;
    }

    // Validate thousands grouping if commas are present (e.g. `1,234,567.89`)
    if rest.contains(',') {
        let int_part = rest.split(['.', 'e', 'E']).next().unwrap_or(rest);
        if rest[int_part.len()..].contains(',') {
            return None;
        }
        let mut groups = int_part.split(',');
        let first_grp = groups.next()?;
        if first_grp.is_empty()
            || first_grp.len() > 3
            || !first_grp.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        for grp in groups {
            if grp.len() != 3 || !grp.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
    }

    let mut stack_buf = [0u8; 64];
    let mut len = 0usize;
    for &b in rest.as_bytes() {
        if b == b',' || b == b'_' {
            continue;
        }
        stack_buf[len] = b;
        len += 1;
    }
    let parsed = std::str::from_utf8(&stack_buf[..len])
        .ok()
        .and_then(|compact| compact.parse::<f64>().ok())
        .filter(|v| v.is_finite())?;
    let val = if neg { -parsed } else { parsed };
    Some(if val == 0.0 { 0.0 } else { val })
}

fn parse_date_parts(date_part: &str) -> Option<(i32, u32, u32)> {
    if date_part.len() < 8 || !date_part.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    let sep = if date_part.contains('-') {
        '-'
    } else if date_part.contains('/') {
        '/'
    } else if date_part.contains('.') {
        '.'
    } else {
        return None;
    };
    let mut it = date_part.split(sep);
    let s0 = it.next()?;
    let s1 = it.next()?;
    let s2 = it.next()?;
    if it.next().is_some() {
        return None;
    }
    if s0.is_empty()
        || s1.is_empty()
        || s2.is_empty()
        || !s0.bytes().all(|b| b.is_ascii_digit())
        || !s1.bytes().all(|b| b.is_ascii_digit())
        || !s2.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let p0 = s0.parse::<i32>().ok()?;
    let p1 = s1.parse::<u32>().ok()?;
    let p2 = s2.parse::<u32>().ok()?;
    if s0.len() == 4 && (1..=12).contains(&p1) && (1..=31).contains(&p2) {
        return Some((p0, p1, p2));
    }
    // MM/DD/YYYY (or M/D/YYYY)
    if s2.len() == 4 && (1..=12).contains(&p0) && (1..=31).contains(&p1) {
        return Some((p2 as i32, p0 as u32, p1));
    }
    None
}

fn parse_canonical_date(s: &str) -> Option<(i32, u32, u32)> {
    let t = s.trim();
    if t.len() < 8 || !t.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    let date_part = t.split(['T', ' ']).next().unwrap_or(t);
    parse_date_parts(date_part)
}

fn canonicalize_date_string(s: &str) -> Option<String> {
    let t = s.trim();
    if t.len() < 8 || !t.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    let split_pos = t.find(['T', ' ']);
    let (date_part, time_part) = match split_pos {
        Some(idx) => (&t[..idx], Some(t[idx + 1..].trim())),
        None => (t, None),
    };
    let (y, m, d) = parse_date_parts(date_part)?;
    match time_part {
        Some(tp) if !tp.is_empty() => Some(format!("{y:04}-{m:02}-{d:02} {tp}")),
        _ => Some(format!("{y:04}-{m:02}-{d:02}")),
    }
}

fn parse_summary_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(v) = t.parse::<f64>() {
        return v.is_finite().then_some(v);
    }

    let mut rest = t;
    let mut neg = false;
    if let Some(after) = rest.strip_prefix('-') {
        neg = true;
        rest = after.trim_start();
    } else if let Some(after) = rest.strip_prefix('+') {
        rest = after.trim_start();
    }

    // Strip a single leading currency symbol (`$`, `¥`, `￥`, `€`, `£`, `₹`)
    let mut chars = rest.chars();
    if let Some(first) = chars.next() {
        if matches!(first, '$' | '¥' | '￥' | '€' | '£' | '₹') {
            rest = chars.as_str().trim_start();
            // Also support `$-1,200.50` / `$+500`
            if !neg {
                if let Some(after) = rest.strip_prefix('-') {
                    neg = true;
                    rest = after.trim_start();
                } else if let Some(after) = rest.strip_prefix('+') {
                    rest = after.trim_start();
                }
            }
        }
    }

    if rest.is_empty() || rest.len() > 64 || !rest.is_ascii() {
        return None;
    }

    // Validate optional thousands grouping when commas are present (e.g. `1,234,567.89`).
    if rest.contains(',') {
        let int_part = rest.split(['.', 'e', 'E']).next().unwrap_or(rest);
        if rest[int_part.len()..].contains(',') {
            return None;
        }
        let mut groups = int_part.split(',');
        let first_grp = groups.next()?;
        if first_grp.is_empty()
            || first_grp.len() > 3
            || !first_grp.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        for grp in groups {
            if grp.len() != 3 || !grp.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
    }

    let mut stack_buf = [0u8; 64];
    let mut len = 0usize;
    for &b in rest.as_bytes() {
        if b == b',' {
            continue;
        }
        stack_buf[len] = b;
        len += 1;
    }
    let parsed = std::str::from_utf8(&stack_buf[..len])
        .ok()
        .and_then(|compact| compact.parse::<f64>().ok())
        .filter(|v| v.is_finite())?;
    let val = if neg { -parsed } else { parsed };
    Some(if val == 0.0 { 0.0 } else { val })
}

#[derive(Default)]
struct ColumnSideAccum {
    non_empty: usize,
    numeric_count: usize,
    sum: f64,
    min: f64,
    max: f64,
}

impl ColumnSideAccum {
    fn push(&mut self, raw: &str) {
        if raw.trim().is_empty() {
            return;
        }
        self.non_empty += 1;
        if let Some(v) = parse_summary_number(raw) {
            if self.numeric_count == 0 {
                self.min = v;
                self.max = v;
                self.sum = v;
            } else {
                self.sum += v;
                if v < self.min {
                    self.min = v;
                }
                if v > self.max {
                    self.max = v;
                }
            }
            self.numeric_count += 1;
        }
    }

    fn finish(&self) -> (Option<f64>, Option<f64>, Option<f64>, Option<f64>) {
        if self.numeric_count == 0 {
            return (None, None, None, None);
        }
        let sum = self.sum.is_finite().then_some(self.sum);
        let avg = sum
            .map(|s| s / self.numeric_count as f64)
            .filter(|v| v.is_finite());
        let min = self.min.is_finite().then_some(self.min);
        let max = self.max.is_finite().then_some(self.max);
        (sum, avg, min, max)
    }
}

fn compute_column_summaries(
    left: &LoadedTable,
    right: &LoadedTable,
    columns: &[TableColumnInfo],
) -> Vec<TableColumnSummary> {
    columns
        .iter()
        .enumerate()
        .map(|(col_index, col)| {
            let mut l_acc = ColumnSideAccum::default();
            if let Some(li) = col.left_index {
                for row in &left.rows {
                    if let Some(val) = row.get(li) {
                        l_acc.push(val);
                    }
                }
            }
            let mut r_acc = ColumnSideAccum::default();
            if let Some(ri) = col.right_index {
                for row in &right.rows {
                    if let Some(val) = row.get(ri) {
                        r_acc.push(val);
                    }
                }
            }

            let (left_sum, left_avg, left_min, left_max) = l_acc.finish();
            let (right_sum, right_avg, right_min, right_max) = r_acc.finish();
            let sum_delta = match (left_sum, right_sum) {
                (Some(ls), Some(rs)) => {
                    let d = rs - ls;
                    d.is_finite().then_some(if d == 0.0 { 0.0 } else { d })
                }
                _ => None,
            };

            TableColumnSummary {
                col_index,
                name: col.name.clone(),
                left_non_empty: l_acc.non_empty,
                right_non_empty: r_acc.non_empty,
                left_numeric_count: l_acc.numeric_count,
                right_numeric_count: r_acc.numeric_count,
                left_sum,
                right_sum,
                sum_delta,
                left_avg,
                right_avg,
                left_min,
                right_min,
                left_max,
                right_max,
            }
        })
        .collect()
}

pub(crate) fn build_column_rule_lut(
    columns_len: usize,
    opts: &TableCompareOptions,
) -> Vec<Option<&TableColumnRule>> {
    let mut lut = vec![None; columns_len];
    if opts.column_rules.is_empty() {
        return lut;
    }
    for (ci, slot) in lut.iter_mut().enumerate() {
        let rule_idx = if !opts.column_order.is_empty() {
            opts.column_order.get(ci).copied().unwrap_or(ci)
        } else {
            ci
        };
        *slot = opts.column_rules.iter().find(|r| r.col_index == rule_idx);
    }
    lut
}

pub(crate) fn cells_equal_with_rule(
    a: &str,
    b: &str,
    opts: &TableCompareOptions,
    rule: Option<&TableColumnRule>,
) -> bool {
    let sa = if opts.ignore_whitespace { a.trim() } else { a };
    let sb = if opts.ignore_whitespace { b.trim() } else { b };

    if sa == sb {
        return true;
    }

    let col_type = rule.map(|r| r.col_type).unwrap_or(TableColumnType::Auto);
    let tol = rule
        .and_then(|r| r.numeric_tolerance)
        .or(opts.numeric_tolerance);
    let ic = rule.and_then(|r| r.ignore_case).unwrap_or(opts.ignore_case);

    match col_type {
        TableColumnType::Number => {
            if let (Some(fa), Some(fb)) = (parse_flexible_number(sa), parse_flexible_number(sb)) {
                let effective_tol = tol.filter(|t| t.is_finite() && *t >= 0.0).unwrap_or(0.0);
                return (fa - fb).abs() <= effective_tol;
            }
        }
        TableColumnType::Date => {
            if let (Some(da), Some(db)) = (parse_canonical_date(sa), parse_canonical_date(sb)) {
                return da == db;
            }
        }
        TableColumnType::Auto => {
            if opts.normalize_dates {
                if let (Some(da), Some(db)) =
                    (canonicalize_date_string(sa), canonicalize_date_string(sb))
                {
                    if da == db {
                        return true;
                    }
                }
            }
            if opts.normalize_currency {
                if let (Some(fa), Some(fb)) = (parse_flexible_number(sa), parse_flexible_number(sb))
                {
                    let effective_tol = tol.filter(|t| t.is_finite() && *t >= 0.0).unwrap_or(0.0);
                    if (fa - fb).abs() <= effective_tol {
                        return true;
                    }
                }
            } else if let Some(t) = tol {
                if t.is_finite() && t >= 0.0 {
                    if let (Some(fa), Some(fb)) =
                        (parse_flexible_number(sa), parse_flexible_number(sb))
                    {
                        if (fa - fb).abs() <= t {
                            return true;
                        }
                    }
                }
            }
        }
        TableColumnType::Text => {}
    }

    if ic {
        if sa.is_ascii() && sb.is_ascii() {
            return sa.eq_ignore_ascii_case(sb);
        }
        return sa.to_lowercase() == sb.to_lowercase();
    }
    false
}

#[allow(dead_code)]
fn cells_equal(a: &str, b: &str, opts: &TableCompareOptions) -> bool {
    cells_equal_with_rule(a, b, opts, None)
}

fn normalize_cell_for_signature(raw: &str, opts: &TableCompareOptions) -> String {
    let trimmed = if opts.ignore_whitespace {
        raw.trim()
    } else {
        raw
    };
    if opts.normalize_dates {
        if let Some(canon) = canonicalize_date_string(trimmed) {
            return canon;
        }
    }
    if opts.normalize_currency {
        if let Some(num) = parse_flexible_number(trimmed) {
            return if num == 0.0 {
                "0".to_string()
            } else {
                num.to_string()
            };
        }
    }
    if opts.ignore_case {
        if trimmed.is_ascii() {
            trimmed.to_ascii_lowercase()
        } else {
            trimmed.to_lowercase()
        }
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn make_row_key(
    row: &[String],
    key_cols: &[Option<usize>],
    opts: &TableCompareOptions,
) -> String {
    key_cols
        .iter()
        .map(|idx| {
            let raw = idx
                .and_then(|i| row.get(i))
                .map(String::as_str)
                .unwrap_or("");
            normalize_cell_for_signature(raw, opts)
        })
        .collect::<Vec<_>>()
        .join("\u{1F}")
}

pub(crate) fn table_width(t: &LoadedTable) -> usize {
    t.headers
        .len()
        .max(t.rows.iter().map(Vec::len).max().unwrap_or(0))
}

pub(crate) fn header_norm(h: &str) -> String {
    h.trim().to_lowercase()
}

/// Builds the merged column layout of two tables.
///
/// * Positional mode (default): column `i` of the left table is compared with column `i` of the right.
/// * `align_by_header` (requires `has_header`): columns are paired by header name (exact trimmed match
///   first, then case-insensitive), in left order, followed by right-only columns. Extra data columns
///   beyond the header row are paired positionally.
pub fn build_column_layout(
    left: &LoadedTable,
    right: &LoadedTable,
    opts: &TableCompareOptions,
) -> Vec<TableColumnInfo> {
    let left_cols = table_width(left);
    let right_cols = table_width(right);
    let mut cols: Vec<(String, Option<usize>, Option<usize>)> = Vec::new();

    if opts.align_by_header && opts.has_header {
        let lh = left.headers.len();
        let rh = right.headers.len();
        let mut right_used = vec![false; rh];
        let mut exact_map: HashMap<&str, VecDeque<usize>> = HashMap::with_capacity(rh);
        let mut lower_map: HashMap<String, VecDeque<usize>> = HashMap::with_capacity(rh);
        for (ri, rname) in right.headers.iter().enumerate() {
            let trimmed = rname.trim();
            if !trimmed.is_empty() {
                exact_map.entry(trimmed).or_default().push_back(ri);
                lower_map
                    .entry(header_norm(rname))
                    .or_default()
                    .push_back(ri);
            }
        }
        for (li, name) in left.headers.iter().enumerate() {
            let trimmed = name.trim();
            let matched = if trimmed.is_empty() {
                None
            } else {
                let exact_hit = exact_map.get_mut(trimmed).and_then(|q| {
                    while let Some(ri) = q.pop_front() {
                        if !right_used[ri] {
                            return Some(ri);
                        }
                    }
                    None
                });
                exact_hit.or_else(|| {
                    let norm = header_norm(name);
                    lower_map.get_mut(&norm).and_then(|q| {
                        while let Some(ri) = q.pop_front() {
                            if !right_used[ri] {
                                return Some(ri);
                            }
                        }
                        None
                    })
                })
            };
            if let Some(ri) = matched {
                right_used[ri] = true;
            }
            cols.push((name.clone(), Some(li), matched));
        }
        for (ri, used) in right_used.iter().enumerate() {
            if !used {
                cols.push((right.headers[ri].clone(), None, Some(ri)));
            }
        }
        let extra = left_cols
            .saturating_sub(lh)
            .max(right_cols.saturating_sub(rh));
        for k in 0..extra {
            let l = (lh + k < left_cols).then_some(lh + k);
            let r = (rh + k < right_cols).then_some(rh + k);
            cols.push((String::new(), l, r));
        }
    } else {
        for c in 0..left_cols.max(right_cols) {
            let name = left
                .headers
                .get(c)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| right.headers.get(c).filter(|s| !s.trim().is_empty()))
                .cloned()
                .unwrap_or_default();
            cols.push((
                name,
                (c < left_cols).then_some(c),
                (c < right_cols).then_some(c),
            ));
        }
    }

    let mut built: Vec<TableColumnInfo> = cols
        .into_iter()
        .enumerate()
        .map(|(i, (name, left_index, right_index))| {
            let rule = opts.column_rules.iter().find(|r| r.col_index == i);
            TableColumnInfo {
                name: if name.trim().is_empty() {
                    format!("Col {}", i + 1)
                } else {
                    name
                },
                left_index,
                right_index,
                ignored: opts.ignored_columns.contains(&i),
                is_key: opts.key_columns.contains(&i),
                hidden: rule.is_some_and(|r| r.hidden),
                col_type: rule.map(|r| r.col_type).unwrap_or(TableColumnType::Auto),
                diff_cells: 0,
            }
        })
        .collect();

    if !opts.column_order.is_empty() {
        let len = built.len();
        let mut seen = vec![false; len];
        let mut reordered = Vec::with_capacity(len);
        for &idx in &opts.column_order {
            if idx < len && !seen[idx] {
                seen[idx] = true;
                reordered.push(built[idx].clone());
            }
        }
        for (idx, item) in built.into_iter().enumerate() {
            if !seen[idx] {
                reordered.push(item);
            }
        }
        built = reordered;
    }
    built
}

fn make_row_signature(
    row: &[String],
    columns: &[TableColumnInfo],
    is_left: bool,
    opts: &TableCompareOptions,
) -> String {
    let mut sig = String::new();
    for col in columns {
        if col.ignored {
            continue;
        }
        let idx = if is_left {
            col.left_index
        } else {
            col.right_index
        };
        let raw = idx
            .and_then(|i| row.get(i))
            .map(String::as_str)
            .unwrap_or("");
        sig.push_str(&normalize_cell_for_signature(raw, opts));
        sig.push('\u{1F}');
    }
    sig
}

const KEYLESS_ALIGN_ROW_BUDGET: usize = 20_000;

type IndexedRow<'a> = (usize, &'a Vec<String>);

fn build_row_sort_key(
    row: &[String],
    columns: &[TableColumnInfo],
    rule_lut: &[Option<&TableColumnRule>],
    key_col_positions: &[usize],
    is_left: bool,
    opts: &TableCompareOptions,
) -> Vec<String> {
    let normalize = |ci: usize| -> String {
        let col = &columns[ci];
        let idx = if is_left {
            col.left_index
        } else {
            col.right_index
        };
        let raw = idx
            .and_then(|i| row.get(i))
            .map(String::as_str)
            .unwrap_or("");
        let trimmed = if opts.ignore_whitespace {
            raw.trim()
        } else {
            raw
        };
        let ic = rule_lut
            .get(ci)
            .copied()
            .flatten()
            .and_then(|r| r.ignore_case)
            .unwrap_or(opts.ignore_case);
        if ic {
            if trimmed.is_ascii() {
                trimmed.to_ascii_lowercase()
            } else {
                trimmed.to_lowercase()
            }
        } else {
            trimmed.to_string()
        }
    };

    let mut key = Vec::with_capacity(columns.len() + key_col_positions.len());
    for &ci in key_col_positions {
        key.push(normalize(ci));
    }
    let mut added_non_ignored = false;
    for (ci, col) in columns.iter().enumerate() {
        if !col.ignored {
            key.push(normalize(ci));
            added_non_ignored = true;
        }
    }
    if !added_non_ignored {
        for ci in 0..columns.len() {
            key.push(normalize(ci));
        }
    }
    key
}

#[derive(Debug, Clone, PartialEq)]
enum SortKeyValue {
    Empty,
    Date(i32, u32, u32),
    Number(f64),
    Text(String),
}

impl Eq for SortKeyValue {}

impl PartialOrd for SortKeyValue {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SortKeyValue {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let rank = |v: &Self| -> u8 {
            match v {
                Self::Empty => 0,
                Self::Date(..) => 1,
                Self::Number(_) => 2,
                Self::Text(_) => 3,
            }
        };
        match (self, other) {
            (Self::Empty, Self::Empty) => std::cmp::Ordering::Equal,
            (Self::Date(y1, m1, d1), Self::Date(y2, m2, d2)) => {
                (y1, m1, d1).cmp(&(y2, m2, d2))
            }
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            _ => rank(self).cmp(&rank(other)),
        }
    }
}

fn build_typed_sort_value(
    raw: &str,
    col_type: TableColumnType,
    ic: bool,
    opts: &TableCompareOptions,
) -> SortKeyValue {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return SortKeyValue::Empty;
    }
    if col_type == TableColumnType::Date || (col_type == TableColumnType::Auto && opts.normalize_dates)
    {
        if let Some((y, m, d)) = parse_canonical_date(trimmed) {
            return SortKeyValue::Date(y, m, d);
        }
    }
    if col_type != TableColumnType::Text {
        let num = if col_type == TableColumnType::Number || opts.normalize_currency {
            parse_flexible_number(trimmed)
        } else {
            trimmed.parse::<f64>().ok().filter(|v| v.is_finite())
        };
        if let Some(n) = num {
            return SortKeyValue::Number(if n == 0.0 { 0.0 } else { n });
        }
    }
    let val = if opts.ignore_whitespace { trimmed } else { raw };
    if ic {
        if val.is_ascii() {
            SortKeyValue::Text(val.to_ascii_lowercase())
        } else {
            SortKeyValue::Text(val.to_lowercase())
        }
    } else {
        SortKeyValue::Text(val.to_string())
    }
}

type MultiColSortKey = (Vec<SortKeyValue>, Vec<String>);

fn build_multi_col_sort_key(
    row: &[String],
    columns: &[TableColumnInfo],
    rule_lut: &[Option<&TableColumnRule>],
    is_left: bool,
    opts: &TableCompareOptions,
) -> MultiColSortKey {
    let mut primary = Vec::with_capacity(opts.sort_specs.len());
    for spec in &opts.sort_specs {
        if let Some(col) = columns.get(spec.col_index) {
            let idx = if is_left {
                col.left_index
            } else {
                col.right_index
            };
            let raw = idx
                .and_then(|i| row.get(i))
                .map(String::as_str)
                .unwrap_or("");
            let rule = rule_lut.get(spec.col_index).copied().flatten();
            let col_type = rule.map(|r| r.col_type).unwrap_or(TableColumnType::Auto);
            let ic = rule.and_then(|r| r.ignore_case).unwrap_or(opts.ignore_case);
            primary.push(build_typed_sort_value(raw, col_type, ic, opts));
        } else {
            primary.push(SortKeyValue::Empty);
        }
    }

    let mut tie_breaker = Vec::with_capacity(columns.len());
    for col in columns {
        if col.ignored {
            continue;
        }
        let idx = if is_left {
            col.left_index
        } else {
            col.right_index
        };
        let raw = idx
            .and_then(|i| row.get(i))
            .map(String::as_str)
            .unwrap_or("");
        tie_breaker.push(normalize_cell_for_signature(raw, opts));
    }

    (primary, tie_breaker)
}

fn cmp_multi_col_sort_keys(
    a: &MultiColSortKey,
    b: &MultiColSortKey,
    specs: &[TableSortSpec],
) -> std::cmp::Ordering {
    for (idx, spec) in specs.iter().enumerate() {
        let ord = a.0[idx].cmp(&b.0[idx]);
        let directed = if spec.descending { ord.reverse() } else { ord };
        if directed != std::cmp::Ordering::Equal {
            return directed;
        }
    }
    a.1.cmp(&b.1)
}

fn sort_indexed_rows_by_specs<'a>(
    rows: &mut Vec<IndexedRow<'a>>,
    columns: &[TableColumnInfo],
    rule_lut: &[Option<&TableColumnRule>],
    is_left: bool,
    opts: &TableCompareOptions,
) {
    let mut keyed: Vec<(MultiColSortKey, IndexedRow<'a>)> = rows
        .drain(..)
        .map(|item| {
            let k = build_multi_col_sort_key(item.1, columns, rule_lut, is_left, opts);
            (k, item)
        })
        .collect();
    keyed.sort_by(|a, b| cmp_multi_col_sort_keys(&a.0, &b.0, &opts.sort_specs));
    rows.extend(keyed.into_iter().map(|(_, item)| item));
}

fn sort_indexed_rows<'a>(
    rows: &mut Vec<IndexedRow<'a>>,
    columns: &[TableColumnInfo],
    rule_lut: &[Option<&TableColumnRule>],
    key_col_positions: &[usize],
    is_left: bool,
    opts: &TableCompareOptions,
) {
    let mut keyed: Vec<(Vec<String>, IndexedRow<'a>)> = rows
        .drain(..)
        .map(|item| {
            let k = build_row_sort_key(item.1, columns, rule_lut, key_col_positions, is_left, opts);
            (k, item)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    rows.extend(keyed.into_iter().map(|(_, item)| item));
}

#[allow(clippy::too_many_arguments)]
fn compare_tables_keyless_aligned(
    left_rows: &[IndexedRow<'_>],
    right_rows: &[IndexedRow<'_>],
    columns: &[TableColumnInfo],
    rule_lut: &[Option<&TableColumnRule>],
    opts: &TableCompareOptions,
    aligned: &mut Vec<TableAlignedRow>,
    stats: &mut TableCompareStats,
) {
    let total_rows = left_rows.len().saturating_add(right_rows.len());
    if total_rows > KEYLESS_ALIGN_ROW_BUDGET {
        let max_rows = left_rows.len().max(right_rows.len());
        for i in 0..max_rows {
            push_aligned_row(
                aligned,
                stats,
                columns,
                rule_lut,
                left_rows.get(i).copied(),
                right_rows.get(i).copied(),
                None,
                opts,
            );
        }
        return;
    }

    let mut intern: HashMap<String, u32> = HashMap::with_capacity(total_rows.min(4096));
    let mut next_id = 0u32;
    let mut l_ids = Vec::with_capacity(left_rows.len());
    for &(_, row) in left_rows {
        let sig = make_row_signature(row, columns, true, opts);
        let id = *intern.entry(sig).or_insert_with(|| {
            let cur = next_id;
            next_id += 1;
            cur
        });
        l_ids.push(id);
    }
    let mut r_ids = Vec::with_capacity(right_rows.len());
    for &(_, row) in right_rows {
        let sig = make_row_signature(row, columns, false, opts);
        let id = *intern.entry(sig).or_insert_with(|| {
            let cur = next_id;
            next_id += 1;
            cur
        });
        r_ids.push(id);
    }

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let ops = similar::capture_diff_slices_deadline(
        similar::Algorithm::Myers,
        &l_ids,
        &r_ids,
        Some(deadline),
    );
    for op in ops {
        match op {
            similar::DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                for k in 0..len {
                    let li = old_index + k;
                    let ri = new_index + k;
                    push_aligned_row(
                        aligned,
                        stats,
                        columns,
                        rule_lut,
                        Some(left_rows[li]),
                        Some(right_rows[ri]),
                        None,
                        opts,
                    );
                }
            }
            similar::DiffOp::Delete {
                old_index,
                old_len,
                ..
            } => {
                for k in 0..old_len {
                    let li = old_index + k;
                    push_aligned_row(
                        aligned,
                        stats,
                        columns,
                        rule_lut,
                        Some(left_rows[li]),
                        None,
                        None,
                        opts,
                    );
                }
            }
            similar::DiffOp::Insert {
                new_index,
                new_len,
                ..
            } => {
                for k in 0..new_len {
                    let ri = new_index + k;
                    push_aligned_row(
                        aligned,
                        stats,
                        columns,
                        rule_lut,
                        None,
                        Some(right_rows[ri]),
                        None,
                        opts,
                    );
                }
            }
            similar::DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let paired = old_len.min(new_len);
                for k in 0..paired {
                    let li = old_index + k;
                    let ri = new_index + k;
                    push_aligned_row(
                        aligned,
                        stats,
                        columns,
                        rule_lut,
                        Some(left_rows[li]),
                        Some(right_rows[ri]),
                        None,
                        opts,
                    );
                }
                for k in paired..old_len {
                    let li = old_index + k;
                    push_aligned_row(
                        aligned,
                        stats,
                        columns,
                        rule_lut,
                        Some(left_rows[li]),
                        None,
                        None,
                        opts,
                    );
                }
                for k in paired..new_len {
                    let ri = new_index + k;
                    push_aligned_row(
                        aligned,
                        stats,
                        columns,
                        rule_lut,
                        None,
                        Some(right_rows[ri]),
                        None,
                        opts,
                    );
                }
            }
        }
    }
}

pub fn compare_tables(
    left: &LoadedTable,
    right: &LoadedTable,
    opts: &TableCompareOptions,
) -> TableCompareResult {
    let mut columns = build_column_layout(left, right, opts);
    let headers: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
    let rule_lut = build_column_rule_lut(columns.len(), opts);

    let key_col_positions: Vec<usize> = columns
        .iter()
        .enumerate()
        .filter_map(|(ci, c)| c.is_key.then_some(ci))
        .collect();
    let key_infos: Vec<&TableColumnInfo> =
        key_col_positions.iter().map(|&ci| &columns[ci]).collect();
    let left_keys: Vec<Option<usize>> = key_infos.iter().map(|c| c.left_index).collect();
    let right_keys: Vec<Option<usize>> = key_infos.iter().map(|c| c.right_index).collect();

    let mut left_indexed: Vec<IndexedRow<'_>> = left
        .rows
        .iter()
        .enumerate()
        .map(|(idx, row)| (idx + 1, row))
        .collect();
    let mut right_indexed: Vec<IndexedRow<'_>> = right
        .rows
        .iter()
        .enumerate()
        .map(|(idx, row)| (idx + 1, row))
        .collect();

    if !opts.sort_specs.is_empty() {
        sort_indexed_rows_by_specs(&mut left_indexed, &columns, &rule_lut, true, opts);
        sort_indexed_rows_by_specs(&mut right_indexed, &columns, &rule_lut, false, opts);
    } else if opts.sort_before_compare {
        sort_indexed_rows(
            &mut left_indexed,
            &columns,
            &rule_lut,
            &key_col_positions,
            true,
            opts,
        );
        sort_indexed_rows(
            &mut right_indexed,
            &columns,
            &rule_lut,
            &key_col_positions,
            false,
            opts,
        );
    }

    let mut aligned: Vec<TableAlignedRow> = Vec::new();
    let mut stats = TableCompareStats::default();
    let mut col_diff_counts = vec![0usize; columns.len()];

    if !key_infos.is_empty() {
        // Key-column aligned comparison (supports unsorted row matching by key columns)
        let mut left_buckets: HashMap<String, Vec<IndexedRow<'_>>> = HashMap::new();
        let mut right_buckets: HashMap<String, Vec<IndexedRow<'_>>> = HashMap::new();
        let mut key_order: Vec<String> = Vec::new();

        for &(orig_no, row) in &left_indexed {
            let k = make_row_key(row, &left_keys, opts);
            if !left_buckets.contains_key(&k) {
                key_order.push(k.clone());
            }
            left_buckets.entry(k).or_default().push((orig_no, row));
        }
        for &(orig_no, row) in &right_indexed {
            let k = make_row_key(row, &right_keys, opts);
            if !left_buckets.contains_key(&k) && !right_buckets.contains_key(&k) {
                key_order.push(k.clone());
            }
            right_buckets.entry(k).or_default().push((orig_no, row));
        }

        if !opts.sort_specs.is_empty() {
            let mut keyed_order: Vec<(MultiColSortKey, String)> = key_order
                .into_iter()
                .map(|k| {
                    let sort_key = if let Some(first_l) = left_buckets.get(&k).and_then(|v| v.first()) {
                        build_multi_col_sort_key(first_l.1, &columns, &rule_lut, true, opts)
                    } else if let Some(first_r) = right_buckets.get(&k).and_then(|v| v.first()) {
                        build_multi_col_sort_key(first_r.1, &columns, &rule_lut, false, opts)
                    } else {
                        (
                            vec![SortKeyValue::Empty; opts.sort_specs.len()],
                            Vec::new(),
                        )
                    };
                    (sort_key, k)
                })
                .collect();
            keyed_order.sort_by(|a, b| cmp_multi_col_sort_keys(&a.0, &b.0, &opts.sort_specs));
            key_order = keyed_order.into_iter().map(|(_, k)| k).collect();
        } else if opts.sort_before_compare {
            key_order.sort_by(|a, b| a.split('\u{1F}').cmp(b.split('\u{1F}')));
        }

        for k in key_order {
            let l_list = left_buckets.remove(&k).unwrap_or_default();
            let r_list = right_buckets.remove(&k).unwrap_or_default();
            let max_pair = l_list.len().max(r_list.len());
            let display_key = k.replace('\u{1F}', " | ");
            for p in 0..max_pair {
                push_aligned_row(
                    &mut aligned,
                    &mut stats,
                    &columns,
                    &rule_lut,
                    l_list.get(p).copied(),
                    r_list.get(p).copied(),
                    Some(display_key.clone()),
                    opts,
                );
            }
        }
    } else {
        // Keyless row-sequence alignment (Myers LCS over row signatures so inserting/deleting rows
        // in the middle does not cause all subsequent rows to cascade as diffs).
        compare_tables_keyless_aligned(
            &left_indexed,
            &right_indexed,
            &columns,
            &rule_lut,
            opts,
            &mut aligned,
            &mut stats,
        );
    }

    for row in &aligned {
        if row.status == TableRowStatus::Diff {
            for (ci, cell) in row.cells.iter().enumerate() {
                if !cell.equal && ci < col_diff_counts.len() {
                    col_diff_counts[ci] += 1;
                }
            }
        }
    }
    for (ci, col) in columns.iter_mut().enumerate() {
        col.diff_cells = col_diff_counts[ci];
    }

    stats.total_rows = aligned.len();
    let column_summaries = compute_column_summaries(left, right, &columns);

    TableCompareResult {
        headers,
        columns,
        aligned_by_header: opts.align_by_header && opts.has_header,
        left_sheets: left.sheets.clone(),
        right_sheets: right.sheets.clone(),
        active_left_sheet: left.active_sheet.clone(),
        active_right_sheet: right.active_sheet.clone(),
        rows: aligned,
        stats,
        column_summaries,
    }
}

fn cell_value(row: &[String], idx: Option<usize>) -> String {
    idx.and_then(|i| row.get(i)).cloned().unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn push_aligned_row(
    out: &mut Vec<TableAlignedRow>,
    stats: &mut TableCompareStats,
    columns: &[TableColumnInfo],
    rule_lut: &[Option<&TableColumnRule>],
    left: Option<(usize, &Vec<String>)>,
    right: Option<(usize, &Vec<String>)>,
    key_label: Option<String>,
    opts: &TableCompareOptions,
) {
    let mut cells = Vec::with_capacity(columns.len());
    let mut row_diff_cells = 0usize;

    let status = match (left, right) {
        (Some((_, lr)), Some((_, rr))) => {
            for (ci, col) in columns.iter().enumerate() {
                let lv = cell_value(lr, col.left_index);
                let rv = cell_value(rr, col.right_index);
                let rule = rule_lut.get(ci).copied().flatten();
                let eq = col.ignored || cells_equal_with_rule(&lv, &rv, opts, rule);
                if !eq {
                    row_diff_cells += 1;
                }
                cells.push(TableCellDiff {
                    left: Some(lv),
                    right: Some(rv),
                    equal: eq,
                });
            }
            if row_diff_cells == 0 {
                stats.same_rows += 1;
                TableRowStatus::Same
            } else {
                stats.diff_rows += 1;
                stats.diff_cells += row_diff_cells;
                TableRowStatus::Diff
            }
        }
        (Some((_, lr)), None) => {
            for col in columns {
                cells.push(TableCellDiff {
                    left: Some(cell_value(lr, col.left_index)),
                    right: None,
                    equal: false,
                });
            }
            stats.left_only_rows += 1;
            TableRowStatus::LeftOnly
        }
        (None, Some((_, rr))) => {
            for col in columns {
                cells.push(TableCellDiff {
                    left: None,
                    right: Some(cell_value(rr, col.right_index)),
                    equal: false,
                });
            }
            stats.right_only_rows += 1;
            TableRowStatus::RightOnly
        }
        (None, None) => return,
    };

    out.push(TableAlignedRow {
        row_index: out.len(),
        left_row_no: left.map(|(n, _)| n),
        right_row_no: right.map(|(n, _)| n),
        status,
        key_label,
        cells,
    });
}

pub fn compare_table_files(
    left_path: &Path,
    right_path: &Path,
    opts: &TableCompareOptions,
) -> CoreResult<TableCompareResult> {
    let (left_res, right_res) = rayon::join(
        || load_table_file_with_compare_options(left_path, opts.left_sheet.as_deref(), opts),
        || load_table_file_with_compare_options(right_path, opts.right_sheet.as_deref(), opts),
    );
    Ok(compare_tables(&left_res?, &right_res?, opts))
}

enum WorkbookHandle {
    Spreadsheet {
        wb: Box<calamine::Sheets<std::io::BufReader<std::fs::File>>>,
        sheets: Vec<String>,
    },
    Sqlite {
        db: Box<sqlite_reader::SqliteDatabase>,
        sheets: Vec<String>,
    },
    HtmlTables {
        sheets: Vec<String>,
        tables: Vec<ParsedHtmlTable>,
    },
    MarkdownTables {
        sheets: Vec<String>,
        tables: Vec<ParsedMarkdownTable>,
    },
    SqlTables {
        sheets: Vec<String>,
        tables: Vec<ParsedSqlTable>,
    },
    Single {
        sheet_name: String,
        table: LoadedTable,
    },
}

impl WorkbookHandle {
    fn open(path: &Path, opts: &TableCompareOptions) -> CoreResult<Self> {
        validate_path(path)?;
        if !path.is_file() {
            return Err(CoreError::NotFound(path.display().to_string()));
        }
        let meta = std::fs::metadata(path)?;
        if meta.len() > MAX_TABLE_FILE_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "{} 超过表格对比文件大小上限 128 MB",
                path.display()
            )));
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if is_spreadsheet_ext(&ext) {
            if matches!(ext.as_str(), "xlsx" | "xlsm" | "xlsb" | "ods") {
                verify_zip_spreadsheet_budget(path)?;
            }
            let wb = open_workbook_auto(path)
                .map_err(|e| CoreError::ParseError(format!("打开 Excel 工作簿失败: {e}")))?;
            let sheets = wb.sheet_names().to_vec();
            Ok(Self::Spreadsheet {
                wb: Box::new(wb),
                sheets,
            })
        } else if parquet_reader::is_parquet_ext(&ext) {
            let raw = read_table_file_bounded(path, "对比")?;
            let table = parquet_reader::load_parquet_table_from_bytes(&raw)?;
            Ok(Self::Single {
                sheet_name: "Sheet1".to_string(),
                table,
            })
        } else if sqlite_reader::is_sqlite_ext(&ext) {
            let raw = read_table_file_bounded(path, "对比")?;
            let db = sqlite_reader::SqliteDatabase::parse(raw)?;
            let sheets = db.table_names();
            Ok(Self::Sqlite {
                db: Box::new(db),
                sheets,
            })
        } else if html_table::is_html_ext(&ext) {
            let raw = read_table_file_bounded(path, "对比")?;
            let (text, _, _, _) = decode_bytes(&raw, None);
            let tables = html_table::parse_html_tables(&text)?;
            let sheets = tables.iter().map(|t| t.name.clone()).collect();
            Ok(Self::HtmlTables { sheets, tables })
        } else if extra_formats::is_markdown_ext(&ext) && opts.fixed_widths.is_empty() {
            let raw = read_table_file_bounded(path, "对比")?;
            let (text, _, _, _) = decode_bytes(&raw, None);
            let tables = extra_formats::parse_markdown_tables(&text)?;
            let sheets = tables.iter().map(|t| t.name.clone()).collect();
            Ok(Self::MarkdownTables { sheets, tables })
        } else if extra_formats::is_sql_ext(&ext) && opts.fixed_widths.is_empty() {
            let raw = read_table_file_bounded(path, "对比")?;
            let (text, _, _, _) = decode_bytes(&raw, None);
            let tables = extra_formats::load_sql_dump_tables_from_text(&text)?;
            let sheets = tables.iter().map(|t| t.name.clone()).collect();
            Ok(Self::SqlTables { sheets, tables })
        } else {
            let raw = read_table_file_bounded(path, "对比")?;
            if sqlite_reader::is_sqlite_magic(&raw) {
                let db = sqlite_reader::SqliteDatabase::parse(raw)?;
                let sheets = db.table_names();
                return Ok(Self::Sqlite {
                    db: Box::new(db),
                    sheets,
                });
            }
            let table = load_table_file_with_compare_options(path, None, opts)?;
            Ok(Self::Single {
                sheet_name: "Sheet1".to_string(),
                table,
            })
        }
    }

    fn sheet_names(&self) -> Vec<String> {
        match self {
            Self::Spreadsheet { sheets, .. }
            | Self::Sqlite { sheets, .. }
            | Self::HtmlTables { sheets, .. }
            | Self::MarkdownTables { sheets, .. }
            | Self::SqlTables { sheets, .. } => sheets.clone(),
            Self::Single { sheet_name, .. } => vec![sheet_name.clone()],
        }
    }

    fn has_sheet(&self, name: &str) -> bool {
        match self {
            Self::Spreadsheet { sheets, .. }
            | Self::Sqlite { sheets, .. }
            | Self::HtmlTables { sheets, .. }
            | Self::MarkdownTables { sheets, .. }
            | Self::SqlTables { sheets, .. } => sheets.iter().any(|s| s == name),
            Self::Single { sheet_name, .. } => sheet_name == name,
        }
    }

    fn load_sheet(&mut self, name: &str, opts: &TableCompareOptions) -> CoreResult<LoadedTable> {
        match self {
            Self::Spreadsheet { wb, sheets } => load_sheet_from_workbook(
                wb.as_mut(),
                name,
                sheets.clone(),
                opts.has_header,
                opts.compare_formulas,
            ),
            Self::Sqlite { db, .. } => db.load_table(Some(name)),
            Self::HtmlTables { tables, .. } => Ok(html_table::table_from_parsed_html(
                tables,
                Some(name),
                opts.has_header,
            )),
            Self::MarkdownTables { tables, .. } => Ok(extra_formats::table_from_parsed_markdown(
                tables,
                Some(name),
                opts.has_header,
            )),
            Self::SqlTables { tables, .. } => {
                Ok(extra_formats::table_from_parsed_sql(tables, Some(name)))
            }
            Self::Single { table, .. } => Ok(table.clone()),
        }
    }
}

/// Compares all sheets across two workbooks (`.xlsx`/`.xlsm`/`.xls`/`.xlsb`/`.ods` or single-sheet
/// text tables) and returns a per-sheet overview (`equal` / `modified` / `leftOnly` / `rightOnly`).
pub fn compare_workbook_sheets(
    left_path: &Path,
    right_path: &Path,
    options: &TableCompareOptions,
) -> CoreResult<Vec<SheetDiffSummary>> {
    let mut left_wb = WorkbookHandle::open(left_path, options)?;
    let mut right_wb = WorkbookHandle::open(right_path, options)?;

    let mut ordered_sheets = Vec::new();
    let mut seen = HashSet::new();
    for s in left_wb.sheet_names() {
        if seen.insert(s.clone()) {
            ordered_sheets.push(s);
        }
    }
    for s in right_wb.sheet_names() {
        if seen.insert(s.clone()) {
            ordered_sheets.push(s);
        }
    }

    let mut summaries = Vec::with_capacity(ordered_sheets.len());
    for sheet_name in ordered_sheets {
        let in_left = left_wb.has_sheet(&sheet_name);
        let in_right = right_wb.has_sheet(&sheet_name);
        match (in_left, in_right) {
            (true, false) => {
                let l = left_wb.load_sheet(&sheet_name, options)?;
                summaries.push(SheetDiffSummary {
                    sheet_name,
                    status: "leftOnly".to_string(),
                    diff_rows: l.rows.len(),
                    left_rows: l.rows.len(),
                    right_rows: 0,
                });
            }
            (false, true) => {
                let r = right_wb.load_sheet(&sheet_name, options)?;
                summaries.push(SheetDiffSummary {
                    sheet_name,
                    status: "rightOnly".to_string(),
                    diff_rows: r.rows.len(),
                    left_rows: 0,
                    right_rows: r.rows.len(),
                });
            }
            (true, true) => {
                let l = left_wb.load_sheet(&sheet_name, options)?;
                let r = right_wb.load_sheet(&sheet_name, options)?;
                let cmp = compare_tables(&l, &r, options);
                let diff_rows =
                    cmp.stats.diff_rows + cmp.stats.left_only_rows + cmp.stats.right_only_rows;
                let headers_differ =
                    options.has_header && !options.align_by_header && l.headers != r.headers;
                let status = if diff_rows > 0 || headers_differ {
                    "modified"
                } else {
                    "equal"
                };
                summaries.push(SheetDiffSummary {
                    sheet_name,
                    status: status.to_string(),
                    diff_rows,
                    left_rows: l.rows.len(),
                    right_rows: r.rows.len(),
                });
            }
            (false, false) => {}
        }
    }

    Ok(summaries)
}

// ---------------------------------------------------------------------------
// Inline & structural edit write-back (CSV / TSV / XLSX / XLSM)
// ---------------------------------------------------------------------------

fn is_xlsx_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("xlsx") || e.eq_ignore_ascii_case("xlsm"))
}

/// Returns true when `path` is an editable table file (`csv`, `tsv`, `txt`, `xlsx`, `xlsm`, `ods`,
/// `json`, `jsonl`, `ndjson`, `md`, or `markdown`) that can be edited and saved in place.
pub fn is_table_editable(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "csv"
            | "tsv"
            | "txt"
            | "xlsx"
            | "xlsm"
            | "ods"
            | "json"
            | "jsonl"
            | "ndjson"
            | "md"
            | "markdown"
    )
}

pub(crate) fn col_index_to_a1(mut col: usize) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push((b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

pub(crate) fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn xml_unescape_attr(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

pub(crate) fn is_xlsx_plain_number(s: &str) -> bool {
    if s.is_empty() || s != s.trim() {
        return false;
    }
    let unsigned = s.strip_prefix('-').unwrap_or(s);
    if unsigned.starts_with('+') {
        return false;
    }
    if unsigned.len() > 1 && unsigned.starts_with('0') && !unsigned.starts_with("0.") {
        return false;
    }
    s.parse::<f64>().is_ok_and(f64::is_finite)
}

pub(crate) fn extract_xml_attr<'a>(tag: &'a str, attr_name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let name_bytes = attr_name.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let key = &bytes[key_start..i];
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
        let quote = bytes[i];
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let val = &tag[val_start..i];
        i += 1;
        if key == name_bytes {
            return Some(val);
        }
    }
    None
}

pub(crate) fn find_xml_tag_end(xml: &str, start: usize) -> Option<usize> {
    let bytes = xml.as_bytes();
    let mut i = start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

pub(crate) fn find_zip_entry_name_ci<R: std::io::Read + std::io::Seek>(
    archive: &zip::ZipArchive<R>,
    wanted: &str,
) -> Option<String> {
    archive
        .file_names()
        .find(|n| n.eq_ignore_ascii_case(wanted))
        .map(String::from)
}

pub(crate) fn read_zip_entry_utf8<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
) -> CoreResult<String> {
    let mut entry = archive
        .by_name(name)
        .map_err(|e| CoreError::ParseError(format!("读取工作簿成员 {name} 失败: {e}")))?;
    let mut raw = Vec::new();
    entry
        .by_ref()
        .take(MAX_SPREADSHEET_UNCOMPRESSED_BYTES.saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_SPREADSHEET_UNCOMPRESSED_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "工作簿成员 {name} 解压体积超过安全上限"
        )));
    }
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

fn normalize_xlsx_rel_target(target: &str) -> CoreResult<String> {
    let cleaned = target.trim().replace('\\', "/");
    let joined = if let Some(stripped) = cleaned.strip_prefix('/') {
        stripped.to_string()
    } else if cleaned.to_ascii_lowercase().starts_with("xl/") {
        cleaned
    } else {
        format!("xl/{cleaned}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in joined.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if parts.pop().is_none() {
                return Err(CoreError::PermissionDenied(format!(
                    "工作簿关系路径越界 / Workbook relationship target escapes archive: {target}"
                )));
            }
        } else {
            parts.push(seg);
        }
    }
    Ok(parts.join("/"))
}

fn resolve_xlsx_sheet_entry<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    sheet_name: Option<&str>,
) -> CoreResult<(String, String)> {
    let wb_entry = find_zip_entry_name_ci(archive, "xl/workbook.xml");
    let rels_entry = find_zip_entry_name_ci(archive, "xl/_rels/workbook.xml.rels");

    if let Some(wb_name) = wb_entry {
        let wb_xml = read_zip_entry_utf8(archive, &wb_name)?;
        let mut sheets: Vec<(String, String)> = Vec::new();
        let mut pos = 0usize;
        while let Some(rel) = wb_xml[pos..].find('<') {
            let tag_start = pos + rel;
            let Some(tag_end) = find_xml_tag_end(&wb_xml, tag_start) else {
                break;
            };
            let tag = &wb_xml[tag_start..=tag_end];
            let local_name = tag
                .trim_start_matches('<')
                .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                .next()
                .unwrap_or("");
            let bare = local_name.rsplit(':').next().unwrap_or(local_name);
            if bare == "sheet" {
                if let Some(raw_name) = extract_xml_attr(tag, "name") {
                    let rid = extract_xml_attr(tag, "r:id")
                        .or_else(|| extract_xml_attr(tag, "id"))
                        .unwrap_or("");
                    if !rid.is_empty() {
                        sheets.push((xml_unescape_attr(raw_name), rid.to_string()));
                    }
                }
            }
            pos = tag_end + 1;
        }

        let selected = match sheet_name {
            Some(wanted) => sheets
                .iter()
                .find(|(n, _)| n == wanted)
                .cloned()
                .ok_or_else(|| {
                    CoreError::NotFound(format!(
                        "工作簿中不存在工作表 {wanted} / Worksheet not found: {wanted}"
                    ))
                })?,
            None => sheets.into_iter().next().ok_or_else(|| {
                CoreError::ParseError("工作簿不包含任何工作表 / Workbook has no sheets".into())
            })?,
        };

        if let Some(rels_name) = rels_entry {
            let rels_xml = read_zip_entry_utf8(archive, &rels_name)?;
            let mut rel_pos = 0usize;
            while let Some(rel) = rels_xml[rel_pos..].find('<') {
                let tag_start = rel_pos + rel;
                let Some(tag_end) = find_xml_tag_end(&rels_xml, tag_start) else {
                    break;
                };
                let tag = &rels_xml[tag_start..=tag_end];
                let local_name = tag
                    .trim_start_matches('<')
                    .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                    .next()
                    .unwrap_or("");
                let bare = local_name.rsplit(':').next().unwrap_or(local_name);
                if bare == "Relationship"
                    && extract_xml_attr(tag, "Id").is_some_and(|id| id == selected.1)
                {
                    if let Some(target) = extract_xml_attr(tag, "Target") {
                        let norm = normalize_xlsx_rel_target(target)?;
                        if let Some(actual_name) = find_zip_entry_name_ci(archive, &norm) {
                            return Ok((selected.0, actual_name));
                        }
                    }
                }
                rel_pos = tag_end + 1;
            }
        }
    }

    if sheet_name.is_none() {
        if let Some(fallback) = find_zip_entry_name_ci(archive, "xl/worksheets/sheet1.xml") {
            return Ok(("Sheet1".to_string(), fallback));
        }
    }
    Err(CoreError::ParseError(
        "无法在工作簿中定位目标工作表 XML / Unable to locate target worksheet XML in archive"
            .into(),
    ))
}

#[derive(Debug, Clone)]
enum XlsxCellXml {
    Raw {
        style_attr: Option<String>,
        raw_xml: String,
    },
    Updated {
        style_attr: Option<String>,
        value: String,
    },
}

impl XlsxCellXml {
    fn style_attr(&self) -> Option<&str> {
        match self {
            Self::Raw { style_attr, .. } | Self::Updated { style_attr, .. } => {
                style_attr.as_deref()
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
struct XlsxRowXml {
    extra_attrs: String,
    cells: BTreeMap<usize, XlsxCellXml>,
}

fn strip_row_r_and_spans_attrs(opening_tag: &str) -> String {
    let inner = opening_tag
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim_end_matches('/')
        .trim();
    let Some(first_ws) = inner.as_bytes().iter().position(u8::is_ascii_whitespace) else {
        return String::new();
    };
    let rest = &inner[first_ws..];
    let bytes = rest.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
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
        let key = &rest[attr_start..i];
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
        if key != "r" && key != "spans" {
            out.push(' ');
            out.push_str(&rest[attr_start..i]);
        }
    }
    out
}

fn rewrite_raw_cell_ref(raw_xml: &str, new_ref: &str) -> String {
    let Some(open_end) = find_xml_tag_end(raw_xml, 0) else {
        return raw_xml.to_string();
    };
    let open_tag = &raw_xml[..=open_end];
    let tail = &raw_xml[open_end + 1..];
    let bytes = open_tag.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let key = &bytes[key_start..i];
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
        let quote = bytes[i];
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if key == b"r" {
            let mut rebuilt = String::with_capacity(raw_xml.len() + 4);
            rebuilt.push_str(&open_tag[..val_start]);
            rebuilt.push_str(new_ref);
            rebuilt.push_str(&open_tag[i..]);
            rebuilt.push_str(tail);
            return rebuilt;
        }
        i += 1;
    }
    // No existing `r` attribute: inject after `<c` / `<prefix:c`.
    let insert_pos = open_tag
        .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
        .unwrap_or(open_tag.len());
    format!(
        "{} r=\"{new_ref}\"{}{tail}",
        &open_tag[..insert_pos],
        &open_tag[insert_pos..]
    )
}

pub(crate) fn render_updated_xlsx_cell(
    tag_prefix: &str,
    row_1based: usize,
    col_0based: usize,
    style_attr: Option<&str>,
    value: &str,
) -> String {
    let cell_ref = format!("{}{}", col_index_to_a1(col_0based), row_1based);
    let style_part = match style_attr {
        Some(s) if !s.is_empty() => format!(" s=\"{}\"", xml_escape(s)),
        _ => String::new(),
    };
    let c_tag = if tag_prefix.is_empty() {
        "c".to_string()
    } else {
        format!("{tag_prefix}:c")
    };
    if value.is_empty() {
        return format!("<{c_tag} r=\"{cell_ref}\"{style_part}/>");
    }
    if let Some(formula) = value.strip_prefix('=').filter(|f| !f.is_empty()) {
        let f_tag = if tag_prefix.is_empty() {
            "f".to_string()
        } else {
            format!("{tag_prefix}:f")
        };
        return format!(
            "<{c_tag} r=\"{cell_ref}\"{style_part}><{f_tag}>{}</{f_tag}></{c_tag}>",
            xml_escape(formula)
        );
    }
    if is_xlsx_plain_number(value) {
        let v_tag = if tag_prefix.is_empty() {
            "v".to_string()
        } else {
            format!("{tag_prefix}:v")
        };
        return format!(
            "<{c_tag} r=\"{cell_ref}\"{style_part}><{v_tag}>{value}</{v_tag}></{c_tag}>"
        );
    }
    let is_tag = if tag_prefix.is_empty() {
        "is".to_string()
    } else {
        format!("{tag_prefix}:is")
    };
    let t_tag = if tag_prefix.is_empty() {
        "t".to_string()
    } else {
        format!("{tag_prefix}:t")
    };
    let space_attr = if value.starts_with(char::is_whitespace)
        || value.ends_with(char::is_whitespace)
        || value.contains('\n')
    {
        " xml:space=\"preserve\""
    } else {
        ""
    };
    format!(
        "<{c_tag} r=\"{cell_ref}\"{style_part} t=\"inlineStr\"><{is_tag}><{t_tag}{space_attr}>{}</{t_tag}></{is_tag}></{c_tag}>",
        xml_escape(value)
    )
}

pub(crate) fn find_matching_close_tag(xml: &str, from: usize, full_tag_name: &str) -> Option<(usize, usize)> {
    let close_pat = format!("</{full_tag_name}>");
    let rel = xml[from..].find(&close_pat)?;
    let start = from + rel;
    Some((start, start + close_pat.len()))
}

/// 1-based inclusive rectangular coordinate range in an OOXML worksheet (e.g. `A1:C3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct XlsxCellRange {
    start_col: usize,
    start_row: usize,
    end_col: usize,
    end_row: usize,
}

fn shift_1based_span_on_delete(
    start: usize,
    end: usize,
    del_1based: usize,
) -> Option<(usize, usize)> {
    if end < del_1based {
        Some((start, end))
    } else if start > del_1based {
        Some((start - 1, end - 1))
    } else if start == end {
        None
    } else {
        Some((start, end - 1))
    }
}

impl XlsxCellRange {
    fn parse_a1(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let parse_pt = |pt: &str| -> Option<(usize, usize)> {
            let cleaned = pt.trim();
            if cleaned.contains('$') {
                let stripped: String = cleaned.chars().filter(|&ch| ch != '$').collect();
                parse_a1_cell_ref(&stripped)
            } else {
                parse_a1_cell_ref(cleaned)
            }
        };
        if let Some((a, b)) = trimmed.split_once(':') {
            let (c1, r1) = parse_pt(a)?;
            let (c2, r2) = parse_pt(b)?;
            Some(Self {
                start_col: c1.min(c2),
                start_row: r1.min(r2),
                end_col: c1.max(c2),
                end_row: r1.max(r2),
            })
        } else {
            let (c, r) = parse_pt(trimmed)?;
            Some(Self {
                start_col: c,
                start_row: r,
                end_col: c,
                end_row: r,
            })
        }
    }

    fn to_a1_ref(self) -> String {
        format!(
            "{}{}:{}{}",
            col_index_to_a1(self.start_col.saturating_sub(1)),
            self.start_row,
            col_index_to_a1(self.end_col.saturating_sub(1)),
            self.end_row
        )
    }

    fn is_multi_cell(self) -> bool {
        self.start_row <= self.end_row
            && self.start_col <= self.end_col
            && (self.start_row < self.end_row || self.start_col < self.end_col)
    }

    fn shift_insert_row(&mut self, insert_1based: usize) {
        if self.start_row >= insert_1based {
            self.start_row += 1;
        }
        if self.end_row >= insert_1based {
            self.end_row += 1;
        }
    }

    fn shift_delete_row(self, del_1based: usize) -> Option<Self> {
        let (start_row, end_row) =
            shift_1based_span_on_delete(self.start_row, self.end_row, del_1based)?;
        Some(Self {
            start_row,
            end_row,
            ..self
        })
    }

    fn shift_insert_col(&mut self, insert_col_1based: usize) {
        if self.start_col >= insert_col_1based {
            self.start_col += 1;
        }
        if self.end_col >= insert_col_1based {
            self.end_col += 1;
        }
    }

    fn shift_delete_col(self, del_col_1based: usize) -> Option<Self> {
        let (start_col, end_col) =
            shift_1based_span_on_delete(self.start_col, self.end_col, del_col_1based)?;
        Some(Self {
            start_col,
            end_col,
            ..self
        })
    }
}

struct ParsedSheetXml {
    prefix: String,
    suffix_before_merges: String,
    suffix_after_merges: String,
    tag_prefix: String,
    sheet_data_attrs: String,
    dimension: Option<XlsxCellRange>,
    merge_cells: Vec<XlsxCellRange>,
    rows: BTreeMap<usize, XlsxRowXml>,
}

fn parse_dimension_from_prefix(prefix: &str) -> Option<XlsxCellRange> {
    let mut pos = 0usize;
    while let Some(rel) = prefix[pos..].find('<') {
        let tag_start = pos + rel;
        if prefix[tag_start..].starts_with("<!--") {
            let Some(end_c) = prefix[tag_start + 4..].find("-->") else {
                break;
            };
            pos = tag_start + 4 + end_c + 3;
            continue;
        }
        let Some(tag_end) = find_xml_tag_end(prefix, tag_start) else {
            break;
        };
        let tag = &prefix[tag_start..=tag_end];
        let full_name = tag
            .trim_start_matches('<')
            .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .next()
            .unwrap_or("");
        let bare = full_name.rsplit(':').next().unwrap_or(full_name);
        if bare == "dimension" {
            return extract_xml_attr(tag, "ref")
                .map(xml_unescape_attr)
                .and_then(|v| XlsxCellRange::parse_a1(&v));
        }
        pos = tag_end + 1;
    }
    None
}

fn extract_merge_cells_from_suffix(suffix: &str) -> (String, Vec<XlsxCellRange>, String) {
    let mut pos = 0usize;
    while let Some(rel) = suffix[pos..].find('<') {
        let tag_start = pos + rel;
        if suffix[tag_start..].starts_with("<!--") {
            let Some(end_c) = suffix[tag_start + 4..].find("-->") else {
                break;
            };
            pos = tag_start + 4 + end_c + 3;
            continue;
        }
        let Some(tag_end) = find_xml_tag_end(suffix, tag_start) else {
            break;
        };
        let tag = &suffix[tag_start..=tag_end];
        let full_name = tag
            .trim_start_matches('<')
            .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .next()
            .unwrap_or("");
        let bare = full_name.rsplit(':').next().unwrap_or(full_name);
        if bare == "mergeCells" {
            if tag.ends_with("/>") {
                return (
                    suffix[..tag_start].to_string(),
                    Vec::new(),
                    suffix[tag_end + 1..].to_string(),
                );
            }
            if let Some((close_start, close_end)) =
                find_matching_close_tag(suffix, tag_end + 1, full_name)
            {
                let inner = &suffix[tag_end + 1..close_start];
                let mut merges = Vec::new();
                let mut mpos = 0usize;
                while let Some(mrel) = inner[mpos..].find('<') {
                    let m_start = mpos + mrel;
                    if inner[m_start..].starts_with("<!--") {
                        let Some(end_c) = inner[m_start + 4..].find("-->") else {
                            break;
                        };
                        mpos = m_start + 4 + end_c + 3;
                        continue;
                    }
                    let Some(m_end) = find_xml_tag_end(inner, m_start) else {
                        break;
                    };
                    let m_tag = &inner[m_start..=m_end];
                    let m_name = m_tag
                        .trim_start_matches('<')
                        .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                        .next()
                        .unwrap_or("");
                    let m_bare = m_name.rsplit(':').next().unwrap_or(m_name);
                    if m_bare == "mergeCell" {
                        if let Some(parsed) = extract_xml_attr(m_tag, "ref")
                            .map(xml_unescape_attr)
                            .and_then(|v| XlsxCellRange::parse_a1(&v))
                        {
                            merges.push(parsed);
                        }
                    }
                    mpos = m_end + 1;
                }
                return (
                    suffix[..tag_start].to_string(),
                    merges,
                    suffix[close_end..].to_string(),
                );
            }
            break;
        }
        pos = tag_end + 1;
    }
    (suffix.to_string(), Vec::new(), String::new())
}

fn parse_xlsx_sheet_xml(xml: &str) -> CoreResult<ParsedSheetXml> {
    let mut pos = 0usize;
    let mut found: Option<(usize, usize, String, String, bool)> = None;
    while let Some(rel) = xml[pos..].find('<') {
        let tag_start = pos + rel;
        let Some(tag_end) = find_xml_tag_end(xml, tag_start) else {
            break;
        };
        let tag = &xml[tag_start..=tag_end];
        let full_name = tag
            .trim_start_matches('<')
            .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .next()
            .unwrap_or("");
        let (tag_prefix, bare) = match full_name.split_once(':') {
            Some((p, b)) => (p.to_string(), b),
            None => (String::new(), full_name),
        };
        if bare == "sheetData" {
            let self_closing = tag.ends_with("/>");
            let attrs = tag
                .trim_start_matches('<')
                .trim_end_matches('>')
                .trim_end_matches('/')
                .strip_prefix(full_name)
                .unwrap_or("")
                .trim_end()
                .to_string();
            found = Some((tag_start, tag_end, tag_prefix, attrs, self_closing));
            break;
        }
        pos = tag_end + 1;
    }

    let Some((sd_start, sd_open_end, tag_prefix, sheet_data_attrs, self_closing)) = found else {
        return Err(CoreError::ParseError(
            "工作表 XML 缺少 <sheetData> 节点 / Worksheet XML missing <sheetData>".into(),
        ));
    };

    let sd_full = if tag_prefix.is_empty() {
        "sheetData".to_string()
    } else {
        format!("{tag_prefix}:sheetData")
    };
    let row_full = if tag_prefix.is_empty() {
        "row".to_string()
    } else {
        format!("{tag_prefix}:row")
    };
    let cell_full = if tag_prefix.is_empty() {
        "c".to_string()
    } else {
        format!("{tag_prefix}:c")
    };

    let prefix = xml[..sd_start].to_string();
    let dimension = parse_dimension_from_prefix(&prefix);

    if self_closing {
        let (suffix_before_merges, merge_cells, suffix_after_merges) =
            extract_merge_cells_from_suffix(&xml[sd_open_end + 1..]);
        return Ok(ParsedSheetXml {
            prefix,
            suffix_before_merges,
            suffix_after_merges,
            tag_prefix,
            sheet_data_attrs,
            dimension,
            merge_cells,
            rows: BTreeMap::new(),
        });
    }

    let Some((sd_close_start, sd_close_end)) =
        find_matching_close_tag(xml, sd_open_end + 1, &sd_full)
    else {
        return Err(CoreError::ParseError(
            "工作表 XML 缺少 </sheetData> 闭合标签 / Worksheet XML missing </sheetData>".into(),
        ));
    };

    let inner = &xml[sd_open_end + 1..sd_close_start];
    let mut rows: BTreeMap<usize, XlsxRowXml> = BTreeMap::new();
    let mut rpos = 0usize;
    let mut last_row_num = 0usize;

    while let Some(rel) = inner[rpos..].find('<') {
        let tag_start = rpos + rel;
        let Some(tag_end) = find_xml_tag_end(inner, tag_start) else {
            break;
        };
        let open_tag = &inner[tag_start..=tag_end];
        let full_name = open_tag
            .trim_start_matches('<')
            .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .next()
            .unwrap_or("");
        if full_name != row_full {
            rpos = tag_end + 1;
            continue;
        }

        let row_num = extract_xml_attr(open_tag, "r")
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(last_row_num + 1);
        last_row_num = row_num;
        let extra_attrs = strip_row_r_and_spans_attrs(open_tag);

        let (row_body, next_pos) = if open_tag.ends_with("/>") {
            ("", tag_end + 1)
        } else if let Some((rc_start, rc_end)) =
            find_matching_close_tag(inner, tag_end + 1, &row_full)
        {
            (&inner[tag_end + 1..rc_start], rc_end)
        } else {
            return Err(CoreError::ParseError(
                "工作表 XML 存在未闭合的 <row> 标签 / Unclosed <row> element in worksheet XML"
                    .into(),
            ));
        };

        let mut cells = BTreeMap::new();
        let mut cpos = 0usize;
        let mut next_col = 0usize;
        while let Some(crel) = row_body[cpos..].find('<') {
            let c_start = cpos + crel;
            let Some(c_open_end) = find_xml_tag_end(row_body, c_start) else {
                break;
            };
            let c_open = &row_body[c_start..=c_open_end];
            let c_name = c_open
                .trim_start_matches('<')
                .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                .next()
                .unwrap_or("");
            if c_name != cell_full {
                cpos = c_open_end + 1;
                continue;
            }
            let (c_end_excl, cell_xml) = if c_open.ends_with("/>") {
                (c_open_end + 1, &row_body[c_start..=c_open_end])
            } else if let Some((_, cc_end)) =
                find_matching_close_tag(row_body, c_open_end + 1, &cell_full)
            {
                (cc_end, &row_body[c_start..cc_end])
            } else {
                return Err(CoreError::ParseError(
                    "工作表 XML 存在未闭合的 <c> 标签 / Unclosed <c> element in worksheet XML"
                        .into(),
                ));
            };
            let col_idx = extract_xml_attr(c_open, "r")
                .and_then(parse_a1_cell_ref)
                .map(|(col_1, _)| col_1.saturating_sub(1))
                .unwrap_or(next_col);
            next_col = col_idx + 1;
            let style_attr = extract_xml_attr(c_open, "s").map(xml_unescape_attr);
            cells.insert(
                col_idx,
                XlsxCellXml::Raw {
                    style_attr,
                    raw_xml: cell_xml.to_string(),
                },
            );
            cpos = c_end_excl;
        }

        rows.insert(row_num, XlsxRowXml { extra_attrs, cells });
        rpos = next_pos;
    }

    let (suffix_before_merges, merge_cells, suffix_after_merges) =
        extract_merge_cells_from_suffix(&xml[sd_close_end..]);

    Ok(ParsedSheetXml {
        prefix,
        suffix_before_merges,
        suffix_after_merges,
        tag_prefix,
        sheet_data_attrs,
        dimension,
        merge_cells,
        rows,
    })
}

fn update_dimension_ref_in_prefix(prefix: &str, tag_prefix: &str, new_dim: &str) -> String {
    let mut pos = 0usize;
    let mut insert_after: Option<usize> = None;
    while let Some(rel) = prefix[pos..].find('<') {
        let tag_start = pos + rel;
        if prefix[tag_start..].starts_with("<!--") {
            let Some(end_c) = prefix[tag_start + 4..].find("-->") else {
                break;
            };
            pos = tag_start + 4 + end_c + 3;
            continue;
        }
        let Some(tag_end) = find_xml_tag_end(prefix, tag_start) else {
            break;
        };
        let tag = &prefix[tag_start..=tag_end];
        let full_name = tag
            .trim_start_matches('<')
            .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .next()
            .unwrap_or("");
        let bare = full_name.rsplit(':').next().unwrap_or(full_name);
        if bare == "worksheet" {
            insert_after = Some(tag_end + 1);
        } else if bare == "sheetPr" {
            if tag.ends_with("/>") {
                insert_after = Some(tag_end + 1);
            } else if let Some((_, close_end)) =
                find_matching_close_tag(prefix, tag_end + 1, full_name)
            {
                insert_after = Some(close_end);
                pos = close_end;
                continue;
            }
        } else if bare == "dimension" {
            if let Some(ref_pos) = tag.find("ref=") {
                let quote_pos = tag_start + ref_pos + 4;
                let bytes = prefix.as_bytes();
                if quote_pos < bytes.len()
                    && (bytes[quote_pos] == b'"' || bytes[quote_pos] == b'\'')
                {
                    let q = bytes[quote_pos];
                    let val_start = quote_pos + 1;
                    if let Some(end_rel) = prefix[val_start..=tag_end].find(q as char) {
                        let val_end = val_start + end_rel;
                        let mut out = String::with_capacity(prefix.len() + 16);
                        out.push_str(&prefix[..val_start]);
                        out.push_str(new_dim);
                        out.push_str(&prefix[val_end..]);
                        return out;
                    }
                }
            }
            break;
        }
        pos = tag_end + 1;
    }
    // No existing `<dimension>` tag found: inject one in ECMA-376 position (after `<sheetPr>` or `<worksheet>`).
    if let Some(ins_pos) = insert_after {
        let dim_tag = if tag_prefix.is_empty() {
            "dimension".to_string()
        } else {
            format!("{tag_prefix}:dimension")
        };
        let mut out = String::with_capacity(prefix.len() + dim_tag.len() + new_dim.len() + 16);
        out.push_str(&prefix[..ins_pos]);
        out.push('<');
        out.push_str(&dim_tag);
        out.push_str(" ref=\"");
        out.push_str(new_dim);
        out.push_str("\"/>");
        out.push_str(&prefix[ins_pos..]);
        return out;
    }
    prefix.to_string()
}

fn serialize_xlsx_sheet_xml(sheet: &ParsedSheetXml) -> (String, usize, usize) {
    use std::fmt::Write as _;
    let mut min_r = usize::MAX;
    let mut max_r = 0usize;
    let mut min_c = usize::MAX;
    let mut max_c = 0usize;
    for (&r, row) in &sheet.rows {
        if !row.cells.is_empty() {
            min_r = min_r.min(r);
            max_r = max_r.max(r);
            for &c in row.cells.keys() {
                min_c = min_c.min(c);
                max_c = max_c.max(c);
            }
        }
    }

    // Compute accurate `<dimension>` bounding box combining populated cells, shifted dimension,
    // and all active merged ranges (all in 1-based coordinates).
    let mut dim_min_r = usize::MAX;
    let mut dim_max_r = 0usize;
    let mut dim_min_c = usize::MAX;
    let mut dim_max_c = 0usize;
    if max_r >= min_r && max_c >= min_c {
        dim_min_r = dim_min_r.min(min_r);
        dim_max_r = dim_max_r.max(max_r);
        dim_min_c = dim_min_c.min(min_c + 1);
        dim_max_c = dim_max_c.max(max_c + 1);
    }
    if let Some(d) = sheet.dimension {
        dim_min_r = dim_min_r.min(d.start_row);
        dim_max_r = dim_max_r.max(d.end_row);
        dim_min_c = dim_min_c.min(d.start_col);
        dim_max_c = dim_max_c.max(d.end_col);
    }
    for m in &sheet.merge_cells {
        dim_min_r = dim_min_r.min(m.start_row);
        dim_max_r = dim_max_r.max(m.end_row);
        dim_min_c = dim_min_c.min(m.start_col);
        dim_max_c = dim_max_c.max(m.end_col);
    }

    let updated_prefix = if dim_max_r >= dim_min_r && dim_max_c >= dim_min_c {
        let dim = XlsxCellRange {
            start_col: dim_min_c,
            start_row: dim_min_r,
            end_col: dim_max_c,
            end_row: dim_max_r,
        }
        .to_a1_ref();
        update_dimension_ref_in_prefix(&sheet.prefix, &sheet.tag_prefix, &dim)
    } else {
        update_dimension_ref_in_prefix(&sheet.prefix, &sheet.tag_prefix, "A1")
    };

    let sd_full = if sheet.tag_prefix.is_empty() {
        "sheetData".to_string()
    } else {
        format!("{}:sheetData", sheet.tag_prefix)
    };
    let row_full = if sheet.tag_prefix.is_empty() {
        "row".to_string()
    } else {
        format!("{}:row", sheet.tag_prefix)
    };

    let mut out = String::with_capacity(
        updated_prefix.len()
            + sheet.suffix_before_merges.len()
            + sheet.suffix_after_merges.len()
            + sheet.rows.len() * 128
            + sheet.merge_cells.len() * 32
            + 64,
    );
    out.push_str(&updated_prefix);
    out.push('<');
    out.push_str(&sd_full);
    out.push_str(&sheet.sheet_data_attrs);
    out.push('>');

    for (&row_num, row) in &sheet.rows {
        let _ = write!(out, "<{row_full} r=\"{row_num}\"{}>", row.extra_attrs);
        for (&col_idx, cell) in &row.cells {
            match cell {
                XlsxCellXml::Raw { raw_xml, .. } => {
                    let expected_ref = format!("{}{}", col_index_to_a1(col_idx), row_num);
                    if extract_xml_attr(raw_xml, "r").is_some_and(|r| r == expected_ref) {
                        out.push_str(raw_xml);
                    } else {
                        out.push_str(&rewrite_raw_cell_ref(raw_xml, &expected_ref));
                    }
                }
                XlsxCellXml::Updated { style_attr, value } => {
                    out.push_str(&render_updated_xlsx_cell(
                        &sheet.tag_prefix,
                        row_num,
                        col_idx,
                        style_attr.as_deref(),
                        value,
                    ));
                }
            }
        }
        let _ = write!(out, "</{row_full}>");
    }

    out.push_str("</");
    out.push_str(&sd_full);
    out.push('>');
    out.push_str(&sheet.suffix_before_merges);

    if !sheet.merge_cells.is_empty() {
        let mc_tag = if sheet.tag_prefix.is_empty() {
            "mergeCells".to_string()
        } else {
            format!("{}:mergeCells", sheet.tag_prefix)
        };
        let m_tag = if sheet.tag_prefix.is_empty() {
            "mergeCell".to_string()
        } else {
            format!("{}:mergeCell", sheet.tag_prefix)
        };
        let _ = write!(out, "<{mc_tag} count=\"{}\">", sheet.merge_cells.len());
        for m in &sheet.merge_cells {
            let _ = write!(out, "<{m_tag} ref=\"{}\"/>", m.to_a1_ref());
        }
        let _ = write!(out, "</{mc_tag}>");
    }

    out.push_str(&sheet.suffix_after_merges);

    let row_count = max_r;
    let col_count = if max_r >= min_r && max_c >= min_c {
        max_c + 1
    } else {
        0
    };
    (out, row_count, col_count)
}

fn rewrite_xlsx_zip_entry(
    path: &Path,
    raw_zip: &[u8],
    target_entry: &str,
    patched_xml: &str,
) -> CoreResult<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(raw_zip))
        .map_err(|e| CoreError::ParseError(format!("打开工作簿 ZIP 失败: {e}")))?;
    let mut out_cursor = Cursor::new(Vec::with_capacity(raw_zip.len() + 4096));
    {
        let mut writer = zip::ZipWriter::new(&mut out_cursor);
        for i in 0..archive.len() {
            let entry = archive
                .by_index_raw(i)
                .map_err(|e| CoreError::ParseError(format!("读取工作簿 ZIP 成员失败: {e}")))?;
            if entry.name() == target_entry {
                drop(entry);
                let options = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                writer
                    .start_file(target_entry, options)
                    .map_err(|e| CoreError::Internal(format!("写入工作表成员失败: {e}")))?;
                writer
                    .write_all(patched_xml.as_bytes())
                    .map_err(|e| CoreError::Internal(format!("写入工作表 XML 失败: {e}")))?;
            } else {
                writer
                    .raw_copy_file(entry)
                    .map_err(|e| CoreError::Internal(format!("复制工作簿未修改成员失败: {e}")))?;
            }
        }
        writer
            .finish()
            .map_err(|e| CoreError::Internal(format!("封装工作簿 ZIP 失败: {e}")))?;
    }
    let final_bytes = out_cursor.into_inner();
    atomic_write_bytes(path, &final_bytes)?;
    Ok(())
}

fn apply_structural_edits_to_xlsx(
    path: &Path,
    sheet_name: Option<&str>,
    edits: &[TableStructuralEdit],
) -> CoreResult<TableEditResult> {
    verify_zip_spreadsheet_budget(path)?;
    let raw_zip = read_table_file_bounded(path, "编辑")?;
    let mut archive = zip::ZipArchive::new(Cursor::new(raw_zip.as_slice()))
        .map_err(|e| CoreError::ParseError(format!("打开工作簿 ZIP 失败: {e}")))?;
    let (resolved_sheet, sheet_zip_path) = resolve_xlsx_sheet_entry(&mut archive, sheet_name)?;
    let xml = read_zip_entry_utf8(&mut archive, &sheet_zip_path)?;
    drop(archive);

    let mut sheet = parse_xlsx_sheet_xml(&xml)?;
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
                let row_1based = row + 1;
                let row_entry = sheet.rows.entry(row_1based).or_default();
                let style_attr = row_entry
                    .cells
                    .get(col)
                    .and_then(XlsxCellXml::style_attr)
                    .map(String::from);
                row_entry.cells.insert(
                    *col,
                    XlsxCellXml::Updated {
                        style_attr,
                        value: value.clone(),
                    },
                );
                applied += 1;
            }
            TableStructuralEdit::InsertRow { at_row, values } => {
                let max_row = sheet.rows.keys().next_back().copied().unwrap_or(0);
                if *at_row > max_row {
                    return Err(CoreError::InvalidInput(format!(
                        "插入行位置 {at_row} 超出当前行数 {max_row}"
                    )));
                }
                if max_row > MAX_TABLE_ROWS {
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
                let insert_1based = at_row + 1;
                let mut shifted = BTreeMap::new();
                for (r, row_xml) in std::mem::take(&mut sheet.rows) {
                    if r >= insert_1based {
                        shifted.insert(r + 1, row_xml);
                    } else {
                        shifted.insert(r, row_xml);
                    }
                }
                let mut new_cells = BTreeMap::new();
                for (ci, val) in values.iter().enumerate() {
                    new_cells.insert(
                        ci,
                        XlsxCellXml::Updated {
                            style_attr: None,
                            value: val.clone(),
                        },
                    );
                }
                shifted.insert(
                    insert_1based,
                    XlsxRowXml {
                        extra_attrs: String::new(),
                        cells: new_cells,
                    },
                );
                sheet.rows = shifted;
                for m in &mut sheet.merge_cells {
                    m.shift_insert_row(insert_1based);
                }
                if let Some(dim) = &mut sheet.dimension {
                    dim.shift_insert_row(insert_1based);
                }
                applied += 1;
            }
            TableStructuralEdit::DeleteRow { row } => {
                let max_row = sheet.rows.keys().next_back().copied().unwrap_or(0);
                let target_1based = row + 1;
                if target_1based > max_row || max_row == 0 {
                    return Err(CoreError::InvalidInput(format!(
                        "删除行 {row} 不存在 (当前行数 {max_row})"
                    )));
                }
                let mut shifted = BTreeMap::new();
                for (r, row_xml) in std::mem::take(&mut sheet.rows) {
                    if r < target_1based {
                        shifted.insert(r, row_xml);
                    } else if r > target_1based {
                        shifted.insert(r - 1, row_xml);
                    }
                }
                sheet.rows = shifted;
                sheet.merge_cells = sheet
                    .merge_cells
                    .into_iter()
                    .filter_map(|m| m.shift_delete_row(target_1based))
                    .filter(|m| m.is_multi_cell())
                    .collect();
                sheet.dimension = sheet
                    .dimension
                    .and_then(|d| d.shift_delete_row(target_1based));
                applied += 1;
            }
            TableStructuralEdit::InsertCol {
                at_col,
                header,
                values,
            } => {
                let max_cols = sheet
                    .rows
                    .values()
                    .flat_map(|r| r.cells.keys().copied())
                    .max()
                    .map_or(0, |c| c + 1);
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
                // Shift existing columns >= at_col right by 1 in every row.
                for row_xml in sheet.rows.values_mut() {
                    let mut shifted_cells = BTreeMap::new();
                    for (c, cell) in std::mem::take(&mut row_xml.cells) {
                        if c >= *at_col {
                            shifted_cells.insert(c + 1, cell);
                        } else {
                            shifted_cells.insert(c, cell);
                        }
                    }
                    row_xml.cells = shifted_cells;
                }
                let target_rows = sheet
                    .rows
                    .keys()
                    .next_back()
                    .copied()
                    .unwrap_or(0)
                    .max(if header.is_empty() && values.is_empty() {
                        0
                    } else {
                        values.len() + 1
                    });
                if target_rows > 0 {
                    let hdr_row = sheet.rows.entry(1).or_default();
                    hdr_row.cells.insert(
                        *at_col,
                        XlsxCellXml::Updated {
                            style_attr: None,
                            value: header.clone(),
                        },
                    );
                    for (idx, val) in values.iter().enumerate() {
                        let r1 = idx + 2;
                        let data_row = sheet.rows.entry(r1).or_default();
                        data_row.cells.insert(
                            *at_col,
                            XlsxCellXml::Updated {
                                style_attr: None,
                                value: val.clone(),
                            },
                        );
                    }
                }
                let insert_col_1based = *at_col + 1;
                for m in &mut sheet.merge_cells {
                    m.shift_insert_col(insert_col_1based);
                }
                if let Some(dim) = &mut sheet.dimension {
                    dim.shift_insert_col(insert_col_1based);
                }
                applied += 1;
            }
            TableStructuralEdit::DeleteCol { col } => {
                let max_cols = sheet
                    .rows
                    .values()
                    .flat_map(|r| r.cells.keys().copied())
                    .max()
                    .map_or(0, |c| c + 1);
                if *col >= max_cols {
                    return Err(CoreError::InvalidInput(format!(
                        "删除列 {col} 不存在 (当前列数 {max_cols})"
                    )));
                }
                for row_xml in sheet.rows.values_mut() {
                    let mut shifted_cells = BTreeMap::new();
                    for (c, cell) in std::mem::take(&mut row_xml.cells) {
                        if c < *col {
                            shifted_cells.insert(c, cell);
                        } else if c > *col {
                            shifted_cells.insert(c - 1, cell);
                        }
                    }
                    row_xml.cells = shifted_cells;
                }
                let del_col_1based = *col + 1;
                sheet.merge_cells = sheet
                    .merge_cells
                    .into_iter()
                    .filter_map(|m| m.shift_delete_col(del_col_1based))
                    .filter(|m| m.is_multi_cell())
                    .collect();
                sheet.dimension = sheet
                    .dimension
                    .and_then(|d| d.shift_delete_col(del_col_1based));
                applied += 1;
            }
        }
    }

    let (patched_xml, row_count, col_count) = serialize_xlsx_sheet_xml(&sheet);
    if applied > 0 {
        rewrite_xlsx_zip_entry(path, &raw_zip, &sheet_zip_path, &patched_xml)?;
    }

    Ok(TableEditResult {
        path: clean_display_path(path),
        sheet_name: Some(resolved_sheet),
        applied_edits: applied,
        row_count,
        col_count,
    })
}

fn save_xlsx_cell_edits(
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
    let res = apply_structural_edits_to_xlsx(path, resolved_sheet.as_deref(), &structural)?;
    Ok(res.applied_edits)
}

/// Applies cell edits to a CSV, TSV, or XLSX/XLSM file in place, preserving delimiter/encoding/BOM
/// (for text tables) or untouched sheets, styles, themes, and ZIP entries (for XLSX/XLSM).
/// Returns the number of cells actually changed.
pub fn save_table_cell_edits(
    path: &Path,
    delimiter: Option<&str>,
    has_header: bool,
    edits: &[TableCellEdit],
) -> CoreResult<usize> {
    save_table_cell_edits_for_sheet(path, None, delimiter, has_header, edits)
}

/// Applies cell edits to a specific worksheet of an XLSX/XLSM file (or any CSV/TSV file) in place.
pub fn save_table_cell_edits_for_sheet(
    path: &Path,
    sheet_name: Option<&str>,
    delimiter: Option<&str>,
    has_header: bool,
    edits: &[TableCellEdit],
) -> CoreResult<usize> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    if !is_table_editable(path) {
        return Err(CoreError::InvalidInput(
            "仅支持将编辑保存回 CSV / TSV / TXT / XLSX / XLSM / ODS / JSON / JSONL / NDJSON / MD 表格 (Only CSV/TSV/TXT/XLSX/XLSM/ODS/JSON/JSONL/NDJSON/MD files can be saved in place)"
                .into(),
        ));
    }
    if edits.is_empty() {
        return Ok(0);
    }
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_TABLE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过表格编辑文件大小上限 128 MB",
            path.display()
        )));
    }
    if is_xlsx_path(path) {
        return save_xlsx_cell_edits(path, sheet_name, has_header, edits);
    }
    if ods_json_edit::is_ods_path(path) {
        return ods_json_edit::save_ods_cell_edits(path, sheet_name, has_header, edits);
    }
    if ods_json_edit::is_json_path(path) {
        return ods_json_edit::save_json_cell_edits(path, edits);
    }
    if extra_formats::is_jsonl_path(path) {
        return extra_formats::save_jsonl_cell_edits(path, edits);
    }
    if extra_formats::is_markdown_path(path) {
        return extra_formats::save_markdown_cell_edits(path, sheet_name, has_header, edits);
    }

    let raw = read_table_file_bounded(path, "编辑")?;
    let (text, encoding, has_bom, line_ending) = decode_bytes(&raw, None);
    let delim = detect_delimiter(&text, delimiter)?;
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delim)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let row_limit = MAX_TABLE_ROWS + usize::from(has_header);
    let mut rows: Vec<Vec<String>> = Vec::new();
    for rec in rdr.records() {
        if rows.len() >= row_limit {
            return Err(CoreError::FileTooLarge(format!(
                "表格行数超过编辑上限 {MAX_TABLE_ROWS} 行"
            )));
        }
        let rec = rec.map_err(|e| CoreError::ParseError(format!("CSV 解析失败: {e}")))?;
        rows.push(rec.iter().map(String::from).collect());
    }

    const MAX_EDIT_COL: usize = 16_384;
    let header_offset = usize::from(has_header);
    let mut applied = 0usize;
    for e in edits {
        if e.row_no == 0 {
            return Err(CoreError::InvalidInput(
                "行号必须从 1 开始 (rowNo must be >= 1)".into(),
            ));
        }
        if e.column >= MAX_EDIT_COL {
            return Err(CoreError::InvalidInput(format!(
                "列索引超出上限 {MAX_EDIT_COL} (column {} out of bounds)",
                e.column
            )));
        }
        let idx = e.row_no - 1 + header_offset;
        let Some(row) = rows.get_mut(idx) else {
            return Err(CoreError::InvalidInput(format!(
                "行 {} 不存在，文件可能已在外部修改 (row {} not found)",
                e.row_no, e.row_no
            )));
        };
        if row.len() <= e.column {
            row.resize(e.column + 1, String::new());
        }
        if row[e.column] != e.value {
            row[e.column] = e.value.clone();
            applied += 1;
        }
    }
    if applied == 0 {
        return Ok(0);
    }

    let mut wtr = csv::WriterBuilder::new()
        .delimiter(delim)
        .flexible(true)
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(Vec::new());
    for r in &rows {
        wtr.write_record(r)
            .map_err(|e| CoreError::Internal(format!("CSV 写入失败: {e}")))?;
    }
    let bytes = wtr
        .into_inner()
        .map_err(|e| CoreError::Internal(format!("CSV 写入失败: {e}")))?;
    let mut out = String::from_utf8(bytes).map_err(|e| CoreError::Internal(e.to_string()))?;
    if !text.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    let eol = match line_ending {
        LineEnding::CrLf => "CRLF",
        LineEnding::Cr => "CR",
        LineEnding::Lf | LineEnding::Mixed => "LF",
    };
    write_text_file(path, &out, &encoding, eol, has_bom)?;
    Ok(applied)
}

/// Applies structural edits (cell update, row insert/delete, column insert/delete) to a CSV, TSV,
/// or XLSX/XLSM file atomically, preserving formatting/encoding or untouched workbook ZIP entries.
pub fn apply_table_structural_edits(
    path: &Path,
    sheet_name: Option<&str>,
    edits: &[TableStructuralEdit],
) -> CoreResult<TableEditResult> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    if !is_table_editable(path) {
        return Err(CoreError::InvalidInput(
            "仅支持对 CSV / TSV / TXT / XLSX / XLSM / ODS / JSON / JSONL / NDJSON / MD 表格执行结构化编辑 (Only CSV/TSV/TXT/XLSX/XLSM/ODS/JSON/JSONL/NDJSON/MD files support structural edits)"
                .into(),
        ));
    }
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_TABLE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过表格编辑文件大小上限 128 MB",
            path.display()
        )));
    }
    if is_xlsx_path(path) {
        return apply_structural_edits_to_xlsx(path, sheet_name, edits);
    }
    if ods_json_edit::is_ods_path(path) {
        return ods_json_edit::apply_structural_edits_to_ods(path, sheet_name, edits);
    }
    if ods_json_edit::is_json_path(path) {
        return ods_json_edit::apply_structural_edits_to_json(path, edits);
    }
    if extra_formats::is_jsonl_path(path) {
        return extra_formats::apply_structural_edits_to_jsonl(path, edits);
    }
    if extra_formats::is_markdown_path(path) {
        return extra_formats::apply_structural_edits_to_markdown(path, sheet_name, edits);
    }

    let raw = read_table_file_bounded(path, "编辑")?;
    let (text, encoding, has_bom, line_ending) = decode_bytes(&raw, None);
    let delim = detect_delimiter(&text, None)?;
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delim)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let row_limit = MAX_TABLE_ROWS + 1;
    let mut rows: Vec<Vec<String>> = Vec::new();
    for rec in rdr.records() {
        if rows.len() >= row_limit {
            return Err(CoreError::FileTooLarge(format!(
                "表格行数超过编辑上限 {MAX_TABLE_ROWS} 行"
            )));
        }
        let rec = rec.map_err(|e| CoreError::ParseError(format!("CSV 解析失败: {e}")))?;
        rows.push(rec.iter().map(String::from).collect());
    }

    let mut applied = 0usize;
    for edit in edits {
        match edit {
            TableStructuralEdit::UpdateCell { row, col, value } => {
                if *col >= MAX_TABLE_COLS {
                    return Err(CoreError::InvalidInput(format!(
                        "列索引 {col} 超出上限 {MAX_TABLE_COLS}"
                    )));
                }
                let Some(target) = rows.get_mut(*row) else {
                    return Err(CoreError::InvalidInput(format!(
                        "行 {row} 不存在 (当前行数 {})",
                        rows.len()
                    )));
                };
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
                for r in &mut rows {
                    if *col < r.len() {
                        r.remove(*col);
                    }
                }
                applied += 1;
            }
        }
    }

    let row_count = rows.len();
    let col_count = rows.iter().map(Vec::len).max().unwrap_or(0);

    if applied > 0 {
        let mut wtr = csv::WriterBuilder::new()
            .delimiter(delim)
            .flexible(true)
            .terminator(csv::Terminator::Any(b'\n'))
            .from_writer(Vec::new());
        for r in &rows {
            wtr.write_record(r)
                .map_err(|e| CoreError::Internal(format!("CSV 写入失败: {e}")))?;
        }
        let bytes = wtr
            .into_inner()
            .map_err(|e| CoreError::Internal(format!("CSV 写入失败: {e}")))?;
        let mut out = String::from_utf8(bytes).map_err(|e| CoreError::Internal(e.to_string()))?;
        if !text.ends_with('\n') && out.ends_with('\n') {
            out.pop();
        }
        let eol = match line_ending {
            LineEnding::CrLf => "CRLF",
            LineEnding::Cr => "CR",
            LineEnding::Lf | LineEnding::Mixed => "LF",
        };
        write_text_file(path, &out, &encoding, eol, has_bom)?;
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
// Reports
// ---------------------------------------------------------------------------

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Quotes a CSV field (RFC 4180) and neutralises spreadsheet formula injection
/// (`=`, `+`, `-`, `@`, TAB, CR prefixes) unless the value is a plain number.
pub fn csv_escape_field(s: &str) -> String {
    let risky = (s.trim_start().starts_with(['=', '+', '-', '@']) || s.starts_with(['\t', '\r']))
        && s.trim().parse::<f64>().is_err();
    let v = if risky {
        format!("'{s}")
    } else {
        s.to_string()
    };
    if v.contains([',', '"', '\n', '\r', ';', '\t']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v
    }
}

fn status_label(s: TableRowStatus) -> &'static str {
    match s {
        TableRowStatus::Same => "same",
        TableRowStatus::Diff => "diff",
        TableRowStatus::LeftOnly => "leftOnly",
        TableRowStatus::RightOnly => "rightOnly",
    }
}

/// Exports the comparison as CSV (no BOM; callers may prepend `\u{FEFF}` for Excel).
pub fn export_table_diff_csv(result: &TableCompareResult, only_diffs: bool) -> String {
    use std::fmt::Write as _;
    let est = result
        .rows
        .len()
        .saturating_mul(result.headers.len().saturating_add(2))
        .saturating_mul(16)
        .min(32 * 1024 * 1024);
    let mut out = String::with_capacity(est.max(256));
    out.push_str("Status,LeftRow,RightRow,Key");
    for h in &result.headers {
        out.push(',');
        out.push_str(&csv_escape_field(&format!("{h} (L)")));
        out.push(',');
        out.push_str(&csv_escape_field(&format!("{h} (R)")));
    }
    out.push('\n');
    for row in &result.rows {
        if only_diffs && row.status == TableRowStatus::Same {
            continue;
        }
        out.push_str(status_label(row.status));
        out.push(',');
        if let Some(n) = row.left_row_no {
            let _ = write!(out, "{n}");
        }
        out.push(',');
        if let Some(n) = row.right_row_no {
            let _ = write!(out, "{n}");
        }
        out.push(',');
        if let Some(k) = &row.key_label {
            out.push_str(&csv_escape_field(k));
        }
        for c in &row.cells {
            out.push(',');
            if let Some(l) = &c.left {
                out.push_str(&csv_escape_field(l));
            }
            out.push(',');
            if let Some(r) = &c.right {
                out.push_str(&csv_escape_field(r));
            }
        }
        out.push('\n');
    }
    out
}

/// Exports a self-contained, light-themed HTML report of the table comparison.
pub fn export_table_diff_html(
    result: &TableCompareResult,
    left_label: &str,
    right_label: &str,
    only_diffs: bool,
) -> String {
    export_table_diff_html_localized(result, left_label, right_label, only_diffs, "auto")
}

/// Exports a localized self-contained HTML report of the table comparison (11 languages + RTL).
pub fn export_table_diff_html_localized(
    result: &TableCompareResult,
    left_label: &str,
    right_label: &str,
    only_diffs: bool,
    locale: &str,
) -> String {
    use std::fmt::Write as _;
    let lbl = cleardiff_core::ReportLabels::for_locale(locale);
    let s = &result.stats;
    let cap = 4096usize
        .saturating_add(
            result
                .rows
                .len()
                .saturating_mul(result.headers.len().max(1))
                .saturating_mul(24),
        )
        .min(32 * 1024 * 1024);
    let mut html = String::with_capacity(cap);
    let _ = write!(
        html,
        "<!DOCTYPE html><html lang=\"{}\" dir=\"{}\"><head><meta charset=\"utf-8\"><title>{}</title><style>\
body{{font-family:-apple-system,'Segoe UI','Microsoft YaHei',sans-serif;margin:24px;color:#1f2328;background:#fff}}\
h1{{font-size:18px;margin:0 0 6px}}.paths{{font-family:Consolas,monospace;font-size:12px;color:#57606a;margin-bottom:12px}}\
.stats span{{display:inline-block;margin:0 8px 8px 0;padding:3px 10px;border-radius:12px;background:#f6f8fa;font-size:12px}}\
.stats .d{{background:#ffebe9;color:#cf222e}}.stats .l{{background:#fbefff;color:#8250df}}.stats .r{{background:#ddf4ff;color:#0969da}}.stats .s{{background:#dafbe1;color:#1a7f37}}\
table{{border-collapse:collapse;font-size:12px;width:100%}}th,td{{border:1px solid #d0d7de;padding:4px 8px;text-align:left;vertical-align:top}}\
th{{background:#f6f8fa;position:sticky;top:0}}th.ign{{color:#8c959f;text-decoration:line-through}}th.key{{color:#0969da}}\
tr.leftOnly{{background:#fbefff}}tr.rightOnly{{background:#ddf4ff}}td.c{{background:#ffebe9}}td.n{{font-family:Consolas,monospace;color:#57606a;text-align:right}}\
del{{color:#cf222e;text-decoration:line-through;display:block}}ins{{color:#1a7f37;text-decoration:none;font-weight:600;display:block}}\
footer{{margin-top:16px;font-size:11px;color:#8c959f}}</style></head><body>",
        lbl.html_lang,
        lbl.html_dir,
        html_escape(lbl.table_title),
    );
    let _ = write!(
        html,
        "<h1>{}</h1><div class=\"paths\">{}: {}<br>{}: {}</div>",
        html_escape(lbl.table_heading),
        html_escape(lbl.left),
        html_escape(left_label),
        html_escape(lbl.right),
        html_escape(right_label),
    );
    let _ = write!(
        html,
        "<div class=\"stats\"><span>{}: {}</span><span class=\"s\">{}: {}</span><span class=\"d\">{}: {} ({} {})</span><span class=\"l\">{}: {}</span><span class=\"r\">{}: {}</span></div>",
        html_escape(lbl.total_rows),
        s.total_rows,
        html_escape(lbl.same),
        s.same_rows,
        html_escape(lbl.st_diff),
        s.diff_rows,
        s.diff_cells,
        html_escape(lbl.cells_unit),
        html_escape(lbl.left_only),
        s.left_only_rows,
        html_escape(lbl.right_only),
        s.right_only_rows,
    );
    let _ = write!(
        html,
        "<table><thead><tr><th>{}</th><th>L#</th><th>R#</th>",
        html_escape(lbl.col_status)
    );
    for (i, h) in result.headers.iter().enumerate() {
        let info = result.columns.get(i);
        let class = match info {
            Some(c) if c.ignored => " class=\"ign\"",
            Some(c) if c.is_key => " class=\"key\"",
            _ => "",
        };
        let _ = write!(html, "<th{class}>{}</th>", html_escape(h));
    }
    html.push_str("</tr></thead><tbody>");
    for row in &result.rows {
        if only_diffs && row.status == TableRowStatus::Same {
            continue;
        }
        let sym = match row.status {
            TableRowStatus::Same => "=",
            TableRowStatus::Diff => "≠",
            TableRowStatus::LeftOnly => "L",
            TableRowStatus::RightOnly => "R",
        };
        let _ = write!(
            html,
            "<tr class=\"{}\"><td>{sym}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>",
            status_label(row.status),
            row.left_row_no.map(|n| n.to_string()).unwrap_or_default(),
            row.right_row_no.map(|n| n.to_string()).unwrap_or_default()
        );
        for c in &row.cells {
            let l = c.left.as_deref().unwrap_or("");
            let r = c.right.as_deref().unwrap_or("");
            match row.status {
                TableRowStatus::Diff if !c.equal => {
                    let _ = write!(
                        html,
                        "<td class=\"c\"><del>{}</del><ins>{}</ins></td>",
                        html_escape(l),
                        html_escape(r)
                    );
                }
                TableRowStatus::RightOnly => {
                    let _ = write!(html, "<td>{}</td>", html_escape(r));
                }
                _ => {
                    let _ = write!(html, "<td>{}</td>", html_escape(l));
                }
            }
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table><footer>Generated by ClearDiff</footer></body></html>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(csv: &str) -> LoadedTable {
        load_table_from_text(csv, false, Some(","), true).unwrap()
    }

    #[test]
    fn aligns_rows_by_key_and_numeric_tolerance() {
        let l = load("id,name,price\n1,Apple,10.00\n2,Banana,5.50\n3,Cherry,12.00\n");
        let r = load("id,name,price\n2,Banana,5.504\n1,Apple,10.99\n4,Date,8.00\n");
        let opts = TableCompareOptions {
            key_columns: vec![0],
            numeric_tolerance: Some(0.01),
            ..Default::default()
        };
        let res = compare_tables(&l, &r, &opts);
        assert_eq!(res.stats.same_rows, 1); // Banana matches within 0.01
        assert_eq!(res.stats.diff_rows, 1); // Apple price differs
        assert_eq!(res.stats.left_only_rows, 1); // Cherry
        assert_eq!(res.stats.right_only_rows, 1); // Date
    }

    #[test]
    fn header_alignment_matches_reordered_columns() {
        let l = load("id,name,price\n1,Apple,10\n2,Banana,5\n");
        let r = load("price,ID,name,extra\n10,1,Apple,x\n6,2,Banana,y\n");

        // Positional: everything looks different.
        let positional = compare_tables(&l, &r, &TableCompareOptions::default());
        assert_eq!(positional.stats.same_rows, 0);
        assert!(!positional.aligned_by_header);

        let opts = TableCompareOptions {
            align_by_header: true,
            key_columns: vec![0],
            ..Default::default()
        };
        let res = compare_tables(&l, &r, &opts);
        assert!(res.aligned_by_header);
        assert_eq!(res.headers, vec!["id", "name", "price", "extra"]);
        assert_eq!(res.columns[0].right_index, Some(1)); // case-insensitive "ID"
        assert_eq!(res.columns[2].right_index, Some(0));
        assert_eq!(res.columns[3].left_index, None);
        assert!(res.columns[0].is_key);
        // Row 1 differs only by the right-only "extra" column; row 2 also by price.
        assert_eq!(res.stats.diff_rows, 2);
        assert_eq!(res.stats.diff_cells, 3);

        // Ignoring the right-only column leaves just Banana's price.
        let opts2 = TableCompareOptions {
            ignored_columns: vec![3],
            ..opts
        };
        let res2 = compare_tables(&l, &r, &opts2);
        assert_eq!(res2.stats.same_rows, 1);
        assert_eq!(res2.stats.diff_rows, 1);
        assert_eq!(res2.stats.diff_cells, 1);
        assert!(res2.columns[3].ignored);
        let banana = res2
            .rows
            .iter()
            .find(|r| r.key_label.as_deref() == Some("2"))
            .unwrap();
        assert!(!banana.cells[2].equal);
        assert!(banana.cells[3].equal);
    }

    #[test]
    fn header_alignment_without_header_falls_back_to_positional() {
        let l = load_table_from_text("1,a\n2,b\n", false, Some(","), false).unwrap();
        let r = load_table_from_text("1,a\n2,c\n", false, Some(","), false).unwrap();
        let opts = TableCompareOptions {
            has_header: false,
            align_by_header: true,
            ..Default::default()
        };
        let res = compare_tables(&l, &r, &opts);
        assert!(!res.aligned_by_header);
        assert_eq!(res.headers, vec!["Col 1", "Col 2"]);
        assert_eq!(res.stats.diff_rows, 1);
    }

    #[test]
    fn ignored_columns_do_not_count_as_differences() {
        let l = load("id,updated,value\n1,2024-01-01,a\n2,2024-01-02,b\n");
        let r = load("id,updated,value\n1,2025-05-05,a\n2,2025-05-06,B\n");
        let opts = TableCompareOptions {
            ignored_columns: vec![1],
            ..Default::default()
        };
        let res = compare_tables(&l, &r, &opts);
        assert_eq!(res.stats.same_rows, 1);
        assert_eq!(res.stats.diff_rows, 1);
        assert_eq!(res.stats.diff_cells, 1);
        let with_case = TableCompareOptions {
            ignore_case: true,
            ..opts
        };
        assert_eq!(compare_tables(&l, &r, &with_case).stats.same_rows, 2);
    }

    #[test]
    fn saves_cell_edits_preserving_format() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_table_edit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let p = tmp.join("t.csv");
        std::fs::write(&p, b"\xEF\xBB\xBFid;name\r\n1;Apple\r\n2;\"Ba;nana\"").unwrap();

        let edits = vec![
            TableCellEdit {
                row_no: 1,
                column: 1,
                value: "Apricot, \"ripe\"".into(),
            },
            TableCellEdit {
                row_no: 2,
                column: 2,
                value: "new".into(),
            },
            TableCellEdit {
                row_no: 2,
                column: 0,
                value: "2".into(),
            }, // unchanged
        ];
        let n = save_table_cell_edits(&p, None, true, &edits).unwrap();
        assert_eq!(n, 2);
        let raw = std::fs::read(&p).unwrap();
        assert!(raw.starts_with(&[0xEF, 0xBB, 0xBF]));
        let text = String::from_utf8(raw[3..].to_vec()).unwrap();
        assert_eq!(
            text,
            "id;name\r\n1;\"Apricot, \"\"ripe\"\"\"\r\n2;\"Ba;nana\";new"
        );

        let reloaded = load_table_file(&p, None, Some(";"), true).unwrap();
        assert_eq!(reloaded.rows[0][1], "Apricot, \"ripe\"");
        assert_eq!(reloaded.rows[1], vec!["2", "Ba;nana", "new"]);

        assert!(save_table_cell_edits(
            &p,
            None,
            true,
            &[TableCellEdit {
                row_no: 9,
                column: 0,
                value: "x".into()
            }]
        )
        .is_err());
        let x = tmp.join("t.xlsx");
        std::fs::write(&x, b"x").unwrap();
        assert!(save_table_cell_edits(&x, None, true, &edits).is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn reports_escape_html_and_formulas() {
        let l = load("id,name\n1,<b>x</b>\n2,=cmd()\n");
        let r = load("id,name\n1,<i>y</i>\n2,=cmd()\n");
        let res = compare_tables(&l, &r, &TableCompareOptions::default());
        let html = export_table_diff_html(&res, "a<.csv", "b.csv", true);
        assert!(html.contains("&lt;b&gt;x&lt;/b&gt;"));
        assert!(html.contains("a&lt;.csv"));
        assert!(!html.contains("<b>x"));
        let csv = export_table_diff_csv(&res, false);
        assert!(csv.contains("'=cmd()"));
        assert_eq!(csv_escape_field("-12.5"), "-12.5");
        assert_eq!(csv_escape_field("a,b"), "\"a,b\"");
    }

    #[test]
    fn rejects_non_ascii_delimiter_and_dedups_json_headers() {
        assert!(load_table_from_text("a,b\n1,2\n", false, Some("，"), true).is_err());
        assert!(load_table_from_text("a,b\n1,2\n", false, Some("::"), true).is_err());
        let tbl =
            load_table_from_text(r#"[{"b":1,"a":2},{"a":3,"c":4}]"#, true, None, true).unwrap();
        assert_eq!(tbl.headers.len(), 3);
        assert!(tbl.headers.contains(&"a".to_string()));
        assert!(tbl.headers.contains(&"b".to_string()));
        assert!(tbl.headers.contains(&"c".to_string()));
    }

    #[test]
    fn keyless_alignment_handles_mid_table_insertions_without_cascading_diffs() {
        let l = load("name,qty\nApple,10\nBanana,20\nCherry,30\nDate,40\n");
        let r = load("name,qty\nApple,10\nBlueberry,15\nBanana,20\nCherry,30\nDate,40\n");
        let res = compare_tables(&l, &r, &TableCompareOptions::default());
        assert_eq!(res.stats.same_rows, 4);
        assert_eq!(res.stats.right_only_rows, 1);
        assert_eq!(res.stats.diff_rows, 0);
        assert_eq!(res.stats.left_only_rows, 0);
        assert_eq!(res.rows[1].status, TableRowStatus::RightOnly);
        assert_eq!(res.rows[1].cells[0].right.as_deref(), Some("Blueberry"));
    }

    #[test]
    fn per_column_rules_date_number_and_column_reorder_work() {
        let l = load("id,price,date,tag\n1,\"$1,200.00\",2026-04-05,ALPHA\n2,$50.00,2026-04-06,BETA\n");
        let r = load("id,price,date,tag\n1,1200.004,2026/04/05,alpha\n2,51.00,04/06/2026,beta\n");
        let opts = TableCompareOptions {
            key_columns: vec![0],
            column_rules: vec![
                TableColumnRule {
                    col_index: 1,
                    col_type: TableColumnType::Number,
                    numeric_tolerance: Some(0.01),
                    ignore_case: None,
                    hidden: false,
                },
                TableColumnRule {
                    col_index: 2,
                    col_type: TableColumnType::Date,
                    numeric_tolerance: None,
                    ignore_case: None,
                    hidden: false,
                },
                TableColumnRule {
                    col_index: 3,
                    col_type: TableColumnType::Text,
                    numeric_tolerance: None,
                    ignore_case: Some(true),
                    hidden: false,
                },
            ],
            column_order: vec![0, 3, 1, 2],
            ..Default::default()
        };
        let res = compare_tables(&l, &r, &opts);
        assert_eq!(res.headers, vec!["id", "tag", "price", "date"]);
        assert_eq!(res.stats.same_rows, 1); // row 1 matches across formatted number, date, CI tag
        assert_eq!(res.stats.diff_rows, 1); // row 2 price 50 vs 51 differs
        assert_eq!(res.columns[2].diff_cells, 1); // price col has 1 differing cell
        assert_eq!(res.columns[1].diff_cells, 0); // tag col has 0 differing cells
    }

    fn write_test_xlsx(path: &Path, sheets: &[(&str, &str)], extra_entries: &[(&str, &[u8])]) {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);

            let mut overrides = String::new();
            let mut wb_sheets = String::new();
            let mut wb_rels = String::new();
            for (idx, (name, _)) in sheets.iter().enumerate() {
                let n = idx + 1;
                overrides.push_str(&format!(
                    r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
                ));
                wb_sheets.push_str(&format!(
                    r#"<sheet name="{}" sheetId="{n}" r:id="rId{n}"/>"#,
                    xml_escape(name)
                ));
                wb_rels.push_str(&format!(
                    r#"<Relationship Id="rId{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{n}.xml"/>"#
                ));
            }

            let content_types = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>{overrides}</Types>"#
            );
            let root_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
            let workbook = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{wb_sheets}</sheets></workbook>"#
            );
            let workbook_rels = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{wb_rels}</Relationships>"#
            );

            w.start_file("[Content_Types].xml", opts).unwrap();
            w.write_all(content_types.as_bytes()).unwrap();
            w.start_file("_rels/.rels", opts).unwrap();
            w.write_all(root_rels.as_bytes()).unwrap();
            w.start_file("xl/workbook.xml", opts).unwrap();
            w.write_all(workbook.as_bytes()).unwrap();
            w.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
            w.write_all(workbook_rels.as_bytes()).unwrap();

            for (idx, (_, sheet_xml)) in sheets.iter().enumerate() {
                let n = idx + 1;
                w.start_file(format!("xl/worksheets/sheet{n}.xml"), opts)
                    .unwrap();
                w.write_all(sheet_xml.as_bytes()).unwrap();
            }
            for (entry_name, bytes) in extra_entries {
                w.start_file(*entry_name, opts).unwrap();
                w.write_all(bytes).unwrap();
            }
            w.finish().unwrap();
        }
        std::fs::write(path, buf.into_inner()).unwrap();
    }

    #[test]
    fn xlsx_cell_and_structural_edits_round_trip_preserving_styles_and_other_sheets() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_xlsx_edit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("book.xlsx");

        let sheet1 = r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="A1:C3"/><sheetData><row r="1"><c r="A1" s="5" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Qty</t></is></c><c r="C1" t="inlineStr"><is><t>Note</t></is></c></row><row r="2" ht="20"><c r="A2" s="7" t="inlineStr"><is><t>Apple</t></is></c><c r="B2" s="3"><v>10</v></c><c r="C2" t="inlineStr"><is><t>Fresh</t></is></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>Banana</t></is></c><c r="B3"><v>20</v></c><c r="C3" t="inlineStr"><is><t>Ripe</t></is></c></row></sheetData></worksheet>"#;
        let sheet2 = r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="A1:A2"/><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>KeepMe</t></is></c></row><row r="2"><c r="A2"><v>999</v></c></row></sheetData></worksheet>"#;
        let theme_marker = b"<theme>CUSTOM_THEME_UNTOUCHED</theme>";

        write_test_xlsx(
            &path,
            &[("Sales", sheet1), ("Archive", sheet2)],
            &[("xl/theme/theme1.xml", theme_marker)],
        );
        assert!(is_table_editable(&path));

        // 1. Cell edit write-back via save_table_cell_edits (numeric + inline string with XML chars)
        let changed = save_table_cell_edits(
            &path,
            None,
            true,
            &[
                TableCellEdit {
                    row_no: 1,
                    column: 1,
                    value: "42".into(),
                },
                TableCellEdit {
                    row_no: 2,
                    column: 2,
                    value: "A & B <sweet>".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(changed, 2);

        let reloaded = load_table_file(&path, Some("Sales"), None, true).unwrap();
        assert_eq!(reloaded.headers, vec!["Item", "Qty", "Note"]);
        assert_eq!(reloaded.rows[0], vec!["Apple", "42", "Fresh"]);
        assert_eq!(reloaded.rows[1], vec!["Banana", "20", "A & B <sweet>"]);

        // Untouched sheet and theme entry must remain byte-for-byte intact, and style s="3" preserved.
        let reloaded_s2 = load_table_file(&path, Some("Archive"), None, true).unwrap();
        assert_eq!(reloaded_s2.headers, vec!["KeepMe"]);
        assert_eq!(reloaded_s2.rows[0], vec!["999"]);
        let raw_after = std::fs::read(&path).unwrap();
        let mut z = zip::ZipArchive::new(Cursor::new(raw_after)).unwrap();
        let mut theme_out = Vec::new();
        z.by_name("xl/theme/theme1.xml")
            .unwrap()
            .read_to_end(&mut theme_out)
            .unwrap();
        assert_eq!(theme_out, theme_marker);
        let s1_xml = read_zip_entry_utf8(&mut z, "xl/worksheets/sheet1.xml").unwrap();
        assert!(s1_xml.contains(r#"s="3""#));
        assert!(s1_xml.contains(r#"ht="20""#));
        drop(z);

        // 2. Structural edits on XLSX: InsertRow, InsertCol, DeleteRow, DeleteCol
        let struct_res = apply_table_structural_edits(
            &path,
            Some("Sales"),
            &[
                TableStructuralEdit::InsertRow {
                    at_row: 1,
                    values: vec!["Cherry".into(), "5".into(), "Tart".into()],
                },
                TableStructuralEdit::InsertCol {
                    at_col: 1,
                    header: "SKU".into(),
                    values: vec!["C-01".into(), "A-01".into(), "B-01".into()],
                },
                TableStructuralEdit::DeleteCol { col: 3 },
                TableStructuralEdit::DeleteRow { row: 3 },
            ],
        )
        .unwrap();
        assert_eq!(struct_res.applied_edits, 4);
        assert_eq!(struct_res.sheet_name.as_deref(), Some("Sales"));
        assert_eq!(struct_res.row_count, 3);
        assert_eq!(struct_res.col_count, 3);

        let after_struct = load_table_file(&path, Some("Sales"), None, true).unwrap();
        assert_eq!(after_struct.headers, vec!["Item", "SKU", "Qty"]);
        assert_eq!(after_struct.rows.len(), 2);
        assert_eq!(after_struct.rows[0], vec!["Cherry", "C-01", "5"]);
        assert_eq!(after_struct.rows[1], vec!["Apple", "A-01", "42"]);

        // 3. Structural edits on CSV as well
        let csv_path = tmp.join("items.csv");
        std::fs::write(&csv_path, "id,name\n1,One\n2,Two\n").unwrap();
        let csv_res = apply_table_structural_edits(
            &csv_path,
            None,
            &[
                TableStructuralEdit::InsertCol {
                    at_col: 2,
                    header: "flag".into(),
                    values: vec!["Y".into(), "N".into()],
                },
                TableStructuralEdit::InsertRow {
                    at_row: 2,
                    values: vec!["1.5".into(), "Mid".into(), "M".into()],
                },
                TableStructuralEdit::UpdateCell {
                    row: 1,
                    col: 1,
                    value: "Uno".into(),
                },
                TableStructuralEdit::DeleteRow { row: 3 },
            ],
        )
        .unwrap();
        assert_eq!(csv_res.applied_edits, 4);
        let csv_tbl = load_table_file(&csv_path, None, Some(","), true).unwrap();
        assert_eq!(csv_tbl.headers, vec!["id", "name", "flag"]);
        assert_eq!(csv_tbl.rows, vec![vec!["1", "Uno", "Y"], vec!["1.5", "Mid", "M"]]);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compares_workbook_sheets_and_excel_formulas() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_xlsx_formula_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let left_path = tmp.join("left.xlsx");
        let right_path = tmp.join("right.xlsx");

        let s_eq = r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="A1:B2"/><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>K</t></is></c><c r="B1" t="inlineStr"><is><t>V</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>x</t></is></c><c r="B2"><v>10</v></c></row></sheetData></worksheet>"#;
        let s_formula = r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="A1:B2"/><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Label</t></is></c><c r="B1" t="inlineStr"><is><t>Total</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Sum</t></is></c><c r="B2"><f>SUM(A1:A5)</f><v>150</v></c></row></sheetData></worksheet>"#;
        let s_hardcoded = r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="A1:B2"/><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Label</t></is></c><c r="B1" t="inlineStr"><is><t>Total</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Sum</t></is></c><c r="B2"><v>150</v></c></row></sheetData></worksheet>"#;
        let s_only = r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="A1:A3"/><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>H</t></is></c></row><row r="2"><c r="A2"><v>1</v></c></row><row r="3"><c r="A3"><v>2</v></c></row></sheetData></worksheet>"#;

        write_test_xlsx(
            &left_path,
            &[("Common", s_eq), ("Totals", s_formula), ("LeftOnly", s_only)],
            &[],
        );
        write_test_xlsx(
            &right_path,
            &[("Common", s_eq), ("Totals", s_hardcoded), ("RightOnly", s_only)],
            &[],
        );

        // Value mode: Totals evaluates to 150 on both sides -> equal!
        let val_opts = TableCompareOptions {
            left_sheet: Some("Totals".into()),
            right_sheet: Some("Totals".into()),
            compare_formulas: false,
            ..Default::default()
        };
        let val_cmp = compare_table_files(&left_path, &right_path, &val_opts).unwrap();
        assert_eq!(val_cmp.stats.same_rows, 1);
        assert_eq!(val_cmp.stats.diff_rows, 0);

        // Formula mode: =SUM(A1:A5) vs hardcoded 150 -> detected diff!
        let fml_opts = TableCompareOptions {
            compare_formulas: true,
            ..val_opts
        };
        let fml_cmp = compare_table_files(&left_path, &right_path, &fml_opts).unwrap();
        assert_eq!(fml_cmp.stats.diff_rows, 1);
        assert_eq!(
            fml_cmp.rows[0].cells[1].left.as_deref(),
            Some("=SUM(A1:A5)")
        );
        assert_eq!(fml_cmp.rows[0].cells[1].right.as_deref(), Some("150"));

        // Multi-sheet workbook overview with compare_formulas = true
        let summaries = compare_workbook_sheets(&left_path, &right_path, &fml_opts).unwrap();
        assert_eq!(summaries.len(), 4);
        assert_eq!(summaries[0].sheet_name, "Common");
        assert_eq!(summaries[0].status, "equal");
        assert_eq!(summaries[1].sheet_name, "Totals");
        assert_eq!(summaries[1].status, "modified");
        assert_eq!(summaries[1].diff_rows, 1);
        assert_eq!(summaries[2].sheet_name, "LeftOnly");
        assert_eq!(summaries[2].status, "leftOnly");
        assert_eq!(summaries[2].left_rows, 2);
        assert_eq!(summaries[3].sheet_name, "RightOnly");
        assert_eq!(summaries[3].status, "rightOnly");
        assert_eq!(summaries[3].right_rows, 2);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn html_multi_table_parsing_entities_colspan_and_sheet_overview() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_html_tables_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let left_html = r#"<!DOCTYPE html>
<html>
<head><style>table { border: 1px solid #ccc; }</style>
<script>const fake = "<table><tr><td>IGNORE</td></tr></table>";</script>
</head>
<body>
<!-- <table><tr><td>COMMENTED</td></tr></table> -->
<table>
  <caption>Q1 &amp; Q2 <b>Sales</b></caption>
  <thead><tr><th colspan="2">Item &amp; Tag</th><th>Price</th></tr></thead>
  <tbody>
    <tr><td><span>Apple</span>&nbsp;&lt;Red&gt;</td><td>&quot;Fresh&quot; &#39;A&#39;</td><td>&#65;&#x42;</td></tr>
    <tr><td>Banana<br/>Organic</td><td>Yellow</td><td>12.50</td></tr>
  </tbody>
</table>
<table id="metrics-table">
  <tr><th>Metric</th><th>Val</th></tr>
  <tr><td>Users</td><td>100</td></tr>
</table>
<table aria-label="Footer Summary">
  <tr><th>Region</th><th>Status</th></tr>
  <tr><td>APAC</td><td>OK</td></tr>
</table>
<table>
  <tr><th>OnlyLeft</th></tr>
  <tr><td>42</td></tr>
</table>
</body></html>"#;

        let right_html = r#"<!DOCTYPE html>
<html><body>
<table>
  <caption>Q1 &amp; Q2 Sales</caption>
  <thead><tr><th colspan="2">Item &amp; Tag</th><th>Price</th></tr></thead>
  <tbody>
    <tr><td>Apple &lt;Red&gt;</td><td>&quot;Fresh&quot; &#39;A&#39;</td><td>AB</td></tr>
    <tr><td>Banana Organic</td><td>Yellow</td><td>12.50</td></tr>
  </tbody>
</table>
<table id="metrics-table">
  <tr><th>Metric</th><th>Val</th></tr>
  <tr><td>Users</td><td>125</td></tr>
</table>
<table aria-label="Extra Right">
  <tr><th>Col</th></tr>
  <tr><td>99</td></tr>
</table>
</body></html>"#;

        let l_path = tmp.join("report_left.html");
        let r_path = tmp.join("report_right.htm");
        std::fs::write(&l_path, left_html).unwrap();
        std::fs::write(&r_path, right_html).unwrap();

        assert_eq!(
            decode_html_entities("A&amp;B &lt;C&gt; &quot;D&quot; &#39;E&#39; F&nbsp;G &#65;&#x42;"),
            "A&B <C> \"D\" 'E' F G AB"
        );

        let loaded = load_table_file(&l_path, None, None, true).unwrap();
        assert_eq!(
            loaded.sheets,
            vec!["Q1 & Q2 Sales", "metrics-table", "Footer Summary", "Table 4"]
        );
        assert_eq!(loaded.active_sheet.as_deref(), Some("Q1 & Q2 Sales"));
        assert_eq!(loaded.headers, vec!["Item & Tag", "", "Price"]);
        assert_eq!(
            loaded.rows[0],
            vec!["Apple <Red>", "\"Fresh\" 'A'", "AB"]
        );
        assert_eq!(loaded.rows[1], vec!["Banana Organic", "Yellow", "12.50"]);

        let loaded_second = load_table_file(&l_path, Some("metrics-table"), None, true).unwrap();
        assert_eq!(loaded_second.headers, vec!["Metric", "Val"]);
        assert_eq!(loaded_second.rows, vec![vec!["Users", "100"]]);

        let summaries =
            compare_workbook_sheets(&l_path, &r_path, &TableCompareOptions::default()).unwrap();
        assert_eq!(summaries.len(), 5);
        assert_eq!(summaries[0].sheet_name, "Q1 & Q2 Sales");
        assert_eq!(summaries[0].status, "equal");
        assert_eq!(summaries[1].sheet_name, "metrics-table");
        assert_eq!(summaries[1].status, "modified");
        assert_eq!(summaries[1].diff_rows, 1);
        assert_eq!(summaries[2].sheet_name, "Footer Summary");
        assert_eq!(summaries[2].status, "leftOnly");
        assert_eq!(summaries[3].sheet_name, "Table 4");
        assert_eq!(summaries[3].status, "leftOnly");
        assert_eq!(summaries[4].sheet_name, "Extra Right");
        assert_eq!(summaries[4].status, "rightOnly");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sort_before_compare_aligns_reordered_rows_and_preserves_source_row_numbers() {
        let l = load("name,qty\nCherry,30\nApple,10\nBanana,20\n");
        let r = load("name,qty\nbanana,20\nCHERRY,30\napple,10\n");

        // Without sort_before_compare, scrambled order produces inserts/deletes.
        let unsorted = compare_tables(
            &l,
            &r,
            &TableCompareOptions {
                ignore_case: true,
                sort_before_compare: false,
                ..Default::default()
            },
        );
        assert_ne!(unsorted.stats.same_rows, 3);

        // With sort_before_compare + ignore_case, all 3 rows align cleanly with original row numbers!
        let sorted = compare_tables(
            &l,
            &r,
            &TableCompareOptions {
                ignore_case: true,
                sort_before_compare: true,
                ..Default::default()
            },
        );
        assert_eq!(sorted.stats.same_rows, 3);
        assert_eq!(sorted.stats.diff_rows, 0);
        assert_eq!(sorted.stats.left_only_rows, 0);
        assert_eq!(sorted.stats.right_only_rows, 0);
        assert_eq!(sorted.rows[0].cells[0].left.as_deref(), Some("Apple"));
        assert_eq!(sorted.rows[0].left_row_no, Some(2));
        assert_eq!(sorted.rows[0].right_row_no, Some(3));
        assert_eq!(sorted.rows[1].cells[0].left.as_deref(), Some("Banana"));
        assert_eq!(sorted.rows[2].cells[0].left.as_deref(), Some("Cherry"));

        // Keyed + sort_before_compare orders keys deterministically (including leftOnly / rightOnly)
        // and pairs duplicate keys cleanly.
        let kl = load("id,val\n3,C\n1,Z\n1,A\n");
        let kr = load("id,val\n4,D\n1,A\n1,Z\n2,B\n");
        let keyed_sorted = compare_tables(
            &kl,
            &kr,
            &TableCompareOptions {
                key_columns: vec![0],
                sort_before_compare: true,
                ..Default::default()
            },
        );
        let keys: Vec<&str> = keyed_sorted
            .rows
            .iter()
            .map(|row| row.key_label.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(keys, vec!["1", "1", "2", "3", "4"]);
        assert_eq!(keyed_sorted.stats.same_rows, 2);
        assert_eq!(keyed_sorted.stats.left_only_rows, 1);
        assert_eq!(keyed_sorted.stats.right_only_rows, 2);
    }

    fn write_test_ods(path: &Path, content_xml: &str, extra_entries: &[(&str, &[u8])]) {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let stored = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            let deflated = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);

            w.start_file("mimetype", stored).unwrap();
            w.write_all(b"application/vnd.oasis.opendocument.spreadsheet")
                .unwrap();

            w.start_file("content.xml", deflated).unwrap();
            w.write_all(content_xml.as_bytes()).unwrap();

            let manifest = r#"<?xml version="1.0" encoding="UTF-8"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#;
            w.start_file("META-INF/manifest.xml", deflated).unwrap();
            w.write_all(manifest.as_bytes()).unwrap();

            for (name, data) in extra_entries {
                w.start_file(*name, deflated).unwrap();
                w.write_all(data).unwrap();
            }
            w.finish().unwrap();
        }
        std::fs::write(path, buf.into_inner()).unwrap();
    }

    #[test]
    fn editable_formats_and_ods_surgical_writeback_with_repeats_and_xlsx_export() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_ods_edit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        for ext in ["csv", "tsv", "txt", "xlsx", "xlsm", "ods", "json"] {
            assert!(is_table_editable(Path::new(&format!("sample.{ext}"))));
        }
        for ext in ["xls", "xlsb", "html", "htm", "xhtml"] {
            assert!(!is_table_editable(Path::new(&format!("sample.{ext}"))));
        }

        let content_xml = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2">"#,
            r#"<office:body><office:spreadsheet>"#,
            r#"<table:table table:name="Inventory">"#,
            r#"<table:table-column table:number-columns-repeated="4"/>"#,
            r#"<table:table-row><table:table-cell office:value-type="string"><text:p>Item</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>Qty</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>Tag</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>Note</text:p></table:table-cell><table:table-cell table:number-columns-repeated="1020"/></table:table-row>"#,
            r#"<table:table-row table:number-rows-repeated="2"><table:table-cell table:style-name="ce1" office:value-type="string"><text:p>Apple</text:p></table:table-cell><table:table-cell office:value-type="float" office:value="10"><text:p>10</text:p></table:table-cell><table:table-cell office:value-type="string" table:number-columns-repeated="2"><text:p>Fresh</text:p></table:table-cell></table:table-row>"#,
            r#"<table:table-row table:number-rows-repeated="1048570"><table:table-cell table:number-columns-repeated="1024"/></table:table-row>"#,
            r#"</table:table>"#,
            r#"<table:table table:name="Untouched">"#,
            r#"<table:table-row><table:table-cell office:value-type="string"><text:p>Keep</text:p></table:table-cell></table:table-row>"#,
            r#"<table:table-row><table:table-cell office:value-type="float" office:value="777"><text:p>777</text:p></table:table-cell></table:table-row>"#,
            r#"</table:table>"#,
            r#"</office:spreadsheet></office:body></office:document-content>"#,
        );

        let styles_marker = b"<office:document-styles>CUSTOM_ODS_STYLES</office:document-styles>";
        let ods_path = tmp.join("book.ods");
        write_test_ods(&ods_path, content_xml, &[("styles.xml", styles_marker)]);

        // 1. Surgical cell edit on expanded repeated row #2 (data row_no 2) and repeated col #3
        let changed = save_table_cell_edits_for_sheet(
            &ods_path,
            Some("Inventory"),
            None,
            true,
            &[
                TableCellEdit {
                    row_no: 2,
                    column: 0,
                    value: "Banana".into(),
                },
                TableCellEdit {
                    row_no: 2,
                    column: 1,
                    value: "25".into(),
                },
                TableCellEdit {
                    row_no: 1,
                    column: 3,
                    value: "A & B <sweet>".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(changed, 3);

        let reloaded = load_table_file(&ods_path, Some("Inventory"), None, true).unwrap();
        assert_eq!(reloaded.headers, vec!["Item", "Qty", "Tag", "Note"]);
        assert_eq!(reloaded.rows.len(), 2);
        assert_eq!(reloaded.rows[0], vec!["Apple", "10", "Fresh", "A & B <sweet>"]);
        assert_eq!(reloaded.rows[1], vec!["Banana", "25", "Fresh", "Fresh"]);

        // Verify untouched sheet, styles.xml raw preservation, mimetype Stored, and style ce1 preserved
        let keep = load_table_file(&ods_path, Some("Untouched"), None, true).unwrap();
        assert_eq!(keep.headers, vec!["Keep"]);
        assert_eq!(keep.rows, vec![vec!["777"]]);
        let mut z = zip::ZipArchive::new(std::fs::File::open(&ods_path).unwrap()).unwrap();
        assert_eq!(
            z.by_name("mimetype").unwrap().compression(),
            zip::CompressionMethod::Stored
        );
        let mut st_out = Vec::new();
        z.by_name("styles.xml")
            .unwrap()
            .read_to_end(&mut st_out)
            .unwrap();
        assert_eq!(st_out, styles_marker);
        let cxml = read_zip_entry_utf8(&mut z, "content.xml").unwrap();
        assert!(cxml.contains(r#"table:style-name="ce1""#));
        drop(z);

        // 2. Structural edits on ODS: InsertRow, InsertCol, DeleteCol, DeleteRow
        let res = apply_table_structural_edits(
            &ods_path,
            Some("Inventory"),
            &[
                TableStructuralEdit::InsertRow {
                    at_row: 1,
                    values: vec!["Cherry".into(), "5".into(), "Red".into(), "Tart".into()],
                },
                TableStructuralEdit::InsertCol {
                    at_col: 1,
                    header: "SKU".into(),
                    values: vec!["C1".into(), "A1".into(), "B1".into()],
                },
                TableStructuralEdit::DeleteCol { col: 4 },
                TableStructuralEdit::DeleteRow { row: 3 },
            ],
        )
        .unwrap();
        assert_eq!(res.applied_edits, 4);
        assert_eq!(res.sheet_name.as_deref(), Some("Inventory"));
        let after = load_table_file(&ods_path, Some("Inventory"), None, true).unwrap();
        assert_eq!(after.headers, vec!["Item", "SKU", "Qty", "Tag"]);
        assert_eq!(after.rows.len(), 2);
        assert_eq!(after.rows[0], vec!["Cherry", "C1", "5", "Red"]);
        assert_eq!(after.rows[1], vec!["Apple", "A1", "10", "Fresh"]);

        // 3. Export multi-sheet ODS to clean XLSX with extra edits applied
        let xlsx_out = tmp.join("exported.xlsx");
        let written_rows = export_table_as_xlsx(
            &ods_path,
            Some("Inventory"),
            &[
                TableStructuralEdit::UpdateCell {
                    row: 1,
                    col: 2,
                    value: "99".into(),
                },
                TableStructuralEdit::InsertRow {
                    at_row: 3,
                    values: vec!["Date".into(), "D1".into(), "12".into(), "Dry".into()],
                },
            ],
            &xlsx_out,
        )
        .unwrap();
        assert_eq!(written_rows, 4);
        let xlsx_inv = load_table_file(&xlsx_out, Some("Inventory"), None, true).unwrap();
        assert_eq!(xlsx_inv.sheets, vec!["Inventory", "Untouched"]);
        assert_eq!(xlsx_inv.headers, vec!["Item", "SKU", "Qty", "Tag"]);
        assert_eq!(xlsx_inv.rows[0], vec!["Cherry", "C1", "99", "Red"]);
        assert_eq!(xlsx_inv.rows[2], vec!["Date", "D1", "12", "Dry"]);
        let xlsx_keep = load_table_file(&xlsx_out, Some("Untouched"), None, true).unwrap();
        assert_eq!(xlsx_keep.rows, vec![vec!["777"]]);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn json_object_array_and_2d_array_writeback_and_xlsx_export() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_json_edit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. Array of objects (note serde_json BTreeMap orders keys: active, id, name)
        let obj_path = tmp.join("items.json");
        std::fs::write(
            &obj_path,
            "[{\"active\":true,\"id\":1,\"name\":\"Apple\"},{\"active\":false,\"id\":2,\"name\":\"Banana\"}]\n",
        )
        .unwrap();

        let changed = save_table_cell_edits(
            &obj_path,
            None,
            true,
            &[
                TableCellEdit {
                    row_no: 1,
                    column: 2,
                    value: "Apricot".into(),
                },
                TableCellEdit {
                    row_no: 2,
                    column: 0,
                    value: "true".into(),
                },
                TableCellEdit {
                    row_no: 2,
                    column: 1,
                    value: "20".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(changed, 3);

        let parsed_val: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&obj_path).unwrap()).unwrap();
        assert_eq!(parsed_val[0]["name"], serde_json::json!("Apricot"));
        assert_eq!(parsed_val[0]["id"], serde_json::json!(1));
        assert_eq!(parsed_val[1]["active"], serde_json::json!(true));
        assert_eq!(parsed_val[1]["id"], serde_json::json!(20));

        // Structural edits on JSON array of objects
        let sres = apply_table_structural_edits(
            &obj_path,
            None,
            &[
                TableStructuralEdit::InsertCol {
                    at_col: 3,
                    header: "score".into(),
                    values: vec!["9.5".into(), "8.0".into()],
                },
                TableStructuralEdit::InsertRow {
                    at_row: 2,
                    values: vec!["false".into(), "15".into(), "Cherry".into(), "7.2".into()],
                },
                TableStructuralEdit::DeleteRow { row: 3 },
                TableStructuralEdit::DeleteCol { col: 0 },
            ],
        )
        .unwrap();
        assert_eq!(sres.applied_edits, 4);
        assert_eq!(sres.row_count, 3); // header + 2 objects
        assert_eq!(sres.col_count, 3); // id, name, score
        let reloaded = load_table_file(&obj_path, None, None, true).unwrap();
        assert_eq!(reloaded.headers, vec!["id", "name", "score"]);
        assert_eq!(reloaded.rows[0], vec!["1", "Apricot", "9.5"]);
        assert_eq!(reloaded.rows[1], vec!["15", "Cherry", "7.2"]);

        // 2. Array of arrays (2D JSON array)
        let arr_path = tmp.join("grid.json");
        std::fs::write(&arr_path, "[[\"Item\",\"Qty\"],[\"Pen\",5],[\"Book\",12]]\n").unwrap();
        let c2 = save_table_cell_edits(
            &arr_path,
            None,
            true,
            &[TableCellEdit {
                row_no: 2,
                column: 1,
                value: "8".into(),
            }],
        )
        .unwrap();
        assert_eq!(c2, 1);
        let ares = apply_table_structural_edits(
            &arr_path,
            None,
            &[
                TableStructuralEdit::InsertRow {
                    at_row: 3,
                    values: vec!["Eraser".into(), "3".into()],
                },
                TableStructuralEdit::InsertCol {
                    at_col: 2,
                    header: "Unit".into(),
                    values: vec!["pcs".into(), "pcs".into(), "pcs".into()],
                },
                TableStructuralEdit::DeleteRow { row: 2 },
            ],
        )
        .unwrap();
        assert_eq!(ares.applied_edits, 3);
        let grid_val: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&arr_path).unwrap()).unwrap();
        assert_eq!(
            grid_val,
            serde_json::json!([
                ["Item", "Qty", "Unit"],
                ["Pen", 8, "pcs"],
                ["Eraser", 3, "pcs"]
            ])
        );

        // 3. Export JSON to XLSX
        let xlsx_from_json = tmp.join("from_json.xlsx");
        let n_rows = export_table_as_xlsx(&obj_path, Some("Items"), &[], &xlsx_from_json).unwrap();
        assert_eq!(n_rows, 3);
        let from_xlsx = load_table_file(&xlsx_from_json, Some("Items"), None, true).unwrap();
        assert_eq!(from_xlsx.headers, vec!["id", "name", "score"]);
        assert_eq!(from_xlsx.rows[1], vec!["15", "Cherry", "7.2"]);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn xlsx_formula_writeback_serializes_genuine_ooxml_formula_cells() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_xlsx_fml_wb_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("formulas.xlsx");

        let sheet_xml = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
            r#"<dimension ref="A1:C4"/>"#,
            r#"<sheetData>"#,
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>Val</t></is></c><c r="B1" t="inlineStr"><is><t>Calc</t></is></c><c r="C1" t="inlineStr"><is><t>Note</t></is></c></row>"#,
            r#"<row r="2"><c r="A2"><v>10</v></c><c r="B2" s="3"><v>0</v></c><c r="C2" t="inlineStr"><is><t>ok</t></is></c></row>"#,
            r#"<row r="3"><c r="A3"><v>20</v></c><c r="B3" s="5"><v>0</v></c><c r="C3" t="inlineStr"><is><t>keep</t></is></c></row>"#,
            r#"<row r="4"><c r="A4"><v>30</v></c><c r="B4" s="9"><v>0</v></c><c r="C4" t="inlineStr"><is><t>old</t></is></c></row>"#,
            r#"</sheetData></worksheet>"#,
        );
        write_test_xlsx(&path, &[("Calc", sheet_xml)], &[]);

        // 1. Write formulas, lone "=", plain number, and empty cell via save_table_cell_edits
        let changed = save_table_cell_edits(
            &path,
            None,
            true,
            &[
                TableCellEdit {
                    row_no: 1,
                    column: 1,
                    value: "=IF(A2>0, A2*2, 0)".into(),
                },
                TableCellEdit {
                    row_no: 2,
                    column: 1,
                    value: "=".into(),
                },
                TableCellEdit {
                    row_no: 3,
                    column: 1,
                    value: "=SUM(A2:A4)".into(),
                },
                TableCellEdit {
                    row_no: 3,
                    column: 2,
                    value: String::new(),
                },
                TableCellEdit {
                    row_no: 1,
                    column: 2,
                    value: "123.5".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(changed, 5);

        let mut z = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let patched = read_zip_entry_utf8(&mut z, "xl/worksheets/sheet1.xml").unwrap();
        drop(z);

        // Genuine OOXML <f> formula cells with style preserved & XML-escaped operators
        assert!(
            patched.contains(r#"<c r="B2" s="3"><f>IF(A2&gt;0, A2*2, 0)</f></c>"#),
            "expected escaped formula cell in B2, got: {patched}"
        );
        assert!(
            patched.contains(r#"<c r="B4" s="9"><f>SUM(A2:A4)</f></c>"#),
            "expected SUM formula cell in B4, got: {patched}"
        );
        // Single "=" (length 1) stays inlineStr rather than empty <f/>
        assert!(
            patched.contains(r#"<c r="B3" s="5" t="inlineStr"><is><t>=</t></is></c>"#),
            "expected lone '=' to remain inlineStr, got: {patched}"
        );
        // Plain number stays numeric <v>, empty cell stays self-closing <c .../>
        assert!(patched.contains(r#"<c r="C2"><v>123.5</v></c>"#));
        assert!(patched.contains(r#"<c r="C4"/>"#));

        // Structural InsertRow with a formula also writes genuine <f>
        apply_table_structural_edits(
            &path,
            Some("Calc"),
            &[TableStructuralEdit::InsertRow {
                at_row: 4,
                values: vec!["Total".into(), "=SUM(A1:A3)".into(), "done".into()],
            }],
        )
        .unwrap();

        let mut z2 = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let patched2 = read_zip_entry_utf8(&mut z2, "xl/worksheets/sheet1.xml").unwrap();
        drop(z2);
        assert!(
            patched2.contains(r#"<c r="B5"><f>SUM(A1:A3)</f></c>"#),
            "expected inserted row formula cell in B5, got: {patched2}"
        );

        // Reload with compare_formulas = true through calamine and verify formula round-trip
        let reloaded = load_table_file_with_options(&path, Some("Calc"), None, true, true).unwrap();
        assert_eq!(reloaded.rows[0][1], "=IF(A2>0, A2*2, 0)");
        assert_eq!(reloaded.rows[1][1], "=");
        assert_eq!(reloaded.rows[2][1], "=SUM(A2:A4)");
        assert_eq!(reloaded.rows[3][1], "=SUM(A1:A3)");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn xlsx_structural_edits_shift_merge_cells_and_dimension_accurately() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_xlsx_merges_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("merged.xlsx");

        let sheet_xml = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
            r#"<dimension ref="A1:D6"/>"#,
            r#"<sheetData>"#,
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>H1</t></is></c><c r="B1" t="inlineStr"><is><t>H2</t></is></c><c r="C1" t="inlineStr"><is><t>H3</t></is></c><c r="D1" t="inlineStr"><is><t>H4</t></is></c></row>"#,
            r#"<row r="2"><c r="A2"><v>1</v></c><c r="B2"><v>2</v></c><c r="C2"><v>3</v></c><c r="D2"><v>4</v></c></row>"#,
            r#"<row r="3"><c r="A3"><v>5</v></c><c r="B3"><v>6</v></c><c r="C3"><v>7</v></c><c r="D3"><v>8</v></c></row>"#,
            r#"<row r="4"><c r="A4"><v>9</v></c><c r="B4"><v>10</v></c><c r="C4"><v>11</v></c><c r="D4"><v>12</v></c></row>"#,
            r#"<row r="5"><c r="A5"><v>13</v></c><c r="B5"><v>14</v></c><c r="C5"><v>15</v></c><c r="D5"><v>16</v></c></row>"#,
            r#"<row r="6"><c r="A6"><v>17</v></c><c r="B6"><v>18</v></c><c r="C6"><v>19</v></c><c r="D6"><v>20</v></c></row>"#,
            r#"</sheetData>"#,
            r#"<mergeCells count="4"><mergeCell ref="A1:C1"/><mergeCell ref="A2:B4"/><mergeCell ref="C3:D3"/><mergeCell ref="D5:D6"/></mergeCells>"#,
            r#"<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>"#,
            r#"</worksheet>"#,
        );
        write_test_xlsx(&path, &[("Sheet1", sheet_xml)], &[]);

        let read_sheet_xml = |p: &Path| -> String {
            let mut z = zip::ZipArchive::new(std::fs::File::open(p).unwrap()).unwrap();
            read_zip_entry_utf8(&mut z, "xl/worksheets/sheet1.xml").unwrap()
        };

        // 1. InsertRow at 0-based index 2 (1-based row 3):
        //    A1:C1 unchanged; A2:B4 expands -> A2:B5; C3:D3 shifts -> C4:D4; D5:D6 shifts -> D6:D7;
        //    dimension A1:D6 -> A1:D7.
        apply_table_structural_edits(
            &path,
            Some("Sheet1"),
            &[TableStructuralEdit::InsertRow {
                at_row: 2,
                values: vec!["99".into(), "98".into(), "97".into(), "96".into()],
            }],
        )
        .unwrap();
        let xml1 = read_sheet_xml(&path);
        assert!(xml1.contains(r#"<dimension ref="A1:D7"/>"#), "xml1={xml1}");
        assert!(
            xml1.contains(
                r#"<mergeCells count="4"><mergeCell ref="A1:C1"/><mergeCell ref="A2:B5"/><mergeCell ref="C4:D4"/><mergeCell ref="D6:D7"/></mergeCells>"#
            ),
            "xml1={xml1}"
        );
        assert!(xml1.contains(r#"<pageMargins left="0.7""#));

        // 2. DeleteRow at 0-based index 3 (1-based row 4):
        //    A1:C1 unchanged; A2:B5 shrinks -> A2:B4; C4:D4 (zero rows!) dropped; D6:D7 shifts -> D5:D6;
        //    dimension A1:D7 -> A1:D6.
        apply_table_structural_edits(
            &path,
            Some("Sheet1"),
            &[TableStructuralEdit::DeleteRow { row: 3 }],
        )
        .unwrap();
        let xml2 = read_sheet_xml(&path);
        assert!(xml2.contains(r#"<dimension ref="A1:D6"/>"#), "xml2={xml2}");
        assert!(
            xml2.contains(
                r#"<mergeCells count="3"><mergeCell ref="A1:C1"/><mergeCell ref="A2:B4"/><mergeCell ref="D5:D6"/></mergeCells>"#
            ),
            "xml2={xml2}"
        );

        // 3. DeleteRow at 0-based index 5 (1-based row 6):
        //    D5:D6 collapses to single cell D5:D5 -> dropped! dimension A1:D6 -> A1:D5.
        apply_table_structural_edits(
            &path,
            Some("Sheet1"),
            &[TableStructuralEdit::DeleteRow { row: 5 }],
        )
        .unwrap();
        let xml3 = read_sheet_xml(&path);
        assert!(xml3.contains(r#"<dimension ref="A1:D5"/>"#), "xml3={xml3}");
        assert!(
            xml3.contains(
                r#"<mergeCells count="2"><mergeCell ref="A1:C1"/><mergeCell ref="A2:B4"/></mergeCells>"#
            ),
            "xml3={xml3}"
        );

        // 4. InsertCol at 0-based index 1 (1-based col 2 = B):
        //    A1:C1 spans B -> expands to A1:D1; A2:B4 spans B -> expands to A2:C4; dimension -> A1:E5.
        apply_table_structural_edits(
            &path,
            Some("Sheet1"),
            &[TableStructuralEdit::InsertCol {
                at_col: 1,
                header: "Ins".into(),
                values: vec!["x".into()],
            }],
        )
        .unwrap();
        let xml4 = read_sheet_xml(&path);
        assert!(xml4.contains(r#"<dimension ref="A1:E5"/>"#), "xml4={xml4}");
        assert!(
            xml4.contains(
                r#"<mergeCells count="2"><mergeCell ref="A1:D1"/><mergeCell ref="A2:C4"/></mergeCells>"#
            ),
            "xml4={xml4}"
        );

        // 5. InsertCol at 0-based index 0 (before A): both shift right -> B1:E1, B2:D4; dimension -> A1:F5.
        apply_table_structural_edits(
            &path,
            Some("Sheet1"),
            &[TableStructuralEdit::InsertCol {
                at_col: 0,
                header: "Lead".into(),
                values: vec![],
            }],
        )
        .unwrap();
        let xml5 = read_sheet_xml(&path);
        assert!(xml5.contains(r#"<dimension ref="A1:F5"/>"#), "xml5={xml5}");
        assert!(
            xml5.contains(
                r#"<mergeCells count="2"><mergeCell ref="B1:E1"/><mergeCell ref="B2:D4"/></mergeCells>"#
            ),
            "xml5={xml5}"
        );

        // 6. DeleteCol at 0-based index 1 (col B): B1:E1 shrinks -> B1:D1; B2:D4 shrinks -> B2:C4; dimension -> A1:E5.
        apply_table_structural_edits(
            &path,
            Some("Sheet1"),
            &[TableStructuralEdit::DeleteCol { col: 1 }],
        )
        .unwrap();
        let xml6 = read_sheet_xml(&path);
        assert!(xml6.contains(r#"<dimension ref="A1:E5"/>"#), "xml6={xml6}");
        assert!(
            xml6.contains(
                r#"<mergeCells count="2"><mergeCell ref="B1:D1"/><mergeCell ref="B2:C4"/></mergeCells>"#
            ),
            "xml6={xml6}"
        );

        // 7. When all merges collapse to single cell / zero cols, `<mergeCells>` is omitted entirely.
        let collapse_path = tmp.join("collapse.xlsx");
        let collapse_xml = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
            r#"<dimension ref="A1:C2"/>"#,
            r#"<sheetData>"#,
            r#"<row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>2</v></c><c r="C1"><v>3</v></c></row>"#,
            r#"<row r="2"><c r="A2"><v>4</v></c><c r="B2"><v>5</v></c><c r="C2"><v>6</v></c></row>"#,
            r#"</sheetData>"#,
            r#"<mergeCells count="1"><mergeCell ref="B1:C1"/></mergeCells>"#,
            r#"</worksheet>"#,
        );
        write_test_xlsx(&collapse_path, &[("Sheet1", collapse_xml)], &[]);
        apply_table_structural_edits(
            &collapse_path,
            Some("Sheet1"),
            &[TableStructuralEdit::DeleteCol { col: 1 }],
        )
        .unwrap();
        let collapsed_xml = read_sheet_xml(&collapse_path);
        assert!(
            collapsed_xml.contains(r#"<dimension ref="A1:B2"/>"#),
            "collapsed_xml={collapsed_xml}"
        );
        assert!(
            !collapsed_xml.contains("mergeCells"),
            "empty <mergeCells> must be omitted, got: {collapsed_xml}"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn computes_numeric_column_summaries_with_currency_and_thousands_commas() {
        let l = load(
            "name,amount,cost,note\n\
             Alice,\"$1,200.50\",¥100,ok\n\
             Bob,\"-$200.50\",€50.50,\n\
             Carol,500,N/A,done\n",
        );
        let r = load(
            "name,amount,cost,note\n\
             Alice,\"$1,500.00\",¥120,ok\n\
             Bob,300,€80.50,updated\n\
             Carol,,200,done\n",
        );
        let res = compare_tables(&l, &r, &TableCompareOptions::default());
        assert_eq!(res.column_summaries.len(), 4);

        // Col 0: text only
        let s0 = &res.column_summaries[0];
        assert_eq!(s0.col_index, 0);
        assert_eq!(s0.name, "name");
        assert_eq!(s0.left_non_empty, 3);
        assert_eq!(s0.right_non_empty, 3);
        assert_eq!(s0.left_numeric_count, 0);
        assert_eq!(s0.right_numeric_count, 0);
        assert_eq!(s0.left_sum, None);
        assert_eq!(s0.right_sum, None);
        assert_eq!(s0.sum_delta, None);

        // Col 1: amount -> left = [1200.5, -200.5, 500] (sum=1500, avg=500, min=-200.5, max=1200.5)
        //                   right = [1500, 300] (non_empty=2, sum=1800, avg=900, min=300, max=1500)
        let s1 = &res.column_summaries[1];
        assert_eq!(s1.left_non_empty, 3);
        assert_eq!(s1.right_non_empty, 2);
        assert_eq!(s1.left_numeric_count, 3);
        assert_eq!(s1.right_numeric_count, 2);
        assert_eq!(s1.left_sum, Some(1500.0));
        assert_eq!(s1.right_sum, Some(1800.0));
        assert_eq!(s1.sum_delta, Some(300.0));
        assert_eq!(s1.left_avg, Some(500.0));
        assert_eq!(s1.right_avg, Some(900.0));
        assert_eq!(s1.left_min, Some(-200.5));
        assert_eq!(s1.right_min, Some(300.0));
        assert_eq!(s1.left_max, Some(1200.5));
        assert_eq!(s1.right_max, Some(1500.0));

        // Col 2: cost -> left has "N/A" (non_empty=3, numeric=2, sum=150.5); right has 3 nums (sum=400.5)
        let s2 = &res.column_summaries[2];
        assert_eq!(s2.left_non_empty, 3);
        assert_eq!(s2.left_numeric_count, 2);
        assert_eq!(s2.left_sum, Some(150.5));
        assert_eq!(s2.right_numeric_count, 3);
        assert_eq!(s2.right_sum, Some(400.5));
        assert_eq!(s2.sum_delta, Some(250.0));

        // Verify camelCase JSON serialization of columnSummaries
        let json = serde_json::to_string(&res).unwrap();
        assert!(json.contains("\"columnSummaries\""));
        assert!(json.contains("\"sumDelta\""));
        assert!(json.contains("\"leftNumericCount\""));
    }

    #[test]
    fn normalizes_dates_and_currency_cells_during_comparison() {
        let l = load(
            "id,date,amount,rate\n\
             1,2026/1/2,\"$1,200.50\",12.5%\n\
             2,2026.01.02,\"￥850.00\",-5%\n\
             3,2026-03-15,\"€3,400.00\",100%\n\
             4,2026-05-01,\"£99.95\",0%\n",
        );
        let r = load(
            "id,date,amount,rate\n\
             1,2026-01-02,1200.5,12.50\n\
             2,01/02/2026,\"¥850\",-5.0\n\
             3,03/15/2026,\"3,400\",100\n\
             4,2026-05-02,\"£100.00\",0.5%\n",
        );

        // Without normalization, all 4 rows differ
        let raw_cmp = compare_tables(
            &l,
            &r,
            &TableCompareOptions {
                key_columns: vec![0],
                ..Default::default()
            },
        );
        assert_eq!(raw_cmp.stats.same_rows, 0);
        assert_eq!(raw_cmp.stats.diff_rows, 4);

        // With normalize_dates + normalize_currency, rows 1..3 match and row 4 still reports real diffs
        let norm_cmp = compare_tables(
            &l,
            &r,
            &TableCompareOptions {
                key_columns: vec![0],
                normalize_dates: true,
                normalize_currency: true,
                ..Default::default()
            },
        );
        assert_eq!(norm_cmp.stats.same_rows, 3);
        assert_eq!(norm_cmp.stats.diff_rows, 1);
        assert_eq!(norm_cmp.rows[3].status, TableRowStatus::Diff);
        assert!(!norm_cmp.rows[3].cells[1].equal);
        assert!(!norm_cmp.rows[3].cells[2].equal);
        assert!(!norm_cmp.rows[3].cells[3].equal);

        // Keyless alignment also aligns cleanly with normalization enabled
        let keyless_norm = compare_tables(
            &l,
            &r,
            &TableCompareOptions {
                normalize_dates: true,
                normalize_currency: true,
                ..Default::default()
            },
        );
        assert_eq!(keyless_norm.stats.same_rows, 3);
        assert_eq!(keyless_norm.stats.diff_rows, 1);
    }

    #[test]
    fn multi_column_priority_sort_specs_order_rows_and_align_diffs() {
        let l = load(
            "dept,salary,name\n\
             Sales,20,Bob\n\
             Eng,100,Alice\n\
             Sales,100,Dan\n\
             Eng,5,Carol\n",
        );
        let r = load(
            "dept,salary,name\n\
             Eng,5,Carol\n\
             Sales,100,Dan\n\
             Sales,20,Bob\n\
             Eng,100,Alice\n",
        );

        let opts = TableCompareOptions {
            sort_specs: vec![
                TableSortSpec {
                    col_index: 0,
                    descending: false, // dept ASC: Eng before Sales
                },
                TableSortSpec {
                    col_index: 1,
                    descending: true, // numeric salary DESC: 100 before 5, 100 before 20
                },
            ],
            ..Default::default()
        };

        let cmp = compare_tables(&l, &r, &opts);
        assert_eq!(cmp.stats.same_rows, 4);
        assert_eq!(cmp.stats.diff_rows, 0);

        let ordered_names: Vec<&str> = cmp
            .rows
            .iter()
            .map(|row| row.cells[2].left.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(ordered_names, vec!["Alice", "Carol", "Dan", "Bob"]);

        // Keyed mode with sort_specs also places rows in priority order including right-only rows
        let r2 = load(
            "dept,salary,name\n\
             Eng,5,Carol\n\
             Sales,100,Dan\n\
             Sales,20,Bob\n\
             Eng,100,Alice\n\
             Eng,250,Eve\n",
        );
        let keyed_cmp = compare_tables(
            &l,
            &r2,
            &TableCompareOptions {
                key_columns: vec![2],
                sort_specs: opts.sort_specs,
                ..Default::default()
            },
        );
        let keyed_names: Vec<&str> = keyed_cmp
            .rows
            .iter()
            .map(|row| {
                row.cells[2]
                    .left
                    .as_deref()
                    .or(row.cells[2].right.as_deref())
                    .unwrap_or("")
            })
            .collect();
        assert_eq!(keyed_names, vec!["Eve", "Alice", "Carol", "Dan", "Bob"]);
        assert_eq!(keyed_cmp.stats.same_rows, 4);
        assert_eq!(keyed_cmp.stats.right_only_rows, 1);
    }
}
