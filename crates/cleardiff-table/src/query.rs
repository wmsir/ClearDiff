use std::collections::BTreeMap;

use cleardiff_core::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};

use crate::{parse_flexible_number, TableCompareResult};

/// Maximum number of distinct groups returned by [`compute_table_group_by`].
pub const MAX_GROUP_BY_GROUPS: usize = 10_000;

const MAX_FILTER_EXPR_BYTES: usize = 16 * 1024;
const MAX_FILTER_EXPR_DEPTH: usize = 64;

// ---------------------------------------------------------------------------
// Safe zero-eval recursive-descent table filter expression evaluator
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Token {
    // Logical
    And,
    Or,
    Not,
    LParen,
    RParen,
    // Comparison operators
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Contains,
    StartsWith,
    EndsWith,
    // Atoms
    ColIndex(usize),
    Ident(String),
    SingleQuoted(String),
    DoubleQuoted(String),
    Number(f64, String),
}

fn tokenize_filter_expr(expr: &str) -> Result<Vec<Token>, String> {
    if expr.len() > MAX_FILTER_EXPR_BYTES {
        return Err(format!(
            "Filter expression exceeds maximum length of {MAX_FILTER_EXPR_BYTES} bytes"
        ));
    }
    let bytes = expr.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            b'&' => {
                if i + 1 < len && bytes[i + 1] == b'&' {
                    tokens.push(Token::And);
                    i += 2;
                } else {
                    return Err(format!(
                        "Unexpected '&' at position {i} (use '&&' or 'AND')"
                    ));
                }
            }
            b'|' => {
                if i + 1 < len && bytes[i + 1] == b'|' {
                    tokens.push(Token::Or);
                    i += 2;
                } else {
                    return Err(format!(
                        "Unexpected '|' at position {i} (use '||' or 'OR')"
                    ));
                }
            }
            b'=' => {
                if i + 1 < len && bytes[i + 1] == b'=' {
                    if i + 2 < len && bytes[i + 2] == b'=' {
                        return Err(format!(
                            "Unsupported operator '===' at position {i} (use '==')"
                        ));
                    }
                    tokens.push(Token::Eq);
                    i += 2;
                } else {
                    return Err(format!(
                        "Unexpected '=' at position {i} (use '==' for equality)"
                    ));
                }
            }
            b'!' => {
                if i + 1 < len && bytes[i + 1] == b'=' {
                    if i + 2 < len && bytes[i + 2] == b'=' {
                        return Err(format!(
                            "Unsupported operator '!==' at position {i} (use '!=')"
                        ));
                    }
                    tokens.push(Token::Ne);
                    i += 2;
                } else {
                    tokens.push(Token::Not);
                    i += 1;
                }
            }
            b'>' => {
                if i + 1 < len && bytes[i + 1] == b'=' {
                    tokens.push(Token::Ge);
                    i += 2;
                } else {
                    tokens.push(Token::Gt);
                    i += 1;
                }
            }
            b'<' => {
                if i + 1 < len && bytes[i + 1] == b'=' {
                    tokens.push(Token::Le);
                    i += 2;
                } else {
                    tokens.push(Token::Lt);
                    i += 1;
                }
            }
            b'\'' | b'"' => {
                let quote = b;
                let start = i;
                i += 1;
                let mut buf = String::new();
                let mut closed = false;
                while i < len {
                    let cur = bytes[i];
                    if cur == b'\\' && i + 1 < len {
                        let next = bytes[i + 1];
                        match next {
                            b'n' => buf.push('\n'),
                            b'r' => buf.push('\r'),
                            b't' => buf.push('\t'),
                            b'\\' => buf.push('\\'),
                            b'\'' => buf.push('\''),
                            b'"' => buf.push('"'),
                            _ => {
                                buf.push('\\');
                                let ch = expr[i + 1..].chars().next().unwrap_or('\0');
                                buf.push(ch);
                                i += 1 + ch.len_utf8();
                                continue;
                            }
                        }
                        i += 2;
                        continue;
                    }
                    if cur == quote {
                        if quote == b'\'' && i + 1 < len && bytes[i + 1] == b'\'' {
                            buf.push('\'');
                            i += 2;
                            continue;
                        }
                        i += 1;
                        closed = true;
                        break;
                    }
                    let ch = expr[i..].chars().next().unwrap_or('\0');
                    buf.push(ch);
                    i += ch.len_utf8();
                }
                if !closed {
                    return Err(format!(
                        "Unterminated string literal starting at position {start}"
                    ));
                }
                if quote == b'\'' {
                    tokens.push(Token::SingleQuoted(buf));
                } else {
                    tokens.push(Token::DoubleQuoted(buf));
                }
            }
            b'$' => {
                let start = i;
                i += 1;
                let digit_start = i;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i == digit_start {
                    return Err(format!(
                        "Expected 1-based column index after '$' at position {start}"
                    ));
                }
                let idx = expr[digit_start..i]
                    .parse::<usize>()
                    .map_err(|_| format!("Invalid column index at position {start}"))?;
                if idx == 0 {
                    return Err(format!(
                        "Column index '$0' at position {start} is invalid (columns are 1-based)"
                    ));
                }
                tokens.push(Token::ColIndex(idx));
            }
            b'0'..=b'9' => {
                let (num, raw, next_i) = lex_number(expr, i)?;
                tokens.push(Token::Number(num, raw));
                i = next_i;
            }
            b'+' | b'-' => {
                let next_is_digit = i + 1 < len
                    && (bytes[i + 1].is_ascii_digit()
                        || (bytes[i + 1] == b'.'
                            && i + 2 < len
                            && bytes[i + 2].is_ascii_digit()));
                if next_is_digit {
                    let (num, raw, next_i) = lex_number(expr, i)?;
                    tokens.push(Token::Number(num, raw));
                    i = next_i;
                } else {
                    return Err(format!(
                        "Unexpected '{}' at position {i}",
                        b as char
                    ));
                }
            }
            b'.' if i + 1 < len && bytes[i + 1].is_ascii_digit() => {
                let (num, raw, next_i) = lex_number(expr, i)?;
                tokens.push(Token::Number(num, raw));
                i = next_i;
            }
            _ => {
                let ch = expr[i..].chars().next().unwrap_or('\0');
                if ch.is_alphabetic() || ch == '_' {
                    let start = i;
                    i += ch.len_utf8();
                    while i < len {
                        let c = expr[i..].chars().next().unwrap_or('\0');
                        if c.is_alphanumeric() || c == '_' {
                            i += c.len_utf8();
                        } else {
                            break;
                        }
                    }
                    let word = &expr[start..i];
                    if word.eq_ignore_ascii_case("and") {
                        tokens.push(Token::And);
                    } else if word.eq_ignore_ascii_case("or") {
                        tokens.push(Token::Or);
                    } else if word.eq_ignore_ascii_case("not") {
                        tokens.push(Token::Not);
                    } else if word.eq_ignore_ascii_case("contains") {
                        tokens.push(Token::Contains);
                    } else if word.eq_ignore_ascii_case("startswith") {
                        tokens.push(Token::StartsWith);
                    } else if word.eq_ignore_ascii_case("endswith") {
                        tokens.push(Token::EndsWith);
                    } else {
                        tokens.push(Token::Ident(word.to_string()));
                    }
                } else {
                    return Err(format!("Unexpected character '{ch}' at position {i}"));
                }
            }
        }
    }

    Ok(tokens)
}

fn lex_number(expr: &str, start: usize) -> Result<(f64, String, usize), String> {
    let bytes = expr.as_bytes();
    let len = bytes.len();
    let mut i = start;
    if i < len && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut saw_digit = false;
    while i < len && bytes[i].is_ascii_digit() {
        saw_digit = true;
        i += 1;
    }
    if i < len && bytes[i] == b'.' {
        i += 1;
        while i < len && bytes[i].is_ascii_digit() {
            saw_digit = true;
            i += 1;
        }
    }
    if !saw_digit {
        return Err(format!("Invalid numeric literal at position {start}"));
    }
    if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < len && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < len && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return Err(format!(
                "Invalid exponent in numeric literal at position {start}"
            ));
        }
    }
    // Reject trailing identifier letters glued directly onto a number (e.g. `123abc`).
    if i < len {
        let next_ch = expr[i..].chars().next().unwrap_or('\0');
        if next_ch.is_alphabetic() || next_ch == '_' || next_ch == '.' {
            return Err(format!(
                "Invalid numeric literal '{}' at position {start}",
                &expr[start..=i]
            ));
        }
    }
    let raw = &expr[start..i];
    let val = raw
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("Invalid numeric literal '{raw}' at position {start}"))?;
    Ok((val, raw.to_string(), i))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CmpOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Contains,
    StartsWith,
    EndsWith,
}

#[derive(Debug, Clone)]
enum Operand {
    ColIndex(usize),
    Ident(String),
    SingleQuoted(String),
    DoubleQuoted(String),
    Number(f64, String),
}

#[derive(Debug, Clone)]
enum FilterNode {
    Or(Box<FilterNode>, Box<FilterNode>),
    And(Box<FilterNode>, Box<FilterNode>),
    Not(Box<FilterNode>),
    Compare {
        lhs: Operand,
        op: CmpOp,
        rhs: Operand,
    },
    BoolLit(bool),
}

/// Pre-parsed table filter expression AST that can be evaluated repeatedly across many rows.
#[derive(Debug, Clone)]
pub struct CompiledTableFilter {
    root: FilterNode,
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn parse_or(&mut self, depth: usize) -> Result<FilterNode, String> {
        if depth > MAX_FILTER_EXPR_DEPTH {
            return Err("Filter expression exceeds maximum nesting depth".to_string());
        }
        let mut lhs = self.parse_and(depth + 1)?;
        while matches!(self.peek(), Some(Token::Or)) {
            self.next();
            let rhs = self.parse_and(depth + 1)?;
            lhs = FilterNode::Or(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self, depth: usize) -> Result<FilterNode, String> {
        if depth > MAX_FILTER_EXPR_DEPTH {
            return Err("Filter expression exceeds maximum nesting depth".to_string());
        }
        let mut lhs = self.parse_not(depth + 1)?;
        while matches!(self.peek(), Some(Token::And)) {
            self.next();
            let rhs = self.parse_not(depth + 1)?;
            lhs = FilterNode::And(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_not(&mut self, depth: usize) -> Result<FilterNode, String> {
        if depth > MAX_FILTER_EXPR_DEPTH {
            return Err("Filter expression exceeds maximum nesting depth".to_string());
        }
        if matches!(self.peek(), Some(Token::Not)) {
            self.next();
            let inner = self.parse_not(depth + 1)?;
            return Ok(FilterNode::Not(Box::new(inner)));
        }
        self.parse_primary(depth + 1)
    }

    fn parse_primary(&mut self, depth: usize) -> Result<FilterNode, String> {
        if depth > MAX_FILTER_EXPR_DEPTH {
            return Err("Filter expression exceeds maximum nesting depth".to_string());
        }
        if matches!(self.peek(), Some(Token::LParen)) {
            self.next();
            if matches!(self.peek(), Some(Token::RParen)) {
                return Err("Empty parentheses '()' in filter expression".to_string());
            }
            let inner = self.parse_or(depth + 1)?;
            match self.next() {
                Some(Token::RParen) => return Ok(inner),
                _ => return Err("Missing closing ')' in filter expression".to_string()),
            }
        }

        let lhs = self.parse_operand()?;
        if let Some(op) = self.try_parse_cmp_op() {
            let rhs = self.parse_operand()?;
            return Ok(FilterNode::Compare { lhs, op, rhs });
        }

        // Allow standalone boolean literals `true` / `false`.
        if let Operand::Ident(ref name) = lhs {
            if name.eq_ignore_ascii_case("true") {
                return Ok(FilterNode::BoolLit(true));
            }
            if name.eq_ignore_ascii_case("false") {
                return Ok(FilterNode::BoolLit(false));
            }
        }

        Err(
            "Expected comparison operator (==, !=, >, >=, <, <=, contains, startswith, endswith)"
                .to_string(),
        )
    }

    fn try_parse_cmp_op(&mut self) -> Option<CmpOp> {
        let op = match self.peek()? {
            Token::Eq => CmpOp::Eq,
            Token::Ne => CmpOp::Ne,
            Token::Gt => CmpOp::Gt,
            Token::Ge => CmpOp::Ge,
            Token::Lt => CmpOp::Lt,
            Token::Le => CmpOp::Le,
            Token::Contains => CmpOp::Contains,
            Token::StartsWith => CmpOp::StartsWith,
            Token::EndsWith => CmpOp::EndsWith,
            _ => return None,
        };
        self.next();
        Some(op)
    }

    fn parse_operand(&mut self) -> Result<Operand, String> {
        match self.next() {
            Some(Token::ColIndex(idx)) => Ok(Operand::ColIndex(idx)),
            Some(Token::Ident(name)) => Ok(Operand::Ident(name)),
            Some(Token::SingleQuoted(s)) => Ok(Operand::SingleQuoted(s)),
            Some(Token::DoubleQuoted(s)) => Ok(Operand::DoubleQuoted(s)),
            Some(Token::Number(n, raw)) => Ok(Operand::Number(n, raw)),
            Some(other) => Err(format!(
                "Expected column reference or literal, found {other:?}"
            )),
            None => Err("Unexpected end of filter expression".to_string()),
        }
    }
}

/// Compiles a table filter expression into a reusable AST without evaluating any external code.
pub fn compile_table_filter_expr(expr: &str) -> Result<CompiledTableFilter, String> {
    if expr.trim().is_empty() {
        return Err("Filter expression is empty".to_string());
    }
    let tokens = tokenize_filter_expr(expr)?;
    if tokens.is_empty() {
        return Err("Filter expression is empty".to_string());
    }
    let mut parser = Parser { tokens, pos: 0 };
    let root = parser.parse_or(0)?;
    if let Some(extra) = parser.peek() {
        return Err(format!("Unexpected trailing token: {extra:?}"));
    }
    Ok(CompiledTableFilter { root })
}

fn find_header_index(headers: &[String], name: &str) -> Option<usize> {
    if let Some(idx) = headers.iter().position(|h| h == name) {
        return Some(idx);
    }
    if name.is_ascii() {
        if let Some(idx) = headers
            .iter()
            .position(|h| h.is_ascii() && h.eq_ignore_ascii_case(name))
        {
            return Some(idx);
        }
    }
    let lower = name.to_lowercase();
    headers.iter().position(|h| h.to_lowercase() == lower)
}

enum ResolvedValue<'a> {
    Number(f64, &'a str),
    Text(&'a str),
}

impl<'a> ResolvedValue<'a> {
    fn as_text(&self) -> &'a str {
        match self {
            Self::Number(_, raw) => raw,
            Self::Text(s) => s,
        }
    }

    fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(n, _) => Some(*n),
            Self::Text(s) => parse_filter_number(s),
        }
    }
}

fn parse_filter_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(v) = t.parse::<f64>() {
        return v.is_finite().then_some(v);
    }
    parse_flexible_number(t)
}

fn resolve_operand<'a>(
    op: &'a Operand,
    headers: &[String],
    row: &'a [String],
    is_rhs: bool,
) -> Result<ResolvedValue<'a>, String> {
    match op {
        Operand::ColIndex(idx) => {
            let val = row.get(idx - 1).map(String::as_str).unwrap_or("");
            Ok(ResolvedValue::Text(val))
        }
        Operand::SingleQuoted(s) => Ok(ResolvedValue::Text(s.as_str())),
        Operand::Number(n, raw) => Ok(ResolvedValue::Number(*n, raw.as_str())),
        Operand::DoubleQuoted(s) => {
            if let Some(col_idx) = find_header_index(headers, s) {
                let val = row.get(col_idx).map(String::as_str).unwrap_or("");
                Ok(ResolvedValue::Text(val))
            } else {
                Ok(ResolvedValue::Text(s.as_str()))
            }
        }
        Operand::Ident(name) => {
            if let Some(col_idx) = find_header_index(headers, name) {
                let val = row.get(col_idx).map(String::as_str).unwrap_or("");
                return Ok(ResolvedValue::Text(val));
            }
            if is_rhs && name.eq_ignore_ascii_case("true") {
                return Ok(ResolvedValue::Text("true"));
            }
            if is_rhs && name.eq_ignore_ascii_case("false") {
                return Ok(ResolvedValue::Text("false"));
            }
            Err(format!("Unknown column '{name}' in filter expression"))
        }
    }
}

fn cmp_case_insensitive(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        for (ba, bb) in a.bytes().zip(b.bytes()) {
            let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        }
        return a.len().cmp(&b.len());
    }
    a.to_lowercase().cmp(&b.to_lowercase())
}

fn eval_node(node: &FilterNode, headers: &[String], row: &[String]) -> Result<bool, String> {
    match node {
        FilterNode::BoolLit(b) => Ok(*b),
        FilterNode::Not(inner) => Ok(!eval_node(inner, headers, row)?),
        FilterNode::And(lhs, rhs) => {
            if !eval_node(lhs, headers, row)? {
                return Ok(false);
            }
            eval_node(rhs, headers, row)
        }
        FilterNode::Or(lhs, rhs) => {
            if eval_node(lhs, headers, row)? {
                return Ok(true);
            }
            eval_node(rhs, headers, row)
        }
        FilterNode::Compare { lhs, op, rhs } => {
            let lval = resolve_operand(lhs, headers, row, false)?;
            let rval = resolve_operand(rhs, headers, row, true)?;
            match op {
                CmpOp::Contains => {
                    let lt = lval.as_text().to_lowercase();
                    let rt = rval.as_text().to_lowercase();
                    Ok(lt.contains(&rt))
                }
                CmpOp::StartsWith => {
                    let lt = lval.as_text().to_lowercase();
                    let rt = rval.as_text().to_lowercase();
                    Ok(lt.starts_with(&rt))
                }
                CmpOp::EndsWith => {
                    let lt = lval.as_text().to_lowercase();
                    let rt = rval.as_text().to_lowercase();
                    Ok(lt.ends_with(&rt))
                }
                CmpOp::Eq | CmpOp::Ne | CmpOp::Gt | CmpOp::Ge | CmpOp::Lt | CmpOp::Le => {
                    let ord = match (lval.as_number(), rval.as_number()) {
                        (Some(ln), Some(rn)) => {
                            let ln_norm = if ln == 0.0 { 0.0 } else { ln };
                            let rn_norm = if rn == 0.0 { 0.0 } else { rn };
                            ln_norm.total_cmp(&rn_norm)
                        }
                        _ => cmp_case_insensitive(lval.as_text(), rval.as_text()),
                    };
                    Ok(match op {
                        CmpOp::Eq => ord == std::cmp::Ordering::Equal,
                        CmpOp::Ne => ord != std::cmp::Ordering::Equal,
                        CmpOp::Gt => ord == std::cmp::Ordering::Greater,
                        CmpOp::Ge => ord != std::cmp::Ordering::Less,
                        CmpOp::Lt => ord == std::cmp::Ordering::Less,
                        CmpOp::Le => ord != std::cmp::Ordering::Greater,
                        _ => unreachable!(),
                    })
                }
            }
        }
    }
}

impl CompiledTableFilter {
    /// Evaluates the compiled filter expression against a single row.
    pub fn evaluate(&self, headers: &[String], row: &[String]) -> Result<bool, String> {
        eval_node(&self.root, headers, row)
    }
}

/// Evaluates a safe filter expression against one table row.
///
/// Supports `==`, `!=`, `>`, `>=`, `<`, `<=`, `contains`, `startswith`, `endswith`,
/// logical operators `&&`/`AND`, `||`/`OR`, `!`/`NOT`, parentheses `(...)`,
/// column references by header name, `"Col Name"`, or 1-based `$1`, `$2`, ...,
/// string literals `'...'`/`"..."`, and numbers.
pub fn evaluate_table_filter_expr(
    expr: &str,
    headers: &[String],
    row: &[String],
) -> Result<bool, String> {
    compile_table_filter_expr(expr)?.evaluate(headers, row)
}

// ---------------------------------------------------------------------------
// Group-By Pivot Summary
// ---------------------------------------------------------------------------

/// Aggregated left/right metrics for a single group key in [`TableGroupByResult`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableGroupByEntry {
    pub key: String,
    pub left_count: usize,
    pub right_count: usize,
    pub count_delta: i64,
    pub left_sum: Option<f64>,
    pub right_sum: Option<f64>,
    pub sum_delta: Option<f64>,
    pub left_avg: Option<f64>,
    pub right_avg: Option<f64>,
}

/// Pivot / group-by comparison summary returned by [`compute_table_group_by`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableGroupByResult {
    pub group_col: usize,
    pub group_col_name: String,
    pub value_col: Option<usize>,
    pub value_col_name: Option<String>,
    pub total_groups: usize,
    pub truncated: bool,
    pub groups: Vec<TableGroupByEntry>,
}

#[derive(Default)]
struct GroupAccum {
    left_count: usize,
    right_count: usize,
    left_num_count: usize,
    right_num_count: usize,
    left_sum: f64,
    right_sum: f64,
}

/// Aggregates row counts and optional numeric value sums/averages per group key across the left
/// and right sides of a [`TableCompareResult`], sorted by group key and capped at
/// [`MAX_GROUP_BY_GROUPS`] (10,000) distinct groups.
pub fn compute_table_group_by(
    result: &TableCompareResult,
    group_col: usize,
    value_col: Option<usize>,
) -> CoreResult<TableGroupByResult> {
    let col_count = result.headers.len();
    if group_col >= col_count {
        return Err(CoreError::InvalidInput(format!(
            "分组列索引 {group_col} 超出表格列数 {col_count} / Group column index {group_col} out of range (columns: {col_count})"
        )));
    }
    if let Some(vc) = value_col {
        if vc >= col_count {
            return Err(CoreError::InvalidInput(format!(
                "数值列索引 {vc} 超出表格列数 {col_count} / Value column index {vc} out of range (columns: {col_count})"
            )));
        }
    }

    let mut map: BTreeMap<String, GroupAccum> = BTreeMap::new();
    let mut truncated = false;

    for row in &result.rows {
        if row.left_row_no.is_some() {
            let key = row
                .cells
                .get(group_col)
                .and_then(|c| c.left.as_deref())
                .unwrap_or("")
                .trim()
                .to_string();
            let entry = if map.contains_key(&key) {
                map.get_mut(&key)
            } else if map.len() < MAX_GROUP_BY_GROUPS {
                Some(map.entry(key).or_default())
            } else {
                truncated = true;
                None
            };
            if let Some(acc) = entry {
                acc.left_count += 1;
                if let Some(vc) = value_col {
                    if let Some(raw) = row.cells.get(vc).and_then(|c| c.left.as_deref()) {
                        if let Some(num) = parse_flexible_number(raw) {
                            acc.left_sum += num;
                            acc.left_num_count += 1;
                        }
                    }
                }
            }
        }

        if row.right_row_no.is_some() {
            let key = row
                .cells
                .get(group_col)
                .and_then(|c| c.right.as_deref())
                .unwrap_or("")
                .trim()
                .to_string();
            let entry = if map.contains_key(&key) {
                map.get_mut(&key)
            } else if map.len() < MAX_GROUP_BY_GROUPS {
                Some(map.entry(key).or_default())
            } else {
                truncated = true;
                None
            };
            if let Some(acc) = entry {
                acc.right_count += 1;
                if let Some(vc) = value_col {
                    if let Some(raw) = row.cells.get(vc).and_then(|c| c.right.as_deref()) {
                        if let Some(num) = parse_flexible_number(raw) {
                            acc.right_sum += num;
                            acc.right_num_count += 1;
                        }
                    }
                }
            }
        }
    }

    let mut groups = Vec::with_capacity(map.len());
    for (key, acc) in map {
        let count_delta = acc.right_count as i64 - acc.left_count as i64;
        let left_sum = (acc.left_num_count > 0 && acc.left_sum.is_finite())
            .then_some(if acc.left_sum == 0.0 { 0.0 } else { acc.left_sum });
        let right_sum = (acc.right_num_count > 0 && acc.right_sum.is_finite())
            .then_some(if acc.right_sum == 0.0 { 0.0 } else { acc.right_sum });
        let sum_delta = match (left_sum, right_sum) {
            (Some(ls), Some(rs)) => {
                let d = rs - ls;
                d.is_finite().then_some(if d == 0.0 { 0.0 } else { d })
            }
            (None, Some(rs)) => Some(rs),
            (Some(ls), None) => {
                let d = -ls;
                d.is_finite().then_some(if d == 0.0 { 0.0 } else { d })
            }
            (None, None) => None,
        };
        let left_avg = left_sum
            .map(|s| s / acc.left_num_count as f64)
            .filter(|v| v.is_finite());
        let right_avg = right_sum
            .map(|s| s / acc.right_num_count as f64)
            .filter(|v| v.is_finite());

        groups.push(TableGroupByEntry {
            key,
            left_count: acc.left_count,
            right_count: acc.right_count,
            count_delta,
            left_sum,
            right_sum,
            sum_delta,
            left_avg,
            right_avg,
        });
    }

    let total_groups = groups.len();
    Ok(TableGroupByResult {
        group_col,
        group_col_name: result.headers[group_col].clone(),
        value_col,
        value_col_name: value_col.map(|vc| result.headers[vc].clone()),
        total_groups,
        truncated,
        groups,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compare_tables, load_table_from_text, TableCompareOptions};

    #[test]
    fn evaluates_numeric_string_column_refs_and_boolean_logic() {
        let headers: Vec<String> = ["id", "Unit Price", "status", "email", "notes"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let row: Vec<String> = [
            "42",
            "$1,250.50",
            "Active",
            "Alice.Smith@Example.COM",
            "Priority customer",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();

        // Numeric comparisons (including currency formatted cells and negative numbers)
        assert!(evaluate_table_filter_expr("id == 42", &headers, &row).unwrap());
        assert!(evaluate_table_filter_expr("id > 9", &headers, &row).unwrap());
        assert!(!evaluate_table_filter_expr("id < 10", &headers, &row).unwrap());
        assert!(evaluate_table_filter_expr("\"Unit Price\" >= 1250.5", &headers, &row).unwrap());
        assert!(evaluate_table_filter_expr("$2 > 1000 && $1 != 0", &headers, &row).unwrap());
        assert!(evaluate_table_filter_expr("id > -10.5", &headers, &row).unwrap());

        // Case-insensitive header name & string comparisons
        assert!(evaluate_table_filter_expr("STATUS == 'active'", &headers, &row).unwrap());
        assert!(evaluate_table_filter_expr("status == \"ACTIVE\"", &headers, &row).unwrap());
        assert!(evaluate_table_filter_expr("email contains 'smith@example'", &headers, &row).unwrap());
        assert!(evaluate_table_filter_expr("email startswith 'ALICE.'", &headers, &row).unwrap());
        assert!(evaluate_table_filter_expr("email endswith '.com'", &headers, &row).unwrap());
        assert!(evaluate_table_filter_expr("notes contains 'PRIORITY'", &headers, &row).unwrap());

        // Logical precedence: AND binds tighter than OR, NOT binds tightest, parens override
        assert!(
            evaluate_table_filter_expr(
                "id == 1 || status == 'active' && \"Unit Price\" > 1000",
                &headers,
                &row
            )
            .unwrap()
        );
        assert!(
            !evaluate_table_filter_expr(
                "(id == 1 || status == 'closed') AND \"Unit Price\" > 1000",
                &headers,
                &row
            )
            .unwrap()
        );
        assert!(
            evaluate_table_filter_expr("!(status == 'closed') AND NOT id < 10", &headers, &row)
                .unwrap()
        );
        assert!(
            !evaluate_table_filter_expr("NOT (status == 'active' OR id == 0)", &headers, &row)
                .unwrap()
        );

        // Escaped quotes inside string literals
        let esc_row = vec!["1".into(), "10".into(), "it's ok".into(), "".into(), "".into()];
        assert!(evaluate_table_filter_expr("status == 'it''s ok'", &headers, &esc_row).unwrap());
        assert!(evaluate_table_filter_expr("status == 'it\\'s ok'", &headers, &esc_row).unwrap());

        // Empty cell does NOT equal 0 numerically
        let empty_row = vec!["".into(), "".into(), "".into(), "".into(), "".into()];
        assert!(!evaluate_table_filter_expr("id == 0", &headers, &empty_row).unwrap());
        assert!(evaluate_table_filter_expr("id == ''", &headers, &empty_row).unwrap());

        // Unicode / CJK column headers work directly
        let cjk_headers = vec!["金额".to_string(), "状态".to_string()];
        let cjk_row = vec!["￥2,500.00".to_string(), "已完成".to_string()];
        assert!(
            evaluate_table_filter_expr("金额 > 2000 && 状态 == '已完成'", &cjk_headers, &cjk_row)
                .unwrap()
        );
    }

    #[test]
    fn rejects_malformed_filter_expressions_safely() {
        let headers = vec!["price".to_string(), "name".to_string()];
        let row = vec!["100".to_string(), "Alice".to_string()];

        for bad in [
            "",
            "   ",
            "price",
            "price >",
            "== 100",
            "price = 100",
            "price === 100",
            "price > 10 &&",
            "(price > 10",
            "price > 10)",
            "()",
            "name == 'unterminated",
            "name == \"unterminated",
            "$0 == 100",
            "$ == 100",
            "unknown_col == 1",
            "price > 10 extra_token",
            "price & 10",
            "price | 10",
            "price > 123abc",
        ] {
            assert!(
                evaluate_table_filter_expr(bad, &headers, &row).is_err(),
                "expected error for malformed expression: {bad:?}"
            );
        }

        // Deep nesting limit prevents stack overflow
        let deep = format!("{}price == 100{}", "(".repeat(80), ")".repeat(80));
        assert!(evaluate_table_filter_expr(&deep, &headers, &row).is_err());
    }

    #[test]
    fn computes_group_by_pivot_summary_and_enforces_cap() {
        let left = load_table_from_text(
            "dept,item,amount\n\
             Sales,A,$100.00\n\
             Sales,B,$200.00\n\
             Eng,C,$500.00\n\
             Legacy,D,$50.00\n",
            false,
            Some(","),
            true,
        )
        .unwrap();
        let right = load_table_from_text(
            "dept,item,amount\n\
             Sales,A,$150.00\n\
             Eng,C,$500.00\n\
             Eng,E,$300.00\n\
             Marketing,F,$400.00\n",
            false,
            Some(","),
            true,
        )
        .unwrap();

        let cmp = compare_tables(
            &left,
            &right,
            &TableCompareOptions {
                key_columns: vec![1],
                ..Default::default()
            },
        );
        let pivot = compute_table_group_by(&cmp, 0, Some(2)).unwrap();
        assert_eq!(pivot.group_col, 0);
        assert_eq!(pivot.group_col_name, "dept");
        assert_eq!(pivot.value_col, Some(2));
        assert_eq!(pivot.value_col_name.as_deref(), Some("amount"));
        assert!(!pivot.truncated);
        assert_eq!(pivot.total_groups, 4);

        // Sorted alphabetically by key: Eng, Legacy, Marketing, Sales
        let keys: Vec<&str> = pivot.groups.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(keys, vec!["Eng", "Legacy", "Marketing", "Sales"]);

        // Eng: left 1 (500), right 2 (500+300=800), delta +1 / +300
        assert_eq!(pivot.groups[0].left_count, 1);
        assert_eq!(pivot.groups[0].right_count, 2);
        assert_eq!(pivot.groups[0].count_delta, 1);
        assert_eq!(pivot.groups[0].left_sum, Some(500.0));
        assert_eq!(pivot.groups[0].right_sum, Some(800.0));
        assert_eq!(pivot.groups[0].sum_delta, Some(300.0));
        assert_eq!(pivot.groups[0].left_avg, Some(500.0));
        assert_eq!(pivot.groups[0].right_avg, Some(400.0));

        // Legacy: left 1 (50), right 0 -> count_delta -1, sum_delta -50
        assert_eq!(pivot.groups[1].left_count, 1);
        assert_eq!(pivot.groups[1].right_count, 0);
        assert_eq!(pivot.groups[1].count_delta, -1);
        assert_eq!(pivot.groups[1].left_sum, Some(50.0));
        assert_eq!(pivot.groups[1].right_sum, None);
        assert_eq!(pivot.groups[1].sum_delta, Some(-50.0));

        // Marketing: left 0, right 1 (400) -> count_delta +1, sum_delta +400
        assert_eq!(pivot.groups[2].left_count, 0);
        assert_eq!(pivot.groups[2].right_count, 1);
        assert_eq!(pivot.groups[2].count_delta, 1);
        assert_eq!(pivot.groups[2].right_sum, Some(400.0));
        assert_eq!(pivot.groups[2].sum_delta, Some(400.0));

        // Sales: left 2 (300, avg 150), right 1 (150, avg 150), sum_delta -150
        assert_eq!(pivot.groups[3].left_count, 2);
        assert_eq!(pivot.groups[3].right_count, 1);
        assert_eq!(pivot.groups[3].count_delta, -1);
        assert_eq!(pivot.groups[3].left_sum, Some(300.0));
        assert_eq!(pivot.groups[3].right_sum, Some(150.0));
        assert_eq!(pivot.groups[3].sum_delta, Some(-150.0));
        assert_eq!(pivot.groups[3].left_avg, Some(150.0));
        assert_eq!(pivot.groups[3].right_avg, Some(150.0));

        // Count-only mode (value_col = None)
        let count_only = compute_table_group_by(&cmp, 0, None).unwrap();
        assert_eq!(count_only.groups[0].left_sum, None);
        assert_eq!(count_only.groups[0].sum_delta, None);

        // Invalid column indices fail cleanly
        assert!(compute_table_group_by(&cmp, 99, None).is_err());
        assert!(compute_table_group_by(&cmp, 0, Some(99)).is_err());

        // Cap enforcement at MAX_GROUP_BY_GROUPS (10,000)
        let mut big_left_rows = Vec::with_capacity(MAX_GROUP_BY_GROUPS + 25);
        for i in 0..(MAX_GROUP_BY_GROUPS + 25) {
            big_left_rows.push(vec![format!("G{i:05}"), "1".to_string()]);
        }
        let big_left = crate::LoadedTable {
            headers: vec!["grp".into(), "v".into()],
            rows: big_left_rows,
            sheets: Vec::new(),
            active_sheet: None,
        };
        let big_right = crate::LoadedTable {
            headers: vec!["grp".into(), "v".into()],
            rows: Vec::new(),
            sheets: Vec::new(),
            active_sheet: None,
        };
        let big_cmp = compare_tables(&big_left, &big_right, &TableCompareOptions::default());
        let big_pivot = compute_table_group_by(&big_cmp, 0, Some(1)).unwrap();
        assert_eq!(big_pivot.total_groups, MAX_GROUP_BY_GROUPS);
        assert_eq!(big_pivot.groups.len(), MAX_GROUP_BY_GROUPS);
        assert!(big_pivot.truncated);
    }
}
