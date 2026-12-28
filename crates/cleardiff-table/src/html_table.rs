use std::collections::HashSet;

use cleardiff_core::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};

use crate::{LoadedTable, MAX_TABLE_CELLS, MAX_TABLE_COLS, MAX_TABLE_ROWS};

const MAX_HTML_TABLES: usize = 256;
const MAX_HTML_TABLE_NESTING: usize = 16;
const MAX_HTML_ROWSPAN: usize = 1_024;

/// One extracted HTML `<table>` sheet from an `.html`/`.htm`/`.xhtml` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedHtmlTable {
    pub name: String,
    pub rows: Vec<Vec<String>>,
}

pub(crate) fn is_html_ext(ext: &str) -> bool {
    matches!(ext, "html" | "htm" | "xhtml")
}

/// Decodes common HTML5 named entities (`&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, `&nbsp;`,
/// dashes/quotes/symbols) and numeric decimal (`&#NNN;`) / hexadecimal (`&#xHHH;`) character
/// references cleanly without panicking on malformed inputs.
pub fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let max_end = (i + 16).min(bytes.len());
            if let Some(rel_semi) = bytes[i + 1..max_end].iter().position(|&b| b == b';') {
                let entity = &input[i + 1..i + 1 + rel_semi];
                if let Some(decoded) = decode_single_entity(entity) {
                    out.push_str(&decoded);
                    i = i + 1 + rel_semi + 1;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_single_entity(entity: &str) -> Option<String> {
    if let Some(num_raw) = entity.strip_prefix('#') {
        let code = if let Some(hex) = num_raw
            .strip_prefix('x')
            .or_else(|| num_raw.strip_prefix('X'))
        {
            if hex.is_empty() || hex.len() > 6 {
                return None;
            }
            u32::from_str_radix(hex, 16).ok()?
        } else {
            if num_raw.is_empty() || num_raw.len() > 7 {
                return None;
            }
            num_raw.parse::<u32>().ok()?
        };
        if code == 0 {
            return None;
        }
        if code == 0x00A0 {
            return Some(" ".to_string());
        }
        return char::from_u32(code).map(|c| c.to_string());
    }

    let mapped = match entity {
        "amp" | "AMP" => "&",
        "lt" | "LT" => "<",
        "gt" | "GT" => ">",
        "quot" | "QUOT" => "\"",
        "apos" => "'",
        "nbsp" | "NBSP" => " ",
        "ndash" => "–",
        "mdash" => "—",
        "hellip" => "…",
        "copy" | "COPY" => "©",
        "reg" | "REG" => "®",
        "trade" => "™",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "times" => "×",
        "divide" => "÷",
        "plusmn" => "±",
        "euro" => "€",
        "pound" => "£",
        "yen" => "¥",
        "cent" => "¢",
        _ => return None,
    };
    Some(mapped.to_string())
}

fn normalize_html_cell_text(raw: &str) -> String {
    let decoded = decode_html_entities(raw);
    let mut out = String::with_capacity(decoded.len());
    let mut pending_space = false;
    for ch in decoded.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

fn find_html_tag_end(html: &str, start: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut i = start + 1;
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

fn extract_html_attr<'a>(tag: &'a str, wanted: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let mut i = 1usize; // skip '<'
    // Skip tag name
    while i < bytes.len()
        && !bytes[i].is_ascii_whitespace()
        && bytes[i] != b'>'
        && bytes[i] != b'/'
    {
        i += 1;
    }
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' {
            break;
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
        let key = &tag[key_start..i];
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
        if i >= bytes.len() || bytes[i] == b'>' {
            break;
        }
        let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            let v = &tag[val_start..i];
            if i < bytes.len() {
                i += 1;
            }
            v
        } else {
            let val_start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'>'
                && bytes[i] != b'/'
            {
                i += 1;
            }
            &tag[val_start..i]
        };
        if key.eq_ignore_ascii_case(wanted) {
            return Some(val);
        }
    }
    None
}

fn find_ascii_ci(haystack: &str, needle_lower: &str, from: usize) -> Option<usize> {
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    if nb.is_empty() || from + nb.len() > hb.len() {
        return None;
    }
    for pos in from..=(hb.len() - nb.len()) {
        if hb[pos..pos + nb.len()].eq_ignore_ascii_case(nb) {
            return Some(pos);
        }
    }
    None
}

fn parse_span_attr(tag: &str, attr_name: &str) -> usize {
    let Some(raw) = extract_html_attr(tag, attr_name) else {
        return 1;
    };
    let trimmed = raw.trim();
    match trimmed.parse::<usize>() {
        Ok(n) if n > 0 => n,
        _ => 1,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HtmlTableSection {
    Head,
    Body,
    Foot,
}

struct ActiveCell {
    buf: String,
    colspan: usize,
    rowspan: usize,
}

struct HtmlTableBuilder {
    slot_index: usize,
    id_attr: Option<String>,
    aria_label_attr: Option<String>,
    caption_buf: String,
    caption_seen: bool,
    in_caption: bool,
    section: HtmlTableSection,
    head_rows: Vec<Vec<String>>,
    body_rows: Vec<Vec<String>>,
    foot_rows: Vec<Vec<String>>,
    row_count: usize,
    cell_count: usize,
    in_row: bool,
    cur_row: Vec<String>,
    cur_cell: Option<ActiveCell>,
    pending_rowspan: Vec<usize>,
}

impl HtmlTableBuilder {
    fn new(slot_index: usize, id_attr: Option<String>, aria_label_attr: Option<String>) -> Self {
        Self {
            slot_index,
            id_attr,
            aria_label_attr,
            caption_buf: String::new(),
            caption_seen: false,
            in_caption: false,
            section: HtmlTableSection::Body,
            head_rows: Vec::new(),
            body_rows: Vec::new(),
            foot_rows: Vec::new(),
            row_count: 0,
            cell_count: 0,
            in_row: false,
            cur_row: Vec::new(),
            cur_cell: None,
            pending_rowspan: Vec::new(),
        }
    }

    fn flush_pending_rowspan_slots(&mut self) -> CoreResult<()> {
        while self.cur_row.len() < self.pending_rowspan.len()
            && self.pending_rowspan[self.cur_row.len()] > 0
        {
            let col = self.cur_row.len();
            self.pending_rowspan[col] -= 1;
            self.push_cell_slot(String::new())?;
        }
        Ok(())
    }

    fn push_cell_slot(&mut self, value: String) -> CoreResult<()> {
        if self.cur_row.len() >= MAX_TABLE_COLS {
            return Err(CoreError::FileTooLarge(format!(
                "HTML 表格列数超过上限 {MAX_TABLE_COLS} 列 (Table exceeds {MAX_TABLE_COLS} columns)"
            )));
        }
        self.cell_count = self.cell_count.saturating_add(1);
        if self.cell_count > MAX_TABLE_CELLS {
            return Err(CoreError::FileTooLarge(format!(
                "HTML 表格单元格总数超过上限 {MAX_TABLE_CELLS} (Table exceeds {MAX_TABLE_CELLS} cells)"
            )));
        }
        self.cur_row.push(value);
        Ok(())
    }

    fn finish_cell(&mut self) -> CoreResult<()> {
        let Some(cell) = self.cur_cell.take() else {
            return Ok(());
        };
        self.flush_pending_rowspan_slots()?;
        let text = normalize_html_cell_text(&cell.buf);
        let colspan = cell.colspan;
        if self.cur_row.len().saturating_add(colspan) > MAX_TABLE_COLS {
            return Err(CoreError::FileTooLarge(format!(
                "HTML 表格列数超过上限 {MAX_TABLE_COLS} 列 (Table exceeds {MAX_TABLE_COLS} columns)"
            )));
        }
        let start_col = self.cur_row.len();
        self.push_cell_slot(text)?;
        for _ in 1..colspan {
            self.push_cell_slot(String::new())?;
        }
        if cell.rowspan > 1 {
            let extra_rows = cell.rowspan.min(MAX_HTML_ROWSPAN) - 1;
            let end_col = start_col + colspan;
            if self.pending_rowspan.len() < end_col {
                self.pending_rowspan.resize(end_col, 0);
            }
            for slot in &mut self.pending_rowspan[start_col..end_col] {
                *slot = (*slot).max(extra_rows);
            }
        }
        Ok(())
    }

    fn finish_row(&mut self) -> CoreResult<()> {
        self.finish_cell()?;
        if !self.in_row {
            return Ok(());
        }
        self.in_row = false;
        self.flush_pending_rowspan_slots()?;
        // Decrement any remaining pending rowspans extending beyond the last cell of this row.
        if self.cur_row.len() < self.pending_rowspan.len() {
            let tail_start = self.cur_row.len();
            for col in tail_start..self.pending_rowspan.len() {
                if self.pending_rowspan[col] > 0 {
                    self.pending_rowspan[col] -= 1;
                    self.push_cell_slot(String::new())?;
                }
            }
        }
        let row = std::mem::take(&mut self.cur_row);
        if row.is_empty() {
            return Ok(());
        }
        if self.row_count > MAX_TABLE_ROWS {
            return Err(CoreError::FileTooLarge(format!(
                "HTML 表格行数超过上限 {MAX_TABLE_ROWS} 行 (Table exceeds {MAX_TABLE_ROWS} rows)"
            )));
        }
        self.row_count += 1;
        match self.section {
            HtmlTableSection::Head => self.head_rows.push(row),
            HtmlTableSection::Body => self.body_rows.push(row),
            HtmlTableSection::Foot => self.foot_rows.push(row),
        }
        Ok(())
    }

    fn into_table(mut self, fallback_index_1based: usize) -> CoreResult<ParsedHtmlTable> {
        self.finish_row()?;
        let caption = normalize_html_cell_text(&self.caption_buf);
        let name = if !caption.is_empty() {
            caption
        } else if let Some(id) = self.id_attr.filter(|s| !s.is_empty()) {
            id
        } else if let Some(aria) = self.aria_label_attr.filter(|s| !s.is_empty()) {
            aria
        } else {
            format!("Table {fallback_index_1based}")
        };
        let mut rows = Vec::with_capacity(
            self.head_rows.len() + self.body_rows.len() + self.foot_rows.len(),
        );
        rows.extend(self.head_rows);
        rows.extend(self.body_rows);
        rows.extend(self.foot_rows);
        Ok(ParsedHtmlTable { name, rows })
    }
}

fn extract_tag_name(raw_inner: &str) -> (bool, &str) {
    let trimmed = raw_inner.trim_start();
    let (is_close, after_slash) = match trimmed.strip_prefix('/') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, trimmed),
    };
    let bytes = after_slash.as_bytes();
    let mut end = 0usize;
    while end < bytes.len()
        && !bytes[end].is_ascii_whitespace()
        && bytes[end] != b'/'
        && bytes[end] != b'>'
    {
        end += 1;
    }
    let full = &after_slash[..end];
    let bare = full.rsplit(':').next().unwrap_or(full);
    (is_close, bare)
}

/// Parses every `<table>` in an HTML/XHTML document into a bounded list of named sheets.
///
/// Sheet naming priority: `<caption>` text -> `id` attribute -> `aria-label` attribute ->
/// `"Table 1"`, `"Table 2"`, ... (with deduplication suffix when duplicate names occur).
pub fn parse_html_tables(html: &str) -> CoreResult<Vec<ParsedHtmlTable>> {
    let bytes = html.as_bytes();
    let mut pos = 0usize;
    let mut stack: Vec<HtmlTableBuilder> = Vec::new();
    let mut slots: Vec<Option<ParsedHtmlTable>> = Vec::new();

    while pos < bytes.len() {
        let Some(rel_lt) = bytes[pos..].iter().position(|&b| b == b'<') else {
            if let Some(top) = stack.last_mut() {
                if top.in_caption {
                    top.caption_buf.push_str(&html[pos..]);
                } else if let Some(cell) = top.cur_cell.as_mut() {
                    cell.buf.push_str(&html[pos..]);
                }
            }
            break;
        };

        let tag_start = pos + rel_lt;
        if tag_start > pos {
            if let Some(top) = stack.last_mut() {
                if top.in_caption {
                    top.caption_buf.push_str(&html[pos..tag_start]);
                } else if let Some(cell) = top.cur_cell.as_mut() {
                    cell.buf.push_str(&html[pos..tag_start]);
                }
            }
        }

        // Skip HTML comments `<!-- ... -->`
        if html[tag_start..].starts_with("<!--") {
            if let Some(end_rel) = html[tag_start + 4..].find("-->") {
                pos = tag_start + 4 + end_rel + 3;
            } else {
                break;
            }
            continue;
        }

        // Skip CDATA `<![CDATA[ ... ]]>`
        if html[tag_start..].starts_with("<![CDATA[") {
            if let Some(end_rel) = html[tag_start + 9..].find("]]>") {
                let cdata = &html[tag_start + 9..tag_start + 9 + end_rel];
                if let Some(top) = stack.last_mut() {
                    if top.in_caption {
                        top.caption_buf.push_str(cdata);
                    } else if let Some(cell) = top.cur_cell.as_mut() {
                        cell.buf.push_str(cdata);
                    }
                }
                pos = tag_start + 9 + end_rel + 3;
            } else {
                break;
            }
            continue;
        }

        let Some(tag_end) = find_html_tag_end(html, tag_start) else {
            break;
        };
        let tag = &html[tag_start..=tag_end];
        let inner = &html[tag_start + 1..tag_end];
        pos = tag_end + 1;

        // Skip doctype / processing instructions (`<!DOCTYPE ...>`, `<?xml ...?>`)
        if inner.starts_with('!') || inner.starts_with('?') {
            continue;
        }

        let (is_close, raw_name) = extract_tag_name(inner);
        let self_closing = !is_close && inner.trim_end().ends_with('/');
        let name = raw_name.to_ascii_lowercase();

        // Skip raw-text `<script>` / `<style>` bodies completely
        if !is_close && !self_closing && matches!(name.as_str(), "script" | "style") {
            let close_needle = format!("</{name}");
            if let Some(close_pos) = find_ascii_ci(html, &close_needle, pos) {
                if let Some(close_end) = find_html_tag_end(html, close_pos) {
                    pos = close_end + 1;
                    continue;
                }
            }
            break;
        }

        match (is_close, name.as_str()) {
            (false, "table") => {
                if slots.len() >= MAX_HTML_TABLES {
                    return Err(CoreError::FileTooLarge(format!(
                        "HTML 文档表格数量超过上限 {MAX_HTML_TABLES} (Document exceeds {MAX_HTML_TABLES} tables)"
                    )));
                }
                if stack.len() >= MAX_HTML_TABLE_NESTING {
                    continue;
                }
                let slot_index = slots.len();
                slots.push(None);
                let id_attr = extract_html_attr(tag, "id").map(normalize_html_cell_text);
                let aria_attr = extract_html_attr(tag, "aria-label").map(normalize_html_cell_text);
                let builder = HtmlTableBuilder::new(slot_index, id_attr, aria_attr);
                if self_closing {
                    let parsed = builder.into_table(slot_index + 1)?;
                    slots[slot_index] = Some(parsed);
                } else {
                    stack.push(builder);
                }
            }
            (true, "table") => {
                if let Some(builder) = stack.pop() {
                    let idx = builder.slot_index;
                    let parsed = builder.into_table(idx + 1)?;
                    slots[idx] = Some(parsed);
                }
            }
            (false, "caption") => {
                if let Some(top) = stack.last_mut() {
                    if !top.caption_seen && !self_closing {
                        top.in_caption = true;
                        top.caption_seen = true;
                    }
                }
            }
            (true, "caption") => {
                if let Some(top) = stack.last_mut() {
                    top.in_caption = false;
                }
            }
            (false, "thead") => {
                if let Some(top) = stack.last_mut() {
                    top.finish_row()?;
                    top.section = HtmlTableSection::Head;
                }
            }
            (false, "tbody") => {
                if let Some(top) = stack.last_mut() {
                    top.finish_row()?;
                    top.section = HtmlTableSection::Body;
                }
            }
            (false, "tfoot") => {
                if let Some(top) = stack.last_mut() {
                    top.finish_row()?;
                    top.section = HtmlTableSection::Foot;
                }
            }
            (true, "thead" | "tbody" | "tfoot") => {
                if let Some(top) = stack.last_mut() {
                    top.finish_row()?;
                    top.section = HtmlTableSection::Body;
                }
            }
            (false, "tr") => {
                if let Some(top) = stack.last_mut() {
                    top.finish_row()?;
                    top.in_row = true;
                }
            }
            (true, "tr") => {
                if let Some(top) = stack.last_mut() {
                    top.finish_row()?;
                }
            }
            (false, "td" | "th") => {
                if let Some(top) = stack.last_mut() {
                    top.finish_cell()?;
                    if !top.in_row {
                        top.in_row = true;
                    }
                    let colspan = parse_span_attr(tag, "colspan");
                    let rowspan = parse_span_attr(tag, "rowspan");
                    top.cur_cell = Some(ActiveCell {
                        buf: String::new(),
                        colspan,
                        rowspan,
                    });
                    if self_closing {
                        top.finish_cell()?;
                    }
                }
            }
            (true, "td" | "th") => {
                if let Some(top) = stack.last_mut() {
                    top.finish_cell()?;
                }
            }
            // Line-break / block separators inside cells become a space so words don't glue together.
            (_, "br" | "p" | "div" | "li" | "hr") => {
                if let Some(top) = stack.last_mut() {
                    if top.in_caption {
                        top.caption_buf.push(' ');
                    } else if let Some(cell) = top.cur_cell.as_mut() {
                        cell.buf.push(' ');
                    }
                }
            }
            _ => {}
        }
    }

    // Close any unclosed tables gracefully at EOF.
    while let Some(builder) = stack.pop() {
        let idx = builder.slot_index;
        let parsed = builder.into_table(idx + 1)?;
        slots[idx] = Some(parsed);
    }

    // Deduplicate sheet names deterministically so every table is individually addressable.
    let mut used_names: HashSet<String> = HashSet::new();
    let mut tables = Vec::with_capacity(slots.len());
    for mut tbl in slots.into_iter().flatten() {
        let base = tbl.name.clone();
        if !used_names.insert(tbl.name.clone()) {
            let mut suffix = 2usize;
            loop {
                let candidate = format!("{base} ({suffix})");
                if used_names.insert(candidate.clone()) {
                    tbl.name = candidate;
                    break;
                }
                suffix += 1;
            }
        }
        tables.push(tbl);
    }

    Ok(tables)
}

pub(crate) fn table_from_parsed_html(
    tables: &[ParsedHtmlTable],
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

/// Loads one named `<table>` (or the first `<table>`) from raw HTML/XHTML text.
pub fn load_html_table_from_text(
    html: &str,
    sheet_opt: Option<&str>,
    has_header: bool,
) -> CoreResult<LoadedTable> {
    let tables = parse_html_tables(html)?;
    Ok(table_from_parsed_html(&tables, sheet_opt, has_header))
}
