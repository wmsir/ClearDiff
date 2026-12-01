<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { activeLocale, t } from '../i18n';
import {
  checkoutGitFile,
  compareGitRefs,
  configureGitExternalTool,
  diffTexts,
  exportGitDiffHtml,
  exportGitDiffPatch,
  inspectGitRepo,
  pickFolder,
  readGitFileContent,
  revealInExplorer,
  saveExportReport,
} from '../api/ipc';
import type {
  AlignedDiffRow,
  GitChangedFile,
  GitCommitInfo,
  GitCompareResult,
  GitFileStatus,
  GitRepoInfo,
  InlineSpan,
  SessionKind,
  TextDiffOptions,
  TextDiffResult,
  TextFileDocument,
} from '../api/types';
import { basename, detectLanguage, escapeHtml, highlightCodeLine } from '../utils/format';

const REF_WORKING_TREE = 'WORKING_TREE';
const REF_INDEX = 'INDEX';
const MAX_PREVIEW_ROWS = 600;

const props = defineProps<{
  leftPath: string;
  rightPath: string;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'open-tab', kind: SessionKind, left: string, right: string, title?: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
}>();

const LOCAL_I18N: Record<'zh-CN' | 'en-US', Record<string, string>> = {
  'zh-CN': {
    gitCompare: 'Git 分支 / 提交对比',
    gitRepo: 'Git 仓库',
    gitRepoPlaceholder: '输入或选择本地 Git 仓库目录...',
    gitLeftRef: '左侧引用',
    gitRightRef: '右侧引用',
    gitWorkingTree: 'WORKING_TREE (工作区当前文件)',
    gitIndex: 'INDEX (暂存区 Staged)',
    gitDirty: '有未提交改动',
    gitClean: '工作区干净',
    gitFilterModified: '修改',
    gitFilterAdded: '新增',
    gitFilterDeleted: '删除',
    gitFilterRenamed: '重命名',
    gitSearchFiles: '按文件名 / 路径筛选...',
    gitCommitLog: '提交记录',
    gitInlinePreview: '并排预览',
    gitDifftoolConfig: 'Git Difftool 配置',
    gitCheckoutLeft: '检出左版',
    gitCheckoutRight: '检出右版',
    gitNoChanges: '两个 Git 引用之间没有文件差异',
    gitSelectRepoHint: '请选择任意本地 Git 仓库目录，即可对比分支、标签、提交、暂存区与工作区',
    gitCompareCommit: '对比此提交',
    gitSetLeft: '设为左',
    gitSetRight: '设为右',
    gitCopyPath: '复制相对路径',
    gitPresetHeadWt: 'HEAD ⇄ 工作区',
    gitPresetHeadIdx: 'HEAD ⇄ 暂存区',
    gitPresetIdxWt: '暂存区 ⇄ 工作区',
    gitPresetPrevHead: 'HEAD~1 ⇄ HEAD',
    gitDifftoolTitle: '配置 ClearDiff 为 Git Difftool / Mergetool',
    gitDifftoolApply: '一键写入全局配置',
    gitCopyCmds: '复制命令',
  },
  'en-US': {
    gitCompare: 'Git Branch / Commit Compare',
    gitRepo: 'Git Repo',
    gitRepoPlaceholder: 'Enter or browse a local Git repository folder...',
    gitLeftRef: 'Left Ref',
    gitRightRef: 'Right Ref',
    gitWorkingTree: 'WORKING_TREE (Working Directory)',
    gitIndex: 'INDEX (Staged Index)',
    gitDirty: 'Dirty',
    gitClean: 'Clean',
    gitFilterModified: 'Modified',
    gitFilterAdded: 'Added',
    gitFilterDeleted: 'Deleted',
    gitFilterRenamed: 'Renamed',
    gitSearchFiles: 'Filter by file name / path...',
    gitCommitLog: 'Commits',
    gitInlinePreview: 'Inline Preview',
    gitDifftoolConfig: 'Git Difftool Setup',
    gitCheckoutLeft: 'Checkout Left',
    gitCheckoutRight: 'Checkout Right',
    gitNoChanges: 'No file differences between the selected Git refs',
    gitSelectRepoHint: 'Pick any local Git repository to compare branches, tags, commits, index, and working tree',
    gitCompareCommit: 'Diff Commit',
    gitSetLeft: 'Set Left',
    gitSetRight: 'Set Right',
    gitCopyPath: 'Copy Relative Path',
    gitPresetHeadWt: 'HEAD ⇄ Working Tree',
    gitPresetHeadIdx: 'HEAD ⇄ Staged',
    gitPresetIdxWt: 'Staged ⇄ Working Tree',
    gitPresetPrevHead: 'HEAD~1 ⇄ HEAD',
    gitDifftoolTitle: 'Configure ClearDiff as Git Difftool / Mergetool',
    gitDifftoolApply: 'Apply to Global Git Config',
    gitCopyCmds: 'Copy Commands',
  },
};

function gt(key: string): string {
  const fromGlobal = t(key);
  if (fromGlobal !== key) return fromGlobal;
  const loc = activeLocale.value === 'en-US' ? 'en-US' : 'zh-CN';
  return LOCAL_I18N[loc][key] ?? LOCAL_I18N['zh-CN'][key] ?? key;
}

const repoInput = ref(props.leftPath);
const repoInfo = ref<GitRepoInfo | null>(null);
const leftRef = ref('HEAD');
const rightRef = ref(REF_WORKING_TREE);
const loadingRepo = ref(false);
const loadingDiff = ref(false);
const result = ref<GitCompareResult | null>(null);

const statusFilter = ref<'all' | 'modified' | 'added' | 'deleted' | 'renamed'>('all');
const searchQuery = ref('');
const showCommits = ref(false);
const showPreview = ref(true);
const previewDiffsOnly = ref(false);

const selectedFile = ref<GitChangedFile | null>(null);
const previewLoading = ref(false);
const previewError = ref<string | null>(null);
const previewLeftDoc = ref<TextFileDocument | null>(null);
const previewRightDoc = ref<TextFileDocument | null>(null);
const previewDiff = ref<TextDiffResult | null>(null);
let previewSeq = 0;

const ctxMenu = ref<{ x: number; y: number; file: GitChangedFile } | null>(null);

const showDifftoolModal = ref(false);
const difftoolExeInput = ref('');
const difftoolBusy = ref(false);
const difftoolOutput = ref('');

function parseRefPair(raw: string): [string, string] | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const idx = trimmed.indexOf('..');
  if (idx > 0 && idx + 2 < trimmed.length) {
    const l = trimmed.slice(0, idx).trim();
    const r = trimmed.slice(idx + 2).trim();
    if (l && r) return [l, r];
  }
  return null;
}

watch(
  () => [props.leftPath, props.rightPath],
  ([l, r]) => {
    if (l && l !== repoInput.value) {
      repoInput.value = l;
    }
    const pair = parseRefPair(r || '');
    if (pair) {
      leftRef.value = pair[0];
      rightRef.value = pair[1];
    }
  },
);

const knownRefsSet = computed<Set<string>>(() => {
  const set = new Set<string>([REF_WORKING_TREE, REF_INDEX, 'HEAD', 'HEAD~1']);
  if (repoInfo.value) {
    for (const b of repoInfo.value.localBranches) set.add(b);
    for (const b of repoInfo.value.remoteBranches) set.add(b);
    for (const tag of repoInfo.value.tags) set.add(tag);
    for (const c of repoInfo.value.commits) set.add(c.shortHash);
  }
  return set;
});

function pickDefaultRefs(info: GitRepoInfo): [string, string] {
  if (info.isDirty) {
    return ['HEAD', REF_WORKING_TREE];
  }
  const otherBranch = info.localBranches.find((b: string) => b !== info.currentBranch);
  if (otherBranch && info.currentBranch) {
    return [otherBranch, info.currentBranch];
  }
  if (info.commits.length >= 2) {
    return [info.commits[1].shortHash, info.commits[0].shortHash];
  }
  return ['HEAD', REF_WORKING_TREE];
}

async function loadRepo(autoCompare = true) {
  const target = repoInput.value.trim();
  if (!target) return;
  loadingRepo.value = true;
  emit('status', '正在读取 Git 仓库信息...');
  try {
    const info = await inspectGitRepo(target);
    repoInfo.value = info;
    repoInput.value = info.repoRoot;
    const presetPair = parseRefPair(props.rightPath || '');
    if (presetPair) {
      leftRef.value = presetPair[0];
      rightRef.value = presetPair[1];
    } else if (!result.value || result.value.repoRoot !== info.repoRoot) {
      const [dLeft, dRight] = pickDefaultRefs(info);
      leftRef.value = dLeft;
      rightRef.value = dRight;
    }
    emit(
      'status',
      `Git 仓库: ${basename(info.repoRoot)} · 分支 ${info.currentBranch} (${info.headShortSha || 'init'}) · ${info.localBranches.length} 本地分支 · ${info.tags.length} 标签`,
    );
    if (autoCompare) {
      await runCompare();
    }
  } catch (err) {
    emit('notify', String(err), 'error');
    emit('status', '加载 Git 仓库失败');
  } finally {
    loadingRepo.value = false;
  }
}

async function browseRepo() {
  const picked = await pickFolder('选择 Git 仓库文件夹 / Select Git Repository');
  if (!picked) return;
  repoInput.value = picked;
  await loadRepo(true);
}

async function runCompare() {
  const root = (repoInfo.value?.repoRoot || repoInput.value).trim();
  const l = leftRef.value.trim();
  const r = rightRef.value.trim();
  if (!root || !l || !r) return;

  loadingDiff.value = true;
  emit('status', `正在对比 Git 引用: ${l} ⇄ ${r}...`);
  try {
    const res = await compareGitRefs(root, l, r);
    result.value = res;
    emit('update-paths', res.repoRoot, `${res.leftRef}..${res.rightRef}`);
    const s = res.stats;
    emit(
      'status',
      `Git 对比完成 (${res.leftRef} ⇄ ${res.rightRef}) · ${s.totalFiles} 文件 · +${s.totalAdditions} / -${s.totalDeletions} · ${res.commits.length} 提交`,
    );

    // Keep or pick first file for inline preview
    if (selectedFile.value) {
      const stillThere = res.files.find((f: GitChangedFile) => f.path === selectedFile.value?.path) ?? null;
      selectedFile.value = stillThere;
    }
    if (!selectedFile.value && res.files.length > 0 && showPreview.value) {
      selectedFile.value = res.files[0];
    }
    if (selectedFile.value && showPreview.value) {
      await loadInlinePreview(selectedFile.value);
    } else {
      clearPreview();
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    loadingDiff.value = false;
  }
}

function swapRefs() {
  const tmp = leftRef.value;
  leftRef.value = rightRef.value;
  rightRef.value = tmp;
  if (repoInfo.value) {
    void runCompare();
  }
}

function applyPreset(l: string, r: string) {
  leftRef.value = l;
  rightRef.value = r;
  if (repoInfo.value) {
    void runCompare();
  }
}

function onSelectLeftDropdown(ev: Event) {
  const val = (ev.target as HTMLSelectElement).value;
  if (val) {
    leftRef.value = val;
    void runCompare();
  }
}

function onSelectRightDropdown(ev: Event) {
  const val = (ev.target as HTMLSelectElement).value;
  if (val) {
    rightRef.value = val;
    void runCompare();
  }
}

const filteredFiles = computed<GitChangedFile[]>(() => {
  if (!result.value) return [];
  const q = searchQuery.value.trim().toLowerCase();
  const st = statusFilter.value;
  return result.value.files.filter((f: GitChangedFile) => {
    if (st !== 'all' && f.status !== st) return false;
    if (q) {
      const inPath = f.path.toLowerCase().includes(q);
      const inOld = f.oldPath ? f.oldPath.toLowerCase().includes(q) : false;
      if (!inPath && !inOld) return false;
    }
    return true;
  });
});

const maxFileChanges = computed<number>(() => {
  if (!result.value || result.value.files.length === 0) return 1;
  let maxVal = 1;
  for (const f of result.value.files) {
    const sum = f.additions + f.deletions;
    if (sum > maxVal) maxVal = sum;
  }
  return maxVal;
});

function diffBarMetrics(file: GitChangedFile): { widthPct: number; addPct: number; delPct: number } {
  const total = file.additions + file.deletions;
  if (total === 0) return { widthPct: 0, addPct: 0, delPct: 0 };
  const widthPct = Math.min(100, Math.max(14, Math.round((total / maxFileChanges.value) * 100)));
  const addPct = Math.round((file.additions / total) * 100);
  const delPct = 100 - addPct;
  return { widthPct, addPct, delPct };
}

function splitDirAndName(path: string): { dir: string; name: string } {
  const idx = path.lastIndexOf('/');
  if (idx < 0) return { dir: '', name: path };
  return { dir: path.slice(0, idx + 1), name: path.slice(idx + 1) };
}

function statusMeta(st: GitFileStatus): { code: string; label: string; cls: string } {
  switch (st) {
    case 'added':
      return { code: 'A', label: gt('gitFilterAdded'), cls: 'st-added' };
    case 'modified':
      return { code: 'M', label: gt('gitFilterModified'), cls: 'st-modified' };
    case 'deleted':
      return { code: 'D', label: gt('gitFilterDeleted'), cls: 'st-deleted' };
    case 'renamed':
      return { code: 'R', label: gt('gitFilterRenamed'), cls: 'st-renamed' };
    case 'typeChanged':
    default:
      return { code: 'T', label: 'Type', cls: 'st-type' };
  }
}

function clearPreview() {
  previewLeftDoc.value = null;
  previewRightDoc.value = null;
  previewDiff.value = null;
  previewError.value = null;
  previewLoading.value = false;
}

async function loadInlinePreview(file: GitChangedFile) {
  if (!result.value) return;
  const seq = ++previewSeq;
  previewLoading.value = true;
  previewError.value = null;
  const root = result.value.repoRoot;
  const lRef = result.value.leftRef;
  const rRef = result.value.rightRef;
  const leftRel = file.oldPath || file.path;
  const rightRel = file.path;

  try {
    if (file.isBinary) {
      if (seq !== previewSeq) return;
      previewLeftDoc.value = null;
      previewRightDoc.value = null;
      previewDiff.value = null;
      return;
    }
    const [lDoc, rDoc] = await Promise.all([
      readGitFileContent(root, lRef, leftRel),
      readGitFileContent(root, rRef, rightRel),
    ]);
    if (seq !== previewSeq) return;
    previewLeftDoc.value = lDoc;
    previewRightDoc.value = rDoc;
    if (lDoc.isBinary || rDoc.isBinary) {
      previewDiff.value = null;
      return;
    }
    const opts: TextDiffOptions = {
      ignoreCase: false,
      whitespace: 'exact',
      ignoreBlankLines: false,
      ignoreLineEndings: true,
      ignoreComments: false,
      unimportantRegexes: [],
      algorithm: 'myers',
      computeInline: true,
    };
    const diff = await diffTexts(lDoc.content, rDoc.content, opts);
    if (seq !== previewSeq) return;
    previewDiff.value = diff;
  } catch (err) {
    if (seq !== previewSeq) return;
    previewError.value = String(err);
  } finally {
    if (seq === previewSeq) {
      previewLoading.value = false;
    }
  }
}

function selectFileRow(file: GitChangedFile) {
  ctxMenu.value = null;
  selectedFile.value = file;
  if (showPreview.value) {
    void loadInlinePreview(file);
  }
}

function togglePreviewPane() {
  showPreview.value = !showPreview.value;
  if (showPreview.value && selectedFile.value) {
    void loadInlinePreview(selectedFile.value);
  }
}

const previewRows = computed<AlignedDiffRow[]>(() => {
  if (!previewDiff.value) return [];
  const all = previewDiff.value.rows;
  const filtered = previewDiffsOnly.value ? all.filter((r) => r.kind !== 'equal') : all;
  return filtered.slice(0, MAX_PREVIEW_ROWS);
});

const previewTruncated = computed<boolean>(() => {
  if (!previewDiff.value) return false;
  const total = previewDiffsOnly.value
    ? previewDiff.value.rows.filter((r) => r.kind !== 'equal').length
    : previewDiff.value.rows.length;
  return total > MAX_PREVIEW_ROWS;
});

const previewLang = computed<string>(() => {
  return selectedFile.value ? detectLanguage(selectedFile.value.path) : 'plaintext';
});

function renderPreviewCode(text?: string | null, spans?: InlineSpan[] | null, side: 'l' | 'r' = 'l'): string {
  if (spans && spans.length > 0) {
    const cls = side === 'l' ? 'git-hl-l' : 'git-hl-r';
    return spans
      .map((s) => (s.changed ? `<mark class="${cls}">${escapeHtml(s.text)}</mark>` : escapeHtml(s.text)))
      .join('');
  }
  if (!text) return '';
  return highlightCodeLine(text, previewLang.value);
}

function joinRepoPath(repoRoot: string, relPath: string): string {
  const sep = repoRoot.includes('\\') ? '\\' : '/';
  const cleanRoot = repoRoot.replace(/[\\/]+$/, '');
  return `${cleanRoot}${sep}${relPath.replace(/\//g, sep)}`;
}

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

function openFileInTextCompare(file: GitChangedFile) {
  if (!result.value) return;
  const { repoRoot, leftRef: lRef, rightRef: rRef } = result.value;
  const leftRel = file.oldPath || file.path;
  const rightRel = file.path;
  const lPath = buildSideComparePath(repoRoot, lRef, leftRel, file.status === 'added');
  const rPath = buildSideComparePath(repoRoot, rRef, rightRel, file.status === 'deleted');
  const title = `${basename(file.path)} (${lRef} ⇄ ${rRef})`;
  emit('open-tab', 'textCompare', lPath, rPath, title);
}

function canCheckoutLeft(file: GitChangedFile): boolean {
  if (!result.value) return false;
  return result.value.leftRef !== REF_WORKING_TREE && file.status !== 'added';
}

function canCheckoutRight(file: GitChangedFile): boolean {
  if (!result.value) return false;
  return result.value.rightRef !== REF_WORKING_TREE && file.status !== 'deleted';
}

async function checkoutSide(file: GitChangedFile, side: 'left' | 'right') {
  if (!result.value) return;
  const sourceRef = side === 'left' ? result.value.leftRef : result.value.rightRef;
  const targetRel = side === 'left' ? file.oldPath || file.path : file.path;
  if (sourceRef === REF_WORKING_TREE) {
    emit('notify', '不能从工作区自身检出文件', 'error');
    return;
  }
  const ok = window.confirm(
    `确定将工作区文件 "${targetRel}" 恢复为 ${sourceRef} 版本吗？\n当前工作区未提交的改动将被覆盖。`,
  );
  if (!ok) return;

  try {
    await checkoutGitFile(result.value.repoRoot, sourceRef, targetRel);
    emit('notify', `已从 ${sourceRef} 检出 ${targetRel}`, 'success');
    await loadRepo(true);
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function openContextMenu(file: GitChangedFile, ev: MouseEvent) {
  ev.preventDefault();
  selectedFile.value = file;
  ctxMenu.value = { x: ev.clientX, y: ev.clientY, file };
}

async function copyFilePath(relPath: string) {
  try {
    await navigator.clipboard.writeText(relPath);
    emit('notify', `已复制路径: ${relPath}`, 'info');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function revealFileOnDisk(file: GitChangedFile) {
  if (!result.value) return;
  void revealInExplorer(joinRepoPath(result.value.repoRoot, file.path));
}

function setCommitAsRef(commit: GitCommitInfo, side: 'left' | 'right') {
  if (side === 'left') leftRef.value = commit.shortHash;
  else rightRef.value = commit.shortHash;
  void runCompare();
}

function compareSingleCommit(commit: GitCommitInfo) {
  leftRef.value = `${commit.shortHash}~1`;
  rightRef.value = commit.shortHash;
  void runCompare();
}

function sanitizeFileSlug(refName: string): string {
  return refName.replace(/[^a-zA-Z0-9._-]+/g, '-').slice(0, 32) || 'ref';
}

async function handleExportPatch() {
  if (!result.value) return;
  try {
    const patch = await exportGitDiffPatch(
      result.value.repoRoot,
      result.value.leftRef,
      result.value.rightRef,
    );
    if (!patch.trim()) {
      emit('notify', '当前两个引用之间没有可导出的补丁内容', 'info');
      return;
    }
    const name = `git-diff-${sanitizeFileSlug(result.value.leftRef)}-to-${sanitizeFileSlug(result.value.rightRef)}.patch`;
    const saved = await saveExportReport(name, patch, 'Git Patch', ['patch', 'diff']);
    if (saved) emit('notify', `Git Patch 已导出: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function handleExportHtml() {
  if (!result.value) return;
  try {
    const html = await exportGitDiffHtml(result.value.repoRoot, result.value);
    const name = `git-diff-${sanitizeFileSlug(result.value.leftRef)}-vs-${sanitizeFileSlug(result.value.rightRef)}.html`;
    const saved = await saveExportReport(name, html, 'HTML Report', ['html']);
    if (saved) emit('notify', `Git 对比 HTML 报告已导出: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

const manualDifftoolCommands = computed<string>(() => {
  const exe = (difftoolExeInput.value.trim() || 'cleardiff').replace(/\\/g, '/');
  return [
    'git config --global diff.tool cleardiff',
    `git config --global difftool.cleardiff.cmd '"${exe}" "$LOCAL" "$REMOTE"'`,
    'git config --global difftool.prompt false',
    'git config --global merge.tool cleardiff',
    `git config --global mergetool.cleardiff.cmd '"${exe}" "$LOCAL" "$REMOTE" "$BASE" "$MERGED"'`,
    'git config --global mergetool.cleardiff.trustExitCode true',
  ].join('\n');
});

async function applyGitDifftool() {
  difftoolBusy.value = true;
  difftoolOutput.value = '';
  try {
    const exeArg = difftoolExeInput.value.trim() || null;
    const summary = await configureGitExternalTool(exeArg);
    difftoolOutput.value = summary;
    emit('notify', '已成功将 ClearDiff 配置为全局 Git Difftool / Mergetool', 'success');
  } catch (err) {
    difftoolOutput.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    difftoolBusy.value = false;
  }
}

async function copyDifftoolCommands() {
  try {
    await navigator.clipboard.writeText(difftoolOutput.value || manualDifftoolCommands.value);
    emit('notify', '已复制 Git 配置命令到剪贴板', 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function handleSaveSession() {
  const root = (repoInfo.value?.repoRoot || repoInput.value).trim();
  if (!root) return;
  emit('save-session', root, `${leftRef.value.trim()}..${rightRef.value.trim()}`);
}

onMounted(() => {
  const pair = parseRefPair(props.rightPath || '');
  if (pair) {
    leftRef.value = pair[0];
    rightRef.value = pair[1];
  }
  if (repoInput.value.trim()) {
    void loadRepo(true);
  }
});
</script>

<template>
  <div class="session-view" @click="ctxMenu = null">
    <!-- Action Toolbar -->
    <div class="session-toolbar">
      <button
        class="btn primary"
        :disabled="loadingDiff || loadingRepo || !repoInput.trim()"
        @click="repoInfo ? runCompare() : loadRepo(true)"
      >
        <Icon name="refresh" :size="14" />
        {{ t('compare') }}
      </button>
      <button class="btn" :disabled="!repoInfo" @click="swapRefs" :title="t('swap')">
        <Icon name="swap" :size="14" />
      </button>

      <div class="toolbar-sep" />

      <!-- Status Filter Pills -->
      <button
        class="btn sm"
        :class="{ active: statusFilter === 'all' }"
        @click="statusFilter = 'all'"
      >
        {{ t('filterAll') }}
        <span v-if="result" class="git-pill-cnt">{{ result.stats.totalFiles }}</span>
      </button>
      <button
        class="btn sm"
        :class="{ active: statusFilter === 'modified' }"
        @click="statusFilter = 'modified'"
      >
        {{ gt('gitFilterModified') }}
        <span v-if="result" class="git-pill-cnt">{{ result.stats.modified }}</span>
      </button>
      <button
        class="btn sm"
        :class="{ active: statusFilter === 'added' }"
        @click="statusFilter = 'added'"
      >
        {{ gt('gitFilterAdded') }}
        <span v-if="result" class="git-pill-cnt">{{ result.stats.added }}</span>
      </button>
      <button
        class="btn sm"
        :class="{ active: statusFilter === 'deleted' }"
        @click="statusFilter = 'deleted'"
      >
        {{ gt('gitFilterDeleted') }}
        <span v-if="result" class="git-pill-cnt">{{ result.stats.deleted }}</span>
      </button>
      <button
        class="btn sm"
        :class="{ active: statusFilter === 'renamed' }"
        @click="statusFilter = 'renamed'"
      >
        {{ gt('gitFilterRenamed') }}
        <span v-if="result" class="git-pill-cnt">{{ result.stats.renamed }}</span>
      </button>

      <div class="toolbar-sep" />

      <!-- Filename Search Filter -->
      <div class="git-search-box">
        <Icon name="search" :size="13" class="git-search-icon" />
        <input
          v-model="searchQuery"
          class="input mono git-search-input"
          :placeholder="gt('gitSearchFiles')"
        />
        <button
          v-if="searchQuery"
          class="git-search-clear"
          title="清除筛选"
          @click="searchQuery = ''"
        >
          <Icon name="close" :size="11" />
        </button>
      </div>

      <button
        class="btn sm"
        :class="{ active: showCommits }"
        :disabled="!result"
        @click="showCommits = !showCommits"
      >
        <Icon :name="showCommits ? 'chevronDown' : 'chevronRight'" :size="12" />
        {{ gt('gitCommitLog') }}
        <span v-if="result" class="git-pill-cnt">{{ result.commits.length }}</span>
      </button>

      <button
        class="btn sm"
        :class="{ active: showPreview }"
        :disabled="!result"
        @click="togglePreviewPane"
      >
        <Icon name="textCompare" :size="13" />
        {{ gt('gitInlinePreview') }}
      </button>

      <div style="flex: 1" />

      <button class="btn sm" :disabled="!result" @click="handleExportPatch">
        <Icon name="download" :size="13" />
        {{ t('exportPatch') }}
      </button>
      <button class="btn sm" :disabled="!result" @click="handleExportHtml">
        <Icon name="download" :size="13" />
        {{ t('exportHtml') }}
      </button>
      <button class="btn sm" @click="showDifftoolModal = true">
        <Icon name="settings" :size="13" />
        {{ gt('gitDifftoolConfig') }}
      </button>
      <button class="btn sm" :disabled="!repoInput.trim()" @click="handleSaveSession">
        <Icon name="save" :size="13" />
        {{ t('saveSession') }}
      </button>
    </div>

    <!-- Repo Path Row -->
    <div class="git-repo-bar">
      <div class="path-box" style="flex: 1">
        <span class="side-pill base">{{ gt('gitRepo') }}</span>
        <input
          v-model="repoInput"
          class="input mono"
          :placeholder="gt('gitRepoPlaceholder')"
          @keydown.enter="loadRepo(true)"
        />
        <button class="btn sm" @click="browseRepo">
          <Icon name="folder" :size="13" />
          {{ t('browse') }}
        </button>
        <button class="btn sm" :disabled="!repoInput.trim() || loadingRepo" @click="loadRepo(true)">
          <Icon name="refresh" :size="13" />
        </button>
      </div>

      <div v-if="repoInfo" class="git-repo-badges">
        <span class="stat-pill blue" title="当前分支 / Current Branch">
          <Icon name="textMerge" :size="12" />
          {{ repoInfo.currentBranch }}
        </span>
        <span v-if="repoInfo.headShortSha" class="stat-pill mono">
          {{ repoInfo.headShortSha }}
        </span>
        <span class="stat-pill" :class="repoInfo.isDirty ? 'amber' : 'green'">
          {{ repoInfo.isDirty ? gt('gitDirty') : gt('gitClean') }}
        </span>
      </div>
    </div>

    <!-- Dual Ref Selector Grid -->
    <div class="path-bar-grid">
      <!-- Left Ref -->
      <div class="git-ref-box">
        <span class="side-pill left">{{ gt('gitLeftRef') }}</span>
        <select
          class="select git-ref-select"
          :value="knownRefsSet.has(leftRef) ? leftRef : ''"
          :disabled="!repoInfo"
          @change="onSelectLeftDropdown"
        >
          <option value="" disabled>快速选择引用...</option>
          <optgroup label="工作区 / 暂存区">
            <option :value="REF_WORKING_TREE">{{ gt('gitWorkingTree') }}</option>
            <option :value="REF_INDEX">{{ gt('gitIndex') }}</option>
            <option value="HEAD">HEAD</option>
            <option value="HEAD~1">HEAD~1</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.localBranches.length" label="本地分支 (Local)">
            <option v-for="b in repoInfo.localBranches" :key="`lb-l-${b}`" :value="b">{{ b }}</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.remoteBranches.length" label="远程分支 (Remote)">
            <option v-for="b in repoInfo.remoteBranches" :key="`rb-l-${b}`" :value="b">{{ b }}</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.tags.length" label="标签 (Tags)">
            <option v-for="tag in repoInfo.tags" :key="`tg-l-${tag}`" :value="tag">{{ tag }}</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.commits.length" label="最近提交 (Commits)">
            <option v-for="c in repoInfo.commits" :key="`cm-l-${c.hash}`" :value="c.shortHash">
              {{ c.shortHash }} — {{ c.subject.slice(0, 48) }} ({{ c.date }})
            </option>
          </optgroup>
        </select>
        <input
          v-model="leftRef"
          class="input mono git-ref-input"
          placeholder="HEAD / branch / sha"
          :disabled="!repoInfo"
          @keydown.enter="runCompare"
        />
      </div>

      <button class="btn ghost sm" :disabled="!repoInfo" @click="swapRefs" :title="t('swap')">
        <Icon name="swap" :size="14" />
      </button>

      <!-- Right Ref -->
      <div class="git-ref-box">
        <span class="side-pill right">{{ gt('gitRightRef') }}</span>
        <select
          class="select git-ref-select"
          :value="knownRefsSet.has(rightRef) ? rightRef : ''"
          :disabled="!repoInfo"
          @change="onSelectRightDropdown"
        >
          <option value="" disabled>快速选择引用...</option>
          <optgroup label="工作区 / 暂存区">
            <option :value="REF_WORKING_TREE">{{ gt('gitWorkingTree') }}</option>
            <option :value="REF_INDEX">{{ gt('gitIndex') }}</option>
            <option value="HEAD">HEAD</option>
            <option value="HEAD~1">HEAD~1</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.localBranches.length" label="本地分支 (Local)">
            <option v-for="b in repoInfo.localBranches" :key="`lb-r-${b}`" :value="b">{{ b }}</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.remoteBranches.length" label="远程分支 (Remote)">
            <option v-for="b in repoInfo.remoteBranches" :key="`rb-r-${b}`" :value="b">{{ b }}</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.tags.length" label="标签 (Tags)">
            <option v-for="tag in repoInfo.tags" :key="`tg-r-${tag}`" :value="tag">{{ tag }}</option>
          </optgroup>
          <optgroup v-if="repoInfo && repoInfo.commits.length" label="最近提交 (Commits)">
            <option v-for="c in repoInfo.commits" :key="`cm-r-${c.hash}`" :value="c.shortHash">
              {{ c.shortHash }} — {{ c.subject.slice(0, 48) }} ({{ c.date }})
            </option>
          </optgroup>
        </select>
        <input
          v-model="rightRef"
          class="input mono git-ref-input"
          placeholder="WORKING_TREE / branch"
          :disabled="!repoInfo"
          @keydown.enter="runCompare"
        />
      </div>
    </div>

    <!-- Quick Presets & Summary Stats Strip -->
    <div v-if="repoInfo" class="git-stats-bar">
      <div class="git-presets">
        <button
          class="btn ghost sm"
          :class="{ active: leftRef === 'HEAD' && rightRef === REF_WORKING_TREE }"
          @click="applyPreset('HEAD', REF_WORKING_TREE)"
        >
          {{ gt('gitPresetHeadWt') }}
        </button>
        <button
          class="btn ghost sm"
          :class="{ active: leftRef === 'HEAD' && rightRef === REF_INDEX }"
          @click="applyPreset('HEAD', REF_INDEX)"
        >
          {{ gt('gitPresetHeadIdx') }}
        </button>
        <button
          class="btn ghost sm"
          :class="{ active: leftRef === REF_INDEX && rightRef === REF_WORKING_TREE }"
          @click="applyPreset(REF_INDEX, REF_WORKING_TREE)"
        >
          {{ gt('gitPresetIdxWt') }}
        </button>
        <button
          v-if="repoInfo.commits.length >= 2"
          class="btn ghost sm"
          :class="{ active: leftRef === 'HEAD~1' && rightRef === 'HEAD' }"
          @click="applyPreset('HEAD~1', 'HEAD')"
        >
          {{ gt('gitPresetPrevHead') }}
        </button>
      </div>

      <div v-if="result" class="git-summary-pills">
        <span class="stat-pill">文件: {{ result.stats.totalFiles }}</span>
        <span class="stat-pill green">+{{ result.stats.totalAdditions }}</span>
        <span class="stat-pill red">-{{ result.stats.totalDeletions }}</span>
        <span v-if="result.stats.added" class="stat-pill green">A {{ result.stats.added }}</span>
        <span v-if="result.stats.modified" class="stat-pill amber">M {{ result.stats.modified }}</span>
        <span v-if="result.stats.deleted" class="stat-pill red">D {{ result.stats.deleted }}</span>
        <span v-if="result.stats.renamed" class="stat-pill blue">R {{ result.stats.renamed }}</span>
      </div>
    </div>

    <!-- Collapsible Commit Log Drawer -->
    <div v-if="showCommits && result" class="git-commits-drawer">
      <div class="git-drawer-header">
        <span style="font-weight: 600">
          {{ gt('gitCommitLog') }} ({{ result.leftRef }} ⇄ {{ result.rightRef }} · {{ result.commits.length }})
        </span>
        <button class="btn ghost sm" @click="showCommits = false">
          <Icon name="close" :size="12" />
        </button>
      </div>
      <div v-if="result.commits.length === 0" class="git-drawer-empty">
        仅当左右两侧均为分支 / 标签 / 提交引用且存在提交历史差异时显示提交列表
      </div>
      <div v-else class="git-commits-list">
        <div v-for="c in result.commits" :key="c.hash" class="git-commit-row">
          <span class="git-commit-sha mono">{{ c.shortHash }}</span>
          <span class="git-commit-subject" :title="c.subject">{{ c.subject }}</span>
          <span class="git-commit-meta">{{ c.author }}</span>
          <span class="git-commit-date mono">{{ c.date }}</span>
          <div class="git-commit-actions">
            <button class="btn ghost sm" @click="setCommitAsRef(c, 'left')">{{ gt('gitSetLeft') }}</button>
            <button class="btn ghost sm" @click="setCommitAsRef(c, 'right')">{{ gt('gitSetRight') }}</button>
            <button class="btn sm" @click="compareSingleCommit(c)">{{ gt('gitCompareCommit') }}</button>
          </div>
        </div>
      </div>
    </div>

    <!-- Main Content: Changed Files Table + Inline Diff Preview -->
    <div v-if="result" class="git-main-split">
      <!-- Changed Files Table -->
      <div class="git-files-pane" :class="{ 'with-preview': showPreview }">
        <div v-if="filteredFiles.length === 0" class="empty-state" style="padding: 24px">
          <Icon name="check" :size="32" />
          <div style="font-size: 13px; font-weight: 600">
            {{ result.files.length === 0 ? gt('gitNoChanges') : '当前筛选条件下没有匹配文件' }}
          </div>
        </div>

        <table v-else class="git-table">
          <thead>
            <tr>
              <th style="width: 96px">状态</th>
              <th>文件路径 / Changed Path</th>
              <th style="width: 220px">行变更 / Diff Bar</th>
              <th style="width: 210px; text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="file in filteredFiles"
              :key="`${file.oldPath || ''}:${file.path}`"
              class="git-row"
              :class="[statusMeta(file.status).cls, { selected: selectedFile?.path === file.path }]"
              @click="selectFileRow(file)"
              @dblclick="openFileInTextCompare(file)"
              @contextmenu="openContextMenu(file, $event)"
            >
              <td>
                <span class="git-badge" :class="statusMeta(file.status).cls">
                  {{ statusMeta(file.status).code }} · {{ statusMeta(file.status).label }}
                </span>
              </td>
              <td class="git-path-cell mono" :title="file.oldPath ? `${file.oldPath} → ${file.path}` : file.path">
                <span v-if="file.oldPath" class="git-old-path">{{ file.oldPath }} → </span>
                <span class="git-path-dir">{{ splitDirAndName(file.path).dir }}</span>
                <span class="git-path-name">{{ splitDirAndName(file.path).name }}</span>
                <span v-if="file.isBinary" class="git-bin-pill">BIN</span>
              </td>
              <td class="git-stat-cell">
                <div class="git-stat-inner">
                  <template v-if="file.isBinary">
                    <span class="git-bin-pill">Binary</span>
                  </template>
                  <template v-else>
                    <span class="git-num-add">+{{ file.additions }}</span>
                    <span class="git-num-del">-{{ file.deletions }}</span>
                    <div class="git-diffbar-track">
                      <div
                        class="git-diffbar-fill"
                        :style="{ width: `${diffBarMetrics(file).widthPct}%` }"
                      >
                        <span
                          class="git-diffbar-add"
                          :style="{ width: `${diffBarMetrics(file).addPct}%` }"
                        />
                        <span
                          class="git-diffbar-del"
                          :style="{ width: `${diffBarMetrics(file).delPct}%` }"
                        />
                      </div>
                    </div>
                  </template>
                </div>
              </td>
              <td class="git-actions-cell" @click.stop>
                <button
                  class="btn ghost sm"
                  :title="t('openDiffTab')"
                  @click="openFileInTextCompare(file)"
                >
                  <Icon name="textCompare" :size="13" />
                </button>
                <button
                  class="btn ghost sm"
                  :disabled="!canCheckoutLeft(file)"
                  :title="`${gt('gitCheckoutLeft')} (${result.leftRef})`"
                  @click="checkoutSide(file, 'left')"
                >
                  <Icon name="arrowLeft" :size="12" />
                  {{ gt('gitCheckoutLeft') }}
                </button>
                <button
                  class="btn ghost sm"
                  :disabled="!canCheckoutRight(file)"
                  :title="`${gt('gitCheckoutRight')} (${result.rightRef})`"
                  @click="checkoutSide(file, 'right')"
                >
                  <Icon name="arrowRight" :size="12" />
                  {{ gt('gitCheckoutRight') }}
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <!-- Inline Side-by-Side Diff Preview Pane -->
      <div v-if="showPreview" class="git-preview-pane">
        <div class="git-preview-header">
          <div class="git-preview-title">
            <Icon name="file" :size="13" />
            <span class="mono" style="font-weight: 600">
              {{ selectedFile ? selectedFile.path : '点击上方变更文件以预览差异' }}
            </span>
            <template v-if="selectedFile && result">
              <span class="side-pill left">{{ result.leftRef }}</span>
              <span style="color: var(--text-muted)">⇄</span>
              <span class="side-pill right">{{ result.rightRef }}</span>
            </template>
            <template v-if="previewDiff">
              <span class="stat-pill">{{ previewDiff.stats.totalHunks }} 差异块</span>
              <span class="stat-pill amber">改 {{ previewDiff.stats.changedLines }}</span>
              <span class="stat-pill red">删 {{ previewDiff.stats.leftOnlyLines }}</span>
              <span class="stat-pill green">增 {{ previewDiff.stats.rightOnlyLines }}</span>
            </template>
          </div>
          <div style="display: flex; align-items: center; gap: 6px">
            <button
              v-if="selectedFile"
              class="btn sm"
              :class="{ active: previewDiffsOnly }"
              @click="previewDiffsOnly = !previewDiffsOnly"
            >
              {{ t('filterDiffs') }}
            </button>
            <button
              v-if="selectedFile"
              class="btn primary sm"
              @click="openFileInTextCompare(selectedFile)"
            >
              <Icon name="textCompare" :size="13" />
              {{ t('openDiffTab') }}
            </button>
          </div>
        </div>

        <div v-if="!selectedFile" class="git-preview-empty">
          单击文件行实时预览双栏差异，双击文件行在新标签页打开完整文本对比（支持编辑与逐块合并）
        </div>
        <div v-else-if="previewLoading" class="git-preview-empty">
          正在加载 {{ selectedFile.path }} 差异内容...
        </div>
        <div v-else-if="previewError" class="git-preview-empty" style="color: var(--diff-red)">
          {{ previewError }}
        </div>
        <div
          v-else-if="selectedFile.isBinary || previewLeftDoc?.isBinary || previewRightDoc?.isBinary"
          class="git-preview-empty"
        >
          二进制文件 ({{ selectedFile.path }})，不支持文本差异预览
        </div>
        <div v-else-if="previewDiff" class="git-preview-body">
          <table class="git-diff-table">
            <tbody>
              <tr
                v-for="row in previewRows"
                :key="row.rowIndex"
                class="git-diff-row"
                :class="`rk-${row.kind}`"
              >
                <td class="git-ln">{{ row.leftLineNo ?? '' }}</td>
                <td
                  class="git-code left"
                  :class="{
                    'cell-del': row.kind === 'leftOnly',
                    'cell-chg-l': row.kind === 'changed',
                    'cell-empty': row.leftLineNo == null,
                  }"
                >
                  <pre v-html="renderPreviewCode(row.leftText, row.leftSpans, 'l')" />
                </td>
                <td class="git-ln">{{ row.rightLineNo ?? '' }}</td>
                <td
                  class="git-code right"
                  :class="{
                    'cell-add': row.kind === 'rightOnly',
                    'cell-chg-r': row.kind === 'changed',
                    'cell-empty': row.rightLineNo == null,
                  }"
                >
                  <pre v-html="renderPreviewCode(row.rightText, row.rightSpans, 'r')" />
                </td>
              </tr>
            </tbody>
          </table>
          <div v-if="previewTruncated && selectedFile" class="git-preview-more">
            <span>仅展示前 {{ MAX_PREVIEW_ROWS }} 行预览</span>
            <button class="btn sm primary" @click="openFileInTextCompare(selectedFile)">
              在完整文本对比标签页查看全部
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- Empty State -->
    <div v-else class="empty-state">
      <Icon name="textMerge" :size="46" />
      <div style="font-size: 14px; font-weight: 600">{{ gt('gitCompare') }}</div>
      <div style="max-width: 520px">{{ gt('gitSelectRepoHint') }}</div>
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
        @click="openFileInTextCompare(ctxMenu.file); ctxMenu = null"
      >
        <Icon name="textCompare" :size="13" />
        {{ t('openDiffTab') }}
      </button>
      <div class="git-ctx-sep" />
      <button
        class="git-ctx-item"
        :disabled="!canCheckoutLeft(ctxMenu.file)"
        @click="checkoutSide(ctxMenu.file, 'left'); ctxMenu = null"
      >
        <Icon name="arrowLeft" :size="13" />
        {{ gt('gitCheckoutLeft') }} ({{ result.leftRef }})
      </button>
      <button
        class="git-ctx-item"
        :disabled="!canCheckoutRight(ctxMenu.file)"
        @click="checkoutSide(ctxMenu.file, 'right'); ctxMenu = null"
      >
        <Icon name="arrowRight" :size="13" />
        {{ gt('gitCheckoutRight') }} ({{ result.rightRef }})
      </button>
      <div class="git-ctx-sep" />
      <button
        class="git-ctx-item"
        @click="copyFilePath(ctxMenu.file.path); ctxMenu = null"
      >
        <Icon name="file" :size="13" />
        {{ gt('gitCopyPath') }}
      </button>
      <button
        class="git-ctx-item"
        @click="revealFileOnDisk(ctxMenu.file); ctxMenu = null"
      >
        <Icon name="folder" :size="13" />
        {{ t('openInExplorer') }}
      </button>
    </div>

    <!-- Git Difftool / Mergetool Setup Modal -->
    <div
      v-if="showDifftoolModal"
      class="modal-backdrop"
      @click.self="showDifftoolModal = false"
    >
      <div class="modal-card" style="width: 620px">
        <div class="modal-header">
          <div style="display: flex; align-items: center; gap: 8px">
            <Icon name="settings" :size="15" />
            <span>{{ gt('gitDifftoolTitle') }}</span>
          </div>
          <button class="btn ghost sm" @click="showDifftoolModal = false">
            <Icon name="close" :size="13" />
          </button>
        </div>
        <div class="modal-body" style="display: flex; flex-direction: column; gap: 12px">
          <div style="color: var(--text-secondary); line-height: 1.55">
            配置完成后，在任意终端执行 <code>git difftool</code> 或 <code>git mergetool</code> 即可自动拉起 ClearDiff 进行双栏对比或三路冲突合并。
          </div>
          <div style="display: flex; flex-direction: column; gap: 5px">
            <label style="font-size: 11.5px; color: var(--text-secondary)">
              ClearDiff 可执行文件路径（留空则自动使用当前运行程序路径）
            </label>
            <input
              v-model="difftoolExeInput"
              class="input mono"
              placeholder="例如: C:\Program Files\ClearDiff\cleardiff.exe（留空自动检测）"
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
  </div>
</template>

<style scoped>
.git-pill-cnt {
  display: inline-block;
  padding: 0 5px;
  border-radius: 8px;
  font-size: 10.5px;
  background: var(--bg-surface);
  color: var(--text-secondary);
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
  width: 190px;
  padding-left: 25px;
  padding-right: 22px;
  height: 24px;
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

.git-repo-bar {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.git-repo-badges {
  display: flex;
  align-items: center;
  gap: 6px;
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
}
.git-ref-input {
  width: 155px;
  flex-shrink: 0;
}

.git-stats-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 4px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-shrink: 0;
  flex-wrap: wrap;
}
.git-presets,
.git-summary-pills {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.git-commits-drawer {
  max-height: 195px;
  display: flex;
  flex-direction: column;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.git-drawer-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 4px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.5px;
}
.git-drawer-empty {
  padding: 12px 16px;
  color: var(--text-muted);
  font-size: 12px;
}
.git-commits-list {
  overflow-y: auto;
  flex: 1;
}
.git-commit-row {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 4px 12px;
  border-bottom: 1px solid var(--border-subtle);
  font-size: 12px;
}
.git-commit-row:hover {
  background: var(--bg-hover);
}
.git-commit-sha {
  color: var(--diff-blue);
  font-weight: 600;
  width: 68px;
  flex-shrink: 0;
}
.git-commit-subject {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-commit-meta {
  color: var(--text-secondary);
  width: 110px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex-shrink: 0;
}
.git-commit-date {
  color: var(--text-muted);
  font-size: 11px;
  width: 112px;
  flex-shrink: 0;
}
.git-commit-actions {
  display: flex;
  align-items: center;
  gap: 3px;
  flex-shrink: 0;
}

.git-main-split {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.git-files-pane {
  flex: 1;
  min-height: 0;
  overflow: auto;
}
.git-files-pane.with-preview {
  flex: 0 0 46%;
  border-bottom: 2px solid var(--border);
}

.git-table {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
  font-size: 12.2px;
}
.git-table thead th {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  font-weight: 600;
  text-align: left;
  padding: 6px 10px;
  border-bottom: 1px solid var(--border);
  border-right: 1px solid var(--border-subtle);
  white-space: nowrap;
}
.git-row {
  cursor: pointer;
  border-bottom: 1px solid var(--border-subtle);
}
.git-row:hover {
  background: var(--bg-hover);
}
.git-row.selected {
  background: var(--bg-active) !important;
}
.git-row td {
  padding: 4px 10px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  border-right: 1px solid var(--border-subtle);
}

.git-badge {
  display: inline-block;
  padding: 1px 6px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 600;
}
.git-badge.st-added {
  color: var(--diff-green);
  background: var(--diff-green-bg);
}
.git-badge.st-modified {
  color: var(--diff-amber);
  background: var(--diff-amber-bg);
}
.git-badge.st-deleted {
  color: var(--diff-red);
  background: var(--diff-red-bg);
}
.git-badge.st-renamed {
  color: var(--diff-blue);
  background: var(--diff-blue-bg);
}
.git-badge.st-type {
  color: var(--diff-purple);
  background: var(--diff-purple-bg);
}

.git-path-cell {
  font-size: 12px;
}
.git-old-path {
  color: var(--text-muted);
}
.git-path-dir {
  color: var(--text-secondary);
}
.git-path-name {
  color: var(--text-primary);
  font-weight: 600;
}
.git-bin-pill {
  display: inline-block;
  margin-left: 6px;
  padding: 0 5px;
  border-radius: 3px;
  font-size: 10.5px;
  font-weight: 600;
  color: var(--diff-purple);
  background: var(--diff-purple-bg);
}

.git-stat-cell {
  font-family: var(--font-mono);
  font-size: 11.4px;
}
.git-stat-inner {
  display: flex;
  align-items: center;
  gap: 6px;
}
.git-num-add {
  color: var(--diff-green);
  font-weight: 600;
  min-width: 36px;
  text-align: right;
}
.git-num-del {
  color: var(--diff-red);
  font-weight: 600;
  min-width: 36px;
  text-align: right;
}
.git-diffbar-track {
  flex: 1;
  height: 7px;
  background: var(--bg-elevated);
  border-radius: 4px;
  overflow: hidden;
}
.git-diffbar-fill {
  display: flex;
  height: 100%;
  border-radius: 4px;
  overflow: hidden;
}
.git-diffbar-add {
  background: var(--diff-green);
  height: 100%;
}
.git-diffbar-del {
  background: var(--diff-red);
  height: 100%;
}

.git-actions-cell {
  text-align: right;
  white-space: nowrap;
}

.git-preview-pane {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  overflow: hidden;
}
.git-preview-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 5px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.git-preview-title {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  flex-wrap: wrap;
}
.git-preview-empty {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--text-muted);
  font-size: 12.5px;
  padding: 20px;
}
.git-preview-body {
  flex: 1;
  min-height: 0;
  overflow: auto;
}
.git-diff-table {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
  font-family: var(--font-mono);
  font-size: 12px;
}
.git-diff-row td {
  vertical-align: top;
  padding: 0;
  border-bottom: 1px solid var(--border-subtle);
}
.git-ln {
  width: 46px;
  text-align: right;
  padding: 1px 7px !important;
  color: var(--text-muted);
  background: var(--bg-gutter);
  border-right: 1px solid var(--border-subtle);
  user-select: none;
}
.git-code {
  border-right: 1px solid var(--border-subtle);
}
.git-code pre {
  margin: 0;
  padding: 1px 8px;
  white-space: pre;
  overflow-x: hidden;
  text-overflow: ellipsis;
  line-height: 1.5;
  font-family: inherit;
}
.git-code.cell-del,
.git-code.cell-chg-l {
  background: var(--diff-red-bg);
}
.git-code.cell-add,
.git-code.cell-chg-r {
  background: var(--diff-green-bg);
}
.git-code.cell-empty {
  background: var(--hatch-bg);
}
.git-code :deep(mark.git-hl-l) {
  background: var(--diff-red-inline);
  color: var(--text-primary);
  border-radius: 2px;
}
.git-code :deep(mark.git-hl-r) {
  background: var(--diff-green-inline);
  color: var(--text-primary);
  border-radius: 2px;
}
.git-preview-more {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 10px;
  background: var(--bg-surface);
  color: var(--text-secondary);
  border-top: 1px solid var(--border);
}

.git-ctx-menu {
  position: fixed;
  z-index: 950;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 7px;
  padding: 4px;
  min-width: 210px;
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

.mono {
  font-family: var(--font-mono);
}
</style>
