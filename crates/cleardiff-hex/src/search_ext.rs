//! Extended binary analysis utilities for Hex Compare:
//! - Wildcard hex pattern search (`48 8B ?? 4? ?F`) streaming across 64 KiB overlapping chunks
//! - Zero-backtracking Thompson NFA streaming ASCII regex search (zero ReDoS risk)
//! - Extended binary data inspector (`f16`, Unix/FILETIME UTC timestamps, RGB565/RGBA8888,
//!   IPv4/IPv6, GUID/UUID, ULEB128/SLEB128, 8-bit bitfield)
//! - Code snippet exporter (`c_array`, `rust_slice`, `python_bytes`, `base64`, `hexdump`)

use std::fmt::Write as _;
use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;

use cleardiff_core::{validate_path, CoreError, CoreResult};
use serde::{Deserialize, Serialize};

use crate::read_up_to;

/// Maximum byte length allowed for a wildcard hex search pattern.
pub const MAX_WILDCARD_PATTERN_BYTES: usize = 256;
/// Maximum total bytes scanned per streaming pattern/regex search (128 MiB).
pub const MAX_HEX_PATTERN_SCAN_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum number of matches returned by a single pattern/regex search.
pub const MAX_HEX_PATTERN_MATCHES: usize = 2_000;
/// Maximum byte slice size accepted by [`export_hex_slice_as_code`] (256 KiB).
pub const MAX_EXPORT_SLICE_BYTES: usize = 256 * 1024;

const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const MAX_REGEX_PATTERN_BYTES: usize = 2_048;
const MAX_REGEX_NFA_STATES: usize = 4_096;
const MAX_REGEX_NESTING_DEPTH: usize = 64;
const MAX_REGEX_REPEAT_BOUND: usize = 128;
const MAX_REGEX_MATCH_BYTES: usize = 512;

/// Seconds between Windows FILETIME epoch (`1601-01-01`) and Unix epoch (`1970-01-01`).
const WINDOWS_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
/// 100-nanosecond FILETIME ticks per second.
const FILETIME_TICKS_PER_SEC: u64 = 10_000_000;
/// Maximum Unix timestamp formatted (`2999-12-31 23:59:59 UTC`).
const MAX_UNIX_TIMESTAMP_SECS: i64 = 32_503_679_999;

/// One match returned by [`find_hex_wildcard_pattern`] or [`find_hex_regex_ascii`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexWildcardMatch {
    pub offset: u64,
    pub matched_hex: String,
    pub preview_ascii: String,
}

/// Summary and list of matches returned by [`find_hex_wildcard_pattern`] and
/// [`find_hex_regex_ascii`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexPatternSearchResult {
    pub total_matches: usize,
    pub truncated: bool,
    pub scanned_bytes: u64,
    pub matches: Vec<HexWildcardMatch>,
}

/// Extended binary type interpretations decoded from the leading bytes at the cursor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexExtendedInspector {
    pub byte_count: usize,
    /// Bits of the first byte in MSB-first order (`bitfield[0]` = bit 7, `bitfield[7]` = bit 0).
    pub bitfield: [bool; 8],
    pub float16: Option<f32>,
    pub unix_ts32_utc: Option<String>,
    pub unix_ts64_utc: Option<String>,
    pub win_filetime_utc: Option<String>,
    pub rgb565_hex: Option<String>,
    pub rgba8888_hex: Option<String>,
    pub ipv4: Option<String>,
    pub ipv6: Option<String>,
    pub guid_uuid: Option<String>,
    pub uleb128: Option<String>,
    pub sleb128: Option<String>,
}

// ===========================================================================
// Formatting helpers
// ===========================================================================

fn format_bytes_upper_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(3));
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

fn format_preview_ascii(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if (0x20..=0x7E).contains(&b) {
            out.push(b as char);
        } else {
            out.push('.');
        }
    }
    out
}

// ===========================================================================
// 1A. Wildcard Hex Pattern Search (`48 8B ?? 4? ?F`)
// ===========================================================================

#[inline]
fn parse_wildcard_nibble(b: u8) -> Option<(u8, u8)> {
    match b {
        b'?' => Some((0x00, 0x00)),
        b'0'..=b'9' => Some((b - b'0', 0x0F)),
        b'a'..=b'f' => Some((b - b'a' + 10, 0x0F)),
        b'A'..=b'F' => Some((b - b'A' + 10, 0x0F)),
        _ => None,
    }
}

/// Parses a wildcard hex pattern such as `"48 8B ?? 4? ?F"` into `(value, mask)` byte pairs.
///
/// A byte `b` matches pair `(value, mask)` iff `(b & mask) == value`.
/// - `"??"` -> `(0x00, 0x00)`
/// - `"4?"` -> `(0x40, 0xF0)`
/// - `"?F"` -> `(0x0F, 0x0F)`
/// - `"AB"` -> `(0xAB, 0xFF)`
///
/// Whitespace and commas are ignored; optional `0x`/`0X` prefixes are accepted.
/// Patterns must contain between 1 and [`MAX_WILDCARD_PATTERN_BYTES`] (256) bytes.
pub fn parse_wildcard_hex_pattern(pattern: &str) -> CoreResult<Vec<(u8, u8)>> {
    let mut pairs: Vec<(u8, u8)> = Vec::new();
    for raw_tok in pattern.split([' ', '\t', '\r', '\n', ',']) {
        if raw_tok.is_empty() {
            continue;
        }
        let tok = raw_tok
            .strip_prefix("0x")
            .or_else(|| raw_tok.strip_prefix("0X"))
            .unwrap_or(raw_tok);
        if tok.is_empty() || tok.len() % 2 != 0 {
            return Err(CoreError::InvalidInput(format!(
                "通配符十六进制字节长度必须为偶数 (Invalid wildcard hex token: {raw_tok:?})"
            )));
        }
        let bytes = tok.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let (hi_val, hi_mask) = parse_wildcard_nibble(bytes[i]).ok_or_else(|| {
                CoreError::InvalidInput(format!(
                    "无效的十六进制通配符字符 (Invalid wildcard hex token: {raw_tok:?})"
                ))
            })?;
            let (lo_val, lo_mask) = parse_wildcard_nibble(bytes[i + 1]).ok_or_else(|| {
                CoreError::InvalidInput(format!(
                    "无效的十六进制通配符字符 (Invalid wildcard hex token: {raw_tok:?})"
                ))
            })?;
            let value = (hi_val << 4) | lo_val;
            let mask = (hi_mask << 4) | lo_mask;
            pairs.push((value, mask));
            if pairs.len() > MAX_WILDCARD_PATTERN_BYTES {
                return Err(CoreError::InvalidInput(format!(
                    "通配符十六进制模式不能超过 {MAX_WILDCARD_PATTERN_BYTES} 字节 / Pattern exceeds {MAX_WILDCARD_PATTERN_BYTES} bytes"
                )));
            }
            i += 2;
        }
    }

    if pairs.is_empty() {
        return Err(CoreError::InvalidInput(
            "通配符十六进制模式不能为空 / Wildcard hex pattern cannot be empty".into(),
        ));
    }

    Ok(pairs)
}

/// Streams a binary file in 64 KiB overlapping chunks to find wildcard hex pattern matches.
///
/// Caps scan length at [`MAX_HEX_PATTERN_SCAN_BYTES`] (128 MiB) from `start_offset` and
/// clamps `max_matches` to `1..=2000`.
pub fn find_hex_wildcard_pattern(
    path: &str,
    pattern: &str,
    start_offset: u64,
    max_matches: usize,
) -> CoreResult<HexPatternSearchResult> {
    let compiled = parse_wildcard_hex_pattern(pattern)?;
    let path_ref = Path::new(path);
    validate_path(path_ref)?;
    if !path_ref.is_file() {
        return Err(CoreError::NotFound(path_ref.display().to_string()));
    }

    let clamped_max = max_matches.clamp(1, MAX_HEX_PATTERN_MATCHES);
    let mut file = File::open(path_ref)?;
    let total_len = file.metadata()?.len();
    if start_offset >= total_len {
        return Ok(HexPatternSearchResult {
            total_matches: 0,
            truncated: false,
            scanned_bytes: 0,
            matches: Vec::new(),
        });
    }

    let remaining = total_len - start_offset;
    let scan_limit = remaining.min(MAX_HEX_PATTERN_SCAN_BYTES);
    let scan_capped = remaining > MAX_HEX_PATTERN_SCAN_BYTES;
    let plen = compiled.len();

    if (plen as u64) > scan_limit {
        return Ok(HexPatternSearchResult {
            total_matches: 0,
            truncated: scan_capped,
            scanned_bytes: scan_limit,
            matches: Vec::new(),
        });
    }

    file.seek(SeekFrom::Start(start_offset))?;

    // Choose the byte with the highest bitmask popcount as our fast-filter anchor.
    let mut anchor_idx = 0usize;
    let mut anchor_bits = 0u32;
    for (idx, &(_, mask)) in compiled.iter().enumerate() {
        let bits = mask.count_ones();
        if bits > anchor_bits {
            anchor_bits = bits;
            anchor_idx = idx;
            if bits == 8 {
                break;
            }
        }
    }
    let (anchor_val, anchor_mask) = compiled[anchor_idx];

    let overlap = plen.saturating_sub(1);
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES + overlap];
    let mut carried = 0usize;
    let mut total_read = 0u64;
    let mut next_read_offset = start_offset;
    let mut matches: Vec<HexWildcardMatch> = Vec::new();
    let mut truncated = false;

    'outer: while total_read < scan_limit {
        let to_read = (scan_limit - total_read).min(STREAM_CHUNK_BYTES as u64) as usize;
        let n = read_up_to(&mut file, &mut buf[carried..carried + to_read])?;
        if n == 0 {
            break;
        }
        let valid = carried + n;
        let buf_base = next_read_offset - carried as u64;
        next_read_offset += n as u64;
        total_read += n as u64;

        if valid >= plen {
            let last_start = valid - plen;
            let hay = &buf[..valid];
            for i in 0..=last_start {
                if (hay[i + anchor_idx] & anchor_mask) != anchor_val {
                    continue;
                }
                let mut ok = true;
                for (j, &(val, mask)) in compiled.iter().enumerate() {
                    if (hay[i + j] & mask) != val {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    if matches.len() < clamped_max {
                        let slice = &hay[i..i + plen];
                        matches.push(HexWildcardMatch {
                            offset: buf_base + i as u64,
                            matched_hex: format_bytes_upper_hex(slice),
                            preview_ascii: format_preview_ascii(slice),
                        });
                    } else {
                        truncated = true;
                        break 'outer;
                    }
                }
            }
        }

        if overlap > 0 {
            let keep = valid.min(overlap);
            buf.copy_within(valid - keep..valid, 0);
            carried = keep;
        } else {
            carried = 0;
        }
    }

    if !truncated && scan_capped && total_read >= scan_limit {
        truncated = true;
    }

    Ok(HexPatternSearchResult {
        total_matches: matches.len(),
        truncated,
        scanned_bytes: total_read,
        matches,
    })
}

// ===========================================================================
// 1B. Zero-Backtracking Thompson NFA Streaming ASCII Regex Search
// ===========================================================================

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ByteClass([u64; 4]);

impl ByteClass {
    fn empty() -> Self {
        Self([0; 4])
    }

    fn all() -> Self {
        Self([u64::MAX; 4])
    }

    fn dot() -> Self {
        let mut c = Self::all();
        c.remove(b'\n');
        c
    }

    fn digit() -> Self {
        let mut c = Self::empty();
        c.insert_range(b'0', b'9', true);
        c
    }

    fn word() -> Self {
        let mut c = Self::empty();
        c.insert_range(b'0', b'9', true);
        c.insert_range(b'A', b'Z', true);
        c.insert_range(b'a', b'z', true);
        c.insert(b'_');
        c
    }

    fn space() -> Self {
        let mut c = Self::empty();
        for &b in b" \t\r\n\x0B\x0C" {
            c.insert(b);
        }
        c
    }

    #[inline]
    fn insert(&mut self, b: u8) {
        self.0[(b >> 6) as usize] |= 1u64 << (b & 63);
    }

    #[inline]
    fn remove(&mut self, b: u8) {
        self.0[(b >> 6) as usize] &= !(1u64 << (b & 63));
    }

    fn insert_byte(&mut self, b: u8, case_sensitive: bool) {
        self.insert(b);
        if !case_sensitive {
            if b.is_ascii_lowercase() {
                self.insert(b.to_ascii_uppercase());
            } else if b.is_ascii_uppercase() {
                self.insert(b.to_ascii_lowercase());
            }
        }
    }

    fn insert_range(&mut self, start: u8, end: u8, case_sensitive: bool) {
        for b in start..=end {
            self.insert_byte(b, case_sensitive);
        }
    }

    fn union_with(&mut self, other: &Self) {
        for i in 0..4 {
            self.0[i] |= other.0[i];
        }
    }

    fn negate(&mut self) {
        for w in &mut self.0 {
            *w = !*w;
        }
    }

    #[inline]
    fn contains(&self, b: u8) -> bool {
        (self.0[(b >> 6) as usize] & (1u64 << (b & 63))) != 0
    }
}

#[derive(Debug, Clone)]
enum RegexAst {
    Empty,
    Class(ByteClass),
    AnchorStart,
    AnchorEnd,
    Concat(Vec<RegexAst>),
    Alt(Vec<RegexAst>),
    Repeat {
        node: Box<RegexAst>,
        min: usize,
        max: Option<usize>,
    },
}

struct RegexParser<'a> {
    src: &'a [u8],
    pos: usize,
    case_sensitive: bool,
    depth: usize,
}

impl<'a> RegexParser<'a> {
    fn new(pattern: &'a str, case_sensitive: bool) -> Self {
        Self {
            src: pattern.as_bytes(),
            pos: 0,
            case_sensitive,
            depth: 0,
        }
    }

    #[inline]
    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    #[inline]
    fn next_byte(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn parse(&mut self) -> CoreResult<RegexAst> {
        let ast = self.parse_alt()?;
        if self.pos < self.src.len() {
            return Err(CoreError::InvalidInput(format!(
                "正则表达式存在未匹配的字符 '{}' (位置 {}) / Unexpected character at byte {}",
                self.src[self.pos] as char, self.pos, self.pos
            )));
        }
        Ok(ast)
    }

    fn parse_alt(&mut self) -> CoreResult<RegexAst> {
        let mut branches = vec![self.parse_concat()?];
        while self.peek() == Some(b'|') {
            self.pos += 1;
            branches.push(self.parse_concat()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(RegexAst::Alt(branches))
        }
    }

    fn parse_concat(&mut self) -> CoreResult<RegexAst> {
        let mut items = Vec::new();
        while let Some(b) = self.peek() {
            if b == b'|' || b == b')' {
                break;
            }
            items.push(self.parse_quantified()?);
        }
        match items.len() {
            0 => Ok(RegexAst::Empty),
            1 => Ok(items.pop().unwrap()),
            _ => Ok(RegexAst::Concat(items)),
        }
    }

    fn parse_quantified(&mut self) -> CoreResult<RegexAst> {
        let mut node = self.parse_atom()?;
        while let Some(b) = self.peek() {
            match b {
                b'*' => {
                    self.pos += 1;
                    if self.peek() == Some(b'?') {
                        self.pos += 1;
                    }
                    node = RegexAst::Repeat {
                        node: Box::new(node),
                        min: 0,
                        max: None,
                    };
                }
                b'+' => {
                    self.pos += 1;
                    if self.peek() == Some(b'?') {
                        self.pos += 1;
                    }
                    node = RegexAst::Repeat {
                        node: Box::new(node),
                        min: 1,
                        max: None,
                    };
                }
                b'?' => {
                    self.pos += 1;
                    if self.peek() == Some(b'?') {
                        self.pos += 1;
                    }
                    node = RegexAst::Repeat {
                        node: Box::new(node),
                        min: 0,
                        max: Some(1),
                    };
                }
                b'{' => {
                    if let Some((min, max)) = self.try_parse_brace_quantifier()? {
                        if self.peek() == Some(b'?') {
                            self.pos += 1;
                        }
                        node = RegexAst::Repeat {
                            node: Box::new(node),
                            min,
                            max,
                        };
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        Ok(node)
    }

    /// Parses `{m}`, `{m,}`, or `{m,n}`. Returns `Ok(None)` if `{` does not start a valid brace
    /// quantifier so literal `{` (e.g. JSON objects) continues to parse cleanly.
    fn try_parse_brace_quantifier(&mut self) -> CoreResult<Option<(usize, Option<usize>)>> {
        let saved = self.pos;
        self.pos += 1; // consume '{'
        let Some(min) = self.read_usize_digits() else {
            self.pos = saved;
            return Ok(None);
        };
        match self.peek() {
            Some(b'}') => {
                self.pos += 1;
                if min > MAX_REGEX_REPEAT_BOUND {
                    return Err(CoreError::InvalidInput(format!(
                        "正则重复次数超过上限 {MAX_REGEX_REPEAT_BOUND} / Quantifier bound exceeds {MAX_REGEX_REPEAT_BOUND}"
                    )));
                }
                Ok(Some((min, Some(min))))
            }
            Some(b',') => {
                self.pos += 1;
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    if min > MAX_REGEX_REPEAT_BOUND {
                        return Err(CoreError::InvalidInput(format!(
                            "正则重复次数超过上限 {MAX_REGEX_REPEAT_BOUND} / Quantifier bound exceeds {MAX_REGEX_REPEAT_BOUND}"
                        )));
                    }
                    Ok(Some((min, None)))
                } else if let Some(max) = self.read_usize_digits() {
                    if self.peek() != Some(b'}') {
                        self.pos = saved;
                        return Ok(None);
                    }
                    self.pos += 1;
                    if max < min {
                        return Err(CoreError::InvalidInput(format!(
                            "正则量词范围无效 {{{min},{max}}} / Invalid quantifier range"
                        )));
                    }
                    if max > MAX_REGEX_REPEAT_BOUND {
                        return Err(CoreError::InvalidInput(format!(
                            "正则重复次数超过上限 {MAX_REGEX_REPEAT_BOUND} / Quantifier bound exceeds {MAX_REGEX_REPEAT_BOUND}"
                        )));
                    }
                    Ok(Some((min, Some(max))))
                } else {
                    self.pos = saved;
                    Ok(None)
                }
            }
            _ => {
                self.pos = saved;
                Ok(None)
            }
        }
    }

    fn read_usize_digits(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut val: usize = 0;
        while let Some(b) = self.peek() {
            if !b.is_ascii_digit() {
                break;
            }
            val = val.saturating_mul(10).saturating_add((b - b'0') as usize);
            self.pos += 1;
        }
        if self.pos == start {
            None
        } else {
            Some(val)
        }
    }

    fn parse_atom(&mut self) -> CoreResult<RegexAst> {
        let Some(b) = self.next_byte() else {
            return Err(CoreError::InvalidInput(
                "正则表达式意外结束 / Unexpected end of regex pattern".into(),
            ));
        };
        match b {
            b'*' | b'+' | b'?' => Err(CoreError::InvalidInput(format!(
                "量词 '{}' 缺少前置匹配项 / Quantifier '{}' has nothing to repeat",
                b as char, b as char
            ))),
            b'^' => Ok(RegexAst::AnchorStart),
            b'$' => Ok(RegexAst::AnchorEnd),
            b'.' => Ok(RegexAst::Class(ByteClass::dot())),
            b'(' => {
                self.depth += 1;
                if self.depth > MAX_REGEX_NESTING_DEPTH {
                    return Err(CoreError::InvalidInput(format!(
                        "正则分组嵌套深度超过上限 {MAX_REGEX_NESTING_DEPTH}"
                    )));
                }
                // Accept non-capturing `(?:...)` group syntax seamlessly.
                if self.src.get(self.pos..self.pos + 2) == Some(b"?:") {
                    self.pos += 2;
                }
                let inner = self.parse_alt()?;
                if self.next_byte() != Some(b')') {
                    return Err(CoreError::InvalidInput(
                        "正则表达式缺少右括号 ')' / Unclosed group '('".into(),
                    ));
                }
                self.depth -= 1;
                Ok(inner)
            }
            b'[' => self.parse_char_class(),
            b'\\' => self.parse_escape_atom(),
            lit => {
                let mut cls = ByteClass::empty();
                cls.insert_byte(lit, self.case_sensitive);
                Ok(RegexAst::Class(cls))
            }
        }
    }

    fn parse_escape_atom(&mut self) -> CoreResult<RegexAst> {
        let Some(esc) = self.next_byte() else {
            return Err(CoreError::InvalidInput(
                "正则表达式末尾存在悬空转义符 '\\' / Trailing backslash".into(),
            ));
        };
        let cls = match esc {
            b'd' => ByteClass::digit(),
            b'D' => {
                let mut c = ByteClass::digit();
                c.negate();
                c
            }
            b'w' => ByteClass::word(),
            b'W' => {
                let mut c = ByteClass::word();
                c.negate();
                c
            }
            b's' => ByteClass::space(),
            b'S' => {
                let mut c = ByteClass::space();
                c.negate();
                c
            }
            b't' => single_byte_class(b'\t', true),
            b'n' => single_byte_class(b'\n', true),
            b'r' => single_byte_class(b'\r', true),
            b'0' => single_byte_class(0x00, true),
            b'x' => {
                let byte = self.parse_hex_escape()?;
                single_byte_class(byte, self.case_sensitive)
            }
            other => single_byte_class(other, self.case_sensitive),
        };
        Ok(RegexAst::Class(cls))
    }

    fn parse_hex_escape(&mut self) -> CoreResult<u8> {
        let hi = self
            .next_byte()
            .and_then(hex_digit_value)
            .ok_or_else(|| {
                CoreError::InvalidInput("无效的 \\xHH 十六进制转义 / Invalid \\xHH escape".into())
            })?;
        let lo = self
            .next_byte()
            .and_then(hex_digit_value)
            .ok_or_else(|| {
                CoreError::InvalidInput("无效的 \\xHH 十六进制转义 / Invalid \\xHH escape".into())
            })?;
        Ok((hi << 4) | lo)
    }

    fn parse_char_class(&mut self) -> CoreResult<RegexAst> {
        let negated = if self.peek() == Some(b'^') {
            self.pos += 1;
            true
        } else {
            false
        };

        let mut cls = ByteClass::empty();
        let mut first = true;
        loop {
            let Some(b) = self.peek() else {
                return Err(CoreError::InvalidInput(
                    "字符类缺少右括号 ']' / Unclosed character class '['".into(),
                ));
            };
            if b == b']' && !first {
                self.pos += 1;
                break;
            }
            first = false;

            let item = self.parse_class_item()?;
            match item {
                ClassItem::Group(g) => cls.union_with(&g),
                ClassItem::Single(start_b) => {
                    if self.peek() == Some(b'-')
                        && self.src.get(self.pos + 1).copied() != Some(b']')
                    {
                        self.pos += 1; // consume '-'
                        match self.parse_class_item()? {
                            ClassItem::Single(end_b) => {
                                if end_b < start_b {
                                    return Err(CoreError::InvalidInput(format!(
                                        "字符类范围逆序 '{}-{}' / Invalid character class range",
                                        start_b as char, end_b as char
                                    )));
                                }
                                cls.insert_range(start_b, end_b, self.case_sensitive);
                            }
                            ClassItem::Group(g) => {
                                cls.insert_byte(start_b, self.case_sensitive);
                                cls.insert(b'-');
                                cls.union_with(&g);
                            }
                        }
                    } else {
                        cls.insert_byte(start_b, self.case_sensitive);
                    }
                }
            }
        }

        if negated {
            cls.negate();
        }
        Ok(RegexAst::Class(cls))
    }

    fn parse_class_item(&mut self) -> CoreResult<ClassItem> {
        let Some(b) = self.next_byte() else {
            return Err(CoreError::InvalidInput(
                "字符类意外结束 / Unexpected end inside character class".into(),
            ));
        };
        if b != b'\\' {
            return Ok(ClassItem::Single(b));
        }
        let Some(esc) = self.next_byte() else {
            return Err(CoreError::InvalidInput(
                "字符类内悬空转义符 '\\' / Trailing backslash in character class".into(),
            ));
        };
        match esc {
            b'd' => Ok(ClassItem::Group(ByteClass::digit())),
            b'D' => {
                let mut c = ByteClass::digit();
                c.negate();
                Ok(ClassItem::Group(c))
            }
            b'w' => Ok(ClassItem::Group(ByteClass::word())),
            b'W' => {
                let mut c = ByteClass::word();
                c.negate();
                Ok(ClassItem::Group(c))
            }
            b's' => Ok(ClassItem::Group(ByteClass::space())),
            b'S' => {
                let mut c = ByteClass::space();
                c.negate();
                Ok(ClassItem::Group(c))
            }
            b't' => Ok(ClassItem::Single(b'\t')),
            b'n' => Ok(ClassItem::Single(b'\n')),
            b'r' => Ok(ClassItem::Single(b'\r')),
            b'0' => Ok(ClassItem::Single(0x00)),
            b'x' => Ok(ClassItem::Single(self.parse_hex_escape()?)),
            other => Ok(ClassItem::Single(other)),
        }
    }
}

enum ClassItem {
    Single(u8),
    Group(ByteClass),
}

#[inline]
fn single_byte_class(b: u8, case_sensitive: bool) -> ByteClass {
    let mut c = ByteClass::empty();
    c.insert_byte(b, case_sensitive);
    c
}

#[inline]
fn hex_digit_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

const UNSET_STATE: usize = usize::MAX;

#[derive(Debug, Clone)]
enum NfaState {
    Byte { class: ByteClass, next: usize },
    Split(usize, usize),
    Jump(usize),
    AnchorStart(usize),
    AnchorEnd(usize),
    Match,
}

#[derive(Clone, Copy)]
enum OutPatch {
    ByteNext(usize),
    Jump(usize),
    AnchorStart(usize),
    AnchorEnd(usize),
    SplitSecond(usize),
}

struct NfaFragment {
    start: usize,
    outs: Vec<OutPatch>,
}

struct CompiledNfa {
    states: Vec<NfaState>,
    start: usize,
    can_match_empty: bool,
    first_byte_class: ByteClass,
}

struct NfaBuilder {
    states: Vec<NfaState>,
}

impl NfaBuilder {
    fn new() -> Self {
        Self { states: Vec::new() }
    }

    fn push(&mut self, state: NfaState) -> CoreResult<usize> {
        if self.states.len() >= MAX_REGEX_NFA_STATES {
            return Err(CoreError::InvalidInput(format!(
                "正则表达式过于复杂，状态数超过上限 {MAX_REGEX_NFA_STATES} / Regex too complex"
            )));
        }
        let id = self.states.len();
        self.states.push(state);
        Ok(id)
    }

    fn patch(&mut self, outs: &[OutPatch], target: usize) {
        for &p in outs {
            match p {
                OutPatch::ByteNext(id) => {
                    if let NfaState::Byte { next, .. } = &mut self.states[id] {
                        *next = target;
                    }
                }
                OutPatch::Jump(id) => {
                    if let NfaState::Jump(next) = &mut self.states[id] {
                        *next = target;
                    }
                }
                OutPatch::AnchorStart(id) => {
                    if let NfaState::AnchorStart(next) = &mut self.states[id] {
                        *next = target;
                    }
                }
                OutPatch::AnchorEnd(id) => {
                    if let NfaState::AnchorEnd(next) = &mut self.states[id] {
                        *next = target;
                    }
                }
                OutPatch::SplitSecond(id) => {
                    if let NfaState::Split(_, second) = &mut self.states[id] {
                        *second = target;
                    }
                }
            }
        }
    }

    fn compile_ast(&mut self, ast: &RegexAst) -> CoreResult<NfaFragment> {
        match ast {
            RegexAst::Empty => {
                let s = self.push(NfaState::Jump(UNSET_STATE))?;
                Ok(NfaFragment {
                    start: s,
                    outs: vec![OutPatch::Jump(s)],
                })
            }
            RegexAst::Class(class) => {
                let s = self.push(NfaState::Byte {
                    class: *class,
                    next: UNSET_STATE,
                })?;
                Ok(NfaFragment {
                    start: s,
                    outs: vec![OutPatch::ByteNext(s)],
                })
            }
            RegexAst::AnchorStart => {
                let s = self.push(NfaState::AnchorStart(UNSET_STATE))?;
                Ok(NfaFragment {
                    start: s,
                    outs: vec![OutPatch::AnchorStart(s)],
                })
            }
            RegexAst::AnchorEnd => {
                let s = self.push(NfaState::AnchorEnd(UNSET_STATE))?;
                Ok(NfaFragment {
                    start: s,
                    outs: vec![OutPatch::AnchorEnd(s)],
                })
            }
            RegexAst::Concat(items) => {
                if items.is_empty() {
                    return self.compile_ast(&RegexAst::Empty);
                }
                let mut acc = self.compile_ast(&items[0])?;
                for item in &items[1..] {
                    let next = self.compile_ast(item)?;
                    self.patch(&acc.outs, next.start);
                    acc.outs = next.outs;
                }
                Ok(acc)
            }
            RegexAst::Alt(branches) => {
                if branches.is_empty() {
                    return self.compile_ast(&RegexAst::Empty);
                }
                let mut acc = self.compile_ast(&branches[0])?;
                for branch in &branches[1..] {
                    let right = self.compile_ast(branch)?;
                    let split = self.push(NfaState::Split(acc.start, right.start))?;
                    let mut outs = acc.outs;
                    outs.extend(right.outs);
                    acc = NfaFragment { start: split, outs };
                }
                Ok(acc)
            }
            RegexAst::Repeat { node, min, max } => {
                let mut parts: Vec<NfaFragment> = Vec::new();
                for _ in 0..*min {
                    parts.push(self.compile_ast(node)?);
                }
                match max {
                    None => {
                        let inner = self.compile_ast(node)?;
                        let split = self.push(NfaState::Split(inner.start, UNSET_STATE))?;
                        self.patch(&inner.outs, split);
                        parts.push(NfaFragment {
                            start: split,
                            outs: vec![OutPatch::SplitSecond(split)],
                        });
                    }
                    Some(max_v) => {
                        for _ in *min..*max_v {
                            let inner = self.compile_ast(node)?;
                            let split = self.push(NfaState::Split(inner.start, UNSET_STATE))?;
                            let mut outs = inner.outs;
                            outs.push(OutPatch::SplitSecond(split));
                            parts.push(NfaFragment { start: split, outs });
                        }
                    }
                }
                if parts.is_empty() {
                    return self.compile_ast(&RegexAst::Empty);
                }
                let mut iter = parts.into_iter();
                let mut acc = iter.next().unwrap();
                for part in iter {
                    self.patch(&acc.outs, part.start);
                    acc.outs = part.outs;
                }
                Ok(acc)
            }
        }
    }
}

impl CompiledNfa {
    fn compile(pattern: &str, case_sensitive: bool) -> CoreResult<Self> {
        if pattern.is_empty() {
            return Err(CoreError::InvalidInput(
                "正则表达式不能为空 / Regex pattern cannot be empty".into(),
            ));
        }
        if pattern.len() > MAX_REGEX_PATTERN_BYTES {
            return Err(CoreError::InvalidInput(format!(
                "正则表达式长度不能超过 {MAX_REGEX_PATTERN_BYTES} 字节 / Regex pattern exceeds {MAX_REGEX_PATTERN_BYTES} bytes"
            )));
        }

        let mut parser = RegexParser::new(pattern, case_sensitive);
        let ast = parser.parse()?;

        let mut builder = NfaBuilder::new();
        let root = builder.compile_ast(&ast)?;
        let match_state = builder.push(NfaState::Match)?;
        builder.patch(&root.outs, match_state);

        // Compute conservative first-byte class for O(1) fast-skip when NFA is idle.
        let mut can_match_empty = false;
        let mut first_byte_class = ByteClass::empty();
        let mut seen = vec![false; builder.states.len()];
        let mut stack = vec![root.start];
        while let Some(id) = stack.pop() {
            if id >= builder.states.len() || seen[id] {
                continue;
            }
            seen[id] = true;
            match &builder.states[id] {
                NfaState::Byte { class, .. } => first_byte_class.union_with(class),
                NfaState::Split(a, b) => {
                    stack.push(*b);
                    stack.push(*a);
                }
                NfaState::Jump(next) | NfaState::AnchorStart(next) | NfaState::AnchorEnd(next) => {
                    stack.push(*next);
                }
                NfaState::Match => can_match_empty = true,
            }
        }

        Ok(Self {
            states: builder.states,
            start: root.start,
            can_match_empty,
            first_byte_class,
        })
    }
}

struct NfaThreadSet {
    /// Active `Byte` state IDs in the current set.
    active: Vec<usize>,
    /// Generation stamp per NFA state to deduplicate in O(1).
    state_gen: Vec<u32>,
    /// Earliest match start offset recorded for each state in `gen`.
    state_start: Vec<u64>,
    /// Generation stamp for epsilon-closure expansion (also covers non-Byte states).
    eps_gen: Vec<u32>,
    eps_start: Vec<u64>,
    gen: u32,
    stack: Vec<(usize, u64)>,
}

impl NfaThreadSet {
    fn new(num_states: usize) -> Self {
        Self {
            active: Vec::with_capacity(num_states.min(64)),
            state_gen: vec![0; num_states],
            state_start: vec![0; num_states],
            eps_gen: vec![0; num_states],
            eps_start: vec![0; num_states],
            gen: 1,
            stack: Vec::with_capacity(64),
        }
    }

    fn reset_generation(&mut self) {
        self.active.clear();
        self.gen = self.gen.wrapping_add(1);
        if self.gen == 0 {
            self.state_gen.fill(0);
            self.eps_gen.fill(0);
            self.gen = 1;
        }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.active.is_empty()
    }

    /// Expands epsilon/anchor transitions from `(entry_state, thread_start)` at `abs_pos`,
    /// recording reachable `Byte` states into `self` and updating `best_match` on `Match`.
    #[allow(clippy::too_many_arguments)]
    fn add_closure(
        &mut self,
        nfa: &CompiledNfa,
        entry_state: usize,
        thread_start: u64,
        abs_pos: u64,
        at_start: bool,
        at_end: bool,
        best_match: &mut Option<(u64, u64)>,
    ) {
        let gen = self.gen;
        self.stack.clear();
        self.stack.push((entry_state, thread_start));
        while let Some((sid, start)) = self.stack.pop() {
            if sid >= nfa.states.len() {
                continue;
            }
            if self.eps_gen[sid] == gen && self.eps_start[sid] <= start {
                continue;
            }
            self.eps_gen[sid] = gen;
            self.eps_start[sid] = start;

            match nfa.states[sid] {
                NfaState::Byte { .. } => {
                    if self.state_gen[sid] != gen {
                        self.state_gen[sid] = gen;
                        self.state_start[sid] = start;
                        self.active.push(sid);
                    } else if start < self.state_start[sid] {
                        self.state_start[sid] = start;
                    }
                }
                NfaState::Split(a, b) => {
                    self.stack.push((b, start));
                    self.stack.push((a, start));
                }
                NfaState::Jump(next) => {
                    self.stack.push((next, start));
                }
                NfaState::AnchorStart(next) => {
                    if at_start {
                        self.stack.push((next, start));
                    }
                }
                NfaState::AnchorEnd(next) => {
                    if at_end {
                        self.stack.push((next, start));
                    }
                }
                NfaState::Match => {
                    let replace = match *best_match {
                        None => true,
                        Some((bs, be)) => start < bs || (start == bs && abs_pos > be),
                    };
                    if replace {
                        *best_match = Some((start, abs_pos));
                    }
                }
            }
        }
    }

    fn prune_for_match(&mut self, max_start: u64, abs_pos: u64) {
        let state_start = &self.state_start;
        self.active.retain(|&sid| {
            let st = state_start[sid];
            st <= max_start && abs_pos.saturating_sub(st) < MAX_REGEX_MATCH_BYTES as u64
        });
    }
}

/// Streams a binary file in 64 KiB overlapping chunks and searches for ASCII regular expression
/// matches using a zero-backtracking Thompson NFA engine (linear time, zero ReDoS risk).
///
/// Supported syntax: literals, `.`, `*`, `+`, `?`, `{m}`, `{m,}`, `{m,n}`, `[a-z]`, `[^...]`,
/// `^`, `$`, `\d`, `\D`, `\w`, `\W`, `\s`, `\S`, `\t`, `\n`, `\r`, `\0`, `\xHH`, `|`, `(...)`,
/// `(?:...)`.
///
/// Caps scan length at [`MAX_HEX_PATTERN_SCAN_BYTES`] (128 MiB) from `start_offset` and
/// clamps `max_matches` to `1..=2000`.
pub fn find_hex_regex_ascii(
    path: &str,
    regex_pattern: &str,
    case_sensitive: bool,
    start_offset: u64,
    max_matches: usize,
) -> CoreResult<HexPatternSearchResult> {
    let nfa = CompiledNfa::compile(regex_pattern, case_sensitive)?;
    let path_ref = Path::new(path);
    validate_path(path_ref)?;
    if !path_ref.is_file() {
        return Err(CoreError::NotFound(path_ref.display().to_string()));
    }

    let clamped_max = max_matches.clamp(1, MAX_HEX_PATTERN_MATCHES);
    let mut file = File::open(path_ref)?;
    let total_len = file.metadata()?.len();
    if start_offset >= total_len {
        return Ok(HexPatternSearchResult {
            total_matches: 0,
            truncated: false,
            scanned_bytes: 0,
            matches: Vec::new(),
        });
    }

    let remaining = total_len - start_offset;
    let scan_limit = remaining.min(MAX_HEX_PATTERN_SCAN_BYTES);
    let scan_capped = remaining > MAX_HEX_PATTERN_SCAN_BYTES;

    let initial_prev_byte = if start_offset > 0 {
        file.seek(SeekFrom::Start(start_offset - 1))?;
        let mut one = [0u8; 1];
        if read_up_to(&mut file, &mut one)? == 1 {
            Some(one[0])
        } else {
            None
        }
    } else {
        file.seek(SeekFrom::Start(0))?;
        None
    };

    let history_keep = MAX_REGEX_MATCH_BYTES + 4;
    let mut buf = vec![0u8; history_keep + 2 + STREAM_CHUNK_BYTES];
    let mut buf_base: u64 = start_offset;
    let mut valid: usize = 0;
    let mut pos: usize = 0;
    let mut total_read: u64 = 0;

    let mut curr = NfaThreadSet::new(nfa.states.len());
    let mut next = NfaThreadSet::new(nfa.states.len());
    let mut best_match: Option<(u64, u64)> = None;
    let mut last_non_empty_end: Option<u64> = None;

    let mut matches: Vec<HexWildcardMatch> = Vec::new();
    let mut truncated = false;

    'chunk_loop: loop {
        let to_read = (scan_limit - total_read).min(STREAM_CHUNK_BYTES as u64) as usize;
        let n = if to_read > 0 {
            read_up_to(&mut file, &mut buf[valid..valid + to_read])?
        } else {
            0
        };
        valid += n;
        total_read += n as u64;
        let is_final_chunk = total_read >= scan_limit || n == 0;
        let limit_pos = if is_final_chunk {
            valid
        } else {
            valid.saturating_sub(2)
        };

        let anchors_at = |p: usize, buf: &[u8], valid: usize, buf_base: u64| -> (bool, bool) {
            let abs = buf_base + p as u64;
            let prev = if p > 0 {
                Some(buf[p - 1])
            } else if abs == start_offset {
                initial_prev_byte
            } else {
                None
            };
            let at_start = abs == 0 || prev == Some(b'\n');
            let at_end = if p < valid {
                buf[p] == b'\n' || (buf[p] == b'\r' && p + 1 < valid && buf[p + 1] == b'\n')
            } else {
                abs == total_len
            };
            (at_start, at_end)
        };

        loop {
            if !is_final_chunk && pos >= limit_pos {
                break;
            }
            if is_final_chunk && pos > valid {
                break 'chunk_loop;
            }

            // Fast-skip bytes that cannot begin any match when NFA is idle.
            if curr.is_empty() && best_match.is_none() && !nfa.can_match_empty && pos < limit_pos {
                while pos < limit_pos && !nfa.first_byte_class.contains(buf[pos]) {
                    pos += 1;
                }
                if !is_final_chunk && pos >= limit_pos {
                    break;
                }
            }

            let abs_pos = buf_base + pos as u64;
            let (at_start, at_end) = anchors_at(pos, &buf, valid, buf_base);

            // Spawn a fresh match attempt starting at `abs_pos` when no match is pending.
            if best_match.is_none() {
                curr.add_closure(
                    &nfa,
                    nfa.start,
                    abs_pos,
                    abs_pos,
                    at_start,
                    at_end,
                    &mut best_match,
                );
            }

            // Finalize `best_match` once no live thread with `t_start <= b_start` remains.
            if let Some((b_start, b_end)) = best_match {
                curr.prune_for_match(b_start, abs_pos);
                if curr.is_empty() {
                    best_match = None;
                    let is_empty_at_prev_end =
                        b_start == b_end && last_non_empty_end == Some(b_start);
                    if !is_empty_at_prev_end {
                        if matches.len() < clamped_max {
                            let s_idx = (b_start - buf_base) as usize;
                            let e_idx = (b_end - buf_base) as usize;
                            let slice = &buf[s_idx..e_idx];
                            matches.push(HexWildcardMatch {
                                offset: b_start,
                                matched_hex: format_bytes_upper_hex(slice),
                                preview_ascii: format_preview_ascii(slice),
                            });
                            if b_end > b_start {
                                last_non_empty_end = Some(b_end);
                            }
                        } else {
                            truncated = true;
                            break 'chunk_loop;
                        }
                    }
                    let resume_abs = if b_end == b_start { b_end + 1 } else { b_end };
                    pos = (resume_abs - buf_base) as usize;
                    curr.reset_generation();
                    continue;
                }
            }

            // End of final chunk: flush any remaining pending match or finish.
            if pos == valid {
                if let Some((b_start, b_end)) = best_match.take() {
                    curr.reset_generation();
                    let is_empty_at_prev_end =
                        b_start == b_end && last_non_empty_end == Some(b_start);
                    if !is_empty_at_prev_end {
                        if matches.len() < clamped_max {
                            let s_idx = (b_start - buf_base) as usize;
                            let e_idx = (b_end - buf_base) as usize;
                            let slice = &buf[s_idx..e_idx];
                            matches.push(HexWildcardMatch {
                                offset: b_start,
                                matched_hex: format_bytes_upper_hex(slice),
                                preview_ascii: format_preview_ascii(slice),
                            });
                            if b_end > b_start {
                                last_non_empty_end = Some(b_end);
                            }
                        } else {
                            truncated = true;
                            break 'chunk_loop;
                        }
                    }
                    if b_end < abs_pos {
                        let resume_abs = if b_end == b_start { b_end + 1 } else { b_end };
                        pos = (resume_abs - buf_base) as usize;
                        continue;
                    }
                }
                break 'chunk_loop;
            }

            // Consume byte `buf[pos]` and step all live NFA threads forward.
            let b = buf[pos];
            let next_pos = pos + 1;
            let next_abs = abs_pos + 1;
            let (next_at_start, next_at_end) = anchors_at(next_pos, &buf, valid, buf_base);

            next.reset_generation();
            for &sid in &curr.active {
                let t_start = curr.state_start[sid];
                if abs_pos.saturating_sub(t_start) >= MAX_REGEX_MATCH_BYTES as u64 {
                    continue;
                }
                if let NfaState::Byte { class, next: target } = nfa.states[sid] {
                    if class.contains(b) {
                        next.add_closure(
                            &nfa,
                            target,
                            t_start,
                            next_abs,
                            next_at_start,
                            next_at_end,
                            &mut best_match,
                        );
                    }
                }
            }

            std::mem::swap(&mut curr, &mut next);
            pos = next_pos;
        }

        if is_final_chunk {
            break;
        }

        // Retain `history_keep` bytes before `pos` plus unprocessed lookahead bytes.
        let keep = pos.min(history_keep);
        let copy_start = pos - keep;
        let copy_len = valid - copy_start;
        buf.copy_within(copy_start..valid, 0);
        buf_base += copy_start as u64;
        pos = keep;
        valid = copy_len;
    }

    if !truncated && scan_capped && total_read >= scan_limit {
        truncated = true;
    }

    Ok(HexPatternSearchResult {
        total_matches: matches.len(),
        truncated,
        scanned_bytes: total_read,
        matches,
    })
}

// ===========================================================================
// 2. Extended Data Inspector
// ===========================================================================

/// Decodes an IEEE-754 binary16 bit pattern into an exact `f32`.
fn decode_ieee754_f16(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 0x1) << 31;
    let exp = u32::from((bits >> 10) & 0x1F);
    let mant = u32::from(bits & 0x03FF);

    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            // Subnormal binary16: value = (-1)^sign * mant * 2^-24
            let mut e = 113u32; // 127 - 14
            let mut m = mant;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((m & 0x03FF) << 13)
        }
    } else if exp == 31 {
        // Infinity (mant == 0) or NaN (mant != 0)
        sign | (0xFF << 23) | (mant << 13)
    } else {
        // Normalized binary16
        sign | ((exp + 112) << 23) | (mant << 13)
    };

    f32::from_bits(f32_bits)
}

/// Howard Hinnant's civil-from-days algorithm converting days since `1970-01-01` to `(year, month, day)`.
fn civil_from_days(days_since_unix_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_unix_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

/// Formats a Unix timestamp in seconds as `YYYY-MM-DD HH:MM:SS UTC` for years `1970..=2999`.
fn format_unix_utc(secs: i64) -> Option<String> {
    if !(0..=MAX_UNIX_TIMESTAMP_SECS).contains(&secs) {
        return None;
    }
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    if !(1970..=2999).contains(&year) {
        return None;
    }
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;
    Some(format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC"
    ))
}

fn decode_uleb128_u64(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() {
        return None;
    }
    let mut result = 0u64;
    for (idx, &b) in bytes.iter().take(10).enumerate() {
        let shift = (idx as u32) * 7;
        let low = u64::from(b & 0x7F);
        if shift == 63 {
            if (b & 0x80) != 0 || low > 1 {
                return None;
            }
            result |= low << 63;
            return Some(result);
        }
        result |= low << shift;
        if (b & 0x80) == 0 {
            return Some(result);
        }
    }
    None
}

fn decode_sleb128_i64(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() {
        return None;
    }
    let mut result = 0i64;
    for (idx, &b) in bytes.iter().take(10).enumerate() {
        let shift = (idx as u32) * 7;
        let low = b & 0x7F;
        if shift == 63 {
            if (b & 0x80) != 0 || (b != 0x00 && b != 0x7F) {
                return None;
            }
            result |= i64::from(low & 1) << 63;
            return Some(result);
        }
        result |= i64::from(low) << shift;
        let next_shift = shift + 7;
        if (b & 0x80) == 0 {
            if next_shift < 64 && (b & 0x40) != 0 {
                result |= (!0i64) << next_shift;
            }
            return Some(result);
        }
    }
    None
}

/// Inspects extended binary data types starting at `bytes[0]`.
///
/// Honors `little_endian` for multi-byte numeric types (`f16`, `unix_ts32`, `unix_ts64`,
/// `win_filetime`, `rgb565`, and Microsoft mixed-endian GUID vs RFC 4122 BE UUID).
/// Network addresses (`ipv4`, `ipv6`) and byte-ordered `rgba8888` follow canonical wire/memory order.
pub fn inspect_hex_extended_types(bytes: &[u8], little_endian: bool) -> HexExtendedInspector {
    let bitfield = if let Some(&b0) = bytes.first() {
        std::array::from_fn(|i| ((b0 >> (7 - i)) & 1) != 0)
    } else {
        [false; 8]
    };

    let (float16, rgb565_hex) = if bytes.len() >= 2 {
        let raw = if little_endian {
            u16::from_le_bytes([bytes[0], bytes[1]])
        } else {
            u16::from_be_bytes([bytes[0], bytes[1]])
        };
        let r5 = ((raw >> 11) & 0x1F) as u8;
        let g6 = ((raw >> 5) & 0x3F) as u8;
        let b5 = (raw & 0x1F) as u8;
        let r8 = (r5 << 3) | (r5 >> 2);
        let g8 = (g6 << 2) | (g6 >> 4);
        let b8 = (b5 << 3) | (b5 >> 2);
        (
            Some(decode_ieee754_f16(raw)),
            Some(format!("#{r8:02X}{g8:02X}{b8:02X}")),
        )
    } else {
        (None, None)
    };

    let (unix_ts32_utc, rgba8888_hex, ipv4) = if bytes.len() >= 4 {
        let ts32 = if little_endian {
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        } else {
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        };
        (
            format_unix_utc(i64::from(ts32)),
            Some(format!(
                "#{:02X}{:02X}{:02X}{:02X}",
                bytes[0], bytes[1], bytes[2], bytes[3]
            )),
            Some(Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]).to_string()),
        )
    } else {
        (None, None, None)
    };

    let (unix_ts64_utc, win_filetime_utc) = if bytes.len() >= 8 {
        let arr: [u8; 8] = bytes[..8].try_into().unwrap();
        let ts64 = if little_endian {
            i64::from_le_bytes(arr)
        } else {
            i64::from_be_bytes(arr)
        };
        let ft_raw = if little_endian {
            u64::from_le_bytes(arr)
        } else {
            u64::from_be_bytes(arr)
        };
        let epoch_ticks = WINDOWS_TO_UNIX_EPOCH_SECS * FILETIME_TICKS_PER_SEC;
        let ft_utc = ft_raw.checked_sub(epoch_ticks).and_then(|ticks| {
            let secs = ticks / FILETIME_TICKS_PER_SEC;
            i64::try_from(secs).ok().and_then(format_unix_utc)
        });
        (format_unix_utc(ts64), ft_utc)
    } else {
        (None, None)
    };

    let (ipv6, guid_uuid) = if bytes.len() >= 16 {
        let octets: [u8; 16] = bytes[..16].try_into().unwrap();
        let ip6 = Ipv6Addr::from(octets).to_string();
        let (d1, d2, d3) = if little_endian {
            (
                u32::from_le_bytes([octets[0], octets[1], octets[2], octets[3]]),
                u16::from_le_bytes([octets[4], octets[5]]),
                u16::from_le_bytes([octets[6], octets[7]]),
            )
        } else {
            (
                u32::from_be_bytes([octets[0], octets[1], octets[2], octets[3]]),
                u16::from_be_bytes([octets[4], octets[5]]),
                u16::from_be_bytes([octets[6], octets[7]]),
            )
        };
        let d4_hi = u16::from_be_bytes([octets[8], octets[9]]);
        let guid = format!(
            "{d1:08x}-{d2:04x}-{d3:04x}-{d4_hi:04x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            octets[10], octets[11], octets[12], octets[13], octets[14], octets[15]
        );
        (Some(ip6), Some(guid))
    } else {
        (None, None)
    };

    let uleb128 = decode_uleb128_u64(bytes).map(|v| v.to_string());
    let sleb128 = decode_sleb128_i64(bytes).map(|v| v.to_string());

    HexExtendedInspector {
        byte_count: bytes.len(),
        bitfield,
        float16,
        unix_ts32_utc,
        unix_ts64_utc,
        win_filetime_utc,
        rgb565_hex,
        rgba8888_hex,
        ipv4,
        ipv6,
        guid_uuid,
        uleb128,
        sleb128,
    }
}

// ===========================================================================
// 3. Export Hex Slice as Code Snippet
// ===========================================================================

fn sanitize_identifier(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "data".to_string();
    }
    let mut out = String::with_capacity(trimmed.len().min(64) + 1);
    let mut has_valid = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
            has_valid = true;
        } else if !out.ends_with('_') {
            out.push('_');
        }
        if out.len() >= 64 {
            break;
        }
    }
    if !has_valid || out.is_empty() {
        return "data".to_string();
    }
    if out.as_bytes()[0].is_ascii_digit() {
        out.insert(0, '_');
    }
    out
}

fn encode_base64_standard(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut i = 0usize;
    while i + 3 <= bytes.len() {
        let n = (u32::from(bytes[i]) << 16)
            | (u32::from(bytes[i + 1]) << 8)
            | u32::from(bytes[i + 2]);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
        i += 3;
    }
    let rem = &bytes[i..];
    match rem.len() {
        1 => {
            let n = u32::from(rem[0]) << 16;
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push('=');
            out.push('=');
        }
        2 => {
            let n = (u32::from(rem[0]) << 16) | (u32::from(rem[1]) << 8);
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

fn format_hexdump(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let rows = bytes.len().div_ceil(16);
    let mut out = String::with_capacity(rows * 80);
    for (row_idx, chunk) in bytes.chunks(16).enumerate() {
        if row_idx > 0 {
            out.push('\n');
        }
        let offset = row_idx * 16;
        let _ = write!(&mut out, "{offset:08X}  ");
        for i in 0..16 {
            if i == 8 {
                out.push(' ');
            }
            if let Some(&b) = chunk.get(i) {
                let _ = write!(&mut out, "{b:02X} ");
            } else {
                out.push_str("   ");
            }
        }
        out.push(' ');
        out.push('|');
        for &b in chunk {
            if (0x20..=0x7E).contains(&b) {
                out.push(b as char);
            } else {
                out.push('.');
            }
        }
        out.push('|');
    }
    out
}

/// Exports a binary byte slice as a ready-to-paste code snippet or formatted dump.
///
/// Supported `format` values:
/// - `"c_array"` (alias `"c"`, `"c-array"`)
/// - `"rust_slice"` (alias `"rust"`, `"rust-slice"`)
/// - `"python_bytes"` (alias `"python"`, `"python-bytes"`)
/// - `"base64"` (alias `"b64"`)
/// - `"hexdump"` (alias `"hex_dump"`, `"hex-dump"`)
///
/// `var_name` is sanitized to a safe ASCII identifier matching `[A-Za-z_][A-Za-z0-9_]*`.
/// Slices larger than [`MAX_EXPORT_SLICE_BYTES`] (256 KiB) are rejected to protect UI responsiveness.
pub fn export_hex_slice_as_code(bytes: &[u8], format: &str, var_name: &str) -> CoreResult<String> {
    if bytes.len() > MAX_EXPORT_SLICE_BYTES {
        return Err(CoreError::InvalidInput(format!(
            "导出字节片段不能超过 256 KiB (当前 {} 字节) / Slice exceeds 256 KiB export limit",
            bytes.len()
        )));
    }
    let ident = sanitize_identifier(var_name);
    let fmt = format.trim().to_ascii_lowercase();

    match fmt.as_str() {
        "c_array" | "c" | "c-array" => {
            if bytes.is_empty() {
                return Ok(format!(
                    "const unsigned char {ident}[1] = {{ 0x00 }}; /* empty slice (0 bytes) */"
                ));
            }
            let mut out = String::with_capacity(bytes.len() * 6 + 64);
            let _ = writeln!(
                &mut out,
                "const unsigned char {ident}[{}] = {{",
                bytes.len()
            );
            for (row_idx, chunk) in bytes.chunks(12).enumerate() {
                out.push_str("    ");
                let is_last_row = (row_idx + 1) * 12 >= bytes.len();
                for (i, &b) in chunk.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    let _ = write!(&mut out, "0x{b:02X}");
                }
                if !is_last_row {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str("};");
            Ok(out)
        }
        "rust_slice" | "rust" | "rust-slice" => {
            if bytes.is_empty() {
                return Ok(format!("let {ident}: &[u8] = &[];"));
            }
            let mut out = String::with_capacity(bytes.len() * 6 + 48);
            let _ = writeln!(&mut out, "let {ident}: &[u8] = &[");
            for chunk in bytes.chunks(12) {
                out.push_str("    ");
                for (i, &b) in chunk.iter().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    let _ = write!(&mut out, "0x{b:02X},");
                }
                out.push('\n');
            }
            out.push_str("];");
            Ok(out)
        }
        "python_bytes" | "python" | "python-bytes" => {
            if bytes.is_empty() {
                return Ok(format!("{ident} = b\"\""));
            }
            if bytes.len() <= 16 {
                let mut out = String::with_capacity(ident.len() + bytes.len() * 4 + 8);
                let _ = write!(&mut out, "{ident} = b\"");
                for &b in bytes {
                    let _ = write!(&mut out, "\\x{b:02x}");
                }
                out.push('"');
                return Ok(out);
            }
            let mut out = String::with_capacity(bytes.len() * 5 + 48);
            let _ = writeln!(&mut out, "{ident} = (");
            for chunk in bytes.chunks(16) {
                out.push_str("    b\"");
                for &b in chunk {
                    let _ = write!(&mut out, "\\x{b:02x}");
                }
                out.push_str("\"\n");
            }
            out.push(')');
            Ok(out)
        }
        "base64" | "b64" => Ok(encode_base64_standard(bytes)),
        "hexdump" | "hex_dump" | "hex-dump" => Ok(format_hexdump(bytes)),
        _ => Err(CoreError::InvalidInput(format!(
            "不支持的代码片段导出格式: {format} (支持 c_array / rust_slice / python_bytes / base64 / hexdump)"
        ))),
    }
}

// ===========================================================================
// Unit Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempFileGuard {
        path: PathBuf,
    }

    impl TempFileGuard {
        fn write(name: &str, data: &[u8]) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("cleardiff_hex_sext_{pid}_{seq}_{name}"));
            std::fs::write(&path, data).expect("write temp file");
            Self { path }
        }

        fn path_str(&self) -> &str {
            self.path.to_str().expect("valid utf8 temp path")
        }
    }

    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    // --- 1A. Wildcard Hex Pattern Tests ---

    #[test]
    fn parse_wildcard_hex_pattern_supports_full_and_nibble_masks() {
        let parsed = parse_wildcard_hex_pattern("48 8B ?? 4? ?F, ab 0x1?").unwrap();
        assert_eq!(
            parsed,
            vec![
                (0x48, 0xFF),
                (0x8B, 0xFF),
                (0x00, 0x00),
                (0x40, 0xF0),
                (0x0F, 0x0F),
                (0xAB, 0xFF),
                (0x10, 0xF0),
            ]
        );

        let compact = parse_wildcard_hex_pattern("488B??4??F").unwrap();
        assert_eq!(
            compact,
            vec![
                (0x48, 0xFF),
                (0x8B, 0xFF),
                (0x00, 0x00),
                (0x40, 0xF0),
                (0x0F, 0x0F),
            ]
        );
    }

    #[test]
    fn parse_wildcard_hex_pattern_rejects_invalid_and_oversized() {
        assert!(parse_wildcard_hex_pattern("").is_err());
        assert!(parse_wildcard_hex_pattern("   ,  ").is_err());
        assert!(parse_wildcard_hex_pattern("4").is_err());
        assert!(parse_wildcard_hex_pattern("?").is_err());
        assert!(parse_wildcard_hex_pattern("48 8G").is_err());

        let exact_256 = "AA ".repeat(256);
        assert_eq!(parse_wildcard_hex_pattern(&exact_256).unwrap().len(), 256);

        let over_256 = "AA ".repeat(257);
        assert!(parse_wildcard_hex_pattern(&over_256).is_err());
    }

    #[test]
    fn find_hex_wildcard_pattern_crosses_64k_chunk_boundaries() {
        // Place hits before, straddling (multiple alignments), and after the 64 KiB boundary.
        let mut data = vec![0x00u8; 150_000];
        let hits: &[(usize, [u8; 5])] = &[
            (16, [0x48, 0x8B, 0x01, 0x41, 0x0F]),
            (65_532, [0x48, 0x8B, 0xAA, 0x42, 0x1F]), // 4 bytes in chunk 0, 1 byte in chunk 1
            (65_535, [0x48, 0x8B, 0xFF, 0x4D, 0x9F]), // 1 byte in chunk 0, 4 bytes in chunk 1
            (131_070, [0x48, 0x8B, 0x55, 0x4E, 0xEF]), // crosses 128 KiB boundary
        ];
        // Note: 65_532..65_537 overlaps 65_535, so test two distinct non-overlapping boundary files
        // plus one exact straddle at 65_534 (2 bytes in chunk 0, 3 in chunk 1).
        data[16..21].copy_from_slice(&hits[0].1);
        data[65_534..65_539].copy_from_slice(&[0x48, 0x8B, 0x41, 0x42, 0x2F]); // ASCII: "H.AB/"
        data[131_070..131_075].copy_from_slice(&hits[3].1);
        // Near-misses that must NOT match:
        data[500..505].copy_from_slice(&[0x48, 0x8B, 0x99, 0x5A, 0x0F]); // 0x5A fails `4?`
        data[600..605].copy_from_slice(&[0x48, 0x8B, 0x99, 0x4A, 0x0E]); // 0x0E fails `?F`

        let f = TempFileGuard::write("wildcard_64k.bin", &data);
        let res = find_hex_wildcard_pattern(f.path_str(), "48 8B ?? 4? ?F", 0, 100).unwrap();
        assert!(!res.truncated);
        assert_eq!(res.scanned_bytes, data.len() as u64);
        assert_eq!(res.total_matches, 3);
        assert_eq!(res.matches[0].offset, 16);
        assert_eq!(res.matches[1].offset, 65_534);
        assert_eq!(res.matches[1].matched_hex, "48 8B 41 42 2F");
        assert_eq!(res.matches[1].preview_ascii, "H.AB/");
        assert_eq!(res.matches[2].offset, 131_070);

        // Verify start_offset skips earlier match and max_matches clamping & truncation.
        let res2 = find_hex_wildcard_pattern(f.path_str(), "48 8B ?? 4? ?F", 17, 1).unwrap();
        assert!(res2.truncated);
        assert_eq!(res2.total_matches, 1);
        assert_eq!(res2.matches[0].offset, 65_534);

        // max_matches == 0 clamps to 1
        let res_zero = find_hex_wildcard_pattern(f.path_str(), "48 8B ?? 4? ?F", 0, 0).unwrap();
        assert!(res_zero.truncated);
        assert_eq!(res_zero.total_matches, 1);
        assert_eq!(res_zero.matches[0].offset, 16);

        // Verify 1-byte-before-boundary straddle at 65_535 as well.
        let mut data2 = vec![0x11u8; 70_000];
        data2[65_535..65_540].copy_from_slice(&[0x48, 0x8B, 0xFF, 0x4D, 0x9F]);
        let f2 = TempFileGuard::write("wildcard_65535.bin", &data2);
        let res3 = find_hex_wildcard_pattern(f2.path_str(), "48 8B ?? 4? ?F", 0, 10).unwrap();
        assert_eq!(res3.total_matches, 1);
        assert_eq!(res3.matches[0].offset, 65_535);
    }

    // --- 1B. Streaming ASCII Regex Tests ---

    #[test]
    fn find_hex_regex_ascii_supports_classes_alternation_anchors_and_case() {
        let content = b"START\nHTTP/1.1 200 OK\r\nhttp/1.0 404\nERR_42 WARN_07\nEND";
        let f = TempFileGuard::write("regex_features.bin", content);

        // Case-sensitive vs case-insensitive
        let cs = find_hex_regex_ascii(f.path_str(), r"HTTP/1\.[01]", true, 0, 50).unwrap();
        assert_eq!(cs.total_matches, 1);
        assert_eq!(cs.matches[0].offset, 6);
        assert_eq!(cs.matches[0].preview_ascii, "HTTP/1.1");

        let ci = find_hex_regex_ascii(f.path_str(), r"HTTP/1\.[01]", false, 0, 50).unwrap();
        assert_eq!(ci.total_matches, 2);
        assert_eq!(ci.matches[0].preview_ascii, "HTTP/1.1");
        assert_eq!(ci.matches[1].preview_ascii, "http/1.0");

        // Alternation, \w, \d, +, character classes
        let alt = find_hex_regex_ascii(f.path_str(), r"(ERR|WARN)_\d+", true, 0, 50).unwrap();
        assert_eq!(alt.total_matches, 2);
        assert_eq!(alt.matches[0].preview_ascii, "ERR_42");
        assert_eq!(alt.matches[1].preview_ascii, "WARN_07");

        // Anchors ^ and $ across LF, CRLF, BOF, EOF
        let start_only = find_hex_regex_ascii(f.path_str(), r"^START$", true, 0, 50).unwrap();
        assert_eq!(start_only.total_matches, 1);
        assert_eq!(start_only.matches[0].offset, 0);

        let crlf_line =
            find_hex_regex_ascii(f.path_str(), r"^HTTP/1\.1\s+[0-9]+\s+OK$", true, 0, 50).unwrap();
        assert_eq!(crlf_line.total_matches, 1);
        assert_eq!(crlf_line.matches[0].preview_ascii, "HTTP/1.1 200 OK");

        let eof_anchor = find_hex_regex_ascii(f.path_str(), r"^END$", true, 0, 50).unwrap();
        assert_eq!(eof_anchor.total_matches, 1);
        assert_eq!(eof_anchor.matches[0].preview_ascii, "END");

        // Non-matching mid-line ^ anchor
        let bad_anchor = find_hex_regex_ascii(f.path_str(), r"^200", true, 0, 50).unwrap();
        assert_eq!(bad_anchor.total_matches, 0);
    }

    #[test]
    fn find_hex_regex_ascii_crosses_64k_boundary_and_resists_redos() {
        let mut data = vec![b'.'; 140_000];
        let token = b"KEY_2027_ABCD";
        data[65_532..65_532 + token.len()].copy_from_slice(token);
        let f = TempFileGuard::write("regex_64k.bin", &data);

        let res = find_hex_regex_ascii(f.path_str(), r"KEY_[0-9]{4}_[A-Z]+", true, 0, 50).unwrap();
        assert_eq!(res.total_matches, 1);
        assert!(!res.truncated);
        assert_eq!(res.matches[0].offset, 65_532);
        assert_eq!(res.matches[0].preview_ascii, "KEY_2027_ABCD");

        // ReDoS stress test: `(a+)+b` on 80,000 'a's + 'c' must complete in linear time (zero backtracking).
        let mut redos = vec![b'a'; 80_000];
        redos.push(b'c');
        let f_redos = TempFileGuard::write("regex_redos.bin", &redos);
        let t0 = Instant::now();
        let res_redos = find_hex_regex_ascii(f_redos.path_str(), r"(a+)+b", true, 0, 50).unwrap();
        let elapsed = t0.elapsed();
        assert_eq!(res_redos.total_matches, 0);
        assert!(
            elapsed < Duration::from_secs(2),
            "Thompson NFA took too long on ReDoS input: {elapsed:?}"
        );

        // Leftmost-longest rewind test: `abcd|b` on `abcb` must find both `b` matches.
        let f_rew = TempFileGuard::write("regex_rewind.bin", b"abcb");
        let res_rew = find_hex_regex_ascii(f_rew.path_str(), r"abcd|b", true, 0, 50).unwrap();
        assert_eq!(res_rew.total_matches, 2);
        assert_eq!(res_rew.matches[0].offset, 1);
        assert_eq!(res_rew.matches[1].offset, 3);
    }

    #[test]
    fn find_hex_regex_ascii_rejects_malformed_patterns() {
        let f = TempFileGuard::write("regex_invalid.bin", b"hello");
        assert!(find_hex_regex_ascii(f.path_str(), "", true, 0, 10).is_err());
        assert!(find_hex_regex_ascii(f.path_str(), "[a-z", true, 0, 10).is_err());
        assert!(find_hex_regex_ascii(f.path_str(), "(abc", true, 0, 10).is_err());
        assert!(find_hex_regex_ascii(f.path_str(), "abc)", true, 0, 10).is_err());
        assert!(find_hex_regex_ascii(f.path_str(), "[z-a]", true, 0, 10).is_err());
        assert!(find_hex_regex_ascii(f.path_str(), "*abc", true, 0, 10).is_err());
        assert!(find_hex_regex_ascii(f.path_str(), r"abc\", true, 0, 10).is_err());
    }

    // --- 2. Extended Data Inspector Tests ---

    #[test]
    fn inspect_hex_extended_types_decodes_f16_special_and_normal_values() {
        // 1.0 (0x3C00), -2.5 (0xC100), +0.0 (0x0000), -0.0 (0x8000), +Inf (0x7C00), -Inf (0xFC00), NaN (0x7E00), subnormal 2^-24 (0x0001)
        let one = inspect_hex_extended_types(&0x3C00u16.to_le_bytes(), true);
        assert_eq!(one.float16, Some(1.0));

        let neg_two_half = inspect_hex_extended_types(&0xC100u16.to_be_bytes(), false);
        assert_eq!(neg_two_half.float16, Some(-2.5));

        let zero = inspect_hex_extended_types(&0x0000u16.to_le_bytes(), true);
        assert_eq!(zero.float16, Some(0.0));
        assert!(zero.float16.unwrap().is_sign_positive());

        let neg_zero = inspect_hex_extended_types(&0x8000u16.to_le_bytes(), true);
        assert_eq!(neg_zero.float16, Some(-0.0));
        assert!(neg_zero.float16.unwrap().is_sign_negative());

        let pos_inf = inspect_hex_extended_types(&0x7C00u16.to_le_bytes(), true);
        assert_eq!(pos_inf.float16, Some(f32::INFINITY));

        let neg_inf = inspect_hex_extended_types(&0xFC00u16.to_le_bytes(), true);
        assert_eq!(neg_inf.float16, Some(f32::NEG_INFINITY));

        let nan = inspect_hex_extended_types(&0x7E00u16.to_le_bytes(), true);
        assert!(nan.float16.unwrap().is_nan());

        let min_sub = inspect_hex_extended_types(&0x0001u16.to_le_bytes(), true);
        assert_eq!(min_sub.float16, Some(2.0f32.powi(-24)));
    }

    #[test]
    fn inspect_hex_extended_types_decodes_unix_timestamps_and_windows_filetime() {
        // 2024-02-29 12:34:56 UTC (leap day!) = 1_709_210_096
        let ts: u32 = 1_709_210_096;
        let r32 = inspect_hex_extended_types(&ts.to_le_bytes(), true);
        assert_eq!(r32.unix_ts32_utc.as_deref(), Some("2024-02-29 12:34:56 UTC"));
        assert_eq!(r32.unix_ts64_utc, None);

        // 2999-12-31 23:59:59 UTC = 32_503_679_999 (upper boundary)
        let r64 = inspect_hex_extended_types(&32_503_679_999i64.to_le_bytes(), true);
        assert_eq!(r64.unix_ts64_utc.as_deref(), Some("2999-12-31 23:59:59 UTC"));

        // 3000-01-01 00:00:00 UTC = 32_503_680_000 (out of 1970..=2999 range -> None)
        let r64_oob = inspect_hex_extended_types(&32_503_680_000i64.to_le_bytes(), true);
        assert_eq!(r64_oob.unix_ts64_utc, None);

        // Windows FILETIME for 2024-01-01 00:00:00 UTC = (1_704_067_200 + 11_644_473_600) * 10_000_000
        let ft_2024: u64 = (1_704_067_200 + WINDOWS_TO_UNIX_EPOCH_SECS) * FILETIME_TICKS_PER_SEC;
        let r_ft = inspect_hex_extended_types(&ft_2024.to_le_bytes(), true);
        assert_eq!(
            r_ft.win_filetime_utc.as_deref(),
            Some("2024-01-01 00:00:00 UTC")
        );

        // Windows FILETIME at Unix epoch (1970-01-01 00:00:00 UTC)
        let ft_epoch: u64 = WINDOWS_TO_UNIX_EPOCH_SECS * FILETIME_TICKS_PER_SEC;
        let r_ft0 = inspect_hex_extended_types(&ft_epoch.to_be_bytes(), false);
        assert_eq!(
            r_ft0.win_filetime_utc.as_deref(),
            Some("1970-01-01 00:00:00 UTC")
        );
    }

    #[test]
    fn inspect_hex_extended_types_decodes_colors_ips_guid_leb128_and_bitfield() {
        // Bitfield of 0xA5 (1010_0101)
        let bf = inspect_hex_extended_types(&[0xA5], true);
        assert_eq!(bf.byte_count, 1);
        assert_eq!(
            bf.bitfield,
            [true, false, true, false, false, true, false, true]
        );
        assert!(bf.float16.is_none());

        // RGB565 pure red (0xF800), pure green (0x07E0), pure blue (0x001F), white (0xFFFF)
        assert_eq!(
            inspect_hex_extended_types(&0xF800u16.to_le_bytes(), true)
                .rgb565_hex
                .as_deref(),
            Some("#FF0000")
        );
        assert_eq!(
            inspect_hex_extended_types(&0x07E0u16.to_le_bytes(), true)
                .rgb565_hex
                .as_deref(),
            Some("#00FF00")
        );
        assert_eq!(
            inspect_hex_extended_types(&0x001Fu16.to_be_bytes(), false)
                .rgb565_hex
                .as_deref(),
            Some("#0000FF")
        );

        // RGBA8888 & IPv4
        let px = [192u8, 168, 1, 255];
        let r_px = inspect_hex_extended_types(&px, true);
        assert_eq!(r_px.rgba8888_hex.as_deref(), Some("#C0A801FF"));
        assert_eq!(r_px.ipv4.as_deref(), Some("192.168.1.255"));

        // IPv6 + GUID (Microsoft mixed-endian LE vs RFC 4122 BE UUID)
        let raw16: [u8; 16] = [
            0x33, 0x22, 0x11, 0x00, 0x55, 0x44, 0x77, 0x66, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ];
        let r_le = inspect_hex_extended_types(&raw16, true);
        assert_eq!(
            r_le.guid_uuid.as_deref(),
            Some("00112233-4455-6677-8899-aabbccddeeff")
        );
        assert_eq!(
            r_le.ipv6.as_deref(),
            Some("3322:1100:5544:7766:8899:aabb:ccdd:eeff")
        );

        let r_be = inspect_hex_extended_types(&raw16, false);
        assert_eq!(
            r_be.guid_uuid.as_deref(),
            Some("33221100-5544-7766-8899-aabbccddeeff")
        );

        // IPv6 ::1 compression check
        let mut lo6 = [0u8; 16];
        lo6[15] = 1;
        assert_eq!(
            inspect_hex_extended_types(&lo6, true).ipv6.as_deref(),
            Some("::1")
        );

        // ULEB128 = 624485 (`[0xE5, 0x8E, 0x26]`)
        let r_uleb = inspect_hex_extended_types(&[0xE5, 0x8E, 0x26], true);
        assert_eq!(r_uleb.uleb128.as_deref(), Some("624485"));

        // SLEB128 = -123456 (`[0xC0, 0xBB, 0x78]`) and -1 (`[0x7F]`)
        let r_sleb = inspect_hex_extended_types(&[0xC0, 0xBB, 0x78], true);
        assert_eq!(r_sleb.sleb128.as_deref(), Some("-123456"));
        assert_eq!(
            inspect_hex_extended_types(&[0x7F], true).sleb128.as_deref(),
            Some("-1")
        );

        // Unterminated LEB128 returns None
        let r_unterm = inspect_hex_extended_types(&[0x80], true);
        assert_eq!(r_unterm.uleb128, None);
        assert_eq!(r_unterm.sleb128, None);

        // Empty slice returns all None and zeroed bitfield
        let empty = inspect_hex_extended_types(&[], true);
        assert_eq!(empty.byte_count, 0);
        assert_eq!(empty.bitfield, [false; 8]);
        assert!(empty.float16.is_none());
        assert!(empty.uleb128.is_none());
    }

    // --- 3. Code Snippet Export Tests ---

    #[test]
    fn export_hex_slice_as_code_supports_all_five_formats_and_sanitizes_var_name() {
        let sample = b"Hello\x00\xFF";

        let c_out = export_hex_slice_as_code(sample, "c_array", "123-my.buf!").unwrap();
        assert!(c_out.starts_with("const unsigned char _123_my_buf_[7] = {"));
        assert!(c_out.contains("0x48, 0x65, 0x6C, 0x6C, 0x6F, 0x00, 0xFF"));
        assert!(c_out.ends_with("};"));

        let rs_out = export_hex_slice_as_code(sample, "rust_slice", "  ").unwrap();
        assert!(rs_out.starts_with("let data: &[u8] = &["));
        assert!(rs_out.contains("0x48, 0x65, 0x6C, 0x6C, 0x6F, 0x00, 0xFF,"));
        assert!(rs_out.ends_with("];"));

        let py_out = export_hex_slice_as_code(sample, "python_bytes", "payload").unwrap();
        assert_eq!(py_out, r#"payload = b"\x48\x65\x6c\x6c\x6f\x00\xff""#);

        // Multi-line Python bytes (> 16 bytes)
        let long_buf: Vec<u8> = (0u8..20).collect();
        let py_multi = export_hex_slice_as_code(&long_buf, "python_bytes", "long_buf").unwrap();
        assert!(py_multi.starts_with("long_buf = (\n    b\"\\x00"));
        assert!(py_multi.ends_with(')'));

        // Base64 RFC 4648 vectors
        assert_eq!(export_hex_slice_as_code(b"", "base64", "x").unwrap(), "");
        assert_eq!(
            export_hex_slice_as_code(b"f", "base64", "x").unwrap(),
            "Zg=="
        );
        assert_eq!(
            export_hex_slice_as_code(b"fo", "base64", "x").unwrap(),
            "Zm8="
        );
        assert_eq!(
            export_hex_slice_as_code(b"foobar", "base64", "x").unwrap(),
            "Zm9vYmFy"
        );
        assert_eq!(
            export_hex_slice_as_code(b"Hello", "base64", "x").unwrap(),
            "SGVsbG8="
        );

        // Hex dump format
        let hd = export_hex_slice_as_code(b"Hello World!\x00\x01\x02\x03\x7F", "hexdump", "x")
            .unwrap();
        let lines: Vec<&str> = hd.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0],
            "00000000  48 65 6C 6C 6F 20 57 6F  72 6C 64 21 00 01 02 03  |Hello World!....|"
        );
        assert!(lines[1].starts_with("00000010  7F "));
        assert!(lines[1].ends_with("|.|"));

        // Oversized slice (> 256 KiB) rejected
        let huge = vec![0u8; MAX_EXPORT_SLICE_BYTES + 1];
        assert!(export_hex_slice_as_code(&huge, "base64", "huge").is_err());

        // Unknown format rejected
        assert!(export_hex_slice_as_code(sample, "xml_blob", "x").is_err());

        // Empty slice across all 5 formats & non-ASCII/symbol identifier fallback
        assert!(export_hex_slice_as_code(&[], "c_array", "中文!!!").unwrap().contains("data[1]"));
        assert_eq!(
            export_hex_slice_as_code(&[], "rust_slice", "!!!").unwrap(),
            "let data: &[u8] = &[];"
        );
        assert_eq!(
            export_hex_slice_as_code(&[], "python_bytes", "buf").unwrap(),
            "buf = b\"\""
        );
        assert_eq!(export_hex_slice_as_code(&[], "hexdump", "x").unwrap(), "");

        // Exact 256 KiB boundary succeeds
        let exact_cap = vec![0xABu8; MAX_EXPORT_SLICE_BYTES];
        assert!(export_hex_slice_as_code(&exact_cap, "base64", "cap").is_ok());
    }

    #[test]
    fn find_hex_regex_ascii_handles_start_offset_anchors_negated_class_and_json_braces() {
        let data = b"first\nsecond\n{\"id\":42}\x00\n\n";
        let f = TempFileGuard::write("regex_edge.bin", data);

        // start_offset immediately after '\n' (offset 6) satisfies '^'
        let after_nl = find_hex_regex_ascii(f.path_str(), r"^second$", true, 6, 10).unwrap();
        assert_eq!(after_nl.total_matches, 1);
        assert_eq!(after_nl.matches[0].offset, 6);

        // start_offset mid-line (offset 7 = 'e') does NOT satisfy '^'
        let mid_line = find_hex_regex_ascii(f.path_str(), r"^econd", true, 7, 10).unwrap();
        assert_eq!(mid_line.total_matches, 0);

        // Literal '{' in JSON + \x00 escape + negated character class + non-capturing group
        let json_hit =
            find_hex_regex_ascii(f.path_str(), r#"(?:{"id":)[^A-Za-z}]+\}\x00"#, true, 0, 10)
                .unwrap();
        assert_eq!(json_hit.total_matches, 1);
        assert_eq!(json_hit.matches[0].offset, 13);
        assert_eq!(json_hit.matches[0].preview_ascii, "{\"id\":42}.");

        // Empty-line match `^$` must terminate cleanly without looping
        let empties = find_hex_regex_ascii(f.path_str(), r"^$", true, 0, 10).unwrap();
        assert!(empties.total_matches >= 1);
        assert!(!empties.truncated);
    }

    #[test]
    fn inspect_hex_extended_types_handles_64bit_leb128_extremes_and_out_of_range_dates() {
        // u64::MAX ULEB128
        let umax = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x01];
        assert_eq!(
            inspect_hex_extended_types(&umax, true).uleb128.as_deref(),
            Some("18446744073709551615")
        );
        // Overflow 10th byte for ULEB128
        let uover = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x02];
        assert_eq!(inspect_hex_extended_types(&uover, true).uleb128, None);

        // i64::MIN & i64::MAX SLEB128
        let imin = [0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x7F];
        assert_eq!(
            inspect_hex_extended_types(&imin, true).sleb128.as_deref(),
            Some("-9223372036854775808")
        );
        let imax = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
        assert_eq!(
            inspect_hex_extended_types(&imax, true).sleb128.as_deref(),
            Some("9223372036854775807")
        );

        // Negative unix_ts64 and pre-1970 FILETIME return None
        let neg_ts = (-1i64).to_le_bytes();
        let r_neg = inspect_hex_extended_types(&neg_ts, true);
        assert_eq!(r_neg.unix_ts64_utc, None);
        assert_eq!(r_neg.win_filetime_utc, None);

        let pre_epoch_ft = 1000u64.to_le_bytes();
        assert_eq!(
            inspect_hex_extended_types(&pre_epoch_ft, true).win_filetime_utc,
            None
        );
    }

    #[test]
    fn find_hex_wildcard_pattern_handles_256_byte_boundary_and_eof_start() {
        let mut data = vec![0x00u8; 70_000];
        // 256-byte pattern straddling the 64 KiB boundary (65_408..65_664)
        for (i, b) in data[65_408..65_664].iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(3) ^ 0x5A;
        }
        let mut pat_parts = Vec::with_capacity(256);
        for i in 0..256usize {
            let b = (i as u8).wrapping_mul(3) ^ 0x5A;
            if i % 16 == 0 {
                pat_parts.push("??".to_string());
            } else if i % 16 == 5 {
                pat_parts.push(format!("{:X}?", b >> 4));
            } else if i % 16 == 9 {
                pat_parts.push(format!("?{:X}", b & 0x0F));
            } else {
                pat_parts.push(format!("{b:02X}"));
            }
        }
        let pat = pat_parts.join(" ");
        let f = TempFileGuard::write("wildcard_256b.bin", &data);
        let res = find_hex_wildcard_pattern(f.path_str(), &pat, 0, 10).unwrap();
        assert_eq!(res.total_matches, 1);
        assert_eq!(res.matches[0].offset, 65_408);

        // start_offset past EOF returns 0 matches cleanly
        let past_eof = find_hex_wildcard_pattern(f.path_str(), "AA BB", 999_999, 10).unwrap();
        assert_eq!(past_eof.total_matches, 0);
        assert_eq!(past_eof.scanned_bytes, 0);
        assert!(!past_eof.truncated);
    }
}
