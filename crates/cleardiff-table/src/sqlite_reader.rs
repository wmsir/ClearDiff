use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use cleardiff_core::{clean_display_path, validate_path, CoreError, CoreResult};
use serde::{Deserialize, Serialize};

use crate::{
    read_table_file_bounded, LoadedTable, MAX_TABLE_CELLS, MAX_TABLE_COLS, MAX_TABLE_FILE_BYTES,
    MAX_TABLE_ROWS,
};

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
const SQLITE_HEADER_LEN: usize = 100;
const MAX_SQLITE_TABLES: usize = 1_024;
const MAX_BTREE_DEPTH: usize = 64;
const MAX_OVERFLOW_PAGES: usize = 4_096;
const MAX_RECORD_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
const BLOB_PREVIEW_MAX_BYTES: usize = 64;

pub(crate) fn is_sqlite_ext(ext: &str) -> bool {
    matches!(ext, "db" | "sqlite" | "sqlite3")
}

/// Returns `true` when `bytes` begins with the 16-byte SQLite 3 database file header magic.
pub fn is_sqlite_magic(bytes: &[u8]) -> bool {
    bytes.len() >= SQLITE_MAGIC.len() && &bytes[..SQLITE_MAGIC.len()] == SQLITE_MAGIC
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqliteTextEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SqliteHeader {
    page_size: usize,
    usable_size: usize,
    encoding: SqliteTextEncoding,
    total_pages: u32,
}

#[derive(Debug, Clone, PartialEq)]
enum SqliteValue {
    Null,
    Integer(i64),
    Float(f64),
    Text(String),
    Blob { preview: Vec<u8>, total_len: usize },
}

impl SqliteValue {
    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(v) => Some(*v),
            _ => None,
        }
    }

    fn to_cell_string(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Integer(v) => v.to_string(),
            Self::Float(f) => format_sqlite_float(*f),
            Self::Text(s) => s.clone(),
            Self::Blob { preview, total_len } => format_blob_hex_preview(preview, *total_len),
        }
    }
}

fn format_sqlite_float(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_string();
    }
    if f == 0.0 {
        return "0".to_string();
    }
    if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{f:.0}")
    } else {
        f.to_string()
    }
}

fn format_blob_hex_preview(preview: &[u8], total_len: usize) -> String {
    use std::fmt::Write as _;
    let shown = preview.len().min(BLOB_PREVIEW_MAX_BYTES);
    let mut out = String::with_capacity(2 + shown * 2 + 3);
    out.push_str("0x");
    for &b in &preview[..shown] {
        let _ = write!(out, "{b:02x}");
    }
    if total_len > BLOB_PREVIEW_MAX_BYTES {
        out.push_str("...");
    }
    out
}

/// Metadata for a single user table discovered in `sqlite_master`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteTableSchema {
    pub name: String,
    pub rootpage: u32,
    pub columns: Vec<String>,
    pub rowid_alias_col: Option<usize>,
    pub sql: String,
}

/// Metadata for any user schema object (`table`, `view`, `index`, `trigger`) in `sqlite_master`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqliteSchemaObject {
    pub obj_type: String,
    pub name: String,
    pub tbl_name: String,
    pub sql: String,
}

/// Comparison status for one SQLite schema object across left and right databases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SqliteSchemaDiffKind {
    Equal,
    Modified,
    LeftOnly,
    RightOnly,
}

/// Schema DDL comparison result for a single table, view, index, or trigger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqliteSchemaDiffItem {
    pub obj_type: String,
    pub name: String,
    pub tbl_name: String,
    pub status: SqliteSchemaDiffKind,
    pub left_sql: Option<String>,
    pub right_sql: Option<String>,
    pub added_columns: Vec<String>,
    pub removed_columns: Vec<String>,
}

/// Full SQLite schema DDL diff summary and reviewable bidirectional migration SQL scripts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqliteSchemaDiffResult {
    pub left_path: String,
    pub right_path: String,
    pub equal_count: usize,
    pub modified_count: usize,
    pub left_only_count: usize,
    pub right_only_count: usize,
    pub items: Vec<SqliteSchemaDiffItem>,
    pub migration_sql_lr: String,
    pub migration_sql_rl: String,
}

/// SQLite 3 database file reader (zero native/C dependencies).
#[derive(Debug, Clone)]
pub struct SqliteDatabase {
    data: Vec<u8>,
    header: SqliteHeader,
    tables: Vec<SqliteTableSchema>,
    schema_objects: Vec<SqliteSchemaObject>,
}

/// Decodes a SQLite big-endian variable-length integer (1..=9 bytes).
///
/// The first 8 bytes contribute 7 payload bits each (MSB = continuation bit);
/// if a 9th byte is reached, all 8 bits are part of the 64-bit value.
pub(crate) fn read_varint(buf: &[u8]) -> Option<(u64, usize)> {
    let mut val = 0u64;
    for (i, &b) in buf.iter().take(9).enumerate() {
        if i == 8 {
            val = (val << 8) | u64::from(b);
            return Some((val, 9));
        }
        val = (val << 7) | u64::from(b & 0x7f);
        if (b & 0x80) == 0 {
            return Some((val, i + 1));
        }
    }
    None
}

fn parse_header(data: &[u8]) -> CoreResult<SqliteHeader> {
    if data.len() < SQLITE_HEADER_LEN || !is_sqlite_magic(data) {
        return Err(CoreError::ParseError(
            "不是有效的 SQLite 3 数据库文件 / Invalid SQLite 3 database header".into(),
        ));
    }

    let raw_page_size = u16::from_be_bytes([data[16], data[17]]);
    let page_size = if raw_page_size == 1 {
        65_536usize
    } else {
        usize::from(raw_page_size)
    };
    if !(512..=65_536).contains(&page_size) || !page_size.is_power_of_two() {
        return Err(CoreError::ParseError(format!(
            "SQLite 页面大小无效: {page_size} / Invalid SQLite page size: {page_size}"
        )));
    }

    let reserved = usize::from(data[20]);
    let usable_size = page_size.checked_sub(reserved).ok_or_else(|| {
        CoreError::ParseError(
            "SQLite 保留字节超出页面大小 / SQLite reserved space exceeds page size".into(),
        )
    })?;
    if usable_size < 480 {
        return Err(CoreError::ParseError(format!(
            "SQLite 可用页面空间过小 ({usable_size} < 480) / Invalid SQLite usable page size"
        )));
    }

    let enc_raw = u32::from_be_bytes([data[56], data[57], data[58], data[59]]);
    let encoding = match enc_raw {
        0 | 1 => SqliteTextEncoding::Utf8,
        2 => SqliteTextEncoding::Utf16Le,
        3 => SqliteTextEncoding::Utf16Be,
        other => {
            return Err(CoreError::ParseError(format!(
                "不支持的 SQLite 文本编码标识: {other} / Unsupported SQLite text encoding: {other}"
            )));
        }
    };

    if data.len() < page_size {
        return Err(CoreError::ParseError(format!(
            "SQLite 文件被截断 ({} < {page_size} 字节) / Truncated SQLite database file",
            data.len()
        )));
    }
    let total_pages = u32::try_from(data.len() / page_size).unwrap_or(u32::MAX);

    Ok(SqliteHeader {
        page_size,
        usable_size,
        encoding,
        total_pages,
    })
}

fn decode_sqlite_text(bytes: &[u8], encoding: SqliteTextEncoding) -> String {
    match encoding {
        SqliteTextEncoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        SqliteTextEncoding::Utf16Le => {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            String::from_utf16_lossy(&units)
        }
        SqliteTextEncoding::Utf16Be => {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            String::from_utf16_lossy(&units)
        }
    }
}

fn decode_record(payload: &[u8], encoding: SqliteTextEncoding) -> CoreResult<Vec<SqliteValue>> {
    let (hdr_len_u64, hdr_varint_len) = read_varint(payload).ok_or_else(|| {
        CoreError::ParseError("SQLite 记录头长度 varint 截断 / Truncated record header size".into())
    })?;
    let hdr_len = usize::try_from(hdr_len_u64).map_err(|_| {
        CoreError::ParseError("SQLite 记录头长度溢出 / Record header size overflow".into())
    })?;
    if hdr_len < hdr_varint_len || hdr_len > payload.len() {
        return Err(CoreError::ParseError(format!(
            "SQLite 记录头长度非法 ({hdr_len}, payload={}) / Invalid record header size",
            payload.len()
        )));
    }

    let mut serial_types: Vec<u64> = Vec::new();
    let mut hpos = hdr_varint_len;
    while hpos < hdr_len {
        if serial_types.len() >= MAX_TABLE_COLS {
            return Err(CoreError::FileTooLarge(format!(
                "SQLite 记录列数超过上限 {MAX_TABLE_COLS} / Record exceeds {MAX_TABLE_COLS} columns"
            )));
        }
        let (st, n) = read_varint(&payload[hpos..hdr_len]).ok_or_else(|| {
            CoreError::ParseError("SQLite 记录列类型 varint 截断 / Truncated serial type".into())
        })?;
        serial_types.push(st);
        hpos += n;
    }

    let mut body_pos = hdr_len;
    let mut values = Vec::with_capacity(serial_types.len());

    for st in serial_types {
        match st {
            0 => values.push(SqliteValue::Null),
            1 => {
                let slice = take_slice(payload, &mut body_pos, 1)?;
                values.push(SqliteValue::Integer(i64::from(slice[0] as i8)));
            }
            2 => {
                let slice = take_slice(payload, &mut body_pos, 2)?;
                let v = i16::from_be_bytes([slice[0], slice[1]]);
                values.push(SqliteValue::Integer(i64::from(v)));
            }
            3 => {
                let slice = take_slice(payload, &mut body_pos, 3)?;
                let raw = (u32::from(slice[0]) << 16)
                    | (u32::from(slice[1]) << 8)
                    | u32::from(slice[2]);
                let signed = if (raw & 0x0080_0000) != 0 {
                    (raw | 0xFF00_0000) as i32
                } else {
                    raw as i32
                };
                values.push(SqliteValue::Integer(i64::from(signed)));
            }
            4 => {
                let slice = take_slice(payload, &mut body_pos, 4)?;
                let v = i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
                values.push(SqliteValue::Integer(i64::from(v)));
            }
            5 => {
                let slice = take_slice(payload, &mut body_pos, 6)?;
                let mut raw = 0u64;
                for &b in slice {
                    raw = (raw << 8) | u64::from(b);
                }
                let signed = if (raw & 0x0000_8000_0000_0000) != 0 {
                    (raw | 0xFFFF_0000_0000_0000) as i64
                } else {
                    raw as i64
                };
                values.push(SqliteValue::Integer(signed));
            }
            6 => {
                let slice = take_slice(payload, &mut body_pos, 8)?;
                let v = i64::from_be_bytes([
                    slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
                ]);
                values.push(SqliteValue::Integer(v));
            }
            7 => {
                let slice = take_slice(payload, &mut body_pos, 8)?;
                let v = f64::from_be_bytes([
                    slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
                ]);
                values.push(SqliteValue::Float(v));
            }
            8 => values.push(SqliteValue::Integer(0)),
            9 => values.push(SqliteValue::Integer(1)),
            10 | 11 => values.push(SqliteValue::Null),
            n if n >= 12 && n % 2 == 0 => {
                let len = usize::try_from((n - 12) / 2).map_err(|_| {
                    CoreError::ParseError("SQLite BLOB 长度溢出 / BLOB length overflow".into())
                })?;
                let slice = take_slice(payload, &mut body_pos, len)?;
                let preview = slice[..len.min(BLOB_PREVIEW_MAX_BYTES)].to_vec();
                values.push(SqliteValue::Blob {
                    preview,
                    total_len: len,
                });
            }
            n => {
                // n >= 13 && n % 2 == 1
                let len = usize::try_from((n - 13) / 2).map_err(|_| {
                    CoreError::ParseError("SQLite 字符串长度溢出 / String length overflow".into())
                })?;
                let slice = take_slice(payload, &mut body_pos, len)?;
                values.push(SqliteValue::Text(decode_sqlite_text(slice, encoding)));
            }
        }
    }

    Ok(values)
}

fn take_slice<'a>(payload: &'a [u8], pos: &mut usize, len: usize) -> CoreResult<&'a [u8]> {
    let end = pos.checked_add(len).ok_or_else(|| {
        CoreError::ParseError("SQLite 记录偏移溢出 / Record body offset overflow".into())
    })?;
    if end > payload.len() {
        return Err(CoreError::ParseError(format!(
            "SQLite 记录数据截断 (需要 {end} 字节，仅有 {} 字节) / Truncated record body",
            payload.len()
        )));
    }
    let slice = &payload[*pos..end];
    *pos = end;
    Ok(slice)
}

// ---------------------------------------------------------------------------
// CREATE TABLE SQL column extractor
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SqlToken {
    text: String,
    quoted: bool,
    is_punct: bool,
}

fn tokenize_sql_body(sql: &str) -> Vec<SqlToken> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment `-- ...`
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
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
        // Quoted identifiers: `"..."`, `` `...` ``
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
                let ch = sql[i..].chars().next().unwrap_or('\0');
                buf.push(ch);
                i += ch.len_utf8();
            }
            tokens.push(SqlToken {
                text: buf,
                quoted: true,
                is_punct: false,
            });
            continue;
        }
        // Bracket-quoted identifier `[...]`
        if b == b'[' {
            i += 1;
            let start = i;
            while i < len && bytes[i] != b']' {
                i += 1;
            }
            let text = sql[start..i].to_string();
            if i < len {
                i += 1;
            }
            tokens.push(SqlToken {
                text,
                quoted: true,
                is_punct: false,
            });
            continue;
        }
        // Single-quoted string literal `'...'`
        if b == b'\'' {
            i += 1;
            let mut buf = String::new();
            while i < len {
                if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        buf.push('\'');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let ch = sql[i..].chars().next().unwrap_or('\0');
                buf.push(ch);
                i += ch.len_utf8();
            }
            tokens.push(SqlToken {
                text: buf,
                quoted: true,
                is_punct: false,
            });
            continue;
        }
        // Single-char structural punctuation
        if matches!(b, b'(' | b')' | b',' | b';') {
            tokens.push(SqlToken {
                text: (b as char).to_string(),
                quoted: false,
                is_punct: true,
            });
            i += 1;
            continue;
        }
        // Bare word / identifier / operator chunk
        let start = i;
        while i < len {
            let c = bytes[i];
            if c.is_ascii_whitespace()
                || matches!(c, b'(' | b')' | b',' | b';' | b'"' | b'`' | b'[' | b'\'')
                || (c == b'-' && i + 1 < len && bytes[i + 1] == b'-')
                || (c == b'/' && i + 1 < len && bytes[i + 1] == b'*')
            {
                break;
            }
            let ch = sql[i..].chars().next().unwrap_or('\0');
            i += ch.len_utf8();
        }
        if i > start {
            tokens.push(SqlToken {
                text: sql[start..i].to_string(),
                quoted: false,
                is_punct: false,
            });
        } else {
            i += 1;
        }
    }

    tokens
}

/// Extracts column names (and an optional `INTEGER PRIMARY KEY` rowid-alias column index)
/// from a SQLite `CREATE TABLE ... (...)` DDL statement.
pub fn parse_create_table_columns(sql: &str) -> (Vec<String>, Option<usize>) {
    let tokens = tokenize_sql_body(sql);
    let Some(open_idx) = tokens.iter().position(|t| t.is_punct && t.text == "(") else {
        return (Vec::new(), None);
    };

    // Find matching closing `)` at depth 0
    let mut depth = 0usize;
    let mut close_idx = None;
    for (idx, tok) in tokens.iter().enumerate().skip(open_idx) {
        if tok.is_punct && tok.text == "(" {
            depth += 1;
        } else if tok.is_punct && tok.text == ")" {
            depth -= 1;
            if depth == 0 {
                close_idx = Some(idx);
                break;
            }
        }
    }
    let Some(close_idx) = close_idx else {
        return (Vec::new(), None);
    };

    // Check trailing options after `)` for `WITHOUT ROWID`
    let trailing = &tokens[close_idx + 1..];
    let without_rowid = trailing.windows(2).any(|w| {
        !w[0].quoted
            && !w[1].quoted
            && w[0].text.eq_ignore_ascii_case("WITHOUT")
            && w[1].text.eq_ignore_ascii_case("ROWID")
    });

    // Split tokens inside `(...)` by top-level commas
    let inner = &tokens[open_idx + 1..close_idx];
    let mut items: Vec<&[SqlToken]> = Vec::new();
    let mut item_start = 0usize;
    let mut cur_depth = 0usize;
    for (idx, tok) in inner.iter().enumerate() {
        if tok.is_punct && tok.text == "(" {
            cur_depth += 1;
        } else if tok.is_punct && tok.text == ")" {
            cur_depth = cur_depth.saturating_sub(1);
        } else if tok.is_punct && tok.text == "," && cur_depth == 0 {
            if idx > item_start {
                items.push(&inner[item_start..idx]);
            }
            item_start = idx + 1;
        }
    }
    if item_start < inner.len() {
        items.push(&inner[item_start..]);
    }

    let mut columns: Vec<String> = Vec::new();
    let mut col_is_integer: Vec<bool> = Vec::new();
    let mut inline_rowid_alias: Option<usize> = None;
    let mut table_pk_single_col: Option<String> = None;

    for item in items {
        let Some(first) = item.first() else {
            continue;
        };
        if first.is_punct {
            continue;
        }
        // Table-level constraints begin with an unquoted constraint keyword.
        if !first.quoted
            && matches!(
                first.text.to_ascii_uppercase().as_str(),
                "CONSTRAINT" | "PRIMARY" | "UNIQUE" | "CHECK" | "FOREIGN"
            )
        {
            // Detect table-level `PRIMARY KEY (single_col)` for rowid alias resolution.
            if let Some(pk_pos) = item.windows(2).position(|w| {
                !w[0].quoted
                    && !w[1].quoted
                    && w[0].text.eq_ignore_ascii_case("PRIMARY")
                    && w[1].text.eq_ignore_ascii_case("KEY")
            }) {
                let after_pk = &item[pk_pos + 2..];
                if after_pk.first().is_some_and(|t| t.is_punct && t.text == "(") {
                    if let Some(end_p) = after_pk.iter().position(|t| t.is_punct && t.text == ")") {
                        let pk_cols = &after_pk[1..end_p];
                        let has_comma = pk_cols.iter().any(|t| t.is_punct && t.text == ",");
                        if !has_comma {
                            if let Some(col_tok) = pk_cols.first().filter(|t| !t.is_punct) {
                                table_pk_single_col = Some(col_tok.text.clone());
                            }
                        }
                    }
                }
            }
            continue;
        }

        let col_idx = columns.len();
        columns.push(first.text.clone());

        // Check SQLite `INTEGER PRIMARY KEY` rowid alias rule:
        // Type name must be exactly `INTEGER` (case-insensitive) at top-level before constraints.
        let rest = &item[1..];
        let is_exact_integer = rest
            .first()
            .is_some_and(|t| !t.is_punct && t.text.eq_ignore_ascii_case("INTEGER"))
            && rest.get(1).is_none_or(|t| !(t.is_punct && t.text == "("));
        col_is_integer.push(is_exact_integer);

        if is_exact_integer && !without_rowid {
            let mut d = 0usize;
            let mut prev_primary = false;
            for tok in rest {
                if tok.is_punct && tok.text == "(" {
                    d += 1;
                    prev_primary = false;
                } else if tok.is_punct && tok.text == ")" {
                    d = d.saturating_sub(1);
                    prev_primary = false;
                } else if d == 0 && !tok.quoted {
                    if prev_primary && tok.text.eq_ignore_ascii_case("KEY") {
                        inline_rowid_alias = Some(col_idx);
                        break;
                    }
                    prev_primary = tok.text.eq_ignore_ascii_case("PRIMARY");
                } else {
                    prev_primary = false;
                }
            }
        }
    }

    let rowid_alias_col = if without_rowid {
        None
    } else if inline_rowid_alias.is_some() {
        inline_rowid_alias
    } else if let Some(pk_name) = table_pk_single_col {
        columns
            .iter()
            .enumerate()
            .find(|(idx, c)| c.eq_ignore_ascii_case(&pk_name) && col_is_integer[*idx])
            .map(|(idx, _)| idx)
    } else {
        None
    };

    (columns, rowid_alias_col)
}

// ---------------------------------------------------------------------------
// B-Tree page & overflow reader
// ---------------------------------------------------------------------------

struct BTreeWalkState {
    visited_pages: HashSet<u32>,
    total_cells: usize,
    max_rows: usize,
    records: Vec<(Option<i64>, Vec<SqliteValue>)>,
}

impl SqliteDatabase {
    /// Parses a SQLite 3 database from raw file bytes and reads `sqlite_master` on page 1.
    pub fn parse(data: Vec<u8>) -> CoreResult<Self> {
        let header = parse_header(&data)?;
        let mut db = Self {
            data,
            header,
            tables: Vec::new(),
            schema_objects: Vec::new(),
        };
        let master_records = db.collect_table_records(1, MAX_SQLITE_TABLES * 4)?;
        let mut tables = Vec::new();
        let mut schema_objects = Vec::new();
        for (_, vals) in master_records {
            if vals.len() < 5 {
                continue;
            }
            let obj_type = vals[0].as_str().unwrap_or("");
            let name = vals[1].as_str().unwrap_or("");
            let tbl_name = vals[2].as_str().unwrap_or("");
            let rootpage_i64 = vals[3].as_i64().unwrap_or(0);
            let sql = vals[4].as_str().unwrap_or("").to_string();

            let obj_type_lower = obj_type.to_ascii_lowercase();
            let is_user_obj = matches!(
                obj_type_lower.as_str(),
                "table" | "view" | "index" | "trigger"
            ) && !name.is_empty()
                && !name.starts_with("sqlite_")
                && !tbl_name.starts_with("sqlite_");

            if is_user_obj && (obj_type_lower == "table" || !sql.trim().is_empty()) {
                schema_objects.push(SqliteSchemaObject {
                    obj_type: obj_type_lower.clone(),
                    name: name.to_string(),
                    tbl_name: tbl_name.to_string(),
                    sql: sql.clone(),
                });
            }

            if obj_type_lower != "table"
                || name.is_empty()
                || name.starts_with("sqlite_")
                || rootpage_i64 <= 0
            {
                continue;
            }
            let Ok(rootpage) = u32::try_from(rootpage_i64) else {
                continue;
            };
            if tables.len() >= MAX_SQLITE_TABLES {
                return Err(CoreError::FileTooLarge(format!(
                    "SQLite 数据表数量超过上限 {MAX_SQLITE_TABLES}"
                )));
            }
            let (columns, rowid_alias_col) = parse_create_table_columns(&sql);
            tables.push(SqliteTableSchema {
                name: name.to_string(),
                rootpage,
                columns,
                rowid_alias_col,
                sql,
            });
        }
        db.tables = tables;
        db.schema_objects = schema_objects;
        Ok(db)
    }

    pub fn text_encoding(&self) -> SqliteTextEncoding {
        self.header.encoding
    }

    pub fn page_size(&self) -> usize {
        self.header.page_size
    }

    pub fn usable_size(&self) -> usize {
        self.header.usable_size
    }

    pub fn schemas(&self) -> &[SqliteTableSchema] {
        &self.tables
    }

    /// Returns all user schema objects (`table`, `view`, `index`, `trigger`) discovered in `sqlite_master`.
    pub fn schema_objects(&self) -> &[SqliteSchemaObject] {
        &self.schema_objects
    }

    pub fn table_names(&self) -> Vec<String> {
        self.tables.iter().map(|t| t.name.clone()).collect()
    }

    pub fn has_table(&self, name: &str) -> bool {
        self.tables.iter().any(|t| t.name == name)
    }

    fn page_slice(&self, page_no: u32) -> CoreResult<&[u8]> {
        if page_no == 0 || page_no > self.header.total_pages {
            return Err(CoreError::ParseError(format!(
                "SQLite 页号 {page_no} 越界 (总页数 {}) / Page {page_no} out of range",
                self.header.total_pages
            )));
        }
        let start = (page_no as usize - 1)
            .checked_mul(self.header.page_size)
            .ok_or_else(|| CoreError::ParseError("SQLite 页面偏移溢出".into()))?;
        let end = start
            .checked_add(self.header.page_size)
            .ok_or_else(|| CoreError::ParseError("SQLite 页面偏移溢出".into()))?;
        if end > self.data.len() {
            return Err(CoreError::ParseError(format!(
                "SQLite 页面 {page_no} 数据被截断 / Truncated SQLite page {page_no}"
            )));
        }
        Ok(&self.data[start..end])
    }

    fn read_cell_payload<'a>(
        &'a self,
        page: &'a [u8],
        local_start: usize,
        total_payload_len: usize,
        is_table_leaf: bool,
    ) -> CoreResult<Cow<'a, [u8]>> {
        if total_payload_len > MAX_RECORD_PAYLOAD_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "SQLite 单条记录体积 ({total_payload_len} 字节) 超过安全上限"
            )));
        }
        let u = self.header.usable_size;
        let x = if is_table_leaf {
            u - 35
        } else {
            ((u - 12) * 64 / 255) - 23
        };
        let m = ((u - 12) * 32 / 255) - 23;
        let k = m + (total_payload_len.saturating_sub(m) % (u - 4));
        let local_len = if total_payload_len <= x {
            total_payload_len
        } else if k <= x {
            k
        } else {
            m
        };

        let local_end = local_start
            .checked_add(local_len)
            .ok_or_else(|| CoreError::ParseError("SQLite 单元载荷偏移溢出".into()))?;
        if local_end > u || local_end > page.len() {
            return Err(CoreError::ParseError(
                "SQLite 单元本地载荷越界 / Cell local payload exceeds page boundary".into(),
            ));
        }

        if local_len == total_payload_len {
            return Ok(Cow::Borrowed(&page[local_start..local_end]));
        }

        if local_end + 4 > u || local_end + 4 > page.len() {
            return Err(CoreError::ParseError(
                "SQLite 溢出页指针越界 / Overflow page pointer exceeds page boundary".into(),
            ));
        }
        let mut next_ov = u32::from_be_bytes([
            page[local_end],
            page[local_end + 1],
            page[local_end + 2],
            page[local_end + 3],
        ]);

        let mut out = Vec::with_capacity(total_payload_len);
        out.extend_from_slice(&page[local_start..local_end]);

        let mut visited_ov: HashSet<u32> = HashSet::new();
        let mut steps = 0usize;
        while out.len() < total_payload_len {
            if next_ov == 0 {
                return Err(CoreError::ParseError(
                    "SQLite 溢出页链提前结束 / Truncated SQLite overflow chain".into(),
                ));
            }
            if steps >= MAX_OVERFLOW_PAGES {
                return Err(CoreError::FileTooLarge(format!(
                    "SQLite 溢出页链超过上限 {MAX_OVERFLOW_PAGES} 页"
                )));
            }
            if !visited_ov.insert(next_ov) {
                return Err(CoreError::ParseError(format!(
                    "SQLite 溢出页链存在循环引用 (page {next_ov}) / Overflow page cycle detected"
                )));
            }
            let ov_page = self.page_slice(next_ov)?;
            next_ov = u32::from_be_bytes([ov_page[0], ov_page[1], ov_page[2], ov_page[3]]);
            let chunk_cap = u - 4;
            let take = (total_payload_len - out.len()).min(chunk_cap);
            out.extend_from_slice(&ov_page[4..4 + take]);
            steps += 1;
        }

        Ok(Cow::Owned(out))
    }

    fn collect_table_records(
        &self,
        root_page: u32,
        max_rows: usize,
    ) -> CoreResult<Vec<(Option<i64>, Vec<SqliteValue>)>> {
        let mut state = BTreeWalkState {
            visited_pages: HashSet::new(),
            total_cells: 0,
            max_rows,
            records: Vec::new(),
        };
        self.walk_btree_page(root_page, 0, &mut state)?;
        Ok(state.records)
    }

    fn walk_btree_page(
        &self,
        page_no: u32,
        depth: usize,
        state: &mut BTreeWalkState,
    ) -> CoreResult<()> {
        if depth >= MAX_BTREE_DEPTH {
            return Err(CoreError::ParseError(format!(
                "SQLite B-Tree 深度超过安全上限 ({MAX_BTREE_DEPTH}) / B-tree depth limit exceeded"
            )));
        }
        if !state.visited_pages.insert(page_no) {
            return Err(CoreError::ParseError(format!(
                "SQLite B-Tree 存在页面循环引用 (page {page_no}) / B-tree page cycle detected"
            )));
        }

        let page = self.page_slice(page_no)?;
        let hdr_off = if page_no == 1 { SQLITE_HEADER_LEN } else { 0 };
        let u = self.header.usable_size;
        if hdr_off + 8 > u {
            return Err(CoreError::ParseError(format!(
                "SQLite 页面 {page_no} 头越界 / B-tree header exceeds usable page size"
            )));
        }

        let page_type = page[hdr_off];
        let cell_count = usize::from(u16::from_be_bytes([page[hdr_off + 3], page[hdr_off + 4]]));

        match page_type {
            // Table B-Tree Interior page
            0x05 => {
                if hdr_off + 12 > u {
                    return Err(CoreError::ParseError(format!(
                        "SQLite 内部页 {page_no} 头越界"
                    )));
                }
                let right_most = u32::from_be_bytes([
                    page[hdr_off + 8],
                    page[hdr_off + 9],
                    page[hdr_off + 10],
                    page[hdr_off + 11],
                ]);
                let ptr_start = hdr_off + 12;
                let ptr_end = ptr_start + cell_count * 2;
                if ptr_end > u {
                    return Err(CoreError::ParseError(format!(
                        "SQLite 内部页 {page_no} 单元指针数组越界"
                    )));
                }
                for i in 0..cell_count {
                    let p = ptr_start + i * 2;
                    let cell_off = usize::from(u16::from_be_bytes([page[p], page[p + 1]]));
                    if cell_off < hdr_off + 12 || cell_off + 4 > u {
                        return Err(CoreError::ParseError(format!(
                            "SQLite 内部页 {page_no} 单元偏移 {cell_off} 非法"
                        )));
                    }
                    let left_child = u32::from_be_bytes([
                        page[cell_off],
                        page[cell_off + 1],
                        page[cell_off + 2],
                        page[cell_off + 3],
                    ]);
                    self.walk_btree_page(left_child, depth + 1, state)?;
                }
                self.walk_btree_page(right_most, depth + 1, state)?;
                Ok(())
            }
            // Table B-Tree Leaf page
            0x0D => {
                let ptr_start = hdr_off + 8;
                let ptr_end = ptr_start + cell_count * 2;
                if ptr_end > u {
                    return Err(CoreError::ParseError(format!(
                        "SQLite 叶子页 {page_no} 单元指针数组越界"
                    )));
                }
                for i in 0..cell_count {
                    if state.records.len() >= state.max_rows {
                        return Err(CoreError::FileTooLarge(format!(
                            "SQLite 数据表行数超过上限 {} 行 / Table exceeds row limit",
                            state.max_rows
                        )));
                    }
                    let p = ptr_start + i * 2;
                    let cell_off = usize::from(u16::from_be_bytes([page[p], page[p + 1]]));
                    if cell_off < hdr_off + 8 || cell_off >= u {
                        return Err(CoreError::ParseError(format!(
                            "SQLite 叶子页 {page_no} 单元偏移 {cell_off} 非法"
                        )));
                    }
                    let (payload_len_u64, n1) =
                        read_varint(&page[cell_off..u]).ok_or_else(|| {
                            CoreError::ParseError(format!(
                                "SQLite 叶子页 {page_no} 载荷长度 varint 截断"
                            ))
                        })?;
                    let payload_len = usize::try_from(payload_len_u64).map_err(|_| {
                        CoreError::ParseError("SQLite 载荷长度溢出".into())
                    })?;
                    let (rowid_u64, n2) =
                        read_varint(&page[cell_off + n1..u]).ok_or_else(|| {
                            CoreError::ParseError(format!(
                                "SQLite 叶子页 {page_no} rowid varint 截断"
                            ))
                        })?;
                    let local_start = cell_off + n1 + n2;
                    let payload = self.read_cell_payload(page, local_start, payload_len, true)?;
                    let vals = decode_record(&payload, self.header.encoding)?;
                    state.total_cells = state.total_cells.saturating_add(vals.len().max(1));
                    if state.total_cells > MAX_TABLE_CELLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "SQLite 数据表单元格总数超过上限 {MAX_TABLE_CELLS}"
                        )));
                    }
                    state.records.push((Some(rowid_u64 as i64), vals));
                }
                Ok(())
            }
            // Index B-Tree Interior page (supports WITHOUT ROWID tables)
            0x02 => {
                if hdr_off + 12 > u {
                    return Err(CoreError::ParseError(format!(
                        "SQLite 索引内部页 {page_no} 头越界"
                    )));
                }
                let right_most = u32::from_be_bytes([
                    page[hdr_off + 8],
                    page[hdr_off + 9],
                    page[hdr_off + 10],
                    page[hdr_off + 11],
                ]);
                let ptr_start = hdr_off + 12;
                let ptr_end = ptr_start + cell_count * 2;
                if ptr_end > u {
                    return Err(CoreError::ParseError(format!(
                        "SQLite 索引内部页 {page_no} 单元指针数组越界"
                    )));
                }
                for i in 0..cell_count {
                    let p = ptr_start + i * 2;
                    let cell_off = usize::from(u16::from_be_bytes([page[p], page[p + 1]]));
                    if cell_off < hdr_off + 12 || cell_off + 4 > u {
                        return Err(CoreError::ParseError(format!(
                            "SQLite 索引内部页 {page_no} 单元偏移 {cell_off} 非法"
                        )));
                    }
                    let left_child = u32::from_be_bytes([
                        page[cell_off],
                        page[cell_off + 1],
                        page[cell_off + 2],
                        page[cell_off + 3],
                    ]);
                    self.walk_btree_page(left_child, depth + 1, state)?;

                    if state.records.len() >= state.max_rows {
                        return Err(CoreError::FileTooLarge(format!(
                            "SQLite 数据表行数超过上限 {} 行",
                            state.max_rows
                        )));
                    }
                    let (payload_len_u64, n1) =
                        read_varint(&page[cell_off + 4..u]).ok_or_else(|| {
                            CoreError::ParseError(format!(
                                "SQLite 索引内部页 {page_no} 载荷长度 varint 截断"
                            ))
                        })?;
                    let payload_len = usize::try_from(payload_len_u64).map_err(|_| {
                        CoreError::ParseError("SQLite 载荷长度溢出".into())
                    })?;
                    let payload =
                        self.read_cell_payload(page, cell_off + 4 + n1, payload_len, false)?;
                    let vals = decode_record(&payload, self.header.encoding)?;
                    state.total_cells = state.total_cells.saturating_add(vals.len().max(1));
                    if state.total_cells > MAX_TABLE_CELLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "SQLite 数据表单元格总数超过上限 {MAX_TABLE_CELLS}"
                        )));
                    }
                    state.records.push((None, vals));
                }
                self.walk_btree_page(right_most, depth + 1, state)?;
                Ok(())
            }
            // Index B-Tree Leaf page (supports WITHOUT ROWID tables)
            0x0A => {
                let ptr_start = hdr_off + 8;
                let ptr_end = ptr_start + cell_count * 2;
                if ptr_end > u {
                    return Err(CoreError::ParseError(format!(
                        "SQLite 索引叶子页 {page_no} 单元指针数组越界"
                    )));
                }
                for i in 0..cell_count {
                    if state.records.len() >= state.max_rows {
                        return Err(CoreError::FileTooLarge(format!(
                            "SQLite 数据表行数超过上限 {} 行",
                            state.max_rows
                        )));
                    }
                    let p = ptr_start + i * 2;
                    let cell_off = usize::from(u16::from_be_bytes([page[p], page[p + 1]]));
                    if cell_off < hdr_off + 8 || cell_off >= u {
                        return Err(CoreError::ParseError(format!(
                            "SQLite 索引叶子页 {page_no} 单元偏移 {cell_off} 非法"
                        )));
                    }
                    let (payload_len_u64, n1) =
                        read_varint(&page[cell_off..u]).ok_or_else(|| {
                            CoreError::ParseError(format!(
                                "SQLite 索引叶子页 {page_no} 载荷长度 varint 截断"
                            ))
                        })?;
                    let payload_len = usize::try_from(payload_len_u64).map_err(|_| {
                        CoreError::ParseError("SQLite 载荷长度溢出".into())
                    })?;
                    let payload =
                        self.read_cell_payload(page, cell_off + n1, payload_len, false)?;
                    let vals = decode_record(&payload, self.header.encoding)?;
                    state.total_cells = state.total_cells.saturating_add(vals.len().max(1));
                    if state.total_cells > MAX_TABLE_CELLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "SQLite 数据表单元格总数超过上限 {MAX_TABLE_CELLS}"
                        )));
                    }
                    state.records.push((None, vals));
                }
                Ok(())
            }
            other => Err(CoreError::ParseError(format!(
                "不支持的 SQLite B-Tree 页面类型 0x{other:02X} (page {page_no})"
            ))),
        }
    }

    /// Loads one table (selected by `table_name`, or the first user table) into a [`LoadedTable`].
    pub fn load_table(&self, table_name: Option<&str>) -> CoreResult<LoadedTable> {
        let sheets = self.table_names();
        if self.tables.is_empty() {
            return Ok(LoadedTable {
                headers: Vec::new(),
                rows: Vec::new(),
                sheets,
                active_sheet: None,
            });
        }

        let schema = table_name
            .and_then(|wanted| self.tables.iter().find(|t| t.name == wanted))
            .unwrap_or(&self.tables[0]);

        let records = self.collect_table_records(schema.rootpage, MAX_TABLE_ROWS)?;
        let max_record_cols = records.iter().map(|(_, vals)| vals.len()).max().unwrap_or(0);
        let mut headers = schema.columns.clone();
        while headers.len() < max_record_cols {
            headers.push(format!("col_{}", headers.len() + 1));
        }
        let col_count = headers.len();

        let mut rows = Vec::with_capacity(records.len());
        for (rowid_opt, vals) in records {
            let mut row = Vec::with_capacity(col_count);
            for ci in 0..col_count {
                let cell = if schema.rowid_alias_col == Some(ci)
                    && matches!(vals.get(ci), None | Some(SqliteValue::Null))
                {
                    rowid_opt.map(|r| r.to_string()).unwrap_or_default()
                } else {
                    vals.get(ci)
                        .map(SqliteValue::to_cell_string)
                        .unwrap_or_default()
                };
                row.push(cell);
            }
            rows.push(row);
        }

        Ok(LoadedTable {
            headers,
            rows,
            sheets,
            active_sheet: Some(schema.name.clone()),
        })
    }
}

/// Lists all user tables defined in a SQLite 3 database byte buffer.
pub fn list_sqlite_tables(bytes: &[u8]) -> CoreResult<Vec<SqliteTableSchema>> {
    let db = SqliteDatabase::parse(bytes.to_vec())?;
    Ok(db.tables)
}

/// Loads a user table from raw SQLite 3 database bytes into a [`LoadedTable`].
pub fn load_sqlite_table_from_bytes(
    bytes: &[u8],
    table_name: Option<&str>,
) -> CoreResult<LoadedTable> {
    let db = SqliteDatabase::parse(bytes.to_vec())?;
    db.load_table(table_name)
}

// ---------------------------------------------------------------------------
// SQLite Schema DDL Diff & Migration SQL Generator
// ---------------------------------------------------------------------------

fn schema_obj_type_order(obj_type: &str) -> u8 {
    match obj_type {
        "table" => 0,
        "view" => 1,
        "index" => 2,
        "trigger" => 3,
        _ => 4,
    }
}

/// Normalizes SQL DDL whitespace and comments outside string/identifier quotes for semantic
/// formatting-insensitive equality comparison.
fn normalize_ddl_for_compare(sql: &str) -> String {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    let bytes = trimmed.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = String::with_capacity(trimmed.len());
    let mut pending_space = false;

    let push_space_if_needed = |out: &mut String, pending: &mut bool| {
        if *pending && !out.is_empty() && !out.ends_with('(') {
            out.push(' ');
        }
        *pending = false;
    };

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            pending_space = true;
            i += 1;
            continue;
        }
        // Line comment `-- ...`
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            pending_space = true;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            pending_space = true;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // Quoted strings or identifiers: copy verbatim
        if matches!(b, b'\'' | b'"' | b'`') {
            push_space_if_needed(&mut out, &mut pending_space);
            let quote = b;
            out.push(quote as char);
            i += 1;
            while i < len {
                if bytes[i] == quote {
                    out.push(quote as char);
                    if i + 1 < len && bytes[i + 1] == quote {
                        out.push(quote as char);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let ch = trimmed[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }
        if b == b'[' {
            push_space_if_needed(&mut out, &mut pending_space);
            out.push('[');
            i += 1;
            while i < len {
                let ch = trimmed[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
                if ch == ']' {
                    break;
                }
            }
            continue;
        }
        match b {
            b'(' => {
                pending_space = false;
                out.push('(');
                i += 1;
            }
            b')' => {
                pending_space = false;
                out.push(')');
                i += 1;
            }
            b',' => {
                out.push(',');
                pending_space = true;
                i += 1;
            }
            _ => {
                push_space_if_needed(&mut out, &mut pending_space);
                let ch = trimmed[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }

    out.trim_end().to_string()
}

/// Extracts `(column_name, raw_column_definition_sql)` pairs from a `CREATE TABLE (...)` DDL.
fn parse_create_table_column_defs(sql: &str) -> Vec<(String, String)> {
    let bytes = sql.as_bytes();
    let len = bytes.len();

    // Locate first top-level `(` outside quotes and comments
    let mut i = 0usize;
    let mut open_pos: Option<usize> = None;
    while i < len {
        let b = bytes[i];
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        if matches!(b, b'\'' | b'"' | b'`') {
            let q = b;
            i += 1;
            while i < len {
                if bytes[i] == q {
                    if i + 1 < len && bytes[i + 1] == q {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if b == b'[' {
            i += 1;
            while i < len && bytes[i] != b']' {
                i += 1;
            }
            i = (i + 1).min(len);
            continue;
        }
        if b == b'(' {
            open_pos = Some(i);
            break;
        }
        i += 1;
    }

    let Some(open_idx) = open_pos else {
        return Vec::new();
    };

    // Split items inside `(...)` at depth 0 commas
    let mut depth = 0usize;
    let mut cur_start = open_idx + 1;
    let mut raw_items: Vec<&str> = Vec::new();
    let mut j = open_idx;
    while j < len {
        let b = bytes[j];
        if b == b'-' && j + 1 < len && bytes[j + 1] == b'-' {
            j += 2;
            while j < len && bytes[j] != b'\n' {
                j += 1;
            }
            continue;
        }
        if b == b'/' && j + 1 < len && bytes[j + 1] == b'*' {
            j += 2;
            while j + 1 < len && !(bytes[j] == b'*' && bytes[j + 1] == b'/') {
                j += 1;
            }
            j = (j + 2).min(len);
            continue;
        }
        if matches!(b, b'\'' | b'"' | b'`') {
            let q = b;
            j += 1;
            while j < len {
                if bytes[j] == q {
                    if j + 1 < len && bytes[j + 1] == q {
                        j += 2;
                        continue;
                    }
                    j += 1;
                    break;
                }
                j += 1;
            }
            continue;
        }
        if b == b'[' {
            j += 1;
            while j < len && bytes[j] != b']' {
                j += 1;
            }
            j = (j + 1).min(len);
            continue;
        }
        if b == b'(' {
            depth += 1;
            j += 1;
            continue;
        }
        if b == b')' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                raw_items.push(&sql[cur_start..j]);
                break;
            }
            j += 1;
            continue;
        }
        if b == b',' && depth == 1 {
            raw_items.push(&sql[cur_start..j]);
            cur_start = j + 1;
            j += 1;
            continue;
        }
        j += 1;
    }

    let mut defs = Vec::new();
    for raw in raw_items {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let tokens = tokenize_sql_body(trimmed);
        let Some(first) = tokens.first() else {
            continue;
        };
        if first.is_punct {
            continue;
        }
        if !first.quoted
            && matches!(
                first.text.to_ascii_uppercase().as_str(),
                "CONSTRAINT" | "PRIMARY" | "UNIQUE" | "CHECK" | "FOREIGN"
            )
        {
            continue;
        }
        defs.push((first.text.clone(), trimmed.to_string()));
    }
    defs
}

fn quote_sql_ident(name: &str) -> String {
    let is_simple = !name.is_empty()
        && (name.as_bytes()[0].is_ascii_alphabetic() || name.as_bytes()[0] == b'_')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !matches!(
            name.to_ascii_uppercase().as_str(),
            "TABLE"
                | "INDEX"
                | "VIEW"
                | "TRIGGER"
                | "SELECT"
                | "FROM"
                | "WHERE"
                | "ORDER"
                | "GROUP"
                | "VALUES"
                | "CREATE"
                | "DROP"
                | "ALTER"
                | "PRIMARY"
                | "KEY"
        );
    if is_simple {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

fn ensure_trailing_semicolon(sql: &str) -> String {
    let trimmed = sql.trim();
    if trimmed.ends_with(';') {
        trimmed.to_string()
    } else {
        format!("{trimmed};")
    }
}

fn generate_migration_sql(items: &[SqliteSchemaDiffItem], left_to_right: bool) -> String {
    let direction_label = if left_to_right {
        "Left -> Right"
    } else {
        "Right -> Left"
    };
    let mut lines: Vec<String> = Vec::new();
    let mut has_changes = false;

    let added_kind = if left_to_right {
        SqliteSchemaDiffKind::RightOnly
    } else {
        SqliteSchemaDiffKind::LeftOnly
    };
    let removed_kind = if left_to_right {
        SqliteSchemaDiffKind::LeftOnly
    } else {
        SqliteSchemaDiffKind::RightOnly
    };

    fn get_src_dst(item: &SqliteSchemaDiffItem, left_to_right: bool) -> (Option<&str>, Option<&str>) {
        if left_to_right {
            (item.left_sql.as_deref(), item.right_sql.as_deref())
        } else {
            (item.right_sql.as_deref(), item.left_sql.as_deref())
        }
    }

    // 1. Newly added tables
    for item in items
        .iter()
        .filter(|it| it.obj_type == "table" && it.status == added_kind)
    {
        if let (_, Some(dst_sql)) = get_src_dst(item, left_to_right) {
            if !dst_sql.trim().is_empty() {
                has_changes = true;
                lines.push(ensure_trailing_semicolon(dst_sql));
            }
        }
    }

    // 2. Modified tables (ALTER TABLE ... ADD COLUMN / commented DROP COLUMN)
    for item in items
        .iter()
        .filter(|it| it.obj_type == "table" && it.status == SqliteSchemaDiffKind::Modified)
    {
        let (src_sql, dst_sql) = get_src_dst(item, left_to_right);
        let src_defs = src_sql.map(parse_create_table_column_defs).unwrap_or_default();
        let dst_defs = dst_sql.map(parse_create_table_column_defs).unwrap_or_default();
        let src_names: HashSet<String> = src_defs
            .iter()
            .map(|(n, _)| n.to_ascii_lowercase())
            .collect();
        let dst_names: HashSet<String> = dst_defs
            .iter()
            .map(|(n, _)| n.to_ascii_lowercase())
            .collect();

        let tbl_ident = quote_sql_ident(&item.name);
        let mut emitted_col_change = false;
        for (col_name, col_def) in &dst_defs {
            if !src_names.contains(&col_name.to_ascii_lowercase()) {
                has_changes = true;
                emitted_col_change = true;
                lines.push(format!("ALTER TABLE {tbl_ident} ADD COLUMN {col_def};"));
            }
        }
        for (col_name, _) in &src_defs {
            if !dst_names.contains(&col_name.to_ascii_lowercase()) {
                has_changes = true;
                emitted_col_change = true;
                lines.push(format!(
                    "-- ALTER TABLE {tbl_ident} DROP COLUMN {}; -- Commented for safety; review before executing",
                    quote_sql_ident(col_name)
                ));
            }
        }
        if !emitted_col_change {
            has_changes = true;
            lines.push(format!(
                "-- Table {tbl_ident} DDL modified (column type/constraint change); review manual rebuild:"
            ));
            if let Some(target) = dst_sql {
                if !target.trim().is_empty() {
                    lines.push(format!("-- {}", ensure_trailing_semicolon(target)));
                }
            }
        }
    }

    // 3. Newly added & modified views, indexes, triggers
    for obj_type in ["view", "index", "trigger"] {
        let kw = obj_type.to_ascii_uppercase();
        for item in items.iter().filter(|it| it.obj_type == obj_type) {
            if item.status == added_kind {
                if let (_, Some(dst_sql)) = get_src_dst(item, left_to_right) {
                    if !dst_sql.trim().is_empty() {
                        has_changes = true;
                        lines.push(ensure_trailing_semicolon(dst_sql));
                    }
                }
            } else if item.status == SqliteSchemaDiffKind::Modified {
                if let (_, Some(dst_sql)) = get_src_dst(item, left_to_right) {
                    if !dst_sql.trim().is_empty() {
                        has_changes = true;
                        lines.push(format!(
                            "-- DROP {kw} IF EXISTS {}; -- Commented for safety; uncomment to replace existing {obj_type}",
                            quote_sql_ident(&item.name)
                        ));
                        lines.push(ensure_trailing_semicolon(dst_sql));
                    }
                }
            }
        }
    }

    // 4. Commented DROP statements for removed objects (reverse dependency order)
    for obj_type in ["trigger", "index", "view", "table"] {
        let kw = obj_type.to_ascii_uppercase();
        for item in items
            .iter()
            .filter(|it| it.obj_type == obj_type && it.status == removed_kind)
        {
            has_changes = true;
            lines.push(format!(
                "-- DROP {kw} IF EXISTS {}; -- Commented for safety; review before executing",
                quote_sql_ident(&item.name)
            ));
        }
    }

    let mut out = format!("-- SQLite Schema Migration ({direction_label})\n");
    if !has_changes {
        out.push_str("-- No schema changes required.\n");
    } else {
        for line in lines {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

/// Compares schema objects of two already-parsed [`SqliteDatabase`] instances and generates
/// reviewable bidirectional migration SQL scripts.
pub fn compare_sqlite_database_schemas(
    left_path: &str,
    right_path: &str,
    left_db: &SqliteDatabase,
    right_db: &SqliteDatabase,
) -> SqliteSchemaDiffResult {
    type ObjKey = (u8, String, String);

    let make_key = |obj: &SqliteSchemaObject| -> ObjKey {
        (
            schema_obj_type_order(&obj.obj_type),
            obj.obj_type.clone(),
            obj.name.to_ascii_lowercase(),
        )
    };

    let mut left_map: BTreeMap<ObjKey, &SqliteSchemaObject> = BTreeMap::new();
    for obj in left_db.schema_objects() {
        left_map.insert(make_key(obj), obj);
    }
    let mut right_map: BTreeMap<ObjKey, &SqliteSchemaObject> = BTreeMap::new();
    for obj in right_db.schema_objects() {
        right_map.insert(make_key(obj), obj);
    }

    let mut all_keys: Vec<ObjKey> = Vec::new();
    let mut seen: HashSet<ObjKey> = HashSet::new();
    for k in left_map.keys().chain(right_map.keys()) {
        if seen.insert(k.clone()) {
            all_keys.push(k.clone());
        }
    }
    all_keys.sort();

    let mut items = Vec::with_capacity(all_keys.len());
    let mut equal_count = 0usize;
    let mut modified_count = 0usize;
    let mut left_only_count = 0usize;
    let mut right_only_count = 0usize;

    for key in all_keys {
        match (left_map.get(&key).copied(), right_map.get(&key).copied()) {
            (Some(l), Some(r)) => {
                let l_norm = normalize_ddl_for_compare(&l.sql);
                let r_norm = normalize_ddl_for_compare(&r.sql);
                if l_norm == r_norm {
                    equal_count += 1;
                    items.push(SqliteSchemaDiffItem {
                        obj_type: l.obj_type.clone(),
                        name: l.name.clone(),
                        tbl_name: l.tbl_name.clone(),
                        status: SqliteSchemaDiffKind::Equal,
                        left_sql: Some(l.sql.clone()),
                        right_sql: Some(r.sql.clone()),
                        added_columns: Vec::new(),
                        removed_columns: Vec::new(),
                    });
                } else {
                    modified_count += 1;
                    let (added_columns, removed_columns) = if l.obj_type == "table" {
                        let (l_cols, _) = parse_create_table_columns(&l.sql);
                        let (r_cols, _) = parse_create_table_columns(&r.sql);
                        let l_set: HashSet<String> =
                            l_cols.iter().map(|c| c.to_ascii_lowercase()).collect();
                        let r_set: HashSet<String> =
                            r_cols.iter().map(|c| c.to_ascii_lowercase()).collect();
                        let added = r_cols
                            .into_iter()
                            .filter(|c| !l_set.contains(&c.to_ascii_lowercase()))
                            .collect();
                        let removed = l_cols
                            .into_iter()
                            .filter(|c| !r_set.contains(&c.to_ascii_lowercase()))
                            .collect();
                        (added, removed)
                    } else {
                        (Vec::new(), Vec::new())
                    };
                    items.push(SqliteSchemaDiffItem {
                        obj_type: l.obj_type.clone(),
                        name: l.name.clone(),
                        tbl_name: l.tbl_name.clone(),
                        status: SqliteSchemaDiffKind::Modified,
                        left_sql: Some(l.sql.clone()),
                        right_sql: Some(r.sql.clone()),
                        added_columns,
                        removed_columns,
                    });
                }
            }
            (Some(l), None) => {
                left_only_count += 1;
                items.push(SqliteSchemaDiffItem {
                    obj_type: l.obj_type.clone(),
                    name: l.name.clone(),
                    tbl_name: l.tbl_name.clone(),
                    status: SqliteSchemaDiffKind::LeftOnly,
                    left_sql: Some(l.sql.clone()),
                    right_sql: None,
                    added_columns: Vec::new(),
                    removed_columns: Vec::new(),
                });
            }
            (None, Some(r)) => {
                right_only_count += 1;
                items.push(SqliteSchemaDiffItem {
                    obj_type: r.obj_type.clone(),
                    name: r.name.clone(),
                    tbl_name: r.tbl_name.clone(),
                    status: SqliteSchemaDiffKind::RightOnly,
                    left_sql: None,
                    right_sql: Some(r.sql.clone()),
                    added_columns: Vec::new(),
                    removed_columns: Vec::new(),
                });
            }
            (None, None) => {}
        }
    }

    let migration_sql_lr = generate_migration_sql(&items, true);
    let migration_sql_rl = generate_migration_sql(&items, false);

    SqliteSchemaDiffResult {
        left_path: left_path.to_string(),
        right_path: right_path.to_string(),
        equal_count,
        modified_count,
        left_only_count,
        right_only_count,
        items,
        migration_sql_lr,
        migration_sql_rl,
    }
}

fn load_sqlite_db_for_schema_diff(path: &Path) -> CoreResult<SqliteDatabase> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_TABLE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过 SQLite 文件大小上限 128 MB",
            path.display()
        )));
    }
    let raw = read_table_file_bounded(path, "架构对比")?;
    SqliteDatabase::parse(raw)
}

/// Compares all schema objects (`table`, `view`, `index`, `trigger`) across two SQLite 3 database
/// files and produces both structured DDL diffs and reviewable bidirectional migration SQL scripts.
pub fn compare_sqlite_schemas(
    left_path: &str,
    right_path: &str,
) -> CoreResult<SqliteSchemaDiffResult> {
    let lp = Path::new(left_path);
    let rp = Path::new(right_path);
    let left_db = load_sqlite_db_for_schema_diff(lp)?;
    let right_db = load_sqlite_db_for_schema_diff(rp)?;
    Ok(compare_sqlite_database_schemas(
        &clean_display_path(lp),
        &clean_display_path(rp),
        &left_db,
        &right_db,
    ))
}

#[cfg(test)]
pub(crate) mod test_fixture {
    use super::*;

    #[derive(Clone)]
    pub(crate) enum FixtureVal {
        Null,
        Int8(i8),
        Int16(i16),
        Int24(i32),
        Int32(i32),
        Int48(i64),
        Int64(i64),
        Float(f64),
        Zero,
        One,
        Blob(Vec<u8>),
        Text(String),
    }

    pub(crate) fn encode_varint(v: u64) -> Vec<u8> {
        if v >= (1u64 << 56) {
            let mut out = Vec::with_capacity(9);
            for shift in (0..8).rev() {
                let bits = ((v >> (8 + shift * 7)) & 0x7f) as u8;
                out.push(bits | 0x80);
            }
            out.push((v & 0xff) as u8);
            return out;
        }
        let mut chunks = Vec::new();
        let mut rem = v;
        chunks.push((rem & 0x7f) as u8);
        rem >>= 7;
        while rem > 0 {
            chunks.push(((rem & 0x7f) as u8) | 0x80);
            rem >>= 7;
        }
        chunks.reverse();
        chunks
    }

    fn encode_text_bytes(s: &str, enc: SqliteTextEncoding) -> Vec<u8> {
        match enc {
            SqliteTextEncoding::Utf8 => s.as_bytes().to_vec(),
            SqliteTextEncoding::Utf16Le => s
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect(),
            SqliteTextEncoding::Utf16Be => s
                .encode_utf16()
                .flat_map(u16::to_be_bytes)
                .collect(),
        }
    }

    pub(crate) fn encode_record(vals: &[FixtureVal], enc: SqliteTextEncoding) -> Vec<u8> {
        let mut st_bytes = Vec::new();
        let mut body = Vec::new();
        for val in vals {
            match val {
                FixtureVal::Null => st_bytes.extend(encode_varint(0)),
                FixtureVal::Int8(v) => {
                    st_bytes.extend(encode_varint(1));
                    body.push(*v as u8);
                }
                FixtureVal::Int16(v) => {
                    st_bytes.extend(encode_varint(2));
                    body.extend_from_slice(&v.to_be_bytes());
                }
                FixtureVal::Int24(v) => {
                    st_bytes.extend(encode_varint(3));
                    body.extend_from_slice(&v.to_be_bytes()[1..4]);
                }
                FixtureVal::Int32(v) => {
                    st_bytes.extend(encode_varint(4));
                    body.extend_from_slice(&v.to_be_bytes());
                }
                FixtureVal::Int48(v) => {
                    st_bytes.extend(encode_varint(5));
                    body.extend_from_slice(&v.to_be_bytes()[2..8]);
                }
                FixtureVal::Int64(v) => {
                    st_bytes.extend(encode_varint(6));
                    body.extend_from_slice(&v.to_be_bytes());
                }
                FixtureVal::Float(v) => {
                    st_bytes.extend(encode_varint(7));
                    body.extend_from_slice(&v.to_be_bytes());
                }
                FixtureVal::Zero => st_bytes.extend(encode_varint(8)),
                FixtureVal::One => st_bytes.extend(encode_varint(9)),
                FixtureVal::Blob(b) => {
                    st_bytes.extend(encode_varint(12 + (b.len() as u64) * 2));
                    body.extend_from_slice(b);
                }
                FixtureVal::Text(s) => {
                    let raw = encode_text_bytes(s, enc);
                    st_bytes.extend(encode_varint(13 + (raw.len() as u64) * 2));
                    body.extend_from_slice(&raw);
                }
            }
        }
        let mut hdr_len = st_bytes.len() + 1;
        loop {
            let vlen = encode_varint(hdr_len as u64).len();
            let candidate = st_bytes.len() + vlen;
            if candidate == hdr_len {
                break;
            }
            hdr_len = candidate;
        }
        let mut rec = encode_varint(hdr_len as u64);
        rec.extend_from_slice(&st_bytes);
        rec.extend_from_slice(&body);
        rec
    }

    pub(crate) struct SqliteTestDbBuilder {
        page_size: usize,
        reserved: u8,
        encoding: SqliteTextEncoding,
        pages: Vec<Vec<u8>>,
    }

    impl SqliteTestDbBuilder {
        pub(crate) fn new(page_size: usize, reserved: u8, encoding: SqliteTextEncoding) -> Self {
            Self {
                page_size,
                reserved,
                encoding,
                pages: vec![vec![0u8; page_size]], // page 1 reserved for header + sqlite_master
            }
        }

        fn usable_size(&self) -> usize {
            self.page_size - usize::from(self.reserved)
        }

        fn alloc_page(&mut self) -> u32 {
            self.pages.push(vec![0u8; self.page_size]);
            self.pages.len() as u32
        }

        pub(crate) fn add_table_leaf_page(&mut self, rows: &[(i64, Vec<FixtureVal>)]) -> u32 {
            let page_no = self.alloc_page();
            self.write_table_leaf_into(page_no, false, rows);
            page_no
        }

        pub(crate) fn add_table_interior_page(
            &mut self,
            left_children: &[(u32, i64)],
            right_most: u32,
        ) -> u32 {
            let page_no = self.alloc_page();
            let u = self.usable_size();
            let mut page = vec![0u8; self.page_size];
            page[0] = 0x05;
            page[3..5].copy_from_slice(&(left_children.len() as u16).to_be_bytes());
            page[8..12].copy_from_slice(&right_most.to_be_bytes());

            let mut content_cursor = u;
            let mut ptrs = Vec::with_capacity(left_children.len());
            for &(child_page, key) in left_children {
                let mut cell = Vec::new();
                cell.extend_from_slice(&child_page.to_be_bytes());
                cell.extend(encode_varint(key as u64));
                content_cursor -= cell.len();
                page[content_cursor..content_cursor + cell.len()].copy_from_slice(&cell);
                ptrs.push(content_cursor as u16);
            }
            let content_start = if content_cursor == 65_536 {
                0u16
            } else {
                content_cursor as u16
            };
            page[5..7].copy_from_slice(&content_start.to_be_bytes());
            for (i, ptr) in ptrs.into_iter().enumerate() {
                let off = 12 + i * 2;
                page[off..off + 2].copy_from_slice(&ptr.to_be_bytes());
            }
            self.pages[(page_no - 1) as usize] = page;
            page_no
        }

        fn write_table_leaf_into(
            &mut self,
            page_no: u32,
            is_page_1: bool,
            rows: &[(i64, Vec<FixtureVal>)],
        ) {
            let u = self.usable_size();
            let x = u - 35;
            let m = ((u - 12) * 32 / 255) - 23;
            let hdr_off = if is_page_1 { SQLITE_HEADER_LEN } else { 0 };
            let mut page = vec![0u8; self.page_size];
            page[hdr_off] = 0x0D;
            page[hdr_off + 3..hdr_off + 5].copy_from_slice(&(rows.len() as u16).to_be_bytes());

            let mut content_cursor = u;
            let mut ptrs = Vec::with_capacity(rows.len());
            for (rowid, vals) in rows {
                let payload = encode_record(vals, self.encoding);
                let p_len = payload.len();
                let mut cell = Vec::new();
                cell.extend(encode_varint(p_len as u64));
                cell.extend(encode_varint(*rowid as u64));
                if p_len <= x {
                    cell.extend_from_slice(&payload);
                } else {
                    let k = m + ((p_len - m) % (u - 4));
                    let local_len = if k <= x { k } else { m };
                    cell.extend_from_slice(&payload[..local_len]);

                    // Build overflow chain
                    let rest = &payload[local_len..];
                    let chunk_cap = u - 4;
                    let chunks: Vec<&[u8]> = rest.chunks(chunk_cap).collect();
                    let mut ov_pages = Vec::with_capacity(chunks.len());
                    for _ in 0..chunks.len() {
                        ov_pages.push(self.alloc_page());
                    }
                    for (ci, chunk) in chunks.into_iter().enumerate() {
                        let cur_p = ov_pages[ci];
                        let next_p = ov_pages.get(ci + 1).copied().unwrap_or(0);
                        let mut ov = vec![0u8; self.page_size];
                        ov[0..4].copy_from_slice(&next_p.to_be_bytes());
                        ov[4..4 + chunk.len()].copy_from_slice(chunk);
                        self.pages[(cur_p - 1) as usize] = ov;
                    }
                    cell.extend_from_slice(&ov_pages[0].to_be_bytes());
                }
                content_cursor -= cell.len();
                assert!(
                    content_cursor >= hdr_off + 8 + rows.len() * 2,
                    "test fixture leaf page overflowed page_size"
                );
                page[content_cursor..content_cursor + cell.len()].copy_from_slice(&cell);
                ptrs.push(content_cursor as u16);
            }
            let content_start = if content_cursor == 65_536 {
                0u16
            } else {
                content_cursor as u16
            };
            page[hdr_off + 5..hdr_off + 7].copy_from_slice(&content_start.to_be_bytes());
            for (i, ptr) in ptrs.into_iter().enumerate() {
                let off = hdr_off + 8 + i * 2;
                page[off..off + 2].copy_from_slice(&ptr.to_be_bytes());
            }
            self.pages[(page_no - 1) as usize] = page;
        }

        pub(crate) fn set_sqlite_master(&mut self, entries: &[(&str, &str, &str, i64, &str)]) {
            let rows: Vec<(i64, Vec<FixtureVal>)> = entries
                .iter()
                .enumerate()
                .map(|(i, &(obj_type, name, tbl_name, rootpage, sql))| {
                    (
                        (i + 1) as i64,
                        vec![
                            FixtureVal::Text(obj_type.to_string()),
                            FixtureVal::Text(name.to_string()),
                            FixtureVal::Text(tbl_name.to_string()),
                            FixtureVal::Int32(rootpage as i32),
                            FixtureVal::Text(sql.to_string()),
                        ],
                    )
                })
                .collect();
            self.write_table_leaf_into(1, true, &rows);
        }

        pub(crate) fn build(mut self) -> Vec<u8> {
            let total_pages = self.pages.len() as u32;
            let p1 = &mut self.pages[0];
            p1[0..16].copy_from_slice(SQLITE_MAGIC);
            let raw_ps: u16 = if self.page_size == 65_536 {
                1
            } else {
                self.page_size as u16
            };
            p1[16..18].copy_from_slice(&raw_ps.to_be_bytes());
            p1[18] = 1;
            p1[19] = 1;
            p1[20] = self.reserved;
            p1[21] = 64;
            p1[22] = 32;
            p1[23] = 32;
            p1[28..32].copy_from_slice(&total_pages.to_be_bytes());
            p1[40..44].copy_from_slice(&1u32.to_be_bytes());
            p1[44..48].copy_from_slice(&4u32.to_be_bytes());
            let enc_code: u32 = match self.encoding {
                SqliteTextEncoding::Utf8 => 1,
                SqliteTextEncoding::Utf16Le => 2,
                SqliteTextEncoding::Utf16Be => 3,
            };
            p1[56..60].copy_from_slice(&enc_code.to_be_bytes());

            let mut out = Vec::with_capacity(self.pages.len() * self.page_size);
            for p in self.pages {
                out.extend_from_slice(&p);
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_fixture::*;
    use super::*;
    use crate::{
        compare_table_files, compare_workbook_sheets, load_table_file_with_options,
        TableCompareOptions,
    };

    #[test]
    fn decodes_sqlite_varints_across_1_to_9_bytes() {
        for &v in &[0u64, 1, 127, 128, 16_383, 16_384, 1_000_000, u64::MAX, (1u64 << 63) + 42] {
            let enc = encode_varint(v);
            let (decoded, consumed) = read_varint(&enc).unwrap();
            assert_eq!(decoded, v);
            assert_eq!(consumed, enc.len());
        }
        assert_eq!(read_varint(&[0x81]), None);
        assert_eq!(read_varint(&[]), None);
    }

    #[test]
    fn parses_complex_create_table_ddl_and_quotes() {
        let sql = r#"
            CREATE TABLE "my (table)" (
                -- leading comment
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                "full ""legal"" name" TEXT NOT NULL /* inline, comment */,
                `email` VARCHAR(255) UNIQUE,
                [created_at] DATETIME DEFAULT (datetime('now')),
                amount DECIMAL(10, 2) CHECK (amount >= 0 AND amount IN (1, 2)),
                "primary" TEXT,
                [check] INT,
                CONSTRAINT uq_mail UNIQUE (`email`),
                FOREIGN KEY (id) REFERENCES parent(id)
            )
        "#;
        let (cols, rowid_col) = parse_create_table_columns(sql);
        assert_eq!(
            cols,
            vec![
                "id",
                "full \"legal\" name",
                "email",
                "created_at",
                "amount",
                "primary",
                "check",
            ]
        );
        assert_eq!(rowid_col, Some(0));

        // Table-level single-column INTEGER PRIMARY KEY
        let (cols2, rowid_col2) = parse_create_table_columns(
            "CREATE TABLE t (uid INTEGER, label TEXT, PRIMARY KEY (uid))",
        );
        assert_eq!(cols2, vec!["uid", "label"]);
        assert_eq!(rowid_col2, Some(0));

        // WITHOUT ROWID disables rowid alias
        let (cols3, rowid_col3) = parse_create_table_columns(
            "CREATE TABLE t (uid INTEGER PRIMARY KEY, label TEXT) WITHOUT ROWID",
        );
        assert_eq!(cols3, vec!["uid", "label"]);
        assert_eq!(rowid_col3, None);
    }

    #[test]
    fn parses_full_sqlite3_binary_with_interior_leaf_overflow_and_all_serial_types() {
        // Use page_size=1024, reserved=16 (usable=1008) so page 1 fits all 5 sqlite_master entries
        // and a ~1560-byte payload spans multiple overflow pages.
        let mut b = SqliteTestDbBuilder::new(1024, 16, SqliteTextEncoding::Utf8);

        let long_blob: Vec<u8> = (0u8..80u8).collect();
        let leaf_a = b.add_table_leaf_page(&[
            (
                10,
                vec![
                    FixtureVal::Null, // rowid alias -> "10"
                    FixtureVal::Text("Alice 爱丽丝".into()),
                    FixtureVal::Int8(-42),
                    FixtureVal::Int16(-1234),
                    FixtureVal::Int24(-100_000),
                    FixtureVal::Int32(2_000_000),
                    FixtureVal::Int48(-50_000_000_000),
                    FixtureVal::Int64(9_000_000_000_000),
                    FixtureVal::Float(98.75),
                    FixtureVal::Zero,
                    FixtureVal::One,
                    FixtureVal::Blob(vec![0xde, 0xad, 0xbe, 0xef]),
                    FixtureVal::Null,
                ],
            ),
            (
                20,
                vec![
                    FixtureVal::Null, // rowid alias -> "20"
                    FixtureVal::Text("Bob".into()),
                    FixtureVal::Int8(7),
                    FixtureVal::Int16(512),
                    FixtureVal::Int24(77_777),
                    FixtureVal::Int32(-99),
                    FixtureVal::Int48(123_456_789_012),
                    FixtureVal::Int64(-7_654_321_098_765),
                    FixtureVal::Float(-0.0),
                    FixtureVal::One,
                    FixtureVal::Zero,
                    FixtureVal::Blob(long_blob),
                    FixtureVal::Text("note-b".into()),
                ],
            ),
        ]);

        let leaf_b = b.add_table_leaf_page(&[(
            30,
            vec![
                FixtureVal::Null, // rowid alias -> "30"
                FixtureVal::Text("Carol".into()),
                FixtureVal::Int8(1),
                FixtureVal::Int16(2),
                FixtureVal::Int24(3),
                FixtureVal::Int32(4),
                FixtureVal::Int48(5),
                FixtureVal::Int64(6),
                FixtureVal::Float(3.5),
                FixtureVal::Zero,
                FixtureVal::One,
                FixtureVal::Blob(vec![]),
                FixtureVal::Text("third".into()),
            ],
        )]);

        // Interior page splits leaf_a (rowid <= 20) and leaf_b (rowid > 20)
        let metrics_root = b.add_table_interior_page(&[(leaf_a, 20)], leaf_b);

        // Second table with a long string spanning multiple overflow pages!
        let big_note = "OverflowData-".repeat(120); // 1560 bytes > usable 1008
        let orders_root = b.add_table_leaf_page(&[
            (
                1,
                vec![
                    FixtureVal::Int8(101),
                    FixtureVal::Text(big_note.clone()),
                    FixtureVal::Float(199.95),
                ],
            ),
            (
                2,
                vec![
                    FixtureVal::Int8(102),
                    FixtureVal::Text("short".into()),
                    FixtureVal::Float(50.0),
                ],
            ),
        ]);

        let metrics_sql = "CREATE TABLE metrics (\
            id INTEGER PRIMARY KEY, \
            \"user name\" TEXT, \
            i8 INT, i16 INT, i24 INT, i32 INT, i48 INT, i64 INT, \
            score REAL, flag0 INT, flag1 INT, `raw_blob` BLOB, [note] TEXT)";
        // Intentionally omit SQL for `orders` to test col_1..N fallback? Wait: let's test both!
        let orders_sql = "CREATE TABLE orders (order_id INT, memo TEXT, total REAL)";

        let no_sql_root = b.add_table_leaf_page(&[(
            1,
            vec![FixtureVal::Text("x".into()), FixtureVal::Int8(9)],
        )]);

        b.set_sqlite_master(&[
            (
                "table",
                "sqlite_sequence",
                "sqlite_sequence",
                2,
                "CREATE TABLE sqlite_sequence(name,seq)",
            ),
            (
                "index",
                "idx_orders_id",
                "orders",
                2,
                "CREATE INDEX idx_orders_id ON orders(order_id)",
            ),
            ("table", "metrics", "metrics", i64::from(metrics_root), metrics_sql),
            ("table", "orders", "orders", i64::from(orders_root), orders_sql),
            ("table", "fallback_tbl", "fallback_tbl", i64::from(no_sql_root), ""),
        ]);

        let bytes = b.build();
        assert!(is_sqlite_magic(&bytes));

        let db = SqliteDatabase::parse(bytes.clone()).unwrap();
        assert_eq!(db.page_size(), 1024);
        assert_eq!(db.usable_size(), 1008);
        assert_eq!(db.table_names(), vec!["metrics", "orders", "fallback_tbl"]);

        let metrics = db.load_table(Some("metrics")).unwrap();
        assert_eq!(metrics.active_sheet.as_deref(), Some("metrics"));
        assert_eq!(metrics.sheets, vec!["metrics", "orders", "fallback_tbl"]);
        assert_eq!(metrics.headers[0], "id");
        assert_eq!(metrics.headers[1], "user name");
        assert_eq!(metrics.headers[11], "raw_blob");
        assert_eq!(metrics.headers[12], "note");
        assert_eq!(metrics.rows.len(), 3);

        // Row 0 checks all signed BE integer widths, float, 0/1, hex blob, NULL, and rowid alias
        assert_eq!(metrics.rows[0][0], "10");
        assert_eq!(metrics.rows[0][1], "Alice 爱丽丝");
        assert_eq!(metrics.rows[0][2], "-42");
        assert_eq!(metrics.rows[0][3], "-1234");
        assert_eq!(metrics.rows[0][4], "-100000");
        assert_eq!(metrics.rows[0][5], "2000000");
        assert_eq!(metrics.rows[0][6], "-50000000000");
        assert_eq!(metrics.rows[0][7], "9000000000000");
        assert_eq!(metrics.rows[0][8], "98.75");
        assert_eq!(metrics.rows[0][9], "0");
        assert_eq!(metrics.rows[0][10], "1");
        assert_eq!(metrics.rows[0][11], "0xdeadbeef");
        assert_eq!(metrics.rows[0][12], "");

        // Row 1 checks >64B blob preview truncation (`0x` + 128 hex chars + `...`) & `-0.0` -> `"0"`
        assert_eq!(metrics.rows[1][0], "20");
        assert_eq!(metrics.rows[1][8], "0");
        assert!(metrics.rows[1][11].starts_with("0x00010203"));
        assert!(metrics.rows[1][11].ends_with("..."));
        assert_eq!(metrics.rows[1][11].len(), 2 + 64 * 2 + 3);

        // Row 2 came from second leaf page via interior page traversal
        assert_eq!(metrics.rows[2][0], "30");
        assert_eq!(metrics.rows[2][1], "Carol");
        assert_eq!(metrics.rows[2][11], "0x");

        // Overflow chain verification on `orders`
        let orders = load_sqlite_table_from_bytes(&bytes, Some("orders")).unwrap();
        assert_eq!(orders.headers, vec!["order_id", "memo", "total"]);
        assert_eq!(orders.rows.len(), 2);
        assert_eq!(orders.rows[0][0], "101");
        assert_eq!(orders.rows[0][1], big_note);
        assert_eq!(orders.rows[0][2], "199.95");
        assert_eq!(orders.rows[1][2], "50");

        // Fallback col_1..N when SQL is absent
        let fb = db.load_table(Some("fallback_tbl")).unwrap();
        assert_eq!(fb.headers, vec!["col_1", "col_2"]);
        assert_eq!(fb.rows, vec![vec!["x", "9"]]);
    }

    #[test]
    fn supports_utf16le_utf16be_and_65536_page_size() {
        for (enc, ps) in [
            (SqliteTextEncoding::Utf16Le, 1024usize),
            (SqliteTextEncoding::Utf16Be, 65_536usize),
        ] {
            let mut b = SqliteTestDbBuilder::new(ps, 0, enc);
            let root = b.add_table_leaf_page(&[(
                1,
                vec![FixtureVal::Text("你好 SQLite".into()), FixtureVal::Int16(42)],
            )]);
            b.set_sqlite_master(&[(
                "table",
                "items",
                "items",
                i64::from(root),
                "CREATE TABLE items (label TEXT, qty INT)",
            )]);
            let bytes = b.build();
            let db = SqliteDatabase::parse(bytes).unwrap();
            assert_eq!(db.page_size(), ps);
            assert_eq!(db.text_encoding(), enc);
            let tbl = db.load_table(None).unwrap();
            assert_eq!(tbl.headers, vec!["label", "qty"]);
            assert_eq!(tbl.rows, vec![vec!["你好 SQLite", "42"]]);
        }
    }

    #[test]
    fn detects_btree_cycle_and_invalid_magic_safely() {
        assert!(SqliteDatabase::parse(b"not a sqlite file".to_vec()).is_err());

        // Build a DB whose table root interior page points back to itself (cycle!)
        let mut b = SqliteTestDbBuilder::new(512, 0, SqliteTextEncoding::Utf8);
        let cycle_root = b.add_table_interior_page(&[(2, 1)], 2);
        b.set_sqlite_master(&[(
            "table",
            "loop_tbl",
            "loop_tbl",
            i64::from(cycle_root),
            "CREATE TABLE loop_tbl (a INT)",
        )]);
        let db = SqliteDatabase::parse(b.build()).unwrap();
        let err = db.load_table(Some("loop_tbl")).unwrap_err();
        assert!(err.to_string().contains("cycle"), "unexpected err: {err}");
    }

    #[test]
    fn end_to_end_sqlite_file_compare_and_multi_table_workbook_overview() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_sqlite_e2e_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let left_path = tmp.join("left.sqlite3");
        let right_path = tmp.join("right.db");

        // Left DB: users (same), products (diff), legacy (leftOnly)
        let mut lb = SqliteTestDbBuilder::new(1024, 0, SqliteTextEncoding::Utf8);
        let l_users = lb.add_table_leaf_page(&[
            (1, vec![FixtureVal::Null, FixtureVal::Text("Alice".into())]),
            (2, vec![FixtureVal::Null, FixtureVal::Text("Bob".into())]),
        ]);
        let l_products = lb.add_table_leaf_page(&[
            (1, vec![FixtureVal::Int8(1), FixtureVal::Text("Pen".into()), FixtureVal::Float(2.5)]),
            (2, vec![FixtureVal::Int8(2), FixtureVal::Text("Book".into()), FixtureVal::Float(15.0)]),
        ]);
        let l_legacy = lb.add_table_leaf_page(&[(1, vec![FixtureVal::Text("old".into())])]);
        lb.set_sqlite_master(&[
            ("table", "users", "users", i64::from(l_users), "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)"),
            ("table", "products", "products", i64::from(l_products), "CREATE TABLE products (id INT, title TEXT, price REAL)"),
            ("table", "legacy", "legacy", i64::from(l_legacy), "CREATE TABLE legacy (tag TEXT)"),
        ]);
        std::fs::write(&left_path, lb.build()).unwrap();

        // Right DB: users (identical), products (price modified + 1 added), audit (rightOnly)
        let mut rb = SqliteTestDbBuilder::new(1024, 0, SqliteTextEncoding::Utf8);
        let r_users = rb.add_table_leaf_page(&[
            (1, vec![FixtureVal::Null, FixtureVal::Text("Alice".into())]),
            (2, vec![FixtureVal::Null, FixtureVal::Text("Bob".into())]),
        ]);
        let r_products = rb.add_table_leaf_page(&[
            (1, vec![FixtureVal::Int8(1), FixtureVal::Text("Pen".into()), FixtureVal::Float(3.0)]),
            (2, vec![FixtureVal::Int8(2), FixtureVal::Text("Book".into()), FixtureVal::Float(15.0)]),
            (3, vec![FixtureVal::Int8(3), FixtureVal::Text("Lamp".into()), FixtureVal::Float(42.0)]),
        ]);
        let r_audit = rb.add_table_leaf_page(&[(1, vec![FixtureVal::Text("ok".into())])]);
        rb.set_sqlite_master(&[
            ("table", "users", "users", i64::from(r_users), "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)"),
            ("table", "products", "products", i64::from(r_products), "CREATE TABLE products (id INT, title TEXT, price REAL)"),
            ("table", "audit", "audit", i64::from(r_audit), "CREATE TABLE audit (msg TEXT)"),
        ]);
        std::fs::write(&right_path, rb.build()).unwrap();

        // Direct load_table_file_with_options
        let loaded = load_table_file_with_options(&left_path, Some("products"), None, true, false).unwrap();
        assert_eq!(loaded.active_sheet.as_deref(), Some("products"));
        assert_eq!(loaded.sheets, vec!["users", "products", "legacy"]);
        assert_eq!(loaded.rows.len(), 2);

        // compare_table_files selecting `products`
        let opts = TableCompareOptions {
            left_sheet: Some("products".into()),
            right_sheet: Some("products".into()),
            key_columns: vec![0],
            ..Default::default()
        };
        let cmp = compare_table_files(&left_path, &right_path, &opts).unwrap();
        assert_eq!(cmp.left_sheets, vec!["users", "products", "legacy"]);
        assert_eq!(cmp.right_sheets, vec!["users", "products", "audit"]);
        assert_eq!(cmp.stats.same_rows, 1);
        assert_eq!(cmp.stats.diff_rows, 1);
        assert_eq!(cmp.stats.right_only_rows, 1);
        // Column summary on price (col 2): left=17.5, right=60.0, delta=+42.5
        assert_eq!(cmp.column_summaries[2].left_sum, Some(17.5));
        assert_eq!(cmp.column_summaries[2].right_sum, Some(60.0));
        assert_eq!(cmp.column_summaries[2].sum_delta, Some(42.5));

        // compare_workbook_sheets across all tables
        let overview =
            compare_workbook_sheets(&left_path, &right_path, &TableCompareOptions::default())
                .unwrap();
        assert_eq!(overview.len(), 4);
        assert_eq!(overview[0].sheet_name, "users");
        assert_eq!(overview[0].status, "equal");
        assert_eq!(overview[1].sheet_name, "products");
        assert_eq!(overview[1].status, "modified");
        assert_eq!(overview[1].diff_rows, 2);
        assert_eq!(overview[2].sheet_name, "legacy");
        assert_eq!(overview[2].status, "leftOnly");
        assert_eq!(overview[3].sheet_name, "audit");
        assert_eq!(overview[3].status, "rightOnly");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compares_sqlite_schemas_for_tables_views_indexes_triggers_and_generates_migration_sql() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_sqlite_schema_diff_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let left_path = tmp.join("schema_left.sqlite3");
        let right_path = tmp.join("schema_right.sqlite3");

        // Left DB: users (modified), settings (equal despite whitespace diffs), legacy (leftOnly),
        // view v_active (modified), index idx_users_name (leftOnly), trigger trg_audit (equal)
        let mut lb = SqliteTestDbBuilder::new(2048, 0, SqliteTextEncoding::Utf8);
        let l_users_root = lb.add_table_leaf_page(&[]);
        let l_settings_root = lb.add_table_leaf_page(&[]);
        let l_legacy_root = lb.add_table_leaf_page(&[]);
        lb.set_sqlite_master(&[
            (
                "table",
                "sqlite_sequence",
                "sqlite_sequence",
                2,
                "CREATE TABLE sqlite_sequence(name,seq)",
            ),
            (
                "table",
                "users",
                "users",
                i64::from(l_users_root),
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, old_flag INT)",
            ),
            (
                "table",
                "settings",
                "settings",
                i64::from(l_settings_root),
                "CREATE TABLE settings (\n  k TEXT PRIMARY KEY,\n  v TEXT\n)",
            ),
            (
                "table",
                "legacy",
                "legacy",
                i64::from(l_legacy_root),
                "CREATE TABLE legacy (id INT)",
            ),
            (
                "view",
                "v_active",
                "v_active",
                0,
                "CREATE VIEW v_active AS SELECT id, name FROM users",
            ),
            (
                "index",
                "idx_users_name",
                "users",
                2,
                "CREATE INDEX idx_users_name ON users(name)",
            ),
            (
                "trigger",
                "trg_audit",
                "users",
                0,
                "CREATE TRIGGER trg_audit AFTER INSERT ON users BEGIN SELECT 1; END",
            ),
        ]);
        std::fs::write(&left_path, lb.build()).unwrap();

        // Right DB: users (added email & created_at, dropped old_flag), settings (same DDL with diff spacing),
        // orders (rightOnly), v_active (modified), idx_users_email (rightOnly), trg_audit (equal), trg_orders (rightOnly)
        let mut rb = SqliteTestDbBuilder::new(2048, 0, SqliteTextEncoding::Utf8);
        let r_users_root = rb.add_table_leaf_page(&[]);
        let r_settings_root = rb.add_table_leaf_page(&[]);
        let r_orders_root = rb.add_table_leaf_page(&[]);
        rb.set_sqlite_master(&[
            (
                "table",
                "users",
                "users",
                i64::from(r_users_root),
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT DEFAULT '', created_at DATETIME)",
            ),
            (
                "table",
                "settings",
                "settings",
                i64::from(r_settings_root),
                "CREATE TABLE settings(k TEXT PRIMARY KEY, v TEXT);",
            ),
            (
                "table",
                "orders",
                "orders",
                i64::from(r_orders_root),
                "CREATE TABLE orders (order_id INTEGER PRIMARY KEY, total REAL NOT NULL)",
            ),
            (
                "view",
                "v_active",
                "v_active",
                0,
                "CREATE VIEW v_active AS SELECT id, name, email FROM users",
            ),
            (
                "index",
                "idx_users_email",
                "users",
                2,
                "CREATE UNIQUE INDEX idx_users_email ON users(email)",
            ),
            (
                "trigger",
                "trg_audit",
                "users",
                0,
                "CREATE TRIGGER trg_audit AFTER INSERT ON users BEGIN SELECT 1; END;",
            ),
            (
                "trigger",
                "trg_orders",
                "orders",
                0,
                "CREATE TRIGGER trg_orders AFTER INSERT ON orders BEGIN SELECT 2; END",
            ),
        ]);
        std::fs::write(&right_path, rb.build()).unwrap();

        let diff = compare_sqlite_schemas(
            left_path.to_str().unwrap(),
            right_path.to_str().unwrap(),
        )
        .unwrap();

        assert_eq!(diff.equal_count, 2); // settings, trg_audit
        assert_eq!(diff.modified_count, 2); // users, v_active
        assert_eq!(diff.left_only_count, 2); // legacy, idx_users_name
        assert_eq!(diff.right_only_count, 3); // orders, idx_users_email, trg_orders
        assert_eq!(diff.items.len(), 9);

        let users_item = diff
            .items
            .iter()
            .find(|i| i.obj_type == "table" && i.name == "users")
            .unwrap();
        assert_eq!(users_item.status, SqliteSchemaDiffKind::Modified);
        assert_eq!(users_item.added_columns, vec!["email", "created_at"]);
        assert_eq!(users_item.removed_columns, vec!["old_flag"]);

        let settings_item = diff
            .items
            .iter()
            .find(|i| i.obj_type == "table" && i.name == "settings")
            .unwrap();
        assert_eq!(settings_item.status, SqliteSchemaDiffKind::Equal);

        // Migration SQL Left -> Right
        assert!(diff.migration_sql_lr.contains("CREATE TABLE orders"));
        assert!(
            diff.migration_sql_lr
                .contains("ALTER TABLE users ADD COLUMN email TEXT DEFAULT '';")
        );
        assert!(
            diff.migration_sql_lr
                .contains("ALTER TABLE users ADD COLUMN created_at DATETIME;")
        );
        assert!(
            diff.migration_sql_lr
                .contains("-- ALTER TABLE users DROP COLUMN old_flag;")
        );
        assert!(diff.migration_sql_lr.contains("-- DROP VIEW IF EXISTS v_active;"));
        assert!(diff.migration_sql_lr.contains("CREATE VIEW v_active AS SELECT id, name, email FROM users;"));
        assert!(diff.migration_sql_lr.contains("CREATE UNIQUE INDEX idx_users_email ON users(email);"));
        assert!(diff.migration_sql_lr.contains("CREATE TRIGGER trg_orders"));
        assert!(diff.migration_sql_lr.contains("-- DROP INDEX IF EXISTS idx_users_name;"));
        assert!(diff.migration_sql_lr.contains("-- DROP TABLE IF EXISTS legacy;"));

        // Migration SQL Right -> Left (reverse)
        assert!(diff.migration_sql_rl.contains("CREATE TABLE legacy"));
        assert!(
            diff.migration_sql_rl
                .contains("ALTER TABLE users ADD COLUMN old_flag INT;")
        );
        assert!(
            diff.migration_sql_rl
                .contains("-- ALTER TABLE users DROP COLUMN email;")
        );
        assert!(diff.migration_sql_rl.contains("CREATE INDEX idx_users_name ON users(name);"));
        assert!(diff.migration_sql_rl.contains("-- DROP TRIGGER IF EXISTS trg_orders;"));
        assert!(diff.migration_sql_rl.contains("-- DROP INDEX IF EXISTS idx_users_email;"));
        assert!(diff.migration_sql_rl.contains("-- DROP TABLE IF EXISTS orders;"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
