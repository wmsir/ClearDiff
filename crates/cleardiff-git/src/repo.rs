use std::fmt::Write;
use std::io::Write as IoWrite;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use cleardiff_core::{clean_display_path, validate_path, CoreError, CoreResult};

use crate::{GitCommitInfo, GitRepoInfo, GitStashInfo, REF_INDEX, REF_WORKING_TREE};

/// Creates a `git` command pre-configured to avoid interactive prompts,
/// octal path quoting on UTF-8 filenames, ANSI colors, and Windows console flashes.
pub(crate) fn git_command(repo_root: Option<&Path>) -> Command {
    let mut cmd = Command::new("git");
    if let Some(dir) = repo_root {
        cmd.current_dir(dir);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("LC_MESSAGES", "C");
    cmd.args(["-c", "core.quotepath=false", "-c", "color.ui=false"]);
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
        CoreError::NotFound(
            "未找到 git 可执行文件，请确认已安装 Git 并加入系统 PATH / git executable not found in PATH"
                .to_string(),
        )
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

pub(crate) fn run_git_with_stdin(
    repo_root: Option<&Path>,
    args: &[&str],
    stdin_bytes: &[u8],
) -> CoreResult<Output> {
    let mut child = git_command(repo_root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(map_spawn_err)?;
    let stdin_owned = stdin_bytes.to_vec();
    let writer = child.stdin.take().map(|mut stdin| {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&stdin_owned);
        })
    });
    let output = child.wait_with_output().map_err(CoreError::Io)?;
    if let Some(handle) = writer {
        let _ = handle.join();
    }
    Ok(output)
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

pub(crate) fn collect_git_log(repo_root: &Path, extra_args: &[&str]) -> Vec<GitCommitInfo> {
    let mut args = vec![
        "log",
        "-z",
        "--date=format:%Y-%m-%d %H:%M",
        "--format=%H%x1f%h%x1f%an%x1f%ad%x1f%s",
    ];
    args.extend_from_slice(extra_args);
    let Ok(output) = run_git_raw(Some(repo_root), &args) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_git_log_z(&output.stdout)
}

pub(crate) fn parse_git_log_z(raw: &[u8]) -> Vec<GitCommitInfo> {
    let mut commits = Vec::new();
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
        let author = fields.next().unwrap_or("").trim().to_string();
        let date = fields.next().unwrap_or("").trim().to_string();
        let subject = fields
            .next()
            .unwrap_or("")
            .trim_matches(['\r', '\n'])
            .to_string();
        if !hash.is_empty() {
            commits.push(GitCommitInfo {
                hash,
                short_hash,
                author,
                date,
                subject,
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

fn collect_conflict_files(repo_root: &Path) -> Vec<String> {
    let Ok(output) = run_git_raw(
        Some(repo_root),
        &["diff", "--name-only", "--diff-filter=U", "-z"],
    ) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    output
        .stdout
        .split(|&b| b == 0)
        .filter(|chunk| !chunk.is_empty())
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect()
}

/// Inspects a Git repository at or above `path`, returning its root, current branch,
/// HEAD short SHA, dirty state, branches, tags, latest 40 commits, stashes, and conflict files.
pub fn inspect_git_repo(path: &Path) -> CoreResult<GitRepoInfo> {
    let root = ensure_git_repo_root(path)?;
    let repo_root = clean_display_path(&root);
    let head_short_sha = run_git_optional(&root, &["rev-parse", "--short", "HEAD"]).unwrap_or_default();

    let current_branch = match run_git_optional(&root, &["symbolic-ref", "--short", "HEAD"]) {
        Some(branch) if !branch.is_empty() => branch,
        _ if !head_short_sha.is_empty() => format!("HEAD ({head_short_sha})"),
        _ => "HEAD".to_string(),
    };

    let is_dirty = run_git_optional(&root, &["status", "--porcelain"])
        .is_some_and(|status| !status.is_empty());

    let local_branches = run_git_lines(
        &root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)",
            "refs/heads",
        ],
    );

    let remote_branches = run_git_lines(
        &root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)",
            "refs/remotes",
        ],
    )
    .into_iter()
    .filter(|b| !b.ends_with("/HEAD") && b != "origin")
    .collect();

    let tags = run_git_lines(
        &root,
        &[
            "for-each-ref",
            "--sort=-creatordate",
            "--format=%(refname:short)",
            "refs/tags",
        ],
    );

    let commits = collect_git_log(&root, &["-n", "40"]);
    let stashes = collect_stashes(&root);
    let conflict_files = collect_conflict_files(&root);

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
        c.is_control()
            || matches!(c, '"' | '\'' | '$' | '`' | ';' | '|' | '&' | '<' | '>' | '(' | ')')
    }) {
        return Err(CoreError::InvalidInput(
            "可执行文件路径包含非法或潜在 Shell 注入字符 / Executable path contains illegal or unsafe shell characters".to_string(),
        ));
    }
    // Use forward slashes and POSIX single-quoting so Git's `/bin/sh -c` wrapper cannot expand variables or subshells.
    let norm = trimmed.replace('\\', "/");
    let diff_cmd = format!("'{norm}' \"$LOCAL\" \"$REMOTE\"");
    let merge_cmd = format!("'{norm}' \"$LOCAL\" \"$REMOTE\" \"$BASE\" \"$MERGED\"");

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
