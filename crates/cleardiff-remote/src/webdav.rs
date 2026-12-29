use std::collections::VecDeque;
use std::io::Read;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::DateTime;
use quick_xml::events::Event;
use quick_xml::Reader;

use crate::types::{
    join_remote_paths, normalize_remote_rel_path, parse_content_range, read_http_range_response,
    RemoteBackend, RemoteEntry, RemoteProfile, RemoteProtocol, RemoteRangeChunk, RemoteSecret,
    RemoteTestResult, MAX_REMOTE_ENTRIES, MAX_REMOTE_FILE_BYTES, MAX_REMOTE_RANGE_BYTES,
};

const MAX_WEBDAV_XML_BYTES: u64 = 8 * 1024 * 1024;

fn reject_ctl(val: &str, label: &str) -> Result<(), String> {
    if val.chars().any(|c| matches!(c, '\r' | '\n' | '\0')) {
        return Err(format!("{label} 包含非法控制字符 / {label} contains disallowed control characters"));
    }
    Ok(())
}

pub struct WebDavClient {
    base_url: String,
    base_path: String,
    auth_header: Option<String>,
    agent: ureq::Agent,
}

impl WebDavClient {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        let raw_host = profile.host.trim();
        if raw_host.is_empty() {
            return Err("WebDAV 服务器地址不能为空 / WebDAV host/URL is required".into());
        }
        reject_ctl(raw_host, "WebDAV host")?;
        reject_ctl(&profile.username, "WebDAV username")?;
        reject_ctl(&secret.password, "WebDAV password")?;
        let base_url = if raw_host.starts_with("http://") || raw_host.starts_with("https://") {
            raw_host.trim_end_matches('/').to_string()
        } else {
            let scheme = if profile.use_tls { "https" } else { "http" };
            let port_part = if profile.port > 0
                && !((profile.use_tls && profile.port == 443)
                    || (!profile.use_tls && profile.port == 80))
            {
                format!(":{}", profile.port)
            } else {
                String::new()
            };
            format!("{scheme}://{}{port_part}", raw_host.trim_end_matches('/'))
        };

        let auth_header = if !profile.username.is_empty() || !secret.password.is_empty() {
            let creds = format!("{}:{}", profile.username, secret.password);
            Some(format!("Basic {}", STANDARD.encode(creds.as_bytes())))
        } else {
            None
        };

        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(12))
            .timeout_read(Duration::from_secs(30))
            .timeout_write(Duration::from_secs(30))
            .user_agent("ClearDiff-WebDAV/1.5")
            .build();

        Ok(Self {
            base_url,
            base_path: normalize_remote_rel_path(&profile.base_path),
            auth_header,
            agent,
        })
    }

    fn apply_auth(&self, req: ureq::Request) -> ureq::Request {
        if let Some(ref auth) = self.auth_header {
            req.set("Authorization", auth)
        } else {
            req
        }
    }

    fn build_url(&self, rel_path: &str, trailing_slash: bool) -> String {
        let joined = join_remote_paths(&self.base_path, rel_path);
        let mut out = self.base_url.clone();
        if !joined.is_empty() {
            for seg in joined.split('/') {
                out.push('/');
                out.push_str(&percent_encode_segment(seg));
            }
        }
        if trailing_slash && !out.ends_with('/') {
            out.push('/');
        }
        out
    }

    fn propfind_depth_one(&self, rel_dir: &str) -> Result<Vec<(String, bool, u64, i64)>, String> {
        let url = self.build_url(rel_dir, true);
        let body = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:">
  <d:prop>
    <d:resourcetype/>
    <d:getcontentlength/>
    <d:getlastmodified/>
  </d:prop>
</d:propfind>"#;
        let req = self
            .apply_auth(self.agent.request("PROPFIND", &url))
            .set("Depth", "1")
            .set("Content-Type", "application/xml; charset=utf-8");
        let resp = req
            .send_string(body)
            .map_err(|e| format!("WebDAV PROPFIND 失败 ({url}): {e}"))?;
        let status = resp.status();
        if status != 207 && status != 200 {
            return Err(format!("WebDAV 服务器返回状态码 {status}"));
        }
        let mut xml_buf = Vec::new();
        resp.into_reader()
            .take(MAX_WEBDAV_XML_BYTES + 1)
            .read_to_end(&mut xml_buf)
            .map_err(|e| format!("读取 WebDAV 响应失败: {e}"))?;
        if xml_buf.len() as u64 > MAX_WEBDAV_XML_BYTES {
            return Err("WebDAV 目录列表响应超过 8 MB 安全上限 / WebDAV PROPFIND response exceeds 8 MB limit".into());
        }
        let xml = String::from_utf8_lossy(&xml_buf);
        parse_webdav_multistatus(&xml, &url)
    }
}

impl RemoteBackend for WebDavClient {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        let entries = self.propfind_depth_one(sub_path)?;
        Ok(RemoteTestResult {
            ok: true,
            protocol: RemoteProtocol::Webdav,
            summary: format!("WebDAV 连接成功（当前目录 {} 项）", entries.len()),
            sample_entries: entries.len(),
        })
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        let root_rel = normalize_remote_rel_path(sub_path);
        let eff_max_depth = max_depth
            .map(|m| m.min(crate::types::DEFAULT_MAX_REMOTE_DEPTH))
            .unwrap_or(crate::types::DEFAULT_MAX_REMOTE_DEPTH);
        let mut results = Vec::new();
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();
        let mut visited_dirs: std::collections::HashSet<String> = std::collections::HashSet::new();
        visited_dirs.insert(String::new());
        queue.push_back((String::new(), 0));

        while let Some((rel_dir, depth)) = queue.pop_front() {
            if depth > eff_max_depth {
                continue;
            }
            let query_path = join_remote_paths(&root_rel, &rel_dir);
            let children = self.propfind_depth_one(&query_path)?;
            for (name, is_dir, size, modified_ms) in children {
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
        Ok(results)
    }

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        let url = self.build_url(full_rel_path, false);
        let resp = self
            .apply_auth(self.agent.get(&url))
            .call()
            .map_err(|e| format!("WebDAV 下载失败 ({url}): {e}"))?;
        let mut buf = Vec::new();
        resp.into_reader()
            .take(MAX_REMOTE_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("读取 WebDAV 文件失败: {e}"))?;
        if buf.len() as u64 > MAX_REMOTE_FILE_BYTES {
            return Err("远程文件体积超过 64 MB 限制 / Remote file exceeds 64 MB limit".into());
        }
        Ok(buf)
    }

    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
        // Ensure parent collections exist before PUT.
        let clean = normalize_remote_rel_path(full_rel_path);
        if let Some((parent, _)) = clean.rsplit_once('/') {
            let mut acc = String::new();
            for seg in parent.split('/') {
                acc = if acc.is_empty() {
                    seg.to_string()
                } else {
                    format!("{acc}/{seg}")
                };
                let _ = self.create_dir(&acc);
            }
        }
        let url = self.build_url(&clean, false);
        self.apply_auth(self.agent.put(&url))
            .set("Content-Type", "application/octet-stream")
            .send_bytes(data)
            .map_err(|e| format!("WebDAV 上传失败 ({url}): {e}"))?;
        Ok(())
    }

    fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
        let url = self.build_url(full_rel_path, true);
        match self.apply_auth(self.agent.request("MKCOL", &url)).call() {
            Ok(_) => Ok(()),
            // 405 Method Not Allowed commonly means collection already exists in WebDAV.
            Err(ureq::Error::Status(405, _)) => Ok(()),
            Err(e) => Err(format!("WebDAV 创建目录失败 ({url}): {e}")),
        }
    }

    fn delete_path(&self, full_rel_path: &str, is_dir: bool) -> Result<(), String> {
        let url = self.build_url(full_rel_path, is_dir);
        self.apply_auth(self.agent.delete(&url))
            .call()
            .map_err(|e| format!("WebDAV 删除失败 ({url}): {e}"))?;
        Ok(())
    }

    fn read_range(
        &self,
        rel_path: &str,
        offset: u64,
        max_len: usize,
    ) -> Result<RemoteRangeChunk, String> {
        let capped_len = max_len.min(MAX_REMOTE_RANGE_BYTES);
        if capped_len == 0 {
            return Ok(RemoteRangeChunk {
                bytes: Vec::new(),
                total_size: None,
                eof: false,
            });
        }
        let url = self.build_url(rel_path, false);
        let end_inclusive = offset.saturating_add((capped_len as u64).saturating_sub(1));
        let range_val = format!("bytes={offset}-{end_inclusive}");
        let resp = match self
            .apply_auth(self.agent.get(&url))
            .set("Range", &range_val)
            .call()
        {
            Ok(r) => r,
            Err(ureq::Error::Status(416, r)) => {
                let total_size = r
                    .header("Content-Range")
                    .and_then(parse_content_range)
                    .and_then(|p| p.total_size);
                return Ok(RemoteRangeChunk {
                    bytes: Vec::new(),
                    total_size,
                    eof: true,
                });
            }
            Err(e) => return Err(format!("WebDAV 分段下载失败 ({url}): {e}")),
        };
        read_http_range_response(resp, offset, capped_len, "WebDAV")
    }

    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        if offset == 0 {
            return self.read_bytes(full_rel_path);
        }
        let url = self.build_url(full_rel_path, false);
        let range_val = format!("bytes={offset}-");
        let resp = match self
            .apply_auth(self.agent.get(&url))
            .set("Range", &range_val)
            .call()
        {
            Ok(r) => r,
            Err(ureq::Error::Status(416, _)) => return Ok(Vec::new()),
            Err(e) => return Err(format!("WebDAV 断点下载失败 ({url}): {e}")),
        };
        let status = resp.status();
        let mut buf = Vec::new();
        resp.into_reader()
            .take(MAX_REMOTE_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("读取 WebDAV 断点文件失败: {e}"))?;
        if buf.len() as u64 > MAX_REMOTE_FILE_BYTES {
            return Err("远程文件体积超过 64 MB 限制 / Remote file exceeds 64 MB limit".into());
        }
        if status == 206 {
            Ok(buf)
        } else {
            let Ok(off) = usize::try_from(offset) else {
                return Ok(Vec::new());
            };
            if off >= buf.len() {
                Ok(Vec::new())
            } else {
                Ok(buf[off..].to_vec())
            }
        }
    }

    fn supports_byte_resume(&self) -> bool {
        true
    }

    fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        reject_ctl(old_path, "WebDAV old_path")?;
        reject_ctl(new_path, "WebDAV new_path")?;
        let old_clean = normalize_remote_rel_path(old_path);
        let new_clean = normalize_remote_rel_path(new_path);
        if old_clean.is_empty() || new_clean.is_empty() {
            return Err("WebDAV 重命名路径不能为空 / WebDAV rename paths cannot be empty".into());
        }
        if old_clean == new_clean {
            return Ok(());
        }
        if let Some((parent, _)) = new_clean.rsplit_once('/') {
            let mut acc = String::new();
            for seg in parent.split('/') {
                acc = if acc.is_empty() {
                    seg.to_string()
                } else {
                    format!("{acc}/{seg}")
                };
                let _ = self.create_dir(&acc);
            }
        }
        let src_url = self.build_url(&old_clean, false);
        let dst_url = self.build_url(&new_clean, false);
        self.apply_auth(self.agent.request("MOVE", &src_url))
            .set("Destination", &dst_url)
            .set("Overwrite", "T")
            .call()
            .map_err(|e| format!("WebDAV MOVE 重命名失败 ({src_url} -> {dst_url}): {e}"))?;
        Ok(())
    }

    fn set_mtime(&self, _path: &str, _unix_secs: i64) -> Result<(), String> {
        Ok(())
    }
}

pub(crate) fn percent_encode_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Ok(s), true) = (
                std::str::from_utf8(&bytes[i + 1..i + 3]),
                bytes[i + 1].is_ascii_hexdigit() && bytes[i + 2].is_ascii_hexdigit(),
            ) {
                if let Ok(v) = u8::from_str_radix(s, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn strip_url_origin(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
    {
        if let Some((_, path_part)) = rest.split_once('/') {
            return format!("/{}", path_part.split('?').next().unwrap_or(path_part));
        }
        return "/".into();
    }
    trimmed.split('?').next().unwrap_or(trimmed).to_string()
}

fn local_xml_name(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    s.rsplit(':').next().unwrap_or(&s).to_ascii_lowercase()
}

fn parse_webdav_multistatus(
    xml: &str,
    request_url: &str,
) -> Result<Vec<(String, bool, u64, i64)>, String> {
    let req_path = percent_decode(&strip_url_origin(request_url))
        .trim_end_matches('/')
        .to_string();
    let mut reader = Reader::from_str(xml);
    reader.trim_text(true);

    let mut items = Vec::new();
    let mut in_response = false;
    let mut cur_tag = String::new();
    let mut href = String::new();
    let mut is_dir = false;
    let mut size: u64 = 0;
    let mut modified_ms: i64 = 0;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let name = local_xml_name(e.name().as_ref());
                if name == "response" {
                    in_response = true;
                    href.clear();
                    is_dir = false;
                    size = 0;
                    modified_ms = 0;
                } else if in_response {
                    if name == "collection" {
                        is_dir = true;
                    }
                    cur_tag = name;
                }
            }
            Ok(Event::Empty(ref e)) => {
                if in_response && local_xml_name(e.name().as_ref()) == "collection" {
                    is_dir = true;
                }
            }
            Ok(Event::Text(ref e)) => {
                if in_response {
                    let txt = e.unescape().unwrap_or_default().trim().to_string();
                    match cur_tag.as_str() {
                        "href" => href.push_str(&txt),
                        "getcontentlength" => {
                            if let Ok(v) = txt.parse::<u64>() {
                                size = v;
                            }
                        }
                        "getlastmodified" => {
                            if let Ok(dt) = DateTime::parse_from_rfc2822(&txt)
                                .or_else(|_| DateTime::parse_from_rfc3339(&txt))
                            {
                                modified_ms = dt.timestamp_millis();
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let name = local_xml_name(e.name().as_ref());
                if name == "response" && in_response {
                    in_response = false;
                    let dec = percent_decode(&strip_url_origin(&href));
                    let trimmed = dec.trim_end_matches('/');
                    // Skip the directory itself
                    if trimmed != req_path && !trimmed.is_empty() {
                        let base_name = trimmed.rsplit('/').next().unwrap_or("").trim();
                        if crate::types::is_safe_remote_child_name(base_name) {
                            let dir_flag = is_dir || dec.ends_with('/');
                            items.push((base_name.to_string(), dir_flag, size, modified_ms));
                        }
                    }
                } else if cur_tag == name {
                    cur_tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("解析 WebDAV XML 失败: {e}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn webdav_propfind_get_put_and_delete_work_against_mock_server() {
        let store: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::from([(
            "/dav/hello.txt".to_string(),
            b"Hello WebDAV".to_vec(),
        )])));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let store_srv = Arc::clone(&store);

        std::thread::spawn(move || {
            for stream in listener.incoming().take(8).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let parts: Vec<&str> = first.split_whitespace().collect();
                if parts.len() < 2 {
                    continue;
                }
                let method = parts[0];
                let target = parts[1];
                let mut content_len = 0usize;
                let mut dest_header = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Content-Length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        } else if k.eq_ignore_ascii_case("Destination") {
                            dest_header = v.trim().to_string();
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    let _ = reader.read_exact(&mut body);
                }
                let mut sock = stream;
                match method {
                    "PROPFIND" => {
                        let guard = store_srv.lock().unwrap();
                        let mut responses = String::from(
                            "<d:response><d:href>/dav/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>",
                        );
                        for (k, v) in guard.iter() {
                            responses.push_str(&format!(
                                "<d:response><d:href>{k}</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>{}</d:getcontentlength><d:getlastmodified>Sun, 13 Dec 2026 10:00:00 GMT</d:getlastmodified></d:prop></d:propstat></d:response>",
                                v.len()
                            ));
                        }
                        let xml = format!(
                            "<?xml version=\"1.0\" encoding=\"utf-8\"?><d:multistatus xmlns:d=\"DAV:\">{responses}</d:multistatus>"
                        );
                        let resp = format!(
                            "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            xml.len(),
                            xml
                        );
                        let _ = sock.write_all(resp.as_bytes());
                    }
                    "GET" => {
                        let guard = store_srv.lock().unwrap();
                        if let Some(data) = guard.get(target) {
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                data.len()
                            );
                            let _ = sock.write_all(hdr.as_bytes());
                            let _ = sock.write_all(data);
                        } else {
                            let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        }
                    }
                    "PUT" => {
                        store_srv.lock().unwrap().insert(target.to_string(), body);
                        let _ = sock.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    "MOVE" => {
                        let dst_path = strip_url_origin(&dest_header);
                        let mut guard = store_srv.lock().unwrap();
                        if let Some(val) = guard.remove(target) {
                            guard.insert(dst_path, val);
                            let _ = sock.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        } else {
                            let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        }
                    }
                    "DELETE" => {
                        store_srv.lock().unwrap().remove(target);
                        let _ = sock.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    _ => {
                        let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            }
        });

        let profile = RemoteProfile {
            id: "wd1".into(),
            name: "Mock WebDAV".into(),
            protocol: RemoteProtocol::Webdav,
            host: format!("http://{addr}"),
            port: addr.port(),
            username: "admin".into(),
            base_path: "dav".into(),
            use_tls: false,
            path_style: true,
            has_secret: true,
            ..Default::default()
        };
        let secret = RemoteSecret {
            password: "pass".into(),
            ..Default::default()
        };
        let client = WebDavClient::new(&profile, &secret).unwrap();

        let listed = client.list_recursive("", None).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].rel_path, "hello.txt");
        assert_eq!(listed[0].size, 12);

        let content = client.read_bytes("hello.txt").unwrap();
        assert_eq!(content, b"Hello WebDAV");

        client.write_bytes("new.txt", b"Uploaded!").unwrap();
        assert_eq!(client.read_bytes("new.txt").unwrap(), b"Uploaded!");

        client.rename_entry("new.txt", "renamed.txt").unwrap();
        assert_eq!(client.read_bytes("renamed.txt").unwrap(), b"Uploaded!");
        client.set_mtime("renamed.txt", 1_700_000_000).unwrap();

        client.delete_path("renamed.txt", false).unwrap();
        assert!(client.read_bytes("renamed.txt").is_err());
    }

    #[test]
    fn webdav_read_range_handles_206_large_file_416_and_200_fallback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        std::thread::spawn(move || {
            let small = b"WebDavChunkTest";
            let huge_total: u64 = 180 * 1024 * 1024;
            for stream in listener.incoming().take(5).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let parts: Vec<&str> = first.split_whitespace().collect();
                if parts.len() < 2 {
                    continue;
                }
                let target = parts[1];
                let mut range_hdr = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Range") {
                            range_hdr = v.trim().to_string();
                        }
                    }
                }
                let mut sock = stream;
                if target == "/dav/plain200.bin" {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        small.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes());
                    let _ = sock.write_all(small);
                    continue;
                }
                let (start, end) = range_hdr
                    .strip_prefix("bytes=")
                    .and_then(|r| r.split_once('-'))
                    .and_then(|(s, e)| Some((s.parse::<u64>().ok()?, e.parse::<u64>().ok()?)))
                    .unwrap_or((0, 0));

                if target == "/dav/huge.bin" {
                    let clamped_end = end.min(huge_total - 1);
                    let len = (clamped_end - start + 1) as usize;
                    let payload: Vec<u8> = (0..len)
                        .map(|i| ((start + i as u64) % 199) as u8)
                        .collect();
                    let hdr = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{clamped_end}/{huge_total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes());
                    let _ = sock.write_all(&payload);
                } else {
                    let total = small.len() as u64;
                    if start >= total {
                        let resp = format!(
                            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        let _ = sock.write_all(resp.as_bytes());
                    } else {
                        let clamped_end = end.min(total - 1);
                        let slice = &small[start as usize..=clamped_end as usize];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{clamped_end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes());
                        let _ = sock.write_all(slice);
                    }
                }
            }
        });

        let profile = RemoteProfile {
            id: "wd-range".into(),
            name: "Mock WebDAV Range".into(),
            protocol: RemoteProtocol::Webdav,
            host: format!("http://{addr}"),
            port: addr.port(),
            base_path: "dav".into(),
            use_tls: false,
            ..Default::default()
        };
        let client = WebDavClient::new(&profile, &RemoteSecret::default()).unwrap();

        let c1 = client.read_range("doc.bin", 0, 6).unwrap();
        assert_eq!(c1.bytes, b"WebDav");
        assert_eq!(c1.total_size, Some(15));
        assert!(!c1.eof);

        let c2 = client.read_range("doc.bin", 6, 100).unwrap();
        assert_eq!(c2.bytes, b"ChunkTest");
        assert_eq!(c2.total_size, Some(15));
        assert!(c2.eof);

        let c3 = client.read_range("doc.bin", 40, 8).unwrap();
        assert!(c3.bytes.is_empty());
        assert_eq!(c3.total_size, Some(15));
        assert!(c3.eof);

        let huge_off = 120 * 1024 * 1024;
        let c4 = client.read_range("huge.bin", huge_off, 24).unwrap();
        assert_eq!(c4.total_size, Some(180 * 1024 * 1024));
        assert!(!c4.eof);
        let expected: Vec<u8> = (0..24).map(|i| ((huge_off + i) % 199) as u8).collect();
        assert_eq!(c4.bytes, expected);

        let c5 = client.read_range("plain200.bin", 6, 5).unwrap();
        assert_eq!(c5.bytes, b"Chunk");
        assert_eq!(c5.total_size, Some(15));
        assert!(!c5.eof);
    }
}
