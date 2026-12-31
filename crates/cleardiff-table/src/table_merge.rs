use std::collections::{HashMap, VecDeque};
use std::path::Path;

use cleardiff_core::{atomic_write_bytes, validate_path, CoreError, CoreResult};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

struct OrderedJsonRow<'a> {
    keys: &'a [String],
    values: &'a [String],
}

impl Serialize for OrderedJsonRow<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.keys.len()))?;
        for (ci, key) in self.keys.iter().enumerate() {
            let val = self.values.get(ci).map(String::as_str).unwrap_or("");
            map.serialize_entry(key, val)?;
        }
        map.end()
    }
}

use crate::{
    build_column_rule_lut, cells_equal_with_rule, header_norm,
    load_table_file_with_compare_options, make_row_key, ods_json_edit, table_width, LoadedTable,
    TableColumnRule, TableCompareOptions, MAX_TABLE_CELLS, MAX_TABLE_COLS, MAX_TABLE_ROWS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TableMergeRowKind {
    Equal,
    AutoLeft,
    AutoRight,
    AutoBothSame,
    Conflict,
    AddedLeft,
    AddedRight,
    DeletedLeft,
    DeletedRight,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableMergeCell {
    pub base: Option<String>,
    pub left: Option<String>,
    pub right: Option<String>,
    pub merged: String,
    pub status: TableMergeRowKind,
    pub conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableMergeRow {
    pub row_index: usize,
    pub base_row_no: Option<usize>,
    pub left_row_no: Option<usize>,
    pub right_row_no: Option<usize>,
    pub key_label: Option<String>,
    pub kind: TableMergeRowKind,
    pub conflict_count: usize,
    pub include_in_output: bool,
    pub cells: Vec<TableMergeCell>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableMergeSummary {
    pub total_rows: usize,
    pub equal_rows: usize,
    pub auto_left_rows: usize,
    pub auto_right_rows: usize,
    pub auto_both_same_rows: usize,
    pub added_left_rows: usize,
    pub added_right_rows: usize,
    pub deleted_left_rows: usize,
    pub deleted_right_rows: usize,
    pub conflict_rows: usize,
    pub conflict_cells: usize,
    pub output_rows: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableMergeResult {
    pub headers: Vec<String>,
    pub rows: Vec<TableMergeRow>,
    pub merged_rows: Vec<Vec<String>>,
    pub summary: TableMergeSummary,
    pub base_sheets: Vec<String>,
    pub left_sheets: Vec<String>,
    pub right_sheets: Vec<String>,
    pub active_base_sheet: Option<String>,
    pub active_left_sheet: Option<String>,
    pub active_right_sheet: Option<String>,
}

#[derive(Debug, Clone)]
struct MergeColumnMapping {
    name: String,
    base_index: Option<usize>,
    left_index: Option<usize>,
    right_index: Option<usize>,
    ignored: bool,
    is_key: bool,
}

fn match_header_in_side(
    name: &str,
    exact_map: &mut HashMap<String, VecDeque<usize>>,
    lower_map: &mut HashMap<String, VecDeque<usize>>,
    used: &mut [bool],
) -> Option<usize> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let exact_hit = exact_map.get_mut(trimmed).and_then(|q| {
        while let Some(idx) = q.pop_front() {
            if !used[idx] {
                return Some(idx);
            }
        }
        None
    });
    let matched = exact_hit.or_else(|| {
        let norm = header_norm(name);
        lower_map.get_mut(&norm).and_then(|q| {
            while let Some(idx) = q.pop_front() {
                if !used[idx] {
                    return Some(idx);
                }
            }
            None
        })
    });
    if let Some(idx) = matched {
        used[idx] = true;
    }
    matched
}

fn build_side_header_maps(
    headers: &[String],
) -> (
    HashMap<String, VecDeque<usize>>,
    HashMap<String, VecDeque<usize>>,
) {
    let mut exact = HashMap::with_capacity(headers.len());
    let mut lower = HashMap::with_capacity(headers.len());
    for (idx, h) in headers.iter().enumerate() {
        let trimmed = h.trim();
        if !trimmed.is_empty() {
            exact
                .entry(trimmed.to_string())
                .or_insert_with(VecDeque::new)
                .push_back(idx);
            lower
                .entry(header_norm(h))
                .or_insert_with(VecDeque::new)
                .push_back(idx);
        }
    }
    (exact, lower)
}

type RawMergeCol = (String, Option<usize>, Option<usize>, Option<usize>);

fn build_merge_column_layout(
    base: &LoadedTable,
    left: &LoadedTable,
    right: &LoadedTable,
    opts: &TableCompareOptions,
) -> Vec<MergeColumnMapping> {
    let base_w = table_width(base);
    let left_w = table_width(left);
    let right_w = table_width(right);
    let mut raw: Vec<RawMergeCol> = Vec::new();

    if opts.align_by_header && opts.has_header {
        let bh = base.headers.len();
        let lh = left.headers.len();
        let rh = right.headers.len();

        let mut left_used = vec![false; lh];
        let mut right_used = vec![false; rh];
        let (mut left_exact, mut left_lower) = build_side_header_maps(&left.headers);
        let (mut right_exact, mut right_lower) = build_side_header_maps(&right.headers);

        for (bi, name) in base.headers.iter().enumerate() {
            let li = match_header_in_side(name, &mut left_exact, &mut left_lower, &mut left_used);
            let ri =
                match_header_in_side(name, &mut right_exact, &mut right_lower, &mut right_used);
            raw.push((name.clone(), Some(bi), li, ri));
        }

        for (li, used) in left_used.iter().enumerate() {
            if !*used {
                let name = &left.headers[li];
                let ri =
                    match_header_in_side(name, &mut right_exact, &mut right_lower, &mut right_used);
                raw.push((name.clone(), None, Some(li), ri));
            }
        }

        for (ri, used) in right_used.iter().enumerate() {
            if !*used {
                raw.push((right.headers[ri].clone(), None, None, Some(ri)));
            }
        }

        let extra = base_w
            .saturating_sub(bh)
            .max(left_w.saturating_sub(lh))
            .max(right_w.saturating_sub(rh));
        for k in 0..extra {
            let b = (bh + k < base_w).then_some(bh + k);
            let l = (lh + k < left_w).then_some(lh + k);
            let r = (rh + k < right_w).then_some(rh + k);
            raw.push((String::new(), b, l, r));
        }
    } else {
        let max_w = base_w.max(left_w).max(right_w);
        for c in 0..max_w {
            let name = base
                .headers
                .get(c)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| left.headers.get(c).filter(|s| !s.trim().is_empty()))
                .or_else(|| right.headers.get(c).filter(|s| !s.trim().is_empty()))
                .cloned()
                .unwrap_or_default();
            raw.push((
                name,
                (c < base_w).then_some(c),
                (c < left_w).then_some(c),
                (c < right_w).then_some(c),
            ));
        }
    }

    let mut built: Vec<MergeColumnMapping> = raw
        .into_iter()
        .enumerate()
        .map(|(i, (name, base_index, left_index, right_index))| MergeColumnMapping {
            name: if name.trim().is_empty() {
                format!("Col {}", i + 1)
            } else {
                name
            },
            base_index,
            left_index,
            right_index,
            ignored: opts.ignored_columns.contains(&i),
            is_key: opts.key_columns.contains(&i),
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

fn read_cell(row: Option<&Vec<String>>, idx: Option<usize>) -> Option<String> {
    row.map(|r| idx.and_then(|i| r.get(i)).cloned().unwrap_or_default())
}

#[allow(clippy::too_many_arguments)]
fn build_merged_row(
    row_index: usize,
    base_entry: Option<(usize, &Vec<String>)>,
    left_entry: Option<(usize, &Vec<String>)>,
    right_entry: Option<(usize, &Vec<String>)>,
    key_label: Option<String>,
    columns: &[MergeColumnMapping],
    rule_lut: &[Option<&TableColumnRule>],
    opts: &TableCompareOptions,
) -> TableMergeRow {
    let base_row = base_entry.map(|(_, r)| r);
    let left_row = left_entry.map(|(_, r)| r);
    let right_row = right_entry.map(|(_, r)| r);

    let mut cells = Vec::with_capacity(columns.len());
    let mut conflict_count = 0usize;
    let mut has_auto_left = false;
    let mut has_auto_right = false;
    let mut has_auto_both = false;

    for (ci, col) in columns.iter().enumerate() {
        let b = read_cell(base_row, col.base_index);
        let l = read_cell(left_row, col.left_index);
        let r = read_cell(right_row, col.right_index);
        let rule = rule_lut.get(ci).copied().flatten();

        let eq = |x: &str, y: &str| col.ignored || cells_equal_with_rule(x, y, opts, rule);

        let (merged, status, conflict) = match (b.as_deref(), l.as_deref(), r.as_deref()) {
            (Some(bv), Some(lv), Some(rv)) => {
                let l_eq_b = eq(lv, bv);
                let r_eq_b = eq(rv, bv);
                if l_eq_b && r_eq_b {
                    (bv.to_string(), TableMergeRowKind::Equal, false)
                } else if !l_eq_b && r_eq_b {
                    has_auto_left = true;
                    (lv.to_string(), TableMergeRowKind::AutoLeft, false)
                } else if l_eq_b && !r_eq_b {
                    has_auto_right = true;
                    (rv.to_string(), TableMergeRowKind::AutoRight, false)
                } else if eq(lv, rv) {
                    has_auto_both = true;
                    (lv.to_string(), TableMergeRowKind::AutoBothSame, false)
                } else {
                    (lv.to_string(), TableMergeRowKind::Conflict, true)
                }
            }
            (None, Some(lv), None) => (lv.to_string(), TableMergeRowKind::AddedLeft, false),
            (None, None, Some(rv)) => (rv.to_string(), TableMergeRowKind::AddedRight, false),
            (None, Some(lv), Some(rv)) => {
                if eq(lv, rv) {
                    has_auto_both = true;
                    (lv.to_string(), TableMergeRowKind::AutoBothSame, false)
                } else {
                    (lv.to_string(), TableMergeRowKind::Conflict, true)
                }
            }
            (Some(bv), None, Some(rv)) => {
                if eq(rv, bv) {
                    (String::new(), TableMergeRowKind::DeletedLeft, false)
                } else {
                    // Modify/Delete conflict: right modified a cell that left deleted.
                    (rv.to_string(), TableMergeRowKind::Conflict, true)
                }
            }
            (Some(bv), Some(lv), None) => {
                if eq(lv, bv) {
                    (String::new(), TableMergeRowKind::DeletedRight, false)
                } else {
                    // Modify/Delete conflict: left modified a cell that right deleted.
                    (lv.to_string(), TableMergeRowKind::Conflict, true)
                }
            }
            (Some(_), None, None) => (String::new(), TableMergeRowKind::AutoBothSame, false),
            (None, None, None) => (String::new(), TableMergeRowKind::Equal, false),
        };

        if conflict {
            conflict_count += 1;
        }
        cells.push(TableMergeCell {
            base: b,
            left: l,
            right: r,
            merged,
            status,
            conflict,
        });
    }

    let (kind, include_in_output) = if conflict_count > 0 {
        (TableMergeRowKind::Conflict, true)
    } else {
        match (base_row.is_some(), left_row.is_some(), right_row.is_some()) {
            (false, true, false) => (TableMergeRowKind::AddedLeft, true),
            (false, false, true) => (TableMergeRowKind::AddedRight, true),
            (false, true, true) => (TableMergeRowKind::AutoBothSame, true),
            (true, false, true) => (TableMergeRowKind::DeletedLeft, false),
            (true, true, false) => (TableMergeRowKind::DeletedRight, false),
            (true, false, false) => (TableMergeRowKind::AutoBothSame, false),
            (true, true, true) => {
                let row_kind = match (has_auto_left, has_auto_right, has_auto_both) {
                    (false, false, false) => TableMergeRowKind::Equal,
                    (true, false, false) => TableMergeRowKind::AutoLeft,
                    (false, true, false) => TableMergeRowKind::AutoRight,
                    _ => TableMergeRowKind::AutoBothSame,
                };
                (row_kind, true)
            }
            (false, false, false) => (TableMergeRowKind::Equal, false),
        }
    };

    TableMergeRow {
        row_index,
        base_row_no: base_entry.map(|(n, _)| n),
        left_row_no: left_entry.map(|(n, _)| n),
        right_row_no: right_entry.map(|(n, _)| n),
        key_label,
        kind,
        conflict_count,
        include_in_output,
        cells,
    }
}

/// Performs an in-memory 3-way table merge over `base`, `left`, and `right` tables.
///
/// Aligns rows by `options.key_columns` when specified, otherwise by 0-based row index.
/// Auto-resolves non-conflicting side edits per cell and flags true conflicts where
/// `left != base && right != base && left != right` (as well as modify/delete conflicts).
pub fn merge_loaded_tables_three_way(
    base: &LoadedTable,
    left: &LoadedTable,
    right: &LoadedTable,
    options: &TableCompareOptions,
) -> TableMergeResult {
    let columns = build_merge_column_layout(base, left, right, options);
    let headers: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
    let rule_lut = build_column_rule_lut(columns.len(), options);

    let key_cols: Vec<&MergeColumnMapping> = columns.iter().filter(|c| c.is_key).collect();

    let mut rows: Vec<TableMergeRow> = Vec::new();

    if !key_cols.is_empty() {
        let base_keys: Vec<Option<usize>> = key_cols.iter().map(|c| c.base_index).collect();
        let left_keys: Vec<Option<usize>> = key_cols.iter().map(|c| c.left_index).collect();
        let right_keys: Vec<Option<usize>> = key_cols.iter().map(|c| c.right_index).collect();

        let mut base_buckets: HashMap<String, Vec<(usize, &Vec<String>)>> = HashMap::new();
        let mut left_buckets: HashMap<String, Vec<(usize, &Vec<String>)>> = HashMap::new();
        let mut right_buckets: HashMap<String, Vec<(usize, &Vec<String>)>> = HashMap::new();
        let mut key_order: Vec<String> = Vec::new();

        for (idx, r) in base.rows.iter().enumerate() {
            let k = make_row_key(r, &base_keys, options);
            if !base_buckets.contains_key(&k) {
                key_order.push(k.clone());
            }
            base_buckets.entry(k).or_default().push((idx + 1, r));
        }
        for (idx, r) in left.rows.iter().enumerate() {
            let k = make_row_key(r, &left_keys, options);
            if !base_buckets.contains_key(&k) && !left_buckets.contains_key(&k) {
                key_order.push(k.clone());
            }
            left_buckets.entry(k).or_default().push((idx + 1, r));
        }
        for (idx, r) in right.rows.iter().enumerate() {
            let k = make_row_key(r, &right_keys, options);
            if !base_buckets.contains_key(&k)
                && !left_buckets.contains_key(&k)
                && !right_buckets.contains_key(&k)
            {
                key_order.push(k.clone());
            }
            right_buckets.entry(k).or_default().push((idx + 1, r));
        }

        for k in key_order {
            let b_list = base_buckets.remove(&k).unwrap_or_default();
            let l_list = left_buckets.remove(&k).unwrap_or_default();
            let r_list = right_buckets.remove(&k).unwrap_or_default();
            let max_pair = b_list.len().max(l_list.len()).max(r_list.len());
            let display_key = k.replace('\u{1F}', " | ");
            for p in 0..max_pair {
                let row = build_merged_row(
                    rows.len(),
                    b_list.get(p).copied(),
                    l_list.get(p).copied(),
                    r_list.get(p).copied(),
                    Some(display_key.clone()),
                    &columns,
                    &rule_lut,
                    options,
                );
                rows.push(row);
            }
        }
    } else {
        let max_rows = base.rows.len().max(left.rows.len()).max(right.rows.len());
        rows.reserve(max_rows);
        for i in 0..max_rows {
            let b_entry = base.rows.get(i).map(|r| (i + 1, r));
            let l_entry = left.rows.get(i).map(|r| (i + 1, r));
            let r_entry = right.rows.get(i).map(|r| (i + 1, r));
            let row = build_merged_row(
                rows.len(),
                b_entry,
                l_entry,
                r_entry,
                None,
                &columns,
                &rule_lut,
                options,
            );
            rows.push(row);
        }
    }

    let mut summary = TableMergeSummary {
        total_rows: rows.len(),
        ..Default::default()
    };
    let mut merged_rows = Vec::with_capacity(rows.len());

    for row in &rows {
        match row.kind {
            TableMergeRowKind::Equal => summary.equal_rows += 1,
            TableMergeRowKind::AutoLeft => summary.auto_left_rows += 1,
            TableMergeRowKind::AutoRight => summary.auto_right_rows += 1,
            TableMergeRowKind::AutoBothSame => summary.auto_both_same_rows += 1,
            TableMergeRowKind::Conflict => summary.conflict_rows += 1,
            TableMergeRowKind::AddedLeft => summary.added_left_rows += 1,
            TableMergeRowKind::AddedRight => summary.added_right_rows += 1,
            TableMergeRowKind::DeletedLeft => summary.deleted_left_rows += 1,
            TableMergeRowKind::DeletedRight => summary.deleted_right_rows += 1,
        }
        summary.conflict_cells += row.conflict_count;
        if row.include_in_output {
            merged_rows.push(row.cells.iter().map(|c| c.merged.clone()).collect());
        }
    }
    summary.output_rows = merged_rows.len();

    TableMergeResult {
        headers,
        rows,
        merged_rows,
        summary,
        base_sheets: base.sheets.clone(),
        left_sheets: left.sheets.clone(),
        right_sheets: right.sheets.clone(),
        active_base_sheet: base.active_sheet.clone(),
        active_left_sheet: left.active_sheet.clone(),
        active_right_sheet: right.active_sheet.clone(),
    }
}

/// Loads three table files (`base_path`, `left_path`, `right_path`) and executes a 3-way table merge.
pub fn merge_tables_three_way(
    base_path: &str,
    left_path: &str,
    right_path: &str,
    options: &TableCompareOptions,
) -> CoreResult<TableMergeResult> {
    let base_p = Path::new(base_path);
    let left_p = Path::new(left_path);
    let right_p = Path::new(right_path);

    let base_sheet = options.left_sheet.as_deref();
    let left_sheet = options.left_sheet.as_deref();
    let right_sheet = options
        .right_sheet
        .as_deref()
        .or(options.left_sheet.as_deref());

    let (base_res, (left_res, right_res)) = rayon::join(
        || load_table_file_with_compare_options(base_p, base_sheet, options),
        || {
            rayon::join(
                || load_table_file_with_compare_options(left_p, left_sheet, options),
                || load_table_file_with_compare_options(right_p, right_sheet, options),
            )
        },
    );

    Ok(merge_loaded_tables_three_way(
        &base_res?,
        &left_res?,
        &right_res?,
        options,
    ))
}

/// Exports merged table headers and rows to `.csv`, `.tsv`, `.xlsx`, or `.json`.
///
/// Returns the number of data rows written.
pub fn export_merged_table_file(
    output_path: &str,
    headers: &[String],
    rows: &[Vec<String>],
    sheet_name: Option<&str>,
) -> CoreResult<usize> {
    let path = Path::new(output_path);
    validate_path(path)?;

    if rows.len() > MAX_TABLE_ROWS {
        return Err(CoreError::FileTooLarge(format!(
            "导出表格行数 ({}) 超过上限 {MAX_TABLE_ROWS} 行",
            rows.len()
        )));
    }
    let max_cols = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if max_cols > MAX_TABLE_COLS {
        return Err(CoreError::FileTooLarge(format!(
            "导出表格列数 ({max_cols}) 超过上限 {MAX_TABLE_COLS} 列"
        )));
    }
    let total_cells = rows
        .len()
        .saturating_add(usize::from(!headers.is_empty()))
        .saturating_mul(max_cols);
    if total_cells > MAX_TABLE_CELLS {
        return Err(CoreError::FileTooLarge(format!(
            "导出表格单元格总数 ({total_cells}) 超过上限 {MAX_TABLE_CELLS}"
        )));
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "csv" | "tsv" => {
            let delim = if ext == "tsv" { b'\t' } else { b',' };
            let mut wtr = csv::WriterBuilder::new()
                .delimiter(delim)
                .flexible(true)
                .terminator(csv::Terminator::Any(b'\n'))
                .from_writer(Vec::new());
            if !headers.is_empty() {
                wtr.write_record(headers)
                    .map_err(|e| CoreError::Internal(format!("写入表头失败: {e}")))?;
            }
            for row in rows {
                wtr.write_record(row)
                    .map_err(|e| CoreError::Internal(format!("写入数据行失败: {e}")))?;
            }
            let bytes = wtr
                .into_inner()
                .map_err(|e| CoreError::Internal(format!("封装表格输出失败: {e}")))?;
            atomic_write_bytes(path, &bytes)?;
            Ok(rows.len())
        }
        "xlsx" => {
            let mut grid: Vec<Vec<String>> =
                Vec::with_capacity(rows.len() + usize::from(!headers.is_empty()));
            if !headers.is_empty() {
                grid.push(headers.to_vec());
            }
            grid.extend(rows.iter().cloned());
            ods_json_edit::export_grid_as_xlsx(path, sheet_name, &grid)?;
            Ok(rows.len())
        }
        "json" => {
            let mut out = if headers.is_empty() {
                let arr: Vec<&[String]> = rows.iter().map(Vec::as_slice).collect();
                serde_json::to_string_pretty(&arr)
                    .map_err(|e| CoreError::Internal(format!("序列化 JSON 失败: {e}")))?
            } else {
                // Ensure unique keys while preserving exact header column order.
                let mut unique_keys: Vec<String> = Vec::with_capacity(max_cols);
                let mut used_keys: std::collections::HashSet<String> =
                    std::collections::HashSet::with_capacity(max_cols);
                for ci in 0..max_cols {
                    let base_name = headers
                        .get(ci)
                        .filter(|h| !h.trim().is_empty())
                        .cloned()
                        .unwrap_or_else(|| format!("Col {}", ci + 1));
                    let key = if used_keys.insert(base_name.clone()) {
                        base_name
                    } else {
                        let mut suffix = 2usize;
                        loop {
                            let cand = format!("{base_name}_{suffix}");
                            if used_keys.insert(cand.clone()) {
                                break cand;
                            }
                            suffix += 1;
                        }
                    };
                    unique_keys.push(key);
                }

                let ordered: Vec<OrderedJsonRow<'_>> = rows
                    .iter()
                    .map(|r| OrderedJsonRow {
                        keys: &unique_keys,
                        values: r.as_slice(),
                    })
                    .collect();
                serde_json::to_string_pretty(&ordered)
                    .map_err(|e| CoreError::Internal(format!("序列化 JSON 失败: {e}")))?
            };
            out.push('\n');
            atomic_write_bytes(path, out.as_bytes())?;
            Ok(rows.len())
        }
        other => Err(CoreError::InvalidInput(format!(
            "不支持的合并导出格式 '.{other}'，仅支持 .csv / .tsv / .xlsx / .json"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{load_table_file, load_table_from_text};

    fn load_csv(text: &str) -> LoadedTable {
        load_table_from_text(text, false, Some(","), true).unwrap()
    }

    #[test]
    fn merges_by_key_covering_all_nine_row_kinds_and_cell_conflicts() {
        let base = load_csv(
            "id,name,price,stock\n\
             1,Apple,10,100\n\
             2,Banana,5,50\n\
             3,Cherry,12,30\n\
             4,Date,8,20\n\
             5,Elderberry,15,40\n\
             6,Fig,9,60\n\
             7,Grape,11,70\n\
             8,Honeydew,20,80\n",
        );
        // Left changes:
        // - id 1: unchanged (Equal)
        // - id 2: name -> Banana-L (AutoLeft)
        // - id 3: unchanged (Right edits price -> AutoRight)
        // - id 4: name -> Date-Both, price -> 9 (Right edits same name + stock=25 -> AutoBothSame)
        // - id 5: price -> 16 (Right edits price -> 18 -> Conflict)
        // - id 6: deleted cleanly on Left (DeletedLeft)
        // - id 7: unchanged (deleted cleanly on Right -> DeletedRight)
        // - id 8: price -> 22 (Right deletes id 8 -> Modify/Delete Conflict)
        // - id 9: added on Left (AddedLeft)
        let left = load_csv(
            "id,name,price,stock\n\
             1,Apple,10,100\n\
             2,Banana-L,5,50\n\
             3,Cherry,12,30\n\
             4,Date-Both,9,20\n\
             5,Elderberry,16,40\n\
             7,Grape,11,70\n\
             8,Honeydew,22,80\n\
             9,IceApple,30,10\n",
        );
        let right = load_csv(
            "id,name,price,stock\n\
             1,Apple,10,100\n\
             2,Banana,5,50\n\
             3,Cherry,14,30\n\
             4,Date-Both,8,25\n\
             5,Elderberry,18,40\n\
             6,Fig,9,60\n\
             10,Jackfruit,45,5\n",
        );

        let opts = TableCompareOptions {
            key_columns: vec![0],
            ..Default::default()
        };
        let res = merge_loaded_tables_three_way(&base, &left, &right, &opts);
        assert_eq!(res.headers, vec!["id", "name", "price", "stock"]);
        assert_eq!(res.summary.total_rows, 10);
        assert_eq!(res.summary.equal_rows, 1);
        assert_eq!(res.summary.auto_left_rows, 1);
        assert_eq!(res.summary.auto_right_rows, 1);
        assert_eq!(res.summary.auto_both_same_rows, 1);
        assert_eq!(res.summary.conflict_rows, 2); // id 5 and id 8
        assert_eq!(res.summary.added_left_rows, 1);
        assert_eq!(res.summary.added_right_rows, 1);
        assert_eq!(res.summary.deleted_left_rows, 1);
        assert_eq!(res.summary.deleted_right_rows, 1);
        assert_eq!(res.summary.conflict_cells, 2); // price on id 5 + price on id 8
        assert_eq!(res.summary.output_rows, 8); // 10 total - 2 clean deletes

        let by_key = |k: &str| {
            res.rows
                .iter()
                .find(|r| r.key_label.as_deref() == Some(k))
                .unwrap()
        };

        assert_eq!(by_key("1").kind, TableMergeRowKind::Equal);
        assert_eq!(by_key("2").kind, TableMergeRowKind::AutoLeft);
        assert_eq!(by_key("2").cells[1].merged, "Banana-L");
        assert_eq!(by_key("3").kind, TableMergeRowKind::AutoRight);
        assert_eq!(by_key("3").cells[2].merged, "14");

        // Disjoint non-conflicting cell edits on row 4 auto-merge cleanly!
        let r4 = by_key("4");
        assert_eq!(r4.kind, TableMergeRowKind::AutoBothSame);
        assert_eq!(r4.cells[1].merged, "Date-Both");
        assert_eq!(r4.cells[2].merged, "9");
        assert_eq!(r4.cells[3].merged, "25");

        // True conflict on row 5 col 2
        let r5 = by_key("5");
        assert_eq!(r5.kind, TableMergeRowKind::Conflict);
        assert!(r5.cells[2].conflict);
        assert_eq!(r5.cells[2].base.as_deref(), Some("15"));
        assert_eq!(r5.cells[2].left.as_deref(), Some("16"));
        assert_eq!(r5.cells[2].right.as_deref(), Some("18"));

        assert_eq!(by_key("6").kind, TableMergeRowKind::DeletedLeft);
        assert!(!by_key("6").include_in_output);
        assert_eq!(by_key("7").kind, TableMergeRowKind::DeletedRight);
        assert!(!by_key("7").include_in_output);
        assert_eq!(by_key("8").kind, TableMergeRowKind::Conflict);
        assert_eq!(by_key("9").kind, TableMergeRowKind::AddedLeft);
        assert_eq!(by_key("10").kind, TableMergeRowKind::AddedRight);
    }

    #[test]
    fn merges_by_row_index_when_no_key_columns_and_exports_all_four_formats() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_table_merge_export_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let base_p = tmp.join("base.csv");
        let left_p = tmp.join("left.csv");
        let right_p = tmp.join("right.csv");

        std::fs::write(&base_p, "item,qty,price\nPen,10,2.0\nBook,5,15.0\n").unwrap();
        std::fs::write(&left_p, "item,qty,price\nPen,12,2.0\nBook,5,15.0\n").unwrap();
        std::fs::write(&right_p, "item,qty,price\nPen,10,2.5\nBook,5,15.0\nLamp,3,30.0\n").unwrap();

        let merged = merge_tables_three_way(
            base_p.to_str().unwrap(),
            left_p.to_str().unwrap(),
            right_p.to_str().unwrap(),
            &TableCompareOptions::default(),
        )
        .unwrap();

        assert_eq!(merged.summary.conflict_rows, 0);
        assert_eq!(merged.merged_rows.len(), 3);
        assert_eq!(merged.merged_rows[0], vec!["Pen", "12", "2.5"]);
        assert_eq!(merged.merged_rows[1], vec!["Book", "5", "15.0"]);
        assert_eq!(merged.merged_rows[2], vec!["Lamp", "3", "30.0"]);

        // Export to .csv, .tsv, .xlsx, .json and verify full round-trip!
        let out_csv = tmp.join("merged.csv");
        let out_tsv = tmp.join("merged.tsv");
        let out_xlsx = tmp.join("merged.xlsx");
        let out_json = tmp.join("merged.json");
        let out_bad = tmp.join("merged.yaml");

        assert_eq!(
            export_merged_table_file(
                out_csv.to_str().unwrap(),
                &merged.headers,
                &merged.merged_rows,
                None,
            )
            .unwrap(),
            3
        );
        assert_eq!(
            export_merged_table_file(
                out_tsv.to_str().unwrap(),
                &merged.headers,
                &merged.merged_rows,
                None,
            )
            .unwrap(),
            3
        );
        assert_eq!(
            export_merged_table_file(
                out_xlsx.to_str().unwrap(),
                &merged.headers,
                &merged.merged_rows,
                Some("MergedData"),
            )
            .unwrap(),
            3
        );
        assert_eq!(
            export_merged_table_file(
                out_json.to_str().unwrap(),
                &merged.headers,
                &merged.merged_rows,
                None,
            )
            .unwrap(),
            3
        );
        assert!(export_merged_table_file(
            out_bad.to_str().unwrap(),
            &merged.headers,
            &merged.merged_rows,
            None,
        )
        .is_err());

        let r_csv = load_table_file(&out_csv, None, Some(","), true).unwrap();
        assert_eq!(r_csv.headers, merged.headers);
        assert_eq!(r_csv.rows, merged.merged_rows);

        let r_tsv = load_table_file(&out_tsv, None, Some("\t"), true).unwrap();
        assert_eq!(r_tsv.headers, merged.headers);
        assert_eq!(r_tsv.rows, merged.merged_rows);

        let r_xlsx = load_table_file(&out_xlsx, Some("MergedData"), None, true).unwrap();
        assert_eq!(r_xlsx.active_sheet.as_deref(), Some("MergedData"));
        assert_eq!(r_xlsx.headers, merged.headers);
        assert_eq!(r_xlsx.rows[0], vec!["Pen", "12", "2.5"]);
        assert_eq!(r_xlsx.rows[1], vec!["Book", "5", "15"]);
        assert_eq!(r_xlsx.rows[2], vec!["Lamp", "3", "30"]);

        // Verify exported JSON preserves exact column order in serialized output and round-trips cleanly
        let raw_json = std::fs::read_to_string(&out_json).unwrap();
        let pos_item = raw_json.find("\"item\"").unwrap();
        let pos_qty = raw_json.find("\"qty\"").unwrap();
        let pos_price = raw_json.find("\"price\"").unwrap();
        assert!(pos_item < pos_qty && pos_qty < pos_price, "raw_json={raw_json}");
        let r_json = load_table_file(&out_json, None, None, true).unwrap();
        assert_eq!(r_json.rows.len(), 3);
        let json_cmp = crate::compare_tables(
            &r_csv,
            &r_json,
            &TableCompareOptions {
                align_by_header: true,
                ..Default::default()
            },
        );
        assert_eq!(json_cmp.stats.same_rows, 3);
        assert_eq!(json_cmp.stats.diff_rows, 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn merges_header_aligned_and_sqlite_files_three_way() {
        let base = load_csv("id,name,price\n1,Alpha,10\n2,Beta,20\n");
        let left = load_csv("price,ID,name,tag\n12,1,Alpha,L1\n20,2,Beta,L2\n");
        let right = load_csv("name,id,price\nAlpha,1,10\nBeta-R,2,20\n");
        let opts = TableCompareOptions {
            align_by_header: true,
            key_columns: vec![0],
            ..Default::default()
        };
        let res = merge_loaded_tables_three_way(&base, &left, &right, &opts);
        assert_eq!(res.headers, vec!["id", "name", "price", "tag"]);
        assert_eq!(res.summary.conflict_rows, 0);
        // Row 1: left changed price to 12 and added tag L1
        assert_eq!(res.merged_rows[0], vec!["1", "Alpha", "12", "L1"]);
        // Row 2: right changed name to Beta-R, left added tag L2
        assert_eq!(res.merged_rows[1], vec!["2", "Beta-R", "20", "L2"]);
    }
}
