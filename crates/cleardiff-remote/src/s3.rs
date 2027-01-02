//! Pure-Rust S3 & S3-Compatible (AWS S3, Aliyun OSS, Tencent COS, MinIO, R2) client
//! implementing official AWS Signature Version 4 (`AWS4-HMAC-SHA256`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::types::{
    join_remote_paths, normalize_remote_rel_path, parse_content_range, read_http_range_response,
    RemoteBackend, RemoteEntry, RemoteProfile, RemoteProtocol, RemoteRangeChunk, RemoteSecret,
    RemoteTestResult, MAX_REMOTE_ENTRIES, MAX_REMOTE_FILE_BYTES, MAX_REMOTE_RANGE_BYTES,
};
use crate::webdav::percent_encode_segment;

const MAX_S3_XML_BYTES: u64 = 8 * 1024 * 1024;
/// Payload threshold above which `S3Client::write_bytes` automatically streams via S3 Multipart Upload.
pub const S3_MULTIPART_THRESHOLD_BYTES: usize = 5 * 1024 * 1024;
/// Default chunk size (5 MiB — the minimum S3 multipart part size) for streaming uploads.
pub const S3_MULTIPART_PART_BYTES: usize = 5 * 1024 * 1024;
/// Maximum number of parts permitted by the S3 Multipart Upload specification.
pub const S3_MAX_MULTIPART_PARTS: usize = 10_000;

/// Alias for [`S3Client`] for callers referencing the S3 backend by role name.
pub type S3Backend = S3Client;

/// Metadata for one uploaded part in an S3 Multipart Upload session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3MultipartPart {
    pub part_number: usize,
    pub etag: String,
    pub size: usize,
}

/// Parsed fields from an S3 `<CompleteMultipartUploadResult>` XML response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3MultipartCompleteInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
}

/// Summary returned by [`S3Client::write_bytes_multipart`] and [`S3Client::write_reader_multipart`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3MultipartUploadResult {
    pub key: String,
    pub upload_id: String,
    pub total_bytes: u64,
    pub part_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
}

/// Plans `(byte_offset, byte_len)` slices for splitting `total_bytes` into S3 multipart chunks,
/// enforcing the 10,000-part S3 protocol limit.
pub fn plan_s3_multipart_chunks(
    total_bytes: usize,
    part_size: usize,
) -> Result<Vec<(usize, usize)>, String> {
    if part_size == 0 {
        return Err("S3 分片大小必须大于 0 / S3 multipart part_size must be positive".into());
    }
    if total_bytes == 0 {
        return Ok(vec![(0, 0)]);
    }
    let count = total_bytes.div_ceil(part_size);
    if count > S3_MAX_MULTIPART_PARTS {
        return Err(format!(
            "S3 分片数量 ({count}) 超过协议上限 ({S3_MAX_MULTIPART_PARTS}) / S3 multipart count exceeds {S3_MAX_MULTIPART_PARTS} parts"
        ));
    }
    let mut chunks = Vec::with_capacity(count);
    let mut offset = 0usize;
    while offset < total_bytes {
        let len = (total_bytes - offset).min(part_size);
        chunks.push((offset, len));
        offset += len;
    }
    Ok(chunks)
}

fn xml_escape_s3(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Builds the canonical S3 `CompleteMultipartUpload` XML payload, sorting parts by ascending
/// `part_number` and XML-escaping every `ETag`.
pub fn build_s3_complete_multipart_xml(parts: &[S3MultipartPart]) -> String {
    let mut sorted = parts.to_vec();
    sorted.sort_by_key(|p| p.part_number);
    let mut body =
        String::from(r#"<CompleteMultipartUpload xmlns="http://s3.amazonaws.com/doc/2006-03-01/">"#);
    for part in &sorted {
        body.push_str(&format!(
            "<Part><PartNumber>{}</PartNumber><ETag>{}</ETag></Part>",
            part.part_number,
            xml_escape_s3(&part.etag)
        ));
    }
    body.push_str("</CompleteMultipartUpload>");
    body
}

/// Parses an S3 `InitiateMultipartUploadResult` XML payload and returns the `UploadId`.
/// Detects S3 `<Error>` payloads cleanly.
pub fn parse_s3_initiate_multipart_xml(xml: &str) -> Result<String, String> {
    let mut reader = Reader::from_str(xml);
    reader.trim_text(true);
    let mut cur_tag = String::new();
    let mut in_error = false;
    let mut upload_id = String::new();
    let mut err_code = String::new();
    let mut err_msg = String::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let name = raw.rsplit(':').next().unwrap_or(&raw).to_string();
                if name == "Error" {
                    in_error = true;
                }
                cur_tag = name;
            }
            Ok(Event::Text(ref e)) => {
                let txt = e.unescape().unwrap_or_default().trim().to_string();
                if in_error {
                    match cur_tag.as_str() {
                        "Code" => err_code.push_str(&txt),
                        "Message" => err_msg.push_str(&txt),
                        _ => {}
                    }
                } else if cur_tag == "UploadId" {
                    upload_id.push_str(&txt);
                }
            }
            Ok(Event::End(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let name = raw.rsplit(':').next().unwrap_or(&raw);
                if cur_tag == name {
                    cur_tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("解析 S3 分片初始化 XML 失败: {e}")),
            _ => {}
        }
        buf.clear();
    }

    if in_error {
        return Err(format!(
            "S3 初始化分片上传返回错误 ({err_code}): {err_msg}"
        ));
    }
    if upload_id.is_empty() {
        return Err("S3 初始化分片上传未返回 UploadId / Missing UploadId in S3 XML response".into());
    }
    Ok(upload_id)
}

/// Parses an S3 `CompleteMultipartUploadResult` XML payload, also detecting inline HTTP 200
/// `<Error>` responses defined by the S3 Multipart Upload protocol.
pub fn parse_s3_complete_multipart_xml(xml: &str) -> Result<S3MultipartCompleteInfo, String> {
    let mut reader = Reader::from_str(xml);
    reader.trim_text(true);
    let mut cur_tag = String::new();
    let mut in_error = false;
    let mut err_code = String::new();
    let mut err_msg = String::new();
    let mut info = S3MultipartCompleteInfo::default();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let name = raw.rsplit(':').next().unwrap_or(&raw).to_string();
                if name == "Error" {
                    in_error = true;
                }
                cur_tag = name;
            }
            Ok(Event::Text(ref e)) => {
                let txt = e.unescape().unwrap_or_default().trim().to_string();
                if txt.is_empty() {
                    continue;
                }
                if in_error {
                    match cur_tag.as_str() {
                        "Code" => err_code.push_str(&txt),
                        "Message" => err_msg.push_str(&txt),
                        _ => {}
                    }
                } else {
                    match cur_tag.as_str() {
                        "Location" => info.location = Some(txt),
                        "Bucket" => info.bucket = Some(txt),
                        "Key" => info.key = Some(txt),
                        "ETag" => info.etag = Some(txt),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let name = raw.rsplit(':').next().unwrap_or(&raw);
                if cur_tag == name {
                    cur_tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("解析 S3 分片合并 XML 失败: {e}")),
            _ => {}
        }
        buf.clear();
    }

    if in_error {
        return Err(format!("S3 合并分片返回错误 ({err_code}): {err_msg}"));
    }
    Ok(info)
}

fn reject_ctl(val: &str, label: &str) -> Result<(), String> {
    if val.chars().any(|c| matches!(c, '\r' | '\n' | '\0')) {
        return Err(format!("{label} 包含非法控制字符 / {label} contains disallowed control characters"));
    }
    Ok(())
}

type S3ListPage = (Vec<(String, u64, i64)>, Option<String>);

pub struct S3Client {
    endpoint: String,
    host_header: String,
    bucket: String,
    region: String,
    base_prefix: String,
    access_key: String,
    secret_key: String,
    session_token: String,
    path_style: bool,
    agent: ureq::Agent,
}

impl S3Client {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        let bucket = profile.bucket.trim().to_string();
        if bucket.is_empty() {
            return Err("S3 存储桶名称 (Bucket) 不能为空 / S3 bucket name is required".into());
        }
        reject_ctl(&bucket, "S3 bucket")?;
        if bucket.len() > 255
            || bucket.contains("..")
            || !bucket
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(
                "S3 存储桶名称包含非法字符（仅允许字母、数字、.、_、-） / Invalid S3 bucket name"
                    .into(),
            );
        }
        let region = if profile.region.trim().is_empty() {
            "us-east-1".to_string()
        } else {
            profile.region.trim().to_string()
        };
        reject_ctl(&region, "S3 region")?;
        if region.len() > 64
            || !region
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("S3 区域名称 (Region) 格式无效 / Invalid S3 region".into());
        }
        let raw_host = profile.host.trim();
        reject_ctl(raw_host, "S3 endpoint")?;
        reject_ctl(&profile.username, "S3 access key")?;
        if profile
            .username
            .trim()
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '/' | ',' | '@'))
        {
            return Err("S3 Access Key 包含非法字符 / Invalid S3 access key".into());
        }
        reject_ctl(&secret.password, "S3 secret key")?;
        reject_ctl(&secret.session_token, "S3 session token")?;
        if raw_host
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '@' | '?' | '#'))
        {
            return Err("S3 端点地址包含非法字符 / Invalid S3 endpoint host".into());
        }
        let endpoint = if raw_host.is_empty() {
            format!("https://s3.{region}.amazonaws.com")
        } else if raw_host.starts_with("http://") || raw_host.starts_with("https://") {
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

        let host_only = endpoint
            .strip_prefix("https://")
            .or_else(|| endpoint.strip_prefix("http://"))
            .unwrap_or(&endpoint)
            .split('/')
            .next()
            .unwrap_or("")
            .to_string();
        if host_only.is_empty() || host_only.contains('@') {
            return Err("S3 端点主机无效 / Invalid S3 endpoint host".into());
        }
        let (final_endpoint, host_header) = if profile.path_style {
            (endpoint.clone(), host_only)
        } else {
            let scheme = if endpoint.starts_with("http://") {
                "http"
            } else {
                "https"
            };
            let vhost = format!("{bucket}.{host_only}");
            (format!("{scheme}://{vhost}"), vhost)
        };

        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(12))
            .timeout_read(Duration::from_secs(30))
            .timeout_write(Duration::from_secs(30))
            .user_agent("ClearDiff-S3/1.5")
            .build();

        Ok(Self {
            endpoint: final_endpoint,
            host_header,
            bucket,
            region,
            base_prefix: normalize_remote_rel_path(&profile.base_path),
            access_key: profile.username.trim().to_string(),
            secret_key: secret.password.clone(),
            session_token: secret.session_token.clone(),
            path_style: profile.path_style,
            agent,
        })
    }

    fn canonical_uri(&self, object_key: Option<&str>) -> String {
        let mut parts = Vec::new();
        if self.path_style {
            parts.push(percent_encode_segment(&self.bucket));
        }
        if let Some(key) = object_key {
            let clean = normalize_remote_rel_path(key);
            if !clean.is_empty() {
                for seg in clean.split('/') {
                    parts.push(percent_encode_segment(seg));
                }
            }
        }
        if parts.is_empty() {
            "/".into()
        } else {
            format!("/{}", parts.join("/"))
        }
    }

    fn signed_request(
        &self,
        method: &str,
        object_key: Option<&str>,
        query_pairs: &[(&str, &str)],
        payload: &[u8],
    ) -> Result<ureq::Request, String> {
        self.signed_request_with_headers(method, object_key, query_pairs, &[], payload)
    }

    fn signed_request_with_headers(
        &self,
        method: &str,
        object_key: Option<&str>,
        query_pairs: &[(&str, &str)],
        extra_headers: &[(&str, &str)],
        payload: &[u8],
    ) -> Result<ureq::Request, String> {
        let uri = self.canonical_uri(object_key);
        let mut sorted_q: Vec<(String, String)> = query_pairs
            .iter()
            .map(|(k, v)| (percent_encode_segment(k), percent_encode_segment(v)))
            .collect();
        sorted_q.sort();
        let canonical_qs = sorted_q
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");

        let url = if canonical_qs.is_empty() {
            format!("{}{}", self.endpoint, uri)
        } else {
            format!("{}{}?{}", self.endpoint, uri, canonical_qs)
        };

        let mut req = self.agent.request(method, &url);
        let payload_hash = sha256_hex(payload);
        let now = Utc::now();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let date_stamp = now.format("%Y%m%d").to_string();

        let mut header_map: BTreeMap<String, String> = BTreeMap::new();
        header_map.insert("host".to_string(), self.host_header.clone());
        header_map.insert("x-amz-content-sha256".to_string(), payload_hash.clone());
        header_map.insert("x-amz-date".to_string(), amz_date.clone());
        if !self.session_token.is_empty() {
            header_map.insert("x-amz-security-token".to_string(), self.session_token.clone());
        }
        for (k, v) in extra_headers {
            header_map.insert(k.to_ascii_lowercase(), v.trim().to_string());
        }

        req = req
            .set("Host", &self.host_header)
            .set("x-amz-content-sha256", &payload_hash)
            .set("x-amz-date", &amz_date);
        if !self.session_token.is_empty() {
            req = req.set("x-amz-security-token", &self.session_token);
        }
        for (k, v) in extra_headers {
            req = req.set(k, v);
        }

        if !self.access_key.is_empty() && !self.secret_key.is_empty() {
            let mut canonical_headers = String::new();
            let mut signed_keys = Vec::with_capacity(header_map.len());
            for (k, v) in &header_map {
                canonical_headers.push_str(k);
                canonical_headers.push(':');
                canonical_headers.push_str(v);
                canonical_headers.push('\n');
                signed_keys.push(k.as_str());
            }
            let signed_headers = signed_keys.join(";");

            let canonical_request = format!(
                "{}\n{}\n{}\n{}\n{}\n{}",
                method.to_uppercase(),
                uri,
                canonical_qs,
                canonical_headers,
                signed_headers,
                payload_hash
            );
            let credential_scope = format!("{date_stamp}/{}/s3/aws4_request", self.region);
            let string_to_sign = format!(
                "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
                sha256_hex(canonical_request.as_bytes())
            );
            let signing_key = derive_sigv4_key(&self.secret_key, &date_stamp, &self.region, "s3");
            let signature = hex_lower(&hmac_sha256(&signing_key, string_to_sign.as_bytes()));
            let auth = format!(
                "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
                self.access_key, credential_scope, signed_headers, signature
            );
            req = req.set("Authorization", &auth);
        }

        Ok(req)
    }

    fn list_page(
        &self,
        prefix: &str,
        continuation_token: Option<&str>,
        max_keys: usize,
    ) -> Result<S3ListPage, String> {
        let max_s = max_keys.to_string();
        let mut q: Vec<(&str, &str)> = vec![("list-type", "2"), ("max-keys", &max_s)];
        if !prefix.is_empty() {
            q.push(("prefix", prefix));
        }
        if let Some(tok) = continuation_token {
            q.push(("continuation-token", tok));
        }
        let req = self.signed_request("GET", None, &q, b"")?;
        let resp = req.call().map_err(|e| format!("S3 ListObjectsV2 失败: {e}"))?;
        let mut xml_buf = Vec::new();
        resp.into_reader()
            .take(MAX_S3_XML_BYTES + 1)
            .read_to_end(&mut xml_buf)
            .map_err(|e| format!("读取 S3 响应失败: {e}"))?;
        if xml_buf.len() as u64 > MAX_S3_XML_BYTES {
            return Err("S3 列表响应超过 8 MB 安全上限 / S3 ListObjectsV2 response exceeds 8 MB limit".into());
        }
        let xml = String::from_utf8_lossy(&xml_buf);
        parse_s3_list_xml(&xml)
    }

    fn initiate_multipart(&self, key: &str) -> Result<String, String> {
        let init_req = self.signed_request("POST", Some(key), &[("uploads", "")], b"")?;
        let init_resp = init_req
            .call()
            .map_err(|e| format!("S3 初始化分片上传失败 ({key}): {e}"))?;
        let mut init_xml = Vec::new();
        init_resp
            .into_reader()
            .take(1024 * 1024)
            .read_to_end(&mut init_xml)
            .map_err(|e| format!("读取 S3 分片初始化响应失败: {e}"))?;
        parse_s3_initiate_multipart_xml(&String::from_utf8_lossy(&init_xml))
    }

    fn upload_part(
        &self,
        key: &str,
        upload_id: &str,
        part_number: usize,
        chunk: &[u8],
    ) -> Result<S3MultipartPart, String> {
        let part_s = part_number.to_string();
        let part_req = self
            .signed_request(
                "PUT",
                Some(key),
                &[("partNumber", &part_s), ("uploadId", upload_id)],
                chunk,
            )?
            .set("Content-Type", "application/octet-stream");
        let resp = part_req
            .send_bytes(chunk)
            .map_err(|e| format!("S3 分片 #{part_number} 上传失败 ({key}): {e}"))?;
        let etag = resp
            .header("etag")
            .or_else(|| resp.header("ETag"))
            .unwrap_or("")
            .trim()
            .to_string();
        if etag.is_empty() {
            return Err(format!(
                "S3 分片 #{part_number} 上传成功但缺少 ETag 响应头 ({key})"
            ));
        }
        Ok(S3MultipartPart {
            part_number,
            etag,
            size: chunk.len(),
        })
    }

    fn complete_multipart(
        &self,
        key: &str,
        upload_id: &str,
        parts: &[S3MultipartPart],
    ) -> Result<S3MultipartCompleteInfo, String> {
        let body = build_s3_complete_multipart_xml(parts);
        let complete_req = self
            .signed_request("POST", Some(key), &[("uploadId", upload_id)], body.as_bytes())?
            .set("Content-Type", "application/xml");
        let resp = complete_req
            .send_bytes(body.as_bytes())
            .map_err(|e| format!("S3 合并分片失败 ({key}): {e}"))?;
        let mut resp_xml = Vec::new();
        resp.into_reader()
            .take(1024 * 1024)
            .read_to_end(&mut resp_xml)
            .map_err(|e| format!("读取 S3 合并分片响应失败: {e}"))?;
        if resp_xml.is_empty() {
            return Ok(S3MultipartCompleteInfo::default());
        }
        parse_s3_complete_multipart_xml(&String::from_utf8_lossy(&resp_xml))
    }

    fn abort_multipart(&self, key: &str, upload_id: &str) {
        if let Ok(req) = self.signed_request("DELETE", Some(key), &[("uploadId", upload_id)], b"") {
            let _ = req.call();
        }
    }

    /// Streams `data` to S3 using real Multipart Upload (`POST ?uploads` -> `PUT ?partNumber=N&uploadId=...`
    /// -> `POST ?uploadId=...`), chunked in 5 MiB parts, automatically aborting (`DELETE ?uploadId=...`)
    /// on any part or completion failure so no orphaned parts leak.
    pub fn write_bytes_multipart(
        &self,
        full_rel_path: &str,
        data: &[u8],
    ) -> Result<S3MultipartUploadResult, String> {
        self.write_bytes_multipart_with_part_size(full_rel_path, data, S3_MULTIPART_PART_BYTES)
    }

    /// Internal/configurable-chunk-size variant of [`Self::write_bytes_multipart`].
    pub fn write_bytes_multipart_with_part_size(
        &self,
        full_rel_path: &str,
        data: &[u8],
        part_size: usize,
    ) -> Result<S3MultipartUploadResult, String> {
        let key = join_remote_paths(&self.base_prefix, full_rel_path);
        if key.is_empty() {
            return Err("S3 对象键不能为空 / S3 object key cannot be empty".into());
        }
        let plan = plan_s3_multipart_chunks(data.len(), part_size)?;
        let upload_id = self.initiate_multipart(&key)?;

        let mut completed_parts = Vec::with_capacity(plan.len());
        for (idx, &(offset, len)) in plan.iter().enumerate() {
            let part_number = idx + 1;
            let chunk = &data[offset..offset + len];
            match self.upload_part(&key, &upload_id, part_number, chunk) {
                Ok(part) => completed_parts.push(part),
                Err(err) => {
                    self.abort_multipart(&key, &upload_id);
                    return Err(err);
                }
            }
        }

        let complete_info = match self.complete_multipart(&key, &upload_id, &completed_parts) {
            Ok(info) => info,
            Err(err) => {
                self.abort_multipart(&key, &upload_id);
                return Err(err);
            }
        };

        Ok(S3MultipartUploadResult {
            key,
            upload_id,
            total_bytes: data.len() as u64,
            part_count: completed_parts.len(),
            etag: complete_info.etag,
        })
    }

    /// Streams an arbitrary [`Read`] source to S3 in bounded `part_size` chunks (defaulting to
    /// 5 MiB when `part_size == 0`) without buffering the full payload in memory, aborting the
    /// multipart upload on any read, part-upload, or completion error.
    pub fn write_reader_multipart<R: Read>(
        &self,
        full_rel_path: &str,
        mut reader: R,
        part_size: usize,
    ) -> Result<S3MultipartUploadResult, String> {
        let key = join_remote_paths(&self.base_prefix, full_rel_path);
        if key.is_empty() {
            return Err("S3 对象键不能为空 / S3 object key cannot be empty".into());
        }
        let eff_part_size = if part_size == 0 {
            S3_MULTIPART_PART_BYTES
        } else {
            part_size
        };
        let upload_id = self.initiate_multipart(&key)?;
        let mut completed_parts: Vec<S3MultipartPart> = Vec::new();
        let mut total_bytes: u64 = 0;
        let mut part_buf = vec![0u8; eff_part_size];

        loop {
            let mut filled = 0usize;
            while filled < eff_part_size {
                match reader.read(&mut part_buf[filled..eff_part_size]) {
                    Ok(0) => break,
                    Ok(n) => filled += n,
                    Err(e) => {
                        self.abort_multipart(&key, &upload_id);
                        return Err(format!("读取待上传分片数据失败 ({key}): {e}"));
                    }
                }
            }
            if filled == 0 && !completed_parts.is_empty() {
                break;
            }
            let part_number = completed_parts.len() + 1;
            if part_number > S3_MAX_MULTIPART_PARTS {
                self.abort_multipart(&key, &upload_id);
                return Err(format!(
                    "S3 分片数量超过协议上限 ({S3_MAX_MULTIPART_PARTS}) / S3 multipart count exceeded"
                ));
            }
            match self.upload_part(&key, &upload_id, part_number, &part_buf[..filled]) {
                Ok(part) => {
                    total_bytes = total_bytes.saturating_add(filled as u64);
                    completed_parts.push(part);
                }
                Err(err) => {
                    self.abort_multipart(&key, &upload_id);
                    return Err(err);
                }
            }
            if filled < eff_part_size {
                break;
            }
        }

        let complete_info = match self.complete_multipart(&key, &upload_id, &completed_parts) {
            Ok(info) => info,
            Err(err) => {
                self.abort_multipart(&key, &upload_id);
                return Err(err);
            }
        };

        Ok(S3MultipartUploadResult {
            key,
            upload_id,
            total_bytes,
            part_count: completed_parts.len(),
            etag: complete_info.etag,
        })
    }
}

impl RemoteBackend for S3Client {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        let joined = join_remote_paths(&self.base_prefix, sub_path);
        let prefix = if joined.is_empty() {
            String::new()
        } else {
            format!("{joined}/")
        };
        let (items, _) = self.list_page(&prefix, None, 20)?;
        Ok(RemoteTestResult {
            ok: true,
            protocol: RemoteProtocol::S3,
            summary: format!("S3 ({}) 连接成功（采样 {} 个对象）", self.bucket, items.len()),
            sample_entries: items.len(),
        })
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        let joined = join_remote_paths(&self.base_prefix, sub_path);
        let prefix = if joined.is_empty() {
            String::new()
        } else {
            format!("{joined}/")
        };
        let mut out = Vec::new();
        let mut seen_dirs: BTreeSet<String> = BTreeSet::new();
        let mut seen_tokens: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut next_token: Option<String> = None;
        const MAX_S3_PAGES: usize = 500;
        let mut pages = 0usize;

        loop {
            if pages >= MAX_S3_PAGES {
                break;
            }
            pages += 1;
            let (objects, cont) = self.list_page(&prefix, next_token.as_deref(), 1000)?;
            for (key, size, modified_ms) in objects {
                let rel_raw = if !prefix.is_empty() {
                    key.strip_prefix(&prefix).unwrap_or(&key)
                } else {
                    &key
                };
                let is_dir_marker = rel_raw.ends_with('/');
                let rel = normalize_remote_rel_path(rel_raw);
                if rel.is_empty() {
                    continue;
                }
                let depth = rel.matches('/').count();
                if let Some(md) = max_depth {
                    if depth > md {
                        continue;
                    }
                }
                // Synthesize virtual parent directories so Folder Compare tree hierarchy works identically.
                let segs: Vec<&str> = rel.split('/').collect();
                for i in 0..segs.len().saturating_sub(if is_dir_marker { 0 } else { 1 }) {
                    let dir_rel = segs[..=i].join("/");
                    if seen_dirs.insert(dir_rel.clone()) {
                        out.push(RemoteEntry {
                            rel_path: dir_rel,
                            is_dir: true,
                            size: 0,
                            modified_ms,
                        });
                    }
                }
                if !is_dir_marker {
                    out.push(RemoteEntry {
                        rel_path: rel,
                        is_dir: false,
                        size,
                        modified_ms,
                    });
                }
                if out.len() >= MAX_REMOTE_ENTRIES {
                    break;
                }
            }
            if out.len() >= MAX_REMOTE_ENTRIES {
                break;
            }
            match cont {
                Some(tok) if !tok.is_empty() && seen_tokens.insert(tok.clone()) => {
                    next_token = Some(tok);
                }
                _ => break,
            }
        }
        Ok(out)
    }

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        let key = join_remote_paths(&self.base_prefix, full_rel_path);
        let req = self.signed_request("GET", Some(&key), &[], b"")?;
        let resp = req
            .call()
            .map_err(|e| format!("S3 GetObject 失败 ({key}): {e}"))?;
        let mut buf = Vec::new();
        resp.into_reader()
            .take(MAX_REMOTE_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("读取 S3 对象失败: {e}"))?;
        if buf.len() as u64 > MAX_REMOTE_FILE_BYTES {
            return Err("S3 对象体积超过 64 MB 限制 / S3 object exceeds 64 MB limit".into());
        }
        Ok(buf)
    }

    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
        if data.len() > S3_MULTIPART_THRESHOLD_BYTES {
            self.write_bytes_multipart(full_rel_path, data)?;
            return Ok(());
        }
        let key = join_remote_paths(&self.base_prefix, full_rel_path);
        let req = self
            .signed_request("PUT", Some(&key), &[], data)?
            .set("Content-Type", "application/octet-stream");
        req.send_bytes(data)
            .map_err(|e| format!("S3 PutObject 失败 ({key}): {e}"))?;
        Ok(())
    }

    fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
        // S3 uses virtual prefixes; create a 0-byte trailing-slash directory marker object.
        let key = format!("{}/", join_remote_paths(&self.base_prefix, full_rel_path));
        let req = self.signed_request("PUT", Some(&key), &[], b"")?;
        req.send_bytes(b"")
            .map_err(|e| format!("S3 创建目录占位对象失败 ({key}): {e}"))?;
        Ok(())
    }

    fn delete_path(&self, full_rel_path: &str, _is_dir: bool) -> Result<(), String> {
        let key = join_remote_paths(&self.base_prefix, full_rel_path);
        let req = self.signed_request("DELETE", Some(&key), &[], b"")?;
        req.call()
            .map_err(|e| format!("S3 DeleteObject 失败 ({key}): {e}"))?;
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
        let key = join_remote_paths(&self.base_prefix, rel_path);
        let end_inclusive = offset.saturating_add((capped_len as u64).saturating_sub(1));
        let range_val = format!("bytes={offset}-{end_inclusive}");
        let req = self.signed_request_with_headers(
            "GET",
            Some(&key),
            &[],
            &[("Range", &range_val)],
            b"",
        )?;
        let resp = match req.call() {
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
            Err(e) => return Err(format!("S3 Range GetObject 失败 ({key}): {e}")),
        };
        read_http_range_response(resp, offset, capped_len, "S3")
    }

    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        if offset == 0 {
            return self.read_bytes(full_rel_path);
        }
        let key = join_remote_paths(&self.base_prefix, full_rel_path);
        let range_val = format!("bytes={offset}-");
        let req = self
            .signed_request("GET", Some(&key), &[], b"")?
            .set("Range", &range_val);
        let resp = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(416, _)) => return Ok(Vec::new()),
            Err(e) => return Err(format!("S3 Range GetObject 失败 ({key}): {e}")),
        };
        let status = resp.status();
        let mut buf = Vec::new();
        resp.into_reader()
            .take(MAX_REMOTE_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("读取 S3 断点对象失败: {e}"))?;
        if buf.len() as u64 > MAX_REMOTE_FILE_BYTES {
            return Err("S3 对象体积超过 64 MB 限制 / S3 object exceeds 64 MB limit".into());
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
        reject_ctl(old_path, "S3 old_path")?;
        reject_ctl(new_path, "S3 new_path")?;
        let old_key = join_remote_paths(&self.base_prefix, old_path);
        let new_key = join_remote_paths(&self.base_prefix, new_path);
        if old_key.is_empty() || new_key.is_empty() {
            return Err("S3 重命名对象键不能为空 / S3 rename keys cannot be empty".into());
        }
        if old_key == new_key {
            return Ok(());
        }
        let encoded_old = old_key
            .split('/')
            .map(percent_encode_segment)
            .collect::<Vec<_>>()
            .join("/");
        let copy_source = format!("/{}/{}", percent_encode_segment(&self.bucket), encoded_old);
        let req = self.signed_request_with_headers(
            "PUT",
            Some(&new_key),
            &[],
            &[("x-amz-copy-source", &copy_source)],
            b"",
        )?;
        req.send_bytes(b"")
            .map_err(|e| format!("S3 CopyObject 重命名失败 ({old_key} -> {new_key}): {e}"))?;
        self.delete_path(old_path, false)
    }

    fn set_mtime(&self, _path: &str, _unix_secs: i64) -> Result<(), String> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust AWS Shared Credentials & Config Profile Helper (~/.aws/*)
// ---------------------------------------------------------------------------

const MAX_AWS_CONFIG_BYTES: u64 = 2 * 1024 * 1024;

/// IAM credentials and region loaded from `~/.aws/credentials` and `~/.aws/config`.
/// Custom `Debug` redacts `secret_access_key` and `session_token`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwsProfileCredentials {
    pub profile: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint_url: Option<String>,
}

impl fmt::Debug for AwsProfileCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AwsProfileCredentials")
            .field("profile", &self.profile)
            .field("access_key_id", &self.access_key_id)
            .field(
                "secret_access_key",
                &if self.secret_access_key.is_empty() {
                    ""
                } else {
                    "[REDACTED]"
                },
            )
            .field(
                "session_token",
                &self.session_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("region", &self.region)
            .field("endpoint_url", &self.endpoint_url)
            .finish()
    }
}

fn parse_ini_sections(content: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut sections: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[') {
            if let Some(name) = rest.strip_suffix(']') {
                current = Some(name.trim().to_string());
                continue;
            }
        }
        if let (Some(ref sec), Some((k, v))) = (&current, trimmed.split_once('=')) {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if !key.is_empty() && !val.is_empty() {
                sections.entry(sec.clone()).or_default().insert(key, val);
            }
        }
    }
    sections
}

/// Parses an IAM profile from raw AWS `credentials` and `config` INI text contents.
pub fn parse_aws_credentials_profile(
    credentials_ini: Option<&str>,
    config_ini: Option<&str>,
    profile_name: &str,
) -> Option<AwsProfileCredentials> {
    let target = profile_name.trim();
    let eff_profile = if target.is_empty() { "default" } else { target };

    let mut creds = AwsProfileCredentials {
        profile: eff_profile.to_string(),
        ..Default::default()
    };

    if let Some(cfg_str) = config_ini {
        let secs = parse_ini_sections(cfg_str);
        let cfg_key = if eff_profile == "default" {
            "default".to_string()
        } else {
            format!("profile {eff_profile}")
        };
        if let Some(map) = secs.get(&cfg_key).or_else(|| secs.get(eff_profile)) {
            if let Some(v) = map.get("region") {
                creds.region = Some(v.clone());
            }
            if let Some(v) = map.get("endpoint_url") {
                creds.endpoint_url = Some(v.clone());
            }
            if let Some(v) = map.get("aws_access_key_id") {
                creds.access_key_id = v.clone();
            }
            if let Some(v) = map.get("aws_secret_access_key") {
                creds.secret_access_key = v.clone();
            }
            if let Some(v) = map.get("aws_session_token") {
                creds.session_token = Some(v.clone());
            }
        }
    }

    if let Some(cred_str) = credentials_ini {
        let secs = parse_ini_sections(cred_str);
        if let Some(map) = secs.get(eff_profile) {
            if let Some(v) = map.get("aws_access_key_id") {
                creds.access_key_id = v.clone();
            }
            if let Some(v) = map.get("aws_secret_access_key") {
                creds.secret_access_key = v.clone();
            }
            if let Some(v) = map.get("aws_session_token") {
                creds.session_token = Some(v.clone());
            }
            if let Some(v) = map.get("region") {
                creds.region = Some(v.clone());
            }
            if let Some(v) = map.get("endpoint_url") {
                creds.endpoint_url = Some(v.clone());
            }
        }
    }

    if creds.access_key_id.is_empty() && creds.secret_access_key.is_empty() && creds.region.is_none()
    {
        None
    } else {
        Some(creds)
    }
}

fn aws_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn read_aws_file_bounded(path: &std::path::Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_AWS_CONFIG_BYTES).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Loads IAM credentials and region settings for `profile_name` from `~/.aws/credentials`
/// (or `AWS_SHARED_CREDENTIALS_FILE`) and `~/.aws/config` (or `AWS_CONFIG_FILE`).
pub fn load_aws_credentials_profile(profile_name: &str) -> Option<AwsProfileCredentials> {
    let home = aws_home_dir();
    let creds_path = std::env::var_os("AWS_SHARED_CREDENTIALS_FILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".aws").join("credentials")));
    let cfg_path = std::env::var_os("AWS_CONFIG_FILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".aws").join("config")));

    let creds_str = creds_path.as_deref().and_then(read_aws_file_bounded);
    let cfg_str = cfg_path.as_deref().and_then(read_aws_file_bounded);
    parse_aws_credentials_profile(creds_str.as_deref(), cfg_str.as_deref(), profile_name)
}

pub(crate) fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let h = Sha256::digest(key);
        k_block[..32].copy_from_slice(&h);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut i_pad = [0x36u8; 64];
    let mut o_pad = [0x5cu8; 64];
    for i in 0..64 {
        i_pad[i] ^= k_block[i];
        o_pad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(i_pad);
    inner.update(data);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(o_pad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn derive_sigv4_key(secret_key: &str, date_stamp: &str, region: &str, service: &str) -> [u8; 32] {
    let k_date = hmac_sha256(format!("AWS4{secret_key}").as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    hmac_sha256(&k_service, b"aws4_request")
}

fn sha256_hex(data: &[u8]) -> String {
    hex_lower(&Sha256::digest(data))
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_s3_list_xml(xml: &str) -> Result<S3ListPage, String> {
    let mut reader = Reader::from_str(xml);
    reader.trim_text(true);
    let mut items = Vec::new();
    let mut in_contents = false;
    let mut cur_tag = String::new();
    let mut key = String::new();
    let mut size = 0u64;
    let mut modified_ms = 0i64;
    let mut is_truncated = false;
    let mut next_token = String::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let name = raw.rsplit(':').next().unwrap_or(&raw).to_string();
                if name == "Contents" {
                    in_contents = true;
                    key.clear();
                    size = 0;
                    modified_ms = 0;
                } else {
                    cur_tag = name;
                }
            }
            Ok(Event::Text(ref e)) => {
                let txt = e.unescape().unwrap_or_default().trim().to_string();
                if in_contents {
                    match cur_tag.as_str() {
                        "Key" => key.push_str(&txt),
                        "Size" => {
                            if let Ok(v) = txt.parse::<u64>() {
                                size = v;
                            }
                        }
                        "LastModified" => {
                            if let Ok(dt) = DateTime::parse_from_rfc3339(&txt) {
                                modified_ms = dt.timestamp_millis();
                            }
                        }
                        _ => {}
                    }
                } else {
                    match cur_tag.as_str() {
                        "IsTruncated" => is_truncated = txt.eq_ignore_ascii_case("true"),
                        "NextContinuationToken" => next_token.push_str(&txt),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let name = raw.rsplit(':').next().unwrap_or(&raw);
                if name == "Contents" && in_contents {
                    in_contents = false;
                    if !key.is_empty() {
                        items.push((key.clone(), size, modified_ms));
                    }
                } else if cur_tag == name {
                    cur_tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("解析 S3 XML 响应失败: {e}")),
            _ => {}
        }
        buf.clear();
    }
    let token = if is_truncated && !next_token.is_empty() {
        Some(next_token)
    } else {
        None
    };
    Ok((items, token))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn s3_sigv4_list_get_put_delete_work_against_mock_s3_server() {
        let store: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::from([(
            "releases/v1/app.conf".to_string(),
            b"mode=prod\n".to_vec(),
        )])));
        let saw_sigv4 = Arc::new(Mutex::new(false));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let store_srv = Arc::clone(&store);
        let saw_srv = Arc::clone(&saw_sigv4);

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
                let mut copy_source = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Content-Length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        } else if k.eq_ignore_ascii_case("x-amz-copy-source") {
                            copy_source = v.trim().to_string();
                        } else if k.eq_ignore_ascii_case("Authorization")
                            && v.trim().starts_with("AWS4-HMAC-SHA256 Credential=AKIDTEST/")
                        {
                            *saw_srv.lock().unwrap() = true;
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    let _ = reader.read_exact(&mut body);
                }
                let mut sock = stream;
                let path_only = target.split('?').next().unwrap_or(target);
                let key = path_only.strip_prefix("/my-bucket/").unwrap_or("");
                if method == "GET" && target.contains("list-type=2") {
                    let guard = store_srv.lock().unwrap();
                    let mut contents = String::new();
                    for (k, v) in guard.iter() {
                        contents.push_str(&format!(
                            "<Contents><Key>{k}</Key><Size>{}</Size><LastModified>2026-12-13T10:00:00Z</LastModified></Contents>",
                            v.len()
                        ));
                    }
                    let xml = format!(
                        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult><IsTruncated>false</IsTruncated>{contents}</ListBucketResult>"
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        xml.len(),
                        xml
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if method == "GET" {
                    let guard = store_srv.lock().unwrap();
                    if let Some(data) = guard.get(key) {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes());
                        let _ = sock.write_all(data);
                    } else {
                        let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                } else if method == "PUT" {
                    if !copy_source.is_empty() {
                        let src_key = copy_source.strip_prefix("/my-bucket/").unwrap_or("");
                        let mut guard = store_srv.lock().unwrap();
                        if let Some(src_val) = guard.get(src_key).cloned() {
                            guard.insert(key.to_string(), src_val);
                            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        } else {
                            let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        }
                    } else {
                        store_srv.lock().unwrap().insert(key.to_string(), body);
                        let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                } else if method == "DELETE" {
                    store_srv.lock().unwrap().remove(key);
                    let _ = sock.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
            }
        });

        let profile = RemoteProfile {
            id: "s3test".into(),
            name: "Mock S3".into(),
            protocol: RemoteProtocol::S3,
            host: format!("http://{addr}"),
            port: addr.port(),
            username: "AKIDTEST".into(),
            base_path: "releases".into(),
            bucket: "my-bucket".into(),
            region: "cn-beijing".into(),
            use_tls: false,
            path_style: true,
            has_secret: true,
            ..Default::default()
        };
        let secret = RemoteSecret {
            password: "SUPERSECRETKEY".into(),
            ..Default::default()
        };
        let client = S3Client::new(&profile, &secret).unwrap();

        let entries = client.list_recursive("", None).unwrap();
        assert!(*saw_sigv4.lock().unwrap(), "Expected AWS4-HMAC-SHA256 header");
        assert!(entries.iter().any(|e| e.rel_path == "v1" && e.is_dir));
        assert!(entries
            .iter()
            .any(|e| e.rel_path == "v1/app.conf" && !e.is_dir && e.size == 10));

        assert_eq!(client.read_bytes("v1/app.conf").unwrap(), b"mode=prod\n");
        client.write_bytes("v1/new.conf", b"ok=1").unwrap();
        assert_eq!(client.read_bytes("v1/new.conf").unwrap(), b"ok=1");
        client.rename_entry("v1/new.conf", "v1/moved.conf").unwrap();
        assert_eq!(client.read_bytes("v1/moved.conf").unwrap(), b"ok=1");
        client.set_mtime("v1/moved.conf", 1_700_000_000).unwrap();
        client.delete_path("v1/moved.conf", false).unwrap();
    }

    #[test]
    fn parses_aws_credentials_and_config_profiles_and_redacts_debug() {
        let creds_ini = r#"
            [default]
            aws_access_key_id = AKIA_DEFAULT
            aws_secret_access_key = SECRET_DEFAULT

            [prod]
            aws_access_key_id = AKIA_PROD_123
            aws_secret_access_key = SUPER_SECRET_PROD
            aws_session_token = SESSION_TOK_XYZ
        "#;
        let config_ini = r#"
            [default]
            region = us-east-1

            [profile prod]
            region = ap-southeast-1
            endpoint_url = https://s3.custom.internal
        "#;

        let prod = parse_aws_credentials_profile(Some(creds_ini), Some(config_ini), "prod").unwrap();
        assert_eq!(prod.profile, "prod");
        assert_eq!(prod.access_key_id, "AKIA_PROD_123");
        assert_eq!(prod.secret_access_key, "SUPER_SECRET_PROD");
        assert_eq!(prod.session_token.as_deref(), Some("SESSION_TOK_XYZ"));
        assert_eq!(prod.region.as_deref(), Some("ap-southeast-1"));
        assert_eq!(
            prod.endpoint_url.as_deref(),
            Some("https://s3.custom.internal")
        );

        let dbg = format!("{prod:?}");
        assert!(!dbg.contains("SUPER_SECRET_PROD"));
        assert!(!dbg.contains("SESSION_TOK_XYZ"));
        assert!(dbg.contains("[REDACTED]"));

        let def = parse_aws_credentials_profile(Some(creds_ini), Some(config_ini), "").unwrap();
        assert_eq!(def.profile, "default");
        assert_eq!(def.access_key_id, "AKIA_DEFAULT");
        assert_eq!(def.region.as_deref(), Some("us-east-1"));

        assert!(parse_aws_credentials_profile(Some(creds_ini), Some(config_ini), "missing").is_none());
    }

    #[test]
    fn s3_read_range_sends_signed_range_and_handles_206_large_file_416_and_200_fallback() {
        let saw_signed_range = Arc::new(Mutex::new(false));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let saw_srv = Arc::clone(&saw_signed_range);

        std::thread::spawn(move || {
            let small = b"HelloS3Range";
            let huge_total: u64 = 200 * 1024 * 1024;
            for stream in listener.incoming().take(6).flatten() {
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
                        } else if k.eq_ignore_ascii_case("Authorization")
                            && v.contains("SignedHeaders=")
                            && v.contains("range")
                        {
                            *saw_srv.lock().unwrap() = true;
                        }
                    }
                }
                let mut sock = stream;
                let path_only = target.split('?').next().unwrap_or(target);
                let key = path_only.strip_prefix("/range-bucket/").unwrap_or("");

                if key == "fallback200.bin" {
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

                if key == "huge200mb.bin" {
                    if start >= huge_total {
                        let resp = format!(
                            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{huge_total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        let _ = sock.write_all(resp.as_bytes());
                    } else {
                        let clamped_end = end.min(huge_total - 1);
                        let len = (clamped_end - start + 1) as usize;
                        let payload: Vec<u8> = (0..len)
                            .map(|i| ((start + i as u64) % 251) as u8)
                            .collect();
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{clamped_end}/{huge_total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes());
                        let _ = sock.write_all(&payload);
                    }
                } else if key == "small.bin" {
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
            id: "s3range".into(),
            name: "Mock S3 Range".into(),
            protocol: RemoteProtocol::S3,
            host: format!("http://{addr}"),
            port: addr.port(),
            username: "AKIDRANGE".into(),
            bucket: "range-bucket".into(),
            region: "us-east-1".into(),
            use_tls: false,
            path_style: true,
            ..Default::default()
        };
        let secret = RemoteSecret {
            password: "SECRETKEYRANGE".into(),
            ..Default::default()
        };
        let client = S3Client::new(&profile, &secret).unwrap();

        // 1. First chunk of small file
        let c1 = client.read_range("small.bin", 0, 5).unwrap();
        assert_eq!(c1.bytes, b"Hello");
        assert_eq!(c1.total_size, Some(12));
        assert!(!c1.eof);
        assert!(
            *saw_signed_range.lock().unwrap(),
            "Range header must be signed in AWS SigV4 Authorization"
        );

        // 2. Remaining bytes reach EOF
        let c2 = client.read_range("small.bin", 5, 32).unwrap();
        assert_eq!(c2.bytes, b"S3Range");
        assert_eq!(c2.total_size, Some(12));
        assert!(c2.eof);

        // 3. Past-EOF triggers 416 and preserves total_size
        let c3 = client.read_range("small.bin", 99, 16).unwrap();
        assert!(c3.bytes.is_empty());
        assert_eq!(c3.total_size, Some(12));
        assert!(c3.eof);

        // 4. Streaming slice inside a 200 MiB object (>64 MB!) succeeds without loading whole file
        let huge_off: u64 = 150 * 1024 * 1024;
        let c4 = client.read_range("huge200mb.bin", huge_off, 16).unwrap();
        assert_eq!(c4.bytes.len(), 16);
        assert_eq!(c4.total_size, Some(200 * 1024 * 1024));
        assert!(!c4.eof);
        let expected: Vec<u8> = (0..16).map(|i| ((huge_off + i) % 251) as u8).collect();
        assert_eq!(c4.bytes, expected);

        // 5. Fallback when server ignores Range and replies 200 OK
        let c5 = client.read_range("fallback200.bin", 5, 2).unwrap();
        assert_eq!(c5.bytes, b"S3");
        assert_eq!(c5.total_size, Some(12));
        assert!(!c5.eof);

        // 6. Zero-length request returns empty chunk without error
        let c6 = client.read_range("small.bin", 0, 0).unwrap();
        assert!(c6.bytes.is_empty());
        assert!(!c6.eof);
    }

    #[test]
    fn s3_multipart_chunk_planner_and_xml_parsers_handle_success_and_errors() {
        assert_eq!(
            plan_s3_multipart_chunks(0, S3_MULTIPART_PART_BYTES).unwrap(),
            vec![(0, 0)]
        );
        assert_eq!(
            plan_s3_multipart_chunks(S3_MULTIPART_PART_BYTES, S3_MULTIPART_PART_BYTES).unwrap(),
            vec![(0, S3_MULTIPART_PART_BYTES)]
        );
        let twelve_half = 12 * 1024 * 1024 + 512 * 1024;
        assert_eq!(
            plan_s3_multipart_chunks(twelve_half, S3_MULTIPART_PART_BYTES).unwrap(),
            vec![
                (0, 5 * 1024 * 1024),
                (5 * 1024 * 1024, 5 * 1024 * 1024),
                (10 * 1024 * 1024, 2 * 1024 * 1024 + 512 * 1024),
            ]
        );
        assert!(plan_s3_multipart_chunks(1024, 0).is_err());
        assert!(plan_s3_multipart_chunks(S3_MAX_MULTIPART_PARTS + 1, 1).is_err());

        let init_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<InitiateMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <Bucket>my-bucket</Bucket>
  <Key>releases/big.bin</Key>
  <UploadId>UPID-ABC-123</UploadId>
</InitiateMultipartUploadResult>"#;
        assert_eq!(
            parse_s3_initiate_multipart_xml(init_xml).unwrap(),
            "UPID-ABC-123"
        );
        assert!(parse_s3_initiate_multipart_xml(
            "<Error><Code>AccessDenied</Code><Message>Denied</Message></Error>"
        )
        .is_err());
        assert!(parse_s3_initiate_multipart_xml("<InitiateMultipartUploadResult/>").is_err());

        // Complete XML builder sorts by part_number and escapes ETag
        let complete_req_xml = build_s3_complete_multipart_xml(&[
            S3MultipartPart {
                part_number: 2,
                etag: "\"etag-2&<>\"".into(),
                size: 100,
            },
            S3MultipartPart {
                part_number: 1,
                etag: "\"etag-1\"".into(),
                size: 5 * 1024 * 1024,
            },
        ]);
        let pos1 = complete_req_xml.find("<PartNumber>1</PartNumber>").unwrap();
        let pos2 = complete_req_xml.find("<PartNumber>2</PartNumber>").unwrap();
        assert!(pos1 < pos2);
        assert!(complete_req_xml.contains("&quot;etag-2&amp;&lt;&gt;&quot;"));

        let complete_resp_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<CompleteMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <Location>https://my-bucket.s3.amazonaws.com/releases/big.bin</Location>
  <Bucket>my-bucket</Bucket>
  <Key>releases/big.bin</Key>
  <ETag>"final-multipart-etag-2"</ETag>
</CompleteMultipartUploadResult>"#;
        let parsed = parse_s3_complete_multipart_xml(complete_resp_xml).unwrap();
        assert_eq!(parsed.bucket.as_deref(), Some("my-bucket"));
        assert_eq!(parsed.key.as_deref(), Some("releases/big.bin"));
        assert_eq!(parsed.etag.as_deref(), Some("\"final-multipart-etag-2\""));
        assert!(parse_s3_complete_multipart_xml(
            "<Error><Code>InvalidPart</Code><Message>Part missing</Message></Error>"
        )
        .is_err());
    }

    #[test]
    fn s3_write_bytes_streams_multipart_over_5mib_and_aborts_on_part_error() {
        let uploaded_parts: Arc<Mutex<BTreeMap<usize, Vec<u8>>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let completed_body: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let aborted_ids: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let parts_srv = Arc::clone(&uploaded_parts);
        let complete_srv = Arc::clone(&completed_body);
        let abort_srv = Arc::clone(&aborted_ids);

        std::thread::spawn(move || {
            for stream in listener.incoming().take(13).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let req_parts: Vec<&str> = first.split_whitespace().collect();
                if req_parts.len() < 2 {
                    continue;
                }
                let method = req_parts[0];
                let target = req_parts[1];
                let mut content_len = 0usize;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Content-Length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    let _ = reader.read_exact(&mut body);
                }
                let mut sock = stream;

                if method == "POST" && target.contains("uploads") {
                    let uid = if target.contains("fail-part.bin") {
                        "UPLOAD-FAIL-99"
                    } else if target.contains("stream.bin") {
                        "UPLOAD-STREAM-02"
                    } else {
                        "UPLOAD-BIG-01"
                    };
                    let xml = format!(
                        "<InitiateMultipartUploadResult><UploadId>{uid}</UploadId></InitiateMultipartUploadResult>"
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        xml.len(),
                        xml
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if method == "PUT" && target.contains("partNumber=") {
                    let part_num: usize = target
                        .split("partNumber=")
                        .nth(1)
                        .and_then(|s| s.split('&').next())
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    if target.contains("fail-part.bin") && part_num == 2 {
                        let _ = sock.write_all(
                            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                        continue;
                    }
                    if target.contains("big-over-5mib.bin") {
                        parts_srv.lock().unwrap().insert(part_num, body);
                    }
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nETag: \"etag-part-{part_num}\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if method == "POST" && target.contains("uploadId=") {
                    *complete_srv.lock().unwrap() = String::from_utf8_lossy(&body).into_owned();
                    let xml = "<CompleteMultipartUploadResult><Bucket>mp-bucket</Bucket><Key>ok</Key><ETag>\"merged-etag\"</ETag></CompleteMultipartUploadResult>";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        xml.len(),
                        xml
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if method == "DELETE" && target.contains("uploadId=") {
                    let uid = target
                        .split("uploadId=")
                        .nth(1)
                        .and_then(|s| s.split('&').next())
                        .unwrap_or("")
                        .to_string();
                    abort_srv.lock().unwrap().push(uid);
                    let _ = sock.write_all(
                        b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let profile = RemoteProfile {
            id: "s3mp".into(),
            name: "Mock S3 Multipart".into(),
            protocol: RemoteProtocol::S3,
            host: format!("http://{addr}"),
            port: addr.port(),
            username: "AKIDMP".into(),
            bucket: "mp-bucket".into(),
            region: "us-east-1".into(),
            use_tls: false,
            path_style: true,
            ..Default::default()
        };
        let secret = RemoteSecret {
            password: "SECRETKEYMP".into(),
            ..Default::default()
        };
        let client = S3Backend::new(&profile, &secret).unwrap();

        // 1. write_bytes with 5 MiB + 1024 bytes automatically triggers 2-part S3 Multipart Upload
        let payload_len = S3_MULTIPART_THRESHOLD_BYTES + 1024;
        let payload: Vec<u8> = (0..payload_len).map(|i| (i % 251) as u8).collect();
        client.write_bytes("big-over-5mib.bin", &payload).unwrap();

        {
            let parts = uploaded_parts.lock().unwrap();
            assert_eq!(parts.len(), 2);
            assert_eq!(parts[&1].len(), S3_MULTIPART_PART_BYTES);
            assert_eq!(parts[&2].len(), 1024);
            let mut reassembled = Vec::with_capacity(payload_len);
            reassembled.extend_from_slice(&parts[&1]);
            reassembled.extend_from_slice(&parts[&2]);
            assert_eq!(reassembled, payload);
        }
        let xml_sent = completed_body.lock().unwrap().clone();
        assert!(xml_sent.contains("<PartNumber>1</PartNumber>"));
        assert!(xml_sent.contains("<PartNumber>2</PartNumber>"));
        assert!(xml_sent.contains("etag-part-1"));
        assert!(xml_sent.contains("etag-part-2"));

        // 2. Streaming write_reader_multipart chunks a reader into 3 parts cleanly
        let stream_data = vec![0xABu8; 250];
        let stream_res = client
            .write_reader_multipart("stream.bin", std::io::Cursor::new(&stream_data), 100)
            .unwrap();
        assert_eq!(stream_res.upload_id, "UPLOAD-STREAM-02");
        assert_eq!(stream_res.part_count, 3);
        assert_eq!(stream_res.total_bytes, 250);
        assert_eq!(stream_res.etag.as_deref(), Some("\"merged-etag\""));

        // 3. Failure on part #2 triggers DELETE ?uploadId=UPLOAD-FAIL-99 abort
        let fail_data = vec![0xCDu8; 250];
        let err = client
            .write_bytes_multipart_with_part_size("fail-part.bin", &fail_data, 100)
            .unwrap_err();
        assert!(err.contains("分片 #2") || err.contains("500"));
        assert_eq!(
            aborted_ids.lock().unwrap().as_slice(),
            &["UPLOAD-FAIL-99".to_string()]
        );
    }
}
