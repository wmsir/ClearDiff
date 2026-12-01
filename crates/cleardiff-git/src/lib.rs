pub mod diff;
pub mod repo;

use serde::{Deserialize, Serialize};

pub use diff::{
    checkout_git_file, compare_git_commit, compare_git_refs, export_git_diff_html,
    export_git_diff_patch, get_git_file_blame, get_git_file_history, read_git_conflict_stages,
    read_git_file_content,
};
pub use repo::{build_git_external_tool_entries, configure_git_external_tool, inspect_git_repo};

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
}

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
pub struct GitChangedFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: GitFileStatus,
    pub additions: usize,
    pub deletions: usize,
    pub is_binary: bool,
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
        repo.write("README.md", "# ClearDiff v2 working\nLine 2\nLine 3\nLine 4\n");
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
        assert!(wt_diff
            .files
            .iter()
            .any(|f| f.path == "scratch.txt" && f.status == GitFileStatus::Added && f.additions == 2));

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
        assert_eq!(entries[0], ("diff.tool".to_string(), "cleardiff".to_string()));
        assert!(entries[1]
            .1
            .contains("C:/Program Files/ClearDiff/cleardiff.exe"));
        assert!(build_git_external_tool_entries("").is_err());
        assert!(build_git_external_tool_entries("bad\"quote.exe").is_err());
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

        let parent_readme =
            read_git_file_content(repo.path(), &second_diff.left_ref, "README.md")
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

        repo.write("README.md", "# Root\nLine 2 working\nLine 3\nLine 4 local\n");
        let wt_blame = get_git_file_blame(repo.path(), REF_WORKING_TREE, "README.md")
            .expect("blame WT README");
        assert_eq!(wt_blame.len(), 4);
        assert_eq!(wt_blame[0].hash, root_sha);
        assert_eq!(wt_blame[3].line_no, 4);
        assert_eq!(wt_blame[3].short_hash, "0000000");

        // Untracked / missing file / empty tree return empty Vec cleanly.
        repo.write("untracked.txt", "local only\n");
        assert!(get_git_file_blame(repo.path(), REF_WORKING_TREE, "untracked.txt")
            .expect("blame untracked")
            .is_empty());
        assert!(get_git_file_blame(repo.path(), &root_sha, "src/extra.rs")
            .expect("blame missing in ref")
            .is_empty());
        assert!(get_git_file_blame(repo.path(), GIT_EMPTY_TREE_SHA, "README.md")
            .expect("blame empty tree")
            .is_empty());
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
        assert!(info_with_stash.stashes[0].subject.contains("WIP stash preview"));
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
}
