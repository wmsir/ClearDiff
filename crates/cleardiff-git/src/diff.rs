use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::io::Read;
use std::path::Path;

use cleardiff_core::encoding::MAX_TEXT_FILE_BYTES;
use cleardiff_core::{
    apply_document_extraction, clean_display_path, decode_bytes, detect_language_from_path,
    is_probably_binary, CoreError, CoreResult, TextFileDocument,
};

use crate::repo::{
    collect_git_log, collect_git_log_env, ensure_git_repo_root, resolve_confined_worktree_path,
    run_git_bounded, run_git_env, run_git_raw, run_git_with_stdin_owned, validate_git_ref,
    validate_rel_path,
};
use crate::{
    format_git_virtual_path, GitBlameLine, GitChangedFile, GitCommitInfo, GitCompareResult,
    GitCompareStats, GitConflictStages, GitFileStatus, GitLfsPointer, GIT_EMPTY_TREE_SHA,
    REF_INDEX, REF_WORKING_TREE,
};

const LITERAL_PATHSPECS: &[(&str, &str)] = &[("GIT_LITERAL_PATHSPECS", "1")];
const MAX_PATCH_OUTPUT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_BLAME_OUTPUT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_LFS_POINTER_BYTES: usize = 1024;

/// Parses a Git LFS pointer file (`version https://git-lfs.github.com/spec/v1`, `oid sha256:...`,
/// `size <u64>`). Returns `None` for ordinary files or payloads larger than 1024 bytes.
pub fn parse_git_lfs_pointer(raw: &[u8]) -> Option<GitLfsPointer> {
    if raw.is_empty() || raw.len() > MAX_LFS_POINTER_BYTES {
        return None;
    }
    let text = std::str::from_utf8(raw).ok()?;
    let mut has_version = false;
    let mut oid: Option<String> = None;
    let mut size: Option<u64> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line == "version https://git-lfs.github.com/spec/v1" {
            has_version = true;
        } else if let Some(rest) = line.strip_prefix("oid sha256:") {
            if rest.len() == 64 && rest.bytes().all(|b| b.is_ascii_hexdigit()) {
                oid = Some(format!("sha256:{}", rest.to_ascii_lowercase()));
            }
        } else if let Some(rest) = line.strip_prefix("size ") {
            if let Ok(n) = rest.trim().parse::<u64>() {
                size = Some(n);
            }
        }
    }

    if has_version {
        Some(GitLfsPointer {
            oid: oid?,
            size: size?,
        })
    } else {
        None
    }
}

fn populate_lfs_pointers(
    root: &Path,
    left_ref: &str,
    right_ref: &str,
    files: &mut [GitChangedFile],
) {
    let mut wt_indices: Vec<usize> = Vec::new();
    let mut git_specs: Vec<(usize, String)> = Vec::new();

    for (idx, f) in files.iter().enumerate() {
        // LFS pointers are tiny 3-line UTF-8 text stubs; skip binary & large line-delta files.
        if f.is_binary || f.additions > 5 || f.deletions > 5 {
            continue;
        }
        let target_ref = if f.status == GitFileStatus::Deleted {
            left_ref
        } else {
            right_ref
        };
        if target_ref == GIT_EMPTY_TREE_SHA {
            continue;
        }
        if target_ref == REF_WORKING_TREE {
            wt_indices.push(idx);
        } else {
            let spec = if target_ref == REF_INDEX {
                format!(":{}", f.path)
            } else {
                format!("{target_ref}:{}", f.path)
            };
            git_specs.push((idx, spec));
        }
    }

    // Check working-tree candidates with a bounded 1024-byte read.
    for idx in wt_indices {
        let Ok(norm_rel) = validate_rel_path(&files[idx].path) else {
            continue;
        };
        let Ok(full) = resolve_confined_worktree_path(root, &norm_rel) else {
            continue;
        };
        let Ok(meta) = std::fs::symlink_metadata(&full) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_LFS_POINTER_BYTES as u64 {
            continue;
        }
        if let Ok(bytes) = read_file_bounded(&full, MAX_LFS_POINTER_BYTES as u64) {
            if let Some(ptr) = parse_git_lfs_pointer(&bytes) {
                files[idx].is_lfs_pointer = true;
                files[idx].lfs_oid = Some(ptr.oid);
                files[idx].lfs_size = Some(ptr.size);
            }
        }
    }

    if git_specs.is_empty() {
        return;
    }

    // Step 1: Single batched `--batch-check` to filter to blobs <= 1024 bytes without reading big objects.
    let mut check_in = String::with_capacity(git_specs.len() * 48);
    for (_, spec) in &git_specs {
        check_in.push_str(spec);
        check_in.push('\n');
    }
    let Ok(check_out) = run_git_with_stdin_owned(
        Some(root),
        &[],
        &["cat-file", "--batch-check=%(objecttype) %(objectsize)"],
        check_in.into_bytes(),
        8 * 1024 * 1024,
        "git cat-file --batch-check",
    ) else {
        return;
    };
    if !check_out.status.success() {
        return;
    }

    let mut small_specs: Vec<(usize, &str)> = Vec::new();
    let check_text = String::from_utf8_lossy(&check_out.stdout);
    for ((file_idx, spec), line) in git_specs.iter().zip(check_text.lines()) {
        let mut parts = line.split_whitespace();
        let obj_type = parts.next().unwrap_or("");
        let size_ok = parts
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .is_some_and(|sz| sz > 0 && sz <= MAX_LFS_POINTER_BYTES);
        if obj_type == "blob" && size_ok {
            small_specs.push((*file_idx, spec.as_str()));
        }
    }
    if small_specs.is_empty() {
        return;
    }

    // Step 2: Single batched `git cat-file --batch` for only the small <= 1024B blobs.
    let mut batch_in = String::with_capacity(small_specs.len() * 48);
    for (_, spec) in &small_specs {
        batch_in.push_str(spec);
        batch_in.push('\n');
    }
    let max_batch_out = (small_specs.len() as u64)
        .saturating_mul((MAX_LFS_POINTER_BYTES as u64) + 128)
        .max(64 * 1024);
    let Ok(batch_out) = run_git_with_stdin_owned(
        Some(root),
        &[],
        &["cat-file", "--batch"],
        batch_in.into_bytes(),
        max_batch_out,
        "git cat-file --batch",
    ) else {
        return;
    };
    if !batch_out.status.success() {
        return;
    }

    let stdout = &batch_out.stdout;
    let mut pos = 0usize;
    for &(file_idx, _) in &small_specs {
        if pos >= stdout.len() {
            break;
        }
        let Some(nl_rel) = stdout[pos..].iter().position(|&b| b == b'\n') else {
            break;
        };
        let hdr = String::from_utf8_lossy(&stdout[pos..pos + nl_rel]);
        pos += nl_rel + 1;
        let parts: Vec<&str> = hdr.split_whitespace().collect();
        if parts.len() != 3 || parts[1] != "blob" {
            continue;
        }
        let Ok(sz) = parts[2].parse::<usize>() else {
            continue;
        };
        if pos.saturating_add(sz) > stdout.len() {
            break;
        }
        let content = &stdout[pos..pos + sz];
        if let Some(ptr) = parse_git_lfs_pointer(content) {
            files[file_idx].is_lfs_pointer = true;
            files[file_idx].lfs_oid = Some(ptr.oid);
            files[file_idx].lfs_size = Some(ptr.size);
        }
        pos = pos.saturating_add(sz).saturating_add(1);
    }
}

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

fn read_file_bounded(path: &Path, max_bytes: u64) -> CoreResult<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut raw = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > max_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过文本对比上限 {}MB / Exceeds text compare limit",
            clean_display_path(path),
            max_bytes / (1024 * 1024)
        )));
    }
    Ok(raw)
}

fn inspect_working_tree_file_lines(repo_root: &Path, rel_path: &str) -> (usize, bool) {
    let Ok(norm_rel) = validate_rel_path(rel_path) else {
        return (0, false);
    };
    let Ok(full) = resolve_confined_worktree_path(repo_root, &norm_rel) else {
        return (0, false);
    };
    let Ok(meta) = std::fs::symlink_metadata(&full) else {
        return (0, false);
    };
    if !meta.is_file() || meta.len() > MAX_TEXT_FILE_BYTES {
        return (0, true);
    }
    let Ok(mut file) = std::fs::File::open(&full) else {
        return (0, false);
    };
    // Sniff first 8 KB for binary detection before scanning the rest of the file.
    let mut head = [0u8; 8192];
    let Ok(head_n) = file.read(&mut head) else {
        return (0, false);
    };
    if head_n == 0 {
        return (0, false);
    }
    if is_probably_binary(&head[..head_n]) {
        return (0, true);
    }
    let mut newlines = head[..head_n].iter().filter(|&&b| b == b'\n').count();
    let mut last_byte = head[head_n - 1];
    let mut total_read = head_n as u64;
    let mut buf = [0u8; 65_536];
    while let Ok(n) = file.read(&mut buf) {
        if n == 0 {
            break;
        }
        total_read += n as u64;
        if total_read > MAX_TEXT_FILE_BYTES {
            return (0, true);
        }
        newlines += buf[..n].iter().filter(|&&b| b == b'\n').count();
        last_byte = buf[n - 1];
    }
    let line_count = if last_byte == b'\n' {
        newlines
    } else {
        newlines + 1
    };
    (line_count, false)
}

fn run_git_diff_command(
    repo_root: &Path,
    mode_flags: &[&str],
    tail_args: &[String],
) -> CoreResult<Vec<u8>> {
    let mut args: Vec<&str> = Vec::with_capacity(5 + mode_flags.len() + tail_args.len());
    args.push("diff");
    args.push("--no-ext-diff");
    args.push("--no-textconv");
    args.push("-M");
    args.extend_from_slice(mode_flags);
    for a in tail_args {
        args.push(a.as_str());
    }
    let output = run_git_bounded(
        Some(repo_root),
        &[],
        &args,
        MAX_PATCH_OUTPUT_BYTES,
        "git diff",
    )?;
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

    let need_commits = left != right
        && !is_virtual_ref(left)
        && !is_virtual_ref(right)
        && left != GIT_EMPTY_TREE_SHA
        && right != GIT_EMPTY_TREE_SHA;
    let left_is_wt = left == REF_WORKING_TREE;
    let right_is_wt = right == REF_WORKING_TREE;
    let need_untracked = left_is_wt != right_is_wt;

    let (diff_pair, untracked_paths, commits) = match build_diff_spec(left, right) {
        DiffSpec::Identical => (None, Vec::new(), Vec::new()),
        DiffSpec::GitArgs(tail_args) => std::thread::scope(|s| {
            let h_ns =
                s.spawn(|| run_git_diff_command(&root, &["--name-status", "-z"], &tail_args));
            let h_num = s.spawn(|| run_git_diff_command(&root, &["--numstat", "-z"], &tail_args));
            let h_untracked = s.spawn(|| {
                if need_untracked {
                    list_untracked_files(&root)
                } else {
                    Vec::new()
                }
            });
            let h_commits = s.spawn(|| {
                if need_commits {
                    let forward_range = format!("{left}..{right}");
                    let forward =
                        collect_git_log(&root, &["-n", "100", forward_range.as_str(), "--"]);
                    if forward.is_empty() {
                        let reverse_range = format!("{right}..{left}");
                        collect_git_log(&root, &["-n", "100", reverse_range.as_str(), "--"])
                    } else {
                        forward
                    }
                } else {
                    Vec::new()
                }
            });
            let ns_res = h_ns.join().unwrap_or_else(|_| {
                Err(CoreError::Internal(
                    "Git 差异计算线程异常中断，请重试 / Git diff worker terminated unexpectedly"
                        .into(),
                ))
            });
            let num_res = h_num.join().unwrap_or_else(|_| {
                Err(CoreError::Internal(
                    "Git 差异计算线程异常中断，请重试 / Git diff worker terminated unexpectedly"
                        .into(),
                ))
            });
            let untracked = h_untracked.join().unwrap_or_default();
            let commits = h_commits.join().unwrap_or_default();
            (Some((ns_res, num_res)), untracked, commits)
        }),
    };

    if let Some((ns_res, num_res)) = diff_pair {
        let ns_bytes = ns_res?;
        let num_bytes = num_res?;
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
                is_lfs_pointer: false,
                lfs_oid: None,
                lfs_size: None,
            });
        }

        if need_untracked {
            let pending: Vec<String> = untracked_paths
                .into_iter()
                .filter(|rel| !seen_paths.contains(rel))
                .collect();
            let inspected: Vec<(String, usize, bool)> = if pending.len() >= 16 {
                let workers = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(4)
                    .min(8);
                let chunk_sz = pending.len().div_ceil(workers).max(1);
                std::thread::scope(|s| {
                    let handles: Vec<_> = pending
                        .chunks(chunk_sz)
                        .map(|chunk| {
                            s.spawn(|| {
                                chunk
                                    .iter()
                                    .map(|rel| {
                                        let (lines, is_binary) =
                                            inspect_working_tree_file_lines(&root, rel);
                                        (rel.clone(), lines, is_binary)
                                    })
                                    .collect::<Vec<_>>()
                            })
                        })
                        .collect();
                    handles
                        .into_iter()
                        .flat_map(|h| h.join().unwrap_or_default())
                        .collect()
                })
            } else {
                pending
                    .into_iter()
                    .map(|rel| {
                        let (lines, is_binary) = inspect_working_tree_file_lines(&root, &rel);
                        (rel, lines, is_binary)
                    })
                    .collect()
            };
            for (rel, lines, is_binary) in inspected {
                if right_is_wt {
                    files.push(GitChangedFile {
                        path: rel,
                        old_path: None,
                        status: GitFileStatus::Added,
                        additions: lines,
                        deletions: 0,
                        is_binary,
                        is_lfs_pointer: false,
                        lfs_oid: None,
                        lfs_size: None,
                    });
                } else {
                    files.push(GitChangedFile {
                        path: rel,
                        old_path: None,
                        status: GitFileStatus::Deleted,
                        additions: 0,
                        deletions: lines,
                        is_binary,
                        is_lfs_pointer: false,
                        lfs_oid: None,
                        lfs_size: None,
                    });
                }
            }
        }
    }

    populate_lfs_pointers(&root, left, right, &mut files);
    files.sort_by_cached_key(|f| f.path.to_lowercase());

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
    Ok(collect_git_log_env(
        &root,
        LITERAL_PATHSPECS,
        &["--follow", "-n", limit.as_str(), "--", norm_rel.as_str()],
    ))
}

fn parse_tz_offset_secs(tz: &str) -> Option<i32> {
    let trimmed = tz.trim();
    if trimmed.len() != 5 || !trimmed.is_ascii() {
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

#[derive(Default)]
struct BlameCommitMeta {
    short_hash: String,
    author: String,
    author_time: Option<i64>,
    author_tz: Option<String>,
    date: String,
    summary: String,
}

fn parse_blame_porcelain(raw: &[u8]) -> Vec<GitBlameLine> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = Vec::new();
    let mut commits: HashMap<String, BlameCommitMeta> = HashMap::new();
    let mut current: Option<(usize, String)> = None;

    for raw_line in text.split('\n') {
        if raw_line.starts_with('\t') {
            if let Some((line_no, hash)) = current.take() {
                if let Some(meta) = commits.get_mut(&hash) {
                    if meta.date.is_empty() && meta.author_time.is_some() {
                        meta.date =
                            format_blame_timestamp(meta.author_time, meta.author_tz.as_deref());
                    }
                    lines.push(GitBlameLine {
                        line_no,
                        hash: hash.clone(),
                        short_hash: meta.short_hash.clone(),
                        author: meta.author.clone(),
                        date: meta.date.clone(),
                        summary: meta.summary.clone(),
                    });
                }
            }
            continue;
        }

        let line = raw_line.trim_end_matches('\r');
        if let Some((_, ref hash)) = current {
            if let Some(meta) = commits.get_mut(hash) {
                if let Some(val) = line.strip_prefix("author ") {
                    meta.author = val.to_string();
                } else if let Some(val) = line.strip_prefix("author-time ") {
                    meta.author_time = val.trim().parse::<i64>().ok();
                } else if let Some(val) = line.strip_prefix("author-tz ") {
                    meta.author_tz = Some(val.trim().to_string());
                } else if let Some(val) = line.strip_prefix("summary ") {
                    meta.summary = val.to_string();
                }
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
            let hash_owned = hash.to_string();
            commits
                .entry(hash_owned.clone())
                .or_insert_with(|| BlameCommitMeta {
                    short_hash: hash[..7].to_string(),
                    ..BlameCommitMeta::default()
                });
            current = Some((line_no, hash_owned));
        }
    }

    lines
}

/// Runs `git blame --porcelain` on a file at `git_ref` (`WORKING_TREE`, `INDEX`, or any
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
        let disk_path = resolve_confined_worktree_path(&root, &norm_rel)?;
        if !disk_path.is_file() {
            return Ok(Vec::new());
        }
        run_git_bounded(
            Some(&root),
            LITERAL_PATHSPECS,
            &["blame", "--porcelain", "--", norm_rel.as_str()],
            MAX_BLAME_OUTPUT_BYTES,
            &norm_rel,
        )?
    } else if valid_ref == REF_INDEX {
        let index_spec = format!(":{norm_rel}");
        check_git_blob_size_limit(&root, &index_spec, &norm_rel)?;
        let staged = run_git_bounded(
            Some(&root),
            &[],
            &["show", "--no-textconv", index_spec.as_str()],
            MAX_TEXT_FILE_BYTES,
            &norm_rel,
        )?;
        if !staged.status.success() {
            return Ok(Vec::new());
        }
        run_git_with_stdin_owned(
            Some(&root),
            LITERAL_PATHSPECS,
            &[
                "blame",
                "--porcelain",
                "--contents",
                "-",
                "HEAD",
                "--",
                norm_rel.as_str(),
            ],
            staged.stdout,
            MAX_BLAME_OUTPUT_BYTES,
            &norm_rel,
        )?
    } else {
        run_git_bounded(
            Some(&root),
            LITERAL_PATHSPECS,
            &["blame", "--porcelain", valid_ref, "--", norm_rel.as_str()],
            MAX_BLAME_OUTPUT_BYTES,
            &norm_rel,
        )?
    };

    if !output.status.success() {
        return Ok(Vec::new());
    }

    Ok(parse_blame_porcelain(&output.stdout))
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
    let label = format!("{norm_rel} (stage {stage})");
    check_git_blob_size_limit(root, &spec, &label)?;
    let output = run_git_bounded(
        Some(root),
        &[],
        &["show", "--no-textconv", spec.as_str()],
        MAX_TEXT_FILE_BYTES,
        &label,
    )?;
    if !output.status.success() {
        return Ok(String::new());
    }
    let (content, _, _, _) = decode_bytes(&output.stdout, None);
    Ok(content)
}

/// Reads the three Git merge conflict index stages (`:1:` base, `:2:` ours/left, `:3:` theirs/right)
/// for an unmerged file, cleanly defaulting missing stages (e.g. add/add or modify/delete conflicts)
/// to empty strings, along with the full working-tree file path on disk.
pub fn read_git_conflict_stages(repo_root: &Path, rel_path: &str) -> CoreResult<GitConflictStages> {
    let root = ensure_git_repo_root(repo_root)?;
    let norm_rel = validate_rel_path(rel_path)?;
    let disk_path = resolve_confined_worktree_path(&root, &norm_rel)?;
    let working_path = clean_display_path(&disk_path);

    let (base_res, ours_res, theirs_res) = std::thread::scope(|s| {
        let h1 = s.spawn(|| read_conflict_stage_content(&root, 1, &norm_rel));
        let h2 = s.spawn(|| read_conflict_stage_content(&root, 2, &norm_rel));
        let h3 = s.spawn(|| read_conflict_stage_content(&root, 3, &norm_rel));
        (
            h1.join().unwrap_or_else(|_| {
                Err(CoreError::Internal(
                    "读取 Git 冲突版本线程异常中断，请重试 / Git conflict stage worker terminated unexpectedly"
                        .into(),
                ))
            }),
            h2.join().unwrap_or_else(|_| {
                Err(CoreError::Internal(
                    "读取 Git 冲突版本线程异常中断，请重试 / Git conflict stage worker terminated unexpectedly"
                        .into(),
                ))
            }),
            h3.join().unwrap_or_else(|_| {
                Err(CoreError::Internal(
                    "读取 Git 冲突版本线程异常中断，请重试 / Git conflict stage worker terminated unexpectedly"
                        .into(),
                ))
            }),
        )
    });

    Ok(GitConflictStages {
        rel_path: norm_rel,
        working_path,
        base_content: base_res?,
        ours_content: ours_res?,
        theirs_content: theirs_res?,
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
        source_format: String::new(),
        extraction_note: String::new(),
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
    let file_name = rel_path.rsplit('/').next().unwrap_or(rel_path).to_string();
    if cleardiff_core::document::document_format_of_name(&file_name).is_some() {
        let mut doc = TextFileDocument {
            language: "plaintext".to_string(),
            path: display_path,
            file_name,
            content: String::new(),
            encoding: "UTF-8".to_string(),
            has_bom: false,
            line_ending: "LF".to_string(),
            byte_size: raw.len() as u64,
            line_count: 0,
            is_binary: false,
            read_only: true,
            modified_ms,
            source_format: String::new(),
            extraction_note: String::new(),
        };
        apply_document_extraction(&mut doc, raw)?;
        return Ok(doc);
    }
    let is_binary = is_probably_binary(raw);
    let (content, encoding, has_bom, line_ending) = decode_bytes(raw, None);
    let line_count = count_lines(&content);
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
        source_format: String::new(),
        extraction_note: String::new(),
    })
}

/// Reads a single file from `WORKING_TREE`, `INDEX`, or any commit/branch/tag ref and decodes it
/// into a `TextFileDocument`. Returns an empty document gracefully if the file does not exist
/// in the specified side (e.g. Added or Deleted files). Automatically falls back to the pure-Rust
/// `.git/` object reader when the external `git` binary is unavailable.
pub fn read_git_file_content(
    repo_root: &Path,
    git_ref: &str,
    rel_path: &str,
) -> CoreResult<TextFileDocument> {
    let valid_ref = validate_git_ref(git_ref)?;
    let norm_rel = validate_rel_path(rel_path)?;
    let root = match ensure_git_repo_root(repo_root) {
        Ok(r) => r,
        Err(err) if crate::pure_git_fallback::is_git_unavailable_err(&err) => {
            let (wt_root, _, _) = crate::pure_git_fallback::resolve_git_dir(repo_root)?;
            let display_root = clean_display_path(&wt_root);
            let display_path = if valid_ref == REF_WORKING_TREE {
                clean_display_path(&resolve_confined_worktree_path(&wt_root, &norm_rel)?)
            } else {
                format_git_virtual_path(&display_root, valid_ref, &norm_rel)
            };
            let raw = crate::pure_git_fallback::read_blob_fallback(&wt_root, valid_ref, &norm_rel)?;
            if raw.is_empty() {
                return Ok(empty_text_document(
                    display_path,
                    &norm_rel,
                    valid_ref != REF_WORKING_TREE,
                ));
            }
            return build_text_document(
                display_path,
                &norm_rel,
                &raw,
                valid_ref != REF_WORKING_TREE,
                None,
            );
        }
        Err(err) => return Err(err),
    };

    if valid_ref == REF_WORKING_TREE {
        let disk_path = resolve_confined_worktree_path(&root, &norm_rel)?;
        let display_path = clean_display_path(&disk_path);
        if !disk_path.is_file() {
            return Ok(empty_text_document(display_path, &norm_rel, false));
        }
        let meta = std::fs::symlink_metadata(&disk_path)?;
        if meta.len() > MAX_TEXT_FILE_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "{norm_rel} 超过文本对比上限 64MB / Exceeds 64MB text compare limit"
            )));
        }
        let raw = read_file_bounded(&disk_path, MAX_TEXT_FILE_BYTES)?;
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
    let output = run_git_bounded(
        Some(&root),
        &[],
        &["show", "--no-textconv", spec.as_str()],
        MAX_TEXT_FILE_BYTES,
        &norm_rel,
    )?;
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
/// Rejects `WORKING_TREE` as source and rejects path traversal or pathspec magic/wildcards.
pub fn checkout_git_file(repo_root: &Path, source_ref: &str, rel_path: &str) -> CoreResult<()> {
    let root = ensure_git_repo_root(repo_root)?;
    let valid_ref = validate_git_ref(source_ref)?;
    if valid_ref == REF_WORKING_TREE {
        return Err(CoreError::InvalidInput(
            "不能从工作区自身检出文件 / Cannot checkout file from WORKING_TREE".to_string(),
        ));
    }
    let norm_rel = validate_rel_path(rel_path)?;
    // Verify ancestors do not escape repo root via symlink before overwriting in working tree.
    let _ = resolve_confined_worktree_path(&root, &norm_rel)?;

    let output = if valid_ref == REF_INDEX {
        run_git_env(
            Some(&root),
            LITERAL_PATHSPECS,
            &["checkout", "--", norm_rel.as_str()],
        )?
    } else {
        run_git_env(
            Some(&root),
            LITERAL_PATHSPECS,
            &["checkout", valid_ref, "--", norm_rel.as_str()],
        )?
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(CoreError::Internal(format!(
            "检出文件失败 ({valid_ref} -> {norm_rel}): {stderr}"
        )));
    }
    Ok(())
}

fn format_untracked_patch_section(rel: &str, text: &str, added_on_right: bool) -> String {
    if text.is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let has_trailing_nl = text.ends_with('\n');
    let count = if has_trailing_nl {
        lines.len().saturating_sub(1)
    } else {
        lines.len()
    };
    if count == 0 {
        return String::new();
    }
    let mut out = String::with_capacity(text.len() + count + 128);
    if added_on_right {
        let _ = writeln!(out, "--- /dev/null");
        let _ = writeln!(out, "+++ b/{rel}");
        let _ = writeln!(out, "@@ -0,0 +1,{count} @@");
    } else {
        let _ = writeln!(out, "--- a/{rel}");
        let _ = writeln!(out, "+++ /dev/null");
        let _ = writeln!(out, "@@ -1,{count} +0,0 @@");
    }
    let prefix = if added_on_right { '+' } else { '-' };
    for line in &lines[..count] {
        out.push(prefix);
        out.push_str(line);
        out.push('\n');
    }
    if !has_trailing_nl {
        out.push_str("\\ No newline at end of file\n");
    }
    out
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
    let mut patch = match String::from_utf8(raw_patch) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };

    let left_is_wt = left == REF_WORKING_TREE;
    let right_is_wt = right == REF_WORKING_TREE;
    if left_is_wt != right_is_wt {
        for rel in list_untracked_files(&root) {
            let Ok(norm_rel) = validate_rel_path(&rel) else {
                continue;
            };
            let Ok(full) = resolve_confined_worktree_path(&root, &norm_rel) else {
                continue;
            };
            let Ok(meta) = std::fs::symlink_metadata(&full) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_TEXT_FILE_BYTES {
                continue;
            }
            let Ok(bytes) = read_file_bounded(&full, MAX_TEXT_FILE_BYTES) else {
                continue;
            };
            if is_probably_binary(&bytes) {
                continue;
            }
            let (text, _, _, _) = decode_bytes(&bytes, None);
            let section = format_untracked_patch_section(&norm_rel, &text, right_is_wt);
            if !section.is_empty() {
                if !patch.is_empty() && !patch.ends_with('\n') {
                    patch.push('\n');
                }
                let _ = writeln!(patch, "diff --git a/{norm_rel} b/{norm_rel}");
                patch.push_str(&section);
                if patch.len() as u64 > MAX_PATCH_OUTPUT_BYTES {
                    return Err(CoreError::FileTooLarge(
                        "导出补丁超过 128MB 上限 / Exported patch exceeds 128MB limit".to_string(),
                    ));
                }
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
    export_git_diff_html_localized(repo_root, result, "auto")
}

/// Exports a localized HTML Git summary report (11 languages + RTL).
pub fn export_git_diff_html_localized(
    repo_root: &Path,
    result: &GitCompareResult,
    locale: &str,
) -> String {
    let lbl = cleardiff_core::ReportLabels::for_locale(locale);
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
            let short: String = mb.chars().take(8).collect();
            format!(
                "\n    <span>Merge-Base: <strong class=\"mono\">{}</strong></span>",
                html_esc(&short)
            )
        }
        None => String::new(),
    };

    let mut file_rows = String::with_capacity(result.files.len() * 160);
    for f in &result.files {
        let (cls, badge) = match f.status {
            GitFileStatus::Added => ("st-added", format!("{} (A)", lbl.added)),
            GitFileStatus::Modified => ("st-modified", format!("{} (M)", lbl.modified)),
            GitFileStatus::Deleted => ("st-deleted", format!("{} (D)", lbl.deleted)),
            GitFileStatus::Renamed => ("st-renamed", format!("{} (R)", lbl.renamed)),
            GitFileStatus::TypeChanged => ("st-type", format!("{} (T)", lbl.type_changed)),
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
            "<section class=\"commits\"><h2>{commits_heading} ({count})</h2><table>\
             <thead><tr><th style=\"width:95px\">SHA</th><th>{col_msg}</th><th style=\"width:150px\">{col_author}</th><th style=\"width:150px\">{col_date}</th></tr></thead>\
             <tbody>{commit_rows}</tbody></table></section>",
            commits_heading = lbl.commits_heading,
            count = result.commits.len(),
            col_msg = lbl.col_commit_msg,
            col_author = lbl.col_author,
            col_date = lbl.col_date,
        )
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}" dir="{html_dir}">
<head>
<meta charset="UTF-8" />
<title>{git_title} — {title}</title>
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
  <h1>{git_heading} — {title}</h1>
  <div class="meta">
    <span>{repo_lbl}: <strong>{repo}</strong></span>
    <span>{left_ref_lbl}: <strong>{left}</strong></span>
    <span>{right_ref_lbl}: <strong>{right}</strong></span>{merge_base_meta}
    <span>{changed_lbl}: <strong>{total}</strong></span>
    <span>{added_lbl}: <strong style="color:#34d399">{added}</strong></span>
    <span>{mod_lbl}: <strong style="color:#fbbf24">{modified}</strong></span>
    <span>{del_lbl}: <strong style="color:#f87171">{deleted}</strong></span>
    <span>{ren_lbl}: <strong style="color:#60a5fa">{renamed}</strong></span>
    <span>{lines_lbl}: <strong style="color:#34d399">+{adds}</strong> / <strong style="color:#f87171">-{dels}</strong></span>
    <span>{gen_lbl}: {generated_at}</span>
  </div>
</header>
<table>
  <thead><tr><th style="width:110px">{col_status}</th><th>{col_path}</th><th style="width:210px">{lines_lbl}</th></tr></thead>
  <tbody>{file_rows}</tbody>
</table>
{commits_section}
</body>
</html>"#,
        html_lang = lbl.html_lang,
        html_dir = lbl.html_dir,
        git_title = lbl.git_title,
        git_heading = lbl.git_heading,
        repo_lbl = lbl.repo,
        left_ref_lbl = lbl.left_ref,
        right_ref_lbl = lbl.right_ref,
        changed_lbl = lbl.changed_files,
        added_lbl = lbl.added,
        mod_lbl = lbl.modified,
        del_lbl = lbl.deleted,
        ren_lbl = lbl.renamed,
        lines_lbl = lbl.line_changes,
        gen_lbl = lbl.generated_at,
        col_status = lbl.col_status,
        col_path = lbl.col_path,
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
