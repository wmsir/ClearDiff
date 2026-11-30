use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use calamine::{open_workbook_auto, Data, Reader};
use cleardiff_core::{decode_bytes, validate_path, CoreError, CoreResult};
use serde::{Deserialize, Serialize};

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
        }
    }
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

fn detect_delimiter(sample: &str, explicit: Option<&str>) -> u8 {
    if let Some(d) = explicit {
        return match d {
            "\\t" | "tab" | "\t" => b'\t',
            ";" => b';',
            "|" => b'|',
            "," => b',',
            other => other.as_bytes().first().copied().unwrap_or(b','),
        };
    }
    let first_line = sample.lines().next().unwrap_or("");
    let tabs = first_line.matches('\t').count();
    let semis = first_line.matches(';').count();
    let commas = first_line.matches(',').count();
    if tabs > commas && tabs >= semis {
        b'\t'
    } else if semis > commas {
        b';'
    } else {
        b','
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
    let delim = detect_delimiter(text, delimiter);
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delim)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());

    let mut all_rows: Vec<Vec<String>> = Vec::new();
    for rec in rdr.records() {
        let rec = rec.map_err(|e| CoreError::ParseError(format!("CSV 解析失败: {e}")))?;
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
        let h = all_rows.remove(0);
        (h, all_rows)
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
    let val: serde_json::Value =
        serde_json::from_str(text).map_err(|e| CoreError::ParseError(format!("JSON 解析失败: {e}")))?;
    let Some(arr) = val.as_array() else {
        return Err(CoreError::ParseError("JSON 表格数据必须是数组格式 [...]".into()));
    };
    let mut header_order: Vec<String> = Vec::new();
    for item in arr {
        if let Some(obj) = item.as_object() {
            for k in obj.keys() {
                if !header_order.contains(k) {
                    header_order.push(k.clone());
                }
            }
        }
    }
    let mut rows = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(obj) = item.as_object() {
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
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if matches!(ext.as_str(), "xlsx" | "xls" | "xlsm" | "xlsb" | "ods") {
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

        let mut all_rows: Vec<Vec<String>> = range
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
            let h = all_rows.remove(0);
            (h, all_rows)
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

    let raw = std::fs::read(path)?;
    let (text, _, _, _) = decode_bytes(&raw, None);
    load_table_from_text(&text, ext == "json", delimiter, has_header)
}

fn cells_equal(a: &str, b: &str, opts: &TableCompareOptions) -> bool {
    let mut sa = if opts.ignore_whitespace { a.trim() } else { a }.to_string();
    let mut sb = if opts.ignore_whitespace { b.trim() } else { b }.to_string();

    if let Some(tol) = opts.numeric_tolerance {
        if let (Ok(fa), Ok(fb)) = (sa.trim().parse::<f64>(), sb.trim().parse::<f64>()) {
            if (fa - fb).abs() <= tol {
                return true;
            }
        }
    }
    if opts.ignore_case {
        sa = sa.to_lowercase();
        sb = sb.to_lowercase();
    }
    sa == sb
}

fn make_row_key(row: &[String], key_cols: &[usize], opts: &TableCompareOptions) -> String {
    key_cols
        .iter()
        .map(|&idx| {
            let raw = row.get(idx).map(String::as_str).unwrap_or("");
            let trimmed = if opts.ignore_whitespace { raw.trim() } else { raw };
            if opts.ignore_case {
                trimmed.to_lowercase()
            } else {
                trimmed.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\u{1F}")
}

pub fn compare_tables(
    left: &LoadedTable,
    right: &LoadedTable,
    opts: &TableCompareOptions,
) -> TableCompareResult {
    let col_count = left
        .headers
        .len()
        .max(right.headers.len())
        .max(left.rows.iter().map(Vec::len).max().unwrap_or(0))
        .max(right.rows.iter().map(Vec::len).max().unwrap_or(0));

    let mut headers = Vec::with_capacity(col_count);
    for c in 0..col_count {
        let name = left
            .headers
            .get(c)
            .filter(|s| !s.is_empty())
            .or_else(|| right.headers.get(c).filter(|s| !s.is_empty()))
            .cloned()
            .unwrap_or_else(|| format!("Col {}", c + 1));
        headers.push(name);
    }

    let mut aligned: Vec<TableAlignedRow> = Vec::new();
    let mut stats = TableCompareStats::default();

    if !opts.key_columns.is_empty() {
        // Key-column aligned comparison (supports unsorted matching like Beyond Compare Data Compare!)
        let mut left_buckets: BTreeMap<String, Vec<(usize, &Vec<String>)>> = BTreeMap::new();
        let mut right_buckets: HashMap<String, Vec<(usize, &Vec<String>)>> = HashMap::new();
        let mut key_order: Vec<String> = Vec::new();

        for (idx, row) in left.rows.iter().enumerate() {
            let k = make_row_key(row, &opts.key_columns, opts);
            if !left_buckets.contains_key(&k) {
                key_order.push(k.clone());
            }
            left_buckets.entry(k).or_default().push((idx + 1, row));
        }
        for (idx, row) in right.rows.iter().enumerate() {
            let k = make_row_key(row, &opts.key_columns, opts);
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
                let l_item = l_list.get(p).copied();
                let r_item = r_list.get(p).copied();
                push_aligned_row(
                    &mut aligned,
                    &mut stats,
                    col_count,
                    l_item,
                    r_item,
                    Some(display_key.clone()),
                    opts,
                );
            }
        }
    } else {
        // Positional row-by-row comparison
        let max_rows = left.rows.len().max(right.rows.len());
        for i in 0..max_rows {
            let l_item = left.rows.get(i).map(|r| (i + 1, r));
            let r_item = right.rows.get(i).map(|r| (i + 1, r));
            push_aligned_row(&mut aligned, &mut stats, col_count, l_item, r_item, None, opts);
        }
    }

    stats.total_rows = aligned.len();

    TableCompareResult {
        headers,
        left_sheets: left.sheets.clone(),
        right_sheets: right.sheets.clone(),
        active_left_sheet: left.active_sheet.clone(),
        active_right_sheet: right.active_sheet.clone(),
        rows: aligned,
        stats,
    }
}

fn push_aligned_row(
    out: &mut Vec<TableAlignedRow>,
    stats: &mut TableCompareStats,
    col_count: usize,
    left: Option<(usize, &Vec<String>)>,
    right: Option<(usize, &Vec<String>)>,
    key_label: Option<String>,
    opts: &TableCompareOptions,
) {
    let mut cells = Vec::with_capacity(col_count);
    let mut row_diff_cells = 0usize;

    let status = match (left, right) {
        (Some((_, lr)), Some((_, rr))) => {
            for c in 0..col_count {
                let lv = lr.get(c).cloned().unwrap_or_default();
                let rv = rr.get(c).cloned().unwrap_or_default();
                let eq = cells_equal(&lv, &rv, opts);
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
            for c in 0..col_count {
                cells.push(TableCellDiff {
                    left: Some(lr.get(c).cloned().unwrap_or_default()),
                    right: None,
                    equal: false,
                });
            }
            stats.left_only_rows += 1;
            TableRowStatus::LeftOnly
        }
        (None, Some((_, rr))) => {
            for c in 0..col_count {
                cells.push(TableCellDiff {
                    left: None,
                    right: Some(rr.get(c).cloned().unwrap_or_default()),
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
    let left = load_table_file(
        left_path,
        opts.left_sheet.as_deref(),
        opts.delimiter.as_deref(),
        opts.has_header,
    )?;
    let right = load_table_file(
        right_path,
        opts.right_sheet.as_deref(),
        opts.delimiter.as_deref(),
        opts.has_header,
    )?;
    Ok(compare_tables(&left, &right, opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_rows_by_key_and_numeric_tolerance() {
        let left_csv = "id,name,price\n1,Apple,10.00\n2,Banana,5.50\n3,Cherry,12.00\n";
        let right_csv = "id,name,price\n2,Banana,5.504\n1,Apple,10.99\n4,Date,8.00\n";

        let l = load_table_from_text(left_csv, false, Some(","), true).unwrap();
        let r = load_table_from_text(right_csv, false, Some(","), true).unwrap();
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
}
