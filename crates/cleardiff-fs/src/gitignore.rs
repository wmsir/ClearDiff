//! `.gitignore`-aware recursive path filter supporting root and nested subdirectory
//! `.gitignore` files with early directory pruning during traversal.
//!
//! Supported `.gitignore` syntax:
//! - Blank lines and `#` comments (escaped `\#` matches a literal `#`)
//! - Escaped trailing spaces (`\ `) and escaped leading `!` (`\!`)
//! - Trailing `/` directory-only rules
//! - Leading `/` or interior `/` rules anchored to the owning `.gitignore` directory
//! - `!` negation overrides (both within a file and from nested subdirectory `.gitignore` files)
//! - `*`, `?`, `[...]` character classes, and `**` recursive path globs

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use cleardiff_core::{CoreError, CoreResult};
use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};

/// Maximum bytes read from a single `.gitignore` file (2 MiB) to guard against malformed inputs.
const MAX_GITIGNORE_FILE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
struct RuleMeta {
    negated: bool,
    dir_only: bool,
}

#[derive(Debug, Clone)]
struct FallbackRule {
    matcher: GlobMatcher,
    negated: bool,
    dir_only: bool,
    anchored: bool,
}

#[derive(Debug, Clone, Default)]
struct GitIgnoreScope {
    rules: Vec<RuleMeta>,
    anchored_set: Option<GlobSet>,
    anchored_indices: Vec<usize>,
    unanchored_set: Option<GlobSet>,
    unanchored_indices: Vec<usize>,
    /// Used only if combined automaton compilation hits internal regex limits.
    fallback_rules: Vec<FallbackRule>,
}

impl GitIgnoreScope {
    fn from_str(content: &str) -> Self {
        let mut rules: Vec<RuleMeta> = Vec::new();
        let mut anchored_builder = GlobSetBuilder::new();
        let mut anchored_indices: Vec<usize> = Vec::new();
        let mut unanchored_builder = GlobSetBuilder::new();
        let mut unanchored_indices: Vec<usize> = Vec::new();
        let mut parsed_globs: Vec<(globset::Glob, bool, bool, bool)> = Vec::new();

        for raw_line in content.lines() {
            let Some(parsed) = parse_gitignore_line(raw_line) else {
                continue;
            };
            let Some(glob) = compile_gitignore_glob(&parsed.pattern) else {
                continue;
            };
            let rule_idx = rules.len();
            rules.push(RuleMeta {
                negated: parsed.negated,
                dir_only: parsed.dir_only,
            });
            parsed_globs.push((glob.clone(), parsed.negated, parsed.dir_only, parsed.anchored));
            if parsed.anchored {
                anchored_builder.add(glob);
                anchored_indices.push(rule_idx);
            } else {
                unanchored_builder.add(glob);
                unanchored_indices.push(rule_idx);
            }
        }

        let anchored_set = if anchored_indices.is_empty() {
            None
        } else {
            match anchored_builder.build() {
                Ok(set) => Some(set),
                Err(_) => return Self::build_fallback(parsed_globs),
            }
        };

        let unanchored_set = if unanchored_indices.is_empty() {
            None
        } else {
            match unanchored_builder.build() {
                Ok(set) => Some(set),
                Err(_) => return Self::build_fallback(parsed_globs),
            }
        };

        Self {
            rules,
            anchored_set,
            anchored_indices,
            unanchored_set,
            unanchored_indices,
            fallback_rules: Vec::new(),
        }
    }

    fn build_fallback(parsed_globs: Vec<(globset::Glob, bool, bool, bool)>) -> Self {
        let fallback_rules = parsed_globs
            .into_iter()
            .map(|(g, negated, dir_only, anchored)| FallbackRule {
                matcher: g.compile_matcher(),
                negated,
                dir_only,
                anchored,
            })
            .collect();
        Self {
            rules: Vec::new(),
            anchored_set: None,
            anchored_indices: Vec::new(),
            unanchored_set: None,
            unanchored_indices: Vec::new(),
            fallback_rules,
        }
    }

    /// Evaluates this scope against `sub_rel` (relative to this scope's base directory).
    /// Returns `Some(true)` if the last matching rule ignores it, `Some(false)` if the last
    /// matching rule un-ignores (`!`) it, or `None` if no rule in this scope matches.
    fn evaluate(&self, sub_rel: &str, is_dir: bool) -> Option<bool> {
        let basename = sub_rel.rsplit('/').next().unwrap_or(sub_rel);

        if !self.fallback_rules.is_empty() {
            let mut decision: Option<bool> = None;
            for rule in &self.fallback_rules {
                if rule.dir_only && !is_dir {
                    continue;
                }
                let candidate = if rule.anchored { sub_rel } else { basename };
                if rule.matcher.is_match(candidate) {
                    decision = Some(!rule.negated);
                }
            }
            return decision;
        }

        let mut best_rule_idx: Option<usize> = None;
        let mut match_buf: Vec<usize> = Vec::new();

        if let Some(ref set) = self.anchored_set {
            set.matches_into(sub_rel, &mut match_buf);
            for &glob_idx in &match_buf {
                let rule_idx = self.anchored_indices[glob_idx];
                if self.rules[rule_idx].dir_only && !is_dir {
                    continue;
                }
                if best_rule_idx.is_none_or(|cur| rule_idx > cur) {
                    best_rule_idx = Some(rule_idx);
                }
            }
        }

        if let Some(ref set) = self.unanchored_set {
            match_buf.clear();
            set.matches_into(basename, &mut match_buf);
            for &glob_idx in &match_buf {
                let rule_idx = self.unanchored_indices[glob_idx];
                if self.rules[rule_idx].dir_only && !is_dir {
                    continue;
                }
                if best_rule_idx.is_none_or(|cur| rule_idx > cur) {
                    best_rule_idx = Some(rule_idx);
                }
            }
        }

        best_rule_idx.map(|idx| !self.rules[idx].negated)
    }
}

struct ParsedLine {
    pattern: String,
    negated: bool,
    dir_only: bool,
    anchored: bool,
}

fn strip_unescaped_trailing_spaces(line: &str) -> &str {
    let mut s = line.trim_end_matches('\r');
    while let Some(prefix) = s.strip_suffix(' ') {
        let backslash_count = prefix.bytes().rev().take_while(|&b| b == b'\\').count();
        if backslash_count % 2 == 0 {
            s = prefix;
        } else {
            break;
        }
    }
    s
}

/// Escapes `{` and `}` outside existing backslash escapes because `.gitignore` treats braces as
/// literal characters rather than alternation syntax.
fn escape_braces_for_globset(pat: &str) -> String {
    let mut out = String::with_capacity(pat.len());
    let mut chars = pat.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                if let Some(next) = chars.next() {
                    out.push('\\');
                    out.push(next);
                }
                // Drop dangling trailing single backslash cleanly.
            }
            '{' | '}' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}

fn parse_gitignore_line(raw: &str) -> Option<ParsedLine> {
    let line = strip_unescaped_trailing_spaces(raw);
    if line.is_empty() || line.starts_with('#') {
        return None;
    }

    let (negated, mut pat) = if let Some(rest) = line.strip_prefix('!') {
        (true, rest)
    } else {
        (false, line)
    };
    if pat.is_empty() {
        return None;
    }

    let mut dir_only = false;
    if pat.ends_with('/') {
        dir_only = true;
        pat = pat.trim_end_matches('/');
        if pat.is_empty() {
            return None;
        }
    }

    // Per `.gitignore` semantics: a slash at the start or middle anchors the pattern to the
    // owning `.gitignore` directory; otherwise the pattern matches a basename at any depth.
    let anchored = pat.contains('/');
    if let Some(stripped) = pat.strip_prefix('/') {
        pat = stripped;
        if pat.is_empty() {
            return None;
        }
    }

    let escaped = escape_braces_for_globset(pat);
    if escaped.is_empty() {
        return None;
    }

    Some(ParsedLine {
        pattern: escaped,
        negated,
        dir_only,
        anchored,
    })
}

fn compile_gitignore_glob(pattern: &str) -> Option<globset::Glob> {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .backslash_escape(true)
        .build()
        .ok()
}

fn normalize_base_rel(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    let mut s = replaced.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.trim_matches('/').to_string()
}

fn normalize_candidate_rel(raw: &str) -> String {
    let replaced = raw.replace('\\', "/");
    let mut s = replaced.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.trim_matches('/').to_string()
}

/// Hierarchical `.gitignore` rule matcher supporting root and nested subdirectory `.gitignore`
/// files loaded dynamically during directory traversal.
#[derive(Debug, Clone, Default)]
pub struct GitIgnoreMatcher {
    /// Compiled rule scopes keyed by normalized relative directory path (`""` for root).
    scopes: HashMap<String, GitIgnoreScope>,
}

impl GitIgnoreMatcher {
    /// Creates an empty matcher with no rules loaded.
    pub fn new() -> Self {
        Self {
            scopes: HashMap::new(),
        }
    }

    /// Creates a matcher initialized with `<root>/.gitignore` if present.
    pub fn from_root(root: &Path) -> Self {
        let mut matcher = Self::new();
        matcher.load_dir_gitignore("", root);
        matcher
    }

    /// Parses and registers `.gitignore` rules belonging to `base_rel` (`""` for root,
    /// `"sub/dir"` for `<root>/sub/dir/.gitignore`).
    pub fn add_rules_from_str(&mut self, base_rel: &str, content: &str) {
        let key = normalize_base_rel(base_rel);
        let scope = GitIgnoreScope::from_str(content);
        if !scope.rules.is_empty() || !scope.fallback_rules.is_empty() {
            self.scopes.insert(key, scope);
        }
    }

    /// Reads and registers a specific `.gitignore` file scoped to `base_rel`.
    /// Returns `Ok(true)` if loaded, or `Ok(false)` if the file does not exist or is not a
    /// regular file.
    pub fn load_file(&mut self, base_rel: &str, gitignore_path: &Path) -> CoreResult<bool> {
        let meta = match std::fs::symlink_metadata(gitignore_path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(CoreError::Io(e)),
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Ok(false);
        }
        let file = File::open(gitignore_path)?;
        let mut buf = Vec::with_capacity((meta.len() as usize).min(64 * 1024));
        file.take(MAX_GITIGNORE_FILE_BYTES)
            .read_to_end(&mut buf)?;
        let content = String::from_utf8_lossy(&buf);
        // Strip optional UTF-8 BOM on the first line.
        let clean = content.strip_prefix('\u{feff}').unwrap_or(&content);
        self.add_rules_from_str(base_rel, clean);
        Ok(true)
    }

    /// Convenience helper invoked when entering a directory during traversal: loads
    /// `<dir_path>/.gitignore` if present, ignoring unreadable files cleanly.
    pub fn load_dir_gitignore(&mut self, base_rel: &str, dir_path: &Path) -> bool {
        let candidate = dir_path.join(".gitignore");
        self.load_file(base_rel, &candidate).unwrap_or(false)
    }

    /// Returns `true` if `rel_path` (relative to scan root) is ignored under all active ancestor
    /// `.gitignore` scopes, including when any ancestor directory of `rel_path` is itself ignored.
    pub fn is_ignored(&self, rel_path: &str, is_dir: bool) -> bool {
        if self.scopes.is_empty() {
            return false;
        }
        let norm = normalize_candidate_rel(rel_path);
        if norm.is_empty() {
            return false;
        }
        // If any parent directory is ignored, all descendants beneath it remain ignored.
        for (slash_idx, _) in norm.match_indices('/') {
            let ancestor = &norm[..slash_idx];
            if self.is_ignored_direct(ancestor, true) {
                return true;
            }
        }
        self.is_ignored_direct(&norm, is_dir)
    }

    /// Fast-path check for directory walkers that have already pruned ignored ancestor
    /// directories: evaluates `norm_rel` directly against every ancestor `.gitignore` scope from
    /// root down to `parent(norm_rel)`.
    pub(crate) fn is_ignored_direct(&self, norm_rel: &str, is_dir: bool) -> bool {
        if self.scopes.is_empty() || norm_rel.is_empty() {
            return false;
        }
        let mut ignored = false;

        if let Some(root_scope) = self.scopes.get("") {
            if let Some(dec) = root_scope.evaluate(norm_rel, is_dir) {
                ignored = dec;
            }
        }

        for (slash_idx, _) in norm_rel.match_indices('/') {
            let scope_key = &norm_rel[..slash_idx];
            let sub_rel = &norm_rel[slash_idx + 1..];
            if sub_rel.is_empty() {
                continue;
            }
            if let Some(scope) = self.scopes.get(scope_key) {
                if let Some(dec) = scope.evaluate(sub_rel, is_dir) {
                    ignored = dec;
                }
            }
        }

        ignored
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::{compare_folders, FolderCompareOptions};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_gitignore_{tag}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_comments_escapes_dir_only_anchored_negation_and_globs() {
        let mut m = GitIgnoreMatcher::new();
        m.add_rules_from_str(
            "",
            r#"
# Standard comment line
*.log
!important.log

# Escaped leading hash and bang
\#notes.txt
\!literal.txt

# Escaped trailing space
spaced\ 

# Directory-only rule vs file of same name
build/

# Anchored to root only
/root_only.tmp
/anchored_dir/
docs/generated/*.html

# Double-star recursive globs and single-char wildcard
**/cache/*.bin
a/**/z?.txt
target/**
"#,
        );

        // Comments are not treated as rules
        assert!(!m.is_ignored("# Standard comment line", false));

        // Wildcard + negation override
        assert!(m.is_ignored("app.log", false));
        assert!(m.is_ignored("sub/dir/debug.log", false));
        assert!(!m.is_ignored("important.log", false));
        assert!(!m.is_ignored("sub/important.log", false));

        // Escaped # and !
        assert!(m.is_ignored("#notes.txt", false));
        assert!(m.is_ignored("nested/#notes.txt", false));
        assert!(m.is_ignored("!literal.txt", false));

        // Escaped trailing space
        assert!(m.is_ignored("spaced ", false));
        assert!(!m.is_ignored("spaced", false));

        // Trailing `/` matches directories only, plus all their descendants
        assert!(m.is_ignored("build", true));
        assert!(m.is_ignored("packages/web/build", true));
        assert!(m.is_ignored("build/output.js", false));
        assert!(!m.is_ignored("build", false));
        assert!(!m.is_ignored("sub/build", false));

        // Leading `/` anchored strictly to root
        assert!(m.is_ignored("root_only.tmp", false));
        assert!(!m.is_ignored("sub/root_only.tmp", false));
        assert!(m.is_ignored("anchored_dir", true));
        assert!(m.is_ignored("anchored_dir/x.txt", false));
        assert!(!m.is_ignored("sub/anchored_dir", true));

        // Interior `/` anchored to base
        assert!(m.is_ignored("docs/generated/index.html", false));
        assert!(!m.is_ignored("other/docs/generated/index.html", false));

        // `**` and `?` globs
        assert!(m.is_ignored("cache/item.bin", false));
        assert!(m.is_ignored("x/y/cache/item.bin", false));
        assert!(m.is_ignored("a/z1.txt", false));
        assert!(m.is_ignored("a/b/c/z9.txt", false));
        assert!(!m.is_ignored("a/b/c/z10.txt", false));
        assert!(!m.is_ignored("target", true));
        assert!(m.is_ignored("target/debug/app", false));
    }

    #[test]
    fn nested_gitignore_overrides_parent_rules_and_stays_scoped() {
        let mut m = GitIgnoreMatcher::new();
        m.add_rules_from_str(
            "",
            "*.tmp\n*.log\n!keep_global.log\n",
        );
        m.add_rules_from_str(
            "packages/api",
            "!fixture.tmp\n*.log\n/local.dat\n",
        );

        // Parent ignores *.tmp, nested un-ignores fixture.tmp only inside packages/api
        assert!(m.is_ignored("root.tmp", false));
        assert!(m.is_ignored("packages/web/fixture.tmp", false));
        assert!(!m.is_ignored("packages/api/fixture.tmp", false));
        assert!(!m.is_ignored("packages/api/deep/fixture.tmp", false));
        assert!(m.is_ignored("packages/api/other.tmp", false));

        // Nested re-ignores keep_global.log inside packages/api, not elsewhere
        assert!(!m.is_ignored("keep_global.log", false));
        assert!(!m.is_ignored("packages/web/keep_global.log", false));
        assert!(m.is_ignored("packages/api/keep_global.log", false));

        // Nested leading `/` anchors to packages/api
        assert!(m.is_ignored("packages/api/local.dat", false));
        assert!(!m.is_ignored("packages/api/sub/local.dat", false));
        assert!(!m.is_ignored("local.dat", false));
    }

    #[test]
    fn folder_compare_respect_gitignore_prunes_node_modules_and_applies_nested_rules() {
        let tmp = make_temp_dir("compare_prune");
        let left = tmp.join("left");
        let right = tmp.join("right");

        for side in [&left, &right] {
            std::fs::create_dir_all(side.join("src")).unwrap();
            std::fs::create_dir_all(side.join("sub")).unwrap();
            std::fs::create_dir_all(side.join("node_modules/pkg")).unwrap();
            std::fs::create_dir_all(side.join("dist")).unwrap();

            // Root .gitignore
            std::fs::write(
                side.join(".gitignore"),
                "# Ignore deps & logs\nnode_modules/\n*.log\n!keep.log\n/dist/\n",
            )
            .unwrap();
            // Nested .gitignore inside sub/ un-ignoring debug.log and ignoring secret.txt
            std::fs::write(
                side.join("sub/.gitignore"),
                "!debug.log\nsecret.txt\n",
            )
            .unwrap();
            // Even if node_modules/.gitignore tries to negate everything, directory pruning
            // must skip node_modules completely and never descend into it.
            std::fs::write(side.join("node_modules/.gitignore"), "!*\n").unwrap();

            std::fs::write(side.join("src/main.txt"), "same").unwrap();
            std::fs::write(side.join("keep.log"), "kept").unwrap();
            std::fs::write(side.join("sub/debug.log"), "nested-kept").unwrap();
        }

        // Side-specific differences in ignored vs non-ignored files
        std::fs::write(left.join("ignored.log"), "left-log").unwrap();
        std::fs::write(right.join("ignored.log"), "right-log-different").unwrap();
        std::fs::write(left.join("node_modules/pkg/index.js"), "left-dep").unwrap();
        std::fs::write(right.join("node_modules/pkg/index.js"), "right-dep-diff").unwrap();
        std::fs::write(left.join("dist/bundle.js"), "left-dist").unwrap();
        std::fs::write(left.join("sub/secret.txt"), "left-secret").unwrap();
        std::fs::write(left.join("src/changed.txt"), "v1").unwrap();
        std::fs::write(right.join("src/changed.txt"), "v2").unwrap();

        // Default (respect_gitignore = false) sees node_modules, ignored.log, dist, secret.txt
        let cmp_off = compare_folders(&left, &right, &FolderCompareOptions::default()).unwrap();
        let rels_off: Vec<&str> = cmp_off.entries.iter().map(|e| e.rel_path.as_str()).collect();
        assert!(rels_off.contains(&"node_modules/pkg/index.js"));
        assert!(rels_off.contains(&"ignored.log"));
        assert!(rels_off.contains(&"dist/bundle.js"));
        assert!(rels_off.contains(&"sub/secret.txt"));

        // With respect_gitignore = true: pruned dirs & ignored files disappear cleanly
        let opts_on = FolderCompareOptions {
            respect_gitignore: true,
            ..Default::default()
        };
        let cmp_on = compare_folders(&left, &right, &opts_on).unwrap();
        let rels_on: Vec<&str> = cmp_on.entries.iter().map(|e| e.rel_path.as_str()).collect();
        assert!(!rels_on.iter().any(|p| p.starts_with("node_modules")));
        assert!(!rels_on.iter().any(|p| p.starts_with("dist")));
        assert!(!rels_on.contains(&"ignored.log"));
        assert!(!rels_on.contains(&"sub/secret.txt"));

        // Negated & regular files remain visible
        assert!(rels_on.contains(&"src/main.txt"));
        assert!(rels_on.contains(&"src/changed.txt"));
        assert!(rels_on.contains(&"keep.log"));
        assert!(rels_on.contains(&"sub/debug.log"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
