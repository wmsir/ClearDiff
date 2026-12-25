use std::backtrace::Backtrace;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use chrono::Utc;

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_TAIL_READ_BYTES: u64 = 64 * 1024;
const MAX_TAIL_LINES: usize = 200;
const MAX_CRASH_FILES_IN_REPORT: usize = 3;
const MAX_CRASH_BYTES_IN_REPORT: usize = 16 * 1024;

/// Scrubs bearer/basic tokens, embedded URL credentials, commercial license tokens,
/// activation codes, and key-value secrets before persisting logs or exporting diagnostics.
pub fn redact_sensitive_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let rest = &input[i..];

        // 1. Redact `CLEARDIFF1.<payload>.<sig>` signed license tokens
        if rest.starts_with("CLEARDIFF1.") {
            let tok_len = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(*b, b'.' | b'-' | b'_'))
                .count();
            out.push_str("CLEARDIFF1.[REDACTED]");
            i += tok_len.max("CLEARDIFF1.".len());
            continue;
        }

        // 2. Redact `https://user:pass@host` / `ftp://user:pass@host` / `sftp://user:pass@host`
        if let Some(scheme_len) = ["https://", "http://", "ftps://", "ftp://", "sftp://"]
            .iter()
            .find(|s| rest.len() >= s.len() && rest[..s.len()].eq_ignore_ascii_case(s))
            .map(|s| s.len())
        {
            let after = &rest[scheme_len..];
            let auth_end = after
                .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\'' | ')'))
                .unwrap_or(after.len());
            let authority = &after[..auth_end];
            if let Some(at_pos) = authority.rfind('@') {
                out.push_str(&rest[..scheme_len]);
                out.push_str("[REDACTED]@");
                out.push_str(&authority[at_pos + 1..]);
                i += scheme_len + auth_end;
                continue;
            }
        }

        // 3. Redact `Bearer <token>` / `Basic <b64>`
        let mut matched_auth = false;
        for prefix in ["Bearer ", "bearer ", "Basic ", "basic "] {
            if let Some(after) = rest.strip_prefix(prefix) {
                let tok_len = after
                    .bytes()
                    .take_while(|b| {
                        !b.is_ascii_whitespace()
                            && !matches!(*b, b'"' | b'\'' | b',' | b';' | b')' | b']' | b'}')
                    })
                    .count();
                if tok_len >= 6 {
                    out.push_str(prefix);
                    out.push_str("[REDACTED]");
                    i += prefix.len() + tok_len;
                    matched_auth = true;
                    break;
                }
            }
        }
        if matched_auth {
            continue;
        }

        // 3b. Redact raw JWT tokens (`eyJ... . eyJ... . ...`)
        if rest.starts_with("eyJ") {
            let jwt_len = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.'))
                .count();
            let cand = &rest[..jwt_len];
            if jwt_len >= 24 && cand.bytes().filter(|&b| b == b'.').count() == 2 {
                out.push_str("[REDACTED-JWT]");
                i += jwt_len;
                continue;
            }
        }

        // 4. Redact key=value / "key": "value" secrets (snake_case & camelCase, JSON & query/header)
        let mut matched_kv = false;
        let boundary_ok = i == 0
            || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_';
        if boundary_ok {
            for key in [
                "password",
                "passwd",
                "passphrase",
                "secret",
                "token",
                "apikey",
                "api_key",
                "access_key",
                "secret_key",
                "secretkey",
                "access_token",
                "accesstoken",
                "refresh_token",
                "refreshtoken",
                "session_token",
                "sessiontoken",
                "private_key",
                "privatekey",
                "authorization",
                "credential",
                "signature",
            ] {
                if rest.len() > key.len() + 1 && rest[..key.len()].eq_ignore_ascii_case(key) {
                    let mut sep_pos = key.len();
                    // Allow optional closing quote and spaces in JSON fields like `"accessToken": "..."`
                    if sep_pos < rest.len() && matches!(rest.as_bytes()[sep_pos], b'"' | b'\'') {
                        sep_pos += 1;
                    }
                    while sep_pos < rest.len() && rest.as_bytes()[sep_pos] == b' ' {
                        sep_pos += 1;
                    }
                    if sep_pos < rest.len() && matches!(rest.as_bytes()[sep_pos], b'=' | b':') {
                        let mut v_start = sep_pos + 1;
                        while v_start < rest.len()
                            && matches!(rest.as_bytes()[v_start], b' ' | b'"' | b'\'')
                        {
                            v_start += 1;
                        }
                        if key == "authorization" {
                            for scheme in [
                                "Bearer ",
                                "Basic ",
                                "Digest ",
                                "Token ",
                                "AWS4-HMAC-SHA256 ",
                            ] {
                                if rest.len() > v_start + scheme.len()
                                    && rest[v_start..v_start + scheme.len()]
                                        .eq_ignore_ascii_case(scheme)
                                {
                                    v_start += scheme.len();
                                    break;
                                }
                            }
                        }
                        let v_len = rest[v_start..]
                            .bytes()
                            .take_while(|b| {
                                !b.is_ascii_whitespace()
                                    && !matches!(
                                        *b,
                                        b'&' | b';' | b',' | b'"' | b'\'' | b')' | b'}' | b']'
                                    )
                            })
                            .count();
                        if v_len > 0 {
                            out.push_str(&rest[..v_start]);
                            out.push_str("[REDACTED]");
                            i += v_start + v_len;
                            matched_kv = true;
                            break;
                        }
                    }
                }
            }
        }
        if matched_kv {
            continue;
        }

        // Advance one UTF-8 char
        let Some(ch) = rest.chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();
static LOG_LOCK: Mutex<()> = Mutex::new(());
static HOOK_INSTALLED: OnceLock<()> = OnceLock::new();

pub fn logs_dir_for(workspace_dir: &Path) -> PathBuf {
    workspace_dir.join("logs")
}

/// Initializes local rolling logging and installs a panic hook that writes a sanitized
/// crash report into `<workspace_dir>/logs/` (never auto-uploaded, never logs file contents).
pub fn init(workspace_dir: &Path, portable: bool) {
    let dir = logs_dir_for(workspace_dir);
    let _ = fs::create_dir_all(&dir);
    let _ = LOG_DIR.set(dir);

    log_event(
        "INFO",
        &format!(
            "ClearDiff v{} started (os={}, arch={}, portable={})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            portable
        ),
    );

    let _ = HOOK_INSTALLED.get_or_init(|| {
        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // Do not record false crash reports for expected `catch_unwind` boundaries
            // (e.g. malformed PDF files caught cleanly inside `cleardiff_core::document`).
            if cleardiff_core::is_panic_hook_suppressed() {
                return;
            }
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "non-string panic payload".to_string()
            };
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".to_string());
            let thread_name = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_string();
            let bt = Backtrace::force_capture();
            let now = Utc::now();

            let report = format!(
                "ClearDiff Crash Report\n\
                 Timestamp (UTC): {}\n\
                 Version: {}\n\
                 Platform: {} / {}\n\
                 Thread: {}\n\
                 Location: {}\n\
                 Message: {}\n\n\
                 Backtrace:\n{}\n",
                now.to_rfc3339(),
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH,
                thread_name,
                location,
                payload,
                bt
            );

            if let Some(dir) = LOG_DIR.get() {
                let _ = fs::create_dir_all(dir);
                let filename = format!("crash-{}.log", now.format("%Y%m%d-%H%M%S"));
                let sanitized_report = redact_sensitive_text(&report);
                let target = dir.join(filename);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    if let Ok(mut f) = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&target)
                    {
                        let _ = f.write_all(sanitized_report.as_bytes());
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = fs::write(&target, sanitized_report.as_bytes());
                }
            }
            log_event(
                "PANIC",
                &format!("thread={thread_name} location={location} msg={payload}"),
            );
            prev_hook(info);
        }));
    });
}

fn append_line_to_dir(dir: &Path, level: &str, message: &str) {
    let _guard = match LOG_LOCK.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let log_path = dir.join("cleardiff.log");
    if let Ok(meta) = fs::metadata(&log_path) {
        if meta.len() >= MAX_LOG_BYTES {
            let rotated = dir.join("cleardiff.log.1");
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(&log_path, &rotated);
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let ts = Utc::now().to_rfc3339();
        let clean_msg = redact_sensitive_text(&message.replace(['\r', '\n'], " "));
        let _ = writeln!(f, "[{ts}] [{level}] {clean_msg}");
    }
}

pub fn log_event(level: &str, message: &str) {
    if let Some(dir) = LOG_DIR.get() {
        append_line_to_dir(dir, level, message);
    }
}

fn read_tail_lines(path: &Path, max_lines: usize) -> String {
    let Ok(mut f) = File::open(path) else {
        return String::new();
    };
    let Ok(meta) = f.metadata() else {
        return String::new();
    };
    let file_len = meta.len();
    let start_offset = file_len.saturating_sub(MAX_TAIL_READ_BYTES);
    if start_offset > 0 && f.seek(SeekFrom::Start(start_offset)).is_err() {
        return String::new();
    }
    let mut buf = Vec::with_capacity((file_len - start_offset) as usize);
    if f.take(MAX_TAIL_READ_BYTES + 1).read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    // Drop potentially truncated first line when seeking mid-file
    if start_offset > 0 && lines.len() > 1 {
        lines.remove(0);
    }
    let start = lines.len().saturating_sub(max_lines);
    redact_sensitive_text(&lines[start..].join("\n"))
}

/// Builds a local plain-text diagnostics report for user-initiated export.
pub fn build_diagnostics_report(workspace_dir: &Path, portable: bool) -> String {
    let mut out = String::with_capacity(4096);
    out.push_str("======================================================================\n");
    out.push_str("明镜比对 ClearDiff 本地诊断报告 / ClearDiff Local Diagnostics Report\n");
    out.push_str("======================================================================\n");
    out.push_str(
        "隐私提示 / Privacy Notice:\n\
         本报告仅在您主动点击「导出诊断信息」时于本地生成，绝不会自动上传。\n\
         报告不含您的对比文件内容；发送给技术支持 (admin@fwpt.cn) 前请自行核查。\n\n",
    );
    out.push_str(&format!("Generated (UTC): {}\n", Utc::now().to_rfc3339()));
    out.push_str(&format!("App Version:     {}\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!(
        "OS / Arch:       {} / {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    out.push_str(&format!("Portable Mode:   {}\n", portable));
    out.push_str(&format!(
        "Workspace Dir:   {}\n",
        cleardiff_core::clean_display_path(workspace_dir)
    ));

    let dir = logs_dir_for(workspace_dir);
    out.push_str("\n----------------------------------------------------------------------\n");
    out.push_str("Recent Application Log (cleardiff.log)\n");
    out.push_str("----------------------------------------------------------------------\n");
    let log_tail = read_tail_lines(&dir.join("cleardiff.log"), MAX_TAIL_LINES);
    if log_tail.is_empty() {
        out.push_str("(no log entries recorded yet)\n");
    } else {
        out.push_str(&log_tail);
        out.push('\n');
    }

    let mut crash_files: Vec<PathBuf> = fs::read_dir(&dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("crash-") && n.ends_with(".log"))
        })
        .collect();
    crash_files.sort();
    crash_files.reverse();

    out.push_str("\n----------------------------------------------------------------------\n");
    out.push_str(&format!(
        "Recent Crash Reports (found: {})\n",
        crash_files.len()
    ));
    out.push_str("----------------------------------------------------------------------\n");
    if crash_files.is_empty() {
        out.push_str("(none — no crashes recorded)\n");
    } else {
        for path in crash_files.into_iter().take(MAX_CRASH_FILES_IN_REPORT) {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("crash.log");
            out.push_str(&format!("\n--- {name} ---\n"));
            if let Ok(f) = File::open(&path) {
                let mut raw_buf = Vec::new();
                if f.take((MAX_CRASH_BYTES_IN_REPORT + 1) as u64)
                    .read_to_end(&mut raw_buf)
                    .is_ok()
                {
                    let truncated = raw_buf.len() > MAX_CRASH_BYTES_IN_REPORT;
                    if truncated {
                        raw_buf.truncate(MAX_CRASH_BYTES_IN_REPORT);
                    }
                    let sanitized = redact_sensitive_text(&String::from_utf8_lossy(&raw_buf));
                    out.push_str(&sanitized);
                    if truncated {
                        out.push_str("\n...(truncated)...\n");
                    } else if !sanitized.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_diagnostics_report_with_logs_and_crash_files() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff-diag-test-{}", uuid::Uuid::new_v4()));
        let dir = logs_dir_for(&tmp);
        append_line_to_dir(&dir, "INFO", "startup ok");
        append_line_to_dir(&dir, "WARN", "sample warning\nwith newline");
        fs::write(
            dir.join("crash-20261207-120000.log"),
            "ClearDiff Crash Report\nMessage: synthetic test\n",
        )
        .unwrap();

        let report = build_diagnostics_report(&tmp, true);
        assert!(report.contains(env!("CARGO_PKG_VERSION")));
        assert!(report.contains("Portable Mode:   true"));
        assert!(report.contains("startup ok"));
        assert!(report.contains("sample warning with newline"));
        assert!(report.contains("crash-20261207-120000.log"));
        assert!(report.contains("synthetic test"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn redacts_tokens_passwords_and_url_credentials_in_diagnostics() {
        let raw = "Authorization: Bearer eyJhbGciOiJFZERTQSJ9.abc.def \
                   https://alice:SuperSecret99@dav.example.com/path?token=tok_123456&password=pw9 \
                   CLEARDIFF1.eyJsaWNlbnNlSWQiOiJDRC0xIn0.deadbeef \
                   Basic dXNlcjpwYXNzMTIz";
        let scrubbed = redact_sensitive_text(raw);
        assert!(!scrubbed.contains("eyJhbGciOiJFZERTQSJ9"));
        assert!(!scrubbed.contains("SuperSecret99"));
        assert!(!scrubbed.contains("tok_123456"));
        assert!(!scrubbed.contains("pw9"));
        assert!(!scrubbed.contains("deadbeef"));
        assert!(!scrubbed.contains("dXNlcjpwYXNzMTIz"));
        assert!(scrubbed.contains("https://[REDACTED]@dav.example.com/path"));
        assert!(scrubbed.contains("CLEARDIFF1.[REDACTED]"));
        assert!(scrubbed.contains("Bearer [REDACTED]"));
        assert!(scrubbed.contains("Basic [REDACTED]"));
    }

    #[test]
    fn suppressed_panic_hook_does_not_write_false_crash_report() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff-diag-suppress-{}", uuid::Uuid::new_v4()));
        init(&tmp, false);
        let dir = logs_dir_for(&tmp);
        let before: usize = fs::read_dir(&dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("crash-"))
            .count();

        let caught = cleardiff_core::with_suppressed_panic_hook(|| {
            std::panic::catch_unwind(|| {
                panic!("simulated malformed PDF panic");
            })
        });
        assert!(caught.is_err());

        let after: usize = fs::read_dir(&dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("crash-"))
            .count();
        assert_eq!(before, after, "suppressed panic must not emit crash-*.log");

        let _ = fs::remove_dir_all(&tmp);
    }
}
