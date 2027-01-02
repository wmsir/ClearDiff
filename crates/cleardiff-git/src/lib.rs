pub mod diff;
pub mod ops;
pub mod pure_git_fallback;
pub mod repo;

use serde::{Deserialize, Serialize};

pub use diff::{
    checkout_git_file, compare_git_commit, compare_git_refs, export_git_diff_html,
    export_git_diff_html_localized, export_git_diff_patch, get_git_file_blame,
    get_git_file_history, parse_git_lfs_pointer, read_git_conflict_stages, read_git_file_content,
};
pub use ops::{
    compare_git_refs_merge_base, fetch_pr_diff_patch, find_git_merge_base, get_git_status_entries,
    git_abort_merge, git_abort_rebase, git_am_abort, git_am_patch, git_bisect_mark,
    git_bisect_reset, git_bisect_start, git_bisect_status, git_cherry_pick, git_commit_amend,
    git_commit_staged, git_continue_rebase, git_create_branch, git_create_tag, git_delete_branch,
    git_delete_tag, git_fetch_remote, git_format_patch, git_list_tags, git_mark_conflict_resolved,
    git_merge_branch, git_pull_remote, git_push_remote, git_push_tag, git_rebase_todo_preview,
    git_run_interactive_rebase, git_stage_hunk, git_stash_apply, git_stash_drop, git_stash_pop,
    git_stash_push, git_switch_branch, parse_pr_diff_url, search_git_commits, stage_git_file,
    unstage_git_file, GitBisectStatus, GitTagInfo,
};
pub use pure_git_fallback::{
    apply_git_delta, inspect_repo_fallback, parse_git_index, read_blob_fallback, read_git_object,
    read_loose_object, resolve_git_dir, GitIndexEntry,
};
pub use repo::{
    build_git_external_tool_entries, configure_git_external_tool, git_list_reflog,
    git_list_submodules, git_list_worktrees, inspect_git_repo,
};

/// Special virtual Git ref representing the current working directory on disk.
pub const REF_WORKING_TREE: &str = "WORKING_TREE";
/// Special virtual Git ref representing the staged Git index.
pub const REF_INDEX: &str = "INDEX";
/// Git's built-in empty tree SHA-1 used as the left parent when diffing root commits.
pub const GIT_EMPTY_TREE_SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

const GIT_VIRTUAL_PREFIX: &str = "git::";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitInfo {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub date: String,
    pub subject: String,
    #[serde(default)]
    pub parents: Vec<String>,
    #[serde(default)]
    pub refs: Vec<String>,
}

/// Type alias for [`GitCommitInfo`] for callers expecting the commit-graph entry name.
pub type GitCommitEntry = GitCommitInfo;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStashInfo {
    pub reference: String,
    pub branch: String,
    pub subject: String,
    pub date: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitBlameLine {
    pub line_no: usize,
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub date: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitConflictStages {
    pub rel_path: String,
    pub working_path: String,
    pub base_content: String,
    pub ours_content: String,
    pub theirs_content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRepoInfo {
    pub repo_root: String,
    pub current_branch: String,
    pub head_short_sha: String,
    pub is_dirty: bool,
    pub local_branches: Vec<String>,
    pub remote_branches: Vec<String>,
    pub tags: Vec<String>,
    pub commits: Vec<GitCommitInfo>,
    #[serde(default)]
    pub stashes: Vec<GitStashInfo>,
    #[serde(default)]
    pub conflict_files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitFileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    TypeChanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitResult {
    pub hash: String,
    pub short_hash: String,
    pub branch: String,
    pub summary: String,
    pub amended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitActionResult {
    pub ok: bool,
    pub summary: String,
    pub stdout: String,
    pub stderr: String,
    pub has_conflicts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitLfsPointer {
    pub oid: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSubmoduleStatus {
    pub path: String,
    pub commit_hash: String,
    pub describe: Option<String>,
    /// `"clean" | "uninitialized" | "modified" | "conflict"`
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitReflogEntry {
    pub hash: String,
    pub short_hash: String,
    pub selector: String,
    pub action: String,
    pub message: String,
    pub date: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeEntry {
    pub path: String,
    pub head: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub bare: bool,
    pub detached: bool,
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRebaseStep {
    /// One of `"pick" | "reword" | "squash" | "fixup" | "drop"`.
    pub action: String,
    pub hash: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrDiffUrlTarget {
    /// `"github" | "gitlab" | "gitee"`
    pub provider: String,
    pub host: String,
    pub repository: String,
    pub number: u64,
    pub canonical_url: String,
    pub diff_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrDiffPatchResult {
    pub target: PrDiffUrlTarget,
    pub diff_text: String,
    pub byte_len: usize,
    pub file_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitChangedFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: GitFileStatus,
    pub additions: usize,
    pub deletions: usize,
    pub is_binary: bool,
    #[serde(default)]
    pub is_lfs_pointer: bool,
    #[serde(default)]
    pub lfs_oid: Option<String>,
    #[serde(default)]
    pub lfs_size: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCompareStats {
    pub total_files: usize,
    pub added: usize,
    pub modified: usize,
    pub deleted: usize,
    pub renamed: usize,
    pub type_changed: usize,
    pub total_additions: usize,
    pub total_deletions: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCompareResult {
    pub repo_root: String,
    pub left_ref: String,
    pub right_ref: String,
    pub files: Vec<GitChangedFile>,
    pub commits: Vec<GitCommitInfo>,
    pub stats: GitCompareStats,
    /// Full SHA of `git merge-base <requested_left_ref> <right_ref>` when this result came from a
    /// three-dot (`A...B`) compare. In that case `left_ref` equals this SHA so every blob read,
    /// checkout, and patch export keeps working against the merge-base side unchanged.
    #[serde(default)]
    pub merge_base: Option<String>,
    /// The user-requested left ref (e.g. `main`) of a three-dot compare; `None` for regular compares.
    #[serde(default)]
    pub requested_left_ref: Option<String>,
}

/// One entry of `git status --porcelain=v1`, used to drive per-file stage / unstage actions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusEntry {
    pub path: String,
    pub old_path: Option<String>,
    /// Porcelain `X` column (index side), e.g. `"M"`, `"A"`, `"D"`, `"R"`, `"?"`, `" "`.
    pub index_status: String,
    /// Porcelain `Y` column (working-tree side).
    pub worktree_status: String,
    /// The file has changes staged in the index (can be unstaged).
    pub is_staged: bool,
    /// The file has unstaged working-tree changes (can be staged).
    pub has_unstaged: bool,
    pub is_untracked: bool,
    pub is_conflicted: bool,
}

/// Formats a virtual path referencing a specific Git revision of a file,
/// suitable for opening directly in ClearDiff's side-by-side Text Compare view.
pub fn format_git_virtual_path(repo_root: &str, git_ref: &str, rel_path: &str) -> String {
    format!("{GIT_VIRTUAL_PREFIX}{repo_root}::{git_ref}::{rel_path}")
}

/// Parses a virtual Git file path formatted by [`format_git_virtual_path`] into
/// `(repo_root, git_ref, rel_path)`.
pub fn parse_git_virtual_path(raw: &str) -> Option<(&str, &str, &str)> {
    let rest = raw.strip_prefix(GIT_VIRTUAL_PREFIX)?;
    let mut parts = rest.splitn(3, "::");
    let repo_root = parts.next()?;
    let git_ref = parts.next()?;
    let rel_path = parts.next()?;
    if repo_root.is_empty() || git_ref.is_empty() || rel_path.is_empty() {
        return None;
    }
    Some((repo_root, git_ref, rel_path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TempGitRepo {
        dir: PathBuf,
    }

    impl TempGitRepo {
        fn new() -> Self {
            let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "cleardiff_git_test_{}_{}",
                std::process::id(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp git repo dir");
            let repo = Self { dir };
            repo.git(&["init"]);
            repo.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
            repo.git(&["config", "user.name", "ClearDiff Tester"]);
            repo.git(&["config", "user.email", "tester@cleardiff.local"]);
            repo.git(&["config", "core.autocrlf", "false"]);
            repo
        }

        fn path(&self) -> &Path {
            &self.dir
        }

        fn write(&self, rel: &str, content: &str) {
            let full = self.dir.join(rel);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).expect("create parent dirs");
            }
            std::fs::write(&full, content).expect("write test file");
        }

        fn git(&self, args: &[&str]) -> String {
            let output = Command::new("git")
                .current_dir(&self.dir)
                .args(args)
                .output()
                .expect("spawn git in test");
            assert!(
                output.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
    }

    impl Drop for TempGitRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn inspects_and_compares_branches_index_and_working_tree() {
        let repo = TempGitRepo::new();
        repo.write("README.md", "# ClearDiff\nLine 2\n");
        repo.write("src/old.rs", "pub fn alpha() -> i32 {\n    1\n}\n");
        repo.write("obsolete.txt", "remove me\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Initial commit"]);
        repo.git(&["tag", "v1.0.0"]);

        // Create second branch with modified, added, deleted, and renamed files.
        repo.git(&["checkout", "-b", "feature/v2"]);
        repo.write("README.md", "# ClearDiff v2\nLine 2\nLine 3\n");
        repo.write("src/new_mod.rs", "pub fn beta() -> i32 {\n    42\n}\n");
        repo.git(&["mv", "src/old.rs", "src/renamed.rs"]);
        repo.git(&["rm", "obsolete.txt"]);
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Feature v2 changes"]);

        // Make a staged change AND an unstaged working-tree change + untracked file.
        repo.write("README.md", "# ClearDiff v2 staged\nLine 2\nLine 3\n");
        repo.git(&["add", "README.md"]);
        repo.write(
            "README.md",
            "# ClearDiff v2 working\nLine 2\nLine 3\nLine 4\n",
        );
        repo.write("scratch.txt", "untracked line 1\nuntracked line 2\n");

        // 1. inspect_git_repo
        let info = inspect_git_repo(repo.path()).expect("inspect_git_repo");
        assert_eq!(info.current_branch, "feature/v2");
        assert!(!info.head_short_sha.is_empty());
        assert!(info.is_dirty);
        assert!(info.local_branches.contains(&"main".to_string()));
        assert!(info.local_branches.contains(&"feature/v2".to_string()));
        assert!(info.tags.contains(&"v1.0.0".to_string()));
        assert_eq!(info.commits.len(), 2);
        assert_eq!(info.commits[0].subject, "Feature v2 changes");

        // Verify camelCase JSON serialization of DTOs.
        let json = serde_json::to_string(&info).expect("serialize GitRepoInfo");
        assert!(json.contains("\"currentBranch\""));
        assert!(json.contains("\"headShortSha\""));
        assert!(json.contains("\"isDirty\":true"));

        // 2. compare_git_refs: main vs feature/v2
        let branch_diff =
            compare_git_refs(repo.path(), "main", "feature/v2").expect("compare branches");
        assert_eq!(branch_diff.stats.total_files, 4);
        assert_eq!(branch_diff.stats.modified, 1);
        assert_eq!(branch_diff.stats.added, 1);
        assert_eq!(branch_diff.stats.deleted, 1);
        assert_eq!(branch_diff.stats.renamed, 1);
        assert_eq!(branch_diff.commits.len(), 1);
        assert_eq!(branch_diff.commits[0].subject, "Feature v2 changes");

        let renamed = branch_diff
            .files
            .iter()
            .find(|f| f.path == "src/renamed.rs")
            .expect("renamed file entry");
        assert_eq!(renamed.status, GitFileStatus::Renamed);
        assert_eq!(renamed.old_path.as_deref(), Some("src/old.rs"));

        // 3. compare_git_refs: HEAD vs WORKING_TREE (includes untracked file) & reversed direction
        let wt_diff =
            compare_git_refs(repo.path(), "HEAD", REF_WORKING_TREE).expect("compare HEAD vs WT");
        assert!(wt_diff
            .files
            .iter()
            .any(|f| f.path == "README.md" && f.status == GitFileStatus::Modified));
        assert!(wt_diff.files.iter().any(|f| f.path == "scratch.txt"
            && f.status == GitFileStatus::Added
            && f.additions == 2));

        let wt_rev =
            compare_git_refs(repo.path(), REF_WORKING_TREE, "HEAD").expect("compare WT vs HEAD");
        assert!(wt_rev.files.iter().any(|f| {
            f.path == "scratch.txt" && f.status == GitFileStatus::Deleted && f.deletions == 2
        }));

        // 4. compare_git_refs: INDEX vs WORKING_TREE
        let idx_wt =
            compare_git_refs(repo.path(), REF_INDEX, REF_WORKING_TREE).expect("INDEX vs WT");
        assert!(idx_wt.files.iter().any(|f| f.path == "README.md"));

        // 5. read_git_file_content across branch, INDEX, WORKING_TREE, and missing side
        let doc_main =
            read_git_file_content(repo.path(), "main", "README.md").expect("read main README");
        assert!(doc_main.content.contains("# ClearDiff\n"));
        assert!(doc_main.read_only);

        let doc_idx =
            read_git_file_content(repo.path(), REF_INDEX, "README.md").expect("read INDEX README");
        assert!(doc_idx.content.contains("staged"));

        let doc_wt = read_git_file_content(repo.path(), REF_WORKING_TREE, "README.md")
            .expect("read WT README");
        assert!(doc_wt.content.contains("working"));

        let doc_missing =
            read_git_file_content(repo.path(), "main", "src/new_mod.rs").expect("missing file");
        assert!(doc_missing.content.is_empty());
        assert_eq!(doc_missing.line_count, 0);

        // 6. export_git_diff_patch & export_git_diff_html
        let patch =
            export_git_diff_patch(repo.path(), "main", "feature/v2").expect("export branch patch");
        assert!(patch.contains("README.md"));
        assert!(patch.contains("# ClearDiff v2"));

        let wt_patch =
            export_git_diff_patch(repo.path(), "HEAD", REF_WORKING_TREE).expect("export WT patch");
        assert!(wt_patch.contains("scratch.txt"));
        assert!(wt_patch.contains("untracked line 1"));

        let html = export_git_diff_html(repo.path(), &branch_diff);
        assert!(html.contains("ClearDiff Git"));
        assert!(html.contains("src/renamed.rs"));
        assert!(html.contains("Feature v2 changes"));

        // 7. checkout_git_file restores from main and rejects WORKING_TREE / traversal
        assert!(checkout_git_file(repo.path(), REF_WORKING_TREE, "README.md").is_err());
        assert!(checkout_git_file(repo.path(), "main", "../escape.txt").is_err());
        checkout_git_file(repo.path(), "main", "README.md").expect("checkout from main");
        let restored = read_git_file_content(repo.path(), REF_WORKING_TREE, "README.md")
            .expect("read restored README");
        assert_eq!(restored.content, doc_main.content);
    }

    #[test]
    fn parses_virtual_paths_and_builds_external_tool_entries() {
        let vpath = format_git_virtual_path(r"C:\project\cleardiff", "origin/main", "src/lib.rs");
        assert_eq!(
            parse_git_virtual_path(&vpath),
            Some((r"C:\project\cleardiff", "origin/main", "src/lib.rs"))
        );
        assert_eq!(parse_git_virtual_path("C:\\plain\\file.rs"), None);

        let entries = build_git_external_tool_entries(r"C:\Program Files\ClearDiff\cleardiff.exe")
            .expect("build tool entries");
        assert_eq!(entries.len(), 6);
        assert_eq!(
            entries[0],
            ("diff.tool".to_string(), "cleardiff".to_string())
        );
        assert!(entries[1]
            .1
            .contains("'C:/Program Files/ClearDiff/cleardiff.exe'"));
        assert_eq!(
            entries[5],
            (
                "mergetool.cleardiff.trustExitCode".to_string(),
                "false".to_string()
            )
        );
        assert!(
            build_git_external_tool_entries(r"C:\Program Files (x86)\ClearDiff\ClearDiff.exe")
                .is_ok()
        );
        assert!(build_git_external_tool_entries("").is_err());
        assert!(build_git_external_tool_entries("bad\"quote.exe").is_err());
        assert!(build_git_external_tool_entries("bad'quote.exe").is_err());
        assert!(build_git_external_tool_entries("$(whoami)/cleardiff").is_err());
        assert!(build_git_external_tool_entries("`id`/cleardiff").is_err());
    }

    #[test]
    fn repo_info_deserializes_legacy_json_without_stashes_or_conflicts() {
        let legacy_json = r#"{
            "repoRoot": "/tmp/repo",
            "currentBranch": "main",
            "headShortSha": "abc1234",
            "isDirty": false,
            "localBranches": ["main"],
            "remoteBranches": [],
            "tags": [],
            "commits": []
        }"#;
        let parsed: GitRepoInfo =
            serde_json::from_str(legacy_json).expect("deserialize legacy GitRepoInfo");
        assert!(parsed.stashes.is_empty());
        assert!(parsed.conflict_files.is_empty());
    }

    #[test]
    fn compares_single_commit_including_root_commit_and_reads_file_history_and_blame() {
        let repo = TempGitRepo::new();
        repo.write("README.md", "# Root\nLine 2\n");
        repo.write("src/old.rs", "pub fn alpha() -> i32 {\n    1\n}\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Root commit"]);
        let root_sha = repo.git(&["rev-parse", "HEAD"]);

        // Second commit modifies README.md, renames src/old.rs -> src/renamed.rs, adds src/extra.rs
        repo.write("README.md", "# Root\nLine 2 updated\nLine 3\n");
        repo.git(&["mv", "src/old.rs", "src/renamed.rs"]);
        repo.write("src/extra.rs", "pub fn extra() {}\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Second commit"]);
        let second_sha = repo.git(&["rev-parse", "HEAD"]);

        // 1. compare_git_commit on root commit (compares against empty tree SHA)
        let root_diff = compare_git_commit(repo.path(), &root_sha).expect("compare root commit");
        assert_eq!(root_diff.left_ref, GIT_EMPTY_TREE_SHA);
        assert_eq!(root_diff.right_ref, root_sha);
        assert_eq!(root_diff.stats.added, 2);
        assert_eq!(root_diff.stats.total_files, 2);
        assert_eq!(root_diff.commits.len(), 1);
        assert_eq!(root_diff.commits[0].subject, "Root commit");

        // Reading left side (empty tree) returns empty document cleanly, right side has content.
        let empty_left = read_git_file_content(repo.path(), &root_diff.left_ref, "README.md")
            .expect("read README from empty tree");
        assert!(empty_left.content.is_empty());
        let root_right = read_git_file_content(repo.path(), &root_diff.right_ref, "README.md")
            .expect("read README from root commit");
        assert!(root_right.content.contains("# Root"));

        // 2. compare_git_commit on child commit (<sha>^ vs <sha>)
        let second_diff =
            compare_git_commit(repo.path(), &second_sha).expect("compare second commit");
        assert_eq!(second_diff.left_ref, format!("{second_sha}^"));
        assert_eq!(second_diff.right_ref, second_sha);
        assert_eq!(second_diff.stats.modified, 1);
        assert_eq!(second_diff.stats.renamed, 1);
        assert_eq!(second_diff.stats.added, 1);
        assert_eq!(second_diff.commits.len(), 1);
        assert_eq!(second_diff.commits[0].subject, "Second commit");

        let parent_readme = read_git_file_content(repo.path(), &second_diff.left_ref, "README.md")
            .expect("read parent README");
        assert!(parent_readme.content.contains("Line 2\n"));
        assert!(compare_git_commit(repo.path(), REF_WORKING_TREE).is_err());
        assert!(compare_git_commit(repo.path(), "deadbeefdeadbeef").is_err());

        // 3. get_git_file_history follows renames
        let history =
            get_git_file_history(repo.path(), "src/renamed.rs", 10).expect("file history");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].subject, "Second commit");
        assert_eq!(history[1].subject, "Root commit");

        let limited =
            get_git_file_history(repo.path(), "src/renamed.rs", 1).expect("limited history");
        assert_eq!(limited.len(), 1);
        assert!(get_git_file_history(repo.path(), "src/renamed.rs", 0)
            .expect("zero max_count")
            .is_empty());
        assert!(get_git_file_history(repo.path(), "does/not/exist.rs", 10)
            .expect("missing file history")
            .is_empty());
        assert!(get_git_file_history(repo.path(), "../escape.rs", 10).is_err());

        // 4. get_git_file_blame on commit ref, WORKING_TREE, INDEX, and missing/untracked files
        let head_blame =
            get_git_file_blame(repo.path(), "HEAD", "README.md").expect("blame HEAD README");
        assert_eq!(head_blame.len(), 3);
        assert_eq!(head_blame[0].line_no, 1);
        assert_eq!(head_blame[0].hash, root_sha);
        assert_eq!(head_blame[0].short_hash, &root_sha[..7]);
        assert_eq!(head_blame[0].author, "ClearDiff Tester");
        assert_eq!(head_blame[0].summary, "Root commit");
        assert!(!head_blame[0].date.is_empty());
        assert_eq!(head_blame[1].line_no, 2);
        assert_eq!(head_blame[1].hash, second_sha);
        assert_eq!(head_blame[1].summary, "Second commit");

        let blame_json = serde_json::to_string(&head_blame[0]).expect("serialize GitBlameLine");
        assert!(blame_json.contains("\"lineNo\":1"));
        assert!(blame_json.contains("\"shortHash\""));

        // Edit README.md in working tree & stage a change to test WORKING_TREE and INDEX blame.
        repo.write("README.md", "# Root\nLine 2 staged\nLine 3\n");
        repo.git(&["add", "README.md"]);
        let idx_blame =
            get_git_file_blame(repo.path(), REF_INDEX, "README.md").expect("blame INDEX README");
        assert_eq!(idx_blame.len(), 3);
        assert_eq!(idx_blame[0].hash, root_sha);
        assert_eq!(idx_blame[1].short_hash, "0000000");

        repo.write(
            "README.md",
            "# Root\nLine 2 working\nLine 3\nLine 4 local\n",
        );
        let wt_blame = get_git_file_blame(repo.path(), REF_WORKING_TREE, "README.md")
            .expect("blame WT README");
        assert_eq!(wt_blame.len(), 4);
        assert_eq!(wt_blame[0].hash, root_sha);
        assert_eq!(wt_blame[3].line_no, 4);
        assert_eq!(wt_blame[3].short_hash, "0000000");

        // Untracked / missing file / empty tree return empty Vec cleanly.
        repo.write("untracked.txt", "local only\n");
        assert!(
            get_git_file_blame(repo.path(), REF_WORKING_TREE, "untracked.txt")
                .expect("blame untracked")
                .is_empty()
        );
        assert!(get_git_file_blame(repo.path(), &root_sha, "src/extra.rs")
            .expect("blame missing in ref")
            .is_empty());
        assert!(
            get_git_file_blame(repo.path(), GIT_EMPTY_TREE_SHA, "README.md")
                .expect("blame empty tree")
                .is_empty()
        );
    }

    #[test]
    fn inspects_stashes_and_reads_three_way_merge_conflict_stages() {
        let repo = TempGitRepo::new();
        repo.write("src/conflict.txt", "line 1\nbase line\nline 3\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Base commit"]);

        // Create a stash and verify inspect_git_repo parses it cleanly.
        repo.write("src/conflict.txt", "line 1\nstashed wip\nline 3\n");
        repo.git(&["stash", "push", "-m", "WIP stash preview"]);

        let info_with_stash = inspect_git_repo(repo.path()).expect("inspect repo with stash");
        assert_eq!(info_with_stash.stashes.len(), 1);
        assert_eq!(info_with_stash.stashes[0].reference, "stash@{0}");
        assert_eq!(info_with_stash.stashes[0].branch, "main");
        assert!(info_with_stash.stashes[0]
            .subject
            .contains("WIP stash preview"));
        assert!(!info_with_stash.stashes[0].date.is_empty());
        assert!(info_with_stash.conflict_files.is_empty());

        let repo_json = serde_json::to_string(&info_with_stash).expect("serialize GitRepoInfo");
        assert!(repo_json.contains("\"stashes\""));
        assert!(repo_json.contains("\"conflictFiles\""));

        // Stash ref works directly in compare_git_refs.
        let stash_diff =
            compare_git_refs(repo.path(), "HEAD", "stash@{0}").expect("compare HEAD vs stash");
        assert!(stash_diff
            .files
            .iter()
            .any(|f| f.path == "src/conflict.txt" && f.status == GitFileStatus::Modified));

        // Create a real 3-way modify/modify conflict AND an add/add conflict (no stage :1:).
        repo.git(&["checkout", "-b", "theirs-branch"]);
        repo.write("src/conflict.txt", "line 1\ntheirs line\nline 3\n");
        repo.write("add_add.txt", "theirs added\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Theirs changes"]);

        repo.git(&["checkout", "main"]);
        repo.write("src/conflict.txt", "line 1\nours line\nline 3\n");
        repo.write("add_add.txt", "ours added\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Ours changes"]);

        let merge_output = Command::new("git")
            .current_dir(repo.path())
            .args(["merge", "theirs-branch"])
            .output()
            .expect("spawn git merge");
        assert!(
            !merge_output.status.success(),
            "expected merge conflict when merging theirs-branch"
        );

        let info_conflict = inspect_git_repo(repo.path()).expect("inspect conflicted repo");
        assert!(info_conflict
            .conflict_files
            .contains(&"src/conflict.txt".to_string()));
        assert!(info_conflict
            .conflict_files
            .contains(&"add_add.txt".to_string()));

        // Verify :1: base, :2: ours, :3: theirs stages for modify/modify conflict.
        let stages = read_git_conflict_stages(repo.path(), "src/conflict.txt")
            .expect("read conflict stages");
        assert_eq!(stages.rel_path, "src/conflict.txt");
        assert!(stages.working_path.ends_with("conflict.txt"));
        assert!(Path::new(&stages.working_path).is_file());
        assert_eq!(stages.base_content, "line 1\nbase line\nline 3\n");
        assert_eq!(stages.ours_content, "line 1\nours line\nline 3\n");
        assert_eq!(stages.theirs_content, "line 1\ntheirs line\nline 3\n");

        let stages_json = serde_json::to_string(&stages).expect("serialize GitConflictStages");
        assert!(stages_json.contains("\"relPath\":\"src/conflict.txt\""));
        assert!(stages_json.contains("\"workingPath\""));
        assert!(stages_json.contains("\"baseContent\""));
        assert!(stages_json.contains("\"oursContent\""));
        assert!(stages_json.contains("\"theirsContent\""));

        // Verify add/add conflict where stage :1: is absent defaults base_content cleanly to "".
        let add_add_stages =
            read_git_conflict_stages(repo.path(), "add_add.txt").expect("read add/add stages");
        assert!(add_add_stages.base_content.is_empty());
        assert_eq!(add_add_stages.ours_content, "ours added\n");
        assert_eq!(add_add_stages.theirs_content, "theirs added\n");

        assert!(read_git_conflict_stages(repo.path(), "../escape.txt").is_err());
    }

    #[test]
    fn compares_branches_against_merge_base_three_dot() {
        let repo = TempGitRepo::new();
        repo.write("common.txt", "base common\n");
        repo.write("shared.txt", "base shared\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Base commit"]);
        let base_sha = repo.git(&["rev-parse", "HEAD"]);

        // Fork feature branch from base_sha and modify common.txt + add feature.txt
        repo.git(&["checkout", "-b", "feature/mb"]);
        repo.write("common.txt", "feature common\n");
        repo.write("feature.txt", "feature only\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Feature work"]);

        // Advance main independently (must NOT show up in three-dot `main...feature/mb`)
        repo.git(&["checkout", "main"]);
        repo.write("shared.txt", "main advanced\n");
        repo.write("main_only.txt", "added on main\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Main work"]);

        // 1. find_git_merge_base returns exact base_sha
        let mb = find_git_merge_base(repo.path(), "main", "feature/mb").expect("find merge base");
        assert_eq!(mb, base_sha);

        // 2. Two-dot compare sees all 4 files (including main's divergent edits)
        let two_dot = compare_git_refs(repo.path(), "main", "feature/mb").expect("two-dot compare");
        assert!(two_dot.merge_base.is_none());
        assert!(two_dot.requested_left_ref.is_none());
        assert_eq!(two_dot.stats.total_files, 4);

        // 3. Three-dot compare diffs from merge-base -> ONLY feature/mb's 2 files
        let three_dot = compare_git_refs_merge_base(repo.path(), "main", "feature/mb")
            .expect("three-dot compare");
        assert_eq!(three_dot.merge_base.as_deref(), Some(base_sha.as_str()));
        assert_eq!(three_dot.left_ref, base_sha);
        assert_eq!(three_dot.right_ref, "feature/mb");
        assert_eq!(three_dot.requested_left_ref.as_deref(), Some("main"));
        assert_eq!(three_dot.stats.total_files, 2);
        assert_eq!(three_dot.stats.added, 1);
        assert_eq!(three_dot.stats.modified, 1);
        assert!(three_dot.files.iter().any(|f| f.path == "common.txt"));
        assert!(three_dot.files.iter().any(|f| f.path == "feature.txt"));
        assert!(!three_dot.files.iter().any(|f| f.path == "main_only.txt"));
        assert!(!three_dot.files.iter().any(|f| f.path == "shared.txt"));
        assert_eq!(three_dot.commits.len(), 1);
        assert_eq!(three_dot.commits[0].subject, "Feature work");

        // Blob read via result.left_ref reads the merge-base version
        let left_doc = read_git_file_content(repo.path(), &three_dot.left_ref, "common.txt")
            .expect("read merge-base blob");
        assert_eq!(left_doc.content, "base common\n");

        // Serde camelCase + legacy deserialization without mergeBase/requestedLeftRef
        let json = serde_json::to_string(&three_dot).expect("serialize three-dot result");
        assert!(json.contains("\"mergeBase\""));
        assert!(json.contains("\"requestedLeftRef\":\"main\""));
        let legacy: GitCompareResult = serde_json::from_str(
            r#"{
                "repoRoot": "/tmp/r",
                "leftRef": "main",
                "rightRef": "HEAD",
                "files": [],
                "commits": [],
                "stats": {
                    "totalFiles": 0, "added": 0, "modified": 0, "deleted": 0,
                    "renamed": 0, "typeChanged": 0, "totalAdditions": 0, "totalDeletions": 0
                }
            }"#,
        )
        .expect("deserialize legacy GitCompareResult");
        assert!(legacy.merge_base.is_none());
        assert!(legacy.requested_left_ref.is_none());

        // HTML report includes three-dot title & merge-base short sha
        let html = export_git_diff_html(repo.path(), &three_dot);
        assert!(html.contains("main...feature/mb"));
        assert!(html.contains(&base_sha[..8]));

        // WORKING_TREE on right works (resolves merge-base against HEAD = feature/mb)
        repo.git(&["checkout", "feature/mb"]);
        repo.write("wt_extra.txt", "local change\n");
        let wt_mb = compare_git_refs_merge_base(repo.path(), "main", REF_WORKING_TREE)
            .expect("three-dot against WORKING_TREE");
        assert_eq!(wt_mb.merge_base.as_deref(), Some(base_sha.as_str()));
        assert!(wt_mb.files.iter().any(|f| f.path == "wt_extra.txt"));

        // Invalid left refs rejected; orphan branch with no common ancestor returns Err
        assert!(compare_git_refs_merge_base(repo.path(), REF_WORKING_TREE, "main").is_err());
        assert!(compare_git_refs_merge_base(repo.path(), GIT_EMPTY_TREE_SHA, "main").is_err());
        repo.git(&["checkout", "--orphan", "orphan-branch"]);
        repo.git(&["rm", "-rf", "."]);
        repo.write("orphan.txt", "alone\n");
        repo.git(&["add", "orphan.txt"]);
        repo.git(&["commit", "-m", "Orphan root"]);
        assert!(compare_git_refs_merge_base(repo.path(), "main", "orphan-branch").is_err());
    }

    #[test]
    fn searches_commits_by_message_author_and_hash_prefix() {
        let repo = TempGitRepo::new();
        repo.write("a.txt", "v1\n");
        repo.git(&["add", "."]);
        repo.git(&[
            "-c",
            "user.name=Alice Dev",
            "-c",
            "user.email=alice@example.com",
            "commit",
            "-m",
            "feat[v2]: initial parser setup",
        ]);
        let sha_alice = repo.git(&["rev-parse", "HEAD"]);

        repo.write("b.txt", "v2\n");
        repo.git(&["add", "."]);
        repo.git(&[
            "-c",
            "user.name=Bob Reviewer",
            "-c",
            "user.email=bob@example.com",
            "commit",
            "-m",
            "fix: handle --flag option safely",
        ]);
        let sha_bob = repo.git(&["rev-parse", "HEAD"]);

        // Commit on a side branch not reachable from main
        repo.git(&["checkout", "-b", "side-branch"]);
        repo.write("side.txt", "side\n");
        repo.git(&["add", "."]);
        repo.git(&[
            "-c",
            "user.name=Carol Ops",
            "-c",
            "user.email=carol@example.com",
            "commit",
            "-m",
            "chore: side branch telemetry",
        ]);
        repo.git(&["checkout", "main"]);

        // 1. Search by message (case-insensitive & fixed string with regex chars `[v2]`)
        let by_msg =
            search_git_commits(repo.path(), "FEAT[V2]", false, 50).expect("search message");
        assert_eq!(by_msg.len(), 1);
        assert_eq!(by_msg[0].hash, sha_alice);

        // 2. Search query starting with `-` (no flag injection)
        let by_dash =
            search_git_commits(repo.path(), "--flag", false, 50).expect("search dash query");
        assert_eq!(by_dash.len(), 1);
        assert_eq!(by_dash[0].hash, sha_bob);

        // 3. Search by author
        let by_author =
            search_git_commits(repo.path(), "bob reviewer", false, 50).expect("search author");
        assert_eq!(by_author.len(), 1);
        assert_eq!(by_author[0].hash, sha_bob);

        // 4. Search by hash prefix (7-char short hash and 5-char prefix)
        let by_hash =
            search_git_commits(repo.path(), &sha_alice[..7], false, 50).expect("search hash");
        assert_eq!(by_hash.len(), 1);
        assert_eq!(by_hash[0].hash, sha_alice);

        let by_short_hash =
            search_git_commits(repo.path(), &sha_bob[..5], false, 50).expect("search 5-char hash");
        assert_eq!(by_short_hash.len(), 1);
        assert_eq!(by_short_hash[0].hash, sha_bob);

        // 5. all_refs = false excludes side-branch; all_refs = true includes it
        let head_only =
            search_git_commits(repo.path(), "telemetry", false, 50).expect("head-only search");
        assert!(head_only.is_empty());
        let all_branches =
            search_git_commits(repo.path(), "telemetry", true, 50).expect("all-refs search");
        assert_eq!(all_branches.len(), 1);
        assert_eq!(all_branches[0].author, "Carol Ops");

        // 6. Empty query returns recent commits; max_count = 0 returns empty; control char rejected
        let all_head = search_git_commits(repo.path(), "", false, 10).expect("empty query");
        assert_eq!(all_head.len(), 2);
        assert!(search_git_commits(repo.path(), "feat", false, 0)
            .expect("zero max")
            .is_empty());
        assert!(search_git_commits(repo.path(), "bad\nquery", false, 10).is_err());
    }

    #[test]
    fn stages_and_unstages_single_files_and_rejects_unsafe_paths() {
        let repo = TempGitRepo::new();

        // Unborn HEAD: stage then unstage a file before first commit
        repo.write("first.txt", "hello\n");
        stage_git_file(repo.path(), "first.txt").expect("stage on unborn HEAD");
        let st = get_git_status_entries(repo.path()).expect("status unborn staged");
        assert!(st.iter().any(|e| e.path == "first.txt" && e.is_staged));
        unstage_git_file(repo.path(), "first.txt").expect("unstage on unborn HEAD");
        let st = get_git_status_entries(repo.path()).expect("status unborn unstaged");
        assert!(st.iter().any(|e| e.path == "first.txt" && e.is_untracked));
        assert_eq!(
            std::fs::read_to_string(repo.path().join("first.txt")).expect("read first.txt"),
            "hello\n"
        );

        // Create initial commit with tracked files + directory
        repo.write("src/app.rs", "fn main() {}\n");
        repo.write("drop_me.txt", "bye\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Init"]);

        // 1. Stage & unstage modified tracked file (working-tree edit must remain intact)
        repo.write("src/app.rs", "fn main() { println!(\"v2\"); }\n");
        stage_git_file(repo.path(), "src/app.rs").expect("stage modified");
        let entries = get_git_status_entries(repo.path()).expect("status after stage");
        let app_entry = entries
            .iter()
            .find(|e| e.path == "src/app.rs")
            .expect("app.rs entry");
        assert!(app_entry.is_staged);
        assert!(!app_entry.has_unstaged);

        // Edit again so both index and working tree differ
        repo.write("src/app.rs", "fn main() { println!(\"v3\"); }\n");
        let entries = get_git_status_entries(repo.path()).expect("status MM");
        let app_entry = entries
            .iter()
            .find(|e| e.path == "src/app.rs")
            .expect("app.rs MM entry");
        assert!(app_entry.is_staged && app_entry.has_unstaged);

        unstage_git_file(repo.path(), "src/app.rs").expect("unstage modified");
        let entries = get_git_status_entries(repo.path()).expect("status after unstage");
        let app_entry = entries
            .iter()
            .find(|e| e.path == "src/app.rs")
            .expect("app.rs unstaged entry");
        assert!(!app_entry.is_staged);
        assert!(app_entry.has_unstaged);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("src/app.rs")).expect("read app.rs"),
            "fn main() { println!(\"v3\"); }\n"
        );

        // 2. Stage & unstage untracked file (including leading-dash and UTF-8 Chinese filename)
        repo.write("-dash-file.txt", "dash content\n");
        repo.write("文档/说明.txt", "中文内容\n");
        stage_git_file(repo.path(), "-dash-file.txt").expect("stage dash file");
        stage_git_file(repo.path(), "文档/说明.txt").expect("stage utf8 file");
        let entries = get_git_status_entries(repo.path()).expect("status special staged");
        assert!(entries
            .iter()
            .any(|e| e.path == "-dash-file.txt" && e.is_staged));
        assert!(entries
            .iter()
            .any(|e| e.path == "文档/说明.txt" && e.is_staged));

        unstage_git_file(repo.path(), "-dash-file.txt").expect("unstage dash file");
        unstage_git_file(repo.path(), "文档/说明.txt").expect("unstage utf8 file");
        let entries = get_git_status_entries(repo.path()).expect("status special unstaged");
        assert!(entries
            .iter()
            .any(|e| e.path == "-dash-file.txt" && e.is_untracked));
        assert!(entries
            .iter()
            .any(|e| e.path == "文档/说明.txt" && e.is_untracked));

        // 3. Stage & unstage a deletion of a tracked file
        std::fs::remove_file(repo.path().join("drop_me.txt")).expect("delete tracked file");
        stage_git_file(repo.path(), "drop_me.txt").expect("stage deletion");
        let entries = get_git_status_entries(repo.path()).expect("status deleted staged");
        assert!(entries
            .iter()
            .any(|e| e.path == "drop_me.txt" && e.is_staged && e.index_status == "D"));
        unstage_git_file(repo.path(), "drop_me.txt").expect("unstage deletion");
        let entries = get_git_status_entries(repo.path()).expect("status deleted unstaged");
        assert!(entries
            .iter()
            .any(|e| e.path == "drop_me.txt" && !e.is_staged && e.has_unstaged));

        // 4. Reject traversal, absolute, drive-prefixed, .git, empty, directory, and missing paths
        for bad in [
            "",
            "../escape.txt",
            "src/../../escape.txt",
            "/etc/passwd",
            ".git",
            ".git/config",
            "src/.GIT/HEAD",
            "./src/app.rs",
            "src",
        ] {
            assert!(
                stage_git_file(repo.path(), bad).is_err(),
                "expected stage_git_file to reject {bad:?}"
            );
            assert!(
                unstage_git_file(repo.path(), bad).is_err(),
                "expected unstage_git_file to reject {bad:?}"
            );
        }
        #[cfg(target_os = "windows")]
        {
            assert!(stage_git_file(repo.path(), "D:secret.txt").is_err());
            assert!(unstage_git_file(repo.path(), "D:secret.txt").is_err());
        }
        assert!(stage_git_file(repo.path(), "does_not_exist.txt").is_err());
        assert!(unstage_git_file(repo.path(), "does_not_exist.txt").is_err());
    }

    #[test]
    fn external_tool_entries_terminate_flags_and_html_handles_multibyte_merge_base() {
        let entries = build_git_external_tool_entries("/usr/local/bin/cleardiff").unwrap();
        let diff_cmd = &entries[1].1;
        let merge_cmd = &entries[4].1;
        assert!(
            diff_cmd.contains(" -- \"$LOCAL\" \"$REMOTE\""),
            "difftool cmd must include -- terminator: {diff_cmd}"
        );
        assert!(
            merge_cmd.contains(" -- \"$LOCAL\" \"$REMOTE\" \"$BASE\" \"$MERGED\""),
            "mergetool cmd must include -- terminator: {merge_cmd}"
        );

        let fake_res = GitCompareResult {
            repo_root: "/tmp/repo".into(),
            left_ref: "main".into(),
            right_ref: "feat".into(),
            merge_base: Some("测试中文哈希值ABCDEF".into()),
            requested_left_ref: Some("main".into()),
            files: vec![],
            commits: vec![],
            stats: GitCompareStats {
                total_files: 0,
                modified: 0,
                added: 0,
                deleted: 0,
                renamed: 0,
                type_changed: 0,
                total_additions: 0,
                total_deletions: 0,
            },
        };
        let html = export_git_diff_html(Path::new("/tmp/repo"), &fake_res);
        assert!(html.contains("Merge-Base:") && html.contains("测试中文哈希值A"));
    }

    #[test]
    fn commits_staged_changes_stages_hunks_and_manages_stashes_safely() {
        let repo = TempGitRepo::new();
        repo.write(
            "demo.txt",
            "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8\n",
        );
        repo.git(&["add", "demo.txt"]);

        // 1. git_commit_staged with multiline message containing quotes and dash flags
        assert!(git_commit_staged(repo.path(), "   \n ", false).is_err());
        let commit1 = git_commit_staged(
            repo.path(),
            "feat: initial --safe \"commit\"\n\nBody line with `ticks` and 中文",
            false,
        )
        .expect("commit staged");
        assert_eq!(commit1.hash.len(), 40);
        assert_eq!(commit1.branch, "main");
        assert_eq!(commit1.summary, "feat: initial --safe \"commit\"");
        assert!(!commit1.amended);

        // Amend the commit message
        let amended = git_commit_staged(repo.path(), "feat: amended title", true)
            .expect("amend commit");
        assert!(amended.amended);
        assert_eq!(amended.summary, "feat: amended title");
        assert_ne!(amended.hash, commit1.hash);

        // 2. git_stage_hunk: stage only the first hunk, then reverse-unstage it
        repo.write(
            "demo.txt",
            "line 1 edited\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8 edited\n",
        );
        let single_hunk = "\
diff --git a/demo.txt b/demo.txt
--- a/demo.txt
+++ b/demo.txt
@@ -1 +1 @@
-line 1
+line 1 edited
";
        git_stage_hunk(repo.path(), single_hunk, false).expect("stage single hunk");
        let staged_doc =
            read_git_file_content(repo.path(), REF_INDEX, "demo.txt").expect("read index");
        assert!(staged_doc.content.contains("line 1 edited"));
        assert!(!staged_doc.content.contains("line 8 edited"));

        // Reverse unstage that hunk
        git_stage_hunk(repo.path(), single_hunk, true).expect("reverse unstage hunk");
        let unstaged_doc =
            read_git_file_content(repo.path(), REF_INDEX, "demo.txt").expect("read index after reverse");
        assert!(!unstaged_doc.content.contains("line 1 edited"));

        // Reject unsafe patch headers attempting traversal or .git modification
        let bad_patch = "--- a/../escape.txt\n+++ b/../escape.txt\n@@ -1 +1 @@\n-a\n+b\n";
        assert!(git_stage_hunk(repo.path(), bad_patch, false).is_err());
        let bad_git_patch = "--- a/.git/config\n+++ b/.git/config\n@@ -1 +1 @@\n-a\n+b\n";
        assert!(git_stage_hunk(repo.path(), bad_git_patch, false).is_err());

        // 3. Stash push (including untracked), apply, drop, push + pop, and strict stash_ref validation
        repo.write("untracked_wip.txt", "wip untracked\n");
        let push_msg = git_stash_push(repo.path(), Some("my wip stash"), true)
            .expect("stash push with untracked");
        assert!(!push_msg.is_empty());
        assert!(!repo.path().join("untracked_wip.txt").exists());

        for bad_ref in [
            "",
            "HEAD",
            "stash@{-1}",
            "stash@{0};rm -rf /",
            "--all",
            "stash@{abc}",
            "stash@{0} extra",
        ] {
            assert!(git_stash_apply(repo.path(), bad_ref).is_err());
            assert!(git_stash_pop(repo.path(), bad_ref).is_err());
            assert!(git_stash_drop(repo.path(), bad_ref).is_err());
        }

        git_stash_apply(repo.path(), "stash@{0}").expect("stash apply");
        assert!(repo.path().join("untracked_wip.txt").is_file());
        git_stash_drop(repo.path(), "stash@{0}").expect("stash drop");

        let info_after_drop = inspect_git_repo(repo.path()).expect("inspect after drop");
        assert!(info_after_drop.stashes.is_empty());

        // Push again and pop
        git_stash_push(repo.path(), None, true).expect("second stash push");
        git_stash_pop(repo.path(), "stash@{0}").expect("stash pop");
        assert!(repo.path().join("untracked_wip.txt").is_file());
        let info_after_pop = inspect_git_repo(repo.path()).expect("inspect after pop");
        assert!(info_after_pop.stashes.is_empty());
    }

    #[test]
    fn detects_lfs_pointers_in_compare_git_refs_and_parses_submodules() {
        let repo = TempGitRepo::new();
        let lfs_body = "\
version https://git-lfs.github.com/spec/v1
oid sha256:4d7a214614ab2935c943f9e0ff69d22eadbb8f32b1258daaa5e2ca24d17e2393
size 123456
";
        let ptr = parse_git_lfs_pointer(lfs_body.as_bytes()).expect("parse lfs pointer");
        assert_eq!(
            ptr.oid,
            "sha256:4d7a214614ab2935c943f9e0ff69d22eadbb8f32b1258daaa5e2ca24d17e2393"
        );
        assert_eq!(ptr.size, 123_456);
        assert!(parse_git_lfs_pointer(b"normal text file\n").is_none());

        repo.write("plain.txt", "hello\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Base"]);

        repo.write("assets/weights.bin", lfs_body);
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Add LFS pointer"]);

        let cmp = compare_git_refs(repo.path(), "HEAD~1", "HEAD").expect("compare LFS commit");
        let lfs_file = cmp
            .files
            .iter()
            .find(|f| f.path == "assets/weights.bin")
            .expect("lfs file in diff");
        assert!(lfs_file.is_lfs_pointer);
        assert_eq!(lfs_file.lfs_oid.as_deref(), Some(ptr.oid.as_str()));
        assert_eq!(lfs_file.lfs_size, Some(123_456));

        // Submodule status parser covers all four status prefixes
        let sample = concat!(
            " 0123456789abcdef0123456789abcdef01234567 libs/clean (v1.2.3)\n",
            "-fedcba9876543210fedcba9876543210fedcba98 libs/uninit\n",
            "+1111111111111111111111111111111111111111 libs/dirty (heads/dev)\n",
            "U2222222222222222222222222222222222222222 libs/conflict\n",
        );
        let subs = repo::parse_submodule_status(sample);
        assert_eq!(subs.len(), 4);
        assert_eq!(subs[0].status, "clean");
        assert_eq!(subs[0].path, "libs/clean");
        assert_eq!(subs[0].describe.as_deref(), Some("v1.2.3"));
        assert_eq!(subs[1].status, "uninitialized");
        assert_eq!(subs[1].describe, None);
        assert_eq!(subs[2].status, "modified");
        assert_eq!(subs[2].describe.as_deref(), Some("heads/dev"));
        assert_eq!(subs[3].status, "conflict");

        // Repo without submodules returns empty list cleanly
        assert!(git_list_submodules(repo.path()).unwrap().is_empty());
    }

    #[test]
    fn creates_switches_and_deletes_branches_safely() {
        let repo = TempGitRepo::new();
        repo.write("README.md", "# Main\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Initial commit"]);

        // 1. Create branch without checkout
        let created = git_create_branch(repo.path(), "feature/alpha", None, false)
            .expect("create feature/alpha");
        assert!(created.ok);
        assert!(!created.has_conflicts);
        let json = serde_json::to_string(&created).expect("serialize GitActionResult");
        assert!(json.contains("\"ok\":true"));
        assert!(json.contains("\"hasConflicts\":false"));
        assert_eq!(inspect_git_repo(repo.path()).unwrap().current_branch, "main");

        // 2. Create branch from explicit start_point with checkout
        let switched_new = git_create_branch(repo.path(), "feature/beta", Some("HEAD"), true)
            .expect("create and checkout feature/beta");
        assert!(switched_new.ok);
        assert_eq!(
            inspect_git_repo(repo.path()).unwrap().current_branch,
            "feature/beta"
        );

        // Add an unmerged commit on feature/beta
        repo.write("beta.txt", "beta work\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Beta unmerged commit"]);

        // 3. Switch back to main
        let back = git_switch_branch(repo.path(), "main").expect("switch to main");
        assert!(back.ok);
        assert_eq!(inspect_git_repo(repo.path()).unwrap().current_branch, "main");

        // 4. Safe delete (-d) refuses unmerged branch; force delete (-D) succeeds
        let safe_del = git_delete_branch(repo.path(), "feature/beta", false)
            .expect("safe delete unmerged returns structured result");
        assert!(!safe_del.ok);
        assert!(!safe_del.has_conflicts);
        assert!(inspect_git_repo(repo.path())
            .unwrap()
            .local_branches
            .contains(&"feature/beta".to_string()));

        let force_del =
            git_delete_branch(repo.path(), "feature/beta", true).expect("force delete beta");
        assert!(force_del.ok);
        assert!(!inspect_git_repo(repo.path())
            .unwrap()
            .local_branches
            .contains(&"feature/beta".to_string()));

        // Safe delete succeeds on merged feature/alpha
        let alpha_del =
            git_delete_branch(repo.path(), "feature/alpha", false).expect("safe delete alpha");
        assert!(alpha_del.ok);

        // 5. Reject unsafe / flag-injection branch names & start points
        for bad in ["-b", "--detach", "HEAD", REF_WORKING_TREE, "a..b", "bad name"] {
            assert!(git_create_branch(repo.path(), bad, None, false).is_err());
            assert!(git_switch_branch(repo.path(), bad).is_err());
            assert!(git_delete_branch(repo.path(), bad, false).is_err());
        }
        assert!(git_create_branch(repo.path(), "ok-name", Some("--orphan"), true).is_err());
        assert!(git_create_branch(repo.path(), "ok-name", Some(REF_WORKING_TREE), false).is_err());
    }

    #[test]
    fn merges_detects_conflicts_marks_resolved_aborts_and_cherry_picks() {
        let repo = TempGitRepo::new();
        repo.write("shared.txt", "line 1\nbase\nline 3\n");
        repo.write("second.txt", "second base\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Base commit"]);

        // Clean branch for --no-ff merge
        git_create_branch(repo.path(), "feat/clean", None, true).expect("create feat/clean");
        repo.write("clean.txt", "clean feature\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Add clean.txt"]);

        // Conflicting branch (modifies both shared.txt and second.txt)
        git_create_branch(repo.path(), "feat/conflict", Some("main"), true)
            .expect("create feat/conflict");
        repo.write("shared.txt", "line 1\ntheirs\nline 3\n");
        repo.write("second.txt", "second theirs\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Theirs conflicting edit"]);

        // Branch with one clean cherry-pickable commit and one conflicting commit
        git_create_branch(repo.path(), "feat/pick", Some("main"), true).expect("create feat/pick");
        repo.write("picked.txt", "cherry picked file\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Clean cherry-pick commit"]);
        let clean_pick_sha = repo.git(&["rev-parse", "HEAD"]);

        repo.write("shared.txt", "line 1\npick conflict\nline 3\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Conflicting cherry-pick commit"]);
        let conflict_pick_sha = repo.git(&["rev-parse", "HEAD"]);

        // Advance main so shared.txt and second.txt diverge
        git_switch_branch(repo.path(), "main").expect("switch main");
        repo.write("shared.txt", "line 1\nours\nline 3\n");
        repo.write("second.txt", "second ours\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Main divergent edit"]);

        // 1. Clean --no-ff merge creates a true 2-parent merge commit
        let clean_merge =
            git_merge_branch(repo.path(), "feat/clean", true).expect("merge feat/clean --no-ff");
        assert!(clean_merge.ok);
        assert!(!clean_merge.has_conflicts);
        assert!(repo.path().join("clean.txt").is_file());
        let parents = repo.git(&["rev-list", "--parents", "-n", "1", "HEAD"]);
        assert_eq!(parents.split_whitespace().count(), 3);

        // 2. Conflicting merge sets has_conflicts = true cleanly
        let bad_merge =
            git_merge_branch(repo.path(), "feat/conflict", false).expect("merge with conflicts");
        assert!(!bad_merge.ok);
        assert!(bad_merge.has_conflicts);

        // Reject path traversal / .git paths on git_mark_conflict_resolved
        assert!(git_mark_conflict_resolved(repo.path(), "../escape.txt").is_err());
        assert!(git_mark_conflict_resolved(repo.path(), ".git/config").is_err());

        // Resolve first file only -> ok=true, but has_conflicts remains true for second.txt
        repo.write("shared.txt", "line 1\nresolved both\nline 3\n");
        let resolved_one = git_mark_conflict_resolved(repo.path(), "shared.txt")
            .expect("mark shared.txt resolved");
        assert!(resolved_one.ok);
        assert!(resolved_one.has_conflicts);

        // Abort merge restores clean pre-merge working tree
        let aborted = git_abort_merge(repo.path()).expect("abort merge");
        assert!(aborted.ok);
        assert!(!aborted.has_conflicts);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("shared.txt")).unwrap(),
            "line 1\nours\nline 3\n"
        );

        // Re-merge and resolve BOTH files -> has_conflicts becomes false
        let bad_merge2 =
            git_merge_branch(repo.path(), "feat/conflict", false).expect("second conflict merge");
        assert!(bad_merge2.has_conflicts);
        repo.write("shared.txt", "line 1\nmerged final\nline 3\n");
        repo.write("second.txt", "second final\n");
        assert!(git_mark_conflict_resolved(repo.path(), "shared.txt").unwrap().has_conflicts);
        let resolved_all = git_mark_conflict_resolved(repo.path(), "second.txt")
            .expect("mark second.txt resolved");
        assert!(resolved_all.ok);
        assert!(!resolved_all.has_conflicts);
        git_commit_staged(repo.path(), "Merge feat/conflict resolved", false)
            .expect("commit resolved merge");

        // 3. Cherry-pick clean commit succeeds
        let picked_ok =
            git_cherry_pick(repo.path(), &clean_pick_sha).expect("cherry-pick clean commit");
        assert!(picked_ok.ok);
        assert!(!picked_ok.has_conflicts);
        assert!(repo.path().join("picked.txt").is_file());

        // 4. Cherry-pick conflicting commit sets has_conflicts = true cleanly
        let picked_conflict = git_cherry_pick(repo.path(), &conflict_pick_sha)
            .expect("cherry-pick conflicting commit");
        assert!(!picked_conflict.ok);
        assert!(picked_conflict.has_conflicts);

        // Resolve cherry-pick conflict via git_mark_conflict_resolved
        repo.write("shared.txt", "line 1\ncherry resolved\nline 3\n");
        let cp_resolved = git_mark_conflict_resolved(repo.path(), "shared.txt")
            .expect("resolve cherry-pick conflict");
        assert!(cp_resolved.ok);
        assert!(!cp_resolved.has_conflicts);

        // Reject invalid commit refs / merge refs
        assert!(git_cherry_pick(repo.path(), "deadbeefdeadbeef").is_err());
        assert!(git_cherry_pick(repo.path(), REF_WORKING_TREE).is_err());
        assert!(git_merge_branch(repo.path(), "--abort", false).is_err());
    }

    #[test]
    fn syncs_with_local_bare_remote_push_fetch_and_pull_round_trip() {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let bare_dir = std::env::temp_dir().join(format!(
            "cleardiff_git_bare_remote_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&bare_dir);
        std::fs::create_dir_all(&bare_dir).expect("create bare remote dir");

        let bare_init = Command::new("git")
            .current_dir(&bare_dir)
            .args(["init", "--bare"])
            .output()
            .expect("init bare remote");
        assert!(bare_init.status.success());

        let work_a = TempGitRepo::new();
        let work_b = TempGitRepo::new();
        let bare_str = bare_dir.to_string_lossy().to_string();

        work_a.git(&["remote", "add", "origin", &bare_str]);
        work_b.git(&["remote", "add", "origin", &bare_str]);

        // 1. work_a commits & pushes main with --set-upstream
        work_a.write("hello.txt", "from repo A\n");
        work_a.git(&["add", "."]);
        work_a.git(&["commit", "-m", "Initial from A"]);

        let push_a = git_push_remote(work_a.path(), Some("origin"), Some("main"), true)
            .expect("push initial main from A");
        assert!(push_a.ok, "push_a failed: {}", push_a.stderr);
        assert!(!push_a.has_conflicts);

        // Also push a temporary branch to test `git fetch --prune`
        git_create_branch(work_a.path(), "temp-branch", None, false).expect("create temp-branch");
        let push_tmp = git_push_remote(work_a.path(), Some("origin"), Some("temp-branch"), false)
            .expect("push temp-branch");
        assert!(push_tmp.ok);

        // 2. work_b fetches & pulls main from bare remote
        let fetch_b = git_fetch_remote(work_b.path(), Some("origin"), true).expect("fetch in B");
        assert!(fetch_b.ok);
        assert!(inspect_git_repo(work_b.path())
            .unwrap()
            .remote_branches
            .contains(&"origin/temp-branch".to_string()));

        let pull_b = git_pull_remote(work_b.path(), Some("origin"), Some("main"), false)
            .expect("pull main in B");
        assert!(pull_b.ok, "pull_b failed: {}", pull_b.stderr);
        assert!(!pull_b.has_conflicts);
        assert_eq!(
            std::fs::read_to_string(work_b.path().join("hello.txt")).unwrap(),
            "from repo A\n"
        );

        // 3. work_b commits & pushes back to bare remote
        work_b.write("from_b.txt", "added in B\n");
        work_b.git(&["add", "."]);
        work_b.git(&["commit", "-m", "Commit from B"]);
        let push_b = git_push_remote(work_b.path(), Some("origin"), Some("main"), true)
            .expect("push from B");
        assert!(push_b.ok, "push_b failed: {}", push_b.stderr);

        // Delete temp-branch on bare remote via work_a, then verify prune on work_b
        work_a.git(&["push", "origin", "--delete", "temp-branch"]);
        let fetch_prune_b =
            git_fetch_remote(work_b.path(), Some("origin"), true).expect("fetch --prune in B");
        assert!(fetch_prune_b.ok);
        assert!(!inspect_git_repo(work_b.path())
            .unwrap()
            .remote_branches
            .contains(&"origin/temp-branch".to_string()));

        // 4. work_a adds a local commit on a separate file and pulls with rebase = true
        work_a.write("from_a.txt", "added in A\n");
        work_a.git(&["add", "."]);
        work_a.git(&["commit", "-m", "Divergent commit from A"]);

        let fetch_a = git_fetch_remote(work_a.path(), None, true).expect("fetch default remote");
        assert!(fetch_a.ok);

        let pull_rebase_a = git_pull_remote(work_a.path(), Some("origin"), Some("main"), true)
            .expect("pull --rebase in A");
        assert!(
            pull_rebase_a.ok,
            "pull --rebase failed: {}",
            pull_rebase_a.stderr
        );
        assert!(!pull_rebase_a.has_conflicts);
        assert!(work_a.path().join("from_a.txt").is_file());
        assert!(work_a.path().join("from_b.txt").is_file());

        // 5. Reject unsafe remote/branch inputs (URLs with credentials or flag injection)
        assert!(git_fetch_remote(
            work_a.path(),
            Some("https://user:pass@example.com/repo.git"),
            false
        )
        .is_err());
        assert!(git_push_remote(work_a.path(), Some("--delete"), Some("main"), false).is_err());
        assert!(git_pull_remote(work_a.path(), Some("origin"), Some("--rebase"), false).is_err());

        let _ = std::fs::remove_dir_all(&bare_dir);
    }

    #[test]
    fn populates_commit_graph_parents_and_ref_decorations_in_cli_and_fallback() {
        let repo = TempGitRepo::new();

        // 1. Root commit with lightweight and annotated tags
        repo.write("base.txt", "root\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Root commit"]);
        let root_sha = repo.git(&["rev-parse", "HEAD"]);
        repo.git(&["tag", "v1.0.0"]);
        repo.git(&["tag", "-a", "v1.0.0-ann", "-m", "Annotated v1.0.0"]);

        // 2. Divergent feature branch
        repo.git(&["checkout", "-b", "feat/graph"]);
        repo.write("feat.txt", "feature work\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Feature graph commit"]);
        let feat_sha = repo.git(&["rev-parse", "HEAD"]);

        // 3. Divergent main commit + simulated remote ref origin/main
        repo.git(&["checkout", "main"]);
        repo.write("main.txt", "main work\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Main graph commit"]);
        let main_sha = repo.git(&["rev-parse", "HEAD"]);
        repo.git(&["update-ref", "refs/remotes/origin/main", &main_sha]);

        // 4. Real 2-parent --no-ff merge commit on main
        repo.git(&[
            "merge",
            "--no-ff",
            "feat/graph",
            "-m",
            "Merge feat/graph into main",
        ]);
        let merge_sha = repo.git(&["rev-parse", "HEAD"]);

        // Verify both CLI inspect_git_repo and pure_git_fallback::inspect_repo_fallback!
        for (label, info) in [
            ("cli", inspect_git_repo(repo.path()).expect("cli inspect")),
            (
                "fallback",
                inspect_repo_fallback(repo.path()).expect("fallback inspect"),
            ),
        ] {
            assert_eq!(info.commits.len(), 4, "{label}: expected 4 graph commits");

            let merge_c = info
                .commits
                .iter()
                .find(|c| c.hash == merge_sha)
                .expect("merge commit");
            assert_eq!(
                merge_c.parents,
                vec![main_sha.clone(), feat_sha.clone()],
                "{label}: merge commit must preserve parent order [first, second]"
            );
            assert!(
                merge_c.refs.contains(&"HEAD -> main".to_string()),
                "{label}: expected HEAD -> main on merge commit, got {:?}",
                merge_c.refs
            );

            let main_c = info
                .commits
                .iter()
                .find(|c| c.hash == main_sha)
                .expect("main commit");
            assert_eq!(main_c.parents, vec![root_sha.clone()], "{label}: main parent");
            assert!(
                main_c.refs.contains(&"origin/main".to_string()),
                "{label}: expected origin/main on main commit, got {:?}",
                main_c.refs
            );

            let feat_c = info
                .commits
                .iter()
                .find(|c| c.hash == feat_sha)
                .expect("feat commit");
            assert_eq!(feat_c.parents, vec![root_sha.clone()], "{label}: feat parent");
            assert!(
                feat_c.refs.contains(&"feat/graph".to_string()),
                "{label}: expected feat/graph on feature commit, got {:?}",
                feat_c.refs
            );

            let root_c = info
                .commits
                .iter()
                .find(|c| c.hash == root_sha)
                .expect("root commit");
            assert!(root_c.parents.is_empty(), "{label}: root has 0 parents");
            assert!(
                root_c.refs.contains(&"tag: v1.0.0".to_string()),
                "{label}: expected lightweight tag on root, got {:?}",
                root_c.refs
            );
            assert!(
                root_c.refs.contains(&"tag: v1.0.0-ann".to_string()),
                "{label}: expected annotated tag on root, got {:?}",
                root_c.refs
            );
        }

        // Verify search_git_commits populates parents & refs too
        let found_merge = search_git_commits(repo.path(), "Merge feat/graph", false, 10)
            .expect("search merge commit");
        assert_eq!(found_merge.len(), 1);
        assert_eq!(found_merge[0].hash, merge_sha);
        assert_eq!(found_merge[0].parents, vec![main_sha.clone(), feat_sha.clone()]);
        assert!(found_merge[0].refs.contains(&"HEAD -> main".to_string()));

        let found_by_hash =
            search_git_commits(repo.path(), &root_sha[..7], false, 10).expect("search root hash");
        assert_eq!(found_by_hash.len(), 1);
        assert!(found_by_hash[0].parents.is_empty());
        assert!(found_by_hash[0].refs.contains(&"tag: v1.0.0".to_string()));

        // Verify detached HEAD decoration in both CLI and fallback
        repo.git(&["checkout", "--detach", &feat_sha]);
        let cli_det = inspect_git_repo(repo.path()).expect("cli detached");
        let fb_det = inspect_repo_fallback(repo.path()).expect("fallback detached");
        for (label, info) in [("cli_detached", cli_det), ("fb_detached", fb_det)] {
            let head_c = info
                .commits
                .iter()
                .find(|c| c.hash == feat_sha)
                .expect("detached head commit");
            assert!(
                head_c.refs.contains(&"HEAD".to_string()),
                "{label}: expected HEAD decoration, got {:?}",
                head_c.refs
            );
            assert!(
                head_c.refs.contains(&"feat/graph".to_string()),
                "{label}: expected feat/graph decoration, got {:?}",
                head_c.refs
            );
        }

        // Verify camelCase serialization and legacy deserialization without parents/refs
        let json = serde_json::to_string(&found_merge[0]).expect("serialize GitCommitInfo");
        assert!(json.contains("\"parents\""));
        assert!(json.contains("\"refs\""));
        let legacy: GitCommitInfo = serde_json::from_str(
            r#"{
                "hash": "0123456789abcdef0123456789abcdef01234567",
                "shortHash": "0123456",
                "author": "Legacy",
                "date": "2026-01-01 00:00",
                "subject": "Old payload"
            }"#,
        )
        .expect("deserialize legacy GitCommitInfo");
        assert!(legacy.parents.is_empty());
        assert!(legacy.refs.is_empty());
    }

    #[test]
    fn amends_head_commit_lists_reflog_and_lists_worktrees() {
        let repo = TempGitRepo::new();
        let repo_str = repo.path().to_string_lossy().to_string();

        // Empty repo: amend fails cleanly, reflog returns empty Vec
        assert!(git_commit_amend(&repo_str, Some("nope"), false).is_err());
        assert!(git_list_reflog(&repo_str, 10).unwrap().is_empty());

        repo.write("a.txt", "v1\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Initial v1"]);
        let sha1 = repo.git(&["rev-parse", "HEAD"]);

        // 1. Amend with no_edit = true keeps message while folding staged change
        repo.write("a.txt", "v1 plus extra\n");
        repo.git(&["add", "a.txt"]);
        let amended_no_edit = git_commit_amend(&repo_str, None, true).expect("amend --no-edit");
        assert!(amended_no_edit.ok);
        assert!(!amended_no_edit.has_conflicts);
        let sha2 = repo.git(&["rev-parse", "HEAD"]);
        assert_ne!(sha1, sha2);
        assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "Initial v1");

        // 2. Amend with explicit message (no_edit = false) replaces commit subject
        assert!(git_commit_amend(&repo_str, Some("   "), false).is_err());
        assert!(git_commit_amend(&repo_str, None, false).is_err());
        let amended_msg = git_commit_amend(&repo_str, Some("feat: amended title v1.12"), false)
            .expect("amend with message");
        assert!(amended_msg.ok);
        assert_eq!(
            repo.git(&["log", "-1", "--format=%s"]),
            "feat: amended title v1.12"
        );

        // 3. Reflog captures initial commit + both amends
        let reflog = git_list_reflog(&repo_str, 20).expect("list reflog");
        assert!(reflog.len() >= 3);
        assert_eq!(reflog[0].selector, "HEAD@{0}");
        assert!(reflog[0].action.contains("amend"));
        assert!(reflog[0].message.contains("feat: amended title v1.12"));
        assert!(!reflog[0].date.is_empty());
        assert!(git_list_reflog(&repo_str, 0).unwrap().is_empty());
        assert_eq!(git_list_reflog(&repo_str, 2).unwrap().len(), 2);

        let reflog_json = serde_json::to_string(&reflog[0]).expect("serialize GitReflogEntry");
        assert!(reflog_json.contains("\"shortHash\""));
        assert!(reflog_json.contains("\"selector\":\"HEAD@{0}\""));

        // 4. Worktrees: main + linked branch worktree + detached locked worktree
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let wt_branch_dir = std::env::temp_dir().join(format!(
            "cleardiff_wt_branch_{}_{}",
            std::process::id(),
            seq
        ));
        let wt_det_dir = std::env::temp_dir().join(format!(
            "cleardiff_wt_det_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&wt_branch_dir);
        let _ = std::fs::remove_dir_all(&wt_det_dir);

        repo.git(&[
            "worktree",
            "add",
            "-b",
            "wt/linked",
            &wt_branch_dir.to_string_lossy(),
        ]);
        repo.git(&[
            "worktree",
            "add",
            "--detach",
            "--lock",
            &wt_det_dir.to_string_lossy(),
            "HEAD",
        ]);

        let worktrees = git_list_worktrees(&repo_str).expect("list worktrees");
        assert_eq!(worktrees.len(), 3);
        assert!(worktrees
            .iter()
            .any(|w| w.branch.as_deref() == Some("main") && !w.detached && !w.locked && !w.bare));
        assert!(worktrees
            .iter()
            .any(|w| w.branch.as_deref() == Some("wt/linked") && !w.detached));
        assert!(worktrees
            .iter()
            .any(|w| w.detached && w.locked && w.branch.is_none()));

        let wt_json = serde_json::to_string(&worktrees[0]).expect("serialize GitWorktreeEntry");
        assert!(wt_json.contains("\"detached\""));
        assert!(wt_json.contains("\"locked\""));

        // Cleanup worktrees cleanly
        let _ = Command::new("git")
            .current_dir(repo.path())
            .args(["worktree", "unlock", &wt_det_dir.to_string_lossy()])
            .output();
        let _ = Command::new("git")
            .current_dir(repo.path())
            .args(["worktree", "remove", "--force", &wt_det_dir.to_string_lossy()])
            .output();
        let _ = Command::new("git")
            .current_dir(repo.path())
            .args([
                "worktree",
                "remove",
                "--force",
                &wt_branch_dir.to_string_lossy(),
            ])
            .output();
        let _ = std::fs::remove_dir_all(&wt_branch_dir);
        let _ = std::fs::remove_dir_all(&wt_det_dir);
    }

    #[test]
    fn previews_and_runs_interactive_rebase_with_reword_squash_fixup_drop_abort_and_continue() {
        let repo = TempGitRepo::new();
        let repo_str = repo.path().to_string_lossy().to_string();

        repo.write("base.txt", "base\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Base commit"]);
        let base_sha = repo.git(&["rev-parse", "HEAD"]);

        repo.write("c1.txt", "commit 1\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Commit 1"]);

        repo.write("c2.txt", "commit 2\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Commit 2 fixup"]);

        repo.write("c3.txt", "commit 3 drop me\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Commit 3 drop"]);

        repo.write("c4.txt", "commit 4\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Commit 4 original"]);

        repo.write("c5.txt", "commit 5\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Commit 5 squash"]);

        // 1. Preview returns 5 commits in chronological order (oldest first)
        let preview = git_rebase_todo_preview(&repo_str, &base_sha).expect("preview rebase");
        assert_eq!(preview.len(), 5);
        assert_eq!(preview[0].subject, "Commit 1");
        assert_eq!(preview[0].action, "pick");
        assert_eq!(preview[4].subject, "Commit 5 squash");

        // 2. Reject dangerous/invalid rebase actions & invalid refs
        assert!(git_run_interactive_rebase(
            &repo_str,
            &base_sha,
            &[GitRebaseStep {
                action: "exec".into(),
                hash: preview[0].hash.clone(),
                subject: "id".into(),
            }]
        )
        .is_err());
        assert!(git_run_interactive_rebase(
            &repo_str,
            &base_sha,
            &[GitRebaseStep {
                action: "squash".into(),
                hash: preview[0].hash.clone(),
                subject: "bad first squash".into(),
            }]
        )
        .is_err());
        assert!(git_run_interactive_rebase(&repo_str, "--exec=evil", &preview).is_err());

        // 3. Run real interactive rebase combining pick + fixup + drop + reword + squash
        let plan = vec![
            GitRebaseStep {
                action: "pick".into(),
                hash: preview[0].hash.clone(),
                subject: preview[0].subject.clone(),
            },
            GitRebaseStep {
                action: "fixup".into(),
                hash: preview[1].hash.clone(),
                subject: preview[1].subject.clone(),
            },
            GitRebaseStep {
                action: "drop".into(),
                hash: preview[2].hash.clone(),
                subject: preview[2].subject.clone(),
            },
            GitRebaseStep {
                action: "reword".into(),
                hash: preview[3].hash.clone(),
                subject: "feat: reworded commit 4".into(),
            },
            GitRebaseStep {
                action: "squash".into(),
                hash: preview[4].hash.clone(),
                subject: preview[4].subject.clone(),
            },
        ];

        let res = git_run_interactive_rebase(&repo_str, &base_sha, &plan)
            .expect("run interactive rebase");
        assert!(res.ok, "interactive rebase failed: {}", res.stderr);
        assert!(!res.has_conflicts);

        // Verify resulting history: Base -> Commit 1 (with c1+c2) -> Reworded+Squashed (with c4+c5); c3 dropped!
        let remaining = git_rebase_todo_preview(&repo_str, &base_sha).expect("preview after");
        assert_eq!(remaining.len(), 2);
        assert_eq!(remaining[0].subject, "Commit 1");
        assert_eq!(remaining[1].subject, "feat: reworded commit 4");
        assert!(repo.path().join("c1.txt").is_file());
        assert!(repo.path().join("c2.txt").is_file());
        assert!(!repo.path().join("c3.txt").exists());
        assert!(repo.path().join("c4.txt").is_file());
        assert!(repo.path().join("c5.txt").is_file());

        // 4. Conflict scenario -> abort, then conflict -> resolve -> continue
        repo.git(&["checkout", "-b", "rebase-conflict-branch"]);
        repo.write("shared_rb.txt", "branch change\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Branch edit on shared_rb"]);
        let branch_steps = git_rebase_todo_preview(&repo_str, "main").expect("branch preview");
        assert_eq!(branch_steps.len(), 1);

        repo.git(&["checkout", "main"]);
        repo.write("shared_rb.txt", "main change\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Main edit on shared_rb"]);

        repo.git(&["checkout", "rebase-conflict-branch"]);
        let conflict_res =
            git_run_interactive_rebase(&repo_str, "main", &branch_steps).expect("conflict rebase");
        assert!(!conflict_res.ok);
        assert!(conflict_res.has_conflicts);

        // Abort restores pre-rebase state
        let aborted = git_abort_rebase(&repo_str).expect("abort rebase");
        assert!(aborted.ok);
        assert!(!aborted.has_conflicts);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("shared_rb.txt")).unwrap(),
            "branch change\n"
        );

        // Re-run, resolve conflict, and continue non-interactively
        let conflict_res2 =
            git_run_interactive_rebase(&repo_str, "main", &branch_steps).expect("conflict rebase 2");
        assert!(conflict_res2.has_conflicts);
        repo.write("shared_rb.txt", "resolved rebase line\n");
        git_mark_conflict_resolved(repo.path(), "shared_rb.txt").expect("stage resolved");
        let cont = git_continue_rebase(&repo_str).expect("continue rebase");
        assert!(cont.ok, "continue rebase failed: {}", cont.stderr);
        assert!(!cont.has_conflicts);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("shared_rb.txt")).unwrap(),
            "resolved rebase line\n"
        );
    }

    #[test]
    fn parses_pr_diff_urls_for_github_gitlab_gitee_and_blocks_ssrf() {
        let gh = parse_pr_diff_url("https://github.com/example-org/example-repo/pull/42/files?w=1")
            .expect("parse GitHub PR URL");
        assert_eq!(gh.provider, "github");
        assert_eq!(gh.host, "github.com");
        assert_eq!(gh.repository, "example-org/example-repo");
        assert_eq!(gh.number, 42);
        assert_eq!(
            gh.diff_url,
            "https://github.com/example-org/example-repo/pull/42.diff"
        );

        let gl = parse_pr_diff_url(
            "https://gitlab.com/acme/platform/core/-/merge_requests/108/diffs#top",
        )
        .expect("parse GitLab MR URL");
        assert_eq!(gl.provider, "gitlab");
        assert_eq!(gl.repository, "acme/platform/core");
        assert_eq!(gl.number, 108);
        assert_eq!(
            gl.diff_url,
            "https://gitlab.com/acme/platform/core/-/merge_requests/108.diff"
        );

        let gitee = parse_pr_diff_url("https://gitee.com/open-team/tool/pulls/9.diff")
            .expect("parse Gitee PR URL");
        assert_eq!(gitee.provider, "gitee");
        assert_eq!(gitee.repository, "open-team/tool");
        assert_eq!(gitee.number, 9);
        assert_eq!(
            gitee.diff_url,
            "https://gitee.com/open-team/tool/pulls/9.diff"
        );

        // Strict HTTPS-only + SSRF rejection (private, loopback, metadata, IPv6-mapped, userinfo)
        for blocked in [
            "http://github.com/example-org/example-repo/pull/1",
            "file:///etc/passwd",
            "https://localhost/org/repo/pull/1",
            "https://127.0.0.1/org/repo/pull/1",
            "https://[::1]/org/repo/pull/1",
            "https://[::ffff:127.0.0.1]/org/repo/pull/1",
            "https://169.254.169.254/latest/meta-data/pull/1",
            "https://10.0.0.1/org/repo/pull/1",
            "https://172.16.5.4/org/repo/pull/1",
            "https://192.168.1.10/org/repo/pull/1",
            "https://100.100.100.200/org/repo/pull/1",
            "https://[fd00:ec2::254]/org/repo/pull/1",
            "https://metadata.google.internal/org/repo/pull/1",
            "https://user:pass@github.com/example-org/example-repo/pull/1",
            "https://2130706433/org/repo/pull/1",
            "https://github.com/example-org/example-repo/pull/0",
            "https://github.com/example-org/../evil/pull/1",
            "https://github.com/example-org/example-repo/issues/5",
        ] {
            assert!(
                parse_pr_diff_url(blocked).is_err(),
                "expected SSRF/format rejection for {blocked:?}"
            );
            assert!(
                fetch_pr_diff_patch(blocked, None).is_err(),
                "expected fetch_pr_diff_patch rejection for {blocked:?}"
            );
        }
    }

    #[test]
    fn runs_full_git_bisect_workflow_across_five_commits_and_resets() {
        let repo = TempGitRepo::new();
        let repo_str = repo.path().to_string_lossy().to_string();

        // Build 5 commits where commit #3 intentionally introduces the regression marker.
        let mut shas = Vec::new();
        for idx in 1..=5 {
            let content = if idx < 3 {
                format!("version={idx}\nstatus=ok\n")
            } else {
                format!("version={idx}\nstatus=BUG_HERE\n")
            };
            repo.write("app.txt", &content);
            repo.git(&["add", "app.txt"]);
            repo.git(&["commit", "-m", &format!("Commit #{idx}")]);
            shas.push(repo.git(&["rev-parse", "HEAD"]));
        }
        let c1_sha = &shas[0];
        let c3_sha = &shas[2];
        let c5_sha = &shas[4];

        // 1. Inactive before start; mark fails cleanly; bad/unsafe refs rejected
        let idle = git_bisect_status(&repo_str).expect("idle bisect status");
        assert!(!idle.active);
        assert!(idle.current_hash.is_none());
        assert!(idle.bad_ref.is_none());
        assert!(idle.good_refs.is_empty());
        assert!(idle.remaining_steps.is_none());
        assert!(idle.culprit_hash.is_none());
        assert!(idle.log_summary.is_empty());

        assert!(git_bisect_mark(&repo_str, "good").is_err());
        assert!(git_bisect_mark(&repo_str, "invalid-action").is_err());
        assert!(git_bisect_start(&repo_str, "--no-checkout", c1_sha).is_err());
        assert!(git_bisect_start(&repo_str, "HEAD", "-x").is_err());
        assert!(git_bisect_start(&repo_str, "HEAD\n--bad", c1_sha).is_err());
        assert!(git_bisect_start(&repo_str, REF_WORKING_TREE, c1_sha).is_err());

        // 2. Start bisect between bad = HEAD (c5) and good = c1
        let mut status = git_bisect_start(&repo_str, "HEAD", c1_sha).expect("start bisect");
        assert!(status.active);
        assert_eq!(status.bad_ref.as_deref(), Some(c5_sha.as_str()));
        assert!(status.good_refs.contains(c1_sha));
        assert!(status.current_hash.is_some());
        assert!(status.current_subject.is_some());
        assert!(status.remaining_steps.unwrap_or(0) >= 1);
        assert!(status.culprit_hash.is_none());
        assert!(!status.log_summary.is_empty());

        // Subsequent git_bisect_status matches active session state
        let mid_status = git_bisect_status(&repo_str).expect("active bisect status");
        assert!(mid_status.active);
        assert_eq!(mid_status.current_hash, status.current_hash);
        assert_eq!(mid_status.bad_ref, status.bad_ref);

        // 3. Drive bisect marks automatically until the culprit commit (#3) is isolated
        for _ in 0..6 {
            if status.culprit_hash.is_some() {
                break;
            }
            let body =
                std::fs::read_to_string(repo.path().join("app.txt")).expect("read app.txt");
            let action = if body.contains("BUG_HERE") {
                "bad"
            } else {
                "good"
            };
            status = git_bisect_mark(&repo_str, action).expect("bisect mark");
        }

        assert_eq!(
            status.culprit_hash.as_deref(),
            Some(c3_sha.as_str()),
            "expected bisect to isolate commit #3 as first bad commit"
        );
        assert_eq!(status.remaining_steps, Some(0));

        // git_bisect_status continues to surface culprit_hash before reset
        let found_status = git_bisect_status(&repo_str).expect("status after culprit found");
        assert!(found_status.active);
        assert_eq!(found_status.culprit_hash.as_deref(), Some(c3_sha.as_str()));
        assert_eq!(found_status.remaining_steps, Some(0));

        let status_json = serde_json::to_string(&found_status).expect("serialize GitBisectStatus");
        assert!(status_json.contains("\"currentHash\""));
        assert!(status_json.contains("\"currentSubject\""));
        assert!(status_json.contains("\"badRef\""));
        assert!(status_json.contains("\"goodRefs\""));
        assert!(status_json.contains("\"remainingSteps\":0"));
        assert!(status_json.contains("\"culpritHash\""));
        assert!(status_json.contains("\"logSummary\""));

        // 4. Reset restores original main branch & HEAD cleanly
        let reset = git_bisect_reset(&repo_str).expect("bisect reset");
        assert!(reset.ok, "bisect reset failed: {}", reset.stderr);
        assert!(!reset.has_conflicts);
        assert_eq!(inspect_git_repo(repo.path()).unwrap().current_branch, "main");
        assert_eq!(repo.git(&["rev-parse", "HEAD"]), *c5_sha);

        let after_reset = git_bisect_status(&repo_str).expect("status after reset");
        assert!(!after_reset.active);
        assert!(after_reset.culprit_hash.is_none());

        // 5. Exercise `skip` action and reset cleanly
        let s2 = git_bisect_start(&repo_str, c5_sha, c1_sha).expect("start bisect 2");
        let first_mid = s2.current_hash.clone();
        let skipped = git_bisect_mark(&repo_str, "skip").expect("bisect skip");
        assert!(skipped.active);
        assert_ne!(skipped.current_hash, first_mid);
        let reset2 = git_bisect_reset(&repo_str).expect("bisect reset 2");
        assert!(reset2.ok);
    }

    #[test]
    fn manages_git_tags_list_create_lightweight_annotated_delete_and_push() {
        let repo = TempGitRepo::new();
        let repo_str = repo.path().to_string_lossy().to_string();

        repo.write("main.txt", "v1\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "First release base"]);
        let c1_sha = repo.git(&["rev-parse", "HEAD"]);

        repo.write("main.txt", "v2\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "Second release commit"]);
        let c2_sha = repo.git(&["rev-parse", "HEAD"]);

        // Initially empty & limit = 0 returns empty
        assert!(git_list_tags(&repo_str, 50).expect("empty tags").is_empty());
        assert!(git_list_tags(&repo_str, 0).expect("zero limit").is_empty());

        // Create lightweight tag on c1, whitespace-only message lightweight tag, and annotated tag on HEAD
        let lw = git_create_tag(&repo_str, "v0.1.0", Some(&c1_sha), None)
            .expect("create lightweight tag");
        assert!(lw.ok, "lightweight tag failed: {}", lw.stderr);

        let lw_blank = git_create_tag(&repo_str, "v0.2.0", None, Some("   "))
            .expect("create blank-msg lightweight tag");
        assert!(lw_blank.ok);

        let ann = git_create_tag(
            &repo_str,
            "v1.0.0",
            Some("HEAD"),
            Some("Release v1.0.0 annotated notes"),
        )
        .expect("create annotated tag");
        assert!(ann.ok, "annotated tag failed: {}", ann.stderr);

        // List tags and verify lightweight vs annotated fields
        let tags = git_list_tags(&repo_str, 20).expect("list tags");
        assert_eq!(tags.len(), 3);

        let t_lw = tags.iter().find(|t| t.name == "v0.1.0").expect("v0.1.0");
        assert!(!t_lw.is_annotated);
        assert_eq!(t_lw.hash, c1_sha);
        assert!(!t_lw.date.is_empty());

        let t_lw_blank = tags.iter().find(|t| t.name == "v0.2.0").expect("v0.2.0");
        assert!(!t_lw_blank.is_annotated);
        assert_eq!(t_lw_blank.hash, c2_sha);

        let t_ann = tags.iter().find(|t| t.name == "v1.0.0").expect("v1.0.0");
        assert!(t_ann.is_annotated);
        assert_eq!(t_ann.hash, c2_sha);
        assert_eq!(t_ann.message, "Release v1.0.0 annotated notes");
        assert!(!t_ann.date.is_empty());

        assert_eq!(git_list_tags(&repo_str, 1).expect("limit 1").len(), 1);

        // Reject unsafe tag names, target refs, and remotes
        for bad in ["-a", "--delete", "v1..v2", "bad name", "bad\nname", "HEAD", "v1.lock"] {
            assert!(git_create_tag(&repo_str, bad, None, None).is_err());
            assert!(git_delete_tag(&repo_str, bad).is_err());
            assert!(git_push_tag(&repo_str, "origin", bad).is_err());
        }
        assert!(git_create_tag(&repo_str, "v2.0.0", Some("--force"), None).is_err());
        assert!(git_create_tag(&repo_str, "v2.0.0", Some(REF_WORKING_TREE), None).is_err());
        assert!(git_push_tag(&repo_str, "--delete", "v1.0.0").is_err());

        // Push tag to a real local bare remote
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let bare_dir = std::env::temp_dir().join(format!(
            "cleardiff_tag_bare_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&bare_dir);
        std::fs::create_dir_all(&bare_dir).expect("create bare dir");
        let bare_init = Command::new("git")
            .current_dir(&bare_dir)
            .args(["init", "--bare"])
            .output()
            .expect("init bare");
        assert!(bare_init.status.success());

        repo.git(&["remote", "add", "origin", &bare_dir.to_string_lossy()]);
        let pushed = git_push_tag(&repo_str, "origin", "v1.0.0").expect("push tag");
        assert!(pushed.ok, "push tag failed: {}", pushed.stderr);

        let remote_tags = Command::new("git")
            .current_dir(&bare_dir)
            .args(["tag", "-l"])
            .output()
            .expect("list remote tags");
        assert!(String::from_utf8_lossy(&remote_tags.stdout).contains("v1.0.0"));

        // Delete tag and verify removal; deleting again returns ok = false cleanly
        let deleted = git_delete_tag(&repo_str, "v0.1.0").expect("delete tag");
        assert!(deleted.ok, "delete tag failed: {}", deleted.stderr);
        let remaining = git_list_tags(&repo_str, 20).expect("list after delete");
        assert_eq!(remaining.len(), 2);
        assert!(!remaining.iter().any(|t| t.name == "v0.1.0"));

        let del_missing = git_delete_tag(&repo_str, "v0.1.0").expect("delete missing tag");
        assert!(!del_missing.ok);

        let _ = std::fs::remove_dir_all(&bare_dir);
    }

    #[test]
    fn exports_patch_series_with_format_patch_and_applies_via_git_am_and_abort() {
        let src_repo = TempGitRepo::new();
        let src_str = src_repo.path().to_string_lossy().to_string();

        // Shared base commit
        src_repo.write("base.txt", "base line 1\nbase line 2\n");
        src_repo.git(&["add", "."]);
        src_repo.git(&["commit", "-m", "Base commit"]);

        // Create target repo cloned from base (separate repo!)
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dst_dir = std::env::temp_dir().join(format!(
            "cleardiff_am_target_{}_{}",
            std::process::id(),
            seq
        ));
        let patch_out_dir = std::env::temp_dir().join(format!(
            "cleardiff_patch_out_{}_{}",
            std::process::id(),
            seq
        ));
        let patch_out_short = std::env::temp_dir().join(format!(
            "cleardiff_patch_short_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&dst_dir);
        let _ = std::fs::remove_dir_all(&patch_out_dir);
        let _ = std::fs::remove_dir_all(&patch_out_short);

        let clone_out = Command::new("git")
            .args([
                "clone",
                "-c",
                "core.autocrlf=false",
                &src_str,
                &dst_dir.to_string_lossy(),
            ])
            .output()
            .expect("clone base repo");
        assert!(
            clone_out.status.success(),
            "clone failed: {}",
            String::from_utf8_lossy(&clone_out.stderr)
        );
        for cfg in [
            &["config", "user.name", "ClearDiff Receiver"][..],
            &["config", "user.email", "receiver@cleardiff.local"][..],
            &["config", "core.autocrlf", "false"][..],
        ] {
            let out = Command::new("git")
                .current_dir(&dst_dir)
                .args(cfg)
                .output()
                .expect("configure target repo");
            assert!(out.status.success());
        }

        // Add 2 commits on feature branch in source repo
        src_repo.git(&["checkout", "-b", "feat/series"]);
        src_repo.write("alpha.txt", "alpha content\n");
        src_repo.git(&["add", "alpha.txt"]);
        src_repo.git(&["commit", "-m", "feat: add alpha file"]);

        src_repo.write("beta.txt", "beta content\n");
        src_repo.write("base.txt", "base line 1\nbase line 2 updated\n");
        src_repo.git(&["add", "."]);
        src_repo.git(&["commit", "-m", "feat: add beta and update base"]);

        // 1. Export via explicit range `main..feat/series`
        let patches = git_format_patch(&src_str, "main..feat/series", &patch_out_dir)
            .expect("format-patch range");
        assert_eq!(patches.len(), 2);
        for p in &patches {
            assert!(p.ends_with(".patch"), "expected .patch path, got {p}");
            assert!(Path::new(p).is_file(), "patch file missing: {p}");
        }

        // 2. Export via safe `-2` shorthand (converted to HEAD~2..HEAD)
        let short_patches =
            git_format_patch(&src_str, "-2", &patch_out_short).expect("format-patch -2");
        assert_eq!(short_patches.len(), 2);

        // 3. Reject unsafe ranges & traversal paths
        for bad_range in [
            "",
            "-0",
            "-abc",
            "--stdout",
            "--exec=evil",
            "main...feat/series",
            "HEAD~1..HEAD..HEAD",
            "HEAD\n--stdout",
            REF_WORKING_TREE,
        ] {
            assert!(
                git_format_patch(&src_str, bad_range, &patch_out_dir).is_err(),
                "expected format-patch rejection for {bad_range:?}"
            );
        }
        assert!(git_format_patch(&src_str, "-1", "../escape_dir").is_err());
        assert!(git_am_patch(&dst_dir, "../escape.patch").is_err());
        assert!(git_am_patch(&dst_dir, patch_out_dir.join("missing.patch")).is_err());

        // 4. Apply exported patches cleanly onto the separate target repo via git_am_patch
        let dst_str = dst_dir.to_string_lossy().to_string();
        for p in &patches {
            let applied = git_am_patch(&dst_str, p).expect("git am patch");
            assert!(applied.ok, "git am failed for {p}: {}", applied.stderr);
            assert!(!applied.has_conflicts);
        }
        assert_eq!(
            std::fs::read_to_string(dst_dir.join("alpha.txt")).expect("read alpha"),
            "alpha content\n"
        );
        assert_eq!(
            std::fs::read_to_string(dst_dir.join("beta.txt")).expect("read beta"),
            "beta content\n"
        );
        assert_eq!(
            std::fs::read_to_string(dst_dir.join("base.txt")).expect("read base"),
            "base line 1\nbase line 2 updated\n"
        );
        let dst_info = inspect_git_repo(&dst_dir).expect("inspect target repo");
        assert_eq!(dst_info.commits.len(), 3);
        assert_eq!(
            dst_info.commits[0].subject,
            "feat: add beta and update base"
        );
        assert_eq!(dst_info.commits[1].subject, "feat: add alpha file");

        // 5. Conflicting git_am_patch sets has_conflicts = true, then git_am_abort restores cleanly
        let conflict_res = git_am_patch(&dst_str, &patches[1]).expect("re-apply conflicting patch");
        assert!(!conflict_res.ok);
        assert!(conflict_res.has_conflicts);

        let aborted = git_am_abort(&dst_str).expect("git am abort");
        assert!(aborted.ok, "git am --abort failed: {}", aborted.stderr);
        assert!(!aborted.has_conflicts);
        assert_eq!(
            std::fs::read_to_string(dst_dir.join("base.txt")).expect("read base after abort"),
            "base line 1\nbase line 2 updated\n"
        );

        let _ = std::fs::remove_dir_all(&dst_dir);
        let _ = std::fs::remove_dir_all(&patch_out_dir);
        let _ = std::fs::remove_dir_all(&patch_out_short);
    }
}
