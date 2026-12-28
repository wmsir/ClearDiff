//! Pure-Rust FTP & Explicit FTPS client via `suppaftp` (`rustls` TLS backend).

use std::collections::{HashSet, VecDeque};
use std::io::{Cursor, Read};
use std::net::ToSocketAddrs;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use suppaftp::rustls::{ClientConfig, RootCertStore};
use suppaftp::types::FileType;
use suppaftp::{FtpStream, RustlsConnector, RustlsFtpStream, Status};

use crate::types::{
    is_safe_remote_child_name, join_remote_paths, normalize_remote_rel_path, reject_control_chars,
    RemoteBackend, RemoteEntry, RemoteProfile, RemoteProtocol, RemoteSecret, RemoteTestResult,
    DEFAULT_MAX_REMOTE_DEPTH, MAX_REMOTE_ENTRIES, MAX_REMOTE_FILE_BYTES,
};

pub struct FtpClient {
    host: String,
    port: u16,
    username: String,
    password: String,
    base_path: String,
    use_tls: bool,
}

enum AnyFtp {
    Plain(FtpStream),
    Tls(RustlsFtpStream),
}

impl AnyFtp {
    fn login(&mut self, user: &str, pass: &str) -> Result<(), String> {
        match self {
            Self::Plain(s) => s.login(user, pass).map_err(|e| format!("FTP 登录失败: {e}")),
            Self::Tls(s) => s.login(user, pass).map_err(|e| format!("FTPS 登录失败: {e}")),
        }
    }

    fn transfer_type(&mut self, ft: FileType) -> Result<(), String> {
        match self {
            Self::Plain(s) => s.transfer_type(ft).map_err(|e| e.to_string()),
            Self::Tls(s) => s.transfer_type(ft).map_err(|e| e.to_string()),
        }
    }

    fn list_dir(&mut self, dir: &str) -> Result<Vec<(String, bool, u64, i64)>, String> {
        let target = if dir.is_empty() {
            None
        } else {
            Some(format!("/{dir}"))
        };
        let mlsd_res = match self {
            Self::Plain(s) => s.mlsd(target.as_deref()),
            Self::Tls(s) => s.mlsd(target.as_deref()),
        };
        if let Ok(lines) = mlsd_res {
            let parsed = parse_mlsd_lines(&lines);
            if !parsed.is_empty() || lines.is_empty() {
                return Ok(parsed);
            }
        }
        let lines = match self {
            Self::Plain(s) => s
                .list(target.as_deref())
                .map_err(|e| format!("FTP LIST 失败: {e}"))?,
            Self::Tls(s) => s
                .list(target.as_deref())
                .map_err(|e| format!("FTPS LIST 失败: {e}"))?,
        };
        Ok(parse_list_lines(&lines))
    }

    fn retr_bytes(&mut self, path: &str) -> Result<Vec<u8>, String> {
        self.retr_bytes_from(path, 0)
    }

    fn retr_bytes_from(&mut self, path: &str, offset: u64) -> Result<Vec<u8>, String> {
        let remote = format!("/{path}");
        if offset > 0 {
            let off_usize = usize::try_from(offset)
                .map_err(|_| "FTP 断点续传偏移量超出范围 / FTP resume offset overflow".to_string())?;
            match self {
                Self::Plain(s) => s
                    .resume_transfer(off_usize)
                    .map_err(|e| format!("FTP REST 断点续传失败 ({remote}, offset={offset}): {e}"))?,
                Self::Tls(s) => s
                    .resume_transfer(off_usize)
                    .map_err(|e| format!("FTPS REST 断点续传失败 ({remote}, offset={offset}): {e}"))?,
            }
        }
        let res = match self {
            Self::Plain(s) => s.retr(&remote, |reader| {
                let mut buf = Vec::new();
                reader
                    .take(MAX_REMOTE_FILE_BYTES + 1)
                    .read_to_end(&mut buf)
                    .map_err(suppaftp::FtpError::ConnectionError)?;
                Ok(buf)
            }),
            Self::Tls(s) => s.retr(&remote, |reader| {
                let mut buf = Vec::new();
                reader
                    .take(MAX_REMOTE_FILE_BYTES + 1)
                    .read_to_end(&mut buf)
                    .map_err(suppaftp::FtpError::ConnectionError)?;
                Ok(buf)
            }),
        };
        let buf = res.map_err(|e| format!("FTP 下载失败 ({remote}): {e}"))?;
        if buf.len() as u64 > MAX_REMOTE_FILE_BYTES {
            return Err("FTP 文件体积超过 64 MB 限制 / FTP file exceeds 64 MB limit".into());
        }
        Ok(buf)
    }

    fn put_bytes(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        let remote = format!("/{path}");
        let mut cursor = Cursor::new(data);
        match self {
            Self::Plain(s) => s
                .put_file(&remote, &mut cursor)
                .map(|_| ())
                .map_err(|e| format!("FTP 上传失败 ({remote}): {e}")),
            Self::Tls(s) => s
                .put_file(&remote, &mut cursor)
                .map(|_| ())
                .map_err(|e| format!("FTPS 上传失败 ({remote}): {e}")),
        }
    }

    fn put_bytes_at(&mut self, path: &str, offset: u64, data: &[u8]) -> Result<bool, String> {
        if offset == 0 {
            self.put_bytes(path, data)?;
            return Ok(true);
        }
        let Ok(off_usize) = usize::try_from(offset) else {
            return Ok(false);
        };
        let remote = format!("/{path}");
        // Prefer standard FTP REST + STOR; fall back to APPE when remote size matches offset.
        let rest_ok = match self {
            Self::Plain(s) => s.resume_transfer(off_usize).is_ok(),
            Self::Tls(s) => s.resume_transfer(off_usize).is_ok(),
        };
        if rest_ok {
            let mut cursor = Cursor::new(data);
            let put_res = match self {
                Self::Plain(s) => s.put_file(&remote, &mut cursor).map(|_| ()),
                Self::Tls(s) => s.put_file(&remote, &mut cursor).map(|_| ()),
            };
            if put_res.is_ok() {
                return Ok(true);
            }
        }
        let existing_size = match self {
            Self::Plain(s) => s.size(&remote).ok(),
            Self::Tls(s) => s.size(&remote).ok(),
        };
        if existing_size == Some(off_usize) {
            let mut cursor = Cursor::new(data);
            let app_res = match self {
                Self::Plain(s) => s.append_file(&remote, &mut cursor).map(|_| ()),
                Self::Tls(s) => s.append_file(&remote, &mut cursor).map(|_| ()),
            };
            if app_res.is_ok() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn mkdir(&mut self, path: &str) -> Result<(), String> {
        let remote = format!("/{path}");
        match self {
            Self::Plain(s) => s.mkdir(&remote).map_err(|e| format!("FTP MKD 失败: {e}")),
            Self::Tls(s) => s.mkdir(&remote).map_err(|e| format!("FTPS MKD 失败: {e}")),
        }
    }

    fn remove(&mut self, path: &str, is_dir: bool) -> Result<(), String> {
        let remote = format!("/{path}");
        match (self, is_dir) {
            (Self::Plain(s), false) => s.rm(&remote).map_err(|e| format!("FTP DELE 失败: {e}")),
            (Self::Plain(s), true) => s.rmdir(&remote).map_err(|e| format!("FTP RMD 失败: {e}")),
            (Self::Tls(s), false) => s.rm(&remote).map_err(|e| format!("FTPS DELE 失败: {e}")),
            (Self::Tls(s), true) => s.rmdir(&remote).map_err(|e| format!("FTPS RMD 失败: {e}")),
        }
    }

    fn rename(&mut self, old_path: &str, new_path: &str) -> Result<(), String> {
        let old_remote = format!("/{old_path}");
        let new_remote = format!("/{new_path}");
        match self {
            Self::Plain(s) => s
                .rename(&old_remote, &new_remote)
                .map_err(|e| format!("FTP 重命名失败 ({old_remote} -> {new_remote}): {e}")),
            Self::Tls(s) => s
                .rename(&old_remote, &new_remote)
                .map_err(|e| format!("FTPS 重命名失败 ({old_remote} -> {new_remote}): {e}")),
        }
    }

    fn set_mtime(&mut self, path: &str, unix_secs: i64) -> Result<(), String> {
        let Some(ts) = format_ftp_mfmt_timestamp(unix_secs) else {
            return Ok(());
        };
        let cmd = format!("MFMT {ts} /{path}");
        let ok_codes = [Status::File, Status::CommandOk, Status::RequestedFileActionOk];
        // MFMT (draft-somers-ftp-mfxx) is an optional FTP extension; fall back gracefully if unsupported.
        let _ = match self {
            Self::Plain(s) => s.custom_command(cmd, &ok_codes),
            Self::Tls(s) => s.custom_command(cmd, &ok_codes),
        };
        Ok(())
    }

    fn quit(self) {
        match self {
            Self::Plain(mut s) => {
                let _ = s.quit();
            }
            Self::Tls(mut s) => {
                let _ = s.quit();
            }
        }
    }
}

impl FtpClient {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        let host = profile
            .host
            .trim()
            .strip_prefix("ftps://")
            .or_else(|| profile.host.trim().strip_prefix("ftp://"))
            .unwrap_or(profile.host.trim())
            .trim_end_matches('/')
            .to_string();
        if host.is_empty() {
            return Err("FTP 主机地址不能为空 / FTP host is required".into());
        }
        reject_control_chars(&host, "FTP host")?;
        if host.chars().any(|c| c.is_whitespace() || matches!(c, '/' | '@' | '?' | '#')) {
            return Err("FTP 主机地址包含非法字符 / FTP host contains invalid characters".into());
        }
        let username = if profile.username.trim().is_empty() {
            "anonymous".into()
        } else {
            profile.username.trim().to_string()
        };
        reject_control_chars(&username, "FTP username")?;
        reject_control_chars(&secret.password, "FTP password")?;
        reject_control_chars(&profile.base_path, "FTP base_path")?;
        let port = if profile.port == 0 { 21 } else { profile.port };
        let use_tls = profile.protocol == RemoteProtocol::Ftps || profile.use_tls;
        Ok(Self {
            host,
            port,
            username,
            password: secret.password.clone(),
            base_path: normalize_remote_rel_path(&profile.base_path),
            use_tls,
        })
    }

    fn connect(&self) -> Result<AnyFtp, String> {
        const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
        const IO_TIMEOUT: Duration = Duration::from_secs(30);
        let addr = format!("{}:{}", self.host, self.port);
        let sock_addr = addr
            .to_socket_addrs()
            .map_err(|e| format!("无法解析 FTP 主机地址 ({addr}): {e}"))?
            .next()
            .ok_or_else(|| format!("无法解析 FTP 主机地址 ({addr})"))?;
        let mut conn = if self.use_tls {
            let stream = RustlsFtpStream::connect_timeout(sock_addr, CONNECT_TIMEOUT)
                .map_err(|e| format!("无法连接 FTPS 服务器 ({addr}): {e}"))?;
            {
                let sock = stream.get_ref();
                let _ = sock.set_read_timeout(Some(IO_TIMEOUT));
                let _ = sock.set_write_timeout(Some(IO_TIMEOUT));
            }
            let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            #[allow(deprecated)]
            let provider = Arc::new(suppaftp::rustls::crypto::ring::default_provider());
            let tls_cfg = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("FTPS TLS 初始化失败: {e}"))?
                .with_root_certificates(roots)
                .with_no_client_auth();
            let connector = RustlsConnector::from(Arc::new(tls_cfg));
            let secured = stream
                .into_secure(connector, &self.host)
                .map_err(|e| format!("FTPS TLS 握手失败: {e}"))?;
            AnyFtp::Tls(secured)
        } else {
            let stream = FtpStream::connect_timeout(sock_addr, CONNECT_TIMEOUT)
                .map_err(|e| format!("无法连接 FTP 服务器 ({addr}): {e}"))?;
            {
                let sock = stream.get_ref();
                let _ = sock.set_read_timeout(Some(IO_TIMEOUT));
                let _ = sock.set_write_timeout(Some(IO_TIMEOUT));
            }
            AnyFtp::Plain(stream)
        };
        conn.login(&self.username, &self.password)?;
        let _ = conn.transfer_type(FileType::Binary);
        Ok(conn)
    }
}

impl RemoteBackend for FtpClient {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        reject_control_chars(sub_path, "FTP path")?;
        let mut conn = self.connect()?;
        let target = join_remote_paths(&self.base_path, sub_path);
        let entries = conn.list_dir(&target)?;
        conn.quit();
        Ok(RemoteTestResult {
            ok: true,
            protocol: if self.use_tls {
                RemoteProtocol::Ftps
            } else {
                RemoteProtocol::Ftp
            },
            summary: format!(
                "{} 连接成功（当前目录 {} 项）",
                if self.use_tls { "FTPS" } else { "FTP" },
                entries.len()
            ),
            sample_entries: entries.len(),
        })
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        reject_control_chars(sub_path, "FTP path")?;
        let mut conn = self.connect()?;
        let root_rel = join_remote_paths(&self.base_path, sub_path);
        let eff_max_depth = max_depth
            .map(|m| m.min(DEFAULT_MAX_REMOTE_DEPTH))
            .unwrap_or(DEFAULT_MAX_REMOTE_DEPTH);
        let mut results = Vec::new();
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();
        let mut visited_dirs: HashSet<String> = HashSet::new();
        visited_dirs.insert(String::new());
        queue.push_back((String::new(), 0));

        while let Some((rel_dir, depth)) = queue.pop_front() {
            if depth > eff_max_depth {
                continue;
            }
            let query_dir = join_remote_paths(&root_rel, &rel_dir);
            let children = conn.list_dir(&query_dir)?;
            for (name, is_dir, size, modified_ms) in children {
                if !is_safe_remote_child_name(&name) {
                    continue;
                }
                if results.len() >= MAX_REMOTE_ENTRIES {
                    break;
                }
                let child_rel = if rel_dir.is_empty() {
                    name
                } else {
                    format!("{rel_dir}/{name}")
                };
                results.push(RemoteEntry {
                    rel_path: child_rel.clone(),
                    is_dir,
                    size,
                    modified_ms,
                });
                if is_dir && depth < eff_max_depth && visited_dirs.insert(child_rel.clone()) {
                    queue.push_back((child_rel, depth + 1));
                }
            }
            if results.len() >= MAX_REMOTE_ENTRIES {
                break;
            }
        }
        conn.quit();
        Ok(results)
    }

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        reject_control_chars(full_rel_path, "FTP path")?;
        let mut conn = self.connect()?;
        let path = join_remote_paths(&self.base_path, full_rel_path);
        let bytes = conn.retr_bytes(&path);
        conn.quit();
        bytes
    }

    fn open_reader(&self) -> Result<Box<dyn crate::types::RemoteReader + '_>, String> {
        let conn = self.connect()?;
        Ok(Box::new(FtpBatchReader {
            client: self,
            conn: Some(conn),
        }))
    }

    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
        reject_control_chars(full_rel_path, "FTP path")?;
        let mut conn = self.connect()?;
        let path = join_remote_paths(&self.base_path, full_rel_path);
        if let Some((parent, _)) = path.rsplit_once('/') {
            let mut acc = String::new();
            for seg in parent.split('/') {
                acc = if acc.is_empty() {
                    seg.to_string()
                } else {
                    format!("{acc}/{seg}")
                };
                let _ = conn.mkdir(&acc);
            }
        }
        let res = conn.put_bytes(&path, data);
        conn.quit();
        res
    }

    fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
        reject_control_chars(full_rel_path, "FTP path")?;
        let mut conn = self.connect()?;
        let path = join_remote_paths(&self.base_path, full_rel_path);
        let res = conn.mkdir(&path);
        conn.quit();
        res
    }

    fn delete_path(&self, full_rel_path: &str, is_dir: bool) -> Result<(), String> {
        reject_control_chars(full_rel_path, "FTP path")?;
        let mut conn = self.connect()?;
        let path = join_remote_paths(&self.base_path, full_rel_path);
        let res = conn.remove(&path, is_dir);
        conn.quit();
        res
    }

    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        reject_control_chars(full_rel_path, "FTP path")?;
        let mut conn = self.connect()?;
        let path = join_remote_paths(&self.base_path, full_rel_path);
        let bytes = conn.retr_bytes_from(&path, offset);
        conn.quit();
        bytes
    }

    fn write_bytes_at(
        &self,
        full_rel_path: &str,
        offset: u64,
        data: &[u8],
    ) -> Result<bool, String> {
        reject_control_chars(full_rel_path, "FTP path")?;
        let mut conn = self.connect()?;
        let path = join_remote_paths(&self.base_path, full_rel_path);
        if offset == 0 {
            if let Some((parent, _)) = path.rsplit_once('/') {
                let mut acc = String::new();
                for seg in parent.split('/') {
                    acc = if acc.is_empty() {
                        seg.to_string()
                    } else {
                        format!("{acc}/{seg}")
                    };
                    let _ = conn.mkdir(&acc);
                }
            }
        }
        let res = conn.put_bytes_at(&path, offset, data);
        conn.quit();
        res
    }

    fn supports_byte_resume(&self) -> bool {
        true
    }

    fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        reject_control_chars(old_path, "FTP old_path")?;
        reject_control_chars(new_path, "FTP new_path")?;
        let old_full = join_remote_paths(&self.base_path, old_path);
        let new_full = join_remote_paths(&self.base_path, new_path);
        if old_full.is_empty() || new_full.is_empty() {
            return Err("FTP 重命名路径不能为空 / FTP rename paths cannot be empty".into());
        }
        if old_full == new_full {
            return Ok(());
        }
        let mut conn = self.connect()?;
        if let Some((parent, _)) = new_full.rsplit_once('/') {
            let mut acc = String::new();
            for seg in parent.split('/') {
                acc = if acc.is_empty() {
                    seg.to_string()
                } else {
                    format!("{acc}/{seg}")
                };
                let _ = conn.mkdir(&acc);
            }
        }
        let res = conn.rename(&old_full, &new_full);
        conn.quit();
        res
    }

    fn set_mtime(&self, path: &str, unix_secs: i64) -> Result<(), String> {
        reject_control_chars(path, "FTP path")?;
        let full = join_remote_paths(&self.base_path, path);
        if full.is_empty() {
            return Ok(());
        }
        let mut conn = self.connect()?;
        let res = conn.set_mtime(&full, unix_secs);
        conn.quit();
        res
    }
}

fn format_ftp_mfmt_timestamp(unix_secs: i64) -> Option<String> {
    DateTime::from_timestamp(unix_secs, 0).map(|dt| dt.format("%Y%m%d%H%M%S").to_string())
}

struct FtpBatchReader<'a> {
    client: &'a FtpClient,
    conn: Option<AnyFtp>,
}

impl crate::types::RemoteReader for FtpBatchReader<'_> {
    fn read_bytes(&mut self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        reject_control_chars(full_rel_path, "FTP path")?;
        let path = join_remote_paths(&self.client.base_path, full_rel_path);
        if let Some(ref mut conn) = self.conn {
            if let Ok(bytes) = conn.retr_bytes(&path) {
                return Ok(bytes);
            }
        }
        if let Some(old) = self.conn.take() {
            old.quit();
        }
        let mut conn = self.client.connect()?;
        let res = conn.retr_bytes(&path);
        if res.is_ok() {
            self.conn = Some(conn);
        } else {
            conn.quit();
            self.conn = None;
        }
        res
    }
}

impl Drop for FtpBatchReader<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            conn.quit();
        }
    }
}

pub(crate) fn parse_mlsd_lines(lines: &[String]) -> Vec<(String, bool, u64, i64)> {
    let mut out = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        let Some((facts_str, name_raw)) = trimmed.split_once(' ') else {
            continue;
        };
        let name = name_raw.trim();
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        let mut is_dir = false;
        let mut skip = false;
        let mut size = 0u64;
        let mut modified_ms = 0i64;
        for fact in facts_str.split(';') {
            if let Some((k, v)) = fact.split_once('=') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "type" => match v.trim().to_ascii_lowercase().as_str() {
                        "dir" => is_dir = true,
                        "cdir" | "pdir" => skip = true,
                        _ => {}
                    },
                    "size" => size = v.trim().parse().unwrap_or(0),
                    "modify" => {
                        let ts = v.trim();
                        if ts.len() >= 14 {
                            if let Ok(ndt) = NaiveDateTime::parse_from_str(&ts[..14], "%Y%m%d%H%M%S")
                            {
                                modified_ms = Utc.from_utc_datetime(&ndt).timestamp_millis();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if !skip {
            out.push((name.to_string(), is_dir, size, modified_ms));
        }
    }
    out
}

pub(crate) fn parse_list_lines(lines: &[String]) -> Vec<(String, bool, u64, i64)> {
    let mut out = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("total ") {
            continue;
        }
        // UNIX format: drwxr-xr-x 2 user group 4096 Dec 13 10:00 dirname
        if trimmed.starts_with('d') || trimmed.starts_with('-') || trimmed.starts_with('l') {
            let is_dir = trimmed.starts_with('d');
            let parts: Vec<&str> = trimmed.splitn(9, char::is_whitespace).collect();
            let non_empty: Vec<&str> = trimmed.split_whitespace().collect();
            if non_empty.len() >= 9 {
                let size = non_empty[4].parse::<u64>().unwrap_or(0);
                // Reconstruct filename preserving internal spaces after the 8th whitespace-separated token.
                let name = extract_nth_field_rest(trimmed, 8)
                    .unwrap_or_else(|| parts.last().copied().unwrap_or("").trim().to_string());
                let clean_name = name.split(" -> ").next().unwrap_or(&name).trim();
                if !clean_name.is_empty() && clean_name != "." && clean_name != ".." {
                    out.push((clean_name.to_string(), is_dir, size, 0));
                }
                continue;
            }
        }
        // DOS / IIS format: 12-13-26  10:00AM       <DIR>          folder name
        let toks: Vec<&str> = trimmed.split_whitespace().collect();
        if toks.len() >= 4 {
            let is_dir = toks[2].eq_ignore_ascii_case("<DIR>");
            let size = if is_dir {
                0
            } else {
                toks[2].parse::<u64>().unwrap_or(0)
            };
            if let Some(name) = extract_nth_field_rest(trimmed, 3) {
                if !name.is_empty() && name != "." && name != ".." {
                    out.push((name, is_dir, size, 0));
                }
            }
        }
    }
    out
}

fn extract_nth_field_rest(line: &str, skip_fields: usize) -> Option<String> {
    let mut in_word = false;
    let mut fields = 0usize;
    for (idx, ch) in line.char_indices() {
        if ch.is_whitespace() {
            in_word = false;
        } else if !in_word {
            if fields == skip_fields {
                return Some(line[idx..].trim().to_string());
            }
            fields += 1;
            in_word = true;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mlsd_unix_and_dos_ftp_listings() {
        let mlsd = vec![
            "type=cdir;modify=20261213100000; .".into(),
            "type=dir;modify=20261213100000; configs".into(),
            "type=file;size=2048;modify=20261213101530; app.yaml".into(),
        ];
        let parsed_m = parse_mlsd_lines(&mlsd);
        assert_eq!(parsed_m.len(), 2);
        assert_eq!(parsed_m[0].0, "configs");
        assert!(parsed_m[0].1);
        assert_eq!(parsed_m[1].0, "app.yaml");
        assert!(!parsed_m[1].1);
        assert_eq!(parsed_m[1].2, 2048);
        assert!(parsed_m[1].3 > 0);

        let unix = vec![
            "total 16".into(),
            "drwxr-xr-x 2 root root 4096 Dec 13 10:00 release dir".into(),
            "-rw-r--r-- 1 root root 1024 Dec 13 10:01 my file.txt".into(),
        ];
        let parsed_u = parse_list_lines(&unix);
        assert_eq!(parsed_u.len(), 2);
        assert_eq!(parsed_u[0].0, "release dir");
        assert!(parsed_u[0].1);
        assert_eq!(parsed_u[1].0, "my file.txt");
        assert_eq!(parsed_u[1].2, 1024);

        let dos = vec![
            "12-13-26  10:00AM       <DIR>          logs".into(),
            "12-13-26  10:01AM                 5120 report final.csv".into(),
        ];
        let parsed_d = parse_list_lines(&dos);
        assert_eq!(parsed_d.len(), 2);
        assert_eq!(parsed_d[0].0, "logs");
        assert!(parsed_d[0].1);
        assert_eq!(parsed_d[1].0, "report final.csv");
        assert_eq!(parsed_d[1].2, 5120);
        assert_eq!(
            format_ftp_mfmt_timestamp(1_700_000_000).as_deref(),
            Some("20231114221320")
        );
    }
}
