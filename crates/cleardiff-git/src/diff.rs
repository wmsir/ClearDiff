use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::path::Path;

use cleardiff_core::encoding::MAX_TEXT_FILE_BYTES;
use cleardiff_core::{
    clean_display_path, decode_bytes, detect_language_from_path, is_probably_binary, CoreError,
    CoreResult, TextFileDocument,
};
use cleardiff_diff::export_unified_patch;

use crate::repo::{
    collect_git_log, ensure_git_repo_root, run_git_raw, run_git_with_stdin, validate_git_ref,
    validate_rel_path,
};
use crate::{
    format_git_virtual_path, GitBlameLine, GitChangedFile, GitCommitInfo, GitCompareResult,
    GitCompareStats, GitConflictStages, GitFileStatus, GIT_EMPTY_TREE_SHA, REF_INDEX,
    REF_WORKING_TREE,
};

enum DiffSpec {
    Identical,
    GitArgs(Vec<String>),
}

fn build_diff_spec(left_ref: &str, right_ref: &str) -> DiffSpec {
    if left_ref == right_ref {
        return DiffSpec::Identical;
    }
    let mut args = match (left_ref, right_ref) {
        (REF_WORKING_TREE, REF_INDEX) => vec!["-R".to_string()],
        (REF_INDEX, REF_WORKING_TREE) => Vec::new(),
        (REF_WORKING_TREE, right) => vec!["-R".to_string(), right.to_string()],
        (left, REF_WORKING_TREE) => vec![left.to_string()],
        (REF_INDEX, right) => vec!["--cached".to_string(), "-R".to_string(), right.to_string()],
        (left, REF_INDEX) => vec!["--cached".to_string(), left.to_string()],
        (left, right) => vec![left.to_string(), right.to_string()],
    };
    args.push("--".to_string());
    DiffSpec::GitArgs(args)
}

fn is_virtual_ref(git_ref: &str) -> bool {
    git_ref == REF_WORKING_TREE || git_ref == REF_INDEX
}

fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.split('\n').count()
    }
}

struct NameStatusEntry {
    status: GitFileStatus,
    path: String,
    old_path: Option<String>,
}

struct NumStatInfo {
    additions: usize,
    deletions: usize,
    is_binary: bool,
}

fn parse_name_status_z(raw: &[u8]) -> Vec<NameStatusEntry> {
    let tokens: Vec<String> = raw
        .split(|&b| b == 0)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    let mut entries = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let code = tokens[i].as_str();
        if code.is_empty() {
            i += 1;
            continue;
        }
        if code.starts_with('R') || code.starts_with('C') {
            if i + 2 < tokens.len() {
                let old_path = tokens[i + 1].clone();
                let new_path = tokens[i + 2].clone();
                let status = if code.starts_with('R') {
                    GitFileStatus::Renamed
                } else {
                    GitFileStatus::Added
                };
                entries.push(NameStatusEntry {
                    status,
                    path: new_path,
                    old_path: Some(old_path),
                });
            }
            i += 3;
        } else {
            if i + 1 < tokens.len() {
                let path = tokens[i + 1].clone();
                let status = match code.as_bytes().first().copied() {
                    Some(b'A') => GitFileStatus::Added,
                    Some(b'D') => GitFileStatus::Deleted,
                    Some(b'T') => GitFileStatus::TypeChanged,
                    _ => GitFileStatus::Modified,
                };
                entries.push(NameStatusEntry {
                    status,
                    path,
                    old_path: None,
                });
            }
            i += 2;
        }
    }
    entries
}

fn parse_numstat_z(raw: &[u8]) -> HashMap<String, NumStatInfo> {
    let tokens: Vec<String> = raw
        .split(|&b| b == 0)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    let mut map = HashMap::new();
    let mut i = 0;
    while i < tokens.len() {
        let entry = tokens[i].as_str();
        if entry.is_empty() {
            i += 1;
            continue;
        }
        let mut parts = entry.splitn(3, '\t');
        let add_s = parts.next().unwrap_or("");
        let del_s = parts.next().unwrap_or("");
        let path_part = parts.next().unwrap_or("");
        let is_binary = add_s == "-" || del_s == "-";
        let additions = if is_binary {
            0
        } else {
            add_s.parse::<usize>().unwrap_or(0)
        };
        let deletions = if is_binary {
            0
        } else {
            del_s.parse::<usize>().unwrap_or(0)
        };
        if path_part.is_empty() {
            if i + 2 < tokens.len() {
                let new_path = tokens[i + 2].clone();
                map.insert(
                    new_path,
                    NumStatInfo {
                        additions,
                        deletions,
                        is_binary,
                    },
                );
            }
            i += 3;
        } else {
            map.insert(
                path_part.to_string(),
                NumStatInfo {
                    additions,
                    deletions,
                    is_binary,
                },
            );
            i += 1;
        }
    }
    map
}

fn list_untracked_files(repo_root: &Path) -> Vec<String> {
    let Ok(output) = run_git_raw(
        Some(repo_root),
        &["ls-files", "--others", "--exclude-standard", "-z"],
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

fn inspect_working_tree_file_lines(repo_root: &Path, rel_path: &str) -> (usize, bool) {
    let full = repo_root.join(rel_path);
    let Ok(meta) = std::fs::metadata(&full) else {
        return (0, false);
    };
    if !meta.is_file() || meta.len() > MAX_TEXT_FILE_BYTES {
        return (0, true);
    }
    let Ok(raw) = std::fs::read(&full) else {
        return (0, false);
    };
    if is_probably_binary(&raw) {
        return (0, true);
    }
    let (decoded, _, _, _) = decode_bytes(&raw, None);
    (decoded.lines().count(), false)
}

fn run_git_diff_command(
    repo_root: &Path,
    mode_flags: &[&str],
    tail_args: &[String],
) -> CoreResult<Vec<u8>> {
    let mut args: Vec<&str> = Vec::with_capacity(4 + mode_flags.len() + tail_args.len());
    args.push("diff");
    args.push("--no-ext-diff");
    args.push("-M");
    args.extend_from_slice(mode_flags);
    for a in tail_args {
        args.push(a.as_str());
    }
    let output = run_git_raw(Some(repo_root), &args)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(CoreError::InvalidInput(format!(
            "Git 差异计算失败 / git diff failed: {stderr}"
        )));
    }
    Ok(output.stdout)
}

/// Compares any two Git refs (branches, tags, commit SHAs, `INDEX`, or `WORKING_TREE`),
/// returning changed file entries with line stats, commits between refs, and summary counts.
pub fn compare_git_refs(
    repo_root: &Path,
    left_ref: &str,
    right_ref: &str,
) -> CoreResult<GitCompareResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let left = validate_git_ref(left_ref)?;
    let right = validate_git_ref(right_ref)?;
    let display_root = clean_display_path(&root);

    let mut files = Vec::new();
    let mut seen_paths = HashSet::new();

    if let DiffSpec::GitArgs(tail_args) = build_diff_spec(left, right) {
        let ns_bytes = run_git_diff_command(&root, &["--name-status", "-z"], &tail_args)?;
        let num_bytes = run_git_diff_command(&root, &["--numstat", "-z"], &tail_args)?;

        let status_entries = parse_name_status_z(&ns_bytes);
        let numstats = parse_numstat_z(&num_bytes);

        for entry in status_entries {
            let stat = numstats.get(&entry.path);
            seen_paths.insert(entry.path.clone());
            files.push(GitChangedFile {
                path: entry.path,
                old_path: entry.old_path,
                status: entry.status,
                additions: stat.map_or(0, |s| s.additions),
                deletions: stat.map_or(0, |s| s.deletions),
                is_binary: stat.is_some_and(|s| s.is_binary),
            });
        }

        // Include untracked working-tree files when comparing against WORKING_TREE.
        let left_is_wt = left == REF_WORKING_TREE;
        let right_is_wt = right == REF_WORKING_TREE;
        if left_is_wt != right_is_wt {
            for rel in list_untracked_files(&root) {
                if seen_paths.contains(&rel) {
                    continue;
                }
                let (lines, is_binary) = inspect_working_tree_file_lines(&root, &rel);
                if right_is_wt {
                    files.push(GitChangedFile {
                        path: rel,
                        old_path: None,
                        status: GitFileStatus::Added,
                        additions: lines,
                        deletions: 0,
                        is_binary,
                    });
                } else {
                    files.push(GitChangedFile {
                        path: rel,
                        old_path: None,
                        status: GitFileStatus::Deleted,
                        additions: 0,
                        deletions: lines,
                        is_binary,
                    });
                }
            }
        }
    }

    files.sort_by_key(|f| f.path.to_lowercase());

    let mut stats = GitCompareStats {
        total_files: files.len(),
        ..GitCompareStats::default()
    };
    for f in &files {
        match f.status {
            GitFileStatus::Added => stats.added += 1,
            GitFileStatus::Modified => stats.modified += 1,
            GitFileStatus::Deleted => stats.deleted += 1,
            GitFileStatus::Renamed => stats.renamed += 1,
            GitFileStatus::TypeChanged => stats.type_changed += 1,
        }
        stats.total_additions += f.additions;
        stats.total_deletions += f.deletions;
    }

    let commits = if left != right
        && !is_virtual_ref(left)
        && !is_virtual_ref(right)
        && left != GIT_EMPTY_TREE_SHA
        && right != GIT_EMPTY_TREE_SHA
    {
        let forward_range = format!("{left}..{right}");
        let forward = collect_git_log(&root, &["-n", "100", forward_range.as_str(), "--"]);
        if forward.is_empty() {
            let reverse_range = format!("{right}..{left}");
            collect_git_log(&root, &["-n", "100", reverse_range.as_str(), "--"])
        } else {
            forward
        }
    } else {
        Vec::new()
    };

    Ok(GitCompareResult {
        repo_root: display_root,
        left_ref: left.to_string(),
        right_ref: right.to_string(),
        files,
        commits,
        stats,
        merge_base: None,
        requested_left_ref: None,
    })
}

/// Compares a single commit against its first parent (`<commit_hash>^` vs `<commit_hash>`).
/// Handles root commits (commits with no parent) by comparing against Git's empty tree SHA
/// (`4b825dc642cb6eb9a060e54bf8d69288fbee4904`).
pub fn compare_git_commit(repo_root: &Path, commit_hash: &str) -> CoreResult<GitCompareResult> {
    let root = ensure_git_repo_root(repo_root)?;
    let commit_ref = validate_git_ref(commit_hash)?;
    if is_virtual_ref(commit_ref) {
        return Err(CoreError::InvalidInput(format!(
            "单提交对比不能使用虚拟引用 / Commit compare requires a commit ref, not {commit_ref}"
        )));
    }

    let verify_spec = format!("{commit_ref}^{{commit}}");
    let verify = run_git_raw(
        Some(&root),
        &["rev-parse", "--verify", "--quiet", verify_spec.as_str()],
    )?;
    if !verify.status.success() {
        return Err(CoreError::NotFound(format!(
            "无效的 Git 提交 / Invalid Git commit: {commit_ref}"
        )));
    }

    let parent_spec = format!("{commit_ref}^");
    let has_parent = run_git_raw(
        Some(&root),
        &["rev-parse", "--verify", "--quiet", parent_spec.as_str()],
    )?
    .status
    .success();

    let left_ref = if has_parent {
        parent_spec
    } else {
        GIT_EMPTY_TREE_SHA.to_string()
    };

    let mut result = compare_git_refs(&root, &left_ref, commit_ref)?;
    if result.commits.is_empty() {
        result.commits = collect_git_log(&root, &["-n", "1", commit_ref, "--"]);
    }
    Ok(result)
}

/// Returns per-file Git commit history following renames (`git log --follow -n <N> -- <rel_path>`).
pub fn get_git_file_history(
    repo_root: &Path,
    rel_path: &str,
    max_count: usize,
) -> CoreResult<Vec<GitCommitInfo>> {
    let root = ensure_git_repo_root(repo_root)?;
    let norm_rel = validate_rel_path(rel_path)?;
    if max_count == 0 {
        return Ok(Vec::new());
    }
    let limit = max_count.min(1000).to_string();
    Ok(collect_git_log(
        &root,
        &["--follow", "-n", limit.as_str(), "--", norm_rel.as_str()],
    ))
}

fn parse_tz_offset_secs(tz: &str) -> Option<i32> {
    let trimmed = tz.trim();
    if trimmed.len() != 5 {
        return None;
    }
    let sign = match trimmed.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let hours: i32 = trimmed[1..3].parse().ok()?;
    let mins: i32 = trimmed[3..5].parse().ok()?;
    if hours > 23 || mins > 59 {
        return None;
    }
    Some(sign * (hours * 3600 + mins * 60))
}

fn format_blame_timestamp(unix_secs: Option<i64>, tz: Option<&str>) -> String {
    let Some(secs) = unix_secs else {
        return String::new();
    };
    let Some(utc) = chrono::DateTime::from_timestamp(secs, 0) else {
        return String::new();
    };
    if let Some(offset_secs) = tz.and_then(parse_tz_offset_secs) {
        if let Some(offset) = chrono::FixedOffset::east_opt(offset_secs) {
            return utc
                .with_timezone(&offset)
                .format("%Y-%m-%d %H:%M")
                .to_string();
        }
    }
    utc.with_timezone(&chrono::Local)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

struct PendingBlame {
    line_no: usize,
    hash: String,
    short_hash: String,
    author: String,
    author_time: Option<i64>,
    author_tz: Option<String>,
    summary: String,
}

fn parse_blame_line_porcelain(raw: &[u8]) -> Vec<GitBlameLine> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = Vec::new();
    let mut current: Option<PendingBlame> = None;

    for raw_line in text.split('\n') {
        if raw_line.starts_with('\t') {
            if let Some(pending) = current.take() {
                let date = format_blame_timestamp(
                    pending.author_time,
                    pending.author_tz.as_deref(),
                );
                lines.push(GitBlameLine {
                    line_no: pending.line_no,
                    hash: pending.hash,
                    short_hash: pending.short_hash,
                    author: pending.author,
                    date,
                    summary: pending.summary,
                });
            }
            continue;
        }

        let line = raw_line.trim_end_matches('\r');
        if let Some(pending) = current.as_mut() {
            if let Some(val) = line.strip_prefix("author ") {
                pending.author = val.to_string();
            } else if let Some(val) = line.strip_prefix("author-time ") {
                pending.author_time = val.trim().parse::<i64>().ok();
            } else if let Some(val) = line.strip_prefix("author-tz ") {
                pending.author_tz = Some(val.trim().to_string());
            } else if let Some(val) = line.strip_prefix("summary ") {
                pending.summary = val.to_string();
            }
        } else if !line.is_empty() {
            let mut parts = line.split_whitespace();
            let Some(hash) = parts.next() else {
                continue;
            };
            let Some(_orig_line) = parts.next() else {
                continue;
            };
            let Some(final_line_str) = parts.next() else {
                continue;
            };
            if hash.len() < 7 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
                continue;
            }
            let Ok(line_no) = final_line_str.parse::<usize>() else {
                continue;
            };
            let short_hash = hash[..7].to_string();
            current = Some(PendingBlame {
                line_no,
                hash: hash.to_string(),
                short_hash,
                author: String::new(),
                author_time: None,
                author_tz: None,
                summary: String::new(),
            });
        }
    }

    lines
}

/// Runs `git blame --line-porcelain` on a file at `git_ref` (`WORKING_TREE`, `INDEX`, or any
/// branch/tag/commit ref). Returns an empty Vec cleanly if the file is untracked or absent in
/// that revision.
pub fn get_git_file_blame(
    repo_root: &Path,
    git_ref: &str,
    rel_path: &str,
) -> CoreResult<Vec<GitBlameLine>> {
    let root = ensure_git_repo_root(repo_root)?;
    let valid_ref = validate_git_ref(git_ref)?;
    let norm_rel = validate_rel_path(rel_path)?;

    if valid_ref == GIT_EMPTY_TREE_SHA {
        return Ok(Vec::new());
    }

    let output = if valid_ref == REF_WORKING_TREE {
        let mut disk_path = root.clone();
        for seg in norm_rel.split('/') {
            disk_path.push(seg);
        }
        if !disk_path.is_file() {
            return Ok(Vec::new());
        }
        run_git_raw(
            Some(&root),
            &["blame", "--line-porcelain", "--", norm_rel.as_str()],
        )?
    } else if valid_ref == REF_INDEX {
        let index_spec = format!(":{norm_rel}");
        let staged = run_git_raw(Some(&root), &["show", index_spec.as_str()])?;
        if !staged.status.success() {
            return Ok(Vec::new());
        }
        run_git_with_stdin(
            Some(&root),
            &[
                "blame",
                "--line-porcelain",
                "--contents",
                "-",
                "HEAD",
                "--",
                norm_rel.as_str(),
            ],
            &staged.stdout,
        )?
    } else {
        run_git_raw(
            Some(&root),
            &[
                "blame",
                "--line-porcelain",
                valid_ref,
                "--",
                norm_rel.as_str(),
            ],
        )?
    };

    if !output.status.success() {
        return Ok(Vec::new());
    }

    Ok(parse_blame_line_porcelain(&output.stdout))
}

fn check_git_blob_size_limit(root: &Path, spec: &str, label: &str) -> CoreResult<()> {
    let size_out = run_git_raw(Some(root), &["cat-file", "-s", spec])?;
    if size_out.status.success() {
        if let Ok(bytes) = String::from_utf8_lossy(&size_out.stdout)
            .trim()
            .parse::<u64>()
        {
            if bytes > MAX_TEXT_FILE_BYTES {
                return Err(CoreError::FileTooLarge(format!(
                    "{label} 超过文本对比上限 64MB / Exceeds 64MB text compare limit"
                )));
            }
        }
    }
    Ok(())
}

fn read_conflict_stage_content(root: &Path, stage: u8, norm_rel: &str) -> CoreResult<String> {
    let spec = format!(":{stage}:{norm_rel}");
    check_git_blob_size_limit(root, &spec, &format!("{norm_rel} (stage {stage})"))?;
    let output = run_git_raw(Some(root), &["show", spec.as_str()])?;
    if !output.status.success() {
        return Ok(String::new());
    }
    if output.stdout.len() as u64 > MAX_TEXT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{norm_rel} (stage {stage}) 超过文本对比上限 64MB / Exceeds 64MB text compare limit"
        )));
    }
    let (content, _, _, _) = decode_bytes(&output.stdout, None);
    Ok(content)
}

/// Reads the three Git merge conflict index stages (`:1:` base, `:2:` ours/left, `:3:` theirs/right)
/// for an unmerged file, cleanly defaulting missing stages (e.g. add/add or modify/delete conflicts)
/// to empty strings, along with the full working-tree file path on disk.
pub fn read_git_conflict_stages(
    repo_root: &Path,
    rel_path: &str,
) -> CoreResult<GitConflictStages> {
    let root = ensure_git_repo_root(repo_root)?;
    let norm_rel = validate_rel_path(rel_path)?;

    let mut disk_path = root.clone();
    for seg in norm_rel.split('/') {
        disk_path.push(seg);
    }
    let working_path = clean_display_path(&disk_path);

    let base_content = read_conflict_stage_content(&root, 1, &norm_rel)?;
    let ours_content = read_conflict_stage_content(&root, 2, &norm_rel)?;
    let theirs_content = read_conflict_stage_content(&root, 3, &norm_rel)?;

    Ok(GitConflictStages {
        rel_path: norm_rel,
        working_path,
        base_content,
        ours_content,
        theirs_content,
    })
}

fn empty_text_document(display_path: String, rel_path: &str, read_only: bool) -> TextFileDocument {
    let file_name = rel_path.rsplit('/').next().unwrap_or(rel_path).to_string();
    TextFileDocument {
        language: detect_language_from_path(rel_path),
        path: display_path,
        file_name,
        content: String::new(),
        encoding: "UTF-8".to_string(),
        has_bom: false,
        line_ending: "LF".to_string(),
        byte_size: 0,
        line_count: 0,
        is_binary: false,
        read_only,
        modified_ms: None,
    }
}

fn build_text_document(
    display_path: String,
    rel_path: &str,
    raw: &[u8],
    read_only: bool,
    modified_ms: Option<i64>,
) -> CoreResult<TextFileDocument> {
    if raw.len() as u64 > MAX_TEXT_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{rel_path} 超过文本对比上限 64MB / Exceeds 64MB text compare limit"
        )));
    }
    let is_binary = is_probably_binary(raw);
    let (content, encoding, has_bom, line_ending) = decode_bytes(raw, None);
    let line_count = count_lines(&content);
    let file_name = rel_path.rsplit('/').next().unwrap_or(rel_path).to_string();
    Ok(TextFileDocument {
        language: detect_language_from_path(rel_path),
        path: display_path,
        file_name,
        content,
        encoding,
        has_bom,
        line_ending: line_ending.as_str().to_string(),
        byte_size: raw.len() as u64,
        line_count,
        is_binary,
        read_only,
        modified_ms,
    })
}

/// Reads a single file from `WORKING_TREE`, `INDEX`, or any commit/branch/tag ref and decodes it
/// into a `TextFileDocument`. Returns an empty document gracefully if the file does not exist
/// in the specified side (e.g. Added or Deleted files).
pub fn read_git_file_content(
    repo_root: &Path,
    git_ref: &str,
    rel_path: &str,
) -> CoreResult<TextFileDocument> {
    let root = ensure_git_repo_root(repo_root)?;
    let valid_ref = validate_git_ref(git_ref)?;
    let norm_rel = validate_rel_path(rel_path)?;

    if valid_ref == REF_WORKING_TREE {
        let disk_path = root.join(&norm_rel);
        let display_path = clean_display_path(&disk_path);
        if !disk_path.is_file() {
            return Ok(empty_text_document(display_path, &norm_rel, false));
        }
        let meta = std::fs::metadata(&disk_path)?;
        if meta.len() > MAX_TEXT_FILE_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "{norm_rel} 超过文本对比上限 64MB / Exceeds 64MB text compare limit"
            )));
        }
        let raw = std::fs::read(&disk_path)?;
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        return build_text_document(
            display_path,
            &norm_rel,
            &raw,
            meta.permissions().readonly(),
            modified_ms,
        );
    }

    let display_root = clean_display_path(&root);
    let display_path = format_git_virtual_path(&display_root, valid_ref, &norm_rel);
    if valid_ref == GIT_EMPTY_TREE_SHA {
        return Ok(empty_text_document(display_path, &norm_rel, true));
    }
    let spec = if valid_ref == REF_INDEX {
        format!(":{norm_rel}")
    } else {
        format!("{valid_ref}:{norm_rel}")
    };

    check_git_blob_size_limit(&root, &spec, &norm_rel)?;
    let output = run_git_raw(Some(&root), &["show", spec.as_str()])?;
    if !output.status.success() {
        // Distinguish between a missing file in a valid ref (return empty doc gracefully)
        // and a genuinely non-existent ref name.
        if valid_ref != REF_INDEX {
            let verify_spec = format!("{valid_ref}^{{tree}}");
            let verify = run_git_raw(
                Some(&root),
                &["rev-parse", "--verify", "--quiet", verify_spec.as_str()],
            )?;
            if !verify.status.success() && valid_ref != "HEAD" {
                return Err(CoreError::NotFound(format!(
                    "无效的 Git 引用 / Invalid Git ref: {valid_ref}"
                )));
            }
        }
        return Ok(empty_text_document(display_path, &norm_rel, true));
    }

    build_text_document(display_path, &norm_rel, &output.stdout, true, None)
}

/// Restores a single file in the working tree from `source_ref` (`INDEX` or commit/branch/tag).
/// Rejects `WORKING_TREE` as source and rejects path traversal.
pub fn checkout_git_file(repo_root: &Path, source_ref: &str, rel_path: &str) -> CoreResult<()> {
    let root = ensure_git_repo_root(repo_root)?;
    let valid_ref = validate_git_ref(source_ref)?;
    if valid_ref == REF_WORKING_TREE {
        return Err(CoreError::InvalidInput(
            "不能从工作区自身检出文件 / Cannot checkout file from WORKING_TREE".to_string(),
        ));
    }
    let norm_rel = validate_rel_path(rel_path)?;

    let output = if valid_ref == REF_INDEX {
        run_git_raw(Some(&root), &["checkout", "--", norm_rel.as_str()])?
    } else {
        run_git_raw(Some(&root), &["checkout", valid_ref, "--", norm_rel.as_str()])?
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(CoreError::Internal(format!(
            "检出文件失败 ({valid_ref} -> {norm_rel}): {stderr}"
        )));
    }
    Ok(())
}

/// Exports the full unified `.patch` diff between `left_ref` and `right_ref`
/// (including untracked text files when comparing against `WORKING_TREE`).
pub fn export_git_diff_patch(
    repo_root: &Path,
    left_ref: &str,
    right_ref: &str,
) -> CoreResult<String> {
    let root = ensure_git_repo_root(repo_root)?;
    let left = validate_git_ref(left_ref)?;
    let right = validate_git_ref(right_ref)?;

    let DiffSpec::GitArgs(tail_args) = build_diff_spec(left, right) else {
        return Ok(String::new());
    };

    let raw_patch = run_git_diff_command(&root, &[], &tail_args)?;
    let mut patch = String::from_utf8_lossy(&raw_patch).into_owned();

    let left_is_wt = left == REF_WORKING_TREE;
    let right_is_wt = right == REF_WORKING_TREE;
    if left_is_wt != right_is_wt {
        for rel in list_untracked_files(&root) {
            let full = root.join(&rel);
            let Ok(meta) = std::fs::metadata(&full) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_TEXT_FILE_BYTES {
                continue;
            }
            let Ok(bytes) = std::fs::read(&full) else {
                continue;
            };
            if is_probably_binary(&bytes) {
                continue;
            }
            let (text, _, _, _) = decode_bytes(&bytes, None);
            let section = if right_is_wt {
                export_unified_patch("/dev/null", &format!("b/{rel}"), "", &text, 3)
            } else {
                export_unified_patch(&format!("a/{rel}"), "/dev/null", &text, "", 3)
            };
            if !section.is_empty() {
                if !patch.is_empty() && !patch.ends_with('\n') {
                    patch.push('\n');
                }
                let _ = writeln!(patch, "diff --git a/{rel} b/{rel}");
                patch.push_str(&section);
            }
        }
    }

    Ok(patch)
}

fn html_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Exports a clean self-contained dark HTML summary report matching ClearDiff's report theme.
pub fn export_git_diff_html(repo_root: &Path, result: &GitCompareResult) -> String {
    let generated_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let repo_label = clean_display_path(repo_root);
    let display_left = result
        .requested_left_ref
        .as_deref()
        .unwrap_or(result.left_ref.as_str());
    let title = if result.merge_base.is_some() {
        format!("{display_left}...{}", result.right_ref)
    } else {
        format!("{} ⇄ {}", result.left_ref, result.right_ref)
    };
    let merge_base_meta = match &result.merge_base {
        Some(mb) => {
            let short = if mb.len() > 8 { &mb[..8] } else { mb.as_str() };
            format!(
                "\n    <span>Merge-Base: <strong class=\"mono\">{}</strong></span>",
                html_esc(short)
            )
        }
        None => String::new(),
    };

    let mut file_rows = String::with_capacity(result.files.len() * 160);
    for f in &result.files {
        let (cls, badge) = match f.status {
            GitFileStatus::Added => ("st-added", "新增 (A)"),
            GitFileStatus::Modified => ("st-modified", "修改 (M)"),
            GitFileStatus::Deleted => ("st-deleted", "删除 (D)"),
            GitFileStatus::Renamed => ("st-renamed", "重命名 (R)"),
            GitFileStatus::TypeChanged => ("st-type", "类型 (T)"),
        };
        let path_cell = match &f.old_path {
            Some(old) => format!(
                "<span class=\"muted\">{}</span> &rarr; {}",
                html_esc(old),
                html_esc(&f.path)
            ),
            None => html_esc(&f.path),
        };
        let stats_cell = if f.is_binary {
            "<span class=\"bin-tag\">BINARY</span>".to_string()
        } else {
            let total = f.additions + f.deletions;
            let (add_pct, del_pct) = match (f.additions * 100).checked_div(total) {
                Some(pct) => (pct, 100 - pct),
                None => (0, 0),
            };
            format!(
                "<span class=\"add\">+{}</span> <span class=\"del\">-{}</span>\
                 <span class=\"bar\"><span class=\"bar-add\" style=\"width:{add_pct}%\"></span>\
                 <span class=\"bar-del\" style=\"width:{del_pct}%\"></span></span>",
                f.additions, f.deletions
            )
        };
        let _ = writeln!(
            file_rows,
            "<tr class=\"{cls}\"><td class=\"st\"><span class=\"badge\">{badge}</span></td><td class=\"mono\">{path_cell}</td><td class=\"stat-col\">{stats_cell}</td></tr>"
        );
    }

    let commits_section = if result.commits.is_empty() {
        String::new()
    } else {
        let mut commit_rows = String::with_capacity(result.commits.len() * 120);
        for c in &result.commits {
            let _ = writeln!(
                commit_rows,
                "<tr><td class=\"mono sha\">{}</td><td>{}</td><td class=\"muted\">{}</td><td class=\"mono muted\">{}</td></tr>",
                html_esc(&c.short_hash),
                html_esc(&c.subject),
                html_esc(&c.author),
                html_esc(&c.date),
            );
        }
        format!(
            "<section class=\"commits\"><h2>提交记录 ({count})</h2><table>\
             <thead><tr><th style=\"width:95px\">SHA</th><th>提交信息</th><th style=\"width:150px\">作者</th><th style=\"width:150px\">时间</th></tr></thead>\
             <tbody>{commit_rows}</tbody></table></section>",
            count = result.commits.len(),
        )
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8" />
<title>ClearDiff Git 差异报告 — {title}</title>
<style>
  body {{ margin: 0; font-family: -apple-system, "Segoe UI", "PingFang SC", sans-serif; background: #1e1f22; color: #dfe1e5; }}
  header {{ padding: 14px 20px; background: #2b2d30; border-bottom: 1px solid #393b40; }}
  h1 {{ margin: 0 0 8px; font-size: 16px; }}
  h2 {{ margin: 18px 20px 8px; font-size: 14px; color: #cfd3da; }}
  .meta {{ font-size: 12px; color: #9da1a8; display: flex; gap: 16px; flex-wrap: wrap; }}
  .meta strong {{ color: #dfe1e5; }}
  table {{ width: 100%; border-collapse: collapse; font-size: 13px; }}
  th {{ background: #25272b; text-align: left; padding: 8px 12px; border-bottom: 1px solid #393b40; color: #b5bac2; }}
  td {{ padding: 6px 12px; border-bottom: 1px solid #2b2d32; }}
  .mono {{ font-family: "JetBrains Mono", Consolas, monospace; font-size: 12.2px; }}
  .muted {{ color: #868a91; }}
  .sha {{ color: #60a5fa; font-weight: 600; }}
  .badge {{ display: inline-block; padding: 2px 7px; border-radius: 4px; font-size: 11px; font-weight: 600; }}
  tr.st-added .badge {{ color: #34d399; background: rgba(16, 185, 129, 0.16); }}
  tr.st-modified .badge {{ color: #fbbf24; background: rgba(245, 158, 11, 0.16); }}
  tr.st-deleted .badge {{ color: #f87171; background: rgba(239, 68, 68, 0.16); }}
  tr.st-renamed .badge {{ color: #60a5fa; background: rgba(59, 130, 246, 0.16); }}
  tr.st-type .badge {{ color: #c084fc; background: rgba(168, 85, 247, 0.16); }}
  .stat-col {{ white-space: nowrap; font-family: "JetBrains Mono", Consolas, monospace; font-size: 12px; }}
  .add {{ color: #34d399; font-weight: 600; }}
  .del {{ color: #f87171; font-weight: 600; margin-left: 6px; }}
  .bar {{ display: inline-flex; width: 72px; height: 7px; border-radius: 4px; overflow: hidden; background: #2e3036; margin-left: 10px; vertical-align: middle; }}
  .bar-add {{ background: #34d399; height: 100%; }}
  .bar-del {{ background: #f87171; height: 100%; }}
  .bin-tag {{ font-size: 11px; color: #c084fc; background: rgba(168, 85, 247, 0.15); padding: 1px 6px; border-radius: 4px; }}
</style>
</head>
<body>
<header>
  <h1>ClearDiff Git 分支/提交对比报告 — {title}</h1>
  <div class="meta">
    <span>仓库: <strong>{repo}</strong></span>
    <span>左侧引用: <strong>{left}</strong></span>
    <span>右侧引用: <strong>{right}</strong></span>{merge_base_meta}
    <span>变更文件: <strong>{total}</strong></span>
    <span>新增: <strong style="color:#34d399">{added}</strong></span>
    <span>修改: <strong style="color:#fbbf24">{modified}</strong></span>
    <span>删除: <strong style="color:#f87171">{deleted}</strong></span>
    <span>重命名: <strong style="color:#60a5fa">{renamed}</strong></span>
    <span>行变更: <strong style="color:#34d399">+{adds}</strong> / <strong style="color:#f87171">-{dels}</strong></span>
    <span>生成时间: {generated_at}</span>
  </div>
</header>
<table>
  <thead><tr><th style="width:110px">状态</th><th>文件路径</th><th style="width:210px">行变更</th></tr></thead>
  <tbody>{file_rows}</tbody>
</table>
{commits_section}
</body>
</html>"#,
        title = html_esc(&title),
        repo = html_esc(&repo_label),
        left = html_esc(display_left),
        right = html_esc(&result.right_ref),
        merge_base_meta = merge_base_meta,
        total = result.stats.total_files,
        added = result.stats.added,
        modified = result.stats.modified,
        deleted = result.stats.deleted,
        renamed = result.stats.renamed,
        adds = result.stats.total_additions,
        dels = result.stats.total_deletions,
        generated_at = html_esc(&generated_at),
    )
}
