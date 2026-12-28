import { computed, type ComputedRef, type Ref } from 'vue';
import type {
  GitChangedFile,
  GitCommitInfo,
  GitFileStatus,
  GitRepoInfo,
} from '../api/types';

export const REF_WORKING_TREE = 'WORKING_TREE';
export const REF_INDEX = 'INDEX';
export const GIT_EMPTY_TREE_SHA = '4b825dc642cb6eb9a060e54bf8d69288fbee4904';
export const RASTER_IMAGE_RE = /\.(png|jpe?g|gif|webp|bmp|ico|avif|tiff?)$/i;

const DEFAULT_GIT_COLLATOR = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: 'base',
});

export type GitStatusFilter =
  | 'all'
  | 'modified'
  | 'added'
  | 'deleted'
  | 'renamed'
  | 'conflict';

export type GitFileViewMode = 'tree' | 'flat';

export interface ParsedRefPair {
  left: string;
  right: string;
  threeDot: boolean;
}

export interface GitRefBadgeLabels {
  emptyTree?: string;
  workingTree?: string;
  index?: string;
}

export interface GitStatusBadgeMeta {
  code: 'U' | 'A' | 'M' | 'D' | 'R' | 'T';
  labelKey: string;
  fallbackLabel: string;
  cls: string;
  nameCls: string;
  isConflict: boolean;
}

export interface GitDirTreeNode {
  kind: 'dir';
  key: string;
  label: string;
  fileCount: number;
  additions: number;
  deletions: number;
  hasConflict: boolean;
  children: GitTreeNode[];
}

export interface GitFileTreeNode {
  kind: 'file';
  key: string;
  name: string;
  dir: string;
  file: GitChangedFile;
  isConflict: boolean;
}

export type GitTreeNode = GitDirTreeNode | GitFileTreeNode;

export interface GitFlatTreeRow {
  kind: 'dir' | 'file';
  key: string;
  depth: number;
  dirNode?: GitDirTreeNode;
  fileNode?: GitFileTreeNode;
}

export interface GitTreeBuildOptions {
  compactFolders?: boolean;
  conflictSet?: ReadonlySet<string>;
  collator?: Intl.Collator;
}

export type ParsedGitHunkLineKind = 'context' | 'add' | 'remove' | 'meta';

export interface ParsedGitHunkLine {
  kind: ParsedGitHunkLineKind;
  text: string;
  oldLineNo: number | null;
  newLineNo: number | null;
}

export interface ParsedGitHunkHeader {
  oldStart: number;
  oldCount: number;
  newStart: number;
  newCount: number;
  section: string;
}

export interface ParsedGitHunk extends ParsedGitHunkHeader {
  header: string;
  additions: number;
  deletions: number;
  lines: ParsedGitHunkLine[];
}

export interface ParsedGitFileDiff {
  oldPath: string;
  newPath: string;
  isBinary: boolean;
  isNewFile: boolean;
  isDeletedFile: boolean;
  isRenamed: boolean;
  additions: number;
  deletions: number;
  hunks: ParsedGitHunk[];
}

export interface GitCommitFilterOptions {
  query?: string;
  author?: string;
  dateFrom?: string;
  dateTo?: string;
  maxCount?: number;
}

export interface GitCommitGraphNode {
  commit: GitCommitInfo;
  index: number;
  lane: number;
  isHead: boolean;
  isTail: boolean;
  dayBucket: string;
  shortDate: string;
}

export interface RevisionLineSegment {
  text: string;
  match: boolean;
}

export interface HighlightedRevisionLine {
  lineNo: number;
  segments: RevisionLineSegment[];
}

// ---------------------------------------------------------------------------
// Ref Parsing, Path Normalization & Safety Helpers
// ---------------------------------------------------------------------------

/** Parses `A...B` (merge-base three-dot) or `A..B` (two-dot) Git ref range strings. */
export function parseRefPair(raw: string): ParsedRefPair | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const triIdx = trimmed.indexOf('...');
  if (triIdx > 0 && triIdx + 3 < trimmed.length) {
    const left = trimmed.slice(0, triIdx).trim();
    const right = trimmed.slice(triIdx + 3).trim();
    if (left && right) return { left, right, threeDot: true };
  }
  const idx = trimmed.indexOf('..');
  if (idx > 0 && idx + 2 < trimmed.length) {
    const left = trimmed.slice(0, idx).trim();
    const right = trimmed.slice(idx + 2).trim();
    if (left && right) return { left, right, threeDot: false };
  }
  return null;
}

export function isVirtualRefName(refName: string): boolean {
  return (
    refName === REF_WORKING_TREE ||
    refName === REF_INDEX ||
    refName === GIT_EMPTY_TREE_SHA
  );
}

export function isBranchRefIn(info: GitRepoInfo | null, refName: string): boolean {
  const trimmed = refName.trim();
  if (!info || !trimmed || isVirtualRefName(trimmed)) return false;
  return info.localBranches.includes(trimmed) || info.remoteBranches.includes(trimmed);
}

export function pickDefaultRefs(info: GitRepoInfo): [string, string] {
  if (info.isDirty || (info.conflictFiles && info.conflictFiles.length > 0)) {
    return ['HEAD', REF_WORKING_TREE];
  }
  const otherBranch = info.localBranches.find((b) => b !== info.currentBranch);
  if (otherBranch && info.currentBranch) {
    return [otherBranch, info.currentBranch];
  }
  if (info.commits.length >= 2) {
    return [info.commits[1].shortHash, info.commits[0].shortHash];
  }
  return ['HEAD', REF_WORKING_TREE];
}

export function formatRefBadge(refStr: string, labels: GitRefBadgeLabels = {}): string {
  if (refStr === GIT_EMPTY_TREE_SHA) {
    return labels.emptyTree ?? '(Empty Tree)';
  }
  if (refStr === REF_WORKING_TREE) {
    return labels.workingTree ?? 'Working Tree';
  }
  if (refStr === REF_INDEX) {
    return labels.index ?? 'Staged Index';
  }
  return refStr.length > 16 && /^[0-9a-f]{40}$/i.test(refStr)
    ? refStr.slice(0, 8)
    : refStr;
}

export function isGitImagePath(path: string): boolean {
  return RASTER_IMAGE_RE.test(path);
}

export function splitDirAndName(path: string): { dir: string; name: string } {
  const norm = path.replace(/\\/g, '/');
  const idx = norm.lastIndexOf('/');
  if (idx < 0) return { dir: '', name: norm };
  return { dir: norm.slice(0, idx), name: norm.slice(idx + 1) };
}

export function joinRepoPath(repoRoot: string, relPath: string): string {
  const sep = repoRoot.includes('\\') ? '\\' : '/';
  const cleanRoot = repoRoot.replace(/[\\/]+$/, '');
  return `${cleanRoot}${sep}${relPath.replace(/\//g, sep)}`;
}

export function hasUnsafeGitRelPath(relPath: string): boolean {
  const norm = relPath.replace(/\\/g, '/').trim();
  if (!norm || norm.startsWith('/') || /^[a-zA-Z]:/.test(norm)) return true;
  return norm.split('/').some((seg) => seg === '..' || seg.toLowerCase() === '.git');
}

export function sanitizeRefSlug(refName: string): string {
  return refName.replace(/[^a-zA-Z0-9._-]+/g, '-').slice(0, 32) || 'ref';
}

// ---------------------------------------------------------------------------
// Status Badge Classification & Changed File Filtering
// ---------------------------------------------------------------------------

/** Classifies a changed Git file (or conflicted path) into badge code, i18n key and CSS classes. */
export function classifyGitFileStatus(
  file: Pick<GitChangedFile, 'path' | 'status'>,
  conflictSet?: ReadonlySet<string>,
): GitStatusBadgeMeta {
  if (conflictSet?.has(file.path)) {
    return {
      code: 'U',
      labelKey: 'gitFilterConflict',
      fallbackLabel: 'Conflict',
      cls: 'st-conflict',
      nameCls: 'fn-conflict',
      isConflict: true,
    };
  }
  const st: GitFileStatus = file.status;
  switch (st) {
    case 'added':
      return {
        code: 'A',
        labelKey: 'gitFilterAdded',
        fallbackLabel: 'Added',
        cls: 'st-added',
        nameCls: 'fn-added',
        isConflict: false,
      };
    case 'modified':
      return {
        code: 'M',
        labelKey: 'gitFilterModified',
        fallbackLabel: 'Modified',
        cls: 'st-modified',
        nameCls: 'fn-modified',
        isConflict: false,
      };
    case 'deleted':
      return {
        code: 'D',
        labelKey: 'gitFilterDeleted',
        fallbackLabel: 'Deleted',
        cls: 'st-deleted',
        nameCls: 'fn-deleted',
        isConflict: false,
      };
    case 'renamed':
      return {
        code: 'R',
        labelKey: 'gitFilterRenamed',
        fallbackLabel: 'Renamed',
        cls: 'st-renamed',
        nameCls: 'fn-renamed',
        isConflict: false,
      };
    case 'typeChanged':
    default:
      return {
        code: 'T',
        labelKey: 'gitFilterType',
        fallbackLabel: 'Type',
        cls: 'st-type',
        nameCls: 'fn-renamed',
        isConflict: false,
      };
  }
}

export function countGitConflictsInFiles(
  files: readonly GitChangedFile[],
  conflictSet: ReadonlySet<string>,
): number {
  if (conflictSet.size === 0 || files.length === 0) return 0;
  let count = 0;
  for (const f of files) {
    if (conflictSet.has(f.path)) count++;
  }
  return count;
}

export function filterGitChangedFiles(
  files: readonly GitChangedFile[],
  statusFilter: GitStatusFilter,
  query: string,
  conflictSet?: ReadonlySet<string>,
): GitChangedFile[] {
  const q = query.trim().toLowerCase();
  return files.filter((f) => {
    if (statusFilter === 'conflict') {
      if (!conflictSet?.has(f.path)) return false;
    } else if (statusFilter !== 'all' && f.status !== statusFilter) {
      return false;
    }
    if (q) {
      const inPath = f.path.toLowerCase().includes(q);
      const inOld = f.oldPath ? f.oldPath.toLowerCase().includes(q) : false;
      if (!inPath && !inOld) return false;
    }
    return true;
  });
}

// ---------------------------------------------------------------------------
// Directory Tree Builder & Flattener (IntelliJ IDEA Compact Middle Packages)
// ---------------------------------------------------------------------------

interface RawDirBucket {
  name: string;
  fullPath: string;
  dirs: Map<string, RawDirBucket>;
  files: GitChangedFile[];
}

export function buildGitDirectoryTree(
  files: readonly GitChangedFile[],
  options: GitTreeBuildOptions = {},
): GitTreeNode[] {
  const compact = options.compactFolders ?? true;
  const conflicts = options.conflictSet ?? new Set<string>();
  const collator = options.collator ?? DEFAULT_GIT_COLLATOR;

  const root: RawDirBucket = { name: '', fullPath: '', dirs: new Map(), files: [] };

  for (const file of files) {
    const norm = file.path.replace(/\\/g, '/');
    const parts = norm.split('/').filter(Boolean);
    if (parts.length <= 1) {
      root.files.push(file);
      continue;
    }
    let cur = root;
    let accum = '';
    for (let i = 0; i < parts.length - 1; i++) {
      const seg = parts[i];
      accum = accum ? `${accum}/${seg}` : seg;
      let child = cur.dirs.get(seg);
      if (!child) {
        child = { name: seg, fullPath: accum, dirs: new Map(), files: [] };
        cur.dirs.set(seg, child);
      }
      cur = child;
    }
    cur.files.push(file);
  }

  function buildDirNode(bucket: RawDirBucket): GitDirTreeNode {
    let cur = bucket;
    let label = bucket.name;
    while (compact && cur.files.length === 0 && cur.dirs.size === 1) {
      const only = Array.from(cur.dirs.values())[0];
      label = `${label}/${only.name}`;
      cur = only;
    }

    const childDirs = Array.from(cur.dirs.values())
      .map((d) => buildDirNode(d))
      .sort((a, b) => collator.compare(a.label, b.label));

    const childFiles: GitFileTreeNode[] = cur.files
      .map((f) => {
        const { dir, name } = splitDirAndName(f.path);
        return {
          kind: 'file' as const,
          key: f.path,
          name,
          dir,
          file: f,
          isConflict: conflicts.has(f.path),
        };
      })
      .sort((a, b) => collator.compare(a.name, b.name));

    let fileCount = childFiles.length;
    let additions = 0;
    let deletions = 0;
    let hasConflict = false;
    for (const f of childFiles) {
      additions += f.file.additions;
      deletions += f.file.deletions;
      if (f.isConflict) hasConflict = true;
    }
    for (const d of childDirs) {
      fileCount += d.fileCount;
      additions += d.additions;
      deletions += d.deletions;
      if (d.hasConflict) hasConflict = true;
    }

    return {
      kind: 'dir',
      key: cur.fullPath,
      label,
      fileCount,
      additions,
      deletions,
      hasConflict,
      children: [...childDirs, ...childFiles],
    };
  }

  const topDirs = Array.from(root.dirs.values())
    .map((d) => buildDirNode(d))
    .sort((a, b) => collator.compare(a.label, b.label));

  const topFiles: GitFileTreeNode[] = [...root.files]
    .sort((a, b) => collator.compare(a.path, b.path))
    .map((f) => ({
      kind: 'file',
      key: f.path,
      name: f.path,
      dir: '',
      file: f,
      isConflict: conflicts.has(f.path),
    }));

  return [...topDirs, ...topFiles];
}

export function flattenGitDirectoryTree(
  tree: readonly GitTreeNode[],
  collapsedDirs: ReadonlySet<string> = new Set(),
): GitFlatTreeRow[] {
  const rows: GitFlatTreeRow[] = [];
  function walk(nodes: readonly GitTreeNode[], depth: number) {
    for (const node of nodes) {
      if (node.kind === 'dir') {
        rows.push({ kind: 'dir', key: node.key, depth, dirNode: node });
        if (!collapsedDirs.has(node.key)) {
          walk(node.children, depth + 1);
        }
      } else {
        rows.push({ kind: 'file', key: node.key, depth, fileNode: node });
      }
    }
  }
  walk(tree, 0);
  return rows;
}

export function collectOrderedTreeFiles(tree: readonly GitTreeNode[]): GitChangedFile[] {
  const ordered: GitChangedFile[] = [];
  function collect(nodes: readonly GitTreeNode[]) {
    for (const node of nodes) {
      if (node.kind === 'dir') collect(node.children);
      else ordered.push(node.file);
    }
  }
  collect(tree);
  return ordered;
}

export function collectAllTreeDirKeys(tree: readonly GitTreeNode[]): Set<string> {
  const keys = new Set<string>();
  function walk(nodes: readonly GitTreeNode[]) {
    for (const node of nodes) {
      if (node.kind === 'dir') {
        keys.add(node.key);
        walk(node.children);
      }
    }
  }
  walk(tree);
  return keys;
}

export function findAncestorDirKeys(
  tree: readonly GitTreeNode[],
  filePath: string,
): string[] {
  function walk(nodes: readonly GitTreeNode[], ancestors: string[]): string[] | null {
    for (const node of nodes) {
      if (node.kind === 'file' && node.key === filePath) {
        return ancestors;
      }
      if (node.kind === 'dir') {
        const found = walk(node.children, [...ancestors, node.key]);
        if (found) return found;
      }
    }
    return null;
  }
  return walk(tree, []) ?? [];
}

// ---------------------------------------------------------------------------
// Unified Diff & Hunk Parser
// ---------------------------------------------------------------------------

const HUNK_HEADER_RE = /^@@\s+-(\d+)(?:,(\d+))?\s+\+(\d+)(?:,(\d+))?\s+@@(?:\s?(.*))?$/;

/** Parses a standard unified diff hunk header (`@@ -a,b +c,d @@ section`). */
export function parseUnifiedHunkHeader(headerLine: string): ParsedGitHunkHeader | null {
  const clean = headerLine.endsWith('\r') ? headerLine.slice(0, -1) : headerLine;
  const m = HUNK_HEADER_RE.exec(clean);
  if (!m) return null;
  const oldStart = Number.parseInt(m[1], 10);
  const oldCount = m[2] !== undefined ? Number.parseInt(m[2], 10) : 1;
  const newStart = Number.parseInt(m[3], 10);
  const newCount = m[4] !== undefined ? Number.parseInt(m[4], 10) : 1;
  if (
    !Number.isFinite(oldStart) ||
    !Number.isFinite(oldCount) ||
    !Number.isFinite(newStart) ||
    !Number.isFinite(newCount)
  ) {
    return null;
  }
  return {
    oldStart,
    oldCount,
    newStart,
    newCount,
    section: (m[5] ?? '').trim(),
  };
}

function stripPatchPathPrefix(raw: string, prefix: 'a/' | 'b/'): string {
  const beforeTab = raw.split('\t')[0]?.trim() ?? '';
  const unquoted =
    beforeTab.length >= 2 && beforeTab.startsWith('"') && beforeTab.endsWith('"')
      ? beforeTab.slice(1, -1)
      : beforeTab;
  if (unquoted === '/dev/null' || unquoted === 'dev/null') return '/dev/null';
  return unquoted.startsWith(prefix) ? unquoted.slice(prefix.length) : unquoted;
}

/** Parses a multi-file `git diff` / unified patch string into per-file diffs and typed hunks. */
export function parseGitUnifiedDiff(patchText: string): ParsedGitFileDiff[] {
  if (!patchText || !patchText.trim()) return [];
  const rawLines = patchText.replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n');
  const files: ParsedGitFileDiff[] = [];
  let currentFile: ParsedGitFileDiff | null = null;
  let currentHunk: ParsedGitHunk | null = null;
  let oldLine = 0;
  let newLine = 0;

  const ensureFile = (): ParsedGitFileDiff => {
    if (!currentFile) {
      currentFile = {
        oldPath: '',
        newPath: '',
        isBinary: false,
        isNewFile: false,
        isDeletedFile: false,
        isRenamed: false,
        additions: 0,
        deletions: 0,
        hunks: [],
      };
      files.push(currentFile);
    }
    return currentFile;
  };

  for (let i = 0; i < rawLines.length; i++) {
    const line = rawLines[i];

    if (line.startsWith('diff --git ')) {
      currentHunk = null;
      const rest = line.slice('diff --git '.length).trim();
      const splitIdx = rest.indexOf(' b/');
      let oldPath = '';
      let newPath = '';
      if (splitIdx >= 0) {
        oldPath = stripPatchPathPrefix(rest.slice(0, splitIdx), 'a/');
        newPath = stripPatchPathPrefix(rest.slice(splitIdx + 1), 'b/');
      }
      currentFile = {
        oldPath,
        newPath,
        isBinary: false,
        isNewFile: false,
        isDeletedFile: false,
        isRenamed: false,
        additions: 0,
        deletions: 0,
        hunks: [],
      };
      files.push(currentFile);
      continue;
    }

    if (line.startsWith('new file mode ')) {
      ensureFile().isNewFile = true;
      continue;
    }
    if (line.startsWith('deleted file mode ')) {
      ensureFile().isDeletedFile = true;
      continue;
    }
    if (line.startsWith('rename from ')) {
      const f = ensureFile();
      f.oldPath = line.slice('rename from '.length).trim();
      f.isRenamed = true;
      continue;
    }
    if (line.startsWith('rename to ')) {
      const f = ensureFile();
      f.newPath = line.slice('rename to '.length).trim();
      f.isRenamed = true;
      continue;
    }
    if (line.startsWith('Binary files ') || line === 'GIT binary patch') {
      ensureFile().isBinary = true;
      currentHunk = null;
      continue;
    }

    if (line.startsWith('--- ') && !currentHunk) {
      const next = rawLines[i + 1] ?? '';
      if (next.startsWith('+++ ')) {
        const oldPath = stripPatchPathPrefix(line.slice(4), 'a/');
        const newPath = stripPatchPathPrefix(next.slice(4), 'b/');
        if (!currentFile || currentFile.hunks.length > 0) {
          currentFile = {
            oldPath,
            newPath,
            isBinary: false,
            isNewFile: oldPath === '/dev/null',
            isDeletedFile: newPath === '/dev/null',
            isRenamed: false,
            additions: 0,
            deletions: 0,
            hunks: [],
          };
          files.push(currentFile);
        } else {
          currentFile.oldPath = oldPath;
          currentFile.newPath = newPath;
          if (oldPath === '/dev/null') currentFile.isNewFile = true;
          if (newPath === '/dev/null') currentFile.isDeletedFile = true;
        }
        i++;
        continue;
      }
    }

    if (line.startsWith('@@ ')) {
      const parsedHeader = parseUnifiedHunkHeader(line);
      if (parsedHeader) {
        const file = ensureFile();
        currentHunk = {
          ...parsedHeader,
          header: line,
          additions: 0,
          deletions: 0,
          lines: [],
        };
        file.hunks.push(currentHunk);
        oldLine = parsedHeader.oldStart;
        newLine = parsedHeader.newStart;
        continue;
      }
    }

    if (!currentHunk || !currentFile) continue;

    if (line.startsWith('+')) {
      currentHunk.lines.push({
        kind: 'add',
        text: line.slice(1),
        oldLineNo: null,
        newLineNo: newLine++,
      });
      currentHunk.additions++;
      currentFile.additions++;
    } else if (line.startsWith('-')) {
      currentHunk.lines.push({
        kind: 'remove',
        text: line.slice(1),
        oldLineNo: oldLine++,
        newLineNo: null,
      });
      currentHunk.deletions++;
      currentFile.deletions++;
    } else if (line.startsWith(' ')) {
      currentHunk.lines.push({
        kind: 'context',
        text: line.slice(1),
        oldLineNo: oldLine++,
        newLineNo: newLine++,
      });
    } else if (line.startsWith('\\ ')) {
      currentHunk.lines.push({
        kind: 'meta',
        text: line,
        oldLineNo: null,
        newLineNo: null,
      });
    }
  }

  return files;
}

/** Convenience parser that extracts all unified diff hunks across a single-file diff snippet. */
export function parseGitUnifiedHunks(diffText: string): ParsedGitHunk[] {
  return parseGitUnifiedDiff(diffText).flatMap((f) => f.hunks);
}

// ---------------------------------------------------------------------------
// Commit Graph / Search Filtering & Revision Search Highlighter
// ---------------------------------------------------------------------------

function normalizeCommitDatePrefix(dateStr: string): string {
  const m = /^(\d{4}-\d{2}-\d{2})/.exec(dateStr.trim());
  return m ? m[1] : dateStr.trim().slice(0, 10);
}

/** Filters Git commits by hash, subject, author, date range, and optional cap. */
export function filterGitCommits(
  commits: readonly GitCommitInfo[],
  queryOrOptions: string | GitCommitFilterOptions,
): GitCommitInfo[] {
  const opts: GitCommitFilterOptions =
    typeof queryOrOptions === 'string' ? { query: queryOrOptions } : queryOrOptions;
  const q = (opts.query ?? '').trim().toLowerCase();
  const authorFilter = (opts.author ?? '').trim().toLowerCase();
  const dateFrom = (opts.dateFrom ?? '').trim();
  const dateTo = (opts.dateTo ?? '').trim();
  const maxCount =
    typeof opts.maxCount === 'number' && opts.maxCount > 0 ? opts.maxCount : Infinity;

  const matched: GitCommitInfo[] = [];
  for (const commit of commits) {
    if (matched.length >= maxCount) break;
    if (q) {
      const hit =
        commit.shortHash.toLowerCase().includes(q) ||
        commit.hash.toLowerCase().includes(q) ||
        commit.subject.toLowerCase().includes(q) ||
        commit.author.toLowerCase().includes(q);
      if (!hit) continue;
    }
    if (authorFilter && !commit.author.toLowerCase().includes(authorFilter)) {
      continue;
    }
    if (dateFrom || dateTo) {
      const day = normalizeCommitDatePrefix(commit.date);
      if (dateFrom && day < dateFrom) continue;
      if (dateTo && day > dateTo) continue;
    }
    matched.push(commit);
  }
  return matched;
}

/** Builds a lightweight linear/merge-annotated commit graph model for sidebar rendering. */
export function buildGitCommitGraph(
  commits: readonly GitCommitInfo[],
): GitCommitGraphNode[] {
  const len = commits.length;
  return commits.map((commit, index) => {
    const isMergeSubject = /^merge\b/i.test(commit.subject.trim());
    const dayBucket = normalizeCommitDatePrefix(commit.date);
    return {
      commit,
      index,
      lane: isMergeSubject ? 1 : 0,
      isHead: index === 0,
      isTail: index === len - 1,
      dayBucket,
      shortDate: dayBucket || commit.date,
    };
  });
}

/** Splits revision viewer text lines into highlighted match segments for case-insensitive search. */
export function highlightRevisionLines(
  rawLines: readonly string[],
  query: string,
): { lines: HighlightedRevisionLine[]; matchCount: number } {
  const trimmed = query.trim();
  if (rawLines.length === 0) return { lines: [], matchCount: 0 };
  if (!trimmed) {
    return {
      lines: rawLines.map((line, idx) => ({
        lineNo: idx + 1,
        segments: [{ text: line, match: false }],
      })),
      matchCount: 0,
    };
  }
  const qLower = trimmed.toLowerCase();
  const qLen = trimmed.length;
  let matchCount = 0;

  const lines: HighlightedRevisionLine[] = rawLines.map((line, idx) => {
    const lower = line.toLowerCase();
    const segments: RevisionLineSegment[] = [];
    let cursor = 0;
    let pos = lower.indexOf(qLower, cursor);
    while (pos !== -1) {
      if (pos > cursor) {
        segments.push({ text: line.slice(cursor, pos), match: false });
      }
      segments.push({ text: line.slice(pos, pos + qLen), match: true });
      matchCount++;
      cursor = pos + qLen;
      pos = lower.indexOf(qLower, cursor);
    }
    if (cursor < line.length || segments.length === 0) {
      segments.push({ text: line.slice(cursor), match: false });
    }
    return { lineNo: idx + 1, segments };
  });

  return { lines, matchCount };
}

// ---------------------------------------------------------------------------
// Vue 3 Reactive Composable Wrapper (ready for GitCompareView.vue wiring)
// ---------------------------------------------------------------------------

export interface UseGitDiffHelpersParams {
  files: Ref<readonly GitChangedFile[]>;
  statusFilter: Ref<GitStatusFilter>;
  searchQuery: Ref<string>;
  compactFolders: Ref<boolean>;
  collapsedDirs: Ref<ReadonlySet<string>>;
  conflictSet: Ref<ReadonlySet<string>>;
  fileViewMode: Ref<GitFileViewMode>;
  commits: Ref<readonly GitCommitInfo[]>;
  commitSearchQuery: Ref<string>;
}

export interface UseGitDiffHelpersReturn {
  filteredFiles: ComputedRef<GitChangedFile[]>;
  conflictFilesInResultCount: ComputedRef<number>;
  directoryTree: ComputedRef<GitTreeNode[]>;
  visibleTreeRows: ComputedRef<GitFlatTreeRow[]>;
  flatSortedFiles: ComputedRef<GitChangedFile[]>;
  orderedVisibleFiles: ComputedRef<GitChangedFile[]>;
  filteredCommits: ComputedRef<GitCommitInfo[]>;
  commitGraph: ComputedRef<GitCommitGraphNode[]>;
  classifyStatus: (file: Pick<GitChangedFile, 'path' | 'status'>) => GitStatusBadgeMeta;
  parseUnifiedDiff: typeof parseGitUnifiedDiff;
  parseUnifiedHunks: typeof parseGitUnifiedHunks;
}

export function useGitDiffHelpers(params: UseGitDiffHelpersParams): UseGitDiffHelpersReturn {
  const filteredFiles = computed<GitChangedFile[]>(() =>
    filterGitChangedFiles(
      params.files.value,
      params.statusFilter.value,
      params.searchQuery.value,
      params.conflictSet.value,
    ),
  );

  const conflictFilesInResultCount = computed<number>(() =>
    countGitConflictsInFiles(params.files.value, params.conflictSet.value),
  );

  const directoryTree = computed<GitTreeNode[]>(() =>
    buildGitDirectoryTree(filteredFiles.value, {
      compactFolders: params.compactFolders.value,
      conflictSet: params.conflictSet.value,
      collator: DEFAULT_GIT_COLLATOR,
    }),
  );

  const visibleTreeRows = computed<GitFlatTreeRow[]>(() =>
    flattenGitDirectoryTree(directoryTree.value, params.collapsedDirs.value),
  );

  const flatSortedFiles = computed<GitChangedFile[]>(() =>
    [...filteredFiles.value].sort((a, b) => DEFAULT_GIT_COLLATOR.compare(a.path, b.path)),
  );

  const orderedVisibleFiles = computed<GitChangedFile[]>(() =>
    params.fileViewMode.value === 'flat'
      ? flatSortedFiles.value
      : collectOrderedTreeFiles(directoryTree.value),
  );

  const filteredCommits = computed<GitCommitInfo[]>(() =>
    filterGitCommits(params.commits.value, params.commitSearchQuery.value),
  );

  const commitGraph = computed<GitCommitGraphNode[]>(() =>
    buildGitCommitGraph(filteredCommits.value),
  );

  const classifyStatus = (file: Pick<GitChangedFile, 'path' | 'status'>): GitStatusBadgeMeta =>
    classifyGitFileStatus(file, params.conflictSet.value);

  return {
    filteredFiles,
    conflictFilesInResultCount,
    directoryTree,
    visibleTreeRows,
    flatSortedFiles,
    orderedVisibleFiles,
    filteredCommits,
    commitGraph,
    classifyStatus,
    parseUnifiedDiff: parseGitUnifiedDiff,
    parseUnifiedHunks: parseGitUnifiedHunks,
  };
}
