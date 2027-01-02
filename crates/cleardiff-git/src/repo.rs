use std::fmt::Write;
use std::io::{Read, Write as IoWrite};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cleardiff_core::{clean_display_path, validate_path, CoreError, CoreResult};

use crate::{
    GitCommitInfo, GitReflogEntry, GitRepoInfo, GitStashInfo, GitSubmoduleStatus,
    GitWorktreeEntry, REF_INDEX, REF_WORKING_TREE,
};

pub(crate) const GIT_BIN_NOT_FOUND_MSG: &str =
    "未找到 git 可执行文件，请确认已安装 Git 并加入系统 PATH / git executable not found in PATH";

/// Creates a hardened `git` command pre-configured to avoid interactive prompts,
/// octal path quoting, ANSI colors, Windows console flashes, and untrusted repo
/// hooks/fsmonitor/external-diff/ext-protocol code execution.
pub fn git_command(repo_root: Option<&Path>) -> Command {
    let mut cmd = Command::new("git");
    if let Some(dir) = repo_root {
        cmd.current_dir(dir);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("LC_MESSAGES", "C");
    cmd.args([
        "--no-pager",
        "-c",
        "core.quotepath=false",
        "-c",
        "color.ui=false",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.fsmonitorHookVersion=0",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "diff.external=",
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "core.sshCommand=false",
        "-c",
        "credential.helper=",
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn map_spawn_err(err: std::io::Error) -> CoreError {
    if err.kind() == std::io::ErrorKind::NotFound {
        CoreError::NotFound(GIT_BIN_NOT_FOUND_MSG.to_string())
    } else {
        CoreError::Io(err)
    }
}

pub(crate) fn run_git_raw(repo_root: Option<&Path>, args: &[&str]) -> CoreResult<Output> {
    git_command(repo_root)
        .args(args)
        .output()
        .map_err(map_spawn_err)
}

/// Runs `git` with extra environment variables (e.g. `GIT_LITERAL_PATHSPECS=1` so user-supplied
/// paths are never interpreted as pathspec magic/globs, or `GIT_OPTIONAL_LOCKS=0` for read-only
/// status queries that must not take the index lock).
pub(crate) fn run_git_env(
    repo_root: Option<&Path>,
    envs: &[(&str, &str)],
    args: &[&str],
) -> CoreResult<Output> {
    let mut cmd = git_command(repo_root);
    for (key, value) in envs {
        cmd.env(key, value);
    }
    cmd.args(args).output().map_err(map_spawn_err)
}

/// Hardened `git` command for explicit user-initiated remote sync operations (`fetch` / `pull` /
/// `push`). Keeps non-interactive prompt suppression, hook/fsmonitor/ext-protocol hardening,
/// neutralizes any untrusted repo-local `core.sshCommand` or `credential.helper`, and uses
/// non-interactive SSH batch mode.
pub(crate) fn git_remote_command(repo_root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo_root);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("LC_MESSAGES", "C");
    cmd.args([
        "--no-pager",
        "-c",
        "core.quotepath=false",
        "-c",
        "color.ui=false",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.fsmonitorHookVersion=0",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "diff.external=",
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "credential.interactive=never",
        "-c",
        "core.sshCommand=ssh -o BatchMode=yes -o ConnectTimeout=15",
    ]);
    // Neutralize any repo-local `.git/config` credential.helper to prevent untrusted repo RCE
    // while still permitting the user's own global/system OS credential manager.
    let has_local_helper = run_git_raw(
        Some(repo_root),
        &["config", "--local", "--get-all", "credential.helper"],
    )
    .is_ok_and(|out| out.status.success() && !out.stdout.is_empty());
    if has_local_helper {
        cmd.args(["-c", "credential.helper="]);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Runs a prepared `git` command with both a strict wall-clock timeout and strict stdout/stderr
/// memory caps, draining both pipes concurrently to prevent deadlocks and killing the child if
/// either limit is exceeded.
pub(crate) fn run_git_cmd_with_timeout(
    mut cmd: Command,
    envs: &[(&str, &str)],
    args: &[&str],
    max_stdout_bytes: u64,
    timeout: Duration,
    label: &str,
) -> CoreResult<Output> {
    const MAX_STDERR_BYTES: u64 = 1024 * 1024;

    for (key, value) in envs {
        cmd.env(key, value);
    }
    let mut child = cmd
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(map_spawn_err)?;

    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| CoreError::Internal("无法捕获 git 标准输出".to_string()))?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| CoreError::Internal("无法捕获 git 标准错误".to_string()))?;

    let overflowed = Arc::new(AtomicBool::new(false));
    let overflowed_reader = Arc::clone(&overflowed);
    let limit = max_stdout_bytes.saturating_add(1);

    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.take(limit).read_to_end(&mut buf);
        if buf.len() as u64 > max_stdout_bytes {
            overflowed_reader.store(true, Ordering::Release);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut err_buf = Vec::new();
        let _ = stderr_pipe.take(MAX_STDERR_BYTES).read_to_end(&mut err_buf);
        err_buf
    });

    let deadline = Instant::now() + timeout;
    let mut sleep_ms = 2u64;
    let status = loop {
        if overflowed.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_handle.join();
            let _ = stderr_handle.join();
            return Err(CoreError::FileTooLarge(format!(
                "{label} 超过大小上限 ({} MB) / Exceeds output size limit",
                max_stdout_bytes / (1024 * 1024)
            )));
        }
        if let Some(exit_status) = child.try_wait().map_err(CoreError::Io)? {
            break exit_status;
        }
        let now = Instant::now();
        if now >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_handle.join();
            let _ = stderr_handle.join();
            return Err(CoreError::Internal(format!(
                "{label} 执行超时（超过 {} 秒）/ {label} timed out after {}s",
                timeout.as_secs(),
                timeout.as_secs()
            )));
        }
        let remaining = deadline.saturating_duration_since(now);
        std::thread::sleep(Duration::from_millis(sleep_ms).min(remaining));
        sleep_ms = (sleep_ms * 2).min(25);
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    if stdout.len() as u64 > max_stdout_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "{label} 超过大小上限 ({} MB) / Exceeds output size limit",
            max_stdout_bytes / (1024 * 1024)
        )));
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

pub(crate) fn run_git_local_timeout(
    repo_root: &Path,
    envs: &[(&str, &str)],
    args: &[&str],
    max_stdout_bytes: u64,
    timeout: Duration,
    label: &str,
) -> CoreResult<Output> {
    let cmd = git_command(Some(repo_root));
    run_git_cmd_with_timeout(cmd, envs, args, max_stdout_bytes, timeout, label)
}

pub(crate) fn run_git_remote_timeout(
    repo_root: &Path,
    envs: &[(&str, &str)],
    args: &[&str],
    max_stdout_bytes: u64,
    timeout: Duration,
    label: &str,
) -> CoreResult<Output> {
    let cmd = git_remote_command(repo_root);
    run_git_cmd_with_timeout(cmd, envs, args, max_stdout_bytes, timeout, label)
}

/// Scrubs embedded URL credentials (`https://user:pass@host`, `https://token@host`,
/// `ssh://user:pass@host`, etc.) and `Authorization:` headers so secrets never leak in Git output.
pub(crate) fn scrub_git_credentials(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(scheme_pos) = rest.find("://") {
        let prefix = &rest[..scheme_pos];
        let scheme_start = prefix
            .bytes()
            .rposition(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'+' | b'-' | b'.'))
            .map_or(0, |i| i + 1);
        let scheme = &prefix[scheme_start..];
        let after_scheme = &rest[scheme_pos + 3..];
        let auth_end = after_scheme
            .char_indices()
            .find(|&(_, c)| {
                matches!(
                    c,
                    '/' | '?' | '#' | '\'' | '"' | ')' | '>' | ']' | '\r' | '\n'
                ) || c.is_whitespace()
            })
            .map_or(after_scheme.len(), |(i, _)| i);
        let authority = &after_scheme[..auth_end];

        out.push_str(&rest[..scheme_pos + 3]);
        let scheme_lower = scheme.to_ascii_lowercase();
        let redact_any_userinfo = matches!(scheme_lower.as_str(), "http" | "https");
        let redact_colon_userinfo =
            matches!(scheme_lower.as_str(), "ssh" | "git" | "ftp" | "ftps");

        if let Some(at_pos) = authority.rfind('@') {
            let userinfo = &authority[..at_pos];
            let host = &authority[at_pos + 1..];
            if !userinfo.is_empty()
                && (redact_any_userinfo || (redact_colon_userinfo && userinfo.contains(':')))
            {
                out.push_str("***@");
                out.push_str(host);
            } else {
                out.push_str(authority);
            }
        } else {
            out.push_str(authority);
        }
        rest = &after_scheme[auth_end..];
    }
    out.push_str(rest);

    // Also redact inline HTTP Authorization headers if present in verbose trace output.
    if out.to_ascii_lowercase().contains("authorization:") {
        let mut scrubbed_lines = Vec::new();
        for line in out.split('\n') {
            let trimmed_start = line.trim_start();
            let lower = trimmed_start.to_ascii_lowercase();
            if lower.starts_with("authorization:") {
                let indent_len = line.len() - trimmed_start.len();
                let cr = if line.ends_with('\r') { "\r" } else { "" };
                scrubbed_lines.push(format!("{}Authorization: ***{cr}", &line[..indent_len]));
            } else {
                scrubbed_lines.push(line.to_string());
            }
        }
        return scrubbed_lines.join("\n");
    }
    out
}

/// Runs `git` while strictly bounding stdout bytes to prevent unbounded RAM growth / OOM.
pub fn run_git_bounded(
    repo_root: Option<&Path>,
    envs: &[(&str, &str)],
    args: &[&str],
    max_stdout_bytes: u64,
    label: &str,
) -> CoreResult<Output> {
    let mut cmd = git_command(repo_root);
    for (key, value) in envs {
        cmd.env(key, value);
    }
    let mut child = cmd
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(map_spawn_err)?;

    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| CoreError::Internal("无法捕获 git 标准输出".to_string()))?;
    let stderr_handle = child.stderr.take().map(|stderr_pipe| {
        std::thread::spawn(move || {
            let mut err_buf = Vec::new();
            let _ = stderr_pipe.take(1024 * 1024).read_to_end(&mut err_buf);
            err_buf
        })
    });

    let mut stdout = Vec::new();
    let limit = max_stdout_bytes.saturating_add(1);
    stdout_pipe
        .by_ref()
        .take(limit)
        .read_to_end(&mut stdout)
        .map_err(CoreError::Io)?;

    if stdout.len() as u64 > max_stdout_bytes {
        let _ = child.kill();
        let _ = child.wait();
        if let Some(h) = stderr_handle {
            let _ = h.join();
        }
        return Err(CoreError::FileTooLarge(format!(
            "{label} 超过大小上限 ({} MB) / Exceeds output size limit",
            max_stdout_bytes / (1024 * 1024)
        )));
    }

    let status = child.wait().map_err(CoreError::Io)?;
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

pub(crate) fn run_git_with_stdin_owned(
    repo_root: Option<&Path>,
    envs: &[(&str, &str)],
    args: &[&str],
    stdin_owned: Vec<u8>,
    max_stdout_bytes: u64,
    label: &str,
) -> CoreResult<Output> {
    let mut cmd = git_command(repo_root);
    for (key, value) in envs {
        cmd.env(key, value);
    }
    let mut child = cmd
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(map_spawn_err)?;
    let writer = child.stdin.take().map(|mut stdin| {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&stdin_owned);
        })
    });
    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| CoreError::Internal("无法捕获 git 标准输出".to_string()))?;
    let stderr_handle = child.stderr.take().map(|stderr_pipe| {
        std::thread::spawn(move || {
            let mut err_buf = Vec::new();
            let _ = stderr_pipe.take(1024 * 1024).read_to_end(&mut err_buf);
            err_buf
        })
    });

    let mut stdout = Vec::new();
    let limit = max_stdout_bytes.saturating_add(1);
    stdout_pipe
        .by_ref()
        .take(limit)
        .read_to_end(&mut stdout)
        .map_err(CoreError::Io)?;

    if stdout.len() as u64 > max_stdout_bytes {
        drop(stdout_pipe);
        let _ = child.kill();
        let _ = child.wait();
        if let Some(h) = writer {
            let _ = h.join();
        }
        if let Some(h) = stderr_handle {
            let _ = h.join();
        }
        return Err(CoreError::FileTooLarge(format!(
            "{label} 超过大小上限 ({} MB) / Exceeds output size limit",
            max_stdout_bytes / (1024 * 1024)
        )));
    }

    let status = child.wait().map_err(CoreError::Io)?;
    if let Some(handle) = writer {
        let _ = handle.join();
    }
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Resolves a validated relative path inside `repo_root`, rejecting any symlink or NTFS junction
/// along intermediate or leaf components and verifying canonical containment under `repo_root`.
pub fn resolve_confined_worktree_path(repo_root: &Path, norm_rel: &str) -> CoreResult<PathBuf> {
    let canon_root = std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let mut cur = repo_root.to_path_buf();
    let mut last_existing = canon_root.clone();
    for seg in norm_rel.split('/') {
        if seg.is_empty() {
            continue;
        }
        cur.push(seg);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    return Err(CoreError::PermissionDenied(format!(
                        "拒绝跟随仓库外或符号链接路径 / Symlink or reparse point rejected: {norm_rel}"
                    )));
                }
                match std::fs::canonicalize(&cur) {
                    Ok(canon) => {
                        if !canon.starts_with(&canon_root) {
                            return Err(CoreError::PermissionDenied(format!(
                                "路径越界逃逸仓库根目录 / Path escapes repository root: {norm_rel}"
                            )));
                        }
                        last_existing = canon;
                    }
                    Err(e) => {
                        return Err(CoreError::PermissionDenied(format!(
                            "无法校验仓库内路径归属 / Failed to verify path containment ({norm_rel}): {e}"
                        )));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Remaining components do not exist yet; verify last existing ancestor stayed inside root.
                if !last_existing.starts_with(&canon_root) {
                    return Err(CoreError::PermissionDenied(format!(
                        "路径越界逃逸仓库根目录 / Path escapes repository root: {norm_rel}"
                    )));
                }
            }
            Err(e) => return Err(CoreError::Io(e)),
        }
    }
    Ok(cur)
}

pub(crate) fn run_git_optional(repo_root: &Path, args: &[&str]) -> Option<String> {
    let output = run_git_raw(Some(repo_root), args).ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub(crate) fn run_git_lines(repo_root: &Path, args: &[&str]) -> Vec<String> {
    let Ok(output) = run_git_raw(Some(repo_root), args) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Validates and resolves a path inside a Git working tree to the canonical repository root.
pub(crate) fn ensure_git_repo_root(path: &Path) -> CoreResult<PathBuf> {
    validate_path(path)?;
    let work_dir = if path.is_file() {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    if !work_dir.exists() {
        return Err(CoreError::NotFound(clean_display_path(path)));
    }
    let output = run_git_raw(Some(work_dir), &["rev-parse", "--show-toplevel"])?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            clean_display_path(work_dir)
        } else {
            stderr
        };
        return Err(CoreError::InvalidInput(format!(
            "不是有效的 Git 仓库 / Not a Git repository: {detail}"
        )));
    }
    let raw_root = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw_root.is_empty() {
        return Err(CoreError::InvalidInput(
            "无法解析 Git 仓库根目录 / Failed to resolve Git repository root".to_string(),
        ));
    }
    let root_path = PathBuf::from(&raw_root);
    let canonical = std::fs::canonicalize(&root_path).unwrap_or(root_path);
    Ok(PathBuf::from(clean_display_path(&canonical)))
}

/// Validates a Git reference name or special virtual ref (`WORKING_TREE` / `INDEX`),
/// rejecting CLI flag injection, range expressions, whitespace, and control characters.
pub(crate) fn validate_git_ref(git_ref: &str) -> CoreResult<&str> {
    let trimmed = git_ref.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "Git 引用不能为空 / Git ref cannot be empty".to_string(),
        ));
    }
    if trimmed == REF_WORKING_TREE || trimmed == REF_INDEX {
        return Ok(trimmed);
    }
    if trimmed.starts_with('-') {
        return Err(CoreError::InvalidInput(format!(
            "非法的 Git 引用（不能以 '-' 开头）/ Invalid Git ref: {trimmed}"
        )));
    }
    if trimmed.contains("..")
        || trimmed.contains("::")
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(CoreError::InvalidInput(format!(
            "非法的 Git 引用 / Invalid Git ref: {trimmed}"
        )));
    }
    Ok(trimmed)
}

/// Validates a repository-relative path, rejecting traversal (`..`), absolute paths,
/// NUL/newline bytes, and direct `.git/` metadata paths.
pub(crate) fn validate_rel_path(rel_path: &str) -> CoreResult<String> {
    if rel_path.is_empty() || rel_path.trim().is_empty() {
        return Err(CoreError::InvalidInput(
            "文件路径不能为空 / Relative path cannot be empty".to_string(),
        ));
    }
    if rel_path.contains('\0') || rel_path.contains('\r') || rel_path.contains('\n') {
        return Err(CoreError::InvalidInput(
            "文件路径包含非法控制字符 / Path contains illegal control characters".to_string(),
        ));
    }
    if Path::new(rel_path).is_absolute() {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝绝对路径 / Absolute path rejected: {rel_path}"
        )));
    }
    let normalized = rel_path.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝绝对路径 / Absolute path rejected: {rel_path}"
        )));
    }
    let norm_path = Path::new(&normalized);
    if norm_path.components().any(|c| {
        matches!(
            c,
            std::path::Component::Prefix(_)
                | std::path::Component::RootDir
                | std::path::Component::ParentDir
                | std::path::Component::CurDir
        )
    }) {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝非法路径组件 / Unsafe path component rejected: {rel_path}"
        )));
    }
    validate_path(norm_path)?;
    if normalized == "."
        || normalized
            .split('/')
            .any(|seg| seg.eq_ignore_ascii_case(".git"))
    {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝访问 Git 内部路径 / Protected Git internal path rejected: {normalized}"
        )));
    }
    Ok(normalized)
}

pub(crate) fn collect_git_log_env(
    repo_root: &Path,
    envs: &[(&str, &str)],
    extra_args: &[&str],
) -> Vec<GitCommitInfo> {
    let mut args = vec![
        "log",
        "-z",
        "--decorate=short",
        "--date=format:%Y-%m-%d %H:%M",
        "--format=%H%x1f%h%x1f%an%x1f%ad%x1f%P%x1f%D%x1f%s",
    ];
    args.extend_from_slice(extra_args);
    let Ok(output) = run_git_env(Some(repo_root), envs, &args) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_git_log_z(&output.stdout)
}

pub(crate) fn collect_git_log(repo_root: &Path, extra_args: &[&str]) -> Vec<GitCommitInfo> {
    collect_git_log_env(repo_root, &[], extra_args)
}

pub(crate) fn parse_git_log_z(raw: &[u8]) -> Vec<GitCommitInfo> {
    let mut commits = Vec::new();
    for chunk in raw.split(|&b| b == 0) {
        if chunk.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(chunk);
        let mut fields = text.splitn(7, '\x1f');
        let hash = fields
            .next()
            .unwrap_or("")
            .trim_matches(['\r', '\n'])
            .to_string();
        let short_hash = fields.next().unwrap_or("").trim().to_string();
        let author = fields.next().unwrap_or("").trim().to_string();
        let date = fields.next().unwrap_or("").trim().to_string();
        let parents_raw = fields.next().unwrap_or("").trim();
        let refs_raw = fields.next().unwrap_or("").trim();
        let subject = fields
            .next()
            .unwrap_or("")
            .trim_matches(['\r', '\n'])
            .to_string();
        let parents = parents_raw
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let refs = refs_raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if !hash.is_empty() {
            commits.push(GitCommitInfo {
                hash,
                short_hash,
                author,
                date,
                subject,
                parents,
                refs,
            });
        }
    }
    commits
}

fn parse_stash_subject(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    for prefix in ["WIP on ", "On "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            if let Some((branch, msg)) = rest.split_once(':') {
                let branch = branch.trim().to_string();
                let subject = msg.trim().to_string();
                return (
                    branch,
                    if subject.is_empty() {
                        trimmed.to_string()
                    } else {
                        subject
                    },
                );
            }
        }
    }
    (String::new(), trimmed.to_string())
}

fn collect_stashes(repo_root: &Path) -> Vec<GitStashInfo> {
    let Ok(output) = run_git_raw(
        Some(repo_root),
        &["stash", "list", "--format=%gd%x1f%gs%x1f%ci"],
    ) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut stashes = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_matches(['\r', '\n']);
        if trimmed.is_empty() {
            continue;
        }
        let mut fields = trimmed.splitn(3, '\x1f');
        let reference = fields.next().unwrap_or("").trim().to_string();
        let raw_subject = fields.next().unwrap_or("").trim();
        let date = fields.next().unwrap_or("").trim().to_string();
        if reference.is_empty() {
            continue;
        }
        let (branch, subject) = parse_stash_subject(raw_subject);
        stashes.push(GitStashInfo {
            reference,
            branch,
            subject,
            date,
        });
    }
    stashes
}

fn collect_status_summary(repo_root: &Path) -> (bool, Vec<String>) {
    let Ok(output) = run_git_env(
        Some(repo_root),
        &[("GIT_OPTIONAL_LOCKS", "0")],
        &["status", "--porcelain=v1", "-z"],
    ) else {
        return (false, Vec::new());
    };
    if !output.status.success() {
        return (false, Vec::new());
    }
    let entries = crate::ops::parse_status_porcelain_z(&output.stdout);
    let is_dirty = !entries.is_empty();
    let conflict_files = entries
        .into_iter()
        .filter(|e| e.is_conflicted)
        .map(|e| e.path)
        .collect();
    (is_dirty, conflict_files)
}

fn collect_branches(repo_root: &Path) -> (Vec<String>, Vec<String>) {
    let Ok(output) = run_git_raw(
        Some(repo_root),
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%09%(refname:short)",
            "refs/heads",
            "refs/remotes",
        ],
    ) else {
        return (Vec::new(), Vec::new());
    };
    if !output.status.success() {
        return (Vec::new(), Vec::new());
    }
    let mut local = Vec::new();
    let mut remote = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((full, short)) = line.split_once('\t') else {
            continue;
        };
        let short = short.trim();
        if short.is_empty() {
            continue;
        }
        if full.starts_with("refs/heads/") {
            local.push(short.to_string());
        } else if full.starts_with("refs/remotes/")
            && !short.ends_with("/HEAD")
            && short != "origin"
        {
            remote.push(short.to_string());
        }
    }
    (local, remote)
}

/// Inspects a Git repository at or above `path`, returning its root, current branch,
/// HEAD short SHA, dirty state, branches, tags, latest 40 commits, stashes, and conflict files.
/// Automatically falls back to the pure-Rust `.git/` reader when external `git` is unavailable.
pub fn inspect_git_repo(path: &Path) -> CoreResult<GitRepoInfo> {
    let root = match ensure_git_repo_root(path) {
        Ok(r) => r,
        Err(err) if crate::pure_git_fallback::is_git_unavailable_err(&err) => {
            return crate::pure_git_fallback::inspect_repo_fallback(path);
        }
        Err(err) => return Err(err),
    };
    let repo_root = clean_display_path(&root);

    let (
        (head_short_sha, current_branch),
        (is_dirty, conflict_files),
        (local_branches, remote_branches),
        tags,
        commits,
        stashes,
    ) = std::thread::scope(|s| {
        let h_head = s.spawn(|| {
            let short =
                run_git_optional(&root, &["rev-parse", "--short", "HEAD"]).unwrap_or_default();
            let branch = match run_git_optional(&root, &["symbolic-ref", "--short", "HEAD"]) {
                Some(b) if !b.is_empty() => b,
                _ if !short.is_empty() => format!("HEAD ({short})"),
                _ => "HEAD".to_string(),
            };
            (short, branch)
        });
        let h_status = s.spawn(|| collect_status_summary(&root));
        let h_branches = s.spawn(|| collect_branches(&root));
        let h_tags = s.spawn(|| {
            run_git_lines(
                &root,
                &[
                    "for-each-ref",
                    "--sort=-creatordate",
                    "--format=%(refname:short)",
                    "refs/tags",
                ],
            )
        });
        let h_commits = s.spawn(|| collect_git_log(&root, &["-n", "40"]));
        let h_stashes = s.spawn(|| collect_stashes(&root));

        (
            h_head
                .join()
                .unwrap_or_else(|_| (String::new(), "HEAD".to_string())),
            h_status.join().unwrap_or_else(|_| (false, Vec::new())),
            h_branches
                .join()
                .unwrap_or_else(|_| (Vec::new(), Vec::new())),
            h_tags.join().unwrap_or_default(),
            h_commits.join().unwrap_or_default(),
            h_stashes.join().unwrap_or_default(),
        )
    });

    Ok(GitRepoInfo {
        repo_root,
        current_branch,
        head_short_sha,
        is_dirty,
        local_branches,
        remote_branches,
        tags,
        commits,
        stashes,
        conflict_files,
    })
}

/// Builds the exact `git config --global` key/value pairs needed to register ClearDiff
/// as Git's external `difftool` and `mergetool`.
pub fn build_git_external_tool_entries(exe_path: &str) -> CoreResult<Vec<(String, String)>> {
    let trimmed = exe_path.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "ClearDiff 可执行文件路径不能为空 / Executable path cannot be empty".to_string(),
        ));
    }
    if trimmed.chars().any(|c| {
        c.is_control() || matches!(c, '"' | '\'' | '$' | '`' | ';' | '|' | '&' | '<' | '>')
    }) {
        return Err(CoreError::InvalidInput(
            "可执行文件路径包含非法或潜在 Shell 注入字符 / Executable path contains illegal or unsafe shell characters".to_string(),
        ));
    }
    // Use forward slashes, POSIX single-quoting, and `--` option terminator so filenames starting
    // with `-` (e.g. `--report=...`) can never inject CLI flags into ClearDiff.
    let norm = trimmed.replace('\\', "/");
    let diff_cmd = format!("'{norm}' -- \"$LOCAL\" \"$REMOTE\"");
    let merge_cmd = format!("'{norm}' -- \"$LOCAL\" \"$REMOTE\" \"$BASE\" \"$MERGED\"");

    Ok(vec![
        ("diff.tool".to_string(), "cleardiff".to_string()),
        ("difftool.cleardiff.cmd".to_string(), diff_cmd),
        ("difftool.prompt".to_string(), "false".to_string()),
        ("merge.tool".to_string(), "cleardiff".to_string()),
        ("mergetool.cleardiff.cmd".to_string(), merge_cmd),
        (
            "mergetool.cleardiff.trustExitCode".to_string(),
            "false".to_string(),
        ),
    ])
}

/// Configures global Git `diff.tool` and `merge.tool` to invoke ClearDiff, returning
/// a human-readable summary of all applied `git config --global` commands.
pub fn configure_git_external_tool(exe_path: &str) -> CoreResult<String> {
    let entries = build_git_external_tool_entries(exe_path)?;
    let mut summary = String::new();
    for (key, value) in &entries {
        let output = run_git_raw(None, &["config", "--global", key.as_str(), value.as_str()])?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(CoreError::Internal(format!(
                "执行 git config --global {key} 失败: {stderr}"
            )));
        }
        let _ = writeln!(summary, "git config --global {key} '{value}'");
    }
    Ok(summary.trim_end().to_string())
}

pub(crate) fn parse_submodule_status(raw: &str) -> Vec<GitSubmoduleStatus> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed_end = line.trim_end_matches('\r');
        if trimmed_end.len() < 42 {
            continue;
        }
        let prefix = trimmed_end.as_bytes()[0];
        let status = match prefix {
            b' ' => "clean",
            b'-' => "uninitialized",
            b'+' => "modified",
            b'U' => "conflict",
            _ => continue,
        };
        let rest = &trimmed_end[1..];
        let Some((sha_part, after_sha)) = rest.split_once(' ') else {
            continue;
        };
        if sha_part.len() < 7 || !sha_part.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let tail = after_sha.trim();
        if tail.is_empty() {
            continue;
        }
        let (path, describe) = if let Some(paren_start) = tail.rfind(" (") {
            if let Some(desc) = tail[paren_start + 2..].strip_suffix(')') {
                (
                    tail[..paren_start].trim().to_string(),
                    Some(desc.to_string()),
                )
            } else {
                (tail.to_string(), None)
            }
        } else {
            (tail.to_string(), None)
        };
        if !path.is_empty() {
            out.push(GitSubmoduleStatus {
                path,
                commit_hash: sha_part.to_string(),
                describe,
                status: status.to_string(),
            });
        }
    }
    out
}

fn parse_gitmodules_fallback(worktree_root: &Path) -> Vec<GitSubmoduleStatus> {
    let gitmodules = worktree_root.join(".gitmodules");
    let Ok(text) = std::fs::read_to_string(&gitmodules) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("path") {
            if let Some((_, val)) = rest.split_once('=') {
                let sub_path = val.trim().to_string();
                if !sub_path.is_empty() {
                    let initialized = worktree_root.join(&sub_path).join(".git").exists();
                    out.push(GitSubmoduleStatus {
                        path: sub_path,
                        commit_hash: String::new(),
                        describe: None,
                        status: if initialized { "clean" } else { "uninitialized" }.to_string(),
                    });
                }
            }
        }
    }
    out
}

/// Lists Git submodules and their checked-out commit/status via `git submodule status`
/// (with a pure-Rust `.gitmodules` fallback when external `git` is unavailable).
pub fn git_list_submodules(repo_root: &Path) -> CoreResult<Vec<GitSubmoduleStatus>> {
    let root = match ensure_git_repo_root(repo_root) {
        Ok(r) => r,
        Err(err) if crate::pure_git_fallback::is_git_unavailable_err(&err) => {
            let (wt_root, _, _) = crate::pure_git_fallback::resolve_git_dir(repo_root)?;
            return Ok(parse_gitmodules_fallback(&wt_root));
        }
        Err(err) => return Err(err),
    };
    let output = run_git_bounded(
        Some(&root),
        &[("GIT_OPTIONAL_LOCKS", "0")],
        &["submodule", "status"],
        4 * 1024 * 1024,
        "git submodule status",
    )?;
    if !output.status.success() {
        return Ok(Vec::new());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(parse_submodule_status(&text))
}

pub(crate) fn parse_git_reflog_z(raw: &[u8]) -> Vec<GitReflogEntry> {
    let mut entries = Vec::new();
    for chunk in raw.split(|&b| b == 0) {
        if chunk.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(chunk);
        let mut fields = text.splitn(5, '\x1f');
        let hash = fields
            .next()
            .unwrap_or("")
            .trim_matches(['\r', '\n'])
            .to_string();
        let short_hash = fields.next().unwrap_or("").trim().to_string();
        let selector = fields.next().unwrap_or("").trim().to_string();
        let raw_subject = fields.next().unwrap_or("").trim();
        let date = fields
            .next()
            .unwrap_or("")
            .trim_matches(['\r', '\n'])
            .to_string();
        if hash.is_empty() {
            continue;
        }
        let (action, message) = match raw_subject.split_once(':') {
            Some((act, msg)) => (act.trim().to_string(), msg.trim().to_string()),
            None => ("reflog".to_string(), raw_subject.to_string()),
        };
        entries.push(GitReflogEntry {
            hash,
            short_hash,
            selector,
            action,
            message,
            date,
        });
    }
    entries
}

/// Lists up to `limit` (clamped to 1000) Git reflog entries for `HEAD`.
pub fn git_list_reflog(
    repo_path: impl AsRef<Path>,
    limit: usize,
) -> CoreResult<Vec<GitReflogEntry>> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let max_entries = limit.min(1000);
    let max_str = max_entries.to_string();
    let output = run_git_local_timeout(
        &root,
        &[("GIT_OPTIONAL_LOCKS", "0")],
        &[
            "reflog",
            "show",
            "-z",
            "-n",
            max_str.as_str(),
            "--format=%H%x1f%h%x1f%gd%x1f%gs%x1f%ci",
            "HEAD",
        ],
        4 * 1024 * 1024,
        Duration::from_secs(30),
        "git reflog",
    )?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        if stderr.contains("does not have any commits")
            || stderr.contains("ambiguous argument 'head'")
            || stderr.contains("unknown revision")
        {
            return Ok(Vec::new());
        }
        return Err(CoreError::Internal(format!(
            "读取 Git Reflog 失败 / git reflog failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(parse_git_reflog_z(&output.stdout))
}

pub(crate) fn parse_worktree_porcelain(raw: &str) -> Vec<GitWorktreeEntry> {
    let mut entries = Vec::new();
    let mut current: Option<GitWorktreeEntry> = None;

    for raw_line in raw.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if let Some(entry) = current.take() {
                if !entry.path.is_empty() {
                    entries.push(entry);
                }
            }
            continue;
        }
        if let Some(path_raw) = line.strip_prefix("worktree ") {
            if let Some(prev) = current.take() {
                if !prev.path.is_empty() {
                    entries.push(prev);
                }
            }
            let cleaned = clean_display_path(Path::new(path_raw.trim()));
            current = Some(GitWorktreeEntry {
                path: cleaned,
                head: String::new(),
                branch: None,
                bare: false,
                detached: false,
                locked: false,
            });
        } else if let Some(ref mut entry) = current {
            if let Some(head_sha) = line.strip_prefix("HEAD ") {
                entry.head = head_sha.trim().to_string();
            } else if let Some(branch_ref) = line.strip_prefix("branch ") {
                let trimmed = branch_ref.trim();
                let short = trimmed.strip_prefix("refs/heads/").unwrap_or(trimmed);
                if !short.is_empty() {
                    entry.branch = Some(short.to_string());
                }
            } else if line == "bare" {
                entry.bare = true;
            } else if line == "detached" {
                entry.detached = true;
            } else if line == "locked" || line.starts_with("locked ") {
                entry.locked = true;
            }
        }
    }

    if let Some(entry) = current {
        if !entry.path.is_empty() {
            entries.push(entry);
        }
    }
    entries
}

/// Lists all Git worktrees attached to the repository via `git worktree list --porcelain`.
pub fn git_list_worktrees(repo_path: impl AsRef<Path>) -> CoreResult<Vec<GitWorktreeEntry>> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let output = run_git_local_timeout(
        &root,
        &[("GIT_OPTIONAL_LOCKS", "0")],
        &["worktree", "list", "--porcelain"],
        4 * 1024 * 1024,
        Duration::from_secs(30),
        "git worktree list",
    )?;
    if !output.status.success() {
        return Err(CoreError::Internal(format!(
            "读取 Git 工作树列表失败 / git worktree list failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(parse_worktree_porcelain(&text))
}
