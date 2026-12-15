//! Pure-Rust SFTP v3 client built directly on `russh 0.49` (zero libssh2 / OpenSSL / aws-lc-rs).
//! Supports both password authentication and OpenSSH private key authentication (with optional passphrase).

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use russh::client;
use russh_keys::key::PrivateKeyWithHashAlg;
use russh_keys::PublicKey;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::types::{
    join_remote_paths, normalize_remote_rel_path, RemoteBackend, RemoteEntry, RemoteProfile,
    RemoteProtocol, RemoteSecret, RemoteTestResult, MAX_REMOTE_ENTRIES, MAX_REMOTE_FILE_BYTES,
};

// SFTP v3 packet types (draft-ietf-secsh-filexfer-02)
const SSH_FXP_INIT: u8 = 1;
const SSH_FXP_VERSION: u8 = 2;
const SSH_FXP_OPEN: u8 = 3;
const SSH_FXP_CLOSE: u8 = 4;
const SSH_FXP_READ: u8 = 5;
const SSH_FXP_WRITE: u8 = 6;
const SSH_FXP_OPENDIR: u8 = 11;
const SSH_FXP_READDIR: u8 = 12;
const SSH_FXP_REMOVE: u8 = 13;
const SSH_FXP_MKDIR: u8 = 14;
const SSH_FXP_RMDIR: u8 = 15;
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

struct AcceptAnyHostKey;

#[async_trait]
impl client::Handler for AcceptAnyHostKey {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &PublicKey,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

pub struct SftpClient {
    host: String,
    port: u16,
    username: String,
    password: String,
    private_key_path: String,
    passphrase: String,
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
            .map_err(|e| format!("初始化 SFTP 运行时失败: {e}"))?;
        rt.block_on(fut)
    }

    async fn open_sftp_session(&self) -> Result<SftpSession, String> {
        let cfg = Arc::new(client::Config {
            inactivity_timeout: Some(Duration::from_secs(30)),
            ..Default::default()
        });
        let addr = format!("{}:{}", self.host, self.port);
        let mut handle = tokio::time::timeout(
            Duration::from_secs(15),
            client::connect(cfg, &addr, AcceptAnyHostKey),
        )
        .await
        .map_err(|_| format!("连接 SFTP 服务器超时 ({addr})"))?
        .map_err(|e| format!("无法连接 SFTP 服务器 ({addr}): {e}"))?;

        let mut authed = false;
        if !self.private_key_path.is_empty() {
            let key_path = Path::new(&self.private_key_path);
            let pass_opt = if self.passphrase.is_empty() {
                None
            } else {
                Some(self.passphrase.as_str())
            };
            let key_pair = russh_keys::load_secret_key(key_path, pass_opt)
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
    _handle: client::Handle<AcceptAnyHostKey>,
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
                if name != "." && name != ".." {
                    all.push((name, is_dir, size, mtime));
                }
            }
        }
        self.close_handle(&handle).await;
        Ok(all)
    }

    async fn read_file(&mut self, path: &str) -> Result<Vec<u8>, String> {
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
        let mut offset: u64 = 0;
        let chunk_len: u32 = 32 * 1024;
        loop {
            let rid = self.alloc_id();
            let mut rbuf = Vec::new();
            rbuf.extend_from_slice(&rid.to_be_bytes());
            put_ssh_str(&mut rbuf, &handle);
            rbuf.extend_from_slice(&offset.to_be_bytes());
            rbuf.extend_from_slice(&chunk_len.to_be_bytes());
            self.send_packet(SSH_FXP_READ, &rbuf).await?;
            let (rt, rp) = self.recv_packet().await?;
            if rt == SSH_FXP_STATUS {
                let (code, msg) = parse_status(&rp)?;
                if code == SSH_FX_EOF {
                    break;
                }
                self.close_handle(&handle).await;
                return Err(format!("SFTP 读取失败 ({code}): {msg}"));
            }
            if rt != SSH_FXP_DATA {
                self.close_handle(&handle).await;
                return Err(format!("SFTP 读取意外响应类型 {rt}"));
            }
            let mut cur = 4usize; // skip req id
            let data = read_ssh_bytes(&rp, &mut cur)?;
            if data.is_empty() {
                break;
            }
            out.extend_from_slice(data);
            offset += data.len() as u64;
            if out.len() as u64 > MAX_REMOTE_FILE_BYTES {
                self.close_handle(&handle).await;
                return Err("SFTP 文件体积超过 64 MB 限制 / SFTP file exceeds 64 MB limit".into());
            }
        }
        self.close_handle(&handle).await;
        Ok(out)
    }

    async fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        let id = self.alloc_id();
        let mut open_buf = Vec::new();
        open_buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut open_buf, path.as_bytes());
        open_buf.extend_from_slice(&(SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_TRUNC).to_be_bytes());
        open_buf.extend_from_slice(&0u32.to_be_bytes()); // empty attrs
        self.send_packet(SSH_FXP_OPEN, &open_buf).await?;
        let (ptype, payload) = self.recv_packet().await?;
        let handle = parse_handle_or_error(ptype, &payload)?;

        let mut offset: u64 = 0;
        for chunk in data.chunks(32 * 1024) {
            let wid = self.alloc_id();
            let mut wbuf = Vec::new();
            wbuf.extend_from_slice(&wid.to_be_bytes());
            put_ssh_str(&mut wbuf, &handle);
            wbuf.extend_from_slice(&offset.to_be_bytes());
            put_ssh_str(&mut wbuf, chunk);
            self.send_packet(SSH_FXP_WRITE, &wbuf).await?;
            let (wt, wp) = self.recv_packet().await?;
            if wt != SSH_FXP_STATUS {
                self.close_handle(&handle).await;
                return Err(format!("SFTP 写入意外响应类型 {wt}"));
            }
            let (code, msg) = parse_status(&wp)?;
            if code != SSH_FX_OK {
                self.close_handle(&handle).await;
                return Err(format!("SFTP 写入失败 ({code}): {msg}"));
            }
            offset += chunk.len() as u64;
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
            let mut results = Vec::new();
            let mut queue: VecDeque<(String, usize)> = VecDeque::new();
            queue.push_back((String::new(), 0));

            while let Some((rel_dir, depth)) = queue.pop_front() {
                if let Some(md) = max_depth {
                    if depth > md {
                        continue;
                    }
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
                    if is_dir && max_depth.is_none_or(|md| depth < md) {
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
}
