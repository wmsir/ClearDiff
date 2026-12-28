<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue';
import Icon from './Icon.vue';
import IdeaDiffPane from './IdeaDiffPane.vue';
import SessionContextMenu, { type SessionCtxMenuState } from './SessionContextMenu.vue';
import { t, tr } from '../i18n';
import {
  applyPatchText,
  applyPatchToDirectory,
  buildPatchSideBySidePreview,
  isHarmonyRuntime,
  parseUnifiedPatch,
  pickFile,
  pickFolder,
  readClipboardText,
  readTextFile,
  saveFileDialog,
  saveTextFile,
} from '../api/ipc';
import type {
  AppliedHunk,
  DirectoryPatchAction,
  DirectoryPatchResult,
  PatchApplyOptions,
  PatchApplyResult,
  PatchVisualFile,
  PatchVisualPreview,
  RejectedHunk,
  RejectedHunkReason,
  SessionKind,
  UnifiedPatch,
} from '../api/types';
import { appConfirm, appPrompt } from '../composables/useAppDialog';
import { basename, countLines, detectLanguage, highlightCodeLine } from '../utils/format';
import { isDocumentPath, plainExportName } from '../utils/documentKinds';



const props = defineProps<{
  leftPath: string;
  rightPath: string;
  fontSize?: number;
  fontFamily?: string;
  tabSize?: number;
  wordWrap?: boolean;
  showLineNumbers?: boolean;
  refreshNonce?: number;
  refreshPaths?: string[];
  defaultOptions?: Record<string, unknown>;
  initialTargetText?: string;
  initialPatchText?: string;
}>();

const emit = defineEmits<{
  (e: 'update-paths', targetPath: string, patchPath: string): void;
  (e: 'save-session', targetPath: string, patchPath: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
  (e: 'update-default-options', opts: Record<string, unknown>): void;
  (e: 'dirty-change', dirty: boolean): void;
  (e: 'open-tab', kind: SessionKind, leftPath: string, rightPath: string): void;
}>();

const rootRef = ref<HTMLElement | null>(null);
const diffPaneRef = ref<InstanceType<typeof IdeaDiffPane> | null>(null);
const sessionCtxMenu = ref<SessionCtxMenuState | null>(null);
const LARGE_RAW_PREVIEW_THRESHOLD = 512 * 1024;

const targetPathInput = ref(props.leftPath ?? '');
const patchPathInput = ref(props.rightPath ?? '');
const hasInitialTarget = Boolean((props.leftPath ?? '').trim() || (props.initialTargetText ?? '').trim());
const hasInitialPatch = Boolean((props.rightPath ?? '').trim() || (props.initialPatchText ?? '').trim());
const applyMode = ref<'reader' | 'singleFile' | 'directory'>(
  !hasInitialTarget && hasInitialPatch ? 'reader' : 'singleFile',
);
const targetDirInput = ref('');
const batchRunning = ref(false);
const batchResult = shallowRef<DirectoryPatchResult | null>(null);
const batchError = ref<string | null>(null);
const targetText = ref(props.initialTargetText ?? '');
const patchText = ref(props.initialPatchText ?? '');
const targetEncoding = ref('UTF-8');
const targetEol = ref('LF');
const targetBom = ref(false);
const visualPreview = shallowRef<PatchVisualPreview | null>(null);
const selectedReaderFileIndex = ref(0);
const readerFileFilter = ref('');
const showReaderHeaders = ref(false);
const readerWordWrap = ref(Boolean(props.wordWrap));
watch(
  () => props.wordWrap,
  (v) => {
    if (v != null) readerWordWrap.value = v;
  },
);

const options = ref<Required<Pick<PatchApplyOptions, 'fuzz' | 'ignoreWhitespace' | 'reverse'>> & { maxOffset: number | null }>({
  fuzz: 2,
  maxOffset: null,
  ignoreWhitespace: false,
  reverse: false,
});

function applyInitialDefaultOptions(raw: Record<string, unknown> | undefined) {
  if (!raw) return;
  if (typeof raw.fuzz === 'number' && raw.fuzz >= 0 && raw.fuzz <= 5) {
    options.value.fuzz = Math.round(raw.fuzz);
  }
  if (typeof raw.ignoreWhitespace === 'boolean') {
    options.value.ignoreWhitespace = raw.ignoreWhitespace;
  }
  if (typeof raw.reverse === 'boolean') {
    options.value.reverse = raw.reverse;
  }
}

applyInitialDefaultOptions(props.defaultOptions);

function emitDefaultOptions() {
  emit('update-default-options', {
    fuzz: options.value.fuzz,
    ignoreWhitespace: options.value.ignoreWhitespace,
    reverse: options.value.reverse,
  });
}

const parsedPatch = shallowRef<UnifiedPatch | null>(null);
const selectedFileIndex = ref(0);
const parseError = ref<string | null>(null);
const applyResult = shallowRef<PatchApplyResult | null>(null);
const previewOutputText = ref('');
const outputEditedManually = ref(false);
const outputDirty = ref(false);
watch([outputDirty, outputEditedManually], ([d, m]) => emit('dirty-change', d || m), { immediate: true });
const showRawInputs = ref(!props.leftPath && !props.rightPath && !props.initialPatchText);
const expandedRejected = shallowRef<Set<number>>(new Set());
const targetLineCount = computed(() => countLines(targetText.value));
const patchLineCount = computed(() => countLines(patchText.value));
const computing = ref(false);

let applySeq = 0;
let debounceTimer: number | null = null;

const activeFilePatch = computed(() => {
  const files = parsedPatch.value?.files ?? [];
  return files[selectedFileIndex.value] ?? null;
});

const filteredVisualFiles = computed<Array<{ file: PatchVisualFile; index: number }>>(() => {
  const files = visualPreview.value?.files ?? [];
  const q = readerFileFilter.value.trim().toLowerCase();
  const out: Array<{ file: PatchVisualFile; index: number }> = [];
  for (let i = 0; i < files.length; i++) {
    const f = files[i];
    if (!q || f.newPath.toLowerCase().includes(q) || f.oldPath.toLowerCase().includes(q)) {
      out.push({ file: f, index: i });
    }
  }
  return out;
});

const activeVisualFile = computed<PatchVisualFile | null>(() => {
  const files = visualPreview.value?.files ?? [];
  return files[selectedReaderFileIndex.value] ?? files[0] ?? null;
});

const readerFileLang = computed(() => {
  const f = activeVisualFile.value;
  if (!f) return 'plaintext';
  const hint = f.newPath && f.newPath !== '/dev/null' ? f.newPath : f.oldPath;
  return hint ? detectLanguage(hint) : 'plaintext';
});

const readerCodeStyle = computed<Record<string, string>>(() => {
  const s: Record<string, string> = {
    fontSize: `${props.fontSize || 12.5}px`,
    tabSize: String(props.tabSize || 4),
  };
  if (props.fontFamily && props.fontFamily.trim()) {
    s.fontFamily = props.fontFamily.trim();
  }
  return s;
});

function visualFileDisplayPath(f: PatchVisualFile): string {
  if (f.status === 'renamed' && f.oldPath && f.newPath && f.oldPath !== f.newPath) {
    return `${f.oldPath} → ${f.newPath}`;
  }
  if (f.newPath && f.newPath !== '/dev/null') return f.newPath;
  return f.oldPath || tr('未命名文件', 'Unnamed file');
}

function visualStatusLabel(status: string): string {
  switch (status) {
    case 'added':
      return tr('新增', 'Added');
    case 'deleted':
      return tr('删除', 'Deleted');
    case 'renamed':
      return tr('重命名', 'Renamed');
    default:
      return tr('修改', 'Modified');
  }
}

function visualStatusCode(status: string): string {
  switch (status) {
    case 'added':
      return 'A';
    case 'deleted':
      return 'D';
    case 'renamed':
      return 'R';
    default:
      return 'M';
  }
}

function renderReaderLineHtml(text: string): string {
  if (!text) return '&nbsp;';
  return highlightCodeLine(text, readerFileLang.value);
}

const previewLanguage = computed(() => {
  const hint =
    targetPathInput.value.trim() ||
    activeFilePatch.value?.newPath ||
    activeFilePatch.value?.oldPath ||
    '';
  return hint ? detectLanguage(hint) : 'plaintext';
});

const targetLabel = computed(() => {
  if (targetPathInput.value.trim()) return targetPathInput.value.trim();
  if (activeFilePatch.value?.oldPath && activeFilePatch.value.oldPath !== '/dev/null') {
    return `${activeFilePatch.value.oldPath} (${tr('原始', 'Original')})`;
  }
  return tr('目标原文', 'Target Original');
});

const outputLabel = computed(() => {
  const base =
    targetPathInput.value.trim() ||
    (activeFilePatch.value?.newPath && activeFilePatch.value.newPath !== '/dev/null'
      ? activeFilePatch.value.newPath
      : '');
  return base
    ? `${base} (${tr('补丁预览', 'Patched Preview')})`
    : tr('补丁应用结果预览', 'Patched Output Preview');
});

type HunkRowItem =
  | { status: 'applied'; data: AppliedHunk }
  | { status: 'rejected'; data: RejectedHunk };

const hunkEntries = computed<HunkRowItem[]>(() => {
  if (!applyResult.value) return [];
  const items: HunkRowItem[] = [];
  for (const a of applyResult.value.appliedHunks) {
    items.push({ status: 'applied', data: a });
  }
  for (const r of applyResult.value.rejectedHunks) {
    items.push({ status: 'rejected', data: r });
  }
  items.sort((a, b) => a.data.index - b.data.index);
  return items;
});

function rejectReasonLabel(reason: RejectedHunkReason): string {
  switch (reason) {
    case 'alreadyApplied':
      return tr('已应用', 'Already Applied');
    case 'outOfRange':
      return tr('超出范围', 'Out of Range');
    default:
      return tr('上下文不匹配', 'Context Mismatch');
  }
}

function batchActionLabel(action: DirectoryPatchAction): string {
  switch (action) {
    case 'create':
      return t('gitFilterAdded');
    case 'delete':
      return t('gitFilterDeleted');
    case 'rename':
      return t('gitFilterRenamed');
    default:
      return t('gitFilterModified');
  }
}

async function browseTargetDir() {
  const picked = await pickFolder(t('patch.adv.pickTargetDir'));
  if (!picked) return;
  targetDirInput.value = picked;
  batchResult.value = null;
  batchError.value = null;
}

async function runDirectoryPatch(dryRun: boolean) {
  const rootDir = targetDirInput.value.trim();
  const rawPatch = patchText.value;
  if (!rootDir) {
    emit('notify', t('patch.adv.pickTargetDir'), 'info');
    return;
  }
  if (!rawPatch.trim()) {
    emit('notify', t('patchApply'), 'info');
    return;
  }
  if (!dryRun) {
    const ok = await appConfirm(
      `${t('patch.adv.batchApplyRun')}\n${rootDir}\n\n${t('patch.adv.batchRollbackNotice')}`,
      {
        title: t('patch.adv.batchApplyRun'),
        confirmText: t('confirm'),
        cancelText: t('cancel'),
      },
    );
    if (!ok) return;
  }

  batchRunning.value = true;
  batchError.value = null;
  try {
    const res = await applyPatchToDirectory(rootDir, rawPatch, dryRun, options.value.reverse);
    batchResult.value = res;
    const summaryText = `${dryRun ? t('patch.adv.batchApplyDryRun') : t('patch.adv.batchApplyRun')}: ${res.filesSucceeded}/${res.filesTotal}`;
    emit('status', summaryText);
    if (res.clean) {
      emit('notify', summaryText, 'success');
    } else if (res.rolledBack) {
      emit('notify', `${summaryText} · ${t('patch.adv.batchRollbackNotice')}`, 'error');
    } else {
      emit('notify', `${summaryText} (${res.filesFailed})`, 'error');
    }
  } catch (err) {
    batchError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    batchRunning.value = false;
  }
}

function updateStatusBar() {
  if (parseError.value) {
    emit('status', tr('应用补丁 · 补丁解析错误', 'Apply Patch · Parse Error'));
    return;
  }
  if (applyMode.value === 'reader') {
    const vp = visualPreview.value;
    if (!vp) {
      emit('status', tr('并排差异阅读 · 请打开或粘贴 .patch / .diff 文件', 'Side-by-Side Reader · Open or paste a .patch / .diff file'));
      return;
    }
    emit(
      'status',
      `${tr('并排差异阅读', 'Side-by-Side Reader')} · ${vp.totalFiles} ${tr('个文件', 'files')} (+${vp.totalAddedLines} / -${vp.totalRemovedLines})`,
    );
    return;
  }
  const r = applyResult.value;
  if (!r) {
    emit('status', tr('应用补丁 · 请选择或粘贴目标文本与补丁', 'Apply Patch · Choose or paste target & patch'));
    return;
  }
  const applied = r.appliedHunks.length;
  const rejected = r.rejectedHunks.length;
  const offsetText = r.maxOffset !== 0 ? ` · ${tr('最大偏移', 'Max offset')} ${r.maxOffset > 0 ? `+${r.maxOffset}` : r.maxOffset}` : '';
  const fuzzText = r.maxFuzz > 0 ? ` · Fuzz ${r.maxFuzz}` : '';
  emit(
    'status',
    t('msg.patch.statusSummary', {
      applied,
      total: r.totalHunks,
      rejected,
      offsetText,
      fuzzText,
    }),
  );
}

async function runPatchPreview() {
  const seq = ++applySeq;
  const rawPatch = patchText.value;
  if (!rawPatch.trim()) {
    parsedPatch.value = null;
    visualPreview.value = null;
    parseError.value = null;
    applyResult.value = null;
    previewOutputText.value = targetText.value;
    outputDirty.value = false;
    outputEditedManually.value = false;
    updateStatusBar();
    return;
  }

  computing.value = true;
  parseError.value = null;
  try {
    const [parsed, preview] = await Promise.all([
      parseUnifiedPatch(rawPatch),
      buildPatchSideBySidePreview(rawPatch).catch(() => null),
    ]);
    if (seq !== applySeq) return;
    parsedPatch.value = parsed;
    visualPreview.value = preview;
    if (selectedFileIndex.value >= parsed.files.length) {
      selectedFileIndex.value = 0;
    }
    if (preview && selectedReaderFileIndex.value >= preview.files.length) {
      selectedReaderFileIndex.value = 0;
    }
    if (applyMode.value === 'directory' || applyMode.value === 'reader') {
      updateStatusBar();
      return;
    }

    const res = await applyPatchText(
      targetText.value,
      rawPatch,
      selectedFileIndex.value,
      options.value,
    );
    if (seq !== applySeq) return;
    applyResult.value = res;
    previewOutputText.value = res.output;
    outputEditedManually.value = false;
    outputDirty.value = res.appliedHunks.length > 0 && res.output !== targetText.value;
    updateStatusBar();
  } catch (err) {
    if (seq !== applySeq) return;
    parseError.value = String(err);
    parsedPatch.value = null;
    visualPreview.value = null;
    applyResult.value = null;
    previewOutputText.value = targetText.value;
    outputDirty.value = false;
    outputEditedManually.value = false;
    updateStatusBar();
  } finally {
    if (seq === applySeq) computing.value = false;
  }
}

watch(applyMode, (nextMode) => {
  if (nextMode === 'singleFile' && patchText.value.trim() && !applyResult.value) {
    void runPatchPreview();
    return;
  }
  if (nextMode === 'reader' && patchText.value.trim() && !visualPreview.value) {
    void runPatchPreview();
    return;
  }
  updateStatusBar();
});

async function confirmDiscardManualEdits(): Promise<boolean> {
  if (!outputEditedManually.value) return true;
  return appConfirm(
    tr('你已手动编辑补丁预览输出，继续将覆盖未保存的手动修改，是否继续？', 'You have manual edits in the patched output. Continuing will overwrite them. Continue?'),
    { title: tr('覆盖手动编辑', 'Overwrite Manual Edits'), danger: true },
  );
}

function schedulePatchPreview() {
  if (debounceTimer != null) window.clearTimeout(debounceTimer);
  // Avoid blocking the main thread on every keystroke when raw target/patch exceeds 512 KB
  if (targetText.value.length + patchText.value.length > LARGE_RAW_PREVIEW_THRESHOLD) {
    emit('status', tr('文本较大，已暂停实时重算，请点击「重新应用补丁」刷新预览', 'Large input — live auto-preview paused; click Re-apply Patch to refresh'));
    return;
  }
  debounceTimer = window.setTimeout(() => {
    void runPatchPreview();
  }, 160);
}

let lastAppliedOptions = { ...options.value };

async function onOptionsChange() {
  if (!(await confirmDiscardManualEdits())) {
    options.value = { ...lastAppliedOptions };
    return;
  }
  lastAppliedOptions = { ...options.value };
  emitDefaultOptions();
  void runPatchPreview();
}

async function onManualPreviewClick() {
  if (!(await confirmDiscardManualEdits())) return;
  void runPatchPreview();
}

async function selectPatchFile(idx: number) {
  if (selectedFileIndex.value === idx) return;
  if (!(await confirmDiscardManualEdits())) return;
  selectedFileIndex.value = idx;
  expandedRejected.value = new Set();
  void runPatchPreview();
}

async function loadTargetFile(skipPreview = false) {
  const p = targetPathInput.value.trim();
  if (!p) return;
  try {
    const doc = await readTextFile(p);
    targetText.value = doc.content;
    targetEncoding.value = doc.hasBom && doc.encoding === 'UTF-8' ? 'UTF-8 BOM' : doc.encoding;
    targetEol.value = doc.lineEnding === 'MIXED' ? 'LF' : doc.lineEnding;
    targetBom.value = doc.hasBom;
    if (!skipPreview) {
      if (applyMode.value === 'reader') {
        applyMode.value = 'singleFile';
      }
      emit('update-paths', targetPathInput.value, patchPathInput.value);
      await runPatchPreview();
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function loadPatchFile(skipPreview = false) {
  const p = patchPathInput.value.trim();
  if (!p) return;
  try {
    const doc = await readTextFile(p);
    patchText.value = doc.content;
    selectedFileIndex.value = 0;
    selectedReaderFileIndex.value = 0;
    expandedRejected.value = new Set();
    if (!skipPreview) {
      if (!targetPathInput.value.trim() && !targetText.value.trim() && applyMode.value === 'singleFile') {
        applyMode.value = 'reader';
      }
      emit('update-paths', targetPathInput.value, patchPathInput.value);
      await runPatchPreview();
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function loadBothFiles() {
  const tasks: Promise<void>[] = [];
  if (targetPathInput.value.trim()) tasks.push(loadTargetFile(true));
  if (patchPathInput.value.trim()) tasks.push(loadPatchFile(true));
  if (tasks.length > 0) {
    await Promise.all(tasks);
  }
  await runPatchPreview();
}

async function browseTarget() {
  if (!(await confirmDiscardManualEdits())) return;
  const picked = await pickFile(tr('选择目标文件', 'Select Target File'));
  if (!picked) return;
  targetPathInput.value = picked;
  showRawInputs.value = false;
  await loadTargetFile();
}

async function browsePatch() {
  if (!(await confirmDiscardManualEdits())) return;
  const picked = await pickFile(tr('选择补丁文件 (.patch / .diff)', 'Select Patch File (.patch / .diff)'));
  if (!picked) return;
  patchPathInput.value = picked;
  showRawInputs.value = false;
  await loadPatchFile();
}

async function pasteInto(which: 'target' | 'patch') {
  if (!(await confirmDiscardManualEdits())) return;
  let clip: string | null = null;
  if (!isHarmonyRuntime()) {
    try {
      clip = await readClipboardText();
    } catch {
      clip = null;
    }
  }
  if (clip === null) {
    const manual = await appPrompt(
      which === 'target'
        ? tr('请粘贴目标原文内容：', 'Paste target original text:')
        : tr('请粘贴 Unified Patch 内容：', 'Paste unified patch text:'),
      {
        title: tr('从剪贴板粘贴', 'Paste from Clipboard'),
        multiline: true,
      },
    );
    if (manual === null) return;
    clip = manual;
  }
  if (!clip) {
    emit('notify', tr('剪贴板内容为空', 'Clipboard is empty'), 'info');
    return;
  }
  if (which === 'target') {
    targetText.value = clip;
    if (applyMode.value === 'reader') applyMode.value = 'singleFile';
    emit('notify', tr('已粘贴目标文本', 'Pasted target text'), 'success');
  } else {
    patchText.value = clip;
    selectedFileIndex.value = 0;
    selectedReaderFileIndex.value = 0;
    if (!targetPathInput.value.trim() && !targetText.value.trim() && applyMode.value === 'singleFile') {
      applyMode.value = 'reader';
    }
    emit('notify', tr('已粘贴补丁内容', 'Pasted patch text'), 'success');
  }
  await runPatchPreview();
}

async function loadSampleDemo() {
  if (!(await confirmDiscardManualEdits())) return;
  targetPathInput.value = '';
  patchPathInput.value = '';
  targetText.value = [
    '// ClearDiff Patch Apply Demo',
    'export interface ServerConfig {',
    '  host: string;',
    '  port: number;',
    '  timeoutMs: number;',
    '  enableTls: boolean;',
    '}',
    '',
    'export function createDefaultConfig(): ServerConfig {',
    '  return {',
    '    host: "127.0.0.1",',
    '    port: 8080,',
    '    timeoutMs: 5000,',
    '    enableTls: false,',
    '  };',
    '}',
    '',
    'export function formatEndpoint(cfg: ServerConfig): string {',
    '  const proto = cfg.enableTls ? "https" : "http";',
    '  return `${proto}://${cfg.host}:${cfg.port}`;',
    '}',
    '',
  ].join('\n');

  patchText.value = [
    'diff --git a/src/config.ts b/src/config.ts',
    '--- a/src/config.ts',
    '+++ b/src/config.ts',
    '@@ -2,6 +2,7 @@ export interface ServerConfig {',
    ' export interface ServerConfig {',
    '   host: string;',
    '   port: number;',
    '   timeoutMs: number;',
    '   enableTls: boolean;',
    '+  maxRetries: number;',
    ' }',
    '@@ -10,8 +11,9 @@ export function createDefaultConfig(): ServerConfig {',
    '   return {',
    '     host: "127.0.0.1",',
    '-    port: 8080,',
    '-    timeoutMs: 5000,',
    '+    port: 8443,',
    '+    timeoutMs: 15000,',
    '     enableTls: false,',
    '+    maxRetries: 3,',
    '   };',
    ' }',
    '',
  ].join('\n');

  selectedFileIndex.value = 0;
  showRawInputs.value = false;
  void runPatchPreview();
  emit('notify', tr('已加载补丁应用示例', 'Loaded sample patch demo'), 'info');
}

function onPreviewRightEdited(nextText: string) {
  previewOutputText.value = nextText;
  outputEditedManually.value = true;
  outputDirty.value = nextText !== targetText.value;
}

function toggleRejectedExpand(index: number) {
  const next = new Set(expandedRejected.value);
  if (next.has(index)) next.delete(index);
  else next.add(index);
  expandedRejected.value = next;
}

function jumpToAppliedHunk(hunk: AppliedHunk) {
  diffPaneRef.value?.jumpToLine('right', hunk.outputStart);
}

function jumpToRejectedHunk(hunk: RejectedHunk) {
  diffPaneRef.value?.jumpToLine('left', Math.max(1, hunk.oldStart));
  toggleRejectedExpand(hunk.index);
}

async function savePatchedOutput(saveAs: boolean) {
  if (!applyResult.value && !outputEditedManually.value) {
    emit('notify', tr('暂无可保存的补丁结果', 'No patched output to save'), 'info');
    return;
  }
  if (applyResult.value && applyResult.value.rejectedHunks.length > 0) {
    const ok = await appConfirm(
      t('msg.patch.savePartialConfirm', { count: applyResult.value.rejectedHunks.length }),
      { title: tr('部分补丁被拒绝', 'Rejected Patch Hunks'), danger: true },
    );
    if (!ok) return;
  }

  let outPath = saveAs ? '' : targetPathInput.value.trim();
  const isVirtual = outPath.startsWith('git::') || outPath.includes('!/');
  const isDocTarget = isDocumentPath(outPath);
  if (isDocTarget) {
    emit('notify', t('docOverwriteBlocked'), 'info');
    outPath = '';
  }
  const needDialog = !outPath || isVirtual || isDocTarget;
  if (needDialog) {
    const rawTarget = targetPathInput.value.trim();
    const suggested =
      (rawTarget && isDocumentPath(rawTarget) ? plainExportName(rawTarget) : basename(rawTarget)) ||
      basename(activeFilePatch.value?.newPath || '') ||
      'patched.txt';
    const picked = await saveFileDialog(
      saveAs ? tr('另存为补丁结果', 'Save Patched File As') : tr('保存补丁结果', 'Save Patched File'),
      suggested,
    );
    if (!picked) return;
    if (isDocumentPath(picked)) {
      emit('notify', t('docOverwriteBlocked'), 'error');
      return;
    }
    outPath = picked;
  }

  if (isDocumentPath(outPath)) {
    emit('notify', t('docOverwriteBlocked'), 'error');
    return;
  }

  try {
    const bom = targetEncoding.value === 'UTF-8 BOM' || targetBom.value;
    const saved = await saveTextFile(outPath, previewOutputText.value, targetEncoding.value, targetEol.value, bom);
    const finalPath = saved.path || outPath;
    if (needDialog && !saveAs && finalPath) {
      targetPathInput.value = finalPath;
      emit('update-paths', targetPathInput.value, patchPathInput.value);
    }
    if (finalPath === targetPathInput.value.trim()) {
      targetText.value = previewOutputText.value;
      outputDirty.value = false;
      outputEditedManually.value = false;
      applyResult.value = null;
      updateStatusBar();
    }
    emit(
      'notify',
      t('msg.patch.savedOutput', {
        name: basename(finalPath),
        encoding: targetEncoding.value,
        eol: targetEol.value,
      }),
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

watch(
  () => [props.leftPath, props.rightPath],
  async ([nextTarget, nextPatch]) => {
    const tPath = (nextTarget ?? '').trim();
    const pPath = (nextPatch ?? '').trim();
    const willChangeTarget = Boolean(tPath && tPath !== targetPathInput.value.trim());
    const willChangePatch = pPath !== patchPathInput.value.trim();
    if (!willChangeTarget && !willChangePatch) return;
    if (!(await confirmDiscardManualEdits())) return;
    let changed = false;
    if (willChangeTarget) {
      targetPathInput.value = tPath;
      changed = true;
    }
    if (willChangePatch) {
      patchPathInput.value = pPath;
      if (!pPath) {
        patchText.value = '';
        parsedPatch.value = null;
        applyResult.value = null;
        outputDirty.value = false;
      } else {
        changed = true;
      }
    }
    if (changed) {
      await loadBothFiles();
    }
  },
);

watch(
  () => [props.initialTargetText, props.initialPatchText],
  ([nextTarget, nextPatch]) => {
    let changed = false;
    if (nextTarget !== undefined && !targetPathInput.value.trim()) {
      targetText.value = nextTarget;
      changed = true;
    }
    if (nextPatch !== undefined && !patchPathInput.value.trim()) {
      patchText.value = nextPatch;
      selectedFileIndex.value = 0;
      changed = true;
    }
    if (changed) {
      void runPatchPreview();
    }
  },
);

watch(
  () => props.refreshNonce,
  async (n, o) => {
    if (!n || n === o) return;
    if (outputEditedManually.value) {
      const confirmMsg =
        t('externalChangedConfirm') !== 'externalChangedConfirm'
          ? t('externalChangedConfirm')
          : tr('文件已在外部修改，是否放弃未保存的编辑并重新载入？', 'File changed on disk. Discard unsaved edits and reload?');
      if (!(await appConfirm(confirmMsg, { title: tr('外部文件已更改', 'External File Changed'), danger: true }))) {
        const keptMsg =
          t('externalChangedKept') !== 'externalChangedKept'
            ? t('externalChangedKept')
            : tr('已保留你的未保存编辑', 'Kept your unsaved edits');
        emit('notify', keptMsg, 'info');
        return;
      }
    }
    await loadBothFiles();
    const reloadedMsg =
      t('externalReloaded') !== 'externalReloaded'
        ? t('externalReloaded')
        : tr('文件已在外部修改，已刷新', 'File changed on disk — reloaded');
    emit('notify', reloadedMsg, 'info');
  },
);

function onPatchContextMenu(ev: MouseEvent) {
  const tag = (ev.target as HTMLElement | null)?.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;
  if (window.getSelection()?.toString().trim()) return;
  if (!targetPathInput.value.trim() && !patchPathInput.value.trim()) return;
  ev.preventDefault();
  sessionCtxMenu.value = { x: ev.clientX, y: ev.clientY };
}

function handleKeydown(ev: KeyboardEvent) {
  if (!rootRef.value || rootRef.value.offsetParent === null) return;
  if (ev.defaultPrevented) return;
  if (document.querySelector('.modal-card, .app-dialog-card, .cmd-palette')) return;
  const activeEl = document.activeElement;
  const inForeignInput =
    activeEl &&
    (activeEl.tagName === 'INPUT' || activeEl.tagName === 'TEXTAREA' || activeEl.tagName === 'SELECT') &&
    !rootRef.value.contains(activeEl);
  if (inForeignInput) return;

  if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 's') {
    // Ctrl+Shift+S always saves as; plain Ctrl+S is delegated to IdeaDiffPane's @save-right unless focus is outside IdeaDiffPane
    if (ev.shiftKey) {
      ev.preventDefault();
      void savePatchedOutput(true);
    } else {
      const paneEl = (diffPaneRef.value as unknown as { $el?: HTMLElement } | null)?.$el;
      if (!paneEl || !activeEl || !paneEl.contains(activeEl)) {
        ev.preventDefault();
        void savePatchedOutput(false);
      }
    }
  }
}

onMounted(() => {
  window.addEventListener('keydown', handleKeydown);
  if (targetPathInput.value.trim() || patchPathInput.value.trim()) {
    void loadBothFiles();
  } else if (patchText.value.trim()) {
    void runPatchPreview();
  } else {
    updateStatusBar();
  }
});

onBeforeUnmount(() => {
  window.removeEventListener('keydown', handleKeydown);
  if (debounceTimer != null) window.clearTimeout(debounceTimer);
});
</script>

<template>
  <div ref="rootRef" class="session-view" @contextmenu="onPatchContextMenu">
    <!-- Top Patch Apply Toolbar -->
    <div class="session-toolbar">
      <div class="pa-mode-switch" role="group">
        <button
          type="button"
          class="btn sm"
          data-testid="btn-patch-mode-reader"
          :class="{ active: applyMode === 'reader' }"
          @click="applyMode = 'reader'"
        >
          <Icon name="textCompare" :size="12" />
          {{ tr('并排差异阅读', 'Side-by-Side Reader') }}
        </button>
        <button
          type="button"
          class="btn sm"
          data-testid="btn-patch-mode-single"
          :class="{ active: applyMode === 'singleFile' }"
          @click="applyMode = 'singleFile'"
        >
          <Icon name="file" :size="12" />
          {{ tr('应用补丁', 'Apply Patch') }}
        </button>
        <button
          type="button"
          class="btn sm"
          data-testid="btn-patch-mode-dir"
          :class="{ active: applyMode === 'directory' }"
          @click="applyMode = 'directory'"
        >
          <Icon name="folder" :size="12" />
          {{ t('patch.adv.modeDirectory') }}
        </button>
      </div>

      <div class="toolbar-sep" />

      <template v-if="applyMode === 'reader'">
        <button class="btn sm" :disabled="computing" @click="onManualPreviewClick">
          <Icon name="refresh" :size="13" /> {{ tr('刷新视图', 'Refresh') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ active: readerWordWrap }"
          @click="readerWordWrap = !readerWordWrap"
        >
          ↩ {{ tr('软换行', 'Wrap') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ active: showReaderHeaders }"
          @click="showReaderHeaders = !showReaderHeaders"
        >
          {{ tr('补丁头信息', 'Headers') }}
        </button>
        <button class="btn sm ghost" @click="loadSampleDemo" :title="tr('载入内置补丁示例', 'Load built-in patch sample')">
          <Icon name="sparkle" :size="13" /> {{ tr('示例', 'Sample') }}
        </button>
      </template>

      <template v-else-if="applyMode === 'singleFile'">
        <button class="btn primary sm" :disabled="computing" @click="onManualPreviewClick">
          <Icon name="refresh" :size="13" /> {{ tr('预览补丁', 'Preview Patch') }}
        </button>

        <div class="toolbar-sep" />

        <label class="pa-rule" :title="tr('允许在补丁块首尾忽略的上下文行数 (0=严格匹配)', 'Max leading/trailing context lines ignored (0=strict)')">
          Fuzz:
          <select v-model.number="options.fuzz" class="select pa-select" @change="onOptionsChange">
            <option :value="0">0 ({{ tr('严格', 'Strict') }})</option>
            <option :value="1">1</option>
            <option :value="2">2 ({{ tr('默认', 'Default') }})</option>
            <option :value="3">3</option>
          </select>
        </label>

        <label class="pa-rule" :title="tr('匹配上下文时忽略空白字符差异', 'Ignore whitespace differences while matching context')">
          <input v-model="options.ignoreWhitespace" type="checkbox" @change="onOptionsChange" />
          {{ tr('忽略空白', 'Ignore WS') }}
        </label>
      </template>

      <template v-else>
        <button
          type="button"
          class="btn sm"
          data-testid="btn-patch-batch-dry-run"
          :disabled="batchRunning || !targetDirInput.trim() || !patchText.trim()"
          @click="runDirectoryPatch(true)"
        >
          <Icon name="search" :size="13" /> {{ t('patch.adv.batchApplyDryRun') }}
        </button>
        <button
          type="button"
          class="btn primary sm"
          data-testid="btn-patch-batch-apply"
          :disabled="batchRunning || !targetDirInput.trim() || !patchText.trim()"
          @click="runDirectoryPatch(false)"
        >
          <Icon name="play" :size="12" /> {{ t('patch.adv.batchApplyRun') }}
        </button>
      </template>

      <label
        v-if="applyMode !== 'reader'"
        class="pa-rule"
        :title="tr('反向应用补丁（将 + 与 - 对调以回滚补丁）', 'Reverse apply patch (swap + and -)')"
      >
        <input v-model="options.reverse" type="checkbox" @change="onOptionsChange" />
        {{ tr('反向撤销', 'Reverse') }}
      </label>

      <div class="toolbar-sep" />

      <button class="btn sm" :class="{ active: showRawInputs }" @click="showRawInputs = !showRawInputs">
        <Icon name="edit" :size="13" />
        {{ showRawInputs ? tr('收起粘贴区', 'Hide Input Editors') : tr('粘贴/编辑补丁', 'Paste / Edit Inputs') }}
      </button>

      <button v-if="applyMode === 'singleFile'" class="btn sm ghost" @click="loadSampleDemo" :title="tr('载入内置补丁示例', 'Load built-in patch sample')">
        <Icon name="sparkle" :size="13" /> {{ tr('示例', 'Sample') }}
      </button>

      <div style="flex: 1" />

      <template v-if="applyMode === 'singleFile'">
        <button
          class="btn sm"
          :class="{ primary: outputDirty }"
          :disabled="!applyResult && !outputEditedManually"
          :title="tr('保存结果覆盖目标文件 (Ctrl+S)', 'Save patched result to target file (Ctrl+S)')"
          @click="savePatchedOutput(false)"
        >
          <Icon name="save" :size="13" /> {{ tr('保存', 'Save') }}<span v-if="outputDirty">*</span>
        </button>
        <button
          class="btn sm"
          :disabled="!applyResult && !outputEditedManually"
          :title="tr('将补丁结果另存为新文件 (Ctrl+Shift+S)', 'Save patched result as a new file (Ctrl+Shift+S)')"
          @click="savePatchedOutput(true)"
        >
          {{ tr('另存为...', 'Save As...') }}
        </button>
      </template>
      <button class="btn sm" @click="emit('save-session', applyMode === 'directory' ? targetDirInput : targetPathInput, patchPathInput)">
        <Icon name="pin" :size="13" /> {{ t('saveSession') }}
      </button>
    </div>

    <!-- Path Bar (Reader: Patch Only | SingleFile: Target + Patch | Directory: Dir + Patch) -->
    <div class="path-bar-grid pa-paths" :class="{ 'reader-only': applyMode === 'reader' }">
      <div v-if="applyMode === 'singleFile'" class="path-box">
        <span class="side-pill left">{{ tr('目标', 'TARGET') }}</span>
        <input
          v-model="targetPathInput"
          class="input mono"
          :placeholder="tr('目标文件路径（或点击粘贴/直接编辑原文）...', 'Target file path (or paste/edit directly)...')"
          @keydown.enter="loadTargetFile()"
        />
        <button class="btn sm" @click="pasteInto('target')">{{ tr('粘贴', 'Paste') }}</button>
        <button class="btn sm" @click="browseTarget">{{ t('browse') }}</button>
      </div>
      <div v-else-if="applyMode === 'directory'" class="path-box">
        <span class="side-pill left">{{ t('tr.patch.target') }}</span>
        <input
          v-model="targetDirInput"
          class="input mono"
          data-testid="patch-target-dir-input"
          :placeholder="t('patch.adv.pickTargetDir')"
        />
        <button
          type="button"
          class="btn sm"
          data-testid="btn-patch-pick-dir"
          @click="browseTargetDir"
        >
          {{ t('browse') }}
        </button>
      </div>
      <div class="path-box">
        <span class="side-pill right">{{ tr('补丁', 'PATCH') }}</span>
        <input
          v-model="patchPathInput"
          class="input mono"
          :placeholder="tr('补丁文件 (.patch / .diff) 路径或直接粘贴内容...', 'Patch file (.patch / .diff) path or paste content...')"
          @keydown.enter="loadPatchFile()"
        />
        <button class="btn sm" @click="pasteInto('patch')">{{ tr('粘贴', 'Paste') }}</button>
        <button class="btn sm" @click="browsePatch">{{ t('browse') }}</button>
      </div>
    </div>

    <!-- Atomic Directory Patch Rollback Notice -->
    <div v-if="applyMode === 'directory'" class="pa-dir-notice" data-testid="patch-rollback-notice">
      <Icon name="check" :size="13" />
      <span>{{ t('patch.adv.batchRollbackNotice') }}</span>
    </div>

    <!-- Multi-file Patch File Selector Strip -->
    <div v-if="applyMode === 'singleFile' && parsedPatch && parsedPatch.files.length > 1" class="pa-multifile-bar">
      <span class="pa-mf-label">
        {{ t('msg.patch.multiFileHeader', { count: parsedPatch.files.length }) }}
      </span>
      <div class="pa-mf-tabs">
        <button
          v-for="(fp, idx) in parsedPatch.files"
          :key="idx"
          class="pa-mf-pill"
          :class="{ active: idx === selectedFileIndex }"
          @click="selectPatchFile(idx)"
        >
          <span v-if="fp.isNewFile" class="mf-badge new">NEW</span>
          <span v-else-if="fp.isDeletedFile" class="mf-badge del">DEL</span>
          <span class="mono">{{ fp.newPath !== '/dev/null' && fp.newPath ? fp.newPath : fp.oldPath || `#${idx + 1}` }}</span>
          <span class="mf-hunks">{{ fp.hunks.length }}h</span>
        </button>
      </div>
    </div>

    <!-- Collapsible Raw Target & Patch Text Editors -->
    <div v-if="showRawInputs" class="pa-raw-drawer" :class="{ 'single-col': applyMode !== 'singleFile' }">
      <div v-if="applyMode === 'singleFile'" class="pa-raw-col">
        <div class="pa-raw-hdr">
          <span>{{ tr('目标原文', 'Target Original Text') }}</span>
          <span class="pa-raw-meta">{{ targetLineCount }} {{ tr('行', 'lines') }}</span>
        </div>
        <textarea
          v-model="targetText"
          class="pa-textarea"
          spellcheck="false"
          :placeholder="tr('在此粘贴或输入需要打补丁的原始文本...', 'Paste or type original file content here...')"
          @input="schedulePatchPreview"
        />
      </div>
      <div class="pa-raw-col">
        <div class="pa-raw-hdr">
          <span>{{ tr('Unified Patch 内容 (--- a/ +++ b/ @@ ... @@)', 'Unified Patch Text (--- a/ +++ b/ @@ ... @@)') }}</span>
          <span class="pa-raw-meta">{{ patchLineCount }} {{ tr('行', 'lines') }}</span>
        </div>
        <textarea
          v-model="patchText"
          class="pa-textarea"
          spellcheck="false"
          :placeholder="tr('在此粘贴 Unified Diff / Patch 内容...', 'Paste unified diff / patch content here...')"
          @input="schedulePatchPreview"
        />
      </div>
    </div>

    <!-- Standalone .patch / .diff Side-by-Side Visual Reader (B11) -->
    <div v-if="applyMode === 'reader'" class="pvr-workspace" data-testid="patch-visual-reader">
      <div v-if="parseError" class="pa-error-box">
        <div class="pa-err-title">{{ tr('补丁解析失败', 'Patch Parse Error') }}</div>
        <div class="pa-err-msg mono selectable">{{ parseError }}</div>
      </div>

      <template v-else-if="visualPreview && visualPreview.files.length > 0">
        <!-- Reader Summary Bar -->
        <div class="pvr-summary-bar">
          <span class="stat-pill blue">
            {{ visualPreview.totalFiles }} {{ tr('个变更文件', 'files changed') }}
          </span>
          <span class="stat-pill green mono">+{{ visualPreview.totalAddedLines }}</span>
          <span class="stat-pill red mono">-{{ visualPreview.totalRemovedLines }}</span>
          <input
            v-if="visualPreview.files.length > 1"
            v-model="readerFileFilter"
            class="input pvr-filter-input"
            :placeholder="tr('筛选文件路径...', 'Filter files...')"
          />
          <div style="flex: 1" />
          <button
            type="button"
            class="btn sm"
            @click="applyMode = 'singleFile'"
          >
            {{ tr('切换到应用补丁', 'Switch to Apply Patch') }}
          </button>
        </div>

        <div class="pvr-body">
          <!-- Multi-File List Sidebar -->
          <aside class="pvr-sidebar" data-testid="patch-reader-file-list">
            <div class="pvr-side-hdr">
              <span>{{ tr('变更文件列表', 'Changed Files') }}</span>
              <span class="mono pvr-side-cnt">{{ filteredVisualFiles.length }}/{{ visualPreview.files.length }}</span>
            </div>
            <div class="pvr-file-list">
              <button
                v-for="item in filteredVisualFiles"
                :key="`${item.index}:${item.file.newPath || item.file.oldPath}`"
                type="button"
                class="pvr-file-item"
                :class="{ active: item.index === selectedReaderFileIndex }"
                :data-testid="`patch-reader-file-${item.index}`"
                @click="selectedReaderFileIndex = item.index"
              >
                <span class="pvr-status-badge" :class="`st-${item.file.status}`" :title="visualStatusLabel(item.file.status)">
                  {{ visualStatusCode(item.file.status) }}
                </span>
                <span class="pvr-file-name mono" :title="visualFileDisplayPath(item.file)">
                  {{ visualFileDisplayPath(item.file) }}
                </span>
                <span v-if="item.file.isBinary" class="pvr-bin-tag">BIN</span>
                <span v-else class="pvr-file-counts mono">
                  <span v-if="item.file.addedLines > 0" class="pvr-cnt-add">+{{ item.file.addedLines }}</span>
                  <span v-if="item.file.removedLines > 0" class="pvr-cnt-del">-{{ item.file.removedLines }}</span>
                </span>
              </button>
            </div>
          </aside>

          <!-- Side-by-Side Red/Green Hunk Diff Viewer -->
          <div v-if="activeVisualFile" class="pvr-diff-pane" data-testid="patch-reader-diff-table">
            <div class="pvr-file-bar">
              <span class="pvr-status-pill" :class="`st-${activeVisualFile.status}`">
                {{ visualStatusLabel(activeVisualFile.status) }}
              </span>
              <span class="pvr-file-title mono selectable">{{ visualFileDisplayPath(activeVisualFile) }}</span>
              <span class="pvr-file-bar-stats mono">
                <span class="pvr-cnt-add">+{{ activeVisualFile.addedLines }}</span>
                <span class="pvr-cnt-del">-{{ activeVisualFile.removedLines }}</span>
                <span class="pvr-hunk-cnt">{{ activeVisualFile.hunks.length }} {{ tr('块', 'hunks') }}</span>
              </span>
            </div>

            <pre
              v-if="showReaderHeaders && activeVisualFile.header.length > 0"
              class="pvr-headers-box mono selectable"
            >{{ activeVisualFile.header.join('\n') }}</pre>

            <div v-if="activeVisualFile.isBinary" class="empty-state">
              <Icon name="hexCompare" :size="36" />
              <div>{{ tr('此条目为二进制差异补丁，不包含文本行变更。', 'Binary patch entry — no textual line hunks to display.') }}</div>
            </div>

            <div v-else-if="activeVisualFile.hunks.length === 0" class="empty-state">
              <Icon name="file" :size="32" />
              <div>{{ tr('此文件仅包含元数据或重命名变更，无内容差异块。', 'Metadata or rename change only — no content hunks.') }}</div>
            </div>

            <div v-else class="pvr-hunks-scroll" :class="{ wrap: readerWordWrap }" :style="readerCodeStyle">
              <div
                v-for="hunk in activeVisualFile.hunks"
                :key="hunk.index"
                class="pvr-hunk-block"
              >
                <div class="pvr-hunk-hdr mono">
                  <span class="pvr-hunk-range">{{ hunk.header }}</span>
                  <span v-if="hunk.section" class="pvr-hunk-sec">{{ hunk.section }}</span>
                  <span class="pvr-hunk-stat">
                    <span class="pvr-cnt-add">+{{ hunk.addedLines }}</span>
                    <span class="pvr-cnt-del">-{{ hunk.removedLines }}</span>
                  </span>
                </div>
                <div class="pvr-table">
                  <div
                    v-for="(row, rIdx) in hunk.rows"
                    :key="rIdx"
                    class="pvr-row"
                    :class="`rk-${row.kind}`"
                  >
                    <span class="pvr-ln old">{{ row.oldLineNo ?? '' }}</span>
                    <div
                      class="pvr-code old selectable"
                      :class="{ empty: row.oldText == null }"
                    >
                      <template v-if="row.oldSpans && row.oldSpans.length > 0">
                        <span
                          v-for="(sp, si) in row.oldSpans"
                          :key="si"
                          :class="{ 'pvr-inline-del': sp.changed }"
                        >{{ sp.text }}</span>
                      </template>
                      <span v-else-if="row.oldText != null" v-html="renderReaderLineHtml(row.oldText)" />
                      <span v-if="row.oldNoNewline" class="pvr-noeol" :title="tr('文件末尾无换行符', 'No newline at end of file')">\ No newline</span>
                    </div>
                    <span class="pvr-ln new">{{ row.newLineNo ?? '' }}</span>
                    <div
                      class="pvr-code new selectable"
                      :class="{ empty: row.newText == null }"
                    >
                      <template v-if="row.newSpans && row.newSpans.length > 0">
                        <span
                          v-for="(sp, si) in row.newSpans"
                          :key="si"
                          :class="{ 'pvr-inline-add': sp.changed }"
                        >{{ sp.text }}</span>
                      </template>
                      <span v-else-if="row.newText != null" v-html="renderReaderLineHtml(row.newText)" />
                      <span v-if="row.newNoNewline" class="pvr-noeol" :title="tr('文件末尾无换行符', 'No newline at end of file')">\ No newline</span>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
      </template>

      <div v-else class="empty-state">
        <Icon name="textCompare" :size="40" />
        <div style="font-size: 14px; font-weight: 600">{{ tr('独立补丁并排差异阅读器', 'Standalone Patch Side-by-Side Reader') }}</div>
        <div style="font-size: 12px; color: var(--text-secondary)">
          {{ tr('直接打开或粘贴 .patch / .diff 文件即可可视化审阅全部变更，无需提供目标文件。', 'Open or paste any .patch / .diff file to review all hunks side-by-side without a target file.') }}
        </div>
        <div style="display: flex; gap: 8px; margin-top: 8px">
          <button type="button" class="btn sm primary" @click="browsePatch">{{ tr('打开补丁文件', 'Open Patch File') }}</button>
          <button type="button" class="btn sm" @click="pasteInto('patch')">{{ tr('粘贴补丁内容', 'Paste Patch') }}</button>
          <button type="button" class="btn sm" @click="loadSampleDemo">{{ tr('载入示例', 'Try Sample') }}</button>
        </div>
      </div>
    </div>

    <!-- Directory / Project Atomic Batch Patch Panel -->
    <div v-else-if="applyMode === 'directory'" class="pa-dir-workspace" data-testid="patch-batch-results">
      <div v-if="batchError" class="pa-error-box">
        <div class="pa-err-title">{{ t('tr.patch.patch_parse_error') }}</div>
        <div class="pa-err-msg mono selectable">{{ batchError }}</div>
      </div>

      <div v-if="batchResult" class="pa-dir-summary">
        <span class="stat-pill" :class="batchResult.clean ? 'green' : 'red'">
          {{ batchResult.dryRun ? t('patch.adv.batchApplyDryRun') : t('patch.adv.batchApplyRun') }}
        </span>
        <span class="stat-pill green">✓ {{ batchResult.filesSucceeded }} / {{ batchResult.filesTotal }}</span>
        <span v-if="batchResult.filesFailed > 0" class="stat-pill red">✕ {{ batchResult.filesFailed }}</span>
        <span v-if="batchResult.rolledBack" class="stat-pill amber" data-testid="patch-batch-rolled-back">
          {{ t('patch.adv.batchRollbackNotice') }}
        </span>
        <span class="mono pa-dir-root">{{ batchResult.rootDir }}</span>
      </div>

      <div v-if="batchResult && batchResult.files.length > 0" class="pa-dir-table-wrap">
        <table class="pa-dir-table">
          <thead>
            <tr>
              <th style="width: 110px">{{ t('reportColStatus') }}</th>
              <th>{{ t('trRelativePath') }}</th>
              <th style="width: 140px; text-align: center">{{ t('tr.patch.patch_hunks') }}</th>
              <th>{{ t('trReason') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="(item, idx) in batchResult.files" :key="`${item.path}-${idx}`" :class="{ 'pa-dir-row-fail': !item.clean }">
              <td>
                <span class="pa-dir-act" :class="`act-${item.action}`">{{ batchActionLabel(item.action) }}</span>
              </td>
              <td class="mono">
                <template v-if="item.oldPath && item.oldPath !== item.path">
                  {{ item.oldPath }} → {{ item.path }}
                </template>
                <template v-else>{{ item.path }}</template>
              </td>
              <td class="mono" style="text-align: center">
                <span class="stat-pill green">✓ {{ item.appliedHunks }}</span>
                <span v-if="item.rejectedHunks > 0" class="stat-pill red" style="margin-left: 4px">✕ {{ item.rejectedHunks }}</span>
              </td>
              <td class="pa-dir-msg">
                <span class="pa-hc-badge" :class="item.clean ? 'applied' : 'rejected'">
                  {{ item.clean ? t('tr.patch.already_applied') : t('tr.patch.partial_rejected') }}
                </span>
                <span v-if="item.message" class="mono" style="margin-left: 6px">{{ item.message }}</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <div v-else-if="parsedPatch && parsedPatch.files.length > 0" class="pa-dir-table-wrap">
        <table class="pa-dir-table">
          <thead>
            <tr>
              <th style="width: 110px">{{ t('reportColStatus') }}</th>
              <th>{{ t('trRelativePath') }}</th>
              <th style="width: 120px; text-align: center">{{ t('tr.patch.patch_hunks') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="(fp, idx) in parsedPatch.files" :key="idx">
              <td>
                <span
                  class="pa-dir-act"
                  :class="fp.isNewFile ? 'act-create' : fp.isDeletedFile ? 'act-delete' : 'act-modify'"
                >
                  {{ fp.isNewFile ? t('gitFilterAdded') : fp.isDeletedFile ? t('gitFilterDeleted') : t('gitFilterModified') }}
                </span>
              </td>
              <td class="mono">{{ fp.newPath !== '/dev/null' && fp.newPath ? fp.newPath : fp.oldPath }}</td>
              <td class="mono" style="text-align: center">{{ fp.hunks.length }}</td>
            </tr>
          </tbody>
        </table>
      </div>

      <div v-else class="empty-state">
        <Icon name="folder" :size="40" />
        <div style="font-size: 14px; font-weight: 600">{{ t('patch.adv.modeDirectory') }}</div>
        <div style="font-size: 12px; color: var(--text-secondary)">{{ t('patch.adv.pickTargetDir') }}</div>
        <div style="display: flex; gap: 8px; margin-top: 6px">
          <button type="button" class="btn sm primary" @click="browseTargetDir">{{ t('browse') }}</button>
          <button type="button" class="btn sm" @click="showRawInputs = true">{{ t('tr.patch.paste_edit_inputs') }}</button>
        </div>
      </div>
    </div>

    <!-- Main Split Workspace: Hunk Report Sidebar + IdeaDiffPane Preview -->
    <div v-else class="pa-workspace">
      <!-- Left Hunk Summary & Applied / Rejected List -->
      <aside class="pa-sidebar">
        <div class="pa-side-hdr">
          <span class="pa-side-title">{{ tr('补丁块状态', 'Patch Hunks') }}</span>
          <div v-if="applyResult" class="pa-side-pills">
            <span class="stat-pill green">
              ✓ {{ applyResult.appliedHunks.length }}/{{ applyResult.totalHunks }}
            </span>
            <span v-if="applyResult.rejectedHunks.length > 0" class="stat-pill red">
              ✕ {{ applyResult.rejectedHunks.length }}
            </span>
          </div>
        </div>

        <!-- Summary Metrics -->
        <div v-if="applyResult" class="pa-metrics">
          <div class="pa-metric">
            <span class="pa-m-lbl">{{ tr('状态', 'Status') }}</span>
            <span class="pa-m-val" :class="applyResult.clean ? 'ok' : 'warn'">
              {{ applyResult.clean ? tr('干净应用', 'Clean') : tr('部分拒绝', 'Partial / Rejected') }}
            </span>
          </div>
          <div class="pa-metric">
            <span class="pa-m-lbl">{{ tr('最大偏移', 'Max Offset') }}</span>
            <span class="pa-m-val mono">
              {{ applyResult.maxOffset > 0 ? `+${applyResult.maxOffset}` : applyResult.maxOffset }}
            </span>
          </div>
          <div class="pa-metric">
            <span class="pa-m-lbl">{{ tr('最大 Fuzz', 'Max Fuzz') }}</span>
            <span class="pa-m-val mono">{{ applyResult.maxFuzz }}</span>
          </div>
        </div>

        <!-- Parse Error Box -->
        <div v-if="parseError" class="pa-error-box">
          <div class="pa-err-title">{{ tr('补丁解析失败', 'Patch Parse Error') }}</div>
          <div class="pa-err-msg mono selectable">{{ parseError }}</div>
        </div>

        <!-- Hunk Cards -->
        <div v-else-if="hunkEntries.length > 0" class="pa-hunk-list">
          <div
            v-for="entry in hunkEntries"
            :key="`${entry.status}-${entry.data.index}`"
            class="pa-hunk-card"
            :class="entry.status"
            role="button"
            tabindex="0"
            @click="
              entry.status === 'applied'
                ? jumpToAppliedHunk(entry.data)
                : jumpToRejectedHunk(entry.data)
            "
            @keydown.enter.prevent="
              entry.status === 'applied'
                ? jumpToAppliedHunk(entry.data)
                : jumpToRejectedHunk(entry.data)
            "
          >
            <div class="pa-hc-top">
              <span class="pa-hc-id mono">#{{ entry.data.index + 1 }}</span>
              <span class="pa-hc-badge" :class="entry.status">
                {{
                  entry.status === 'applied'
                    ? tr('已应用', 'Applied')
                    : rejectReasonLabel(entry.data.reason)
                }}
              </span>
              <span class="pa-hc-line mono">L{{ entry.data.oldStart }}</span>
            </div>

            <template v-if="entry.status === 'applied'">
              <div class="pa-hc-meta">
                <span>→ {{ t('msg.patch.outputLineSpan', { start: entry.data.outputStart, count: entry.data.outputCount }) }}</span>
              </div>
              <div v-if="entry.data.offset !== 0 || entry.data.fuzz > 0" class="pa-hc-tags">
                <span v-if="entry.data.offset !== 0" class="pa-tag offset">
                  {{ tr('偏移', 'Offset') }} {{ entry.data.offset > 0 ? `+${entry.data.offset}` : entry.data.offset }}
                </span>
                <span v-if="entry.data.fuzz > 0" class="pa-tag fuzz">
                  Fuzz {{ entry.data.fuzz }}
                </span>
              </div>
            </template>

            <template v-else>
              <div class="pa-hc-err-msg">{{ entry.data.message }}</div>
              <pre
                v-if="expandedRejected.has(entry.data.index)"
                class="pa-rej-pre selectable"
                @click.stop
              >{{ entry.data.hunkText }}</pre>
              <div class="pa-hc-toggle">
                {{
                  expandedRejected.has(entry.data.index)
                    ? tr('▲ 收起拒绝块内容', '▲ Hide rejected hunk')
                    : tr('▼ 展开查看拒绝块内容', '▼ Inspect rejected hunk')
                }}
              </div>
            </template>
          </div>
        </div>

        <!-- Empty Hunk Sidebar State -->
        <div v-else class="pa-side-empty">
          <p>{{ tr('加载或粘贴目标文本和 Unified Patch 即可实时预览补丁结果。', 'Load or paste target text and a Unified Patch to preview results.') }}</p>
          <button class="btn sm" @click="loadSampleDemo">{{ tr('加载演示补丁', 'Try Sample Patch') }}</button>
        </div>
      </aside>

      <!-- Right Live Diff Preview (Reuses Virtualized IdeaDiffPane) -->
      <div class="pa-preview">
        <IdeaDiffPane
          ref="diffPaneRef"
          :left-text="targetText"
          :right-text="previewOutputText"
          :left-label="targetLabel"
          :right-label="outputLabel"
          :language="previewLanguage"
          :right-editable="true"
          :right-dirty="outputDirty"
          :hide-vcs-actions="true"
          :loading="computing"
          :font-size="fontSize"
          :font-family="fontFamily"
          :tab-size="tabSize"
          :word-wrap="wordWrap"
          :show-line-numbers="showLineNumbers"
          @update:right-text="onPreviewRightEdited"
          @save-right="savePatchedOutput(false)"
        />
      </div>
    </div>
    <SessionContextMenu
      :menu="sessionCtxMenu"
      :left-path="targetPathInput"
      :right-path="patchPathInput"
      :can-open-text="true"
      :can-open-hex="true"
      @close="sessionCtxMenu = null"
      @open-tab="(kind, l, r) => emit('open-tab', kind, l, r)"
      @notify="(m, lv) => emit('notify', m, lv)"
    />
  </div>
</template>

<style scoped>
.pa-mode-switch {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.pa-dir-notice {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  font-weight: 500;
  flex-shrink: 0;
}
.pa-raw-drawer.single-col {
  grid-template-columns: 1fr;
}
.pa-dir-workspace {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  background: var(--bg-panel);
}
.pa-dir-summary {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 7px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.pa-dir-root {
  margin-left: auto;
  font-size: 11.5px;
  color: var(--text-secondary);
}
.pa-dir-table-wrap {
  flex: 1;
  overflow: auto;
  min-height: 0;
}
.pa-dir-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
}
.pa-dir-table th {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  padding: 7px 10px;
  text-align: left;
  border-bottom: 1px solid var(--border);
}
.pa-dir-table td {
  padding: 6px 10px;
  border-bottom: 1px solid var(--border-subtle);
}
.pa-dir-row-fail {
  background: var(--diff-red-bg);
}
.pa-dir-act {
  display: inline-block;
  padding: 1px 7px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 600;
}
.pa-dir-act.act-create {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.pa-dir-act.act-modify {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.pa-dir-act.act-delete {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.pa-dir-act.act-rename {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.pa-dir-msg {
  font-size: 11.5px;
  color: var(--text-secondary);
}
.pa-rule {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  color: var(--text-primary);
  cursor: pointer;
}
.pa-select {
  height: 22px;
  font-size: 11.5px;
  padding: 0 6px;
}
.pa-paths {
  grid-template-columns: 1fr 1fr;
}
.pa-paths.reader-only {
  grid-template-columns: 1fr;
}

/* Standalone Side-by-Side Visual Patch Reader (B11) */
.pvr-workspace {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  background: var(--bg-panel);
}
.pvr-summary-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
  flex-shrink: 0;
}
.pvr-filter-input {
  width: 210px;
  height: 24px;
  font-size: 12px;
}
.pvr-body {
  flex: 1;
  min-height: 0;
  display: flex;
  overflow: hidden;
}
.pvr-sidebar {
  width: 260px;
  min-width: 190px;
  max-width: 340px;
  display: flex;
  flex-direction: column;
  background: var(--bg-surface);
  border-right: 1px solid var(--border);
  flex-shrink: 0;
  overflow: hidden;
}
.pvr-side-hdr {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 6px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-secondary);
}
.pvr-side-cnt {
  color: var(--text-muted);
  font-size: 11px;
}
.pvr-file-list {
  flex: 1;
  overflow-y: auto;
  padding: 6px;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.pvr-file-item {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  min-width: 0;
  padding: 5px 7px;
  border: 1px solid transparent;
  border-radius: 5px;
  background: transparent;
  color: var(--text-primary);
  font-size: 11.5px;
  text-align: left;
  cursor: pointer;
}
.pvr-file-item:hover {
  background: var(--bg-hover);
}
.pvr-file-item.active {
  background: var(--accent-soft);
  border-color: var(--accent);
}
.pvr-status-badge {
  width: 18px;
  height: 18px;
  border-radius: 4px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 10.5px;
  font-weight: 700;
  flex-shrink: 0;
}
.pvr-status-pill {
  padding: 1px 7px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 600;
  flex-shrink: 0;
}
.st-added {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.st-deleted {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.st-modified {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.st-renamed {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.pvr-file-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.pvr-file-counts {
  display: inline-flex;
  gap: 4px;
  font-size: 11px;
  flex-shrink: 0;
}
.pvr-cnt-add {
  color: var(--diff-green);
  font-weight: 600;
}
.pvr-cnt-del {
  color: var(--diff-red);
  font-weight: 600;
}
.pvr-bin-tag {
  font-size: 10px;
  font-weight: 700;
  padding: 0 5px;
  border-radius: 4px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.pvr-diff-pane {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.pvr-file-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.pvr-file-title {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
}
.pvr-file-bar-stats {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-size: 11.5px;
  flex-shrink: 0;
}
.pvr-hunk-cnt {
  color: var(--text-muted);
}
.pvr-headers-box {
  margin: 0;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11px;
  line-height: 1.45;
  color: var(--text-secondary);
  overflow-x: auto;
  flex-shrink: 0;
}
.pvr-hunks-scroll {
  flex: 1;
  min-height: 0;
  overflow: auto;
  font-family: var(--font-mono);
  line-height: 1.5;
}
.pvr-hunk-block {
  border-bottom: 1px solid var(--border);
}
.pvr-hunk-hdr {
  position: sticky;
  top: 0;
  z-index: 2;
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 4px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.5px;
}
.pvr-hunk-range {
  color: var(--diff-blue);
  font-weight: 600;
}
.pvr-hunk-sec {
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.pvr-hunk-stat {
  margin-left: auto;
  display: inline-flex;
  gap: 6px;
  flex-shrink: 0;
}
.pvr-table {
  display: flex;
  flex-direction: column;
}
.pvr-row {
  display: grid;
  grid-template-columns: 48px minmax(0, 1fr) 48px minmax(0, 1fr);
  border-bottom: 1px solid transparent;
}
.pvr-ln {
  padding: 0 6px 0 4px;
  text-align: right;
  color: var(--text-muted);
  background: var(--bg-gutter);
  border-right: 1px solid var(--border-subtle);
  user-select: none;
  font-size: 11px;
}
.pvr-ln.new {
  border-left: 1px solid var(--border);
}
.pvr-code {
  padding: 0 8px;
  white-space: pre;
  overflow-x: auto;
  min-width: 0;
}
.pvr-hunks-scroll.wrap .pvr-code {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  word-break: break-word;
  overflow-x: visible;
}
.pvr-code.empty {
  background: var(--hatch-bg);
}
.pvr-row.rk-leftOnly .pvr-code.old,
.pvr-row.rk-changed .pvr-code.old {
  background: var(--diff-red-bg);
}
.pvr-row.rk-rightOnly .pvr-code.new,
.pvr-row.rk-changed .pvr-code.new {
  background: var(--diff-green-bg);
}
.pvr-inline-del {
  background: var(--diff-red-inline);
  border-radius: 2px;
}
.pvr-inline-add {
  background: var(--diff-green-inline);
  border-radius: 2px;
}
.pvr-noeol {
  display: inline-block;
  margin-left: 6px;
  padding: 0 4px;
  border-radius: 3px;
  font-size: 10px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}

.pa-multifile-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  overflow-x: auto;
  flex-shrink: 0;
}
.pa-mf-label {
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-secondary);
  white-space: nowrap;
}
.pa-mf-tabs {
  display: flex;
  align-items: center;
  gap: 5px;
}
.pa-mf-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 23px;
  padding: 0 8px;
  border: 1px solid var(--border);
  border-radius: 5px;
  background: var(--bg-panel);
  color: var(--text-secondary);
  font-size: 11.2px;
  cursor: pointer;
  white-space: nowrap;
}
.pa-mf-pill:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.pa-mf-pill.active {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent);
  font-weight: 600;
}
.mf-badge {
  font-size: 9.5px;
  font-weight: 700;
  padding: 0 4px;
  border-radius: 3px;
}
.mf-badge.new {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.mf-badge.del {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.mf-hunks {
  font-size: 11px;
  color: var(--text-muted);
}

.pa-raw-drawer {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 1px;
  height: 210px;
  min-height: 140px;
  background: var(--border);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.pa-raw-col {
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  min-height: 0;
}
.pa-raw-hdr {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 4px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.2px;
  font-weight: 600;
  color: var(--text-secondary);
}
.pa-raw-meta {
  font-weight: 400;
  color: var(--text-muted);
  font-family: var(--font-mono);
}
.pa-textarea {
  flex: 1;
  width: 100%;
  resize: none;
  border: none;
  outline: none;
  padding: 8px 10px;
  background: var(--bg-panel);
  color: var(--text-primary);
  font-family: var(--font-mono);
  font-size: 12px;
  line-height: 1.5;
  white-space: pre;
}

.pa-workspace {
  flex: 1;
  min-height: 0;
  display: flex;
  overflow: hidden;
}

.pa-sidebar {
  width: 280px;
  min-width: 220px;
  max-width: 360px;
  display: flex;
  flex-direction: column;
  background: var(--bg-surface);
  border-right: 1px solid var(--border);
  flex-shrink: 0;
  overflow: hidden;
}
.pa-side-hdr {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 7px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
}
.pa-side-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
}
.pa-side-pills {
  display: inline-flex;
  gap: 4px;
}

.pa-metrics {
  display: grid;
  grid-template-columns: 1.3fr 1fr 0.9fr;
  gap: 1px;
  background: var(--border-subtle);
  border-bottom: 1px solid var(--border);
}
.pa-metric {
  display: flex;
  flex-direction: column;
  padding: 5px 8px;
  background: var(--bg-panel);
}
.pa-m-lbl {
  font-size: 11px;
  color: var(--text-muted);
}
.pa-m-val {
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-primary);
}
.pa-m-val.ok {
  color: var(--diff-green);
}
.pa-m-val.warn {
  color: var(--diff-red);
}

.pa-error-box {
  margin: 10px;
  padding: 9px 10px;
  border: 1px solid var(--diff-red);
  border-radius: 6px;
  background: var(--diff-red-bg);
}
.pa-err-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--diff-red);
  margin-bottom: 4px;
}
.pa-err-msg {
  font-size: 11px;
  color: var(--text-primary);
  word-break: break-word;
}

.pa-hunk-list {
  flex: 1;
  overflow-y: auto;
  padding: 8px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.pa-hunk-card {
  padding: 7px 9px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
  cursor: pointer;
  transition: background 0.12s ease, border-color 0.12s ease;
}
.pa-hunk-card:hover,
.pa-hunk-card:focus-visible {
  background: var(--bg-hover);
  outline: none;
}
.pa-hunk-card.applied {
  border-color: color-mix(in srgb, var(--diff-green) 48%, var(--border));
  background: color-mix(in srgb, var(--diff-green-bg) 42%, var(--bg-panel));
}
.pa-hunk-card.rejected {
  border-color: color-mix(in srgb, var(--diff-red) 48%, var(--border));
  background: color-mix(in srgb, var(--diff-red-bg) 42%, var(--bg-panel));
}

.pa-hc-top {
  display: flex;
  align-items: center;
  gap: 6px;
}
.pa-hc-id {
  font-weight: 700;
  font-size: 11.5px;
  color: var(--text-primary);
}
.pa-hc-badge {
  font-size: 11px;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 8px;
}
.pa-hc-badge.applied {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.pa-hc-badge.rejected {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.pa-hc-line {
  margin-left: auto;
  font-size: 11px;
  color: var(--text-muted);
}

.pa-hc-meta {
  margin-top: 3px;
  font-size: 11px;
  color: var(--text-secondary);
}
.pa-hc-tags {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  margin-top: 4px;
}
.pa-tag {
  font-size: 11px;
  font-family: var(--font-mono);
  padding: 0 5px;
  border-radius: 4px;
}
.pa-tag.offset {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.pa-tag.fuzz {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.pa-hc-err-msg {
  margin-top: 4px;
  font-size: 11px;
  color: var(--diff-red);
  line-height: 1.4;
}
.pa-rej-pre {
  margin: 6px 0 2px;
  padding: 6px;
  border-radius: 4px;
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
  font-family: var(--font-mono);
  font-size: 11px;
  line-height: 1.45;
  overflow-x: auto;
  max-height: 160px;
  color: var(--text-primary);
}
.pa-hc-toggle {
  margin-top: 4px;
  font-size: 11px;
  color: var(--accent);
}

.pa-side-empty {
  padding: 20px 14px;
  text-align: center;
  color: var(--text-muted);
  font-size: 12px;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
}
.pa-side-empty p {
  margin: 0;
  line-height: 1.5;
}

.pa-preview {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
}
.mono {
  font-family: var(--font-mono);
}
</style>
