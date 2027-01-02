use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::io::{Read as _, Write as _};
use std::net::{TcpStream, ToSocketAddrs as _};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use cleardiff_core::{CoreError, CoreResult};
use hmac::{Hmac, Mac as _};
use md5::Md5;
use pbkdf2::pbkdf2_hmac;
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest as _, Sha256};

use crate::{
    compare_tables, LoadedTable, TableCompareOptions, TableCompareResult, MAX_TABLE_CELLS,
    MAX_TABLE_COLS,
};

pub const DEFAULT_LIVE_DB_TIMEOUT_SECS: u64 = 10;
pub const MAX_LIVE_DB_TIMEOUT_SECS: u64 = 60;
pub const DEFAULT_LIVE_DB_MAX_ROWS: usize = 10_000;
pub const MAX_LIVE_DB_ROWS: usize = 50_000;

const MAX_WIRE_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_LIVE_DB_TABLES: usize = 4_096;
const MAX_SCRAM_ITERATIONS: u32 = 1_000_000;

// MySQL capability flags
const CLIENT_LONG_PASSWORD: u32 = 0x0000_0001;
const CLIENT_CONNECT_WITH_DB: u32 = 0x0000_0008;
const CLIENT_PROTOCOL_41: u32 = 0x0000_0200;
const CLIENT_TRANSACTIONS: u32 = 0x0000_2000;
const CLIENT_SECURE_CONNECTION: u32 = 0x0000_8000;
const CLIENT_PLUGIN_AUTH: u32 = 0x0008_0000;

/// Supported live relational database engines for read-only wire comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LiveDbKind {
    Postgres,
    Mysql,
}

impl LiveDbKind {
    pub fn default_port(self) -> u16 {
        match self {
            Self::Postgres => 5432,
            Self::Mysql => 3306,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL",
            Self::Mysql => "MySQL",
        }
    }
}

/// Connection configuration for a read-only live PostgreSQL or MySQL database session.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDbConfig {
    pub kind: LiveDbKind,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub schema: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub max_rows: Option<usize>,
}

impl fmt::Debug for LiveDbConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveDbConfig")
            .field("kind", &self.kind)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("username", &self.username)
            .field("password", &"***")
            .field("schema", &self.schema)
            .field("timeout_secs", &self.timeout_secs)
            .field("max_rows", &self.max_rows)
            .finish()
    }
}

impl LiveDbConfig {
    fn effective_port(&self) -> u16 {
        if self.port == 0 {
            self.kind.default_port()
        } else {
            self.port
        }
    }

    fn effective_timeout(&self) -> Duration {
        let secs = self
            .timeout_secs
            .unwrap_or(DEFAULT_LIVE_DB_TIMEOUT_SECS)
            .clamp(1, MAX_LIVE_DB_TIMEOUT_SECS);
        Duration::from_secs(secs)
    }

    fn effective_max_rows(&self) -> usize {
        self.max_rows
            .unwrap_or(DEFAULT_LIVE_DB_MAX_ROWS)
            .clamp(1, MAX_LIVE_DB_ROWS)
    }

    fn effective_schema(&self) -> CoreResult<String> {
        let raw = match self.schema.as_deref().map(str::trim) {
            Some(s) if !s.is_empty() => s,
            _ => match self.kind {
                LiveDbKind::Postgres => "public",
                LiveDbKind::Mysql => self.database.trim(),
            },
        };
        Ok(validate_sql_identifier(raw)?.to_string())
    }

    fn validate(&self) -> CoreResult<()> {
        let host = self.host.trim();
        if host.is_empty()
            || host.len() > 255
            || host.bytes().any(|b| b <= 0x20 || b == 0x7F)
        {
            return Err(CoreError::InvalidInput(
                "数据库主机地址无效 / Invalid database host".into(),
            ));
        }
        let db = self.database.trim();
        if db.is_empty() || db.len() > 128 || db.contains('\0') {
            return Err(CoreError::InvalidInput(
                "数据库名称无效 / Invalid database name".into(),
            ));
        }
        if self.username.trim().is_empty()
            || self.username.len() > 128
            || self.username.contains('\0')
        {
            return Err(CoreError::InvalidInput(
                "数据库用户名无效 / Invalid database username".into(),
            ));
        }
        if self.password.contains('\0') {
            return Err(CoreError::InvalidInput(
                "数据库密码不能包含 NUL 字符 / Database password cannot contain NUL bytes".into(),
            ));
        }
        let _ = self.effective_schema()?;
        Ok(())
    }

    fn display_label(&self) -> String {
        let schema = self
            .effective_schema()
            .unwrap_or_else(|_| self.database.clone());
        format!(
            "{}://{}:{}/{}/{}",
            match self.kind {
                LiveDbKind::Postgres => "postgres",
                LiveDbKind::Mysql => "mysql",
            },
            self.host.trim(),
            self.effective_port(),
            self.database.trim(),
            schema
        )
    }
}

/// Column definition discovered from `information_schema`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDbColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub is_primary_key: bool,
    pub ordinal_position: usize,
}

/// Table metadata and column layout discovered from a live database schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDbTableInfo {
    pub schema: String,
    pub name: String,
    pub row_estimate: u64,
    pub columns: Vec<LiveDbColumnInfo>,
}

/// Diagnostic result returned by [`test_live_db_connection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDbConnectionStatus {
    pub connected: bool,
    pub kind: LiveDbKind,
    pub server_version: String,
    pub database: String,
    pub schema: String,
    pub latency_ms: u64,
    pub table_count: usize,
}

/// Comparison status for one table across two live databases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LiveDbSchemaDiffKind {
    Equal,
    Modified,
    LeftOnly,
    RightOnly,
}

/// Schema comparison entry for a single table across two live databases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDbSchemaDiffItem {
    pub schema: String,
    pub name: String,
    pub status: LiveDbSchemaDiffKind,
    pub left_ddl: Option<String>,
    pub right_ddl: Option<String>,
    pub added_columns: Vec<String>,
    pub removed_columns: Vec<String>,
    pub modified_columns: Vec<String>,
}

/// Full live database schema diff summary and reviewable bidirectional migration SQL scripts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDbSchemaDiffResult {
    pub left_label: String,
    pub right_label: String,
    pub left_kind: LiveDbKind,
    pub right_kind: LiveDbKind,
    pub equal_count: usize,
    pub modified_count: usize,
    pub left_only_count: usize,
    pub right_only_count: usize,
    pub items: Vec<LiveDbSchemaDiffItem>,
    pub migration_sql_lr: String,
    pub migration_sql_rl: String,
}

#[derive(Debug, Clone)]
struct WireResultSet {
    columns: Vec<String>,
    rows: Vec<Vec<Option<String>>>,
}

// ---------------------------------------------------------------------------
// Strict Read-Only Identifier Validation & Escaping
// ---------------------------------------------------------------------------

/// Validates a SQL schema, table, or column identifier to prevent SQL injection.
///
/// Only non-empty ASCII identifiers up to 128 bytes matching `[A-Za-z_][A-Za-z0-9_$]*` are
/// permitted; quotes, semicolons, whitespace, comments, and control characters are rejected.
pub fn validate_sql_identifier(ident: &str) -> CoreResult<&str> {
    if ident.is_empty() || ident.len() > 128 {
        return Err(CoreError::InvalidInput(format!(
            "SQL 标识符长度无效 ({ident:?}) / SQL identifier must be 1..=128 characters"
        )));
    }
    let bytes = ident.as_bytes();
    let first_ok = bytes[0].is_ascii_alphabetic() || bytes[0] == b'_';
    let rest_ok = bytes[1..]
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$');
    if !first_ok || !rest_ok {
        return Err(CoreError::InvalidInput(format!(
            "非法的 SQL 标识符 ({ident:?})：仅允许字母、数字、下划线和 $ / Unsafe SQL identifier rejected"
        )));
    }
    Ok(ident)
}

fn parse_qualified_table_ref(default_schema: &str, raw_table: &str) -> CoreResult<(String, String)> {
    let trimmed = raw_table.trim();
    if let Some((schema_part, table_part)) = trimmed.split_once('.') {
        if table_part.contains('.') {
            return Err(CoreError::InvalidInput(format!(
                "表名格式无效 ({raw_table:?})，仅支持 table 或 schema.table / Invalid qualified table name"
            )));
        }
        let s = validate_sql_identifier(schema_part)?;
        let t = validate_sql_identifier(table_part)?;
        Ok((s.to_string(), t.to_string()))
    } else {
        let s = validate_sql_identifier(default_schema)?;
        let t = validate_sql_identifier(trimmed)?;
        Ok((s.to_string(), t.to_string()))
    }
}

fn quote_sql_ident(kind: LiveDbKind, ident: &str) -> String {
    match kind {
        LiveDbKind::Postgres => format!("\"{}\"", ident.replace('"', "\"\"")),
        LiveDbKind::Mysql => format!("`{}`", ident.replace('`', "``")),
    }
}

fn escape_sql_literal(kind: LiveDbKind, value: &str) -> CoreResult<String> {
    if value.contains('\0') {
        return Err(CoreError::InvalidInput(
            "SQL 字符串字面量不能包含 NUL 字符 / SQL literal cannot contain NUL bytes".into(),
        ));
    }
    let escaped = match kind {
        LiveDbKind::Postgres => value.replace('\'', "''"),
        LiveDbKind::Mysql => value.replace('\\', "\\\\").replace('\'', "''"),
    };
    Ok(escaped)
}

fn connect_tcp_with_timeout(host: &str, port: u16, timeout: Duration) -> CoreResult<TcpStream> {
    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .map_err(|e| {
            CoreError::Io(std::io::Error::new(
                e.kind(),
                format!("解析数据库地址 {host}:{port} 失败: {e}"),
            ))
        })?
        .collect();
    if addrs.is_empty() {
        return Err(CoreError::NotFound(format!(
            "无法解析数据库主机地址 {host}:{port} / Could not resolve host"
        )));
    }
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                stream.set_read_timeout(Some(timeout))?;
                stream.set_write_timeout(Some(timeout))?;
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(CoreError::Io(last_err.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            format!("连接数据库 {host}:{port} 失败"),
        )
    })))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

// ---------------------------------------------------------------------------
// PostgreSQL v3 Wire Client (Cleartext, MD5, SCRAM-SHA-256)
// ---------------------------------------------------------------------------

struct PostgresClient {
    stream: TcpStream,
    server_version: String,
    terminated: bool,
}

impl Drop for PostgresClient {
    fn drop(&mut self) {
        if !self.terminated {
            self.terminated = true;
            let _ = self.stream.write_all(&[b'X', 0, 0, 0, 4]);
            let _ = self.stream.flush();
        }
    }
}

impl PostgresClient {
    fn connect(cfg: &LiveDbConfig) -> CoreResult<Self> {
        let stream =
            connect_tcp_with_timeout(cfg.host.trim(), cfg.effective_port(), cfg.effective_timeout())?;
        let mut client = Self {
            stream,
            server_version: String::new(),
            terminated: false,
        };
        client.send_startup(cfg)?;
        client.complete_handshake(cfg)?;
        Ok(client)
    }

    fn send_startup(&mut self, cfg: &LiveDbConfig) -> CoreResult<()> {
        let mut body = Vec::with_capacity(128);
        body.extend_from_slice(&0x0003_0000_i32.to_be_bytes()); // Protocol 3.0
        for (k, v) in [
            ("user", cfg.username.as_str()),
            ("database", cfg.database.as_str()),
            ("client_encoding", "UTF8"),
            ("application_name", "ClearDiff"),
        ] {
            body.extend_from_slice(k.as_bytes());
            body.push(0);
            body.extend_from_slice(v.as_bytes());
            body.push(0);
        }
        body.push(0); // End of startup parameters

        let total_len = i32::try_from(4 + body.len()).map_err(|_| {
            CoreError::InvalidInput("PostgreSQL 启动参数过长 / Startup packet too large".into())
        })?;
        self.stream.write_all(&total_len.to_be_bytes())?;
        self.stream.write_all(&body)?;
        self.stream.flush()?;
        Ok(())
    }

    fn send_frontend_msg(&mut self, tag: u8, payload: &[u8]) -> CoreResult<()> {
        let total_len = i32::try_from(4 + payload.len()).map_err(|_| {
            CoreError::InvalidInput("PostgreSQL 请求消息过大 / Message too large".into())
        })?;
        let mut header = [0u8; 5];
        header[0] = tag;
        header[1..5].copy_from_slice(&total_len.to_be_bytes());
        self.stream.write_all(&header)?;
        if !payload.is_empty() {
            self.stream.write_all(payload)?;
        }
        self.stream.flush()?;
        Ok(())
    }

    fn read_backend_msg(&mut self) -> CoreResult<(u8, Vec<u8>)> {
        let mut header = [0u8; 5];
        self.stream.read_exact(&mut header)?;
        let tag = header[0];
        let total_len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
        if total_len < 4 {
            return Err(CoreError::ParseError(format!(
                "PostgreSQL 协议消息长度无效 ({total_len}) / Invalid PostgreSQL message length"
            )));
        }
        let payload_len = total_len - 4;
        if payload_len > MAX_WIRE_MESSAGE_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "PostgreSQL 返回消息过大 ({payload_len} B) / PostgreSQL message exceeds safety cap"
            )));
        }
        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            self.stream.read_exact(&mut payload)?;
        }
        Ok((tag, payload))
    }

    fn parse_pg_error(payload: &[u8]) -> CoreError {
        let mut severity = String::new();
        let mut code = String::new();
        let mut message = String::new();
        let mut detail = String::new();
        let mut pos = 0usize;
        while pos < payload.len() {
            let field_type = payload[pos];
            pos += 1;
            if field_type == 0 {
                break;
            }
            let end = payload[pos..]
                .iter()
                .position(|&b| b == 0)
                .map(|rel| pos + rel)
                .unwrap_or(payload.len());
            let val = String::from_utf8_lossy(&payload[pos..end]).into_owned();
            pos = (end + 1).min(payload.len());
            match field_type {
                b'S' => severity = val,
                b'C' => code = val,
                b'M' => message = val,
                b'D' => detail = val,
                _ => {}
            }
        }
        let summary = if detail.is_empty() {
            format!("PostgreSQL [{severity} {code}]: {message}")
        } else {
            format!("PostgreSQL [{severity} {code}]: {message} ({detail})")
        };
        if code.starts_with("28") || code == "42501" {
            CoreError::PermissionDenied(summary)
        } else {
            CoreError::ParseError(summary)
        }
    }

    fn handle_sasl_scram_sha256(&mut self, cfg: &LiveDbConfig, mech_payload: &[u8]) -> CoreResult<()> {
        // Parse NUL-terminated mechanism names
        let mut has_scram_sha256 = false;
        let mut pos = 0usize;
        while pos < mech_payload.len() {
            let end = mech_payload[pos..]
                .iter()
                .position(|&b| b == 0)
                .map(|rel| pos + rel)
                .unwrap_or(mech_payload.len());
            if end == pos {
                break;
            }
            if &mech_payload[pos..end] == b"SCRAM-SHA-256" {
                has_scram_sha256 = true;
            }
            pos = (end + 1).min(mech_payload.len());
        }
        if !has_scram_sha256 {
            return Err(CoreError::Unsupported(
                "PostgreSQL 服务端未提供 SCRAM-SHA-256 认证机制 / Server does not offer SCRAM-SHA-256"
                    .into(),
            ));
        }

        let mut nonce_bytes = [0u8; 18];
        getrandom::getrandom(&mut nonce_bytes).map_err(|e| {
            CoreError::Internal(format!("生成 SCRAM 客户端随机数失败: {e}"))
        })?;
        let client_nonce = BASE64_STANDARD.encode(nonce_bytes);
        let client_first_bare = format!("n=,r={client_nonce}");
        let client_first_msg = format!("n,,{client_first_bare}");

        // Send SASLInitialResponse ('p')
        let mut init_payload = Vec::with_capacity(32 + client_first_msg.len());
        init_payload.extend_from_slice(b"SCRAM-SHA-256\0");
        init_payload.extend_from_slice(&(client_first_msg.len() as i32).to_be_bytes());
        init_payload.extend_from_slice(client_first_msg.as_bytes());
        self.send_frontend_msg(b'p', &init_payload)?;

        // Read AuthenticationSASLContinue (code 11)
        let (tag, payload) = self.read_backend_msg()?;
        if tag == b'E' {
            return Err(Self::parse_pg_error(&payload));
        }
        if tag != b'R' || payload.len() < 4 {
            return Err(CoreError::ParseError(
                "SCRAM-SHA-256 握手收到非预期响应 / Unexpected message during SCRAM continue"
                    .into(),
            ));
        }
        let auth_code = i32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
        if auth_code != 11 {
            return Err(CoreError::ParseError(format!(
                "SCRAM-SHA-256 期望阶段 11，实际收到 {auth_code}"
            )));
        }
        let server_first_msg = std::str::from_utf8(&payload[4..]).map_err(|_| {
            CoreError::ParseError(
                "SCRAM-SHA-256 server-first 消息不是有效 UTF-8 / Invalid UTF-8 in SCRAM server-first"
                    .into(),
            )
        })?;

        let (server_nonce, salt, iterations) = parse_scram_server_first(server_first_msg, &client_nonce)?;
        let (client_final_msg, expected_server_sig) = compute_scram_sha256_client_final(
            &cfg.password,
            &client_first_bare,
            server_first_msg,
            &server_nonce,
            &salt,
            iterations,
        )?;

        // Send SASLResponse ('p')
        self.send_frontend_msg(b'p', client_final_msg.as_bytes())?;

        // Read AuthenticationSASLFinal (code 12)
        let (tag, payload) = self.read_backend_msg()?;
        if tag == b'E' {
            return Err(Self::parse_pg_error(&payload));
        }
        if tag != b'R' || payload.len() < 4 {
            return Err(CoreError::ParseError(
                "SCRAM-SHA-256 最终校验收到非预期响应 / Unexpected message during SCRAM final"
                    .into(),
            ));
        }
        let final_code = i32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
        if final_code != 12 {
            return Err(CoreError::ParseError(format!(
                "SCRAM-SHA-256 期望阶段 12，实际收到 {final_code}"
            )));
        }
        let server_final_msg = std::str::from_utf8(&payload[4..]).map_err(|_| {
            CoreError::ParseError("SCRAM-SHA-256 server-final 编码无效".into())
        })?;
        verify_scram_server_final(server_final_msg, &expected_server_sig)?;
        Ok(())
    }

    fn complete_handshake(&mut self, cfg: &LiveDbConfig) -> CoreResult<()> {
        let mut auth_ok = false;
        loop {
            let (tag, payload) = self.read_backend_msg()?;
            match tag {
                b'R' => {
                    if payload.len() < 4 {
                        return Err(CoreError::ParseError(
                            "PostgreSQL 认证消息截断 / Truncated PostgreSQL Auth message".into(),
                        ));
                    }
                    let code = i32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
                    match code {
                        0 => auth_ok = true,
                        3 => {
                            let mut pw = Vec::with_capacity(cfg.password.len() + 1);
                            pw.extend_from_slice(cfg.password.as_bytes());
                            pw.push(0);
                            self.send_frontend_msg(b'p', &pw)?;
                        }
                        5 => {
                            if payload.len() < 8 {
                                return Err(CoreError::ParseError(
                                    "PostgreSQL MD5 认证缺少 4 字节盐值 / Missing MD5 salt".into(),
                                ));
                            }
                            let salt = [payload[4], payload[5], payload[6], payload[7]];
                            let md5_pw = pg_md5_password(&cfg.username, &cfg.password, salt);
                            let mut pw = Vec::with_capacity(md5_pw.len() + 1);
                            pw.extend_from_slice(md5_pw.as_bytes());
                            pw.push(0);
                            self.send_frontend_msg(b'p', &pw)?;
                        }
                        10 => {
                            self.handle_sasl_scram_sha256(cfg, &payload[4..])?;
                        }
                        other => {
                            return Err(CoreError::Unsupported(format!(
                                "不支持的 PostgreSQL 认证方式编号: {other} / Unsupported PostgreSQL auth code: {other}"
                            )));
                        }
                    }
                }
                b'S' => {
                    // ParameterStatus: key\0value\0
                    if let Some(nul) = payload.iter().position(|&b| b == 0) {
                        let key = &payload[..nul];
                        if key == b"server_version" && nul + 1 < payload.len() {
                            let rest = &payload[nul + 1..];
                            let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
                            self.server_version =
                                String::from_utf8_lossy(&rest[..end]).into_owned();
                        }
                    }
                }
                b'K' | b'N' => {}
                b'Z' => {
                    if !auth_ok {
                        return Err(CoreError::PermissionDenied(
                            "PostgreSQL 未完成身份认证即返回 ReadyForQuery".into(),
                        ));
                    }
                    return Ok(());
                }
                b'E' => return Err(Self::parse_pg_error(&payload)),
                _ => {}
            }
        }
    }

    fn query(&mut self, sql: &str, max_rows: usize) -> CoreResult<WireResultSet> {
        let mut q = Vec::with_capacity(sql.len() + 1);
        q.extend_from_slice(sql.as_bytes());
        q.push(0);
        self.send_frontend_msg(b'Q', &q)?;

        let mut columns: Vec<String> = Vec::new();
        let mut rows: Vec<Vec<Option<String>>> = Vec::new();
        let mut total_cells = 0usize;
        let mut pending_err: Option<CoreError> = None;

        loop {
            let (tag, payload) = self.read_backend_msg()?;
            match tag {
                b'T' => {
                    if payload.len() < 2 {
                        return Err(CoreError::ParseError(
                            "PostgreSQL RowDescription 截断".into(),
                        ));
                    }
                    let count = u16::from_be_bytes([payload[0], payload[1]]) as usize;
                    if count > MAX_TABLE_COLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "查询结果列数 ({count}) 超过上限 {MAX_TABLE_COLS} 列"
                        )));
                    }
                    columns.clear();
                    columns.reserve(count);
                    let mut pos = 2usize;
                    for _ in 0..count {
                        let nul = payload[pos..]
                            .iter()
                            .position(|&b| b == 0)
                            .map(|rel| pos + rel)
                            .ok_or_else(|| {
                                CoreError::ParseError("PostgreSQL 列名缺少结束符".into())
                            })?;
                        columns.push(String::from_utf8_lossy(&payload[pos..nul]).into_owned());
                        pos = nul + 1 + 18; // Skip 18-byte column metadata descriptor
                        if pos > payload.len() {
                            return Err(CoreError::ParseError(
                                "PostgreSQL RowDescription 字段越界".into(),
                            ));
                        }
                    }
                }
                b'D' => {
                    if rows.len() >= max_rows {
                        continue;
                    }
                    if payload.len() < 2 {
                        return Err(CoreError::ParseError("PostgreSQL DataRow 截断".into()));
                    }
                    let col_count = u16::from_be_bytes([payload[0], payload[1]]) as usize;
                    if col_count > MAX_TABLE_COLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "查询结果列数 ({col_count}) 超过上限 {MAX_TABLE_COLS} 列"
                        )));
                    }
                    total_cells = total_cells.saturating_add(col_count);
                    if total_cells > MAX_TABLE_CELLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "数据库查询结果单元格总数超过上限 {MAX_TABLE_CELLS}"
                        )));
                    }
                    let mut row = Vec::with_capacity(col_count);
                    let mut pos = 2usize;
                    for _ in 0..col_count {
                        if pos + 4 > payload.len() {
                            return Err(CoreError::ParseError(
                                "PostgreSQL DataRow 列长度截断".into(),
                            ));
                        }
                        let len = i32::from_be_bytes([
                            payload[pos],
                            payload[pos + 1],
                            payload[pos + 2],
                            payload[pos + 3],
                        ]);
                        pos += 4;
                        if len < 0 {
                            row.push(None);
                        } else {
                            let ulen = len as usize;
                            let end = pos.checked_add(ulen).ok_or_else(|| {
                                CoreError::ParseError("PostgreSQL DataRow 长度溢出".into())
                            })?;
                            if end > payload.len() {
                                return Err(CoreError::ParseError(
                                    "PostgreSQL DataRow 内容越界".into(),
                                ));
                            }
                            row.push(Some(
                                String::from_utf8_lossy(&payload[pos..end]).into_owned(),
                            ));
                            pos = end;
                        }
                    }
                    rows.push(row);
                }
                b'E' => {
                    if pending_err.is_none() {
                        pending_err = Some(Self::parse_pg_error(&payload));
                    }
                }
                b'Z' => {
                    if let Some(err) = pending_err {
                        return Err(err);
                    }
                    return Ok(WireResultSet { columns, rows });
                }
                b'C' | b'I' | b'N' | b'S' | b'A' => {}
                _ => {}
            }
        }
    }
}

fn pg_md5_password(username: &str, password: &str, salt: [u8; 4]) -> String {
    let mut inner_hasher = Md5::new();
    inner_hasher.update(password.as_bytes());
    inner_hasher.update(username.as_bytes());
    let inner_hex = hex_lower(&inner_hasher.finalize());

    let mut outer_hasher = Md5::new();
    outer_hasher.update(inner_hex.as_bytes());
    outer_hasher.update(salt);
    let outer_hex = hex_lower(&outer_hasher.finalize());
    format!("md5{outer_hex}")
}

fn parse_scram_server_first(
    server_first: &str,
    client_nonce: &str,
) -> CoreResult<(String, Vec<u8>, u32)> {
    let mut nonce = None;
    let mut salt_b64 = None;
    let mut iterations = None;

    for part in server_first.split(',') {
        if let Some(v) = part.strip_prefix("r=") {
            nonce = Some(v.to_string());
        } else if let Some(v) = part.strip_prefix("s=") {
            salt_b64 = Some(v);
        } else if let Some(v) = part.strip_prefix("i=") {
            iterations = v.parse::<u32>().ok();
        }
    }

    let server_nonce = nonce.ok_or_else(|| {
        CoreError::ParseError("SCRAM-SHA-256 缺少服务端随机数 r= / Missing SCRAM nonce".into())
    })?;
    if !server_nonce.starts_with(client_nonce) || server_nonce.len() <= client_nonce.len() {
        return Err(CoreError::PermissionDenied(
            "SCRAM-SHA-256 服务端随机数校验失败 / Invalid SCRAM server nonce prefix".into(),
        ));
    }
    let salt_raw = salt_b64.ok_or_else(|| {
        CoreError::ParseError("SCRAM-SHA-256 缺少盐值 s= / Missing SCRAM salt".into())
    })?;
    let salt = BASE64_STANDARD.decode(salt_raw).map_err(|_| {
        CoreError::ParseError("SCRAM-SHA-256 盐值 Base64 解码失败 / Invalid SCRAM salt".into())
    })?;
    let iters = iterations.ok_or_else(|| {
        CoreError::ParseError("SCRAM-SHA-256 缺少迭代次数 i= / Missing SCRAM iterations".into())
    })?;
    if iters == 0 || iters > MAX_SCRAM_ITERATIONS {
        return Err(CoreError::ParseError(format!(
            "SCRAM-SHA-256 迭代次数 ({iters}) 超出安全范围 / Unsafe SCRAM iteration count: {iters}"
        )));
    }
    Ok((server_nonce, salt, iters))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> CoreResult<[u8; 32]> {
    type HmacSha256 = Hmac<Sha256>;
    let mut mac = HmacSha256::new_from_slice(key)
        .map_err(|e| CoreError::Internal(format!("HMAC-SHA256 初始化失败: {e}")))?;
    mac.update(data);
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn compute_scram_sha256_client_final(
    password: &str,
    client_first_bare: &str,
    server_first_msg: &str,
    server_nonce: &str,
    salt: &[u8],
    iterations: u32,
) -> CoreResult<(String, [u8; 32])> {
    let mut salted_password = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, &mut salted_password);

    let client_key = hmac_sha256(&salted_password, b"Client Key")?;
    let stored_key_digest = Sha256::digest(client_key);
    let mut stored_key = [0u8; 32];
    stored_key.copy_from_slice(&stored_key_digest);

    // "biws" == base64("n,,")
    let client_final_without_proof = format!("c=biws,r={server_nonce}");
    let auth_message = format!("{client_first_bare},{server_first_msg},{client_final_without_proof}");

    let client_signature = hmac_sha256(&stored_key, auth_message.as_bytes())?;
    let mut client_proof = [0u8; 32];
    for i in 0..32 {
        client_proof[i] = client_key[i] ^ client_signature[i];
    }

    let server_key = hmac_sha256(&salted_password, b"Server Key")?;
    let expected_server_sig = hmac_sha256(&server_key, auth_message.as_bytes())?;

    let client_final_msg = format!(
        "{client_final_without_proof},p={}",
        BASE64_STANDARD.encode(client_proof)
    );
    Ok((client_final_msg, expected_server_sig))
}

fn verify_scram_server_final(server_final: &str, expected_server_sig: &[u8; 32]) -> CoreResult<()> {
    for part in server_final.split(',') {
        if let Some(err) = part.strip_prefix("e=") {
            return Err(CoreError::PermissionDenied(format!(
                "SCRAM-SHA-256 认证被拒绝: {err}"
            )));
        }
        if let Some(v) = part.strip_prefix("v=") {
            let decoded = BASE64_STANDARD.decode(v).map_err(|_| {
                CoreError::PermissionDenied(
                    "SCRAM-SHA-256 服务端签名解码失败 / Invalid SCRAM server signature".into(),
                )
            })?;
            if !constant_time_eq(&decoded, expected_server_sig) {
                return Err(CoreError::PermissionDenied(
                    "SCRAM-SHA-256 服务端签名校验失败 / SCRAM server signature mismatch".into(),
                ));
            }
            return Ok(());
        }
    }
    Err(CoreError::PermissionDenied(
        "SCRAM-SHA-256 服务端响应缺少签名 v= / Missing SCRAM verifier".into(),
    ))
}

// ---------------------------------------------------------------------------
// MySQL 4.1+ Wire Client (mysql_native_password & caching_sha2_password)
// ---------------------------------------------------------------------------

struct MysqlClient {
    stream: TcpStream,
    server_version: String,
    closed: bool,
}

impl Drop for MysqlClient {
    fn drop(&mut self) {
        if !self.closed {
            self.closed = true;
            // COM_QUIT (0x01), sequence 0
            let _ = self.stream.write_all(&[1, 0, 0, 0, 0x01]);
            let _ = self.stream.flush();
        }
    }
}

impl MysqlClient {
    fn connect(cfg: &LiveDbConfig) -> CoreResult<Self> {
        let stream =
            connect_tcp_with_timeout(cfg.host.trim(), cfg.effective_port(), cfg.effective_timeout())?;
        let mut client = Self {
            stream,
            server_version: String::new(),
            closed: false,
        };
        client.complete_handshake(cfg)?;
        Ok(client)
    }

    fn read_packet(&mut self) -> CoreResult<(u8, Vec<u8>)> {
        let mut full = Vec::new();
        loop {
            let mut hdr = [0u8; 4];
            self.stream.read_exact(&mut hdr)?;
            let len = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], 0]) as usize;
            let seq = hdr[3];
            if full.len().saturating_add(len) > MAX_WIRE_MESSAGE_BYTES {
                return Err(CoreError::FileTooLarge(
                    "MySQL 响应数据包超过安全上限 (64 MB) / MySQL packet exceeds safety limit"
                        .into(),
                ));
            }
            let start = full.len();
            full.resize(start + len, 0);
            if len > 0 {
                self.stream.read_exact(&mut full[start..])?;
            }
            if len < 0xFF_FFFF {
                return Ok((seq, full));
            }
        }
    }

    fn write_packet(&mut self, seq: u8, payload: &[u8]) -> CoreResult<()> {
        if payload.len() >= 0xFF_FFFF {
            return Err(CoreError::InvalidInput(
                "MySQL 请求包超过单包上限 / MySQL request payload too large".into(),
            ));
        }
        let len = payload.len() as u32;
        let hdr = [
            (len & 0xFF) as u8,
            ((len >> 8) & 0xFF) as u8,
            ((len >> 16) & 0xFF) as u8,
            seq,
        ];
        self.stream.write_all(&hdr)?;
        if !payload.is_empty() {
            self.stream.write_all(payload)?;
        }
        self.stream.flush()?;
        Ok(())
    }

    fn parse_mysql_err(payload: &[u8]) -> CoreError {
        if payload.len() < 3 {
            return CoreError::ParseError("MySQL 返回错误包 / MySQL ERR packet".into());
        }
        let code = u16::from_le_bytes([payload[1], payload[2]]);
        let mut msg_start = 3usize;
        let mut sql_state = String::new();
        if payload.len() >= 9 && payload[3] == b'#' {
            sql_state = String::from_utf8_lossy(&payload[4..9]).into_owned();
            msg_start = 9;
        }
        let message = String::from_utf8_lossy(&payload[msg_start..]).into_owned();
        let summary = if sql_state.is_empty() {
            format!("MySQL [{code}]: {message}")
        } else {
            format!("MySQL [{code} {sql_state}]: {message}")
        };
        if matches!(code, 1044 | 1045 | 1142 | 1251) {
            CoreError::PermissionDenied(summary)
        } else {
            CoreError::ParseError(summary)
        }
    }

    fn complete_handshake(&mut self, cfg: &LiveDbConfig) -> CoreResult<()> {
        let (seq, packet) = self.read_packet()?;
        if packet.is_empty() {
            return Err(CoreError::ParseError(
                "MySQL 握手包为空 / Empty MySQL handshake packet".into(),
            ));
        }
        if packet[0] == 0xFF {
            return Err(Self::parse_mysql_err(&packet));
        }
        if packet[0] != 10 {
            return Err(CoreError::Unsupported(format!(
                "不支持的 MySQL 协议版本: {} (需要 10) / Unsupported MySQL protocol version",
                packet[0]
            )));
        }

        let mut pos = 1usize;
        let ver_end = packet[pos..]
            .iter()
            .position(|&b| b == 0)
            .map(|rel| pos + rel)
            .ok_or_else(|| CoreError::ParseError("MySQL 握手缺少服务端版本号".into()))?;
        self.server_version = String::from_utf8_lossy(&packet[pos..ver_end]).into_owned();
        pos = ver_end + 1;

        // 4 bytes connection_id + 8 bytes auth_plugin_data_part_1 + 1 byte filler
        if pos + 13 > packet.len() {
            return Err(CoreError::ParseError("MySQL 握手包截断".into()));
        }
        pos += 4;
        let mut scramble = Vec::with_capacity(21);
        scramble.extend_from_slice(&packet[pos..pos + 8]);
        pos += 8;
        pos += 1; // filler

        let mut server_caps = 0u32;
        if pos + 2 <= packet.len() {
            server_caps |= u32::from(u16::from_le_bytes([packet[pos], packet[pos + 1]]));
            pos += 2;
        }
        let mut auth_data_len = 0usize;
        if pos + 16 <= packet.len() {
            pos += 1; // charset
            pos += 2; // status flags
            let upper = u16::from_le_bytes([packet[pos], packet[pos + 1]]);
            server_caps |= u32::from(upper) << 16;
            pos += 2;
            auth_data_len = usize::from(packet[pos]);
            pos += 1;
            pos += 10; // reserved zeros
        }

        if (server_caps & CLIENT_SECURE_CONNECTION) != 0 && pos < packet.len() {
            let part2_len = auth_data_len.saturating_sub(8).max(13).min(packet.len() - pos);
            scramble.extend_from_slice(&packet[pos..pos + part2_len]);
            pos += part2_len;
        }
        while scramble.last() == Some(&0) {
            scramble.pop();
        }

        let mut plugin_name = "mysql_native_password".to_string();
        if (server_caps & CLIENT_PLUGIN_AUTH) != 0 && pos < packet.len() {
            let end = packet[pos..]
                .iter()
                .position(|&b| b == 0)
                .map(|rel| pos + rel)
                .unwrap_or(packet.len());
            let parsed = String::from_utf8_lossy(&packet[pos..end]).trim().to_string();
            if !parsed.is_empty() {
                plugin_name = parsed;
            }
        }

        let mut client_caps = CLIENT_LONG_PASSWORD
            | CLIENT_PROTOCOL_41
            | CLIENT_TRANSACTIONS
            | CLIENT_SECURE_CONNECTION;
        if !cfg.database.trim().is_empty() {
            client_caps |= CLIENT_CONNECT_WITH_DB;
        }
        if (server_caps & CLIENT_PLUGIN_AUTH) != 0 {
            client_caps |= CLIENT_PLUGIN_AUTH;
        }

        let auth_response = mysql_compute_auth_response(&plugin_name, &cfg.password, &scramble)?;

        let mut resp = Vec::with_capacity(128);
        resp.extend_from_slice(&client_caps.to_le_bytes());
        resp.extend_from_slice(&0x0100_0000_u32.to_le_bytes()); // max packet size 16 MiB
        resp.push(45); // utf8mb4_general_ci
        resp.extend_from_slice(&[0u8; 23]);
        resp.extend_from_slice(cfg.username.as_bytes());
        resp.push(0);
        resp.push(u8::try_from(auth_response.len()).unwrap_or(0));
        resp.extend_from_slice(&auth_response);
        if (client_caps & CLIENT_CONNECT_WITH_DB) != 0 {
            resp.extend_from_slice(cfg.database.trim().as_bytes());
            resp.push(0);
        }
        if (client_caps & CLIENT_PLUGIN_AUTH) != 0 {
            resp.extend_from_slice(plugin_name.as_bytes());
            resp.push(0);
        }

        self.write_packet(seq.wrapping_add(1), &resp)?;

        // Read authentication result (handle OK / ERR / AuthSwitchRequest / AuthMoreData)
        for _ in 0..4 {
            let (resp_seq, pkt) = self.read_packet()?;
            if pkt.is_empty() {
                return Err(CoreError::ParseError(
                    "MySQL 认证响应为空 / Empty MySQL auth response".into(),
                ));
            }
            match pkt[0] {
                0x00 => return Ok(()),
                0xFF => return Err(Self::parse_mysql_err(&pkt)),
                0xFE => {
                    // AuthSwitchRequest
                    let rest = &pkt[1..];
                    let nul = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
                    let new_plugin = String::from_utf8_lossy(&rest[..nul]).into_owned();
                    let mut new_scramble = if nul + 1 < rest.len() {
                        rest[nul + 1..].to_vec()
                    } else {
                        Vec::new()
                    };
                    while new_scramble.last() == Some(&0) {
                        new_scramble.pop();
                    }
                    let switched =
                        mysql_compute_auth_response(&new_plugin, &cfg.password, &new_scramble)?;
                    self.write_packet(resp_seq.wrapping_add(1), &switched)?;
                }
                0x01 => {
                    // AuthMoreData (caching_sha2_password)
                    if pkt.len() >= 2 && pkt[1] == 0x03 {
                        // Fast auth succeeded; next packet is OK
                        continue;
                    }
                    return Err(CoreError::PermissionDenied(
                        "MySQL caching_sha2_password 要求完整加密握手，请为只读账号启用 mysql_native_password 或已缓存凭据"
                            .into(),
                    ));
                }
                other => {
                    return Err(CoreError::ParseError(format!(
                        "MySQL 认证阶段收到未知包头: 0x{other:02X}"
                    )));
                }
            }
        }
        Err(CoreError::PermissionDenied(
            "MySQL 身份认证协商轮次超限 / Too many MySQL auth round-trips".into(),
        ))
    }

    fn query(&mut self, sql: &str, max_rows: usize) -> CoreResult<WireResultSet> {
        let mut req = Vec::with_capacity(1 + sql.len());
        req.push(0x03); // COM_QUERY
        req.extend_from_slice(sql.as_bytes());
        self.write_packet(0, &req)?;

        let (_, first_pkt) = self.read_packet()?;
        if first_pkt.is_empty() {
            return Err(CoreError::ParseError(
                "MySQL 查询响应为空 / Empty MySQL query response".into(),
            ));
        }
        if first_pkt[0] == 0xFF {
            return Err(Self::parse_mysql_err(&first_pkt));
        }
        if first_pkt[0] == 0x00 {
            return Ok(WireResultSet {
                columns: Vec::new(),
                rows: Vec::new(),
            });
        }

        let mut p = 0usize;
        let col_count = usize::try_from(read_mysql_lenenc_int(&first_pkt, &mut p)?)
            .map_err(|_| CoreError::ParseError("MySQL 列数量溢出".into()))?;
        if col_count > MAX_TABLE_COLS {
            return Err(CoreError::FileTooLarge(format!(
                "MySQL 查询结果列数 ({col_count}) 超过上限 {MAX_TABLE_COLS} 列"
            )));
        }

        let mut columns = Vec::with_capacity(col_count);
        for _ in 0..col_count {
            let (_, col_pkt) = self.read_packet()?;
            if col_pkt.first() == Some(&0xFF) {
                return Err(Self::parse_mysql_err(&col_pkt));
            }
            columns.push(parse_mysql_column_name(&col_pkt)?);
        }

        // Read intermediate EOF packet (0xFE with len < 9)
        let (_, eof_pkt) = self.read_packet()?;
        if eof_pkt.first() == Some(&0xFF) {
            return Err(Self::parse_mysql_err(&eof_pkt));
        }
        if !(eof_pkt.first() == Some(&0xFE) && eof_pkt.len() < 9) {
            return Err(CoreError::ParseError(
                "MySQL 列定义后缺少 EOF 标记 / Expected EOF packet after column definitions".into(),
            ));
        }

        let mut rows = Vec::new();
        let mut total_cells = 0usize;
        loop {
            let (_, row_pkt) = self.read_packet()?;
            if row_pkt.is_empty() {
                return Err(CoreError::ParseError("MySQL 结果行数据包为空".into()));
            }
            if row_pkt[0] == 0xFF {
                return Err(Self::parse_mysql_err(&row_pkt));
            }
            if row_pkt[0] == 0xFE && row_pkt.len() < 9 {
                break;
            }
            if rows.len() >= max_rows {
                continue;
            }
            total_cells = total_cells.saturating_add(col_count);
            if total_cells > MAX_TABLE_CELLS {
                return Err(CoreError::FileTooLarge(format!(
                    "数据库查询结果单元格总数超过上限 {MAX_TABLE_CELLS}"
                )));
            }
            let mut rp = 0usize;
            let mut row = Vec::with_capacity(col_count);
            for _ in 0..col_count {
                if rp >= row_pkt.len() {
                    return Err(CoreError::ParseError("MySQL 结果行字段截断".into()));
                }
                if row_pkt[rp] == 0xFB {
                    rp += 1;
                    row.push(None);
                } else {
                    let s = read_mysql_lenenc_string(&row_pkt, &mut rp)?;
                    row.push(Some(s));
                }
            }
            rows.push(row);
        }

        Ok(WireResultSet { columns, rows })
    }
}

fn mysql_compute_auth_response(
    plugin_name: &str,
    password: &str,
    scramble: &[u8],
) -> CoreResult<Vec<u8>> {
    if password.is_empty() {
        return Ok(Vec::new());
    }
    match plugin_name {
        "" | "mysql_native_password" => {
            let stage1 = Sha1::digest(password.as_bytes());
            let stage2 = Sha1::digest(stage1);
            let mut h = Sha1::new();
            h.update(scramble);
            h.update(stage2);
            let stage3 = h.finalize();
            let mut out = vec![0u8; 20];
            for i in 0..20 {
                out[i] = stage1[i] ^ stage3[i];
            }
            Ok(out)
        }
        "caching_sha2_password" => {
            let stage1 = Sha256::digest(password.as_bytes());
            let stage2 = Sha256::digest(stage1);
            let mut h = Sha256::new();
            h.update(stage2);
            h.update(scramble);
            let stage3 = h.finalize();
            let mut out = vec![0u8; 32];
            for i in 0..32 {
                out[i] = stage1[i] ^ stage3[i];
            }
            Ok(out)
        }
        other => Err(CoreError::Unsupported(format!(
            "暂不支持的 MySQL 认证插件: {other}（支持 mysql_native_password / caching_sha2_password）"
        ))),
    }
}

fn read_mysql_lenenc_int(buf: &[u8], pos: &mut usize) -> CoreResult<u64> {
    if *pos >= buf.len() {
        return Err(CoreError::ParseError("MySQL 变长整数截断".into()));
    }
    let first = buf[*pos];
    *pos += 1;
    match first {
        0x00..=0xFA => Ok(u64::from(first)),
        0xFC => {
            if *pos + 2 > buf.len() {
                return Err(CoreError::ParseError("MySQL 2 字节变长整数截断".into()));
            }
            let v = u16::from_le_bytes([buf[*pos], buf[*pos + 1]]);
            *pos += 2;
            Ok(u64::from(v))
        }
        0xFD => {
            if *pos + 3 > buf.len() {
                return Err(CoreError::ParseError("MySQL 3 字节变长整数截断".into()));
            }
            let v = u32::from_le_bytes([buf[*pos], buf[*pos + 1], buf[*pos + 2], 0]);
            *pos += 3;
            Ok(u64::from(v))
        }
        0xFE => {
            if *pos + 8 > buf.len() {
                return Err(CoreError::ParseError("MySQL 8 字节变长整数截断".into()));
            }
            let v = u64::from_le_bytes([
                buf[*pos],
                buf[*pos + 1],
                buf[*pos + 2],
                buf[*pos + 3],
                buf[*pos + 4],
                buf[*pos + 5],
                buf[*pos + 6],
                buf[*pos + 7],
            ]);
            *pos += 8;
            Ok(v)
        }
        _ => Err(CoreError::ParseError(format!(
            "无效的 MySQL 变长整数前缀: 0x{first:02X}"
        ))),
    }
}

fn read_mysql_lenenc_string(buf: &[u8], pos: &mut usize) -> CoreResult<String> {
    let len = usize::try_from(read_mysql_lenenc_int(buf, pos)?)
        .map_err(|_| CoreError::ParseError("MySQL 字符串长度溢出".into()))?;
    let end = pos
        .checked_add(len)
        .ok_or_else(|| CoreError::ParseError("MySQL 字符串偏移溢出".into()))?;
    if end > buf.len() {
        return Err(CoreError::ParseError("MySQL 字符串内容越界".into()));
    }
    let s = String::from_utf8_lossy(&buf[*pos..end]).into_owned();
    *pos = end;
    Ok(s)
}

fn parse_mysql_column_name(pkt: &[u8]) -> CoreResult<String> {
    let mut pos = 0usize;
    let _catalog = read_mysql_lenenc_string(pkt, &mut pos)?;
    let _schema = read_mysql_lenenc_string(pkt, &mut pos)?;
    let _table = read_mysql_lenenc_string(pkt, &mut pos)?;
    let _org_table = read_mysql_lenenc_string(pkt, &mut pos)?;
    let name = read_mysql_lenenc_string(pkt, &mut pos)?;
    let org_name = read_mysql_lenenc_string(pkt, &mut pos)?;
    Ok(if name.is_empty() { org_name } else { name })
}

// ---------------------------------------------------------------------------
// Unified Connection Abstraction & Metadata Introspection
// ---------------------------------------------------------------------------

enum LiveDbClient {
    Postgres(PostgresClient),
    Mysql(MysqlClient),
}

impl LiveDbClient {
    fn connect(cfg: &LiveDbConfig) -> CoreResult<Self> {
        cfg.validate()?;
        match cfg.kind {
            LiveDbKind::Postgres => Ok(Self::Postgres(PostgresClient::connect(cfg)?)),
            LiveDbKind::Mysql => Ok(Self::Mysql(MysqlClient::connect(cfg)?)),
        }
    }

    fn server_version(&self) -> &str {
        match self {
            Self::Postgres(c) => &c.server_version,
            Self::Mysql(c) => &c.server_version,
        }
    }

    fn query(&mut self, sql: &str, max_rows: usize) -> CoreResult<WireResultSet> {
        match self {
            Self::Postgres(c) => c.query(sql, max_rows),
            Self::Mysql(c) => c.query(sql, max_rows),
        }
    }
}

fn list_tables_on_client(
    client: &mut LiveDbClient,
    cfg: &LiveDbConfig,
) -> CoreResult<Vec<LiveDbTableInfo>> {
    let schema = cfg.effective_schema()?;
    let escaped_schema = escape_sql_literal(cfg.kind, &schema)?;

    let tables_sql = match cfg.kind {
        LiveDbKind::Postgres => format!(
            "SELECT t.table_schema, t.table_name, COALESCE(c.reltuples::bigint, 0) AS row_estimate \
             FROM information_schema.tables t \
             LEFT JOIN pg_catalog.pg_namespace n ON n.nspname = t.table_schema \
             LEFT JOIN pg_catalog.pg_class c ON c.relnamespace = n.oid AND c.relname = t.table_name \
             WHERE t.table_schema = '{escaped_schema}' AND t.table_type IN ('BASE TABLE', 'VIEW') \
             ORDER BY t.table_name"
        ),
        LiveDbKind::Mysql => format!(
            "SELECT TABLE_SCHEMA, TABLE_NAME, COALESCE(TABLE_ROWS, 0) AS row_estimate \
             FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA = '{escaped_schema}' AND TABLE_TYPE IN ('BASE TABLE', 'VIEW') \
             ORDER BY TABLE_NAME"
        ),
    };

    let tbl_rs = client.query(&tables_sql, MAX_LIVE_DB_TABLES)?;

    let cols_sql = match cfg.kind {
        LiveDbKind::Postgres => format!(
            "SELECT c.table_name, c.column_name, c.data_type, c.is_nullable, c.column_default, c.ordinal_position, \
                    CASE WHEN tc.constraint_type = 'PRIMARY KEY' THEN 'YES' ELSE 'NO' END AS is_pk \
             FROM information_schema.columns c \
             LEFT JOIN information_schema.key_column_usage kcu \
               ON kcu.table_schema = c.table_schema AND kcu.table_name = c.table_name AND kcu.column_name = c.column_name \
             LEFT JOIN information_schema.table_constraints tc \
               ON tc.constraint_schema = kcu.constraint_schema AND tc.constraint_name = kcu.constraint_name AND tc.constraint_type = 'PRIMARY KEY' \
             WHERE c.table_schema = '{escaped_schema}' \
             ORDER BY c.table_name, c.ordinal_position"
        ),
        LiveDbKind::Mysql => format!(
            "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, ORDINAL_POSITION, COLUMN_KEY \
             FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = '{escaped_schema}' \
             ORDER BY TABLE_NAME, ORDINAL_POSITION"
        ),
    };

    let col_rs = client.query(&cols_sql, MAX_LIVE_DB_ROWS)?;
    let mut cols_by_table: HashMap<String, Vec<LiveDbColumnInfo>> = HashMap::new();
    let mut seen_col_per_table: HashSet<(String, String)> = HashSet::new();

    for row in col_rs.rows {
        let Some(tbl_name) = row.first().and_then(|v| v.as_deref()) else {
            continue;
        };
        let Some(col_name) = row.get(1).and_then(|v| v.as_deref()) else {
            continue;
        };
        let dedup_key = (
            tbl_name.to_ascii_lowercase(),
            col_name.to_ascii_lowercase(),
        );
        if !seen_col_per_table.insert(dedup_key) {
            continue;
        }
        let data_type = row
            .get(2)
            .and_then(|v| v.as_deref())
            .unwrap_or("text")
            .to_string();
        let nullable = row
            .get(3)
            .and_then(|v| v.as_deref())
            .is_none_or(|s| s.eq_ignore_ascii_case("YES") || s == "1" || s.eq_ignore_ascii_case("true"));
        let default_value = row
            .get(4)
            .and_then(|v| v.as_deref())
            .filter(|s| !s.is_empty())
            .map(String::from);
        let ordinal_position = row
            .get(5)
            .and_then(|v| v.as_deref())
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        let is_primary_key = row
            .get(6)
            .and_then(|v| v.as_deref())
            .is_some_and(|s| {
                s.eq_ignore_ascii_case("YES")
                    || s.eq_ignore_ascii_case("PRI")
                    || s == "1"
                    || s.eq_ignore_ascii_case("true")
            });

        cols_by_table
            .entry(tbl_name.to_ascii_lowercase())
            .or_default()
            .push(LiveDbColumnInfo {
                name: col_name.to_string(),
                data_type,
                nullable,
                default_value,
                is_primary_key,
                ordinal_position,
            });
    }

    let mut tables = Vec::with_capacity(tbl_rs.rows.len());
    for row in tbl_rs.rows {
        let tbl_schema = row
            .first()
            .and_then(|v| v.as_deref())
            .unwrap_or(&schema)
            .to_string();
        let Some(tbl_name) = row.get(1).and_then(|v| v.as_deref()) else {
            continue;
        };
        let row_estimate = row
            .get(2)
            .and_then(|v| v.as_deref())
            .and_then(|s| s.parse::<i64>().ok())
            .map(|n| u64::try_from(n.max(0)).unwrap_or(0))
            .unwrap_or(0);
        let mut columns = cols_by_table
            .remove(&tbl_name.to_ascii_lowercase())
            .unwrap_or_default();
        columns.sort_by_key(|c| c.ordinal_position);
        tables.push(LiveDbTableInfo {
            schema: tbl_schema,
            name: tbl_name.to_string(),
            row_estimate,
            columns,
        });
    }
    Ok(tables)
}

// ---------------------------------------------------------------------------
// Schema DDL Synthesis, Diff & Bidirectional Migration SQL
// ---------------------------------------------------------------------------

fn format_column_def(kind: LiveDbKind, col: &LiveDbColumnInfo) -> String {
    let mut parts = vec![quote_sql_ident(kind, &col.name), col.data_type.clone()];
    if !col.nullable {
        parts.push("NOT NULL".to_string());
    }
    if let Some(def) = &col.default_value {
        if !def.trim().is_empty() {
            parts.push(format!("DEFAULT {}", def.trim()));
        }
    }
    parts.join(" ")
}

fn synthesize_create_table_ddl(kind: LiveDbKind, tbl: &LiveDbTableInfo) -> String {
    let tbl_ident = quote_sql_ident(kind, &tbl.name);
    let mut lines: Vec<String> = tbl
        .columns
        .iter()
        .map(|c| format!("  {}", format_column_def(kind, c)))
        .collect();
    let pk_cols: Vec<String> = tbl
        .columns
        .iter()
        .filter(|c| c.is_primary_key)
        .map(|c| quote_sql_ident(kind, &c.name))
        .collect();
    if !pk_cols.is_empty() {
        lines.push(format!("  PRIMARY KEY ({})", pk_cols.join(", ")));
    }
    format!("CREATE TABLE {tbl_ident} (\n{}\n);", lines.join(",\n"))
}

fn normalized_col_signature(col: &LiveDbColumnInfo) -> (String, bool, String, bool) {
    let norm_type = col
        .data_type
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let norm_default = col
        .default_value
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    (norm_type, col.nullable, norm_default, col.is_primary_key)
}

fn generate_live_migration_sql(
    target_kind: LiveDbKind,
    items: &[LiveDbSchemaDiffItem],
    left_map: &BTreeMap<String, &LiveDbTableInfo>,
    right_map: &BTreeMap<String, &LiveDbTableInfo>,
    left_to_right: bool,
) -> String {
    let direction = if left_to_right {
        "Left -> Right"
    } else {
        "Right -> Left"
    };
    let added_kind = if left_to_right {
        LiveDbSchemaDiffKind::RightOnly
    } else {
        LiveDbSchemaDiffKind::LeftOnly
    };
    let removed_kind = if left_to_right {
        LiveDbSchemaDiffKind::LeftOnly
    } else {
        LiveDbSchemaDiffKind::RightOnly
    };

    let mut lines: Vec<String> = Vec::new();
    let mut has_changes = false;

    // 1. Newly added tables
    for item in items.iter().filter(|it| it.status == added_kind) {
        let key = item.name.to_ascii_lowercase();
        let target_tbl = if left_to_right {
            right_map.get(&key).copied()
        } else {
            left_map.get(&key).copied()
        };
        if let Some(tbl) = target_tbl {
            has_changes = true;
            lines.push(synthesize_create_table_ddl(target_kind, tbl));
        }
    }

    // 2. Modified tables (ADD COLUMN / commented DROP COLUMN / commented ALTER/MODIFY COLUMN)
    for item in items
        .iter()
        .filter(|it| it.status == LiveDbSchemaDiffKind::Modified)
    {
        let key = item.name.to_ascii_lowercase();
        let (src_tbl, dst_tbl) = if left_to_right {
            (left_map.get(&key).copied(), right_map.get(&key).copied())
        } else {
            (right_map.get(&key).copied(), left_map.get(&key).copied())
        };
        let (Some(src), Some(dst)) = (src_tbl, dst_tbl) else {
            continue;
        };
        let src_cols: HashMap<String, &LiveDbColumnInfo> = src
            .columns
            .iter()
            .map(|c| (c.name.to_ascii_lowercase(), c))
            .collect();
        let dst_cols: HashMap<String, &LiveDbColumnInfo> = dst
            .columns
            .iter()
            .map(|c| (c.name.to_ascii_lowercase(), c))
            .collect();
        let tbl_ident = quote_sql_ident(target_kind, &item.name);

        for col in &dst.columns {
            let ck = col.name.to_ascii_lowercase();
            match src_cols.get(&ck) {
                None => {
                    has_changes = true;
                    lines.push(format!(
                        "ALTER TABLE {tbl_ident} ADD COLUMN {};",
                        format_column_def(target_kind, col)
                    ));
                }
                Some(prev) => {
                    if normalized_col_signature(prev) != normalized_col_signature(col) {
                        has_changes = true;
                        match target_kind {
                            LiveDbKind::Postgres => {
                                lines.push(format!(
                                    "-- ALTER TABLE {tbl_ident} ALTER COLUMN {} TYPE {}; -- Review nullability/default changes",
                                    quote_sql_ident(target_kind, &col.name),
                                    col.data_type
                                ));
                            }
                            LiveDbKind::Mysql => {
                                lines.push(format!(
                                    "-- ALTER TABLE {tbl_ident} MODIFY COLUMN {}; -- Review before executing",
                                    format_column_def(target_kind, col)
                                ));
                            }
                        }
                    }
                }
            }
        }
        for col in &src.columns {
            let ck = col.name.to_ascii_lowercase();
            if !dst_cols.contains_key(&ck) {
                has_changes = true;
                lines.push(format!(
                    "-- ALTER TABLE {tbl_ident} DROP COLUMN {}; -- Commented for safety; review before executing",
                    quote_sql_ident(target_kind, &col.name)
                ));
            }
        }
    }

    // 3. Removed tables (commented DROP TABLE for safety)
    for item in items.iter().filter(|it| it.status == removed_kind) {
        has_changes = true;
        lines.push(format!(
            "-- DROP TABLE IF EXISTS {}; -- Commented for safety; review before executing",
            quote_sql_ident(target_kind, &item.name)
        ));
    }

    let mut out = format!(
        "-- {} Schema Migration ({direction})\n",
        target_kind.display_name()
    );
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

/// Pure comparison helper operating on two already-fetched table metadata snapshots.
pub fn diff_live_db_table_infos(
    left_label: &str,
    right_label: &str,
    left_kind: LiveDbKind,
    right_kind: LiveDbKind,
    left_tables: &[LiveDbTableInfo],
    right_tables: &[LiveDbTableInfo],
) -> LiveDbSchemaDiffResult {
    let left_map: BTreeMap<String, &LiveDbTableInfo> = left_tables
        .iter()
        .map(|t| (t.name.to_ascii_lowercase(), t))
        .collect();
    let right_map: BTreeMap<String, &LiveDbTableInfo> = right_tables
        .iter()
        .map(|t| (t.name.to_ascii_lowercase(), t))
        .collect();

    let mut all_keys: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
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
                let l_cols: HashMap<String, &LiveDbColumnInfo> = l
                    .columns
                    .iter()
                    .map(|c| (c.name.to_ascii_lowercase(), c))
                    .collect();
                let r_cols: HashMap<String, &LiveDbColumnInfo> = r
                    .columns
                    .iter()
                    .map(|c| (c.name.to_ascii_lowercase(), c))
                    .collect();

                let mut added_columns = Vec::new();
                let mut modified_columns = Vec::new();
                for rc in &r.columns {
                    let ck = rc.name.to_ascii_lowercase();
                    match l_cols.get(&ck) {
                        None => added_columns.push(rc.name.clone()),
                        Some(lc) => {
                            if normalized_col_signature(lc) != normalized_col_signature(rc) {
                                modified_columns.push(rc.name.clone());
                            }
                        }
                    }
                }
                let removed_columns: Vec<String> = l
                    .columns
                    .iter()
                    .filter(|lc| !r_cols.contains_key(&lc.name.to_ascii_lowercase()))
                    .map(|lc| lc.name.clone())
                    .collect();

                let left_ddl = Some(synthesize_create_table_ddl(left_kind, l));
                let right_ddl = Some(synthesize_create_table_ddl(right_kind, r));
                let status = if added_columns.is_empty()
                    && removed_columns.is_empty()
                    && modified_columns.is_empty()
                {
                    equal_count += 1;
                    LiveDbSchemaDiffKind::Equal
                } else {
                    modified_count += 1;
                    LiveDbSchemaDiffKind::Modified
                };

                items.push(LiveDbSchemaDiffItem {
                    schema: l.schema.clone(),
                    name: l.name.clone(),
                    status,
                    left_ddl,
                    right_ddl,
                    added_columns,
                    removed_columns,
                    modified_columns,
                });
            }
            (Some(l), None) => {
                left_only_count += 1;
                items.push(LiveDbSchemaDiffItem {
                    schema: l.schema.clone(),
                    name: l.name.clone(),
                    status: LiveDbSchemaDiffKind::LeftOnly,
                    left_ddl: Some(synthesize_create_table_ddl(left_kind, l)),
                    right_ddl: None,
                    added_columns: Vec::new(),
                    removed_columns: Vec::new(),
                    modified_columns: Vec::new(),
                });
            }
            (None, Some(r)) => {
                right_only_count += 1;
                items.push(LiveDbSchemaDiffItem {
                    schema: r.schema.clone(),
                    name: r.name.clone(),
                    status: LiveDbSchemaDiffKind::RightOnly,
                    left_ddl: None,
                    right_ddl: Some(synthesize_create_table_ddl(right_kind, r)),
                    added_columns: Vec::new(),
                    removed_columns: Vec::new(),
                    modified_columns: Vec::new(),
                });
            }
            (None, None) => {}
        }
    }

    let migration_sql_lr =
        generate_live_migration_sql(right_kind, &items, &left_map, &right_map, true);
    let migration_sql_rl =
        generate_live_migration_sql(left_kind, &items, &left_map, &right_map, false);

    LiveDbSchemaDiffResult {
        left_label: left_label.to_string(),
        right_label: right_label.to_string(),
        left_kind,
        right_kind,
        equal_count,
        modified_count,
        left_only_count,
        right_only_count,
        items,
        migration_sql_lr,
        migration_sql_rl,
    }
}

// ---------------------------------------------------------------------------
// Public Entry Points
// ---------------------------------------------------------------------------

/// Verifies TCP connectivity, authentication, server version, and read-only schema visibility for a
/// live PostgreSQL or MySQL database endpoint.
pub fn test_live_db_connection(cfg: &LiveDbConfig) -> CoreResult<LiveDbConnectionStatus> {
    let start = Instant::now();
    let schema = cfg.effective_schema()?;
    let mut client = LiveDbClient::connect(cfg)?;
    let escaped_schema = escape_sql_literal(cfg.kind, &schema)?;
    let count_sql = match cfg.kind {
        LiveDbKind::Postgres => format!(
            "SELECT COUNT(*) FROM information_schema.tables \
             WHERE table_schema = '{escaped_schema}' AND table_type IN ('BASE TABLE', 'VIEW')"
        ),
        LiveDbKind::Mysql => format!(
            "SELECT COUNT(*) FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA = '{escaped_schema}' AND TABLE_TYPE IN ('BASE TABLE', 'VIEW')"
        ),
    };
    let rs = client.query(&count_sql, 1)?;
    let table_count = rs
        .rows
        .first()
        .and_then(|r| r.first())
        .and_then(|c| c.as_deref())
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let version = if client.server_version().is_empty() {
        let ver_rs = client.query("SELECT VERSION()", 1).ok();
        ver_rs
            .and_then(|r| r.rows.into_iter().next())
            .and_then(|r| r.into_iter().next())
            .flatten()
            .unwrap_or_else(|| cfg.kind.display_name().to_string())
    } else {
        client.server_version().to_string()
    };

    Ok(LiveDbConnectionStatus {
        connected: true,
        kind: cfg.kind,
        server_version: version,
        database: cfg.database.trim().to_string(),
        schema,
        latency_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
        table_count,
    })
}

/// Lists all tables, views, row estimates, and column schemas in the configured PostgreSQL or
/// MySQL database schema.
pub fn list_live_db_tables(cfg: &LiveDbConfig) -> CoreResult<Vec<LiveDbTableInfo>> {
    let mut client = LiveDbClient::connect(cfg)?;
    list_tables_on_client(&mut client, cfg)
}

/// Loads up to `cfg.max_rows` (default `10_000`, hard-capped at `50_000`) rows from a single table
/// in a read-only `SELECT * FROM <escaped_table> LIMIT <cap>` query.
pub fn load_live_db_table(cfg: &LiveDbConfig, table_name: &str) -> CoreResult<LoadedTable> {
    let default_schema = cfg.effective_schema()?;
    let (schema, table) = parse_qualified_table_ref(&default_schema, table_name)?;
    let limit = cfg.effective_max_rows();
    let sql = format!(
        "SELECT * FROM {}.{} LIMIT {limit}",
        quote_sql_ident(cfg.kind, &schema),
        quote_sql_ident(cfg.kind, &table),
    );

    let mut client = LiveDbClient::connect(cfg)?;
    let rs = client.query(&sql, limit)?;
    let rows: Vec<Vec<String>> = rs
        .rows
        .into_iter()
        .map(|row| row.into_iter().map(|cell| cell.unwrap_or_default()).collect())
        .collect();

    Ok(LoadedTable {
        headers: rs.columns,
        rows,
        sheets: vec![table.clone()],
        active_sheet: Some(table),
    })
}

/// Compares all table schemas between two live PostgreSQL and/or MySQL databases and generates
/// reviewable bidirectional migration SQL scripts.
pub fn compare_live_db_schemas(
    left_cfg: &LiveDbConfig,
    right_cfg: &LiveDbConfig,
) -> CoreResult<LiveDbSchemaDiffResult> {
    let (left_res, right_res) = rayon::join(
        || list_live_db_tables(left_cfg),
        || list_live_db_tables(right_cfg),
    );
    let left_tables = left_res?;
    let right_tables = right_res?;

    Ok(diff_live_db_table_infos(
        &left_cfg.display_label(),
        &right_cfg.display_label(),
        left_cfg.kind,
        right_cfg.kind,
        &left_tables,
        &right_tables,
    ))
}

/// Compares data rows of two live database tables (supporting PostgreSQL↔PostgreSQL, MySQL↔MySQL,
/// and cross-engine PostgreSQL↔MySQL comparisons) using full [`TableCompareOptions`].
pub fn compare_live_db_tables(
    left_cfg: &LiveDbConfig,
    right_cfg: &LiveDbConfig,
    left_table: &str,
    right_table: &str,
    options: &TableCompareOptions,
) -> CoreResult<TableCompareResult> {
    let (left_res, right_res) = rayon::join(
        || load_live_db_table(left_cfg, left_table),
        || load_live_db_table(right_cfg, right_table),
    );
    Ok(compare_tables(&left_res?, &right_res?, options))
}

// ---------------------------------------------------------------------------
// In-Process Mock Wire Protocol Servers & End-to-End Integration Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TableRowStatus;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;

    #[derive(Clone, Copy)]
    enum MockPgAuthMode {
        Trust,
        Cleartext,
        Md5([u8; 4]),
        ScramSha256,
    }

    type QueryHandler = Arc<dyn Fn(&str) -> Result<(Vec<String>, Vec<Vec<Option<String>>>), String> + Send + Sync>;

    fn write_pg_backend_msg(stream: &mut TcpStream, tag: u8, payload: &[u8]) {
        let len = (4 + payload.len()) as i32;
        stream.write_all(&[tag]).unwrap();
        stream.write_all(&len.to_be_bytes()).unwrap();
        stream.write_all(payload).unwrap();
        stream.flush().unwrap();
    }

    fn read_pg_frontend_msg(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
        let mut hdr = [0u8; 5];
        if stream.read_exact(&mut hdr).is_err() {
            return None;
        }
        let tag = hdr[0];
        let len = u32::from_be_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
        let mut payload = vec![0u8; len - 4];
        if !payload.is_empty() && stream.read_exact(&mut payload).is_err() {
            return None;
        }
        Some((tag, payload))
    }

    fn spawn_mock_pg_server(
        auth_mode: MockPgAuthMode,
        expected_user: &'static str,
        expected_pass: &'static str,
        expected_connections: usize,
        handler: QueryHandler,
    ) -> (u16, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let observed_sql = Arc::new(Mutex::new(Vec::new()));
        let sql_log = Arc::clone(&observed_sql);

        let handle = thread::spawn(move || {
            for _ in 0..expected_connections {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

                // Read StartupMessage
                let mut len_buf = [0u8; 4];
                stream.read_exact(&mut len_buf).unwrap();
                let startup_len = u32::from_be_bytes(len_buf) as usize;
                let mut startup_body = vec![0u8; startup_len - 4];
                stream.read_exact(&mut startup_body).unwrap();
                assert_eq!(&startup_body[..4], &0x0003_0000_i32.to_be_bytes());

                // Authenticate
                let authed = match auth_mode {
                    MockPgAuthMode::Trust => true,
                    MockPgAuthMode::Cleartext => {
                        write_pg_backend_msg(&mut stream, b'R', &3i32.to_be_bytes());
                        let (tag, pw) = read_pg_frontend_msg(&mut stream).unwrap();
                        assert_eq!(tag, b'p');
                        let got = std::str::from_utf8(&pw[..pw.len() - 1]).unwrap();
                        got == expected_pass
                    }
                    MockPgAuthMode::Md5(salt) => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&5i32.to_be_bytes());
                        p.extend_from_slice(&salt);
                        write_pg_backend_msg(&mut stream, b'R', &p);
                        let (tag, pw) = read_pg_frontend_msg(&mut stream).unwrap();
                        assert_eq!(tag, b'p');
                        let got = std::str::from_utf8(&pw[..pw.len() - 1]).unwrap();
                        got == pg_md5_password(expected_user, expected_pass, salt)
                    }
                    MockPgAuthMode::ScramSha256 => {
                        let mut init = Vec::new();
                        init.extend_from_slice(&10i32.to_be_bytes());
                        init.extend_from_slice(b"SCRAM-SHA-256\0\0");
                        write_pg_backend_msg(&mut stream, b'R', &init);

                        let (tag, resp) = read_pg_frontend_msg(&mut stream).unwrap();
                        assert_eq!(tag, b'p');
                        let nul = resp.iter().position(|&b| b == 0).unwrap();
                        assert_eq!(&resp[..nul], b"SCRAM-SHA-256");
                        let msg_len = i32::from_be_bytes([
                            resp[nul + 1],
                            resp[nul + 2],
                            resp[nul + 3],
                            resp[nul + 4],
                        ]) as usize;
                        let client_first =
                            std::str::from_utf8(&resp[nul + 5..nul + 5 + msg_len]).unwrap();
                        let client_first_bare = client_first.strip_prefix("n,,").unwrap();
                        let client_nonce = client_first_bare.split("r=").nth(1).unwrap();
                        let server_nonce = format!("{client_nonce}srvNonce99");
                        let salt = b"pg_test_salt_16b";
                        let iterations = 4096u32;
                        let server_first = format!(
                            "r={server_nonce},s={},i={iterations}",
                            BASE64_STANDARD.encode(salt)
                        );

                        let mut cont = Vec::new();
                        cont.extend_from_slice(&11i32.to_be_bytes());
                        cont.extend_from_slice(server_first.as_bytes());
                        write_pg_backend_msg(&mut stream, b'R', &cont);

                        let (tag, final_resp) = read_pg_frontend_msg(&mut stream).unwrap();
                        assert_eq!(tag, b'p');
                        let client_final = std::str::from_utf8(&final_resp).unwrap();
                        let (expected_client_final, server_sig) = compute_scram_sha256_client_final(
                            expected_pass,
                            client_first_bare,
                            &server_first,
                            &server_nonce,
                            salt,
                            iterations,
                        )
                        .unwrap();

                        if client_final == expected_client_final {
                            let mut fin = Vec::new();
                            fin.extend_from_slice(&12i32.to_be_bytes());
                            fin.extend_from_slice(
                                format!("v={}", BASE64_STANDARD.encode(server_sig)).as_bytes(),
                            );
                            write_pg_backend_msg(&mut stream, b'R', &fin);
                            true
                        } else {
                            false
                        }
                    }
                };

                if !authed {
                    let mut err = Vec::new();
                    err.extend_from_slice(b"SERROR\0C28P01\0Mpassword authentication failed\0\0");
                    write_pg_backend_msg(&mut stream, b'E', &err);
                    continue;
                }

                // AuthenticationOk + ParameterStatus(server_version) + ReadyForQuery
                write_pg_backend_msg(&mut stream, b'R', &0i32.to_be_bytes());
                write_pg_backend_msg(&mut stream, b'S', b"server_version\x0016.4 (MockPG)\0");
                write_pg_backend_msg(&mut stream, b'Z', b"I");

                while let Some((tag, payload)) = read_pg_frontend_msg(&mut stream) {
                    if tag == b'X' {
                        break;
                    }
                    if tag == b'Q' {
                        let sql = std::str::from_utf8(&payload[..payload.len().saturating_sub(1)])
                            .unwrap()
                            .to_string();
                        sql_log.lock().unwrap().push(sql.clone());
                        match handler(&sql) {
                            Ok((cols, rows)) => {
                                // RowDescription
                                let mut td = Vec::new();
                                td.extend_from_slice(&(cols.len() as u16).to_be_bytes());
                                for c in &cols {
                                    td.extend_from_slice(c.as_bytes());
                                    td.push(0);
                                    td.extend_from_slice(&[0u8; 18]);
                                }
                                write_pg_backend_msg(&mut stream, b'T', &td);

                                // DataRows
                                for row in &rows {
                                    let mut dr = Vec::new();
                                    dr.extend_from_slice(&(row.len() as u16).to_be_bytes());
                                    for cell in row {
                                        match cell {
                                            None => dr.extend_from_slice(&(-1i32).to_be_bytes()),
                                            Some(s) => {
                                                dr.extend_from_slice(
                                                    &(s.len() as i32).to_be_bytes(),
                                                );
                                                dr.extend_from_slice(s.as_bytes());
                                            }
                                        }
                                    }
                                    write_pg_backend_msg(&mut stream, b'D', &dr);
                                }
                                write_pg_backend_msg(
                                    &mut stream,
                                    b'C',
                                    format!("SELECT {}\0", rows.len()).as_bytes(),
                                );
                                write_pg_backend_msg(&mut stream, b'Z', b"I");
                            }
                            Err(msg) => {
                                let mut err = Vec::new();
                                err.extend_from_slice(
                                    format!("SERROR\0C42P01\0M{msg}\0\0").as_bytes(),
                                );
                                write_pg_backend_msg(&mut stream, b'E', &err);
                                write_pg_backend_msg(&mut stream, b'Z', b"I");
                            }
                        }
                    }
                }
            }
        });

        (port, observed_sql, handle)
    }

    fn write_mysql_pkt(stream: &mut TcpStream, seq: u8, payload: &[u8]) {
        let len = payload.len() as u32;
        let hdr = [
            (len & 0xFF) as u8,
            ((len >> 8) & 0xFF) as u8,
            ((len >> 16) & 0xFF) as u8,
            seq,
        ];
        stream.write_all(&hdr).unwrap();
        stream.write_all(payload).unwrap();
        stream.flush().unwrap();
    }

    fn read_mysql_pkt(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
        let mut hdr = [0u8; 4];
        if stream.read_exact(&mut hdr).is_err() {
            return None;
        }
        let len = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], 0]) as usize;
        let mut payload = vec![0u8; len];
        if len > 0 && stream.read_exact(&mut payload).is_err() {
            return None;
        }
        Some((hdr[3], payload))
    }

    fn push_mysql_lenenc_str(buf: &mut Vec<u8>, s: &str) {
        let b = s.as_bytes();
        if b.len() < 0xFB {
            buf.push(b.len() as u8);
        } else {
            buf.push(0xFC);
            buf.extend_from_slice(&(b.len() as u16).to_le_bytes());
        }
        buf.extend_from_slice(b);
    }

    fn spawn_mock_mysql_server(
        expected_pass: &'static str,
        expected_connections: usize,
        handler: QueryHandler,
    ) -> (u16, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let observed_sql = Arc::new(Mutex::new(Vec::new()));
        let sql_log = Arc::clone(&observed_sql);

        let handle = thread::spawn(move || {
            for _ in 0..expected_connections {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

                // Send HandshakeV10
                let scramble: [u8; 20] = *b"1234567890abcdefghij";
                let caps: u32 = CLIENT_LONG_PASSWORD
                    | CLIENT_PROTOCOL_41
                    | CLIENT_TRANSACTIONS
                    | CLIENT_SECURE_CONNECTION
                    | CLIENT_CONNECT_WITH_DB
                    | CLIENT_PLUGIN_AUTH;
                let mut hs = Vec::new();
                hs.push(10); // protocol 10
                hs.extend_from_slice(b"8.0.39-MockMySQL\0");
                hs.extend_from_slice(&42u32.to_le_bytes()); // conn_id
                hs.extend_from_slice(&scramble[..8]);
                hs.push(0); // filler
                hs.extend_from_slice(&(caps as u16).to_le_bytes());
                hs.push(45); // utf8mb4
                hs.extend_from_slice(&0x0002u16.to_le_bytes()); // status
                hs.extend_from_slice(&((caps >> 16) as u16).to_le_bytes());
                hs.push(21); // auth_plugin_data_len (20 + NUL)
                hs.extend_from_slice(&[0u8; 10]); // reserved
                hs.extend_from_slice(&scramble[8..20]);
                hs.push(0); // NUL terminator for scramble part2
                hs.extend_from_slice(b"mysql_native_password\0");
                write_mysql_pkt(&mut stream, 0, &hs);

                // Read HandshakeResponse41
                let (seq, resp) = read_mysql_pkt(&mut stream).unwrap();
                // Skip 4 caps + 4 max_pkt + 1 charset + 23 reserved = 32 bytes
                let mut p = 32usize;
                let user_nul = resp[p..].iter().position(|&b| b == 0).unwrap();
                p += user_nul + 1;
                let auth_len = usize::from(resp[p]);
                p += 1;
                let got_auth = &resp[p..p + auth_len];
                let expected_auth =
                    mysql_compute_auth_response("mysql_native_password", expected_pass, &scramble)
                        .unwrap();

                if got_auth != expected_auth.as_slice() {
                    let mut err = vec![0xFF];
                    err.extend_from_slice(&1045u16.to_le_bytes());
                    err.extend_from_slice(b"#28000Access denied for user");
                    write_mysql_pkt(&mut stream, seq.wrapping_add(1), &err);
                    continue;
                }
                // OK packet
                write_mysql_pkt(
                    &mut stream,
                    seq.wrapping_add(1),
                    &[0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00],
                );

                // Serve COM_QUERY packets
                while let Some((cmd_seq, pkt)) = read_mysql_pkt(&mut stream) {
                    if pkt.is_empty() || pkt[0] == 0x01 {
                        break; // COM_QUIT
                    }
                    if pkt[0] == 0x03 {
                        let sql = String::from_utf8_lossy(&pkt[1..]).into_owned();
                        sql_log.lock().unwrap().push(sql.clone());
                        let mut s = cmd_seq.wrapping_add(1);
                        match handler(&sql) {
                            Ok((cols, rows)) => {
                                write_mysql_pkt(&mut stream, s, &[cols.len() as u8]);
                                s = s.wrapping_add(1);
                                for col in &cols {
                                    let mut cp = Vec::new();
                                    push_mysql_lenenc_str(&mut cp, "def");
                                    push_mysql_lenenc_str(&mut cp, "appdb");
                                    push_mysql_lenenc_str(&mut cp, "tbl");
                                    push_mysql_lenenc_str(&mut cp, "tbl");
                                    push_mysql_lenenc_str(&mut cp, col);
                                    push_mysql_lenenc_str(&mut cp, col);
                                    cp.push(0x0C);
                                    cp.extend_from_slice(&[0u8; 12]);
                                    write_mysql_pkt(&mut stream, s, &cp);
                                    s = s.wrapping_add(1);
                                }
                                // EOF after columns
                                write_mysql_pkt(&mut stream, s, &[0xFE, 0, 0, 2, 0]);
                                s = s.wrapping_add(1);

                                for row in &rows {
                                    let mut rp = Vec::new();
                                    for cell in row {
                                        match cell {
                                            None => rp.push(0xFB),
                                            Some(val) => push_mysql_lenenc_str(&mut rp, val),
                                        }
                                    }
                                    write_mysql_pkt(&mut stream, s, &rp);
                                    s = s.wrapping_add(1);
                                }
                                // EOF after rows
                                write_mysql_pkt(&mut stream, s, &[0xFE, 0, 0, 2, 0]);
                            }
                            Err(msg) => {
                                let mut err = vec![0xFF];
                                err.extend_from_slice(&1146u16.to_le_bytes());
                                err.extend_from_slice(format!("#42S02{msg}").as_bytes());
                                write_mysql_pkt(&mut stream, s, &err);
                            }
                        }
                    }
                }
            }
        });

        (port, observed_sql, handle)
    }

    fn make_pg_cfg(port: u16, password: &str) -> LiveDbConfig {
        LiveDbConfig {
            kind: LiveDbKind::Postgres,
            host: "127.0.0.1".into(),
            port,
            database: "analytics".into(),
            username: "readonly_user".into(),
            password: password.into(),
            schema: Some("public".into()),
            timeout_secs: Some(5),
            max_rows: Some(100),
        }
    }

    fn make_mysql_cfg(port: u16, password: &str) -> LiveDbConfig {
        LiveDbConfig {
            kind: LiveDbKind::Mysql,
            host: "127.0.0.1".into(),
            port,
            database: "analytics".into(),
            username: "readonly_user".into(),
            password: password.into(),
            schema: None,
            timeout_secs: Some(5),
            max_rows: Some(100),
        }
    }

    #[test]
    fn sql_identifier_validator_blocks_injection() {
        assert_eq!(validate_sql_identifier("users").unwrap(), "users");
        assert_eq!(validate_sql_identifier("_order_2026$").unwrap(), "_order_2026$");
        assert!(validate_sql_identifier("").is_err());
        assert!(validate_sql_identifier("1leading_digit").is_err());
        assert!(validate_sql_identifier("users; DROP TABLE users;--").is_err());
        assert!(validate_sql_identifier("users\" OR 1=1").is_err());
        assert!(validate_sql_identifier("users` UNION SELECT 1").is_err());
        assert!(validate_sql_identifier("a b").is_err());
        assert!(validate_sql_identifier("a.b").is_err());

        // Qualified ref allows single schema.table and rejects nested dots / injection
        assert_eq!(
            parse_qualified_table_ref("public", "orders").unwrap(),
            ("public".to_string(), "orders".to_string())
        );
        assert_eq!(
            parse_qualified_table_ref("public", "sales.orders").unwrap(),
            ("sales".to_string(), "orders".to_string())
        );
        assert!(parse_qualified_table_ref("public", "a.b.c").is_err());
        assert!(parse_qualified_table_ref("public", "orders; DELETE FROM orders").is_err());

        // LiveDbConfig Debug must redact password
        let cfg = make_pg_cfg(5432, "super_secret_pw");
        let dbg_str = format!("{cfg:?}");
        assert!(!dbg_str.contains("super_secret_pw"));
        assert!(dbg_str.contains("***"));
    }

    #[test]
    fn postgres_scram_sha256_and_md5_and_cleartext_handshakes() {
        let handler: QueryHandler = Arc::new(|sql| {
            if sql.contains("COUNT(*)") {
                Ok((vec!["count".into()], vec![vec![Some("2".into())]]))
            } else {
                Ok((vec![], vec![]))
            }
        });

        for mode in [
            MockPgAuthMode::ScramSha256,
            MockPgAuthMode::Md5([0x12, 0x34, 0x56, 0x78]),
            MockPgAuthMode::Cleartext,
            MockPgAuthMode::Trust,
        ] {
            let (port, _, join) =
                spawn_mock_pg_server(mode, "readonly_user", "s3cr3t!", 1, Arc::clone(&handler));
            let cfg = make_pg_cfg(port, "s3cr3t!");
            let status = test_live_db_connection(&cfg).expect("pg connect should succeed");
            assert!(status.connected);
            assert_eq!(status.kind, LiveDbKind::Postgres);
            assert_eq!(status.server_version, "16.4 (MockPG)");
            assert_eq!(status.table_count, 2);
            join.join().unwrap();
        }

        // Wrong password must fail with PermissionDenied under SCRAM-SHA-256
        let (port, _, join) = spawn_mock_pg_server(
            MockPgAuthMode::ScramSha256,
            "readonly_user",
            "right_pass",
            1,
            handler,
        );
        let bad_cfg = make_pg_cfg(port, "wrong_pass");
        let err = test_live_db_connection(&bad_cfg).expect_err("wrong password must fail");
        assert!(matches!(err, CoreError::PermissionDenied(_)));
        join.join().unwrap();
    }

    #[test]
    fn postgres_and_mysql_schema_diff_and_cross_engine_table_diff() {
        // Left: PostgreSQL with SCRAM-SHA-256 (tables: users, legacy_log)
        let pg_handler: QueryHandler = Arc::new(|sql| {
            if sql.contains("information_schema.tables") {
                Ok((
                    vec!["table_schema".into(), "table_name".into(), "row_estimate".into()],
                    vec![
                        vec![Some("public".into()), Some("legacy_log".into()), Some("50".into())],
                        vec![Some("public".into()), Some("users".into()), Some("3".into())],
                    ],
                ))
            } else if sql.contains("information_schema.columns") {
                Ok((
                    vec![
                        "table_name".into(),
                        "column_name".into(),
                        "data_type".into(),
                        "is_nullable".into(),
                        "column_default".into(),
                        "ordinal_position".into(),
                        "is_pk".into(),
                    ],
                    vec![
                        vec![
                            Some("legacy_log".into()),
                            Some("id".into()),
                            Some("bigint".into()),
                            Some("NO".into()),
                            None,
                            Some("1".into()),
                            Some("YES".into()),
                        ],
                        vec![
                            Some("users".into()),
                            Some("id".into()),
                            Some("integer".into()),
                            Some("NO".into()),
                            None,
                            Some("1".into()),
                            Some("YES".into()),
                        ],
                        vec![
                            Some("users".into()),
                            Some("email".into()),
                            Some("varchar(128)".into()),
                            Some("NO".into()),
                            None,
                            Some("2".into()),
                            Some("NO".into()),
                        ],
                        vec![
                            Some("users".into()),
                            Some("note".into()),
                            Some("text".into()),
                            Some("YES".into()),
                            None,
                            Some("3".into()),
                            Some("NO".into()),
                        ],
                    ],
                ))
            } else if sql.starts_with("SELECT * FROM \"public\".\"users\" LIMIT") {
                Ok((
                    vec!["id".into(), "email".into(), "note".into()],
                    vec![
                        vec![Some("1".into()), Some("alice@fwpt.cn".into()), Some("vip".into())],
                        vec![Some("2".into()), Some("bob@fwpt.cn".into()), None],
                    ],
                ))
            } else {
                Err(format!("Unexpected PG SQL: {sql}"))
            }
        });

        // Right: MySQL with mysql_native_password (tables: users modified + orders added)
        let mysql_handler: QueryHandler = Arc::new(|sql| {
            if sql.contains("COUNT(*)") {
                Ok((vec!["cnt".into()], vec![vec![Some("2".into())]]))
            } else if sql.contains("information_schema.TABLES") {
                Ok((
                    vec!["TABLE_SCHEMA".into(), "TABLE_NAME".into(), "row_estimate".into()],
                    vec![
                        vec![Some("analytics".into()), Some("orders".into()), Some("10".into())],
                        vec![Some("analytics".into()), Some("users".into()), Some("2".into())],
                    ],
                ))
            } else if sql.contains("information_schema.COLUMNS") {
                Ok((
                    vec![
                        "TABLE_NAME".into(),
                        "COLUMN_NAME".into(),
                        "COLUMN_TYPE".into(),
                        "IS_NULLABLE".into(),
                        "COLUMN_DEFAULT".into(),
                        "ORDINAL_POSITION".into(),
                        "COLUMN_KEY".into(),
                    ],
                    vec![
                        vec![
                            Some("orders".into()),
                            Some("order_id".into()),
                            Some("bigint".into()),
                            Some("NO".into()),
                            None,
                            Some("1".into()),
                            Some("PRI".into()),
                        ],
                        vec![
                            Some("users".into()),
                            Some("id".into()),
                            Some("integer".into()),
                            Some("NO".into()),
                            None,
                            Some("1".into()),
                            Some("PRI".into()),
                        ],
                        vec![
                            Some("users".into()),
                            Some("email".into()),
                            Some("varchar(255)".into()),
                            Some("NO".into()),
                            None,
                            Some("2".into()),
                            Some("".into()),
                        ],
                        vec![
                            Some("users".into()),
                            Some("status".into()),
                            Some("varchar(32)".into()),
                            Some("NO".into()),
                            Some("'active'".into()),
                            Some("3".into()),
                            Some("".into()),
                        ],
                    ],
                ))
            } else if sql.starts_with("SELECT * FROM `analytics`.`users` LIMIT") {
                Ok((
                    vec!["id".into(), "email".into(), "note".into()],
                    vec![
                        vec![Some("1".into()), Some("alice@fwpt.cn".into()), Some("vip".into())],
                        vec![Some("2".into()), Some("bob_new@fwpt.cn".into()), None],
                    ],
                ))
            } else {
                Err(format!("Unexpected MySQL SQL: {sql}"))
            }
        });

        let (pg_port, pg_log, pg_join) = spawn_mock_pg_server(
            MockPgAuthMode::ScramSha256,
            "readonly_user",
            "pg_pass",
            3, // list_live_db_tables + compare_live_db_schemas + compare_live_db_tables
            pg_handler,
        );
        let (my_port, my_log, my_join) = spawn_mock_mysql_server(
            "my_pass",
            3, // test_live_db_connection + compare_live_db_schemas + compare_live_db_tables
            mysql_handler,
        );

        let pg_cfg = make_pg_cfg(pg_port, "pg_pass");
        let my_cfg = make_mysql_cfg(my_port, "my_pass");

        // 1. Test MySQL connection
        let my_status = test_live_db_connection(&my_cfg).expect("mysql connection status");
        assert!(my_status.connected);
        assert_eq!(my_status.server_version, "8.0.39-MockMySQL");
        assert_eq!(my_status.table_count, 2);

        // 2. List PostgreSQL tables
        let pg_tables = list_live_db_tables(&pg_cfg).expect("list pg tables");
        assert_eq!(pg_tables.len(), 2);
        assert_eq!(pg_tables[1].name, "users");
        assert_eq!(pg_tables[1].columns.len(), 3);
        assert!(pg_tables[1].columns[0].is_primary_key);

        // 3. Compare live schemas (PG <-> MySQL)
        let schema_diff = compare_live_db_schemas(&pg_cfg, &my_cfg).expect("compare live schemas");
        assert_eq!(schema_diff.equal_count, 0);
        assert_eq!(schema_diff.modified_count, 1);
        assert_eq!(schema_diff.left_only_count, 1);
        assert_eq!(schema_diff.right_only_count, 1);

        let users_item = schema_diff
            .items
            .iter()
            .find(|i| i.name == "users")
            .expect("users diff item");
        assert_eq!(users_item.status, LiveDbSchemaDiffKind::Modified);
        assert_eq!(users_item.added_columns, vec!["status"]);
        assert_eq!(users_item.removed_columns, vec!["note"]);
        assert_eq!(users_item.modified_columns, vec!["email"]);
        assert!(schema_diff.migration_sql_lr.contains("CREATE TABLE `orders`"));
        assert!(schema_diff
            .migration_sql_lr
            .contains("ALTER TABLE `users` ADD COLUMN `status`"));
        assert!(schema_diff
            .migration_sql_lr
            .contains("-- DROP TABLE IF EXISTS `legacy_log`"));
        assert!(schema_diff
            .migration_sql_rl
            .contains("CREATE TABLE \"legacy_log\""));
        assert!(schema_diff
            .migration_sql_rl
            .contains("ALTER TABLE \"users\" ADD COLUMN \"note\""));

        // 4. Compare live table rows across PG & MySQL with key column
        let cmp = compare_live_db_tables(
            &pg_cfg,
            &my_cfg,
            "users",
            "users",
            &TableCompareOptions {
                key_columns: vec![0],
                ..Default::default()
            },
        )
        .expect("compare live tables");
        assert_eq!(cmp.stats.total_rows, 2);
        assert_eq!(cmp.stats.same_rows, 1);
        assert_eq!(cmp.stats.diff_rows, 1);
        assert_eq!(cmp.rows[1].status, TableRowStatus::Diff);
        assert_eq!(cmp.rows[1].cells[1].left.as_deref(), Some("bob@fwpt.cn"));
        assert_eq!(
            cmp.rows[1].cells[1].right.as_deref(),
            Some("bob_new@fwpt.cn")
        );
        // NULL cell renders as empty string cleanly on both sides
        assert_eq!(cmp.rows[1].cells[2].left.as_deref(), Some(""));
        assert_eq!(cmp.rows[1].cells[2].right.as_deref(), Some(""));
        assert!(cmp.rows[1].cells[2].equal);

        // Verify LIMIT cap was enforced on wire SQL
        assert!(pg_log
            .lock()
            .unwrap()
            .iter()
            .any(|s| s == "SELECT * FROM \"public\".\"users\" LIMIT 100"));
        assert!(my_log
            .lock()
            .unwrap()
            .iter()
            .any(|s| s == "SELECT * FROM `analytics`.`users` LIMIT 100"));

        pg_join.join().unwrap();
        my_join.join().unwrap();
    }

    #[test]
    fn mysql_wrong_password_rejected_and_max_rows_clamped() {
        let handler: QueryHandler = Arc::new(|_| Ok((vec![], vec![])));
        let (port, _, join) = spawn_mock_mysql_server("correct_pw", 1, handler);
        let mut cfg = make_mysql_cfg(port, "wrong_pw");
        cfg.max_rows = Some(999_999);
        assert_eq!(cfg.effective_max_rows(), MAX_LIVE_DB_ROWS);

        let err = test_live_db_connection(&cfg).expect_err("wrong mysql password must fail");
        assert!(matches!(err, CoreError::PermissionDenied(_)));
        join.join().unwrap();
    }

    #[test]
    fn mysql_auth_switch_and_caching_sha2_fast_auth_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let join = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

            // Initial handshake advertises mysql_native_password, then switches to caching_sha2_password
            let scramble1: [u8; 20] = *b"initial_scramble_000";
            let scramble2: [u8; 20] = *b"switched_scramble_99";
            let caps: u32 = CLIENT_LONG_PASSWORD
                | CLIENT_PROTOCOL_41
                | CLIENT_TRANSACTIONS
                | CLIENT_SECURE_CONNECTION
                | CLIENT_CONNECT_WITH_DB
                | CLIENT_PLUGIN_AUTH;
            let mut hs = Vec::new();
            hs.push(10);
            hs.extend_from_slice(b"8.4.0-CachingSha2\0");
            hs.extend_from_slice(&7u32.to_le_bytes());
            hs.extend_from_slice(&scramble1[..8]);
            hs.push(0);
            hs.extend_from_slice(&(caps as u16).to_le_bytes());
            hs.push(45);
            hs.extend_from_slice(&0x0002u16.to_le_bytes());
            hs.extend_from_slice(&((caps >> 16) as u16).to_le_bytes());
            hs.push(21);
            hs.extend_from_slice(&[0u8; 10]);
            hs.extend_from_slice(&scramble1[8..20]);
            hs.push(0);
            hs.extend_from_slice(b"mysql_native_password\0");
            write_mysql_pkt(&mut stream, 0, &hs);

            let (seq1, _) = read_mysql_pkt(&mut stream).unwrap();
            // Send AuthSwitchRequest (0xFE) to caching_sha2_password
            let mut sw = vec![0xFE];
            sw.extend_from_slice(b"caching_sha2_password\0");
            sw.extend_from_slice(&scramble2);
            sw.push(0);
            write_mysql_pkt(&mut stream, seq1.wrapping_add(1), &sw);

            let (seq2, sha2_resp) = read_mysql_pkt(&mut stream).unwrap();
            let expected =
                mysql_compute_auth_response("caching_sha2_password", "sha2_secret", &scramble2)
                    .unwrap();
            assert_eq!(sha2_resp, expected);

            // Fast-auth success (0x01 0x03) followed by OK packet
            write_mysql_pkt(&mut stream, seq2.wrapping_add(1), &[0x01, 0x03]);
            write_mysql_pkt(
                &mut stream,
                seq2.wrapping_add(2),
                &[0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00],
            );

            // Serve SELECT * FROM `analytics`.`metrics` LIMIT 100
            if let Some((cseq, pkt)) = read_mysql_pkt(&mut stream) {
                assert_eq!(pkt[0], 0x03);
                let mut s = cseq.wrapping_add(1);
                write_mysql_pkt(&mut stream, s, &[2]);
                s = s.wrapping_add(1);
                for col in ["k", "v"] {
                    let mut cp = Vec::new();
                    push_mysql_lenenc_str(&mut cp, "def");
                    push_mysql_lenenc_str(&mut cp, "analytics");
                    push_mysql_lenenc_str(&mut cp, "metrics");
                    push_mysql_lenenc_str(&mut cp, "metrics");
                    push_mysql_lenenc_str(&mut cp, col);
                    push_mysql_lenenc_str(&mut cp, col);
                    cp.push(0x0C);
                    cp.extend_from_slice(&[0u8; 12]);
                    write_mysql_pkt(&mut stream, s, &cp);
                    s = s.wrapping_add(1);
                }
                write_mysql_pkt(&mut stream, s, &[0xFE, 0, 0, 2, 0]);
                s = s.wrapping_add(1);
                let mut row = Vec::new();
                push_mysql_lenenc_str(&mut row, "qps");
                push_mysql_lenenc_str(&mut row, "1250");
                write_mysql_pkt(&mut stream, s, &row);
                s = s.wrapping_add(1);
                write_mysql_pkt(&mut stream, s, &[0xFE, 0, 0, 2, 0]);
            }
        });

        let cfg = make_mysql_cfg(port, "sha2_secret");
        let tbl = load_live_db_table(&cfg, "metrics").expect("load via caching_sha2_password");
        assert_eq!(tbl.headers, vec!["k", "v"]);
        assert_eq!(tbl.rows, vec![vec!["qps", "1250"]]);
        join.join().unwrap();
    }
}
