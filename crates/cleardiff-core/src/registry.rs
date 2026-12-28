//! Cross-platform Windows Registry (`.reg`) and live Windows Registry compare & edit engine (B16).
//!
//! Supports:
//! - Full `.reg` parsing & UTF-16LE serialization (`Windows Registry Editor Version 5.00`,
//!   UTF-8, ANSI `REGEDIT4`, line continuations `\`, key deletions `[-HKEY_...]`,
//!   value deletions `"Name"=-`, default value `@=...`, and all standard value types).
//! - Live Windows Registry reading (`reg://HKCU\...`, `HKCU\...`, `HKLM\...`, `HKCR\...`,
//!   `HKU\...`, `HKCC\...`) on Windows with bounded depth/key/value caps, plus safe
//!   `HKCU\...` editing with strict system-root protection.
//! - Clean `CoreError::Unsupported` for `reg://` live paths on non-Windows platforms while
//!   keeping offline `.reg` comparison, editing, and saving 100% cross-platform.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use chardetng::EncodingDetector;
use encoding_rs::{UTF_16BE, UTF_16LE, WINDOWS_1252};
use serde::{Deserialize, Serialize};

use crate::{
    atomic_write_bytes, create_bak_backup_if_enabled, resolve_user_path, validate_path, CoreError,
    CoreResult,
};

/// Minimum allowed traversal depth for live Windows Registry inspection.
pub const MIN_REGISTRY_MAX_DEPTH: usize = 1;
/// Maximum allowed traversal depth for live Windows Registry inspection.
pub const MAX_REGISTRY_MAX_DEPTH: usize = 8;
/// Hard ceiling on total keys collected from a live registry scan.
pub const MAX_LIVE_REGISTRY_KEYS: usize = 5_000;
/// Hard ceiling on total values collected from a live registry scan.
pub const MAX_LIVE_REGISTRY_VALUES: usize = 25_000;
/// Maximum `.reg` file size accepted for parsing (64 MiB).
pub const MAX_REG_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Default `.reg` file header for Version 5.00 UTF-16LE files.
pub const DEFAULT_REG_HEADER: &str = "Windows Registry Editor Version 5.00";
/// Canonical name representing the unnamed default (`@`) registry value.
pub const DEFAULT_VALUE_NAME: &str = "@";

/// Windows registry value data types plus `.reg` deletion marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RegValueType {
    #[default]
    String,
    ExpandString,
    Dword,
    Qword,
    MultiString,
    Binary,
    None,
    DeleteMarker,
}

impl RegValueType {
    /// Returns the standard Windows registry type identifier (e.g. `"REG_SZ"`).
    pub fn reg_type_name(self) -> &'static str {
        match self {
            Self::String => "REG_SZ",
            Self::ExpandString => "REG_EXPAND_SZ",
            Self::Dword => "REG_DWORD",
            Self::Qword => "REG_QWORD",
            Self::MultiString => "REG_MULTI_SZ",
            Self::Binary => "REG_BINARY",
            Self::None => "REG_NONE",
            Self::DeleteMarker => "DELETE",
        }
    }
}

/// A single registry value entry inside a key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegValueEntry {
    pub name: String,
    pub value_type: RegValueType,
    pub data_display: String,
    #[serde(default)]
    pub raw_hex: String,
}

/// A single registry key section and its values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegKeyNode {
    pub key_path: String,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub values: BTreeMap<String, RegValueEntry>,
}

/// Complete parsed or loaded registry document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegDocument {
    pub header: String,
    pub keys: BTreeMap<String, RegKeyNode>,
}

impl Default for RegDocument {
    fn default() -> Self {
        Self {
            header: DEFAULT_REG_HEADER.into(),
            keys: BTreeMap::new(),
        }
    }
}

/// Comparison status for an individual registry value row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RegDiffStatus {
    Equal,
    Modified,
    LeftOnly,
    RightOnly,
}

/// Aligned diff row for one value (or key-level marker) under a registry key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegValueDiffRow {
    pub key_path: String,
    pub value_name: String,
    pub status: RegDiffStatus,
    pub left: Option<RegValueEntry>,
    pub right: Option<RegValueEntry>,
}

/// Complete registry comparison report returned by [`compare_registry_sources`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegCompareResult {
    pub left_source: String,
    pub right_source: String,
    pub left_is_live: bool,
    pub right_is_live: bool,
    pub total_keys: usize,
    pub diff_keys: usize,
    pub equal_values: usize,
    pub modified_values: usize,
    pub left_only_values: usize,
    pub right_only_values: usize,
    pub rows: Vec<RegValueDiffRow>,
    pub key_paths: Vec<String>,
}

/// An edit operation to apply to a `.reg` file or a safe live `HKCU\...` registry key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RegEditOp {
    pub key_path: String,
    pub value_name: String,
    pub value_type: RegValueType,
    pub data_display: String,
    pub delete_value: bool,
    pub delete_key: bool,
}

impl Default for RegEditOp {
    fn default() -> Self {
        Self {
            key_path: String::new(),
            value_name: String::new(),
            value_type: RegValueType::String,
            data_display: String::new(),
            delete_value: false,
            delete_key: false,
        }
    }
}

/// Returns the canonical root hives supported for live Windows Registry browsing.
pub fn list_live_registry_hives() -> Vec<String> {
    vec![
        "HKEY_CURRENT_USER".into(),
        "HKEY_LOCAL_MACHINE".into(),
        "HKEY_CLASSES_ROOT".into(),
        "HKEY_USERS".into(),
        "HKEY_CURRENT_CONFIG".into(),
    ]
}

fn canonical_hive_name(raw_hive: &str) -> Option<&'static str> {
    match raw_hive.trim().to_ascii_uppercase().as_str() {
        "HKCU" | "HKEY_CURRENT_USER" => Some("HKEY_CURRENT_USER"),
        "HKLM" | "HKEY_LOCAL_MACHINE" => Some("HKEY_LOCAL_MACHINE"),
        "HKCR" | "HKEY_CLASSES_ROOT" => Some("HKEY_CLASSES_ROOT"),
        "HKU" | "HKEY_USERS" => Some("HKEY_USERS"),
        "HKCC" | "HKEY_CURRENT_CONFIG" => Some("HKEY_CURRENT_CONFIG"),
        _ => None,
    }
}

fn strip_reg_scheme(raw: &str) -> (&str, bool) {
    let trimmed = raw.trim();
    if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("reg://") {
        (trimmed[6..].trim_start_matches(['/', '\\']), true)
    } else {
        (trimmed, false)
    }
}

/// Returns `true` when `s` identifies a live Windows Registry path such as
/// `reg://HKCU\Software\...`, `HKCU\...`, `HKLM\...`, `HKCR\...`, `HKU\...`, or `HKCC\...`.
pub fn is_live_registry_path(s: &str) -> bool {
    let (body, had_scheme) = strip_reg_scheme(s);
    if had_scheme {
        return !body.is_empty();
    }
    if body.is_empty() || body.to_ascii_lowercase().ends_with(".reg") {
        return false;
    }
    let first = body.split(['\\', '/']).next().unwrap_or("");
    canonical_hive_name(first).is_some()
}

/// Canonicalizes a registry key path (e.g. `reg://HKCU/Software/App\` -> `HKEY_CURRENT_USER\Software\App`).
fn normalize_registry_key_path(raw: &str) -> CoreResult<String> {
    let (body, _) = strip_reg_scheme(raw);
    let cleaned = body.trim().replace('/', "\\");
    let cleaned = cleaned.trim_matches('\\');
    if cleaned.is_empty() {
        return Err(CoreError::InvalidInput(
            "注册表键路径不能为空 / Registry key path cannot be empty".into(),
        ));
    }
    if cleaned.contains('\0') {
        return Err(CoreError::InvalidInput(
            "注册表键路径包含非法空字符 / Registry key path contains NUL byte".into(),
        ));
    }
    let mut parts = cleaned.split('\\').filter(|seg| !seg.is_empty());
    let first = parts.next().unwrap_or("");
    let hive = canonical_hive_name(first).unwrap_or(first);
    let mut out = String::from(hive);
    for seg in parts {
        if seg == ".." {
            return Err(CoreError::PermissionDenied(
                "注册表路径不允许包含 '..' / Registry path cannot contain '..'".into(),
            ));
        }
        out.push('\\');
        out.push_str(seg);
    }
    Ok(out)
}

fn normalize_value_name(name: &str) -> String {
    if name.is_empty() || name == DEFAULT_VALUE_NAME {
        DEFAULT_VALUE_NAME.into()
    } else {
        name.to_string()
    }
}

/// Validates that a live Windows Registry write/delete operation strictly targets a safe
/// `HKEY_CURRENT_USER\...` subpath and refuses dangerous system root edits/deletes.
/// Returns the relative subpath under `HKEY_CURRENT_USER`.
pub fn validate_live_reg_write_path(key_path: &str, is_delete_key: bool) -> CoreResult<String> {
    let normalized = normalize_registry_key_path(key_path)?;
    let rest = normalized
        .strip_prefix("HKEY_CURRENT_USER\\")
        .ok_or_else(|| {
            CoreError::PermissionDenied(format!(
                "出于安全保护，实时注册表写入仅允许操作 HKEY_CURRENT_USER 子键，已拒绝: {normalized} / Live registry writes are restricted to HKEY_CURRENT_USER subkeys"
            ))
        })?;

    let segments: Vec<&str> = rest.split('\\').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return Err(CoreError::PermissionDenied(
            "拒绝直接修改或删除注册表根键 / Refusing to modify or delete registry root hive"
                .into(),
        ));
    }
    if segments.len() > 32 {
        return Err(CoreError::InvalidInput(
            "注册表键路径层级过深 / Registry key path is too deep (max 32 levels)".into(),
        ));
    }

    if is_delete_key {
        let top = segments[0].to_ascii_lowercase();
        let protected_top = matches!(
            top.as_str(),
            "software"
                | "environment"
                | "system"
                | "control panel"
                | "console"
                | "keyboard layout"
                | "network"
                | "printers"
                | "volatile environment"
                | "app events"
                | "identities"
        );
        if segments.len() < 2 || (protected_top && segments.len() == 1) {
            return Err(CoreError::PermissionDenied(format!(
                "拒绝删除受保护的顶层注册表路径: {normalized} / Refusing to delete protected top-level registry key"
            )));
        }
        if top == "software" && segments.len() == 2 {
            let second = segments[1].to_ascii_lowercase();
            if matches!(
                second.as_str(),
                "microsoft" | "classes" | "policies" | "windows" | "wow6432node"
            ) {
                return Err(CoreError::PermissionDenied(format!(
                    "拒绝删除系统核心注册表路径: {normalized} / Refusing to delete protected system registry subtree"
                )));
            }
        }
    }

    Ok(segments.join("\\"))
}

fn decode_reg_raw_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _) = UTF_16LE.decode_without_bom_handling(&bytes[2..]);
        return cow.into_owned();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _) = UTF_16BE.decode_without_bom_handling(&bytes[2..]);
        return cow.into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if bytes.len() >= 16
        && bytes.len().is_multiple_of(2)
        && (bytes.starts_with(b"W\x00i\x00n\x00d\x00o\x00w\x00s\x00")
            || bytes.starts_with(b"R\x00E\x00G\x00E\x00D\x00I\x00T\x004\x00"))
    {
        let (cow, _) = UTF_16LE.decode_without_bom_handling(bytes);
        return cow.into_owned();
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    let mut detector = EncodingDetector::new();
    detector.feed(bytes, true);
    let enc = detector.guess(None, true);
    let (cow, _, had_err) = enc.decode(bytes);
    if !had_err {
        cow.into_owned()
    } else {
        WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned()
    }
}

fn format_hex_bytes_comma(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len().saturating_mul(3));
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn format_hex_bytes_spaced(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len().saturating_mul(3));
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

fn parse_comma_hex_bytes(raw: &str) -> CoreResult<Vec<u8>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for part in trimmed.split(',') {
        let tok = part.trim();
        if tok.is_empty() {
            continue;
        }
        if tok.len() > 2 {
            return Err(CoreError::ParseError(format!(
                "无效的十六进制字节 '{tok}' / Invalid hex byte '{tok}'"
            )));
        }
        let byte = u8::from_str_radix(tok, 16).map_err(|_| {
            CoreError::ParseError(format!(
                "无效的十六进制字节 '{tok}' / Invalid hex byte '{tok}'"
            ))
        })?;
        out.push(byte);
    }
    Ok(out)
}

fn parse_flexible_hex_bytes(raw: &str) -> CoreResult<Vec<u8>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if trimmed.contains(',') {
        return parse_comma_hex_bytes(trimmed);
    }
    if trimmed.contains(char::is_whitespace) {
        let mut out = Vec::new();
        for tok in trimmed.split_whitespace() {
            let clean = tok
                .strip_prefix("0x")
                .or_else(|| tok.strip_prefix("0X"))
                .unwrap_or(tok);
            if clean.len() > 2 {
                return Err(CoreError::ParseError(format!(
                    "无效的十六进制字节 '{tok}' / Invalid hex byte '{tok}'"
                )));
            }
            let b = u8::from_str_radix(clean, 16).map_err(|_| {
                CoreError::ParseError(format!(
                    "无效的十六进制字节 '{tok}' / Invalid hex byte '{tok}'"
                ))
            })?;
            out.push(b);
        }
        return Ok(out);
    }
    let clean = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if !clean.len().is_multiple_of(2) {
        return Err(CoreError::ParseError(
            "十六进制字节串长度必须为偶数 / Hex byte string must have an even length".into(),
        ));
    }
    let bytes_raw = clean.as_bytes();
    let mut out = Vec::with_capacity(bytes_raw.len() / 2);
    let mut i = 0;
    while i + 1 < bytes_raw.len() {
        let pair = std::str::from_utf8(&bytes_raw[i..i + 2]).map_err(|_| {
            CoreError::ParseError("无效的十六进制字符 / Invalid hex characters".into())
        })?;
        let b = u8::from_str_radix(pair, 16).map_err(|_| {
            CoreError::ParseError(format!(
                "无效的十六进制字节 '{pair}' / Invalid hex byte '{pair}'"
            ))
        })?;
        out.push(b);
        i += 2;
    }
    Ok(out)
}

fn decode_utf16le_string(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i + 1 < bytes.len() {
        units.push(u16::from_le_bytes([bytes[i], bytes[i + 1]]));
        i += 2;
    }
    let s = String::from_utf16_lossy(&units);
    s.trim_end_matches('\0').to_string()
}

fn decode_utf16le_multi_string(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i + 1 < bytes.len() {
        units.push(u16::from_le_bytes([bytes[i], bytes[i + 1]]));
        i += 2;
    }
    let full = String::from_utf16_lossy(&units);
    let mut parts: Vec<&str> = full.split('\0').collect();
    while parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    parts.join("\n")
}

fn decode_ansi_string(bytes: &[u8]) -> String {
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned(),
    };
    text.trim_end_matches('\0').to_string()
}

fn decode_ansi_multi_string(bytes: &[u8]) -> String {
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned(),
    };
    let mut parts: Vec<&str> = text.split('\0').collect();
    while parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    parts.join("\n")
}

fn encode_utf16le_nul(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out.extend_from_slice(&[0, 0]);
    out
}

fn encode_multi_sz_utf16le(text: &str) -> Vec<u8> {
    if text.is_empty() {
        return vec![0, 0];
    }
    let mut out = Vec::new();
    for line in text.split('\n') {
        for unit in line.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    out.extend_from_slice(&[0, 0]);
    out
}

fn parse_u32_input(raw: &str) -> CoreResult<u32> {
    let trimmed = raw.trim();
    let body = if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("dword:") {
        trimmed[6..].trim()
    } else {
        trimmed
    };
    let token = body
        .split([' ', '\t', '('])
        .next()
        .unwrap_or("")
        .trim();
    if let Some(hex) = token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
    {
        return u32::from_str_radix(hex, 16).map_err(|_| {
            CoreError::ParseError(format!("无效的 DWORD 数值: '{raw}' / Invalid DWORD value"))
        });
    }
    if let Ok(dec) = token.parse::<u32>() {
        return Ok(dec);
    }
    u32::from_str_radix(token, 16).map_err(|_| {
        CoreError::ParseError(format!("无效的 DWORD 数值: '{raw}' / Invalid DWORD value"))
    })
}

fn parse_u64_input(raw: &str) -> CoreResult<u64> {
    let trimmed = raw.trim();
    if trimmed.contains(',') {
        let bytes = parse_comma_hex_bytes(trimmed)?;
        if bytes.len() > 8 {
            return Err(CoreError::ParseError(
                "QWORD 字节长度不能超过 8 字节 / QWORD exceeds 8 bytes".into(),
            ));
        }
        let mut buf = [0u8; 8];
        buf[..bytes.len()].copy_from_slice(&bytes);
        return Ok(u64::from_le_bytes(buf));
    }
    let body = if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("qword:") {
        trimmed[6..].trim()
    } else {
        trimmed
    };
    let token = body
        .split([' ', '\t', '('])
        .next()
        .unwrap_or("")
        .trim();
    if let Some(hex) = token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
    {
        return u64::from_str_radix(hex, 16).map_err(|_| {
            CoreError::ParseError(format!("无效的 QWORD 数值: '{raw}' / Invalid QWORD value"))
        });
    }
    if let Ok(dec) = token.parse::<u64>() {
        return Ok(dec);
    }
    u64::from_str_radix(token, 16).map_err(|_| {
        CoreError::ParseError(format!("无效的 QWORD 数值: '{raw}' / Invalid QWORD value"))
    })
}

fn escape_reg_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

fn parse_quoted_reg_string(raw: &str) -> CoreResult<(String, &str)> {
    let mut chars = raw.char_indices();
    match chars.next() {
        Some((_, '"')) => {}
        _ => {
            return Err(CoreError::ParseError(
                "预期双引号开头字符串 / Expected opening quote".into(),
            ));
        }
    }
    let mut out = String::new();
    let mut escaped = false;
    for (idx, ch) in chars {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Ok((out, &raw[idx + 1..]));
        } else {
            out.push(ch);
        }
    }
    Err(CoreError::ParseError(
        "字符串缺少闭合双引号 / Unterminated quoted string in .reg file".into(),
    ))
}

fn join_reg_continuations(text: &str) -> Vec<String> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut logical_lines = Vec::new();
    let mut current = String::new();
    let mut continuing = false;

    for raw_line in normalized.split('\n') {
        if continuing {
            let piece = raw_line.trim_start();
            let trimmed_end = piece.trim_end();
            if let Some(without_slash) = trimmed_end.strip_suffix('\\') {
                current.push_str(without_slash);
            } else {
                current.push_str(trimmed_end);
                logical_lines.push(std::mem::take(&mut current));
                continuing = false;
            }
            continue;
        }

        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('[') {
            logical_lines.push(trimmed.to_string());
            continue;
        }

        if let Some(without_slash) = trimmed.strip_suffix('\\') {
            // Only treat trailing `\` as a line continuation when outside a quoted string.
            let mut in_quotes = false;
            let mut escaped = false;
            for ch in without_slash.chars() {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && in_quotes {
                    escaped = true;
                } else if ch == '"' {
                    in_quotes = !in_quotes;
                }
            }
            if !in_quotes {
                current.push_str(without_slash);
                continuing = true;
                continue;
            }
        }
        logical_lines.push(trimmed.to_string());
    }

    if continuing && !current.is_empty() {
        logical_lines.push(current);
    }
    logical_lines
}

fn parse_reg_value_rhs(rhs: &str, name: String, is_regedit4: bool) -> CoreResult<RegValueEntry> {
    let val = rhs.trim();
    if val == "-" {
        return Ok(RegValueEntry {
            name,
            value_type: RegValueType::DeleteMarker,
            data_display: "-".into(),
            raw_hex: String::new(),
        });
    }
    if val.starts_with('"') {
        let (decoded, rest) = parse_quoted_reg_string(val)?;
        if !rest.trim().is_empty() {
            return Err(CoreError::ParseError(format!(
                "字符串值末尾存在多余字符: '{rest}' / Trailing characters after quoted string"
            )));
        }
        return Ok(RegValueEntry {
            name,
            value_type: RegValueType::String,
            data_display: decoded,
            raw_hex: String::new(),
        });
    }

    let lower = val.to_ascii_lowercase();
    if let Some(hex_str) = lower.strip_prefix("dword:") {
        let hex_clean = hex_str.trim();
        let num = u32::from_str_radix(hex_clean, 16).map_err(|_| {
            CoreError::ParseError(format!(
                "无效的 DWORD 值 '{val}' / Invalid DWORD value '{val}'"
            ))
        })?;
        return Ok(RegValueEntry {
            name,
            value_type: RegValueType::Dword,
            data_display: format!("0x{num:08x} ({num})"),
            raw_hex: format!("{num:08x}"),
        });
    }

    if let Some(hex_body) = lower.strip_prefix("hex:") {
        let bytes = parse_comma_hex_bytes(hex_body)?;
        return Ok(RegValueEntry {
            name,
            value_type: RegValueType::Binary,
            data_display: format_hex_bytes_spaced(&bytes),
            raw_hex: format_hex_bytes_comma(&bytes),
        });
    }

    if let Some(rest) = lower.strip_prefix("hex(") {
        let Some((type_hex, hex_body)) = rest.split_once("):") else {
            return Err(CoreError::ParseError(format!(
                "无效的 hex(type): 语法 '{val}' / Invalid hex(type): syntax"
            )));
        };
        let type_code = u32::from_str_radix(type_hex.trim(), 16).map_err(|_| {
            CoreError::ParseError(format!(
                "无效的注册表类型编号 'hex({type_hex})' / Invalid registry hex type code"
            ))
        })?;
        let bytes = parse_comma_hex_bytes(hex_body)?;
        let raw_hex = format_hex_bytes_comma(&bytes);

        return match type_code {
            0 => Ok(RegValueEntry {
                name,
                value_type: RegValueType::None,
                data_display: format_hex_bytes_spaced(&bytes),
                raw_hex,
            }),
            1 => {
                let text = if is_regedit4 {
                    decode_ansi_string(&bytes)
                } else {
                    decode_utf16le_string(&bytes)
                };
                Ok(RegValueEntry {
                    name,
                    value_type: RegValueType::String,
                    data_display: text,
                    raw_hex,
                })
            }
            2 => {
                let text = if is_regedit4 {
                    decode_ansi_string(&bytes)
                } else {
                    decode_utf16le_string(&bytes)
                };
                Ok(RegValueEntry {
                    name,
                    value_type: RegValueType::ExpandString,
                    data_display: text,
                    raw_hex,
                })
            }
            4 => {
                let mut buf = [0u8; 4];
                let copy_len = bytes.len().min(4);
                buf[..copy_len].copy_from_slice(&bytes[..copy_len]);
                let num = u32::from_le_bytes(buf);
                Ok(RegValueEntry {
                    name,
                    value_type: RegValueType::Dword,
                    data_display: format!("0x{num:08x} ({num})"),
                    raw_hex: format!("{num:08x}"),
                })
            }
            7 => {
                let text = if is_regedit4 {
                    decode_ansi_multi_string(&bytes)
                } else {
                    decode_utf16le_multi_string(&bytes)
                };
                Ok(RegValueEntry {
                    name,
                    value_type: RegValueType::MultiString,
                    data_display: text,
                    raw_hex,
                })
            }
            0x0b => {
                if bytes.len() > 8 {
                    return Err(CoreError::ParseError(
                        "QWORD 值超过 8 字节 / QWORD value exceeds 8 bytes".into(),
                    ));
                }
                let mut buf = [0u8; 8];
                buf[..bytes.len()].copy_from_slice(&bytes);
                let num = u64::from_le_bytes(buf);
                Ok(RegValueEntry {
                    name,
                    value_type: RegValueType::Qword,
                    data_display: format!("0x{num:016x} ({num})"),
                    raw_hex: format_hex_bytes_comma(&num.to_le_bytes()),
                })
            }
            _ => Ok(RegValueEntry {
                name,
                value_type: RegValueType::Binary,
                data_display: format_hex_bytes_spaced(&bytes),
                raw_hex,
            }),
        };
    }

    Err(CoreError::ParseError(format!(
        "无法识别的注册表值语法: '{val}' / Unrecognized registry value syntax"
    )))
}

fn find_key_case_insensitive(keys: &BTreeMap<String, RegKeyNode>, target: &str) -> Option<String> {
    if keys.contains_key(target) {
        return Some(target.to_string());
    }
    let lower = target.to_ascii_lowercase();
    keys.keys()
        .find(|k| k.to_ascii_lowercase() == lower)
        .cloned()
}

fn find_value_case_insensitive(
    values: &BTreeMap<String, RegValueEntry>,
    target: &str,
) -> Option<String> {
    if values.contains_key(target) {
        return Some(target.to_string());
    }
    let lower = target.to_ascii_lowercase();
    values
        .keys()
        .find(|k| k.to_ascii_lowercase() == lower)
        .cloned()
}

/// Parses raw `.reg` bytes (UTF-16LE BOM, UTF-16BE BOM, UTF-8, or ANSI `REGEDIT4`) into a [`RegDocument`].
pub fn parse_reg_bytes(bytes: &[u8]) -> CoreResult<RegDocument> {
    if bytes.len() as u64 > MAX_REG_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            ".reg 文件超过大小限制 ({} > {} 字节) / .reg file exceeds size limit",
            bytes.len(),
            MAX_REG_FILE_BYTES
        )));
    }

    let decoded = decode_reg_raw_bytes(bytes);
    let lines = join_reg_continuations(&decoded);

    let mut header = DEFAULT_REG_HEADER.to_string();
    let mut header_seen = false;
    let mut is_regedit4 = false;
    let mut keys: BTreeMap<String, RegKeyNode> = BTreeMap::new();
    let mut current_key: Option<String> = None;
    let mut has_non_comment_content = false;

    for raw_line in lines {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        has_non_comment_content = true;

        if !header_seen
            && (line.starts_with("Windows Registry Editor Version")
                || line.eq_ignore_ascii_case("REGEDIT4"))
        {
            header = line.to_string();
            is_regedit4 = line.eq_ignore_ascii_case("REGEDIT4");
            header_seen = true;
            continue;
        }

        if line.starts_with('[') && line.ends_with(']') && line.len() > 2 {
            header_seen = true;
            let inner = line[1..line.len() - 1].trim();
            if let Some(del_target) = inner.strip_prefix('-') {
                let norm = normalize_registry_key_path(del_target)?;
                let key_id = find_key_case_insensitive(&keys, &norm).unwrap_or(norm);
                keys.insert(
                    key_id.clone(),
                    RegKeyNode {
                        key_path: key_id,
                        deleted: true,
                        values: BTreeMap::new(),
                    },
                );
                current_key = None;
            } else {
                let norm = normalize_registry_key_path(inner)?;
                let key_id = find_key_case_insensitive(&keys, &norm).unwrap_or(norm);
                let entry = keys.entry(key_id.clone()).or_insert_with(|| RegKeyNode {
                    key_path: key_id.clone(),
                    deleted: false,
                    values: BTreeMap::new(),
                });
                entry.deleted = false;
                current_key = Some(key_id);
            }
            continue;
        }

        let Some(ref active_key) = current_key else {
            return Err(CoreError::ParseError(format!(
                "在注册表键头 [...] 之前遇到意外内容: '{line}' / Unexpected line before registry key header"
            )));
        };

        let (val_name, rhs) = if let Some(rest) = line.strip_prefix('@') {
            let rest_trimmed = rest.trim_start();
            let Some(after_eq) = rest_trimmed.strip_prefix('=') else {
                return Err(CoreError::ParseError(format!(
                    "默认值行缺少 '=': '{line}' / Default value line missing '='"
                )));
            };
            (DEFAULT_VALUE_NAME.to_string(), after_eq)
        } else if line.starts_with('"') {
            let (parsed_name, after_quote) = parse_quoted_reg_string(line)?;
            let rest_trimmed = after_quote.trim_start();
            let Some(after_eq) = rest_trimmed.strip_prefix('=') else {
                return Err(CoreError::ParseError(format!(
                    "值定义缺少 '=': '{line}' / Registry value definition missing '='"
                )));
            };
            (normalize_value_name(&parsed_name), after_eq)
        } else {
            return Err(CoreError::ParseError(format!(
                "无效的注册表值行: '{line}' / Invalid registry value line"
            )));
        };

        let entry = parse_reg_value_rhs(rhs, val_name.clone(), is_regedit4)?;
        if let Some(node) = keys.get_mut(active_key) {
            if let Some(existing_key) = find_value_case_insensitive(&node.values, &val_name) {
                if existing_key != val_name {
                    node.values.remove(&existing_key);
                }
            }
            node.values.insert(val_name, entry);
        }
    }

    if has_non_comment_content && !header_seen && keys.is_empty() {
        return Err(CoreError::ParseError(
            "文件内容不是有效的 .reg 注册表文件 / File is not a valid .reg registry document"
                .into(),
        ));
    }

    Ok(RegDocument { header, keys })
}

fn format_wrapped_hex_line(prefix: &str, bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::from(prefix);
    let mut col = prefix.len();
    for (idx, &b) in bytes.iter().enumerate() {
        let is_last = idx + 1 == bytes.len();
        let tok_len = if is_last { 2 } else { 3 };
        if idx > 0 && col + tok_len > 78 {
            out.push_str("\\\r\n  ");
            col = 2;
        }
        let _ = write!(&mut out, "{b:02x}");
        if !is_last {
            out.push(',');
        }
        col += tok_len;
    }
    out
}

fn serialize_value_line(entry: &RegValueEntry) -> String {
    let lhs = if entry.name.is_empty() || entry.name == DEFAULT_VALUE_NAME {
        "@=".to_string()
    } else {
        format!("\"{}\"=", escape_reg_string(&entry.name))
    };

    match entry.value_type {
        RegValueType::DeleteMarker => format!("{lhs}-"),
        RegValueType::String => {
            if entry.data_display.contains(['\n', '\r', '\0']) {
                let bytes = encode_utf16le_nul(&entry.data_display);
                format_wrapped_hex_line(&format!("{lhs}hex(1):"), &bytes)
            } else {
                format!("{lhs}\"{}\"", escape_reg_string(&entry.data_display))
            }
        }
        RegValueType::ExpandString => {
            let bytes = encode_utf16le_nul(&entry.data_display);
            format_wrapped_hex_line(&format!("{lhs}hex(2):"), &bytes)
        }
        RegValueType::Dword => {
            let num = parse_u32_input(&entry.data_display)
                .or_else(|_| parse_u32_input(&entry.raw_hex))
                .unwrap_or(0);
            format!("{lhs}dword:{num:08x}")
        }
        RegValueType::Qword => {
            let num = parse_u64_input(&entry.data_display)
                .or_else(|_| parse_u64_input(&entry.raw_hex))
                .unwrap_or(0);
            format_wrapped_hex_line(&format!("{lhs}hex(b):"), &num.to_le_bytes())
        }
        RegValueType::MultiString => {
            let bytes = encode_multi_sz_utf16le(&entry.data_display);
            format_wrapped_hex_line(&format!("{lhs}hex(7):"), &bytes)
        }
        RegValueType::Binary => {
            let bytes = parse_flexible_hex_bytes(&entry.raw_hex)
                .or_else(|_| parse_flexible_hex_bytes(&entry.data_display))
                .unwrap_or_default();
            format_wrapped_hex_line(&format!("{lhs}hex:"), &bytes)
        }
        RegValueType::None => {
            let bytes = parse_flexible_hex_bytes(&entry.raw_hex)
                .or_else(|_| parse_flexible_hex_bytes(&entry.data_display))
                .unwrap_or_default();
            format_wrapped_hex_line(&format!("{lhs}hex(0):"), &bytes)
        }
    }
}

/// Serializes a [`RegDocument`] into canonical Windows Registry Editor Version 5.00 text (CRLF).
pub fn serialize_reg_text(doc: &RegDocument) -> String {
    let header = if doc.header.trim().is_empty() || doc.header.eq_ignore_ascii_case("REGEDIT4") {
        DEFAULT_REG_HEADER
    } else {
        doc.header.trim()
    };

    let mut out = String::new();
    out.push_str(header);
    out.push_str("\r\n\r\n");

    let mut sorted_keys: Vec<&RegKeyNode> = doc.keys.values().collect();
    sorted_keys.sort_by_key(|k| k.key_path.to_ascii_lowercase());

    for node in sorted_keys {
        if node.deleted {
            out.push_str("[-");
            out.push_str(&node.key_path);
            out.push_str("]\r\n\r\n");
            continue;
        }
        out.push('[');
        out.push_str(&node.key_path);
        out.push_str("]\r\n");

        if let Some(default_val) = node.values.get(DEFAULT_VALUE_NAME) {
            out.push_str(&serialize_value_line(default_val));
            out.push_str("\r\n");
        }
        let mut named: Vec<&RegValueEntry> = node
            .values
            .values()
            .filter(|v| !v.name.is_empty() && v.name != DEFAULT_VALUE_NAME)
            .collect();
        named.sort_by_key(|v| v.name.to_ascii_lowercase());
        for entry in named {
            out.push_str(&serialize_value_line(entry));
            out.push_str("\r\n");
        }
        out.push_str("\r\n");
    }

    out
}

/// Serializes a [`RegDocument`] to UTF-16LE bytes with BOM (`0xFF 0xFE`).
pub fn serialize_reg_utf16le(doc: &RegDocument) -> Vec<u8> {
    let text = serialize_reg_text(doc);
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    bytes.push(0xFF);
    bytes.push(0xFE);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

fn reg_values_equal(left: &RegValueEntry, right: &RegValueEntry) -> bool {
    if left.value_type != right.value_type {
        return false;
    }
    match left.value_type {
        RegValueType::Binary | RegValueType::None => {
            left.raw_hex.eq_ignore_ascii_case(&right.raw_hex)
        }
        _ => left.data_display == right.data_display,
    }
}

/// Compares two in-memory [`RegDocument`] instances (case-insensitive key & value matching).
pub fn compare_reg_documents(
    left_doc: &RegDocument,
    right_doc: &RegDocument,
    left_source: &str,
    right_source: &str,
    left_is_live: bool,
    right_is_live: bool,
) -> RegCompareResult {
    let mut left_map: BTreeMap<String, &RegKeyNode> = BTreeMap::new();
    for node in left_doc.keys.values() {
        left_map.insert(node.key_path.to_ascii_lowercase(), node);
    }
    let mut right_map: BTreeMap<String, &RegKeyNode> = BTreeMap::new();
    for node in right_doc.keys.values() {
        right_map.insert(node.key_path.to_ascii_lowercase(), node);
    }

    let mut all_key_lowers: Vec<String> = left_map
        .keys()
        .chain(right_map.keys())
        .cloned()
        .collect();
    all_key_lowers.sort();
    all_key_lowers.dedup();

    let mut key_paths = Vec::with_capacity(all_key_lowers.len());
    let mut rows = Vec::new();
    let mut diff_keys = 0usize;
    let mut equal_values = 0usize;
    let mut modified_values = 0usize;
    let mut left_only_values = 0usize;
    let mut right_only_values = 0usize;

    for lower_key in &all_key_lowers {
        let l_node = left_map.get(lower_key).copied();
        let r_node = right_map.get(lower_key).copied();
        let display_key = l_node
            .map(|n| n.key_path.clone())
            .or_else(|| r_node.map(|n| n.key_path.clone()))
            .unwrap_or_default();
        key_paths.push(display_key.clone());

        let l_deleted = l_node.is_some_and(|n| n.deleted);
        let r_deleted = r_node.is_some_and(|n| n.deleted);
        let mut key_has_diff = false;

        if l_deleted || r_deleted {
            let del_entry = |present: bool| {
                if present {
                    Some(RegValueEntry {
                        name: String::new(),
                        value_type: RegValueType::DeleteMarker,
                        data_display: "[-KEY]".into(),
                        raw_hex: String::new(),
                    })
                } else {
                    None
                }
            };
            let status = match (l_deleted, r_deleted) {
                (true, true) => {
                    equal_values += 1;
                    RegDiffStatus::Equal
                }
                (true, false) => {
                    key_has_diff = true;
                    if r_node.is_some() {
                        modified_values += 1;
                        RegDiffStatus::Modified
                    } else {
                        left_only_values += 1;
                        RegDiffStatus::LeftOnly
                    }
                }
                (false, true) => {
                    key_has_diff = true;
                    if l_node.is_some() {
                        modified_values += 1;
                        RegDiffStatus::Modified
                    } else {
                        right_only_values += 1;
                        RegDiffStatus::RightOnly
                    }
                }
                (false, false) => unreachable!(),
            };
            rows.push(RegValueDiffRow {
                key_path: display_key.clone(),
                value_name: String::new(),
                status,
                left: del_entry(l_deleted),
                right: del_entry(r_deleted),
            });
        }

        let mut l_vals: BTreeMap<String, &RegValueEntry> = BTreeMap::new();
        if let Some(node) = l_node {
            if !node.deleted {
                for entry in node.values.values() {
                    l_vals.insert(entry.name.to_ascii_lowercase(), entry);
                }
            }
        }
        let mut r_vals: BTreeMap<String, &RegValueEntry> = BTreeMap::new();
        if let Some(node) = r_node {
            if !node.deleted {
                for entry in node.values.values() {
                    r_vals.insert(entry.name.to_ascii_lowercase(), entry);
                }
            }
        }

        if l_vals.is_empty() && r_vals.is_empty() {
            if !l_deleted && !r_deleted && l_node.is_some() != r_node.is_some() {
                key_has_diff = true;
                let empty_marker = RegValueEntry {
                    name: String::new(),
                    value_type: RegValueType::None,
                    data_display: "(empty key)".into(),
                    raw_hex: String::new(),
                };
                if l_node.is_some() {
                    left_only_values += 1;
                    rows.push(RegValueDiffRow {
                        key_path: display_key.clone(),
                        value_name: String::new(),
                        status: RegDiffStatus::LeftOnly,
                        left: Some(empty_marker),
                        right: None,
                    });
                } else {
                    right_only_values += 1;
                    rows.push(RegValueDiffRow {
                        key_path: display_key.clone(),
                        value_name: String::new(),
                        status: RegDiffStatus::RightOnly,
                        left: None,
                        right: Some(empty_marker),
                    });
                }
            }
            if key_has_diff {
                diff_keys += 1;
            }
            continue;
        }

        let mut val_keys: Vec<String> = l_vals.keys().chain(r_vals.keys()).cloned().collect();
        val_keys.sort_by(|a, b| {
            let a_def = a == DEFAULT_VALUE_NAME || a.is_empty();
            let b_def = b == DEFAULT_VALUE_NAME || b.is_empty();
            match (a_def, b_def) {
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                _ => a.cmp(b),
            }
        });
        val_keys.dedup();

        for vk in val_keys {
            let lv = l_vals.get(&vk).copied();
            let rv = r_vals.get(&vk).copied();
            let display_val_name = lv
                .map(|v| v.name.clone())
                .or_else(|| rv.map(|v| v.name.clone()))
                .unwrap_or_default();

            let status = match (lv, rv) {
                (Some(l), Some(r)) => {
                    if reg_values_equal(l, r) {
                        equal_values += 1;
                        RegDiffStatus::Equal
                    } else {
                        modified_values += 1;
                        key_has_diff = true;
                        RegDiffStatus::Modified
                    }
                }
                (Some(_), None) => {
                    left_only_values += 1;
                    key_has_diff = true;
                    RegDiffStatus::LeftOnly
                }
                (None, Some(_)) => {
                    right_only_values += 1;
                    key_has_diff = true;
                    RegDiffStatus::RightOnly
                }
                (None, None) => continue,
            };

            rows.push(RegValueDiffRow {
                key_path: display_key.clone(),
                value_name: display_val_name,
                status,
                left: lv.cloned(),
                right: rv.cloned(),
            });
        }

        if key_has_diff {
            diff_keys += 1;
        }
    }

    RegCompareResult {
        left_source: left_source.to_string(),
        right_source: right_source.to_string(),
        left_is_live,
        right_is_live,
        total_keys: key_paths.len(),
        diff_keys,
        equal_values,
        modified_values,
        left_only_values,
        right_only_values,
        rows,
        key_paths,
    }
}

fn build_entry_from_edit_op(op: &RegEditOp) -> CoreResult<RegValueEntry> {
    let name = normalize_value_name(&op.value_name);
    match op.value_type {
        RegValueType::DeleteMarker => Ok(RegValueEntry {
            name,
            value_type: RegValueType::DeleteMarker,
            data_display: "-".into(),
            raw_hex: String::new(),
        }),
        RegValueType::String => Ok(RegValueEntry {
            name,
            value_type: RegValueType::String,
            data_display: op.data_display.clone(),
            raw_hex: String::new(),
        }),
        RegValueType::ExpandString => {
            let bytes = encode_utf16le_nul(&op.data_display);
            Ok(RegValueEntry {
                name,
                value_type: RegValueType::ExpandString,
                data_display: op.data_display.clone(),
                raw_hex: format_hex_bytes_comma(&bytes),
            })
        }
        RegValueType::Dword => {
            let num = parse_u32_input(&op.data_display)?;
            Ok(RegValueEntry {
                name,
                value_type: RegValueType::Dword,
                data_display: format!("0x{num:08x} ({num})"),
                raw_hex: format!("{num:08x}"),
            })
        }
        RegValueType::Qword => {
            let num = parse_u64_input(&op.data_display)?;
            Ok(RegValueEntry {
                name,
                value_type: RegValueType::Qword,
                data_display: format!("0x{num:016x} ({num})"),
                raw_hex: format_hex_bytes_comma(&num.to_le_bytes()),
            })
        }
        RegValueType::MultiString => {
            let normalized = op.data_display.replace("\r\n", "\n").replace('\r', "\n");
            let bytes = encode_multi_sz_utf16le(&normalized);
            Ok(RegValueEntry {
                name,
                value_type: RegValueType::MultiString,
                data_display: normalized,
                raw_hex: format_hex_bytes_comma(&bytes),
            })
        }
        RegValueType::Binary => {
            let bytes = parse_flexible_hex_bytes(&op.data_display)?;
            Ok(RegValueEntry {
                name,
                value_type: RegValueType::Binary,
                data_display: format_hex_bytes_spaced(&bytes),
                raw_hex: format_hex_bytes_comma(&bytes),
            })
        }
        RegValueType::None => {
            let bytes = parse_flexible_hex_bytes(&op.data_display)?;
            Ok(RegValueEntry {
                name,
                value_type: RegValueType::None,
                data_display: format_hex_bytes_spaced(&bytes),
                raw_hex: format_hex_bytes_comma(&bytes),
            })
        }
    }
}

/// Applies edit operations to a `.reg` file (creating it if needed) with optional `.bak` backup
/// and atomic UTF-16LE write-back. Returns the number of applied operations.
pub fn apply_reg_edits_to_file(
    path: &Path,
    ops: &[RegEditOp],
    create_bak: bool,
) -> CoreResult<usize> {
    validate_path(path)?;
    if ops.is_empty() {
        return Ok(0);
    }

    let mut doc = if path.is_file() {
        let bytes = read_reg_file_bounded(path)?;
        parse_reg_bytes(&bytes)?
    } else {
        RegDocument::default()
    };

    let mut applied = 0usize;
    for op in ops {
        let norm_key = normalize_registry_key_path(&op.key_path)?;
        let existing_key = find_key_case_insensitive(&doc.keys, &norm_key);

        if op.delete_key {
            if let Some(k) = existing_key {
                doc.keys.remove(&k);
                applied += 1;
            }
            continue;
        }

        if op.delete_value {
            let val_name = normalize_value_name(&op.value_name);
            if let Some(k) = existing_key {
                if let Some(node) = doc.keys.get_mut(&k) {
                    if let Some(vk) = find_value_case_insensitive(&node.values, &val_name) {
                        node.values.remove(&vk);
                        applied += 1;
                    }
                }
            }
            continue;
        }

        let entry = build_entry_from_edit_op(op)?;
        let val_name = entry.name.clone();
        let key_id = existing_key.unwrap_or(norm_key);
        let node = doc
            .keys
            .entry(key_id.clone())
            .or_insert_with(|| RegKeyNode {
                key_path: key_id,
                deleted: false,
                values: BTreeMap::new(),
            });
        node.deleted = false;
        if let Some(existing_vk) = find_value_case_insensitive(&node.values, &val_name) {
            if existing_vk != val_name {
                node.values.remove(&existing_vk);
            }
        }
        node.values.insert(val_name, entry);
        applied += 1;
    }

    create_bak_backup_if_enabled(path, create_bak)?;
    let out_bytes = serialize_reg_utf16le(&doc);
    atomic_write_bytes(path, &out_bytes)?;
    Ok(applied)
}

fn read_reg_file_bounded(path: &Path) -> CoreResult<Vec<u8>> {
    let meta = std::fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CoreError::NotFound(path.display().to_string())
        } else {
            CoreError::Io(e)
        }
    })?;
    if !meta.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    if meta.len() > MAX_REG_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            ".reg 文件超过大小限制 ({} > {} 字节) / .reg file exceeds size limit",
            meta.len(),
            MAX_REG_FILE_BYTES
        )));
    }
    let mut file = std::fs::File::open(path)?;
    let mut buf = Vec::with_capacity(meta.len().min(1024 * 1024) as usize);
    file.by_ref()
        .take(MAX_REG_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_REG_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            ".reg 文件超过大小限制 ({} 字节) / .reg file exceeds size limit",
            MAX_REG_FILE_BYTES
        )));
    }
    Ok(buf)
}

#[cfg(windows)]
mod win_live {
    use super::*;
    use winreg::enums::{
        RegType, HKEY_CLASSES_ROOT, HKEY_CURRENT_CONFIG, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
        HKEY_USERS, KEY_READ,
    };
    use winreg::{HKEY, RegKey, RegValue};

    fn predef_hkey(hive: &str) -> CoreResult<HKEY> {
        match hive {
            "HKEY_CURRENT_USER" => Ok(HKEY_CURRENT_USER),
            "HKEY_LOCAL_MACHINE" => Ok(HKEY_LOCAL_MACHINE),
            "HKEY_CLASSES_ROOT" => Ok(HKEY_CLASSES_ROOT),
            "HKEY_USERS" => Ok(HKEY_USERS),
            "HKEY_CURRENT_CONFIG" => Ok(HKEY_CURRENT_CONFIG),
            other => Err(CoreError::InvalidInput(format!(
                "不支持的注册表根键: {other} / Unsupported registry root hive: {other}"
            ))),
        }
    }

    fn convert_winreg_value(raw_name: &str, rv: &RegValue) -> RegValueEntry {
        let name = normalize_value_name(raw_name);
        match rv.vtype {
            RegType::REG_SZ => RegValueEntry {
                name,
                value_type: RegValueType::String,
                data_display: decode_utf16le_string(&rv.bytes),
                raw_hex: String::new(),
            },
            RegType::REG_EXPAND_SZ => RegValueEntry {
                name,
                value_type: RegValueType::ExpandString,
                data_display: decode_utf16le_string(&rv.bytes),
                raw_hex: format_hex_bytes_comma(&rv.bytes),
            },
            RegType::REG_DWORD => {
                let mut buf = [0u8; 4];
                let len = rv.bytes.len().min(4);
                buf[..len].copy_from_slice(&rv.bytes[..len]);
                let num = u32::from_le_bytes(buf);
                RegValueEntry {
                    name,
                    value_type: RegValueType::Dword,
                    data_display: format!("0x{num:08x} ({num})"),
                    raw_hex: format!("{num:08x}"),
                }
            }
            RegType::REG_DWORD_BIG_ENDIAN => {
                let mut buf = [0u8; 4];
                let len = rv.bytes.len().min(4);
                buf[..len].copy_from_slice(&rv.bytes[..len]);
                let num = u32::from_be_bytes(buf);
                RegValueEntry {
                    name,
                    value_type: RegValueType::Dword,
                    data_display: format!("0x{num:08x} ({num})"),
                    raw_hex: format!("{num:08x}"),
                }
            }
            RegType::REG_QWORD => {
                let mut buf = [0u8; 8];
                let len = rv.bytes.len().min(8);
                buf[..len].copy_from_slice(&rv.bytes[..len]);
                let num = u64::from_le_bytes(buf);
                RegValueEntry {
                    name,
                    value_type: RegValueType::Qword,
                    data_display: format!("0x{num:016x} ({num})"),
                    raw_hex: format_hex_bytes_comma(&num.to_le_bytes()),
                }
            }
            RegType::REG_MULTI_SZ => RegValueEntry {
                name,
                value_type: RegValueType::MultiString,
                data_display: decode_utf16le_multi_string(&rv.bytes),
                raw_hex: format_hex_bytes_comma(&rv.bytes),
            },
            RegType::REG_NONE => RegValueEntry {
                name,
                value_type: RegValueType::None,
                data_display: format_hex_bytes_spaced(&rv.bytes),
                raw_hex: format_hex_bytes_comma(&rv.bytes),
            },
            _ => RegValueEntry {
                name,
                value_type: RegValueType::Binary,
                data_display: format_hex_bytes_spaced(&rv.bytes),
                raw_hex: format_hex_bytes_comma(&rv.bytes),
            },
        }
    }

    struct LiveScanState {
        max_depth: usize,
        total_keys: usize,
        total_values: usize,
        keys: BTreeMap<String, RegKeyNode>,
    }

    fn walk_live_key(key: &RegKey, full_path: &str, depth: usize, state: &mut LiveScanState) {
        if state.total_keys >= MAX_LIVE_REGISTRY_KEYS {
            return;
        }
        state.total_keys += 1;

        let mut values = BTreeMap::new();
        for item in key.enum_values() {
            if state.total_values >= MAX_LIVE_REGISTRY_VALUES {
                break;
            }
            if let Ok((val_name, rv)) = item {
                let entry = convert_winreg_value(&val_name, &rv);
                values.insert(entry.name.clone(), entry);
                state.total_values += 1;
            }
        }

        state.keys.insert(
            full_path.to_string(),
            RegKeyNode {
                key_path: full_path.to_string(),
                deleted: false,
                values,
            },
        );

        if depth >= state.max_depth {
            return;
        }

        for sub_res in key.enum_keys() {
            if state.total_keys >= MAX_LIVE_REGISTRY_KEYS
                || state.total_values >= MAX_LIVE_REGISTRY_VALUES
            {
                break;
            }
            let Ok(sub_name) = sub_res else {
                continue;
            };
            if let Ok(sub_key) = key.open_subkey_with_flags(&sub_name, KEY_READ) {
                let child_path = format!("{full_path}\\{sub_name}");
                walk_live_key(&sub_key, &child_path, depth + 1, state);
            }
        }
    }

    pub fn load_live_registry(source: &str, max_depth: usize) -> CoreResult<RegDocument> {
        let normalized = normalize_registry_key_path(source)?;
        let (hive, subpath) = match normalized.split_once('\\') {
            Some((h, sub)) => (h, sub),
            None => (normalized.as_str(), ""),
        };
        let hkey = predef_hkey(hive)?;
        let root_hive = RegKey::predef(hkey);
        let root_key = if subpath.is_empty() {
            root_hive
        } else {
            root_hive
                .open_subkey_with_flags(subpath, KEY_READ)
                .map_err(|e| match e.kind() {
                    std::io::ErrorKind::NotFound => CoreError::NotFound(format!(
                        "注册表键不存在: {normalized} / Registry key not found: {normalized}"
                    )),
                    std::io::ErrorKind::PermissionDenied => CoreError::PermissionDenied(format!(
                        "无权限读取注册表键: {normalized} / Permission denied reading registry key: {normalized}"
                    )),
                    _ => CoreError::Io(e),
                })?
        };

        let mut state = LiveScanState {
            max_depth: max_depth.clamp(MIN_REGISTRY_MAX_DEPTH, MAX_REGISTRY_MAX_DEPTH),
            total_keys: 0,
            total_values: 0,
            keys: BTreeMap::new(),
        };
        walk_live_key(&root_key, &normalized, 0, &mut state);

        Ok(RegDocument {
            header: DEFAULT_REG_HEADER.into(),
            keys: state.keys,
        })
    }

    pub fn apply_edits_live_hkcu(ops: &[RegEditOp]) -> CoreResult<usize> {
        if ops.is_empty() {
            return Ok(0);
        }
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let mut applied = 0usize;

        for op in ops {
            let subpath = validate_live_reg_write_path(&op.key_path, op.delete_key)?;
            if op.delete_key {
                match hkcu.delete_subkey_all(&subpath) {
                    Ok(()) => applied += 1,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(CoreError::Io(e)),
                }
                continue;
            }

            let win_val_name = if op.value_name == DEFAULT_VALUE_NAME {
                ""
            } else {
                op.value_name.as_str()
            };

            if op.delete_value || op.value_type == RegValueType::DeleteMarker {
                let (key, _) = hkcu.create_subkey(&subpath)?;
                match key.delete_value(win_val_name) {
                    Ok(()) => applied += 1,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(CoreError::Io(e)),
                }
                continue;
            }

            let (key, _) = hkcu.create_subkey(&subpath)?;
            match op.value_type {
                RegValueType::String => {
                    key.set_value(win_val_name, &op.data_display)?;
                }
                RegValueType::ExpandString => {
                    let raw = RegValue {
                        bytes: encode_utf16le_nul(&op.data_display),
                        vtype: RegType::REG_EXPAND_SZ,
                    };
                    key.set_raw_value(win_val_name, &raw)?;
                }
                RegValueType::Dword => {
                    let num = parse_u32_input(&op.data_display)?;
                    key.set_value(win_val_name, &num)?;
                }
                RegValueType::Qword => {
                    let num = parse_u64_input(&op.data_display)?;
                    key.set_value(win_val_name, &num)?;
                }
                RegValueType::MultiString => {
                    let normalized = op.data_display.replace("\r\n", "\n").replace('\r', "\n");
                    let raw = RegValue {
                        bytes: encode_multi_sz_utf16le(&normalized),
                        vtype: RegType::REG_MULTI_SZ,
                    };
                    key.set_raw_value(win_val_name, &raw)?;
                }
                RegValueType::Binary => {
                    let bytes = parse_flexible_hex_bytes(&op.data_display)?;
                    let raw = RegValue {
                        bytes,
                        vtype: RegType::REG_BINARY,
                    };
                    key.set_raw_value(win_val_name, &raw)?;
                }
                RegValueType::None => {
                    let bytes = parse_flexible_hex_bytes(&op.data_display)?;
                    let raw = RegValue {
                        bytes,
                        vtype: RegType::REG_NONE,
                    };
                    key.set_raw_value(win_val_name, &raw)?;
                }
                RegValueType::DeleteMarker => unreachable!(),
            }
            applied += 1;
        }

        Ok(applied)
    }
}

/// Loads a registry source from either a `.reg` file path or a live Windows Registry path
/// (`reg://HKCU\...`, `HKCU\...`, `HKLM\...`, etc.).
///
/// On non-Windows platforms, live registry paths return [`CoreError::Unsupported`].
pub fn load_reg_source(source: &str, max_depth: usize) -> CoreResult<RegDocument> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "注册表来源路径不能为空 / Registry source path cannot be empty".into(),
        ));
    }
    if is_live_registry_path(trimmed) {
        #[cfg(windows)]
        {
            return win_live::load_live_registry(trimmed, max_depth);
        }
        #[cfg(not(windows))]
        {
            let _ = max_depth;
            return Err(CoreError::Unsupported(
                "实时 Windows 注册表读取仅在 Windows 平台可用，当前平台支持离线 .reg 文件比对与编辑 / Live registry access is only supported on Windows; offline .reg file comparison works on all platforms".into(),
            ));
        }
    }

    let path = resolve_user_path(trimmed)?;
    let bytes = read_reg_file_bounded(&path)?;
    parse_reg_bytes(&bytes)
}

/// Compares two registry sources (any combination of `.reg` files and, on Windows, live hives).
pub fn compare_registry_sources(
    left: &str,
    right: &str,
    max_depth: usize,
) -> CoreResult<RegCompareResult> {
    let left_is_live = is_live_registry_path(left);
    let right_is_live = is_live_registry_path(right);
    let left_doc = load_reg_source(left, max_depth)?;
    let right_doc = load_reg_source(right, max_depth)?;
    Ok(compare_reg_documents(
        &left_doc,
        &right_doc,
        left,
        right,
        left_is_live,
        right_is_live,
    ))
}

/// Applies edit operations directly to live `HKEY_CURRENT_USER\...` keys on Windows.
///
/// Strictly refuses non-`HKCU` hives and dangerous system root deletions.
/// Returns [`CoreError::Unsupported`] on non-Windows platforms.
pub fn apply_reg_edits_to_live_key(ops: &[RegEditOp]) -> CoreResult<usize> {
    #[cfg(windows)]
    {
        win_live::apply_edits_live_hkcu(ops)
    }
    #[cfg(not(windows))]
    {
        let _ = ops;
        Err(CoreError::Unsupported(
            "实时注册表写入仅支持 Windows 平台 / Live registry editing is only supported on Windows"
                .into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_reg_types_continuations_deletions_and_roundtrips_utf16le() {
        let sample = concat!(
            "Windows Registry Editor Version 5.00\r\n",
            "\r\n",
            "; Sample comment\r\n",
            "[HKEY_CURRENT_USER\\Software\\ClearDiffTest]\r\n",
            "@=\"Default \\\"Quoted\\\" C:\\\\Path\"\r\n",
            "\"PlainStr\"=\"Hello 世界\"\r\n",
            "\"Count\"=dword:0000002a\r\n",
            "\"BigNum\"=hex(b):01,00,00,00,00,00,00,00\r\n",
            "\"Expand\"=hex(2):25,00,50,00,41,00,54,00,48,00,25,00,00,00\r\n",
            "\"Multi\"=hex(7):61,00,00,00,\\\r\n",
            "  62,00,00,00,00,00\r\n",
            "\"RawBin\"=hex:de,ad,\\\r\n",
            "  be,ef\r\n",
            "\"EmptyNone\"=hex(0):0a,0b\r\n",
            "\"RemoveMe\"=-\r\n",
            "\r\n",
            "[-HKEY_CURRENT_USER\\Software\\ObsoleteKey]\r\n",
        );

        let doc = parse_reg_bytes(sample.as_bytes()).unwrap();
        assert_eq!(doc.header, DEFAULT_REG_HEADER);
        assert_eq!(doc.keys.len(), 2);

        let main_key = doc.keys.get("HKEY_CURRENT_USER\\Software\\ClearDiffTest").unwrap();
        assert!(!main_key.deleted);
        assert_eq!(
            main_key.values.get("@").unwrap().data_display,
            "Default \"Quoted\" C:\\Path"
        );
        assert_eq!(
            main_key.values.get("PlainStr").unwrap().data_display,
            "Hello 世界"
        );
        let dword = main_key.values.get("Count").unwrap();
        assert_eq!(dword.value_type, RegValueType::Dword);
        assert_eq!(dword.data_display, "0x0000002a (42)");
        assert_eq!(dword.raw_hex, "0000002a");

        let qword = main_key.values.get("BigNum").unwrap();
        assert_eq!(qword.value_type, RegValueType::Qword);
        assert_eq!(qword.data_display, "0x0000000000000001 (1)");

        let expand = main_key.values.get("Expand").unwrap();
        assert_eq!(expand.value_type, RegValueType::ExpandString);
        assert_eq!(expand.data_display, "%PATH%");

        let multi = main_key.values.get("Multi").unwrap();
        assert_eq!(multi.value_type, RegValueType::MultiString);
        assert_eq!(multi.data_display, "a\nb");

        let bin = main_key.values.get("RawBin").unwrap();
        assert_eq!(bin.value_type, RegValueType::Binary);
        assert_eq!(bin.data_display, "DE AD BE EF");
        assert_eq!(bin.raw_hex, "de,ad,be,ef");

        let none_val = main_key.values.get("EmptyNone").unwrap();
        assert_eq!(none_val.value_type, RegValueType::None);
        assert_eq!(none_val.data_display, "0A 0B");

        let del_val = main_key.values.get("RemoveMe").unwrap();
        assert_eq!(del_val.value_type, RegValueType::DeleteMarker);

        let del_key = doc.keys.get("HKEY_CURRENT_USER\\Software\\ObsoleteKey").unwrap();
        assert!(del_key.deleted);

        // Round-trip via UTF-16LE BOM serialization.
        let utf16_bytes = serialize_reg_utf16le(&doc);
        assert!(utf16_bytes.starts_with(&[0xFF, 0xFE]));
        let reparsed = parse_reg_bytes(&utf16_bytes).unwrap();
        let diff = compare_reg_documents(&doc, &reparsed, "a.reg", "b.reg", false, false);
        assert_eq!(diff.diff_keys, 0);
        assert_eq!(diff.modified_values, 0);
        assert_eq!(diff.left_only_values, 0);
        assert_eq!(diff.right_only_values, 0);
    }

    #[test]
    fn parses_regedit4_ansi_expand_and_multi_strings() {
        let reg4 = concat!(
            "REGEDIT4\r\n\r\n",
            "[HKEY_LOCAL_MACHINE\\Software\\Legacy]\r\n",
            "\"Env\"=hex(2):25,57,49,4e,25,00\r\n",
            "\"List\"=hex(7):6f,6e,65,00,74,77,6f,00,00\r\n",
        );
        let doc = parse_reg_bytes(reg4.as_bytes()).unwrap();
        assert_eq!(doc.header, "REGEDIT4");
        let k = doc.keys.get("HKEY_LOCAL_MACHINE\\Software\\Legacy").unwrap();
        assert_eq!(k.values.get("Env").unwrap().data_display, "%WIN%");
        assert_eq!(k.values.get("List").unwrap().data_display, "one\ntwo");
    }

    #[test]
    fn compares_and_edits_reg_files_with_bak_backup() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_reg_edit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let left_path = tmp.join("left.reg");
        let right_path = tmp.join("right.reg");

        let left_reg = "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Software\\Demo]\r\n\"Theme\"=\"dark\"\r\n\"Port\"=dword:00001f90\r\n\"OnlyLeft\"=\"x\"\r\n";
        let right_reg = "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Software\\Demo]\r\n\"Theme\"=\"light\"\r\n\"Port\"=dword:00001f90\r\n\"OnlyRight\"=\"y\"\r\n";
        std::fs::write(&left_path, left_reg.as_bytes()).unwrap();
        std::fs::write(&right_path, right_reg.as_bytes()).unwrap();

        let cmp = compare_registry_sources(
            &left_path.to_string_lossy(),
            &right_path.to_string_lossy(),
            4,
        )
        .unwrap();
        assert!(!cmp.left_is_live && !cmp.right_is_live);
        assert_eq!(cmp.total_keys, 1);
        assert_eq!(cmp.diff_keys, 1);
        assert_eq!(cmp.equal_values, 1);
        assert_eq!(cmp.modified_values, 1);
        assert_eq!(cmp.left_only_values, 1);
        assert_eq!(cmp.right_only_values, 1);

        let applied = apply_reg_edits_to_file(
            &right_path,
            &[
                RegEditOp {
                    key_path: "HKCU\\Software\\Demo".into(),
                    value_name: "Theme".into(),
                    value_type: RegValueType::String,
                    data_display: "dark".into(),
                    delete_value: false,
                    delete_key: false,
                },
                RegEditOp {
                    key_path: "HKCU\\Software\\Demo".into(),
                    value_name: "OnlyLeft".into(),
                    value_type: RegValueType::String,
                    data_display: "x".into(),
                    delete_value: false,
                    delete_key: false,
                },
                RegEditOp {
                    key_path: "HKCU\\Software\\Demo".into(),
                    value_name: "OnlyRight".into(),
                    delete_value: true,
                    ..Default::default()
                },
            ],
            true,
        )
        .unwrap();
        assert_eq!(applied, 3);
        assert!(tmp.join("right.reg.bak").is_file());

        let cmp_after = compare_registry_sources(
            &left_path.to_string_lossy(),
            &right_path.to_string_lossy(),
            4,
        )
        .unwrap();
        assert_eq!(cmp_after.diff_keys, 0);
        assert_eq!(cmp_after.equal_values, 3);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detects_live_paths_and_enforces_hkcu_safety_guards() {
        assert_eq!(list_live_registry_hives().len(), 5);
        assert!(is_live_registry_path(r"reg://HKCU\Software\Test"));
        assert!(is_live_registry_path(r"HKCU\Software\Test"));
        assert!(is_live_registry_path(r"HKLM\SOFTWARE\Microsoft"));
        assert!(is_live_registry_path("HKCR"));
        assert!(is_live_registry_path(r"HKU\.DEFAULT"));
        assert!(is_live_registry_path(r"HKCC\System"));
        assert!(!is_live_registry_path(r"C:\backup\settings.reg"));
        assert!(!is_live_registry_path("/tmp/dump.reg"));

        // Safety guards: only HKCU subkeys allowed, no system root deletes.
        assert!(validate_live_reg_write_path(r"HKLM\Software\Demo", false).is_err());
        assert!(validate_live_reg_write_path("HKCU", false).is_err());
        assert!(validate_live_reg_write_path(r"HKCU\Software", true).is_err());
        assert!(validate_live_reg_write_path(r"HKCU\Software\Microsoft", true).is_err());
        assert!(validate_live_reg_write_path(r"HKCU\Environment", true).is_err());
        assert!(validate_live_reg_write_path(r"HKCU\Software\..\System", false).is_err());
        assert_eq!(
            validate_live_reg_write_path(r"reg://HKCU\Software\ClearDiffTest\Sub", true).unwrap(),
            r"Software\ClearDiffTest\Sub"
        );
    }

    #[cfg(windows)]
    #[test]
    fn reads_live_windows_hkcu_environment_readonly() {
        let doc = load_reg_source(r"reg://HKCU\Environment", 1).unwrap();
        assert!(doc.keys.contains_key(r"HKEY_CURRENT_USER\Environment"));

        // Verify dangerous live edit is refused cleanly without mutating the registry.
        let err = apply_reg_edits_to_live_key(&[RegEditOp {
            key_path: r"HKLM\SOFTWARE\Microsoft".into(),
            delete_key: true,
            ..Default::default()
        }])
        .unwrap_err();
        assert!(matches!(err, CoreError::PermissionDenied(_)));
    }

    #[test]
    fn handles_utf8_bom_utf16be_bom_case_insensitive_diff_and_key_deletion() {
        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice(
            b"Windows Registry Editor Version 5.00\r\n\r\n[HKCU\\SOFTWARE\\MyApp]\r\n\"Theme\"=\"Dark\"\r\n",
        );
        let left_doc = parse_reg_bytes(&utf8_bom).unwrap();

        let text = "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\software\\myapp]\r\n\"theme\"=\"Dark\"\r\n";
        let mut utf16be = vec![0xFE, 0xFF];
        for unit in text.encode_utf16() {
            utf16be.extend_from_slice(&unit.to_be_bytes());
        }
        let right_doc = parse_reg_bytes(&utf16be).unwrap();

        let diff = compare_reg_documents(&left_doc, &right_doc, "l.reg", "r.reg", false, false);
        assert_eq!(diff.total_keys, 1);
        assert_eq!(diff.diff_keys, 0);
        assert_eq!(diff.equal_values, 1);

        // Partial RegEditOp JSON deserializes cleanly with defaults.
        let partial_op: RegEditOp =
            serde_json::from_str(r#"{"keyPath":"HKCU\\Software\\Old","deleteKey":true}"#).unwrap();
        assert!(partial_op.delete_key);
        assert!(!partial_op.delete_value);
        assert_eq!(partial_op.value_type, RegValueType::String);

        // Apply rich types + multiline string + key deletion to a fresh file and verify round-trip.
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_reg_rich_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("rich.reg");

        let count = apply_reg_edits_to_file(
            &file,
            &[
                RegEditOp {
                    key_path: r"HKCU\Software\Rich".into(),
                    value_name: String::new(),
                    value_type: RegValueType::String,
                    data_display: "Line1\nLine2".into(),
                    ..Default::default()
                },
                RegEditOp {
                    key_path: r"HKCU\Software\Rich".into(),
                    value_name: "Num32".into(),
                    value_type: RegValueType::Dword,
                    data_display: "123".into(),
                    ..Default::default()
                },
                RegEditOp {
                    key_path: r"HKCU\Software\Rich".into(),
                    value_name: "Num64".into(),
                    value_type: RegValueType::Qword,
                    data_display: "0x100000001".into(),
                    ..Default::default()
                },
                RegEditOp {
                    key_path: r"HKCU\Software\Rich".into(),
                    value_name: "EnvPath".into(),
                    value_type: RegValueType::ExpandString,
                    data_display: "%APPDATA%\\ClearDiff".into(),
                    ..Default::default()
                },
                RegEditOp {
                    key_path: r"HKCU\Software\Rich".into(),
                    value_name: "Items".into(),
                    value_type: RegValueType::MultiString,
                    data_display: "alpha\nbeta\ngamma".into(),
                    ..Default::default()
                },
                RegEditOp {
                    key_path: r"HKCU\Software\Rich".into(),
                    value_name: "Blob".into(),
                    value_type: RegValueType::Binary,
                    data_display: "CA FE BA BE".into(),
                    ..Default::default()
                },
                RegEditOp {
                    key_path: r"HKCU\Software\DropMe".into(),
                    value_name: "Temp".into(),
                    value_type: RegValueType::String,
                    data_display: "gone".into(),
                    ..Default::default()
                },
                RegEditOp {
                    key_path: r"HKCU\Software\DropMe".into(),
                    delete_key: true,
                    ..Default::default()
                },
            ],
            false,
        )
        .unwrap();
        assert_eq!(count, 8);

        let loaded = load_reg_source(&file.to_string_lossy(), 4).unwrap();
        assert!(!loaded.keys.contains_key(r"HKEY_CURRENT_USER\Software\DropMe"));
        let node = loaded.keys.get(r"HKEY_CURRENT_USER\Software\Rich").unwrap();
        assert_eq!(node.values.get("@").unwrap().data_display, "Line1\nLine2");
        assert_eq!(node.values.get("Num32").unwrap().data_display, "0x0000007b (123)");
        assert_eq!(
            node.values.get("Num64").unwrap().data_display,
            "0x0000000100000001 (4294967297)"
        );
        assert_eq!(
            node.values.get("EnvPath").unwrap().data_display,
            "%APPDATA%\\ClearDiff"
        );
        assert_eq!(
            node.values.get("Items").unwrap().data_display,
            "alpha\nbeta\ngamma"
        );
        assert_eq!(node.values.get("Blob").unwrap().data_display, "CA FE BA BE");

        // Invalid non-reg payload is rejected cleanly.
        assert!(matches!(
            parse_reg_bytes(b"not a registry file at all"),
            Err(CoreError::ParseError(_))
        ));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
