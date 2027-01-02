//! Higher-level Git operations used by the Git workbench:
//! three-dot (merge-base) branch compare, commit search, porcelain status,
//! and single-file stage / unstage.

use std::collections::HashSet;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cleardiff_core::{clean_display_path, validate_path, CoreError, CoreResult};
use serde::{Deserialize, Serialize};

use crate::diff::compare_git_refs;
use crate::repo::{
    collect_git_log, ensure_git_repo_root, resolve_confined_worktree_path, run_git_env,
    run_git_local_timeout, run_git_optional, run_git_raw, run_git_remote_timeout,
    run_git_with_stdin_owned, scrub_git_credentials, validate_git_ref, validate_rel_path,
};
use crate::{
    GitActionResult, GitCommitInfo, GitCommitResult, GitCompareResult, GitRebaseStep,
    GitStatusEntry, PrDiffPatchResult, PrDiffUrlTarget, GIT_EMPTY_TREE_SHA, REF_INDEX,
    REF_WORKING_TREE,
};

/// Treat every user-supplied path literally (no `:(glob)` magic, no `*` expansion).
const LITERAL_PATHSPECS: &[(&str, &str)] = &[("GIT_LITERAL_PATHSPECS", "1")];
/// Read-only status must not take the index lock (avoids racing an IDE / user git process).
const NO_OPTIONAL_LOCKS: &[(&str, &str)] = &[("GIT_OPTIONAL_LOCKS", "0")];
/// Longest accepted commit search query (characters).
const MAX_SEARCH_QUERY_CHARS: usize = 256;
/// Maximum allowed length for Git branch/ref/remote identifiers.
const MAX_REF_NAME_BYTES: usize = 255;
/// Bounded wall-clock timeout for local Git workbench actions (`<= 60s`).
const GIT_LOCAL_OP_TIMEOUT: Duration = Duration::from_secs(30);
/// Bounded wall-clock timeout for remote Git sync actions (`<= 60s`).
const GIT_REMOTE_OP_TIMEOUT: Duration = Duration::from_secs(60);
/// Bounded stdout cap for Git workbench actions.
const MAX_ACTION_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;

fn is_virtual_ref(git_ref: &str) -> bool {
    git_ref == REF_WORKING_TREE || git_ref == REF_INDEX
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_string()
}

fn has_head_commit(root: &Path) -> CoreResult<bool> {
    Ok(
        run_git_raw(Some(root), &["rev-parse", "--verify", "--quiet", "HEAD"])?
            .status
            .success(),
    )
}

fn merge_base_in(root: &Path, left: &str, right: &str) -> CoreResult<String> {
    if is_virtual_ref(left) || left == GIT_EMPTY_TREE_SHA {
        return Err(CoreError::InvalidInput(format!(
            "三点对比的左侧必须是分支 / 标签 / 提交 / Three-dot compare requires a commit-ish left ref, not {left}"
        )));
    }
    if right == GIT_EMPTY_TREE_SHA {
        return Err(CoreError::InvalidInput(
            "三点对比的右侧不能是空树 / Three-dot compare cannot use the empty tree".to_string(),
        ));
    }
    // WORKING_TREE / INDEX sit on top of HEAD, so their merge-base is computed against HEAD.
    let right_commit = if is_virtual_ref(right) { "HEAD" } else { right };
    let output = run_git_raw(Some(root), &["merge-base", left, right_commit])?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let sha = stdout.lines().next().unwrap_or("").trim().to_string();
    if output.status.success() && !sha.is_empty() {
        return Ok(sha);
    }
    let stderr = stderr_text(&output);
    if stderr.is_empty() {
        Err(CoreError::NotFound(format!(
            "两个引用没有共同祖先 / No common ancestor between {left} and {right_commit}"
        )))
    } else {
        Err(CoreError::InvalidInput(format!(
            "计算 merge-base 失败 / git merge-base failed: {stderr}"
        )))
    }
}

/// Returns the full SHA of `git merge-base <left_ref> <right_ref>`.
/// `right_ref` may be `WORKING_TREE` / `INDEX` (resolved against `HEAD`); `left_ref` may not.
pub fn find_git_merge_base(
    repo_root: &Path,
    left_ref: &str,
    right_ref: &str,
) -> CoreResult<String> {
    let root = ensure_git_repo_root(repo_root)?;
    let left = validate_git_ref(left_ref)?;
    let right = validate_git_ref(right_ref)?;
    merge_base_in(&root, left, right)
}

/// Three-dot merge-base compare (`left...right`): diffs `merge-base(left, right)`
/// against `right`, so only the changes introduced on `right` since it forked are shown.
/// The returned `left_ref` is the merge-base SHA (so blob reads keep working), `merge_base`
/// holds the same SHA and `requested_left_ref` the original left ref name.
pub fn compare_git_refs_merge_base(
    repo_root: &Path,
    left_ref: &str,
    right_ref: &str,
) -> CoreResult<GitCompareResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let left = validate_git_ref(left_ref)?;
    let right = validate_git_ref(right_ref)?;
    let base = merge_base_in(&root, left, right)?;
    let mut result = compare_git_refs(&root, &base, right)?;
    result.merge_base = Some(base);
    result.requested_left_ref = Some(left.to_string());
    Ok(result)
}

fn looks_like_hash_prefix(query: &str) -> bool {
    (4..=40).contains(&query.len()) && query.chars().all(|c| c.is_ascii_hexdigit())
}

/// Merges two newest-first commit lists by their `YYYY-MM-DD HH:MM` date (stable, newest first).
fn merge_by_date(a: Vec<GitCommitInfo>, b: Vec<GitCommitInfo>) -> Vec<GitCommitInfo> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let mut ia = a.into_iter().peekable();
    let mut ib = b.into_iter().peekable();
    loop {
        let take_a = match (ia.peek(), ib.peek()) {
            (Some(x), Some(y)) => x.date >= y.date,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        let next = if take_a { ia.next() } else { ib.next() };
        if let Some(commit) = next {
            out.push(commit);
        }
    }
    out
}

/// Searches commits by message (`--grep`), author (`--author`), or hash prefix, case-insensitive
/// and as fixed strings (no regex). `all_refs` searches every local branch, remote branch, and tag
/// (stashes excluded); otherwise only `HEAD`'s history. An empty query returns the latest commits.
pub fn search_git_commits(
    repo_root: &Path,
    query: &str,
    all_refs: bool,
    max_count: usize,
) -> CoreResult<Vec<GitCommitInfo>> {
    let root = ensure_git_repo_root(repo_root)?;
    let q = query.trim();
    if q.chars().any(char::is_control) {
        return Err(CoreError::InvalidInput(
            "搜索内容包含非法控制字符 / Search query contains control characters".to_string(),
        ));
    }
    if q.chars().count() > MAX_SEARCH_QUERY_CHARS {
        return Err(CoreError::InvalidInput(format!(
            "搜索内容过长（最多 {MAX_SEARCH_QUERY_CHARS} 字符）/ Search query too long"
        )));
    }
    if max_count == 0 || !has_head_commit(&root)? {
        return Ok(Vec::new());
    }
    let limit = max_count.min(1000);
    let limit_s = limit.to_string();
    let scope: &[&str] = if all_refs {
        &["--branches", "--remotes", "--tags", "HEAD", "--"]
    } else {
        &["HEAD", "--"]
    };

    let run_log = |filters: &[&str]| -> Vec<GitCommitInfo> {
        let mut args: Vec<&str> = vec!["-n", limit_s.as_str()];
        args.extend_from_slice(filters);
        args.extend_from_slice(scope);
        collect_git_log(&root, &args)
    };

    if q.is_empty() {
        return Ok(run_log(&[]));
    }

    let mut seen = HashSet::new();
    let mut results = Vec::new();

    if looks_like_hash_prefix(q) {
        let spec = format!("{q}^{{commit}}");
        let verify = run_git_raw(
            Some(&root),
            &["rev-parse", "--verify", "--quiet", spec.as_str()],
        )?;
        if verify.status.success() {
            let full = String::from_utf8_lossy(&verify.stdout).trim().to_string();
            if !full.is_empty() {
                for commit in collect_git_log(&root, &["-n", "1", full.as_str(), "--"]) {
                    if seen.insert(commit.hash.clone()) {
                        results.push(commit);
                    }
                }
            }
        } else if stderr_text(&verify)
            .to_ascii_lowercase()
            .contains("ambiguous")
        {
            let disambig_arg = format!("--disambiguate={q}");
            if let Ok(disambig) = run_git_raw(Some(&root), &["rev-parse", disambig_arg.as_str()]) {
                if disambig.status.success() {
                    let stdout = String::from_utf8_lossy(&disambig.stdout);
                    let cands: Vec<&str> = stdout
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .take(16)
                        .collect();
                    if !cands.is_empty() {
                        // Resolve all disambiguated candidates in one single `git log` spawn.
                        let mut args: Vec<&str> = Vec::with_capacity(cands.len() + 3);
                        args.push("--no-walk");
                        args.push("--ignore-missing");
                        args.extend(cands);
                        args.push("--");
                        for commit in collect_git_log(&root, &args) {
                            if results.len() >= limit {
                                break;
                            }
                            if seen.insert(commit.hash.clone()) {
                                results.push(commit);
                            }
                        }
                    }
                }
            }
        }
    }

    let grep_arg = format!("--grep={q}");
    let author_arg = format!("--author={q}");
    let (by_message, by_author) = std::thread::scope(|s| {
        let h_msg =
            s.spawn(|| run_log(&["--regexp-ignore-case", "--fixed-strings", grep_arg.as_str()]));
        let h_author = s.spawn(|| {
            run_log(&[
                "--regexp-ignore-case",
                "--fixed-strings",
                author_arg.as_str(),
            ])
        });
        (
            h_msg.join().unwrap_or_default(),
            h_author.join().unwrap_or_default(),
        )
    });

    for commit in merge_by_date(by_message, by_author) {
        if results.len() >= limit {
            break;
        }
        if seen.insert(commit.hash.clone()) {
            results.push(commit);
        }
    }
    results.truncate(limit);
    Ok(results)
}

fn status_code_str(code: u8) -> String {
    (code as char).to_string()
}

pub(crate) fn parse_status_porcelain_z(raw: &[u8]) -> Vec<GitStatusEntry> {
    let tokens: Vec<&[u8]> = raw.split(|&b| b == 0).collect();
    let mut entries = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        i += 1;
        if token.len() < 4 || token[2] != b' ' {
            continue;
        }
        let x = token[0];
        let y = token[1];
        let path = String::from_utf8_lossy(&token[3..]).into_owned();
        let old_path = if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            let orig = tokens
                .get(i)
                .map(|t| String::from_utf8_lossy(t).into_owned());
            i += 1;
            orig.filter(|p| !p.is_empty())
        } else {
            None
        };
        let is_untracked = x == b'?' && y == b'?';
        let is_conflicted = matches!(
            (x, y),
            (b'D', b'D')
                | (b'A', b'U')
                | (b'U', b'D')
                | (b'U', b'A')
                | (b'D', b'U')
                | (b'A', b'A')
                | (b'U', b'U')
        );
        let inactive = |c: u8| matches!(c, b' ' | b'?' | b'!');
        entries.push(GitStatusEntry {
            path,
            old_path,
            index_status: status_code_str(x),
            worktree_status: status_code_str(y),
            is_staged: !is_conflicted && !inactive(x),
            has_unstaged: !is_conflicted && !inactive(y),
            is_untracked,
            is_conflicted,
        });
    }
    entries
}

/// Lists working-tree / index status (`git status --porcelain=v1 -z --untracked-files=all`)
/// without taking the optional index lock.
pub fn get_git_status_entries(repo_root: &Path) -> CoreResult<Vec<GitStatusEntry>> {
    let root = ensure_git_repo_root(repo_root)?;
    let output = run_git_env(
        Some(&root),
        NO_OPTIONAL_LOCKS,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    if !output.status.success() {
        return Err(CoreError::Internal(format!(
            "读取 Git 状态失败 / git status failed: {}",
            stderr_text(&output)
        )));
    }
    Ok(parse_status_porcelain_z(&output.stdout))
}

fn validate_single_file_target(root: &Path, rel_path: &str) -> CoreResult<String> {
    let norm = validate_rel_path(rel_path)?;
    let mut disk_path = root.to_path_buf();
    for seg in norm.split('/') {
        disk_path.push(seg);
    }
    if disk_path.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "只能暂存 / 取消暂存单个文件 / Only single files can be staged or unstaged: {norm}"
        )));
    }
    Ok(norm)
}

/// Stages one file (`git add -- <rel_path>`), including deletions of tracked files.
/// Rejects traversal / absolute / `.git` paths and directories; paths are taken literally.
pub fn stage_git_file(repo_root: &Path, rel_path: &str) -> CoreResult<()> {
    let root = ensure_git_repo_root(repo_root)?;
    let norm = validate_single_file_target(&root, rel_path)?;
    let output = run_git_env(
        Some(&root),
        LITERAL_PATHSPECS,
        &["add", "--", norm.as_str()],
    )?;
    if !output.status.success() {
        return Err(CoreError::Internal(format!(
            "暂存文件失败 / git add failed ({norm}): {}",
            stderr_text(&output)
        )));
    }
    Ok(())
}

/// Unstages one file (`git restore --staged -- <rel_path>`, falling back to
/// `git reset -q HEAD -- <rel_path>` on old Git, or `git rm --cached` before the first commit).
/// The working-tree content is never touched.
pub fn unstage_git_file(repo_root: &Path, rel_path: &str) -> CoreResult<()> {
    let root = ensure_git_repo_root(repo_root)?;
    let norm = validate_single_file_target(&root, rel_path)?;
    let path = norm.as_str();
    let output = if has_head_commit(&root)? {
        let restored = run_git_env(
            Some(&root),
            LITERAL_PATHSPECS,
            &["restore", "--staged", "--", path],
        )?;
        if restored.status.success() {
            restored
        } else {
            let err_lower = stderr_text(&restored).to_ascii_lowercase();
            let restore_unsupported =
                err_lower.contains("not a git command") || err_lower.contains("unknown option");
            if restore_unsupported {
                run_git_env(
                    Some(&root),
                    LITERAL_PATHSPECS,
                    &["reset", "--quiet", "HEAD", "--", path],
                )?
            } else {
                restored
            }
        }
    } else {
        run_git_env(
            Some(&root),
            LITERAL_PATHSPECS,
            &["rm", "--cached", "--quiet", "--ignore-unmatch", "--", path],
        )?
    };
    if !output.status.success() {
        return Err(CoreError::Internal(format!(
            "取消暂存失败 / git unstage failed ({norm}): {}",
            stderr_text(&output)
        )));
    }
    Ok(())
}

const MAX_COMMIT_MESSAGE_BYTES: usize = 256 * 1024;
const MAX_HUNK_PATCH_BYTES: usize = 32 * 1024 * 1024;
const MAX_STASH_MESSAGE_CHARS: usize = 512;

/// Commits staged index changes using safe stdin message passing (`git commit --file=-`),
/// optionally amending `HEAD` when `amend == true`.
pub fn git_commit_staged(
    repo_root: &Path,
    message: &str,
    amend: bool,
) -> CoreResult<GitCommitResult> {
    let root = ensure_git_repo_root(repo_root)?;
    if message.contains('\0') {
        return Err(CoreError::InvalidInput(
            "提交说明包含非法空字符 / Commit message contains NUL byte".to_string(),
        ));
    }
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "提交说明不能为空 / Commit message cannot be empty".to_string(),
        ));
    }
    if message.len() > MAX_COMMIT_MESSAGE_BYTES {
        return Err(CoreError::InvalidInput(
            "提交说明超过 256 KB 上限 / Commit message exceeds 256 KB limit".to_string(),
        ));
    }

    let mut args = vec!["commit", "--file=-"];
    if amend {
        args.push("--amend");
    }
    let mut stdin_payload = message.as_bytes().to_vec();
    if !stdin_payload.ends_with(b"\n") {
        stdin_payload.push(b'\n');
    }
    let output = run_git_with_stdin_owned(
        Some(&root),
        &[],
        &args,
        stdin_payload,
        1024 * 1024,
        "git commit",
    )?;
    if !output.status.success() {
        let err_msg = stderr_text(&output);
        let detail = if err_msg.is_empty() {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        } else {
            err_msg
        };
        return Err(CoreError::InvalidInput(format!(
            "提交失败 / git commit failed: {detail}"
        )));
    }

    let hash = run_git_optional(&root, &["rev-parse", "HEAD"]).unwrap_or_default();
    let short_hash = run_git_optional(&root, &["rev-parse", "--short", "HEAD"])
        .unwrap_or_else(|| hash.chars().take(7).collect());
    let branch = run_git_optional(&root, &["symbolic-ref", "--short", "HEAD"])
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if short_hash.is_empty() {
                "HEAD".to_string()
            } else {
                format!("HEAD ({short_hash})")
            }
        });
    let summary = trimmed
        .lines()
        .next()
        .unwrap_or("")
        .trim_end_matches('\r')
        .to_string();

    Ok(GitCommitResult {
        hash,
        short_hash,
        branch,
        summary,
        amended: amend,
    })
}

fn validate_patch_target_paths(patch_text: &str) -> CoreResult<()> {
    let mut saw_header = false;
    for line in patch_text.lines() {
        let raw_path = if let Some(rest) = line.strip_prefix("--- ") {
            Some((rest, "a/"))
        } else {
            line.strip_prefix("+++ ").map(|rest| (rest, "b/"))
        };
        let Some((rest, strip_prefix)) = raw_path else {
            continue;
        };
        saw_header = true;
        let path_part = rest.split('\t').next().unwrap_or(rest).trim();
        let unquoted = path_part.trim_matches('"');
        if unquoted == "/dev/null" {
            continue;
        }
        let rel = unquoted.strip_prefix(strip_prefix).unwrap_or(unquoted);
        validate_rel_path(rel)?;
    }
    if !saw_header {
        return Err(CoreError::InvalidInput(
            "补丁缺少有效的文件头（--- / +++）/ Patch is missing unified diff headers".to_string(),
        ));
    }
    Ok(())
}

/// Stages (or unstages when `reverse == true`) a single unified-diff hunk directly into the Git
/// index via `git apply --cached --unidiff-zero` over stdin.
pub fn git_stage_hunk(repo_root: &Path, patch_text: &str, reverse: bool) -> CoreResult<()> {
    let root = ensure_git_repo_root(repo_root)?;
    if patch_text.contains('\0') {
        return Err(CoreError::InvalidInput(
            "补丁包含非法空字符 / Patch contains NUL byte".to_string(),
        ));
    }
    if patch_text.trim().is_empty() {
        return Err(CoreError::InvalidInput(
            "补丁内容不能为空 / Patch text cannot be empty".to_string(),
        ));
    }
    if patch_text.len() > MAX_HUNK_PATCH_BYTES {
        return Err(CoreError::FileTooLarge(
            "补丁内容超过 32 MB 上限 / Patch exceeds 32 MB limit".to_string(),
        ));
    }
    validate_patch_target_paths(patch_text)?;

    let mut args = vec![
        "apply",
        "--cached",
        "--unidiff-zero",
        "--whitespace=nowarn",
    ];
    if reverse {
        args.push("--reverse");
    }
    let mut stdin_bytes = patch_text.as_bytes().to_vec();
    if !stdin_bytes.ends_with(b"\n") {
        stdin_bytes.push(b'\n');
    }
    let output = run_git_with_stdin_owned(
        Some(&root),
        &[],
        &args,
        stdin_bytes,
        1024 * 1024,
        "git apply --cached",
    )?;
    if !output.status.success() {
        return Err(CoreError::InvalidInput(format!(
            "应用区块补丁失败 / git apply --cached failed: {}",
            stderr_text(&output)
        )));
    }
    Ok(())
}

/// Strictly validates a stash reference against `^stash@\{\d+\}$`.
pub(crate) fn validate_stash_ref(stash_ref: &str) -> CoreResult<&str> {
    let Some(inner) = stash_ref
        .strip_prefix("stash@{")
        .and_then(|s| s.strip_suffix('}'))
    else {
        return Err(CoreError::InvalidInput(format!(
            "非法的 stash 引用（必须为 stash@{{N}} 格式）/ Invalid stash ref: {stash_ref}"
        )));
    };
    if inner.is_empty() || !inner.bytes().all(|b| b.is_ascii_digit()) {
        return Err(CoreError::InvalidInput(format!(
            "非法的 stash 引用（必须为 stash@{{N}} 格式）/ Invalid stash ref: {stash_ref}"
        )));
    }
    Ok(stash_ref)
}

/// Pushes current working-tree / index changes onto the stash stack.
pub fn git_stash_push(
    repo_root: &Path,
    message: Option<&str>,
    include_untracked: bool,
) -> CoreResult<String> {
    let root = ensure_git_repo_root(repo_root)?;
    let msg_flag = match message {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.chars().any(char::is_control) {
                return Err(CoreError::InvalidInput(
                    "储藏说明包含非法控制字符 / Stash message contains control characters"
                        .to_string(),
                ));
            }
            if trimmed.chars().count() > MAX_STASH_MESSAGE_CHARS {
                return Err(CoreError::InvalidInput(format!(
                    "储藏说明过长（最多 {MAX_STASH_MESSAGE_CHARS} 字符）/ Stash message too long"
                )));
            }
            if trimmed.is_empty() {
                None
            } else {
                Some(format!("--message={trimmed}"))
            }
        }
        None => None,
    };

    let mut args: Vec<&str> = vec!["stash", "push"];
    if include_untracked {
        args.push("--include-untracked");
    }
    if let Some(ref flag) = msg_flag {
        args.push(flag.as_str());
    }
    let output = run_git_raw(Some(&root), &args)?;
    if !output.status.success() {
        return Err(CoreError::Internal(format!(
            "创建储藏失败 / git stash push failed: {}",
            stderr_text(&output)
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Applies the specified `stash@{N}` onto the working tree without dropping it.
pub fn git_stash_apply(repo_root: &Path, stash_ref: &str) -> CoreResult<()> {
    let root = ensure_git_repo_root(repo_root)?;
    let valid_ref = validate_stash_ref(stash_ref)?;
    let output = run_git_raw(Some(&root), &["stash", "apply", valid_ref])?;
    if !output.status.success() {
        return Err(CoreError::Internal(format!(
            "应用储藏失败 / git stash apply failed ({valid_ref}): {}",
            stderr_text(&output)
        )));
    }
    Ok(())
}

/// Applies and removes the specified `stash@{N}` from the stash stack.
pub fn git_stash_pop(repo_root: &Path, stash_ref: &str) -> CoreResult<()> {
    let root = ensure_git_repo_root(repo_root)?;
    let valid_ref = validate_stash_ref(stash_ref)?;
    let output = run_git_raw(Some(&root), &["stash", "pop", valid_ref])?;
    if !output.status.success() {
        return Err(CoreError::Internal(format!(
            "弹出储藏失败 / git stash pop failed ({valid_ref}): {}",
            stderr_text(&output)
        )));
    }
    Ok(())
}

/// Permanently drops the specified `stash@{N}` from the stash stack.
pub fn git_stash_drop(repo_root: &Path, stash_ref: &str) -> CoreResult<()> {
    let root = ensure_git_repo_root(repo_root)?;
    let valid_ref = validate_stash_ref(stash_ref)?;
    let output = run_git_raw(Some(&root), &["stash", "drop", valid_ref])?;
    if !output.status.success() {
        return Err(CoreError::Internal(format!(
            "删除储藏失败 / git stash drop failed ({valid_ref}): {}",
            stderr_text(&output)
        )));
    }
    Ok(())
}

fn validate_non_virtual_ref(git_ref: &str) -> CoreResult<&str> {
    let valid = validate_git_ref(git_ref)?;
    if valid.len() > MAX_REF_NAME_BYTES {
        return Err(CoreError::InvalidInput(format!(
            "Git 引用名称过长（最多 {MAX_REF_NAME_BYTES} 字节）/ Git ref name too long"
        )));
    }
    if is_virtual_ref(valid) {
        return Err(CoreError::InvalidInput(format!(
            "该操作不支持虚拟引用 / Virtual ref not allowed for this operation: {valid}"
        )));
    }
    Ok(valid)
}

fn validate_branch_name(branch_name: &str) -> CoreResult<&str> {
    let valid = validate_non_virtual_ref(branch_name)?;
    if valid == "HEAD" || valid == "@" {
        return Err(CoreError::InvalidInput(format!(
            "非法的分支名称 / Invalid branch name: {valid}"
        )));
    }
    if valid.starts_with('/')
        || valid.ends_with('/')
        || valid.starts_with('.')
        || valid.ends_with('.')
        || valid.contains("//")
        || valid.contains("@{")
        || valid
            .chars()
            .any(|c| matches!(c, '\\' | '~' | '^' | ':' | '?' | '*' | '['))
    {
        return Err(CoreError::InvalidInput(format!(
            "非法的分支名称 / Invalid branch name: {valid}"
        )));
    }
    for segment in valid.split('/') {
        if segment.is_empty() || segment.starts_with('.') || segment.ends_with(".lock") {
            return Err(CoreError::InvalidInput(format!(
                "非法的分支名称 / Invalid branch name: {valid}"
            )));
        }
    }
    Ok(valid)
}

fn validate_remote_name(remote: &str) -> CoreResult<&str> {
    let valid = validate_non_virtual_ref(remote)?;
    if valid.starts_with('/')
        || valid.ends_with('/')
        || valid.starts_with('.')
        || valid.ends_with('.')
        || valid.contains("//")
        || valid.contains("://")
        || valid
            .chars()
            .any(|c| matches!(c, '@' | ':' | '\\' | '?' | '*' | '[' | '~' | '^'))
    {
        return Err(CoreError::InvalidInput(format!(
            "非法的远程仓库名称 / Invalid Git remote name: {valid}"
        )));
    }
    Ok(valid)
}

fn validate_optional_ref(raw: Option<&str>) -> CoreResult<Option<&str>> {
    match raw {
        None => Ok(None),
        Some(s) => {
            if s.chars().any(char::is_control) {
                return Err(CoreError::InvalidInput(
                    "Git 引用包含非法控制字符 / Git ref contains control characters".to_string(),
                ));
            }
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(validate_non_virtual_ref(trimmed)?))
            }
        }
    }
}

fn validate_optional_branch(raw: Option<&str>) -> CoreResult<Option<&str>> {
    match raw {
        None => Ok(None),
        Some(s) => {
            if s.chars().any(char::is_control) {
                return Err(CoreError::InvalidInput(
                    "分支名称包含非法控制字符 / Branch name contains control characters"
                        .to_string(),
                ));
            }
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(validate_branch_name(trimmed)?))
            }
        }
    }
}

fn validate_optional_remote(raw: Option<&str>) -> CoreResult<Option<&str>> {
    match raw {
        None => Ok(None),
        Some(s) => {
            if s.chars().any(char::is_control) {
                return Err(CoreError::InvalidInput(
                    "远程仓库名包含非法控制字符 / Remote name contains control characters"
                        .to_string(),
                ));
            }
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(validate_remote_name(trimmed)?))
            }
        }
    }
}

fn list_conflict_files(root: &Path) -> Vec<String> {
    let Ok(output) = run_git_local_timeout(
        root,
        NO_OPTIONAL_LOCKS,
        &["status", "--porcelain=v1", "-z"],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git status",
    ) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_status_porcelain_z(&output.stdout)
        .into_iter()
        .filter(|e| e.is_conflicted)
        .map(|e| e.path)
        .collect()
}

fn output_mentions_conflict(stdout: &str, stderr: &str) -> bool {
    let combined = format!("{stdout}\n{stderr}");
    combined.contains("CONFLICT (")
        || combined.contains("Automatic merge failed")
        || combined.contains("could not apply ")
        || combined.contains("Merge conflict in ")
}

fn first_meaningful_line(primary: &str, secondary: &str, fallback: &str) -> String {
    primary
        .lines()
        .chain(secondary.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn build_action_result(
    output: &Output,
    ok_summary: String,
    fail_prefix: &str,
    has_conflicts: bool,
    conflict_summary: Option<String>,
) -> GitActionResult {
    let stdout = scrub_git_credentials(String::from_utf8_lossy(&output.stdout).trim());
    let stderr = scrub_git_credentials(String::from_utf8_lossy(&output.stderr).trim());
    let ok = output.status.success();
    let summary = if ok {
        scrub_git_credentials(&ok_summary)
    } else if has_conflicts {
        if let Some(cs) = conflict_summary {
            scrub_git_credentials(&cs)
        } else {
            scrub_git_credentials(&first_meaningful_line(&stderr, &stdout, fail_prefix))
        }
    } else {
        let detail = first_meaningful_line(&stderr, &stdout, fail_prefix);
        scrub_git_credentials(&format!("{fail_prefix}: {detail}"))
    };
    GitActionResult {
        ok,
        summary,
        stdout,
        stderr,
        has_conflicts,
    }
}

fn resolve_default_remote(root: &Path) -> String {
    if let Some(cur_branch) = run_git_optional(root, &["symbolic-ref", "--short", "HEAD"]) {
        if !cur_branch.is_empty() {
            let key = format!("branch.{cur_branch}.remote");
            if let Some(configured) = run_git_optional(root, &["config", "--get", key.as_str()]) {
                let trimmed = configured.trim();
                if !trimmed.is_empty() && validate_remote_name(trimmed).is_ok() {
                    return trimmed.to_string();
                }
            }
        }
    }
    "origin".to_string()
}

fn is_switch_unsupported(output: &Output) -> bool {
    let lower = stderr_text(output).to_ascii_lowercase();
    lower.contains("not a git command") || lower.contains("unknown option")
}

/// Creates a new local Git branch (optionally starting at `start_point`), and checks it out
/// immediately when `checkout == true`.
pub fn git_create_branch(
    repo_root: &Path,
    branch_name: &str,
    start_point: Option<&str>,
    checkout: bool,
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let branch = validate_branch_name(branch_name)?;
    let start = validate_optional_ref(start_point)?;

    let output = if checkout {
        let mut switch_args = vec!["switch", "-c", branch];
        if let Some(sp) = start {
            switch_args.push(sp);
        }
        let first = run_git_local_timeout(
            &root,
            &[],
            &switch_args,
            MAX_ACTION_OUTPUT_BYTES,
            GIT_LOCAL_OP_TIMEOUT,
            "git switch -c",
        )?;
        if first.status.success() || !is_switch_unsupported(&first) {
            first
        } else {
            let mut checkout_args = vec!["checkout", "-b", branch];
            if let Some(sp) = start {
                checkout_args.push(sp);
            }
            run_git_local_timeout(
                &root,
                &[],
                &checkout_args,
                MAX_ACTION_OUTPUT_BYTES,
                GIT_LOCAL_OP_TIMEOUT,
                "git checkout -b",
            )?
        }
    } else {
        let mut args = vec!["branch", "--", branch];
        if let Some(sp) = start {
            args.push(sp);
        }
        run_git_local_timeout(
            &root,
            &[],
            &args,
            MAX_ACTION_OUTPUT_BYTES,
            GIT_LOCAL_OP_TIMEOUT,
            "git branch",
        )?
    };

    let ok_summary = if checkout {
        format!("已创建并切换到分支 {branch} / Created and switched to branch {branch}")
    } else {
        format!("已创建分支 {branch} / Created branch {branch}")
    };
    Ok(build_action_result(
        &output,
        ok_summary,
        "创建分支失败 / Failed to create branch",
        false,
        None,
    ))
}

/// Switches `HEAD` to an existing local branch (`git switch -- <branch_name>`, falling back to
/// `git checkout <branch_name> --` on older Git installations).
pub fn git_switch_branch(repo_root: &Path, branch_name: &str) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let branch = validate_branch_name(branch_name)?;

    let first = run_git_local_timeout(
        &root,
        &[],
        &["switch", "--", branch],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git switch",
    )?;
    let output = if first.status.success() || !is_switch_unsupported(&first) {
        first
    } else {
        run_git_local_timeout(
            &root,
            &[],
            &["checkout", branch, "--"],
            MAX_ACTION_OUTPUT_BYTES,
            GIT_LOCAL_OP_TIMEOUT,
            "git checkout",
        )?
    };

    Ok(build_action_result(
        &output,
        format!("已切换到分支 {branch} / Switched to branch {branch}"),
        "切换分支失败 / Failed to switch branch",
        false,
        None,
    ))
}

/// Deletes a local Git branch using `-d` (safe merged check) or `-D` when `force == true`.
pub fn git_delete_branch(
    repo_root: &Path,
    branch_name: &str,
    force: bool,
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let branch = validate_branch_name(branch_name)?;
    let flag = if force { "-D" } else { "-d" };
    let output = run_git_local_timeout(
        &root,
        &[],
        &["branch", flag, "--", branch],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git branch delete",
    )?;

    Ok(build_action_result(
        &output,
        format!("已删除分支 {branch} / Deleted branch {branch}"),
        "删除分支失败 / Failed to delete branch",
        false,
        None,
    ))
}

/// Fetches updates from the specified (or default) remote with bounded timeout (`<= 60s`),
/// optionally pruning stale remote-tracking branches (`--prune`).
pub fn git_fetch_remote(
    repo_root: &Path,
    remote: Option<&str>,
    prune: bool,
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let valid_remote = validate_optional_remote(remote)?;

    let mut args = vec!["fetch"];
    if prune {
        args.push("--prune");
    }
    if let Some(r) = valid_remote {
        args.push("--");
        args.push(r);
    }

    let output = run_git_remote_timeout(
        &root,
        &[],
        &args,
        MAX_ACTION_OUTPUT_BYTES,
        GIT_REMOTE_OP_TIMEOUT,
        "git fetch",
    )?;

    let label = valid_remote.unwrap_or("default remote");
    Ok(build_action_result(
        &output,
        format!("已拉取远程更新 ({label}) / Fetched remote updates ({label})"),
        "获取远程更新失败 / git fetch failed",
        false,
        None,
    ))
}

/// Pulls changes from a remote (`--rebase` or `--no-rebase`) with bounded timeout (`<= 60s`),
/// reporting `has_conflicts: true` if merging or rebasing encounters conflicts.
pub fn git_pull_remote(
    repo_root: &Path,
    remote: Option<&str>,
    branch: Option<&str>,
    rebase: bool,
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let valid_remote = validate_optional_remote(remote)?;
    let valid_branch = validate_optional_branch(branch)?;

    let fallback_remote;
    let resolved_remote = match (valid_remote, valid_branch) {
        (Some(r), _) => Some(r),
        (None, Some(_)) => {
            fallback_remote = resolve_default_remote(&root);
            Some(fallback_remote.as_str())
        }
        (None, None) => None,
    };

    let mut args = vec!["pull", if rebase { "--rebase" } else { "--no-rebase" }];
    if let Some(r) = resolved_remote {
        args.push("--");
        args.push(r);
        if let Some(b) = valid_branch {
            args.push(b);
        }
    }

    let output = run_git_remote_timeout(
        &root,
        &[],
        &args,
        MAX_ACTION_OUTPUT_BYTES,
        GIT_REMOTE_OP_TIMEOUT,
        "git pull",
    )?;

    let conflicts = if output.status.success() {
        Vec::new()
    } else {
        list_conflict_files(&root)
    };
    let stdout_raw = String::from_utf8_lossy(&output.stdout);
    let stderr_raw = String::from_utf8_lossy(&output.stderr);
    let has_conflicts = !output.status.success()
        && (!conflicts.is_empty() || output_mentions_conflict(&stdout_raw, &stderr_raw));
    let conflict_summary = if has_conflicts {
        Some(format!(
            "拉取产生冲突（{} 个文件）/ Pull resulted in conflicts ({} files)",
            conflicts.len().max(1),
            conflicts.len().max(1)
        ))
    } else {
        None
    };

    Ok(build_action_result(
        &output,
        "已完成远程拉取 / Pulled remote changes".to_string(),
        "拉取远程更改失败 / git pull failed",
        has_conflicts,
        conflict_summary,
    ))
}

/// Pushes local commits to a remote with bounded timeout (`<= 60s`), optionally setting upstream
/// tracking (`--set-upstream`).
pub fn git_push_remote(
    repo_root: &Path,
    remote: Option<&str>,
    branch: Option<&str>,
    set_upstream: bool,
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let valid_remote = validate_optional_remote(remote)?;
    let valid_branch = validate_optional_branch(branch)?;

    let fallback_remote;
    let current_branch_owned;
    let resolved_branch = match valid_branch {
        Some(b) => Some(b),
        None if set_upstream => {
            current_branch_owned = run_git_optional(&root, &["symbolic-ref", "--short", "HEAD"])
                .filter(|b| !b.is_empty() && validate_branch_name(b).is_ok());
            current_branch_owned.as_deref()
        }
        None => None,
    };
    let resolved_remote = match (valid_remote, resolved_branch) {
        (Some(r), _) => Some(r),
        (None, Some(_)) => {
            fallback_remote = resolve_default_remote(&root);
            Some(fallback_remote.as_str())
        }
        (None, None) => None,
    };

    let mut args = vec!["push"];
    if set_upstream {
        args.push("--set-upstream");
    }
    if let Some(r) = resolved_remote {
        args.push("--");
        args.push(r);
        if let Some(b) = resolved_branch {
            args.push(b);
        }
    }

    let output = run_git_remote_timeout(
        &root,
        &[],
        &args,
        MAX_ACTION_OUTPUT_BYTES,
        GIT_REMOTE_OP_TIMEOUT,
        "git push",
    )?;

    Ok(build_action_result(
        &output,
        "已推送到远程仓库 / Pushed changes to remote".to_string(),
        "推送失败 / git push failed",
        false,
        None,
    ))
}

/// Merges `target_ref` into the current branch (`--no-edit`, and `--no-ff` when requested).
/// When merge conflicts occur, cleanly returns `Ok(GitActionResult { ok: false, has_conflicts: true, ... })`
/// instead of discarding conflict state.
pub fn git_merge_branch(
    repo_root: &Path,
    target_ref: &str,
    no_ff: bool,
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let target = validate_non_virtual_ref(target_ref)?;
    if target == GIT_EMPTY_TREE_SHA {
        return Err(CoreError::InvalidInput(
            "不能合并空树对象 / Cannot merge the empty tree".to_string(),
        ));
    }

    let mut args = vec!["merge"];
    if no_ff {
        args.push("--no-ff");
    }
    args.push("--no-edit");
    args.push("--");
    args.push(target);

    let output = run_git_local_timeout(
        &root,
        &[],
        &args,
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git merge",
    )?;

    let conflicts = if output.status.success() {
        Vec::new()
    } else {
        list_conflict_files(&root)
    };
    let stdout_raw = String::from_utf8_lossy(&output.stdout);
    let stderr_raw = String::from_utf8_lossy(&output.stderr);
    let has_conflicts = !output.status.success()
        && (!conflicts.is_empty() || output_mentions_conflict(&stdout_raw, &stderr_raw));
    let conflict_summary = if has_conflicts {
        Some(format!(
            "合并 {target} 存在冲突（{} 个文件）/ Merge of {target} has conflicts ({} files)",
            conflicts.len().max(1),
            conflicts.len().max(1)
        ))
    } else {
        None
    };

    Ok(build_action_result(
        &output,
        format!("已合并 {target} / Merged {target}"),
        "合并分支失败 / git merge failed",
        has_conflicts,
        conflict_summary,
    ))
}

/// Aborts an in-progress merge (`git merge --abort`) and restores the pre-merge state.
pub fn git_abort_merge(repo_root: &Path) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let output = run_git_local_timeout(
        &root,
        &[],
        &["merge", "--abort"],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git merge --abort",
    )?;
    let remaining_conflicts = list_conflict_files(&root);
    Ok(build_action_result(
        &output,
        "已中止合并并恢复工作区 / Aborted merge and restored working tree".to_string(),
        "中止合并失败 / git merge --abort failed",
        !remaining_conflicts.is_empty(),
        None,
    ))
}

/// Cherry-picks a verified commit onto the current branch (`git cherry-pick <sha>`),
/// cleanly setting `has_conflicts: true` if conflicts arise.
pub fn git_cherry_pick(repo_root: &Path, commit_hash: &str) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let commit_ref = validate_non_virtual_ref(commit_hash)?;
    if commit_ref == GIT_EMPTY_TREE_SHA {
        return Err(CoreError::InvalidInput(
            "不能拣选空树对象 / Cannot cherry-pick the empty tree".to_string(),
        ));
    }

    let verify_spec = format!("{commit_ref}^{{commit}}");
    let verify = run_git_local_timeout(
        &root,
        &[],
        &["rev-parse", "--verify", "--quiet", verify_spec.as_str()],
        1024 * 64,
        GIT_LOCAL_OP_TIMEOUT,
        "git rev-parse",
    )?;
    if !verify.status.success() {
        return Err(CoreError::NotFound(format!(
            "无效的 Git 提交 / Invalid Git commit: {commit_ref}"
        )));
    }
    let resolved_sha = String::from_utf8_lossy(&verify.stdout).trim().to_string();
    if resolved_sha.len() != 40 || !resolved_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(CoreError::NotFound(format!(
            "无效的 Git 提交 / Invalid Git commit: {commit_ref}"
        )));
    }

    let output = run_git_local_timeout(
        &root,
        &[],
        &["cherry-pick", resolved_sha.as_str()],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git cherry-pick",
    )?;

    let conflicts = if output.status.success() {
        Vec::new()
    } else {
        list_conflict_files(&root)
    };
    let stdout_raw = String::from_utf8_lossy(&output.stdout);
    let stderr_raw = String::from_utf8_lossy(&output.stderr);
    let has_conflicts = !output.status.success()
        && (!conflicts.is_empty() || output_mentions_conflict(&stdout_raw, &stderr_raw));
    let short_sha = &resolved_sha[..7];
    let conflict_summary = if has_conflicts {
        Some(format!(
            "拣选提交 {short_sha} 存在冲突（{} 个文件）/ Cherry-pick of {short_sha} has conflicts ({} files)",
            conflicts.len().max(1),
            conflicts.len().max(1)
        ))
    } else {
        None
    };

    Ok(build_action_result(
        &output,
        format!("已拣选提交 {short_sha} / Cherry-picked commit {short_sha}"),
        "拣选提交失败 / git cherry-pick failed",
        has_conflicts,
        conflict_summary,
    ))
}

/// Marks a conflicted file as resolved by strictly validating `rel_path` (confining it within the
/// repository worktree) and staging it via `git add -- <rel_path>`.
pub fn git_mark_conflict_resolved(
    repo_root: &Path,
    rel_path: &str,
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let norm = validate_single_file_target(&root, rel_path)?;
    let _ = resolve_confined_worktree_path(&root, &norm)?;

    let output = run_git_local_timeout(
        &root,
        LITERAL_PATHSPECS,
        &["add", "--", norm.as_str()],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git add",
    )?;

    let remaining = list_conflict_files(&root);
    let has_conflicts = !remaining.is_empty();
    let ok_summary = if has_conflicts {
        format!(
            "已标记 {norm} 为已解决（剩余 {} 个冲突文件）/ Marked {norm} as resolved ({} conflicts remaining)",
            remaining.len(),
            remaining.len()
        )
    } else {
        format!("已标记 {norm} 为已解决，所有冲突已清除 / Marked {norm} as resolved; all conflicts cleared")
    };
    Ok(build_action_result(
        &output,
        ok_summary,
        "标记冲突解决失败 / Failed to mark conflict resolved",
        has_conflicts,
        None,
    ))
}

/// Amends the current `HEAD` commit (`git commit --amend`), either keeping the existing commit
/// message (`no_edit == true`) or replacing it via safe stdin (`--file=-`) when `no_edit == false`.
pub fn git_commit_amend(
    repo_path: impl AsRef<Path>,
    message: Option<&str>,
    no_edit: bool,
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    if !has_head_commit(&root)? {
        return Err(CoreError::InvalidInput(
            "当前仓库尚无提交记录，无法执行修改提交 / Repository has no HEAD commit to amend"
                .to_string(),
        ));
    }

    let output = if no_edit {
        run_git_local_timeout(
            &root,
            &[],
            &["commit", "--amend", "--no-edit"],
            MAX_ACTION_OUTPUT_BYTES,
            GIT_LOCAL_OP_TIMEOUT,
            "git commit --amend",
        )?
    } else {
        let raw_msg = message.ok_or_else(|| {
            CoreError::InvalidInput(
                "修改提交说明不能为空 / Commit message cannot be empty when no_edit is false"
                    .to_string(),
            )
        })?;
        if raw_msg.contains('\0') {
            return Err(CoreError::InvalidInput(
                "提交说明包含非法空字符 / Commit message contains NUL byte".to_string(),
            ));
        }
        if raw_msg.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "提交说明不能为空 / Commit message cannot be empty".to_string(),
            ));
        }
        if raw_msg.len() > MAX_COMMIT_MESSAGE_BYTES {
            return Err(CoreError::InvalidInput(
                "提交说明超过 256 KB 上限 / Commit message exceeds 256 KB limit".to_string(),
            ));
        }
        let mut stdin_payload = raw_msg.as_bytes().to_vec();
        if !stdin_payload.ends_with(b"\n") {
            stdin_payload.push(b'\n');
        }
        run_git_with_stdin_owned(
            Some(&root),
            &[],
            &["commit", "--amend", "--file=-"],
            stdin_payload,
            MAX_ACTION_OUTPUT_BYTES,
            "git commit --amend",
        )?
    };

    let short_sha = run_git_optional(&root, &["rev-parse", "--short", "HEAD"]).unwrap_or_default();
    let ok_summary = if short_sha.is_empty() {
        "已修改最新提交 / Amended HEAD commit".to_string()
    } else {
        format!("已修改最新提交 ({short_sha}) / Amended HEAD commit ({short_sha})")
    };
    Ok(build_action_result(
        &output,
        ok_summary,
        "修改最新提交失败 / git commit --amend failed",
        false,
        None,
    ))
}

const MAX_REBASE_STEPS: usize = 500;
static REBASE_TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

fn resolve_verified_commit_sha(root: &Path, ref_str: &str) -> CoreResult<String> {
    let valid = validate_non_virtual_ref(ref_str)?;
    if valid == GIT_EMPTY_TREE_SHA {
        return Err(CoreError::InvalidInput(
            "该操作不支持空树对象 / Empty tree is not a valid commit ref".to_string(),
        ));
    }
    let spec = format!("{valid}^{{commit}}");
    let verify = run_git_local_timeout(
        root,
        &[],
        &["rev-parse", "--verify", "--quiet", spec.as_str()],
        64 * 1024,
        GIT_LOCAL_OP_TIMEOUT,
        "git rev-parse",
    )?;
    if !verify.status.success() {
        return Err(CoreError::NotFound(format!(
            "无效的 Git 提交引用 / Invalid Git commit ref: {valid}"
        )));
    }
    let sha = String::from_utf8_lossy(&verify.stdout).trim().to_string();
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(CoreError::NotFound(format!(
            "无效的 Git 提交引用 / Invalid Git commit ref: {valid}"
        )));
    }
    Ok(sha)
}

/// Previews the ordered list of commits between `onto_ref..HEAD` as default `"pick"` interactive
/// rebase steps (oldest first, matching `git rebase -i`).
pub fn git_rebase_todo_preview(
    repo_path: impl AsRef<Path>,
    onto_ref: &str,
) -> CoreResult<Vec<GitRebaseStep>> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let onto_sha = resolve_verified_commit_sha(&root, onto_ref)?;
    let range = format!("{onto_sha}..HEAD");
    let limit_str = MAX_REBASE_STEPS.to_string();
    let output = run_git_local_timeout(
        &root,
        NO_OPTIONAL_LOCKS,
        &[
            "log",
            "-z",
            "--reverse",
            "--no-merges",
            "-n",
            limit_str.as_str(),
            "--format=%H%x1f%s",
            range.as_str(),
        ],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git log rebase preview",
    )?;
    if !output.status.success() {
        return Err(CoreError::Internal(format!(
            "生成交互式变基预览失败 / Failed to preview rebase commits: {}",
            stderr_text(&output)
        )));
    }

    let mut steps = Vec::new();
    for chunk in output.stdout.split(|&b| b == 0) {
        if chunk.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(chunk);
        let mut fields = text.splitn(2, '\x1f');
        let hash = fields
            .next()
            .unwrap_or("")
            .trim_matches(['\r', '\n'])
            .to_string();
        let subject = fields
            .next()
            .unwrap_or("")
            .trim_matches(['\r', '\n'])
            .to_string();
        if !hash.is_empty() {
            steps.push(GitRebaseStep {
                action: "pick".to_string(),
                hash,
                subject,
            });
        }
    }
    Ok(steps)
}

struct TempRebaseDirGuard {
    dir: PathBuf,
}

impl TempRebaseDirGuard {
    fn create() -> CoreResult<Self> {
        let base = std::env::temp_dir();
        for _ in 0..32 {
            let seq = REBASE_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!("cleardiff_rebase_{}_{}", std::process::id(), seq));
            #[cfg(unix)]
            let created = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = std::fs::DirBuilder::new();
                builder.mode(0o700);
                builder.create(&candidate)
            };
            #[cfg(not(unix))]
            let created = std::fs::create_dir(&candidate);
            match created {
                Ok(()) => return Ok(Self { dir: candidate }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(CoreError::Io(e)),
            }
        }
        Err(CoreError::Internal(
            "无法创建交互式变基临时目录 / Failed to create temporary rebase directory".to_string(),
        ))
    }

    fn write_file(&self, name: &str, content: &str) -> CoreResult<PathBuf> {
        let path = self.dir.join(name);
        #[cfg(unix)]
        {
            use std::io::Write as _;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&path)?;
            file.write_all(content.as_bytes())?;
        }
        #[cfg(not(unix))]
        {
            use std::io::Write as _;
            let mut file = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)?;
            file.write_all(content.as_bytes())?;
        }
        Ok(path)
    }
}

impl Drop for TempRebaseDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn posix_shell_path(path: &Path) -> String {
    cleardiff_core::clean_display_path(path).replace('\\', "/")
}

fn escape_posix_single_quoted(value: &str) -> String {
    value.replace('\'', "'\\''")
}

/// Executes a non-interactive `git rebase -i <onto_ref>` driven by a validated sequence plan
/// (`pick`, `reword`, `squash`, `fixup`, `drop`) via a private temporary `GIT_SEQUENCE_EDITOR`
/// script and strict timeout / ref validation.
pub fn git_run_interactive_rebase(
    repo_path: impl AsRef<Path>,
    onto_ref: &str,
    steps: &[GitRebaseStep],
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let onto_sha = resolve_verified_commit_sha(&root, onto_ref)?;
    if steps.is_empty() {
        return Err(CoreError::InvalidInput(
            "交互式变基步骤不能为空 / Rebase steps cannot be empty".to_string(),
        ));
    }
    if steps.len() > MAX_REBASE_STEPS {
        return Err(CoreError::InvalidInput(format!(
            "交互式变基步骤过多（最多 {MAX_REBASE_STEPS} 条）/ Too many rebase steps"
        )));
    }

    let mut todo_lines = String::new();
    let mut reword_messages: Vec<String> = Vec::new();
    let mut saw_kept_commit = false;

    for step in steps {
        let action = step.action.trim().to_ascii_lowercase();
        if !matches!(
            action.as_str(),
            "pick" | "reword" | "squash" | "fixup" | "drop"
        ) {
            return Err(CoreError::InvalidInput(format!(
                "不支持的变基动作（仅允许 pick/reword/squash/fixup/drop）/ Unsupported rebase action: {}",
                step.action
            )));
        }
        let raw_hash = step.hash.trim();
        if !(7..=40).contains(&raw_hash.len())
            || !raw_hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(CoreError::InvalidInput(format!(
                "非法的提交哈希 / Invalid commit hash in rebase step: {}",
                step.hash
            )));
        }
        let resolved_hash = resolve_verified_commit_sha(&root, raw_hash)?;

        if matches!(action.as_str(), "squash" | "fixup") && !saw_kept_commit {
            return Err(CoreError::InvalidInput(
                "首个保留提交不能设置为 squash 或 fixup / Cannot squash or fixup without a previous kept commit"
                    .to_string(),
            ));
        }
        if action != "drop" {
            saw_kept_commit = true;
        }
        if action == "reword" {
            if step.subject.contains('\0') {
                return Err(CoreError::InvalidInput(
                    "重命名提交说明包含非法空字符 / Reword message contains NUL byte".to_string(),
                ));
            }
            if step.subject.trim().is_empty() {
                return Err(CoreError::InvalidInput(
                    "reword 步骤必须提供非空提交说明 / Reword step requires a non-empty commit message"
                        .to_string(),
                ));
            }
            if step.subject.len() > MAX_COMMIT_MESSAGE_BYTES {
                return Err(CoreError::InvalidInput(
                    "reword 提交说明超过 256 KB 上限 / Reword message exceeds 256 KB limit"
                        .to_string(),
                ));
            }
            let mut msg = step.subject.clone();
            if !msg.ends_with('\n') {
                msg.push('\n');
            }
            reword_messages.push(msg);
        }

        let clean_subject: String = step
            .subject
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(120)
            .collect();
        todo_lines.push_str(&format!("{action} {resolved_hash} {clean_subject}\n"));
    }

    let tmp_dir = TempRebaseDirGuard::create()?;
    let todo_path = tmp_dir.write_file("todo.txt", &todo_lines)?;
    let todo_posix = escape_posix_single_quoted(&posix_shell_path(&todo_path));
    let seq_script = format!("#!/bin/sh\nset -eu\ncp '{todo_posix}' \"$1\"\n");
    let seq_script_path = tmp_dir.write_file("seq_editor.sh", &seq_script)?;
    let seq_editor_env = format!(
        "sh '{}'",
        escape_posix_single_quoted(&posix_shell_path(&seq_script_path))
    );

    let msg_editor_env = if reword_messages.is_empty() {
        ":".to_string()
    } else {
        for (idx, msg) in reword_messages.iter().enumerate() {
            tmp_dir.write_file(&format!("reword_{idx}.txt"), msg)?;
        }
        let dir_posix = escape_posix_single_quoted(&posix_shell_path(&tmp_dir.dir));
        let msg_script = format!(
            "#!/bin/sh\n\
             set -eu\n\
             target=\"$1\"\n\
             if grep -q '^# This is a combination of ' \"$target\" 2>/dev/null; then\n\
               exit 0\n\
             fi\n\
             idx_file='{dir_posix}/reword_idx.txt'\n\
             idx=0\n\
             if [ -f \"$idx_file\" ]; then\n\
               idx=$(cat \"$idx_file\")\n\
             fi\n\
             msg_file='{dir_posix}/reword_'\"$idx\"'.txt'\n\
             if [ -f \"$msg_file\" ]; then\n\
               cp \"$msg_file\" \"$target\"\n\
               next=$((idx + 1))\n\
               printf '%s\\n' \"$next\" > \"$idx_file\"\n\
             fi\n\
             exit 0\n"
        );
        let msg_script_path = tmp_dir.write_file("msg_editor.sh", &msg_script)?;
        format!(
            "sh '{}'",
            escape_posix_single_quoted(&posix_shell_path(&msg_script_path))
        )
    };

    let output = run_git_local_timeout(
        &root,
        &[
            ("GIT_SEQUENCE_EDITOR", seq_editor_env.as_str()),
            ("GIT_EDITOR", msg_editor_env.as_str()),
            ("EDITOR", ":"),
        ],
        &["rebase", "-i", onto_sha.as_str()],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git rebase -i",
    )?;

    let conflicts = if output.status.success() {
        Vec::new()
    } else {
        list_conflict_files(&root)
    };
    let stdout_raw = String::from_utf8_lossy(&output.stdout);
    let stderr_raw = String::from_utf8_lossy(&output.stderr);
    let has_conflicts = !output.status.success()
        && (!conflicts.is_empty() || output_mentions_conflict(&stdout_raw, &stderr_raw));
    let conflict_summary = if has_conflicts {
        Some(format!(
            "交互式变基产生冲突（{} 个文件），请解决冲突后继续或中止 / Interactive rebase hit conflicts ({} files)",
            conflicts.len().max(1),
            conflicts.len().max(1)
        ))
    } else {
        None
    };

    Ok(build_action_result(
        &output,
        format!(
            "已完成交互式变基（共 {} 步）/ Completed interactive rebase ({} steps)",
            steps.len(),
            steps.len()
        ),
        "交互式变基失败 / git rebase -i failed",
        has_conflicts,
        conflict_summary,
    ))
}

/// Aborts an in-progress Git rebase (`git rebase --abort`) and restores the original HEAD.
pub fn git_abort_rebase(repo_path: impl AsRef<Path>) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let output = run_git_local_timeout(
        &root,
        &[],
        &["rebase", "--abort"],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git rebase --abort",
    )?;
    let remaining_conflicts = list_conflict_files(&root);
    Ok(build_action_result(
        &output,
        "已中止变基并恢复原分支状态 / Aborted rebase and restored original branch".to_string(),
        "中止变基失败 / git rebase --abort failed",
        !remaining_conflicts.is_empty(),
        None,
    ))
}

/// Continues an in-progress Git rebase (`git rebase --continue`) non-interactively with `GIT_EDITOR=:`.
pub fn git_continue_rebase(repo_path: impl AsRef<Path>) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let output = run_git_local_timeout(
        &root,
        &[("GIT_EDITOR", ":"), ("EDITOR", ":")],
        &["rebase", "--continue"],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git rebase --continue",
    )?;
    let conflicts = if output.status.success() {
        Vec::new()
    } else {
        list_conflict_files(&root)
    };
    let stdout_raw = String::from_utf8_lossy(&output.stdout);
    let stderr_raw = String::from_utf8_lossy(&output.stderr);
    let has_conflicts = !output.status.success()
        && (!conflicts.is_empty() || output_mentions_conflict(&stdout_raw, &stderr_raw));
    let conflict_summary = if has_conflicts {
        Some(format!(
            "继续变基仍存在冲突（{} 个文件）/ Rebase continue hit conflicts ({} files)",
            conflicts.len().max(1),
            conflicts.len().max(1)
        ))
    } else {
        None
    };

    Ok(build_action_result(
        &output,
        "已继续并完成变基 / Continued rebase successfully".to_string(),
        "继续变基失败 / git rebase --continue failed",
        has_conflicts,
        conflict_summary,
    ))
}

// ============================================================================
// Pull Request / Merge Request Diff URL Parsing & SSRF-Hardened Patch Fetching
// ============================================================================

const MAX_PR_DIFF_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PR_REDIRECT_HOPS: usize = 3;

fn is_forbidden_pr_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    // Block unspecified (0.0.0.0/8), loopback (127.0.0.0/8), RFC1918 private,
    // CGNAT & Alibaba metadata (100.64.0.0/10), link-local & cloud metadata (169.254.0.0/16),
    // documentation/benchmark/multicast/broadcast/reserved ranges.
    o[0] == 0
        || ip.is_loopback()
        || ip.is_private()
        || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)
        || (o[0] == 169 && o[1] == 254)
        || ip.is_multicast()
        || ip.is_broadcast()
        || o[0] >= 240
}

fn is_forbidden_pr_ipv6(ip: Ipv6Addr) -> bool {
    let segs = ip.segments();
    if ip.is_unspecified()
        || ip.is_loopback()
        || (segs[0] & 0xffc0) == 0xfe80
        || (segs[0] & 0xfe00) == 0xfc00
        || ip.is_multicast()
    {
        return true;
    }
    // IPv4-mapped (::ffff:a.b.c.d) or IPv4-compatible (::a.b.c.d)
    if segs[0..5] == [0, 0, 0, 0, 0] && (segs[5] == 0xffff || segs[5] == 0) {
        let v4 = Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        );
        return is_forbidden_pr_ipv4(v4);
    }
    false
}

fn is_forbidden_pr_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_pr_ipv4(v4),
        IpAddr::V6(v6) => is_forbidden_pr_ipv6(v6),
    }
}

fn parse_https_url_host_port_path(raw_url: &str) -> CoreResult<(String, String, u16, String)> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "PR/MR 链接不能为空 / Pull/Merge Request URL cannot be empty".to_string(),
        ));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(CoreError::InvalidInput(
            "PR/MR 链接包含非法空白或控制字符 / URL contains whitespace or control characters"
                .to_string(),
        ));
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(CoreError::InvalidInput(
            "仅支持 HTTPS PR/MR 链接 / Only HTTPS PR/MR URLs are supported".to_string(),
        ));
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(CoreError::InvalidInput(format!(
            "安全拦截：仅允许 HTTPS 协议的 PR/MR 链接，拒绝 {scheme}:// / Only HTTPS PR/MR URLs are permitted"
        )));
    }
    let (authority, path_and_more) = match rest.split_once('/') {
        Some((a, p)) => (a, p),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err(CoreError::InvalidInput(
            "PR/MR 链接缺少主机名 / URL missing host".to_string(),
        ));
    }
    if authority.contains('@') {
        return Err(CoreError::PermissionDenied(
            "安全拦截：拒绝包含用户信息 (@) 的链接 / URLs with userinfo (@) are rejected"
                .to_string(),
        ));
    }

    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6_str, tail)) = after_open.split_once(']') else {
            return Err(CoreError::InvalidInput(
                "无效的 IPv6 主机格式 / Invalid IPv6 host syntax".to_string(),
            ));
        };
        let port = if tail.is_empty() {
            443u16
        } else if let Some(p_str) = tail.strip_prefix(':') {
            let p = p_str.parse::<u16>().map_err(|_| {
                CoreError::InvalidInput(format!("无效端口号 / Invalid port: {p_str}"))
            })?;
            if p == 0 {
                return Err(CoreError::InvalidInput("端口号不能为 0 / Invalid port 0".to_string()));
            }
            p
        } else {
            return Err(CoreError::InvalidInput(
                "主机名格式无效 / Malformed authority".to_string(),
            ));
        };
        (ipv6_str.to_ascii_lowercase(), port)
    } else if let Some((h, p_str)) = authority.rsplit_once(':') {
        let p = p_str.parse::<u16>().map_err(|_| {
            CoreError::InvalidInput(format!("无效端口号 / Invalid port: {p_str}"))
        })?;
        if p == 0 {
            return Err(CoreError::InvalidInput("端口号不能为 0 / Invalid port 0".to_string()));
        }
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), 443u16)
    };

    if host.is_empty() {
        return Err(CoreError::InvalidInput(
            "PR/MR 链接缺少主机名 / URL missing host".to_string(),
        ));
    }
    validate_public_https_host(&host)?;

    let canonical_authority = if port == 443 {
        if host.contains(':') {
            format!("[{host}]")
        } else {
            host.clone()
        }
    } else if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };

    let clean_path = path_and_more
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_string();
    Ok((canonical_authority, host, port, clean_path))
}

fn validate_public_https_host(host: &str) -> CoreResult<()> {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty() {
        return Err(CoreError::InvalidInput("主机名不能为空 / Host cannot be empty".to_string()));
    }
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower == "metadata.google.internal"
        || lower == "metadata.goog"
        || lower == "metadata.azure.internal"
        || lower == "instance-data"
    {
        return Err(CoreError::PermissionDenied(format!(
            "安全拦截：禁止访问本地或内网元数据主机 / Blocked loopback or internal host: {host}"
        )));
    }
    if let Ok(ip) = lower.parse::<IpAddr>() {
        if is_forbidden_pr_ip(ip) {
            return Err(CoreError::PermissionDenied(format!(
                "安全拦截：禁止访问回环、内网或云元数据 IP / Blocked private, loopback, or metadata IP: {host}"
            )));
        }
        return Ok(());
    }
    // Reject single-label hostnames or integer/hex/octal obfuscated IP literals (e.g. 2130706433, 0x7f000001).
    let Some((_, tld)) = lower.rsplit_once('.') else {
        return Err(CoreError::PermissionDenied(format!(
            "安全拦截：拒绝无顶级域名的内网主机名 / Blocked non-FQDN host: {host}"
        )));
    };
    if tld.len() < 2 || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(CoreError::PermissionDenied(format!(
            "安全拦截：无效的公网域名主机 / Invalid public domain host: {host}"
        )));
    }
    if !lower
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return Err(CoreError::InvalidInput(format!(
            "主机名包含非法字符 / Host contains illegal characters: {host}"
        )));
    }
    Ok(())
}

fn validate_pr_repo_segment(seg: &str) -> CoreResult<()> {
    if seg.is_empty()
        || seg == "."
        || seg == ".."
        || !seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(CoreError::InvalidInput(format!(
            "PR/MR 路径段包含非法字符 / Invalid repository path segment: {seg}"
        )));
    }
    Ok(())
}

fn parse_pr_number_segment(raw: &str) -> CoreResult<u64> {
    let stripped = raw
        .strip_suffix(".diff")
        .or_else(|| raw.strip_suffix(".patch"))
        .unwrap_or(raw);
    let num = stripped.parse::<u64>().map_err(|_| {
        CoreError::InvalidInput(format!(
            "无效的 PR/MR 编号 / Invalid Pull/Merge Request number: {raw}"
        ))
    })?;
    if num == 0 {
        return Err(CoreError::InvalidInput(
            "PR/MR 编号必须大于 0 / Pull/Merge Request number must be positive".to_string(),
        ));
    }
    Ok(num)
}

/// Parses and strictly validates a Pull Request / Merge Request HTTPS URL from
/// GitHub (`/pull/N`), GitLab (`/-/merge_requests/N`), or Gitee (`/pulls/N`),
/// normalizing it to the corresponding `.diff` patch endpoint while enforcing HTTPS-only SSRF guards.
pub fn parse_pr_diff_url(raw_url: &str) -> CoreResult<PrDiffUrlTarget> {
    let (authority, host, _port, clean_path) = parse_https_url_host_port_path(raw_url)?;
    let segs: Vec<&str> = clean_path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    if segs.len() < 4 {
        return Err(CoreError::InvalidInput(
            "不支持的 PR/MR 链接格式（支持 GitHub /pull/N、GitLab /-/merge_requests/N、Gitee /pulls/N）/ Unsupported PR/MR URL format"
                .to_string(),
        ));
    }

    // 1. GitLab: /<group>[/<subgroup>...]/<project>/-/merge_requests/<N>[/diffs|/commits|.diff]
    if let Some(dash_idx) = segs
        .windows(2)
        .position(|w| w[0] == "-" && w[1] == "merge_requests")
    {
        if dash_idx < 2 || segs.len() <= dash_idx + 2 {
            return Err(CoreError::InvalidInput(
                "无效的 GitLab Merge Request 链接格式 / Invalid GitLab MR URL".to_string(),
            ));
        }
        let repo_segs = &segs[..dash_idx];
        for seg in repo_segs {
            validate_pr_repo_segment(seg)?;
        }
        let number = parse_pr_number_segment(segs[dash_idx + 2])?;
        let repository = repo_segs.join("/");
        let canonical_url = format!("https://{authority}/{repository}/-/merge_requests/{number}");
        let diff_url = format!("{canonical_url}.diff");
        return Ok(PrDiffUrlTarget {
            provider: "gitlab".to_string(),
            host,
            repository,
            number,
            canonical_url,
            diff_url,
        });
    }

    // 2. GitHub: /<owner>/<repo>/pull/<N>[/files|/commits|.diff]
    if segs[2] == "pull" {
        validate_pr_repo_segment(segs[0])?;
        validate_pr_repo_segment(segs[1])?;
        let number = parse_pr_number_segment(segs[3])?;
        let repository = format!("{}/{}", segs[0], segs[1]);
        let canonical_url = format!("https://{authority}/{repository}/pull/{number}");
        let diff_url = format!("{canonical_url}.diff");
        return Ok(PrDiffUrlTarget {
            provider: "github".to_string(),
            host,
            repository,
            number,
            canonical_url,
            diff_url,
        });
    }

    // 3. Gitee: /<owner>/<repo>/pulls/<N>[/files|/commits|.diff]
    if segs[2] == "pulls" {
        validate_pr_repo_segment(segs[0])?;
        validate_pr_repo_segment(segs[1])?;
        let number = parse_pr_number_segment(segs[3])?;
        let repository = format!("{}/{}", segs[0], segs[1]);
        let canonical_url = format!("https://{authority}/{repository}/pulls/{number}");
        let diff_url = format!("{canonical_url}.diff");
        return Ok(PrDiffUrlTarget {
            provider: "gitee".to_string(),
            host,
            repository,
            number,
            canonical_url,
            diff_url,
        });
    }

    // 4. Legacy GitLab URL without `/-/`: /<group>/<repo>/merge_requests/<N>
    if let Some(mr_idx) = segs.iter().position(|&s| s == "merge_requests") {
        if mr_idx >= 2 && segs.len() > mr_idx + 1 {
            let repo_segs = &segs[..mr_idx];
            for seg in repo_segs {
                validate_pr_repo_segment(seg)?;
            }
            let number = parse_pr_number_segment(segs[mr_idx + 1])?;
            let repository = repo_segs.join("/");
            let canonical_url =
                format!("https://{authority}/{repository}/-/merge_requests/{number}");
            let diff_url = format!("{canonical_url}.diff");
            return Ok(PrDiffUrlTarget {
                provider: "gitlab".to_string(),
                host,
                repository,
                number,
                canonical_url,
                diff_url,
            });
        }
    }

    Err(CoreError::InvalidInput(
        "无法识别的 PR/MR 链接（仅支持 GitHub /pull/N、GitLab /-/merge_requests/N、Gitee /pulls/N）/ Unrecognized PR/MR URL"
            .to_string(),
    ))
}

fn verify_dns_resolves_public_ips(host: &str, port: u16) -> CoreResult<()> {
    let addrs = (host, port).to_socket_addrs().map_err(|e| {
        CoreError::Internal(format!(
            "解析主机地址失败 ({host}) / Failed to resolve host ({host}): {e}"
        ))
    })?;
    let mut saw_any = false;
    for addr in addrs {
        saw_any = true;
        if is_forbidden_pr_ip(addr.ip()) {
            return Err(CoreError::PermissionDenied(format!(
                "安全拦截：目标域名解析到内网、回环或元数据 IP ({}) / Blocked DNS resolution to private or loopback IP",
                addr.ip()
            )));
        }
    }
    if !saw_any {
        return Err(CoreError::Internal(format!(
            "主机未能解析到任何 IP 地址 / Host resolved to no IP addresses: {host}"
        )));
    }
    Ok(())
}

pub(crate) fn count_unified_diff_files(diff_text: &str) -> usize {
    let git_headers = diff_text
        .lines()
        .filter(|line| line.starts_with("diff --git "))
        .count();
    if git_headers > 0 {
        return git_headers;
    }
    diff_text
        .lines()
        .filter(|line| line.starts_with("+++ "))
        .count()
}

fn fetch_bounded_diff_with_agent(
    agent: &ureq::Agent,
    target: PrDiffUrlTarget,
    initial_url: &str,
    auth_token: Option<&str>,
    enforce_https_and_dns: bool,
) -> CoreResult<PrDiffPatchResult> {
    let clean_token = match auth_token {
        Some(tok) => {
            let trimmed = tok.trim();
            if trimmed.chars().any(char::is_control) {
                return Err(CoreError::InvalidInput(
                    "访问令牌包含非法控制字符 / Auth token contains control characters".to_string(),
                ));
            }
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        None => None,
    };

    let mut current_url = initial_url.to_string();
    let mut current_host = target.host.clone();

    for hop in 0..=MAX_PR_REDIRECT_HOPS {
        if enforce_https_and_dns {
            let (_, host, port, _) = parse_https_url_host_port_path(&current_url)?;
            verify_dns_resolves_public_ips(&host, port)?;
            current_host = host;
        }

        let mut req = agent.get(&current_url).set("Accept", "text/plain, text/x-diff, */*");
        // Only attach credentials to the originally requested host (never leak across redirects).
        if current_host.eq_ignore_ascii_case(&target.host) {
            if let Some(ref tok) = clean_token {
                if target.provider == "gitlab" && tok.starts_with("glpat-") {
                    req = req.set("PRIVATE-TOKEN", tok);
                } else {
                    req = req.set("Authorization", &format!("Bearer {tok}"));
                }
            }
        }

        match req.call() {
            Ok(resp) => {
                let status = resp.status();
                if matches!(status, 301 | 302 | 303 | 307 | 308) {
                    if hop >= MAX_PR_REDIRECT_HOPS {
                        return Err(CoreError::Internal(
                            "PR/MR 补丁下载重定向次数过多 / Too many redirects fetching PR/MR diff"
                                .to_string(),
                        ));
                    }
                    let location = resp
                        .header("Location")
                        .ok_or_else(|| {
                            CoreError::Internal(
                                "重定向响应缺少 Location 头 / Redirect missing Location header"
                                    .to_string(),
                            )
                        })?
                        .trim()
                        .to_string();
                    if enforce_https_and_dns {
                        let _ = parse_https_url_host_port_path(&location)?;
                    }
                    current_url = location;
                    continue;
                }

                let mut buf = Vec::new();
                resp.into_reader()
                    .take(MAX_PR_DIFF_BYTES.saturating_add(1))
                    .read_to_end(&mut buf)
                    .map_err(|e| {
                        CoreError::Internal(format!(
                            "读取 PR/MR 差异内容失败 / Failed to read PR/MR diff body: {e}"
                        ))
                    })?;
                if buf.len() as u64 > MAX_PR_DIFF_BYTES {
                    return Err(CoreError::FileTooLarge(
                        "PR/MR 差异补丁超过 16 MiB 安全上限 / PR/MR diff exceeds 16 MiB limit"
                            .to_string(),
                    ));
                }
                let diff_text = String::from_utf8_lossy(&buf).into_owned();
                let byte_len = buf.len();
                let file_count = count_unified_diff_files(&diff_text);
                return Ok(PrDiffPatchResult {
                    target,
                    diff_text,
                    byte_len,
                    file_count,
                });
            }
            Err(ureq::Error::Status(code, _)) => {
                return Err(CoreError::Internal(format!(
                    "拉取 PR/MR 差异失败（HTTP {code}）/ Failed to fetch PR/MR diff (HTTP {code})"
                )));
            }
            Err(err) => {
                let safe_err = scrub_git_credentials(&err.to_string());
                return Err(CoreError::Internal(format!(
                    "拉取 PR/MR 差异失败 / Failed to fetch PR/MR diff: {safe_err}"
                )));
            }
        }
    }

    Err(CoreError::Internal(
        "PR/MR 补丁下载重定向次数过多 / Too many redirects fetching PR/MR diff".to_string(),
    ))
}

/// Fetches a unified diff patch directly from a GitHub, GitLab, or Gitee PR/MR URL.
/// Enforces HTTPS-only SSRF validation (blocking private, loopback, link-local, and cloud
/// metadata IPs at both URL and DNS resolution layers) and a strict 16 MiB payload cap.
pub fn fetch_pr_diff_patch(
    raw_url: &str,
    auth_token: Option<&str>,
) -> CoreResult<PrDiffPatchResult> {
    let target = parse_pr_diff_url(raw_url)?;
    let initial_url = target.diff_url.clone();
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .user_agent("ClearDiff-Git/1.12")
        .build();
    fetch_bounded_diff_with_agent(&agent, target, &initial_url, auth_token, true)
}

// ============================================================================
// Git Bisect Visual Workflow
// ============================================================================

const MAX_BISECT_LOG_BYTES: u64 = 256 * 1024;
const MAX_TAG_LIST_LIMIT: usize = 5000;
const MAX_TAG_MESSAGE_BYTES: usize = 32 * 1024;
const MAX_FORMAT_PATCH_COUNT: usize = 1000;
const MAX_AM_PATCH_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Snapshot of a repository's active or inactive Git Bisect session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitBisectStatus {
    pub active: bool,
    pub current_hash: Option<String>,
    pub current_subject: Option<String>,
    pub bad_ref: Option<String>,
    pub good_refs: Vec<String>,
    pub remaining_steps: Option<u32>,
    pub culprit_hash: Option<String>,
    pub log_summary: String,
}

/// Metadata for a Git tag returned by [`git_list_tags`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitTagInfo {
    pub name: String,
    pub hash: String,
    pub is_annotated: bool,
    pub date: String,
    pub message: String,
}

fn is_hex_sha(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_full_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_text_bounded_opt(path: &Path, max_bytes: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    let _ = file.take(max_bytes).read_to_end(&mut buf);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn resolve_repo_git_dir(root: &Path) -> PathBuf {
    if let Ok((_, git_dir, _)) = crate::pure_git_fallback::resolve_git_dir(root) {
        return git_dir;
    }
    if let Some(raw) = run_git_optional(root, &["rev-parse", "--git-dir"]) {
        if !raw.is_empty() {
            let p = PathBuf::from(raw);
            return if p.is_absolute() { p } else { root.join(p) };
        }
    }
    root.join(".git")
}

fn extract_bracketed_sha(line: &str) -> Option<String> {
    let start = line.find('[')?;
    let rest = &line[start + 1..];
    let end = rest.find(']')?;
    let candidate = rest[..end].trim();
    if is_hex_sha(candidate) {
        Some(candidate.to_string())
    } else {
        None
    }
}

pub(crate) fn parse_bisect_culprit_from_output(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        let Some((first, rest)) = trimmed.split_once(' ') else {
            continue;
        };
        let rest_trimmed = rest.trim();
        if is_full_sha(first)
            && (rest_trimmed == "is the first bad commit"
                || rest_trimmed == "is the first 'bad' commit"
                || (rest_trimmed.starts_with("is the first ")
                    && rest_trimmed.ends_with(" commit")))
        {
            return Some(first.to_string());
        }
    }
    None
}

#[derive(Default)]
struct ParsedBisectLog {
    bad_ref: Option<String>,
    good_refs: Vec<String>,
    culprit_hash: Option<String>,
}

fn parse_bisect_log(log_text: &str) -> ParsedBisectLog {
    let mut parsed = ParsedBisectLog::default();
    let mut good_seen = HashSet::new();
    for raw_line in log_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("# first ") && line.contains(" commit:") {
            if let Some(sha) = extract_bracketed_sha(line) {
                parsed.culprit_hash = Some(sha);
            }
            continue;
        }
        if line.starts_with("# bad:") {
            if let Some(sha) = extract_bracketed_sha(line) {
                parsed.bad_ref = Some(sha);
            }
            continue;
        }
        if line.starts_with("# good:") {
            if let Some(sha) = extract_bracketed_sha(line) {
                if good_seen.insert(sha.clone()) {
                    parsed.good_refs.push(sha);
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("git bisect bad ") {
            let token = rest.trim().trim_matches('\'');
            if is_hex_sha(token) {
                parsed.bad_ref = Some(token.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("git bisect good ") {
            let token = rest.trim().trim_matches('\'');
            if is_hex_sha(token) && good_seen.insert(token.to_string()) {
                parsed.good_refs.push(token.to_string());
            }
        }
    }
    parsed
}

pub(crate) fn estimate_bisect_steps(remaining_commits: usize) -> u32 {
    if remaining_commits <= 1 {
        0
    } else {
        usize::BITS - (remaining_commits - 1).leading_zeros()
    }
}

fn collect_bisect_status(
    root: &Path,
    explicit_culprit: Option<String>,
    cmd_note: Option<&str>,
) -> CoreResult<GitBisectStatus> {
    let git_dir = resolve_repo_git_dir(root);
    let active = git_dir.join("BISECT_START").is_file();
    if !active {
        return Ok(GitBisectStatus {
            active: false,
            current_hash: None,
            current_subject: None,
            bad_ref: None,
            good_refs: Vec::new(),
            remaining_steps: None,
            culprit_hash: None,
            log_summary: String::new(),
        });
    }

    let current_hash = run_git_optional(root, &["rev-parse", "HEAD"]).filter(|s| !s.is_empty());
    let current_subject =
        run_git_optional(root, &["log", "-1", "--format=%s", "HEAD"]).filter(|s| !s.is_empty());

    let raw_log = read_text_bounded_opt(&git_dir.join("BISECT_LOG"), MAX_BISECT_LOG_BYTES)
        .unwrap_or_default();
    let parsed_log = parse_bisect_log(&raw_log);

    // Prefer the authoritative refs/bisect/bad pointer when present.
    let bad_ref = run_git_optional(root, &["rev-parse", "--verify", "--quiet", "refs/bisect/bad"])
        .filter(|s| is_hex_sha(s))
        .or(parsed_log.bad_ref);

    let mut good_refs = parsed_log.good_refs;
    let mut good_seen: HashSet<String> = good_refs.iter().cloned().collect();
    if let Ok(out) = run_git_local_timeout(
        root,
        NO_OPTIONAL_LOCKS,
        &["for-each-ref", "--format=%(objectname)", "refs/bisect/good-*"],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git bisect good refs",
    ) {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let sha = line.trim();
                if is_hex_sha(sha) && good_seen.insert(sha.to_string()) {
                    good_refs.push(sha.to_string());
                }
            }
        }
    }

    let culprit_hash = explicit_culprit.or(parsed_log.culprit_hash);

    let remaining_steps = if culprit_hash.is_some() {
        Some(0)
    } else if bad_ref.is_some() && !good_refs.is_empty() {
        // Force empty DISPLAY / WAYLAND_DISPLAY and non-interactive pager so
        // `git bisect visualize --oneline` always prints commit lines instead of opening a GUI.
        let viz_envs = [
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("DISPLAY", ""),
            ("WAYLAND_DISPLAY", ""),
            ("GIT_PAGER", "cat"),
        ];
        match run_git_local_timeout(
            root,
            &viz_envs,
            &["bisect", "visualize", "--oneline"],
            MAX_ACTION_OUTPUT_BYTES,
            GIT_LOCAL_OP_TIMEOUT,
            "git bisect visualize",
        ) {
            Ok(out) if out.status.success() => {
                let count = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .count();
                Some(estimate_bisect_steps(count))
            }
            _ => None,
        }
    } else {
        None
    };

    let trimmed_log = raw_log.trim();
    let log_summary = match (
        (!trimmed_log.is_empty()).then_some(trimmed_log),
        cmd_note.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(log), Some(note))
            if (note.contains("only 'skip'ped") || note.contains("only skipped"))
                && !log.contains(note) =>
        {
            scrub_git_credentials(&format!("{log}\n{note}"))
        }
        (Some(log), _) => scrub_git_credentials(log),
        (None, Some(note)) => scrub_git_credentials(note),
        (None, None) => String::new(),
    };

    Ok(GitBisectStatus {
        active: true,
        current_hash,
        current_subject,
        bad_ref,
        good_refs,
        remaining_steps,
        culprit_hash,
        log_summary,
    })
}

/// Inspects the current Git Bisect state of `repo_path` by checking `.git/BISECT_START`,
/// `.git/BISECT_LOG`, active bisect refs, current `HEAD`, and remaining commit count via
/// `git bisect visualize --oneline`.
pub fn git_bisect_status(repo_path: impl AsRef<Path>) -> CoreResult<GitBisectStatus> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    collect_bisect_status(&root, None, None)
}

/// Starts a new Git Bisect session between `bad_ref` and `good_ref` after strictly validating
/// both commit references against option injection, control characters, and virtual refs.
pub fn git_bisect_start(
    repo_path: impl AsRef<Path>,
    bad_ref: &str,
    good_ref: &str,
) -> CoreResult<GitBisectStatus> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let bad_sha = resolve_verified_commit_sha(&root, bad_ref)?;
    let good_sha = resolve_verified_commit_sha(&root, good_ref)?;

    let output = run_git_local_timeout(
        &root,
        &[],
        &["bisect", "start", bad_sha.as_str(), good_sha.as_str()],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git bisect start",
    )?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let detail = scrub_git_credentials(&first_meaningful_line(
            &stderr,
            &stdout,
            "git bisect start failed",
        ));
        return Err(CoreError::InvalidInput(format!(
            "启动二分排查失败 / Failed to start bisect: {detail}"
        )));
    }
    let culprit = parse_bisect_culprit_from_output(&stdout)
        .or_else(|| parse_bisect_culprit_from_output(&stderr));
    collect_bisect_status(&root, culprit, Some(&stdout))
}

/// Marks the currently checked-out bisect commit as `"good"`, `"bad"`, or `"skip"`,
/// returning the updated status (including `culprit_hash` once the first bad commit is found).
pub fn git_bisect_mark(repo_path: impl AsRef<Path>, action: &str) -> CoreResult<GitBisectStatus> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let normalized_action = match action.trim().to_ascii_lowercase().as_str() {
        "good" => "good",
        "bad" => "bad",
        "skip" => "skip",
        _ => {
            return Err(CoreError::InvalidInput(format!(
                "无效的二分标记动作（仅支持 good / bad / skip）/ Invalid bisect action: {action}"
            )));
        }
    };

    let git_dir = resolve_repo_git_dir(&root);
    if !git_dir.join("BISECT_START").is_file() {
        return Err(CoreError::InvalidInput(
            "当前仓库未启动二分排查会话 / No active bisect session in repository".to_string(),
        ));
    }

    let output = run_git_local_timeout(
        &root,
        &[],
        &["bisect", normalized_action],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git bisect mark",
    )?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let detail = scrub_git_credentials(&first_meaningful_line(
            &stderr,
            &stdout,
            "git bisect mark failed",
        ));
        return Err(CoreError::Internal(format!(
            "标记二分状态失败 / git bisect {normalized_action} failed: {detail}"
        )));
    }
    let culprit = parse_bisect_culprit_from_output(&stdout)
        .or_else(|| parse_bisect_culprit_from_output(&stderr));
    collect_bisect_status(&root, culprit, Some(&stdout))
}

/// Resets an active Git Bisect session (`git bisect reset`) and restores the original `HEAD`.
pub fn git_bisect_reset(repo_path: impl AsRef<Path>) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let output = run_git_local_timeout(
        &root,
        &[],
        &["bisect", "reset"],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git bisect reset",
    )?;
    Ok(build_action_result(
        &output,
        "已结束二分排查并恢复原始分支 / Reset bisect session and restored original branch"
            .to_string(),
        "结束二分排查失败 / git bisect reset failed",
        false,
        None,
    ))
}

// ============================================================================
// Git Tag Full Lifecycle
// ============================================================================

fn validate_tag_name(tag_name: &str) -> CoreResult<&str> {
    let valid = validate_non_virtual_ref(tag_name)?;
    if valid == "HEAD" || valid == "@" {
        return Err(CoreError::InvalidInput(format!(
            "非法的标签名称 / Invalid tag name: {valid}"
        )));
    }
    if valid.starts_with('/')
        || valid.ends_with('/')
        || valid.starts_with('.')
        || valid.ends_with('.')
        || valid.contains("//")
        || valid.contains("@{")
        || valid
            .chars()
            .any(|c| matches!(c, '\\' | '~' | '^' | ':' | '?' | '*' | '['))
    {
        return Err(CoreError::InvalidInput(format!(
            "非法的标签名称 / Invalid tag name: {valid}"
        )));
    }
    for segment in valid.split('/') {
        if segment.is_empty() || segment.starts_with('.') || segment.ends_with(".lock") {
            return Err(CoreError::InvalidInput(format!(
                "非法的标签名称 / Invalid tag name: {valid}"
            )));
        }
    }
    Ok(valid)
}

pub(crate) fn parse_git_tags_z(raw: &[u8]) -> Vec<GitTagInfo> {
    let mut tags = Vec::new();
    for chunk in raw.split(|&b| b == 0) {
        if chunk.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(chunk);
        let mut fields = text.splitn(6, '\x1f');
        let name = fields
            .next()
            .unwrap_or("")
            .trim_matches(['\r', '\n'])
            .to_string();
        if name.is_empty() {
            continue;
        }
        let object_type = fields.next().unwrap_or("").trim();
        let object_hash = fields.next().unwrap_or("").trim();
        let peeled_hash = fields.next().unwrap_or("").trim();
        let date = fields.next().unwrap_or("").trim().to_string();
        let message = fields
            .next()
            .unwrap_or("")
            .trim_matches(['\r', '\n'])
            .to_string();
        let is_annotated = object_type == "tag";
        let hash = if !peeled_hash.is_empty() {
            peeled_hash.to_string()
        } else {
            object_hash.to_string()
        };
        tags.push(GitTagInfo {
            name,
            hash,
            is_annotated,
            date,
            message,
        });
    }
    tags
}

/// Lists up to `limit` Git tags sorted newest-first by creator date via
/// `git for-each-ref --sort=-creatordate refs/tags`.
pub fn git_list_tags(repo_path: impl AsRef<Path>, limit: usize) -> CoreResult<Vec<GitTagInfo>> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let count_arg = format!("--count={}", limit.min(MAX_TAG_LIST_LIMIT));
    let output = run_git_local_timeout(
        &root,
        NO_OPTIONAL_LOCKS,
        &[
            "for-each-ref",
            count_arg.as_str(),
            "--sort=-creatordate",
            "--format=%(refname:short)%1f%(objecttype)%1f%(objectname)%1f%(*objectname)%1f%(creatordate:iso)%1f%(contents:subject)%00",
            "refs/tags",
        ],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git list tags",
    )?;
    if !output.status.success() {
        return Err(CoreError::Internal(format!(
            "读取标签列表失败 / git for-each-ref refs/tags failed: {}",
            stderr_text(&output)
        )));
    }
    Ok(parse_git_tags_z(&output.stdout))
}

/// Creates a lightweight Git tag (when `message` is `None` or blank) or an annotated tag
/// (`git tag -a -m <msg>`) pointing at `target_ref` (or `HEAD` when omitted).
pub fn git_create_tag(
    repo_path: impl AsRef<Path>,
    name: &str,
    target_ref: Option<&str>,
    message: Option<&str>,
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let tag_name = validate_tag_name(name)?;
    let target_sha = match validate_optional_ref(target_ref)? {
        Some(t) => Some(resolve_verified_commit_sha(&root, t)?),
        None => None,
    };

    let clean_msg = match message {
        Some(raw) => {
            if raw.contains('\0') {
                return Err(CoreError::InvalidInput(
                    "标签说明包含非法空字符 / Tag message contains NUL byte".to_string(),
                ));
            }
            if raw.len() > MAX_TAG_MESSAGE_BYTES {
                return Err(CoreError::InvalidInput(
                    "标签说明超过 32 KB 上限 / Tag message exceeds 32 KB limit".to_string(),
                ));
            }
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        }
        None => None,
    };

    let mut args = vec!["tag"];
    if let Some(msg) = clean_msg {
        args.push("-a");
        args.push("-m");
        args.push(msg);
    }
    args.push("--");
    args.push(tag_name);
    if let Some(ref sha) = target_sha {
        args.push(sha.as_str());
    }

    let output = run_git_local_timeout(
        &root,
        &[],
        &args,
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git tag create",
    )?;

    let ok_summary = if clean_msg.is_some() {
        format!("已创建附注标签 {tag_name} / Created annotated tag {tag_name}")
    } else {
        format!("已创建轻量标签 {tag_name} / Created lightweight tag {tag_name}")
    };
    Ok(build_action_result(
        &output,
        ok_summary,
        "创建标签失败 / git tag failed",
        false,
        None,
    ))
}

/// Deletes a local Git tag (`git tag -d -- <name>`).
pub fn git_delete_tag(repo_path: impl AsRef<Path>, name: &str) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let tag_name = validate_tag_name(name)?;
    let output = run_git_local_timeout(
        &root,
        &[],
        &["tag", "-d", "--", tag_name],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git tag delete",
    )?;
    Ok(build_action_result(
        &output,
        format!("已删除标签 {tag_name} / Deleted tag {tag_name}"),
        "删除标签失败 / git tag -d failed",
        false,
        None,
    ))
}

/// Pushes a single validated Git tag (`refs/tags/<name>`) to `remote` with bounded timeout and
/// credential scrubbing.
pub fn git_push_tag(
    repo_path: impl AsRef<Path>,
    remote: &str,
    name: &str,
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let valid_remote = validate_remote_name(remote)?;
    let tag_name = validate_tag_name(name)?;
    let refspec = format!("refs/tags/{tag_name}");

    let output = run_git_remote_timeout(
        &root,
        &[],
        &["push", "--", valid_remote, refspec.as_str()],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_REMOTE_OP_TIMEOUT,
        "git push tag",
    )?;
    Ok(build_action_result(
        &output,
        format!("已推送标签 {tag_name} 到 {valid_remote} / Pushed tag {tag_name} to {valid_remote}"),
        "推送标签失败 / git push tag failed",
        false,
        None,
    ))
}

// ============================================================================
// Git Patch Series Export (`format-patch`) & Apply (`git am`)
// ============================================================================

enum ValidatedPatchRange {
    TwoDot(String),
    RootToHead,
}

fn validate_and_resolve_patch_range(
    root: &Path,
    range_spec: &str,
) -> CoreResult<ValidatedPatchRange> {
    let trimmed = range_spec.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "提交范围不能为空 / Patch range spec cannot be empty".to_string(),
        ));
    }
    if trimmed.len() > MAX_REF_NAME_BYTES {
        return Err(CoreError::InvalidInput(format!(
            "提交范围过长（最多 {MAX_REF_NAME_BYTES} 字节）/ Patch range spec too long"
        )));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(CoreError::InvalidInput(format!(
            "非法的提交范围 / Invalid patch range spec: {trimmed}"
        )));
    }

    // Safe `-N` shorthand (e.g. `-3` -> `HEAD~3..HEAD`, or `--root HEAD` when repo has <= N commits).
    if let Some(count_str) = trimmed.strip_prefix('-') {
        if count_str.is_empty() || !count_str.bytes().all(|b| b.is_ascii_digit()) {
            return Err(CoreError::InvalidInput(format!(
                "非法的补丁范围（仅允许 -N 或 A..B 格式）/ Invalid patch range spec: {trimmed}"
            )));
        }
        let n = count_str.parse::<usize>().map_err(|_| {
            CoreError::InvalidInput(format!("非法的提交数量 / Invalid commit count: {trimmed}"))
        })?;
        if n == 0 || n > MAX_FORMAT_PATCH_COUNT {
            return Err(CoreError::InvalidInput(format!(
                "导出补丁数量必须在 1 到 {MAX_FORMAT_PATCH_COUNT} 之间 / Patch count must be between 1 and {MAX_FORMAT_PATCH_COUNT}"
            )));
        }
        if !has_head_commit(root)? {
            return Err(CoreError::InvalidInput(
                "当前仓库尚无提交记录 / Repository has no commits".to_string(),
            ));
        }
        let base_ref = format!("HEAD~{n}");
        if resolve_verified_commit_sha(root, &base_ref).is_ok() {
            return Ok(ValidatedPatchRange::TwoDot(format!("{base_ref}..HEAD")));
        }
        return Ok(ValidatedPatchRange::RootToHead);
    }

    // Explicit `A..B` commit range (strictly rejecting `A...B` or multi-range).
    if let Some((raw_left, raw_right)) = trimmed.split_once("..") {
        if raw_left.is_empty() || raw_right.starts_with('.') || raw_right.contains("..") {
            return Err(CoreError::InvalidInput(format!(
                "非法的提交范围（请使用 A..B 格式）/ Invalid commit range: {trimmed}"
            )));
        }
        let left_sha = resolve_verified_commit_sha(root, raw_left)?;
        let right_ref = if raw_right.is_empty() {
            "HEAD"
        } else {
            raw_right
        };
        let right_sha = resolve_verified_commit_sha(root, right_ref)?;
        return Ok(ValidatedPatchRange::TwoDot(format!("{left_sha}..{right_sha}")));
    }

    // Single commit-ish `<since>` -> `<since>..HEAD`.
    let since_sha = resolve_verified_commit_sha(root, trimmed)?;
    let head_sha = resolve_verified_commit_sha(root, "HEAD")?;
    Ok(ValidatedPatchRange::TwoDot(format!("{since_sha}..{head_sha}")))
}

/// Exports a validated commit range (such as `HEAD~3..HEAD`, `<sha1>..<sha2>`, or `-3`) as a
/// numbered series of `.patch` files into `output_dir`, returning the generated file paths.
pub fn git_format_patch(
    repo_path: impl AsRef<Path>,
    range_spec: &str,
    output_dir: impl AsRef<Path>,
) -> CoreResult<Vec<String>> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let out_raw = output_dir.as_ref();
    validate_path(out_raw)?;
    let resolved_out = if out_raw.is_absolute() {
        out_raw.to_path_buf()
    } else {
        root.join(out_raw)
    };
    let validated_range = validate_and_resolve_patch_range(&root, range_spec)?;
    if resolved_out.exists() && !resolved_out.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "输出路径不是有效目录 / Output path is not a directory: {}",
            clean_display_path(&resolved_out)
        )));
    }
    std::fs::create_dir_all(&resolved_out)?;
    let canon_out = std::fs::canonicalize(&resolved_out).unwrap_or(resolved_out);
    let out_str = clean_display_path(&canon_out);
    let out_flag = format!("--output-directory={out_str}");

    let output = match validated_range {
        ValidatedPatchRange::TwoDot(ref range) => run_git_local_timeout(
            &root,
            NO_OPTIONAL_LOCKS,
            &["format-patch", out_flag.as_str(), range.as_str(), "--"],
            MAX_ACTION_OUTPUT_BYTES,
            GIT_LOCAL_OP_TIMEOUT,
            "git format-patch",
        )?,
        ValidatedPatchRange::RootToHead => run_git_local_timeout(
            &root,
            NO_OPTIONAL_LOCKS,
            &["format-patch", out_flag.as_str(), "--root", "HEAD", "--"],
            MAX_ACTION_OUTPUT_BYTES,
            GIT_LOCAL_OP_TIMEOUT,
            "git format-patch",
        )?,
    };

    if !output.status.success() {
        return Err(CoreError::Internal(format!(
            "导出补丁系列失败 / git format-patch failed: {}",
            stderr_text(&output)
        )));
    }

    let mut generated = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = PathBuf::from(trimmed);
        let abs = if path.is_absolute() {
            path
        } else {
            root.join(path)
        };
        let normalized = std::fs::canonicalize(&abs).unwrap_or(abs);
        generated.push(clean_display_path(&normalized));
    }
    Ok(generated)
}

/// Applies a mailbox `.patch` file onto the current branch via `git am -- <patch_path>`,
/// reporting `has_conflicts: true` cleanly if the patch cannot be applied without conflicts.
pub fn git_am_patch(
    repo_path: impl AsRef<Path>,
    patch_path: impl AsRef<Path>,
) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let raw_patch = patch_path.as_ref();
    validate_path(raw_patch)?;
    let candidate = if raw_patch.is_absolute() || raw_patch.is_file() {
        raw_patch.to_path_buf()
    } else {
        root.join(raw_patch)
    };
    if !candidate.exists() {
        return Err(CoreError::NotFound(format!(
            "补丁文件不存在 / Patch file not found: {}",
            clean_display_path(&candidate)
        )));
    }
    if !candidate.is_file() {
        return Err(CoreError::InvalidInput(format!(
            "补丁路径不是有效文件 / Patch path is not a file: {}",
            clean_display_path(&candidate)
        )));
    }
    let meta = std::fs::metadata(&candidate)?;
    if meta.len() > MAX_AM_PATCH_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "补丁文件超过 64 MiB 安全上限 / Patch file exceeds 64 MiB limit".to_string(),
        ));
    }
    let canon_patch = std::fs::canonicalize(&candidate).unwrap_or(candidate);
    let patch_str = clean_display_path(&canon_patch);

    let output = run_git_local_timeout(
        &root,
        &[],
        &["am", "--", patch_str.as_str()],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git am",
    )?;

    let conflicts = if output.status.success() {
        Vec::new()
    } else {
        list_conflict_files(&root)
    };
    let stdout_raw = String::from_utf8_lossy(&output.stdout);
    let stderr_raw = String::from_utf8_lossy(&output.stderr);
    let am_patch_failed = stdout_raw.contains("Patch failed at")
        || stderr_raw.contains("Patch failed at")
        || stderr_raw.contains("patch does not apply");
    let has_conflicts = !output.status.success()
        && (!conflicts.is_empty()
            || output_mentions_conflict(&stdout_raw, &stderr_raw)
            || am_patch_failed);
    let conflict_summary = if has_conflicts {
        Some(
            "应用补丁时产生冲突，请解决冲突或中止补丁应用 / Applying patch resulted in conflicts; resolve or abort"
                .to_string(),
        )
    } else {
        None
    };

    Ok(build_action_result(
        &output,
        "已成功应用补丁提交 / Applied patch cleanly".to_string(),
        "应用补丁失败 / git am failed",
        has_conflicts,
        conflict_summary,
    ))
}

/// Aborts an in-progress `git am` patch application (`git am --abort`) and restores the repository.
pub fn git_am_abort(repo_path: impl AsRef<Path>) -> CoreResult<GitActionResult> {
    let root = ensure_git_repo_root(repo_path.as_ref())?;
    let output = run_git_local_timeout(
        &root,
        &[],
        &["am", "--abort"],
        MAX_ACTION_OUTPUT_BYTES,
        GIT_LOCAL_OP_TIMEOUT,
        "git am --abort",
    )?;
    let remaining_conflicts = list_conflict_files(&root);
    Ok(build_action_result(
        &output,
        "已中止补丁应用并恢复工作区 / Aborted patch application and restored working tree"
            .to_string(),
        "中止补丁应用失败 / git am --abort failed",
        !remaining_conflicts.is_empty(),
        None,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_status_with_renames_untracked_and_conflicts() {
        let raw = b"M  staged.txt\0 M dirty.txt\0MM both.txt\0R  new name.txt\0old name.txt\0?? \xe4\xb8\xad\xe6\x96\x87.txt\0UU conflict.txt\0D  gone.txt\0";
        let entries = parse_status_porcelain_z(raw);
        assert_eq!(entries.len(), 7);

        assert!(entries[0].is_staged && !entries[0].has_unstaged);
        assert!(!entries[1].is_staged && entries[1].has_unstaged);
        assert!(entries[2].is_staged && entries[2].has_unstaged);

        assert_eq!(entries[3].path, "new name.txt");
        assert_eq!(entries[3].old_path.as_deref(), Some("old name.txt"));
        assert_eq!(entries[3].index_status, "R");

        assert_eq!(entries[4].path, "中文.txt");
        assert!(entries[4].is_untracked && !entries[4].is_staged && !entries[4].has_unstaged);

        assert!(entries[5].is_conflicted && !entries[5].is_staged && !entries[5].has_unstaged);
        assert_eq!(entries[6].index_status, "D");
        assert!(entries[6].is_staged);

        let json = serde_json::to_string(&entries[3]).expect("serialize GitStatusEntry");
        assert!(json.contains("\"oldPath\":\"old name.txt\""));
        assert!(json.contains("\"indexStatus\":\"R\""));
        assert!(json.contains("\"worktreeStatus\""));
        assert!(json.contains("\"isStaged\":true"));
        assert!(json.contains("\"hasUnstaged\":false"));
        assert!(json.contains("\"isUntracked\":false"));
        assert!(json.contains("\"isConflicted\":false"));
    }

    #[test]
    fn hash_prefix_detection_and_date_merge() {
        assert!(looks_like_hash_prefix("abcd"));
        assert!(looks_like_hash_prefix(
            "0123456789abcdef0123456789abcdef01234567"
        ));
        assert!(!looks_like_hash_prefix("abc"));
        assert!(!looks_like_hash_prefix("fix bug"));

        let mk = |hash: &str, date: &str| GitCommitInfo {
            hash: hash.to_string(),
            short_hash: hash.to_string(),
            author: String::new(),
            date: date.to_string(),
            subject: String::new(),
            parents: Vec::new(),
            refs: Vec::new(),
        };
        let merged = merge_by_date(
            vec![mk("a", "2026-12-03 10:00"), mk("c", "2026-12-01 10:00")],
            vec![mk("b", "2026-12-02 10:00")],
        );
        let order: Vec<&str> = merged.iter().map(|c| c.hash.as_str()).collect();
        assert_eq!(order, vec!["a", "b", "c"]);
    }

    #[test]
    fn scrubs_embedded_url_credentials_and_auth_headers() {
        assert_eq!(
            scrub_git_credentials("fatal: Authentication failed for 'https://alice:s3cr3t@example.com/org/repo.git/'"),
            "fatal: Authentication failed for 'https://***@example.com/org/repo.git/'"
        );
        assert_eq!(
            scrub_git_credentials("From https://ghp_secretToken123@example.com/org/repo.git"),
            "From https://***@example.com/org/repo.git"
        );
        assert_eq!(
            scrub_git_credentials("pushing http://user:p@ss@host:8080/a/b done"),
            "pushing http://***@host:8080/a/b done"
        );
        assert_eq!(
            scrub_git_credentials("ssh://bob:hunter2@git.example.com/team/app.git"),
            "ssh://***@git.example.com/team/app.git"
        );
        // Preserves public URLs, standard ssh user without password, and email addresses.
        assert_eq!(
            scrub_git_credentials("From https://example.com/repo.git\nAuthor: tester@cleardiff.local"),
            "From https://example.com/repo.git\nAuthor: tester@cleardiff.local"
        );
        assert_eq!(
            scrub_git_credentials("ssh://git@git.example.com/team/app.git"),
            "ssh://git@git.example.com/team/app.git"
        );
        assert_eq!(
            scrub_git_credentials("  Authorization: Bearer secret-jwt-token\nOK"),
            "  Authorization: ***\nOK"
        );
    }

    #[test]
    fn validates_branch_remote_and_ref_names_strictly() {
        for ok_branch in ["main", "feature/v1.10", "release/2026-12", "hotfix_1"] {
            assert!(validate_branch_name(ok_branch).is_ok(), "{ok_branch}");
        }
        for bad_branch in [
            "",
            "-b",
            "--force",
            "HEAD",
            "@",
            REF_WORKING_TREE,
            REF_INDEX,
            "a..b",
            "feat//bar",
            "/leading",
            "trailing/",
            ".hidden",
            "feat/.hidden",
            "feat.lock",
            "bad branch",
            "bad\nbranch",
            "feat:ref",
            "feat~1",
        ] {
            assert!(
                validate_branch_name(bad_branch).is_err(),
                "expected branch rejection for {bad_branch:?}"
            );
        }

        for ok_remote in ["origin", "upstream", "backup-1", "team/origin"] {
            assert!(validate_remote_name(ok_remote).is_ok(), "{ok_remote}");
        }
        for bad_remote in [
            "",
            "-u",
            "--upload-pack=evil",
            REF_WORKING_TREE,
            REF_INDEX,
            "https://user:pass@example.com/repo.git",
            "git@example.com:org/repo.git",
            "remote..evil",
            "bad remote",
        ] {
            assert!(
                validate_remote_name(bad_remote).is_err(),
                "expected remote rejection for {bad_remote:?}"
            );
        }
    }

    #[test]
    fn pr_diff_fetch_enforces_size_cap_and_counts_files_over_mock_http() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let sample_diff = concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1 +1 @@\n",
            "-old\n",
            "+new\n",
            "diff --git a/src/b.rs b/src/b.rs\n",
            "--- a/src/b.rs\n",
            "+++ b/src/b.rs\n",
            "@@ -1 +1 @@\n",
            "-x\n",
            "+y\n",
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let sample_owned = sample_diff.to_string();

        std::thread::spawn(move || {
            for stream in listener.incoming().take(2).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                }
                let mut sock = stream;
                if first.contains("/huge.diff") {
                    let oversized = vec![b'a'; (MAX_PR_DIFF_BYTES as usize) + 64];
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        oversized.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes());
                    let _ = sock.write_all(&oversized);
                } else {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        sample_owned.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes());
                    let _ = sock.write_all(sample_owned.as_bytes());
                }
            }
        });

        let target = PrDiffUrlTarget {
            provider: "github".into(),
            host: "127.0.0.1".into(),
            repository: "example-org/example-repo".into(),
            number: 7,
            canonical_url: "https://github.com/example-org/example-repo/pull/7".into(),
            diff_url: format!("http://{addr}/pr.diff"),
        };
        let agent = ureq::AgentBuilder::new().redirects(0).build();

        let ok = fetch_bounded_diff_with_agent(
            &agent,
            target.clone(),
            &format!("http://{addr}/pr.diff"),
            Some("test-token"),
            false,
        )
        .expect("fetch mock diff");
        assert_eq!(ok.file_count, 2);
        assert_eq!(ok.byte_len, sample_diff.len());
        assert!(ok.diff_text.contains("+new"));

        // >16 MiB payload must return FileTooLarge
        let too_big = fetch_bounded_diff_with_agent(
            &agent,
            target,
            &format!("http://{addr}/huge.diff"),
            None,
            false,
        );
        assert!(matches!(too_big, Err(CoreError::FileTooLarge(_))));
    }

    #[test]
    fn parses_bisect_culprit_and_log_across_git_versions() {
        let sha_bad = "bb50a680a98104e268e6c100734bef2cdc416073";
        let sha_good = "7dcccc40842c35f696c9f2d106f6922a27b2b186";
        let sha_culprit = "ac676a2a18f1420894a6441efb0268ee72e08553";

        // Unquoted (older Git) and single-quoted (newer Git) culprit lines
        assert_eq!(
            parse_bisect_culprit_from_output(&format!(
                "{sha_culprit} is the first bad commit\ncommit {sha_culprit}\n"
            ))
            .as_deref(),
            Some(sha_culprit)
        );
        assert_eq!(
            parse_bisect_culprit_from_output(&format!(
                "{sha_culprit} is the first 'bad' commit\ncommit {sha_culprit}\n"
            ))
            .as_deref(),
            Some(sha_culprit)
        );
        assert_eq!(
            parse_bisect_culprit_from_output(
                "Bisecting: 2 revisions left to test after this (roughly 1 step)\n"
            ),
            None
        );

        let log_quoted = format!(
            "# bad: [{sha_bad}] c5\n\
             # good: [{sha_good}] c1\n\
             git bisect start 'HEAD' 'HEAD~4'\n\
             # first 'bad' commit: [{sha_culprit}] c3\n"
        );
        let parsed = parse_bisect_log(&log_quoted);
        assert_eq!(parsed.bad_ref.as_deref(), Some(sha_bad));
        assert_eq!(parsed.good_refs, vec![sha_good.to_string()]);
        assert_eq!(parsed.culprit_hash.as_deref(), Some(sha_culprit));

        let log_unquoted = format!("# first bad commit: [{sha_culprit}] c3\n");
        assert_eq!(
            parse_bisect_log(&log_unquoted).culprit_hash.as_deref(),
            Some(sha_culprit)
        );

        assert_eq!(estimate_bisect_steps(0), 0);
        assert_eq!(estimate_bisect_steps(1), 0);
        assert_eq!(estimate_bisect_steps(2), 1);
        assert_eq!(estimate_bisect_steps(3), 2);
        assert_eq!(estimate_bisect_steps(4), 2);
        assert_eq!(estimate_bisect_steps(5), 3);
        assert_eq!(estimate_bisect_steps(8), 3);
        assert_eq!(estimate_bisect_steps(9), 4);
    }

    #[test]
    fn validates_tag_names_and_parses_tag_list_records() {
        for ok in ["v1.0.0", "v1.13.0-rc.1", "release/2027-01", "build_42"] {
            assert!(validate_tag_name(ok).is_ok(), "expected ok for {ok}");
        }
        for bad in [
            "",
            "-a",
            "--delete",
            "HEAD",
            "@",
            REF_WORKING_TREE,
            REF_INDEX,
            "v1..v2",
            "bad tag",
            "bad\ntag",
            ".hidden",
            "release/.hidden",
            "v1.lock",
            "v1:bad",
            "v1~1",
            "v1^1",
            "a//b",
            "/lead",
            "trail/",
        ] {
            assert!(
                validate_tag_name(bad).is_err(),
                "expected tag rejection for {bad:?}"
            );
        }

        let raw = b"v1.0.0\x1ftag\x1f1111111111111111111111111111111111111111\x1f2222222222222222222222222222222222222222\x1f2027-01-02 10:00:00 +0800\x1fRelease v1.0.0\0\nv0.1.0\x1fcommit\x1f3333333333333333333333333333333333333333\x1f\x1f2027-01-01 09:00:00 +0800\x1fInitial commit\0\n";
        let tags = parse_git_tags_z(raw);
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].name, "v1.0.0");
        assert_eq!(tags[0].hash, "2222222222222222222222222222222222222222");
        assert!(tags[0].is_annotated);
        assert_eq!(tags[0].message, "Release v1.0.0");

        assert_eq!(tags[1].name, "v0.1.0");
        assert_eq!(tags[1].hash, "3333333333333333333333333333333333333333");
        assert!(!tags[1].is_annotated);
        assert_eq!(tags[1].message, "Initial commit");

        let tag_json = serde_json::to_string(&tags[0]).expect("serialize GitTagInfo");
        assert!(tag_json.contains("\"isAnnotated\":true"));
        assert!(tag_json.contains("\"name\":\"v1.0.0\""));
    }
}
