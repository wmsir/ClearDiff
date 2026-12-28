//! Pure-Rust SFTP v3 client built directly on `russh 0.49` (zero libssh2 / OpenSSL / aws-lc-rs).
//! Supports both password authentication and OpenSSH private key authentication (with optional passphrase).

use std::collections::VecDeque;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine as _;
use russh::client;
use russh_keys::key::PrivateKeyWithHashAlg;
use russh_keys::{HashAlg, PublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::types::{
    join_remote_paths, normalize_remote_rel_path, reject_control_chars, RemoteBackend, RemoteEntry,
    RemoteProfile, RemoteProtocol, RemoteSecret, RemoteTestResult, MAX_REMOTE_ENTRIES,
    MAX_REMOTE_FILE_BYTES,
};

// SFTP v3 packet types (draft-ietf-secsh-filexfer-02)
const SSH_FXP_INIT: u8 = 1;
const SSH_FXP_VERSION: u8 = 2;
const SSH_FXP_OPEN: u8 = 3;
const SSH_FXP_CLOSE: u8 = 4;
const SSH_FXP_READ: u8 = 5;
const SSH_FXP_WRITE: u8 = 6;
const SSH_FXP_SETSTAT: u8 = 9;
const SSH_FXP_OPENDIR: u8 = 11;
const SSH_FXP_READDIR: u8 = 12;
const SSH_FXP_REMOVE: u8 = 13;
const SSH_FXP_MKDIR: u8 = 14;
const SSH_FXP_RMDIR: u8 = 15;
const SSH_FXP_RENAME: u8 = 18;
const SSH_FXP_STATUS: u8 = 101;
const SSH_FXP_HANDLE: u8 = 102;
const SSH_FXP_DATA: u8 = 103;
const SSH_FXP_NAME: u8 = 104;

const SSH_FX_OK: u32 = 0;
const SSH_FX_EOF: u32 = 1;

const SSH_FXF_READ: u32 = 0x0000_0001;
const SSH_FXF_WRITE: u32 = 0x0000_0002;
const SSH_FXF_CREAT: u32 = 0x0000_0008;
const SSH_FXF_TRUNC: u32 = 0x0000_0010;

const SSH_FILEXFER_ATTR_SIZE: u32 = 0x0000_0001;
const SSH_FILEXFER_ATTR_UIDGID: u32 = 0x0000_0002;
const SSH_FILEXFER_ATTR_PERMISSIONS: u32 = 0x0000_0004;
const SSH_FILEXFER_ATTR_ACMODTIME: u32 = 0x0000_0008;
const SSH_FILEXFER_ATTR_EXTENDED: u32 = 0x8000_0000;

const S_IFMT: u32 = 0o170_000;
const S_IFDIR: u32 = 0o040_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyDecision {
    Trusted,
    Untrusted {
        algorithm: String,
        fingerprint: String,
    },
    Mismatch {
        algorithm: String,
        expected: String,
        actual: String,
    },
}

pub fn normalize_host_fingerprint(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
    {
        format!("SHA256:{}", rest.trim().trim_end_matches('='))
    } else {
        trimmed.trim_end_matches('=').to_string()
    }
}

pub fn evaluate_host_fingerprint(
    expected_fingerprint: &str,
    algorithm: &str,
    actual_fingerprint: &str,
) -> HostKeyDecision {
    let expected = normalize_host_fingerprint(expected_fingerprint);
    let actual = normalize_host_fingerprint(actual_fingerprint);
    if expected.is_empty() {
        return HostKeyDecision::Untrusted {
            algorithm: algorithm.to_string(),
            fingerprint: actual,
        };
    }
    if expected == actual {
        HostKeyDecision::Trusted
    } else {
        HostKeyDecision::Mismatch {
            algorithm: algorithm.to_string(),
            expected,
            actual,
        }
    }
}

pub fn format_host_key_rejection(host: &str, port: u16, decision: &HostKeyDecision) -> String {
    match decision {
        HostKeyDecision::Trusted => String::new(),
        HostKeyDecision::Untrusted {
            algorithm,
            fingerprint,
        } => format!(
            "[CLEARDIFF_SFTP_UNTRUSTED_HOST|{host}|{port}|{algorithm}|{fingerprint}] 首次连接 SFTP 服务器 {host}:{port}，请核对主机指纹（{algorithm} {fingerprint}）并确认信任后再连接 / First connection to SFTP server {host}:{port}: verify and trust host key fingerprint ({algorithm} {fingerprint}) before connecting"
        ),
        HostKeyDecision::Mismatch {
            algorithm,
            expected,
            actual,
        } => format!(
            "[CLEARDIFF_SFTP_HOST_KEY_MISMATCH|{host}|{port}|{algorithm}|{expected}|{actual}] 安全警告：SFTP 服务器 {host}:{port} 主机指纹已变更（存在中间人攻击风险）！已保存指纹：{expected}，服务器返回：{actual}。已拒绝连接 / SECURITY WARNING: SFTP host key for {host}:{port} HAS CHANGED (possible MITM attack)! Expected {expected}, received {actual}. Connection refused"
        ),
    }
}

struct TofuHostKeyHandler {
    expected_fingerprint: String,
    decision: Arc<Mutex<Option<HostKeyDecision>>>,
}

#[async_trait]
impl client::Handler for TofuHostKeyHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKey,
    ) -> Result<bool, Self::Error> {
        let alg = server_public_key.algorithm().as_str().to_string();
        let fp = server_public_key.fingerprint(HashAlg::Sha256).to_string();
        let decision = evaluate_host_fingerprint(&self.expected_fingerprint, &alg, &fp);
        let ok = matches!(decision, HostKeyDecision::Trusted);
        if let Ok(mut guard) = self.decision.lock() {
            *guard = Some(decision);
        }
        Ok(ok)
    }
}

pub struct SftpClient {
    host: String,
    port: u16,
    username: String,
    password: String,
    private_key_path: String,
    passphrase: String,
    host_fingerprint: String,
    base_path: String,
}

impl SftpClient {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        let host = profile
            .host
            .trim()
            .strip_prefix("sftp://")
            .unwrap_or(profile.host.trim())
            .trim_end_matches('/')
            .to_string();
        if host.is_empty() {
            return Err("SFTP 主机地址不能为空 / SFTP host is required".into());
        }
        if profile.username.trim().is_empty() {
            return Err("SFTP 用户名不能为空 / SFTP username is required".into());
        }
        Ok(Self {
            host,
            port: if profile.port == 0 { 22 } else { profile.port },
            username: profile.username.trim().to_string(),
            password: secret.password.clone(),
            private_key_path: profile.private_key_path.trim().to_string(),
            passphrase: secret.private_key_passphrase.clone(),
            host_fingerprint: profile.host_fingerprint.trim().to_string(),
            base_path: normalize_remote_rel_path(&profile.base_path),
        })
    }

    fn run_async<F, T>(&self, fut: F) -> Result<T, String>
    where
        F: std::future::Future<Output = Result<T, String>>,
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("初始化 SFTP 运行时失败: {e} / Failed to start SFTP runtime: {e}"))?;
        rt.block_on(fut)
    }

    async fn open_sftp_session(&self) -> Result<SftpSession, String> {
        let cfg = Arc::new(client::Config {
            inactivity_timeout: Some(Duration::from_secs(30)),
            ..Default::default()
        });
        let addr = format!("{}:{}", self.host, self.port);
        let decision_slot: Arc<Mutex<Option<HostKeyDecision>>> = Arc::new(Mutex::new(None));
        let handler = TofuHostKeyHandler {
            expected_fingerprint: self.host_fingerprint.clone(),
            decision: Arc::clone(&decision_slot),
        };
        let mut handle = match tokio::time::timeout(
            Duration::from_secs(15),
            client::connect(cfg, &addr, handler),
        )
        .await
        {
            Ok(Ok(h)) => h,
            Ok(Err(e)) => {
                if let Ok(guard) = decision_slot.lock() {
                    if let Some(ref dec) = *guard {
                        if !matches!(dec, HostKeyDecision::Trusted) {
                            return Err(format_host_key_rejection(&self.host, self.port, dec));
                        }
                    }
                }
                return Err(format!(
                    "无法连接 SFTP 服务器 ({addr}): {e} / Failed to connect to SFTP server ({addr}): {e}"
                ));
            }
            Err(_) => {
                return Err(format!(
                    "连接 SFTP 服务器超时 ({addr}) / SFTP connection timed out ({addr})"
                ));
            }
        };

        let mut authed = false;
        if !self.private_key_path.is_empty() {
            let expanded = if let Some(rest) = self
                .private_key_path
                .strip_prefix("~/")
                .or_else(|| self.private_key_path.strip_prefix("~\\"))
            {
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(|h| std::path::PathBuf::from(h).join(rest))
                    .unwrap_or_else(|| std::path::PathBuf::from(&self.private_key_path))
            } else {
                std::path::PathBuf::from(&self.private_key_path)
            };
            cleardiff_core::validate_path(&expanded)
                .map_err(|e| format!("SSH 私钥路径无效 ({}): {e}", self.private_key_path))?;
            let pass_opt = if self.passphrase.is_empty() {
                None
            } else {
                Some(self.passphrase.as_str())
            };
            let key_pair = russh_keys::load_secret_key(&expanded, pass_opt)
                .map_err(|e| format!("加载 SSH 私钥失败 ({}): {e}", self.private_key_path))?;
            let key_with_alg = PrivateKeyWithHashAlg::new(Arc::new(key_pair), None)
                .map_err(|e| format!("SSH 密钥初始化失败: {e}"))?;
            authed = handle
                .authenticate_publickey(&self.username, key_with_alg)
                .await
                .map_err(|e| format!("SSH 公钥认证失败: {e}"))?;
        }
        if !authed && !self.password.is_empty() {
            authed = handle
                .authenticate_password(&self.username, &self.password)
                .await
                .map_err(|e| format!("SSH 密码认证失败: {e}"))?;
        }
        if !authed {
            return Err("SFTP 身份认证未通过，请核对用户名、密码或私钥 / SFTP authentication failed".into());
        }

        let channel = handle
            .channel_open_session()
            .await
            .map_err(|e| format!("打开 SSH 会话通道失败: {e}"))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| format!("启动 SFTP 子系统失败: {e}"))?;

        let mut session = SftpSession {
            _handle: handle,
            stream: channel.into_stream(),
            next_id: 1,
        };
        session.init().await?;
        Ok(session)
    }

    fn remote_abs_path(&self, rel: &str) -> String {
        let joined = join_remote_paths(&self.base_path, rel);
        if joined.is_empty() {
            ".".into()
        } else if self.base_path.is_empty() && !rel.starts_with('/') {
            joined
        } else {
            format!("/{joined}")
        }
    }
}

struct SftpSession {
    _handle: client::Handle<TofuHostKeyHandler>,
    stream: russh::ChannelStream<client::Msg>,
    next_id: u32,
}

impl SftpSession {
    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    async fn send_packet(&mut self, ptype: u8, payload: &[u8]) -> Result<(), String> {
        let packet = encode_sftp_packet(ptype, payload);
        self.stream
            .write_all(&packet)
            .await
            .map_err(|e| format!("SFTP 写入数据包失败: {e}"))?;
        self.stream
            .flush()
            .await
            .map_err(|e| format!("SFTP 刷新流失败: {e}"))
    }

    async fn recv_packet(&mut self) -> Result<(u8, Vec<u8>), String> {
        let mut len_buf = [0u8; 4];
        self.stream
            .read_exact(&mut len_buf)
            .await
            .map_err(|e| format!("SFTP 读取包头失败: {e}"))?;
        let len = u32::from_be_bytes(len_buf) as usize;
        if len == 0 || len > 16 * 1024 * 1024 {
            return Err(format!("SFTP 数据包长度异常: {len}"));
        }
        let mut body = vec![0u8; len];
        self.stream
            .read_exact(&mut body)
            .await
            .map_err(|e| format!("SFTP 读取包体失败: {e}"))?;
        let ptype = body[0];
        Ok((ptype, body[1..].to_vec()))
    }

    async fn init(&mut self) -> Result<(), String> {
        self.send_packet(SSH_FXP_INIT, &3u32.to_be_bytes()).await?;
        let (ptype, _) = self.recv_packet().await?;
        if ptype != SSH_FXP_VERSION {
            return Err(format!("SFTP 握手失败，意外响应类型 {ptype}"));
        }
        Ok(())
    }

    async fn opendir(&mut self, path: &str) -> Result<Vec<u8>, String> {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, path.as_bytes());
        self.send_packet(SSH_FXP_OPENDIR, &buf).await?;
        let (ptype, payload) = self.recv_packet().await?;
        parse_handle_or_error(ptype, &payload)
    }

    async fn readdir(&mut self, handle: &[u8]) -> Result<Option<Vec<(String, bool, u64, i64)>>, String> {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, handle);
        self.send_packet(SSH_FXP_READDIR, &buf).await?;
        let (ptype, payload) = self.recv_packet().await?;
        if ptype == SSH_FXP_STATUS {
            let (code, msg) = parse_status(&payload)?;
            if code == SSH_FX_EOF {
                return Ok(None);
            }
            return Err(format!("SFTP READDIR 错误 ({code}): {msg}"));
        }
        if ptype != SSH_FXP_NAME {
            return Err(format!("SFTP READDIR 意外响应类型 {ptype}"));
        }
        Ok(Some(parse_name_entries(&payload)?))
    }

    async fn close_handle(&mut self, handle: &[u8]) {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, handle);
        if self.send_packet(SSH_FXP_CLOSE, &buf).await.is_ok() {
            let _ = self.recv_packet().await;
        }
    }

    async fn list_dir(&mut self, path: &str) -> Result<Vec<(String, bool, u64, i64)>, String> {
        let handle = self.opendir(path).await?;
        let mut all = Vec::new();
        while let Some(batch) = self.readdir(&handle).await? {
            for (name, is_dir, size, mtime) in batch {
                if crate::types::is_safe_remote_child_name(&name) {
                    all.push((name, is_dir, size, mtime));
                    if all.len() >= MAX_REMOTE_ENTRIES {
                        break;
                    }
                }
            }
            if all.len() >= MAX_REMOTE_ENTRIES {
                break;
            }
        }
        self.close_handle(&handle).await;
        Ok(all)
    }

    async fn read_file(&mut self, path: &str) -> Result<Vec<u8>, String> {
        self.read_file_from(path, 0).await
    }

    async fn read_file_from(&mut self, path: &str, start_offset: u64) -> Result<Vec<u8>, String> {
        let id = self.alloc_id();
        let mut open_buf = Vec::new();
        open_buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut open_buf, path.as_bytes());
        open_buf.extend_from_slice(&SSH_FXF_READ.to_be_bytes());
        open_buf.extend_from_slice(&0u32.to_be_bytes()); // empty attrs
        self.send_packet(SSH_FXP_OPEN, &open_buf).await?;
        let (ptype, payload) = self.recv_packet().await?;
        let handle = parse_handle_or_error(ptype, &payload)?;

        let mut out = Vec::new();
        let mut offset: u64 = start_offset;
        let max_end = start_offset.saturating_add(MAX_REMOTE_FILE_BYTES);
        // 64 KB SFTP read chunks with 8-way pipelining cuts high-RTT transfer time by ~8-16x
        const CHUNK_LEN: u32 = 64 * 1024;
        const PIPELINE: usize = 8;

        let mut eof_reached = false;
        while !eof_reached {
            let mut batch_ids: Vec<(u32, u64)> = Vec::with_capacity(PIPELINE);
            for k in 0..PIPELINE {
                let req_off = offset.saturating_add((k as u64) * (CHUNK_LEN as u64));
                if req_off > max_end {
                    break;
                }
                let rid = self.alloc_id();
                let mut rbuf = Vec::with_capacity(handle.len() + 20);
                rbuf.extend_from_slice(&rid.to_be_bytes());
                put_ssh_str(&mut rbuf, &handle);
                rbuf.extend_from_slice(&req_off.to_be_bytes());
                rbuf.extend_from_slice(&CHUNK_LEN.to_be_bytes());
                self.send_packet(SSH_FXP_READ, &rbuf).await?;
                batch_ids.push((rid, req_off));
            }
            if batch_ids.is_empty() {
                self.close_handle(&handle).await;
                return Err("SFTP 文件体积超过 64 MB 限制 / SFTP file exceeds 64 MB limit".into());
            }

            let mut received: std::collections::BTreeMap<u64, Option<Vec<u8>>> =
                std::collections::BTreeMap::new();
            let mut first_err: Option<String> = None;
            for _ in 0..batch_ids.len() {
                let (rt, rp) = self.recv_packet().await?;
                if rp.len() < 4 {
                    first_err.get_or_insert_with(|| "SFTP 响应包过短".into());
                    continue;
                }
                let resp_id = u32::from_be_bytes([rp[0], rp[1], rp[2], rp[3]]);
                let Some(req_off) = batch_ids
                    .iter()
                    .find(|(id, _)| *id == resp_id)
                    .map(|(_, o)| *o)
                else {
                    first_err.get_or_insert_with(|| {
                        format!("SFTP 响应序号不匹配 (resp_id={resp_id})")
                    });
                    continue;
                };
                if rt == SSH_FXP_STATUS {
                    match parse_status(&rp) {
                        Ok((code, _)) if code == SSH_FX_EOF => {
                            received.insert(req_off, None);
                        }
                        Ok((code, msg)) => {
                            first_err.get_or_insert_with(|| format!("SFTP 读取失败 ({code}): {msg}"));
                        }
                        Err(e) => {
                            first_err.get_or_insert(e);
                        }
                    }
                } else if rt == SSH_FXP_DATA {
                    let mut cur = 4usize;
                    match read_ssh_bytes(&rp, &mut cur) {
                        Ok(data) => {
                            received.insert(req_off, Some(data.to_vec()));
                        }
                        Err(e) => {
                            first_err.get_or_insert(e);
                        }
                    }
                } else {
                    first_err.get_or_insert_with(|| format!("SFTP 读取意外响应类型 {rt}"));
                }
            }
            if let Some(err) = first_err {
                self.close_handle(&handle).await;
                return Err(err);
            }

            // Reassemble strictly in ascending offset order; if server returned a short chunk,
            // resume cleanly from the exact end of the contiguous data we received.
            for (_, req_off) in &batch_ids {
                match received.remove(req_off) {
                    Some(Some(data)) if !data.is_empty() => {
                        if *req_off != offset {
                            // Earlier chunk was short; restart pipeline from exact `offset`
                            break;
                        }
                        out.extend_from_slice(&data);
                        offset += data.len() as u64;
                        if out.len() as u64 > MAX_REMOTE_FILE_BYTES {
                            self.close_handle(&handle).await;
                            return Err(
                                "SFTP 文件体积超过 64 MB 限制 / SFTP file exceeds 64 MB limit"
                                    .into(),
                            );
                        }
                        if (data.len() as u32) < CHUNK_LEN {
                            // Short read — next iteration will resume at exact `offset` (or hit EOF)
                            break;
                        }
                    }
                    _ => {
                        eof_reached = true;
                        break;
                    }
                }
            }
        }
        self.close_handle(&handle).await;
        Ok(out)
    }

    async fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        self.write_file_at(path, 0, data).await
    }

    async fn write_file_at(
        &mut self,
        path: &str,
        start_offset: u64,
        data: &[u8],
    ) -> Result<(), String> {
        let id = self.alloc_id();
        let mut open_buf = Vec::new();
        open_buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut open_buf, path.as_bytes());
        let flags = if start_offset == 0 {
            SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_TRUNC
        } else {
            // Preserve bytes [0..start_offset] when resuming a partial SFTP upload
            SSH_FXF_WRITE | SSH_FXF_CREAT
        };
        open_buf.extend_from_slice(&flags.to_be_bytes());
        open_buf.extend_from_slice(&0u32.to_be_bytes()); // empty attrs
        self.send_packet(SSH_FXP_OPEN, &open_buf).await?;
        let (ptype, payload) = self.recv_packet().await?;
        let handle = parse_handle_or_error(ptype, &payload)?;

        // 64 KB chunks with 8-way pipelined SSH_FXP_WRITE (cuts high-RTT upload time by ~8-16x)
        const WRITE_CHUNK: usize = 64 * 1024;
        const WRITE_PIPELINE: usize = 8;
        let mut offset: u64 = start_offset;
        let chunks: Vec<&[u8]> = data.chunks(WRITE_CHUNK).collect();
        for batch in chunks.chunks(WRITE_PIPELINE) {
            let mut pending_ids: Vec<u32> = Vec::with_capacity(batch.len());
            for chunk in batch {
                let wid = self.alloc_id();
                let mut wbuf = Vec::with_capacity(handle.len() + chunk.len() + 24);
                wbuf.extend_from_slice(&wid.to_be_bytes());
                put_ssh_str(&mut wbuf, &handle);
                wbuf.extend_from_slice(&offset.to_be_bytes());
                put_ssh_str(&mut wbuf, chunk);
                self.send_packet(SSH_FXP_WRITE, &wbuf).await?;
                pending_ids.push(wid);
                offset += chunk.len() as u64;
            }
            let mut first_err: Option<String> = None;
            for _ in 0..pending_ids.len() {
                let (wt, wp) = self.recv_packet().await?;
                if wt != SSH_FXP_STATUS {
                    first_err.get_or_insert_with(|| format!("SFTP 写入意外响应类型 {wt}"));
                    continue;
                }
                if wp.len() >= 4 {
                    let rid = u32::from_be_bytes([wp[0], wp[1], wp[2], wp[3]]);
                    if !pending_ids.contains(&rid) {
                        first_err.get_or_insert_with(|| {
                            format!("SFTP 写入响应序号不匹配 (resp_id={rid})")
                        });
                        continue;
                    }
                }
                match parse_status(&wp) {
                    Ok((code, _)) if code == SSH_FX_OK => {}
                    Ok((code, msg)) => {
                        first_err.get_or_insert_with(|| format!("SFTP 写入失败 ({code}): {msg}"));
                    }
                    Err(e) => {
                        first_err.get_or_insert(e);
                    }
                }
            }
            if let Some(err) = first_err {
                self.close_handle(&handle).await;
                return Err(err);
            }
        }
        self.close_handle(&handle).await;
        Ok(())
    }

    async fn mkdir(&mut self, path: &str) -> Result<(), String> {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, path.as_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes()); // empty attrs
        self.send_packet(SSH_FXP_MKDIR, &buf).await?;
        let (_, payload) = self.recv_packet().await?;
        let (code, msg) = parse_status(&payload)?;
        if code == SSH_FX_OK {
            Ok(())
        } else {
            Err(format!("SFTP MKDIR 失败 ({code}): {msg}"))
        }
    }

    async fn remove(&mut self, path: &str, is_dir: bool) -> Result<(), String> {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, path.as_bytes());
        self.send_packet(if is_dir { SSH_FXP_RMDIR } else { SSH_FXP_REMOVE }, &buf)
            .await?;
        let (_, payload) = self.recv_packet().await?;
        let (code, msg) = parse_status(&payload)?;
        if code == SSH_FX_OK {
            Ok(())
        } else {
            Err(format!("SFTP 删除失败 ({code}): {msg}"))
        }
    }

    async fn rename(&mut self, old_path: &str, new_path: &str) -> Result<(), String> {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, old_path.as_bytes());
        put_ssh_str(&mut buf, new_path.as_bytes());
        self.send_packet(SSH_FXP_RENAME, &buf).await?;
        let (_, payload) = self.recv_packet().await?;
        let (code, msg) = parse_status(&payload)?;
        if code == SSH_FX_OK {
            Ok(())
        } else {
            Err(format!("SFTP 重命名失败 ({code}): {msg}"))
        }
    }

    async fn set_mtime(&mut self, path: &str, unix_secs: i64) -> Result<(), String> {
        let id = self.alloc_id();
        let ts = u32::try_from(unix_secs.max(0)).unwrap_or(u32::MAX);
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, path.as_bytes());
        buf.extend_from_slice(&SSH_FILEXFER_ATTR_ACMODTIME.to_be_bytes());
        buf.extend_from_slice(&ts.to_be_bytes()); // atime
        buf.extend_from_slice(&ts.to_be_bytes()); // mtime
        self.send_packet(SSH_FXP_SETSTAT, &buf).await?;
        let (_, payload) = self.recv_packet().await?;
        let (code, msg) = parse_status(&payload)?;
        if code == SSH_FX_OK {
            Ok(())
        } else {
            Err(format!("SFTP SETSTAT 修改时间失败 ({code}): {msg}"))
        }
    }
}

impl RemoteBackend for SftpClient {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let target = self.remote_abs_path(sub_path);
            let entries = sftp.list_dir(&target).await?;
            Ok(RemoteTestResult {
                ok: true,
                protocol: RemoteProtocol::Sftp,
                summary: format!("SFTP 连接成功（当前目录 {} 项）", entries.len()),
                sample_entries: entries.len(),
            })
        })
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let root_sub = normalize_remote_rel_path(sub_path);
            let eff_max_depth = max_depth
                .map(|m| m.min(crate::types::DEFAULT_MAX_REMOTE_DEPTH))
                .unwrap_or(crate::types::DEFAULT_MAX_REMOTE_DEPTH);
            let mut results = Vec::new();
            let mut queue: VecDeque<(String, usize)> = VecDeque::new();
            let mut visited_dirs: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            visited_dirs.insert(String::new());
            queue.push_back((String::new(), 0));

            while let Some((rel_dir, depth)) = queue.pop_front() {
                if depth > eff_max_depth {
                    continue;
                }
                let combined_rel = join_remote_paths(&root_sub, &rel_dir);
                let query_path = self.remote_abs_path(&combined_rel);
                let children = sftp.list_dir(&query_path).await?;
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
        })
    }

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let path = self.remote_abs_path(full_rel_path);
            sftp.read_file(&path).await
        })
    }

    fn open_reader(&self) -> Result<Box<dyn crate::types::RemoteReader + '_>, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("初始化 SFTP 运行时失败: {e} / Failed to start SFTP runtime: {e}"))?;
        let sftp = rt.block_on(self.open_sftp_session())?;
        Ok(Box::new(SftpBatchReader {
            client: self,
            rt,
            sftp: Some(sftp),
        }))
    }

    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let clean = normalize_remote_rel_path(full_rel_path);
            if let Some((parent, _)) = clean.rsplit_once('/') {
                let mut acc = String::new();
                for seg in parent.split('/') {
                    acc = if acc.is_empty() {
                        seg.to_string()
                    } else {
                        format!("{acc}/{seg}")
                    };
                    let _ = sftp.mkdir(&self.remote_abs_path(&acc)).await;
                }
            }
            let path = self.remote_abs_path(&clean);
            sftp.write_file(&path, data).await
        })
    }

    fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let path = self.remote_abs_path(full_rel_path);
            sftp.mkdir(&path).await
        })
    }

    fn delete_path(&self, full_rel_path: &str, is_dir: bool) -> Result<(), String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let path = self.remote_abs_path(full_rel_path);
            sftp.remove(&path, is_dir).await
        })
    }

    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let path = self.remote_abs_path(full_rel_path);
            sftp.read_file_from(&path, offset).await
        })
    }

    fn write_bytes_at(
        &self,
        full_rel_path: &str,
        offset: u64,
        data: &[u8],
    ) -> Result<bool, String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let clean = normalize_remote_rel_path(full_rel_path);
            if let Some((parent, _)) = clean.rsplit_once('/') {
                let mut acc = String::new();
                for seg in parent.split('/') {
                    acc = if acc.is_empty() {
                        seg.to_string()
                    } else {
                        format!("{acc}/{seg}")
                    };
                    let _ = sftp.mkdir(&self.remote_abs_path(&acc)).await;
                }
            }
            let path = self.remote_abs_path(&clean);
            sftp.write_file_at(&path, offset, data).await?;
            Ok(true)
        })
    }

    fn supports_byte_resume(&self) -> bool {
        true
    }

    fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        reject_control_chars(old_path, "SFTP old_path")?;
        reject_control_chars(new_path, "SFTP new_path")?;
        let old_clean = normalize_remote_rel_path(old_path);
        let new_clean = normalize_remote_rel_path(new_path);
        if old_clean.is_empty() || new_clean.is_empty() {
            return Err("SFTP 重命名路径不能为空 / SFTP rename paths cannot be empty".into());
        }
        if old_clean == new_clean {
            return Ok(());
        }
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            if let Some((parent, _)) = new_clean.rsplit_once('/') {
                let mut acc = String::new();
                for seg in parent.split('/') {
                    acc = if acc.is_empty() {
                        seg.to_string()
                    } else {
                        format!("{acc}/{seg}")
                    };
                    let _ = sftp.mkdir(&self.remote_abs_path(&acc)).await;
                }
            }
            let src = self.remote_abs_path(&old_clean);
            let dst = self.remote_abs_path(&new_clean);
            sftp.rename(&src, &dst).await
        })
    }

    fn set_mtime(&self, path: &str, unix_secs: i64) -> Result<(), String> {
        reject_control_chars(path, "SFTP path")?;
        let clean = normalize_remote_rel_path(path);
        if clean.is_empty() {
            return Ok(());
        }
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let abs = self.remote_abs_path(&clean);
            sftp.set_mtime(&abs, unix_secs).await
        })
    }
}

struct SftpBatchReader<'a> {
    client: &'a SftpClient,
    rt: tokio::runtime::Runtime,
    sftp: Option<SftpSession>,
}

impl crate::types::RemoteReader for SftpBatchReader<'_> {
    fn read_bytes(&mut self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        let abs = self.client.remote_abs_path(full_rel_path);
        if let Some(ref mut sftp) = self.sftp {
            if let Ok(bytes) = self.rt.block_on(sftp.read_file(&abs)) {
                return Ok(bytes);
            }
        }
        // Reconnect once if the server closed the idle channel, then propagate exact error.
        let mut sftp = self.rt.block_on(self.client.open_sftp_session())?;
        let res = self.rt.block_on(sftp.read_file(&abs));
        if res.is_ok() {
            self.sftp = Some(sftp);
        } else {
            self.sftp = None;
        }
        res
    }
}

// ---------------------------------------------------------------------------
// SFTP v3 binary wire encoding / decoding helpers
// ---------------------------------------------------------------------------

pub(crate) fn encode_sftp_packet(ptype: u8, payload: &[u8]) -> Vec<u8> {
    let len = (1 + payload.len()) as u32;
    let mut out = Vec::with_capacity(4 + len as usize);
    out.extend_from_slice(&len.to_be_bytes());
    out.push(ptype);
    out.extend_from_slice(payload);
    out
}

pub(crate) fn put_ssh_str(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(bytes);
}

fn read_u32(data: &[u8], cur: &mut usize) -> Result<u32, String> {
    if *cur + 4 > data.len() {
        return Err("SFTP 响应截断 (u32)".into());
    }
    let val = u32::from_be_bytes([data[*cur], data[*cur + 1], data[*cur + 2], data[*cur + 3]]);
    *cur += 4;
    Ok(val)
}

fn read_u64(data: &[u8], cur: &mut usize) -> Result<u64, String> {
    if *cur + 8 > data.len() {
        return Err("SFTP 响应截断 (u64)".into());
    }
    let mut b = [0u8; 8];
    b.copy_from_slice(&data[*cur..*cur + 8]);
    *cur += 8;
    Ok(u64::from_be_bytes(b))
}

fn read_ssh_bytes<'a>(data: &'a [u8], cur: &mut usize) -> Result<&'a [u8], String> {
    let len = read_u32(data, cur)? as usize;
    if *cur + len > data.len() {
        return Err("SFTP 响应截断 (bytes)".into());
    }
    let slice = &data[*cur..*cur + len];
    *cur += len;
    Ok(slice)
}

fn parse_status(payload: &[u8]) -> Result<(u32, String), String> {
    let mut cur = 4usize; // skip req_id
    let code = read_u32(payload, &mut cur)?;
    let msg = if cur + 4 <= payload.len() {
        String::from_utf8_lossy(read_ssh_bytes(payload, &mut cur)?).into_owned()
    } else {
        String::new()
    };
    Ok((code, msg))
}

fn parse_handle_or_error(ptype: u8, payload: &[u8]) -> Result<Vec<u8>, String> {
    if ptype == SSH_FXP_STATUS {
        let (code, msg) = parse_status(payload)?;
        return Err(format!("SFTP 操作失败 ({code}): {msg}"));
    }
    if ptype != SSH_FXP_HANDLE {
        return Err(format!("SFTP 期望 HANDLE，实际收到类型 {ptype}"));
    }
    let mut cur = 4usize; // skip req_id
    Ok(read_ssh_bytes(payload, &mut cur)?.to_vec())
}

pub(crate) fn parse_name_entries(payload: &[u8]) -> Result<Vec<(String, bool, u64, i64)>, String> {
    let mut cur = 4usize; // skip req_id
    let count = read_u32(payload, &mut cur)? as usize;
    let mut out = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        let fname = String::from_utf8_lossy(read_ssh_bytes(payload, &mut cur)?).into_owned();
        let longname = String::from_utf8_lossy(read_ssh_bytes(payload, &mut cur)?).into_owned();
        let flags = read_u32(payload, &mut cur)?;
        let mut size = 0u64;
        let mut is_dir = longname.starts_with('d');
        let mut mtime_ms = 0i64;
        if (flags & SSH_FILEXFER_ATTR_SIZE) != 0 {
            size = read_u64(payload, &mut cur)?;
        }
        if (flags & SSH_FILEXFER_ATTR_UIDGID) != 0 {
            let _uid = read_u32(payload, &mut cur)?;
            let _gid = read_u32(payload, &mut cur)?;
        }
        if (flags & SSH_FILEXFER_ATTR_PERMISSIONS) != 0 {
            let perm = read_u32(payload, &mut cur)?;
            is_dir = (perm & S_IFMT) == S_IFDIR;
        }
        if (flags & SSH_FILEXFER_ATTR_ACMODTIME) != 0 {
            let _atime = read_u32(payload, &mut cur)?;
            let mtime = read_u32(payload, &mut cur)?;
            mtime_ms = i64::from(mtime) * 1000;
        }
        if (flags & SSH_FILEXFER_ATTR_EXTENDED) != 0 {
            let ext_count = read_u32(payload, &mut cur)?;
            for _ in 0..ext_count {
                let _k = read_ssh_bytes(payload, &mut cur)?;
                let _v = read_ssh_bytes(payload, &mut cur)?;
            }
        }
        out.push((fname, is_dir, size, mtime_ms));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Pure-Rust SSH Known Hosts, ~/.ssh/config & Agent Socket Helpers
// ---------------------------------------------------------------------------

const MAX_SSH_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

/// A parsed OpenSSH host key record imported from `~/.ssh/known_hosts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHostEntry {
    pub host_pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub key_type: String,
    pub fingerprint_sha256: String,
    pub is_hashed: bool,
}

/// Connection hints resolved for a target host from `~/.ssh/config`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConfigHint {
    pub host_alias: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_jump: Option<String>,
}

fn ssh_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn read_bounded_utf8(path: &std::path::Path, max_bytes: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn parse_host_and_port(token: &str) -> (String, Option<u16>, bool) {
    if token.starts_with("|1|") {
        return (token.to_string(), None, true);
    }
    if let Some(rest) = token.strip_prefix('[') {
        if let Some((host, after)) = rest.split_once(']') {
            let port = after.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
            return (host.to_string(), port, false);
        }
    }
    (token.to_string(), None, false)
}

/// Parses OpenSSH `known_hosts` text content into structured host key fingerprints (`SHA256:...`).
pub fn parse_known_hosts_str(content: &str) -> Vec<KnownHostEntry> {
    let mut entries = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        let hosts_field = if first == "@revoked" {
            continue;
        } else if first == "@cert-authority" {
            let Some(next) = parts.next() else {
                continue;
            };
            next
        } else {
            first
        };
        let (Some(key_type), Some(key_b64)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(key_bytes) = STANDARD.decode(key_b64) else {
            continue;
        };
        if key_bytes.is_empty() {
            continue;
        }
        let digest = Sha256::digest(&key_bytes);
        let fp = format!("SHA256:{}", STANDARD_NO_PAD.encode(digest));

        for raw_host in hosts_field.split(',') {
            let raw_host = raw_host.trim();
            if raw_host.is_empty() {
                continue;
            }
            let (host_pattern, port, is_hashed) = parse_host_and_port(raw_host);
            if host_pattern.is_empty() {
                continue;
            }
            entries.push(KnownHostEntry {
                host_pattern,
                port,
                key_type: key_type.to_string(),
                fingerprint_sha256: fp.clone(),
                is_hashed,
            });
        }
    }
    entries
}

/// Reads and parses `~/.ssh/known_hosts` safely (returns empty vec if absent or unreadable).
pub fn import_system_known_hosts() -> Vec<KnownHostEntry> {
    let Some(home) = ssh_home_dir() else {
        return Vec::new();
    };
    let path = home.join(".ssh").join("known_hosts");
    let Some(content) = read_bounded_utf8(&path, MAX_SSH_CONFIG_BYTES) else {
        return Vec::new();
    };
    parse_known_hosts_str(&content)
}

fn ssh_wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn ssh_host_block_matches(patterns_str: &str, host: &str) -> bool {
    let mut matched_positive = false;
    for tok in patterns_str.split_whitespace() {
        let clean = tok.trim_matches('"');
        if clean.is_empty() {
            continue;
        }
        if let Some(neg) = clean.strip_prefix('!') {
            if ssh_wildcard_match(neg, host) {
                return false;
            }
        } else if ssh_wildcard_match(clean, host) {
            matched_positive = true;
        }
    }
    matched_positive
}

fn strip_ssh_inline_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return line[..idx].trim(),
            _ => {}
        }
    }
    line.trim()
}

fn split_ssh_directive(line: &str) -> Option<(&str, &str)> {
    let clean = strip_ssh_inline_comment(line);
    if clean.is_empty() {
        return None;
    }
    let split_idx = clean.find(|c: char| c.is_whitespace() || c == '=')?;
    let key = clean[..split_idx].trim();
    let rest = clean[split_idx..].trim_start();
    let val = rest.strip_prefix('=').unwrap_or(rest).trim();
    if key.is_empty() || val.is_empty() {
        return None;
    }
    Some((key, val))
}

fn expand_ssh_tilde(raw: &str) -> String {
    let unquoted = raw.trim().trim_matches('"');
    if let Some(rest) = unquoted
        .strip_prefix("~/")
        .or_else(|| unquoted.strip_prefix("~\\"))
    {
        if let Some(home) = ssh_home_dir() {
            return home.join(rest).to_string_lossy().into_owned();
        }
    }
    unquoted.to_string()
}

/// Parses OpenSSH config text for `host` following OpenSSH first-match-wins semantics.
pub fn parse_ssh_config_str_for_host(content: &str, host: &str) -> Option<SshConfigHint> {
    let target = host.trim();
    if target.is_empty() {
        return None;
    }
    let mut hint = SshConfigHint {
        host_alias: target.to_string(),
        ..Default::default()
    };
    let mut active = true;
    let mut matched_any_directive = false;

    for raw_line in content.lines() {
        let Some((key, val)) = split_ssh_directive(raw_line) else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                active = ssh_host_block_matches(val, target);
            }
            "match" => {
                active = false;
            }
            "hostname" if active => {
                if hint.hostname.is_none() {
                    hint.hostname = Some(val.trim_matches('"').to_string());
                    matched_any_directive = true;
                }
            }
            "user" if active => {
                if hint.user.is_none() {
                    hint.user = Some(val.trim_matches('"').to_string());
                    matched_any_directive = true;
                }
            }
            "port" if active => {
                if hint.port.is_none() {
                    if let Ok(p) = val.trim_matches('"').parse::<u16>() {
                        hint.port = Some(p);
                        matched_any_directive = true;
                    }
                }
            }
            "identityfile" if active => {
                if hint.identity_file.is_none() {
                    hint.identity_file = Some(expand_ssh_tilde(val));
                    matched_any_directive = true;
                }
            }
            "proxyjump" if active => {
                if hint.proxy_jump.is_none() {
                    hint.proxy_jump = Some(val.trim_matches('"').to_string());
                    matched_any_directive = true;
                }
            }
            _ => {}
        }
    }

    if matched_any_directive {
        Some(hint)
    } else {
        None
    }
}

/// Resolves SSH connection hints for `host` from `~/.ssh/config`.
pub fn parse_ssh_config_for_host(host: &str) -> Option<SshConfigHint> {
    let home = ssh_home_dir()?;
    let path = home.join(".ssh").join("config");
    let content = read_bounded_utf8(&path, MAX_SSH_CONFIG_BYTES)?;
    parse_ssh_config_str_for_host(&content, host)
}

/// Inspects `SSH_AUTH_SOCK` to detect an active local SSH agent socket path.
pub fn detect_ssh_agent_socket() -> Option<String> {
    std::env::var("SSH_AUTH_SOCK")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sftp_v3_packet_framing_and_name_entry_parser_work() {
        let pkt = encode_sftp_packet(SSH_FXP_INIT, &3u32.to_be_bytes());
        assert_eq!(&pkt[..4], &5u32.to_be_bytes());
        assert_eq!(pkt[4], SSH_FXP_INIT);
        assert_eq!(&pkt[5..9], &3u32.to_be_bytes());

        // Construct a synthetic SSH_FXP_NAME payload with 1 dir + 1 file
        let mut payload = Vec::new();
        payload.extend_from_slice(&7u32.to_be_bytes()); // req_id
        payload.extend_from_slice(&2u32.to_be_bytes()); // count = 2

        // Entry 1: dir "etc"
        put_ssh_str(&mut payload, b"etc");
        put_ssh_str(&mut payload, b"drwxr-xr-x 2 root root 4096 Dec 13 10:00 etc");
        payload.extend_from_slice(
            &(SSH_FILEXFER_ATTR_SIZE | SSH_FILEXFER_ATTR_PERMISSIONS | SSH_FILEXFER_ATTR_ACMODTIME)
                .to_be_bytes(),
        );
        payload.extend_from_slice(&4096u64.to_be_bytes());
        payload.extend_from_slice(&(S_IFDIR | 0o755).to_be_bytes());
        payload.extend_from_slice(&1_797_156_000u32.to_be_bytes());
        payload.extend_from_slice(&1_797_156_000u32.to_be_bytes());

        // Entry 2: file "nginx.conf"
        put_ssh_str(&mut payload, b"nginx.conf");
        put_ssh_str(&mut payload, b"-rw-r--r-- 1 root root 1234 Dec 13 10:05 nginx.conf");
        payload.extend_from_slice(
            &(SSH_FILEXFER_ATTR_SIZE | SSH_FILEXFER_ATTR_PERMISSIONS).to_be_bytes(),
        );
        payload.extend_from_slice(&1234u64.to_be_bytes());
        payload.extend_from_slice(&(0o100_644u32).to_be_bytes());

        let parsed = parse_name_entries(&payload).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "etc");
        assert!(parsed[0].1);
        assert_eq!(parsed[0].3, 1_797_156_000_000);
        assert_eq!(parsed[1].0, "nginx.conf");
        assert!(!parsed[1].1);
        assert_eq!(parsed[1].2, 1234);
    }

    #[test]
    fn sftp_tofu_host_key_verification_rejects_unknown_and_mismatch_and_accepts_pinned() {
        let fp_a = "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU";
        let fp_b = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

        // 1. First connection with no pinned fingerprint must be rejected with structured TOFU prompt
        let dec_unknown = evaluate_host_fingerprint("", "ssh-ed25519", fp_a);
        assert_eq!(
            dec_unknown,
            HostKeyDecision::Untrusted {
                algorithm: "ssh-ed25519".into(),
                fingerprint: fp_a.into(),
            }
        );
        let msg_unknown = format_host_key_rejection("example.com", 22, &dec_unknown);
        assert!(msg_unknown.starts_with("[CLEARDIFF_SFTP_UNTRUSTED_HOST|example.com|22|ssh-ed25519|SHA256:"));

        // 2. Pinned matching fingerprint (tolerant of lowercase prefix & trailing '=') must be trusted
        let dec_ok = evaluate_host_fingerprint(
            "sha256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=",
            "ssh-ed25519",
            fp_a,
        );
        assert_eq!(dec_ok, HostKeyDecision::Trusted);

        // 3. Changed host key must be hard-rejected with MITM mismatch marker
        let dec_mismatch = evaluate_host_fingerprint(fp_a, "ssh-ed25519", fp_b);
        assert_eq!(
            dec_mismatch,
            HostKeyDecision::Mismatch {
                algorithm: "ssh-ed25519".into(),
                expected: fp_a.into(),
                actual: fp_b.into(),
            }
        );
        let msg_mismatch = format_host_key_rejection("example.com", 22, &dec_mismatch);
        assert!(msg_mismatch.starts_with("[CLEARDIFF_SFTP_HOST_KEY_MISMATCH|example.com|22|ssh-ed25519|"));
    }

    #[test]
    fn parses_known_hosts_and_ssh_config_with_first_match_wins() {
        // Test known_hosts with standard host, [host]:port, multiple aliases, hashed host, and @revoked
        let key_b64 = STANDARD.encode(b"mock-ed25519-public-key-blob");
        let kh = format!(
            "# comment line\n\
             prod.example.com,10.0.0.5 ssh-ed25519 {key_b64} ops@prod\n\
             [bastion.internal]:2222 ssh-ed25519 {key_b64}\n\
             |1|abc123=|def456= ssh-ed25519 {key_b64}\n\
             @revoked evil.example.com ssh-ed25519 {key_b64}\n"
        );
        let parsed = parse_known_hosts_str(&kh);
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0].host_pattern, "prod.example.com");
        assert_eq!(parsed[0].port, None);
        assert!(!parsed[0].is_hashed);
        assert!(parsed[0].fingerprint_sha256.starts_with("SHA256:"));
        assert_eq!(parsed[1].host_pattern, "10.0.0.5");
        assert_eq!(parsed[2].host_pattern, "bastion.internal");
        assert_eq!(parsed[2].port, Some(2222));
        assert!(parsed[3].is_hashed);

        // Test ~/.ssh/config parsing (first-match-wins, wildcards, negation, ProxyJump, = syntax)
        let cfg = r#"
            Host prod-app
                HostName 192.0.2.10
                User deploy
                Port 2200
                IdentityFile "~/.ssh/id_prod"
                ProxyJump bastion.example.com

            Host prod-* !prod-staging
                User fallback_user
                Port 2222
                IdentityFile ~/.ssh/id_fallback

            Host *
                User default_user
                Port 22
        "#;
        let prod = parse_ssh_config_str_for_host(cfg, "prod-app").unwrap();
        assert_eq!(prod.hostname.as_deref(), Some("192.0.2.10"));
        assert_eq!(prod.user.as_deref(), Some("deploy"));
        assert_eq!(prod.port, Some(2200));
        assert_eq!(prod.proxy_jump.as_deref(), Some("bastion.example.com"));
        assert!(prod
            .identity_file
            .as_deref()
            .is_some_and(|p| p.ends_with("id_prod")));

        let staging = parse_ssh_config_str_for_host(cfg, "prod-staging").unwrap();
        assert_eq!(staging.user.as_deref(), Some("default_user"));
        assert_eq!(staging.port, Some(22));

        let other = parse_ssh_config_str_for_host(cfg, "prod-db").unwrap();
        assert_eq!(other.user.as_deref(), Some("fallback_user"));
        assert_eq!(other.port, Some(2222));
    }

    #[test]
    fn encodes_sftp_rename_and_setstat_packets() {
        let mut rename_payload = Vec::new();
        rename_payload.extend_from_slice(&11u32.to_be_bytes());
        put_ssh_str(&mut rename_payload, b"/old.txt");
        put_ssh_str(&mut rename_payload, b"/new.txt");
        let pkt = encode_sftp_packet(SSH_FXP_RENAME, &rename_payload);
        assert_eq!(pkt[4], SSH_FXP_RENAME);

        let mut setstat_payload = Vec::new();
        setstat_payload.extend_from_slice(&12u32.to_be_bytes());
        put_ssh_str(&mut setstat_payload, b"/new.txt");
        setstat_payload.extend_from_slice(&SSH_FILEXFER_ATTR_ACMODTIME.to_be_bytes());
        setstat_payload.extend_from_slice(&1_700_000_000u32.to_be_bytes());
        setstat_payload.extend_from_slice(&1_700_000_000u32.to_be_bytes());
        let stat_pkt = encode_sftp_packet(SSH_FXP_SETSTAT, &setstat_payload);
        assert_eq!(stat_pkt[4], SSH_FXP_SETSTAT);
    }
}
