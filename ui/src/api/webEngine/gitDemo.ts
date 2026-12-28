import type {
  GitBlameLine,
  GitChangedFile,
  GitCommitInfo,
  GitCompareResult,
  GitCompareStats,
  GitConflictStages,
  GitRepoInfo,
  GitStashInfo,
  GitStatusEntry,
  TextDiffOptions,
  TextFileDocument,
} from '../types';
import { htmlLangTag, t, tr as trWeb } from '../../i18n';
import { detectLanguage } from '../../utils/format';
import { encUtf8 } from './bridgeDemo';
import { diffTextsWeb, exportUnifiedPatchWeb } from './textDiffAlgo';

// ---------- Built-in Git Demo Engine (HarmonyOS PC / Web Instant Preview) ----------

const DEMO_GIT_EMPTY_TREE_SHA = '4b825dc642cb6eb9a060e54bf8d69288fbee4904';
const DEMO_GIT_MERGE_BASE_SHA = '7d21c034f8a12b6e9c0d1234567890abcdef0003';

const DEMO_GIT_COMMITS: GitCommitInfo[] = [
  {
    hash: 'e8c41a29b4d10f7c5a3e8b1234567890abcdef01',
    shortHash: 'e8c41a2',
    author: 'FWPT Team',
    date: '2026-12-01 14:10',
    subject: 'feat: Git compare with Bezier ribbons and merge-base diff',
  },
  {
    hash: 'a4f90b17c2e83d4a6b9c1234567890abcdef0002',
    shortHash: 'a4f90b1',
    author: 'Alice Lin',
    date: '2026-11-30 22:40',
    subject: 'feat: upgrade folder compare with flatten view, quick search & CSV export',
  },
  {
    hash: '7d21c034f8a12b6e9c0d1234567890abcdef0003',
    shortHash: '7d21c03',
    author: 'FWPT Team',
    date: '2026-11-29 18:00',
    subject: 'chore: ClearDiff v1.0.0 initial release',
  },
];

const DEMO_GIT_STASHES: GitStashInfo[] = [
  {
    reference: 'stash@{0}',
    branch: 'feature/v1.0.1',
    subject: 'WIP on feature/v1.0.1: Bezier diff ribbons & default Light theme polish',
    date: '2026-12-01 14:15',
  },
];

const DEMO_GIT_CONFLICT_FILES: string[] = ['config/release.json'];

const DEMO_GIT_MAIN_FILES: Record<string, string> = {
  'README.md': `# ClearDiff Demo Repository\n\nVersion: 1.0.0\nSupported views:\n- Folder Compare & Sync\n- Text Compare & 3-Way Merge\n- Table, Hex & Picture Compare\n`,
  'src/router.ts': `export type SessionRoute = 'home' | 'folder' | 'text' | 'merge';\n\nexport function normalizeRoute(input: string): SessionRoute {\n  if (input === 'folder' || input === 'text' || input === 'merge') {\n    return input;\n  }\n  return 'home';\n}\n`,
  'config/release.json': `{\n  "version": "1.0.0",\n  "channel": "stable",\n  "defaultTheme": "dark",\n  "features": {\n    "gitCompare": false,\n    "clipboardQuickCompare": false\n  }\n}\n`,
  'src/legacy_diff.ts': `// Deprecated line-only diff helper\nexport function legacyDiff(a: string, b: string): boolean {\n  return a === b;\n}\n`,
};

const DEMO_GIT_MID_FILES: Record<string, string> = {
  ...DEMO_GIT_MAIN_FILES,
  'README.md': `# ClearDiff Demo Repository\n\nVersion: 1.0.1\nSupported views:\n- Folder Compare (Flatten / Sort / Quick Search / CSV)\n- Text Compare & 3-Way Merge\n- Table, Hex & Picture Compare\n`,
};

const DEMO_GIT_FEATURE_FILES: Record<string, string> = {
  'README.md': `# ClearDiff Demo Repository\n\nVersion: 1.0.2\nSupported views:\n- Folder Compare (Flatten / Sort / Quick Search / CSV)\n- Text Compare (Bezier Ribbons, Collapse Unchanged, Unified Mode) & 3-Way Merge\n- Table, Hex & Picture Compare\n- Advanced Git Compare (Tree, Blame, File History, Stashes, 3-Way Conflicts)\n`,
  'src/router.ts': `export type SessionRoute = 'home' | 'folder' | 'text' | 'merge' | 'git';\n\nexport function normalizeRoute(input: string): SessionRoute {\n  if (input === 'folder' || input === 'text' || input === 'merge' || input === 'git') {\n    return input;\n  }\n  return 'home';\n}\n`,
  'config/release.json': `{\n  "version": "1.0.2",\n  "channel": "stable",\n  "defaultTheme": "light",\n  "features": {\n    "gitCompare": true,\n    "clipboardQuickCompare": true,\n    "duplicateFinder": true,\n    "ideaDiffRibbons": true\n  }\n}\n`,
  'src/git_compare.ts': `export interface GitDiffPreview {\n  leftRef: string;\n  rightRef: string;\n  filesChanged: number;\n  blameEnabled: boolean;\n}\n\nexport function formatRefPair(leftRef: string, rightRef: string): string {\n  return \`\${leftRef}..\${rightRef}\`;\n}\n`,
};

const DEMO_GIT_STASH0_FILES: Record<string, string> = {
  ...DEMO_GIT_FEATURE_FILES,
  'src/git_compare.ts': `export interface GitDiffPreview {\n  leftRef: string;\n  rightRef: string;\n  filesChanged: number;\n  blameEnabled: boolean;\n  collapseUnchanged: boolean;\n}\n\nexport function formatRefPair(leftRef: string, rightRef: string): string {\n  return \`\${leftRef} ⇄ \${rightRef}\`;\n}\n`,
};

const DEMO_GIT_INDEX_FILES: Record<string, string> = {
  ...DEMO_GIT_FEATURE_FILES,
  'config/release.json': `{\n  "version": "1.0.2",\n  "channel": "stable",\n  "defaultTheme": "light",\n  "features": {\n    "gitCompare": true,\n    "clipboardQuickCompare": true,\n    "duplicateFinder": true,\n    "ideaDiffRibbons": true,\n    "splitDropZone": true\n  }\n}\n`,
};

export const DEMO_GIT_WORKING_TREE: Record<string, string> = {
  ...DEMO_GIT_INDEX_FILES,
  'README.md': `${DEMO_GIT_FEATURE_FILES['README.md']}\n> Working tree preview: unstaged documentation edit ready for inline editing & Ctrl+S save.\n`,
};

const DEMO_GIT_MAIN_TIP_FILES: Record<string, string> = {
  ...DEMO_GIT_MAIN_FILES,
  'CHANGELOG.md': `# Changelog\n\n## 1.0.0-hotfix (main)\n- Maintenance patch landed on main after branching feature/v1.0.1\n`,
};

function getDemoGitSnapshot(gitRef: string): Record<string, string> {
  const ref = gitRef.trim();
  if (ref === DEMO_GIT_EMPTY_TREE_SHA) return {};
  if (ref === 'WORKING_TREE') return DEMO_GIT_WORKING_TREE;
  if (ref === 'INDEX') return DEMO_GIT_INDEX_FILES;
  if (ref === 'stash@{0}') return DEMO_GIT_STASH0_FILES;
  if (ref === 'main' || ref === 'origin/main') {
    return DEMO_GIT_MAIN_TIP_FILES;
  }
  if (
    ref === 'v1.0.0' ||
    ref === '7d21c03' ||
    ref === '7d21c034f8a12b6e9c0d1234567890abcdef0003' ||
    ref === 'a4f90b1^' ||
    ref === 'a4f90b1~1' ||
    ref === 'a4f90b17c2e83d4a6b9c1234567890abcdef0002^' ||
    ref === 'a4f90b17c2e83d4a6b9c1234567890abcdef0002~1'
  ) {
    return DEMO_GIT_MAIN_FILES;
  }
  if (
    ref === 'HEAD~1' ||
    ref === 'HEAD^' ||
    ref === 'a4f90b1' ||
    ref === 'a4f90b17c2e83d4a6b9c1234567890abcdef0002' ||
    ref === 'e8c41a2^' ||
    ref === 'e8c41a2~1' ||
    ref === 'e8c41a29b4d10f7c5a3e8b1234567890abcdef01^' ||
    ref === 'e8c41a29b4d10f7c5a3e8b1234567890abcdef01~1'
  ) {
    return DEMO_GIT_MID_FILES;
  }
  if (ref.endsWith('^') || ref.endsWith('~1')) {
    return DEMO_GIT_EMPTY_TREE_SHA === ref ? {} : DEMO_GIT_MAIN_FILES;
  }
  return DEMO_GIT_FEATURE_FILES;
}

export function inspectGitRepoWeb(path: string): GitRepoInfo {
  const repoRoot = path.trim() || 'demo://git/cleardiff-demo';
  const isDirty =
    JSON.stringify(DEMO_GIT_WORKING_TREE) !== JSON.stringify(DEMO_GIT_FEATURE_FILES);
  return {
    repoRoot,
    currentBranch: 'feature/v1.0.1',
    headShortSha: 'e8c41a2',
    isDirty,
    localBranches: ['feature/v1.0.1', 'main'],
    remoteBranches: ['origin/main'],
    tags: ['v1.0.0', 'v1.0.2'],
    commits: DEMO_GIT_COMMITS,
    stashes: DEMO_GIT_STASHES,
    conflictFiles: [...DEMO_GIT_CONFLICT_FILES],
  };
}

export function compareGitRefsWeb(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): GitCompareResult {
  const lSnap = getDemoGitSnapshot(leftRef);
  const rSnap = getDemoGitSnapshot(rightRef);
  const allPaths = Array.from(new Set([...Object.keys(lSnap), ...Object.keys(rSnap)])).sort();

  const files: GitChangedFile[] = [];
  const stats: GitCompareStats = {
    totalFiles: 0,
    added: 0,
    modified: 0,
    deleted: 0,
    renamed: 0,
    typeChanged: 0,
    totalAdditions: 0,
    totalDeletions: 0,
  };

  const diffOpts: TextDiffOptions = {
    ignoreCase: false,
    whitespace: 'exact',
    ignoreBlankLines: false,
    ignoreLineEndings: true,
    ignoreComments: false,
    unimportantRegexes: [],
    algorithm: 'myers',
    computeInline: false,
  };

  for (const p of allPaths) {
    const lContent = lSnap[p];
    const rContent = rSnap[p];
    if (lContent === rContent) continue;

    if (lContent === undefined && rContent !== undefined) {
      const adds = rContent === '' ? 0 : rContent.replace(/\n$/, '').split('\n').length;
      files.push({ path: p, oldPath: null, status: 'added', additions: adds, deletions: 0, isBinary: false });
      stats.added++;
      stats.totalAdditions += adds;
    } else if (lContent !== undefined && rContent === undefined) {
      const dels = lContent === '' ? 0 : lContent.replace(/\n$/, '').split('\n').length;
      files.push({ path: p, oldPath: null, status: 'deleted', additions: 0, deletions: dels, isBinary: false });
      stats.deleted++;
      stats.totalDeletions += dels;
    } else {
      const d = diffTextsWeb(lContent, rContent, diffOpts);
      const adds = d.stats.changedLines + d.stats.rightOnlyLines;
      const dels = d.stats.changedLines + d.stats.leftOnlyLines;
      files.push({ path: p, oldPath: null, status: 'modified', additions: adds, deletions: dels, isBinary: false });
      stats.modified++;
      stats.totalAdditions += adds;
      stats.totalDeletions += dels;
    }
  }
  stats.totalFiles = files.length;

  const isVirtual = (r: string) => r === 'WORKING_TREE' || r === 'INDEX';
  const commits =
    !isVirtual(leftRef) && !isVirtual(rightRef) && leftRef !== rightRef
      ? DEMO_GIT_COMMITS.slice(0, leftRef === 'HEAD~1' ? 1 : 2)
      : [];

  return {
    repoRoot: repoRoot.trim() || 'demo://git/cleardiff-demo',
    leftRef,
    rightRef,
    files,
    commits,
    stats,
  };
}

export function compareGitCommitWeb(repoRoot: string, commitHash: string): GitCompareResult {
  const cleanHash = commitHash.trim();
  const matched =
    DEMO_GIT_COMMITS.find((c) => c.hash === cleanHash || c.shortHash === cleanHash || c.hash.startsWith(cleanHash)) ??
    DEMO_GIT_COMMITS[0];
  const isRoot = matched.shortHash === '7d21c03';
  const leftRef = isRoot ? DEMO_GIT_EMPTY_TREE_SHA : `${matched.hash}^`;
  const rightRef = matched.hash;
  const res = compareGitRefsWeb(repoRoot, leftRef, rightRef);
  return {
    ...res,
    leftRef,
    rightRef,
    commits: [matched],
  };
}

export function getGitFileHistoryWeb(
  _repoRoot: string,
  relPath: string,
  maxCount = 30,
): GitCommitInfo[] {
  const clean = relPath.trim().replace(/^\/+/, '');
  if (!clean || maxCount === 0) return [];
  const snapshots: Array<{ commit: GitCommitInfo; cur: Record<string, string>; prev: Record<string, string> }> = [
    { commit: DEMO_GIT_COMMITS[0], cur: DEMO_GIT_FEATURE_FILES, prev: DEMO_GIT_MID_FILES },
    { commit: DEMO_GIT_COMMITS[1], cur: DEMO_GIT_MID_FILES, prev: DEMO_GIT_MAIN_FILES },
    { commit: DEMO_GIT_COMMITS[2], cur: DEMO_GIT_MAIN_FILES, prev: {} },
  ];
  const matched: GitCommitInfo[] = [];
  for (const item of snapshots) {
    if (item.cur[clean] !== item.prev[clean]) {
      matched.push(item.commit);
    }
  }
  return (matched.length > 0 ? matched : DEMO_GIT_COMMITS.slice(0, 1)).slice(0, maxCount);
}

export function getGitFileBlameWeb(
  _repoRoot: string,
  gitRef: string,
  relPath: string,
): GitBlameLine[] {
  const ref = gitRef.trim();
  if (ref === DEMO_GIT_EMPTY_TREE_SHA) return [];
  const snap = getDemoGitSnapshot(ref);
  const content = snap[relPath];
  if (!content) return [];

  const mainLines = new Set((DEMO_GIT_MAIN_FILES[relPath] ?? '').split('\n'));
  const midLines = new Set((DEMO_GIT_MID_FILES[relPath] ?? '').split('\n'));
  const featLines = new Set((DEMO_GIT_FEATURE_FILES[relPath] ?? '').split('\n'));
  const rawLines = content.endsWith('\n') ? content.slice(0, -1).split('\n') : content.split('\n');

  return rawLines.map((line, idx) => {
    let commit: GitCommitInfo | null = null;
    if ((ref === 'WORKING_TREE' || ref === 'INDEX') && !featLines.has(line)) {
      return {
        lineNo: idx + 1,
        hash: '0000000000000000000000000000000000000000',
        shortHash: '0000000',
        author: 'Not Committed Yet',
        date: '2026-12-01 14:18',
        summary: ref === 'INDEX' ? 'Staged local change' : 'Working tree local edit',
      };
    }
    if (mainLines.has(line)) {
      commit = DEMO_GIT_COMMITS[2];
    } else if (midLines.has(line)) {
      commit = DEMO_GIT_COMMITS[1];
    } else {
      commit = DEMO_GIT_COMMITS[0];
    }
    return {
      lineNo: idx + 1,
      hash: commit.hash,
      shortHash: commit.shortHash,
      author: commit.author,
      date: commit.date,
      summary: commit.subject,
    };
  });
}

export function readGitConflictStagesWeb(repoRoot: string, relPath: string): GitConflictStages {
  const root = repoRoot.trim() || 'demo://git/cleardiff-demo';
  const cleanRel = relPath.trim().replace(/^\/+/, '');
  const workingPath = `${root.replace(/\/+$/, '')}/${cleanRel}`;
  if (cleanRel === 'config/release.json') {
    return {
      relPath: cleanRel,
      workingPath,
      baseContent: DEMO_GIT_MAIN_FILES['config/release.json'],
      oursContent: `{\n  "version": "1.0.2",\n  "channel": "stable",\n  "defaultTheme": "light",\n  "features": {\n    "gitCompare": true,\n    "clipboardQuickCompare": true,\n    "ideaDiffRibbons": true\n  }\n}\n`,
      theirsContent: `{\n  "version": "1.0.2",\n  "channel": "enterprise",\n  "defaultTheme": "light",\n  "features": {\n    "gitCompare": true,\n    "duplicateFinder": true,\n    "splitDropZone": true\n  }\n}\n`,
    };
  }
  return {
    relPath: cleanRel,
    workingPath,
    baseContent: DEMO_GIT_MAIN_FILES[cleanRel] ?? '',
    oursContent: DEMO_GIT_FEATURE_FILES[cleanRel] ?? DEMO_GIT_WORKING_TREE[cleanRel] ?? '',
    theirsContent: DEMO_GIT_STASH0_FILES[cleanRel] ?? DEMO_GIT_MID_FILES[cleanRel] ?? '',
  };
}

export function readGitFileContentWeb(
  repoRoot: string,
  gitRef: string,
  relPath: string,
): TextFileDocument {
  const snap = getDemoGitSnapshot(gitRef);
  const content = snap[relPath] ?? '';
  const bytes = encUtf8(content);
  return {
    path: `git::${repoRoot}::${gitRef}::${relPath}`,
    fileName: relPath.split('/').pop() || relPath,
    content,
    encoding: 'UTF-8',
    hasBom: false,
    lineEnding: 'LF',
    byteSize: bytes.length,
    lineCount: content === '' ? 0 : content.split('\n').length,
    language: detectLanguage(relPath),
    isBinary: false,
    readOnly: gitRef !== 'WORKING_TREE',
    modifiedMs: Date.now(),
  };
}

export function checkoutGitFileWeb(_repoRoot: string, sourceRef: string, relPath: string): void {
  if (sourceRef === 'WORKING_TREE') {
    throw new Error('不能从工作区自身检出文件 / Cannot check out a file from the working tree itself');
  }
  const snap = getDemoGitSnapshot(sourceRef);
  if (relPath in snap) {
    DEMO_GIT_WORKING_TREE[relPath] = snap[relPath];
  } else {
    delete DEMO_GIT_WORKING_TREE[relPath];
  }
}

export function exportGitDiffPatchWeb(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): string {
  const res = compareGitRefsWeb(repoRoot, leftRef, rightRef);
  const lSnap = getDemoGitSnapshot(leftRef);
  const rSnap = getDemoGitSnapshot(rightRef);
  return res.files
    .map((f) =>
      exportUnifiedPatchWeb(
        `a/${f.oldPath || f.path}`,
        `b/${f.path}`,
        lSnap[f.oldPath || f.path] ?? '',
        rSnap[f.path] ?? '',
      ),
    )
    .join('\n');
}

export function exportGitDiffHtmlWeb(repoRoot: string, result: GitCompareResult): string {
  const esc = (s: string) =>
    s
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  const lang = htmlLangTag();
  const docTitle = t('reportGitTitle');
  const heading = t('reportGitHeading');
  const colStatus = t('reportColStatus');
  const colPath = t('reportColPath');
  const statusMap: Record<string, string> = {
    added: trWeb('新增', 'Added'),
    modified: trWeb('修改', 'Modified'),
    deleted: trWeb('删除', 'Deleted'),
    renamed: trWeb('重命名', 'Renamed'),
    typeChanged: trWeb('类型变更', 'Type Changed'),
  };
  const s = result.stats;
  const summaryHtml = trWeb(
    `<div class="summary"><span>变更文件：<strong>${s.totalFiles}</strong></span><span>新增：<strong>${s.added}</strong></span><span>修改：<strong>${s.modified}</strong></span><span>删除：<strong>${s.deleted}</strong></span><span>重命名：<strong>${s.renamed}</strong></span><span class="add">+${s.totalAdditions}</span><span class="del">-${s.totalDeletions}</span></div>`,
    `<div class="summary"><span>Files: <strong>${s.totalFiles}</strong></span><span>Added: <strong>${s.added}</strong></span><span>Modified: <strong>${s.modified}</strong></span><span>Deleted: <strong>${s.deleted}</strong></span><span>Renamed: <strong>${s.renamed}</strong></span><span class="add">+${s.totalAdditions}</span><span class="del">-${s.totalDeletions}</span></div>`,
  );
  const rows = result.files
    .map(
      (f) =>
        `<tr><td><span class="badge ${esc(f.status)}">${esc(statusMap[f.status] ?? f.status)}</span></td><td>${esc(f.oldPath ? `${f.oldPath} → ${f.path}` : f.path)}</td><td class="add">+${f.additions}</td><td class="del">-${f.deletions}</td></tr>`,
    )
    .join('\n');
  return `<!DOCTYPE html><html lang="${lang}"><head><meta charset="UTF-8"><title>${esc(docTitle)}</title><style>body{background:#f7f9fc;color:#1e2430;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;margin:0}header{padding:14px 16px;background:#eef2f7;border-bottom:1px solid #dfe4ee}h2{margin:0 0 8px 0;font-size:17px}.summary{display:flex;flex-wrap:wrap;gap:14px;font-size:12.5px;color:#475569}table{width:100%;border-collapse:collapse;background:#fff;font-size:13px}th,td{padding:7px 12px;border-bottom:1px solid #e5e9f0;text-align:left}th{background:#f1f5f9}.add{color:#15803d;font-weight:600}.del{color:#dc2626;font-weight:600}.badge{display:inline-block;padding:1px 7px;border-radius:10px;font-size:11.5px;background:#e2e8f0;color:#334155}.badge.added{background:#dcfce7;color:#166534}.badge.modified{background:#dbeafe;color:#1e40af}.badge.deleted{background:#fee2e2;color:#991b1b}.badge.renamed{background:#f3e8ff;color:#6b21a8}@media (prefers-color-scheme:dark){body{background:#181a1f;color:#dfe1e5}header{background:#23262e;border-bottom-color:#323642}.summary{color:#94a3b8}table{background:#1e1f22}th{background:#262933;color:#f1f5f9}th,td{border-bottom-color:#323438}.add{color:#34d399}.del{color:#f87171}.badge{background:#2e323d;color:#cbd5e1}.badge.added{background:rgba(16,185,129,.22);color:#6ee7b7}.badge.modified{background:rgba(59,130,246,.22);color:#93c5fd}.badge.deleted{background:rgba(239,68,68,.22);color:#fca5a5}.badge.renamed{background:rgba(168,85,247,.22);color:#d8b4fe}}@media print{body{background:#fff;color:#000}header{background:#fff;border-bottom:1px solid #ccc}table{background:#fff}th{background:#f3f4f6}}</style></head><body><header><h2>${esc(heading)}: ${esc(repoRoot)} (${esc(result.leftRef)} ⇄ ${esc(result.rightRef)})</h2>${summaryHtml}</header><table><thead><tr><th>${esc(colStatus)}</th><th>${esc(colPath)}</th><th>+</th><th>-</th></tr></thead><tbody>${rows}</tbody></table></body></html>`;
}

export function configureGitExternalToolWeb(exePath?: string | null): string {
  const exe = (exePath?.trim() || 'cleardiff').replace(/\\/g, '/').replace(/'/g, `'\\''`);
  return [
    'git config --global diff.tool cleardiff',
    `git config --global difftool.cleardiff.cmd "'${exe}' \\"$LOCAL\\" \\"$REMOTE\\""`,
    'git config --global difftool.prompt false',
    'git config --global merge.tool cleardiff',
    `git config --global mergetool.cleardiff.cmd "'${exe}' \\"$LOCAL\\" \\"$REMOTE\\" \\"$BASE\\" \\"$MERGED\\""`,
    'git config --global mergetool.cleardiff.trustExitCode false',
  ].join('\n');
}

export function findGitMergeBaseWeb(
  _repoRoot: string,
  leftRef: string,
  rightRef: string,
): string {
  if (leftRef.trim() === rightRef.trim()) return leftRef.trim();
  return DEMO_GIT_MERGE_BASE_SHA;
}

export function compareGitRefsMergeBaseWeb(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): GitCompareResult {
  const base = findGitMergeBaseWeb(repoRoot, leftRef, rightRef);
  const res = compareGitRefsWeb(repoRoot, base, rightRef);
  return {
    ...res,
    leftRef: base,
    mergeBase: base,
    requestedLeftRef: leftRef,
  };
}

export function searchGitCommitsWeb(
  _repoRoot: string,
  query: string,
  _allRefs = false,
  maxCount = 80,
): GitCommitInfo[] {
  const q = query.trim().toLowerCase();
  if (!q) return DEMO_GIT_COMMITS.slice(0, maxCount);
  return DEMO_GIT_COMMITS.filter(
    (c) =>
      c.hash.toLowerCase().includes(q) ||
      c.shortHash.toLowerCase().includes(q) ||
      c.subject.toLowerCase().includes(q) ||
      c.author.toLowerCase().includes(q),
  ).slice(0, maxCount);
}

export function getGitStatusEntriesWeb(_repoRoot: string): GitStatusEntry[] {
  const keys = new Set<string>([
    ...Object.keys(DEMO_GIT_FEATURE_FILES),
    ...Object.keys(DEMO_GIT_INDEX_FILES),
    ...Object.keys(DEMO_GIT_WORKING_TREE),
    ...DEMO_GIT_CONFLICT_FILES,
  ]);
  const entries: GitStatusEntry[] = [];
  for (const rel of Array.from(keys).sort()) {
    const inHead = rel in DEMO_GIT_FEATURE_FILES;
    const inIdx = rel in DEMO_GIT_INDEX_FILES;
    const inWt = rel in DEMO_GIT_WORKING_TREE;
    const headTxt = DEMO_GIT_FEATURE_FILES[rel];
    const idxTxt = DEMO_GIT_INDEX_FILES[rel];
    const wtTxt = DEMO_GIT_WORKING_TREE[rel];
    const isConflicted = DEMO_GIT_CONFLICT_FILES.includes(rel);

    const indexStatus = !inHead && inIdx ? 'A' : inHead && !inIdx ? 'D' : headTxt !== idxTxt ? 'M' : ' ';
    const worktreeStatus = !inIdx && inWt ? '?' : inIdx && !inWt ? 'D' : idxTxt !== wtTxt ? 'M' : ' ';
    const isUntracked = !inHead && !inIdx && inWt;
    const isStaged = indexStatus !== ' ';
    const hasUnstaged = worktreeStatus !== ' ';
    if (!isStaged && !hasUnstaged && !isConflicted) continue;
    entries.push({
      path: rel,
      oldPath: null,
      indexStatus: isConflicted ? 'U' : indexStatus,
      worktreeStatus: isConflicted ? 'U' : worktreeStatus,
      isStaged,
      hasUnstaged,
      isUntracked,
      isConflicted,
    });
  }
  return entries;
}

function assertSafeDemoRelPath(relPath: string): string {
  const norm = relPath.replace(/\\/g, '/');
  if (
    !norm ||
    norm.startsWith('/') ||
    /^[A-Za-z]:/.test(norm) ||
    norm.split('/').some((s) => s === '..' || s === '.' || s.toLowerCase() === '.git' || s === '')
  ) {
    throw new Error(`无效相对路径 / Invalid relative path: ${relPath}`);
  }
  return norm;
}

export function stageGitFileWeb(_repoRoot: string, relPath: string): void {
  const norm = assertSafeDemoRelPath(relPath);
  if (norm in DEMO_GIT_WORKING_TREE) {
    DEMO_GIT_INDEX_FILES[norm] = DEMO_GIT_WORKING_TREE[norm];
  } else {
    delete DEMO_GIT_INDEX_FILES[norm];
  }
}

export function unstageGitFileWeb(_repoRoot: string, relPath: string): void {
  const norm = assertSafeDemoRelPath(relPath);
  if (norm in DEMO_GIT_FEATURE_FILES) {
    DEMO_GIT_INDEX_FILES[norm] = DEMO_GIT_FEATURE_FILES[norm];
  } else {
    delete DEMO_GIT_INDEX_FILES[norm];
  }
}
