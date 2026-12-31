//! Higher-level Git operations used by the Git workbench:
//! three-dot (merge-base) branch compare, commit search, porcelain status,
//! and single-file stage / unstage.

use std::collections::HashSet;
use std::path::Path;
use std::process::Output;
use std::time::Duration;

use cleardiff_core::{CoreError, CoreResult};

use crate::diff::compare_git_refs;
use crate::repo::{
    collect_git_log, ensure_git_repo_root, resolve_confined_worktree_path, run_git_env,
    run_git_local_timeout, run_git_optional, run_git_raw, run_git_remote_timeout,
    run_git_with_stdin_owned, scrub_git_credentials, validate_git_ref, validate_rel_path,
};
use crate::{
    GitActionResult, GitCommitInfo, GitCommitResult, GitCompareResult, GitStatusEntry,
    GIT_EMPTY_TREE_SHA, REF_INDEX, REF_WORKING_TREE,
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
}
