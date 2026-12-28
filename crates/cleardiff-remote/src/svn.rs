//! Subversion (`svn://`, `svn+ssh://`, `http://`, `https://`) read-only remote backend
//! for ClearDiff.
//!
//! Invokes the system `svn` CLI safely with `--non-interactive --no-auth-cache`, optional
//! `--username` / `--password-from-stdin` (never exposing passwords in command-line arguments),
//! strict `--` option termination, a 30-second timeout cap, and a 64 MiB read limit.

use std::io::{ErrorKind, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use chrono::DateTime;
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};

use crate::types::{
    is_safe_remote_child_name, join_remote_paths, reject_control_chars, RemoteBackend,
    RemoteEntry, RemoteProfile, RemoteProtocol, RemoteSecret, RemoteTestResult,
    DEFAULT_MAX_REMOTE_DEPTH, MAX_REMOTE_ENTRIES, MAX_REMOTE_FILE_BYTES,
};
use crate::webdav::percent_encode_segment;

const SVN_TIMEOUT_SECS: u64 = 30;
const MAX_SVN_XML_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SVN_STDERR_BYTES: u64 = 256 * 1024;
const SVN_READ_ONLY_ERR: &str =
    "SVN 远程协议为只读模式，不支持写入、创建目录、删除或重命名操作 / SVN remote backend is read-only; write, mkdir, delete, and rename are not supported";

/// Parsed entry returned by `svn list --xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SvnListEntry {
    pub name: String,
    pub kind: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
}

/// Parsed repository metadata returned by `svn info --xml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SvnRepoInfo {
    pub url: String,
    pub repository_root: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_changed_rev: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_changed_author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_changed_date: Option<String>,
}

/// Validates an SVN repository URL, permitting strictly `svn://`, `svn+ssh://`, `http://`,
/// and `https://` schemes and rejecting control characters, whitespace, and option-like prefixes.
pub fn validate_svn_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("SVN 仓库地址不能为空 / SVN repository URL cannot be empty".into());
    }
    reject_control_chars(trimmed, "SVN URL")?;
    if trimmed.starts_with('-') || trimmed.chars().any(char::is_whitespace) {
        return Err(format!("无效的 SVN 仓库地址 / Invalid SVN URL: {trimmed}"));
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(format!(
            "SVN 地址缺少协议头（仅支持 svn://, svn+ssh://, http://, https://）: {trimmed}"
        ));
    };
    let lower_scheme = scheme.to_ascii_lowercase();
    if !matches!(lower_scheme.as_str(), "svn" | "svn+ssh" | "http" | "https") {
        return Err(format!(
            "不支持的 SVN 协议头 ({scheme}://) / Unsupported SVN URL scheme: {trimmed}"
        ));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err(format!("SVN 地址缺少主机名 / Missing host in SVN URL: {trimmed}"));
    }
    if rest.contains(['?', '#']) {
        return Err(format!(
            "SVN 地址不能包含查询串或片段符 / Query or fragment not allowed in SVN URL: {trimmed}"
        ));
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

fn validate_svn_rel_segments(raw: &str) -> Result<Vec<String>, String> {
    reject_control_chars(raw, "SVN path")?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut segs = Vec::new();
    for seg in trimmed.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(format!(
                "安全拦截：SVN 路径禁止目录穿越 (..) / Path traversal ('..') rejected: {raw}"
            ));
        }
        segs.push(seg.to_string());
    }
    Ok(segs)
}

/// Safely joins an SVN repository root URL with `base_path` and `sub_path`, percent-encoding
/// path segments and guarding `@` characters against SVN peg-revision misparsing.
pub fn build_svn_target_url(
    repo_url: &str,
    base_path: &str,
    sub_path: &str,
) -> Result<String, String> {
    let base_url = validate_svn_url(repo_url)?;
    let mut segs = validate_svn_rel_segments(base_path)?;
    segs.extend(validate_svn_rel_segments(sub_path)?);
    let mut url = base_url;
    for seg in &segs {
        url.push('/');
        url.push_str(&percent_encode_segment(seg));
    }
    // Append trailing `@` if the URL path contains `@` (outside svn+ssh userinfo) so svn CLI
    // does not interpret `@` in a filename as a peg revision.
    if url
        .split_once("://")
        .and_then(|(_, rest)| rest.split_once('/'))
        .is_some_and(|(_, path_part)| path_part.contains('@'))
    {
        url.push('@');
    }
    Ok(url)
}

fn local_xml_name(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    s.rsplit(':').next().unwrap_or(&s).to_ascii_lowercase()
}

fn sanitize_svn_entry_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let mut segs = Vec::new();
    for seg in trimmed.split('/') {
        if !is_safe_remote_child_name(seg) {
            return None;
        }
        segs.push(seg);
    }
    Some(segs.join("/"))
}

/// Parses XML output produced by `svn list --xml` (both non-recursive and `-R`), extracting
/// `name`, `kind`, `size`, `date` (`modified_ms`), `commit_revision`, and `author`.
pub fn parse_svn_list_xml(xml: &str) -> Result<Vec<SvnListEntry>, String> {
    let mut reader = Reader::from_str(xml);
    reader.trim_text(true);

    let mut items = Vec::new();
    let mut in_entry = false;
    let mut in_commit = false;
    let mut cur_tag = String::new();

    let mut kind = String::new();
    let mut name = String::new();
    let mut size: u64 = 0;
    let mut modified_ms: i64 = 0;
    let mut commit_revision: Option<u64> = None;
    let mut author: Option<String> = None;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let tag = local_xml_name(e.name().as_ref());
                if tag == "entry" {
                    in_entry = true;
                    in_commit = false;
                    kind.clear();
                    name.clear();
                    size = 0;
                    modified_ms = 0;
                    commit_revision = None;
                    author = None;
                    for attr in e.attributes().flatten() {
                        if local_xml_name(attr.key.as_ref()) != "kind" {
                            continue;
                        }
                        if let Ok(v) = attr.decode_and_unescape_value(&reader) {
                            kind = v.trim().to_ascii_lowercase();
                        }
                    }
                } else if in_entry && tag == "commit" {
                    in_commit = true;
                    for attr in e.attributes().flatten() {
                        if local_xml_name(attr.key.as_ref()) != "revision" {
                            continue;
                        }
                        if let Ok(v) = attr.decode_and_unescape_value(&reader) {
                            commit_revision = v.trim().parse::<u64>().ok();
                        }
                    }
                } else if in_entry {
                    cur_tag = tag;
                }
            }
            Ok(Event::Text(ref e)) => {
                if in_entry {
                    let txt = e.unescape().unwrap_or_default().trim().to_string();
                    match cur_tag.as_str() {
                        "name" => name.push_str(&txt),
                        "size" => {
                            if let Ok(v) = txt.parse::<u64>() {
                                size = v;
                            }
                        }
                        "author" if in_commit => {
                            if !txt.is_empty() {
                                author = Some(txt);
                            }
                        }
                        "date" if in_commit => {
                            if let Ok(dt) = DateTime::parse_from_rfc3339(&txt) {
                                modified_ms = dt.timestamp_millis();
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let tag = local_xml_name(e.name().as_ref());
                if tag == "entry" && in_entry {
                    in_entry = false;
                    in_commit = false;
                    if let Some(clean_name) = sanitize_svn_entry_name(&name) {
                        let is_dir = kind == "dir";
                        items.push(SvnListEntry {
                            name: clean_name,
                            kind: if is_dir {
                                "dir".to_string()
                            } else {
                                "file".to_string()
                            },
                            is_dir,
                            size: if is_dir { 0 } else { size },
                            modified_ms,
                            commit_revision,
                            author: author.take(),
                        });
                        if items.len() >= MAX_REMOTE_ENTRIES {
                            break;
                        }
                    }
                } else if tag == "commit" {
                    in_commit = false;
                } else if cur_tag == tag {
                    cur_tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("解析 SVN list XML 失败: {e}")),
            _ => {}
        }
        buf.clear();
    }

    Ok(items)
}

/// Parses XML output produced by `svn info --xml`.
pub fn parse_svn_info_xml(xml: &str) -> Result<SvnRepoInfo, String> {
    let mut reader = Reader::from_str(xml);
    reader.trim_text(true);

    let mut info = SvnRepoInfo::default();
    let mut in_entry = false;
    let mut in_repo = false;
    let mut in_commit = false;
    let mut cur_tag = String::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let tag = local_xml_name(e.name().as_ref());
                if tag == "entry" {
                    in_entry = true;
                    for attr in e.attributes().flatten() {
                        let k = local_xml_name(attr.key.as_ref());
                        if let Ok(v) = attr.decode_and_unescape_value(&reader) {
                            if k == "kind" {
                                info.kind = v.trim().to_ascii_lowercase();
                            } else if k == "revision" {
                                info.revision = v.trim().parse::<u64>().ok();
                            }
                        }
                    }
                } else if in_entry && tag == "repository" {
                    in_repo = true;
                } else if in_entry && tag == "commit" {
                    in_commit = true;
                    for attr in e.attributes().flatten() {
                        if local_xml_name(attr.key.as_ref()) != "revision" {
                            continue;
                        }
                        if let Ok(v) = attr.decode_and_unescape_value(&reader) {
                            info.last_changed_rev = v.trim().parse::<u64>().ok();
                        }
                    }
                } else if in_entry {
                    cur_tag = tag;
                }
            }
            Ok(Event::Text(ref e)) => {
                if in_entry {
                    let txt = e.unescape().unwrap_or_default().trim().to_string();
                    match cur_tag.as_str() {
                        "url" if !in_repo && !in_commit => info.url.push_str(&txt),
                        "root" if in_repo => info.repository_root.push_str(&txt),
                        "author" if in_commit && !txt.is_empty() => {
                            info.last_changed_author = Some(txt);
                        }
                        "date" if in_commit && !txt.is_empty() => {
                            info.last_changed_date = Some(txt);
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let tag = local_xml_name(e.name().as_ref());
                if tag == "entry" {
                    break;
                } else if tag == "repository" {
                    in_repo = false;
                } else if tag == "commit" {
                    in_commit = false;
                } else if cur_tag == tag {
                    cur_tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("解析 SVN info XML 失败: {e}")),
            _ => {}
        }
        buf.clear();
    }

    Ok(info)
}

fn read_stream_bounded<R: Read>(mut reader: R, limit: u64) -> (Vec<u8>, bool) {
    let mut buf = Vec::new();
    let _ = reader
        .by_ref()
        .take(limit.saturating_add(1))
        .read_to_end(&mut buf);
    let overflowed = buf.len() as u64 > limit;
    if overflowed {
        buf.truncate(limit as usize);
    }
    (buf, overflowed)
}

/// Subversion (`svn://` / `svn+ssh://` / `http://` / `https://`) implementation of [`RemoteBackend`].
pub struct SvnBackend {
    repo_url: String,
    base_path: String,
    username: String,
    password: String,
    timeout: Duration,
}

impl SvnBackend {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        let raw_host = profile.host.trim();
        if raw_host.is_empty() {
            return Err("SVN 仓库地址不能为空 / SVN repository URL is required".into());
        }
        reject_control_chars(raw_host, "SVN host")?;
        reject_control_chars(&profile.base_path, "SVN base_path")?;
        reject_control_chars(&profile.username, "SVN username")?;
        reject_control_chars(&secret.password, "SVN password")?;

        let raw_url = if raw_host.contains("://") {
            raw_host.to_string()
        } else {
            let scheme = if profile.use_tls { "https" } else { "svn" };
            let default_port = if profile.use_tls { 443 } else { 3690 };
            let port_part = if profile.port > 0 && profile.port != default_port {
                format!(":{}", profile.port)
            } else {
                String::new()
            };
            format!("{scheme}://{}{port_part}", raw_host.trim_end_matches('/'))
        };

        let repo_url = validate_svn_url(&raw_url)?;
        let base_segs = validate_svn_rel_segments(&profile.base_path)?;

        Ok(Self {
            repo_url,
            base_path: base_segs.join("/"),
            username: profile.username.trim().to_string(),
            password: secret.password.clone(),
            timeout: Duration::from_secs(SVN_TIMEOUT_SECS),
        })
    }

    fn run_svn(
        &self,
        subcommand: &str,
        extra_args: &[&str],
        target_url: &str,
        max_stdout_bytes: u64,
    ) -> Result<Vec<u8>, String> {
        let mut cmd = Command::new("svn");
        cmd.arg(subcommand)
            .arg("--non-interactive")
            .arg("--no-auth-cache");
        for arg in extra_args {
            cmd.arg(arg);
        }
        if !self.username.is_empty() {
            cmd.arg("--username").arg(&self.username);
        }
        let use_stdin_pass = !self.password.is_empty();
        if use_stdin_pass {
            cmd.arg("--password-from-stdin");
        }
        // Strict `--` termination prevents any target URL from being parsed as a CLI option.
        cmd.arg("--").arg(target_url);

        if use_stdin_pass {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                "未检测到系统 svn 命令行工具，请先安装 Subversion CLI / `svn` CLI was not found in PATH"
                    .to_string()
            } else {
                format!("启动 svn {subcommand} 失败: {e}")
            }
        })?;

        if use_stdin_pass {
            if let Some(mut stdin_pipe) = child.stdin.take() {
                let _ = stdin_pipe.write_all(self.password.as_bytes());
                let _ = stdin_pipe.write_all(b"\n");
                let _ = stdin_pipe.flush();
            }
        }

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let out_handle = std::thread::spawn(move || {
            stdout_pipe
                .map(|p| read_stream_bounded(p, max_stdout_bytes))
                .unwrap_or_default()
        });
        let err_handle = std::thread::spawn(move || {
            stderr_pipe
                .map(|p| read_stream_bounded(p, MAX_SVN_STDERR_BYTES))
                .unwrap_or_default()
        });

        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = out_handle.join();
                        let _ = err_handle.join();
                        return Err(format!(
                            "svn {subcommand} 执行超时（超过 {} 秒）/ svn {subcommand} timed out",
                            self.timeout.as_secs()
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(format!("等待 svn {subcommand} 进程失败: {e}"));
                }
            }
        };

        let (stdout_bytes, overflowed) = out_handle.join().unwrap_or_default();
        let (stderr_bytes, _) = err_handle.join().unwrap_or_default();

        if overflowed {
            return Err(format!(
                "SVN {subcommand} 输出体积超过安全上限 ({} MB) / SVN output exceeds size cap",
                max_stdout_bytes / (1024 * 1024)
            ));
        }

        if !status.success() {
            let err_msg = String::from_utf8_lossy(&stderr_bytes);
            let clean = err_msg.trim();
            return Err(format!("svn {subcommand} 执行失败: {clean}"));
        }

        Ok(stdout_bytes)
    }

    /// Queries repository metadata via `svn info --xml`.
    pub fn repo_info(&self, sub_path: &str) -> Result<SvnRepoInfo, String> {
        let target_url = build_svn_target_url(&self.repo_url, &self.base_path, sub_path)?;
        let out = self.run_svn("info", &["--xml"], &target_url, MAX_SVN_XML_BYTES)?;
        let xml = String::from_utf8_lossy(&out);
        parse_svn_info_xml(&xml)
    }

    /// Lists entries under `sub_path` via `svn list --xml` (immediate children or recursive `-R`).
    pub fn list_dir(&self, sub_path: &str, recursive: bool) -> Result<Vec<SvnListEntry>, String> {
        let target_url = build_svn_target_url(&self.repo_url, &self.base_path, sub_path)?;
        let args: &[&str] = if recursive {
            &["--xml", "-R"]
        } else {
            &["--xml", "--depth", "immediates"]
        };
        let out = self.run_svn("list", args, &target_url, MAX_SVN_XML_BYTES)?;
        let xml = String::from_utf8_lossy(&out);
        parse_svn_list_xml(&xml)
    }
}

impl RemoteBackend for SvnBackend {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        let info = self.repo_info(sub_path)?;
        let sample_entries = if info.kind == "dir" || info.kind.is_empty() {
            self.list_dir(sub_path, false).map(|v| v.len()).unwrap_or(0)
        } else {
            1
        };
        let rev_label = info
            .revision
            .map(|r| format!("r{r}"))
            .unwrap_or_else(|| "HEAD".to_string());
        Ok(RemoteTestResult {
            ok: true,
            protocol: RemoteProtocol::Svn,
            summary: format!("SVN 连接成功 ({rev_label}，当前目录 {sample_entries} 项)"),
            sample_entries,
        })
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        let eff_max_depth = max_depth
            .map(|m| m.min(DEFAULT_MAX_REMOTE_DEPTH))
            .unwrap_or(DEFAULT_MAX_REMOTE_DEPTH);
        let recursive = eff_max_depth > 0;
        let items = self.list_dir(sub_path, recursive)?;
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            if item.name.matches('/').count() > eff_max_depth {
                continue;
            }
            out.push(RemoteEntry {
                rel_path: item.name,
                is_dir: item.is_dir,
                size: item.size,
                modified_ms: item.modified_ms,
            });
            if out.len() >= MAX_REMOTE_ENTRIES {
                break;
            }
        }
        Ok(out)
    }

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        let clean = join_remote_paths(&self.base_path, full_rel_path);
        if clean.is_empty() && self.base_path.is_empty() {
            return Err("SVN 读取文件路径不能为空 / SVN file path cannot be empty".into());
        }
        let target_url = build_svn_target_url(&self.repo_url, &self.base_path, full_rel_path)?;
        self.run_svn("cat", &[], &target_url, MAX_REMOTE_FILE_BYTES)
    }

    fn write_bytes(&self, _full_rel_path: &str, _data: &[u8]) -> Result<(), String> {
        Err(SVN_READ_ONLY_ERR.into())
    }

    fn create_dir(&self, _full_rel_path: &str) -> Result<(), String> {
        Err(SVN_READ_ONLY_ERR.into())
    }

    fn delete_path(&self, _full_rel_path: &str, _is_dir: bool) -> Result<(), String> {
        Err(SVN_READ_ONLY_ERR.into())
    }

    fn rename_entry(&self, _old_path: &str, _new_path: &str) -> Result<(), String> {
        Err(SVN_READ_ONLY_ERR.into())
    }

    fn set_mtime(&self, _path: &str, _unix_secs: i64) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_svn_urls_and_builds_safe_target_urls() {
        assert_eq!(
            validate_svn_url("svn://svn.example.com/repo/trunk/").unwrap(),
            "svn://svn.example.com/repo/trunk"
        );
        assert_eq!(
            validate_svn_url("svn+ssh://dev@svn.example.com/srv/repo").unwrap(),
            "svn+ssh://dev@svn.example.com/srv/repo"
        );
        assert_eq!(
            validate_svn_url("https://svn.example.com/svn/proj").unwrap(),
            "https://svn.example.com/svn/proj"
        );
        assert_eq!(
            validate_svn_url("http://192.168.1.50:8080/svn/proj").unwrap(),
            "http://192.168.1.50:8080/svn/proj"
        );

        assert_eq!(
            build_svn_target_url("https://svn.example.com/repo", "trunk", "src/hello world.rs")
                .unwrap(),
            "https://svn.example.com/repo/trunk/src/hello%20world.rs"
        );

        // Reject unsafe schemes, options, control chars, and traversal
        for bad in [
            "file:///etc/passwd",
            "ftp://svn.example.com/repo",
            "-r100",
            "https://svn.example.com/repo\r\n--config-option",
            "https://svn.example.com/repo?foo=bar",
            "https://svn.example.com/repo with spaces",
            "",
        ] {
            assert!(
                validate_svn_url(bad).is_err(),
                "expected SVN URL rejection for {bad:?}"
            );
        }
        assert!(build_svn_target_url("https://svn.example.com/repo", "trunk", "../tags").is_err());
    }

    #[test]
    fn parses_svn_list_xml_extracting_name_kind_size_date_revision_and_author() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<lists>
<list path="https://svn.example.com/repo/trunk">
  <entry kind="dir">
    <name>src</name>
    <commit revision="1042">
      <author>alice</author>
      <date>2026-12-28T10:15:30.123456Z</date>
    </commit>
  </entry>
  <entry kind="file">
    <name>src/main.rs</name>
    <size>4096</size>
    <commit revision="1045">
      <author>bob</author>
      <date>2026-12-28T11:20:00.000000Z</date>
    </commit>
  </entry>
  <entry kind="file">
    <name>../evil.txt</name>
    <size>99</size>
    <commit revision="1046">
      <author>mallory</author>
      <date>2026-12-28T12:00:00.000000Z</date>
    </commit>
  </entry>
</list>
</lists>"#;

        let entries = parse_svn_list_xml(xml).unwrap();
        assert_eq!(entries.len(), 2);

        assert_eq!(entries[0].name, "src");
        assert_eq!(entries[0].kind, "dir");
        assert!(entries[0].is_dir);
        assert_eq!(entries[0].size, 0);
        assert_eq!(entries[0].commit_revision, Some(1042));
        assert_eq!(entries[0].author.as_deref(), Some("alice"));
        assert!(entries[0].modified_ms > 0);

        assert_eq!(entries[1].name, "src/main.rs");
        assert_eq!(entries[1].kind, "file");
        assert!(!entries[1].is_dir);
        assert_eq!(entries[1].size, 4096);
        assert_eq!(entries[1].commit_revision, Some(1045));
        assert_eq!(entries[1].author.as_deref(), Some("bob"));
        assert!(entries[1].modified_ms > entries[0].modified_ms);
    }

    #[test]
    fn parses_svn_info_xml_cleanly() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<info>
<entry kind="dir" path="trunk" revision="2026">
  <url>https://svn.example.com/repo/trunk</url>
  <repository>
    <root>https://svn.example.com/repo</root>
  </repository>
  <commit revision="2025">
    <author>release-bot</author>
    <date>2026-12-28T09:00:00.000000Z</date>
  </commit>
</entry>
</info>"#;

        let info = parse_svn_info_xml(xml).unwrap();
        assert_eq!(info.url, "https://svn.example.com/repo/trunk");
        assert_eq!(info.repository_root, "https://svn.example.com/repo");
        assert_eq!(info.revision, Some(2026));
        assert_eq!(info.kind, "dir");
        assert_eq!(info.last_changed_rev, Some(2025));
        assert_eq!(info.last_changed_author.as_deref(), Some("release-bot"));
    }

    #[test]
    fn svn_backend_enforces_read_only_mutations() {
        let profile = RemoteProfile {
            id: "svn1".into(),
            name: "Example SVN".into(),
            protocol: RemoteProtocol::Svn,
            host: "https://svn.example.com/repo/trunk".into(),
            ..Default::default()
        };
        let backend = SvnBackend::new(&profile, &RemoteSecret::default()).unwrap();

        assert!(backend.write_bytes("a.txt", b"data").unwrap_err().contains("read-only"));
        assert!(backend.create_dir("newdir").unwrap_err().contains("read-only"));
        assert!(backend.delete_path("a.txt", false).unwrap_err().contains("read-only"));
        assert!(backend.rename_entry("a.txt", "b.txt").unwrap_err().contains("read-only"));
    }
}
