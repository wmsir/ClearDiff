<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue';
import Icon from './Icon.vue';
import IdeaDiffPane from './IdeaDiffPane.vue';
import GitBranchSyncBar from './git/GitBranchSyncBar.vue';
import GitCommitGraph from './git/GitCommitGraph.vue';
import GitAdvancedModal from './git/GitAdvancedModal.vue';
import { t, tr } from '../i18n';
import {
  checkoutGitFile,
  compareGitCommit,
  compareGitRefs,
  compareGitRefsMergeBase,
  configureGitExternalTool,
  exportGitDiffHtml,
  exportGitDiffPatch,
  exportUnifiedPatch,
  getGitFileBlame,
  getGitFileHistory,
  getGitStatusEntries,
  gitCherryPick,
  gitCommitStaged,
  gitListSubmodules,
  gitMarkConflictResolved,
  gitStageHunk,
  gitStashApply,
  gitStashDrop,
  gitStashPop,
  gitStashPush,
  inspectGitRepo,
  isHarmonyRuntime,
  isTauriRuntime,
  pickFolder,
  readGitConflictStages,
  readGitFileContent,
  revealInExplorer,
  saveExportReport,
  saveTextFile,
  searchGitCommits,
  stageGitFile,
  unstageGitFile,
  writeClipboardText,
} from '../api/ipc';
import { appConfirm, appPrompt } from '../composables/useAppDialog';
import {
  buildGitDirectoryTree,
  classifyGitFileStatus,
  collectAllTreeDirKeys,
  collectOrderedTreeFiles,
  countGitConflictsInFiles,
  filterGitChangedFiles,
  filterGitCommits,
  findAncestorDirKeys,
  flattenGitDirectoryTree,
  formatRefBadge as formatGitRefBadgeHelper,
  GIT_EMPTY_TREE_SHA,
  hasUnsafeGitRelPath,
  highlightRevisionLines,
  isBranchRefIn,
  isGitImagePath,
  isVirtualRefName,
  joinRepoPath,
  parseGitUnifiedDiff,
  parseRefPair,
  pickDefaultRefs,
  REF_INDEX,
  REF_WORKING_TREE,
  sanitizeRefSlug,
  splitDirAndName,
  type GitFileViewMode,
  type GitFlatTreeRow,
  type GitStatusFilter,
  type GitTreeNode,
  type ParsedGitFileDiff,
  type ParsedGitHunk,
} from '../composables/useGitDiffHelpers';
import type {
  GitActionResult,
  GitBlameLine,
  GitChangedFile,
  GitCommitInfo,
  GitCompareResult,
  GitConflictStages,
  GitRepoInfo,
  GitStashInfo,
  GitStatusEntry,
  GitSubmoduleStatus,
  SessionKind,
  TextFileDocument,
} from '../api/types';
import { basename, detectLanguage, formatBytes } from '../utils/format';
import { isDocumentPath } from '../utils/documentKinds';

export type { GitStatusEntry };

export interface GitMergeConflictPayload {
  repoRoot: string;
  relPath: string;
  workingPath: string;
  baseContent: string;
  oursContent: string;
  theirsContent: string;
  title: string;
}

/** Extended GitCompareResult matching cleardiff-git v1.0.3 (merge-base three-dot fields). */
export interface GitCompareResultV2 extends GitCompareResult {
  mergeBase?: string | null;
  requestedLeftRef?: string | null;
}

const DEFAULT_SIDEBAR_WIDTH = 312;
const MIN_SIDEBAR_WIDTH = 220;
const MAX_SIDEBAR_WIDTH = 620;

const props = defineProps<{
  leftPath: string;
  rightPath: string;
  refreshNonce?: number;
  refreshPaths?: string[];
  defaultOptions?: Record<string, unknown>;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'open-tab', kind: SessionKind, left: string, right: string, title?: string): void;
  (e: 'open-merge-conflict', payload: GitMergeConflictPayload): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'update-default-options', opts: Record<string, unknown>): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
  (e: 'dirty-change', dirty: boolean): void;
}>();

function gt(key: string): string {
  return t(key);
}

type StatusFilter = GitStatusFilter;
type SidebarTab = 'files' | 'commits';
type FileViewMode = GitFileViewMode;
type TreeNode = GitTreeNode;
type FlatTreeRow = GitFlatTreeRow;

const rootRef = ref<HTMLElement | null>(null);
const sidebarScrollRef = ref<HTMLElement | null>(null);

// Repo & Ref State
const repoInput = ref(props.leftPath);
const repoInfo = shallowRef<GitRepoInfo | null>(null);
const leftRef = ref('HEAD');
const rightRef = ref(REF_WORKING_TREE);
const loadingRepo = ref(false);
const loadingDiff = ref(false);
const result = shallowRef<GitCompareResultV2 | null>(null);
const activeCommit = ref<GitCommitInfo | null>(null);
const resolvingConflictPath = ref<string | null>(null);
let compareSeq = 0;

// Three-dot (IDEA Merge-Base) branch compare preference & active state
const threeDotPref = ref<boolean>(
  typeof props.defaultOptions?.threeDot === 'boolean' ? props.defaultOptions.threeDot : true,
);
const threeDotActive = ref<boolean>(false);

// Working-tree / Index status entries (drives single-file stage / unstage badges & actions)
const gitStatusEntries = shallowRef<GitStatusEntry[]>([]);
const demoStagedOverrides = ref<Record<string, 'staged' | 'unstaged'>>({});
let statusLoadSeq = 0;

// v1.8.0 Commit, Hunk Staging, Stash Actions & Submodules state
const commitMessage = ref('');
const commitAmend = ref(false);
const commitBusy = ref(false);
const stashPanelOpen = ref(false);
const stashBusy = ref(false);
const submodules = shallowRef<GitSubmoduleStatus[]>([]);
const submodulesOpen = ref(false);
const activeFileHunks = shallowRef<ParsedGitHunk[]>([]);
const hunkBusyIdx = ref<number | null>(null);
let hunkComputeSeq = 0;

// Resizable Sidebar & Navigation State
const sidebarWidth = ref(DEFAULT_SIDEBAR_WIDTH);
const isResizing = ref(false);
const sidebarTab = ref<SidebarTab>('files');
const fileViewMode = ref<FileViewMode>(
  props.defaultOptions?.fileViewMode === 'flat' ? 'flat' : 'tree',
);
const compactFolders = ref(
  typeof props.defaultOptions?.compactFolders === 'boolean'
    ? props.defaultOptions.compactFolders
    : true,
);
const gitCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });

const collapsedDirs = shallowRef<Set<string>>(new Set());
const statusFilter = ref<StatusFilter>('all');
const searchQuery = ref('');
const debouncedSearchQuery = ref('');
let searchQueryTimer: ReturnType<typeof setTimeout> | null = null;
const hoveredFilePath = ref<string | null>(null);
const sidebarScrollTop = ref(0);
const sidebarViewportH = ref(560);
let sidebarResizeObserver: ResizeObserver | null = null;
const revBodyRef = ref<HTMLElement | null>(null);
const revScrollTop = ref(0);
const revViewportH = ref(520);
let revResizeObserver: ResizeObserver | null = null;

watch(searchQuery, (val) => {
  if (searchQueryTimer !== null) {
    clearTimeout(searchQueryTimer);
    searchQueryTimer = null;
  }
  if (!val.trim()) {
    debouncedSearchQuery.value = '';
    return;
  }
  searchQueryTimer = setTimeout(() => {
    searchQueryTimer = null;
    debouncedSearchQuery.value = val;
  }, 120);
});
const commitSearchQuery = ref('');
const commitScope = ref<'range' | 'repo'>('repo');
const searchAllBranches = ref<boolean>(
  typeof props.defaultOptions?.searchAllBranches === 'boolean'
    ? props.defaultOptions.searchAllBranches
    : false,
);
const commitSearchLoading = ref(false);
const commitSearchResults = shallowRef<GitCommitInfo[] | null>(null);
const commitSearchFromBackend = ref(false);
const commitSearchError = ref<string | null>(null);
let commitSearchSeq = 0;
let commitSearchTimer: ReturnType<typeof setTimeout> | null = null;

// Active Diff Stage State
const activeFile = ref<GitChangedFile | null>(null);
const diffPaneLoading = ref(false);
const diffPaneError = ref<string | null>(null);
const activeLeftDoc = shallowRef<TextFileDocument | null>(null);
const activeRightDoc = shallowRef<TextFileDocument | null>(null);
const activeLeftText = ref('');
const editableRightText = ref('');
const savedRightText = ref('');
const rightDirty = ref(false);
watch(rightDirty, (d) => emit('dirty-change', d), { immediate: true });
let fileLoadSeq = 0;

// Git Blame State
const showBlame = ref(
  typeof props.defaultOptions?.showBlame === 'boolean' ? props.defaultOptions.showBlame : false,
);
const blameLines = shallowRef<GitBlameLine[]>([]);
const blameLoading = ref(false);
let blameLoadSeq = 0;

// Per-File Commit History Drawer State
const showFileHistory = ref(false);
const fileHistory = shallowRef<GitCommitInfo[]>([]);
const fileHistoryLoading = ref(false);
const fileHistoryError = ref<string | null>(null);
const historySnapshot = ref<GitCommitInfo | null>(null);
let historyLoadSeq = 0;

// Interactive Multi-Lane Commit Topology Graph State
const showCommitGraph = ref(false);
const commitGraphExpanded = ref(false);
const graphCommits = computed<GitCommitInfo[]>(() => repoInfo.value?.commits ?? []);

function toggleCommitGraph() {
  showCommitGraph.value = !showCommitGraph.value;
  if (!showCommitGraph.value) {
    commitGraphExpanded.value = false;
  }
}

async function handleCommitGraphSelect(commit: GitCommitInfo) {
  await inspectSingleCommit(commit);
}

async function handleCommitGraphComparePair(baseHash: string, targetHash: string) {
  if (!baseHash || !targetHash || baseHash === targetHash) return;
  const baseCommit = graphCommits.value.find((c) => c.hash === baseHash);
  const targetCommit = graphCommits.value.find((c) => c.hash === targetHash);
  const baseRef = baseCommit?.shortHash || baseHash;
  const targetRef = targetCommit?.shortHash || targetHash;
  if (commitGraphExpanded.value) {
    commitGraphExpanded.value = false;
  }
  sidebarTab.value = 'files';
  const ok = await runCompare({ left: baseRef, right: targetRef, threeDot: false });
  if (ok) {
    emit(
      'notify',
      `${tr('已对比提交', 'Comparing commits')} ${baseRef} ⇄ ${targetRef}`,
      'info',
    );
  }
}

// File Revision Viewer Modal ("Open file at any revision")
interface RevisionViewerState {
  commit: GitCommitInfo;
  relPath: string;
  resolvedPath: string;
  loading: boolean;
  error: string | null;
  doc: TextFileDocument | null;
}
const revisionViewer = shallowRef<RevisionViewerState | null>(null);
const revisionWrap = ref(false);
const revisionSearch = ref('');
const debouncedRevisionSearch = ref('');
let revisionSearchTimer: ReturnType<typeof setTimeout> | null = null;
watch(revisionSearch, (q) => {
  if (revisionSearchTimer !== null) {
    clearTimeout(revisionSearchTimer);
    revisionSearchTimer = null;
  }
  const trimmed = q.trim();
  if (!trimmed) {
    debouncedRevisionSearch.value = '';
    return;
  }
  revisionSearchTimer = setTimeout(() => {
    debouncedRevisionSearch.value = trimmed;
    revisionSearchTimer = null;
  }, 120);
});
let revisionViewerSeq = 0;

// Single-File Stage / Unstage Confirmation Modal
const stageConfirm = ref<{
  action: 'stage' | 'unstage';
  file: GitChangedFile;
  busy: boolean;
} | null>(null);

// Context Menu & Difftool Modal
const ctxMenu = ref<{ x: number; y: number; file: GitChangedFile } | null>(null);
const conflictsExpanded = ref(true);
const stagingConflictPath = ref<string | null>(null);
const cherryPickBusyHash = ref<string | null>(null);
const showDifftoolModal = ref(false);
const difftoolExeInput = ref('');
const difftoolBusy = ref(false);
const difftoolOutput = ref('');

// v1.12.0 Git Advanced Modal (Amend / Interactive Rebase / Reflog / Worktrees / PR & SVN)
const showAdvancedModal = ref(false);
const externalPatchViewer = shallowRef<{
  title: string;
  patchText: string;
  files: ParsedGitFileDiff[];
  selectedIdx: number;
} | null>(null);

const selectedExternalPatchFile = computed<ParsedGitFileDiff | null>(() => {
  const pv = externalPatchViewer.value;
  if (!pv || pv.files.length === 0) return null;
  return pv.files[Math.min(pv.selectedIdx, pv.files.length - 1)] ?? null;
});

function selectExternalPatchFile(idx: number) {
  const pv = externalPatchViewer.value;
  if (!pv) return;
  externalPatchViewer.value = { ...pv, selectedIdx: idx };
}

function openExternalPatchViewer(patchText: string, title: string) {
  showAdvancedModal.value = false;
  const files = parseGitUnifiedDiff(patchText);
  externalPatchViewer.value = {
    title,
    patchText,
    files,
    selectedIdx: 0,
  };
}

async function copyExternalPatch() {
  const pv = externalPatchViewer.value;
  if (!pv) return;
  try {
    await writeClipboardText(pv.patchText);
    emit('notify', tr('已复制完整补丁文本到剪贴板', 'Copied unified patch to clipboard'), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function exportExternalPatch() {
  const pv = externalPatchViewer.value;
  if (!pv) return;
  try {
    const saved = await saveExportReport('review-diff.patch', pv.patchText, 'Unified Patch', ['patch', 'diff']);
    if (saved) emit('notify', tr('已导出补丁文件', 'Exported patch file') + `: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function handleAdvancedDiffRefs(lRef: string, rRef: string) {
  showAdvancedModal.value = false;
  sidebarTab.value = 'files';
  await runCompare({ left: lRef, right: rRef, threeDot: false });
}

async function handleSwitchWorktree(worktreePath: string) {
  const clean = worktreePath.trim();
  if (!clean) return;
  if (!(await confirmDiscardUnsaved())) return;
  showAdvancedModal.value = false;
  repoInput.value = clean;
  await loadRepo(true);
}

// Derived Repo Collections (defensive defaults for backwards compatibility)
const repoStashes = computed<GitStashInfo[]>(() => repoInfo.value?.stashes ?? []);
const conflictFiles = computed<string[]>(() => repoInfo.value?.conflictFiles ?? []);
const conflictSet = computed<Set<string>>(() => new Set<string>(conflictFiles.value));
const gitStatusMap = computed<Map<string, GitStatusEntry>>(() => {
  const m = new Map<string, GitStatusEntry>();
  for (const e of gitStatusEntries.value) {
    m.set(e.path, e);
  }
  return m;
});
const stagedFilesCount = computed<number>(
  () => gitStatusEntries.value.filter((e) => e.isStaged).length,
);

function emitDefaultOptions() {
  emit('update-default-options', {
    threeDot: threeDotPref.value,
    fileViewMode: fileViewMode.value,
    compactFolders: compactFolders.value,
    showBlame: showBlame.value,
    searchAllBranches: searchAllBranches.value,
  });
}

function setFileViewMode(mode: FileViewMode) {
  if (fileViewMode.value === mode) return;
  fileViewMode.value = mode;
  emitDefaultOptions();
}

function toggleCompactFolders() {
  compactFolders.value = !compactFolders.value;
  emitDefaultOptions();
}

function toggleSearchAllBranches() {
  searchAllBranches.value = !searchAllBranches.value;
  emitDefaultOptions();
  if (commitSearchQuery.value.trim()) {
    void executeCommitSearch(commitSearchQuery.value);
  }
}

// ---------- Unified IPC Wrappers (routed strictly via ../api/ipc) ----------

function isHarmonyLocalRepo(repoRoot?: string | null): boolean {
  return (
    isHarmonyRuntime() &&
    !isTauriRuntime() &&
    Boolean(repoRoot && !repoRoot.trim().startsWith('demo://'))
  );
}

function formatGitActionToast(res: GitActionResult, fallback: string): string {
  const parts: string[] = [];
  if (res.summary && res.summary.trim()) {
    parts.push(res.summary.trim());
  }
  const appendOut = (raw: string | undefined) => {
    const text = (raw || '').trim();
    if (!text) return;
    const compact = text
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter(Boolean)
      .slice(0, 2)
      .join(' | ');
    if (!compact || parts.some((p) => p.includes(compact))) return;
    parts.push(compact.length > 160 ? `${compact.slice(0, 157)}...` : compact);
  };
  appendOut(res.stdout);
  appendOut(res.stderr);
  return parts.join(' — ') || fallback;
}

async function compareGitRefsMergeBaseLocal(
  repoRoot: string,
  left: string,
  right: string,
): Promise<GitCompareResultV2> {
  if (isHarmonyLocalRepo(repoRoot)) {
    return compareGitRefs(repoRoot, left, right);
  }
  return compareGitRefsMergeBase(repoRoot, left, right);
}

async function searchGitCommitsLocal(
  repoRoot: string,
  query: string,
  allRefs: boolean,
  maxCount = 80,
): Promise<{ commits: GitCommitInfo[]; fromBackend: boolean }> {
  if (isHarmonyLocalRepo(repoRoot)) {
    const localCommits = repoInfo.value?.commits ?? [];
    return {
      commits: filterGitCommits(localCommits, query).slice(0, maxCount),
      fromBackend: false,
    };
  }
  const commits = await searchGitCommits(repoRoot, query, allRefs, maxCount);
  return { commits, fromBackend: isTauriRuntime() };
}

async function getGitStatusEntriesLocal(repoRoot: string): Promise<GitStatusEntry[]> {
  if (isHarmonyLocalRepo(repoRoot)) {
    return [];
  }
  try {
    const entries = await getGitStatusEntries(repoRoot);
    if (isTauriRuntime()) return entries;
    const map = new Map<string, GitStatusEntry>();
    for (const entry of entries) {
      map.set(entry.path, { ...entry });
    }
    for (const [p, state] of Object.entries(demoStagedOverrides.value)) {
      const existing = map.get(p);
      if (state === 'staged') {
        map.set(p, {
          path: p,
          oldPath: existing?.oldPath ?? null,
          indexStatus: existing?.isUntracked ? 'A' : existing?.worktreeStatus?.trim() || 'M',
          worktreeStatus: ' ',
          isStaged: true,
          hasUnstaged: false,
          isUntracked: false,
          isConflicted: false,
        });
      } else if (existing) {
        existing.indexStatus = ' ';
        existing.worktreeStatus = existing.worktreeStatus.trim() || 'M';
        existing.isStaged = false;
        existing.hasUnstaged = true;
      }
    }
    return Array.from(map.values());
  } catch {
    return [];
  }
}

async function stageGitFileLocal(repoRoot: string, relPath: string): Promise<'backend' | 'demo'> {
  await stageGitFile(repoRoot, relPath);
  if (!isTauriRuntime()) {
    demoStagedOverrides.value = { ...demoStagedOverrides.value, [relPath]: 'staged' };
    return 'demo';
  }
  return 'backend';
}

async function unstageGitFileLocal(repoRoot: string, relPath: string): Promise<'backend' | 'demo'> {
  await unstageGitFile(repoRoot, relPath);
  if (!isTauriRuntime()) {
    demoStagedOverrides.value = { ...demoStagedOverrides.value, [relPath]: 'unstaged' };
    return 'demo';
  }
  return 'backend';
}

async function refreshSubmodules(repoRoot: string) {
  try {
    submodules.value = await gitListSubmodules(repoRoot);
  } catch {
    submodules.value = [];
  }
}

async function handleCommitStaged() {
  const root = (result.value?.repoRoot || repoInfo.value?.repoRoot || repoInput.value).trim();
  const msg = commitMessage.value.trim();
  if (!root || !msg || commitBusy.value) return;
  commitBusy.value = true;
  try {
    const res = await gitCommitStaged(root, msg, commitAmend.value);
    commitMessage.value = '';
    commitAmend.value = false;
    emit('notify', `${t('git.adv.commitBtn')}: ${res.shortHash} — ${res.summary}`, 'success');
    await softRefreshAfterFileMutation(true);
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    commitBusy.value = false;
  }
}

async function handleStashPush() {
  const root = (result.value?.repoRoot || repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!root || stashBusy.value) return;
  const msg = await appPrompt(t('git.adv.stashPush'), '', {
    title: t('git.adv.stashPush'),
    placeholder: t('git.adv.commitPlaceholder'),
  });
  if (msg === null) return;
  stashBusy.value = true;
  try {
    const out = await gitStashPush(root, msg.trim() || null, false);
    emit('notify', out || t('git.adv.stashPush'), 'success');
    await softRefreshAfterFileMutation(true);
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    stashBusy.value = false;
  }
}

async function handleStashAction(action: 'apply' | 'pop' | 'drop', stashRef: string) {
  const root = (result.value?.repoRoot || repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!root || stashBusy.value) return;
  if (action === 'drop') {
    const ok = await appConfirm(`${t('git.adv.stashDrop')}: ${stashRef}`, {
      title: t('git.adv.stashDrop'),
      confirmText: t('confirm'),
      cancelText: t('cancel'),
      danger: true,
    });
    if (!ok) return;
  }
  stashBusy.value = true;
  try {
    if (action === 'apply') await gitStashApply(root, stashRef);
    else if (action === 'pop') await gitStashPop(root, stashRef);
    else await gitStashDrop(root, stashRef);
    const label =
      action === 'apply'
        ? t('git.adv.stashApply')
        : action === 'pop'
          ? t('git.adv.stashPop')
          : t('git.adv.stashDrop');
    emit('notify', `${label}: ${stashRef}`, 'success');
    await softRefreshAfterFileMutation(true);
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    stashBusy.value = false;
  }
}

function openSubmoduleRepo(sub: GitSubmoduleStatus) {
  const root = (result.value?.repoRoot || repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!root) return;
  repoInput.value = joinRepoPath(root, sub.path);
  submodulesOpen.value = false;
  void loadRepo(true);
}

function buildSingleHunkPatch(file: GitChangedFile, hunk: ParsedGitHunk): string {
  const oldRel = (file.oldPath || file.path).replace(/\\/g, '/');
  const newRel = file.path.replace(/\\/g, '/');
  const isCreate = file.status === 'added' && hunk.oldStart === 0 && hunk.oldCount === 0;
  const isDelete = file.status === 'deleted' && hunk.newStart === 0 && hunk.newCount === 0;
  const lines: string[] = [
    isCreate ? '--- /dev/null' : `--- a/${oldRel}`,
    isDelete ? '+++ /dev/null' : `+++ b/${newRel}`,
    hunk.header,
  ];
  for (const hl of hunk.lines) {
    if (hl.kind === 'add') lines.push(`+${hl.text}`);
    else if (hl.kind === 'remove') lines.push(`-${hl.text}`);
    else if (hl.kind === 'context') lines.push(` ${hl.text}`);
    else lines.push(hl.text);
  }
  return `${lines.join('\n')}\n`;
}

async function refreshActiveFileHunks() {
  const file = activeFile.value;
  if (!file || isActiveFileBinary.value || !isComparingWorkingOrIndex.value) {
    activeFileHunks.value = [];
    return;
  }
  const seq = ++hunkComputeSeq;
  try {
    const oldRel = (file.oldPath || file.path).replace(/\\/g, '/');
    const newRel = file.path.replace(/\\/g, '/');
    const patchText = await exportUnifiedPatch(
      `a/${oldRel}`,
      `b/${newRel}`,
      activeLeftText.value,
      editableRightText.value,
      3,
    );
    if (seq !== hunkComputeSeq) return;
    const parsed = parseGitUnifiedDiff(patchText);
    activeFileHunks.value = parsed[0]?.hunks ?? [];
  } catch {
    if (seq === hunkComputeSeq) activeFileHunks.value = [];
  }
}

async function handleStageOrUnstageHunk(hunk: ParsedGitHunk, idx: number, reverse: boolean) {
  const root = (result.value?.repoRoot || repoInfo.value?.repoRoot || repoInput.value).trim();
  const file = activeFile.value;
  if (!root || !file || hunkBusyIdx.value !== null) return;
  hunkBusyIdx.value = idx;
  try {
    const patch = buildSingleHunkPatch(file, hunk);
    await gitStageHunk(root, patch, reverse);
    emit(
      'notify',
      `${reverse ? t('git.adv.unstageHunk') : t('git.adv.stageHunk')} (#${idx + 1})`,
      'success',
    );
    await softRefreshAfterFileMutation(true);
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    hunkBusyIdx.value = null;
  }
}

async function refreshGitStatusEntries(repoRoot: string) {
  const seq = ++statusLoadSeq;
  const entries = await getGitStatusEntriesLocal(repoRoot);
  if (seq !== statusLoadSeq) return;
  gitStatusEntries.value = entries;
}

// ---------- Ref Parsing & Three-Dot Helpers (via useGitDiffHelpers) ----------

const bothRefsAreBranches = computed<boolean>(() => {
  const l = leftRef.value.trim();
  const r = rightRef.value.trim();
  return Boolean(
    l &&
      r &&
      l !== r &&
      isBranchRefIn(repoInfo.value, l) &&
      isBranchRefIn(repoInfo.value, r),
  );
});

const canUseThreeDot = computed<boolean>(() => {
  const l = leftRef.value.trim();
  const r = rightRef.value.trim();
  return Boolean(
    repoInfo.value &&
      l &&
      r &&
      l !== r &&
      !isVirtualRefName(l) &&
      r !== GIT_EMPTY_TREE_SHA,
  );
});

function defaultThreeDotForPair(info: GitRepoInfo | null, l: string, r: string): boolean {
  if (!info) return false;
  if (l.trim() === r.trim()) return false;
  return isBranchRefIn(info, l) && isBranchRefIn(info, r) ? threeDotPref.value : false;
}

watch(
  () => [props.leftPath, props.rightPath],
  ([l, r]) => {
    const pair = parseRefPair(r || '');
    if (pair) {
      leftRef.value = pair.left;
      rightRef.value = pair.right;
      threeDotActive.value =
        pair.threeDot || defaultThreeDotForPair(repoInfo.value, pair.left, pair.right);
    }
    if (l && l !== repoInput.value && l !== repoInfo.value?.repoRoot) {
      repoInput.value = l;
      void loadRepo(true);
    }
  },
);

// Platform Contract #54/#57: external disk-change refresh watcher
watch(
  () => props.refreshNonce,
  async (nextNonce, prevNonce) => {
    if (!nextNonce || nextNonce === prevNonce || !repoInfo.value) return;
    if (rightDirty.value) {
      if (!(await appConfirm(gt('externalChangedConfirm'), { title: tr('外部文件已更改', 'External File Changed'), danger: true }))) {
        emit('notify', gt('externalChangedKept'), 'info');
        return;
      }
      rightDirty.value = false;
    }
    void refreshRepoFromExternal();
  },
);

async function refreshRepoFromExternal() {
  const root = (repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!root) return;
  try {
    const info = await inspectGitRepo(root);
    repoInfo.value = info;
    void refreshGitStatusEntries(info.repoRoot);
    void refreshSubmodules(info.repoRoot);
    await runCompare({ skipDirtyCheck: true, keepActivePath: true });
    emit('notify', gt('externalReloaded'), 'info');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

const knownRefsSet = computed<Set<string>>(() => {
  const set = new Set<string>([REF_WORKING_TREE, REF_INDEX, 'HEAD', 'HEAD~1']);
  if (repoInfo.value) {
    for (const b of repoInfo.value.localBranches) set.add(b);
    for (const b of repoInfo.value.remoteBranches) set.add(b);
    for (const tag of repoInfo.value.tags) set.add(tag);
    for (const s of repoStashes.value) set.add(s.reference);
    for (const c of repoInfo.value.commits) {
      set.add(c.shortHash);
      set.add(c.hash);
    }
  }
  return set;
});

async function confirmDiscardUnsaved(): Promise<boolean> {
  if (!rightDirty.value) return true;
  return appConfirm(
    tr(
      '当前工作区文件有未保存的修改，是否放弃修改并继续？',
      'You have unsaved edits in the working tree file. Discard changes and continue?',
    ),
    { title: tr('放弃未保存修改', 'Discard Unsaved Edits'), danger: true },
  );
}

const isImagePath = isGitImagePath;

function formatRefBadge(refStr: string): string {
  return formatGitRefBadgeHelper(refStr, {
    emptyTree: tr('(初始空树)', '(Empty Tree)'),
    workingTree: tr('工作区', 'Working Tree'),
    index: tr('暂存区', 'Staged Index'),
  });
}

function isFileConflicted(file: GitChangedFile): boolean {
  return conflictSet.value.has(file.path);
}

function statusMeta(
  file: GitChangedFile,
): { code: string; label: string; cls: string; nameCls: string } {
  const meta = classifyGitFileStatus(file, conflictSet.value);
  return {
    code: meta.code,
    label: meta.labelKey === 'gitFilterType' ? meta.fallbackLabel : gt(meta.labelKey),
    cls: meta.cls,
    nameCls: meta.nameCls,
  };
}

// Repository Inspection & Comparison
async function loadRepo(autoCompare = true) {
  let target = repoInput.value.trim();
  if (!target) return;
  if (!(await confirmDiscardUnsaved())) return;

  if (!isTauriRuntime() && !isHarmonyRuntime() && !target.startsWith('demo://')) {
    // Never show sample history under the user's real folder path — be explicit instead
    const useSample = await appConfirm(
      tr(
        '当前设备暂不支持读取本机 Git 仓库历史。\n\n如需对比本机代码文件夹差异，请使用「文件夹比较」或「三方文件夹合并」；也可以打开内置示例仓库体验 Git 审查功能。',
        'Reading local Git history is not available on this device.\n\nTo diff local code folders, use Folder Compare or 3-Way Folder Merge. You can also open the built-in sample repository to try Git Review.',
      ),
      {
        title: tr('Git 审查（示例模式）', 'Git Review (Sample Mode)'),
        confirmText: tr('打开示例仓库', 'Open Sample Repository'),
      },
    );
    if (!useSample) return;
    target = 'demo://git/cleardiff-demo';
    repoInput.value = target;
  }

  loadingRepo.value = true;
  emit('status', tr('正在读取 Git 仓库信息...', 'Inspecting Git repository...'));
  try {
    const info = await inspectGitRepo(target);
    const repoChanged = !result.value || result.value.repoRoot !== info.repoRoot;
    repoInfo.value = info;
    repoInput.value = info.repoRoot;
    activeCommit.value = null;
    if (repoChanged) {
      demoStagedOverrides.value = {};
      commitSearchResults.value = null;
      commitSearchError.value = null;
    }

    let nextLeft = leftRef.value;
    let nextRight = rightRef.value;
    let nextThreeDot = threeDotActive.value;

    const presetPair = parseRefPair(props.rightPath || '');
    if (presetPair && repoChanged) {
      nextLeft = presetPair.left;
      nextRight = presetPair.right;
      nextThreeDot = presetPair.threeDot || defaultThreeDotForPair(info, nextLeft, nextRight);
    } else if (repoChanged) {
      const [dLeft, dRight] = pickDefaultRefs(info);
      nextLeft = dLeft;
      nextRight = dRight;
      nextThreeDot = defaultThreeDotForPair(info, dLeft, dRight);
    }
    leftRef.value = nextLeft;
    rightRef.value = nextRight;
    threeDotActive.value = nextThreeDot;

    void refreshGitStatusEntries(info.repoRoot);
    void refreshSubmodules(info.repoRoot);

    const stashesCount = info.stashes?.length ?? 0;
    const conflictsCount = info.conflictFiles?.length ?? 0;
    emit(
      'status',
      t('msg.git.repoBanner', {
        repo: basename(info.repoRoot),
        branch: info.currentBranch,
        sha: info.headShortSha || 'init',
        branches: info.localBranches.length,
        tags: info.tags.length,
        stashesPart: stashesCount ? t('msg.git.repoBannerStashes', { count: stashesCount }) : '',
        conflictsPart: conflictsCount ? t('msg.git.repoBannerConflicts', { count: conflictsCount }) : '',
      }),
    );
    if (autoCompare) {
      await runCompare({ skipDirtyCheck: true });
    }
  } catch (err) {
    emit('notify', String(err), 'error');
    emit('status', tr('加载 Git 仓库失败', 'Failed to load Git repository'));
  } finally {
    loadingRepo.value = false;
  }
}

async function browseRepo() {
  const picked = await pickFolder(tr('选择 Git 仓库文件夹', 'Select Git Repository Folder'));
  if (!picked) return;
  repoInput.value = picked;
  await loadRepo(true);
}

async function applyCompareResult(res: GitCompareResultV2, keepActivePath = true) {
  result.value = res;
  historySnapshot.value = null;
  collapsedDirs.value = new Set();

  if (res.commits.length > 0 && !activeCommit.value) {
    commitScope.value = 'range';
  } else {
    commitScope.value = 'repo';
  }

  const pairSpec =
    res.mergeBase && res.requestedLeftRef
      ? `${res.requestedLeftRef}...${res.rightRef}`
      : `${res.leftRef}..${res.rightRef}`;
  emit('update-paths', res.repoRoot, pairSpec);

  const s = res.stats;
  const compareHeader =
    res.mergeBase && res.requestedLeftRef
      ? `${formatRefBadge(res.requestedLeftRef)}...${formatRefBadge(res.rightRef)} (base ${res.mergeBase.slice(0, 7)})`
      : `${formatRefBadge(res.leftRef)} ⇄ ${formatRefBadge(res.rightRef)}`;
  emit(
    'status',
    t('msg.git.compareDone', {
      header: compareHeader,
      files: s.totalFiles,
      additions: s.totalAdditions,
      deletions: s.totalDeletions,
    }),
  );

  // Preserve or pick first visible file
  let nextTarget: GitChangedFile | null = null;
  if (keepActivePath && activeFile.value) {
    nextTarget = res.files.find((f) => f.path === activeFile.value?.path) ?? null;
  }
  await nextTick();
  if (!nextTarget) {
    nextTarget = orderedVisibleFiles.value[0] ?? res.files[0] ?? null;
  }
  if (nextTarget) {
    await selectFile(nextTarget, { skipDirtyCheck: true });
  } else {
    clearActiveDiff();
  }
}

interface RunCompareOptions {
  left?: string;
  right?: string;
  threeDot?: boolean;
  skipDirtyCheck?: boolean;
  keepActivePath?: boolean;
}

async function runCompare(opts?: RunCompareOptions): Promise<boolean> {
  const root = (repoInfo.value?.repoRoot || repoInput.value).trim();
  const nextLeft = (opts?.left ?? leftRef.value).trim();
  const nextRight = (opts?.right ?? rightRef.value).trim();
  if (!root || !nextLeft || !nextRight) return false;
  if (!opts?.skipDirtyCheck && !(await confirmDiscardUnsaved())) return false;

  // Apply mutations ONLY after the user confirms discarding unsaved edits
  leftRef.value = nextLeft;
  rightRef.value = nextRight;
  const resolvedThreeDot =
    typeof opts?.threeDot === 'boolean' ? opts.threeDot : threeDotActive.value;
  const effectiveThreeDot =
    resolvedThreeDot &&
    nextLeft !== nextRight &&
    !isVirtualRefName(nextLeft) &&
    nextRight !== GIT_EMPTY_TREE_SHA;
  threeDotActive.value = effectiveThreeDot;

  const seq = ++compareSeq;
  activeCommit.value = null;
  loadingDiff.value = true;
  emit(
    'status',
    t('msg.git.comparingRefs', {
      left: nextLeft,
      op: effectiveThreeDot ? '...' : '⇄',
      right: nextRight,
    }),
  );
  try {
    const res: GitCompareResultV2 = effectiveThreeDot
      ? await compareGitRefsMergeBaseLocal(root, nextLeft, nextRight)
      : await compareGitRefs(root, nextLeft, nextRight);
    if (seq !== compareSeq) return false;
    void refreshGitStatusEntries(res.repoRoot);
    await applyCompareResult(res, opts?.keepActivePath ?? true);
    return true;
  } catch (err) {
    if (seq === compareSeq) {
      emit('notify', String(err), 'error');
    }
    return false;
  } finally {
    if (seq === compareSeq) {
      loadingDiff.value = false;
    }
  }
}

async function inspectSingleCommit(commit: GitCommitInfo) {
  const root = (repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!root) return;
  if (!(await confirmDiscardUnsaved())) return;

  const seq = ++compareSeq;
  loadingDiff.value = true;
  emit(
    'status',
    t('msg.git.loadingCommit', { sha: commit.shortHash }),
  );
  try {
    let res: GitCompareResult;
    if (isHarmonyLocalRepo(root)) {
      try {
        res = await compareGitRefs(root, `${commit.hash}^`, commit.hash);
      } catch {
        res = await compareGitRefs(root, GIT_EMPTY_TREE_SHA, commit.hash);
      }
    } else {
      res = await compareGitCommit(root, commit.hash);
    }
    if (seq !== compareSeq) return;
    activeCommit.value = commit;
    threeDotActive.value = false;
    leftRef.value = res.leftRef;
    rightRef.value = res.rightRef;
    sidebarTab.value = 'files';
    await applyCompareResult(res, false);
  } catch (err) {
    if (seq === compareSeq) {
      emit('notify', String(err), 'error');
    }
  } finally {
    if (seq === compareSeq) {
      loadingDiff.value = false;
    }
  }
}

function exitCommitInspection() {
  if (!repoInfo.value) return;
  const [dLeft, dRight] = pickDefaultRefs(repoInfo.value);
  const useThreeDot = defaultThreeDotForPair(repoInfo.value, dLeft, dRight);
  void runCompare({ left: dLeft, right: dRight, threeDot: useThreeDot });
}

function swapRefs() {
  const nextLeft = rightRef.value;
  const nextRight = leftRef.value;
  if (!repoInfo.value) {
    leftRef.value = nextLeft;
    rightRef.value = nextRight;
    return;
  }
  const useThreeDot =
    threeDotActive.value && !isVirtualRefName(nextLeft) && nextRight !== GIT_EMPTY_TREE_SHA
      ? true
      : defaultThreeDotForPair(repoInfo.value, nextLeft, nextRight);
  void runCompare({ left: nextLeft, right: nextRight, threeDot: useThreeDot });
}

function toggleThreeDot() {
  if (!canUseThreeDot.value) return;
  const next = !threeDotActive.value;
  if (bothRefsAreBranches.value) {
    threeDotPref.value = next;
    emitDefaultOptions();
  }
  void runCompare({ threeDot: next });
}

async function copyMergeBaseSha() {
  const mb = result.value?.mergeBase;
  if (!mb) return;
  try {
    await writeClipboardText(mb);
    emit(
      'notify',
      t('msg.git.copiedMergeBase', { sha: mb.slice(0, 12) }),
      'info',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function applyPreset(l: string, r: string) {
  if (!repoInfo.value) {
    leftRef.value = l;
    rightRef.value = r;
    threeDotActive.value = false;
    return;
  }
  void runCompare({ left: l, right: r, threeDot: false });
}

async function onSelectLeftDropdown(ev: Event) {
  const sel = ev.target as HTMLSelectElement;
  const val = sel.value;
  if (!val) return;
  const useThreeDot = defaultThreeDotForPair(repoInfo.value, val, rightRef.value);
  const ok = await runCompare({ left: val, right: rightRef.value, threeDot: useThreeDot });
  if (!ok) {
    sel.value = knownRefsSet.value.has(leftRef.value) ? leftRef.value : '';
  }
}

async function onSelectRightDropdown(ev: Event) {
  const sel = ev.target as HTMLSelectElement;
  const val = sel.value;
  if (!val) return;
  const useThreeDot = defaultThreeDotForPair(repoInfo.value, leftRef.value, val);
  const ok = await runCompare({ left: leftRef.value, right: val, threeDot: useThreeDot });
  if (!ok) {
    sel.value = knownRefsSet.value.has(rightRef.value) ? rightRef.value : '';
  }
}

// Filtering & Tree Construction (via useGitDiffHelpers)
const conflictFilesInResultCount = computed<number>(() =>
  result.value ? countGitConflictsInFiles(result.value.files, conflictSet.value) : 0,
);

const filteredFiles = computed<GitChangedFile[]>(() =>
  result.value
    ? filterGitChangedFiles(
        result.value.files,
        statusFilter.value,
        debouncedSearchQuery.value,
        conflictSet.value,
      )
    : [],
);

const directoryTree = computed<TreeNode[]>(() =>
  buildGitDirectoryTree(filteredFiles.value, {
    compactFolders: compactFolders.value,
    conflictSet: conflictSet.value,
    collator: gitCollator,
  }),
);

const visibleTreeRows = computed<FlatTreeRow[]>(() =>
  flattenGitDirectoryTree(directoryTree.value, collapsedDirs.value),
);

const flatSortedFiles = computed<GitChangedFile[]>(() => {
  return [...filteredFiles.value].sort((a, b) => gitCollator.compare(a.path, b.path));
});

const SIDEBAR_VIRTUAL_THRESHOLD = 250;
const SIDEBAR_OVERSCAN = 24;
const TREE_ROW_H = 25;
const FLAT_ROW_H = 38;

const useTreeVirtual = computed(
  () => fileViewMode.value === 'tree' && visibleTreeRows.value.length > SIDEBAR_VIRTUAL_THRESHOLD,
);
const treeWindow = computed(() => {
  const rows = visibleTreeRows.value;
  if (!useTreeVirtual.value) return { rows, topPad: 0, bottomPad: 0 };
  const start = Math.max(0, Math.floor(sidebarScrollTop.value / TREE_ROW_H) - SIDEBAR_OVERSCAN);
  const count = Math.ceil(sidebarViewportH.value / TREE_ROW_H) + SIDEBAR_OVERSCAN * 2;
  const end = Math.min(rows.length, start + count);
  return {
    rows: rows.slice(start, end),
    topPad: start * TREE_ROW_H,
    bottomPad: Math.max(0, (rows.length - end) * TREE_ROW_H),
  };
});

const useFlatVirtual = computed(
  () => fileViewMode.value === 'flat' && flatSortedFiles.value.length > SIDEBAR_VIRTUAL_THRESHOLD,
);
const flatWindow = computed(() => {
  const files = flatSortedFiles.value;
  if (!useFlatVirtual.value) return { files, topPad: 0, bottomPad: 0 };
  const start = Math.max(0, Math.floor(sidebarScrollTop.value / FLAT_ROW_H) - SIDEBAR_OVERSCAN);
  const count = Math.ceil(sidebarViewportH.value / FLAT_ROW_H) + SIDEBAR_OVERSCAN * 2;
  const end = Math.min(files.length, start + count);
  return {
    files: files.slice(start, end),
    topPad: start * FLAT_ROW_H,
    bottomPad: Math.max(0, (files.length - end) * FLAT_ROW_H),
  };
});

function onSidebarScroll() {
  const el = sidebarScrollRef.value;
  if (!el) return;
  sidebarScrollTop.value = el.scrollTop;
  if (el.clientHeight > 0) sidebarViewportH.value = el.clientHeight;
}

watch(sidebarScrollRef, (el) => {
  sidebarResizeObserver?.disconnect();
  sidebarResizeObserver = null;
  if (!el) return;
  sidebarViewportH.value = el.clientHeight || 560;
  sidebarScrollTop.value = el.scrollTop;
  if (typeof ResizeObserver !== 'undefined') {
    sidebarResizeObserver = new ResizeObserver(() => {
      if (sidebarScrollRef.value && sidebarScrollRef.value.clientHeight > 0) {
        sidebarViewportH.value = sidebarScrollRef.value.clientHeight;
      }
    });
    sidebarResizeObserver.observe(el);
  }
});

watch([fileViewMode, filteredFiles], () => {
  const el = sidebarScrollRef.value;
  if (!el) return;
  const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
  if (sidebarScrollTop.value > maxScroll) {
    sidebarScrollTop.value = 0;
    el.scrollTop = 0;
  }
});

const orderedVisibleFiles = computed<GitChangedFile[]>(() => {
  if (fileViewMode.value === 'flat') {
    return flatSortedFiles.value;
  }
  return collectOrderedTreeFiles(directoryTree.value);
});

const activeFileIndex = computed<number>(() => {
  if (!activeFile.value) return -1;
  return orderedVisibleFiles.value.findIndex((f) => f.path === activeFile.value?.path);
});

function toggleDirCollapse(dirKey: string) {
  const next = new Set(collapsedDirs.value);
  if (next.has(dirKey)) next.delete(dirKey);
  else next.add(dirKey);
  collapsedDirs.value = next;
}

function expandAllDirs() {
  collapsedDirs.value = new Set();
}

function collapseAllDirs() {
  collapsedDirs.value = collectAllTreeDirKeys(directoryTree.value);
}

function expandAncestorsForFile(filePath: string) {
  if (collapsedDirs.value.size === 0) return;
  const ancestors = findAncestorDirKeys(directoryTree.value, filePath);
  if (ancestors.length === 0) return;
  const next = new Set(collapsedDirs.value);
  let changed = false;
  for (const anc of ancestors) {
    if (next.delete(anc)) changed = true;
  }
  if (changed) collapsedDirs.value = next;
}

function scrollActiveFileIntoView(filePath: string) {
  void nextTick(() => {
    const container = sidebarScrollRef.value;
    if (!container) return;
    if (useTreeVirtual.value) {
      const idx = visibleTreeRows.value.findIndex((r) => r.kind === 'file' && r.key === filePath);
      if (idx >= 0) {
        const top = idx * TREE_ROW_H;
        const viewTop = container.scrollTop;
        const viewBot = viewTop + container.clientHeight;
        if (top < viewTop || top + TREE_ROW_H > viewBot) {
          container.scrollTop = Math.max(0, top - Math.floor(container.clientHeight / 3));
          sidebarScrollTop.value = container.scrollTop;
        }
      }
      return;
    }
    if (useFlatVirtual.value) {
      const idx = flatSortedFiles.value.findIndex((f) => f.path === filePath);
      if (idx >= 0) {
        const top = idx * FLAT_ROW_H;
        const viewTop = container.scrollTop;
        const viewBot = viewTop + container.clientHeight;
        if (top < viewTop || top + FLAT_ROW_H > viewBot) {
          container.scrollTop = Math.max(0, top - Math.floor(container.clientHeight / 3));
          sidebarScrollTop.value = container.scrollTop;
        }
      }
      return;
    }
    const rows = container.querySelectorAll<HTMLElement>('[data-git-file]');
    for (const el of rows) {
      if (el.dataset.gitFile === filePath) {
        el.scrollIntoView({ block: 'nearest' });
        break;
      }
    }
  });
}

// Commits Sidebar List & Backend Commit Search
const sidebarCommitsSource = computed<GitCommitInfo[]>(() => {
  if (commitScope.value === 'range' && result.value && result.value.commits.length > 0) {
    return result.value.commits;
  }
  return repoInfo.value?.commits ?? [];
});

async function executeCommitSearch(rawQuery: string) {
  const root = (repoInfo.value?.repoRoot || result.value?.repoRoot || repoInput.value).trim();
  const q = rawQuery.trim();
  if (!root || !q) {
    commitSearchSeq++;
    commitSearchLoading.value = false;
    commitSearchResults.value = null;
    commitSearchFromBackend.value = false;
    commitSearchError.value = null;
    return;
  }
  const seq = ++commitSearchSeq;
  commitSearchLoading.value = true;
  commitSearchError.value = null;
  try {
    const res = await searchGitCommitsLocal(root, q, searchAllBranches.value, 80);
    if (seq !== commitSearchSeq) return;
    commitSearchResults.value = res.commits;
    commitSearchFromBackend.value = res.fromBackend;
  } catch (err) {
    if (seq !== commitSearchSeq) return;
    commitSearchError.value = String(err);
    commitSearchResults.value = null;
    commitSearchFromBackend.value = false;
  } finally {
    if (seq === commitSearchSeq) {
      commitSearchLoading.value = false;
    }
  }
}

watch(
  () => [commitSearchQuery.value, commitScope.value] as const,
  ([q, scope]) => {
    if (commitSearchTimer !== null) {
      clearTimeout(commitSearchTimer);
      commitSearchTimer = null;
    }
    const trimmed = q.trim();
    if (!trimmed || scope !== 'repo') {
      commitSearchSeq++;
      commitSearchLoading.value = false;
      commitSearchResults.value = null;
      commitSearchFromBackend.value = false;
      commitSearchError.value = null;
      return;
    }
    commitSearchTimer = setTimeout(() => {
      commitSearchTimer = null;
      void executeCommitSearch(trimmed);
    }, 260);
  },
);

function submitCommitSearchNow() {
  if (commitSearchTimer !== null) {
    clearTimeout(commitSearchTimer);
    commitSearchTimer = null;
  }
  if (commitScope.value !== 'repo') {
    commitScope.value = 'repo';
  }
  void executeCommitSearch(commitSearchQuery.value);
}

function searchInFullRepoHistory() {
  commitScope.value = 'repo';
  if (commitSearchQuery.value.trim()) {
    submitCommitSearchNow();
  }
}

const filteredCommits = computed<GitCommitInfo[]>(() => {
  const q = commitSearchQuery.value.trim();
  if (!q) return sidebarCommitsSource.value;
  if (commitScope.value === 'repo' && commitSearchResults.value !== null) {
    return commitSearchResults.value;
  }
  return filterGitCommits(sidebarCommitsSource.value, q);
});

// Active Diff Loading & Working-Tree Editing
function clearActiveDiff() {
  activeFile.value = null;
  activeLeftDoc.value = null;
  activeRightDoc.value = null;
  activeLeftText.value = '';
  editableRightText.value = '';
  savedRightText.value = '';
  rightDirty.value = false;
  diffPaneError.value = null;
  diffPaneLoading.value = false;
  blameLines.value = [];
  fileHistory.value = [];
  historySnapshot.value = null;
  activeFileHunks.value = [];
}

const isActiveFileBinary = computed<boolean>(() => {
  if (!activeFile.value) return false;
  if (isDocumentPath(activeFile.value.path)) {
    return Boolean(activeLeftDoc.value?.isBinary || activeRightDoc.value?.isBinary);
  }
  return Boolean(
    activeFile.value.isBinary || activeLeftDoc.value?.isBinary || activeRightDoc.value?.isBinary,
  );
});

const isActiveDocExtracted = computed<boolean>(() =>
  Boolean(activeLeftDoc.value?.sourceFormat || activeRightDoc.value?.sourceFormat),
);

const isActiveFileImage = computed<boolean>(() => {
  return activeFile.value ? isImagePath(activeFile.value.path) : false;
});

const activeLanguage = computed<string>(() => {
  if (!activeFile.value) return 'plaintext';
  return activeRightDoc.value?.language || activeLeftDoc.value?.language || detectLanguage(activeFile.value.path);
});

const activeLeftLabel = computed<string>(() => {
  if (!activeFile.value || !result.value) return '';
  if (historySnapshot.value) {
    return `${historySnapshot.value.shortHash}^ · ${activeFile.value.path}`;
  }
  const rel = activeFile.value.oldPath || activeFile.value.path;
  if (result.value.mergeBase) {
    const shortMb = result.value.mergeBase.slice(0, 7);
    return `${gt('gitMergeBaseBadge')} (${shortMb}) · ${rel}`;
  }
  return `${formatRefBadge(result.value.leftRef)} · ${rel}`;
});

const activeRightLabel = computed<string>(() => {
  if (!activeFile.value || !result.value) return '';
  if (historySnapshot.value) {
    return `${historySnapshot.value.shortHash} · ${activeFile.value.path}`;
  }
  return `${formatRefBadge(result.value.rightRef)} · ${activeFile.value.path}`;
});

const isRightEditable = computed<boolean>(() => {
  return Boolean(
    result.value &&
      activeFile.value &&
      !historySnapshot.value &&
      result.value.rightRef === REF_WORKING_TREE &&
      !isActiveFileBinary.value &&
      !activeRightDoc.value?.readOnly &&
      !activeRightDoc.value?.sourceFormat &&
      !isDocumentPath(activeFile.value.path),
  );
});

async function loadBlobsForActiveFile(
  file: GitChangedFile,
  lRef: string,
  rRef: string,
  leftRel: string,
  rightRel: string,
) {
  if (!result.value) return;
  const seq = ++fileLoadSeq;
  diffPaneLoading.value = true;
  diffPaneError.value = null;
  const root = result.value.repoRoot;

  try {
    if (file.isBinary && !isDocumentPath(file.path)) {
      if (seq !== fileLoadSeq) return;
      activeLeftDoc.value = null;
      activeRightDoc.value = null;
      activeLeftText.value = '';
      editableRightText.value = '';
      savedRightText.value = '';
      rightDirty.value = false;
      blameLines.value = [];
      return;
    }

    const readSafe = async (gitRef: string, rel: string): Promise<TextFileDocument> => {
      try {
        return await readGitFileContent(root, gitRef, rel);
      } catch (err) {
        // Gracefully handle parent of root commit (`<root>^`) as empty file
        if (gitRef.endsWith('^')) {
          return {
            path: rel,
            fileName: basename(rel),
            content: '',
            encoding: 'UTF-8',
            hasBom: false,
            lineEnding: 'LF',
            byteSize: 0,
            lineCount: 0,
            language: detectLanguage(rel),
            isBinary: false,
            readOnly: true,
          };
        }
        throw err;
      }
    };

    const [lDoc, rDoc] = await Promise.all([readSafe(lRef, leftRel), readSafe(rRef, rightRel)]);
    if (seq !== fileLoadSeq) return;

    activeLeftDoc.value = lDoc;
    activeRightDoc.value = rDoc;
    activeLeftText.value = lDoc.content;
    editableRightText.value = rDoc.content;
    savedRightText.value = rDoc.content;
    rightDirty.value = false;
    void refreshActiveFileHunks();
  } catch (err) {
    if (seq !== fileLoadSeq) return;
    diffPaneError.value = String(err);
  } finally {
    if (seq === fileLoadSeq) {
      diffPaneLoading.value = false;
    }
  }
}

async function selectFile(
  file: GitChangedFile,
  opts?: { skipDirtyCheck?: boolean },
) {
  if (!result.value) return;
  ctxMenu.value = null;
  if (!opts?.skipDirtyCheck && activeFile.value?.path !== file.path && !(await confirmDiscardUnsaved())) {
    return;
  }

  activeFile.value = file;
  historySnapshot.value = null;
  expandAncestorsForFile(file.path);
  scrollActiveFileIntoView(file.path);

  const leftRel = file.oldPath || file.path;
  const rightRel = file.path;
  await loadBlobsForActiveFile(file, result.value.leftRef, result.value.rightRef, leftRel, rightRel);

  if (showBlame.value) {
    void loadBlameForActiveFile();
  }
  if (showFileHistory.value) {
    void loadFileHistory(file.path);
  }
}

function navigateFile(step: 1 | -1) {
  const list = orderedVisibleFiles.value;
  if (list.length === 0) return;
  const curIdx = activeFileIndex.value;
  const nextIdx =
    curIdx < 0
      ? 0
      : (curIdx + step + list.length) % list.length;
  void selectFile(list[nextIdx]);
}

function handleRightTextChange(newText: string) {
  editableRightText.value = newText;
  rightDirty.value = newText !== savedRightText.value;
}

async function handleSaveRightWorkingTree() {
  if (!result.value || !activeFile.value || !isRightEditable.value) return;
  const targetFile = activeFile.value;
  const savedPath = targetFile.path;
  const fullPath = joinRepoPath(result.value.repoRoot, savedPath);
  const enc = activeRightDoc.value?.encoding || 'UTF-8';
  const eol = activeRightDoc.value?.lineEnding || 'LF';
  const bom = activeRightDoc.value?.hasBom ?? false;
  const root = result.value.repoRoot;
  const lRef = result.value.requestedLeftRef || result.value.leftRef;
  const rRef = result.value.rightRef;
  const wasThreeDot = Boolean(result.value.mergeBase);
  const seqBeforeSave = fileLoadSeq;
  const cmpSeqBeforeSave = compareSeq;

  try {
    await saveTextFile(fullPath, editableRightText.value, enc, eol, bom);
    if (seqBeforeSave === fileLoadSeq && activeFile.value?.path === savedPath) {
      savedRightText.value = editableRightText.value;
      rightDirty.value = false;
      void refreshActiveFileHunks();
    }
    emit(
      'notify',
      t('msg.git.savedWorkingFile', { path: savedPath }),
      'success',
    );

    // Refresh repo stats and file diff counts softly without clobbering activeFile if user switched
    try {
      const [freshInfo, freshCompare, freshStatus] = await Promise.all([
        inspectGitRepo(root),
        wasThreeDot
          ? compareGitRefsMergeBaseLocal(root, lRef, rRef)
          : compareGitRefs(root, lRef, rRef),
        getGitStatusEntriesLocal(root),
      ]);
      if (cmpSeqBeforeSave !== compareSeq) return;
      repoInfo.value = freshInfo;
      result.value = freshCompare;
      gitStatusEntries.value = freshStatus;
      if (seqBeforeSave === fileLoadSeq && activeFile.value?.path === savedPath) {
        const updatedEntry = freshCompare.files.find((f) => f.path === savedPath);
        if (updatedEntry) {
          activeFile.value = updatedEntry;
        }
        if (showBlame.value) {
          void loadBlameForActiveFile();
        }
      }
      const s = freshCompare.stats;
      emit(
        'status',
        t('msg.git.savedWorkingStatus', {
          path: savedPath,
          files: s.totalFiles,
          additions: s.totalAdditions,
          deletions: s.totalDeletions,
        }),
      );
    } catch {
      // Non-fatal stats refresh error; file save itself succeeded
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// Git Blame Annotations
async function loadBlameForActiveFile() {
  if (!result.value || !activeFile.value || isActiveFileBinary.value) {
    blameLines.value = [];
    return;
  }
  const seq = ++blameLoadSeq;
  blameLoading.value = true;
  const refToBlame = historySnapshot.value ? historySnapshot.value.hash : result.value.rightRef;
  try {
    const lines = await getGitFileBlame(result.value.repoRoot, refToBlame, activeFile.value.path);
    if (seq !== blameLoadSeq) return;
    blameLines.value = lines;
  } catch (err) {
    if (seq !== blameLoadSeq) return;
    blameLines.value = [];
    emit(
      'notify',
      t('msg.git.blameFailed', { error: String(err) }),
      'error',
    );
  } finally {
    if (seq === blameLoadSeq) {
      blameLoading.value = false;
    }
  }
}

function toggleBlame() {
  showBlame.value = !showBlame.value;
  emitDefaultOptions();
  if (showBlame.value) {
    void loadBlameForActiveFile();
  } else {
    blameLines.value = [];
  }
}

// Per-File Commit History Drawer
async function loadFileHistory(relPath: string) {
  if (!result.value) return;
  const seq = ++historyLoadSeq;
  fileHistoryLoading.value = true;
  fileHistoryError.value = null;
  try {
    const list = await getGitFileHistory(result.value.repoRoot, relPath, 60);
    if (seq !== historyLoadSeq) return;
    fileHistory.value = list;
  } catch (err) {
    if (seq !== historyLoadSeq) return;
    fileHistory.value = [];
    fileHistoryError.value = String(err);
  } finally {
    if (seq === historyLoadSeq) {
      fileHistoryLoading.value = false;
    }
  }
}

function toggleFileHistory() {
  showFileHistory.value = !showFileHistory.value;
  if (showFileHistory.value && activeFile.value) {
    void loadFileHistory(activeFile.value.path);
  }
}

async function openFileHistoryFor(file: GitChangedFile) {
  ctxMenu.value = null;
  showFileHistory.value = true;
  if (activeFile.value?.path === file.path) {
    void loadFileHistory(file.path);
  } else {
    await selectFile(file);
  }
}

async function previewFileAtHistoryCommit(commit: GitCommitInfo) {
  if (!activeFile.value || !result.value) return;
  if (!(await confirmDiscardUnsaved())) return;
  historySnapshot.value = commit;
  await loadBlobsForActiveFile(
    activeFile.value,
    `${commit.hash}^`,
    commit.hash,
    activeFile.value.path,
    activeFile.value.path,
  );
  if (showBlame.value) {
    void loadBlameForActiveFile();
  }
}

async function clearHistorySnapshot() {
  if (!activeFile.value || !result.value) return;
  historySnapshot.value = null;
  const leftRel = activeFile.value.oldPath || activeFile.value.path;
  await loadBlobsForActiveFile(
    activeFile.value,
    result.value.leftRef,
    result.value.rightRef,
    leftRel,
    activeFile.value.path,
  );
  if (showBlame.value) {
    void loadBlameForActiveFile();
  }
}

// ---------- "Open File at Any Revision" (Read-Only Revision Viewer Modal) ----------

async function openFileAtRevision(commit: GitCommitInfo, relPathOverride?: string) {
  const root = (result.value?.repoRoot || repoInfo.value?.repoRoot || repoInput.value).trim();
  const relPath = relPathOverride || activeFile.value?.path;
  if (!root || !relPath) return;

  const seq = ++revisionViewerSeq;
  revisionSearch.value = '';
  revisionViewer.value = {
    commit,
    relPath,
    resolvedPath: relPath,
    loading: true,
    error: null,
    doc: null,
  };

  try {
    let doc = await readGitFileContent(root, commit.hash, relPath);
    let resolvedPath = relPath;
    // If file was renamed in this diff and absent at new path in an older commit, try oldPath
    if (
      doc.byteSize === 0 &&
      doc.content === '' &&
      activeFile.value?.path === relPath &&
      activeFile.value.oldPath
    ) {
      const altDoc = await readGitFileContent(root, commit.hash, activeFile.value.oldPath);
      if (altDoc.byteSize > 0 || altDoc.content !== '') {
        doc = altDoc;
        resolvedPath = activeFile.value.oldPath;
      }
    }
    if (seq !== revisionViewerSeq || !revisionViewer.value) return;
    revisionViewer.value = {
      ...revisionViewer.value,
      resolvedPath,
      loading: false,
      doc,
    };
  } catch (err) {
    if (seq !== revisionViewerSeq || !revisionViewer.value) return;
    revisionViewer.value = {
      ...revisionViewer.value,
      loading: false,
      error: String(err),
    };
  }
}

function closeRevisionViewer() {
  revisionViewerSeq++;
  revisionViewer.value = null;
}

const revisionRawLines = computed<string[]>(() => {
  const doc = revisionViewer.value?.doc;
  if (!doc || doc.isBinary || !doc.content) return [];
  return doc.content.split('\n');
});

const revisionHighlighted = computed(() =>
  highlightRevisionLines(revisionRawLines.value, debouncedRevisionSearch.value),
);

const revisionLines = computed(() => revisionHighlighted.value.lines);

const REV_VIRTUAL_THRESHOLD = 300;
const REV_LINE_H = 19;
const REV_OVERSCAN = 30;

const useRevisionVirtual = computed(
  () => !revisionWrap.value && revisionLines.value.length > REV_VIRTUAL_THRESHOLD,
);

const revisionWindow = computed(() => {
  const rows = revisionLines.value;
  if (!useRevisionVirtual.value) return { rows, topPad: 0, bottomPad: 0 };
  const start = Math.max(0, Math.floor(revScrollTop.value / REV_LINE_H) - REV_OVERSCAN);
  const count = Math.ceil(revViewportH.value / REV_LINE_H) + REV_OVERSCAN * 2;
  const end = Math.min(rows.length, start + count);
  return {
    rows: rows.slice(start, end),
    topPad: start * REV_LINE_H,
    bottomPad: Math.max(0, (rows.length - end) * REV_LINE_H),
  };
});

function onRevBodyScroll() {
  const el = revBodyRef.value;
  if (!el) return;
  revScrollTop.value = el.scrollTop;
  if (el.clientHeight > 0) revViewportH.value = el.clientHeight;
}

watch(revBodyRef, (el) => {
  revResizeObserver?.disconnect();
  revResizeObserver = null;
  if (!el) return;
  revViewportH.value = el.clientHeight || 520;
  revScrollTop.value = el.scrollTop;
  if (typeof ResizeObserver !== 'undefined') {
    revResizeObserver = new ResizeObserver(() => {
      if (revBodyRef.value && revBodyRef.value.clientHeight > 0) {
        revViewportH.value = revBodyRef.value.clientHeight;
      }
    });
    revResizeObserver.observe(el);
  }
});

watch(revisionViewer, () => {
  revScrollTop.value = 0;
  if (revBodyRef.value) revBodyRef.value.scrollTop = 0;
});

const revisionMatchCount = computed<number>(() => revisionHighlighted.value.matchCount);

async function copyRevisionContent() {
  const text = revisionViewer.value?.doc?.content;
  if (text == null) return;
  try {
    await writeClipboardText(text);
    emit(
      'notify',
      tr('已复制该历史版本全文到剪贴板', 'Copied revision content to clipboard'),
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function compareRevisionWithWorkingTree() {
  const rv = revisionViewer.value;
  const root = (result.value?.repoRoot || repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!rv || !root) return;
  const lPath = `git::${root}::${rv.commit.hash}::${rv.resolvedPath}`;
  const rPath = joinRepoPath(root, rv.relPath);
  const title = `${basename(rv.relPath)} (${rv.commit.shortHash} ⇄ ${formatRefBadge(REF_WORKING_TREE)})`;
  const kind = isDocumentPath(rv.relPath)
    ? 'textCompare'
    : rv.doc?.isBinary
      ? isImagePath(rv.relPath)
        ? 'pictureCompare'
        : 'hexCompare'
      : 'textCompare';
  emit('open-tab', kind, lPath, rPath, title);
  closeRevisionViewer();
}

async function restoreRevisionToWorkingTree() {
  const rv = revisionViewer.value;
  const root = (result.value?.repoRoot || repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!rv || !root) return;
  const ok = await appConfirm(
    t('msg.git.restoreCommitConfirm', { path: rv.resolvedPath, sha: rv.commit.shortHash }),
    { title: tr('恢复工作区文件', 'Restore Working-Tree File'), danger: true },
  );
  if (!ok) return;
  try {
    await checkoutGitFile(root, rv.commit.hash, rv.resolvedPath);
    emit(
      'notify',
      t('msg.git.restoredFromCommit', { sha: rv.commit.shortHash, path: rv.resolvedPath }),
      'success',
    );
    const touchedActive = activeFile.value?.path === rv.resolvedPath;
    if (touchedActive) {
      rightDirty.value = false;
    }
    closeRevisionViewer();
    await softRefreshAfterFileMutation(touchedActive);
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------- Single-File Stage / Unstage with Confirmation Dialog ----------

function getFileStatusEntry(file: GitChangedFile): GitStatusEntry | undefined {
  return gitStatusMap.value.get(file.path);
}

function canStageFile(file: GitChangedFile): boolean {
  if (!result.value || activeCommit.value) return false;
  if (isFileConflicted(file)) return false;
  const entry = getFileStatusEntry(file);
  if (entry) {
    return (entry.hasUnstaged || entry.isUntracked) && !entry.isConflicted;
  }
  // Fallback when comparing against working tree and status map has no entry yet
  return result.value.rightRef === REF_WORKING_TREE || result.value.leftRef === REF_WORKING_TREE;
}

function canUnstageFile(file: GitChangedFile): boolean {
  if (!result.value || activeCommit.value) return false;
  if (isFileConflicted(file)) return false;
  const entry = getFileStatusEntry(file);
  if (entry) {
    return entry.isStaged && !entry.isConflicted;
  }
  return result.value.rightRef === REF_INDEX || result.value.leftRef === REF_INDEX;
}

const isComparingWorkingOrIndex = computed<boolean>(() => {
  if (!result.value || activeCommit.value) return false;
  return (
    result.value.leftRef === REF_WORKING_TREE ||
    result.value.rightRef === REF_WORKING_TREE ||
    result.value.leftRef === REF_INDEX ||
    result.value.rightRef === REF_INDEX
  );
});

const canStageActiveHunk = computed<boolean>(() => {
  if (!activeFile.value || !result.value || activeCommit.value || isFileConflicted(activeFile.value)) {
    return false;
  }
  return (
    result.value.rightRef === REF_WORKING_TREE ||
    result.value.leftRef === REF_WORKING_TREE ||
    canStageFile(activeFile.value)
  );
});

const canUnstageActiveHunk = computed<boolean>(() => {
  if (!activeFile.value || !result.value || activeCommit.value || isFileConflicted(activeFile.value)) {
    return false;
  }
  return (
    result.value.rightRef === REF_INDEX ||
    result.value.leftRef === REF_INDEX ||
    canUnstageFile(activeFile.value)
  );
});

const hasUnsafeRelPath = hasUnsafeGitRelPath;

function requestStageAction(file: GitChangedFile, action: 'stage' | 'unstage') {
  ctxMenu.value = null;
  if (hasUnsafeRelPath(file.path)) {
    emit(
      'notify',
      t('msg.git.unsafePath', { path: file.path }),
      'error',
    );
    return;
  }
  stageConfirm.value = { action, file, busy: false };
}

function cancelStageAction() {
  if (stageConfirm.value?.busy) return;
  stageConfirm.value = null;
}

async function softRefreshAfterFileMutation(reloadActiveFile: boolean) {
  const root = (result.value?.repoRoot || repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!root) return;
  if (reloadActiveFile || !rightDirty.value) {
    const info = await inspectGitRepo(root);
    repoInfo.value = info;
    await refreshGitStatusEntries(info.repoRoot);
    void refreshSubmodules(info.repoRoot);
    await runCompare({ skipDirtyCheck: true, keepActivePath: true });
    return;
  }
  // Active file has unsaved edits and was NOT the mutated file: refresh repo/list without touching editor buffer
  const lRef = result.value?.requestedLeftRef || result.value?.leftRef || leftRef.value;
  const rRef = result.value?.rightRef || rightRef.value;
  const wasThreeDot = Boolean(result.value?.mergeBase);
  const cmpSeqBefore = compareSeq;
  const [freshInfo, freshCompare, freshStatus] = await Promise.all([
    inspectGitRepo(root),
    wasThreeDot
      ? compareGitRefsMergeBaseLocal(root, lRef, rRef)
      : compareGitRefs(root, lRef, rRef),
    getGitStatusEntriesLocal(root),
  ]);
  if (cmpSeqBefore !== compareSeq) return;
  repoInfo.value = freshInfo;
  result.value = freshCompare;
  gitStatusEntries.value = freshStatus;
}

async function confirmStageAction() {
  const pending = stageConfirm.value;
  const root = (result.value?.repoRoot || repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!pending || !root || pending.busy) return;

  pending.busy = true;
  const relPath = pending.file.path;
  try {
    const mode =
      pending.action === 'stage'
        ? await stageGitFileLocal(root, relPath)
        : await unstageGitFileLocal(root, relPath);

    stageConfirm.value = null;
    if (pending.action === 'stage') {
      emit(
        'notify',
        mode === 'backend'
          ? t('msg.git.stagedFile', { path: relPath })
          : t('msg.git.demoStagedFile', { path: relPath }),
        'success',
      );
    } else {
      emit(
        'notify',
        mode === 'backend'
          ? t('msg.git.unstagedFile', { path: relPath })
          : t('msg.git.demoUnstagedFile', { path: relPath }),
        'success',
      );
    }

    const activeUnmodified = !rightDirty.value || activeFile.value?.path !== relPath;
    await softRefreshAfterFileMutation(!rightDirty.value && activeUnmodified);
  } catch (err) {
    pending.busy = false;
    emit('notify', String(err), 'error');
  }
}

// Merge Conflicts Resolution
async function resolveConflictFile(relPath: string) {
  const root = (repoInfo.value?.repoRoot || result.value?.repoRoot || repoInput.value).trim();
  if (!root) return;
  resolvingConflictPath.value = relPath;
  try {
    const stages: GitConflictStages = await readGitConflictStages(root, relPath);
    emit('open-merge-conflict', {
      repoRoot: root,
      relPath: stages.relPath,
      workingPath: stages.workingPath,
      baseContent: stages.baseContent,
      oursContent: stages.oursContent,
      theirsContent: stages.theirsContent,
      title: `${tr('冲突合并', 'Conflict Merge')}: ${basename(relPath)}`,
    });
    emit(
      'notify',
      t('msg.git.openedConflictMerge', { path: relPath }),
      'info',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    resolvingConflictPath.value = null;
  }
}

async function markConflictResolvedAndStage(relPath: string) {
  ctxMenu.value = null;
  const root = (repoInfo.value?.repoRoot || result.value?.repoRoot || repoInput.value).trim();
  if (!root || stagingConflictPath.value) return;
  if (hasUnsafeRelPath(relPath)) {
    emit(
      'notify',
      t('msg.git.unsafePath', { path: relPath }),
      'error',
    );
    return;
  }
  if (rightDirty.value && activeFile.value?.path === relPath) {
    const okUnsaved = await appConfirm(gt('gitStageUnsavedWarn'), {
      title: t('gitMarkResolvedStage'),
      danger: true,
    });
    if (!okUnsaved) return;
  }

  stagingConflictPath.value = relPath;
  try {
    try {
      const wtDoc = await readGitFileContent(root, REF_WORKING_TREE, relPath);
      if (!wtDoc.isBinary && wtDoc.content.includes('<<<<<<<')) {
        const proceed = await appConfirm(
          t('gitConflictMarkersWarn').replace('{path}', relPath),
          {
            title: t('gitConflictMarkersTitle'),
            danger: true,
          },
        );
        if (!proceed) return;
      }
    } catch {
      // If working-tree text check cannot read the file (e.g. deleted/binary conflict), proceed to stage.
    }

    if (isTauriRuntime()) {
      const actionRes = await gitMarkConflictResolved(root, relPath);
      const toast = formatGitActionToast(
        actionRes,
        t('gitMarkedResolvedToast').replace('{path}', relPath),
      );
      emit('notify', toast, actionRes.ok ? 'success' : 'error');
    } else {
      const mode = await stageGitFileLocal(root, relPath);
      if (mode === 'demo' && repoInfo.value) {
        repoInfo.value = {
          ...repoInfo.value,
          conflictFiles: (repoInfo.value.conflictFiles ?? []).filter((p) => p !== relPath),
        };
      }
      const toast = t('gitMarkedResolvedToast').replace('{path}', relPath);
      emit('notify', mode === 'backend' ? toast : `[Demo] ${toast}`, 'success');
    }
    await softRefreshAfterFileMutation(!rightDirty.value || activeFile.value?.path !== relPath);
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    stagingConflictPath.value = null;
  }
}

async function handleCherryPick(commit: GitCommitInfo) {
  const root = (result.value?.repoRoot || repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!root || cherryPickBusyHash.value) return;
  if (!(await confirmDiscardUnsaved())) return;
  const ok = await appConfirm(
    tr('确定将以下提交拣选 (Cherry-Pick) 到当前分支？', 'Cherry-pick this commit onto the current branch?')
      + `\n${commit.shortHash} — ${commit.subject}`,
    {
      title: tr('拣选提交 (Cherry-Pick)', 'Cherry-Pick Commit'),
      confirmText: tr('拣选', 'Cherry-Pick'),
      cancelText: t('cancel'),
    },
  );
  if (!ok) return;
  cherryPickBusyHash.value = commit.hash;
  emit('status', tr('正在拣选提交：', 'Cherry-picking commit: ') + commit.shortHash);
  try {
    const actionRes = await gitCherryPick(root, commit.hash);
    const toast = formatGitActionToast(
      actionRes,
      tr('已完成提交拣选：', 'Cherry-picked commit: ') + commit.shortHash,
    );
    if (actionRes.hasConflicts) {
      emit(
        'notify',
        tr('拣选产生冲突，请解决冲突或中止合并：', 'Cherry-pick caused conflicts; resolve conflicts or abort: ')
          + toast,
        'error',
      );
    } else {
      emit('notify', toast, actionRes.ok ? 'success' : 'error');
    }
    rightDirty.value = false;
    await softRefreshAfterFileMutation(true);
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    cherryPickBusyHash.value = null;
  }
}

async function handleBranchBarRepoMutated(opts?: { clearDirty?: boolean }) {
  if (opts?.clearDirty) {
    rightDirty.value = false;
  }
  const root = (repoInfo.value?.repoRoot || result.value?.repoRoot || repoInput.value).trim();
  if (!root) return;
  try {
    const info = await inspectGitRepo(root);
    repoInfo.value = info;
    await refreshGitStatusEntries(info.repoRoot);
    void refreshSubmodules(info.repoRoot);
    await runCompare({ skipDirtyCheck: true, keepActivePath: true });
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function defaultStandaloneKind(file: GitChangedFile): 'textCompare' | 'hexCompare' | 'pictureCompare' {
  if (isDocumentPath(file.path)) return 'textCompare';
  if (file.isBinary) return isImagePath(file.path) ? 'pictureCompare' : 'hexCompare';
  return 'textCompare';
}

// External Tab Openers & File Operations
function buildSideComparePath(
  repoRoot: string,
  gitRef: string,
  relPath: string,
  missingOnSide: boolean,
): string {
  if (gitRef === REF_WORKING_TREE && !missingOnSide) {
    return joinRepoPath(repoRoot, relPath);
  }
  return `git::${repoRoot}::${gitRef}::${relPath}`;
}

function openFileInStandalone(
  file: GitChangedFile,
  kind: 'textCompare' | 'hexCompare' | 'pictureCompare' = 'textCompare',
) {
  if (!result.value) return;
  const repoRoot = result.value.repoRoot;
  const lRef = historySnapshot.value ? `${historySnapshot.value.hash}^` : result.value.leftRef;
  const rRef = historySnapshot.value ? historySnapshot.value.hash : result.value.rightRef;
  const leftRel = historySnapshot.value ? file.path : file.oldPath || file.path;
  const rightRel = file.path;
  const lPath = buildSideComparePath(repoRoot, lRef, leftRel, !historySnapshot.value && file.status === 'added');
  const rPath = buildSideComparePath(repoRoot, rRef, rightRel, !historySnapshot.value && file.status === 'deleted');
  const title = `${basename(file.path)} (${formatRefBadge(lRef)} ⇄ ${formatRefBadge(rRef)})`;
  emit('open-tab', kind, lPath, rPath, title);
}

function openActiveFileExternal() {
  if (!activeFile.value) return;
  if (isActiveFileBinary.value) {
    openFileInStandalone(activeFile.value, isActiveFileImage.value ? 'pictureCompare' : 'hexCompare');
  } else {
    openFileInStandalone(activeFile.value, 'textCompare');
  }
}

function canCheckoutLeft(file: GitChangedFile): boolean {
  if (!result.value) return false;
  return (
    result.value.leftRef !== REF_WORKING_TREE &&
    result.value.leftRef !== GIT_EMPTY_TREE_SHA &&
    file.status !== 'added'
  );
}

function canCheckoutRight(file: GitChangedFile): boolean {
  if (!result.value) return false;
  return result.value.rightRef !== REF_WORKING_TREE && file.status !== 'deleted';
}

async function checkoutSide(file: GitChangedFile, side: 'left' | 'right') {
  if (!result.value) return;
  const sourceRef = side === 'left' ? result.value.leftRef : result.value.rightRef;
  const targetRel = side === 'left' ? file.oldPath || file.path : file.path;
  if (sourceRef === REF_WORKING_TREE || sourceRef === GIT_EMPTY_TREE_SHA) {
    emit(
      'notify',
      tr('无法从当前引用检出文件', 'Cannot checkout file from the selected ref'),
      'error',
    );
    return;
  }
  const ok = await appConfirm(
    t('msg.git.checkoutRefConfirm', { path: targetRel, ref: formatRefBadge(sourceRef) }),
    { title: tr('检出覆盖确认', 'Confirm Checkout Overwrite'), danger: true },
  );
  if (!ok) return;

  try {
    await checkoutGitFile(result.value.repoRoot, sourceRef, targetRel);
    emit(
      'notify',
      t('msg.git.checkedOutFromRef', { ref: formatRefBadge(sourceRef), path: targetRel }),
      'success',
    );
    // Audit #65 item 2: ONLY clear rightDirty if the checked-out file IS the active file;
    // never silently discard unsaved edits on another open file A when checking out file B!
    const checkedOutActive =
      activeFile.value?.path === targetRel || activeFile.value?.path === file.path;
    if (checkedOutActive) {
      rightDirty.value = false;
    }
    await softRefreshAfterFileMutation(checkedOutActive);
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function openContextMenu(file: GitChangedFile, ev: MouseEvent) {
  ev.preventDefault();
  const menuW = 240;
  const estH = Math.min(420, window.innerHeight - 16);
  const x = Math.max(8, Math.min(ev.clientX, window.innerWidth - menuW - 8));
  const y = Math.max(8, Math.min(ev.clientY, window.innerHeight - estH - 8));
  ctxMenu.value = { x, y, file };
  void nextTick(() => {
    const el = document.querySelector<HTMLElement>('.git-ctx-menu');
    if (!el || !ctxMenu.value) return;
    const rect = el.getBoundingClientRect();
    const clampedX = Math.max(8, Math.min(ctxMenu.value.x, window.innerWidth - rect.width - 8));
    const clampedY = Math.max(8, Math.min(ctxMenu.value.y, window.innerHeight - rect.height - 8));
    if (clampedX !== ctxMenu.value.x || clampedY !== ctxMenu.value.y) {
      ctxMenu.value = { ...ctxMenu.value, x: clampedX, y: clampedY };
    }
  });
}

async function copyFilePath(relPath: string) {
  try {
    await writeClipboardText(relPath);
    emit('notify', t('msg.git.copiedPath', { path: relPath }), 'info');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function revealFileOnDisk(file: GitChangedFile) {
  if (!result.value) return;
  const full = joinRepoPath(result.value.repoRoot, file.path);
  try {
    const mode = await revealInExplorer(full);
    if (mode === 'copied') {
      emit('notify', t('msg.git.copiedPath', { path: full }), 'info');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function setCommitAsRef(commit: GitCommitInfo, side: 'left' | 'right') {
  const nextLeft = side === 'left' ? commit.shortHash : leftRef.value;
  const nextRight = side === 'right' ? commit.shortHash : rightRef.value;
  sidebarTab.value = 'files';
  void runCompare({ left: nextLeft, right: nextRight, threeDot: false });
}

// Export & Difftool Actions
const sanitizeFileSlug = sanitizeRefSlug;

async function handleExportPatch() {
  if (!result.value) return;
  try {
    const patch = await exportGitDiffPatch(
      result.value.repoRoot,
      result.value.leftRef,
      result.value.rightRef,
    );
    if (!patch.trim()) {
      emit(
        'notify',
        tr('当前两个引用之间没有可导出的补丁内容', 'No patch content to export between selected refs'),
        'info',
      );
      return;
    }
    const parsedFiles = parseGitUnifiedDiff(patch);
    const leftSlug = sanitizeFileSlug(result.value.requestedLeftRef || result.value.leftRef);
    const rightSlug = sanitizeFileSlug(result.value.rightRef);
    const name = `git-diff-${leftSlug}-to-${rightSlug}.patch`;
    const saved = await saveExportReport(name, patch, 'Git Patch', ['patch', 'diff']);
    if (saved) {
      const hunkTotal = parsedFiles.reduce((sum, f) => sum + f.hunks.length, 0);
      const hunkSuffix = hunkTotal > 0 ? ` (${parsedFiles.length} / ${hunkTotal} hunks)` : '';
      emit('notify', t('msg.git.exportedPatch', { path: saved, hunkSuffix }), 'success');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function handleExportHtml() {
  if (!result.value) return;
  try {
    const html = await exportGitDiffHtml(result.value.repoRoot, result.value);
    const leftSlug = sanitizeFileSlug(result.value.requestedLeftRef || result.value.leftRef);
    const rightSlug = sanitizeFileSlug(result.value.rightRef);
    const name = `git-diff-${leftSlug}-vs-${rightSlug}.html`;
    const saved = await saveExportReport(name, html, 'HTML Report', ['html']);
    if (saved) {
      emit(
        'notify',
        t('msg.git.exportedHtml', { path: saved }),
        'success',
      );
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

const manualDifftoolCommands = computed<string>(() => {
  const exe = (difftoolExeInput.value.trim() || 'cleardiff').replace(/\\/g, '/');
  return [
    'git config --global diff.tool cleardiff',
    `git config --global difftool.cleardiff.cmd "'${exe}' \\"$LOCAL\\" \\"$REMOTE\\""`,
    'git config --global difftool.prompt false',
    'git config --global merge.tool cleardiff',
    `git config --global mergetool.cleardiff.cmd "'${exe}' \\"$LOCAL\\" \\"$REMOTE\\" \\"$BASE\\" \\"$MERGED\\""`,
    'git config --global mergetool.cleardiff.trustExitCode false',
  ].join('\n');
});

async function applyGitDifftool() {
  difftoolBusy.value = true;
  difftoolOutput.value = '';
  try {
    const exeArg = difftoolExeInput.value.trim() || null;
    const summary = await configureGitExternalTool(exeArg);
    difftoolOutput.value = summary;
    emit(
      'notify',
      tr(
        '已成功将 ClearDiff 配置为全局 Git Difftool / Mergetool',
        'Configured ClearDiff as global Git difftool / mergetool',
      ),
      'success',
    );
  } catch (err) {
    difftoolOutput.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    difftoolBusy.value = false;
  }
}

async function copyDifftoolCommands() {
  try {
    await writeClipboardText(difftoolOutput.value || manualDifftoolCommands.value);
    emit(
      'notify',
      tr('已复制 Git 配置命令到剪贴板', 'Copied Git config commands to clipboard'),
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function handleSaveSession() {
  const root = (repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!root) return;
  const sep = threeDotActive.value && canUseThreeDot.value ? '...' : '..';
  emit('save-session', root, `${leftRef.value.trim()}${sep}${rightRef.value.trim()}`);
}

// Resizable Splitter Handlers
let resizeStartX = 0;
let resizeStartWidth = DEFAULT_SIDEBAR_WIDTH;
let resizeRafId: number | null = null;
let resizePendingX = 0;

function startResizeSidebar(ev: PointerEvent) {
  ev.preventDefault();
  isResizing.value = true;
  resizeStartX = ev.clientX;
  resizeStartWidth = sidebarWidth.value;
  window.addEventListener('pointermove', onResizeMove);
  window.addEventListener('pointerup', stopResizeSidebar);
}

function onResizeMove(ev: PointerEvent) {
  if (!isResizing.value) return;
  resizePendingX = ev.clientX;
  if (resizeRafId !== null) return;
  resizeRafId = window.requestAnimationFrame(() => {
    resizeRafId = null;
    if (!isResizing.value) return;
    const delta = resizePendingX - resizeStartX;
    sidebarWidth.value = Math.min(
      MAX_SIDEBAR_WIDTH,
      Math.max(MIN_SIDEBAR_WIDTH, resizeStartWidth + delta),
    );
  });
}

function stopResizeSidebar() {
  isResizing.value = false;
  if (resizeRafId !== null) {
    window.cancelAnimationFrame(resizeRafId);
    resizeRafId = null;
  }
  window.removeEventListener('pointermove', onResizeMove);
  window.removeEventListener('pointerup', stopResizeSidebar);
}

function resetSidebarWidth() {
  sidebarWidth.value = DEFAULT_SIDEBAR_WIDTH;
}

// Keyboard Shortcuts (scoped strictly to visible active tab)
function handleKeydown(ev: KeyboardEvent) {
  if (!rootRef.value || rootRef.value.offsetParent === null) return;
  if (ev.key === 'Escape') {
    if (stageConfirm.value) {
      cancelStageAction();
      return;
    }
    if (revisionViewer.value) {
      closeRevisionViewer();
      return;
    }
    if (ctxMenu.value) {
      ctxMenu.value = null;
      return;
    }
    if (showDifftoolModal.value) {
      showDifftoolModal.value = false;
      return;
    }
    if (externalPatchViewer.value) {
      externalPatchViewer.value = null;
      return;
    }
    if (showAdvancedModal.value) {
      showAdvancedModal.value = false;
      return;
    }
  }

  // When IdeaDiffPane is mounted, it owns Alt+Left / Alt+Right and emits prev-file / next-file.
  // Handle Alt+Left / Alt+Right here when viewing binary/image cards or empty stage.
  const ideaPaneActive = Boolean(activeFile.value && !isActiveFileBinary.value && !diffPaneError.value);
  if (!ideaPaneActive && !ev.defaultPrevented && ev.altKey && !ev.ctrlKey && !ev.metaKey) {
    if (ev.key === 'ArrowLeft') {
      ev.preventDefault();
      navigateFile(-1);
    } else if (ev.key === 'ArrowRight') {
      ev.preventDefault();
      navigateFile(1);
    }
  }
}

onMounted(() => {
  window.addEventListener('keydown', handleKeydown);
  const pair = parseRefPair(props.rightPath || '');
  if (pair) {
    leftRef.value = pair.left;
    rightRef.value = pair.right;
    if (pair.threeDot) {
      threeDotActive.value = true;
    }
  }
  if (repoInput.value.trim()) {
    void loadRepo(true);
  }
});

onBeforeUnmount(() => {
  window.removeEventListener('keydown', handleKeydown);
  stopResizeSidebar();
  if (searchQueryTimer !== null) {
    clearTimeout(searchQueryTimer);
    searchQueryTimer = null;
  }
  if (commitSearchTimer !== null) {
    clearTimeout(commitSearchTimer);
    commitSearchTimer = null;
  }
  if (revisionSearchTimer !== null) {
    clearTimeout(revisionSearchTimer);
    revisionSearchTimer = null;
  }
  sidebarResizeObserver?.disconnect();
  sidebarResizeObserver = null;
  revResizeObserver?.disconnect();
  revResizeObserver = null;
});
</script>

<template>
  <div ref="rootRef" class="session-view git-workbench" @click="ctxMenu = null">
    <!-- Row 1: Top IntelliJ IDEA VCS Repo & Action Toolbar -->
    <div class="git-vcs-topbar">
      <div class="git-repo-picker">
        <span class="side-pill base">
          <Icon name="gitBranch" :size="11" />
          {{ gt('gitRepo') }}
        </span>
        <input
          v-model="repoInput"
          class="input mono git-repo-input"
          :placeholder="gt('gitRepoPlaceholder')"
          @keydown.enter="loadRepo(true)"
        />
        <button class="btn sm" @click="browseRepo">
          <Icon name="folder" :size="13" />
          {{ t('browse') }}
        </button>
        <button
          class="btn sm"
          :disabled="!repoInput.trim() || loadingRepo"
          :title="t('refresh')"
          :aria-label="t('refresh')"
          @click="loadRepo(true)"
        >
          <Icon name="refresh" :size="13" />
        </button>
      </div>

      <div v-if="repoInfo" class="git-repo-badges">
        <span class="stat-pill blue" :title="gt('gitCurrentBranchTip')">
          <Icon name="gitBranch" :size="11" />
          {{ repoInfo.currentBranch }}
        </span>
        <span v-if="repoInfo.headShortSha" class="stat-pill mono" :title="gt('gitHeadCommitTip')">
          {{ repoInfo.headShortSha }}
        </span>
        <span class="stat-pill" :class="repoInfo.isDirty ? 'amber' : 'green'">
          {{ repoInfo.isDirty ? gt('gitDirty') : gt('gitClean') }}
        </span>
        <button
          v-if="repoStashes.length > 0"
          type="button"
          class="stat-pill purple git-pill-btn"
          data-testid="btn-git-stash-toggle"
          :title="gt('gitStashesTip')"
          @click="stashPanelOpen = !stashPanelOpen"
        >
          Stash {{ repoStashes.length }}
        </button>
        <button
          v-if="submodules.length > 0"
          type="button"
          class="stat-pill blue git-pill-btn"
          data-testid="btn-git-submodules"
          @click="submodulesOpen = !submodulesOpen"
        >
          {{ t('git.adv.submodules') }} {{ submodules.length }}
        </button>
        <span v-if="conflictFiles.length > 0" class="stat-pill red" :title="gt('gitConflictsTip')">
          ⚠ {{ conflictFiles.length }} {{ gt('gitFilterConflict') }}
        </span>
      </div>

      <div style="flex: 1" />

      <div class="git-global-actions">
        <button
          class="btn primary sm"
          :disabled="loadingDiff || loadingRepo || !repoInput.trim()"
          @click="repoInfo ? runCompare() : loadRepo(true)"
        >
          <Icon name="refresh" :size="13" />
          {{ t('compare') }}
        </button>
        <button class="btn sm" :disabled="!result" @click="handleExportPatch" :title="t('exportPatch')">
          <Icon name="download" :size="13" />
          .patch
        </button>
        <button class="btn sm" :disabled="!result" @click="handleExportHtml" :title="t('exportHtml')">
          <Icon name="download" :size="13" />
          HTML
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ active: showAdvancedModal }"
          data-testid="btn-git-advanced-modal"
          :title="tr('打开 Git 进阶工具（Amend、交互式变基、Reflog、工作树、在线评审与 SVN）', 'Open Git Advanced Workbench (Amend, Interactive Rebase, Reflog, Worktrees, PR & SVN)')"
          @click="showAdvancedModal = true"
        >
          <Icon name="sliders" :size="13" />
          {{ tr('进阶工具 (Rebase/Reflog/PR/SVN)', 'Advanced') }}
        </button>
        <button v-if="isTauriRuntime()" class="btn sm" @click="showDifftoolModal = true" :title="gt('gitDifftoolTitle')">
          <Icon name="settings" :size="13" />
          {{ gt('gitDifftoolConfig') }}
        </button>
        <button
          class="btn sm"
          :disabled="!repoInput.trim()"
          :title="t('saveSession')"
          :aria-label="t('saveSession')"
          @click="handleSaveSession"
        >
          <Icon name="save" :size="13" />
        </button>
      </div>
    </div>

    <!-- Branch, Remote Sync & Merge Workbench Bar -->
    <GitBranchSyncBar
      v-if="repoInfo"
      :repo-root="repoInfo.repoRoot"
      :repo-info="repoInfo"
      :conflict-files="conflictFiles"
      :has-unsaved-edits="rightDirty"
      @notify="(msg, level) => emit('notify', msg, level)"
      @status="(text) => emit('status', text)"
      @repo-mutated="handleBranchBarRepoMutated"
    />

    <!-- Row 2: Ref Comparison Bar (6-Group IDEA Selectors + Three-Dot Merge-Base Toggle + Swap) -->
    <div class="git-ref-bar">
      <div class="git-ref-box">
        <span class="side-pill left">{{ gt('gitLeftRef') }}</span>
        <select
          class="select git-ref-select"
          :value="knownRefsSet.has(leftRef) ? leftRef : ''"
          :disabled="!repoInfo"
          :aria-label="gt('gitLeftRef')"
          @change="onSelectLeftDropdown"
        >
          <option value="" disabled>{{ gt('gitSelectLeftPlaceholder') }}</option>
          <optgroup :label="gt('gitOptVirtual')">
            <option :value="REF_WORKING_TREE">{{ gt('gitWorkingTree') }}</option>
            <option :value="REF_INDEX">{{ gt('gitIndex') }}</option>
            <option value="HEAD">HEAD</option>
            <option value="HEAD~1">HEAD~1</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.localBranches.length" :label="gt('gitOptLocalBranches')">
            <option v-for="b in repoInfo.localBranches" :key="`lb-l-${b}`" :value="b">{{ b }}</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.remoteBranches.length" :label="gt('gitOptRemoteBranches')">
            <option v-for="b in repoInfo.remoteBranches" :key="`rb-l-${b}`" :value="b">{{ b }}</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.tags.length" :label="gt('gitOptTags')">
            <option v-for="tag in repoInfo.tags" :key="`tg-l-${tag}`" :value="tag">{{ tag }}</option>
          </optgroup>
          <optgroup v-if="repoStashes.length" :label="gt('gitOptStashes')">
            <option v-for="st in repoStashes" :key="`st-l-${st.reference}`" :value="st.reference">
              {{ st.reference }} — {{ st.subject.slice(0, 44) }} ({{ st.date }})
            </option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.commits.length" :label="gt('gitOptRecentCommits')">
            <option v-for="c in repoInfo.commits" :key="`cm-l-${c.hash}`" :value="c.shortHash">
              {{ c.shortHash }} — {{ c.subject.slice(0, 44) }} ({{ c.date }})
            </option>
          </optgroup>
        </select>
        <input
          v-model="leftRef"
          class="input mono git-ref-input"
          placeholder="HEAD / branch / sha"
          :disabled="!repoInfo"
          @keydown.enter="runCompare()"
        />
      </div>

      <div class="git-ref-center">
        <button
          class="btn sm git-threedot-btn"
          :class="{ active: threeDotActive && canUseThreeDot }"
          :disabled="!canUseThreeDot"
          :title="threeDotActive ? gt('gitThreeDotTooltip') : gt('gitTwoDotTooltip')"
          :aria-pressed="threeDotActive && canUseThreeDot"
          @click="toggleThreeDot"
        >
          <span class="mono git-dots-glyph">{{ threeDotActive && canUseThreeDot ? 'A...B' : 'A..B' }}</span>
        </button>
        <button
          class="btn ghost sm git-swap-btn"
          :disabled="!repoInfo"
          :title="t('swap')"
          :aria-label="t('swap')"
          @click="swapRefs"
        >
          <Icon name="swap" :size="14" />
        </button>
      </div>

      <div class="git-ref-box">
        <span class="side-pill right">{{ gt('gitRightRef') }}</span>
        <select
          class="select git-ref-select"
          :value="knownRefsSet.has(rightRef) ? rightRef : ''"
          :disabled="!repoInfo"
          :aria-label="gt('gitRightRef')"
          @change="onSelectRightDropdown"
        >
          <option value="" disabled>{{ gt('gitSelectRightPlaceholder') }}</option>
          <optgroup :label="gt('gitOptVirtual')">
            <option :value="REF_WORKING_TREE">{{ gt('gitWorkingTree') }}</option>
            <option :value="REF_INDEX">{{ gt('gitIndex') }}</option>
            <option value="HEAD">HEAD</option>
            <option value="HEAD~1">HEAD~1</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.localBranches.length" :label="gt('gitOptLocalBranches')">
            <option v-for="b in repoInfo.localBranches" :key="`lb-r-${b}`" :value="b">{{ b }}</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.remoteBranches.length" :label="gt('gitOptRemoteBranches')">
            <option v-for="b in repoInfo.remoteBranches" :key="`rb-r-${b}`" :value="b">{{ b }}</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.tags.length" :label="gt('gitOptTags')">
            <option v-for="tag in repoInfo.tags" :key="`tg-r-${tag}`" :value="tag">{{ tag }}</option>
          </optgroup>
          <optgroup v-if="repoStashes.length" :label="gt('gitOptStashes')">
            <option v-for="st in repoStashes" :key="`st-r-${st.reference}`" :value="st.reference">
              {{ st.reference }} — {{ st.subject.slice(0, 44) }} ({{ st.date }})
            </option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.commits.length" :label="gt('gitOptRecentCommits')">
            <option v-for="c in repoInfo.commits" :key="`cm-r-${c.hash}`" :value="c.shortHash">
              {{ c.shortHash }} — {{ c.subject.slice(0, 44) }} ({{ c.date }})
            </option>
          </optgroup>
        </select>
        <input
          v-model="rightRef"
          class="input mono git-ref-input"
          placeholder="WORKING_TREE / branch"
          :disabled="!repoInfo"
          @keydown.enter="runCompare()"
        />
      </div>
    </div>

    <!-- Row 3: Quick Presets + Merge-Base Pill + Active Commit Pill + Summary Stats Strip -->
    <div v-if="repoInfo" class="git-presets-strip">
      <div class="git-presets-group">
        <button
          class="btn ghost sm"
          :class="{ active: !activeCommit && !result?.mergeBase && leftRef === 'HEAD' && rightRef === REF_WORKING_TREE }"
          @click="applyPreset('HEAD', REF_WORKING_TREE)"
        >
          {{ gt('gitPresetHeadWt') }}
        </button>
        <button
          class="btn ghost sm"
          :class="{ active: !activeCommit && !result?.mergeBase && leftRef === 'HEAD' && rightRef === REF_INDEX }"
          @click="applyPreset('HEAD', REF_INDEX)"
        >
          {{ gt('gitPresetHeadIdx') }}
        </button>
        <button
          class="btn ghost sm"
          :class="{ active: !activeCommit && !result?.mergeBase && leftRef === REF_INDEX && rightRef === REF_WORKING_TREE }"
          @click="applyPreset(REF_INDEX, REF_WORKING_TREE)"
        >
          {{ gt('gitPresetIdxWt') }}
        </button>
        <button
          v-if="repoInfo.commits.length >= 2"
          class="btn ghost sm"
          :class="{ active: !activeCommit && !result?.mergeBase && leftRef === 'HEAD~1' && rightRef === 'HEAD' }"
          @click="applyPreset('HEAD~1', 'HEAD')"
        >
          {{ gt('gitPresetPrevHead') }}
        </button>

        <button
          type="button"
          class="btn ghost sm"
          data-testid="btn-git-stash-push"
          :disabled="stashBusy"
          @click="handleStashPush"
        >
          <Icon name="archive" :size="12" />
          {{ t('git.adv.stashPush') }}
        </button>

        <button
          type="button"
          class="btn ghost sm"
          data-testid="btn-git-commit-graph"
          :class="{ active: showCommitGraph }"
          :title="tr('展开或收起交互式分支提交拓扑图', 'Toggle interactive Commit Topology Graph')"
          @click="toggleCommitGraph"
        >
          <Icon name="gitBranch" :size="12" />
          {{ tr('提交拓扑图', 'Commit Graph') }}
        </button>

        <button
          v-if="result?.mergeBase"
          class="git-merge-base-pill"
          :title="`${gt('gitMergeBaseCopyHint')}: ${result.mergeBase} (${result.requestedLeftRef || leftRef}...${result.rightRef})`"
          @click="copyMergeBaseSha"
        >
          <Icon name="gitBranch" :size="11" />
          <span>{{ gt('gitMergeBaseBadge') }}:</span>
          <span class="mono git-mb-sha">{{ result.mergeBase.slice(0, 8) }}</span>
        </button>

        <div v-if="activeCommit" class="git-active-commit-pill">
          <span class="mono git-ac-sha">{{ activeCommit.shortHash }}</span>
          <span class="git-ac-subj" :title="activeCommit.subject">{{ activeCommit.subject }}</span>
          <span class="git-ac-author">{{ activeCommit.author }}</span>
          <button
            class="git-ac-close"
            :title="gt('gitExitCommitTip')"
            :aria-label="gt('gitExitCommitTip')"
            @click="exitCommitInspection"
          >
            <Icon name="close" :size="11" />
          </button>
        </div>
      </div>

      <div v-if="result" class="git-summary-pills">
        <span class="stat-pill">{{ result.stats.totalFiles }} {{ tr('文件', 'files') }}</span>
        <span class="stat-pill green">+{{ result.stats.totalAdditions }}</span>
        <span class="stat-pill red">-{{ result.stats.totalDeletions }}</span>
        <span v-if="result.stats.modified" class="stat-pill blue">M {{ result.stats.modified }}</span>
        <span v-if="result.stats.added" class="stat-pill green">A {{ result.stats.added }}</span>
        <span v-if="result.stats.deleted" class="stat-pill red">D {{ result.stats.deleted }}</span>
        <span v-if="result.stats.renamed" class="stat-pill purple">R {{ result.stats.renamed }}</span>
      </div>
    </div>

    <!-- Collapsible Stash Management Strip -->
    <div v-if="repoInfo && stashPanelOpen && repoStashes.length > 0" class="git-aux-panel" data-testid="git-stash-panel">
      <div class="git-aux-head">
        <strong>Stash ({{ repoStashes.length }})</strong>
        <div class="git-aux-actions">
          <button type="button" class="btn sm" :disabled="stashBusy" @click="handleStashPush">
            {{ t('git.adv.stashPush') }}
          </button>
          <button type="button" class="btn ghost sm" :aria-label="t('close')" @click="stashPanelOpen = false">
            <Icon name="close" :size="12" />
          </button>
        </div>
      </div>
      <div class="git-aux-list">
        <div v-for="st in repoStashes" :key="st.reference" class="git-aux-row">
          <span class="mono git-aux-ref">{{ st.reference }}</span>
          <span class="git-aux-desc" :title="st.subject">{{ st.subject }}</span>
          <span class="mono git-aux-date">{{ st.date }}</span>
          <div class="git-aux-row-btns">
            <button
              type="button"
              class="btn sm"
              data-testid="btn-git-stash-apply"
              :disabled="stashBusy"
              @click="handleStashAction('apply', st.reference)"
            >
              {{ t('git.adv.stashApply') }}
            </button>
            <button
              type="button"
              class="btn sm primary"
              data-testid="btn-git-stash-pop"
              :disabled="stashBusy"
              @click="handleStashAction('pop', st.reference)"
            >
              {{ t('git.adv.stashPop') }}
            </button>
            <button
              type="button"
              class="btn sm danger"
              data-testid="btn-git-stash-drop"
              :disabled="stashBusy"
              @click="handleStashAction('drop', st.reference)"
            >
              {{ t('git.adv.stashDrop') }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- Collapsible Submodules Strip -->
    <div v-if="repoInfo && submodulesOpen && submodules.length > 0" class="git-aux-panel" data-testid="git-submodules-panel">
      <div class="git-aux-head">
        <strong>{{ t('git.adv.submodules') }} ({{ submodules.length }})</strong>
        <button type="button" class="btn ghost sm" :aria-label="t('close')" @click="submodulesOpen = false">
          <Icon name="close" :size="12" />
        </button>
      </div>
      <div class="git-aux-list">
        <div v-for="sub in submodules" :key="sub.path" class="git-aux-row">
          <span class="mono git-aux-ref">{{ sub.path }}</span>
          <span class="mono git-aux-date">{{ sub.commitHash.slice(0, 8) }}</span>
          <span v-if="sub.describe" class="git-aux-desc">{{ sub.describe }}</span>
          <span
            class="stat-pill"
            :class="sub.status === 'clean' ? 'green' : sub.status === 'conflict' ? 'red' : 'amber'"
          >
            {{ sub.status }}
          </span>
          <button type="button" class="btn sm" @click="openSubmoduleRepo(sub)">
            <Icon name="folder" :size="12" />
            {{ t('openDiffTab') }}
          </button>
        </div>
      </div>
    </div>

    <!-- Merge Conflicts Banner (Collapsible IntelliJ IDEA Resolve Conflicts) -->
    <div v-if="conflictFiles.length > 0" class="git-conflicts-banner" :class="{ collapsed: !conflictsExpanded }">
      <div class="git-conflicts-head">
        <button
          class="git-conflicts-toggle"
          :aria-expanded="conflictsExpanded"
          @click="conflictsExpanded = !conflictsExpanded"
        >
          <Icon :name="conflictsExpanded ? 'chevronDown' : 'chevronRight'" :size="12" />
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z" />
            <path d="M12 9v4M12 17h.01" />
          </svg>
          <span>{{ gt('gitConflictsBanner') }} ({{ conflictFiles.length }})</span>
        </button>
        <span class="git-conflicts-hint">
          {{ gt('gitConflictsHint') }}
        </span>
      </div>
      <div v-if="conflictsExpanded" class="git-conflicts-list">
        <div v-for="cPath in conflictFiles" :key="cPath" class="git-conflict-chip">
          <span class="git-badge st-conflict">U</span>
          <span class="mono git-conflict-path" :title="cPath">{{ cPath }}</span>
          <button
            class="btn sm git-conflict-btn"
            :disabled="resolvingConflictPath === cPath"
            @click="resolveConflictFile(cPath)"
          >
            <Icon name="textMerge" :size="12" />
            {{ resolvingConflictPath === cPath ? gt('gitLoading') : gt('gitResolveConflict') }}
          </button>
          <button
            class="btn sm git-stage-btn"
            data-testid="btn-git-mark-resolved"
            :disabled="stagingConflictPath === cPath"
            :title="t('gitMarkResolvedStage')"
            @click="markConflictResolvedAndStage(cPath)"
          >
            <Icon name="check" :size="12" />
            {{ stagingConflictPath === cPath ? gt('gitLoading') : t('gitMarkResolvedStage') }}
          </button>
        </div>
      </div>
    </div>

    <!-- Main Master-Detail Resizable Split Workbench -->
    <div v-if="repoInfo && result" class="git-master-detail" :class="{ resizing: isResizing }">
      <!-- LEFT SIDEBAR: Files (Tree/Flat) & Commits -->
      <aside class="git-sidebar" :style="{ width: `${sidebarWidth}px` }">
        <!-- Sidebar Mode Tabs -->
        <div class="git-sidebar-tabs">
          <button
            class="git-stab"
            :class="{ active: sidebarTab === 'files' }"
            @click="sidebarTab = 'files'"
          >
            <Icon name="folder" :size="13" />
            <span>{{ gt('gitFilesTab') }}</span>
            <span class="git-tab-cnt">{{ result.files.length }}</span>
          </button>
          <button
            class="git-stab"
            :class="{ active: sidebarTab === 'commits' }"
            @click="sidebarTab = 'commits'"
          >
            <Icon name="gitBranch" :size="13" />
            <span>{{ gt('gitCommitsTab') }}</span>
            <span class="git-tab-cnt">{{ sidebarCommitsSource.length }}</span>
          </button>
        </div>

        <!-- TAB 1: CHANGED FILES (TREE / FLAT) -->
        <template v-if="sidebarTab === 'files'">
          <div class="git-sidebar-controls">
            <!-- View Mode + Tree Tools -->
            <div class="git-ctrl-row">
              <div class="git-seg-group">
                <button
                  class="git-seg-btn"
                  :class="{ active: fileViewMode === 'tree' }"
                  @click="setFileViewMode('tree')"
                >
                  <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M3 5h6v4H3zM13 10h8v4h-8zM13 17h8v4h-8zM6 9v10h7M6 12h7" />
                  </svg>
                  {{ gt('gitTreeView') }}
                </button>
                <button
                  class="git-seg-btn"
                  :class="{ active: fileViewMode === 'flat' }"
                  @click="setFileViewMode('flat')"
                >
                  <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M4 6h16M4 12h16M4 18h16" />
                  </svg>
                  {{ gt('gitFlatView') }}
                </button>
              </div>

              <div v-if="fileViewMode === 'tree'" class="git-tree-tools">
                <button
                  class="btn ghost sm icon-only"
                  :class="{ active: compactFolders }"
                  :title="gt('gitCompactPackages')"
                  :aria-label="gt('gitCompactPackages')"
                  @click="toggleCompactFolders"
                >
                  <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M3 7h5l2 2h11v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z" />
                    <path d="M8 14h8" />
                  </svg>
                </button>
                <button
                  class="btn ghost sm icon-only"
                  :title="t('expandAll')"
                  :aria-label="t('expandAll')"
                  @click="expandAllDirs"
                >
                  <Icon name="chevronDown" :size="12" />
                </button>
                <button
                  class="btn ghost sm icon-only"
                  :title="t('collapseAll')"
                  :aria-label="t('collapseAll')"
                  @click="collapseAllDirs"
                >
                  <Icon name="chevronRight" :size="12" />
                </button>
              </div>
            </div>

            <!-- Live Search Box -->
            <div class="git-search-box">
              <Icon name="search" :size="12" class="git-search-icon" />
              <input
                v-model="searchQuery"
                class="input mono git-search-input"
                :placeholder="gt('gitSearchFiles')"
              />
              <button
                v-if="searchQuery"
                class="git-search-clear"
                :title="gt('gitClearFilter')"
                :aria-label="gt('gitClearFilter')"
                @click="searchQuery = ''"
              >
                <Icon name="close" :size="11" />
              </button>
            </div>

            <!-- Compact Status Filter Pills -->
            <div class="git-filter-pills">
              <button
                class="git-fpill"
                :class="{ active: statusFilter === 'all' }"
                @click="statusFilter = 'all'"
              >
                {{ t('filterAll') }}
                <span>{{ result.stats.totalFiles }}</span>
              </button>
              <button
                class="git-fpill fp-mod"
                :class="{ active: statusFilter === 'modified' }"
                @click="statusFilter = 'modified'"
              >
                M <span>{{ result.stats.modified }}</span>
              </button>
              <button
                class="git-fpill fp-add"
                :class="{ active: statusFilter === 'added' }"
                @click="statusFilter = 'added'"
              >
                A <span>{{ result.stats.added }}</span>
              </button>
              <button
                class="git-fpill fp-del"
                :class="{ active: statusFilter === 'deleted' }"
                @click="statusFilter = 'deleted'"
              >
                D <span>{{ result.stats.deleted }}</span>
              </button>
              <button
                class="git-fpill fp-ren"
                :class="{ active: statusFilter === 'renamed' }"
                @click="statusFilter = 'renamed'"
              >
                R <span>{{ result.stats.renamed }}</span>
              </button>
              <button
                v-if="conflictFilesInResultCount > 0"
                class="git-fpill fp-conf"
                :class="{ active: statusFilter === 'conflict' }"
                @click="statusFilter = 'conflict'"
              >
                U <span>{{ conflictFilesInResultCount }}</span>
              </button>
            </div>
          </div>

          <!-- Commit context banner inside Files sidebar when inspecting a commit -->
          <div v-if="activeCommit" class="git-sidebar-commit-banner">
            <div class="git-scb-top">
              <span class="mono git-scb-sha">{{ activeCommit.shortHash }}</span>
              <span class="git-scb-date">{{ activeCommit.date }}</span>
            </div>
            <div class="git-scb-subj" :title="activeCommit.subject">{{ activeCommit.subject }}</div>
            <div class="git-scb-foot">
              <span>{{ activeCommit.author }}</span>
              <button class="git-scb-link" @click="sidebarTab = 'commits'">{{ gt('gitSwitchCommit') }}</button>
            </div>
          </div>

          <!-- File Tree or Flat List -->
          <div ref="sidebarScrollRef" class="git-sidebar-scroll" @scroll.passive="onSidebarScroll">
            <div v-if="filteredFiles.length === 0" class="git-sidebar-empty">
              <Icon name="check" :size="26" />
              <div>
                {{ result.files.length === 0 ? gt('gitNoChanges') : gt('gitNoMatchedFiles') }}
              </div>
              <button
                v-if="result.files.length === 0 && (repoInfo?.commits.length ?? 0) > 0"
                class="btn sm"
                @click="sidebarTab = 'commits'"
              >
                <Icon name="gitBranch" :size="12" />
                {{ gt('gitBrowseCommitHistory') }} ({{ repoInfo.commits.length }})
              </button>
            </div>

            <!-- DIRECTORY TREE VIEW (Compact Middle Packages) -->
            <div v-else-if="fileViewMode === 'tree'" class="git-tree-list" role="tree">
              <div v-if="treeWindow.topPad > 0" :style="{ height: `${treeWindow.topPad}px` }" aria-hidden="true" />
              <template v-for="row in treeWindow.rows" :key="row.kind + ':' + row.key">
                <!-- Collapsible Folder Node -->
                <div
                  v-if="row.kind === 'dir' && row.dirNode"
                  class="git-tree-dir"
                  role="treeitem"
                  tabindex="0"
                  :aria-expanded="!collapsedDirs.has(row.dirNode.key)"
                  :style="
                    useTreeVirtual
                      ? { paddingLeft: `${row.depth * 14 + 8}px`, height: `${TREE_ROW_H}px` }
                      : { paddingLeft: `${row.depth * 14 + 8}px` }
                  "
                  :title="row.dirNode.key"
                  @click="toggleDirCollapse(row.dirNode.key)"
                  @keydown.enter.prevent="toggleDirCollapse(row.dirNode.key)"
                  @keydown.space.prevent="toggleDirCollapse(row.dirNode.key)"
                >
                  <Icon
                    :name="collapsedDirs.has(row.dirNode.key) ? 'chevronRight' : 'chevronDown'"
                    :size="12"
                    class="git-tree-chev"
                  />
                  <Icon name="folder" :size="13" class="git-tree-folder-icon" />
                  <span class="git-tree-dir-label mono">{{ row.dirNode.label }}</span>
                  <span v-if="row.dirNode.hasConflict" class="git-dir-conflict-dot" :title="gt('gitDirContainsConflict')" />
                  <span class="git-dir-count">{{ row.dirNode.fileCount }}</span>
                </div>

                <!-- File Leaf Node -->
                <div
                  v-else-if="row.kind === 'file' && row.fileNode"
                  class="git-file-row"
                  role="treeitem"
                  tabindex="0"
                  :aria-selected="activeFile?.path === row.fileNode.file.path"
                  :class="{ active: activeFile?.path === row.fileNode.file.path }"
                  :data-git-file="row.fileNode.file.path"
                  :style="
                    useTreeVirtual
                      ? { paddingLeft: `${row.depth * 14 + 20}px`, height: `${TREE_ROW_H}px` }
                      : { paddingLeft: `${row.depth * 14 + 20}px` }
                  "
                  :title="
                    row.fileNode.file.oldPath
                      ? `${row.fileNode.file.oldPath} → ${row.fileNode.file.path}`
                      : row.fileNode.file.path
                  "
                  @mouseenter="hoveredFilePath = row.fileNode.file.path"
                  @mouseleave="hoveredFilePath = hoveredFilePath === row.fileNode.file.path ? null : hoveredFilePath"
                  @focusin="hoveredFilePath = row.fileNode.file.path"
                  @click="selectFile(row.fileNode.file)"
                  @keydown.enter.prevent="selectFile(row.fileNode.file)"
                  @keydown.space.prevent="selectFile(row.fileNode.file)"
                  @dblclick="openFileInStandalone(row.fileNode.file, defaultStandaloneKind(row.fileNode.file))"
                  @contextmenu="openContextMenu(row.fileNode.file, $event)"
                >
                  <span class="git-st-letter" :class="statusMeta(row.fileNode.file).cls">
                    {{ statusMeta(row.fileNode.file).code }}
                  </span>
                  <span class="git-file-name" :class="statusMeta(row.fileNode.file).nameCls">
                    {{ row.fileNode.name }}
                  </span>
                  <span v-if="row.fileNode.file.oldPath" class="git-ren-hint mono">
                    ← {{ basename(row.fileNode.file.oldPath) }}
                  </span>
                  <span
                    v-if="row.fileNode.file.isLfsPointer"
                    class="git-lfs-badge"
                    data-testid="git-lfs-badge"
                    :title="row.fileNode.file.lfsOid ? `${t('git.adv.lfsPointer')} (${row.fileNode.file.lfsOid.slice(0, 12)})` : t('git.adv.lfsPointer')"
                  >
                    {{ t('git.adv.lfsPointer') }}
                  </span>

                  <!-- Compact Staged / Unstaged Badges when viewing Working Tree / Index -->
                  <span
                    v-if="isComparingWorkingOrIndex && getFileStatusEntry(row.fileNode.file)?.isStaged"
                    class="git-stage-badge staged"
                    :title="gt('gitStagedBadge')"
                  >
                    S
                  </span>
                  <span
                    v-if="
                      isComparingWorkingOrIndex &&
                      (getFileStatusEntry(row.fileNode.file)?.hasUnstaged ||
                        getFileStatusEntry(row.fileNode.file)?.isUntracked)
                    "
                    class="git-stage-badge unstaged"
                    :title="
                      getFileStatusEntry(row.fileNode.file)?.isUntracked
                        ? gt('gitUntrackedBadge')
                        : gt('gitUnstagedBadge')
                    "
                  >
                    W
                  </span>

                  <span class="git-file-stats">
                    <template v-if="row.fileNode.file.isBinary">
                      <span class="git-bin-tag">{{ isDocumentPath(row.fileNode.file.path) ? 'DOC' : isImagePath(row.fileNode.file.path) ? 'IMG' : 'BIN' }}</span>
                    </template>
                    <template v-else>
                      <span v-if="row.fileNode.file.additions > 0" class="git-s-add">+{{ row.fileNode.file.additions }}</span>
                      <span v-if="row.fileNode.file.deletions > 0" class="git-s-del">-{{ row.fileNode.file.deletions }}</span>
                    </template>
                  </span>

                  <!-- Inline Hover / Focus Quick Actions -->
                  <div
                    v-if="hoveredFilePath === row.fileNode.file.path || activeFile?.path === row.fileNode.file.path"
                    class="git-row-hover-actions"
                    @click.stop
                  >
                    <button
                      v-if="row.fileNode.isConflict"
                      class="git-mini-act conflict"
                      :title="gt('gitResolveConflict')"
                      :aria-label="gt('gitResolveConflict')"
                      @click="resolveConflictFile(row.fileNode.file.path)"
                    >
                      <Icon name="textMerge" :size="11" />
                    </button>
                    <button
                      v-if="row.fileNode.isConflict"
                      class="git-mini-act stage"
                      :disabled="stagingConflictPath === row.fileNode.file.path"
                      :title="t('gitMarkResolvedStage')"
                      :aria-label="t('gitMarkResolvedStage')"
                      @click="markConflictResolvedAndStage(row.fileNode.file.path)"
                    >
                      <Icon name="check" :size="11" />
                    </button>
                    <button
                      v-if="canStageFile(row.fileNode.file)"
                      class="git-mini-act stage"
                      :title="gt('gitStageFile')"
                      :aria-label="gt('gitStageFile')"
                      @click="requestStageAction(row.fileNode.file, 'stage')"
                    >
                      <Icon name="plus" :size="11" />
                    </button>
                    <button
                      v-if="canUnstageFile(row.fileNode.file)"
                      class="git-mini-act unstage"
                      :title="gt('gitUnstageFile')"
                      :aria-label="gt('gitUnstageFile')"
                      @click="requestStageAction(row.fileNode.file, 'unstage')"
                    >
                      <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" aria-hidden="true">
                        <path d="M5 12h14" />
                      </svg>
                    </button>
                    <button
                      v-if="canCheckoutLeft(row.fileNode.file)"
                      class="git-mini-act"
                      :title="`${gt('gitCheckoutLeft')} (${formatRefBadge(result.leftRef)})`"
                      :aria-label="gt('gitCheckoutLeft')"
                      @click="checkoutSide(row.fileNode.file, 'left')"
                    >
                      <Icon name="arrowLeft" :size="11" />
                    </button>
                    <button
                      v-if="canCheckoutRight(row.fileNode.file)"
                      class="git-mini-act"
                      :title="`${gt('gitCheckoutRight')} (${formatRefBadge(result.rightRef)})`"
                      :aria-label="gt('gitCheckoutRight')"
                      @click="checkoutSide(row.fileNode.file, 'right')"
                    >
                      <Icon name="arrowRight" :size="11" />
                    </button>
                    <button
                      class="git-mini-act"
                      :title="gt('gitOpenStandalone')"
                      :aria-label="gt('gitOpenStandalone')"
                      @click="openFileInStandalone(row.fileNode.file, defaultStandaloneKind(row.fileNode.file))"
                    >
                      <Icon name="textCompare" :size="11" />
                    </button>
                  </div>
                </div>
              </template>
              <div v-if="treeWindow.bottomPad > 0" :style="{ height: `${treeWindow.bottomPad}px` }" aria-hidden="true" />
            </div>

            <!-- FLAT LIST VIEW -->
            <div v-else class="git-flat-list" role="listbox">
              <div v-if="flatWindow.topPad > 0" :style="{ height: `${flatWindow.topPad}px` }" aria-hidden="true" />
              <div
                v-for="file in flatWindow.files"
                :key="`${file.oldPath || ''}:${file.path}`"
                class="git-file-row flat"
                role="option"
                tabindex="0"
                :aria-selected="activeFile?.path === file.path"
                :class="{ active: activeFile?.path === file.path }"
                :data-git-file="file.path"
                :style="useFlatVirtual ? { height: `${FLAT_ROW_H}px`, overflow: 'hidden' } : undefined"
                :title="file.oldPath ? `${file.oldPath} → ${file.path}` : file.path"
                @mouseenter="hoveredFilePath = file.path"
                @mouseleave="hoveredFilePath = hoveredFilePath === file.path ? null : hoveredFilePath"
                @focusin="hoveredFilePath = file.path"
                @click="selectFile(file)"
                @keydown.enter.prevent="selectFile(file)"
                @keydown.space.prevent="selectFile(file)"
                @dblclick="openFileInStandalone(file, defaultStandaloneKind(file))"
                @contextmenu="openContextMenu(file, $event)"
              >
                <span class="git-st-letter" :class="statusMeta(file).cls">
                  {{ statusMeta(file).code }}
                </span>
                <div class="git-flat-meta">
                  <div class="git-flat-top">
                    <span class="git-file-name" :class="statusMeta(file).nameCls">
                      {{ splitDirAndName(file.path).name }}
                    </span>
                    <span
                      v-if="file.isLfsPointer"
                      class="git-lfs-badge"
                      data-testid="git-lfs-badge"
                      :title="file.lfsOid ? `${t('git.adv.lfsPointer')} (${file.lfsOid.slice(0, 12)})` : t('git.adv.lfsPointer')"
                    >
                      {{ t('git.adv.lfsPointer') }}
                    </span>
                    <span
                      v-if="isComparingWorkingOrIndex && getFileStatusEntry(file)?.isStaged"
                      class="git-stage-badge staged"
                      :title="gt('gitStagedBadge')"
                    >
                      S
                    </span>
                    <span
                      v-if="
                        isComparingWorkingOrIndex &&
                        (getFileStatusEntry(file)?.hasUnstaged ||
                          getFileStatusEntry(file)?.isUntracked)
                      "
                      class="git-stage-badge unstaged"
                      :title="
                        getFileStatusEntry(file)?.isUntracked
                          ? gt('gitUntrackedBadge')
                          : gt('gitUnstagedBadge')
                      "
                    >
                      W
                    </span>
                    <span class="git-file-stats">
                      <template v-if="file.isBinary">
                        <span class="git-bin-tag">{{ isDocumentPath(file.path) ? 'DOC' : isImagePath(file.path) ? 'IMG' : 'BIN' }}</span>
                      </template>
                      <template v-else>
                        <span v-if="file.additions > 0" class="git-s-add">+{{ file.additions }}</span>
                        <span v-if="file.deletions > 0" class="git-s-del">-{{ file.deletions }}</span>
                      </template>
                    </span>
                  </div>
                  <div v-if="splitDirAndName(file.path).dir || file.oldPath" class="git-flat-dir mono">
                    <template v-if="file.oldPath">{{ file.oldPath }} → </template>
                    {{ splitDirAndName(file.path).dir }}
                  </div>
                </div>

                <div
                  v-if="hoveredFilePath === file.path || activeFile?.path === file.path"
                  class="git-row-hover-actions"
                  @click.stop
                >
                  <button
                    v-if="isFileConflicted(file)"
                    class="git-mini-act conflict"
                    :title="gt('gitResolveConflict')"
                    :aria-label="gt('gitResolveConflict')"
                    @click="resolveConflictFile(file.path)"
                  >
                    <Icon name="textMerge" :size="11" />
                  </button>
                  <button
                    v-if="isFileConflicted(file)"
                    class="git-mini-act stage"
                    :disabled="stagingConflictPath === file.path"
                    :title="t('gitMarkResolvedStage')"
                    :aria-label="t('gitMarkResolvedStage')"
                    @click="markConflictResolvedAndStage(file.path)"
                  >
                    <Icon name="check" :size="11" />
                  </button>
                  <button
                    v-if="canStageFile(file)"
                    class="git-mini-act stage"
                    :title="gt('gitStageFile')"
                    :aria-label="gt('gitStageFile')"
                    @click="requestStageAction(file, 'stage')"
                  >
                    <Icon name="plus" :size="11" />
                  </button>
                  <button
                    v-if="canUnstageFile(file)"
                    class="git-mini-act unstage"
                    :title="gt('gitUnstageFile')"
                    :aria-label="gt('gitUnstageFile')"
                    @click="requestStageAction(file, 'unstage')"
                  >
                    <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" aria-hidden="true">
                      <path d="M5 12h14" />
                    </svg>
                  </button>
                  <button
                    v-if="canCheckoutLeft(file)"
                    class="git-mini-act"
                    :title="`${gt('gitCheckoutLeft')} (${formatRefBadge(result.leftRef)})`"
                    :aria-label="gt('gitCheckoutLeft')"
                    @click="checkoutSide(file, 'left')"
                  >
                    <Icon name="arrowLeft" :size="11" />
                  </button>
                  <button
                    v-if="canCheckoutRight(file)"
                    class="git-mini-act"
                    :title="`${gt('gitCheckoutRight')} (${formatRefBadge(result.rightRef)})`"
                    :aria-label="gt('gitCheckoutRight')"
                    @click="checkoutSide(file, 'right')"
                  >
                    <Icon name="arrowRight" :size="11" />
                  </button>
                  <button
                    class="git-mini-act"
                    :title="gt('gitOpenStandalone')"
                    :aria-label="gt('gitOpenStandalone')"
                    @click="openFileInStandalone(file, defaultStandaloneKind(file))"
                  >
                    <Icon name="textCompare" :size="11" />
                  </button>
                </div>
              </div>
              <div v-if="flatWindow.bottomPad > 0" :style="{ height: `${flatWindow.bottomPad}px` }" aria-hidden="true" />
            </div>
          </div>

          <!-- Commit Staged Changes Panel -->
          <div class="git-commit-panel" data-testid="git-commit-panel">
            <div class="git-commit-head">
              <span class="git-commit-title">{{ t('git.adv.commitTitle') }}</span>
              <span v-if="stagedFilesCount > 0" class="stat-pill green">{{ stagedFilesCount }}</span>
            </div>
            <textarea
              v-model="commitMessage"
              class="git-commit-textarea"
              data-testid="git-commit-message"
              rows="2"
              :placeholder="t('git.adv.commitPlaceholder')"
              @keydown.ctrl.enter.prevent="handleCommitStaged"
              @keydown.meta.enter.prevent="handleCommitStaged"
            />
            <div class="git-commit-footer">
              <label class="git-check-opt">
                <input
                  v-model="commitAmend"
                  type="checkbox"
                  data-testid="git-commit-amend"
                />
                <span>{{ t('git.adv.amendCommit') }}</span>
              </label>
              <button
                type="button"
                class="btn sm primary"
                data-testid="btn-git-commit"
                :disabled="commitBusy || !commitMessage.trim()"
                @click="handleCommitStaged"
              >
                <Icon name="check" :size="12" />
                {{ t('git.adv.commitBtn') }}
              </button>
            </div>
          </div>
        </template>

        <!-- TAB 2: COMMIT HISTORY (with Backend Message / Author / Hash Search) -->
        <template v-else>
          <div class="git-sidebar-controls">
            <div v-if="result.commits.length > 0" class="git-ctrl-row">
              <div class="git-seg-group full">
                <button
                  class="git-seg-btn"
                  :class="{ active: commitScope === 'range' }"
                  @click="commitScope = 'range'"
                >
                  {{ gt('gitScopeRange') }} ({{ result.commits.length }})
                </button>
                <button
                  class="git-seg-btn"
                  :class="{ active: commitScope === 'repo' }"
                  @click="commitScope = 'repo'"
                >
                  {{ gt('gitScopeRepo') }} ({{ repoInfo.commits.length }})
                </button>
              </div>
            </div>

            <div class="git-search-box">
              <Icon name="search" :size="12" class="git-search-icon" />
              <input
                v-model="commitSearchQuery"
                class="input mono git-search-input"
                :placeholder="gt('gitSearchCommits')"
                @keydown.enter="submitCommitSearchNow"
              />
              <button
                v-if="commitSearchQuery"
                class="git-search-clear"
                :title="gt('gitClearFilter')"
                :aria-label="gt('gitClearFilter')"
                @click="commitSearchQuery = ''"
              >
                <Icon name="close" :size="11" />
              </button>
            </div>

            <div class="git-commit-search-meta">
              <label v-if="commitScope === 'repo'" class="git-check-opt">
                <input
                  type="checkbox"
                  :checked="searchAllBranches"
                  @change="toggleSearchAllBranches"
                />
                <span>{{ gt('gitAllBranchesSearch') }}</span>
              </label>
              <button
                v-else-if="commitSearchQuery.trim()"
                class="git-scb-link"
                @click="searchInFullRepoHistory"
              >
                {{ gt('gitSearchFullRepo') }} →
              </button>
              <button
                type="button"
                class="git-scb-link"
                @click="toggleCommitGraph"
              >
                {{ showCommitGraph ? tr('隐藏拓扑图', 'Hide Graph') : tr('拓扑图', 'Graph') }}
              </button>
              <span v-if="commitSearchLoading" class="git-search-status">
                {{ gt('gitSearchingCommits') }}
              </span>
              <span
                v-else-if="commitSearchQuery.trim() && commitScope === 'repo' && commitSearchResults !== null"
                class="git-search-status"
              >
                {{
                  commitSearchFromBackend
                    ? t('msg.git.commitsFound', { count: filteredCommits.length })
                    : t('msg.git.localCommitMatches', { count: filteredCommits.length })
                }}
              </span>
            </div>
            <div v-if="commitSearchError" class="git-search-err">
              {{ commitSearchError }}
            </div>
          </div>

          <div class="git-sidebar-scroll">
            <div v-if="commitSearchLoading && filteredCommits.length === 0" class="git-sidebar-empty">
              {{ gt('gitSearchingCommits') }}
            </div>
            <div v-else-if="filteredCommits.length === 0" class="git-sidebar-empty">
              <div>{{ gt('gitNoMatchedCommits') }}</div>
              <button
                v-if="commitScope === 'range' && commitSearchQuery.trim()"
                class="btn sm"
                @click="searchInFullRepoHistory"
              >
                <Icon name="search" :size="12" />
                {{ gt('gitSearchFullRepo') }}
              </button>
            </div>
            <div v-else class="git-commit-list">
              <div
                v-for="c in filteredCommits"
                :key="c.hash"
                class="git-commit-card"
                role="button"
                tabindex="0"
                :class="{ active: activeCommit?.hash === c.hash }"
                @click="inspectSingleCommit(c)"
                @keydown.enter.prevent="inspectSingleCommit(c)"
                @keydown.space.prevent="inspectSingleCommit(c)"
              >
                <div class="git-cc-top">
                  <span class="git-cc-sha mono">{{ c.shortHash }}</span>
                  <span class="git-cc-date mono">{{ c.date }}</span>
                </div>
                <div class="git-cc-subj" :title="c.subject">{{ c.subject }}</div>
                <div class="git-cc-bottom">
                  <span class="git-cc-author">{{ c.author }}</span>
                  <div class="git-cc-actions" @click.stop>
                    <button class="git-cc-btn" @click="setCommitAsRef(c, 'left')">{{ gt('gitSetLeft') }}</button>
                    <button class="git-cc-btn" @click="setCommitAsRef(c, 'right')">{{ gt('gitSetRight') }}</button>
                    <button
                      type="button"
                      class="git-cc-btn git-cc-cherry"
                      data-testid="btn-git-cherry-pick"
                      :disabled="cherryPickBusyHash !== null"
                      :title="tr('将此提交拣选 (Cherry-Pick) 应用到当前分支', 'Cherry-pick this commit onto current branch')"
                      @click="handleCherryPick(c)"
                    >
                      {{ cherryPickBusyHash === c.hash ? gt('gitLoading') : tr('拣选', 'Cherry-Pick') }}
                    </button>
                  </div>
                </div>
              </div>
            </div>
          </div>
        </template>
      </aside>

      <!-- DRAGGABLE VERTICAL RESIZER DIVIDER -->
      <div
        class="git-splitter"
        :class="{ active: isResizing }"
        :title="gt('gitSplitterTip')"
        @pointerdown="startResizeSidebar"
        @dblclick="resetSidebarWidth"
      />

      <!-- RIGHT MAIN STAGE: Commit Graph + Embedded Diff Pane + Binary/Image Card + Per-File History Drawer -->
      <section class="git-right-stage">
        <!-- Interactive Multi-Lane Commit Topology Graph Panel -->
        <GitCommitGraph
          v-if="showCommitGraph"
          :commits="graphCommits"
          :selected-base="result.requestedLeftRef || result.leftRef"
          :selected-target="result.rightRef"
          :active-commit-hash="activeCommit?.hash"
          :expanded="commitGraphExpanded"
          @select-commit="handleCommitGraphSelect"
          @compare-pair="handleCommitGraphComparePair"
          @toggle-expand="commitGraphExpanded = !commitGraphExpanded"
          @close="showCommitGraph = false; commitGraphExpanded = false"
        />

        <template v-if="!showCommitGraph || !commitGraphExpanded">
        <!-- Historical File Snapshot Strip (when clicking a commit inside Per-File History) -->
        <div v-if="historySnapshot && activeFile" class="git-snapshot-bar">
          <div class="git-snapshot-info">
            <span class="side-pill left">{{ gt('gitHistorySnapshotTag') }}</span>
            <span class="mono git-snap-sha">{{ historySnapshot.shortHash }}</span>
            <span class="git-snap-subj">{{ historySnapshot.subject }}</span>
            <span class="git-snap-meta">{{ historySnapshot.author }} · {{ historySnapshot.date }}</span>
          </div>
          <div class="git-snapshot-actions">
            <button class="btn sm" @click="openFileAtRevision(historySnapshot, activeFile.path)">
              <Icon name="file" :size="12" />
              {{ gt('gitOpenAtRevision') }}
            </button>
            <button class="btn sm" @click="inspectSingleCommit(historySnapshot)">
              <Icon name="gitBranch" :size="12" />
              {{ gt('gitInspectFullCommit') }}
            </button>
            <button class="btn primary sm" @click="clearHistorySnapshot">
              <Icon name="arrowLeft" :size="12" />
              {{ gt('gitExitHistorySnapshot') }}
            </button>
          </div>
        </div>

        <!-- Inline Conflict Callout Bar when active file is conflicted -->
        <div v-else-if="activeFile && isFileConflicted(activeFile)" class="git-inline-conflict-bar">
          <span>
            ⚠
            {{ t('msg.git.fileHasConflicts', { path: activeFile.path }) }}
          </span>
          <div class="git-inline-conflict-actions">
            <button
              class="btn sm git-conflict-btn"
              :disabled="resolvingConflictPath === activeFile.path"
              @click="resolveConflictFile(activeFile.path)"
            >
              <Icon name="textMerge" :size="12" />
              {{ gt('gitResolveConflict') }}
            </button>
            <button
              class="btn sm git-stage-btn"
              data-testid="btn-git-mark-resolved-inline"
              :disabled="stagingConflictPath === activeFile.path"
              @click="markConflictResolvedAndStage(activeFile.path)"
            >
              <Icon name="check" :size="12" />
              {{ stagingConflictPath === activeFile.path ? gt('gitLoading') : t('gitMarkResolvedStage') }}
            </button>
          </div>
        </div>

        <!-- Compact Single-File Stage / Unstage Strip (only when working with Working Tree / Index) -->
        <div
          v-else-if="
            activeFile &&
            isComparingWorkingOrIndex &&
            (canStageFile(activeFile) || canUnstageFile(activeFile))
          "
          class="git-stage-bar"
        >
          <div class="git-stage-bar-info">
            <span class="mono git-stage-bar-path" :title="activeFile.path">{{ activeFile.path }}</span>
            <span
              v-if="getFileStatusEntry(activeFile)?.isStaged"
              class="git-stage-pill staged"
            >
              {{ gt('gitStagedBadge') }}
            </span>
            <span
              v-if="getFileStatusEntry(activeFile)?.isUntracked"
              class="git-stage-pill unstaged"
            >
              {{ gt('gitUntrackedBadge') }}
            </span>
            <span
              v-else-if="getFileStatusEntry(activeFile)?.hasUnstaged"
              class="git-stage-pill unstaged"
            >
              {{ gt('gitUnstagedBadge') }}
            </span>
          </div>
          <div class="git-stage-bar-actions">
            <button
              v-if="canStageFile(activeFile)"
              class="btn sm git-stage-btn"
              @click="requestStageAction(activeFile, 'stage')"
            >
              <Icon name="plus" :size="11" />
              {{ gt('gitStageFile') }}
            </button>
            <button
              v-if="canUnstageFile(activeFile)"
              class="btn sm git-unstage-btn"
              @click="requestStageAction(activeFile, 'unstage')"
            >
              <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" aria-hidden="true">
                <path d="M5 12h14" />
              </svg>
              {{ gt('gitUnstageFile') }}
            </button>
          </div>
        </div>

        <!-- Per-Hunk Stage / Unstage Strip -->
        <div
          v-if="
            activeFile &&
            !isActiveFileBinary &&
            isComparingWorkingOrIndex &&
            activeFileHunks.length > 0 &&
            (canStageActiveHunk || canUnstageActiveHunk)
          "
          class="git-hunks-strip"
          data-testid="git-hunks-strip"
        >
          <div v-for="(hunk, hIdx) in activeFileHunks" :key="`${hIdx}-${hunk.header}`" class="git-hunk-chip">
            <span class="mono git-hunk-range">#{{ hIdx + 1 }} @@ -{{ hunk.oldStart }},{{ hunk.oldCount }} +{{ hunk.newStart }},{{ hunk.newCount }} @@</span>
            <button
              v-if="canStageActiveHunk"
              type="button"
              class="btn sm git-stage-btn"
              data-testid="btn-git-stage-hunk"
              :disabled="hunkBusyIdx !== null"
              @click="handleStageOrUnstageHunk(hunk, hIdx, false)"
            >
              {{ t('git.adv.stageHunk') }}
            </button>
            <button
              v-if="canUnstageActiveHunk"
              type="button"
              class="btn sm git-unstage-btn"
              data-testid="btn-git-unstage-hunk"
              :disabled="hunkBusyIdx !== null"
              @click="handleStageOrUnstageHunk(hunk, hIdx, true)"
            >
              {{ t('git.adv.unstageHunk') }}
            </button>
          </div>
        </div>

        <!-- Primary Diff Viewport -->
        <div class="git-diff-host">
          <!-- No file selected -->
          <div v-if="!activeFile" class="empty-state">
            <Icon name="gitCompare" :size="40" />
            <div style="font-size: 13.5px; font-weight: 600">
              {{ result.files.length === 0 ? gt('gitNoChanges') : gt('gitSelectFileHint') }}
            </div>
            <div style="font-size: 12px; color: var(--text-muted)">
              {{ gt('gitEmptyStageSub') }}
            </div>
          </div>

          <!-- Load Error -->
          <div v-else-if="diffPaneError" class="empty-state">
            <div style="color: var(--diff-red); font-weight: 600">{{ gt('gitLoadDiffFailed') }}</div>
            <div class="mono" style="font-size: 11.5px; max-width: 560px; word-break: break-all">
              {{ diffPaneError }}
            </div>
            <button class="btn sm" @click="selectFile(activeFile, { skipDirtyCheck: true })">
              <Icon name="refresh" :size="12" />
              {{ gt('gitRetry') }}
            </button>
          </div>

          <!-- Binary / Image Dedicated Action Card -->
          <div v-else-if="isActiveFileBinary" class="git-binary-stage">
            <div class="git-binary-topbar">
              <div class="git-binary-title">
                <span class="git-st-letter" :class="statusMeta(activeFile).cls">
                  {{ statusMeta(activeFile).code }}
                </span>
                <span class="mono" style="font-weight: 600">{{ activeFile.path }}</span>
                <span class="stat-pill">{{ activeFileIndex + 1 }} / {{ orderedVisibleFiles.length }}</span>
              </div>
              <div class="git-binary-nav">
                <button
                  class="btn sm"
                  :disabled="orderedVisibleFiles.length <= 1"
                  :title="gt('gitPrevFileTip')"
                  :aria-label="gt('gitPrevFileTip')"
                  @click="navigateFile(-1)"
                >
                  <Icon name="arrowLeft" :size="12" />
                </button>
                <button
                  class="btn sm"
                  :disabled="orderedVisibleFiles.length <= 1"
                  :title="gt('gitNextFileTip')"
                  :aria-label="gt('gitNextFileTip')"
                  @click="navigateFile(1)"
                >
                  <Icon name="arrowRight" :size="12" />
                </button>
                <button
                  class="btn sm"
                  :class="{ active: showFileHistory }"
                  @click="toggleFileHistory"
                >
                  <Icon name="gitBranch" :size="12" />
                  {{ gt('gitFileHistory') }}
                </button>
              </div>
            </div>

            <div class="git-binary-center">
              <div class="git-binary-card">
                <div class="git-binary-icon" :class="{ image: isActiveFileImage }">
                  <Icon :name="isActiveFileImage ? 'pictureCompare' : 'hexCompare'" :size="36" />
                </div>
                <div class="git-binary-name mono">{{ basename(activeFile.path) }}</div>
                <span v-if="activeFile.isLfsPointer" class="git-lfs-badge" data-testid="git-lfs-badge">
                  {{ t('git.adv.lfsPointer') }}
                </span>
                <div class="git-binary-path mono">{{ activeFile.path }}</div>
                <div class="git-binary-refs">
                  <span class="side-pill left">{{ formatRefBadge(historySnapshot ? `${historySnapshot.shortHash}^` : result.leftRef) }}</span>
                  <span style="color: var(--text-muted)">⇄</span>
                  <span class="side-pill right">{{ formatRefBadge(historySnapshot ? historySnapshot.shortHash : result.rightRef) }}</span>
                  <span v-if="activeLeftDoc?.byteSize != null" class="stat-pill">
                    {{ tr('左', 'L') }} {{ formatBytes(activeLeftDoc.byteSize) }}
                  </span>
                  <span v-if="activeRightDoc?.byteSize != null" class="stat-pill">
                    {{ tr('右', 'R') }} {{ formatBytes(activeRightDoc.byteSize) }}
                  </span>
                </div>
                <div class="git-binary-desc">
                  {{ isActiveFileImage ? gt('gitImageNotice') : gt('gitBinaryNotice') }}
                </div>
                <div class="git-binary-actions">
                  <button
                    v-if="isActiveFileImage"
                    class="btn primary"
                    @click="openFileInStandalone(activeFile, 'pictureCompare')"
                  >
                    <Icon name="pictureCompare" :size="14" />
                    {{ gt('gitOpenPicture') }}
                  </button>
                  <button
                    class="btn"
                    :class="{ primary: !isActiveFileImage }"
                    @click="openFileInStandalone(activeFile, 'hexCompare')"
                  >
                    <Icon name="hexCompare" :size="14" />
                    {{ gt('gitOpenHex') }}
                  </button>
                  <button
                    v-if="result && !result.repoRoot.startsWith('demo://')"
                    class="btn ghost"
                    @click="revealFileOnDisk(activeFile)"
                  >
                    <Icon name="folder" :size="14" />
                    {{ t('openInExplorer') }}
                  </button>
                </div>
              </div>
            </div>
          </div>

          <!-- Embedded IntelliJ IDEA Diff Pane -->
          <template v-else>
            <div v-if="isActiveDocExtracted && activeFile" class="git-doc-extract-bar" role="status">
              <span class="stat-pill blue">{{ t('fcExtractedBodyBadge') }}</span>
              <span>{{ t('gitDocExtractedNotice') }}</span>
              <button
                type="button"
                class="btn xs"
                style="margin-left: auto"
                @click="openFileInStandalone(activeFile, 'hexCompare')"
              >
                <Icon name="hexCompare" :size="12" />
                {{ gt('gitOpenHex') }}
              </button>
            </div>
            <IdeaDiffPane
              style="flex: 1; min-height: 0"
              :left-text="activeLeftText"
              :right-text="editableRightText"
              :left-label="activeLeftLabel"
              :right-label="activeRightLabel"
              :language="activeLanguage"
              :right-editable="isRightEditable"
              :right-dirty="rightDirty"
              :blame-lines="blameLines"
              :show-blame="showBlame"
              :show-history="showFileHistory"
              :loading="diffPaneLoading || blameLoading"
              :file-index="activeFileIndex >= 0 ? activeFileIndex : undefined"
              :total-files="orderedVisibleFiles.length"
              @update:right-text="handleRightTextChange"
              @save-right="handleSaveRightWorkingTree"
              @prev-file="navigateFile(-1)"
              @next-file="navigateFile(1)"
              @open-external="openActiveFileExternal"
              @toggle-blame="toggleBlame"
              @toggle-history="toggleFileHistory"
            />
          </template>
        </div>

        <!-- Per-File Commit History Drawer (Collapsible Bottom Dock) -->
        <div v-if="showFileHistory && activeFile" class="git-history-drawer">
          <div class="git-history-header">
            <div class="git-history-title">
              <Icon name="gitBranch" :size="13" />
              <span>{{ gt('gitFileHistory') }}</span>
              <span class="mono git-history-file">{{ activeFile.path }}</span>
              <span class="stat-pill">{{ fileHistory.length }}</span>
            </div>
            <div style="display: flex; align-items: center; gap: 6px">
              <button
                v-if="historySnapshot"
                class="btn sm"
                @click="clearHistorySnapshot"
              >
                {{ gt('gitExitHistorySnapshot') }}
              </button>
              <button
                class="btn ghost sm"
                :title="t('refresh')"
                :aria-label="t('refresh')"
                @click="loadFileHistory(activeFile.path)"
              >
                <Icon name="refresh" :size="12" />
              </button>
              <button
                class="btn ghost sm"
                :title="t('close')"
                :aria-label="t('close')"
                @click="showFileHistory = false"
              >
                <Icon name="close" :size="12" />
              </button>
            </div>
          </div>

          <div v-if="fileHistoryLoading" class="git-history-empty">
            {{ t('msg.git.loadingFileHistory', { path: activeFile.path }) }}
          </div>
          <div v-else-if="fileHistoryError" class="git-history-empty" style="color: var(--diff-red)">
            {{ fileHistoryError }}
          </div>
          <div v-else-if="fileHistory.length === 0" class="git-history-empty">
            {{ gt('gitNoFileHistory') }}
          </div>
          <div v-else class="git-history-list">
            <div
              v-for="c in fileHistory"
              :key="c.hash"
              class="git-history-row"
              role="button"
              tabindex="0"
              :class="{ active: historySnapshot?.hash === c.hash }"
              @click="previewFileAtHistoryCommit(c)"
              @keydown.enter.prevent="previewFileAtHistoryCommit(c)"
              @keydown.space.prevent="previewFileAtHistoryCommit(c)"
            >
              <span class="git-h-sha mono">{{ c.shortHash }}</span>
              <span class="git-h-subj" :title="c.subject">{{ c.subject }}</span>
              <span class="git-h-author">{{ c.author }}</span>
              <span class="git-h-date mono">{{ c.date }}</span>
              <div class="git-h-actions" @click.stop>
                <button class="btn ghost sm" @click="openFileAtRevision(c, activeFile.path)">
                  <Icon name="file" :size="11" />
                  {{ gt('gitOpenAtRevision') }}
                </button>
                <button class="btn ghost sm" @click="previewFileAtHistoryCommit(c)">
                  {{ gt('gitViewFileDiff') }}
                </button>
                <button class="btn ghost sm" @click="inspectSingleCommit(c)">
                  {{ gt('gitInspectFullCommit') }}
                </button>
                <button
                  type="button"
                  class="btn ghost sm"
                  data-testid="btn-git-history-cherry-pick"
                  :disabled="cherryPickBusyHash !== null"
                  @click="handleCherryPick(c)"
                >
                  {{ tr('拣选', 'Cherry-Pick') }}
                </button>
              </div>
            </div>
          </div>
        </div>
        </template>
      </section>
    </div>

    <!-- Empty Onboarding State -->
    <div v-else class="empty-state">
      <Icon name="gitCompare" :size="48" />
      <div style="font-size: 14.5px; font-weight: 600">{{ gt('gitCompare') }}</div>
      <div style="max-width: 540px; line-height: 1.55">{{ gt('gitSelectRepoHint') }}</div>
      <button class="btn primary" style="margin-top: 6px" @click="browseRepo">
        <Icon name="folder" :size="14" />
        {{ t('browse') }}
      </button>
    </div>

    <!-- Context Menu -->
    <div
      v-if="ctxMenu && result"
      class="git-ctx-menu"
      :style="{ left: `${ctxMenu.x}px`, top: `${ctxMenu.y}px` }"
      @click.stop
    >
      <button
        class="git-ctx-item"
        @click="openFileInStandalone(ctxMenu.file, 'textCompare'); ctxMenu = null"
      >
        <Icon name="textCompare" :size="13" />
        {{ gt('gitOpenStandalone') }}
      </button>
      <button
        v-if="isImagePath(ctxMenu.file.path)"
        class="git-ctx-item"
        @click="openFileInStandalone(ctxMenu.file, 'pictureCompare'); ctxMenu = null"
      >
        <Icon name="pictureCompare" :size="13" />
        {{ gt('gitOpenPicture') }}
      </button>
      <button
        v-if="ctxMenu.file.isBinary"
        class="git-ctx-item"
        @click="openFileInStandalone(ctxMenu.file, 'hexCompare'); ctxMenu = null"
      >
        <Icon name="hexCompare" :size="13" />
        {{ gt('gitOpenHex') }}
      </button>
      <button
        v-if="isFileConflicted(ctxMenu.file)"
        class="git-ctx-item conflict"
        @click="resolveConflictFile(ctxMenu.file.path); ctxMenu = null"
      >
        <Icon name="textMerge" :size="13" />
        {{ gt('gitResolveConflict') }}
      </button>
      <button
        v-if="isFileConflicted(ctxMenu.file)"
        class="git-ctx-item"
        :disabled="stagingConflictPath === ctxMenu.file.path"
        @click="markConflictResolvedAndStage(ctxMenu.file.path)"
      >
        <Icon name="check" :size="13" />
        {{ t('gitMarkResolvedStage') }}
      </button>
      <template v-if="canStageFile(ctxMenu.file) || canUnstageFile(ctxMenu.file)">
        <div class="git-ctx-sep" />
        <button
          v-if="canStageFile(ctxMenu.file)"
          class="git-ctx-item"
          @click="requestStageAction(ctxMenu.file, 'stage')"
        >
          <Icon name="plus" :size="13" />
          {{ gt('gitStageFile') }}
        </button>
        <button
          v-if="canUnstageFile(ctxMenu.file)"
          class="git-ctx-item"
          @click="requestStageAction(ctxMenu.file, 'unstage')"
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true">
            <path d="M5 12h14" />
          </svg>
          {{ gt('gitUnstageFile') }}
        </button>
      </template>
      <div class="git-ctx-sep" />
      <button
        class="git-ctx-item"
        :disabled="!canCheckoutLeft(ctxMenu.file)"
        @click="checkoutSide(ctxMenu.file, 'left'); ctxMenu = null"
      >
        <Icon name="arrowLeft" :size="13" />
        {{ gt('gitCheckoutLeft') }} ({{ formatRefBadge(result.leftRef) }})
      </button>
      <button
        class="git-ctx-item"
        :disabled="!canCheckoutRight(ctxMenu.file)"
        @click="checkoutSide(ctxMenu.file, 'right'); ctxMenu = null"
      >
        <Icon name="arrowRight" :size="13" />
        {{ gt('gitCheckoutRight') }} ({{ formatRefBadge(result.rightRef) }})
      </button>
      <div class="git-ctx-sep" />
      <button
        class="git-ctx-item"
        @click="openFileHistoryFor(ctxMenu.file)"
      >
        <Icon name="gitBranch" :size="13" />
        {{ gt('gitFileHistory') }}
      </button>
      <button
        class="git-ctx-item"
        @click="copyFilePath(ctxMenu.file.path); ctxMenu = null"
      >
        <Icon name="copy" :size="13" />
        {{ gt('gitCopyPath') }}
      </button>
      <button
        v-if="result && !result.repoRoot.startsWith('demo://')"
        class="git-ctx-item"
        @click="revealFileOnDisk(ctxMenu.file); ctxMenu = null"
      >
        <Icon name="folder" :size="13" />
        {{ t('openInExplorer') }}
      </button>
    </div>

    <!-- Single-File Stage / Unstage Confirmation Modal -->
    <div
      v-if="stageConfirm"
      class="modal-backdrop"
      @mousedown.self="cancelStageAction"
    >
      <div class="modal-card" style="width: 500px" role="dialog" aria-modal="true">
        <div class="modal-header">
          <div style="display: flex; align-items: center; gap: 8px">
            <Icon :name="stageConfirm.action === 'stage' ? 'plus' : 'gitBranch'" :size="15" />
            <span>
              {{
                stageConfirm.action === 'stage'
                  ? gt('gitStageConfirmTitle')
                  : gt('gitUnstageConfirmTitle')
              }}
            </span>
          </div>
          <button
            class="btn ghost sm"
            :disabled="stageConfirm.busy"
            :aria-label="t('close')"
            @click="cancelStageAction"
          >
            <Icon name="close" :size="13" />
          </button>
        </div>
        <div class="modal-body" style="display: flex; flex-direction: column; gap: 10px">
          <div style="color: var(--text-secondary); line-height: 1.5">
            {{
              stageConfirm.action === 'stage'
                ? gt('gitStageConfirmDesc')
                : gt('gitUnstageConfirmDesc')
            }}
          </div>
          <div class="git-stage-confirm-file mono">{{ stageConfirm.file.path }}</div>
          <pre class="git-stage-confirm-cmd">{{
            stageConfirm.action === 'stage'
              ? `git add -- "${stageConfirm.file.path}"`
              : `git restore --staged -- "${stageConfirm.file.path}"`
          }}</pre>
          <div
            v-if="
              stageConfirm.action === 'stage' &&
              rightDirty &&
              activeFile?.path === stageConfirm.file.path
            "
            class="git-stage-confirm-warn"
          >
            ⚠ {{ gt('gitStageUnsavedWarn') }}
          </div>
        </div>
        <div class="modal-footer">
          <button class="btn ghost" :disabled="stageConfirm.busy" @click="cancelStageAction">
            {{ gt('gitCancel') }}
          </button>
          <button
            class="btn primary"
            :disabled="stageConfirm.busy"
            @click="confirmStageAction"
          >
            <Icon name="check" :size="13" />
            {{
              stageConfirm.busy
                ? gt('gitLoading')
                : stageConfirm.action === 'stage'
                  ? gt('gitConfirmStageBtn')
                  : gt('gitConfirmUnstageBtn')
            }}
          </button>
        </div>
      </div>
    </div>

    <!-- File Revision Viewer Modal ("Open File at Any Revision") -->
    <div
      v-if="revisionViewer"
      class="modal-backdrop"
      @mousedown.self="closeRevisionViewer"
    >
      <div class="modal-card git-rev-modal" role="dialog" aria-modal="true">
        <div class="modal-header">
          <div class="git-rev-head-left">
            <Icon name="file" :size="15" />
            <span>{{ gt('gitRevisionViewerTitle') }}</span>
            <span class="git-cc-sha mono">{{ revisionViewer.commit.shortHash }}</span>
            <span class="mono git-rev-path" :title="revisionViewer.resolvedPath">
              {{ revisionViewer.resolvedPath }}
            </span>
          </div>
          <button
            class="btn ghost sm"
            :aria-label="t('close')"
            @click="closeRevisionViewer"
          >
            <Icon name="close" :size="13" />
          </button>
        </div>

        <div class="git-rev-commit-strip">
          <span class="git-rev-subj" :title="revisionViewer.commit.subject">
            {{ revisionViewer.commit.subject }}
          </span>
          <span class="git-rev-meta">
            {{ revisionViewer.commit.author }} · {{ revisionViewer.commit.date }}
          </span>
        </div>

        <div class="git-rev-toolbar">
          <div class="git-rev-pills">
            <span class="stat-pill blue">{{ gt('gitRevisionReadOnly') }}</span>
            <template v-if="revisionViewer.doc">
              <span class="stat-pill mono">{{ revisionViewer.doc.encoding }}</span>
              <span class="stat-pill mono">{{ revisionViewer.doc.lineEnding }}</span>
              <span class="stat-pill mono">
                {{ revisionViewer.doc.lineCount }} {{ tr('行', 'lines') }}
              </span>
              <span class="stat-pill mono">{{ formatBytes(revisionViewer.doc.byteSize) }}</span>
            </template>
          </div>

          <div class="git-rev-tools">
            <div
              v-if="revisionViewer.doc && !revisionViewer.doc.isBinary && revisionViewer.doc.content"
              class="git-search-box git-rev-search"
            >
              <Icon name="search" :size="11" class="git-search-icon" />
              <input
                v-model="revisionSearch"
                class="input mono git-search-input"
                :placeholder="gt('gitRevisionFindPlaceholder')"
              />
              <span v-if="revisionSearch.trim()" class="git-rev-match-cnt mono">
                {{ revisionMatchCount }}
              </span>
            </div>
            <label class="git-check-opt">
              <input v-model="revisionWrap" type="checkbox" />
              <span>{{ gt('gitRevisionWrap') }}</span>
            </label>
          </div>
        </div>

        <div ref="revBodyRef" class="git-rev-body" @scroll.passive="onRevBodyScroll">
          <div v-if="revisionViewer.loading" class="git-history-empty">
            {{ gt('gitLoading') }}
          </div>
          <div v-else-if="revisionViewer.error" class="git-history-empty" style="color: var(--diff-red)">
            {{ revisionViewer.error }}
          </div>
          <div v-else-if="revisionViewer.doc?.isBinary" class="git-history-empty">
            {{ gt('gitRevisionBinary') }}
          </div>
          <div v-else-if="!revisionViewer.doc?.content" class="git-history-empty">
            {{ gt('gitRevisionEmpty') }}
          </div>
          <div v-else class="git-rev-viewer mono" :class="{ wrap: revisionWrap }">
            <div v-if="revisionWindow.topPad > 0" :style="{ height: `${revisionWindow.topPad}px` }" aria-hidden="true" />
            <div
              v-for="line in revisionWindow.rows"
              :key="line.lineNo"
              class="git-rev-line"
              :style="useRevisionVirtual ? { height: `${REV_LINE_H}px`, lineHeight: `${REV_LINE_H}px` } : undefined"
            >
              <span class="git-rev-ln">{{ line.lineNo }}</span>
              <span class="git-rev-code">
                <template v-for="(seg, idx) in line.segments" :key="idx">
                  <mark v-if="seg.match" class="git-rev-mark">{{ seg.text }}</mark>
                  <template v-else>{{ seg.text }}</template>
                </template>
              </span>
            </div>
            <div v-if="revisionWindow.bottomPad > 0" :style="{ height: `${revisionWindow.bottomPad}px` }" aria-hidden="true" />
          </div>
        </div>

        <div class="modal-footer">
          <button
            class="btn"
            :disabled="!revisionViewer.doc || revisionViewer.doc.isBinary"
            @click="copyRevisionContent"
          >
            <Icon name="copy" :size="13" />
            {{ gt('gitRevisionCopyAll') }}
          </button>
          <button class="btn" @click="compareRevisionWithWorkingTree">
            <Icon name="textCompare" :size="13" />
            {{ gt('gitRevisionCompareWt') }}
          </button>
          <button class="btn" @click="restoreRevisionToWorkingTree">
            <Icon name="arrowLeft" :size="13" />
            {{ gt('gitRevisionRestore') }}
          </button>
          <div style="flex: 1" />
          <button class="btn primary" @click="closeRevisionViewer">{{ t('close') }}</button>
        </div>
      </div>
    </div>

    <!-- Git Difftool / Mergetool Setup Modal -->
    <div
      v-if="showDifftoolModal"
      class="modal-backdrop"
      @mousedown.self="showDifftoolModal = false"
    >
      <div class="modal-card" style="width: 620px" role="dialog" aria-modal="true">
        <div class="modal-header">
          <div style="display: flex; align-items: center; gap: 8px">
            <Icon name="settings" :size="15" />
            <span>{{ gt('gitDifftoolTitle') }}</span>
          </div>
          <button
            class="btn ghost sm"
            :aria-label="t('close')"
            @click="showDifftoolModal = false"
          >
            <Icon name="close" :size="13" />
          </button>
        </div>
        <div class="modal-body" style="display: flex; flex-direction: column; gap: 12px">
          <div style="color: var(--text-secondary); line-height: 1.55">
            {{ gt('gitDifftoolDesc') }}
          </div>
          <div style="display: flex; flex-direction: column; gap: 5px">
            <label style="font-size: 11.5px; color: var(--text-secondary)">
              {{ gt('gitDifftoolExeLabel') }}
            </label>
            <input
              v-model="difftoolExeInput"
              class="input mono"
              :placeholder="gt('gitDifftoolExePlaceholder')"
            />
          </div>
          <pre class="git-cmd-preview">{{ difftoolOutput || manualDifftoolCommands }}</pre>
        </div>
        <div class="modal-footer">
          <button class="btn" @click="copyDifftoolCommands">{{ gt('gitCopyCmds') }}</button>
          <button class="btn primary" :disabled="difftoolBusy" @click="applyGitDifftool">
            <Icon name="check" :size="13" />
            {{ gt('gitDifftoolApply') }}
          </button>
          <button class="btn ghost" @click="showDifftoolModal = false">{{ t('close') }}</button>
        </div>
      </div>
    </div>

    <!-- v1.12.0 Git Advanced Workbench Modal (statically imported) -->
    <GitAdvancedModal
      v-if="showAdvancedModal"
      :repo-path="repoInfo?.repoRoot || repoInput"
      :current-branch="repoInfo?.currentBranch"
      :latest-commit-subject="repoInfo?.commits?.[0]?.subject"
      @close="showAdvancedModal = false"
      @repo-mutated="handleBranchBarRepoMutated({ clearDirty: true })"
      @diff-refs="handleAdvancedDiffRefs"
      @switch-worktree="handleSwitchWorktree"
      @open-patch="openExternalPatchViewer"
      @notify="(msg, lv) => emit('notify', msg, lv)"
    />

    <!-- Unified Patch Viewer Modal (for fetched Online PR / SVN Diff patches) -->
    <div
      v-if="externalPatchViewer"
      class="modal-backdrop"
      data-testid="git-external-patch-modal"
      @mousedown.self="externalPatchViewer = null"
    >
      <div class="modal-card git-patch-modal" role="dialog" aria-modal="true" :aria-label="externalPatchViewer.title">
        <div class="modal-header">
          <div class="git-rev-head-left">
            <Icon name="patchApply" :size="15" />
            <strong>{{ externalPatchViewer.title }}</strong>
            <span class="stat-pill blue">{{ externalPatchViewer.files.length }} {{ tr('文件', 'files') }}</span>
          </div>
          <button
            type="button"
            class="btn ghost sm"
            :aria-label="t('close')"
            @click="externalPatchViewer = null"
          >
            <Icon name="close" :size="13" />
          </button>
        </div>
        <div class="git-patch-body">
          <aside v-if="externalPatchViewer.files.length > 0" class="git-patch-sidebar">
            <button
              v-for="(f, idx) in externalPatchViewer.files"
              :key="`${f.newPath}-${idx}`"
              type="button"
              class="git-patch-file-btn"
              :class="{ active: externalPatchViewer.selectedIdx === idx }"
              @click="selectExternalPatchFile(idx)"
            >
              <span class="mono git-patch-fname" :title="f.newPath">{{ f.newPath }}</span>
              <span class="git-patch-fstats mono">
                <span v-if="f.additions" class="git-s-add">+{{ f.additions }}</span>
                <span v-if="f.deletions" class="git-s-del">-{{ f.deletions }}</span>
              </span>
            </button>
          </aside>
          <div class="git-patch-content mono">
            <template v-if="selectedExternalPatchFile">
              <div class="git-patch-file-hdr">
                <strong>{{ selectedExternalPatchFile.oldPath }} → {{ selectedExternalPatchFile.newPath }}</strong>
                <span class="stat-pill green">+{{ selectedExternalPatchFile.additions }}</span>
                <span class="stat-pill red">-{{ selectedExternalPatchFile.deletions }}</span>
              </div>
              <div v-if="selectedExternalPatchFile.isBinary" class="git-history-empty">
                {{ tr('该条目为二进制文件差异', 'Binary file diff') }}
              </div>
              <div
                v-for="(hunk, hIdx) in selectedExternalPatchFile.hunks"
                :key="`${hIdx}-${hunk.header}`"
                class="git-patch-hunk"
              >
                <div class="git-patch-hunk-hdr">{{ hunk.header }}</div>
                <div
                  v-for="(ln, lIdx) in hunk.lines"
                  :key="lIdx"
                  class="git-patch-line"
                  :class="`pl-${ln.kind}`"
                >
                  <span class="git-pl-ln">{{ ln.oldLineNo ?? '' }}</span>
                  <span class="git-pl-ln">{{ ln.newLineNo ?? '' }}</span>
                  <span class="git-pl-sig">{{ ln.kind === 'add' ? '+' : ln.kind === 'remove' ? '-' : ' ' }}</span>
                  <span class="git-pl-txt">{{ ln.text }}</span>
                </div>
              </div>
            </template>
            <pre v-else class="git-patch-raw">{{ externalPatchViewer.patchText }}</pre>
          </div>
        </div>
        <div class="modal-footer">
          <button type="button" class="btn" @click="copyExternalPatch">
            <Icon name="copy" :size="13" /> {{ tr('复制补丁', 'Copy Patch') }}
          </button>
          <button type="button" class="btn" @click="exportExternalPatch">
            <Icon name="export" :size="13" /> {{ tr('导出 .patch', 'Export .patch') }}
          </button>
          <div style="flex: 1" />
          <button type="button" class="btn primary" @click="externalPatchViewer = null">{{ t('close') }}</button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.git-workbench {
  background: var(--bg-panel);
}

/* Row 1: IDEA VCS Top Toolbar */
.git-vcs-topbar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.git-repo-picker {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 280px;
  flex: 1 1 320px;
  max-width: 520px;
}
.git-repo-input {
  flex: 1;
  min-width: 120px;
  height: 24px;
}
.git-repo-badges {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-shrink: 0;
  flex-wrap: wrap;
}
.git-global-actions {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-shrink: 0;
}

/* Row 2: Ref Comparison Selector Bar */
.git-ref-bar {
  display: grid;
  grid-template-columns: 1fr auto 1fr;
  gap: 6px;
  align-items: center;
  padding: 5px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  flex-shrink: 0;
}
.git-ref-box {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
}
.git-ref-select {
  flex: 1;
  min-width: 0;
  height: 24px;
  font-size: 11.8px;
}
.git-ref-input {
  width: 145px;
  height: 24px;
  flex-shrink: 0;
}
.git-ref-center {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}
.git-threedot-btn {
  height: 24px;
  padding: 0 7px;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
  background: var(--bg-elevated);
  border: 1px solid var(--border);
}
.git-threedot-btn.active {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent);
}
.git-dots-glyph {
  letter-spacing: -0.3px;
}
.git-swap-btn {
  padding: 0 6px;
}

.git-merge-base-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  margin-left: 4px;
  padding: 1px 8px;
  height: 22px;
  border-radius: 12px;
  border: 1px solid var(--diff-purple);
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
  font-family: inherit;
  font-size: 11px;
  font-weight: 600;
  cursor: pointer;
  transition: filter 0.12s ease;
}
.git-merge-base-pill:hover {
  filter: brightness(1.06);
}
.git-mb-sha {
  font-weight: 700;
}

/* Row 3: Quick Presets & Summary Strip */
.git-presets-strip {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 3px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.git-presets-group {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
  min-width: 0;
}
.git-summary-pills {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
}
.git-active-commit-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  margin-left: 6px;
  padding: 1px 6px 1px 8px;
  border-radius: 12px;
  background: var(--diff-blue-bg);
  border: 1px solid var(--accent);
  color: var(--text-primary);
  font-size: 11px;
  max-width: 420px;
}
.git-ac-sha {
  color: var(--diff-blue);
  font-weight: 700;
}
.git-ac-subj {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-ac-author {
  color: var(--text-secondary);
  flex-shrink: 0;
}
.git-ac-close {
  border: none;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  padding: 2px;
  border-radius: 50%;
}
.git-ac-close:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}

/* Merge Conflicts Banner */
.git-conflicts-banner {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 7px 12px;
  background: linear-gradient(90deg, var(--diff-red-bg), var(--diff-amber-bg));
  border-bottom: 1px solid var(--diff-red);
  flex-shrink: 0;
}
.git-conflicts-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
}
.git-conflicts-banner.collapsed {
  padding: 4px 12px;
}
.git-conflicts-toggle {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  border: none;
  background: transparent;
  padding: 0;
  color: var(--diff-red);
  font-family: inherit;
  font-weight: 700;
  font-size: 12px;
  cursor: pointer;
}
.git-conflicts-toggle:hover {
  text-decoration: underline;
}
.git-conflicts-hint {
  font-size: 11.2px;
  color: var(--text-secondary);
}
.git-conflicts-list {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  max-height: 76px;
  overflow-y: auto;
}
.git-conflict-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 4px 2px 6px;
  border-radius: 5px;
  background: var(--bg-panel);
  border: 1px solid var(--diff-red);
  max-width: 100%;
}
.git-conflict-path {
  font-size: 11.5px;
  color: var(--diff-red);
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 280px;
}
.git-conflict-btn {
  background: var(--diff-red-bg);
  border-color: var(--diff-red);
  color: var(--diff-red);
  font-weight: 600;
}
.git-conflict-btn:hover:not(:disabled) {
  background: var(--diff-red);
  color: #ffffff;
  border-color: var(--diff-red);
}

/* Master-Detail Resizable Split Layout */
.git-master-detail {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: row;
  overflow: hidden;
}
.git-master-detail.resizing {
  cursor: col-resize;
  user-select: none;
}

/* Left Sidebar */
.git-sidebar {
  flex-shrink: 0;
  min-width: 220px;
  max-width: 620px;
  display: flex;
  flex-direction: column;
  background: var(--bg-surface);
  border-right: 1px solid var(--border);
  min-height: 0;
  overflow: hidden;
}
.git-sidebar-tabs {
  display: grid;
  grid-template-columns: 1fr 1fr;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.git-stab {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 5px;
  height: 30px;
  border: none;
  border-bottom: 2px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 11.8px;
  font-weight: 500;
  cursor: pointer;
  transition: background 0.12s ease, color 0.12s ease;
}
.git-stab:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.git-stab.active {
  color: var(--text-primary);
  font-weight: 600;
  background: var(--bg-surface);
  border-bottom-color: var(--accent);
}
.git-tab-cnt {
  padding: 0 5px;
  border-radius: 8px;
  font-size: 11px;
  background: var(--bg-elevated);
  color: var(--text-secondary);
}

.git-sidebar-controls {
  display: flex;
  flex-direction: column;
  gap: 5px;
  padding: 6px 8px;
  border-bottom: 1px solid var(--border-subtle);
  background: var(--bg-surface);
  flex-shrink: 0;
}
.git-ctrl-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.git-seg-group {
  display: inline-flex;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: 5px;
  padding: 1px;
  gap: 1px;
}
.git-seg-group.full {
  width: 100%;
}
.git-seg-group.full .git-seg-btn {
  flex: 1;
  justify-content: center;
}
.git-seg-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 20px;
  padding: 0 8px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 11px;
  cursor: pointer;
}
.git-seg-btn:hover {
  color: var(--text-primary);
}
.git-seg-btn.active {
  background: var(--accent-soft);
  color: var(--accent);
  font-weight: 600;
}
.git-tree-tools {
  display: flex;
  align-items: center;
  gap: 2px;
}
.icon-only {
  padding: 0 5px;
}

.git-search-box {
  position: relative;
  display: flex;
  align-items: center;
}
.git-search-icon {
  position: absolute;
  left: 7px;
  color: var(--text-muted);
  pointer-events: none;
}
.git-search-input {
  width: 100%;
  padding-left: 24px;
  padding-right: 22px;
  height: 24px;
  font-size: 11.5px;
}
.git-search-clear {
  position: absolute;
  right: 4px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  padding: 2px;
  display: flex;
  align-items: center;
}
.git-search-clear:hover {
  color: var(--text-primary);
}

.git-filter-pills {
  display: flex;
  align-items: center;
  gap: 3px;
  flex-wrap: wrap;
}
.git-fpill {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  height: 20px;
  padding: 0 6px;
  border-radius: 4px;
  border: 1px solid var(--border);
  background: var(--bg-elevated);
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 11px;
  font-weight: 600;
  cursor: pointer;
}
.git-fpill:hover {
  border-color: var(--accent);
  color: var(--text-primary);
}
.git-fpill.active {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent);
}
.git-fpill.fp-mod.active {
  background: var(--diff-blue-bg);
  border-color: var(--diff-blue);
  color: var(--diff-blue);
}
.git-fpill.fp-add.active {
  background: var(--diff-green-bg);
  border-color: var(--diff-green);
  color: var(--diff-green);
}
.git-fpill.fp-del.active {
  background: var(--diff-red-bg);
  border-color: var(--diff-red);
  color: var(--diff-red);
}
.git-fpill.fp-ren.active {
  background: var(--diff-purple-bg);
  border-color: var(--diff-purple);
  color: var(--diff-purple);
}
.git-fpill.fp-conf {
  border-color: var(--diff-red);
  color: var(--diff-red);
}
.git-fpill.fp-conf.active {
  background: var(--diff-red-bg);
}

/* Active Commit Mini Banner in Files Sidebar */
.git-sidebar-commit-banner {
  padding: 6px 8px;
  background: var(--diff-blue-bg);
  border-bottom: 1px solid var(--border);
  display: flex;
  flex-direction: column;
  gap: 2px;
  flex-shrink: 0;
}
.git-scb-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 11px;
}
.git-scb-sha {
  color: var(--diff-blue);
  font-weight: 700;
}
.git-scb-date {
  color: var(--text-muted);
}
.git-scb-subj {
  font-size: 11.6px;
  font-weight: 600;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-scb-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 11px;
  color: var(--text-secondary);
}
.git-scb-link {
  border: none;
  background: transparent;
  color: var(--accent);
  font-size: 11px;
  font-weight: 600;
  cursor: pointer;
  padding: 0;
}
.git-scb-link:hover {
  text-decoration: underline;
}

.git-sidebar-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 3px 0;
}
.git-sidebar-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 28px 14px;
  color: var(--text-muted);
  text-align: center;
  font-size: 12px;
}

/* Tree Directory Node */
.git-tree-dir {
  display: flex;
  align-items: center;
  gap: 5px;
  height: 24px;
  padding-right: 8px;
  cursor: pointer;
  color: var(--text-secondary);
  font-size: 11.8px;
  transition: background 0.1s ease;
}
.git-tree-dir:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.git-tree-chev {
  color: var(--text-muted);
}
.git-tree-folder-icon {
  color: var(--diff-amber);
}
.git-tree-dir-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 11.5px;
}
.git-dir-conflict-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--diff-red);
  flex-shrink: 0;
}
.git-dir-count {
  font-size: 11px;
  color: var(--text-muted);
  flex-shrink: 0;
}

/* File Row (Tree & Flat) with Iconic IntelliJ IDEA Status Colors */
.git-file-row {
  position: relative;
  display: flex;
  align-items: center;
  gap: 6px;
  min-height: 25px;
  padding-right: 8px;
  cursor: pointer;
  border-left: 2px solid transparent;
  transition: background 0.1s ease;
}
.git-file-row.flat {
  padding: 4px 8px 4px 10px;
  align-items: flex-start;
}
.git-file-row:hover {
  background: var(--bg-hover);
}
.git-file-row.active {
  background: var(--bg-active);
  border-left-color: var(--accent);
}

.git-st-letter {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 16px;
  height: 16px;
  border-radius: 3px;
  font-family: var(--font-mono);
  font-size: 11px;
  font-weight: 700;
  flex-shrink: 0;
}
.git-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 1px 5px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 700;
}
.st-added {
  color: var(--diff-green);
  background: var(--diff-green-bg);
}
.st-modified {
  color: var(--diff-blue);
  background: var(--diff-blue-bg);
}
.st-deleted {
  color: var(--text-muted);
  background: var(--bg-elevated);
}
.st-renamed,
.st-type {
  color: var(--diff-purple);
  background: var(--diff-purple-bg);
}
.st-conflict {
  color: var(--diff-red);
  background: var(--diff-red-bg);
}

.git-file-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
  font-weight: 500;
}
.fn-added {
  color: var(--diff-green);
}
.fn-modified {
  color: var(--diff-blue);
}
.fn-deleted {
  color: var(--text-muted);
  text-decoration: line-through;
}
.fn-renamed {
  color: var(--diff-purple);
}
.fn-conflict {
  color: var(--diff-red);
  font-weight: 600;
}
.git-ren-hint {
  font-size: 11px;
  color: var(--text-muted);
  max-width: 72px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex-shrink: 0;
}

.git-file-stats {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-family: var(--font-mono);
  font-size: 11px;
  font-weight: 600;
  flex-shrink: 0;
}
.git-s-add {
  color: var(--diff-green);
}
.git-s-del {
  color: var(--diff-red);
}
.git-bin-tag {
  padding: 0 4px;
  border-radius: 3px;
  font-size: 9.8px;
  color: var(--diff-purple);
  background: var(--diff-purple-bg);
}

.git-flat-meta {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.git-flat-top {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.git-flat-dir {
  font-size: 11px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* Hover Quick Actions */
.git-row-hover-actions {
  position: absolute;
  right: 4px;
  top: 50%;
  transform: translateY(-50%);
  display: none;
  align-items: center;
  gap: 2px;
  padding: 1px 3px;
  border-radius: 4px;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  box-shadow: 0 2px 8px rgba(0, 0, 0, 0.25);
}
.git-file-row:hover .git-row-hover-actions,
.git-file-row:focus-within .git-row-hover-actions {
  display: inline-flex;
}
.git-tree-dir:focus-visible,
.git-file-row:focus-visible,
.git-commit-card:focus-visible,
.git-history-row:focus-visible {
  outline: 1.5px solid var(--accent);
  outline-offset: -1.5px;
}
.git-stage-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 15px;
  height: 15px;
  border-radius: 3px;
  font-family: var(--font-mono);
  font-size: 9.8px;
  font-weight: 700;
  flex-shrink: 0;
}
.git-stage-badge.staged {
  color: var(--diff-green);
  background: var(--diff-green-bg);
  border: 1px solid var(--diff-green);
}
.git-stage-badge.unstaged {
  color: var(--diff-amber);
  background: var(--diff-amber-bg);
  border: 1px solid var(--diff-amber);
}
.git-mini-act.stage {
  color: var(--diff-green);
}
.git-mini-act.unstage {
  color: var(--diff-amber);
}
.git-mini-act {
  width: 20px;
  height: 18px;
  border: none;
  border-radius: 3px;
  background: transparent;
  color: var(--text-secondary);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  padding: 0;
}
.git-mini-act:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.git-mini-act.conflict {
  color: var(--diff-red);
}

/* Commits Tab Cards */
.git-commit-list {
  display: flex;
  flex-direction: column;
}
.git-commit-card {
  padding: 7px 10px;
  border-bottom: 1px solid var(--border-subtle);
  border-left: 2px solid transparent;
  cursor: pointer;
  display: flex;
  flex-direction: column;
  gap: 3px;
  transition: background 0.1s ease;
  content-visibility: auto;
  contain-intrinsic-size: auto 66px;
}
.git-commit-card:hover {
  background: var(--bg-hover);
}
.git-commit-card.active {
  background: var(--bg-active);
  border-left-color: var(--accent);
}
.git-cc-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.git-cc-sha {
  font-size: 11px;
  font-weight: 700;
  color: var(--diff-blue);
  background: var(--diff-blue-bg);
  padding: 0 5px;
  border-radius: 3px;
}
.git-cc-date {
  font-size: 11px;
  color: var(--text-muted);
}
.git-cc-subj {
  font-size: 11.8px;
  font-weight: 500;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-cc-bottom {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.git-cc-author {
  font-size: 11px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-cc-actions {
  display: inline-flex;
  gap: 3px;
  opacity: 0;
  transition: opacity 0.12s ease;
}
.git-commit-card:hover .git-cc-actions,
.git-commit-card:focus-within .git-cc-actions,
.git-commit-card.active .git-cc-actions {
  opacity: 1;
}
.git-cc-btn {
  border: 1px solid var(--border);
  background: var(--bg-elevated);
  color: var(--text-secondary);
  font-size: 11px;
  border-radius: 3px;
  padding: 1px 5px;
  cursor: pointer;
}
.git-cc-btn:hover {
  border-color: var(--accent);
  color: var(--text-primary);
}
.git-cc-cherry {
  color: var(--accent);
}
.git-cc-cherry:hover:not(:disabled) {
  background: var(--accent-soft);
}

/* Draggable Splitter */
.git-splitter {
  width: 5px;
  flex-shrink: 0;
  cursor: col-resize;
  background: transparent;
  position: relative;
  z-index: 5;
  margin-left: -2px;
  margin-right: -3px;
  transition: background 0.15s ease;
}
.git-splitter:hover,
.git-splitter.active {
  background: var(--accent);
}

/* Right Main Stage */
.git-right-stage {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  overflow: hidden;
}

.git-snapshot-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 5px 10px;
  background: var(--diff-purple-bg);
  border-bottom: 1px solid var(--diff-purple);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.git-snapshot-info {
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
  font-size: 11.8px;
}
.git-snap-sha {
  color: var(--diff-purple);
  font-weight: 700;
}
.git-snap-subj {
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 360px;
}
.git-snap-meta {
  color: var(--text-secondary);
  font-size: 11.2px;
}
.git-snapshot-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}

.git-inline-conflict-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 5px 12px;
  background: var(--diff-red-bg);
  border-bottom: 1px solid var(--diff-red);
  color: var(--diff-red);
  font-size: 12px;
  flex-shrink: 0;
  flex-wrap: wrap;
}
.git-inline-conflict-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.git-doc-extract-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--diff-blue-bg);
  border-bottom: 1px solid var(--border);
  color: var(--text-primary);
  font-size: 11.8px;
  flex-shrink: 0;
  flex-wrap: wrap;
}

.git-diff-host {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

/* Binary & Image Dedicated Action Card */
.git-binary-stage {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.git-binary-topbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.git-binary-title {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.git-binary-nav {
  display: flex;
  align-items: center;
  gap: 4px;
}
.git-binary-center {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
}
.git-binary-card {
  width: 480px;
  max-width: 94%;
  padding: 28px 26px;
  background: var(--bg-surface);
  border: 1px solid var(--border);
  border-radius: 10px;
  display: flex;
  flex-direction: column;
  align-items: center;
  text-align: center;
  gap: 10px;
}
.git-binary-icon {
  width: 64px;
  height: 64px;
  border-radius: 14px;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.git-binary-icon.image {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.git-binary-name {
  font-size: 15px;
  font-weight: 700;
  color: var(--text-primary);
}
.git-binary-path {
  font-size: 11.5px;
  color: var(--text-muted);
  word-break: break-all;
}
.git-binary-refs {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  flex-wrap: wrap;
}
.git-binary-desc {
  font-size: 12px;
  color: var(--text-secondary);
  line-height: 1.5;
  margin-top: 2px;
}
.git-binary-actions {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-top: 6px;
}

/* Per-File Commit History Bottom Drawer */
.git-history-drawer {
  height: 210px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-surface);
  border-top: 2px solid var(--border);
}
.git-history-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 4px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  flex-shrink: 0;
}
.git-history-title {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.8px;
  font-weight: 600;
  min-width: 0;
}
.git-history-file {
  color: var(--text-secondary);
  font-weight: 400;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-history-empty {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--text-muted);
  font-size: 12px;
  padding: 16px;
}
.git-history-list {
  flex: 1;
  overflow-y: auto;
}
.git-history-row {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 4px 12px;
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.8px;
  cursor: pointer;
}
.git-history-row:hover {
  background: var(--bg-hover);
}
.git-history-row.active {
  background: var(--bg-active);
}
.git-h-sha {
  color: var(--diff-blue);
  font-weight: 700;
  width: 68px;
  flex-shrink: 0;
}
.git-h-subj {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-h-author {
  color: var(--text-secondary);
  width: 112px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex-shrink: 0;
}
.git-h-date {
  color: var(--text-muted);
  font-size: 11px;
  width: 112px;
  flex-shrink: 0;
}
.git-h-actions {
  display: flex;
  align-items: center;
  gap: 3px;
  flex-shrink: 0;
}

/* Context Menu */
.git-ctx-menu {
  position: fixed;
  z-index: 950;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 7px;
  padding: 4px;
  min-width: 220px;
  max-height: calc(100vh - 16px);
  overflow-y: auto;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.git-ctx-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 10px;
  border: none;
  background: transparent;
  color: var(--text-primary);
  font-size: 12px;
  text-align: left;
  border-radius: 4px;
  cursor: pointer;
}
.git-ctx-item:hover:not(:disabled) {
  background: var(--bg-hover);
}
.git-ctx-item:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
.git-ctx-item.conflict {
  color: var(--diff-red);
  font-weight: 600;
}
.git-ctx-sep {
  height: 1px;
  background: var(--border);
  margin: 3px 4px;
}

.git-cmd-preview {
  margin: 0;
  padding: 10px 12px;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: 6px;
  font-family: var(--font-mono);
  font-size: 11.5px;
  line-height: 1.6;
  color: var(--text-primary);
  overflow-x: auto;
  white-space: pre-wrap;
  word-break: break-all;
}

/* Commit Search Meta Row */
.git-commit-search-meta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  flex-wrap: wrap;
  font-size: 11px;
  color: var(--text-secondary);
}
.git-check-opt {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 11px;
  color: var(--text-secondary);
  cursor: pointer;
  user-select: none;
}
.git-check-opt input {
  margin: 0;
  accent-color: var(--accent);
}
.git-search-status {
  font-size: 11px;
  color: var(--text-muted);
}
.git-search-err {
  font-size: 11px;
  color: var(--diff-red);
  word-break: break-word;
}

/* Active File Compact Stage / Unstage Strip */
.git-stage-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 3px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.git-stage-bar-info {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.git-stage-bar-path {
  font-size: 11.4px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 420px;
}
.git-stage-pill {
  display: inline-flex;
  align-items: center;
  padding: 0 6px;
  height: 18px;
  border-radius: 9px;
  font-size: 11px;
  font-weight: 600;
}
.git-stage-pill.staged {
  color: var(--diff-green);
  background: var(--diff-green-bg);
}
.git-stage-pill.unstaged {
  color: var(--diff-amber);
  background: var(--diff-amber-bg);
}
.git-stage-bar-actions {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-shrink: 0;
}
.git-stage-btn {
  color: var(--diff-green);
  border-color: var(--diff-green);
  background: var(--diff-green-bg);
}
.git-stage-btn:hover:not(:disabled) {
  background: var(--diff-green);
  color: #ffffff;
}
.git-unstage-btn {
  color: var(--diff-amber);
  border-color: var(--diff-amber);
  background: var(--diff-amber-bg);
}
.git-unstage-btn:hover:not(:disabled) {
  background: var(--diff-amber);
  color: #ffffff;
}

/* Stage / Unstage Confirmation Modal */
.git-stage-confirm-file {
  padding: 6px 10px;
  border-radius: 5px;
  background: var(--bg-surface);
  border: 1px solid var(--border);
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
  word-break: break-all;
}
.git-stage-confirm-cmd {
  margin: 0;
  padding: 7px 10px;
  border-radius: 5px;
  background: var(--bg-input);
  border: 1px solid var(--border-subtle);
  font-family: var(--font-mono);
  font-size: 11.4px;
  color: var(--text-secondary);
  white-space: pre-wrap;
  word-break: break-all;
}
.git-stage-confirm-warn {
  padding: 7px 10px;
  border-radius: 5px;
  background: var(--diff-amber-bg);
  border: 1px solid var(--diff-amber);
  color: var(--diff-amber);
  font-size: 11.5px;
  line-height: 1.45;
}

/* File Revision Viewer Modal */
.git-rev-modal {
  width: min(960px, 92vw);
  height: min(740px, 86vh);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.git-rev-head-left {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  overflow: hidden;
}
.git-rev-path {
  color: var(--text-secondary);
  font-size: 12px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-rev-commit-strip {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 5px 14px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.8px;
  flex-shrink: 0;
}
.git-rev-subj {
  font-weight: 600;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-rev-meta {
  color: var(--text-muted);
  font-size: 11.2px;
  flex-shrink: 0;
}
.git-rev-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 5px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.git-rev-pills {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
}
.git-rev-tools {
  display: flex;
  align-items: center;
  gap: 10px;
}
.git-rev-search {
  width: 220px;
}
.git-rev-match-cnt {
  position: absolute;
  right: 7px;
  font-size: 11px;
  color: var(--accent);
  font-weight: 600;
  pointer-events: none;
}
.git-rev-body {
  flex: 1;
  min-height: 0;
  overflow: auto;
  background: var(--bg-panel);
}
.git-rev-viewer {
  font-size: 12px;
  line-height: 1.55;
  padding: 6px 0;
  min-width: max-content;
}
.git-rev-viewer.wrap {
  min-width: 0;
}
.git-rev-line {
  display: flex;
  align-items: flex-start;
  padding: 0 12px 0 0;
}
.git-rev-line:hover {
  background: var(--bg-hover);
}
.git-rev-ln {
  width: 52px;
  padding-right: 12px;
  text-align: right;
  color: var(--text-muted);
  user-select: none;
  flex-shrink: 0;
  border-right: 1px solid var(--border-subtle);
  margin-right: 12px;
}
.git-rev-code {
  white-space: pre;
  color: var(--text-primary);
  tab-size: 4;
}
.git-rev-viewer.wrap .git-rev-code {
  white-space: pre-wrap;
  word-break: break-word;
}
.git-rev-mark {
  background: var(--diff-amber-bg);
  color: var(--text-primary);
  border-radius: 2px;
  outline: 1px solid var(--diff-amber);
}

.git-pill-btn {
  cursor: pointer;
  border: 1px solid transparent;
}
.git-pill-btn:hover {
  border-color: var(--accent);
}
.git-aux-panel {
  border-bottom: 1px solid var(--border);
  background: var(--bg-surface);
  padding: 6px 12px;
  display: flex;
  flex-direction: column;
  gap: 6px;
  flex-shrink: 0;
}
.git-aux-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 12px;
}
.git-aux-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}
.git-aux-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 150px;
  overflow-y: auto;
}
.git-aux-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px 8px;
  border-radius: 5px;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
  font-size: 11.5px;
}
.git-aux-ref {
  font-weight: 600;
  color: var(--accent);
  flex-shrink: 0;
}
.git-aux-desc {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-aux-date {
  font-size: 11px;
  color: var(--text-muted);
  flex-shrink: 0;
}
.git-aux-row-btns {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}
.git-lfs-badge {
  display: inline-flex;
  align-items: center;
  padding: 0 5px;
  height: 17px;
  border-radius: 4px;
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
  flex-shrink: 0;
}
.git-commit-panel {
  border-top: 1px solid var(--border);
  background: var(--bg-surface);
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
  flex-shrink: 0;
}
.git-commit-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.git-commit-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
}
.git-commit-textarea {
  width: 100%;
  resize: vertical;
  min-height: 48px;
  max-height: 120px;
  padding: 6px 8px;
  border: 1px solid var(--border);
  border-radius: 5px;
  background: var(--bg-input);
  color: var(--text-primary);
  font-family: inherit;
  font-size: 12px;
  line-height: 1.45;
  box-sizing: border-box;
}
.git-commit-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.git-hunks-strip {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 4px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  overflow-x: auto;
  flex-shrink: 0;
}
.git-hunk-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 6px;
  border-radius: 5px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
  white-space: nowrap;
  flex-shrink: 0;
}
.git-hunk-range {
  font-size: 11px;
  color: var(--text-secondary);
}

/* External Unified Patch Viewer Modal */
.git-patch-modal {
  width: min(980px, 94vw);
  height: min(82vh, 720px);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.git-patch-body {
  flex: 1;
  min-height: 0;
  display: flex;
  overflow: hidden;
  background: var(--bg-panel);
}
.git-patch-sidebar {
  width: 260px;
  min-width: 200px;
  border-right: 1px solid var(--border);
  overflow-y: auto;
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  flex-shrink: 0;
}
.git-patch-file-btn {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  width: 100%;
  padding: 6px 10px;
  border: none;
  border-bottom: 1px solid var(--border-subtle);
  background: transparent;
  color: var(--text-primary);
  font-size: 11.4px;
  cursor: pointer;
  text-align: left;
}
.git-patch-file-btn:hover {
  background: var(--bg-hover);
}
.git-patch-file-btn.active {
  background: var(--accent-soft);
  color: var(--accent-text);
  font-weight: 600;
}
.git-patch-fname {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-patch-fstats {
  display: inline-flex;
  gap: 4px;
  font-size: 10.8px;
  flex-shrink: 0;
}
.git-patch-content {
  flex: 1;
  min-width: 0;
  overflow: auto;
  padding: 10px 12px;
  font-size: 11.6px;
  line-height: 1.48;
}
.git-patch-file-hdr {
  display: flex;
  align-items: center;
  gap: 8px;
  padding-bottom: 8px;
  margin-bottom: 8px;
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.git-patch-hunk {
  margin-bottom: 10px;
  border: 1px solid var(--border-subtle);
  border-radius: 6px;
  overflow: hidden;
}
.git-patch-hunk-hdr {
  padding: 3px 8px;
  background: var(--bg-toolbar);
  color: var(--accent-text);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.2px;
}
.git-patch-line {
  display: flex;
  align-items: baseline;
  white-space: pre;
  padding: 0 6px;
}
.git-patch-line.pl-add {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.git-patch-line.pl-remove {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.git-pl-ln {
  width: 38px;
  text-align: right;
  padding-right: 6px;
  color: var(--text-muted);
  user-select: none;
  flex-shrink: 0;
}
.git-pl-sig {
  width: 14px;
  flex-shrink: 0;
  font-weight: 700;
}
.git-pl-txt {
  flex: 1;
  min-width: 0;
}
.git-patch-raw {
  margin: 0;
  white-space: pre-wrap;
  word-break: break-word;
}

.mono {
  font-family: var(--font-mono);
}
</style>
