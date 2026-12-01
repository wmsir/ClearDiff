pub mod diff;
pub mod repo;

use serde::{Deserialize, Serialize};

pub use diff::{
    checkout_git_file, compare_git_refs, export_git_diff_html, export_git_diff_patch,
    read_git_file_content,
};
pub use repo::{build_git_external_tool_entries, configure_git_external_tool, inspect_git_repo};

/// Special virtual Git ref representing the current working directory on disk.
pub const REF_WORKING_TREE: &str = "WORKING_TREE";
/// Special virtual Git ref representing the staged Git index.
pub const REF_INDEX: &str = "INDEX";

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
pub struct GitRepoInfo {
    pub repo_root: String,
    pub current_branch: String,
    pub head_short_sha: String,
    pub is_dirty: bool,
    pub local_branches: Vec<String>,
    pub remote_branches: Vec<String>,
    pub tags: Vec<String>,
    pub commits: Vec<GitCommitInfo>,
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
}
