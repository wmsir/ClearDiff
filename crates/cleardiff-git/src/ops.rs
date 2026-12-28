//! Higher-level Git operations used by the Git workbench:
//! three-dot (merge-base) branch compare, commit search, porcelain status,
//! and single-file stage / unstage.

use std::collections::HashSet;
use std::path::Path;
use std::process::Output;

use cleardiff_core::{CoreError, CoreResult};

use crate::diff::compare_git_refs;
use crate::repo::{
    collect_git_log, ensure_git_repo_root, run_git_env, run_git_optional, run_git_raw,
    run_git_with_stdin_owned, validate_git_ref, validate_rel_path,
};
use crate::{
    GitCommitInfo, GitCommitResult, GitCompareResult, GitStatusEntry, GIT_EMPTY_TREE_SHA,
    REF_INDEX, REF_WORKING_TREE,
};

/// Treat every user-supplied path literally (no `:(glob)` magic, no `*` expansion).
const LITERAL_PATHSPECS: &[(&str, &str)] = &[("GIT_LITERAL_PATHSPECS", "1")];
/// Read-only status must not take the index lock (avoids racing an IDE / user git process).
const NO_OPTIONAL_LOCKS: &[(&str, &str)] = &[("GIT_OPTIONAL_LOCKS", "0")];
/// Longest accepted commit search query (characters).
const MAX_SEARCH_QUERY_CHARS: usize = 256;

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
        };
        let merged = merge_by_date(
            vec![mk("a", "2026-12-03 10:00"), mk("c", "2026-12-01 10:00")],
            vec![mk("b", "2026-12-02 10:00")],
        );
        let order: Vec<&str> = merged.iter().map(|c| c.hash.as_str()).collect();
        assert_eq!(order, vec!["a", "b", "c"]);
    }
}
