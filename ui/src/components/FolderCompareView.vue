<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue';
import Icon from './Icon.vue';
import FolderRulesPopover from './folder/FolderRulesPopover.vue';
import FolderOpsQueueBar, { type FolderOpQueueState } from './folder/FolderOpsQueueBar.vue';
import NestedArchiveModal, { type NestedArchiveModalState } from './folder/NestedArchiveModal.vue';
import FolderInsightsModal from './folder/FolderInsightsModal.vue';
import BatchScriptModal from './folder/BatchScriptModal.vue';
import ChecksumManifestModal from './folder/ChecksumManifestModal.vue';
import ImageGalleryModal from './folder/ImageGalleryModal.vue';
import { localeTag, t, tr } from '../i18n';
import { usePathAutocomplete } from '../composables/usePathAutocomplete';
import {
  applyArchiveBatchOps,
  batchRenameEntries,
  cancelScanJob,
  compareFileInfo,
  compareFolders,
  copyEntriesToFolder,
  copyFolderStructureOnly,
  copyPath,
  createDirPath,
  deleteFilterPreset,
  deletePath,
  detectSessionKind,
  diffTexts,
  exportFolderDiffCsv,
  exportFolderDiffHtml,
  exportFolderDiffJsonSummary,
  exportFolderDiffMarkdown,
  exportFolderDiffPatch,
  exportLinkedFolderHtmlReport,
  isHarmonyRuntime,
  isTauriRuntime,
  listNestedArchiveEntries,
  listPortableDevices,
  loadSessionStore,
  movePath,
  pickFile,
  pickFolder,
  readTextFile,
  renamePath,
  renameRemoteEntry,
  revealInExplorer,
  saveExportReport,
  saveFolderSnapshot,
  touchPath,
  upsertFilterPreset,
  writeClipboardText,
} from '../api/ipc';
import type {
  AlignedDiffRow,
  AlignmentOverrideRule,
  ArchiveCompareMode,
  BatchRenameCase,
  BatchRenameReport,
  BatchScriptRunResult,
  CompareCriteria,
  FileInfoCompare,
  FolderCompareOptions,
  FolderCompareResult,
  FolderDiffStatus,
  FolderEntryNode,
  FolderFilterPreset,
  ManualAlignmentPair,
  NestedArchiveEntry,
  PortableDeviceInfo,
  SessionKind,
  SideFileMeta,
  ZipBatchOp,
} from '../api/types';
import {
  buildMatchedFileEntries,
  computeCollapsedDirsForDiffsOnly,
  computeContentDiffCount,
  dedupeTopLevelEntries,
  flattenVisibleFolderTree,
  formatFolderMasks,
  hasActiveAttrFilter,
  isEntryContentDiff,
  isEntrySizeDifferent,
  isPureDirEntry,
  normalizeAttrFilterBounds,
  parseFolderMasks,
  previewBatchRename,
  type DateFilterPreset,
  type FolderAttrFilter,
  type FolderFilterMode,
  type FolderSortDir,
  type FolderSortKey,
} from '../composables/useFolderViewHelpers';
import { basename, formatBytes, formatTime } from '../utils/format';
import { isDocumentPath } from '../utils/documentKinds';
import { appConfirm, appPrompt } from '../composables/useAppDialog';

const minSizeKb = ref('');
const maxSizeKb = ref('');
const dateFilterPreset = ref<DateFilterPreset>('any');
const attrFilter = computed<FolderAttrFilter>(() => ({
  minSizeKb: minSizeKb.value,
  maxSizeKb: maxSizeKb.value,
  datePreset: dateFilterPreset.value,
}));
const hasAttrFilter = computed(() => hasActiveAttrFilter(attrFilter.value));

const fileInfoModal = shallowRef<FileInfoCompare | null>(null);
const fileInfoBusy = ref(false);

const batchRenameOpen = ref(false);
const batchRenameSide = ref<'left' | 'right'>('left');
const batchRenameRels = ref<string[]>([]);
const batchFind = ref('');
const batchReplace = ref('');
const batchRegex = ref(false);
const batchCaseSensitive = ref(false);
const batchPrefix = ref('');
const batchSuffix = ref('');
const batchCaseMode = ref<BatchRenameCase>('keep');
const batchStartIndex = ref(1);
const batchPreview = shallowRef<BatchRenameReport | null>(null);
const batchBusy = ref(false);

async function openFileInfoDiff(entry: ExtFolderEntryNode) {
  if (!entry.left || !entry.right || entry.isDir || fileInfoBusy.value) return;
  fileInfoBusy.value = true;
  try {
    fileInfoModal.value = await compareFileInfo(entry.left.fullPath, entry.right.fullPath);
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    fileInfoBusy.value = false;
  }
}

async function copySelectedToFolder(side: 'left' | 'right') {
  if (!result.value) return;
  const targets = selectedEntries.value.filter((e) => !isPureDir(e) && (side === 'left' ? Boolean(e.left) : Boolean(e.right)));
  if (targets.length === 0) return;
  const targetDir = await pickFolder(t('fcPickExportFolder'));
  if (!targetDir) return;
  try {
    const srcRoot = side === 'left' ? result.value.leftRoot : result.value.rightRoot;
    const rep = await copyEntriesToFolder(
      srcRoot,
      targetDir,
      targets.map((e) => e.relPath),
    );
    emit(
      'notify',
      `${t('fcCopyToFolderDone')}: ${rep.copiedFiles} (${formatBytes(rep.bytesCopied)})${rep.errors.length ? ` · ${rep.errors.length} err` : ''}`,
      rep.errors.length ? 'error' : 'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

let batchPreviewSeq = 0;
let batchPreviewTimer: number | null = null;

function scheduleBatchRenamePreview() {
  if (batchPreviewTimer !== null) {
    window.clearTimeout(batchPreviewTimer);
  }
  batchPreviewTimer = window.setTimeout(() => {
    batchPreviewTimer = null;
    void refreshBatchRenamePreview();
  }, 150);
}

function buildExistingSiblingsByDir(side: 'left' | 'right'): Map<string, Set<string>> {
  const map = new Map<string, Set<string>>();
  if (!result.value) return map;
  for (const entry of result.value.entries) {
    const meta = side === 'left' ? entry.left : entry.right;
    if (!meta) continue;
    const parent = entry.parentRel || '';
    let siblings = map.get(parent);
    if (!siblings) {
      siblings = new Set<string>();
      map.set(parent, siblings);
    }
    siblings.add(entry.name);
  }
  return map;
}

async function refreshBatchRenamePreview() {
  if (!result.value || batchRenameRels.value.length === 0) return;
  const seq = ++batchPreviewSeq;
  const options = {
    find: batchFind.value,
    replace: batchReplace.value,
    useRegex: batchRegex.value,
    caseSensitive: batchCaseSensitive.value,
    prefix: batchPrefix.value,
    suffix: batchSuffix.value,
    caseMode: batchCaseMode.value,
    startIndex: Math.max(1, Number(batchStartIndex.value) || 1),
    dryRun: true,
  };
  batchPreview.value = previewBatchRename(
    batchRenameRels.value,
    options,
    buildExistingSiblingsByDir(batchRenameSide.value),
  );
  if (!isTauriRuntime()) return;
  batchBusy.value = true;
  try {
    const root = batchRenameSide.value === 'left' ? result.value.leftRoot : result.value.rightRoot;
    const preview = await batchRenameEntries(root, batchRenameRels.value, options);
    if (seq !== batchPreviewSeq) return;
    batchPreview.value = preview;
  } catch (err) {
    if (seq === batchPreviewSeq) emit('notify', String(err), 'error');
  } finally {
    if (seq === batchPreviewSeq) batchBusy.value = false;
  }
}

function openBatchRenameModal(side: 'left' | 'right') {
  if (!result.value) return;
  const rels = selectedEntries.value
    .filter((e) => !isPureDir(e) && (side === 'left' ? Boolean(e.left && !e.left.isArchiveEntry) : Boolean(e.right && !e.right.isArchiveEntry)))
    .map((e) => e.relPath);
  if (rels.length === 0) return;
  batchRenameSide.value = side;
  batchRenameRels.value = rels;
  batchPreview.value = null;
  batchRenameOpen.value = true;
  void refreshBatchRenamePreview();
}

async function applyBatchRename() {
  if (!result.value || batchRenameRels.value.length === 0 || batchBusy.value) return;
  batchBusy.value = true;
  try {
    const root = batchRenameSide.value === 'left' ? result.value.leftRoot : result.value.rightRoot;
    const rep = await batchRenameEntries(root, batchRenameRels.value, {
      find: batchFind.value,
      replace: batchReplace.value,
      useRegex: batchRegex.value,
      caseSensitive: batchCaseSensitive.value,
      prefix: batchPrefix.value,
      suffix: batchSuffix.value,
      caseMode: batchCaseMode.value,
      startIndex: Math.max(1, Number(batchStartIndex.value) || 1),
      dryRun: false,
    });
    batchPreview.value = rep;
    if (rep.conflictCount > 0 || rep.errors.length > 0) {
      emit('notify', rep.errors.join('; ') || t('fcBatchRenameConflicts'), 'error');
      return;
    }
    batchRenameOpen.value = false;
    emit('notify', `${t('fcBatchRenameDone')}: ${rep.renamedCount}`, 'success');
    await runCompare({ silent: true });
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    batchBusy.value = false;
  }
}

async function exportPatchReport() {
  if (!result.value) return;
  try {
    const patch = await exportFolderDiffPatch(result.value as unknown as FolderCompareResult, 200);
    if (!patch.trim()) {
      emit('notify', t('fcPatchEmpty'), 'info');
      return;
    }
    const saved = await saveExportReport(`folder-diff-${Date.now()}.patch`, patch, 'Unified Patch', ['patch', 'diff']);
    if (saved) emit('notify', `${t('exportPatch')}: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------------------------------------------------------------------------
// Local type aliases backed by FolderCompareResult / useFolderViewHelpers
// ---------------------------------------------------------------------------
type ExtFolderDiffStatus = FolderDiffStatus;
type ExtFolderCompareOptions = FolderCompareOptions;
type ExtFolderEntryNode = FolderEntryNode;
type ExtFolderCompareResult = FolderCompareResult;
type FilterMode = FolderFilterMode;
type SortKey = FolderSortKey;
type SortDir = FolderSortDir;

const ARCHIVE_EXTENSIONS = ['zip', 'jar', 'war', 'ear', 'apk', 'aar', 'nupkg', 'vsix', 'whl', 'tar', 'gz', 'tgz', '7z', 'cdsnap'];
const WRITABLE_ARCHIVE_RE = /\.(zip|jar|war|ear|apk|aar|nupkg|vsix|whl|tar|tar\.gz|tgz|7z)$/i;
const NESTED_ARCHIVE_NAME_RE = /\.(zip|jar|war|ear|apk|aar|nupkg|vsix|whl|tar|tgz|tar\.gz|7z)$/i;
const CRITERIA_VALUES: readonly CompareCriteria[] = ['timestampSize', 'binary', 'crc32', 'sha256', 'rulesBased'];
const ARCHIVE_COMPARE_MODES: readonly ArchiveCompareMode[] = ['expand', 'binary', 'documentText'];
const ROW_HEIGHT = 28;
const VIRTUAL_THRESHOLD = 250;
const VIRTUAL_OVERSCAN = 14;

const BUILTIN_PRESETS: Array<{ id: string; labelKey: string; includeMasks: string[]; excludeMasks: string[] }> = [
  {
    id: 'src',
    labelKey: 'folder.preset.sourceCode',
    includeMasks: ['*.ts', '*.tsx', '*.js', '*.vue', '*.rs', '*.py', '*.go', '*.java', '*.c', '*.cpp', '*.h', '*.cs'],
    excludeMasks: ['node_modules', 'target', 'dist', 'build', '.git'],
  },
  {
    id: 'no-build',
    labelKey: 'folder.preset.noBuild',
    includeMasks: [],
    excludeMasks: ['node_modules', 'target', 'dist', 'build', 'out', '.next', '__pycache__', '*.log', '.git'],
  },
  {
    id: 'docs',
    labelKey: 'folder.preset.docsConfig',
    includeMasks: ['*.md', '*.txt', '*.json', '*.yaml', '*.yml', '*.toml', '*.xml', '*.ini'],
    excludeMasks: ['node_modules', 'target', '.git'],
  },
];

const props = defineProps<{
  leftPath: string;
  rightPath: string;
  refreshNonce?: number;
  refreshPaths?: string[];
  defaultOptions?: Record<string, unknown>;
  permanentDelete?: boolean;
  confirmBeforeDelete?: boolean;
  timestampToleranceSecs?: number;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (
    e: 'open-tab',
    kind: SessionKind | 'folderMerge',
    left: string,
    right: string,
    title?: string,
    base?: string,
    output?: string,
  ): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
  (e: 'update-default-options', opts: Record<string, unknown>): void;
}>();



function readBoolOpt(key: string, fallback: boolean): boolean {
  const v = props.defaultOptions?.[key];
  return typeof v === 'boolean' ? v : fallback;
}

function readIntOpt(key: string, min: number, max: number, fallback: number): number {
  const v = props.defaultOptions?.[key];
  if (typeof v !== 'number' || !Number.isFinite(v)) return fallback;
  return Math.max(min, Math.min(max, Math.trunc(v)));
}

function readCriteriaOpt(): CompareCriteria {
  const v = props.defaultOptions?.['folderCompare.criteria'];
  return CRITERIA_VALUES.includes(v as CompareCriteria) ? (v as CompareCriteria) : 'binary';
}

function readArchiveCompareModeOpt(): ArchiveCompareMode {
  const v = props.defaultOptions?.['folderCompare.archiveCompareMode'];
  return ARCHIVE_COMPARE_MODES.includes(v as ArchiveCompareMode)
    ? (v as ArchiveCompareMode)
    : 'expand';
}

const rootRef = ref<HTMLElement | null>(null);
const leftInput = ref(props.leftPath);
const rightInput = ref(props.rightPath);
const leftPathAuto = usePathAutocomplete(leftInput);
const rightPathAuto = usePathAutocomplete(rightInput);
const loading = ref(false);
const activeScanJobId = ref<string | null>(null);
const scanScannedCount = ref(0);
const result = shallowRef<ExtFolderCompareResult | null>(null);
const filterMode = ref<FilterMode>('all');
const criteria = ref<CompareCriteria>(readCriteriaOpt());
const maskInput = ref('');
const ignoreEmptyDirs = ref(readBoolOpt('folderCompare.ignoreEmptyDirs', false));
const useDefaultExcludes = ref(readBoolOpt('folderCompare.useDefaultExcludes', true));
const detectRenames = ref(readBoolOpt('folderCompare.detectRenames', false));
const flattenView = ref(readBoolOpt('folderCompare.flattenView', false));
const comparePermissions = ref(readBoolOpt('folderCompare.comparePermissions', false));
const compareSymlinks = ref(readBoolOpt('folderCompare.compareSymlinks', false));
const archivePassword = ref<string | null>(null);

// Compare Rules, Alignment, Ignore, Extended Attrs, DST/Timezone & Archive Compare Mode
const rulesPanelOpen = ref(false);
const normalizeUnicodeFilenames = ref(readBoolOpt('folderCompare.normalizeUnicodeFilenames', true));
const ignoreFolderStructure = ref(readBoolOpt('folderCompare.ignoreFolderStructure', false));
const compareExtendedAttrs = ref(readBoolOpt('folderCompare.compareExtendedAttrs', false));
const compareWinAttributes = ref(readBoolOpt('folderCompare.compareWinAttributes', false));
const respectGitignore = ref(readBoolOpt('folderCompare.respectGitignore', false));
const ignoreDstOneHour = ref(readBoolOpt('folderCompare.ignoreDstOneHour', false));
const timezoneOffsetHours = ref(readIntOpt('folderCompare.timezoneOffsetHours', -24, 24, 0));
const archiveCompareMode = ref<ArchiveCompareMode>(readArchiveCompareModeOpt());
const contentIncludeKeyword = ref('');
const contentExcludeKeyword = ref('');
const contentKeywordCaseSensitive = ref(false);
const alignmentOverrides = ref<AlignmentOverrideRule[]>([]);
const manualAlignments = ref<ManualAlignmentPair[]>([]);
const alignPickLeftRel = ref<string | null>(null);
const ignoredRelPaths = ref<string[]>([]);

const insightsModalOpen = ref(false);
const batchScriptModalOpen = ref(false);
const checksumModalOpen = ref(false);
const imageGalleryModalOpen = ref(false);
const copySummaryBusy = ref(false);
const structureMenuOpen = ref(false);
const copyStructureBusy = ref(false);

const activeRuleBadgeCount = computed(() => {
  let count = 0;
  if (!normalizeUnicodeFilenames.value) count++;
  if (ignoreFolderStructure.value) count++;
  if (compareExtendedAttrs.value) count++;
  if (compareWinAttributes.value) count++;
  if (respectGitignore.value) count++;
  if (ignoreDstOneHour.value) count++;
  if (timezoneOffsetHours.value !== 0) count++;
  if (archiveCompareMode.value !== 'expand') count++;
  if (contentIncludeKeyword.value.trim()) count++;
  if (contentExcludeKeyword.value.trim()) count++;
  count += alignmentOverrides.value.filter((r) => r.enabled && r.leftPattern.trim() && r.rightPattern.trim()).length;
  count += manualAlignments.value.length;
  count += ignoredRelPaths.value.length;
  return count;
});

function onRulesOptionChanged() {
  persistOptions();
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

function addAlignmentOverride(leftPattern: string, rightPattern: string) {
  const lp = leftPattern.trim();
  const rp = rightPattern.trim();
  if (!lp || !rp) {
    emit('notify', tr('请输入左侧和右侧文件名匹配规则', 'Please enter both left and right filename patterns'), 'info');
    return;
  }
  alignmentOverrides.value = [
    ...alignmentOverrides.value,
    { leftPattern: lp, rightPattern: rp, enabled: true },
  ];
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

function formatExtendedAttrsTitle(entry: ExtFolderEntryNode): string {
  const leftAttrs = entry.leftExtendedAttrs?.length ? entry.leftExtendedAttrs.join(', ') : '—';
  const rightAttrs = entry.rightExtendedAttrs?.length ? entry.rightExtendedAttrs.join(', ') : '—';
  return (
    tr('左侧扩展属性：', 'Left xattr/ADS: ')
    + leftAttrs
    + '\n'
    + tr('右侧扩展属性：', 'Right xattr/ADS: ')
    + rightAttrs
  );
}

function formatWinAttributesFlags(mask?: number | null): string {
  if (typeof mask !== 'number' || !Number.isFinite(mask)) return '—';
  const r = (mask & 0x01) !== 0 ? 'R' : '-';
  const h = (mask & 0x02) !== 0 ? 'H' : '-';
  const s = (mask & 0x04) !== 0 ? 'S' : '-';
  const a = (mask & 0x20) !== 0 ? 'A' : '-';
  return `${r}${h}${s}${a}`;
}

function formatWinAttrDiffTitle(entry: ExtFolderEntryNode): string {
  const leftFlags = formatWinAttributesFlags(entry.left?.winAttributes);
  const rightFlags = formatWinAttributesFlags(entry.right?.winAttributes);
  return (
    tr('文件属性差异 (只读R / 隐藏H / 系统S / 归档A)', 'File Attribute Difference (Read-Only R / Hidden H / System S / Archive A)')
    + '\n'
    + tr('左侧：', 'Left: ')
    + leftFlags
    + '  |  '
    + tr('右侧：', 'Right: ')
    + rightFlags
  );
}

function toggleAlignmentOverride(idx: number) {
  alignmentOverrides.value = alignmentOverrides.value.map((r, i) =>
    i === idx ? { ...r, enabled: !r.enabled } : r,
  );
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

function removeAlignmentOverride(idx: number) {
  alignmentOverrides.value = alignmentOverrides.value.filter((_, i) => i !== idx);
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

function startAlignWith(entry: ExtFolderEntryNode) {
  if (!entry.left || entry.right || isPureDir(entry)) return;
  alignPickLeftRel.value = entry.relPath;
  emit(
    'status',
    tr('对齐选择模式：点击右侧独有文件完成配对 — ', 'Align Pick Mode: click any right-only file to pair with — ') + entry.relPath,
  );
}

function clearManualAlignments() {
  if (manualAlignments.value.length === 0) return;
  manualAlignments.value = [];
  alignPickLeftRel.value = null;
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

function removeManualAlignment(idx: number) {
  manualAlignments.value = manualAlignments.value.filter((_, i) => i !== idx);
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

function ignoreSelectedForSession(singleEntry?: ExtFolderEntryNode) {
  const targets = singleEntry ? [singleEntry] : selectedEntries.value;
  if (targets.length === 0) return;
  const set = new Set(ignoredRelPaths.value);
  let added = 0;
  for (const e of targets) {
    if (!set.has(e.relPath)) {
      set.add(e.relPath);
      added++;
    }
  }
  if (added === 0) return;
  ignoredRelPaths.value = Array.from(set);
  emit('notify', tr('本次会话已忽略选中项：', 'Ignored selected items for this session: ') + String(added), 'info');
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

function clearIgnoredRelPaths() {
  if (ignoredRelPaths.value.length === 0) return;
  ignoredRelPaths.value = [];
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

// Nested Archive Inspector modal state
const nestedArchiveModal = ref<NestedArchiveModalState | null>(null);

function isInspectableNestedArchive(entry: ExtFolderEntryNode): boolean {
  if (isPureDir(entry)) return false;
  const hasArchFlag = Boolean(entry.isArchive || NESTED_ARCHIVE_NAME_RE.test(entry.name));
  if (!hasArchFlag) return false;
  return Boolean(entry.left || entry.right);
}

async function openNestedArchiveInspector(virtualPath: string, label: string, pushToStack = false) {
  const prevStack = pushToStack && nestedArchiveModal.value ? nestedArchiveModal.value.stack : [];
  const nextStack = [...prevStack, { label, virtualPath }];
  nestedArchiveModal.value = {
    stack: nextStack,
    entries: [],
    loading: true,
    error: null,
  };
  try {
    const list = await listNestedArchiveEntries(virtualPath, archivePassword.value);
    if (!nestedArchiveModal.value) return;
    nestedArchiveModal.value = {
      stack: nextStack,
      entries: list,
      loading: false,
      error: null,
    };
  } catch (err) {
    if (!nestedArchiveModal.value) return;
    nestedArchiveModal.value = {
      stack: nextStack,
      entries: [],
      loading: false,
      error: String(err),
    };
  }
}

async function navigateNestedArchiveBreadcrumb(index: number) {
  const modal = nestedArchiveModal.value;
  if (!modal || index < 0 || index >= modal.stack.length) return;
  const target = modal.stack[index];
  const truncated = modal.stack.slice(0, index);
  nestedArchiveModal.value = {
    stack: [...truncated, target],
    entries: [],
    loading: true,
    error: null,
  };
  try {
    const list = await listNestedArchiveEntries(target.virtualPath, archivePassword.value);
    if (!nestedArchiveModal.value) return;
    nestedArchiveModal.value = {
      stack: [...truncated, target],
      entries: list,
      loading: false,
      error: null,
    };
  } catch (err) {
    if (!nestedArchiveModal.value) return;
    nestedArchiveModal.value = {
      stack: [...truncated, target],
      entries: [],
      loading: false,
      error: String(err),
    };
  }
}

async function openNestedEntryItem(item: NestedArchiveEntry) {
  if (item.isDir) return;
  if (item.isNestedArchive || NESTED_ARCHIVE_NAME_RE.test(item.relPath)) {
    await openNestedArchiveInspector(item.fullVirtualPath, basename(item.relPath) || item.relPath, true);
    return;
  }
  const kind = await detectSessionKind(item.fullVirtualPath, item.fullVirtualPath);
  const finalKind: SessionKind = kind === 'folderCompare' ? 'textCompare' : kind;
  emit('open-tab', finalKind, item.fullVirtualPath, '', basename(item.relPath) || item.relPath);
  nestedArchiveModal.value = null;
}

// Background File Operations Queue with Pause / Resume / Cancel (B5)
interface FileOpQueueTask {
  label: string;
  run: () => Promise<void>;
}
const opQueue = ref<FolderOpQueueState>({
  active: false,
  paused: false,
  cancelled: false,
  title: '',
  currentLabel: '',
  completed: 0,
  total: 0,
  succeeded: 0,
  errors: 0,
});
let opQueueResumeResolver: (() => void) | null = null;

function pauseOpQueue() {
  if (!opQueue.value.active || opQueue.value.paused) return;
  opQueue.value = { ...opQueue.value, paused: true };
}

function resumeOpQueue() {
  if (!opQueue.value.active || !opQueue.value.paused) return;
  opQueue.value = { ...opQueue.value, paused: false };
  const resolve = opQueueResumeResolver;
  opQueueResumeResolver = null;
  resolve?.();
}

function cancelOpQueue() {
  if (!opQueue.value.active) return;
  opQueue.value = { ...opQueue.value, paused: false, cancelled: true };
  const resolve = opQueueResumeResolver;
  opQueueResumeResolver = null;
  resolve?.();
}

async function waitIfOpQueuePaused(): Promise<boolean> {
  while (opQueue.value.paused && !opQueue.value.cancelled) {
    await new Promise<void>((resolve) => {
      opQueueResumeResolver = resolve;
    });
  }
  return !opQueue.value.cancelled;
}

async function runQueuedFileOps(
  title: string,
  tasks: FileOpQueueTask[],
): Promise<{ succeeded: number; errors: number; cancelled: boolean }> {
  if (tasks.length === 0) return { succeeded: 0, errors: 0, cancelled: false };
  if (opQueue.value.active) {
    emit('notify', tr('已有文件操作任务正在进行，请稍候或先取消当前队列', 'Another file operation queue is already running'), 'info');
    return { succeeded: 0, errors: 0, cancelled: true };
  }
  opQueue.value = {
    active: true,
    paused: false,
    cancelled: false,
    title,
    currentLabel: tasks[0].label,
    completed: 0,
    total: tasks.length,
    succeeded: 0,
    errors: 0,
  };
  let succeeded = 0;
  let errors = 0;
  try {
    for (let i = 0; i < tasks.length; i++) {
      const okToContinue = await waitIfOpQueuePaused();
      if (!okToContinue) break;
      const task = tasks[i];
      opQueue.value = { ...opQueue.value, currentLabel: task.label };
      try {
        await task.run();
        succeeded++;
      } catch (err) {
        errors++;
        emit('notify', `${task.label}: ${String(err)}`, 'error');
      }
      opQueue.value = {
        ...opQueue.value,
        completed: i + 1,
        succeeded,
        errors,
      };
    }
    return { succeeded, errors, cancelled: opQueue.value.cancelled };
  } finally {
    const resolve = opQueueResumeResolver;
    opQueueResumeResolver = null;
    resolve?.();
    opQueue.value = {
      active: false,
      paused: false,
      cancelled: false,
      title: '',
      currentLabel: '',
      completed: 0,
      total: 0,
      succeeded: 0,
      errors: 0,
    };
  }
}
const isLeftRemote = computed(() => leftInput.value.trim().startsWith('remote://'));
const isRightRemote = computed(() => rightInput.value.trim().startsWith('remote://'));
const hasRemoteRoot = computed(() => isLeftRemote.value || isRightRemote.value);
const searchQuery = ref('');
const debouncedSearchQuery = ref('');
let searchDebounceTimer: number | null = null;
watch(searchQuery, (q) => {
  if (searchDebounceTimer !== null) {
    window.clearTimeout(searchDebounceTimer);
    searchDebounceTimer = null;
  }
  const trimmed = q.trim();
  if (!trimmed) {
    debouncedSearchQuery.value = '';
    return;
  }
  searchDebounceTimer = window.setTimeout(() => {
    debouncedSearchQuery.value = trimmed;
    searchDebounceTimer = null;
  }, 120);
});
const sortKey = ref<SortKey>('default');
const sortDir = ref<SortDir>('asc');
const collapsedDirs = shallowRef<Set<string>>(new Set());
const selectedRels = shallowRef<Set<string>>(new Set());
const activeRel = ref<string | null>(null);
const hoveredRel = ref<string | null>(null);
const ctxMenu = ref<{ x: number; y: number; entry: ExtFolderEntryNode } | null>(null);
let ctxMenuOpenedAt = 0;

// Filter presets state
const savedPresets = ref<FolderFilterPreset[]>([]);
const presetsOpen = ref(false);
const newPresetName = ref('');
const savingPreset = ref(false);

// Store-backed preferences fallback when parent doesn't pass explicit props
const storePermanentDelete = ref(false);
const storeConfirmDelete = ref(true);
const storeTimestampTolerance = ref(2);

const forcePermanentDelete = computed(() => !isTauriRuntime() && !isHarmonyRuntime());
const effectivePermanentDelete = computed(
  () => forcePermanentDelete.value || (props.permanentDelete ?? storePermanentDelete.value),
);
const effectiveConfirmDelete = computed(() => props.confirmBeforeDelete ?? storeConfirmDelete.value);
const effectiveToleranceSecs = computed(() => props.timestampToleranceSecs ?? storeTimestampTolerance.value);

// Virtual scroll state
const tableWrapRef = ref<HTMLElement | null>(null);
const scrollTop = ref(0);
const viewportHeight = ref(640);

// Inline Quick-Diff Preview Drawer (auto-shows changed file diff on click)
interface QuickPreviewState {
  relPath: string;
  loading: boolean;
  error: string | null;
  kind: 'text' | 'binary' | 'orphan' | 'same' | 'archive' | 'docError';
  changedCount: number;
  leftOnlyCount: number;
  rightOnlyCount: number;
  rows: AlignedDiffRow[];
  summary: string;
  sourceFormat?: string;
  leftPath?: string;
  rightPath?: string;
}
const quickPreviewEnabled = ref(true);
const quickPreview = shallowRef<QuickPreviewState | null>(null);
const quickPreviewHeight = ref(215);
let previewSeq = 0;

// Manual cross-name Compare To... pin
const pinnedCompareSource = ref<{
  side: 'left' | 'right';
  path: string;
  name: string;
  isDir: boolean;
} | null>(null);

let stopQuickPreviewResize: (() => void) | null = null;

function startQuickPreviewResize(ev: PointerEvent) {
  ev.preventDefault();
  stopQuickPreviewResize?.();
  const startY = ev.clientY;
  const startH = quickPreviewHeight.value;
  let pendingY = startY;
  let rafId: number | null = null;
  const onMove = (e: PointerEvent) => {
    pendingY = e.clientY;
    if (rafId !== null) return;
    rafId = window.requestAnimationFrame(() => {
      rafId = null;
      const delta = startY - pendingY;
      const maxH = Math.max(260, Math.round(window.innerHeight * 0.65));
      quickPreviewHeight.value = Math.max(130, Math.min(maxH, startH + delta));
    });
  };
  const onUp = () => {
    if (rafId !== null) {
      window.cancelAnimationFrame(rafId);
      rafId = null;
    }
    window.removeEventListener('pointermove', onMove);
    window.removeEventListener('pointerup', onUp);
    window.removeEventListener('pointercancel', onUp);
    stopQuickPreviewResize = null;
  };
  stopQuickPreviewResize = onUp;
  window.addEventListener('pointermove', onMove);
  window.addEventListener('pointerup', onUp);
  window.addEventListener('pointercancel', onUp);
}

let compareSeq = 0;

function persistOptions() {
  emit('update-default-options', {
    ...(props.defaultOptions ?? {}),
    'folderCompare.criteria': criteria.value,
    'folderCompare.ignoreEmptyDirs': ignoreEmptyDirs.value,
    'folderCompare.useDefaultExcludes': useDefaultExcludes.value,
    'folderCompare.detectRenames': detectRenames.value,
    'folderCompare.flattenView': flattenView.value,
    'folderCompare.comparePermissions': comparePermissions.value,
    'folderCompare.compareSymlinks': compareSymlinks.value,
    'folderCompare.normalizeUnicodeFilenames': normalizeUnicodeFilenames.value,
    'folderCompare.ignoreFolderStructure': ignoreFolderStructure.value,
    'folderCompare.compareExtendedAttrs': compareExtendedAttrs.value,
    'folderCompare.compareWinAttributes': compareWinAttributes.value,
    'folderCompare.respectGitignore': respectGitignore.value,
    'folderCompare.ignoreDstOneHour': ignoreDstOneHour.value,
    'folderCompare.timezoneOffsetHours': timezoneOffsetHours.value,
    'folderCompare.archiveCompareMode': archiveCompareMode.value,
  });
}

watch(
  () => [props.leftPath, props.rightPath],
  ([l, r]) => {
    let changed = false;
    const nextL = (l ?? '').trim();
    const nextR = (r ?? '').trim();
    if (nextL && nextL !== leftInput.value.trim()) {
      leftInput.value = nextL;
      changed = true;
    }
    if (r === '') {
      if (rightInput.value.trim()) {
        rightInput.value = '';
        result.value = null;
      }
    } else if (nextR && nextR !== rightInput.value.trim()) {
      rightInput.value = nextR;
      changed = true;
    }
    if (changed && leftInput.value.trim() && rightInput.value.trim()) {
      void runCompare();
    }
  },
);

function normPath(p: string): string {
  return p.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

function isUnder(path: string, root: string): boolean {
  const p = normPath(path);
  const r = normPath(root);
  return Boolean(r) && (p === r || p.startsWith(`${r}/`) || r.startsWith(`${p}/`));
}

watch(
  () => props.refreshNonce,
  (n, old) => {
    if (n === undefined || n === old || !result.value) return;
    const roots = [result.value.leftRoot, result.value.rightRoot];
    const paths = props.refreshPaths ?? [];
    if (paths.length > 0 && !paths.some((p) => roots.some((r) => isUnder(p, r)))) return;
    void runCompare({ silent: true }).then((ok) => {
      if (!ok) return;
      const msg = t('externalReloaded');
      emit(
        'notify',
        msg === 'externalReloaded'
          ? tr('文件已在外部修改，已刷新', 'Files changed on disk — reloaded')
          : msg,
        'info',
      );
    });
  },
);

function parseMasks(raw: string): { include: string[]; exclude: string[] } {
  return parseFolderMasks(raw, useDefaultExcludes.value);
}

function formatMasksToInput(include: string[], exclude: string[]): string {
  return formatFolderMasks(include, exclude, useDefaultExcludes.value);
}

// ---------------------------------------------------------------------------
// Archive In-Place Write-Back (ZIP/JAR/WAR/TAR/TAR.GZ/7Z) & MTP Devices Picker
// ---------------------------------------------------------------------------
function isWritableArchiveRoot(rootPath?: string | null): boolean {
  return isTauriRuntime() && Boolean(rootPath && WRITABLE_ARCHIVE_RE.test(rootPath.trim()));
}

const leftIsWritableArchive = computed(() => isWritableArchiveRoot(result.value?.leftRoot));
const rightIsWritableArchive = computed(() => isWritableArchiveRoot(result.value?.rightRoot));
const archiveWriteBusy = ref(false);

async function invokeArchiveBatchOps(archivePath: string, ops: ZipBatchOp[]) {
  try {
    return archivePassword.value
      ? await applyArchiveBatchOps(archivePath, ops, archivePassword.value)
      : await applyArchiveBatchOps(archivePath, ops);
  } catch (err) {
    if (String(err).includes('[CLEARDIFF_ARCHIVE_ENCRYPTED]')) {
      const pwd = await appPrompt(t('folder.adv.archivePasswordPrompt'), '', {
        title: t('folder.adv.archivePasswordPrompt'),
      });
      if (pwd !== null && pwd.length > 0) {
        archivePassword.value = pwd;
        return applyArchiveBatchOps(archivePath, ops, pwd);
      }
    }
    throw err;
  }
}

function splitArchiveVirtualPath(
  fullPath: string,
  fallbackArchiveRoot?: string | null,
  fallbackEntryRel?: string | null,
): { archivePath: string; entryRel: string } | null {
  const idx = fullPath.lastIndexOf('!/');
  if (idx > 0) {
    const archivePath = fullPath.slice(0, idx);
    const entryRel = fullPath.slice(idx + 2).replace(/^\/+/, '');
    if (archivePath && entryRel) return { archivePath, entryRel };
  }
  if (fallbackArchiveRoot && fallbackEntryRel) {
    return { archivePath: fallbackArchiveRoot, entryRel: fallbackEntryRel.replace(/^\/+/, '') };
  }
  return null;
}

const selectedWritableToRight = computed(() =>
  rightIsWritableArchive.value
    ? selectedEntries.value.filter(
        (e) => !isPureDirEntry(e) && Boolean(e.left && !e.left.isDir),
      )
    : [],
);
const selectedWritableToLeft = computed(() =>
  leftIsWritableArchive.value
    ? selectedEntries.value.filter(
        (e) => !isPureDirEntry(e) && Boolean(e.right && !e.right.isDir),
      )
    : [],
);
const selectedArchiveDeletableLeft = computed(() =>
  leftIsWritableArchive.value
    ? selectedEntries.value.filter((e) => !isPureDirEntry(e) && Boolean(e.left && !e.left.isDir))
    : [],
);
const selectedArchiveDeletableRight = computed(() =>
  rightIsWritableArchive.value
    ? selectedEntries.value.filter((e) => !isPureDirEntry(e) && Boolean(e.right && !e.right.isDir))
    : [],
);

async function writeSelectedToArchive(targetSide: 'left' | 'right', singleEntry?: ExtFolderEntryNode) {
  if (!result.value || archiveWriteBusy.value) return;
  const archivePath = targetSide === 'right' ? result.value.rightRoot : result.value.leftRoot;
  const sourceRoot = targetSide === 'right' ? result.value.leftRoot : result.value.rightRoot;
  if (!isWritableArchiveRoot(archivePath)) return;
  const candidates = singleEntry
    ? [singleEntry]
    : targetSide === 'right'
      ? selectedWritableToRight.value
      : selectedWritableToLeft.value;
  const eligible = candidates.filter((e) => {
    if (isPureDirEntry(e)) return false;
    const srcMeta = targetSide === 'right' ? e.left : e.right;
    return Boolean(srcMeta && !srcMeta.isDir);
  });
  if (eligible.length === 0) return;

  const ops: ZipBatchOp[] = [];
  for (const e of eligible) {
    const srcMeta = targetSide === 'right' ? e.left : e.right;
    if (!srcMeta) continue;
    if (srcMeta.isArchiveEntry) {
      const parsed = splitArchiveVirtualPath(srcMeta.fullPath, sourceRoot, e.relPath);
      if (!parsed) continue;
      ops.push({
        kind: 'copyFromArchive',
        srcArchivePath: parsed.archivePath,
        srcEntryRel: parsed.entryRel,
        srcPassword: archivePassword.value ?? null,
        dstEntryRel: e.relPath,
      });
    } else {
      ops.push({
        kind: 'copyFromLocal',
        srcPath: srcMeta.fullPath,
        entryRel: e.relPath,
      });
    }
  }
  if (ops.length === 0) return;

  archiveWriteBusy.value = true;
  try {
    const summary = await invokeArchiveBatchOps(archivePath, ops);
    emit('notify', t('folder.adv.archiveWriteDone', { preserved: summary.entriesPreserved }), 'success');
    await runCompare();
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    archiveWriteBusy.value = false;
  }
}

async function deleteSelectedFromArchive(targetSide: 'left' | 'right', singleEntry?: ExtFolderEntryNode) {
  if (!result.value || archiveWriteBusy.value) return;
  const archivePath = targetSide === 'right' ? result.value.rightRoot : result.value.leftRoot;
  if (!isWritableArchiveRoot(archivePath)) return;
  const candidates = singleEntry
    ? [singleEntry]
    : targetSide === 'right'
      ? selectedArchiveDeletableRight.value
      : selectedArchiveDeletableLeft.value;
  const eligible = candidates.filter((e) => {
    if (isPureDirEntry(e)) return false;
    const meta = targetSide === 'right' ? e.right : e.left;
    return Boolean(meta && !meta.isDir);
  });
  if (eligible.length === 0) return;

  const previewList = eligible
    .slice(0, 5)
    .map((e) => e.relPath)
    .join('\n');
  const ok = await appConfirm(`${t('folder.adv.archiveDelete')}\n${previewList}`, {
    title: t('folder.adv.archiveDelete'),
    confirmText: t('confirm'),
    cancelText: t('cancel'),
    danger: true,
  });
  if (!ok) return;

  const ops: ZipBatchOp[] = eligible.map((e) => ({
    kind: 'delete',
    entryRel: e.relPath,
  }));

  archiveWriteBusy.value = true;
  try {
    const summary = await invokeArchiveBatchOps(archivePath, ops);
    emit('notify', t('folder.adv.archiveWriteDone', { preserved: summary.entriesPreserved }), 'success');
    await runCompare();
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    archiveWriteBusy.value = false;
  }
}

const mtpOpen = ref(false);
const mtpLoading = ref(false);
const mtpDevices = ref<PortableDeviceInfo[]>([]);

async function refreshPortableDevices() {
  mtpLoading.value = true;
  try {
    const list = await listPortableDevices();
    mtpDevices.value = Array.isArray(list) ? list : [];
  } catch (err) {
    mtpDevices.value = [];
    emit('notify', String(err), 'error');
  } finally {
    mtpLoading.value = false;
  }
}

function toggleMtpPopover() {
  presetsOpen.value = false;
  rulesPanelOpen.value = false;
  structureMenuOpen.value = false;
  ctxMenu.value = null;
  mtpOpen.value = !mtpOpen.value;
  if (mtpOpen.value) {
    void refreshPortableDevices();
  }
}

function toggleStructureMenu() {
  presetsOpen.value = false;
  rulesPanelOpen.value = false;
  mtpOpen.value = false;
  ctxMenu.value = null;
  structureMenuOpen.value = !structureMenuOpen.value;
}

async function copyStructureOnly(direction: 'lr' | 'rl') {
  structureMenuOpen.value = false;
  if (copyStructureBusy.value) return;
  const left = leftInput.value.trim();
  const right = rightInput.value.trim();
  if (!left || !right) {
    emit('notify', tr('请先选择左侧和右侧目录', 'Please select both left and right folders first'), 'info');
    return;
  }
  if (direction === 'lr' && result.value?.rightIsArchive) {
    emit('notify', tr('右侧是只读压缩包，无法复制目录骨架', 'Right side is a read-only archive'), 'error');
    return;
  }
  if (direction === 'rl' && result.value?.leftIsArchive) {
    emit('notify', tr('左侧是只读压缩包，无法复制目录骨架', 'Left side is a read-only archive'), 'error');
    return;
  }
  const src = direction === 'lr' ? left : right;
  const dst = direction === 'lr' ? right : left;
  const dirText =
    direction === 'lr'
      ? tr('左侧 → 右侧', 'Left → Right')
      : tr('右侧 → 左侧', 'Right → Left');
  const confirmMsg =
    tr('确定仅复制目录骨架（不会复制任何文件内容）？', 'Copy empty folder structure only (no files will be copied)?')
    + `\n${dirText}\n`
    + tr('源目录：', 'Source: ')
    + src
    + '\n'
    + tr('目标目录：', 'Target: ')
    + dst;
  const ok = await appConfirm(confirmMsg, {
    title: tr('仅复制目录骨架', 'Copy Folder Structure Only'),
  });
  if (!ok) return;

  copyStructureBusy.value = true;
  try {
    const rep = await copyFolderStructureOnly(src, dst);
    const msg =
      tr('目录骨架复制完成：新建 ', 'Folder structure copied: created ')
      + String(rep.createdDirs)
      + tr(' 个目录，已存在 ', ' dir(s), existing ')
      + String(rep.existingDirs)
      + tr(' 个目录', ' dir(s)')
      + (rep.skippedSymlinks > 0
        ? tr('，跳过符号链接 ', ', skipped symlinks ') + String(rep.skippedSymlinks)
        : '');
    emit('notify', msg, 'success');
    if (rep.createdDirs > 0 && result.value) {
      await runCompare({ silent: true });
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    copyStructureBusy.value = false;
  }
}

function onInsightsDeleted() {
  if (result.value) {
    void runCompare({ silent: true });
  }
}

function onBatchScriptExecuted(res: BatchScriptRunResult, wasDryRun: boolean) {
  if (!wasDryRun && res.ok && res.executedSteps > 0 && result.value) {
    void runCompare({ silent: true });
  }
}

function pickPortableDevice(dev: PortableDeviceInfo, side: 'left' | 'right') {
  if (side === 'left') leftInput.value = dev.mountPath;
  else rightInput.value = dev.mountPath;
  mtpOpen.value = false;
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) {
    void runCompare();
  }
}

async function hydrateStoreMetadata() {
  try {
    const store = await loadSessionStore();
    const prefs = store.preferences as unknown as Record<string, unknown>;
    if (typeof prefs.permanentDelete === 'boolean') {
      storePermanentDelete.value = prefs.permanentDelete;
    }
    if (typeof prefs.confirmBeforeDelete === 'boolean') {
      storeConfirmDelete.value = prefs.confirmBeforeDelete;
    }
    if (typeof prefs.timestampToleranceSecs === 'number') {
      storeTimestampTolerance.value = prefs.timestampToleranceSecs;
    }
    if (Array.isArray(prefs.alignmentOverrides) && alignmentOverrides.value.length === 0) {
      alignmentOverrides.value = (prefs.alignmentOverrides as AlignmentOverrideRule[]).map((r) => ({
        leftPattern: String(r.leftPattern ?? ''),
        rightPattern: String(r.rightPattern ?? ''),
        enabled: r.enabled !== false,
      }));
    }
    savedPresets.value = Array.isArray(store.folderFilterPresets) ? store.folderFilterPresets : [];
  } catch {
    savedPresets.value = [];
  }
}

function applyPreset(preset: { includeMasks: string[]; excludeMasks: string[]; name?: string }) {
  // If preset explicitly defines exclusions not containing system defaults, disable implicit defaults
  // only when the preset has excludes and doesn't include `.git`, otherwise keep user's setting cleanly.
  maskInput.value = formatMasksToInput(preset.includeMasks, preset.excludeMasks);
  presetsOpen.value = false;
  if (leftInput.value.trim() && rightInput.value.trim()) {
    void runCompare();
  }
}

async function saveCurrentPreset() {
  const name = newPresetName.value.trim();
  if (!name) {
    emit('notify', tr('请输入预设名称', 'Please enter a preset name'), 'info');
    return;
  }
  const { include, exclude } = parseMasks(maskInput.value);
  if (include.length === 0 && exclude.length === 0) {
    emit('notify', tr('当前筛选掩码为空，无法保存预设', 'Current filter masks are empty'), 'info');
    return;
  }
  const preset: FolderFilterPreset = {
    name,
    includeMasks: include,
    excludeMasks: exclude,
    updatedAt: new Date().toISOString(),
  };
  savingPreset.value = true;
  try {
    savedPresets.value = await upsertFilterPreset(preset);
    newPresetName.value = '';
    emit('notify', t('msg.folder.presetSaved', { name }), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    savingPreset.value = false;
  }
}

async function removePreset(name: string) {
  try {
    savedPresets.value = await deleteFilterPreset(name);
    emit('notify', t('msg.folder.presetDeleted', { name }), 'info');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

let compareAbortCtrl: AbortController | null = null;
const searchInputEl = ref<HTMLInputElement | null>(null);
const compareProgress = ref<{ done: number; total: number; current: string } | null>(null);

function makeScanJobId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  return `fc-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 9)}`;
}

function cancelCompare() {
  const jobId = activeScanJobId.value;
  activeScanJobId.value = null;
  if (jobId) {
    void cancelScanJob(jobId);
  }
  if (compareAbortCtrl) {
    compareAbortCtrl.abort();
    compareAbortCtrl = null;
  }
  compareSeq++;
  loading.value = false;
  compareProgress.value = null;
  scanScannedCount.value = 0;
  emit('status', tr('已取消文件夹扫描', 'Folder scan cancelled'));
  emit('notify', tr('已取消当前文件夹扫描', 'Cancelled folder scan'), 'info');
}

async function runCompare(runOpts: { silent?: boolean; fromPasswordRetry?: boolean } = {}): Promise<boolean> {
  // A background refresh must never abort (and strand the spinner of) a foreground scan in progress
  if (runOpts.silent && loading.value) return false;
  const l = runOpts.silent && result.value ? result.value.leftRoot : leftInput.value.trim();
  const r = runOpts.silent && result.value ? result.value.rightRoot : rightInput.value.trim();
  if (!l || !r) return false;
  if (activeScanJobId.value) {
    void cancelScanJob(activeScanJobId.value);
    activeScanJobId.value = null;
  }
  if (compareAbortCtrl) {
    compareAbortCtrl.abort();
    compareAbortCtrl = null;
  }
  const abortCtrl = new AbortController();
  compareAbortCtrl = abortCtrl;
  const jobId = makeScanJobId();
  const rootsChanged =
    !result.value ||
    normPath(result.value.leftRoot) !== normPath(l) ||
    normPath(result.value.rightRoot) !== normPath(r);
  if (rootsChanged && !runOpts.fromPasswordRetry) {
    archivePassword.value = null;
  }
  if (!runOpts.silent) {
    emit('update-paths', l, r);
    activeScanJobId.value = jobId;
    loading.value = true;
    compareProgress.value = null;
    scanScannedCount.value = 0;
    emit('status', tr('正在对比文件夹...', 'Comparing folders...'));
  }
  const seq = ++compareSeq;
  try {
    const { include, exclude } = parseMasks(maskInput.value);
    const attrBounds = normalizeAttrFilterBounds(attrFilter.value);
    const activeOverrides = alignmentOverrides.value.filter(
      (rule) => rule.leftPattern.trim() && rule.rightPattern.trim(),
    );
    const opts: ExtFolderCompareOptions = {
      criteria: criteria.value,
      timestampToleranceSecs: effectiveToleranceSecs.value,
      includeMasks: include,
      excludeMasks: exclude,
      ignoreEmptyDirs: ignoreEmptyDirs.value,
      followSymlinks: false,
      maxDepth: null,
      detectRenames: detectRenames.value,
      comparePermissions: comparePermissions.value,
      compareExtendedAttrs: compareExtendedAttrs.value,
      compareWinAttributes: compareWinAttributes.value,
      respectGitignore: respectGitignore.value,
      compareSymlinks: compareSymlinks.value,
      archivePassword: archivePassword.value,
      minSizeBytes: attrBounds.minSizeBytes,
      maxSizeBytes: attrBounds.maxSizeBytes,
      modifiedAfterMs: attrBounds.modifiedAfterMs,
      modifiedBeforeMs: attrBounds.modifiedBeforeMs,
      alignmentOverrides: activeOverrides,
      manualAlignments: manualAlignments.value,
      normalizeUnicodeFilenames: normalizeUnicodeFilenames.value,
      ignoreFolderStructure: ignoreFolderStructure.value,
      contentIncludeKeyword: contentIncludeKeyword.value.trim() || null,
      contentExcludeKeyword: contentExcludeKeyword.value.trim() || null,
      contentKeywordCaseSensitive: contentKeywordCaseSensitive.value,
      archiveCompareMode: archiveCompareMode.value,
      ignoredRelPaths: ignoredRelPaths.value,
      ignoreDstOneHour: ignoreDstOneHour.value,
      timezoneOffsetHours: timezoneOffsetHours.value,
      textRules: {
        ignoreCase: false,
        whitespace: 'exact',
        ignoreBlankLines: false,
        ignoreLineEndings: true,
        ignoreComments: false,
        unimportantRegexes: [],
        algorithm: 'myers',
        computeInline: false,
      },
    };
    const nextRes = (await compareFolders(l, r, opts, {
      signal: abortCtrl.signal,
      jobId,
      onScanProgress: (scanned: number) => {
        if (seq !== compareSeq || runOpts.silent) return;
        scanScannedCount.value = scanned;
        emit('status', t('msg.folder.scanningProgress', { count: scanned }));
      },
      onProgress: (done, total, currentRel) => {
        if (seq !== compareSeq || runOpts.silent) return;
        compareProgress.value = { done, total, current: currentRel };
        const pct = total > 0 ? Math.round((done / total) * 100) : 0;
        emit('status', t('msg.folder.comparingProgress', { done, total, pct, path: currentRel }));
      },
    })) as unknown as ExtFolderCompareResult;
    if (seq !== compareSeq) return false;
    result.value = nextRes;
    if (!runOpts.silent) {
      selectedRels.value = new Set();
      activeRel.value = null;
      quickPreview.value = null;
    }
    const s = nextRes.stats;
    const contentDiffCnt = computeContentDiffCount(nextRes);
    const totalChanged = Math.max(0, s.totalItems - s.sameFiles);
    const renamedPart = s.renamedFiles
      ? t('msg.folder.renamedPart', { count: s.renamedFiles })
      : '';
    emit(
      'status',
      t('msg.folder.compareSummary', {
        ms: s.elapsedMs,
        total: s.totalItems,
        diffs: contentDiffCnt,
        leftOnly: s.leftOrphanFiles,
        rightOnly: s.rightOrphanFiles,
        renamedPart,
      }),
    );
    if (!runOpts.silent && s.totalItems > 0) {
      if (contentDiffCnt > 0) {
        const orphanTotal = s.leftOrphanFiles + s.rightOrphanFiles;
        emit(
          'notify',
          orphanTotal > 0
            ? t('msg.folder.foundContentDiffsWithOrphans', { diffs: contentDiffCnt, orphans: orphanTotal })
            : t('msg.folder.foundContentDiffs', { diffs: contentDiffCnt }),
          'info',
        );
      } else if (totalChanged > 0) {
        emit(
          'notify',
          t('msg.folder.foundFolderDiffs', { count: totalChanged }),
          'info',
        );
      } else {
        emit(
          'notify',
          t('msg.folder.foldersIdentical', { total: s.totalItems }),
          'success',
        );
      }
    }
    // Auto-select & preview the first content-different file if quick preview is enabled and few diffs exist
    if (!runOpts.silent && quickPreviewEnabled.value && contentDiffCnt > 0) {
      const firstDiff = nextRes.entries.find((e) => !isPureDir(e) && isEntryContentDiff(e));
      if (firstDiff) {
        activeRel.value = firstDiff.relPath;
        selectedRels.value = new Set([firstDiff.relPath]);
        void loadQuickPreview(firstDiff);
      }
    }
    return true;
  } catch (err) {
    if ((err as { name?: string })?.name === 'AbortError' || seq !== compareSeq) {
      return false;
    }
    if (
      seq === compareSeq &&
      !runOpts.silent &&
      String(err).includes('[CLEARDIFF_ARCHIVE_ENCRYPTED]')
    ) {
      loading.value = false;
      compareProgress.value = null;
      const pwd = await appPrompt(t('folder.adv.archivePasswordPrompt'), '', {
        title: t('folder.adv.archivePasswordPrompt'),
      });
      if (pwd !== null && pwd.length > 0 && seq === compareSeq) {
        archivePassword.value = pwd;
        return runCompare({ ...runOpts, fromPasswordRetry: true });
      }
      return false;
    }
    if (seq === compareSeq) {
      if (rootsChanged) result.value = null;
      emit('notify', String(err), 'error');
    }
    return false;
  } finally {
    if (compareAbortCtrl === abortCtrl) {
      compareAbortCtrl = null;
    }
    if (seq === compareSeq && !runOpts.silent) {
      loading.value = false;
      activeScanJobId.value = null;
      compareProgress.value = null;
      scanScannedCount.value = 0;
    }
  }
}

async function browseSide(side: 'left' | 'right') {
  const dir = await pickFolder(
    side === 'left' ? tr('选择左侧文件夹', 'Select left folder') : tr('选择右侧文件夹', 'Select right folder'),
  );
  if (!dir) return;
  if (side === 'left') leftInput.value = dir;
  else rightInput.value = dir;
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

async function browseArchive(side: 'left' | 'right') {
  const file = await pickFile(
    side === 'left'
      ? tr('选择左侧压缩包或目录快照 (.cdsnap)', 'Select left archive or snapshot (.cdsnap)')
      : tr('选择右侧压缩包或目录快照 (.cdsnap)', 'Select right archive or snapshot (.cdsnap)'),
    tr('压缩包 / 快照', 'Archives & Snapshots'),
    ARCHIVE_EXTENSIONS,
  );
  if (!file) return;
  if (side === 'left') leftInput.value = file;
  else rightInput.value = file;
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

const snapshotBusy = ref(false);
async function saveSideSnapshot(side: 'left' | 'right') {
  const target = (side === 'left' ? leftInput.value : rightInput.value).trim();
  if (!target || snapshotBusy.value) return;
  snapshotBusy.value = true;
  try {
    const { include, exclude } = parseMasks(maskInput.value);
    const snapOpts: ExtFolderCompareOptions = {
      criteria: criteria.value,
      timestampToleranceSecs: effectiveToleranceSecs.value,
      includeMasks: include,
      excludeMasks: exclude,
      ignoreEmptyDirs: ignoreEmptyDirs.value,
      followSymlinks: false,
      maxDepth: null,
      detectRenames: detectRenames.value,
      comparePermissions: comparePermissions.value,
      compareExtendedAttrs: compareExtendedAttrs.value,
      compareWinAttributes: compareWinAttributes.value,
      respectGitignore: respectGitignore.value,
      compareSymlinks: compareSymlinks.value,
      ignoreDstOneHour: ignoreDstOneHour.value,
      timezoneOffsetHours: timezoneOffsetHours.value,
      archivePassword: archivePassword.value,
      textRules: {
        ignoreCase: false,
        whitespace: 'exact' as const,
        ignoreBlankLines: false,
        ignoreLineEndings: true,
        ignoreComments: false,
        unimportantRegexes: [] as string[],
        algorithm: 'myers' as const,
        computeInline: false,
      },
    };
    const saved = await saveFolderSnapshot(target, true, snapOpts, result.value, side);
    if (saved) {
      emit(
        'notify',
        t('msg.folder.snapshotSaved', { count: saved.count, path: saved.path }),
        'success',
      );
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    snapshotBusy.value = false;
  }
}

function swapSides() {
  const tmp = leftInput.value;
  leftInput.value = rightInput.value;
  rightInput.value = tmp;
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

function toggleOptionAndCompare(
  which: 'detectRenames' | 'ignoreEmptyDirs' | 'useDefaultExcludes' | 'comparePermissions' | 'compareSymlinks',
) {
  if (which === 'detectRenames') detectRenames.value = !detectRenames.value;
  else if (which === 'ignoreEmptyDirs') ignoreEmptyDirs.value = !ignoreEmptyDirs.value;
  else if (which === 'comparePermissions') comparePermissions.value = !comparePermissions.value;
  else if (which === 'compareSymlinks') compareSymlinks.value = !compareSymlinks.value;
  else useDefaultExcludes.value = !useDefaultExcludes.value;
  persistOptions();
  if (leftInput.value.trim() && rightInput.value.trim()) {
    void runCompare();
  }
}

function formatPosixMode(meta?: SideFileMeta | null): string {
  if (!meta) return '';
  if (typeof meta.posixMode === 'number') {
    return `0${(meta.posixMode & 0o777).toString(8).padStart(3, '0')}`;
  }
  return meta.isExecutable ? '+x' : '';
}

function toggleFlatten() {
  flattenView.value = !flattenView.value;
  persistOptions();
}

function onCriteriaChange() {
  persistOptions();
  void runCompare();
}

function toggleDir(rel: string) {
  const next = new Set(collapsedDirs.value);
  if (next.has(rel)) next.delete(rel);
  else next.add(rel);
  collapsedDirs.value = next;
}

function expandAll() {
  collapsedDirs.value = new Set();
}

function collapseAll() {
  if (!result.value) return;
  const dirs = new Set<string>();
  for (const e of result.value.entries) {
    if (e.isDir) dirs.add(e.relPath);
  }
  collapsedDirs.value = dirs;
}

/** Collapses all identical folders while expanding only ancestor directories containing changes. */
function expandDiffsOnly() {
  if (!result.value) return;
  const { collapsedDirs: nextCollapsed, expandedCount } = computeCollapsedDirsForDiffsOnly(
    result.value.entries,
  );
  collapsedDirs.value = nextCollapsed;
  emit(
    'status',
    expandedCount > 0
      ? t('msg.folder.expandedDiffFolders', { count: expandedCount })
      : tr('所有子目录均无差异，已折叠全部目录', 'No sub-folder diffs found — collapsed all folders'),
  );
}

function pinForManualCompare(entry: ExtFolderEntryNode, side: 'left' | 'right') {
  const meta = side === 'left' ? entry.left : entry.right;
  if (!meta) return;
  pinnedCompareSource.value = {
    side,
    path: meta.fullPath,
    name: entry.name,
    isDir: meta.isDir,
  };
  emit(
    'notify',
    t('msg.folder.pinnedSource', { name: entry.name }),
    'info',
  );
}

async function compareWithPinned(entry: ExtFolderEntryNode, side: 'left' | 'right') {
  const src = pinnedCompareSource.value;
  const meta = side === 'left' ? entry.left : entry.right;
  if (!src || !meta) return;
  const lPath = src.side === 'left' ? src.path : meta.fullPath;
  const rPath = src.side === 'left' ? meta.fullPath : src.path;
  const lName = src.side === 'left' ? src.name : entry.name;
  const rName = src.side === 'left' ? entry.name : src.name;
  pinnedCompareSource.value = null;
  if (src.isDir && meta.isDir) {
    emit('open-tab', 'folderCompare', lPath, rPath, `${lName} ⇄ ${rName}`);
    return;
  }
  const kind = await detectSessionKind(lPath, rPath);
  const finalKind: SessionKind = kind === 'folderCompare' && (!src.isDir || !meta.isDir) ? 'textCompare' : kind;
  emit('open-tab', finalKind, lPath, rPath, `${lName} ⇄ ${rName}`);
}

async function createSubfolderOnSide(entry: ExtFolderEntryNode, side: 'left' | 'right') {
  if (!result.value) return;
  if ((side === 'left' && result.value.leftIsArchive) || (side === 'right' && result.value.rightIsArchive)) {
    emit('notify', tr('压缩包为只读，无法新建文件夹', 'Cannot create folders inside a read-only archive'), 'error');
    return;
  }
  const sideRoot = side === 'left' ? result.value.leftRoot : result.value.rightRoot;
  const meta = side === 'left' ? entry.left : entry.right;
  const targetParent = meta && meta.isDir
    ? meta.fullPath
    : entry.parentRel
      ? joinChild(sideRoot, entry.parentRel)
      : sideRoot;
  const sideLabel = side === 'left' ? t('leftSide') : t('rightSide');
  const dirNameRaw = await appPrompt(
    t('msg.folder.newFolderPrompt', { side: sideLabel, parent: basename(targetParent) || targetParent }),
    '',
    {
      title: tr('新建文件夹', 'New Folder'),
      placeholder: tr('输入文件夹名称...', 'Folder name...'),
    },
  );
  if (dirNameRaw === null) return;
  const dirName = dirNameRaw.trim();
  if (!dirName || dirName === '.' || dirName === '..' || /[\\/\0]/.test(dirName)) {
    emit('notify', tr('文件夹名称无效（不能包含路径分隔符）', 'Invalid folder name'), 'error');
    return;
  }
  try {
    await createDirPath(targetParent, dirName);
    emit('notify', t('msg.folder.createdFolder', { name: dirName }), 'success');
    await runCompare();
  } catch (err) {
    emit('notify', t('msg.folder.createFolderFailed', { error: String(err) }), 'error');
  }
}

async function copyMarkdownSummary() {
  if (!result.value || copySummaryBusy.value) return;
  copySummaryBusy.value = true;
  try {
    const md = await exportFolderDiffMarkdown(result.value as unknown as FolderCompareResult);
    await writeClipboardText(md);
    emit(
      'notify',
      tr('已复制 Markdown 对比摘要到剪贴板', 'Copied Markdown diff summary to clipboard'),
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    copySummaryBusy.value = false;
  }
}

async function copyJsonSummary() {
  if (!result.value || copySummaryBusy.value) return;
  copySummaryBusy.value = true;
  try {
    const json = await exportFolderDiffJsonSummary(result.value as unknown as FolderCompareResult);
    await writeClipboardText(json);
    emit(
      'notify',
      tr('已复制 JSON 对比摘要到剪贴板', 'Copied JSON diff summary to clipboard'),
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    copySummaryBusy.value = false;
  }
}

function onOpenGalleryImageDiff(leftPath: string, rightPath: string, title: string) {
  imageGalleryModalOpen.value = false;
  emit('open-tab', 'pictureCompare', leftPath, rightPath, title);
}

function toggleSort(key: Exclude<SortKey, 'default'>) {
  if (sortKey.value !== key) {
    sortKey.value = key;
    sortDir.value = 'asc';
  } else if (sortDir.value === 'asc') {
    sortDir.value = 'desc';
  } else {
    sortKey.value = 'default';
    sortDir.value = 'asc';
  }
}

function sortIndicator(key: Exclude<SortKey, 'default'>): string {
  if (sortKey.value !== key) return '';
  return sortDir.value === 'asc' ? ' ▲' : ' ▼';
}

const isPureDir = isPureDirEntry;
const isSizeDifferent = isEntrySizeDifferent;

const contentDiffCount = computed(() => computeContentDiffCount(result.value));
const totalDiffCount = computed(() => {
  if (!result.value) return 0;
  return Math.max(0, result.value.stats.totalItems - result.value.stats.sameFiles);
});

const diffFileEntries = computed<ExtFolderEntryNode[]>(() => {
  if (!result.value) return [];
  return result.value.entries.filter((e) => !isPureDir(e) && e.status !== 'same');
});

const activeEntry = computed<ExtFolderEntryNode | null>(() => {
  if (!activeRel.value) return null;
  return entryByRel.value.get(activeRel.value) ?? null;
});

function formatEntryBadge(e: ExtFolderEntryNode): string {
  if (isPureDir(e)) {
    if (e.status === 'same') return t('identical');
    const cnt = e.diffChildCount ?? 0;
    if (cnt > 0) {
      return e.contentDiff
        ? t('msg.folder.badgeDiffs', { count: cnt })
        : t('msg.folder.badgeChanges', { count: cnt });
    }
    return statusLabel(e.status);
  }
  if (isEntryContentDiff(e)) {
    if (e.status === 'leftNewer') return tr('内容差异 · 左新', 'Diff · L Newer');
    if (e.status === 'rightNewer') return tr('内容差异 · 右新', 'Diff · R Newer');
    return tr('内容差异', 'Content Diff');
  }
  return statusLabel(e.status);
}

function clearActiveFilters() {
  filterMode.value = 'all';
  searchQuery.value = '';
  debouncedSearchQuery.value = '';
}

const entryByRel = computed(() => {
  const map = new Map<string, ExtFolderEntryNode>();
  if (!result.value) return map;
  for (const e of result.value.entries) {
    map.set(e.relPath, e);
  }
  return map;
});

/** Entries matching active filterMode + searchQuery + attrFilter (used by both tree & batchSelect). */
const matchedFileEntries = computed<ExtFolderEntryNode[]>(() => {
  if (!result.value) return [];
  return buildMatchedFileEntries(
    result.value.entries,
    filterMode.value,
    debouncedSearchQuery.value,
    attrFilter.value,
  );
});

const visibleEntries = computed<ExtFolderEntryNode[]>(() => {
  if (!result.value) return [];
  return flattenVisibleFolderTree(result.value.entries, {
    filterMode: filterMode.value,
    searchQuery: debouncedSearchQuery.value,
    flattenView: flattenView.value,
    collapsedDirs: collapsedDirs.value,
    sortKey: sortKey.value,
    sortDir: sortDir.value,
    attrFilter: attrFilter.value,
  });
});

// Lightweight virtual windowing for large trees (> 250 visible rows)
const useVirtual = computed(() => visibleEntries.value.length > VIRTUAL_THRESHOLD);
const virtualStart = computed(() => {
  if (!useVirtual.value) return 0;
  return Math.max(0, Math.floor(scrollTop.value / ROW_HEIGHT) - VIRTUAL_OVERSCAN);
});
const virtualEnd = computed(() => {
  if (!useVirtual.value) return visibleEntries.value.length;
  const count = Math.ceil(viewportHeight.value / ROW_HEIGHT) + VIRTUAL_OVERSCAN * 2;
  return Math.min(visibleEntries.value.length, virtualStart.value + count);
});
const renderedEntries = computed(() =>
  useVirtual.value
    ? visibleEntries.value.slice(virtualStart.value, virtualEnd.value)
    : visibleEntries.value,
);
const topSpacerHeight = computed(() => (useVirtual.value ? virtualStart.value * ROW_HEIGHT : 0));
const bottomSpacerHeight = computed(() =>
  useVirtual.value ? (visibleEntries.value.length - virtualEnd.value) * ROW_HEIGHT : 0,
);

let tableScrollRafId: number | null = null;
let tableResizeObs: ResizeObserver | null = null;

function syncTableViewport() {
  if (tableWrapRef.value) {
    viewportHeight.value = tableWrapRef.value.clientHeight || 640;
  }
}

watch(
  tableWrapRef,
  (el) => {
    tableResizeObs?.disconnect();
    tableResizeObs = null;
    if (!el) return;
    syncTableViewport();
    if (typeof ResizeObserver !== 'undefined') {
      tableResizeObs = new ResizeObserver(syncTableViewport);
      tableResizeObs.observe(el);
    }
  },
  { flush: 'post' },
);

function onTableScroll() {
  if (ctxMenu.value && Date.now() - ctxMenuOpenedAt > 180) {
    ctxMenu.value = null;
  }
  if (tableScrollRafId !== null) return;
  tableScrollRafId = window.requestAnimationFrame(() => {
    tableScrollRafId = null;
    if (tableWrapRef.value) {
      scrollTop.value = tableWrapRef.value.scrollTop;
      viewportHeight.value = tableWrapRef.value.clientHeight || 640;
    }
  });
}

const linkedRelSet = computed<Set<string>>(() => {
  const s = new Set<string>();
  const entries = result.value?.entries ?? [];
  for (const e of entries) {
    if (e.pairedRelPath) {
      s.add(e.relPath);
      s.add(e.pairedRelPath);
    }
  }
  return s;
});

watch(
  () => visibleEntries.value.length,
  (len) => {
    const maxScroll = Math.max(0, len * ROW_HEIGHT - viewportHeight.value);
    if (scrollTop.value > maxScroll) {
      scrollTop.value = 0;
      if (tableWrapRef.value) tableWrapRef.value.scrollTop = 0;
    }
  },
);

const hoveredPairRel = computed<string | null>(() => {
  if (!hoveredRel.value) return null;
  const e = entryByRel.value.get(hoveredRel.value);
  return e?.pairedRelPath ?? null;
});

function isLinkedHighlight(entry: ExtFolderEntryNode): boolean {
  if (!hoveredRel.value) return false;
  return (
    entry.relPath === hoveredPairRel.value ||
    (entry.pairedRelPath !== undefined && entry.pairedRelPath === hoveredRel.value)
  );
}

async function jumpToRel(targetRel: string) {
  // Expand all ancestor directories of targetRel so it becomes visible
  const nextCollapsed = new Set(collapsedDirs.value);
  let p = targetRel.includes('/') ? targetRel.slice(0, targetRel.lastIndexOf('/')) : '';
  let changed = false;
  while (p) {
    if (nextCollapsed.delete(p)) changed = true;
    const idx = p.lastIndexOf('/');
    p = idx >= 0 ? p.slice(0, idx) : '';
  }
  if (changed) collapsedDirs.value = nextCollapsed;

  if (!visibleEntries.value.some((e) => e.relPath === targetRel)) {
    filterMode.value = 'all';
    searchQuery.value = '';
    debouncedSearchQuery.value = '';
  }
  selectedRels.value = new Set([targetRel]);
  activeRel.value = targetRel;

  await nextTick();
  const idx = visibleEntries.value.findIndex((e) => e.relPath === targetRel);
  if (idx >= 0 && tableWrapRef.value) {
    if (useVirtual.value) {
      const targetTop = Math.max(0, idx * ROW_HEIGHT - tableWrapRef.value.clientHeight / 2);
      tableWrapRef.value.scrollTop = targetTop;
      scrollTop.value = targetTop;
    } else {
      const rows = tableWrapRef.value.querySelectorAll('tbody tr.fc-row');
      rows[idx]?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    }
  }
}

function selectRow(entry: ExtFolderEntryNode, ev: MouseEvent) {
  ctxMenu.value = null;
  if (alignPickLeftRel.value) {
    if (!isPureDir(entry) && entry.right && !entry.left) {
      const leftRel = alignPickLeftRel.value;
      const rightRel = entry.relPath;
      manualAlignments.value = [
        ...manualAlignments.value.filter((p) => p.leftRel !== leftRel && p.rightRel !== rightRel),
        { leftRel, rightRel },
      ];
      alignPickLeftRel.value = null;
      emit('notify', tr('已添加手动对齐配对：', 'Added manual alignment pair: ') + `${leftRel} ↔ ${rightRel}`, 'success');
      void runCompare();
    } else {
      emit('notify', tr('请点击一个仅存在于右侧的文件以完成对齐', 'Click a right-only file to complete manual alignment'), 'info');
    }
    return;
  }
  const next = new Set(selectedRels.value);

  if (ev.shiftKey && activeRel.value) {
    const list = visibleEntries.value;
    const anchorIdx = list.findIndex((e) => e.relPath === activeRel.value);
    const targetIdx = list.findIndex((e) => e.relPath === entry.relPath);
    if (anchorIdx >= 0 && targetIdx >= 0) {
      const [start, end] = anchorIdx <= targetIdx ? [anchorIdx, targetIdx] : [targetIdx, anchorIdx];
      if (!(ev.ctrlKey || ev.metaKey)) next.clear();
      for (let i = start; i <= end; i++) {
        next.add(list[i].relPath);
      }
      selectedRels.value = next;
      return;
    }
  }

  activeRel.value = entry.relPath;
  if (ev.ctrlKey || ev.metaKey) {
    if (next.has(entry.relPath)) next.delete(entry.relPath);
    else next.add(entry.relPath);
  } else {
    next.clear();
    next.add(entry.relPath);
  }
  selectedRels.value = next;
  if (quickPreviewEnabled.value && !isPureDir(entry)) {
    void loadQuickPreview(entry);
  }
}

async function loadQuickPreview(entry: ExtFolderEntryNode) {
  const seq = ++previewSeq;
  if (isPureDir(entry)) {
    quickPreview.value = null;
    return;
  }
  let leftMeta: SideFileMeta | null | undefined = entry.left;
  let rightMeta: SideFileMeta | null | undefined = entry.right;
  let displayRelPath = entry.relPath;
  if (entry.status === 'renamed' && entry.pairedRelPath) {
    const partner = entryByRel.value.get(entry.pairedRelPath);
    if (partner) {
      if (!leftMeta && partner.left) {
        leftMeta = partner.left;
        displayRelPath = `${partner.relPath} ↔ ${entry.relPath}`;
      } else if (!rightMeta && partner.right) {
        rightMeta = partner.right;
        displayRelPath = `${entry.relPath} ↔ ${partner.relPath}`;
      }
    }
  }
  if (entry.isArchive) {
    quickPreview.value = {
      relPath: displayRelPath,
      loading: false,
      error: null,
      kind: 'archive',
      changedCount: 0,
      leftOnlyCount: 0,
      rightOnlyCount: 0,
      rows: [],
      summary: tr('压缩包文件 — 点击「展开完整对比」可当文件夹展开逐项对比', 'Archive file — click "Open Full Diff" to compare inside as folders'),
    };
    return;
  }
  if (!leftMeta || !rightMeta) {
    const onlySide = leftMeta ? tr('仅存在于左侧目录', 'Exists only in Left folder') : tr('仅存在于右侧目录', 'Exists only in Right folder');
    const meta = leftMeta || rightMeta;
    quickPreview.value = {
      relPath: displayRelPath,
      loading: false,
      error: null,
      kind: 'orphan',
      changedCount: 0,
      leftOnlyCount: 0,
      rightOnlyCount: 0,
      rows: [],
      summary: `${onlySide} · ${meta ? formatBytes(meta.size) : ''}`,
    };
    return;
  }
  if (entry.status === 'same') {
    quickPreview.value = {
      relPath: displayRelPath,
      loading: false,
      error: null,
      kind: 'same',
      changedCount: 0,
      leftOnlyCount: 0,
      rightOnlyCount: 0,
      rows: [],
      summary: t('msg.folder.previewIdentical', { size: formatBytes(leftMeta.size) }),
    };
    return;
  }
  const isDoc =
    isDocumentPath(entry.relPath) ||
    isDocumentPath(leftMeta.fullPath) ||
    isDocumentPath(rightMeta.fullPath);
  const MAX_PREVIEW_BYTES = isDoc ? 16 * 1024 * 1024 : 512 * 1024;
  if (leftMeta.size > MAX_PREVIEW_BYTES || rightMeta.size > MAX_PREVIEW_BYTES) {
    quickPreview.value = {
      relPath: displayRelPath,
      loading: false,
      error: null,
      kind: 'binary',
      changedCount: 0,
      leftOnlyCount: 0,
      rightOnlyCount: 0,
      rows: [],
      leftPath: leftMeta.fullPath,
      rightPath: rightMeta.fullPath,
      summary: t('msg.folder.previewLargeFile', {
        leftSize: formatBytes(leftMeta.size),
        rightSize: formatBytes(rightMeta.size),
      }),
    };
    return;
  }

  quickPreview.value = {
    relPath: displayRelPath,
    loading: true,
    error: null,
    kind: 'text',
    changedCount: 0,
    leftOnlyCount: 0,
    rightOnlyCount: 0,
    rows: [],
    leftPath: leftMeta.fullPath,
    rightPath: rightMeta.fullPath,
    summary: tr('正在加载差异预览...', 'Loading quick diff preview...'),
  };

  try {
    const readOpts = archivePassword.value ? { archivePassword: archivePassword.value } : undefined;
    const [docL, docR] = await Promise.all([
      readTextFile(leftMeta.fullPath, readOpts),
      readTextFile(rightMeta.fullPath, readOpts),
    ]);
    if (seq !== previewSeq) return;
    if (docL.isBinary || docR.isBinary) {
      quickPreview.value = {
        relPath: displayRelPath,
        loading: false,
        error: null,
        kind: 'binary',
        changedCount: 0,
        leftOnlyCount: 0,
        rightOnlyCount: 0,
        rows: [],
        leftPath: leftMeta.fullPath,
        rightPath: rightMeta.fullPath,
        summary: t('msg.folder.previewBinaryDiff', {
          leftSize: formatBytes(leftMeta.size),
          rightSize: formatBytes(rightMeta.size),
        }),
      };
      return;
    }
    const diffRes = await diffTexts(docL.content, docR.content, {
      ignoreCase: false,
      whitespace: 'exact',
      ignoreBlankLines: false,
      ignoreLineEndings: false,
      ignoreComments: false,
      unimportantRegexes: [],
      algorithm: 'myers',
      computeInline: false,
    });
    if (seq !== previewSeq) return;
    // Keep changed rows + 2 lines of surrounding context (capped at 120 preview rows)
    const allRows = diffRes.rows;
    const keepIdx = new Set<number>();
    for (let i = 0; i < allRows.length; i++) {
      if (allRows[i].kind !== 'equal') {
        for (let k = Math.max(0, i - 2); k <= Math.min(allRows.length - 1, i + 2); k++) {
          keepIdx.add(k);
        }
      }
    }
    const previewRows: AlignedDiffRow[] = [];
    for (let i = 0; i < allRows.length && previewRows.length < 120; i++) {
      if (keepIdx.has(i)) previewRows.push(allRows[i]);
    }
    const st = diffRes.stats;
    const sourceFormat = docL.sourceFormat || docR.sourceFormat || '';
    quickPreview.value = {
      relPath: displayRelPath,
      loading: false,
      error: null,
      kind: 'text',
      changedCount: st.changedLines,
      leftOnlyCount: st.leftOnlyLines,
      rightOnlyCount: st.rightOnlyLines,
      rows: previewRows,
      sourceFormat,
      leftPath: leftMeta.fullPath,
      rightPath: rightMeta.fullPath,
      summary: t('msg.folder.previewTextSummary', {
        hunks: st.totalHunks,
        changed: st.changedLines,
        leftOnly: st.leftOnlyLines,
        rightOnly: st.rightOnlyLines,
      }),
    };
  } catch (err) {
    if (seq !== previewSeq) return;
    if (isDoc) {
      quickPreview.value = {
        relPath: displayRelPath,
        loading: false,
        error: String(err),
        kind: 'docError',
        changedCount: 0,
        leftOnlyCount: 0,
        rightOnlyCount: 0,
        rows: [],
        leftPath: leftMeta.fullPath,
        rightPath: rightMeta.fullPath,
        summary: `${t('fcDocExtractFailed')} (${String(err)})`,
      };
      return;
    }
    quickPreview.value = {
      relPath: displayRelPath,
      loading: false,
      error: String(err),
      kind: 'text',
      changedCount: 0,
      leftOnlyCount: 0,
      rightOnlyCount: 0,
      rows: [],
      leftPath: leftMeta.fullPath,
      rightPath: rightMeta.fullPath,
      summary: String(err),
    };
  }
}

function openQuickPreviewHex() {
  const qp = quickPreview.value;
  if (!qp?.leftPath && !qp?.rightPath) return;
  const title = activeEntry.value?.name || basename(qp.leftPath || qp.rightPath || qp.relPath);
  emit('open-tab', 'hexCompare', qp.leftPath || '', qp.rightPath || '', title);
}

function toggleQuickPreview() {
  quickPreviewEnabled.value = !quickPreviewEnabled.value;
  if (quickPreviewEnabled.value) {
    const target =
      (activeEntry.value && !isPureDir(activeEntry.value) ? activeEntry.value : null) ??
      diffFileEntries.value[0] ??
      null;
    if (target) {
      activeRel.value = target.relPath;
      selectedRels.value = new Set([target.relPath]);
      void loadQuickPreview(target);
    }
  } else {
    quickPreview.value = null;
  }
}

async function jumpDiffFile(step: 1 | -1) {
  const list = diffFileEntries.value;
  if (list.length === 0) {
    emit('notify', tr('当前目录没有差异文件', 'No differing files in current comparison'), 'info');
    return;
  }
  const curIdx = activeRel.value ? list.findIndex((e) => e.relPath === activeRel.value) : -1;
  const nextIdx = curIdx < 0
    ? (step > 0 ? 0 : list.length - 1)
    : (curIdx + step + list.length) % list.length;
  const target = list[nextIdx];
  await jumpToRel(target.relPath);
  if (quickPreviewEnabled.value) {
    void loadQuickPreview(target);
  }
}

async function openActiveOrFirstDiff() {
  const candidate =
    (activeEntry.value && !isPureDir(activeEntry.value) ? activeEntry.value : null) ??
    diffFileEntries.value.find((e) => isEntryContentDiff(e)) ??
    diffFileEntries.value[0] ??
    null;
  if (!candidate) return;
  await openEntryDiff(candidate);
}

async function focusRowByRel(relPath: string, rowIdx?: number) {
  if (tableWrapRef.value && useVirtual.value && typeof rowIdx === 'number' && rowIdx >= 0) {
    const y = rowIdx * ROW_HEIGHT;
    const top = tableWrapRef.value.scrollTop;
    const viewH = tableWrapRef.value.clientHeight;
    if (y < top) {
      tableWrapRef.value.scrollTop = y;
      scrollTop.value = y;
    } else if (y + ROW_HEIGHT > top + viewH) {
      const nextTop = Math.max(0, y + ROW_HEIGHT - viewH);
      tableWrapRef.value.scrollTop = nextTop;
      scrollTop.value = nextTop;
    }
  }
  await nextTick();
  const wrap = tableWrapRef.value;
  if (!wrap) return;
  const rows = wrap.querySelectorAll<HTMLTableRowElement>('tbody tr.fc-row[data-rel]');
  for (let i = 0; i < rows.length; i++) {
    if (rows[i].dataset.rel === relPath) {
      rows[i].focus({ preventScroll: useVirtual.value });
      rows[i].scrollIntoView({ block: 'nearest' });
      break;
    }
  }
}

function selectAndFocusEntry(target: ExtFolderEntryNode, targetIdx: number) {
  activeRel.value = target.relPath;
  selectedRels.value = new Set([target.relPath]);
  void focusRowByRel(target.relPath, targetIdx);
  if (quickPreviewEnabled.value) {
    if (!isPureDir(target)) void loadQuickPreview(target);
    else quickPreview.value = null;
  }
}

function onRowKeyDown(entry: ExtFolderEntryNode, ev: KeyboardEvent) {
  if (ev.key === 'Enter') {
    ev.preventDefault();
    void openEntryDiff(entry);
    return;
  }
  if (ev.key === ' ') {
    ev.preventDefault();
    const next = new Set(selectedRels.value);
    if (next.has(entry.relPath)) next.delete(entry.relPath);
    else next.add(entry.relPath);
    selectedRels.value = next;
    activeRel.value = entry.relPath;
    return;
  }
  if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
    ev.preventDefault();
    const list = visibleEntries.value;
    const idx = list.findIndex((e) => e.relPath === entry.relPath);
    if (idx < 0) return;
    const nextIdx = ev.key === 'ArrowDown' ? Math.min(list.length - 1, idx + 1) : Math.max(0, idx - 1);
    const target = list[nextIdx];
    if (target) {
      selectAndFocusEntry(target, nextIdx);
    }
    return;
  }
  if (ev.key === 'ArrowRight' && !flattenView.value) {
    if (isPureDir(entry)) {
      ev.preventDefault();
      if (collapsedDirs.value.has(entry.relPath)) {
        toggleDir(entry.relPath);
      } else {
        const list = visibleEntries.value;
        const idx = list.findIndex((e) => e.relPath === entry.relPath);
        const child = idx >= 0 ? list[idx + 1] : undefined;
        if (child && (child.parentRel === entry.relPath || child.relPath.startsWith(`${entry.relPath}/`))) {
          selectAndFocusEntry(child, idx + 1);
        }
      }
    }
    return;
  }
  if (ev.key === 'ArrowLeft' && !flattenView.value) {
    if (isPureDir(entry) && !collapsedDirs.value.has(entry.relPath)) {
      ev.preventDefault();
      toggleDir(entry.relPath);
      return;
    }
    if (entry.parentRel) {
      const list = visibleEntries.value;
      const parentIdx = list.findIndex((e) => e.relPath === entry.parentRel);
      if (parentIdx >= 0) {
        ev.preventDefault();
        selectAndFocusEntry(list[parentIdx], parentIdx);
      }
    }
  }
}

function batchSelect(mode: 'diffs' | 'leftOrphan' | 'rightOrphan' | 'newer' | 'renamed' | 'invert' | 'clear') {
  if (!result.value) return;
  if (mode === 'clear') {
    selectedRels.value = new Set();
    return;
  }
  // Select across ALL matched files (including those currently inside collapsed folders!)
  const candidates = matchedFileEntries.value;
  const next = new Set<string>();
  if (mode === 'invert') {
    for (const e of candidates) {
      if (!selectedRels.value.has(e.relPath)) {
        next.add(e.relPath);
      }
    }
  } else {
    for (const e of candidates) {
      if (
        (mode === 'diffs' && e.status !== 'same') ||
        (mode === 'leftOrphan' && e.status === 'leftOrphan') ||
        (mode === 'rightOrphan' && e.status === 'rightOrphan') ||
        (mode === 'newer' && (e.status === 'leftNewer' || e.status === 'rightNewer')) ||
        (mode === 'renamed' && e.status === 'renamed')
      ) {
        next.add(e.relPath);
      }
    }
  }
  selectedRels.value = next;
  emit('status', t('msg.folder.selectedCount', { count: next.size }));
}

const selectedEntries = computed<ExtFolderEntryNode[]>(() => {
  if (!result.value) return [];
  return result.value.entries.filter((e) => selectedRels.value.has(e.relPath));
});

function archiveTagLabel(name: string): string {
  const lower = name.toLowerCase();
  if (lower.endsWith('.tar.gz')) return 'TAR.GZ';
  const ext = lower.split('.').pop() || 'ARCHIVE';
  return ext.toUpperCase();
}

const twoSelectedCompareTargets = computed<{
  leftPath: string;
  rightPath: string;
  leftName: string;
  rightName: string;
  isDirPair: boolean;
} | null>(() => {
  if (selectedEntries.value.length !== 2) return null;
  const [a, b] = selectedEntries.value;
  if (!a || !b) return null;
  const aIsDir = isPureDir(a) || Boolean(a.isArchive);
  const bIsDir = isPureDir(b) || Boolean(b.isArchive);
  // A folder can only be compared with a folder (or archive); a file only with a file
  if (aIsDir !== bIsDir) return null;
  const aLeft = a.left?.fullPath ?? '';
  const aRight = a.right?.fullPath ?? '';
  const bLeft = b.left?.fullPath ?? '';
  const bRight = b.right?.fullPath ?? '';

  let leftEntry = a;
  let rightEntry = b;
  let leftPath = '';
  let rightPath = '';
  if (aLeft && bLeft) {
    // Prefer comparing two items from the SAME tree (left side) instead of mixing trees
    leftPath = aLeft;
    rightPath = bLeft;
  } else if (aRight && bRight) {
    leftPath = aRight;
    rightPath = bRight;
  } else if (aLeft && bRight) {
    leftPath = aLeft;
    rightPath = bRight;
  } else if (aRight && bLeft) {
    leftEntry = b;
    rightEntry = a;
    leftPath = bLeft;
    rightPath = aRight;
  }
  if (!leftPath || !rightPath || leftPath === rightPath) return null;
  // Folders nested inside an archive (x.zip!/sub) cannot be opened as a standalone folder compare
  if (aIsDir && (leftPath.includes('!/') || rightPath.includes('!/'))) return null;
  const isDirPair = aIsDir;
  return {
    leftPath,
    rightPath,
    leftName: leftEntry.name,
    rightName: rightEntry.name,
    isDirPair,
  };
});

async function compareTwoSelectedEntries() {
  const pair = twoSelectedCompareTargets.value;
  if (!pair) return;
  const title = `${pair.leftName} ⇄ ${pair.rightName}`;
  if (pair.isDirPair) {
    emit('open-tab', 'folderCompare', pair.leftPath, pair.rightPath, title);
    return;
  }
  const kind = await detectSessionKind(pair.leftPath, pair.rightPath);
  const finalKind: SessionKind = kind === 'folderCompare' ? 'textCompare' : kind;
  emit('open-tab', finalKind, pair.leftPath, pair.rightPath, title);
}

async function openEntryDiff(entry: ExtFolderEntryNode) {
  if (isPureDir(entry)) {
    toggleDir(entry.relPath);
    return;
  }
  let lPath = entry.left?.fullPath ?? '';
  let rPath = entry.right?.fullPath ?? '';
  let title = entry.name;

  // For a renamed/moved linked row, compare directly against its partner on the opposite side!
  if (entry.status === 'renamed' && entry.pairedRelPath) {
    const partner = entryByRel.value.get(entry.pairedRelPath);
    if (partner) {
      if (!lPath && partner.left) {
        lPath = partner.left.fullPath;
        title = `${partner.name} ↔ ${entry.name}`;
      } else if (!rPath && partner.right) {
        rPath = partner.right.fullPath;
        title = `${entry.name} ↔ ${partner.name}`;
      }
    }
  }

  if (entry.isArchive && lPath && rPath) {
    emit('open-tab', 'folderCompare', lPath, rPath, `${entry.name} (${archiveTagLabel(entry.name)})`);
    return;
  }
  const kind = await detectSessionKind(lPath || rPath, rPath || lPath);
  const finalKind: SessionKind = kind === 'folderCompare' ? 'textCompare' : kind;
  emit('open-tab', finalKind, lPath, rPath, title);
}

function joinChild(root: string, rel: string): string {
  const sep = root.includes('\\') ? '\\' : '/';
  const cleanRoot = root.replace(/[\\/]+$/, '');
  const cleanRel = rel.replace(/\//g, sep);
  return `${cleanRoot}${sep}${cleanRel}`;
}

async function copySelected(direction: 'lr' | 'rl') {
  if (!result.value || selectedEntries.value.length === 0) return;
  if (direction === 'lr' && result.value.rightIsArchive) {
    emit('notify', tr('右侧是只读压缩包，无法写入文件', 'Right side is a read-only archive'), 'error');
    return;
  }
  if (direction === 'rl' && result.value.leftIsArchive) {
    emit('notify', tr('左侧是只读压缩包，无法写入文件', 'Left side is a read-only archive'), 'error');
    return;
  }

  const res = result.value;
  const topLevel = dedupeTopLevelEntries(selectedEntries.value);
  const tasks: FileOpQueueTask[] = [];
  for (const e of topLevel) {
    if (direction === 'lr' && e.left) {
      if (e.left.isArchiveEntry && e.left.isDir) {
        emit('notify', t('msg.folder.extractArchiveDirUnsupported', { name: e.name }), 'info');
        continue;
      }
      const src = e.left.fullPath;
      const dst = e.right?.fullPath || joinChild(res.rightRoot, e.relPath);
      tasks.push({
        label: e.relPath,
        run: async () => {
          await copyPath(src, dst);
        },
      });
    } else if (direction === 'rl' && e.right) {
      if (e.right.isArchiveEntry && e.right.isDir) {
        emit('notify', t('msg.folder.extractArchiveDirUnsupported', { name: e.name }), 'info');
        continue;
      }
      const src = e.right.fullPath;
      const dst = e.left?.fullPath || joinChild(res.leftRoot, e.relPath);
      tasks.push({
        label: e.relPath,
        run: async () => {
          await copyPath(src, dst);
        },
      });
    }
  }
  if (tasks.length === 0) return;
  const title = direction === 'lr' ? tr('复制文件 (左 → 右)', 'Copy Files (L → R)') : tr('复制文件 (右 → 左)', 'Copy Files (R → L)');
  const { succeeded, cancelled } = await runQueuedFileOps(title, tasks);
  if (succeeded > 0) {
    emit(
      'notify',
      cancelled
        ? tr('操作已取消，已完成复制项数：', 'Queue cancelled; copied items: ') + String(succeeded)
        : t('msg.folder.copiedItems', { count: succeeded }),
      cancelled ? 'info' : 'success',
    );
    await runCompare();
  }
}

async function moveSelected(direction: 'lr' | 'rl') {
  if (!result.value || selectedEntries.value.length === 0) return;
  if (result.value.leftIsArchive || result.value.rightIsArchive) {
    emit('notify', tr('压缩包不支持直接移动文件，请使用复制或写入压缩包', 'Move is not supported across archives; use Copy or Write to Archive instead'), 'error');
    return;
  }

  const res = result.value;
  const topLevel = dedupeTopLevelEntries(selectedEntries.value);
  const tasks: FileOpQueueTask[] = [];
  for (const e of topLevel) {
    if (direction === 'lr' && e.left && !e.left.isArchiveEntry) {
      const src = e.left.fullPath;
      const dst = e.right?.fullPath || joinChild(res.rightRoot, e.relPath);
      tasks.push({
        label: e.relPath,
        run: async () => {
          await movePath(src, dst);
        },
      });
    } else if (direction === 'rl' && e.right && !e.right.isArchiveEntry) {
      const src = e.right.fullPath;
      const dst = e.left?.fullPath || joinChild(res.leftRoot, e.relPath);
      tasks.push({
        label: e.relPath,
        run: async () => {
          await movePath(src, dst);
        },
      });
    }
  }
  if (tasks.length === 0) return;
  const ok = await appConfirm(
    (direction === 'lr'
      ? tr('确定将选中项从左侧移动到右侧？（源侧将被移除）', 'Move selected items from Left to Right? (Source items will be removed)')
      : tr('确定将选中项从右侧移动到左侧？（源侧将被移除）', 'Move selected items from Right to Left? (Source items will be removed)'))
      + `\n${tasks.slice(0, 5).map((item) => item.label).join('\n')}`,
    {
      title: tr('移动到对侧', 'Move to Other Side'),
      danger: true,
    },
  );
  if (!ok) return;

  const title = direction === 'lr' ? tr('移动文件 (左 → 右)', 'Move Files (L → R)') : tr('移动文件 (右 → 左)', 'Move Files (R → L)');
  const { succeeded, cancelled } = await runQueuedFileOps(title, tasks);
  if (succeeded > 0) {
    emit(
      'notify',
      (cancelled ? tr('移动已取消，已完成项数：', 'Move cancelled; moved items: ') : tr('已移动项数：', 'Moved items: ')) + String(succeeded),
      cancelled ? 'info' : 'success',
    );
    await runCompare();
  }
}

async function deleteSelected(side: 'left' | 'right') {
  if (!result.value || selectedEntries.value.length === 0) return;
  if ((side === 'left' && result.value.leftIsArchive) || (side === 'right' && result.value.rightIsArchive)) {
    emit('notify', tr('无法删除只读压缩包内的条目', 'Cannot delete entries inside a read-only archive'), 'error');
    return;
  }

  const topLevel = dedupeTopLevelEntries(selectedEntries.value);
  const targets = topLevel
    .map((e) => ({ rel: e.relPath, meta: side === 'left' ? e.left : e.right }))
    .filter((item): item is { rel: string; meta: SideFileMeta } => Boolean(item.meta && !item.meta.isArchiveEntry));

  if (targets.length === 0) {
    emit('notify', tr('选中项在该侧没有可删除的本地文件', 'No deletable local items on that side'), 'info');
    return;
  }

  const permanent = effectivePermanentDelete.value;
  if (effectiveConfirmDelete.value) {
    const sideName = side === 'left' ? tr('左侧', 'left') : tr('右侧', 'right');
    const preview = targets.slice(0, 5).map((item) => item.meta.fullPath).join('\n');
    const promptMsg = permanent
      ? t('msg.folder.deletePermanentConfirm', { side: sideName, count: targets.length, preview })
      : t('msg.folder.deleteTrashConfirm', { side: sideName, count: targets.length, preview });
    if (!(await appConfirm(promptMsg, {
      title: permanent ? tr('永久删除确认', 'Confirm Permanent Delete') : tr('移至回收站确认', 'Move to Recycle Bin'),
      danger: permanent,
    }))) return;
  }

  const tasks: FileOpQueueTask[] = targets.map((item) => ({
    label: item.rel,
    run: async () => {
      await deletePath(item.meta.fullPath, permanent);
    },
  }));
  const title = side === 'left' ? tr('删除左侧文件', 'Delete Left Files') : tr('删除右侧文件', 'Delete Right Files');
  const { succeeded } = await runQueuedFileOps(title, tasks);
  if (succeeded > 0) {
    emit(
      'notify',
      permanent
        ? t('msg.folder.deletedPermanent', { count: succeeded })
        : t('msg.folder.movedToTrash', { count: succeeded }),
      'success',
    );
    await runCompare();
  }
}

async function touchSelected(direction: 'lr' | 'rl') {
  if (!result.value) return;
  if ((direction === 'lr' && result.value.rightIsArchive) || (direction === 'rl' && result.value.leftIsArchive)) {
    emit('notify', tr('无法修改只读压缩包内条目的时间戳', 'Cannot modify timestamps inside an archive'), 'error');
    return;
  }
  let count = 0;
  for (const e of selectedEntries.value) {
    if (!e.left || !e.right || e.isDir) continue;
    const target = direction === 'lr' ? e.right : e.left;
    const source = direction === 'lr' ? e.left : e.right;
    if (target.isArchiveEntry) continue;
    try {
      await touchPath(target.fullPath, source.modifiedMs);
      count++;
    } catch (err) {
      emit('notify', String(err), 'error');
    }
  }
  if (count > 0) {
    emit('notify', t('msg.folder.syncedTimestamps', { count }), 'success');
    await runCompare();
  }
}

async function revealEntrySide(meta: SideFileMeta) {
  const target = meta.isArchiveEntry ? meta.fullPath.split('!/')[0] : meta.fullPath;
  try {
    const mode = await revealInExplorer(target);
    if (mode === 'copied') {
      emit('notify', t('msg.folder.copiedPathReveal', { path: target }), 'info');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function copyFullPathToClipboard(path: string, sideLabel: string) {
  try {
    await writeClipboardText(path);
    emit('notify', t('msg.folder.copiedSidePath', { side: sideLabel, path }), 'success');
  } catch (err) {
    emit('notify', t('msg.folder.copyPathFailed', { error: String(err) }), 'error');
  }
}

function parseRemoteUri(raw: string): { profileId: string; subPath: string } | null {
  const trimmed = raw.trim();
  if (!trimmed.startsWith('remote://')) return null;
  const rest = trimmed.slice('remote://'.length);
  const slashIdx = rest.indexOf('/');
  if (slashIdx < 0) {
    return rest.trim() ? { profileId: rest.trim(), subPath: '' } : null;
  }
  const profileId = rest.slice(0, slashIdx).trim();
  const subPath = rest.slice(slashIdx + 1).replace(/^\/+|\/+$/g, '');
  if (!profileId) return null;
  return { profileId, subPath };
}

async function renameSideEntry(entry: ExtFolderEntryNode, side: 'left' | 'right') {
  const meta = side === 'left' ? entry.left : entry.right;
  if (!meta) return;
  const sideRoot = side === 'left' ? result.value?.leftRoot : result.value?.rightRoot;
  const isArchiveEntry = Boolean(meta.isArchiveEntry);
  if (isArchiveEntry && !isWritableArchiveRoot(sideRoot)) {
    emit(
      'notify',
      tr(
        '该压缩包格式不支持原地重命名，仅支持 ZIP / JAR / WAR / TAR / TAR.GZ / 7Z 格式',
        'In-place rename is only supported for writable ZIP, JAR, WAR, TAR, TAR.GZ, and 7Z archives',
      ),
      'error',
    );
    return;
  }
  const sideLabel = side === 'left' ? t('leftSide') : t('rightSide');
  const nextRaw = await appPrompt(
    t('msg.folder.renamePrompt', { side: sideLabel, name: entry.name }),
    entry.name,
    { title: tr('重命名', 'Rename') },
  );
  if (nextRaw === null) return;
  const newName = nextRaw.trim();
  if (!newName || newName === entry.name) return;
  if (newName === '.' || newName === '..' || /[\\/\0]/.test(newName)) {
    emit('notify', tr('新名称不能包含路径分隔符或非法字符', 'Invalid name: path separators are not allowed'), 'error');
    return;
  }
  try {
    if (isArchiveEntry && sideRoot) {
      const parsed = splitArchiveVirtualPath(meta.fullPath, sideRoot, entry.relPath);
      const oldInner = parsed?.entryRel ?? entry.relPath;
      const parentPrefix = oldInner.includes('/') ? oldInner.slice(0, oldInner.lastIndexOf('/')) : '';
      const newInner = parentPrefix ? `${parentPrefix}/${newName}` : newName;
      await invokeArchiveBatchOps(sideRoot, [{ kind: 'rename', oldRel: oldInner, newRel: newInner }]);
      emit('notify', t('msg.folder.renamedTo', { name: newName }), 'success');
      await runCompare();
      return;
    }
    const remoteParsed = parseRemoteUri(meta.fullPath);
    if (remoteParsed && remoteParsed.subPath) {
      const parentPrefix = remoteParsed.subPath.includes('/')
        ? remoteParsed.subPath.slice(0, remoteParsed.subPath.lastIndexOf('/'))
        : '';
      const newSubPath = parentPrefix ? `${parentPrefix}/${newName}` : newName;
      await renameRemoteEntry(remoteParsed.profileId, remoteParsed.subPath, newSubPath);
      emit('notify', t('msg.folder.renamedTo', { name: newName }), 'success');
      await runCompare();
      return;
    }
    const renamed = await renamePath(meta.fullPath, newName);
    emit('notify', t('msg.folder.renamedTo', { name: basename(renamed) }), 'success');
    await runCompare();
  } catch (err) {
    emit('notify', t('msg.folder.renameFailed', { error: String(err) }), 'error');
  }
}

const linkedHtmlBusy = ref(false);
async function exportLinkedHtmlBundle() {
  if (!result.value || linkedHtmlBusy.value) return;
  linkedHtmlBusy.value = true;
  try {
    const rep = await exportLinkedFolderHtmlReport(
      result.value as unknown as FolderCompareResult,
      localeTag(),
    );
    if (rep) {
      emit(
        'notify',
        tr('已导出关联 HTML 报告包：', 'Exported linked HTML report bundle: ')
          + `${rep.indexHtmlPath} (${rep.generatedFileReports}/${rep.totalEntries})`,
        'success',
      );
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    linkedHtmlBusy.value = false;
  }
}

async function exportHtmlReport() {
  if (!result.value) return;
  try {
    const title = `${basename(result.value.leftRoot)} vs ${basename(result.value.rightRoot)}`;
    const html = await exportFolderDiffHtml(title, result.value as unknown as FolderCompareResult);
    const saved = await saveExportReport(`folder-diff-${Date.now()}.html`, html, 'HTML Report', ['html']);
    if (saved) emit('notify', t('msg.folder.exportedHtml', { path: saved }), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function exportCsvReport() {
  if (!result.value) return;
  try {
    const rawCsv = await exportFolderDiffCsv(result.value as unknown as FolderCompareResult);
    const withBom = rawCsv.startsWith('\uFEFF') ? rawCsv : `\uFEFF${rawCsv}`;
    const saved = await saveExportReport(`folder-diff-${Date.now()}.csv`, withBom, 'CSV Report', ['csv']);
    if (saved) emit('notify', t('msg.folder.exportedCsv', { path: saved }), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function openContextMenu(entry: ExtFolderEntryNode, ev: MouseEvent) {
  ev.preventDefault();
  presetsOpen.value = false;
  mtpOpen.value = false;
  structureMenuOpen.value = false;
  if (!selectedRels.value.has(entry.relPath)) {
    selectedRels.value = new Set([entry.relPath]);
    activeRel.value = entry.relPath;
  }
  const menuW = 240;
  const estH = Math.min(560, window.innerHeight - 16);
  const x = Math.max(8, Math.min(ev.clientX, window.innerWidth - menuW - 8));
  const y = Math.max(8, Math.min(ev.clientY, window.innerHeight - estH - 8));
  ctxMenuOpenedAt = Date.now();
  ctxMenu.value = { x, y, entry };
  void nextTick(() => {
    const el = document.querySelector<HTMLElement>('.fc-ctx-menu');
    if (!el || !ctxMenu.value) return;
    const rect = el.getBoundingClientRect();
    const clampedX = Math.max(8, Math.min(ctxMenu.value.x, window.innerWidth - rect.width - 8));
    const clampedY = Math.max(8, Math.min(ctxMenu.value.y, window.innerHeight - rect.height - 8));
    if (clampedX !== ctxMenu.value.x || clampedY !== ctxMenu.value.y) {
      ctxMenu.value = { ...ctxMenu.value, x: clampedX, y: clampedY };
    }
  });
}

function statusLabel(st: ExtFolderDiffStatus): string {
  switch (st) {
    case 'same': return t('identical');
    case 'diff': return t('different');
    case 'leftNewer': return t('leftNewer');
    case 'rightNewer': return t('rightNewer');
    case 'leftOrphan': return t('leftOrphan');
    case 'rightOrphan': return t('rightOrphan');
    case 'renamed': return tr('重命名', 'Renamed');
    default: return 'ERR';
  }
}

const OPEN_MODAL_SELECTOR =
  '[role="dialog"], .modal-card, .app-dialog-card, .cmd-palette, .cd-buy-card, .cd-fb-card, .cd-rem-card';

function onGlobalKeyDown(ev: KeyboardEvent) {
  if (!rootRef.value || rootRef.value.offsetParent === null) return;
  if (document.querySelector(OPEN_MODAL_SELECTOR)) return;
  if (ev.key === 'Escape') {
    ctxMenu.value = null;
    presetsOpen.value = false;
    rulesPanelOpen.value = false;
    mtpOpen.value = false;
    structureMenuOpen.value = false;
    alignPickLeftRel.value = null;
    if (nestedArchiveModal.value) nestedArchiveModal.value = null;
  } else if (ev.key === 'F7' && result.value) {
    ev.preventDefault();
    void jumpDiffFile(ev.shiftKey ? -1 : 1);
  } else if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === 'f' && result.value) {
    ev.preventDefault();
    searchInputEl.value?.focus();
    searchInputEl.value?.select();
  }
}

onMounted(() => {
  window.addEventListener('keydown', onGlobalKeyDown);
  void hydrateStoreMetadata();
  if (leftInput.value && rightInput.value) {
    void runCompare();
  }
});

onBeforeUnmount(() => {
  if (activeScanJobId.value) {
    void cancelScanJob(activeScanJobId.value);
    activeScanJobId.value = null;
  }
  cancelOpQueue();
  compareAbortCtrl?.abort();
  compareAbortCtrl = null;
  window.removeEventListener('keydown', onGlobalKeyDown);
  stopQuickPreviewResize?.();
  if (searchDebounceTimer !== null) {
    window.clearTimeout(searchDebounceTimer);
    searchDebounceTimer = null;
  }
  if (batchPreviewTimer !== null) {
    window.clearTimeout(batchPreviewTimer);
    batchPreviewTimer = null;
  }
  if (tableScrollRafId !== null) {
    window.cancelAnimationFrame(tableScrollRafId);
    tableScrollRafId = null;
  }
  tableResizeObs?.disconnect();
  tableResizeObs = null;
});
</script>

<template>
  <div ref="rootRef" class="session-view" @click="ctxMenu = null; presetsOpen = false; rulesPanelOpen = false; mtpOpen = false; structureMenuOpen = false">
    <!-- Action Toolbar -->
    <div class="session-toolbar">
      <button class="btn primary" :disabled="loading || !leftInput || !rightInput" @click="runCompare()">
        <Icon name="refresh" :size="14" />
        {{ loading && compareProgress ? `${Math.round((compareProgress.done / Math.max(1, compareProgress.total)) * 100)}%` : t('compare') }}
      </button>
      <button v-if="loading" class="btn sm danger" :title="tr('中止正在进行的文件夹扫描', 'Cancel folder scan')" @click="cancelCompare">
        <Icon name="close" :size="12" /> {{ tr('取消扫描', 'Cancel Scan') }}
      </button>
      <button class="btn" @click="swapSides" :title="t('swap')" :aria-label="t('swap')">
        <Icon name="swap" :size="14" />
      </button>
      <div class="toolbar-sep" />

      <!-- Filter Pills -->
      <button class="btn sm" :class="{ active: filterMode === 'all' }" @click="filterMode = 'all'">{{ t('filterAll') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'diffs' }" @click="filterMode = 'diffs'">{{ t('filterDiffs') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'same' }" @click="filterMode = 'same'">{{ t('filterSame') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'newer' }" @click="filterMode = 'newer'">{{ t('filterNewer') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'leftOrphan' }" @click="filterMode = 'leftOrphan'">{{ t('filterLeftOrphan') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'rightOrphan' }" @click="filterMode = 'rightOrphan'">{{ t('filterRightOrphan') }}</button>
      <button
        v-if="detectRenames || (result?.stats.renamedFiles ?? 0) > 0"
        class="btn sm"
        :class="{ active: filterMode === 'renamed' }"
        @click="filterMode = 'renamed'"
      >
        {{ tr('重命名', 'Renamed') }}
        <span v-if="result?.stats.renamedFiles" class="fc-pill-count">{{ result.stats.renamedFiles }}</span>
      </button>

      <div class="toolbar-sep" />

      <!-- Criteria & Mask + Saved Filter Presets -->
      <select v-model="criteria" class="select" @change="onCriteriaChange">
        <option value="binary">{{ tr('文件内容对比 (推荐)', 'File Content (Recommended)') }}</option>
        <option value="rulesBased">{{ t('criteriaRules') }}</option>
        <option value="timestampSize">{{ t('criteriaTimeSize') }}</option>
        <option value="crc32">{{ t('criteriaCrc') }}</option>
        <option value="sha256">{{ t('criteriaSha256') }}</option>
      </select>

      <div class="fc-mask-group" @click.stop>
        <input
          v-model="maskInput"
          class="input mono"
          style="width: 150px"
          placeholder="*.ts;*.rs;-node_modules"
          :title="tr('文件过滤掩码，用分号分隔，-开头表示排除（回车应用）', 'File filter masks separated by ; — prefix with - to exclude (Enter to apply)')"
          @keydown.enter="runCompare()"
        />
        <button
          class="btn sm"
          :class="{ active: presetsOpen || hasAttrFilter }"
          :title="tr('筛选预设：加载或保存常用包含/排除掩码', 'Filter presets: load or save include/exclude masks')"
          @click="presetsOpen = !presetsOpen; rulesPanelOpen = false; mtpOpen = false; structureMenuOpen = false"
        >
          <Icon name="pin" :size="12" />
          {{ tr('预设', 'Presets') }}<span v-if="hasAttrFilter"> •</span>
        </button>

        <!-- Saved Filter Presets Popover -->
        <div v-if="presetsOpen" class="fc-presets-popover" @click.stop>
          <div class="fc-preset-section-title">{{ t('fcAttrFilterTitle') }}</div>
          <div class="fc-attr-filter-grid">
            <input
              v-model="minSizeKb"
              type="number"
              min="0"
              class="input mono"
              :placeholder="t('fcMinSizeKb')"
              @change="runCompare()"
            />
            <input
              v-model="maxSizeKb"
              type="number"
              min="0"
              class="input mono"
              :placeholder="t('fcMaxSizeKb')"
              @change="runCompare()"
            />
            <select v-model="dateFilterPreset" class="select" @change="runCompare()">
              <option value="any">{{ t('fcDateAny') }}</option>
              <option value="24h">{{ t('fcDate24h') }}</option>
              <option value="7d">{{ t('fcDate7d') }}</option>
              <option value="30d">{{ t('fcDate30d') }}</option>
            </select>
            <button
              v-if="hasAttrFilter"
              class="btn xs ghost"
              @click="minSizeKb = ''; maxSizeKb = ''; dateFilterPreset = 'any'; runCompare()"
            >
              {{ t('fcResetAttrFilter') }}
            </button>
          </div>
          <div class="fc-preset-section-title">{{ tr('保存当前掩码为预设', 'Save Current Masks as Preset') }}</div>
          <div class="fc-preset-save-row">
            <input
              v-model="newPresetName"
              class="input"
              :placeholder="tr('输入预设名称...', 'Preset name...')"
              @keydown.enter="saveCurrentPreset"
            />
            <button class="btn sm primary" :disabled="savingPreset" @click="saveCurrentPreset">
              {{ tr('保存', 'Save') }}
            </button>
          </div>
          <label class="fc-preset-check">
            <input
              type="checkbox"
              :checked="useDefaultExcludes"
              @change="toggleOptionAndCompare('useDefaultExcludes')"
            />
            {{ tr('自动排除 .git / .DS_Store / Thumbs.db', 'Auto-exclude .git / .DS_Store / Thumbs.db') }}
          </label>
          <label class="fc-preset-check">
            <input
              type="checkbox"
              :checked="ignoreEmptyDirs"
              @change="toggleOptionAndCompare('ignoreEmptyDirs')"
            />
            {{ tr('忽略空文件夹', 'Ignore empty folders') }}
          </label>
          <label class="fc-preset-check">
            <input
              type="checkbox"
              data-testid="chk-folder-compare-permissions"
              :checked="comparePermissions"
              @change="toggleOptionAndCompare('comparePermissions')"
            />
            {{ t('folder.adv.comparePermissions') }}
          </label>
          <label class="fc-preset-check">
            <input
              type="checkbox"
              data-testid="chk-folder-compare-symlinks"
              :checked="compareSymlinks"
              @change="toggleOptionAndCompare('compareSymlinks')"
            />
            {{ t('folder.adv.compareSymlinks') }}
          </label>

          <div v-if="savedPresets.length > 0" class="fc-preset-section-title">
            {{ tr('已保存预设', 'Saved Presets') }}
          </div>
          <div v-for="p in savedPresets" :key="p.name" class="fc-preset-row">
            <button
              class="fc-preset-apply"
              :title="[...p.includeMasks, ...p.excludeMasks.map((x) => `-${x}`)].join('; ')"
              @click="applyPreset(p)"
            >
              <span class="fc-preset-name">{{ p.name }}</span>
              <span class="fc-preset-summary">{{ formatMasksToInput(p.includeMasks, p.excludeMasks) || '*' }}</span>
            </button>
            <button
              class="fc-preset-del"
              :title="tr('删除预设', 'Delete preset')" :aria-label="tr('删除预设', 'Delete preset')"
              @click="removePreset(p.name)"
            >
              <Icon name="close" :size="11" />
            </button>
          </div>

          <div class="fc-preset-section-title">{{ tr('内置快捷预设', 'Quick Built-in Presets') }}</div>
          <div v-for="b in BUILTIN_PRESETS" :key="b.id" class="fc-preset-row">
            <button class="fc-preset-apply" @click="applyPreset(b)">
              <span class="fc-preset-name">{{ t(b.labelKey) }}</span>
              <span class="fc-preset-summary">{{ formatMasksToInput(b.includeMasks, b.excludeMasks) }}</span>
            </button>
          </div>
          <div class="fc-preset-row">
            <button class="fc-preset-apply" @click="maskInput = ''; presetsOpen = false; runCompare()">
              <span class="fc-preset-name">{{ tr('清除掩码（全部文件）', 'Clear Masks (All Files)') }}</span>
            </button>
          </div>
        </div>
      </div>

      <!-- Compare Rules & Alignment Popover -->
      <FolderRulesPopover
        :open="rulesPanelOpen"
        :active-rule-badge-count="activeRuleBadgeCount"
        v-model:normalize-unicode-filenames="normalizeUnicodeFilenames"
        v-model:ignore-folder-structure="ignoreFolderStructure"
        v-model:compare-extended-attrs="compareExtendedAttrs"
        v-model:compare-win-attributes="compareWinAttributes"
        v-model:respect-gitignore="respectGitignore"
        v-model:ignore-dst-one-hour="ignoreDstOneHour"
        v-model:timezone-offset-hours="timezoneOffsetHours"
        v-model:archive-compare-mode="archiveCompareMode"
        v-model:content-include-keyword="contentIncludeKeyword"
        v-model:content-exclude-keyword="contentExcludeKeyword"
        v-model:content-keyword-case-sensitive="contentKeywordCaseSensitive"
        :alignment-overrides="alignmentOverrides"
        :manual-alignments="manualAlignments"
        :ignored-rel-paths="ignoredRelPaths"
        :can-compare="Boolean(leftInput && rightInput)"
        @toggle="rulesPanelOpen = !rulesPanelOpen; presetsOpen = false; mtpOpen = false; structureMenuOpen = false"
        @rule-changed="onRulesOptionChanged"
        @add-alignment-override="addAlignmentOverride"
        @toggle-alignment-override="toggleAlignmentOverride"
        @remove-alignment-override="removeAlignmentOverride"
        @remove-manual-alignment="removeManualAlignment"
        @clear-manual-alignments="clearManualAlignments"
        @clear-ignored-paths="clearIgnoredRelPaths"
        @apply-and-compare="rulesPanelOpen = false; runCompare()"
        @notify="(msg, level) => emit('notify', msg, level)"
      />

      <!-- Live Quick Search -->
      <div class="fc-search-box">
        <Icon name="search" :size="12" class="fc-search-icon" />
        <input
          ref="searchInputEl"
          v-model="searchQuery"
          class="input fc-search-input"
          :placeholder="tr('快速搜索文件名/路径... (Ctrl+F)', 'Quick filter files... (Ctrl+F)')"
          :aria-label="tr('按文件名或路径过滤', 'Filter by filename or path')"
          :title="tr('实时按文件名或相对路径过滤列表', 'Filter entries live by filename or relative path')"
          @keydown.esc.stop="searchQuery = ''; ($event.target as HTMLInputElement).blur()"
        />
        <button
          v-if="searchQuery"
          class="fc-search-clear"
          :title="tr('清除搜索', 'Clear search')"
          :aria-label="tr('清除搜索', 'Clear search')"
          @click="searchQuery = ''"
        >
          <Icon name="close" :size="11" />
        </button>
      </div>

      <div class="toolbar-sep" />

      <button
        class="btn sm"
        :class="{ active: detectRenames }"
        :title="tr('通过文件大小和 SHA-256 哈希检测跨目录移动或重命名的文件', 'Detect moved/renamed files by matching orphan file size + SHA-256 hash')"
        @click="toggleOptionAndCompare('detectRenames')"
      >
        <Icon name="swap" :size="12" />
        {{ tr('重命名检测', 'Detect Renames') }}
      </button>
      <button
        class="btn sm"
        :class="{ active: flattenView }"
        :title="tr('隐藏文件夹层级，平铺显示全部文件以便跨目录对比与排序', 'Flatten nested folders to compare and sort all files directly')"
        @click="toggleFlatten"
      >
        <Icon name="sliders" :size="12" />
        {{ tr('平铺文件', 'Flatten') }}
      </button>
      <button
        class="btn sm"
        :disabled="selectedEntries.length === 0 || Boolean(result?.rightIsArchive)"
        @click="copySelected('lr')"
      >
        {{ t('copyLeftToRight') }}
      </button>
      <button
        class="btn sm"
        :disabled="selectedEntries.length === 0 || Boolean(result?.leftIsArchive)"
        @click="copySelected('rl')"
      >
        {{ t('copyRightToLeft') }}
      </button>
      <div class="fc-tools-group" @click.stop>
        <button
          type="button"
          class="btn sm"
          data-testid="btn-fc-structure-menu"
          :class="{ active: structureMenuOpen }"
          :disabled="!leftInput || !rightInput || copyStructureBusy"
          :aria-expanded="structureMenuOpen"
          aria-haspopup="menu"
          :title="tr('仅复制空目录骨架，不复制任何文件', 'Copy folder directory skeleton only without copying files')"
          @click="toggleStructureMenu"
        >
          <Icon name="folder" :size="12" />
          {{ tr('复制目录骨架', 'Copy Structure') }}
        </button>
        <div
          v-if="structureMenuOpen"
          class="fc-tools-popover"
          data-testid="fc-structure-popover"
          role="menu"
          @click.stop
        >
          <button
            type="button"
            role="menuitem"
            class="fc-ctx-item"
            data-testid="btn-fc-copy-structure-lr"
            :disabled="copyStructureBusy || Boolean(result?.rightIsArchive)"
            @click="copyStructureOnly('lr')"
          >
            <Icon name="arrowRight" :size="13" />
            {{ tr('仅复制目录骨架（左 → 右）', 'Copy Folder Structure (L → R)') }}
          </button>
          <button
            type="button"
            role="menuitem"
            class="fc-ctx-item"
            data-testid="btn-fc-copy-structure-rl"
            :disabled="copyStructureBusy || Boolean(result?.leftIsArchive)"
            @click="copyStructureOnly('rl')"
          >
            <Icon name="arrowLeft" :size="13" />
            {{ tr('仅复制目录骨架（右 → 左）', 'Copy Folder Structure (R → L)') }}
          </button>
        </div>
      </div>
      <template v-if="rightIsWritableArchive">
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-archive-write-lr"
          :title="t('folder.adv.archiveWriteTip')"
          :disabled="archiveWriteBusy || selectedWritableToRight.length === 0"
          @click="writeSelectedToArchive('right')"
        >
          <Icon name="archive" :size="12" />
          {{ t('folder.adv.archiveWrite') }} ({{ t('rightSide') }})
        </button>
        <button
          type="button"
          class="btn sm danger"
          data-testid="btn-archive-delete-right"
          :disabled="archiveWriteBusy || selectedArchiveDeletableRight.length === 0"
          @click="deleteSelectedFromArchive('right')"
        >
          <Icon name="trash" :size="12" />
          {{ t('folder.adv.archiveDelete') }} ({{ t('rightSide') }})
        </button>
      </template>
      <template v-if="leftIsWritableArchive">
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-archive-write-rl"
          :title="t('folder.adv.archiveWriteTip')"
          :disabled="archiveWriteBusy || selectedWritableToLeft.length === 0"
          @click="writeSelectedToArchive('left')"
        >
          <Icon name="archive" :size="12" />
          {{ t('folder.adv.archiveWrite') }} ({{ t('leftSide') }})
        </button>
        <button
          type="button"
          class="btn sm danger"
          data-testid="btn-archive-delete-left"
          :disabled="archiveWriteBusy || selectedArchiveDeletableLeft.length === 0"
          @click="deleteSelectedFromArchive('left')"
        >
          <Icon name="trash" :size="12" />
          {{ t('folder.adv.archiveDelete') }} ({{ t('leftSide') }})
        </button>
      </template>
      <div class="fc-mtp-group" @click.stop>
        <button
          type="button"
          class="btn sm"
          data-testid="btn-mtp-devices"
          :class="{ active: mtpOpen }"
          :title="t('folder.adv.mtpDevices')"
          :aria-expanded="mtpOpen"
          @click="toggleMtpPopover"
        >
          <Icon name="folder" :size="12" />
          {{ t('folder.adv.mtpDevices') }}
        </button>
        <div v-if="mtpOpen" class="fc-mtp-popover" data-testid="mtp-devices-popover" @click.stop>
          <div class="fc-mtp-head">
            <span class="fc-mtp-title">{{ t('folder.adv.mtpDevices') }}</span>
            <button
              type="button"
              class="btn sm ghost"
              data-testid="btn-mtp-refresh"
              :disabled="mtpLoading"
              @click="refreshPortableDevices"
            >
              <Icon name="refresh" :size="12" />
              {{ t('folder.adv.mtpRefresh') }}
            </button>
          </div>
          <div v-if="mtpDevices.length === 0 && !mtpLoading" class="fc-mtp-empty">
            <div>{{ t('folder.adv.mtpEmpty') }}</div>
            <button type="button" class="btn sm" @click="refreshPortableDevices">
              <Icon name="refresh" :size="12" />
              {{ t('folder.adv.mtpRefresh') }}
            </button>
          </div>
          <div v-else class="fc-mtp-list">
            <div v-for="dev in mtpDevices" :key="dev.id" class="fc-mtp-item">
              <div class="fc-mtp-item-head">
                <strong class="fc-mtp-name">{{ dev.name }}</strong>
                <span class="stat-pill blue">{{ String(dev.protocol || 'usb').toUpperCase() }}</span>
              </div>
              <div class="fc-mtp-meta mono">{{ dev.mountPath }}</div>
              <div v-if="dev.totalBytes != null" class="fc-mtp-space">
                {{ dev.freeBytes != null ? formatBytes(dev.freeBytes) : '—' }} / {{ formatBytes(dev.totalBytes) }}
              </div>
              <div class="fc-mtp-actions">
                <button
                  type="button"
                  class="btn sm primary"
                  :data-testid="`btn-mtp-pick-left-${dev.id}`"
                  @click="pickPortableDevice(dev, 'left')"
                >
                  {{ t('leftSide') }}
                </button>
                <button
                  type="button"
                  class="btn sm"
                  :data-testid="`btn-mtp-pick-right-${dev.id}`"
                  @click="pickPortableDevice(dev, 'right')"
                >
                  {{ t('rightSide') }}
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
      <button class="btn sm" :disabled="flattenView" @click="expandAll">{{ t('expandAll') }}</button>
      <button
        class="btn sm"
        :disabled="flattenView || !result"
        :title="tr('折叠相同目录，仅展开包含差异文件的文件夹层级', 'Collapse identical folders and expand only branches with diffs')"
        @click="expandDiffsOnly"
      >
        {{ tr('展开差异目录', 'Expand Diffs') }}
      </button>
      <button class="btn sm" :disabled="flattenView" @click="collapseAll">{{ t('collapseAll') }}</button>

      <div style="flex: 1" />

      <button
        type="button"
        class="btn sm"
        data-testid="btn-fc-insights"
        :disabled="!leftInput || !rightInput"
        :title="tr('检测重复文件内容、扩展名空间分布与最大目录/文件排行', 'Analyze duplicate files, extension size breakdown, and largest folders/files')"
        @click="insightsModalOpen = true"
      >
        <Icon name="duplicate" :size="12" />
        {{ tr('空间与重复分析', 'Insights') }}
      </button>

      <button
        type="button"
        class="btn sm"
        data-testid="btn-fc-image-gallery"
        :disabled="!leftInput || !rightInput"
        :title="tr('批量扫描两侧目录中的图片，生成视觉回归缩略图画廊与 HTML 报告', 'Scan both folders for images in a batch visual regression thumbnail gallery')"
        @click="imageGalleryModalOpen = true"
      >
        <Icon name="pictureCompare" :size="12" />
        {{ tr('视觉回归画廊', 'Image Gallery') }}
      </button>

      <button
        type="button"
        class="btn sm"
        data-testid="btn-fc-checksum-manifest"
        :title="tr('生成或核验目录校验清单 (SHA-256 / MD5 / CRC32)', 'Generate or verify folder checksum manifests (SHA-256 / MD5 / CRC32)')"
        @click="checksumModalOpen = true"
      >
        <Icon name="check" :size="12" />
        {{ tr('校验清单', 'Checksums') }}
      </button>

      <button
        type="button"
        class="btn sm"
        data-testid="btn-fc-batch-script"
        :title="tr('打开可视化批处理脚本编辑器与运行器，支持演练模式与一键模板', 'Open visual batch script editor & runner with dry-run mode and templates')"
        @click="batchScriptModalOpen = true"
      >
        <Icon name="play" :size="11" />
        {{ tr('批处理脚本', 'Batch Script') }}
      </button>

      <button
        class="btn sm"
        data-testid="btn-folder-remote-sync"
        :disabled="!leftInput || !rightInput"
        @click="emit('open-tab', 'folderSync', leftInput, rightInput, t('msg.folder.syncTabTitle', { name: basename(leftInput) }))"
      >
        <Icon name="folderSync" :size="13" />
        {{ hasRemoteRoot ? t('folder.adv.remoteSync') : t('openSyncTab') }}
      </button>
      <button
        class="btn sm"
        :disabled="!leftInput || !rightInput"
        :title="tr('以当前左右目录打开三方文件夹合并', 'Open 3-way Folder Merge with current left & right folders')"
        @click="emit('open-tab', 'folderMerge', leftInput, rightInput, t('msg.folder.mergeTabTitle', { name: basename(leftInput) }))"
      >
        <Icon name="textMerge" :size="13" />
        {{ tr('三方合并', '3-Way Merge') }}
      </button>
      <button
        class="btn sm"
        data-testid="btn-folder-remote-snapshot"
        :disabled="(!leftInput && !isRightRemote) || snapshotBusy"
        :title="hasRemoteRoot ? t('folder.adv.remoteSnapshot') : tr('将左侧目录保存为轻量离线快照 (.cdsnap，含 SHA-256)，日后无需保留原文件即可随时对比变更', 'Save Left folder as portable .cdsnap snapshot (with SHA-256) for future baseline comparisons')"
        @click="saveSideSnapshot(isRightRemote && !isLeftRemote ? 'right' : 'left')"
      >
        <Icon name="archive" :size="12" />
        {{ hasRemoteRoot ? t('folder.adv.remoteSnapshot') : tr('保存快照', 'Snapshot') }}
      </button>
      <button
        type="button"
        class="btn sm"
        data-testid="btn-fc-copy-md"
        :disabled="!result || copySummaryBusy"
        :title="tr('复制 Markdown 格式的文件夹对比摘要到剪贴板', 'Copy folder diff summary as Markdown to clipboard')"
        @click="copyMarkdownSummary"
      >
        <Icon name="clipboard" :size="12" />
        {{ tr('复制 Markdown 摘要', 'Copy Markdown Summary') }}
      </button>
      <button
        type="button"
        class="btn sm"
        data-testid="btn-fc-copy-json"
        :disabled="!result || copySummaryBusy"
        :title="tr('复制 JSON 格式的文件夹对比摘要到剪贴板', 'Copy folder diff summary as JSON to clipboard')"
        @click="copyJsonSummary"
      >
        <Icon name="copy" :size="12" />
        {{ tr('复制 JSON 摘要', 'Copy JSON Summary') }}
      </button>
      <button class="btn sm" :disabled="!result" @click="exportPatchReport">
        <Icon name="download" :size="13" />
        {{ t('exportPatch') }}
      </button>
      <button class="btn sm" :disabled="!result" @click="exportHtmlReport">
        <Icon name="download" :size="13" />
        {{ t('exportHtml') }}
      </button>
      <button
        class="btn sm"
        data-testid="btn-fc-export-linked-html"
        :disabled="!result || linkedHtmlBusy"
        :title="tr('导出包含逐文件差异钻取页的完整 HTML 报告包', 'Export linked HTML folder report bundle with per-file diff pages')"
        @click="exportLinkedHtmlBundle"
      >
        <Icon name="download" :size="13" />
        {{ tr('导出关联 HTML 报告包', 'Export Linked HTML Bundle') }}
      </button>
      <button class="btn sm" :disabled="!result" @click="exportCsvReport">
        <Icon name="download" :size="13" />
        {{ t('exportCsv') }}
      </button>
      <button class="btn sm" :disabled="!leftInput || !rightInput" @click="emit('save-session', leftInput, rightInput)">
        <Icon name="save" :size="13" />
        {{ t('saveSession') }}
      </button>
    </div>

    <!-- Dual Folder / Archive Path Inputs -->
    <div class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input
          v-model="leftInput"
          class="input mono"
          :list="leftPathAuto.listId"
          autocomplete="off"
          :placeholder="tr('输入左侧目录、压缩包或快照 (.zip/.tar/.7z/.cdsnap)...', 'Left folder, archive, or snapshot (.zip/.tar/.7z/.cdsnap)...')"
          @keydown.enter="runCompare()"
        />
        <datalist :id="leftPathAuto.listId">
          <option v-for="s in leftPathAuto.suggestions.value" :key="s" :value="s" />
        </datalist>
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
        <button class="btn sm ghost" :title="tr('选择压缩包文件', 'Pick archive file')" :aria-label="tr('选择压缩包文件', 'Pick archive file')" @click="browseArchive('left')">
          <Icon name="archive" :size="13" />
        </button>
      </div>
      <button class="btn ghost sm" @click="swapSides" :title="t('swap')" :aria-label="t('swap')">
        <Icon name="swap" :size="14" />
      </button>
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input
          v-model="rightInput"
          class="input mono"
          :list="rightPathAuto.listId"
          autocomplete="off"
          :placeholder="tr('输入右侧目录、压缩包或快照 (.zip/.tar/.7z/.cdsnap)...', 'Right folder, archive, or snapshot (.zip/.tar/.7z/.cdsnap)...')"
          @keydown.enter="runCompare()"
        />
        <datalist :id="rightPathAuto.listId">
          <option v-for="s in rightPathAuto.suggestions.value" :key="s" :value="s" />
        </datalist>
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
        <button class="btn sm ghost" :title="tr('选择压缩包文件', 'Pick archive file')" :aria-label="tr('选择压缩包文件', 'Pick archive file')" @click="browseArchive('right')">
          <Icon name="archive" :size="13" />
        </button>
      </div>
    </div>

    <!-- Scanning Progress Banner (A6) -->
    <div v-if="loading" class="fc-scan-banner" data-testid="fc-scan-banner" role="status">
      <span class="fc-scan-spinner" aria-hidden="true" />
      <span class="fc-scan-text">
        <template v-if="compareProgress && compareProgress.total > 0">
          {{ tr('正在对比文件：', 'Comparing files: ') }}
          {{ compareProgress.done }} / {{ compareProgress.total }}
          ({{ Math.round((compareProgress.done / Math.max(1, compareProgress.total)) * 100) }}%)
          <span v-if="compareProgress.current" class="mono fc-scan-cur"> · {{ compareProgress.current }}</span>
        </template>
        <template v-else-if="scanScannedCount > 0">
          {{ tr('正在扫描目录条目：', 'Scanning entries: ') }}{{ scanScannedCount }}
        </template>
        <template v-else>
          {{ tr('正在扫描文件夹...', 'Scanning folders...') }}
        </template>
      </span>
      <button
        type="button"
        class="btn sm danger"
        data-testid="btn-cancel-scan"
        @click="cancelCompare"
      >
        <Icon name="close" :size="12" /> {{ tr('取消扫描', 'Cancel Scan') }}
      </button>
    </div>

    <!-- Background File Operations Queue Bar -->
    <FolderOpsQueueBar
      :queue="opQueue"
      @pause="pauseOpQueue"
      @resume="resumeOpQueue"
      @cancel="cancelOpQueue"
    />

    <!-- Alignment Pick Mode Banner (B1) -->
    <div v-if="alignPickLeftRel" class="fc-align-pick-banner" data-testid="fc-align-pick-banner" role="status">
      <span>
        {{ tr('对齐选择模式：请点击右侧独有文件以配对左侧文件', 'Align Pick Mode — click any right-only file to align with') }}:
        <strong class="mono">{{ alignPickLeftRel }}</strong>
      </span>
      <button type="button" class="btn sm" @click="alignPickLeftRel = null">
        {{ tr('取消', 'Cancel') }}
      </button>
    </div>

    <!-- Stats & Batch Quick-Select Strip (Clickable Filter Pills) -->
    <div v-if="result" class="fc-stats-bar">
      <button
        type="button"
        class="stat-pill fc-stat-btn"
        :class="{ 'is-active': filterMode === 'all' }"
        :title="tr('点击显示全部文件', 'Click to show all files')"
        @click="filterMode = 'all'"
      >
        {{ tr('总文件', 'Files') }}: {{ result.stats.totalItems }}
      </button>
      <button
        type="button"
        class="stat-pill green fc-stat-btn"
        :class="{ 'is-active': filterMode === 'same' }"
        :title="tr('点击仅看相同文件', 'Click to show identical files')"
        @click="filterMode = filterMode === 'same' ? 'all' : 'same'"
      >
        {{ tr('相同', 'Same') }}: {{ result.stats.sameFiles }}
      </button>
      <button
        type="button"
        class="stat-pill red fc-stat-btn"
        :class="{ 'is-active': filterMode === 'contentDiff', 'has-alert': contentDiffCount > 0 }"
        :title="tr('点击仅看内容存在差异的文件', 'Click to filter files with content differences')"
        @click="filterMode = filterMode === 'contentDiff' ? 'all' : 'contentDiff'"
      >
        {{ tr('内容差异', 'Content Diff') }}: {{ contentDiffCount }}
      </button>
      <button
        type="button"
        class="stat-pill amber fc-stat-btn"
        :class="{ 'is-active': filterMode === 'leftNewer' }"
        :title="t('fcFilterLeftNewer')"
        @click="filterMode = filterMode === 'leftNewer' ? 'all' : 'leftNewer'"
      >
        {{ tr('左侧较新', 'Left Newer') }}: {{ result.stats.leftNewerFiles }}
      </button>
      <button
        type="button"
        class="stat-pill blue fc-stat-btn"
        :class="{ 'is-active': filterMode === 'rightNewer' }"
        :title="t('fcFilterRightNewer')"
        @click="filterMode = filterMode === 'rightNewer' ? 'all' : 'rightNewer'"
      >
        {{ tr('右侧较新', 'Right Newer') }}: {{ result.stats.rightNewerFiles }}
      </button>
      <button
        type="button"
        class="stat-pill purple fc-stat-btn"
        :class="{ 'is-active': filterMode === 'leftOrphan' }"
        :title="tr('点击仅看左侧独有文件', 'Click to filter left-only files')"
        @click="filterMode = filterMode === 'leftOrphan' ? 'all' : 'leftOrphan'"
      >
        {{ tr('仅左侧', 'Left Only') }}: {{ result.stats.leftOrphanFiles }}
      </button>
      <button
        type="button"
        class="stat-pill blue fc-stat-btn"
        :class="{ 'is-active': filterMode === 'rightOrphan' }"
        :title="tr('点击仅看右侧独有文件', 'Click to filter right-only files')"
        @click="filterMode = filterMode === 'rightOrphan' ? 'all' : 'rightOrphan'"
      >
        {{ tr('仅右侧', 'Right Only') }}: {{ result.stats.rightOrphanFiles }}
      </button>
      <button
        v-if="result.stats.renamedFiles"
        type="button"
        class="stat-pill fc-stat-renamed fc-stat-btn"
        :class="{ 'is-active': filterMode === 'renamed' }"
        @click="filterMode = filterMode === 'renamed' ? 'all' : 'renamed'"
      >
        {{ tr('重命名/移动', 'Renamed') }}: {{ result.stats.renamedFiles }}
      </button>

      <div class="toolbar-sep" />

      <div class="fc-quick-select">
        <span class="fc-qs-label">{{ tr('快选:', 'Select:') }}</span>
        <button class="btn sm ghost" @click="batchSelect('diffs')">{{ tr('选差异', 'Diffs') }}</button>
        <button class="btn sm ghost" @click="batchSelect('leftOrphan')">{{ tr('选仅左', 'Left Only') }}</button>
        <button class="btn sm ghost" @click="batchSelect('rightOrphan')">{{ tr('选仅右', 'Right Only') }}</button>
        <button class="btn sm ghost" @click="batchSelect('newer')">{{ tr('选较新', 'Newer') }}</button>
        <button v-if="result.stats.renamedFiles" class="btn sm ghost" @click="batchSelect('renamed')">
          {{ tr('选重命名', 'Renamed') }}
        </button>
        <button class="btn sm ghost" @click="batchSelect('invert')">{{ tr('反选', 'Invert') }}</button>
        <button
          v-if="selectedRels.size > 0"
          class="btn sm ghost"
          @click="batchSelect('clear')"
        >
          {{ t('msg.folder.clearSelectionCount', { count: selectedRels.size }) }}
        </button>
      </div>

      <span style="margin-left: auto; color: var(--text-muted)">
        <template v-if="searchQuery || flattenView || filterMode !== 'all'">
          {{ t('msg.folder.shownCount', { count: visibleEntries.length }) }} ·
        </template>
        {{ tr('左', 'L') }} {{ formatBytes(result.stats.totalLeftBytes) }} / {{ tr('右', 'R') }} {{ formatBytes(result.stats.totalRightBytes) }} · {{ result.stats.elapsedMs }} ms
      </span>
    </div>

    <!-- Prominent Content-Diff Alert / Quick Navigation Banner -->
    <div v-if="result" class="fc-diff-banner" :class="contentDiffCount > 0 ? 'has-content-diff' : totalDiffCount > 0 ? 'has-other-diff' : 'all-same'">
      <div class="fc-diff-banner-left">
        <span class="fc-diff-dot" />
        <template v-if="contentDiffCount > 0">
          <strong>{{ t('msg.folder.bannerContentDiffs', { count: contentDiffCount }) }}</strong>
          <span v-if="result.stats.leftOrphanFiles + result.stats.rightOrphanFiles > 0" class="fc-diff-sub">
            {{ t('msg.folder.bannerOrphansSuffix', { count: result.stats.leftOrphanFiles + result.stats.rightOrphanFiles }) }}
          </span>
          <span class="fc-diff-hint">
            {{ tr('· 单击行快速预览，双击或点击「对比」展开完整视图', '· Click row for quick preview, double-click or click Compare for full view') }}
          </span>
        </template>
        <template v-else-if="totalDiffCount > 0">
          <strong>{{ t('msg.folder.bannerFolderDiffs', { count: totalDiffCount }) }}</strong>
        </template>
        <template v-else>
          <strong>{{ t('msg.folder.bannerIdentical', { total: result.stats.totalItems }) }}</strong>
        </template>
      </div>
      <div class="fc-diff-banner-actions">
        <span
          v-if="result?.truncated"
          class="stat-pill amber"
          :title="tr('目录条目超过 50,000 项或嵌套深度超过 32 层，已截断部分结果', 'Directory exceeded 50,000 entries or depth 32; results are truncated')"
        >
          ⚠ {{ tr('目录结果已截断', 'Listing Truncated') }}
        </span>
        <span v-if="pinnedCompareSource" class="fc-pin-banner-chip">
          {{ t('msg.folder.pinnedBadge', { name: pinnedCompareSource.name }) }}
          <button type="button" class="fc-pin-clear" @click="pinnedCompareSource = null">×</button>
        </span>
        <span v-if="manualAlignments.length > 0" class="fc-pin-banner-chip" data-testid="fc-manual-align-pill">
          {{ tr('手动对齐', 'Aligned') }}: {{ manualAlignments.length }}
          <button
            type="button"
            class="fc-pin-clear"
            :title="tr('清除全部手动对齐', 'Clear manual alignments')"
            @click="clearManualAlignments"
          >×</button>
        </span>
        <span v-if="ignoredRelPaths.length > 0" class="fc-pin-banner-chip" data-testid="fc-ignored-paths-pill">
          {{ tr('已忽略', 'Ignored') }}: {{ ignoredRelPaths.length }}
          <button
            type="button"
            class="fc-pin-clear"
            :title="tr('清除会话忽略', 'Clear session ignored items')"
            @click="clearIgnoredRelPaths"
          >×</button>
        </span>
        <template v-if="totalDiffCount > 0">
          <button
            class="btn sm"
            :class="{ active: filterMode === 'diffs' || filterMode === 'contentDiff' }"
            @click="filterMode = (filterMode === 'diffs' || filterMode === 'contentDiff') ? 'all' : (contentDiffCount > 0 ? 'contentDiff' : 'diffs')"
          >
            {{ (filterMode === 'diffs' || filterMode === 'contentDiff') ? tr('显示全部', 'Show All') : tr('只看差异', 'Diffs Only') }}
          </button>
          <button class="btn sm" :title="tr('跳转到上一处差异 (Shift+F7)', 'Previous differing file (Shift+F7)')" @click="jumpDiffFile(-1)">
            <Icon name="arrowUp" :size="12" /> {{ tr('上一差异', 'Prev') }}
          </button>
          <button class="btn sm" :title="tr('跳转到下一处差异 (F7)', 'Next differing file (F7)')" @click="jumpDiffFile(1)">
            <Icon name="arrowDown" :size="12" /> {{ tr('下一差异', 'Next') }}
          </button>
          <button class="btn sm primary" @click="openActiveOrFirstDiff">
            <Icon name="textCompare" :size="12" /> {{ tr('打开差异对比', 'Compare File') }}
          </button>
        </template>
        <button
          class="btn sm"
          :class="{ active: quickPreviewEnabled }"
          :title="tr('在底部实时预览选中文件的行级差异', 'Toggle bottom quick-diff preview pane')"
          @click="toggleQuickPreview"
        >
          <Icon name="sliders" :size="12" /> {{ tr('底部预览', 'Quick Preview') }}
        </button>
      </div>
    </div>

    <!-- Main Split Tree Table (virtualized for > 250 rows) -->
    <div v-if="result" ref="tableWrapRef" class="fc-table-wrap" @scroll.passive="onTableScroll">
      <table class="fc-table">
        <thead>
          <tr>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'leftName' }"
              style="width: 25%"
              tabindex="0"
              :title="tr('点击按左侧名称排序', 'Sort by left name')"
              @click="toggleSort('leftName')"
              @keydown.enter.space.prevent="toggleSort('leftName')"
            >
              {{ tr('左侧名称 / 路径', 'Left Name / Path') }}<span class="fc-sort-ind">{{ sortIndicator('leftName') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'leftSize' }"
              style="width: 7.5%; text-align: right"
              tabindex="0"
              :title="tr('点击按左侧大小排序', 'Sort by left size')"
              @click="toggleSort('leftSize')"
              @keydown.enter.space.prevent="toggleSort('leftSize')"
            >
              {{ tr('大小', 'Size') }}<span class="fc-sort-ind">{{ sortIndicator('leftSize') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'leftTime' }"
              style="width: 11%"
              tabindex="0"
              :title="tr('点击按左侧修改时间排序', 'Sort by left modified time')"
              @click="toggleSort('leftTime')"
              @keydown.enter.space.prevent="toggleSort('leftTime')"
            >
              {{ tr('修改时间', 'Modified') }}<span class="fc-sort-ind">{{ sortIndicator('leftTime') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'status' }"
              style="width: 14.5%; text-align: center"
              tabindex="0"
              :title="tr('点击按对比状态排序', 'Sort by diff status')"
              @click="toggleSort('status')"
              @keydown.enter.space.prevent="toggleSort('status')"
            >
              {{ tr('状态', 'Status') }}<span class="fc-sort-ind">{{ sortIndicator('status') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'rightName' }"
              style="width: 23.5%"
              tabindex="0"
              :title="tr('点击按右侧名称排序', 'Sort by right name')"
              @click="toggleSort('rightName')"
              @keydown.enter.space.prevent="toggleSort('rightName')"
            >
              {{ tr('右侧名称 / 路径', 'Right Name / Path') }}<span class="fc-sort-ind">{{ sortIndicator('rightName') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'rightSize' }"
              style="width: 7.5%; text-align: right"
              tabindex="0"
              :title="tr('点击按右侧大小排序', 'Sort by right size')"
              @click="toggleSort('rightSize')"
              @keydown.enter.space.prevent="toggleSort('rightSize')"
            >
              {{ tr('大小', 'Size') }}<span class="fc-sort-ind">{{ sortIndicator('rightSize') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'rightTime' }"
              style="width: 11%"
              tabindex="0"
              :title="tr('点击按右侧修改时间排序', 'Sort by right modified time')"
              @click="toggleSort('rightTime')"
              @keydown.enter.space.prevent="toggleSort('rightTime')"
            >
              {{ tr('修改时间', 'Modified') }}<span class="fc-sort-ind">{{ sortIndicator('rightTime') }}</span>
            </th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="topSpacerHeight > 0" class="fc-spacer-row" aria-hidden="true">
            <td colspan="7" :style="{ height: `${topSpacerHeight}px`, padding: 0, border: 'none' }" />
          </tr>
          <tr
            v-for="entry in renderedEntries"
            :key="entry.relPath"
            :data-rel="entry.relPath"
            class="fc-row"
            :class="[
              `st-${entry.status}`,
              {
                selected: selectedRels.has(entry.relPath),
                'linked-pair': isLinkedHighlight(entry),
                'is-content-diff': isEntryContentDiff(entry),
                'is-manually-ignored': Boolean(entry.manuallyIgnored),
              },
            ]"
            tabindex="0"
            @click="selectRow(entry, $event)"
            @dblclick="openEntryDiff(entry)"
            @contextmenu="openContextMenu(entry, $event)"
            @keydown="onRowKeyDown(entry, $event)"
            @mouseenter="hoveredRel = linkedRelSet.has(entry.relPath) ? entry.relPath : hoveredRel"
            @mouseleave="hoveredRel = hoveredRel === entry.relPath ? null : hoveredRel"
          >
            <!-- Left Side -->
            <td
              class="fc-name-cell"
              :class="{ missing: !entry.left }"
              :title="entry.left?.fullPath || (entry.pairedRelPath ? `${tr('重命名自', 'Renamed from')}: ${entry.pairedRelPath}` : entry.relPath)"
            >
              <div
                class="fc-indent"
                :style="{ paddingLeft: flattenView ? '6px' : `${entry.depth * 18 + 6}px` }"
              >
                <template v-if="!flattenView">
                  <button
                    v-if="isPureDir(entry)"
                    class="fc-twisty"
                    :aria-label="collapsedDirs.has(entry.relPath) ? tr('展开目录', 'Expand folder') : tr('折叠目录', 'Collapse folder')"
                    @click.stop="toggleDir(entry.relPath)"
                  >
                    <Icon :name="collapsedDirs.has(entry.relPath) ? 'chevronRight' : 'chevronDown'" :size="12" />
                  </button>
                  <span v-else class="fc-twisty-spacer" />
                </template>
                <Icon
                  v-if="entry.left"
                  :name="entry.left.isDir ? 'folder' : entry.isArchive ? 'archive' : 'file'"
                  :size="14"
                  class="fc-item-icon"
                />
                <span class="fc-label">
                  <template v-if="entry.left">
                    <span v-if="flattenView && entry.parentRel" class="fc-rel-prefix">{{ entry.parentRel }}/</span>{{ entry.name }}
                  </template>
                  <button
                    v-else-if="entry.status === 'renamed' && entry.pairedRelPath"
                    class="fc-pair-link"
                    :title="t('msg.folder.jumpLinkedLeft', { path: entry.pairedRelPath })"
                    @click.stop="jumpToRel(entry.pairedRelPath)"
                  >
                    ↩ {{ entry.pairedRelPath }}
                  </button>
                  <template v-else>—</template>
                </span>
                <span
                  v-if="entry.left?.isExecutable"
                  class="fc-meta-chip exec"
                  data-testid="folder-exec-badge"
                  :title="formatPosixMode(entry.left)"
                >
                  +x
                </span>
                <span
                  v-if="entry.left?.symlinkTarget"
                  class="fc-meta-chip symlink"
                  data-testid="folder-symlink-badge"
                  :title="entry.left.symlinkTarget"
                >
                  → {{ entry.left.symlinkTarget }}
                </span>
              </div>
            </td>
            <td class="fc-num" :class="{ 'fc-size-diff': isSizeDifferent(entry) }">
              {{ entry.left && !entry.left.isDir ? formatBytes(entry.left.size) : '' }}
            </td>
            <td class="fc-time" :class="{ 'fc-time-newer': entry.status === 'leftNewer' }">
              {{ entry.left && !entry.left.isDir ? formatTime(entry.left.modifiedMs) : '' }}
            </td>

            <!-- Center Status + Inline Compare Quick Action -->
            <td class="fc-status-cell">
              <div class="fc-status-wrap">
                <span
                  class="fc-badge"
                  :class="[`st-${entry.status}`, { 'is-content-diff': isEntryContentDiff(entry) }]"
                  :title="entry.detail || formatEntryBadge(entry)"
                >
                  {{ formatEntryBadge(entry) }}
                </span>
                <span
                  v-if="entry.manuallyAligned"
                  class="fc-meta-chip aligned"
                  data-testid="folder-aligned-badge"
                  :title="entry.alignedRightRelPath ? `${entry.relPath} ↔ ${entry.alignedRightRelPath}` : tr('手动对齐', 'Manually Aligned')"
                >
                  {{ tr('已对齐', 'Aligned') }}
                </span>
                <span
                  v-if="entry.duplicateNameGroup"
                  class="fc-meta-chip dupgroup"
                  data-testid="folder-dupgroup-badge"
                  :title="entry.duplicateNameGroup"
                >
                  {{ tr('同名组', 'Dup Group') }}
                </span>
                <span
                  v-if="entry.manuallyIgnored"
                  class="fc-meta-chip ignored"
                  data-testid="folder-ignored-badge"
                >
                  {{ tr('已忽略', 'Ignored') }}
                </span>
                <span
                  v-if="entry.metadataDiffNote"
                  class="fc-meta-diff-badge"
                  data-testid="folder-metadata-diff-badge"
                  :title="entry.metadataDiffNote"
                >
                  {{ entry.metadataDiffNote }}
                </span>
                <span
                  v-if="entry.extendedAttrDiff"
                  class="fc-meta-chip xattr"
                  data-testid="folder-xattr-diff-badge"
                  :title="formatExtendedAttrsTitle(entry)"
                >
                  xattr/ADS
                </span>
                <span
                  v-if="entry.winAttrDiff"
                  class="fc-meta-chip winattr"
                  data-testid="folder-win-attr-diff-badge"
                  :title="formatWinAttrDiffTitle(entry)"
                >
                  {{ tr('属性差异', 'RHSA') }}
                </span>
                <button
                  v-if="isInspectableNestedArchive(entry) && (entry.left?.isArchiveEntry || entry.right?.isArchiveEntry)"
                  type="button"
                  class="fc-inline-compare-btn"
                  data-testid="btn-inline-nested-inspect"
                  :title="tr('展开嵌套压缩包内容', 'Inspect nested archive entries')"
                  @click.stop="openNestedArchiveInspector((entry.left ?? entry.right)!.fullPath, entry.name)"
                >
                  {{ tr('展开', 'Inspect') }}
                </button>
                <button
                  v-if="!isPureDir(entry) && entry.left && entry.right && entry.status !== 'same'"
                  type="button"
                  class="fc-inline-compare-btn"
                  :title="tr('打开文件内容对比', 'Compare file contents')"
                  @click.stop="openEntryDiff(entry)"
                >
                  {{ tr('对比', 'Diff') }}
                </button>
              </div>
            </td>

            <!-- Right Side -->
            <td
              class="fc-name-cell"
              :class="{ missing: !entry.right }"
              :title="entry.right?.fullPath || (entry.pairedRelPath ? `${tr('重命名为', 'Renamed to')}: ${entry.pairedRelPath}` : entry.relPath)"
            >
              <div
                class="fc-indent"
                :style="{ paddingLeft: flattenView ? '6px' : `${entry.depth * 18 + 6}px` }"
              >
                <Icon
                  v-if="entry.right"
                  :name="entry.right.isDir ? 'folder' : entry.isArchive ? 'archive' : 'file'"
                  :size="14"
                  class="fc-item-icon"
                />
                <span class="fc-label">
                  <template v-if="entry.right">
                    <span v-if="flattenView && entry.parentRel" class="fc-rel-prefix">{{ entry.parentRel }}/</span>{{ entry.name }}
                  </template>
                  <button
                    v-else-if="entry.status === 'renamed' && entry.pairedRelPath"
                    class="fc-pair-link"
                    :title="t('msg.folder.jumpLinkedRight', { path: entry.pairedRelPath })"
                    @click.stop="jumpToRel(entry.pairedRelPath)"
                  >
                    ↪ {{ entry.pairedRelPath }}
                  </button>
                  <template v-else>—</template>
                </span>
                <span
                  v-if="entry.right?.isExecutable"
                  class="fc-meta-chip exec"
                  data-testid="folder-exec-badge"
                  :title="formatPosixMode(entry.right)"
                >
                  +x
                </span>
                <span
                  v-if="entry.right?.symlinkTarget"
                  class="fc-meta-chip symlink"
                  data-testid="folder-symlink-badge"
                  :title="entry.right.symlinkTarget"
                >
                  → {{ entry.right.symlinkTarget }}
                </span>
              </div>
            </td>
            <td class="fc-num" :class="{ 'fc-size-diff': isSizeDifferent(entry) }">
              {{ entry.right && !entry.right.isDir ? formatBytes(entry.right.size) : '' }}
            </td>
            <td class="fc-time" :class="{ 'fc-time-newer': entry.status === 'rightNewer' }">
              {{ entry.right && !entry.right.isDir ? formatTime(entry.right.modifiedMs) : '' }}
            </td>
          </tr>
          <tr v-if="bottomSpacerHeight > 0" class="fc-spacer-row" aria-hidden="true">
            <td colspan="7" :style="{ height: `${bottomSpacerHeight}px`, padding: 0, border: 'none' }" />
          </tr>
        </tbody>
      </table>
      <div v-if="visibleEntries.length === 0" class="fc-empty-filter">
        <Icon name="search" :size="26" />
        <div class="fc-empty-filter-title">{{ t('fcNoMatchingItems') }}</div>
        <button
          v-if="filterMode !== 'all' || searchQuery.trim()"
          type="button"
          class="btn sm primary"
          @click="clearActiveFilters"
        >
          {{ t('fcClearFilter') }}
        </button>
      </div>
    </div>

    <!-- Embedded Live Bottom Quick-Diff Preview Drawer (Resizable) -->
    <div
      v-if="result && quickPreviewEnabled && quickPreview"
      class="fc-quick-preview"
      :style="{ height: `${quickPreviewHeight}px` }"
    >
      <div
        class="fc-qp-resizer"
        :title="tr('上下拖拽调整快速预览高度', 'Drag to resize quick preview height')"
        @pointerdown="startQuickPreviewResize"
      />
      <div class="fc-qp-header">
        <div class="fc-qp-title">
          <Icon name="textCompare" :size="13" />
          <span class="mono fc-qp-path">{{ quickPreview.relPath }}</span>
          <span v-if="quickPreview.sourceFormat" class="stat-pill blue">{{ t('fcExtractedBodyBadge') }}</span>
          <span class="fc-qp-summary">{{ quickPreview.summary }}</span>
        </div>
        <div class="fc-qp-actions">
          <button
            v-if="activeEntry && activeEntry.left && !result.rightIsArchive"
            class="btn sm ghost"
            @click="selectedRels = new Set([activeEntry.relPath]); copySelected('lr')"
          >
            {{ t('copyLeftToRight') }}
          </button>
          <button
            v-if="activeEntry && activeEntry.right && !result.leftIsArchive"
            class="btn sm ghost"
            @click="selectedRels = new Set([activeEntry.relPath]); copySelected('rl')"
          >
            {{ t('copyRightToLeft') }}
          </button>
          <button
            v-if="activeEntry && !isPureDir(activeEntry)"
            class="btn sm primary"
            @click="openEntryDiff(activeEntry)"
          >
            {{ tr('在新标签页展开完整对比', 'Open Full Diff Tab') }}
          </button>
          <button class="btn sm ghost icon-only" :title="tr('收起预览', 'Close Preview')" :aria-label="tr('收起预览', 'Close Preview')" @click="toggleQuickPreview">
            <Icon name="close" :size="12" />
          </button>
        </div>
      </div>

      <div v-if="quickPreview.loading" class="fc-qp-empty">
        {{ tr('正在分析文件内容差异...', 'Analyzing file content diff...') }}
      </div>
      <div v-else-if="quickPreview.rows.length === 0" class="fc-qp-empty">
        <span>{{ quickPreview.summary }}</span>
        <button
          v-if="quickPreview.kind === 'docError' && (quickPreview.leftPath || quickPreview.rightPath)"
          type="button"
          class="btn sm"
          @click="openQuickPreviewHex"
        >
          {{ t('docOpenHex') }}
        </button>
      </div>
      <div v-else class="fc-qp-body mono">
        <div
          v-for="row in quickPreview.rows"
          :key="row.rowIndex"
          class="fc-qp-row"
          :class="`qp-${row.kind}`"
        >
          <div class="fc-qp-side">
            <span class="fc-qp-ln">{{ row.leftLineNo ?? '' }}</span>
            <span class="fc-qp-code">{{ row.leftText ?? '' }}</span>
          </div>
          <div class="fc-qp-side">
            <span class="fc-qp-ln">{{ row.rightLineNo ?? '' }}</span>
            <span class="fc-qp-code">{{ row.rightText ?? '' }}</span>
          </div>
        </div>
      </div>
    </div>

    <div v-if="!result" class="empty-state">
      <Icon name="folderCompare" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('folderCompare') }}</div>
      <div>{{ t('pasteOrDrop') }}</div>
    </div>

    <!-- Context Menu -->
    <div
      v-if="ctxMenu"
      class="fc-ctx-menu"
      :style="{ left: `${ctxMenu.x}px`, top: `${ctxMenu.y}px` }"
      @click.stop
    >
      <button
        v-if="twoSelectedCompareTargets"
        class="fc-ctx-item"
        style="font-weight: 600; color: var(--accent)"
        @click="compareTwoSelectedEntries(); ctxMenu = null"
      >
        <Icon name="swap" :size="13" /> {{ t('msg.folder.compareTwoSelected', { left: twoSelectedCompareTargets.leftName, right: twoSelectedCompareTargets.rightName }) }}
      </button>
      <button v-if="!isPureDir(ctxMenu.entry)" class="fc-ctx-item" @click="openEntryDiff(ctxMenu.entry); ctxMenu = null">
        <Icon name="textCompare" :size="13" /> {{ t('openDiffTab') }}
      </button>
      <button
        v-if="pinnedCompareSource && ctxMenu.entry.left && ctxMenu.entry.left.fullPath !== pinnedCompareSource.path"
        class="fc-ctx-item"
        @click="compareWithPinned(ctxMenu.entry, 'left'); ctxMenu = null"
      >
        <Icon name="swap" :size="13" /> {{ t('msg.folder.comparePinnedSide', { name: pinnedCompareSource.name, side: t('leftSide') }) }}
      </button>
      <button
        v-if="pinnedCompareSource && ctxMenu.entry.right && ctxMenu.entry.right.fullPath !== pinnedCompareSource.path"
        class="fc-ctx-item"
        @click="compareWithPinned(ctxMenu.entry, 'right'); ctxMenu = null"
      >
        <Icon name="swap" :size="13" /> {{ t('msg.folder.comparePinnedSide', { name: pinnedCompareSource.name, side: t('rightSide') }) }}
      </button>
      <button
        v-if="ctxMenu.entry.left"
        class="fc-ctx-item"
        @click="pinForManualCompare(ctxMenu.entry, 'left'); ctxMenu = null"
      >
        <Icon name="pin" :size="13" /> {{ tr('设为手动对比起点', 'Pin for Compare To...') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.right"
        class="fc-ctx-item"
        @click="pinForManualCompare(ctxMenu.entry, 'right'); ctxMenu = null"
      >
        <Icon name="pin" :size="13" /> {{ tr('设为手动对比起点', 'Pin for Compare To...') }} ({{ t('rightSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.left && !ctxMenu.entry.right && !isPureDir(ctxMenu.entry)"
        class="fc-ctx-item"
        data-testid="ctx-align-with"
        @click="startAlignWith(ctxMenu.entry); ctxMenu = null"
      >
        <Icon name="swap" :size="13" /> {{ tr('对齐到右侧…', 'Align With...') }}
      </button>
      <button
        class="fc-ctx-item"
        data-testid="ctx-ignore-session"
        @click="ignoreSelectedForSession(); ctxMenu = null"
      >
        <Icon name="close" :size="13" /> {{ tr('本次会话忽略选中项', 'Ignore Selected (Session)') }}
      </button>
      <button
        v-if="isInspectableNestedArchive(ctxMenu.entry) && ctxMenu.entry.left"
        class="fc-ctx-item"
        data-testid="ctx-inspect-nested-left"
        @click="openNestedArchiveInspector(ctxMenu.entry.left.fullPath, ctxMenu.entry.name); ctxMenu = null"
      >
        <Icon name="archive" :size="13" /> {{ tr('展开嵌套压缩包', 'Inspect Nested Archive') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="isInspectableNestedArchive(ctxMenu.entry) && ctxMenu.entry.right"
        class="fc-ctx-item"
        data-testid="ctx-inspect-nested-right"
        @click="openNestedArchiveInspector(ctxMenu.entry.right.fullPath, ctxMenu.entry.name); ctxMenu = null"
      >
        <Icon name="archive" :size="13" /> {{ tr('展开嵌套压缩包', 'Inspect Nested Archive') }} ({{ t('rightSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.status === 'renamed' && ctxMenu.entry.pairedRelPath"
        class="fc-ctx-item"
        @click="jumpToRel(ctxMenu.entry.pairedRelPath); ctxMenu = null"
      >
        <Icon name="swap" :size="13" /> {{ tr('跳转到对应重命名文件', 'Jump to Linked Renamed File') }}
      </button>
      <button
        class="fc-ctx-item"
        :disabled="!ctxMenu.entry.left || Boolean(result?.rightIsArchive)"
        @click="copySelected('lr'); ctxMenu = null"
      >
        <Icon name="arrowRight" :size="13" /> {{ t('copyLeftToRight') }}
      </button>
      <button
        class="fc-ctx-item"
        :disabled="!ctxMenu.entry.right || Boolean(result?.leftIsArchive)"
        @click="copySelected('rl'); ctxMenu = null"
      >
        <Icon name="arrowLeft" :size="13" /> {{ t('copyRightToLeft') }}
      </button>
      <button
        v-if="!result?.leftIsArchive && !result?.rightIsArchive && ctxMenu.entry.left && !ctxMenu.entry.left.isArchiveEntry"
        class="fc-ctx-item"
        data-testid="ctx-move-lr"
        @click="moveSelected('lr'); ctxMenu = null"
      >
        <Icon name="arrowRight" :size="13" /> {{ tr('移动到对侧', 'Move to Other Side') }} (L → R)
      </button>
      <button
        v-if="!result?.leftIsArchive && !result?.rightIsArchive && ctxMenu.entry.right && !ctxMenu.entry.right.isArchiveEntry"
        class="fc-ctx-item"
        data-testid="ctx-move-rl"
        @click="moveSelected('rl'); ctxMenu = null"
      >
        <Icon name="arrowLeft" :size="13" /> {{ tr('移动到对侧', 'Move to Other Side') }} (R → L)
      </button>
      <button
        v-if="rightIsWritableArchive && !isPureDir(ctxMenu.entry) && ctxMenu.entry.left && !ctxMenu.entry.left.isDir"
        class="fc-ctx-item"
        data-testid="ctx-archive-write-lr"
        :title="t('folder.adv.archiveWriteTip')"
        :disabled="archiveWriteBusy"
        @click="writeSelectedToArchive('right', ctxMenu.entry); ctxMenu = null"
      >
        <Icon name="archive" :size="13" /> {{ t('folder.adv.archiveWrite') }} ({{ t('rightSide') }})
      </button>
      <button
        v-if="leftIsWritableArchive && !isPureDir(ctxMenu.entry) && ctxMenu.entry.right && !ctxMenu.entry.right.isDir"
        class="fc-ctx-item"
        data-testid="ctx-archive-write-rl"
        :title="t('folder.adv.archiveWriteTip')"
        :disabled="archiveWriteBusy"
        @click="writeSelectedToArchive('left', ctxMenu.entry); ctxMenu = null"
      >
        <Icon name="archive" :size="13" /> {{ t('folder.adv.archiveWrite') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="leftIsWritableArchive && !isPureDir(ctxMenu.entry) && ctxMenu.entry.left && !ctxMenu.entry.left.isDir"
        class="fc-ctx-item danger"
        data-testid="ctx-archive-delete-left"
        :disabled="archiveWriteBusy"
        @click="deleteSelectedFromArchive('left', ctxMenu.entry); ctxMenu = null"
      >
        <Icon name="trash" :size="13" /> {{ t('folder.adv.archiveDelete') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="rightIsWritableArchive && !isPureDir(ctxMenu.entry) && ctxMenu.entry.right && !ctxMenu.entry.right.isDir"
        class="fc-ctx-item danger"
        data-testid="ctx-archive-delete-right"
        :disabled="archiveWriteBusy"
        @click="deleteSelectedFromArchive('right', ctxMenu.entry); ctxMenu = null"
      >
        <Icon name="trash" :size="13" /> {{ t('folder.adv.archiveDelete') }} ({{ t('rightSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.left && ctxMenu.entry.right && !ctxMenu.entry.right.isArchiveEntry && !ctxMenu.entry.isDir"
        class="fc-ctx-item"
        @click="touchSelected('lr'); ctxMenu = null"
      >
        <Icon name="refresh" :size="13" /> {{ t('touchTimestamp') }} (L → R)
      </button>
      <button
        v-if="ctxMenu.entry.left && ctxMenu.entry.right && !ctxMenu.entry.left.isArchiveEntry && !ctxMenu.entry.isDir"
        class="fc-ctx-item"
        @click="touchSelected('rl'); ctxMenu = null"
      >
        <Icon name="refresh" :size="13" /> {{ t('touchTimestamp') }} (R → L)
      </button>
      <div class="fc-ctx-sep" />
      <button
        v-if="ctxMenu.entry.left"
        class="fc-ctx-item"
        @click="copyFullPathToClipboard(ctxMenu.entry.left.fullPath, t('leftSide')); ctxMenu = null"
      >
        <Icon name="file" :size="13" /> {{ tr('复制完整路径', 'Copy Full Path') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.right"
        class="fc-ctx-item"
        @click="copyFullPathToClipboard(ctxMenu.entry.right.fullPath, t('rightSide')); ctxMenu = null"
      >
        <Icon name="file" :size="13" /> {{ tr('复制完整路径', 'Copy Full Path') }} ({{ t('rightSide') }})
      </button>
      <button
        v-if="!isPureDir(ctxMenu.entry) && ctxMenu.entry.left && ctxMenu.entry.right"
        class="fc-ctx-item"
        @click="openFileInfoDiff(ctxMenu.entry); ctxMenu = null"
      >
        <Icon name="sliders" :size="13" /> {{ t('fileInfoBtn') }}
      </button>
      <button
        v-if="ctxMenu.entry.left"
        class="fc-ctx-item"
        @click="copySelectedToFolder('left'); ctxMenu = null"
      >
        <Icon name="folder" :size="13" /> {{ t('fcCopyToFolder') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.right"
        class="fc-ctx-item"
        @click="copySelectedToFolder('right'); ctxMenu = null"
      >
        <Icon name="folder" :size="13" /> {{ t('fcCopyToFolder') }} ({{ t('rightSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.left && !ctxMenu.entry.left.isArchiveEntry && !result?.leftIsArchive"
        class="fc-ctx-item"
        @click="openBatchRenameModal('left'); ctxMenu = null"
      >
        <Icon name="edit" :size="13" /> {{ t('fcBatchRename') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.right && !ctxMenu.entry.right.isArchiveEntry && !result?.rightIsArchive"
        class="fc-ctx-item"
        @click="openBatchRenameModal('right'); ctxMenu = null"
      >
        <Icon name="edit" :size="13" /> {{ t('fcBatchRename') }} ({{ t('rightSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.left && (!ctxMenu.entry.left.isArchiveEntry || leftIsWritableArchive)"
        class="fc-ctx-item"
        data-testid="ctx-rename-left"
        @click="renameSideEntry(ctxMenu.entry, 'left'); ctxMenu = null"
      >
        <Icon name="edit" :size="13" /> {{ tr('重命名', 'Rename') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.right && (!ctxMenu.entry.right.isArchiveEntry || rightIsWritableArchive)"
        class="fc-ctx-item"
        data-testid="ctx-rename-right"
        @click="renameSideEntry(ctxMenu.entry, 'right'); ctxMenu = null"
      >
        <Icon name="edit" :size="13" /> {{ tr('重命名', 'Rename') }} ({{ t('rightSide') }})
      </button>
      <button
        v-if="!result?.leftIsArchive"
        class="fc-ctx-item"
        @click="createSubfolderOnSide(ctxMenu.entry, 'left'); ctxMenu = null"
      >
        <Icon name="folder" :size="13" /> {{ tr('新建文件夹', 'New Folder') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="!result?.rightIsArchive"
        class="fc-ctx-item"
        @click="createSubfolderOnSide(ctxMenu.entry, 'right'); ctxMenu = null"
      >
        <Icon name="folder" :size="13" /> {{ tr('新建文件夹', 'New Folder') }} ({{ t('rightSide') }})
      </button>
      <div class="fc-ctx-sep" />
      <button
        v-if="ctxMenu.entry.left"
        class="fc-ctx-item"
        @click="revealEntrySide(ctxMenu.entry.left); ctxMenu = null"
      >
        <Icon name="folder" :size="13" /> {{ t('openInExplorer') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.right"
        class="fc-ctx-item"
        @click="revealEntrySide(ctxMenu.entry.right); ctxMenu = null"
      >
        <Icon name="folder" :size="13" /> {{ t('openInExplorer') }} ({{ t('rightSide') }})
      </button>
      <div class="fc-ctx-sep" />
      <button
        class="fc-ctx-item danger"
        :disabled="!ctxMenu.entry.left || ctxMenu.entry.left.isArchiveEntry || Boolean(result?.leftIsArchive)"
        @click="deleteSelected('left'); ctxMenu = null"
      >
        <Icon name="trash" :size="13" /> {{ t('deleteLeft') }}{{ effectivePermanentDelete ? '' : tr('（回收站）', ' (Trash)') }}
      </button>
      <button
        class="fc-ctx-item danger"
        :disabled="!ctxMenu.entry.right || ctxMenu.entry.right.isArchiveEntry || Boolean(result?.rightIsArchive)"
        @click="deleteSelected('right'); ctxMenu = null"
      >
        <Icon name="trash" :size="13" /> {{ t('deleteRight') }}{{ effectivePermanentDelete ? '' : tr('（回收站）', ' (Trash)') }}
      </button>
    </div>

    <!-- Nested Archive Inspector Modal -->
    <NestedArchiveModal
      :modal="nestedArchiveModal"
      @close="nestedArchiveModal = null"
      @navigate="navigateNestedArchiveBreadcrumb"
      @open-entry="openNestedEntryItem"
    />

    <!-- Duplicate Content Finder & Size Breakdown Insights Modal -->
    <FolderInsightsModal
      :open="insightsModalOpen"
      :left-path="leftInput.trim()"
      :right-path="rightInput.trim()"
      :left-read-only="Boolean(result?.leftIsArchive)"
      :right-read-only="Boolean(result?.rightIsArchive)"
      :permanent-delete="effectivePermanentDelete"
      :confirm-before-delete="effectiveConfirmDelete"
      @close="insightsModalOpen = false"
      @jump-to="jumpToRel"
      @deleted="onInsightsDeleted"
      @notify="(msg, lv) => emit('notify', msg, lv)"
    />

    <!-- Visual Batch Script Editor & Runner Modal -->
    <BatchScriptModal
      :open="batchScriptModalOpen"
      :left-path="leftInput.trim()"
      :right-path="rightInput.trim()"
      @close="batchScriptModalOpen = false"
      @executed="onBatchScriptExecuted"
      @notify="(msg, lv) => emit('notify', msg, lv)"
    />

    <!-- Checksum Manifest Generator & Verifier Modal -->
    <ChecksumManifestModal
      :open="checksumModalOpen"
      :left-path="leftInput.trim()"
      :right-path="rightInput.trim()"
      @close="checksumModalOpen = false"
      @notify="(msg, lv) => emit('notify', msg, lv)"
    />

    <!-- Batch Visual Image Regression Gallery Modal -->
    <ImageGalleryModal
      :open="imageGalleryModalOpen"
      :left-path="leftInput.trim()"
      :right-path="rightInput.trim()"
      @close="imageGalleryModalOpen = false"
      @open-image-diff="onOpenGalleryImageDiff"
      @notify="(msg, lv) => emit('notify', msg, lv)"
    />

    <!-- Version / Audio Tag Metadata Compare Modal -->
    <div v-if="fileInfoModal" class="fc-modal-overlay" role="dialog" aria-modal="true" @click.self="fileInfoModal = null">
      <div class="fc-modal-card">
        <div class="fc-modal-head">
          <strong>{{ t('fileInfoModalTitle') }}</strong>
          <span class="stat-pill" :class="fileInfoModal.differingRows > 0 ? 'amber' : 'green'">
            {{ fileInfoModal.left.format }} ⇄ {{ fileInfoModal.right.format }} · {{ fileInfoModal.differingRows }} {{ t('fileInfoDiffCount') }}
          </span>
          <div style="flex: 1" />
          <button class="btn xs ghost" :aria-label="t('close')" @click="fileInfoModal = null">×</button>
        </div>
        <div class="fc-modal-body">
          <table class="fc-info-table">
            <thead>
              <tr>
                <th>{{ t('metadataProp') }}</th>
                <th>{{ t('leftSide') }}</th>
                <th>{{ t('rightSide') }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="row in fileInfoModal.rows" :key="row.key" :class="{ diff: row.differs }">
                <td class="mono">{{ row.label }}</td>
                <td class="mono">{{ row.left ?? '—' }}</td>
                <td class="mono">{{ row.right ?? '—' }}</td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
    </div>

    <!-- Batch Rename Modal with Live Preview -->
    <div v-if="batchRenameOpen" class="fc-modal-overlay" role="dialog" aria-modal="true" @click.self="batchRenameOpen = false">
      <div class="fc-modal-card">
        <div class="fc-modal-head">
          <strong>{{ t('fcBatchRename') }} ({{ batchRenameSide === 'left' ? t('leftSide') : t('rightSide') }} · {{ batchRenameRels.length }})</strong>
          <div style="flex: 1" />
          <button class="btn xs ghost" :aria-label="t('close')" @click="batchRenameOpen = false">×</button>
        </div>
        <div class="fc-modal-body">
          <div class="fc-br-form">
            <input v-model="batchFind" class="input mono" :placeholder="t('fcBatchFind')" @input="scheduleBatchRenamePreview" />
            <input v-model="batchReplace" class="input mono" :placeholder="t('fcBatchReplace')" @input="scheduleBatchRenamePreview" />
            <input v-model="batchPrefix" class="input mono" :placeholder="t('fcBatchPrefix')" @input="scheduleBatchRenamePreview" />
            <input v-model="batchSuffix" class="input mono" :placeholder="t('fcBatchSuffix')" @input="scheduleBatchRenamePreview" />
            <select v-model="batchCaseMode" class="select" @change="refreshBatchRenamePreview">
              <option value="keep">{{ t('fcBatchCaseKeep') }}</option>
              <option value="lower">lowercase</option>
              <option value="upper">UPPERCASE</option>
            </select>
            <input v-model.number="batchStartIndex" type="number" min="1" class="input mono" style="width: 72px" @change="refreshBatchRenamePreview" />
            <label class="fc-preset-check"><input v-model="batchRegex" type="checkbox" @change="refreshBatchRenamePreview" /> Regex</label>
            <label class="fc-preset-check"><input v-model="batchCaseSensitive" type="checkbox" @change="refreshBatchRenamePreview" /> Aa</label>
          </div>
          <div class="fc-br-hint">{{ t('fcBatchSeqHint') }}</div>
          <table v-if="batchPreview" class="fc-info-table">
            <thead>
              <tr>
                <th>{{ t('fcBatchOldName') }}</th>
                <th>{{ t('fcBatchNewName') }}</th>
                <th>{{ t('reportColStatus') }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="item in batchPreview.items" :key="item.relPath" :class="{ diff: Boolean(item.conflict) }">
                <td class="mono">{{ item.oldName }}</td>
                <td class="mono">{{ item.newName }}</td>
                <td>
                  <span v-if="item.conflict" class="stat-pill red">{{ item.conflict }}</span>
                  <span v-else-if="item.changed" class="stat-pill green">OK</span>
                  <span v-else class="stat-pill">—</span>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
        <div class="fc-modal-foot">
          <button class="btn sm" @click="batchRenameOpen = false">{{ t('cancel') }}</button>
          <button
            class="btn sm primary"
            :disabled="batchBusy || !batchPreview || batchPreview.conflictCount > 0"
            @click="applyBatchRename"
          >
            {{ t('fcBatchApply') }}
          </button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.fc-mask-group {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.fc-mtp-group {
  position: relative;
  display: inline-flex;
  align-items: center;
}
.fc-tools-group {
  position: relative;
  display: inline-flex;
  align-items: center;
}
.fc-tools-popover {
  position: absolute;
  top: calc(100% + 5px);
  left: 0;
  z-index: 900;
  min-width: 245px;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 7px;
  padding: 4px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.fc-mtp-popover {
  position: absolute;
  top: calc(100% + 5px);
  right: 0;
  z-index: 900;
  width: min(340px, calc(100vw - 24px));
  max-height: 360px;
  overflow: auto;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.fc-mtp-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.fc-mtp-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
}
.fc-mtp-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 14px 8px;
  font-size: 12px;
  color: var(--text-secondary);
  text-align: center;
}
.fc-mtp-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.fc-mtp-item {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 8px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}
.fc-mtp-item-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  font-size: 12px;
}
.fc-mtp-name {
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.fc-mtp-meta {
  font-size: 11px;
  color: var(--text-secondary);
  word-break: break-all;
}
.fc-mtp-space {
  font-size: 11px;
  color: var(--text-muted);
}
.fc-mtp-actions {
  display: flex;
  gap: 6px;
  margin-top: 2px;
}
.fc-presets-popover {
  position: absolute;
  top: calc(100% + 5px);
  inset-inline-end: 0;
  z-index: 900;
  width: min(310px, calc(100vw - 24px));
  max-height: 390px;
  overflow: auto;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 8px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  gap: 5px;
}
.fc-preset-section-title {
  font-size: 11px;
  font-weight: 600;
  color: var(--text-muted);
  margin-top: 4px;
}
.fc-preset-save-row {
  display: flex;
  gap: 5px;
}
.fc-preset-save-row .input {
  flex: 1;
  min-width: 0;
}
.fc-attr-filter-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: 5px;
  margin-bottom: 4px;
}
.fc-attr-filter-grid .input,
.fc-attr-filter-grid .select {
  min-width: 0;
  width: 100%;
  box-sizing: border-box;
}
.fc-modal-overlay {
  position: fixed;
  inset: 0;
  z-index: 120;
  background: rgba(0, 0, 0, 0.55);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
}
.fc-modal-card {
  width: min(820px, 94vw);
  max-height: 82vh;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.fc-modal-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
}
.fc-modal-body {
  overflow: auto;
  padding: 10px 14px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.fc-modal-foot {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  padding: 8px 14px;
  background: var(--bg-toolbar);
  border-top: 1px solid var(--border);
}
.fc-br-form {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(160px, 1fr));
  gap: 6px;
  align-items: center;
}
.fc-br-hint {
  font-size: 11px;
  color: var(--text-muted);
}
.fc-info-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
}
.fc-info-table th,
.fc-info-table td {
  text-align: left;
  padding: 5px 8px;
  border-bottom: 1px solid var(--border-subtle);
  word-break: break-all;
}
.fc-info-table tr.diff {
  background: var(--diff-red-bg);
}
.fc-preset-check {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  color: var(--text-secondary);
  cursor: pointer;
}
.fc-preset-row {
  display: flex;
  align-items: center;
  gap: 4px;
}
.fc-preset-apply {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 1px;
  padding: 5px 8px;
  border: 1px solid transparent;
  border-radius: 5px;
  background: var(--bg-surface);
  color: var(--text-primary);
  cursor: pointer;
  text-align: left;
}
.fc-preset-apply:hover {
  background: var(--bg-hover);
  border-color: var(--border);
}
.fc-preset-name {
  font-size: 12px;
  font-weight: 600;
}
.fc-preset-summary {
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--text-muted);
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.fc-preset-del {
  width: 22px;
  height: 22px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
}
.fc-preset-del:hover {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.fc-pill-count {
  margin-left: 3px;
  padding: 0 5px;
  border-radius: 8px;
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
  font-size: 11px;
  font-weight: 700;
}
.fc-search-box {
  position: relative;
  display: inline-flex;
  align-items: center;
}
.fc-search-icon {
  position: absolute;
  left: 7px;
  color: var(--text-muted);
  pointer-events: none;
}
.fc-search-input {
  width: 155px;
  padding-left: 24px;
  padding-right: 22px;
}
.fc-search-clear {
  position: absolute;
  right: 4px;
  width: 16px;
  height: 16px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  border-radius: 3px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  padding: 0;
}
.fc-search-clear:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.fc-stats-bar {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 5px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-shrink: 0;
  flex-wrap: wrap;
}
.fc-stat-renamed {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.fc-quick-select {
  display: inline-flex;
  align-items: center;
  gap: 2px;
}
.fc-qs-label {
  color: var(--text-muted);
  font-size: 11px;
  margin-right: 2px;
}
.fc-table-wrap {
  flex: 1;
  overflow: auto;
  min-height: 0;
}
.fc-table {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
  font-size: 12.2px;
}
.fc-table thead th {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  font-weight: 600;
  text-align: left;
  padding: 6px 8px;
  border-bottom: 1px solid var(--border);
  border-right: 1px solid var(--border-subtle);
  white-space: nowrap;
}
.fc-table thead th.fc-sortable {
  cursor: pointer;
  user-select: none;
  transition: background 0.12s ease, color 0.12s ease;
}
.fc-table thead th.fc-sortable:hover,
.fc-table thead th.fc-sortable:focus-visible {
  background: var(--bg-hover);
  color: var(--text-primary);
  outline: none;
}
.fc-table thead th.fc-sortable.sorted {
  color: var(--accent);
}
.fc-sort-ind {
  font-size: 11px;
  color: var(--accent);
}
.fc-row {
  cursor: pointer;
  height: 28px;
  border-bottom: 1px solid var(--border-subtle);
}
.fc-row:hover {
  background: var(--bg-hover);
}
.fc-row.linked-pair {
  background: var(--diff-purple-bg);
  outline: 1px dashed var(--diff-purple);
  outline-offset: -1px;
}
.fc-row:focus-visible {
  outline: 1.5px solid var(--accent);
  outline-offset: -1.5px;
}
.fc-row.selected {
  background: var(--bg-active) !important;
}
.fc-row td {
  padding: 4px 8px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  border-right: 1px solid var(--border-subtle);
}
.fc-name-cell.missing {
  background: var(--hatch-bg);
  color: var(--text-muted);
}
.fc-indent {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
}
.fc-label {
  overflow: hidden;
  text-overflow: ellipsis;
}
.fc-pair-link {
  border: none;
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
  font-family: var(--font-mono);
  font-size: 11px;
  padding: 1px 6px;
  border-radius: 4px;
  cursor: pointer;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.fc-pair-link:hover {
  filter: brightness(0.95);
  text-decoration: underline;
}
.fc-rel-prefix {
  color: var(--text-muted);
  font-size: 11.2px;
}
.fc-twisty {
  width: 16px;
  height: 16px;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  padding: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}
.fc-twisty-spacer {
  width: 16px;
  flex-shrink: 0;
}
.fc-num,
.fc-time {
  font-family: var(--font-mono);
  font-size: 11.2px;
  color: var(--text-secondary);
}
.fc-num {
  text-align: right;
}
.fc-status-cell {
  text-align: center;
}
.fc-badge {
  display: inline-block;
  padding: 1px 6px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 600;
}
.fc-row.st-diff .fc-label,
.fc-badge.st-diff {
  color: var(--diff-red);
}
.fc-badge.st-diff {
  background: var(--diff-red-bg);
}
.fc-row.st-leftNewer .fc-label,
.fc-badge.st-leftNewer {
  color: var(--diff-amber);
}
.fc-badge.st-leftNewer {
  background: var(--diff-amber-bg);
}
.fc-row.st-rightNewer .fc-label,
.fc-badge.st-rightNewer {
  color: var(--diff-green);
}
.fc-badge.st-rightNewer {
  background: var(--diff-green-bg);
}
.fc-row.st-leftOrphan .fc-label,
.fc-badge.st-leftOrphan {
  color: var(--diff-purple);
}
.fc-badge.st-leftOrphan {
  background: var(--diff-purple-bg);
}
.fc-row.st-rightOrphan .fc-label,
.fc-badge.st-rightOrphan {
  color: var(--diff-blue);
}
.fc-badge.st-rightOrphan {
  background: var(--diff-blue-bg);
}
.fc-row.st-renamed .fc-label,
.fc-badge.st-renamed {
  color: var(--accent);
}
.fc-badge.st-renamed {
  background: var(--diff-blue-bg);
}
.fc-badge.st-same {
  color: var(--text-muted);
}

.fc-ctx-menu {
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
.fc-ctx-item {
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
.fc-ctx-item:hover:not(:disabled) {
  background: var(--bg-hover);
}
.fc-ctx-item:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
.fc-ctx-item.danger {
  color: var(--diff-red);
}
.fc-ctx-sep {
  height: 1px;
  background: var(--border);
  margin: 3px 4px;
}

/* v1.0.4 Content-Diff Alerting, Clickable Stats, Inline Actions & Quick-Diff Drawer */
.fc-stat-btn {
  border: 1px solid transparent;
  cursor: pointer;
  transition: transform 0.1s ease, border-color 0.12s ease, box-shadow 0.12s ease;
}
.fc-stat-btn:hover {
  border-color: var(--border-strong);
  transform: translateY(-0.5px);
}
.fc-stat-btn.is-active {
  border-color: var(--accent);
  box-shadow: 0 0 0 1px var(--accent);
  font-weight: 700;
}
.fc-stat-btn.has-alert {
  font-weight: 700;
  border-color: var(--diff-red);
}

.fc-diff-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 12px;
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  flex-wrap: wrap;
  flex-shrink: 0;
}
.fc-diff-banner.has-content-diff {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.fc-diff-banner.has-other-diff {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.fc-diff-banner.all-same {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.fc-diff-banner-left {
  display: flex;
  align-items: center;
  gap: 7px;
  flex-wrap: wrap;
  min-width: 0;
}
.fc-diff-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: currentColor;
  flex-shrink: 0;
}
.fc-diff-sub {
  font-weight: 500;
  opacity: 0.9;
}
.fc-diff-hint {
  color: var(--text-secondary);
  font-size: 11.5px;
}
.fc-diff-banner-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.fc-row.is-content-diff td:first-child {
  font-weight: 600;
  color: var(--diff-red);
}
.fc-size-diff {
  color: var(--diff-red);
  font-weight: 700;
}
.fc-time-newer {
  color: var(--text-primary);
  font-weight: 600;
}
.fc-status-wrap {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 5px;
  max-width: 100%;
  flex-wrap: wrap;
}
.fc-meta-chip {
  display: inline-flex;
  align-items: center;
  padding: 0 5px;
  border-radius: 4px;
  font-family: var(--font-mono);
  font-size: 11px;
  line-height: 1.45;
  flex-shrink: 0;
}
.fc-meta-chip.exec {
  background: var(--diff-green-bg);
  color: var(--diff-green);
  font-weight: 700;
}
.fc-meta-chip.symlink {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
  max-width: 150px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.fc-meta-diff-badge {
  display: inline-flex;
  align-items: center;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  font-size: 11px;
  font-weight: 600;
  max-width: 160px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.fc-badge.is-content-diff {
  background: var(--diff-red-bg);
  color: var(--diff-red);
  border: 1px solid rgba(220, 38, 38, 0.25);
}
.fc-inline-compare-btn {
  display: none;
  padding: 1px 6px;
  border-radius: 4px;
  border: 1px solid var(--accent);
  background: var(--accent);
  color: #ffffff;
  font-size: 11px;
  font-weight: 600;
  line-height: 1.4;
  cursor: pointer;
  flex-shrink: 0;
}
.fc-row:hover .fc-inline-compare-btn,
.fc-row.selected .fc-inline-compare-btn {
  display: inline-flex;
  align-items: center;
}
.fc-inline-compare-btn:hover {
  filter: brightness(1.08);
}

.fc-quick-preview {
  height: 215px;
  min-height: 130px;
  max-height: 65vh;
  border-top: 1px solid var(--border-strong);
  background: var(--bg-panel);
  display: flex;
  flex-direction: column;
  flex-shrink: 0;
  position: relative;
}
.fc-qp-resizer {
  height: 5px;
  cursor: ns-resize;
  background: transparent;
  transition: background 0.12s ease;
  flex-shrink: 0;
}
.fc-qp-resizer:hover {
  background: var(--accent);
}
.fc-pin-banner-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 8px;
  border-radius: 12px;
  font-size: 11px;
  font-weight: 600;
  background: var(--bg-panel);
  color: var(--accent);
  border: 1px solid var(--accent);
}
.fc-pin-clear {
  border: none;
  background: transparent;
  color: inherit;
  cursor: pointer;
  font-weight: 700;
  padding: 0 2px;
  line-height: 1;
}
.fc-qp-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.fc-qp-title {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  font-size: 12px;
}
.fc-qp-path {
  font-weight: 700;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.fc-qp-summary {
  color: var(--text-secondary);
  font-size: 11.5px;
  white-space: nowrap;
}
.fc-qp-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
}
.fc-qp-empty {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 10px;
  flex-wrap: wrap;
  font-size: 12.5px;
  color: var(--text-secondary);
  padding: 12px;
}
.fc-empty-filter {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 44px 16px;
  color: var(--text-muted);
}
.fc-empty-filter-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--text-secondary);
}
.fc-qp-body {
  flex: 1;
  overflow: auto;
  font-size: 12px;
  line-height: 1.5;
}
.fc-qp-row {
  display: grid;
  grid-template-columns: 1fr 1fr;
  border-bottom: 1px solid var(--border-subtle);
}
.fc-qp-side {
  display: flex;
  min-width: 0;
  border-right: 1px solid var(--border-subtle);
}
.fc-qp-side:last-child {
  border-right: none;
}
.fc-qp-ln {
  width: 42px;
  padding: 0 6px;
  text-align: right;
  color: var(--text-muted);
  background: var(--bg-surface);
  user-select: none;
  flex-shrink: 0;
}
.fc-qp-code {
  padding: 0 8px;
  white-space: pre;
  overflow: hidden;
  text-overflow: ellipsis;
  color: var(--text-primary);
}
.fc-qp-row.qp-changed .fc-qp-side:first-child {
  background: var(--diff-red-bg);
}
.fc-qp-row.qp-changed .fc-qp-side:last-child {
  background: var(--diff-green-bg);
}
.fc-qp-row.qp-leftOnly .fc-qp-side:first-child {
  background: var(--diff-red-bg);
}
.fc-qp-row.qp-rightOnly .fc-qp-side:last-child {
  background: var(--diff-green-bg);
}
.fc-scan-banner {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 12px;
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  font-weight: 500;
  flex-shrink: 0;
}
.fc-scan-text {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.fc-scan-cur {
  opacity: 0.85;
  font-size: 11px;
}
.fc-scan-spinner {
  width: 12px;
  height: 12px;
  border-radius: 50%;
  border: 2px solid currentColor;
  border-top-color: transparent;
  animation: fc-spin 0.8s linear infinite;
  flex-shrink: 0;
}
@keyframes fc-spin {
  to {
    transform: rotate(360deg);
  }
}
.fc-align-pick-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 12px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  border-bottom: 1px solid var(--diff-amber);
  font-size: 12px;
  font-weight: 500;
  flex-shrink: 0;
}
.fc-row.is-manually-ignored {
  opacity: 0.55;
}
.fc-meta-chip.aligned {
  background: var(--accent-soft);
  color: var(--accent);
  font-weight: 600;
}
.fc-meta-chip.dupgroup {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
  font-weight: 600;
}
.fc-meta-chip.ignored {
  background: var(--bg-elevated);
  color: var(--text-muted);
}
.fc-meta-chip.xattr {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  border: 1px solid var(--diff-amber);
  font-weight: 600;
}
.fc-meta-chip.winattr {
  background: var(--diff-moved-bg);
  color: var(--diff-moved);
  border: 1px solid var(--diff-moved);
  font-weight: 600;
}
</style>
