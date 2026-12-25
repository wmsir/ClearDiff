use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read as _;
use std::path::Path;

use calamine::{open_workbook_auto, Data, Reader};
use cleardiff_core::{
    decode_bytes, validate_path, write_text_file, CoreError, CoreResult, LineEnding,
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

/// A single edited cell to write back into a CSV/TSV file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCellEdit {
    /// 1-based data row number (same numbering as `leftRowNo` / `rightRowNo`).
    pub row_no: usize,
    /// 0-based source column index in that file (`leftIndex` / `rightIndex`).
    pub column: usize,
    pub value: String,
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

fn cell_data_to_string(cell: &Data) -> String {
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
        return load_json_table(text);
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

fn read_table_file_bounded(path: &Path, label: &str) -> CoreResult<Vec<u8>> {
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
fn verify_zip_spreadsheet_budget(path: &Path) -> CoreResult<()> {
    use std::io::Read as _;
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

pub fn load_table_file(
    path: &Path,
    sheet_opt: Option<&str>,
    delimiter: Option<&str>,
    has_header: bool,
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

    if matches!(ext.as_str(), "xlsx" | "xls" | "xlsm" | "xlsb" | "ods") {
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

        let range = wb
            .worksheet_range(&target_sheet)
            .map_err(|e| CoreError::ParseError(format!("读取工作表 {target_sheet} 失败: {e}")))?;

        let row_limit = MAX_TABLE_ROWS + usize::from(has_header);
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

        let all_rows: Vec<Vec<String>> = range
            .rows()
            .map(|r| r.iter().map(cell_data_to_string).collect())
            .collect();

        if all_rows.is_empty() {
            return Ok(LoadedTable {
                headers: Vec::new(),
                rows: Vec::new(),
                sheets,
                active_sheet: Some(target_sheet),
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

        return Ok(LoadedTable {
            headers,
            rows,
            sheets,
            active_sheet: Some(target_sheet),
        });
    }

    let raw = read_table_file_bounded(path, "对比")?;
    let (text, _, _, _) = decode_bytes(&raw, None);
    load_table_from_text(&text, ext == "json", delimiter, has_header)
}

fn parse_flexible_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let first_b = t.as_bytes()[0];
    let maybe_num = first_b.is_ascii_digit()
        || matches!(first_b, b'+' | b'-' | b'.' | b'$' | 0xC2 | 0xE2);
    if !maybe_num {
        return None;
    }
    if let Ok(v) = t.parse::<f64>() {
        return v.is_finite().then_some(v);
    }
    // Strip common currency prefixes, thousands commas, and trailing `%` using a stack buffer.
    let stripped = t
        .trim_start_matches(['$', '¥', '€', '£', '₹'])
        .trim_end_matches('%')
        .trim();
    if stripped.is_empty() || stripped.len() > 64 || !stripped.is_ascii() {
        return None;
    }
    let mut stack_buf = [0u8; 64];
    let mut len = 0usize;
    for &b in stripped.as_bytes() {
        if b == b',' || b == b'_' {
            continue;
        }
        stack_buf[len] = b;
        len += 1;
    }
    std::str::from_utf8(&stack_buf[..len])
        .ok()
        .and_then(|compact| compact.parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

fn parse_canonical_date(s: &str) -> Option<(i32, u32, u32)> {
    let t = s.trim();
    if t.len() < 8 || !t.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    let date_part = t.split(['T', ' ']).next().unwrap_or(t);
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
    let p0 = s0.parse::<i32>().ok()?;
    let p1 = s1.parse::<u32>().ok()?;
    let p2 = s2.parse::<u32>().ok()?;
    if s0.len() == 4 && (1..=12).contains(&p1) && (1..=31).contains(&p2) {
        return Some((p0, p1, p2));
    }
    // MM/DD/YYYY
    if s2.len() == 4 && (1..=12).contains(&p0) && (1..=31).contains(&p1) {
        return Some((p2 as i32, p0 as u32, p1));
    }
    None
}

fn build_column_rule_lut(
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

fn cells_equal_with_rule(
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
            if let Some(t) = tol {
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

fn make_row_key(row: &[String], key_cols: &[Option<usize>], opts: &TableCompareOptions) -> String {
    key_cols
        .iter()
        .map(|idx| {
            let raw = idx
                .and_then(|i| row.get(i))
                .map(String::as_str)
                .unwrap_or("");
            let trimmed = if opts.ignore_whitespace {
                raw.trim()
            } else {
                raw
            };
            if opts.ignore_case {
                trimmed.to_lowercase()
            } else {
                trimmed.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\u{1F}")
}

fn table_width(t: &LoadedTable) -> usize {
    t.headers
        .len()
        .max(t.rows.iter().map(Vec::len).max().unwrap_or(0))
}

fn header_norm(h: &str) -> String {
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
        let trimmed = if opts.ignore_whitespace {
            raw.trim()
        } else {
            raw
        };
        if opts.ignore_case {
            if trimmed.is_ascii() {
                sig.push_str(&trimmed.to_ascii_lowercase());
            } else {
                sig.push_str(&trimmed.to_lowercase());
            }
        } else {
            sig.push_str(trimmed);
        }
        sig.push('\u{1F}');
    }
    sig
}

const KEYLESS_ALIGN_ROW_BUDGET: usize = 20_000;

#[allow(clippy::too_many_arguments)]
fn compare_tables_keyless_aligned(
    left: &LoadedTable,
    right: &LoadedTable,
    columns: &[TableColumnInfo],
    rule_lut: &[Option<&TableColumnRule>],
    opts: &TableCompareOptions,
    aligned: &mut Vec<TableAlignedRow>,
    stats: &mut TableCompareStats,
) {
    let total_rows = left.rows.len().saturating_add(right.rows.len());
    if total_rows > KEYLESS_ALIGN_ROW_BUDGET {
        let max_rows = left.rows.len().max(right.rows.len());
        for i in 0..max_rows {
            push_aligned_row(
                aligned,
                stats,
                columns,
                rule_lut,
                left.rows.get(i).map(|r| (i + 1, r)),
                right.rows.get(i).map(|r| (i + 1, r)),
                None,
                opts,
            );
        }
        return;
    }

    let mut intern: HashMap<String, u32> = HashMap::with_capacity(total_rows.min(4096));
    let mut next_id = 0u32;
    let mut l_ids = Vec::with_capacity(left.rows.len());
    for row in &left.rows {
        let sig = make_row_signature(row, columns, true, opts);
        let id = *intern.entry(sig).or_insert_with(|| {
            let cur = next_id;
            next_id += 1;
            cur
        });
        l_ids.push(id);
    }
    let mut r_ids = Vec::with_capacity(right.rows.len());
    for row in &right.rows {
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
                        Some((li + 1, &left.rows[li])),
                        Some((ri + 1, &right.rows[ri])),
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
                        Some((li + 1, &left.rows[li])),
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
                        Some((ri + 1, &right.rows[ri])),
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
                        Some((li + 1, &left.rows[li])),
                        Some((ri + 1, &right.rows[ri])),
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
                        Some((li + 1, &left.rows[li])),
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
                        Some((ri + 1, &right.rows[ri])),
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

    let key_infos: Vec<&TableColumnInfo> = columns.iter().filter(|c| c.is_key).collect();
    let left_keys: Vec<Option<usize>> = key_infos.iter().map(|c| c.left_index).collect();
    let right_keys: Vec<Option<usize>> = key_infos.iter().map(|c| c.right_index).collect();

    let mut aligned: Vec<TableAlignedRow> = Vec::new();
    let mut stats = TableCompareStats::default();
    let mut col_diff_counts = vec![0usize; columns.len()];

    if !key_infos.is_empty() {
        // Key-column aligned comparison (supports unsorted row matching by key columns)
        let mut left_buckets: HashMap<String, Vec<(usize, &Vec<String>)>> = HashMap::new();
        let mut right_buckets: HashMap<String, Vec<(usize, &Vec<String>)>> = HashMap::new();
        let mut key_order: Vec<String> = Vec::new();

        for (idx, row) in left.rows.iter().enumerate() {
            let k = make_row_key(row, &left_keys, opts);
            if !left_buckets.contains_key(&k) {
                key_order.push(k.clone());
            }
            left_buckets.entry(k).or_default().push((idx + 1, row));
        }
        for (idx, row) in right.rows.iter().enumerate() {
            let k = make_row_key(row, &right_keys, opts);
            if !left_buckets.contains_key(&k) && !right_buckets.contains_key(&k) {
                key_order.push(k.clone());
            }
            right_buckets.entry(k).or_default().push((idx + 1, row));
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
            left,
            right,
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
        || {
            load_table_file(
                left_path,
                opts.left_sheet.as_deref(),
                opts.delimiter.as_deref(),
                opts.has_header,
            )
        },
        || {
            load_table_file(
                right_path,
                opts.right_sheet.as_deref(),
                opts.delimiter.as_deref(),
                opts.has_header,
            )
        },
    );
    Ok(compare_tables(&left_res?, &right_res?, opts))
}

// ---------------------------------------------------------------------------
// Inline edit write-back (CSV / TSV)
// ---------------------------------------------------------------------------

/// Returns true when `path` is a delimited text table that can be edited and saved in place.
pub fn is_table_editable(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    !matches!(
        ext.as_str(),
        "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" | "json"
    )
}

/// Applies cell edits to a CSV/TSV file in place, preserving delimiter, encoding, BOM, line ending
/// and the presence/absence of a trailing newline. Returns the number of cells actually changed.
pub fn save_table_cell_edits(
    path: &Path,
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
            "仅支持将编辑保存回 CSV / TSV 文本表格 (Only CSV/TSV files can be saved)".into(),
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
}
