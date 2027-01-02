<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue';
import Icon from './Icon.vue';
import SemanticOutlineDrawer from './SemanticOutlineDrawer.vue';
import PdfVisualComparePane from './PdfVisualComparePane.vue';
import LineDetailsRuler from './text/LineDetailsRuler.vue';
import TwoWayMergeDrawer from './text/TwoWayMergeDrawer.vue';
import TextRulesPopover from './text/TextRulesPopover.vue';
import MarkdownDiffPreview from './text/MarkdownDiffPreview.vue';
import ReviewCommentsDrawer from './text/ReviewCommentsDrawer.vue';
import TextFindReplaceBar from './text/TextFindReplaceBar.vue';
import { localeTag, localizeDisplayText, t, tr } from '../i18n';
import { documentKindFromPath, isDocumentPath, plainExportName } from '../utils/documentKinds';
import { clampPopoverToViewport } from '../utils/popoverPosition';
import {
  applyLargeTextWindowEdits,
  compareOfficePagesVisual,
  compareSemanticCode,
  dedupeTextLines,
  detectOcrEngine,
  diffTexts,
  exportDocxRedline,
  exportDocumentRedlineHtml,
  exportDocumentRedlineHtmlWithComments,
  exportLargeTextPatch,
  exportTextDiffHtml,
  exportTextDiffHtmlWithComments,
  exportUnifiedPatch,
  findNextLargeTextDiffWindow,
  formatStructuredText,
  getEnterprisePolicy,
  getHarmonyFileSize,
  isHarmonyRuntime,
  isTauriRuntime,
  pickFile,
  readClipboardText,
  readLargeTextWindow,
  readTextFile,
  replaceInLargeText,
  runOcrOnFile,
  saveExportReport,
  saveFileDialog,
  saveTextFile,
  searchLargeTextFile,
  writeClipboardText,
} from '../api/ipc';
import { appConfirm, appPrompt } from '../composables/useAppDialog';
import {
  clearDraftSnapshot,
  formatDraftTime,
  loadDraftSnapshot,
  makeDraftKey,
  MAX_DRAFT_TEXT_CHARS,
  saveDraftSnapshot,
  type TextCompareDraftSnapshot,
} from '../composables/useDraftRecovery';
import type {
  DelimitedIgnoreRule,
  DiffReviewComment,
  DiffRowKind,
  EffectivePolicyDto,
  InlineSpan,
  LargeTextLineEdit,
  LargeTextSearchMatch,
  OfficeVisualPageCompare,
  ReplacementRule,
  SemanticDiffEntry,
  SemanticDiffResult,
  TwoWayMergeHunk,
} from '../api/types';
import { basename, countLines, detectLanguage, escapeHtml, highlightCodeLine } from '../utils/format';
import { isPotentiallyUnsafeRegex } from '../utils/safeRegex';
import {
  annotateMovedBlocks,
  type ExtendedDiffHunk,
  type ExtendedDiffOptions,
  type ExtendedDiffRow,
  type ExtendedTextDiffResult,
  type MovedBlock,
} from '../utils/movedBlocks';
import { useVirtualList } from '../composables/useVirtualList';
import { usePathAutocomplete } from '../composables/usePathAutocomplete';
import { useTextBookmarks } from '../composables/useTextBookmarks';
import {
  useCodeFoldSync,
  type FoldLineLink,
  type FoldRegion,
} from '../composables/useCodeFoldSync';
import { useTextMacros } from '../composables/useTextMacros';
import { useMultiCursor } from '../composables/useMultiCursor';
import {
  computeAnchoredDiff,
  upsertManualAlignAnchor,
  type ManualAlignAnchor,
} from '../utils/manualAlign';



type ViewMode = 'sideBySide' | 'unified';

type DisplayItem =
  | { type: 'row'; row: ExtendedDiffRow }
  | {
      type: 'fold';
      id: string;
      startRow: number;
      endRow: number;
      count: number;
      leftRange: string;
      rightRange: string;
    };

interface UnifiedDisplayLine {
  key: string;
  row: ExtendedDiffRow;
  hunk: ExtendedDiffHunk | null;
  lineKind: 'equal' | 'unimportant' | 'removed' | 'added';
  prefix: ' ' | '-' | '+';
  leftLineNo: number | null;
  rightLineNo: number | null;
  text: string;
  spans: InlineSpan[] | null;
  side: 'left' | 'right' | 'both';
  movedId: number | null;
}

type UnifiedItem =
  | {
      type: 'fold';
      id: string;
      startRow: number;
      endRow: number;
      count: number;
      leftRange: string;
      rightRange: string;
    }
  | { type: 'hunkHeader'; hunk: ExtendedDiffHunk }
  | { type: 'line'; line: UnifiedDisplayLine };

interface RibbonPath {
  hunkId: number;
  kind: DiffRowKind | 'moved';
  fillPath: string;
  topPath: string;
  bottomPath: string;
  active: boolean;
  hovered: boolean;
}

interface HunkRowSpan {
  hunk: ExtendedDiffHunk;
  lFirst: number;
  lLast: number;
  rFirst: number;
  rLast: number;
}

interface UndoSnapshot {
  left: string;
  right: string;
  leftDirty: boolean;
  rightDirty: boolean;
  leftPath: string;
  rightPath: string;
  leftLabel: string;
  rightLabel: string;
  leftEncoding: string;
  rightEncoding: string;
  leftEol: string;
  rightEol: string;
  leftBom: boolean;
  rightBom: boolean;
  leftLang: string;
  rightLang: string;
  leftSourceFormat: string;
  rightSourceFormat: string;
  leftConvertedByRule: string;
  rightConvertedByRule: string;
  leftReadOnlyDoc: boolean;
  rightReadOnlyDoc: boolean;
  bookmarksSerialized: string;
}

const CONTEXT_LINES = 3;
const MIN_FOLD_LINES = 4;
const FOLD_BAR_HEIGHT = 24;
const UNIFIED_HUNK_HEIGHT = 28;

type TransformKind =
  | 'json'
  | 'json-sort'
  | 'xml'
  | 'xml-sort'
  | 'yaml-sort'
  | 'toml-sort'
  | 'ini-sort'
  | 'lines-sort'
  | 'lines-sort-unique'
  | 'lines-reverse'
  | 'remove-blank-lines'
  | 'trim-trailing';

interface InlineEditState {
  rowIndex: number;
  side: 'left' | 'right';
  lineNo: number | null;
  originalValue: string;
}

const props = defineProps<{
  leftPath: string;
  rightPath: string;
  fontSize?: number;
  fontFamily?: string;
  tabSize?: number;
  wordWrap?: boolean;
  showLineNumbers?: boolean;
  showWhitespace?: boolean;
  initialLeftText?: string;
  initialRightText?: string;
  initialLeftLabel?: string;
  initialRightLabel?: string;
  refreshNonce?: number;
  refreshPaths?: string[];
  defaultOptions?: Record<string, unknown>;
  enterprisePolicy?: EffectivePolicyDto | null;
  singleFileEdit?: boolean;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
  (e: 'update-default-options', opts: Record<string, unknown>): void;
  (e: 'open-tab', kind: string, left: string, right: string, title?: string): void;
  (e: 'dirty-change', dirty: boolean): void;
}>();

const rootRef = ref<HTMLElement | null>(null);
const leftPathInput = ref(props.leftPath);
const rightPathInput = ref(props.rightPath);
const leftPathAuto = usePathAutocomplete(leftPathInput);
const rightPathAuto = usePathAutocomplete(rightPathInput);
const leftLabel = ref(props.initialLeftLabel ?? '');
const rightLabel = ref(props.initialRightLabel ?? '');
const leftText = ref(props.initialLeftText ?? '');
const rightText = ref(props.initialRightText ?? '');
const leftEncoding = ref('UTF-8');
const rightEncoding = ref('UTF-8');
const leftEol = ref('LF');
const rightEol = ref('LF');
const leftBom = ref(false);
const rightBom = ref(false);
const leftDirty = ref(false);
const rightDirty = ref(false);
const leftSourceFormat = ref('');
const rightSourceFormat = ref('');
const leftExtractionNote = ref('');
const rightExtractionNote = ref('');
const leftReadOnlyDoc = ref(false);
const rightReadOnlyDoc = ref(false);
const leftConvertedByRule = ref('');
const rightConvertedByRule = ref('');

// Standalone Single-File Text Edit Mode (B11)
const localSingleFileEdit = ref(Boolean(props.singleFileEdit));
watch(
  () => props.singleFileEdit,
  (val) => {
    if (val !== undefined) localSingleFileEdit.value = Boolean(val);
  },
);
const isSingleFileMode = computed(() => localSingleFileEdit.value);
const singleEditorTaRef = ref<HTMLTextAreaElement | null>(null);
const singleEditorPreRef = ref<HTMLElement | null>(null);
const singleEditorGutterRef = ref<HTMLElement | null>(null);
const SINGLE_HIGHLIGHT_MAX_LINES = 5000;

function toggleSingleFileMode() {
  localSingleFileEdit.value = !localSingleFileEdit.value;
}

function onSingleEditorScroll() {
  const ta = singleEditorTaRef.value;
  if (!ta) return;
  if (singleEditorPreRef.value) {
    singleEditorPreRef.value.scrollTop = ta.scrollTop;
    singleEditorPreRef.value.scrollLeft = ta.scrollLeft;
  }
  if (singleEditorGutterRef.value) {
    singleEditorGutterRef.value.scrollTop = ta.scrollTop;
  }
}

function scrollSingleEditorToLine(lineNo: number, selStartInLine?: number, selEndInLine?: number) {
  const ta = singleEditorTaRef.value;
  if (!ta) return;
  const clamped = Math.max(1, Math.min(leftLineTotal.value || 1, lineNo));
  const targetTop = Math.max(0, (clamped - 1) * baseRowHeight.value - Math.floor(ta.clientHeight / 3));
  ta.scrollTop = targetTop;
  onSingleEditorScroll();
  if (selStartInLine !== undefined && selEndInLine !== undefined) {
    const lines = leftText.value.split('\n');
    let absOffset = 0;
    for (let i = 0; i < clamped - 1 && i < lines.length; i++) {
      absOffset += lines[i].length + 1;
    }
    ta.focus();
    ta.setSelectionRange(absOffset + selStartInLine, absOffset + selEndInLine);
  }
}

function formatDisplay(id: string): string {
  switch (id) {
    case 'docx':
      return 'Word';
    case 'pdf':
      return 'PDF';
    case 'pptx':
      return 'PowerPoint';
    case 'odt':
      return 'ODT';
    case 'odp':
      return 'ODP';
    case 'rtf':
      return 'RTF';
    case 'ofd':
      return 'OFD';
    case 'epub':
      return 'EPUB';
    default:
      return id.toUpperCase();
  }
}

const extractionBanner = computed(() => {
  const ids = [...new Set([leftSourceFormat.value, rightSourceFormat.value].filter(Boolean))];
  if (ids.length === 0) return '';
  return t('docExtractBanner').replace('{format}', ids.map(formatDisplay).join(' / '));
});
const extractionTitle = computed(() =>
  [leftExtractionNote.value, rightExtractionNote.value].filter(Boolean).join('\n'),
);
const leftLocked = ref(false);
const rightLocked = ref(false);
const rowCtxMenu = ref<{ x: number; y: number; row: ExtendedDiffRow } | null>(null);
watch([leftDirty, rightDirty], ([l, r]) => emit('dirty-change', l || r), { immediate: true });

function isSideLocked(side: 'left' | 'right'): boolean {
  return side === 'left' ? leftLocked.value : rightLocked.value;
}

function guardWritable(side: 'left' | 'right'): boolean {
  if (!isSideLocked(side)) return true;
  const sourceFmt = side === 'left' ? leftSourceFormat.value : rightSourceFormat.value;
  emit(
    'notify',
    sourceFmt
      ? t('docReadOnlyAutoLocked')
      : side === 'left'
        ? tr('左侧已开启只读锁定，请先点击锁图标解锁后再修改', 'Left pane is locked (read-only). Unlock it first to edit.')
        : tr('右侧已开启只读锁定，请先点击锁图标解锁后再修改', 'Right pane is locked (read-only). Unlock it first to edit.'),
    'info',
  );
  return false;
}

function toggleLock(side: 'left' | 'right') {
  if (side === 'left') {
    leftLocked.value = !leftLocked.value;
    if (leftLocked.value && editingCell.value?.side === 'left') cancelInlineEdit();
    emit('notify', leftLocked.value ? tr('已锁定左侧（只读保护）', 'Locked Left pane (read-only)') : tr('已解锁左侧（允许编辑）', 'Unlocked Left pane'), 'info');
  } else {
    rightLocked.value = !rightLocked.value;
    if (rightLocked.value && editingCell.value?.side === 'right') cancelInlineEdit();
    emit('notify', rightLocked.value ? tr('已锁定右侧（只读保护）', 'Locked Right pane (read-only)') : tr('已解锁右侧（允许编辑）', 'Unlocked Right pane'), 'info');
  }
}

async function reloadSideFromDisk(side: 'left' | 'right') {
  const path = (side === 'left' ? leftPathInput.value : rightPathInput.value).trim();
  if (!path) {
    emit('notify', tr('该侧尚未关联本地文件', 'No file path loaded on this side'), 'info');
    return;
  }
  const dirty = side === 'left' ? leftDirty.value : rightDirty.value;
  if (dirty) {
    const ok = await appConfirm(
      side === 'left'
        ? tr('重新从磁盘载入左侧文件将丢弃未保存修改，确定继续？', 'Reloading Left from disk will discard unsaved edits. Continue?')
        : tr('重新从磁盘载入右侧文件将丢弃未保存修改，确定继续？', 'Reloading Right from disk will discard unsaved edits. Continue?'),
      { title: tr('重新载入确认', 'Confirm Reload'), danger: true },
    );
    if (!ok) return;
  }
  await loadSide(side);
  emit('notify', tr('已从磁盘重新载入', 'Reloaded from disk'), 'info');
}

function openRowContextMenu(row: ExtendedDiffRow, ev: MouseEvent) {
  ev.preventDefault();
  activeRowIndex.value = row.rowIndex;
  const menuW = 236;
  const menuH = 348;
  rowCtxMenu.value = {
    x: Math.max(6, Math.min(ev.clientX, window.innerWidth - menuW)),
    y: Math.max(6, Math.min(ev.clientY, window.innerHeight - menuH)),
    row,
  };
}

async function copyRowTextToClipboard(text: string | null | undefined, label: string) {
  if (text == null) return;
  try {
    await writeClipboardText(text);
    emit('notify', t('msg.text.copiedLine', { label }), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}
const leftLang = ref('plaintext');
const rightLang = ref('plaintext');

const filterMode = ref<'all' | 'diffs' | 'context' | 'same'>('all');
const viewMode = ref<ViewMode>('sideBySide');
const collapseUnchanged = ref(false);
const expandedFolds = shallowRef<Set<string>>(new Set());
const hoveredHunkId = ref<number | null>(null);
const editRawMode = ref(false);
const wordWrap = ref(Boolean(props.wordWrap));
const showRules = ref(false);
const showFind = ref(false);
const showGoto = ref(false);
type ToolbarPopoverKind =
  | 'format'
  | 'bookmarks'
  | 'fold'
  | 'macros'
  | 'multicursor'
  | 'replacements'
  | 'export'
  | 'selfRange'
  | 'largeReplace';
const activePopover = ref<ToolbarPopoverKind | null>(null);
const showFormatMenu = computed({
  get: () => activePopover.value === 'format',
  set: (v: boolean) => {
    activePopover.value = v ? 'format' : activePopover.value === 'format' ? null : activePopover.value;
  },
});
function togglePopover(kind: ToolbarPopoverKind) {
  activePopover.value = activePopover.value === kind ? null : kind;
}
const findQuery = ref('');
const debouncedFindQuery = ref('');
const findCaseSensitive = ref(false);
const findWholeWord = ref(false);
const findRegex = ref(false);
const replaceQuery = ref('');
const replaceTargetSide = ref<'left' | 'right'>('right');
const activeMatchIndex = ref(-1);
const gotoLineInput = ref('');
const gotoSide = ref<'left' | 'right'>('left');
const showWhitespaceLocal = ref(Boolean(props.showWhitespace));
const unimportantRegexInput = ref('');
const hScrollPx = ref(0);
const scrollViewportWidth = ref(900);
const diffError = ref<string | null>(null);
const computing = ref(false);
const flashMovedId = ref<number | null>(null);

// Large-file (>64 MB) streaming chunked compare & edit state (A3)
const chunkModeActive = ref(false);
const chunkWindowIndex = ref(0);
const chunkTotalWindows = ref(1);
const chunkLinesPerWindow = ref(2000);
const chunkLeftStartLine = ref(1);
const chunkRightStartLine = ref(1);
const chunkResyncDeltaLines = ref(0);
const chunkScanningNext = ref(false);
const chunkJumpInput = ref('1');
const chunkOrigLeftLines = shallowRef<string[]>([]);
const chunkOrigRightLines = shallowRef<string[]>([]);
const chunkEditedLeftMap = shallowRef<Map<number, string>>(new Map());
const chunkEditedRightMap = shallowRef<Map<number, string>>(new Map());
const chunkSaving = ref(false);

// Bottom Line Details Dual-Row Char Alignment + Hex Byte Inspector Ruler (B6)
const showLineDetails = ref(true);

// Session Manual Line Ignore (B7)
const ignoredLeftLines = ref<number[]>([]);
const ignoredRightLines = ref<number[]>([]);
const selectedRowAnchor = ref<number | null>(null);
const selectedRowRange = ref<[number, number] | null>(null);
const manualIgnoreCount = computed(() => ignoredLeftLines.value.length + ignoredRightLines.value.length);

// Ignore Column Ranges & Ignore Delimited Blocks (B8)
const ignoreColumnsInput = ref('');
const ignoreDelimitedRules = ref<DelimitedIgnoreRule[]>([]);

function parseIgnoreColumnsInput(raw: string): [number, number][] {
  const out: [number, number][] = [];
  for (const part of raw.split(/[,;]+/)) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const m = /^(\d+)\s*(?:-\s*(\d+))?$/.exec(trimmed);
    if (!m) continue;
    const a = Number.parseInt(m[1], 10);
    const b = m[2] ? Number.parseInt(m[2], 10) : a;
    if (Number.isFinite(a) && Number.isFinite(b) && a >= 1 && b >= 1) {
      out.push(a <= b ? [a, b] : [b, a]);
    }
  }
  return out;
}

const parsedIgnoreColumns = computed<[number, number][]>(() => parseIgnoreColumnsInput(ignoreColumnsInput.value));

// 2-Way Merge with Bottom Output Panel (B9)
const showTwoWayMerge = ref(false);
const twoWayRefreshNonce = ref(0);

const showLargeSearch = ref(false);
const largeSearchSide = ref<'left' | 'right'>('left');
const largeSearchQuery = ref('');
const largeSearchRegex = ref(false);
const largeSearchRunning = ref(false);
const largeSearchMatches = shallowRef<LargeTextSearchMatch[]>([]);
const largeSearchTruncated = ref(false);
const largePatchExporting = ref(false);

const replacementRules = ref<ReplacementRule[]>([]);

const findBarRef = ref<InstanceType<typeof TextFindReplaceBar> | null>(null);
const gotoInputRef = ref<HTMLInputElement | null>(null);
const formatMenuRef = ref<HTMLElement | null>(null);
const bookmarksMenuRef = ref<HTMLElement | null>(null);
const foldMenuRef = ref<HTMLElement | null>(null);
const macrosMenuRef = ref<HTMLElement | null>(null);
const multiCursorMenuRef = ref<HTMLElement | null>(null);
const replacementsMenuRef = ref<HTMLElement | null>(null);
const exportMenuRef = ref<HTMLElement | null>(null);
const selfRangeMenuRef = ref<HTMLElement | null>(null);
const largeReplaceMenuRef = ref<HTMLElement | null>(null);
const multiCursorFindInputRef = ref<HTMLInputElement | null>(null);
const scrollContainer = ref<HTMLElement | null>(null);
const hScrollBarRef = ref<HTMLElement | null>(null);

// ---------- Scoped Compare: Selection vs Clipboard & Two Ranges in Same File ----------
interface ScopedCompareBackup {
  mode: 'clipboard' | 'selfRange';
  bannerLabel: string;
  leftText: string;
  rightText: string;
  leftPath: string;
  rightPath: string;
  leftLabel: string;
  rightLabel: string;
  leftDirty: boolean;
  rightDirty: boolean;
  leftLocked: boolean;
  rightLocked: boolean;
  leftSourceFormat: string;
  rightSourceFormat: string;
  leftLang: string;
  rightLang: string;
}

const scopedCompareBackup = ref<ScopedCompareBackup | null>(null);
const selfRangeSide = ref<'left' | 'right'>('left');
const selfRangeAStart = ref('1');
const selfRangeAEnd = ref('20');
const selfRangeBStart = ref('21');
const selfRangeBEnd = ref('40');

function captureScopedBackupIfNeeded(mode: 'clipboard' | 'selfRange', bannerLabel: string) {
  if (!scopedCompareBackup.value) {
    scopedCompareBackup.value = {
      mode,
      bannerLabel,
      leftText: leftText.value,
      rightText: rightText.value,
      leftPath: leftPathInput.value,
      rightPath: rightPathInput.value,
      leftLabel: leftLabel.value,
      rightLabel: rightLabel.value,
      leftDirty: leftDirty.value,
      rightDirty: rightDirty.value,
      leftLocked: leftLocked.value,
      rightLocked: rightLocked.value,
      leftSourceFormat: leftSourceFormat.value,
      rightSourceFormat: rightSourceFormat.value,
      leftLang: leftLang.value,
      rightLang: rightLang.value,
    };
  } else {
    scopedCompareBackup.value = {
      ...scopedCompareBackup.value,
      mode,
      bannerLabel,
    };
  }
}

async function restoreFullFileFromScopedCompare() {
  const backup = scopedCompareBackup.value;
  if (!backup) return;
  scopedCompareBackup.value = null;
  cancelInlineEdit();
  leftText.value = backup.leftText;
  rightText.value = backup.rightText;
  leftPathInput.value = backup.leftPath;
  rightPathInput.value = backup.rightPath;
  leftLabel.value = backup.leftLabel;
  rightLabel.value = backup.rightLabel;
  leftDirty.value = backup.leftDirty;
  rightDirty.value = backup.rightDirty;
  leftLocked.value = backup.leftLocked;
  rightLocked.value = backup.rightLocked;
  leftSourceFormat.value = backup.leftSourceFormat;
  rightSourceFormat.value = backup.rightSourceFormat;
  leftLang.value = backup.leftLang;
  rightLang.value = backup.rightLang;
  await computeDiff();
  emit('notify', tr('已返回原文件完整对比视图', 'Restored full file comparison'), 'info');
}

function extractSelectionSliceForClipboard(preferredRow?: ExtendedDiffRow | null): string {
  if (isSingleFileMode.value && singleEditorTaRef.value) {
    const ta = singleEditorTaRef.value;
    if (ta.selectionEnd > ta.selectionStart) {
      return ta.value.slice(ta.selectionStart, ta.selectionEnd);
    }
  }
  if (typeof window !== 'undefined' && rootRef.value) {
    const sel = window.getSelection();
    if (
      sel &&
      !sel.isCollapsed &&
      sel.anchorNode &&
      rootRef.value.contains(sel.anchorNode)
    ) {
      const selected = sel.toString();
      if (selected.length > 0) return selected;
    }
  }
  const rows = diffResult.value?.rows ?? [];
  const range = effectiveSelectedRowRange.value;
  if (range && rows.length > 0) {
    const start = Math.max(0, range[0]);
    const end = Math.min(rows.length - 1, range[1]);
    const leftLines: string[] = [];
    const rightLines: string[] = [];
    for (let i = start; i <= end; i++) {
      if (rows[i].leftText != null) leftLines.push(rows[i].leftText!);
      if (rows[i].rightText != null) rightLines.push(rows[i].rightText!);
    }
    if (leftLines.length > 0) return leftLines.join('\n');
    if (rightLines.length > 0) return rightLines.join('\n');
  }
  const row = preferredRow ?? activeRow.value;
  if (row) {
    if (row.hunkId != null && diffResult.value) {
      const hunk = diffResult.value.hunks.find((h) => h.id === row.hunkId);
      if (hunk) {
        const lSlice: string[] = [];
        const rSlice: string[] = [];
        for (let i = hunk.startRow; i <= hunk.endRow && i < rows.length; i++) {
          if (rows[i].leftText != null) lSlice.push(rows[i].leftText!);
          if (rows[i].rightText != null) rSlice.push(rows[i].rightText!);
        }
        if (lSlice.length > 0) return lSlice.join('\n');
        if (rSlice.length > 0) return rSlice.join('\n');
      }
    }
    if (row.leftText != null) return row.leftText;
    if (row.rightText != null) return row.rightText;
  }
  return leftText.value || rightText.value;
}

async function compareSelectionWithClipboard(preferredRow?: ExtendedDiffRow | null) {
  const selectedSlice = extractSelectionSliceForClipboard(preferredRow);
  if (!selectedSlice) {
    emit(
      'notify',
      tr('请先选中代码行或加载文本内容，再与剪贴板对比', 'Select lines or load text before comparing with clipboard'),
      'info',
    );
    return;
  }
  let clipText: string | null = null;
  if (!isHarmonyRuntime()) {
    try {
      clipText = await readClipboardText();
    } catch {
      clipText = null;
    }
  }
  if (clipText === null) {
    const manual = await appPrompt(
      tr('请按 Ctrl+V 粘贴需要与选区对比的剪贴板文本：', 'Press Ctrl+V to paste clipboard text to compare against selection:'),
      {
        title: tr('选区与剪贴板对比', 'Compare Selection vs Clipboard'),
        multiline: true,
      },
    );
    if (manual === null) return;
    clipText = manual;
  }
  if (clipText.length === 0) {
    emit('notify', tr('剪贴板内容为空', 'Clipboard is empty'), 'info');
    return;
  }

  captureScopedBackupIfNeeded(
    'clipboard',
    tr('选区片段 vs 剪贴板即时对比', 'Selection vs Clipboard Quick Compare'),
  );
  localSingleFileEdit.value = false;
  editRawMode.value = false;
  showPdfVisual.value = false;
  showOfficeVisual.value = false;
  showMarkdownPreview.value = false;
  activePopover.value = null;
  cancelInlineEdit();

  const preservedLang = effectiveLanguage.value;
  leftPathInput.value = '';
  rightPathInput.value = '';
  leftLabel.value = tr('选中片段', 'Selected Slice');
  rightLabel.value = tr('剪贴板', 'Clipboard');
  leftText.value = selectedSlice;
  rightText.value = clipText;
  leftLang.value = preservedLang !== 'plaintext' ? preservedLang : inferLanguage('', selectedSlice);
  rightLang.value = preservedLang !== 'plaintext' ? preservedLang : inferLanguage('', clipText);
  leftSourceFormat.value = '';
  rightSourceFormat.value = '';
  leftDirty.value = false;
  rightDirty.value = false;
  leftLocked.value = false;
  rightLocked.value = false;
  await computeDiff();
  emit('notify', tr('已进入选区与剪贴板即时对比视图', 'Comparing selection against clipboard'), 'success');
}

function getFullSourceForSelfRange(side: 'left' | 'right'): string {
  if (scopedCompareBackup.value) {
    return side === 'left' ? scopedCompareBackup.value.leftText : scopedCompareBackup.value.rightText;
  }
  return side === 'left' ? leftText.value : rightText.value;
}

const selfRangeLineTotal = computed<number>(() =>
  Math.max(1, countLines(getFullSourceForSelfRange(selfRangeSide.value))),
);

function openSelfRangePopover(row?: ExtendedDiffRow | null) {
  const srcLeft = getFullSourceForSelfRange('left');
  const srcRight = getFullSourceForSelfRange('right');
  if (!srcLeft && srcRight) selfRangeSide.value = 'right';
  else if (srcLeft && !srcRight) selfRangeSide.value = 'left';

  const total = Math.max(1, countLines(getFullSourceForSelfRange(selfRangeSide.value)));
  const focusLine =
    selfRangeSide.value === 'left'
      ? (row?.leftLineNo ?? activeRow.value?.leftLineNo ?? 1)
      : (row?.rightLineNo ?? activeRow.value?.rightLineNo ?? 1);
  const half = Math.max(1, Math.floor(total / 2));
  const aStart = Math.max(1, Math.min(total, focusLine));
  const aEnd = Math.min(total, Math.max(aStart, aStart + Math.min(19, Math.max(1, half - 1))));
  const bStart = aEnd < total ? aEnd + 1 : 1;
  const bEnd = Math.min(total, bStart + (aEnd - aStart));
  selfRangeAStart.value = String(aStart);
  selfRangeAEnd.value = String(aEnd);
  selfRangeBStart.value = String(bStart);
  selfRangeBEnd.value = String(bEnd);
  activePopover.value = 'selfRange';
}

async function runSelfRangeCompare() {
  const fullText = getFullSourceForSelfRange(selfRangeSide.value);
  if (!fullText) {
    emit('notify', tr('当前选定侧无文本内容可供范围对比', 'Selected side has no text to compare'), 'info');
    return;
  }
  const lines = fullText.split('\n');
  const total = lines.length;
  const clampLine = (raw: string | number, fallback: number) => {
    const n = Number.parseInt(String(raw ?? '').trim(), 10);
    if (!Number.isFinite(n)) return fallback;
    return Math.max(1, Math.min(total, n));
  };
  let a1 = clampLine(selfRangeAStart.value, 1);
  let a2 = clampLine(selfRangeAEnd.value, Math.min(total, a1 + 19));
  let b1 = clampLine(selfRangeBStart.value, Math.min(total, a2 + 1));
  let b2 = clampLine(selfRangeBEnd.value, total);
  if (a1 > a2) [a1, a2] = [a2, a1];
  if (b1 > b2) [b1, b2] = [b2, b1];

  const sliceA = lines.slice(a1 - 1, a2).join('\n');
  const sliceB = lines.slice(b1 - 1, b2).join('\n');
  const sideTag = selfRangeSide.value === 'left' ? tr('左侧文件', 'Left File') : tr('右侧文件', 'Right File');
  const sourcePath = scopedCompareBackup.value
    ? (selfRangeSide.value === 'left' ? scopedCompareBackup.value.leftPath : scopedCompareBackup.value.rightPath)
    : (selfRangeSide.value === 'left' ? leftPathInput.value : rightPathInput.value);
  const sourceName = sourcePath.trim() ? basename(sourcePath.trim()) : sideTag;

  captureScopedBackupIfNeeded(
    'selfRange',
    `${tr('同文件两段范围自对比', 'Same-File Range Compare')}: ${sourceName} (L${a1}–L${a2} vs L${b1}–L${b2})`,
  );
  localSingleFileEdit.value = false;
  editRawMode.value = false;
  showPdfVisual.value = false;
  showOfficeVisual.value = false;
  showMarkdownPreview.value = false;
  activePopover.value = null;
  cancelInlineEdit();

  const preservedLang =
    selfRangeSide.value === 'left'
      ? (scopedCompareBackup.value?.leftLang || leftLang.value)
      : (scopedCompareBackup.value?.rightLang || rightLang.value);
  leftPathInput.value = '';
  rightPathInput.value = '';
  leftLabel.value = `${sourceName} [L${a1}–L${a2}]`;
  rightLabel.value = `${sourceName} [L${b1}–L${b2}]`;
  leftText.value = sliceA;
  rightText.value = sliceB;
  leftLang.value = preservedLang;
  rightLang.value = preservedLang;
  leftSourceFormat.value = '';
  rightSourceFormat.value = '';
  leftDirty.value = false;
  rightDirty.value = false;
  leftLocked.value = false;
  rightLocked.value = false;
  await computeDiff();
  emit('notify', tr('已展开同文件两段范围自对比', 'Comparing two selected ranges within the same file'), 'success');
}

// ---------- Inline Diff Review Comments Drawer (per file-pair localStorage) ----------
const showReviewComments = ref(false);
const reviewComments = ref<DiffReviewComment[]>([]);
const reviewPrefillNonce = ref(0);
const reviewPrefillSide = ref<'left' | 'right'>('right');
const reviewPrefillLineNo = ref<number | null>(null);

const reviewCommentsStorageKey = computed<string>(() => {
  const lp = (scopedCompareBackup.value?.leftPath ?? leftPathInput.value).trim() || leftLabel.value.trim();
  const rp = (scopedCompareBackup.value?.rightPath ?? rightPathInput.value).trim() || rightLabel.value.trim();
  return lp || rp ? `cleardiff.reviewComments.v1::${lp}::${rp}` : 'cleardiff.reviewComments.v1::scratch';
});

const openReviewCommentCount = computed<number>(
  () => reviewComments.value.filter((c) => c.status !== 'resolved').length,
);

function loadReviewCommentsForCurrentPair() {
  try {
    const raw = window.localStorage.getItem(reviewCommentsStorageKey.value);
    if (!raw) {
      reviewComments.value = [];
      return;
    }
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) {
      reviewComments.value = [];
      return;
    }
    reviewComments.value = parsed
      .filter(
        (item): item is DiffReviewComment =>
          Boolean(item) &&
          typeof item === 'object' &&
          typeof item.id === 'string' &&
          typeof item.body === 'string' &&
          typeof item.lineNo === 'number',
      )
      .map((item) => ({
        id: item.id,
        side: item.side === 'left' ? 'left' : 'right',
        lineNo: Math.max(1, Math.round(item.lineNo)),
        author: typeof item.author === 'string' && item.author.trim() ? item.author : 'Reviewer',
        body: item.body,
        status: item.status === 'resolved' ? 'resolved' : 'open',
        createdAt: typeof item.createdAt === 'string' ? item.createdAt : new Date().toISOString(),
      }));
  } catch {
    reviewComments.value = [];
  }
}

function persistReviewComments() {
  try {
    if (reviewComments.value.length === 0) {
      window.localStorage.removeItem(reviewCommentsStorageKey.value);
    } else {
      window.localStorage.setItem(reviewCommentsStorageKey.value, JSON.stringify(reviewComments.value));
    }
  } catch {
    // ignore quota errors
  }
}

watch(reviewCommentsStorageKey, () => {
  loadReviewCommentsForCurrentPair();
}, { immediate: true });

function handleAddReviewComment(payload: {
  side: 'left' | 'right';
  lineNo: number;
  author: string;
  body: string;
}) {
  const comment: DiffReviewComment = {
    id: `rc-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
    side: payload.side,
    lineNo: payload.lineNo,
    author: payload.author,
    body: payload.body,
    status: 'open',
    createdAt: new Date().toISOString(),
  };
  reviewComments.value = [comment, ...reviewComments.value];
  persistReviewComments();
}

function handleToggleReviewCommentStatus(id: string) {
  reviewComments.value = reviewComments.value.map((c) =>
    c.id === id ? { ...c, status: c.status === 'resolved' ? 'open' : 'resolved' } : c,
  );
  persistReviewComments();
}

function handleDeleteReviewComment(id: string) {
  reviewComments.value = reviewComments.value.filter((c) => c.id !== id);
  persistReviewComments();
}

function handleJumpReviewComment(side: 'left' | 'right', lineNo: number) {
  showPdfVisual.value = false;
  showOfficeVisual.value = false;
  showMarkdownPreview.value = false;
  editRawMode.value = false;
  void nextTick(() => {
    jumpToLineForSide(side, lineNo);
  });
}

function openReviewCommentForRow(row: ExtendedDiffRow) {
  const side: 'left' | 'right' = row.rightLineNo != null ? 'right' : 'left';
  reviewPrefillSide.value = side;
  reviewPrefillLineNo.value = side === 'right' ? (row.rightLineNo ?? 1) : (row.leftLineNo ?? 1);
  reviewPrefillNonce.value++;
  showReviewComments.value = true;
}

// ---------- Large-Text (>64 MB) Streaming Replace Popover State ----------
const largeReplaceSide = ref<'left' | 'right'>('left');
const largeReplaceQuery = ref('');
const largeReplaceReplacement = ref('');
const largeReplaceCaseSensitive = ref(false);
const largeReplaceIsRegex = ref(false);
const largeReplaceCreateBak = ref(true);
const largeReplaceRunning = ref(false);

async function runLargeTextReplace() {
  const side = largeReplaceSide.value;
  if (!guardWritable(side) || largeReplaceRunning.value) return;
  const query = largeReplaceQuery.value;
  const targetPath = (side === 'left' ? leftPathInput.value : rightPathInput.value).trim();
  if (!query || !targetPath) return;
  if (largeReplaceIsRegex.value) {
    if (isPotentiallyUnsafeRegex(query)) {
      emit('notify', t('findInvalidRegex'), 'error');
      return;
    }
    try {
      new RegExp(query);
    } catch {
      emit('notify', t('findInvalidRegex'), 'error');
      return;
    }
  }
  largeReplaceRunning.value = true;
  try {
    const report = await replaceInLargeText(
      targetPath,
      query,
      largeReplaceReplacement.value,
      largeReplaceCaseSensitive.value,
      largeReplaceIsRegex.value,
      null,
      largeReplaceCreateBak.value,
    );
    activePopover.value = null;
    await loadLargeChunkWindow(chunkWindowIndex.value, true);
    const bakNote = report.backupPath ? ` (${tr('已备份', 'Backup')}: ${basename(report.backupPath)})` : '';
    emit(
      'notify',
      `${tr('大文件流式批量替换完成', 'Large-file streaming replace completed')}: ${report.replacementsMade} ${tr('处替换', 'replacements')}, ${report.linesModified} ${tr('行变更', 'lines modified')}${bakNote}`,
      report.replacementsMade > 0 ? 'success' : 'info',
    );
  } catch (err) {
    emit('notify', localizeDisplayText(err instanceof Error ? err.message : String(err)), 'error');
  } finally {
    largeReplaceRunning.value = false;
  }
}

// ---------- Enterprise Policy, Rich Office Format, Visual PDF/Office & Local OCR ----------
const OFFICE_DOC_FORMATS = new Set(['docx', 'pptx', 'doc', 'ppt', 'odt', 'odp']);
const OFFICE_VISUAL_DOC_FORMATS = new Set([
  'docx',
  'doc',
  'pptx',
  'ppt',
  'ofd',
  'epub',
  'odt',
  'odp',
  'rtf',
]);
const IMAGE_OCR_EXT_RE = /\.(png|jpe?g|webp|bmp|tiff?|gif)$/i;

const loadedEnterprisePolicy = ref<EffectivePolicyDto | null>(null);
const effectiveEnterprisePolicy = computed<EffectivePolicyDto | null>(
  () => props.enterprisePolicy ?? loadedEnterprisePolicy.value,
);
const ocrDisabledByPolicy = computed<boolean>(() =>
  Boolean(effectiveEnterprisePolicy.value?.disableOcr),
);

const includeRichDocFormat = ref(false);
const leftPdfPassword = ref('');
const rightPdfPassword = ref('');
const leftArchivePassword = ref('');
const rightArchivePassword = ref('');
const showPdfVisual = ref(false);
const showOfficeVisual = ref(false);
const officeVisualPageIndex = ref(0);
const officeVisualOverlay = ref(false);
const officeVisualLoading = ref(false);
const officeVisualError = ref<string | null>(null);
const officeVisualResult = shallowRef<OfficeVisualPageCompare | null>(null);
let officeVisualSeq = 0;
const showMarkdownPreview = ref(false);
const dedupeCaseInsensitive = ref(false);
const ocrRunning = ref(false);

const MARKDOWN_EXT_RE = /\.(?:md|markdown|mdx)$/i;

const isMarkdownDoc = computed<boolean>(
  () =>
    leftLang.value === 'markdown' ||
    rightLang.value === 'markdown' ||
    MARKDOWN_EXT_RE.test(leftPathInput.value.trim()) ||
    MARKDOWN_EXT_RE.test(rightPathInput.value.trim()) ||
    MARKDOWN_EXT_RE.test(leftLabel.value.trim()) ||
    MARKDOWN_EXT_RE.test(rightLabel.value.trim()),
);

function toggleMarkdownPreview() {
  showMarkdownPreview.value = !showMarkdownPreview.value;
  if (showMarkdownPreview.value) {
    editRawMode.value = false;
    showPdfVisual.value = false;
    showOfficeVisual.value = false;
    activePopover.value = null;
  }
}

function handleMarkdownJumpLine(side: 'left' | 'right', lineNo: number) {
  showMarkdownPreview.value = false;
  void nextTick(() => {
    jumpToLineForSide(side, lineNo);
  });
}

function isOfficeDocSide(path: string, sourceFmt: string): boolean {
  const kind = documentKindFromPath(path.trim()) || sourceFmt;
  return Boolean(kind && OFFICE_DOC_FORMATS.has(kind));
}

function isOfficeVisualSide(path: string, sourceFmt: string): boolean {
  const kind = documentKindFromPath(path.trim()) || sourceFmt;
  return Boolean(kind && OFFICE_VISUAL_DOC_FORMATS.has(kind));
}

function isPdfSide(path: string, sourceFmt: string): boolean {
  return documentKindFromPath(path.trim()) === 'pdf' || sourceFmt === 'pdf';
}

function isOcrEligibleSide(path: string, sourceFmt: string): boolean {
  const trimmed = path.trim();
  return isPdfSide(trimmed, sourceFmt) || IMAGE_OCR_EXT_RE.test(trimmed);
}

const hasOfficeDoc = computed<boolean>(
  () =>
    isOfficeDocSide(leftPathInput.value, leftSourceFormat.value) ||
    isOfficeDocSide(rightPathInput.value, rightSourceFormat.value),
);

const hasOfficeVisualDoc = computed<boolean>(
  () =>
    isOfficeVisualSide(leftPathInput.value, leftSourceFormat.value) ||
    isOfficeVisualSide(rightPathInput.value, rightSourceFormat.value),
);

const officeVisualTotalPages = computed<number>(() => {
  const r = officeVisualResult.value;
  if (!r) return 1;
  return Math.max(1, r.leftTotalPages, r.rightTotalPages);
});

const hasPdfDoc = computed<boolean>(
  () =>
    isPdfSide(leftPathInput.value, leftSourceFormat.value) ||
    isPdfSide(rightPathInput.value, rightSourceFormat.value),
);

const hasOcrEligibleDoc = computed<boolean>(
  () =>
    isOcrEligibleSide(leftPathInput.value, leftSourceFormat.value) ||
    isOcrEligibleSide(rightPathInput.value, rightSourceFormat.value),
);

watch(hasPdfDoc, (isPdf) => {
  if (!isPdf && showPdfVisual.value) {
    showPdfVisual.value = false;
  }
});

watch(hasOfficeVisualDoc, (eligible) => {
  if (!eligible && showOfficeVisual.value) {
    showOfficeVisual.value = false;
  }
});

async function loadOfficeVisualPage(targetIndex = officeVisualPageIndex.value) {
  const seq = ++officeVisualSeq;
  const lp = leftPathInput.value.trim();
  const rp = rightPathInput.value.trim();
  if (!lp && !rp) {
    officeVisualResult.value = null;
    officeVisualError.value = tr('请先选择待对比的文档文件', 'Select document files to preview');
    return;
  }
  const safePage = Math.max(0, targetIndex);
  officeVisualPageIndex.value = safePage;
  officeVisualLoading.value = true;
  officeVisualError.value = null;
  try {
    const res = await compareOfficePagesVisual(lp || rp, rp || lp, safePage);
    if (seq !== officeVisualSeq) return;
    officeVisualResult.value = res;
    officeVisualPageIndex.value = res.pageIndex;
  } catch (err) {
    if (seq !== officeVisualSeq) return;
    officeVisualResult.value = null;
    officeVisualError.value = localizeDisplayText(err instanceof Error ? err.message : String(err));
  } finally {
    if (seq === officeVisualSeq) officeVisualLoading.value = false;
  }
}

function toggleOfficeVisual() {
  if (!hasOfficeVisualDoc.value) return;
  showOfficeVisual.value = !showOfficeVisual.value;
  if (showOfficeVisual.value) {
    editRawMode.value = false;
    showPdfVisual.value = false;
    showMarkdownPreview.value = false;
    activePopover.value = null;
    void loadOfficeVisualPage(0);
  }
}

function stepOfficeVisualPage(delta: -1 | 1) {
  const next = Math.max(0, Math.min(officeVisualTotalPages.value - 1, officeVisualPageIndex.value + delta));
  if (next !== officeVisualPageIndex.value) {
    void loadOfficeVisualPage(next);
  }
}

watch([leftPathInput, rightPathInput], () => {
  if (showOfficeVisual.value && hasOfficeVisualDoc.value) {
    void loadOfficeVisualPage(0);
  }
});

async function toggleRichDocFormat() {
  includeRichDocFormat.value = !includeRichDocFormat.value;
  const tasks: Promise<void>[] = [];
  if (leftPathInput.value.trim() && isOfficeDocSide(leftPathInput.value, leftSourceFormat.value)) {
    tasks.push(loadSide('left', null, true));
  }
  if (rightPathInput.value.trim() && isOfficeDocSide(rightPathInput.value, rightSourceFormat.value)) {
    tasks.push(loadSide('right', null, true));
  }
  if (tasks.length > 0) {
    await Promise.all(tasks);
    await computeDiff();
  }
}

function togglePdfVisual() {
  if (!hasPdfDoc.value) return;
  showPdfVisual.value = !showPdfVisual.value;
  if (showPdfVisual.value) {
    editRawMode.value = false;
    showOfficeVisual.value = false;
    showMarkdownPreview.value = false;
    activePopover.value = null;
  }
}

async function handleOcrTextApplied(payload: {
  side: 'left' | 'right';
  text: string;
  pages: number;
  elapsedMs: number;
}) {
  pushUndo();
  if (payload.side === 'left') {
    leftText.value = payload.text;
    leftDirty.value = false;
  } else {
    rightText.value = payload.text;
    rightDirty.value = false;
  }
  showPdfVisual.value = false;
  showOfficeVisual.value = false;
  await computeDiff();
  emit(
    'notify',
    t('text.docAdv.ocrSuccess', {
      pages: payload.pages,
      ms: payload.elapsedMs,
    }),
    'success',
  );
}

async function runLocalOcr() {
  if (ocrDisabledByPolicy.value || ocrRunning.value) return;
  const targets: Array<{ side: 'left' | 'right'; path: string; password: string | null }> = [];
  const lp = leftPathInput.value.trim();
  const rp = rightPathInput.value.trim();
  if (lp && isOcrEligibleSide(lp, leftSourceFormat.value)) {
    targets.push({ side: 'left', path: lp, password: leftPdfPassword.value || null });
  }
  if (rp && isOcrEligibleSide(rp, rightSourceFormat.value)) {
    targets.push({ side: 'right', path: rp, password: rightPdfPassword.value || null });
  }
  if (targets.length === 0) return;

  ocrRunning.value = true;
  try {
    const engine = await detectOcrEngine();
    if (!engine.available) {
      emit('notify', t('text.docAdv.ocrUnavailable'), 'info');
      return;
    }
    let totalPages = 0;
    let totalMs = 0;
    const results: Array<{ side: 'left' | 'right'; text: string }> = [];
    for (const target of targets) {
      const res = await runOcrOnFile(target.path, null, null, null, target.password);
      totalPages += res.totalPages || res.pages.length || 1;
      totalMs += res.elapsedMs || 0;
      results.push({ side: target.side, text: res.text });
    }
    if (results.length > 0) {
      pushUndo();
      for (const item of results) {
        if (item.side === 'left') {
          leftText.value = item.text;
          leftDirty.value = false;
        } else {
          rightText.value = item.text;
          rightDirty.value = false;
        }
      }
      showPdfVisual.value = false;
      showOfficeVisual.value = false;
      await computeDiff();
      emit('notify', t('text.docAdv.ocrSuccess', { pages: totalPages, ms: totalMs }), 'success');
    }
  } catch (err) {
    const raw = err instanceof Error ? err.message : String(err);
    const msg = /unavailable|desktop|未检测到|桌面客户端/i.test(raw)
      ? t('text.docAdv.ocrUnavailable')
      : localizeDisplayText(raw);
    emit('notify', msg, 'error');
  } finally {
    ocrRunning.value = false;
  }
}

// ---------- Structural Semantic Outline Drawer ----------
const showSemanticOutline = ref(false);
const semanticHideCosmetic = ref(false);
const semanticLoading = ref(false);
const semanticResult = shallowRef<SemanticDiffResult | null>(null);
const activeSemanticEntryId = ref<string | null>(null);
let semanticSeq = 0;

const effectiveLanguage = computed<string>(() => {
  if (leftLang.value && leftLang.value !== 'plaintext') return leftLang.value;
  if (rightLang.value && rightLang.value !== 'plaintext') return rightLang.value;
  return inferLanguage(
    leftPathInput.value || rightPathInput.value || leftLabel.value || rightLabel.value,
    leftText.value || rightText.value,
  );
});

async function refreshSemanticOutline() {
  const seq = ++semanticSeq;
  semanticLoading.value = true;
  try {
    const res = await compareSemanticCode(leftText.value, rightText.value, effectiveLanguage.value);
    if (seq !== semanticSeq) return;
    semanticResult.value = res;
  } catch (err) {
    if (seq !== semanticSeq) return;
    emit('notify', localizeDisplayText(err instanceof Error ? err.message : String(err)), 'error');
  } finally {
    if (seq === semanticSeq) semanticLoading.value = false;
  }
}

function toggleSemanticOutline() {
  showSemanticOutline.value = !showSemanticOutline.value;
  if (showSemanticOutline.value) {
    showPdfVisual.value = false;
    showOfficeVisual.value = false;
    showMarkdownPreview.value = false;
    void refreshSemanticOutline();
  }
}

function jumpToSemanticEntry(entry: SemanticDiffEntry) {
  activeSemanticEntryId.value = entry.id;
  showPdfVisual.value = false;
  showOfficeVisual.value = false;
  editRawMode.value = false;
  const rows = diffResult.value?.rows ?? [];
  if (rows.length === 0) return;

  let target: ExtendedDiffRow | undefined;
  if (entry.leftRange) {
    target = rows.find((r) => r.leftLineNo === entry.leftRange!.startLine);
  }
  if (!target && entry.rightRange) {
    target = rows.find((r) => r.rightLineNo === entry.rightRange!.startLine);
  }
  if (target) {
    jumpToRow(target.rowIndex);
  }
}

// ---------- Pro Editor Composables: Bookmarks, Sync Fold, Macros, Multi-Cursor ----------
const bookmarkSessionKey = computed<string>(() => {
  const lp = leftPathInput.value.trim();
  const rp = rightPathInput.value.trim();
  return lp || rp ? `${lp}::${rp}` : '';
});
const textBookmarks = useTextBookmarks({ sessionKey: bookmarkSessionKey });

const codeFold = useCodeFoldSync({ syncFold: true });
watch(
  leftText,
  (val) => {
    codeFold.updateLines('left', val === '' ? [] : val.split('\n'));
  },
  { immediate: true },
);
watch(
  rightText,
  (val) => {
    codeFold.updateLines('right', val === '' ? [] : val.split('\n'));
  },
  { immediate: true },
);
watch(
  effectiveLanguage,
  (lang) => {
    codeFold.setLanguage(lang);
  },
  { immediate: true },
);

const leftFoldStartMap = computed<Map<number, FoldRegion>>(() => {
  const map = new Map<number, FoldRegion>();
  for (const r of codeFold.leftRegions.value) {
    map.set(r.startLine, r);
  }
  return map;
});

const rightFoldStartMap = computed<Map<number, FoldRegion>>(() => {
  const map = new Map<number, FoldRegion>();
  for (const r of codeFold.rightRegions.value) {
    map.set(r.startLine, r);
  }
  return map;
});

function toggleSyncFoldMode() {
  codeFold.syncFold.value = !codeFold.syncFold.value;
}

function handleFoldAll() {
  codeFold.foldAll();
  activePopover.value = null;
}

function handleUnfoldAll() {
  codeFold.unfoldAll();
  activePopover.value = null;
}

const textMacros = useTextMacros({
  leftText,
  rightText,
  leftDirty,
  rightDirty,
  leftLocked,
  rightLocked,
  computing,
  getActiveRow: () => activeRow.value,
  getHunkById: () => hunkById.value,
  jumpHunk,
  copyHunk,
  copySingleLine,
  toggleBookmark: (side, line) => textBookmarks.toggleBookmark(side, line),
  toggleBookmarkAtActiveRow,
  pushUndo,
  computeDiff,
  notify: (msg, level) => emit('notify', msg, level),
  closePopover: () => {
    activePopover.value = null;
  },
});
const recordMacroStepIfActive = textMacros.recordStepIfActive;

const multiCursor = useMultiCursor();
const multiCursorSide = ref<'left' | 'right'>('right');
const multiCursorNeedle = ref('');
const multiCursorReplacement = ref('');

function syncMultiCursorMatches() {
  const buf = multiCursorSide.value === 'left' ? leftText.value : rightText.value;
  multiCursor.text.value = buf;
  const needle = multiCursorNeedle.value;
  if (!needle) {
    multiCursor.setPrimarySelection(0, 0);
    return;
  }
  const idx = buf.indexOf(needle);
  if (idx < 0) {
    multiCursor.setPrimarySelection(0, 0);
    return;
  }
  multiCursor.setPrimarySelection(idx, idx + needle.length);
  multiCursor.selectAllOccurrences(buf, { caseSensitive: true, wholeWord: false });
}

const multiCursorMatchCount = computed<number>(() => {
  if (!multiCursorNeedle.value) return 0;
  return multiCursor.ranges.value.filter((r) => r.end > r.start).length;
});

watch([multiCursorSide, multiCursorNeedle, leftText, rightText], () => {
  if (activePopover.value === 'multicursor') {
    syncMultiCursorMatches();
  }
});

function extractSeedWordForMultiCursor(side: 'left' | 'right'): string {
  const winSel = typeof window !== 'undefined' ? window.getSelection()?.toString().trim() ?? '' : '';
  if (winSel && !winSel.includes('\n') && winSel.length <= 120) {
    return winSel;
  }
  const row = activeRow.value;
  const lineText = side === 'left' ? (row?.leftText ?? '') : (row?.rightText ?? '');
  const wordMatch = lineText.match(/[A-Za-z_$\p{L}][A-Za-z0-9_$\p{L}\p{N}]*/u);
  if (wordMatch?.[0]) return wordMatch[0];
  return findQuery.value.trim();
}

function openMultiCursorPopover(fromShortcut = false) {
  if (multiCursorSide.value === 'right' && rightLocked.value && !leftLocked.value) {
    multiCursorSide.value = 'left';
  } else if (multiCursorSide.value === 'left' && leftLocked.value && !rightLocked.value) {
    multiCursorSide.value = 'right';
  }
  if (fromShortcut || !multiCursorNeedle.value) {
    const seed = extractSeedWordForMultiCursor(multiCursorSide.value);
    if (seed) multiCursorNeedle.value = seed;
  }
  activePopover.value = 'multicursor';
  syncMultiCursorMatches();
  void nextTick(() => {
    multiCursorFindInputRef.value?.focus();
    multiCursorFindInputRef.value?.select();
  });
}

async function applyMultiCursorBatchEdit() {
  const side = multiCursorSide.value;
  if (!guardWritable(side) || computing.value) return;
  syncMultiCursorMatches();
  if (multiCursorMatchCount.value === 0) return;

  const targetBuf = side === 'left' ? leftText.value : rightText.value;
  pushUndo();
  const res = multiCursor.applyEdit(multiCursorReplacement.value, targetBuf);
  if (res.text !== targetBuf) {
    if (side === 'left') {
      leftText.value = res.text;
      leftDirty.value = true;
    } else {
      rightText.value = res.text;
      rightDirty.value = true;
    }
    await computeDiff();
  }
  if (multiCursorReplacement.value) {
    multiCursorNeedle.value = multiCursorReplacement.value;
  }
  syncMultiCursorMatches();
}

const diffOptions = ref<ExtendedDiffOptions>({
  ignoreCase: false,
  whitespace: 'exact',
  ignoreBlankLines: false,
  ignoreLineEndings: true,
  ignoreComments: false,
  unimportantRegexes: [],
  algorithm: 'myers',
  computeInline: true,
  wordLevelInline: false,
  ignoreNumbers: false,
  ignoreStrings: false,
  ignoreKeywords: false,
  ignoreIdentifiers: false,
  detectMoved: true,
  movedMinLines: 3,
});

function applyInitialDefaultOptions(raw: Record<string, unknown> | undefined) {
  if (!raw) return;
  if (typeof raw.ignoreCase === 'boolean') diffOptions.value.ignoreCase = raw.ignoreCase;
  if (typeof raw.ignoreBlankLines === 'boolean') diffOptions.value.ignoreBlankLines = raw.ignoreBlankLines;
  if (typeof raw.ignoreComments === 'boolean') diffOptions.value.ignoreComments = raw.ignoreComments;
  if (typeof raw.ignoreLineEndings === 'boolean') diffOptions.value.ignoreLineEndings = raw.ignoreLineEndings;
  if (typeof raw.wordLevelInline === 'boolean') diffOptions.value.wordLevelInline = raw.wordLevelInline;
  if (typeof raw.ignoreNumbers === 'boolean') diffOptions.value.ignoreNumbers = raw.ignoreNumbers;
  if (typeof raw.ignoreStrings === 'boolean') diffOptions.value.ignoreStrings = raw.ignoreStrings;
  if (typeof raw.ignoreKeywords === 'boolean') diffOptions.value.ignoreKeywords = raw.ignoreKeywords;
  if (typeof raw.ignoreIdentifiers === 'boolean') diffOptions.value.ignoreIdentifiers = raw.ignoreIdentifiers;
  if (typeof raw.detectMoved === 'boolean') diffOptions.value.detectMoved = raw.detectMoved;
  if (typeof raw.movedMinLines === 'number' && raw.movedMinLines >= 1) {
    diffOptions.value.movedMinLines = Math.min(20, Math.round(raw.movedMinLines));
  }
  if (
    raw.whitespace === 'exact' ||
    raw.whitespace === 'ignoreLeading' ||
    raw.whitespace === 'ignoreTrailing' ||
    raw.whitespace === 'ignoreChanges' ||
    raw.whitespace === 'ignoreAll'
  ) {
    diffOptions.value.whitespace = raw.whitespace;
  }
  if (raw.algorithm === 'myers' || raw.algorithm === 'patience' || raw.algorithm === 'histogram') {
    diffOptions.value.algorithm = raw.algorithm;
  }
  if (Array.isArray(raw.replacements)) {
    replacementRules.value = raw.replacements
      .filter(
        (r): r is ReplacementRule =>
          Boolean(r) &&
          typeof r === 'object' &&
          typeof (r as ReplacementRule).leftPattern === 'string' &&
          typeof (r as ReplacementRule).rightPattern === 'string',
      )
      .map((r) => ({
        leftPattern: r.leftPattern,
        rightPattern: r.rightPattern,
        isRegex: Boolean(r.isRegex),
      }));
  }
  if (Array.isArray(raw.ignoreColumns)) {
    const validRanges = raw.ignoreColumns
      .filter(
        (pair): pair is [number, number] =>
          Array.isArray(pair) &&
          pair.length === 2 &&
          typeof pair[0] === 'number' &&
          typeof pair[1] === 'number' &&
          pair[0] >= 1 &&
          pair[1] >= 1,
      )
      .map(([a, b]) => (a === b ? `${a}` : `${a}-${b}`));
    ignoreColumnsInput.value = validRanges.join(', ');
  }
  if (Array.isArray(raw.ignoreDelimited)) {
    ignoreDelimitedRules.value = raw.ignoreDelimited
      .filter(
        (d): d is DelimitedIgnoreRule =>
          Boolean(d) &&
          typeof d === 'object' &&
          typeof (d as DelimitedIgnoreRule).start === 'string' &&
          typeof (d as DelimitedIgnoreRule).end === 'string',
      )
      .map((d) => ({
        start: d.start,
        end: d.end,
        caseInsensitive: Boolean(d.caseInsensitive),
        multiline: Boolean(d.multiline),
      }));
  }
}

applyInitialDefaultOptions(props.defaultOptions);

function emitDefaultOptions() {
  emit('update-default-options', {
    ignoreCase: diffOptions.value.ignoreCase,
    whitespace: diffOptions.value.whitespace,
    ignoreBlankLines: diffOptions.value.ignoreBlankLines,
    ignoreLineEndings: diffOptions.value.ignoreLineEndings,
    ignoreComments: diffOptions.value.ignoreComments,
    wordLevelInline: diffOptions.value.wordLevelInline,
    ignoreNumbers: diffOptions.value.ignoreNumbers,
    ignoreStrings: diffOptions.value.ignoreStrings,
    ignoreKeywords: diffOptions.value.ignoreKeywords,
    ignoreIdentifiers: diffOptions.value.ignoreIdentifiers,
    algorithm: diffOptions.value.algorithm,
    detectMoved: diffOptions.value.detectMoved,
    movedMinLines: diffOptions.value.movedMinLines,
    replacements: replacementRules.value.map((r) => ({ ...r })),
    ignoreColumns: parsedIgnoreColumns.value.map(([a, b]) => [a, b]),
    ignoreDelimited: ignoreDelimitedRules.value.map((d) => ({ ...d })),
  });
}

const diffResult = shallowRef<ExtendedTextDiffResult | null>(null);
const activeRowIndex = ref<number>(0);
const activeHunkIdx = ref<number>(-1);
const undoStack = shallowRef<UndoSnapshot[]>([]);
const redoStack = shallowRef<UndoSnapshot[]>([]);
const MAX_UNDO_TOTAL_CHARS = 16 * 1024 * 1024; // ~32 MB UTF-16 budget

// SVG Bezier Ribbon state
const ribbonBox = ref({ left: 0, width: 46, height: 0 });
const ribbons = shallowRef<RibbonPath[]>([]);
const viewportThumb = ref({ topPct: 0, heightPct: 100 });
let ribbonRafId: number | null = null;
let resizeObserver: ResizeObserver | null = null;
let diffSeq = 0;
let flashMovedTimer: number | null = null;
let findDebounceTimer: number | null = null;

// Beyond Compare–style manual line alignment anchors ("Align With...")
const manualAlignAnchors = ref<ManualAlignAnchor[]>([]);
const pendingAlignLeftLine = ref<number | null>(null);

function setPendingAlignLeft(lineNo: number | null) {
  if (lineNo == null) return;
  pendingAlignLeftLine.value = lineNo;
  emit(
    'notify',
    t('msg.text.alignAnchorSelected', { line: lineNo }),
    'info',
  );
}

function alignRightWithPendingLeft(rightLineNo: number | null) {
  if (pendingAlignLeftLine.value == null || rightLineNo == null) return;
  const l = pendingAlignLeftLine.value;
  manualAlignAnchors.value = upsertManualAlignAnchor(manualAlignAnchors.value, l, rightLineNo);
  pendingAlignLeftLine.value = null;
  void computeDiff();
  emit(
    'notify',
    t('msg.text.manualAligned', { left: l, right: rightLineNo }),
    'success',
  );
}

function clearManualAlignAnchors() {
  manualAlignAnchors.value = [];
  pendingAlignLeftLine.value = null;
  void computeDiff();
  emit('notify', tr('已清除全部手动对齐锚点', 'Cleared all manual alignment anchors'), 'info');
}

const anchoredRowSet = computed(() => {
  const s = new Set<number>();
  if (!manualAlignAnchors.value.length || !diffResult.value) return s;
  for (const r of diffResult.value.rows) {
    if (
      r.leftLineNo != null &&
      r.rightLineNo != null &&
      manualAlignAnchors.value.some((a) => a.leftLine === r.leftLineNo && a.rightLine === r.rightLineNo)
    ) {
      s.add(r.rowIndex);
    }
  }
  return s;
});

// Inline single-line editing state
const editingCell = ref<InlineEditState | null>(null);
const editingValue = ref('');
let activeInlineInput: HTMLInputElement | null = null;

function setInlineInputRef(el: unknown) {
  activeInlineInput = el instanceof HTMLInputElement ? el : null;
}

const ENCODINGS = ['UTF-8', 'UTF-8 BOM', 'GB18030', 'UTF-16 LE', 'UTF-16 BE', 'Windows-1252'];

const resolvedFontSize = computed(() => Math.max(10, Math.min(26, props.fontSize || 13)));
const baseRowHeight = computed(() => Math.max(21, Math.round(resolvedFontSize.value * 1.52) + 1));
const showLineNums = computed(() => props.showLineNumbers !== false);

const scrollPaneStyle = computed<Record<string, string>>(() => {
  const s: Record<string, string> = {
    fontSize: `${resolvedFontSize.value}px`,
    '--td-row-h': `${baseRowHeight.value}px`,
    tabSize: String(props.tabSize || 4),
  };
  if (props.fontFamily && props.fontFamily.trim()) {
    s['--font-mono'] = props.fontFamily.trim();
    s.fontFamily = props.fontFamily.trim();
  }
  return s;
});

watch(
  () => props.showWhitespace,
  (v) => {
    if (v != null) showWhitespaceLocal.value = v;
  },
);

watch(
  () => props.wordWrap,
  (v) => {
    if (v != null) wordWrap.value = v;
  },
);

watch(findQuery, (q) => {
  if (findDebounceTimer != null) window.clearTimeout(findDebounceTimer);
  if (!q) {
    debouncedFindQuery.value = '';
    activeMatchIndex.value = -1;
    return;
  }
  const rowCount = diffResult.value?.rows.length ?? 0;
  const delay = rowCount > 5000 ? 150 : 60;
  findDebounceTimer = window.setTimeout(() => {
    debouncedFindQuery.value = q;
  }, delay);
});

const lastLoadedLeftEncoding = ref('UTF-8');
const lastLoadedRightEncoding = ref('UTF-8');

async function confirmDiscardSideDirty(side: 'left' | 'right' | 'both'): Promise<boolean> {
  const dirty =
    side === 'left'
      ? leftDirty.value
      : side === 'right'
        ? rightDirty.value
        : leftDirty.value || rightDirty.value;
  if (!dirty) return true;
  const label =
    side === 'left'
      ? tr('左侧', 'Left')
      : side === 'right'
        ? tr('右侧', 'Right')
        : tr('当前', 'current');
  return appConfirm(
    t('msg.text.unsavedEditsDiscard', { label }),
    {
      title: tr('丢弃未保存修改', 'Discard Unsaved Edits'),
      danger: true,
    },
  );
}

async function onEncodingChange(side: 'left' | 'right') {
  const path = (side === 'left' ? leftPathInput.value : rightPathInput.value).trim();
  if (!path) {
    if (side === 'left') leftDirty.value = true;
    else rightDirty.value = true;
    return;
  }
  if (!(await confirmDiscardSideDirty(side))) {
    if (side === 'left') leftEncoding.value = lastLoadedLeftEncoding.value;
    else rightEncoding.value = lastLoadedRightEncoding.value;
    return;
  }
  await loadSide(side, side === 'left' ? leftEncoding.value : rightEncoding.value);
}

function onEolChange(side: 'left' | 'right') {
  if (side === 'left' && !leftLocked.value) leftDirty.value = true;
  if (side === 'right' && !rightLocked.value) rightDirty.value = true;
}

let rawLeftUndoCaptured = false;
let rawRightUndoCaptured = false;

function onRawInput(side: 'left' | 'right') {
  if (side === 'left') {
    if (leftLocked.value) return;
    if (!rawLeftUndoCaptured) {
      pushUndo();
      rawLeftUndoCaptured = true;
    }
    leftDirty.value = true;
  } else {
    if (rightLocked.value) return;
    if (!rawRightUndoCaptured) {
      pushUndo();
      rawRightUndoCaptured = true;
    }
    rightDirty.value = true;
  }
  if (isSingleFileMode.value) {
    emitSingleFileStatus();
    return;
  }
  scheduleRecompute();
}

function emitSingleFileStatus() {
  if (!isSingleFileMode.value) return;
  emit(
    'status',
    `${tr('单文件编辑', 'Text Edit')} · ${leftLineTotal.value} ${tr('行', 'lines')} · ${leftEncoding.value} · ${leftEol.value} · ${leftLang.value}`,
  );
}

watch(
  isSingleFileMode,
  (single) => {
    if (single) {
      replaceTargetSide.value = 'left';
      multiCursorSide.value = 'left';
      gotoSide.value = 'left';
      showPdfVisual.value = false;
      showMarkdownPreview.value = false;
      emitSingleFileStatus();
    } else {
      void computeDiff();
    }
  },
);

watch([leftEncoding, leftEol, leftLang], () => {
  if (isSingleFileMode.value) emitSingleFileStatus();
});

watch(
  () => [props.leftPath, props.rightPath],
  async ([nextLeft, nextRight]) => {
    const l = (nextLeft ?? '').trim();
    const r = (nextRight ?? '').trim();
    const willLoadLeft = Boolean(l && l !== leftPathInput.value.trim());
    const willChangeRight = r !== rightPathInput.value.trim() && (Boolean(r) || Boolean(rightPathInput.value.trim()));
    if (!willLoadLeft && !willChangeRight) return;
    const dirtySide: 'left' | 'right' | 'both' | null =
      willLoadLeft && willChangeRight ? 'both' : willLoadLeft ? 'left' : 'right';
    if (dirtySide && !(await confirmDiscardSideDirty(dirtySide))) return;

    let needLeft = false;
    let needRight = false;
    let clearedRight = false;
    if (willLoadLeft) {
      leftPathInput.value = l;
      needLeft = true;
    }
    if (willChangeRight) {
      if (r) {
        rightPathInput.value = r;
        needRight = true;
      } else if (rightPathInput.value.trim()) {
        rightPathInput.value = '';
        rightText.value = '';
        rightLabel.value = '';
        rightDirty.value = false;
        clearedRight = true;
      }
    }

    if (needLeft && needRight) {
      await Promise.all([loadSide('left', null, true), loadSide('right', null, true)]);
      await computeDiff();
    } else if (needLeft) {
      await loadSide('left', null, true);
      await computeDiff();
    } else if (needRight) {
      await loadSide('right', null, true);
      await computeDiff();
    } else if (clearedRight) {
      await computeDiff();
    }
  },
);

watch(
  () => [props.initialLeftText, props.initialRightText, props.initialLeftLabel, props.initialRightLabel],
  ([lText, rText, lLabel, rLabel]) => {
    let changed = false;
    if (lLabel !== undefined) leftLabel.value = lLabel;
    if (rLabel !== undefined) rightLabel.value = rLabel;
    if (lText !== undefined) {
      if (!(props.leftPath ?? '').trim()) {
        leftPathInput.value = '';
      }
      leftText.value = lText;
      leftLang.value = inferLanguage(leftPathInput.value || leftLabel.value, lText);
      leftDirty.value = false;
      changed = true;
    }
    if (rText !== undefined) {
      if (!(props.rightPath ?? '').trim()) {
        rightPathInput.value = '';
      }
      rightText.value = rText;
      rightLang.value = inferLanguage(rightPathInput.value || rightLabel.value, rText);
      rightDirty.value = false;
      changed = true;
    }
    if (changed) {
      void computeDiff();
    }
  },
);

// Platform external-change auto-refresh contract (#54)
watch(
  () => props.refreshNonce,
  async (n, o) => {
    if (!n || n === o) return;
    const lp = leftPathInput.value.trim();
    const rp = rightPathInput.value.trim();
    if (!lp && !rp) return;

    const changed = props.refreshPaths ?? [];
    const norm = (p: string) => p.replace(/\\/g, '/').toLowerCase();
    const changedSet = changed.length > 0 ? new Set(changed.map(norm)) : null;
    const reloadLeft = Boolean(lp && (!changedSet || changedSet.has(norm(lp))));
    const reloadRight = Boolean(rp && (!changedSet || changedSet.has(norm(rp))));
    if (!reloadLeft && !reloadRight) return;

    const hasUnsaved = (reloadLeft && leftDirty.value) || (reloadRight && rightDirty.value);
    if (hasUnsaved) {
      const confirmMsg =
        t('externalChangedConfirm') !== 'externalChangedConfirm'
          ? t('externalChangedConfirm')
          : tr(
              '文件已在外部修改，是否放弃未保存的编辑并重新载入？',
              'File changed on disk. Discard unsaved edits and reload?',
            );
      if (!(await appConfirm(confirmMsg, { title: tr('外部文件已更改', 'External File Changed'), danger: true }))) {
        const keptMsg =
          t('externalChangedKept') !== 'externalChangedKept'
            ? t('externalChangedKept')
            : tr('已保留你的未保存编辑', 'Kept your unsaved edits');
        emit('notify', keptMsg, 'info');
        return;
      }
    }

    const tasks: Promise<void>[] = [];
    if (reloadLeft) tasks.push(loadSide('left', null, true));
    if (reloadRight) tasks.push(loadSide('right', null, true));
    await Promise.all(tasks);
    await computeDiff();
    const reloadedMsg =
      t('externalReloaded') !== 'externalReloaded'
        ? t('externalReloaded')
        : tr('文件已在外部修改，已刷新', 'File changed on disk — reloaded');
    emit('notify', reloadedMsg, 'info');
  },
);

function inferLanguage(hint: string, content: string): string {
  const fromHint = hint ? detectLanguage(hint) : 'plaintext';
  if (fromHint !== 'plaintext') return fromHint;
  const trimmed = content.trim();
  if (
    trimmed.length <= 64 * 1024 &&
    ((trimmed.startsWith('{') && trimmed.endsWith('}')) ||
      (trimmed.startsWith('[') && trimmed.endsWith(']')))
  ) {
    try {
      JSON.parse(trimmed);
      return 'json';
    } catch {
      // Not valid JSON
    }
  }
  if (trimmed.startsWith('<') && trimmed.endsWith('>')) {
    return 'xml';
  }
  return 'plaintext';
}

// ---------- Structured Formatting & Semantic Sort Helpers ----------

function sortJsonKeysDeep(value: unknown, depth = 0): unknown {
  if (depth > 128) {
    throw new Error(tr('JSON 嵌套层级过深（超过 128 层）', 'JSON nesting depth exceeds 128 levels'));
  }
  if (Array.isArray(value)) return value.map((item) => sortJsonKeysDeep(item, depth + 1));
  if (value !== null && typeof value === 'object') {
    const obj = value as Record<string, unknown>;
    const sorted: Record<string, unknown> = {};
    for (const key of Object.keys(obj).sort()) {
      Object.defineProperty(sorted, key, {
        value: sortJsonKeysDeep(obj[key], depth + 1),
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    return sorted;
  }
  return value;
}

function formatJsonTs(text: string, sortKeys: boolean): string {
  const cleaned = text.replace(/^\uFEFF/, '');
  const parsed: unknown = JSON.parse(cleaned);
  const target = sortKeys ? sortJsonKeysDeep(parsed) : parsed;
  return JSON.stringify(target, null, 2);
}

type XmlTok =
  | { kind: 'open'; raw: string; name: string }
  | { kind: 'close'; raw: string; name: string }
  | { kind: 'self'; raw: string }
  | { kind: 'cdata'; raw: string }
  | { kind: 'special'; raw: string }
  | { kind: 'text'; raw: string };

function tokenizeXmlTs(input: string): XmlTok[] {
  const tokens: XmlTok[] = [];
  const len = input.length;
  let i = 0;

  while (i < len) {
    if (input[i] === '<') {
      if (input.startsWith('<!--', i)) {
        const endIdx = input.indexOf('-->', i + 4);
        if (endIdx < 0) throw new Error(tr('XML 注释未闭合 (<!--)', 'Unclosed XML comment (<!--)'));
        tokens.push({ kind: 'special', raw: input.slice(i, endIdx + 3) });
        i = endIdx + 3;
      } else if (input.startsWith('<![CDATA[', i)) {
        const endIdx = input.indexOf(']]>', i + 9);
        if (endIdx < 0) throw new Error(tr('XML CDATA 段落未闭合', 'Unclosed XML CDATA section'));
        tokens.push({ kind: 'cdata', raw: input.slice(i, endIdx + 3) });
        i = endIdx + 3;
      } else if (input.startsWith('<?', i)) {
        const endIdx = input.indexOf('?>', i + 2);
        if (endIdx < 0) throw new Error(tr('XML 处理指令未闭合 (<?)', 'Unclosed XML processing instruction (<?)'));
        tokens.push({ kind: 'special', raw: input.slice(i, endIdx + 2) });
        i = endIdx + 2;
      } else if (input.startsWith('<!', i)) {
        let j = i + 2;
        let quote: string | null = null;
        let bracketDepth = 0;
        let foundEnd = -1;
        while (j < len) {
          const ch = input[j];
          if (quote) {
            if (ch === quote) quote = null;
          } else if (ch === '"' || ch === "'") {
            quote = ch;
          } else if (ch === '[') {
            bracketDepth += 1;
          } else if (ch === ']') {
            bracketDepth = Math.max(0, bracketDepth - 1);
          } else if (ch === '>' && bracketDepth === 0) {
            foundEnd = j + 1;
            break;
          }
          j += 1;
        }
        if (foundEnd < 0) throw new Error(tr('XML 声明未闭合', 'Unclosed XML declaration'));
        tokens.push({ kind: 'special', raw: input.slice(i, foundEnd) });
        i = foundEnd;
      } else {
        let j = i + 1;
        let quote: string | null = null;
        let foundEnd = -1;
        while (j < len) {
          const ch = input[j];
          if (quote) {
            if (ch === quote) quote = null;
          } else if (ch === '"' || ch === "'") {
            quote = ch;
          } else if (ch === '>') {
            foundEnd = j + 1;
            break;
          }
          j += 1;
        }
        if (foundEnd < 0) throw new Error(tr('XML 标签未闭合', 'Unclosed XML tag'));
        const raw = input.slice(i, foundEnd);
        const inner = raw.slice(1, -1).trim();
        if (inner.startsWith('/')) {
          const name = inner.slice(1).trim().split(/\s+/)[0] ?? '';
          tokens.push({ kind: 'close', raw, name });
        } else if (inner.endsWith('/')) {
          tokens.push({ kind: 'self', raw });
        } else {
          const name = inner.split(/[\s/]+/)[0] ?? '';
          tokens.push({ kind: 'open', raw, name });
        }
        i = foundEnd;
      }
    } else {
      const nextLt = input.indexOf('<', i);
      const end = nextLt < 0 ? len : nextLt;
      const chunk = input.slice(i, end);
      if (chunk.trim().length > 0) {
        tokens.push({ kind: 'text', raw: chunk });
      }
      i = end;
    }
  }
  return tokens;
}

function findMixedCloseTs(tokens: XmlTok[], openIdx: number): number {
  let nest = 0;
  let hasText = false;
  let hasChildTag = false;
  for (let j = openIdx; j < tokens.length; j++) {
    const tok = tokens[j];
    if (tok.kind === 'open') {
      if (nest === 1) hasChildTag = true;
      nest++;
    } else if (tok.kind === 'close') {
      nest = Math.max(0, nest - 1);
      if (nest === 0) return hasText && hasChildTag ? j : -1;
    } else if (tok.kind === 'self') {
      if (nest === 1) hasChildTag = true;
    } else if (tok.kind === 'text' || tok.kind === 'cdata') {
      if (tok.raw.includes('\n')) return -1;
      if (nest === 1) hasText = true;
    } else if (nest === 1) {
      return -1;
    }
  }
  return -1;
}

function formatXmlTs(text: string): string {
  const trimmed = text.replace(/^\uFEFF/, '').trim();
  if (!trimmed) return '';
  if (!trimmed.includes('<')) {
    throw new Error(tr('输入内容不包含有效的 XML 标签', 'Input contains no valid XML tags'));
  }
  const tokens = tokenizeXmlTs(trimmed);
  const lines: string[] = [];
  let depth = 0;
  let idx = 0;

  while (idx < tokens.length) {
    const cur = tokens[idx];
    if (cur.kind === 'open') {
      const next1 = tokens[idx + 1];
      const next2 = tokens[idx + 2];
      if (next1 && next1.kind === 'close' && next1.name === cur.name) {
        lines.push(`${'  '.repeat(depth)}${cur.raw}${next1.raw}`);
        idx += 2;
        continue;
      }
      if (
        next1 &&
        (next1.kind === 'text' || next1.kind === 'cdata') &&
        !next1.raw.includes('\n') &&
        next2 &&
        next2.kind === 'close' &&
        next2.name === cur.name
      ) {
        lines.push(`${'  '.repeat(depth)}${cur.raw}${next1.raw}${next2.raw}`);
        idx += 3;
        continue;
      }
      const mixedClose = findMixedCloseTs(tokens, idx);
      if (mixedClose >= 0) {
        let joined = '  '.repeat(depth);
        for (let k = idx; k <= mixedClose; k++) joined += tokens[k].raw;
        lines.push(joined);
        idx = mixedClose + 1;
        continue;
      }
      lines.push(`${'  '.repeat(depth)}${cur.raw}`);
      depth += 1;
      idx += 1;
    } else if (cur.kind === 'close') {
      depth = Math.max(0, depth - 1);
      lines.push(`${'  '.repeat(depth)}${cur.raw}`);
      idx += 1;
    } else if (cur.kind === 'text') {
      lines.push(`${'  '.repeat(depth)}${cur.raw.trim()}`);
      idx += 1;
    } else {
      lines.push(`${'  '.repeat(depth)}${cur.raw}`);
      idx += 1;
    }
  }
  return lines.join('\n');
}

function sortLinesTs(text: string, deduplicate: boolean): string {
  if (!text) return '';
  const hasTrailingNl = text.endsWith('\n');
  const body = hasTrailingNl ? text.slice(0, -1) : text;
  const lines = body.split('\n').map((l) => l.replace(/\r$/, ''));
  lines.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const finalLines = deduplicate
    ? lines.filter((line, i) => i === 0 || line !== lines[i - 1])
    : lines;
  return finalLines.join('\n') + (hasTrailingNl ? '\n' : '');
}

function trimTrailingWhitespaceTs(text: string): string {
  if (!text) return '';
  return text
    .split('\n')
    .map((line) => {
      if (line.endsWith('\r')) {
        return `${line.slice(0, -1).replace(/[ \t\u00A0\u3000]+$/g, '')}\r`;
      }
      return line.replace(/[ \t\u00A0\u3000]+$/g, '');
    })
    .join('\n');
}

function runTransformOnText(text: string, kind: TransformKind): string {
  switch (kind) {
    case 'json':
      return formatJsonTs(text, false);
    case 'json-sort':
      return formatJsonTs(text, true);
    case 'xml':
      return formatXmlTs(text);
    case 'xml-sort':
      return formatXmlTs(text);
    case 'yaml-sort':
    case 'toml-sort':
    case 'ini-sort': {
      // Pure-TS fallback for Web/HarmonyOS when desktop engine is not active.
      const lines = text.replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n');
      const sections: Array<{ head: string; items: string[] }> = [{ head: '', items: [] }];
      for (const raw of lines) {
        const trimmed = raw.trim();
        if (!trimmed || trimmed.startsWith('#') || trimmed.startsWith(';')) continue;
        if (kind !== 'yaml-sort' && trimmed.startsWith('[') && trimmed.endsWith(']')) {
          sections.push({ head: trimmed, items: [] });
        } else {
          sections[sections.length - 1].items.push(trimmed);
        }
      }
      const root = sections[0];
      const named = sections.slice(1).sort((a, b) => a.head.localeCompare(b.head));
      const all = [...(root.items.length ? [root] : []), ...named];
      return all
        .map((s) => {
          const sorted = [...s.items].sort((a, b) => a.localeCompare(b));
          return s.head ? `${s.head}\n${sorted.join('\n')}` : sorted.join('\n');
        })
        .join('\n\n');
    }
    case 'lines-sort':
      return sortLinesTs(text, false);
    case 'lines-sort-unique':
      return sortLinesTs(text, true);
    case 'lines-reverse': {
      if (!text) return '';
      const hasNl = text.endsWith('\n');
      const body = hasNl ? text.slice(0, -1) : text;
      const lines = body.split('\n').map((l) => l.replace(/\r$/, '')).reverse();
      return lines.join('\n') + (hasNl ? '\n' : '');
    }
    case 'remove-blank-lines': {
      if (!text) return '';
      const hasNl = text.endsWith('\n');
      const lines = text
        .split('\n')
        .map((l) => l.replace(/\r$/, ''))
        .filter((l) => l.trim().length > 0);
      return lines.join('\n') + (hasNl && lines.length > 0 ? '\n' : '');
    }
    case 'trim-trailing':
      return trimTrailingWhitespaceTs(text);
  }
}

function transformLabel(kind: TransformKind): string {
  switch (kind) {
    case 'json':
      return tr('格式化 JSON', 'Format JSON');
    case 'json-sort':
      return tr('JSON 键排序对比', 'Sort JSON Keys');
    case 'xml':
      return tr('格式化 XML', 'Format XML');
    case 'xml-sort':
      return t('fmtXmlSort');
    case 'yaml-sort':
      return t('fmtYamlSort');
    case 'toml-sort':
      return t('fmtTomlSort');
    case 'ini-sort':
      return t('fmtIniSort');
    case 'lines-sort':
      return tr('按行排序', 'Sort Lines');
    case 'lines-sort-unique':
      return tr('按行排序并去重', 'Sort & Deduplicate Lines');
    case 'lines-reverse':
      return t('fmtReverseLines');
    case 'remove-blank-lines':
      return t('fmtRemoveBlanks');
    case 'trim-trailing':
      return tr('去除行尾空白', 'Trim Trailing Whitespace');
  }
}

async function runTransformPreferred(text: string, kind: TransformKind): Promise<string> {
  if (isTauriRuntime()) {
    const sortKeys =
      kind === 'json-sort' ||
      kind === 'xml-sort' ||
      kind === 'yaml-sort' ||
      kind === 'toml-sort' ||
      kind === 'ini-sort' ||
      kind === 'lines-sort-unique';
    return formatStructuredText(text, kind, sortKeys);
  }
  return runTransformOnText(text, kind);
}

function printDiffView() {
  window.print();
}

async function applyTransform(kind: TransformKind) {
  showFormatMenu.value = false;
  const hasLeft = leftText.value.trim().length > 0;
  const hasRight = !isSingleFileMode.value && rightText.value.trim().length > 0;
  if (!hasLeft && !hasRight) {
    emit('notify', tr('请先加载或粘贴需要处理的文本', 'Load or paste text first'), 'info');
    return;
  }

  let nextLeft = leftText.value;
  let nextRight = rightText.value;
  const label = transformLabel(kind);

  if (hasLeft && !leftLocked.value) {
    try {
      nextLeft = await runTransformPreferred(leftText.value, kind);
    } catch (err) {
      emit('notify', t('msg.text.leftTransformFailed', { label, error: String(err) }), 'error');
      return;
    }
  }
  if (hasRight && !rightLocked.value) {
    try {
      nextRight = await runTransformPreferred(rightText.value, kind);
    } catch (err) {
      emit('notify', t('msg.text.rightTransformFailed', { label, error: String(err) }), 'error');
      return;
    }
  }

  if (nextLeft === leftText.value && nextRight === rightText.value) {
    emit('notify', t('msg.text.transformNoChange', { label }), 'info');
    return;
  }

  pushUndo();
  if (nextLeft !== leftText.value) {
    leftText.value = nextLeft;
    leftDirty.value = true;
  }
  if (nextRight !== rightText.value) {
    rightText.value = nextRight;
    rightDirty.value = true;
  }
  if (kind === 'json' || kind === 'json-sort') {
    if (hasLeft) leftLang.value = 'json';
    if (hasRight) rightLang.value = 'json';
  } else if (kind === 'xml' || kind === 'xml-sort') {
    if (hasLeft) leftLang.value = 'xml';
    if (hasRight) rightLang.value = 'xml';
  } else if (kind === 'yaml-sort') {
    if (hasLeft) leftLang.value = 'yaml';
    if (hasRight) rightLang.value = 'yaml';
  } else if (kind === 'toml-sort') {
    if (hasLeft) leftLang.value = 'toml';
    if (hasRight) rightLang.value = 'toml';
  }
  if (kind === 'trim-trailing') {
    recordMacroStepIfActive({ type: 'trimTrailing' });
  } else if (kind === 'lines-sort' || kind === 'lines-sort-unique') {
    recordMacroStepIfActive({ type: 'sortLines', unique: kind === 'lines-sort-unique' });
  }
  if (isSingleFileMode.value) {
    emitSingleFileStatus();
  } else {
    void computeDiff();
  }
  emit('notify', t('msg.text.transformApplied', { label }), 'success');
}

async function applyDedupeLines(side: 'left' | 'right' | 'both') {
  showFormatMenu.value = false;
  if (computing.value) return;

  const targetLeft = side === 'left' || side === 'both';
  const targetRight = !isSingleFileMode.value && (side === 'right' || side === 'both');

  if (side === 'left' && !guardWritable('left')) return;
  if (side === 'right' && !guardWritable('right')) return;
  if (side === 'both' && leftLocked.value && rightLocked.value) {
    guardWritable('left');
    return;
  }

  const canProcessLeft = targetLeft && !leftLocked.value && leftText.value.length > 0;
  const canProcessRight = targetRight && !rightLocked.value && rightText.value.length > 0;
  if (!canProcessLeft && !canProcessRight) {
    emit('notify', tr('请先加载或粘贴需要处理的文本', 'Load or paste text first'), 'info');
    return;
  }

  let nextLeft = leftText.value;
  let nextRight = rightText.value;
  let removedCount = 0;

  try {
    if (canProcessLeft) {
      const before = countLines(leftText.value);
      nextLeft = await dedupeTextLines(leftText.value, dedupeCaseInsensitive.value, true);
      if (nextLeft !== leftText.value) {
        removedCount += Math.max(0, before - countLines(nextLeft));
      }
    }
    if (canProcessRight) {
      const before = countLines(rightText.value);
      nextRight = await dedupeTextLines(rightText.value, dedupeCaseInsensitive.value, true);
      if (nextRight !== rightText.value) {
        removedCount += Math.max(0, before - countLines(nextRight));
      }
    }
  } catch (err) {
    emit('notify', localizeDisplayText(err instanceof Error ? err.message : String(err)), 'error');
    return;
  }

  if (nextLeft === leftText.value && nextRight === rightText.value) {
    emit('notify', tr('未发现重复行，无需去重', 'No duplicate lines found'), 'info');
    return;
  }

  pushUndo();
  cancelInlineEdit();
  if (nextLeft !== leftText.value) {
    leftText.value = nextLeft;
    leftDirty.value = true;
  }
  if (nextRight !== rightText.value) {
    rightText.value = nextRight;
    rightDirty.value = true;
  }
  if (isSingleFileMode.value) {
    emitSingleFileStatus();
  } else {
    void computeDiff();
  }
  emit(
    'notify',
    removedCount > 0
      ? `${tr('已完成按行去重', 'Deduplicated lines')} (-${removedCount})`
      : tr('已完成按行去重', 'Deduplicated lines'),
    'success',
  );
}

function buildEffectiveDiffOptions(): ExtendedDiffOptions {
  const cols = parsedIgnoreColumns.value;
  return {
    ...diffOptions.value,
    unimportantRegexes: unimportantRegexInput.value
      .split('\n')
      .map((s) => s.trim())
      .filter(Boolean),
    replacements: replacementRules.value.length > 0 ? replacementRules.value : undefined,
    ...(cols.length > 0 ? { ignoreColumns: cols } : {}),
    ...(ignoreDelimitedRules.value.length > 0
      ? { ignoreDelimited: ignoreDelimitedRules.value.map((d) => ({ ...d })) }
      : {}),
    ...(ignoredLeftLines.value.length > 0 ? { ignoredLeftLines: [...ignoredLeftLines.value] } : {}),
    ...(ignoredRightLines.value.length > 0 ? { ignoredRightLines: [...ignoredRightLines.value] } : {}),
  };
}

// ---------- Diff Computation & File I/O ----------

let recomputeTimer: number | null = null;
function scheduleRecompute() {
  if (isSingleFileMode.value) {
    emitSingleFileStatus();
    return;
  }
  if (recomputeTimer != null) window.clearTimeout(recomputeTimer);
  const totalLines = leftLineTotal.value + rightLineTotal.value;
  const delay = totalLines > 10_000 ? 360 : 140;
  recomputeTimer = window.setTimeout(() => {
    void computeDiff();
  }, delay);
}

function onRuleChange() {
  emitDefaultOptions();
  void computeDiff();
}

async function computeDiff() {
  if (isSingleFileMode.value) {
    emitSingleFileStatus();
    return;
  }
  const seq = ++diffSeq;
  computing.value = true;
  diffError.value = null;
  const opts = buildEffectiveDiffOptions();
  try {
    const rawRes =
      !chunkModeActive.value && manualAlignAnchors.value.length > 0
        ? await computeAnchoredDiff(
            leftText.value,
            rightText.value,
            manualAlignAnchors.value,
            { ...opts, ignoredLeftLines: undefined, ignoredRightLines: undefined },
            diffTexts,
          )
        : await diffTexts(leftText.value, rightText.value, opts);
    if (seq !== diffSeq) return;
    if (
      !chunkModeActive.value &&
      manualAlignAnchors.value.length > 0 &&
      manualIgnoreCount.value > 0
    ) {
      const lSet = new Set(ignoredLeftLines.value);
      const rSet = new Set(ignoredRightLines.value);
      for (const row of rawRes.rows) {
        if (
          row.kind !== 'equal' &&
          ((row.leftLineNo != null && lSet.has(row.leftLineNo)) ||
            (row.rightLineNo != null && rSet.has(row.rightLineNo)))
        ) {
          row.kind = 'unimportant';
          row.manuallyIgnored = true;
          row.hunkId = null;
          row.leftSpans = null;
          row.rightSpans = null;
        }
      }
      rawRes.hunks = rawRes.hunks.filter((h) => {
        for (let ri = h.startRow; ri <= h.endRow && ri < rawRes.rows.length; ri++) {
          if (rawRes.rows[ri].kind !== 'equal' && rawRes.rows[ri].kind !== 'unimportant') {
            return true;
          }
        }
        return false;
      });
      rawRes.stats.totalHunks = rawRes.hunks.length;
    }
    const res = annotateMovedBlocks(rawRes, opts);
    if (chunkModeActive.value && (chunkLeftStartLine.value > 1 || chunkRightStartLine.value > 1)) {
      const lOff = chunkLeftStartLine.value - 1;
      const rOff = chunkRightStartLine.value - 1;
      for (const row of res.rows) {
        if (row.leftLineNo != null) row.leftLineNo += lOff;
        if (row.rightLineNo != null) row.rightLineNo += rOff;
      }
      for (const h of res.hunks) {
        h.leftStartLine += lOff;
        h.rightStartLine += rOff;
      }
    }
    diffResult.value = res;

    // Update code-fold aligned line links
    const foldLinks: FoldLineLink[] = [];
    for (const r of res.rows) {
      if (r.leftLineNo != null && r.rightLineNo != null) {
        foldLinks.push({ leftLine: r.leftLineNo, rightLine: r.rightLineNo });
      }
    }
    codeFold.setLineLinks(foldLinks);

    // Prune bookmarks referencing line numbers past EOF
    const maxL = leftLineTotal.value;
    const maxR = rightLineTotal.value;
    for (const ln of textBookmarks.leftBookmarks.value) {
      if (ln < 1 || ln > maxL) textBookmarks.removeBookmark('left', ln);
    }
    for (const ln of textBookmarks.rightBookmarks.value) {
      if (ln < 1 || ln > maxR) textBookmarks.removeBookmark('right', ln);
    }

    if (showSemanticOutline.value) {
      void refreshSemanticOutline();
    }
    if (showTwoWayMerge.value) {
      twoWayRefreshNonce.value++;
    }

    if (activeRowIndex.value >= res.rows.length && res.rows.length > 0) {
      activeRowIndex.value = res.rows.length - 1;
    } else if (res.rows.length === 0) {
      activeRowIndex.value = 0;
    }
    const s = res.stats;
    const movedSuffix =
      (res.movedBlocks?.length ?? 0) > 0
        ? t('msg.text.movedSuffix', { count: res.movedBlocks!.length })
        : '';
    emit(
      'status',
      t('msg.text.compareStatus', {
        hunks: s.totalHunks,
        changed: s.changedLines,
        leftOnly: s.leftOnlyLines,
        rightOnly: s.rightOnlyLines,
        same: s.sameLines,
        movedSuffix,
      }),
    );
    await nextTick();
    vList.rebuild(false);
    await nextTick();
    vList.measureNow();
    scheduleRibbonUpdate();
  } catch (err) {
    if (seq !== diffSeq) return;
    diffError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    if (seq === diffSeq) computing.value = false;
  }
}

function buildLargeTextWindowEdits(
  origLines: string[],
  currentText: string,
  windowStartLine: number,
): LargeTextLineEdit[] {
  const curLines = currentText === '' ? [] : currentText.split('\n');
  if (origLines.length === curLines.length) {
    const edits: LargeTextLineEdit[] = [];
    let i = 0;
    while (i < origLines.length) {
      if (origLines[i] === curLines[i]) {
        i++;
        continue;
      }
      const start = i;
      while (i < origLines.length && origLines[i] !== curLines[i]) i++;
      edits.push({
        startLine: windowStartLine + start,
        endLine: windowStartLine + i,
        newLines: curLines.slice(start, i),
      });
    }
    return edits;
  }
  let p = 0;
  const minLen = Math.min(origLines.length, curLines.length);
  while (p < minLen && origLines[p] === curLines[p]) p++;
  let s = 0;
  while (
    s < origLines.length - p &&
    s < curLines.length - p &&
    origLines[origLines.length - 1 - s] === curLines[curLines.length - 1 - s]
  ) {
    s++;
  }
  const origEnd = origLines.length - s;
  const newSlice = curLines.slice(p, curLines.length - s);
  if (p === origEnd && newSlice.length === 0) return [];
  return [
    {
      startLine: windowStartLine + p,
      endLine: windowStartLine + origEnd,
      newLines: newSlice,
    },
  ];
}

const chunkPendingEditCount = computed<number>(() => {
  if (!chunkModeActive.value) return 0;
  let total = 0;
  if (leftDirty.value) {
    const edits = buildLargeTextWindowEdits(
      chunkOrigLeftLines.value,
      leftText.value,
      chunkLeftStartLine.value,
    );
    total += Math.max(edits.length, chunkEditedLeftMap.value.size);
  }
  if (rightDirty.value) {
    const edits = buildLargeTextWindowEdits(
      chunkOrigRightLines.value,
      rightText.value,
      chunkRightStartLine.value,
    );
    total += Math.max(edits.length, chunkEditedRightMap.value.size);
  }
  return total;
});

async function loadLargeChunkWindow(targetWindow: number, skipDirtyConfirm = false) {
  const lp = leftPathInput.value.trim();
  const rp = rightPathInput.value.trim();
  if (!lp || !rp || !isTauriRuntime()) return;
  if (!skipDirtyConfirm && chunkModeActive.value && (leftDirty.value || rightDirty.value)) {
    if (!(await confirmDiscardSideDirty('both'))) return;
  }
  try {
    const win = await readLargeTextWindow(lp, rp, Math.max(0, targetWindow), chunkLinesPerWindow.value);
    chunkModeActive.value = true;
    chunkWindowIndex.value = win.windowIndex;
    chunkTotalWindows.value = win.totalWindows;
    chunkLinesPerWindow.value = win.linesPerWindow;
    chunkLeftStartLine.value = win.leftStartLine;
    chunkRightStartLine.value = win.rightStartLine;
    chunkResyncDeltaLines.value = win.resyncDeltaLines ?? 0;
    chunkJumpInput.value = String(win.windowIndex + 1);

    leftText.value = win.leftContent;
    rightText.value = win.rightContent;
    chunkOrigLeftLines.value = win.leftContent === '' ? [] : win.leftContent.split('\n');
    chunkOrigRightLines.value = win.rightContent === '' ? [] : win.rightContent.split('\n');
    chunkEditedLeftMap.value = new Map();
    chunkEditedRightMap.value = new Map();
    leftSourceFormat.value = '';
    rightSourceFormat.value = '';
    leftExtractionNote.value = '';
    rightExtractionNote.value = '';
    leftConvertedByRule.value = '';
    rightConvertedByRule.value = '';
    leftReadOnlyDoc.value = isVirtualReadOnlyPath(lp) || lp.startsWith('remote://');
    rightReadOnlyDoc.value = isVirtualReadOnlyPath(rp) || rp.startsWith('remote://');
    leftLocked.value = leftReadOnlyDoc.value;
    rightLocked.value = rightReadOnlyDoc.value;
    leftEncoding.value = win.leftMeta.hasBom && win.leftMeta.encoding === 'UTF-8' ? 'UTF-8 BOM' : win.leftMeta.encoding;
    rightEncoding.value = win.rightMeta.hasBom && win.rightMeta.encoding === 'UTF-8' ? 'UTF-8 BOM' : win.rightMeta.encoding;
    leftEol.value = win.leftMeta.lineEnding === 'MIXED' ? 'LF' : win.leftMeta.lineEnding;
    rightEol.value = win.rightMeta.lineEnding === 'MIXED' ? 'LF' : win.rightMeta.lineEnding;
    leftLang.value = win.leftMeta.language;
    rightLang.value = win.rightMeta.language;
    leftDirty.value = false;
    rightDirty.value = false;

    await computeDiff();
    if (scrollContainer.value) scrollContainer.value.scrollTop = 0;
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function saveLargeWindowSide(side: 'left' | 'right' | 'both') {
  if (!chunkModeActive.value || chunkSaving.value) return;
  const saveLeft = (side === 'left' || side === 'both') && leftDirty.value;
  const saveRight = (side === 'right' || side === 'both') && rightDirty.value;
  if (!saveLeft && !saveRight) return;

  chunkSaving.value = true;
  try {
    let totalApplied = 0;
    let savedNames: string[] = [];
    if (saveLeft) {
      const lp = leftPathInput.value.trim();
      const edits = buildLargeTextWindowEdits(
        chunkOrigLeftLines.value,
        leftText.value,
        chunkLeftStartLine.value,
      );
      if (edits.length > 0) {
        const enc = leftEncoding.value === 'UTF-8 BOM' ? 'UTF-8' : leftEncoding.value;
        const summary = await applyLargeTextWindowEdits(lp, edits, enc || null);
        totalApplied += summary.editsApplied;
        savedNames.push(basename(summary.path || lp));
      }
      leftDirty.value = false;
      chunkEditedLeftMap.value = new Map();
    }
    if (saveRight) {
      const rp = rightPathInput.value.trim();
      const edits = buildLargeTextWindowEdits(
        chunkOrigRightLines.value,
        rightText.value,
        chunkRightStartLine.value,
      );
      if (edits.length > 0) {
        const enc = rightEncoding.value === 'UTF-8 BOM' ? 'UTF-8' : rightEncoding.value;
        const summary = await applyLargeTextWindowEdits(rp, edits, enc || null);
        totalApplied += summary.editsApplied;
        savedNames.push(basename(summary.path || rp));
      }
      rightDirty.value = false;
      chunkEditedRightMap.value = new Map();
    }

    if (!leftDirty.value && !rightDirty.value) {
      await loadLargeChunkWindow(chunkWindowIndex.value, true);
    } else {
      const lp = leftPathInput.value.trim();
      const rp = rightPathInput.value.trim();
      const win = await readLargeTextWindow(lp, rp, chunkWindowIndex.value, chunkLinesPerWindow.value);
      chunkTotalWindows.value = win.totalWindows;
      chunkResyncDeltaLines.value = win.resyncDeltaLines ?? 0;
      if (saveLeft) {
        chunkLeftStartLine.value = win.leftStartLine;
        leftText.value = win.leftContent;
        chunkOrigLeftLines.value = win.leftContent === '' ? [] : win.leftContent.split('\n');
      }
      if (saveRight) {
        chunkRightStartLine.value = win.rightStartLine;
        rightText.value = win.rightContent;
        chunkOrigRightLines.value = win.rightContent === '' ? [] : win.rightContent.split('\n');
      }
      await computeDiff();
    }

    emit(
      'notify',
      `${tr('已流式写回大文件修改', 'Saved large-file window edits')}: ${savedNames.join(', ')} (${totalApplied})`,
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    chunkSaving.value = false;
  }
}

async function jumpToNextLargeDiffWindow() {
  const lp = leftPathInput.value.trim();
  const rp = rightPathInput.value.trim();
  if (!lp || !rp || chunkScanningNext.value) return;
  chunkScanningNext.value = true;
  try {
    const nextIdx = await findNextLargeTextDiffWindow(lp, rp, chunkWindowIndex.value, chunkLinesPerWindow.value);
    if (nextIdx === null) {
      emit('notify', t('largeChunkNoMoreDiff'), 'info');
    } else {
      await loadLargeChunkWindow(nextIdx);
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    chunkScanningNext.value = false;
  }
}

async function handleJumpChunkSubmit() {
  const num = Number.parseInt(chunkJumpInput.value, 10);
  if (Number.isNaN(num)) return;
  const clamped = Math.max(1, Math.min(chunkTotalWindows.value, num));
  await loadLargeChunkWindow(clamped - 1);
}

async function runLargeTextSearch() {
  const query = largeSearchQuery.value.trim();
  const targetPath = (largeSearchSide.value === 'left' ? leftPathInput.value : rightPathInput.value).trim();
  if (!query || !targetPath || largeSearchRunning.value) return;
  if (largeSearchRegex.value) {
    if (isPotentiallyUnsafeRegex(query)) {
      emit('notify', t('findInvalidRegex'), 'error');
      return;
    }
    try {
      new RegExp(query);
    } catch {
      emit('notify', t('findInvalidRegex'), 'error');
      return;
    }
  }
  largeSearchRunning.value = true;
  try {
    const enc = largeSearchSide.value === 'left' ? leftEncoding.value : rightEncoding.value;
    const res = await searchLargeTextFile(targetPath, query, {
      caseSensitive: findCaseSensitive.value,
      isRegex: largeSearchRegex.value,
      startLine: 1,
      maxMatches: 100,
      encodingOverride: enc || null,
    });
    largeSearchMatches.value = res.matches;
    largeSearchTruncated.value = res.truncated;
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    largeSearchRunning.value = false;
  }
}

async function jumpToLargeSearchMatch(match: LargeTextSearchMatch) {
  await loadLargeChunkWindow(match.windowIndex);
  await nextTick();
  jumpToLineForSide(largeSearchSide.value, match.lineNumber);
}

async function runLargeExportPatch() {
  const lp = leftPathInput.value.trim();
  const rp = rightPathInput.value.trim();
  if (!lp || !rp || largePatchExporting.value) return;
  const target = await saveFileDialog(
    t('text.adv.largeExportPatch'),
    `large-diff-${Date.now()}.patch`,
    'Patch File',
    ['patch', 'diff'],
  );
  if (!target) return;
  largePatchExporting.value = true;
  try {
    const summary = await exportLargeTextPatch(lp, rp, target);
    emit(
      'notify',
      `${t('exportPatch')}: ${summary.outputPath} (${summary.hunksWritten}, +${summary.linesAdded}/-${summary.linesRemoved})`,
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    largePatchExporting.value = false;
  }
}

async function loadSide(
  side: 'left' | 'right',
  encodingOverride?: string | null,
  skipPostActions = false,
) {
  const path = (side === 'left' ? leftPathInput.value : rightPathInput.value).trim();
  if (!path) return;
  try {
    const fileSize = await getHarmonyFileSize(path);
    if (fileSize !== null) {
      const sizeMb = (fileSize / (1024 * 1024)).toFixed(1);
      if (fileSize > 64 * 1024 * 1024) {
        const openHex = await appConfirm(
          t('msg.text.fileTooLargeHexPrompt', { name: basename(path), sizeMb }),
          {
            title: tr('文件过大', 'File Too Large'),
            confirmText: tr('用十六进制对比打开', 'Open in Hex Compare'),
          },
        );
        if (openHex) {
          emit('open-tab', 'hexCompare', leftPathInput.value.trim(), rightPathInput.value.trim());
        }
        return;
      }
      if (fileSize > 20 * 1024 * 1024) {
        const proceed = await appConfirm(
          t('msg.text.fileLargeSlowPrompt', { name: basename(path), sizeMb }),
          {
            title: tr('大文本文件提示', 'Large Text File'),
            confirmText: tr('继续打开', 'Continue'),
          },
        );
        if (!proceed) return;
      }
    }
    let doc;
    let pdfPwd: string | null = null;
    let archivePwd: string | null =
      path.includes('!/')
        ? ((side === 'left' ? leftArchivePassword.value : rightArchivePassword.value) || null)
        : null;
    const useRichExtract = includeRichDocFormat.value && isOfficeDocSide(path, '');
    const extractOpts = useRichExtract
      ? { includeFormatting: true, includeMediaManifest: true }
      : null;
    for (let attempt = 0; attempt < 3; attempt++) {
      try {
        doc = archivePwd
          ? await readTextFile(path, {
              encodingOverride: encodingOverride ?? null,
              pdfPassword: pdfPwd,
              archivePassword: archivePwd,
              ...(extractOpts ?? {}),
            })
          : await readTextFile(path, encodingOverride, pdfPwd, extractOpts);
        break;
      } catch (readErr) {
        const msg = String(readErr);
        if (
          isTauriRuntime() &&
          (msg.includes('超过文本对比上限') || msg.includes('exceeds') || msg.includes('FileTooLarge')) &&
          leftPathInput.value.trim() &&
          rightPathInput.value.trim()
        ) {
          await loadLargeChunkWindow(0);
          return;
        }
        if (msg.includes('[CLEARDIFF_PDF_ENCRYPTED]')) {
          const entered = await appPrompt(
            attempt === 0
              ? t('msg.text.pdfPasswordPrompt', { name: basename(path) })
              : t('msg.text.pdfPasswordRetry', { name: basename(path) }),
            {
              title: tr('输入 PDF 解密密码', 'Encrypted PDF Password'),
              placeholder: tr('请输入 PDF 密码', 'Enter PDF password'),
              confirmText: tr('解密并打开', 'Unlock & Open'),
            },
          );
          if (entered === null) return;
          pdfPwd = entered;
          continue;
        }
        if (path.includes('!/') && /password|encrypted|加密|密码/i.test(msg)) {
          const entered = await appPrompt(
            attempt === 0
              ? tr('该压缩包受密码保护，请输入解压密码：', 'This archive is password-protected. Enter archive password:')
              : tr('密码不正确，请重新输入压缩包密码：', 'Incorrect password. Please re-enter archive password:'),
            {
              title: tr('输入压缩包解密密码', 'Encrypted Archive Password'),
              placeholder: tr('请输入压缩包密码', 'Enter archive password'),
              confirmText: tr('解密并打开', 'Unlock & Open'),
            },
          );
          if (entered === null) return;
          archivePwd = entered;
          continue;
        }
        throw readErr;
      }
    }
    if (!doc) return;
    chunkModeActive.value = false;
    chunkWindowIndex.value = 0;
    chunkTotalWindows.value = 1;
    chunkLeftStartLine.value = 1;
    chunkRightStartLine.value = 1;
    chunkResyncDeltaLines.value = 0;
    showLargeSearch.value = false;
    largeSearchMatches.value = [];
    if (side === 'left') {
      leftText.value = doc.content;
      leftSourceFormat.value = doc.sourceFormat || '';
      leftExtractionNote.value = doc.extractionNote || '';
      leftConvertedByRule.value = doc.convertedByRule || '';
      leftReadOnlyDoc.value = Boolean(doc.readOnly);
      leftPdfPassword.value = isPdfSide(path, leftSourceFormat.value) ? (pdfPwd ?? '') : '';
      leftArchivePassword.value = path.includes('!/') ? (archivePwd ?? '') : '';
      leftLocked.value = Boolean(doc.readOnly || doc.sourceFormat);
      leftEncoding.value = doc.hasBom && doc.encoding === 'UTF-8' ? 'UTF-8 BOM' : doc.encoding;
      lastLoadedLeftEncoding.value = leftEncoding.value;
      leftEol.value = doc.lineEnding === 'MIXED' ? 'LF' : doc.lineEnding;
      leftBom.value = doc.hasBom;
      leftLang.value = doc.language;
      leftLabel.value = '';
      leftDirty.value = false;
    } else {
      rightText.value = doc.content;
      rightSourceFormat.value = doc.sourceFormat || '';
      rightExtractionNote.value = doc.extractionNote || '';
      rightConvertedByRule.value = doc.convertedByRule || '';
      rightReadOnlyDoc.value = Boolean(doc.readOnly);
      rightPdfPassword.value = isPdfSide(path, rightSourceFormat.value) ? (pdfPwd ?? '') : '';
      rightArchivePassword.value = path.includes('!/') ? (archivePwd ?? '') : '';
      rightLocked.value = Boolean(doc.readOnly || doc.sourceFormat);
      rightEncoding.value = doc.hasBom && doc.encoding === 'UTF-8' ? 'UTF-8 BOM' : doc.encoding;
      lastLoadedRightEncoding.value = rightEncoding.value;
      rightEol.value = doc.lineEnding === 'MIXED' ? 'LF' : doc.lineEnding;
      rightBom.value = doc.hasBom;
      rightLang.value = doc.language;
      rightLabel.value = '';
      rightDirty.value = false;
    }
    if (!skipPostActions) {
      emit('update-paths', leftPathInput.value, rightPathInput.value);
      await computeDiff();
      checkRecoverableDraft();
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function loadBoth() {
  if (props.leftPath && !leftPathInput.value.trim()) {
    leftPathInput.value = props.leftPath;
  }
  if (props.rightPath && !rightPathInput.value.trim()) {
    rightPathInput.value = props.rightPath;
  }

  const hasInlineLeft = props.initialLeftText !== undefined;
  const hasInlineRight = props.initialRightText !== undefined;
  const tasks: Promise<void>[] = [];

  if (hasInlineLeft) {
    leftText.value = props.initialLeftText ?? '';
    leftLabel.value = props.initialLeftLabel ?? leftLabel.value;
    leftLang.value = inferLanguage(leftPathInput.value || leftLabel.value, leftText.value);
    leftDirty.value = false;
  } else if (leftPathInput.value.trim()) {
    tasks.push(loadSide('left', null, true));
  }

  if (hasInlineRight) {
    rightText.value = props.initialRightText ?? '';
    rightLabel.value = props.initialRightLabel ?? rightLabel.value;
    rightLang.value = inferLanguage(rightPathInput.value || rightLabel.value, rightText.value);
    rightDirty.value = false;
  } else if (rightPathInput.value.trim()) {
    tasks.push(loadSide('right', null, true));
  }

  if (tasks.length > 0) {
    await Promise.all(tasks);
  }
  await computeDiff();
  checkRecoverableDraft();
}

// ---------- Unsaved Draft Auto-Recovery ----------
const pendingDraft = ref<TextCompareDraftSnapshot | null>(null);
let pendingDraftKey: string | null = null;
let draftSaveTimer: number | null = null;
/** Key under which THIS view last stored a draft (so it can be moved/cleared when paths change). */
let lastSavedDraftKey: string | null = null;
let draftTooLargeNotified = false;

function currentDraftKey(): string | null {
  return makeDraftKey('textCompare', leftPathInput.value, rightPathInput.value);
}

function clearOwnDraft() {
  if (lastSavedDraftKey) clearDraftSnapshot(lastSavedDraftKey);
  lastSavedDraftKey = null;
}

function flushDraftNow() {
  if (draftSaveTimer !== null) {
    window.clearTimeout(draftSaveTimer);
    draftSaveTimer = null;
  }
  const key = currentDraftKey();
  if (lastSavedDraftKey && lastSavedDraftKey !== key) clearOwnDraft();
  if (!key) return;
  if (!leftDirty.value && !rightDirty.value) {
    if (!pendingDraft.value) clearOwnDraft();
    return;
  }
  // Persist only the dirty side(s) to stay well within the per-draft budget
  const lt = leftDirty.value ? leftText.value : '';
  const rt = rightDirty.value ? rightText.value : '';
  if (lt.length + rt.length > MAX_DRAFT_TEXT_CHARS) {
    clearDraftSnapshot(key);
    lastSavedDraftKey = null;
    if (!draftTooLargeNotified) {
      draftTooLargeNotified = true;
      emit(
        'notify',
        tr('内容较大，已暂停自动草稿保护，请及时保存', 'Content is large — auto draft protection paused, please save regularly'),
        'info',
      );
    }
    return;
  }
  if (
    saveDraftSnapshot<TextCompareDraftSnapshot>(key, {
      leftText: lt,
      rightText: rt,
      leftDirty: leftDirty.value,
      rightDirty: rightDirty.value,
      savedAt: Date.now(),
    })
  ) {
    lastSavedDraftKey = key;
  }
}

function scheduleDraftSave() {
  if (draftSaveTimer !== null) {
    window.clearTimeout(draftSaveTimer);
    draftSaveTimer = null;
  }
  if (!leftDirty.value && !rightDirty.value) {
    if (!pendingDraft.value) clearOwnDraft();
    return;
  }
  draftSaveTimer = window.setTimeout(() => {
    draftSaveTimer = null;
    flushDraftNow();
  }, 1200);
}

function checkRecoverableDraft() {
  if (leftDirty.value || rightDirty.value) {
    pendingDraft.value = null;
    pendingDraftKey = null;
    return;
  }
  const key = currentDraftKey();
  if (!key) {
    pendingDraft.value = null;
    pendingDraftKey = null;
    return;
  }
  const draft = loadDraftSnapshot<TextCompareDraftSnapshot>(key);
  if (!draft) {
    pendingDraft.value = null;
    pendingDraftKey = null;
    return;
  }
  const leftChanged = draft.leftDirty && draft.leftText !== leftText.value;
  const rightChanged = draft.rightDirty && draft.rightText !== rightText.value;
  if (!leftChanged && !rightChanged) {
    clearDraftSnapshot(key);
    pendingDraft.value = null;
    pendingDraftKey = null;
    return;
  }
  pendingDraftKey = key;
  pendingDraft.value = draft;
}

async function restorePendingDraft() {
  const key = currentDraftKey();
  // Re-read from storage so we never restore an outdated in-memory copy
  const draft = (key ? loadDraftSnapshot<TextCompareDraftSnapshot>(key) : null) ?? pendingDraft.value;
  pendingDraft.value = null;
  if (!draft) return;
  pushUndo();
  if (draft.leftDirty) {
    leftText.value = draft.leftText;
    leftDirty.value = true;
  }
  if (draft.rightDirty) {
    rightText.value = draft.rightText;
    rightDirty.value = true;
  }
  if (key) lastSavedDraftKey = key;
  await computeDiff();
  emit('notify', tr('已恢复上次未保存的草稿', 'Restored previous unsaved draft'), 'success');
}

function discardPendingDraft() {
  const key = currentDraftKey();
  pendingDraft.value = null;
  if (key) clearDraftSnapshot(key);
  emit('notify', tr('已丢弃未保存草稿', 'Discarded unsaved draft'), 'info');
}

watch([leftText, rightText, leftDirty, rightDirty], () => {
  // Editing while the recovery banner is shown means the user chose to continue with the current text
  if (pendingDraft.value && (leftDirty.value || rightDirty.value)) pendingDraft.value = null;
  scheduleDraftSave();
});

// When the file pair changes (browse / swap / clear / typed path), drop the draft bound to the old pair
watch([leftPathInput, rightPathInput], () => {
  const key = currentDraftKey();
  if (lastSavedDraftKey && lastSavedDraftKey !== key) {
    clearOwnDraft();
    if (leftDirty.value || rightDirty.value) scheduleDraftSave();
  }
  if (pendingDraft.value && key !== pendingDraftKey) {
    pendingDraft.value = null;
    pendingDraftKey = null;
  }
});

const TEXT_AND_DOC_PICKER_EXTENSIONS = [
  'txt', 'md', 'markdown', 'log', 'csv', 'tsv', 'json', 'jsonc', 'json5', 'yaml', 'yml', 'toml',
  'ini', 'conf', 'cfg', 'env', 'properties', 'xml', 'html', 'htm', 'css', 'scss', 'less', 'svg',
  'js', 'mjs', 'cjs', 'jsx', 'ts', 'mts', 'cts', 'tsx', 'vue', 'svelte', 'py', 'rs', 'go', 'java',
  'kt', 'kts', 'swift', 'dart', 'php', 'rb', 'lua', 'cs', 'c', 'cpp', 'cc', 'h', 'hpp', 'sql',
  'sh', 'bash', 'ps1', 'bat', 'cmd', 'tf', 'tfvars', 'hcl', 'proto', 'graphql', 'gql', 'patch',
  'diff', 'docx', 'doc', 'pptx', 'ppt', 'odt', 'odp', 'rtf', 'pdf', 'ofd', 'epub',
];

async function browseSide(side: 'left' | 'right') {
  if (!(await confirmDiscardSideDirty(side))) return;
  const picked = await pickFile(
    side === 'left' ? tr('选择左侧文件', 'Select Left File') : tr('选择右侧文件', 'Select Right File'),
    tr('文本、代码与文档 (含 OFD/EPUB)', 'Text, Code & Documents (incl. OFD/EPUB)'),
    TEXT_AND_DOC_PICKER_EXTENSIONS,
  );
  if (!picked) return;
  if (side === 'left') {
    leftPathInput.value = picked;
    leftLabel.value = '';
    leftLang.value = detectLanguage(picked);
    await loadSide('left');
  } else {
    rightPathInput.value = picked;
    rightLabel.value = '';
    rightLang.value = detectLanguage(picked);
    await loadSide('right');
  }
}

// ---------- Clipboard Quick Actions & Clear ----------

async function pasteFromClipboard(side: 'left' | 'right') {
  if (!guardWritable(side)) return;
  let clipText: string | null = null;
  if (!isHarmonyRuntime()) {
    try {
      clipText = await readClipboardText();
    } catch {
      clipText = null;
    }
  }
  if (clipText === null) {
    const manual = await appPrompt(
      side === 'left'
        ? tr('请按 Ctrl+V 粘贴左侧文本：', 'Press Ctrl+V to paste Left text below:')
        : tr('请按 Ctrl+V 粘贴右侧文本：', 'Press Ctrl+V to paste Right text below:'),
      {
        title: tr('从剪贴板粘贴', 'Paste from Clipboard'),
        multiline: true,
      },
    );
    if (manual === null) return;
    clipText = manual;
  }
  if (clipText.length === 0) {
    emit('notify', tr('剪贴板内容为空', 'Clipboard is empty'), 'info');
    return;
  }

  pushUndo();
  if (side === 'left') {
    leftText.value = clipText;
    if (!leftPathInput.value.trim()) leftLabel.value = tr('剪贴板 (左)', 'Clipboard (Left)');
    leftLang.value = inferLanguage(leftPathInput.value || leftLabel.value, clipText);
    leftDirty.value = Boolean(leftPathInput.value.trim());
  } else {
    rightText.value = clipText;
    if (!rightPathInput.value.trim()) rightLabel.value = tr('剪贴板 (右)', 'Clipboard (Right)');
    rightLang.value = inferLanguage(rightPathInput.value || rightLabel.value, clipText);
    rightDirty.value = Boolean(rightPathInput.value.trim());
  }
  await computeDiff();
  const lineCount = clipText.split('\n').length;
  emit(
    'notify',
    t('msg.text.pastedToSide', {
      side: side === 'left' ? t('leftSide') : t('rightSide'),
      lines: lineCount,
    }),
    'success',
  );
}

function clearBoth() {
  if (
    !leftText.value &&
    !rightText.value &&
    !leftPathInput.value &&
    !rightPathInput.value &&
    !leftLabel.value &&
    !rightLabel.value
  ) {
    return;
  }
  pushUndo();
  cancelInlineEdit();
  leftText.value = '';
  rightText.value = '';
  leftPathInput.value = '';
  rightPathInput.value = '';
  leftLabel.value = '';
  rightLabel.value = '';
  leftLang.value = 'plaintext';
  rightLang.value = 'plaintext';
  leftSourceFormat.value = '';
  rightSourceFormat.value = '';
  leftExtractionNote.value = '';
  rightExtractionNote.value = '';
  leftConvertedByRule.value = '';
  rightConvertedByRule.value = '';
  leftReadOnlyDoc.value = false;
  rightReadOnlyDoc.value = false;
  ignoredLeftLines.value = [];
  ignoredRightLines.value = [];
  selectedRowRange.value = null;
  domSelectedRowRange.value = null;
  leftPdfPassword.value = '';
  rightPdfPassword.value = '';
  leftArchivePassword.value = '';
  rightArchivePassword.value = '';
  showPdfVisual.value = false;
  showOfficeVisual.value = false;
  showMarkdownPreview.value = false;
  scopedCompareBackup.value = null;
  leftDirty.value = false;
  rightDirty.value = false;
  textBookmarks.clearBookmarks();
  codeFold.unfoldAll();
  expandedFolds.value = new Set();
  activeRowIndex.value = 0;
  activeHunkIdx.value = -1;
  emit('update-paths', '', '');
  void computeDiff();
  emit('notify', tr('已清空两侧对比内容（可点击撤销恢复）', 'Cleared both sides (click Undo to restore)'), 'info');
}

// ---------- Undo / Redo / Swap / Hunk & Single-Line Copy ----------

function captureSnapshot(): UndoSnapshot {
  return {
    left: leftText.value,
    right: rightText.value,
    leftDirty: leftDirty.value,
    rightDirty: rightDirty.value,
    leftPath: leftPathInput.value,
    rightPath: rightPathInput.value,
    leftLabel: leftLabel.value,
    rightLabel: rightLabel.value,
    leftEncoding: leftEncoding.value,
    rightEncoding: rightEncoding.value,
    leftEol: leftEol.value,
    rightEol: rightEol.value,
    leftBom: leftBom.value,
    rightBom: rightBom.value,
    leftLang: leftLang.value,
    rightLang: rightLang.value,
    leftSourceFormat: leftSourceFormat.value,
    rightSourceFormat: rightSourceFormat.value,
    leftConvertedByRule: leftConvertedByRule.value,
    rightConvertedByRule: rightConvertedByRule.value,
    leftReadOnlyDoc: leftReadOnlyDoc.value,
    rightReadOnlyDoc: rightReadOnlyDoc.value,
    bookmarksSerialized: textBookmarks.serializeBookmarks(),
  };
}

function restoreSnapshot(snap: UndoSnapshot) {
  const pathsChanged = snap.leftPath !== leftPathInput.value || snap.rightPath !== rightPathInput.value;
  leftText.value = snap.left;
  rightText.value = snap.right;
  leftDirty.value = snap.leftDirty;
  rightDirty.value = snap.rightDirty;
  leftPathInput.value = snap.leftPath;
  rightPathInput.value = snap.rightPath;
  leftLabel.value = snap.leftLabel;
  rightLabel.value = snap.rightLabel;
  leftEncoding.value = snap.leftEncoding;
  rightEncoding.value = snap.rightEncoding;
  leftEol.value = snap.leftEol;
  rightEol.value = snap.rightEol;
  leftBom.value = snap.leftBom;
  rightBom.value = snap.rightBom;
  leftLang.value = snap.leftLang;
  rightLang.value = snap.rightLang;
  leftSourceFormat.value = snap.leftSourceFormat;
  rightSourceFormat.value = snap.rightSourceFormat;
  leftConvertedByRule.value = snap.leftConvertedByRule;
  rightConvertedByRule.value = snap.rightConvertedByRule;
  leftReadOnlyDoc.value = snap.leftReadOnlyDoc;
  rightReadOnlyDoc.value = snap.rightReadOnlyDoc;
  textBookmarks.restoreBookmarks(snap.bookmarksSerialized);
  if (pathsChanged) {
    emit('update-paths', leftPathInput.value, rightPathInput.value);
  }
}

function trimUndoBudget(stack: UndoSnapshot[]): UndoSnapshot[] {
  const next = stack.slice(-50);
  let totalChars = 0;
  for (const s of next) totalChars += s.left.length + s.right.length;
  while (next.length > 1 && totalChars > MAX_UNDO_TOTAL_CHARS) {
    const dropped = next.shift();
    if (dropped) totalChars -= dropped.left.length + dropped.right.length;
  }
  return next;
}

function pushUndo() {
  undoStack.value = trimUndoBudget([...undoStack.value, captureSnapshot()]);
  redoStack.value = [];
}

function undo() {
  if (computing.value) return;
  const list = undoStack.value;
  if (list.length === 0) return;
  const prev = list[list.length - 1];
  undoStack.value = list.slice(0, -1);
  redoStack.value = trimUndoBudget([...redoStack.value, captureSnapshot()]);
  restoreSnapshot(prev);
  void computeDiff();
}

function redo() {
  if (computing.value) return;
  const list = redoStack.value;
  if (list.length === 0) return;
  const next = list[list.length - 1];
  redoStack.value = list.slice(0, -1);
  undoStack.value = trimUndoBudget([...undoStack.value, captureSnapshot()]);
  restoreSnapshot(next);
  void computeDiff();
}

function swapSides() {
  if (computing.value) return;
  pushUndo();
  cancelInlineEdit();
  [leftPathInput.value, rightPathInput.value] = [rightPathInput.value, leftPathInput.value];
  [leftLabel.value, rightLabel.value] = [rightLabel.value, leftLabel.value];
  [leftText.value, rightText.value] = [rightText.value, leftText.value];
  [leftEncoding.value, rightEncoding.value] = [rightEncoding.value, leftEncoding.value];
  [leftEol.value, rightEol.value] = [rightEol.value, leftEol.value];
  [leftBom.value, rightBom.value] = [rightBom.value, leftBom.value];
  [leftLang.value, rightLang.value] = [rightLang.value, leftLang.value];
  [leftSourceFormat.value, rightSourceFormat.value] = [rightSourceFormat.value, leftSourceFormat.value];
  [leftExtractionNote.value, rightExtractionNote.value] = [rightExtractionNote.value, leftExtractionNote.value];
  [leftConvertedByRule.value, rightConvertedByRule.value] = [rightConvertedByRule.value, leftConvertedByRule.value];
  [leftReadOnlyDoc.value, rightReadOnlyDoc.value] = [rightReadOnlyDoc.value, leftReadOnlyDoc.value];
  [ignoredLeftLines.value, ignoredRightLines.value] = [ignoredRightLines.value, ignoredLeftLines.value];
  [leftPdfPassword.value, rightPdfPassword.value] = [rightPdfPassword.value, leftPdfPassword.value];
  [leftArchivePassword.value, rightArchivePassword.value] = [
    rightArchivePassword.value,
    leftArchivePassword.value,
  ];
  [leftDirty.value, rightDirty.value] = [rightDirty.value, leftDirty.value];
  const curLeftBms = [...textBookmarks.leftBookmarks.value];
  const curRightBms = [...textBookmarks.rightBookmarks.value];
  textBookmarks.restoreBookmarks({ version: 1, left: curRightBms, right: curLeftBms });
  emit('update-paths', leftPathInput.value, rightPathInput.value);
  void computeDiff();
}

function adjustBookmarksForSplice(side: 'left' | 'right', startLine1: number, removedCount: number, insertedCount: number) {
  const delta = insertedCount - removedCount;
  if (delta === 0 && removedCount === 0) return;
  if (delta !== 0) {
    textBookmarks.adjustBookmarksForEdit(side, startLine1, delta);
  } else if (removedCount > 0) {
    const endRemoved = startLine1 + removedCount;
    const list = side === 'left' ? textBookmarks.leftBookmarks.value : textBookmarks.rightBookmarks.value;
    for (const ln of list) {
      if (ln >= startLine1 && ln < endRemoved) {
        textBookmarks.removeBookmark(side, ln);
      }
    }
  }
}

function copyHunk(hunk: ExtendedDiffHunk, direction: 'lr' | 'rl') {
  if (computing.value) return;
  if (!guardWritable(direction === 'lr' ? 'right' : 'left')) return;
  pushUndo();
  cancelInlineEdit();
  const lLines = leftText.value === '' ? [] : leftText.value.split('\n');
  const rLines = rightText.value === '' ? [] : rightText.value.split('\n');

  const lOff = chunkModeActive.value ? chunkLeftStartLine.value - 1 : 0;
  const rOff = chunkModeActive.value ? chunkRightStartLine.value - 1 : 0;
  const lStart = Math.max(0, hunk.leftStartLine - 1 - lOff);
  const rStart = Math.max(0, hunk.rightStartLine - 1 - rOff);

  if (direction === 'lr') {
    const srcSlice = lLines.slice(lStart, lStart + hunk.leftLineCount);
    rLines.splice(rStart, hunk.rightLineCount, ...srcSlice);
    adjustBookmarksForSplice('right', rStart + 1, hunk.rightLineCount, srcSlice.length);
    rightText.value = rLines.join('\n');
    rightDirty.value = true;
  } else {
    const srcSlice = rLines.slice(rStart, rStart + hunk.rightLineCount);
    lLines.splice(lStart, hunk.leftLineCount, ...srcSlice);
    adjustBookmarksForSplice('left', lStart + 1, hunk.leftLineCount, srcSlice.length);
    leftText.value = lLines.join('\n');
    leftDirty.value = true;
  }
  recordMacroStepIfActive({ type: direction === 'lr' ? 'copyLeftToRight' : 'copyRightToLeft' });
  void computeDiff();
}

function findInsertIndex(rowIndex: number, side: 'left' | 'right'): number {
  const rows = diffResult.value?.rows ?? [];
  const off = chunkModeActive.value
    ? side === 'left'
      ? chunkLeftStartLine.value - 1
      : chunkRightStartLine.value - 1
    : 0;
  for (let i = rowIndex - 1; i >= 0; i--) {
    const ln = side === 'left' ? rows[i].leftLineNo : rows[i].rightLineNo;
    if (ln != null) return Math.max(0, ln - off);
  }
  return 0;
}

function copySingleLine(row: ExtendedDiffRow, direction: 'lr' | 'rl') {
  if (computing.value || row.kind === 'equal') return;
  if (!guardWritable(direction === 'lr' ? 'right' : 'left')) return;
  pushUndo();
  cancelInlineEdit();

  const lLines = leftText.value === '' ? [] : leftText.value.split('\n');
  const rLines = rightText.value === '' ? [] : rightText.value.split('\n');
  const lOff = chunkModeActive.value ? chunkLeftStartLine.value - 1 : 0;
  const rOff = chunkModeActive.value ? chunkRightStartLine.value - 1 : 0;
  const lIdx = row.leftLineNo != null ? row.leftLineNo - 1 - lOff : -1;
  const rIdx = row.rightLineNo != null ? row.rightLineNo - 1 - rOff : -1;

  if (direction === 'lr') {
    if (lIdx >= 0 && rIdx >= 0) {
      rLines[rIdx] = lLines[lIdx] ?? '';
    } else if (lIdx >= 0 && row.rightLineNo == null) {
      const insertAt = findInsertIndex(row.rowIndex, 'right');
      rLines.splice(insertAt, 0, lLines[lIdx] ?? '');
      adjustBookmarksForSplice('right', insertAt + 1, 0, 1);
    } else if (row.leftLineNo == null && rIdx >= 0) {
      rLines.splice(rIdx, 1);
      adjustBookmarksForSplice('right', rIdx + 1, 1, 0);
    }
    rightText.value = rLines.join('\n');
    rightDirty.value = true;
  } else {
    if (lIdx >= 0 && rIdx >= 0) {
      lLines[lIdx] = rLines[rIdx] ?? '';
    } else if (rIdx >= 0 && row.leftLineNo == null) {
      const insertAt = findInsertIndex(row.rowIndex, 'left');
      lLines.splice(insertAt, 0, rLines[rIdx] ?? '');
      adjustBookmarksForSplice('left', insertAt + 1, 0, 1);
    } else if (row.rightLineNo == null && lIdx >= 0) {
      lLines.splice(lIdx, 1);
      adjustBookmarksForSplice('left', lIdx + 1, 1, 0);
    }
    leftText.value = lLines.join('\n');
    leftDirty.value = true;
  }
  recordMacroStepIfActive({ type: direction === 'lr' ? 'copyLeftToRight' : 'copyRightToLeft' });
  void computeDiff();
}

function copySelectedRows(direction: 'lr' | 'rl') {
  if (computing.value) return;
  const range = effectiveSelectedRowRange.value;
  const rows = diffResult.value?.rows ?? [];
  if (!range || rows.length === 0) {
    if (activeRow.value) copySingleLine(activeRow.value, direction);
    return;
  }
  const startRow = Math.max(0, range[0]);
  const endRow = Math.min(rows.length - 1, range[1]);
  if (endRow < startRow) return;
  if (startRow === endRow) {
    copySingleLine(rows[startRow], direction);
    return;
  }

  const sliceRows = rows.slice(startRow, endRow + 1);
  if (!sliceRows.some((r) => r.kind !== 'equal')) {
    emit('notify', tr('选中行两侧完全一致，无需复制', 'Selected lines are identical on both sides'), 'info');
    return;
  }
  if (!guardWritable(direction === 'lr' ? 'right' : 'left')) return;

  pushUndo();
  cancelInlineEdit();

  const lLines = leftText.value === '' ? [] : leftText.value.split('\n');
  const rLines = rightText.value === '' ? [] : rightText.value.split('\n');
  const lOff = chunkModeActive.value ? chunkLeftStartLine.value - 1 : 0;
  const rOff = chunkModeActive.value ? chunkRightStartLine.value - 1 : 0;

  if (direction === 'lr') {
    const srcLines: string[] = [];
    let firstR = -1;
    let rCount = 0;
    for (const row of sliceRows) {
      if (row.leftLineNo != null) {
        const lIdx = row.leftLineNo - 1 - lOff;
        srcLines.push(lIdx >= 0 && lIdx < lLines.length ? lLines[lIdx] : (row.leftText ?? ''));
      }
      if (row.rightLineNo != null) {
        const rIdx = row.rightLineNo - 1 - rOff;
        if (firstR < 0) firstR = rIdx;
        rCount++;
      }
    }
    const insertAt =
      rCount > 0
        ? Math.max(0, Math.min(rLines.length, firstR))
        : Math.max(0, Math.min(rLines.length, findInsertIndex(startRow, 'right')));
    rLines.splice(insertAt, rCount, ...srcLines);
    adjustBookmarksForSplice('right', insertAt + 1, rCount, srcLines.length);
    rightText.value = rLines.join('\n');
    rightDirty.value = true;
  } else {
    const srcLines: string[] = [];
    let firstL = -1;
    let lCount = 0;
    for (const row of sliceRows) {
      if (row.rightLineNo != null) {
        const rIdx = row.rightLineNo - 1 - rOff;
        srcLines.push(rIdx >= 0 && rIdx < rLines.length ? rLines[rIdx] : (row.rightText ?? ''));
      }
      if (row.leftLineNo != null) {
        const lIdx = row.leftLineNo - 1 - lOff;
        if (firstL < 0) firstL = lIdx;
        lCount++;
      }
    }
    const insertAt =
      lCount > 0
        ? Math.max(0, Math.min(lLines.length, firstL))
        : Math.max(0, Math.min(lLines.length, findInsertIndex(startRow, 'left')));
    lLines.splice(insertAt, lCount, ...srcLines);
    adjustBookmarksForSplice('left', insertAt + 1, lCount, srcLines.length);
    leftText.value = lLines.join('\n');
    leftDirty.value = true;
  }

  selectedRowRange.value = null;
  domSelectedRowRange.value = null;
  recordMacroStepIfActive({ type: direction === 'lr' ? 'copyLeftToRight' : 'copyRightToLeft' });
  void computeDiff();
  emit(
    'notify',
    direction === 'lr'
      ? `${tr('已复制选中行到右侧', 'Copied selected lines to Right')} (${sliceRows.length})`
      : `${tr('已复制选中行到左侧', 'Copied selected lines to Left')} (${sliceRows.length})`,
    'success',
  );
}

function copyAll(direction: 'lr' | 'rl') {
  if (computing.value) return;
  if (!guardWritable(direction === 'lr' ? 'right' : 'left')) return;
  pushUndo();
  cancelInlineEdit();
  if (direction === 'lr') {
    rightText.value = leftText.value;
    rightDirty.value = true;
  } else {
    leftText.value = rightText.value;
    leftDirty.value = true;
  }
  void computeDiff();
}

// ---------- Inline Double-Click Line Editing ----------

function isEditingCell(rowIndex: number, side: 'left' | 'right'): boolean {
  return editingCell.value !== null && editingCell.value.rowIndex === rowIndex && editingCell.value.side === side;
}

function startInlineEdit(row: ExtendedDiffRow, side: 'left' | 'right') {
  if (computing.value) return;
  if (!guardWritable(side)) return;
  const lineNo = side === 'left' ? (row.leftLineNo ?? null) : (row.rightLineNo ?? null);
  const currentText = side === 'left' ? (row.leftText ?? '') : (row.rightText ?? '');
  activeRowIndex.value = row.rowIndex;
  editingCell.value = {
    rowIndex: row.rowIndex,
    side,
    lineNo,
    originalValue: currentText,
  };
  editingValue.value = currentText;
  void nextTick(() => {
    activeInlineInput?.focus();
    activeInlineInput?.select();
  });
}

function cancelInlineEdit() {
  editingCell.value = null;
  editingValue.value = '';
}

function commitInlineEdit() {
  const state = editingCell.value;
  if (!state) return;
  const nextVal = editingValue.value;
  editingCell.value = null;

  if (state.lineNo !== null && nextVal === state.originalValue) return;
  if (state.lineNo === null && nextVal === '') return;

  pushUndo();
  const source = state.side === 'left' ? leftText.value : rightText.value;
  const lines = source === '' ? [] : source.split('\n');
  const off = chunkModeActive.value
    ? state.side === 'left'
      ? chunkLeftStartLine.value - 1
      : chunkRightStartLine.value - 1
    : 0;

  if (state.lineNo !== null) {
    const localIdx = state.lineNo - 1 - off;
    if (localIdx >= 0 && localIdx < lines.length) {
      lines[localIdx] = nextVal;
      if (chunkModeActive.value) {
        const origArr = state.side === 'left' ? chunkOrigLeftLines.value : chunkOrigRightLines.value;
        const nextMap = new Map(state.side === 'left' ? chunkEditedLeftMap.value : chunkEditedRightMap.value);
        if (origArr[localIdx] === nextVal) nextMap.delete(state.lineNo);
        else nextMap.set(state.lineNo, nextVal);
        if (state.side === 'left') chunkEditedLeftMap.value = nextMap;
        else chunkEditedRightMap.value = nextMap;
      }
    }
  } else {
    const insertAt = findInsertIndex(state.rowIndex, state.side);
    lines.splice(insertAt, 0, nextVal);
    adjustBookmarksForSplice(state.side, insertAt + 1, 0, 1);
  }

  if (state.side === 'left') {
    leftText.value = lines.join('\n');
    leftDirty.value = true;
  } else {
    rightText.value = lines.join('\n');
    rightDirty.value = true;
  }
  void computeDiff();
}

// ---------- Save Side (with A3 Large Window Write-Back & Direct Archive Write-Back) ----------

const WRITABLE_ARCHIVE_EXT_RE =
  /(?:\.tar\.gz|\.(?:zip|jar|war|ear|apk|aar|xpi|nupkg|whl|vsix|crx|cbz|tar|tgz|7z))$/i;

function splitWritableArchivePath(raw: string): { archivePath: string; innerPath: string } | null {
  const trimmed = raw.trim();
  const idx = trimmed.indexOf('!/');
  if (idx <= 0) return null;
  const archivePath = trimmed.slice(0, idx);
  const innerPath = trimmed.slice(idx + 2);
  if (!innerPath || innerPath.includes('!/')) return null;
  if (!WRITABLE_ARCHIVE_EXT_RE.test(archivePath)) return null;
  return { archivePath, innerPath };
}

function isVirtualReadOnlyPath(path: string): boolean {
  return path.startsWith('git::') || path.includes('!/');
}

function extractVirtualFileName(path: string): string {
  if (path.startsWith('git::')) {
    const idx = path.lastIndexOf('::');
    if (idx >= 0) return basename(path.slice(idx + 2));
  }
  const bangIdx = path.lastIndexOf('!/');
  if (bangIdx >= 0) {
    return basename(path.slice(bangIdx + 2));
  }
  return basename(path);
}

async function saveSide(side: 'left' | 'right', forceSaveAs = false) {
  if (chunkModeActive.value && !forceSaveAs) {
    await saveLargeWindowSide(side);
    return;
  }
  const extracted = side === 'left' ? leftSourceFormat.value : rightSourceFormat.value;
  if (extracted) forceSaveAs = true;
  let path = forceSaveAs ? '' : (side === 'left' ? leftPathInput.value : rightPathInput.value).trim();
  const docReadOnly = side === 'left' ? leftReadOnlyDoc.value : rightReadOnlyDoc.value;
  const archiveTarget = !forceSaveAs ? splitWritableArchivePath(path) : null;
  const isDirectArchiveWrite = Boolean(archiveTarget && !docReadOnly && !extracted);
  const isVirtual = !forceSaveAs && isVirtualReadOnlyPath(path) && !isDirectArchiveWrite;
  const needDialog = !path || isVirtual || forceSaveAs || isDocumentPath(path);
  if (needDialog) {
    const labelHint = side === 'left' ? leftLabel.value : rightLabel.value;
    const labelName = basename(labelHint.includes(':') ? (labelHint.split(':').pop() ?? '') : labelHint);
    const existingName = basename((side === 'left' ? leftPathInput.value : rightPathInput.value).trim());
    const sourcePath = (side === 'left' ? leftPathInput.value : rightPathInput.value).trim();
    const defaultName =
      (extracted ? plainExportName(sourcePath) : '') ||
      (isVirtual ? extractVirtualFileName(path) : '') ||
      existingName ||
      labelName ||
      (side === 'left' ? 'left.txt' : 'right.txt');
    const picked = await saveFileDialog(
      side === 'left'
        ? isVirtual || forceSaveAs
          ? tr('另存为左侧文件', 'Save Left File As')
          : tr('保存左侧文件', 'Save Left File')
        : isVirtual || forceSaveAs
          ? tr('另存为右侧文件', 'Save Right File As')
          : tr('保存右侧文件', 'Save Right File'),
      defaultName,
    );
    if (!picked) {
      if (!forceSaveAs) {
        emit(
          'notify',
          isVirtual
            ? tr('只读虚拟路径不可直接覆盖，已取消另存为', 'Virtual read-only path cannot be overwritten; Save As cancelled')
            : tr('请先指定保存文件路径', 'Please specify a save file path'),
          'info',
        );
      }
      return;
    }
    if (isDocumentPath(picked)) {
      emit('notify', t('docOverwriteBlocked'), 'error');
      return;
    }
    path = picked;
  }
  if (isDocumentPath(path)) {
    emit('notify', t('docOverwriteBlocked'), 'error');
    return;
  }
  try {
    const content = side === 'left' ? leftText.value : rightText.value;
    const enc = side === 'left' ? leftEncoding.value : rightEncoding.value;
    const eol = side === 'left' ? leftEol.value : rightEol.value;
    const bom = enc === 'UTF-8 BOM' || (side === 'left' ? leftBom.value : rightBom.value);
    const archivePassword = isDirectArchiveWrite
      ? ((side === 'left' ? leftArchivePassword.value : rightArchivePassword.value) || null)
      : null;
    const saved = await saveTextFile(path, content, enc, eol, bom, archivePassword);
    const finalPath = saved.path || path;
    if (needDialog && finalPath) {
      if (side === 'left') {
        leftPathInput.value = finalPath;
        leftLabel.value = '';
      } else {
        rightPathInput.value = finalPath;
        rightLabel.value = '';
      }
      emit('update-paths', leftPathInput.value, rightPathInput.value);
    }
    if (side === 'left') {
      leftDirty.value = false;
      leftSourceFormat.value = documentKindFromPath(finalPath) || '';
      if (!leftSourceFormat.value) {
        leftExtractionNote.value = '';
        leftConvertedByRule.value = '';
        if (extracted) leftLocked.value = false;
      }
      lastLoadedLeftEncoding.value = enc;
    } else {
      rightDirty.value = false;
      rightSourceFormat.value = documentKindFromPath(finalPath) || '';
      if (!rightSourceFormat.value) {
        rightExtractionNote.value = '';
        rightConvertedByRule.value = '';
        if (extracted) rightLocked.value = false;
      }
      lastLoadedRightEncoding.value = enc;
    }
    if (!leftDirty.value && !rightDirty.value) {
      const key = currentDraftKey();
      if (key) clearDraftSnapshot(key);
      pendingDraft.value = null;
    } else {
      flushDraftNow();
    }
    if (isDirectArchiveWrite && archiveTarget) {
      emit(
        'notify',
        `${tr('已原子更新压缩包内文件', 'Updated archive entry')}: ${basename(archiveTarget.archivePath)}!/${archiveTarget.innerPath}`,
        'success',
      );
    } else {
      emit('notify', t('msg.text.savedFile', { name: basename(finalPath), encoding: enc, eol }), 'success');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------- Computed Rows, Bookmarks, Moved Blocks, Virtualization ----------

const leftLineTotal = computed<number>(() => countLines(leftText.value));
const rightLineTotal = computed<number>(() => countLines(rightText.value));
const hasAnyLoadedContent = computed<boolean>(() =>
  Boolean(
    leftText.value.length > 0 ||
      rightText.value.length > 0 ||
      leftPathInput.value.trim() ||
      rightPathInput.value.trim() ||
      leftLabel.value ||
      rightLabel.value,
  ),
);

const visibleRows = computed<ExtendedDiffRow[]>(() => {
  if (!diffResult.value) return [];
  const all = diffResult.value.rows;
  const fm = filterMode.value;
  let filtered: ExtendedDiffRow[];
  if (fm === 'all') {
    filtered = all;
  } else if (fm === 'diffs') {
    filtered = all.filter((r) => r.kind !== 'equal' && r.kind !== 'unimportant');
  } else if (fm === 'same') {
    filtered = all.filter((r) => r.kind === 'equal' || r.kind === 'unimportant');
  } else {
    const keep = new Uint8Array(all.length);
    for (let i = 0; i < all.length; i++) {
      if (all[i].kind !== 'equal' && all[i].kind !== 'unimportant') {
        const lo = Math.max(0, i - 3);
        const hi = Math.min(all.length - 1, i + 3);
        for (let j = lo; j <= hi; j++) keep[j] = 1;
      }
    }
    filtered = all.filter((_, idx) => keep[idx] === 1);
  }

  if (codeFold.collapsedLeft.value.size > 0 || codeFold.collapsedRight.value.size > 0) {
    filtered = filtered.filter((r) => {
      const leftHidden = r.leftLineNo != null && codeFold.isLineHidden('left', r.leftLineNo);
      const rightHidden = r.rightLineNo != null && codeFold.isLineHidden('right', r.rightLineNo);
      if (r.leftLineNo != null && r.rightLineNo != null) return !(leftHidden && rightHidden);
      if (r.leftLineNo != null) return !leftHidden;
      if (r.rightLineNo != null) return !rightHidden;
      return true;
    });
  }

  return filtered;
});

const hunkById = computed<Map<number, ExtendedDiffHunk>>(() => {
  const map = new Map<number, ExtendedDiffHunk>();
  for (const h of diffResult.value?.hunks ?? []) {
    map.set(h.id, h);
  }
  return map;
});

const hunkStartRowMap = computed<Map<number, ExtendedDiffHunk>>(() => {
  const map = new Map<number, ExtendedDiffHunk>();
  for (const h of diffResult.value?.hunks ?? []) {
    map.set(h.startRow, h);
  }
  return map;
});

const movedBlockMap = computed<Map<number, MovedBlock>>(() => {
  const map = new Map<number, MovedBlock>();
  for (const b of diffResult.value?.movedBlocks ?? []) {
    map.set(b.id, b);
  }
  return map;
});

const leftMovedStartMap = computed<Map<number, MovedBlock>>(() => {
  const map = new Map<number, MovedBlock>();
  for (const b of diffResult.value?.movedBlocks ?? []) {
    map.set(b.leftStartRow, b);
  }
  return map;
});

const rightMovedStartMap = computed<Map<number, MovedBlock>>(() => {
  const map = new Map<number, MovedBlock>();
  for (const b of diffResult.value?.movedBlocks ?? []) {
    map.set(b.rightStartRow, b);
  }
  return map;
});

const hunkRowSpans = computed<HunkRowSpan[]>(() => {
  const rows = diffResult.value?.rows ?? [];
  const hunks = diffResult.value?.hunks ?? [];
  const out: HunkRowSpan[] = new Array(hunks.length);
  for (let i = 0; i < hunks.length; i++) {
    const h = hunks[i];
    let lFirst = -1;
    let lLast = -1;
    let rFirst = -1;
    let rLast = -1;
    const end = Math.min(h.endRow, rows.length - 1);
    for (let ri = h.startRow; ri <= end; ri++) {
      const r = rows[ri];
      if (r.leftText != null) {
        if (lFirst < 0) lFirst = ri;
        lLast = ri;
      }
      if (r.rightText != null) {
        if (rFirst < 0) rFirst = ri;
        rLast = ri;
      }
    }
    out[i] = { hunk: h, lFirst, lLast, rFirst, rLast };
  }
  return out;
});

function visualLineColumns(text: string | null | undefined, tabSize = 4): number {
  if (!text) return 0;
  let cols = 0;
  const tab = Math.max(1, tabSize);
  const len = text.length;
  for (let i = 0; i < len; i++) {
    const ch = text.charCodeAt(i);
    if (ch >= 0x20 && ch <= 0x7e) {
      cols += 1;
    } else if (ch === 9) {
      cols += tab - (cols % tab);
    } else if (ch >= 0xd800 && ch <= 0xdbff) {
      i++;
      cols += 2;
    } else if (ch > 0x2e7f) {
      cols += 2;
    } else {
      cols += 1;
    }
  }
  return cols;
}

const maxLineCols = computed<number>(() => {
  const rows = diffResult.value?.rows ?? [];
  const tabSz = props.tabSize || 4;
  let max = 0;
  for (let i = 0; i < rows.length; i++) {
    const lt = rows[i].leftText;
    if (lt && lt.length * tabSz > max) {
      const l = visualLineColumns(lt, tabSz);
      if (l > max) max = l;
    }
    const rt = rows[i].rightText;
    if (rt && rt.length * tabSz > max) {
      const r = visualLineColumns(rt, tabSz);
      if (r > max) max = r;
    }
  }
  return max;
});

const codeColumnWidth = computed<number>(() => {
  const vw = Math.max(240, scrollViewportWidth.value);
  if (viewMode.value === 'unified') {
    const lnW = showLineNums.value ? 108 : 0;
    return Math.max(120, vw - lnW - 26);
  }
  const lnW = showLineNums.value ? 108 : 0;
  return Math.max(120, Math.floor((vw - lnW - 50) / 2));
});

const hScrollOverflowPx = computed<number>(() => {
  const charPx = resolvedFontSize.value * 0.62;
  const needed = Math.round(maxLineCols.value * charPx + 36);
  return Math.max(0, needed - codeColumnWidth.value);
});

const hScrollContentWidth = computed<number>(() => scrollViewportWidth.value + hScrollOverflowPx.value);

const showHScrollBar = computed<boolean>(
  () =>
    !wordWrap.value &&
    !editRawMode.value &&
    !showMarkdownPreview.value &&
    !(showPdfVisual.value && hasPdfDoc.value) &&
    !(showOfficeVisual.value && hasOfficeVisualDoc.value) &&
    hScrollOverflowPx.value > 0,
);

const codeInnerStyle = computed<Record<string, string> | undefined>(() => {
  if (wordWrap.value || hScrollPx.value <= 0) return undefined;
  return { transform: `translateX(-${hScrollPx.value}px)` };
});

let hScrollRafId: number | null = null;

function onHScrollBar() {
  if (hScrollRafId !== null) return;
  hScrollRafId = window.requestAnimationFrame(() => {
    hScrollRafId = null;
    if (!hScrollBarRef.value) return;
    hScrollPx.value = hScrollBarRef.value.scrollLeft;
  });
}

function onWorkspaceWheel(ev: WheelEvent) {
  if (wordWrap.value || !showHScrollBar.value || !hScrollBarRef.value) return;
  const delta = ev.shiftKey && Math.abs(ev.deltaY) > 0 ? ev.deltaY : ev.deltaX;
  if (Math.abs(delta) > 0 && (ev.shiftKey || Math.abs(ev.deltaX) > Math.abs(ev.deltaY))) {
    ev.preventDefault();
    hScrollBarRef.value.scrollLeft = Math.max(0, hScrollBarRef.value.scrollLeft + delta);
    hScrollPx.value = hScrollBarRef.value.scrollLeft;
  }
}

const sideDisplayItems = computed<DisplayItem[]>(() => {
  const rows = visibleRows.value;
  if (rows.length === 0) return [];
  const hunks = diffResult.value?.hunks ?? [];

  if (!collapseUnchanged.value || filterMode.value !== 'all' || hunks.length === 0) {
    return rows.map((row) => ({ type: 'row', row }));
  }

  const n = rows.length;
  const keep = new Uint8Array(n);
  for (let i = 0; i < n; i++) {
    if (rows[i].kind !== 'equal' && rows[i].kind !== 'unimportant') {
      const lo = Math.max(0, i - CONTEXT_LINES);
      const hi = Math.min(n - 1, i + CONTEXT_LINES);
      for (let j = lo; j <= hi; j++) keep[j] = 1;
    }
  }

  const items: DisplayItem[] = [];
  let i = 0;
  while (i < n) {
    if (keep[i]) {
      items.push({ type: 'row', row: rows[i] });
      i++;
      continue;
    }
    const start = i;
    while (i < n && !keep[i]) i++;
    const end = i - 1;
    const count = end - start + 1;
    const id = `${rows[start].rowIndex}-${rows[end].rowIndex}`;
    if (count < MIN_FOLD_LINES || expandedFolds.value.has(id)) {
      for (let k = start; k <= end; k++) {
        items.push({ type: 'row', row: rows[k] });
      }
    } else {
      const firstRow = rows[start];
      const lastRow = rows[end];
      const leftRange =
        firstRow.leftLineNo != null && lastRow.leftLineNo != null
          ? `L ${firstRow.leftLineNo}–${lastRow.leftLineNo}`
          : '';
      const rightRange =
        firstRow.rightLineNo != null && lastRow.rightLineNo != null
          ? `R ${firstRow.rightLineNo}–${lastRow.rightLineNo}`
          : '';
      items.push({
        type: 'fold',
        id,
        startRow: firstRow.rowIndex,
        endRow: lastRow.rowIndex,
        count,
        leftRange,
        rightRange,
      });
    }
  }
  return items;
});

const collapsedLineTotal = computed<number>(() =>
  sideDisplayItems.value.reduce((acc, it) => (it.type === 'fold' ? acc + it.count : acc), 0),
);

const unifiedItems = computed<UnifiedItem[]>(() => {
  if (viewMode.value !== 'unified') return [];
  const base = sideDisplayItems.value;
  if (base.length === 0) return [];
  const out: UnifiedItem[] = [];
  let idx = 0;

  while (idx < base.length) {
    const item = base[idx];
    if (item.type === 'fold') {
      out.push(item);
      idx++;
      continue;
    }
    const row = item.row;
    if (row.hunkId == null) {
      out.push({
        type: 'line',
        line: {
          key: `eq-${row.rowIndex}`,
          row,
          hunk: null,
          lineKind: row.kind === 'unimportant' ? 'unimportant' : 'equal',
          prefix: ' ',
          leftLineNo: row.leftLineNo ?? null,
          rightLineNo: row.rightLineNo ?? null,
          text: row.rightText ?? row.leftText ?? '',
          spans: null,
          side: 'both',
          movedId: null,
        },
      });
      idx++;
      continue;
    }

    const hId = row.hunkId;
    const hunk = hunkById.value.get(hId) ?? null;
    const hunkRows: ExtendedDiffRow[] = [];
    while (idx < base.length) {
      const next = base[idx];
      if (next.type !== 'row' || next.row.hunkId !== hId) break;
      hunkRows.push(next.row);
      idx++;
    }

    if (hunk) {
      out.push({ type: 'hunkHeader', hunk });
    }

    for (const r of hunkRows) {
      if (r.leftText != null) {
        out.push({
          type: 'line',
          line: {
            key: `rem-${r.rowIndex}`,
            row: r,
            hunk,
            lineKind: 'removed',
            prefix: '-',
            leftLineNo: r.leftLineNo ?? null,
            rightLineNo: null,
            text: r.leftText,
            spans: r.leftSpans ?? null,
            side: 'left',
            movedId: r.leftMovedId ?? null,
          },
        });
      }
    }
    for (const r of hunkRows) {
      if (r.rightText != null) {
        out.push({
          type: 'line',
          line: {
            key: `add-${r.rowIndex}`,
            row: r,
            hunk,
            lineKind: 'added',
            prefix: '+',
            leftLineNo: null,
            rightLineNo: r.rightLineNo ?? null,
            text: r.rightText,
            spans: r.rightSpans ?? null,
            side: 'right',
            movedId: r.rightMovedId ?? null,
          },
        });
      }
    }
  }
  return out;
});

const rowToSideDisplayIdx = computed<Int32Array>(() => {
  const total = diffResult.value?.rows.length ?? 0;
  const arr = new Int32Array(total).fill(-1);
  const items = sideDisplayItems.value;
  for (let di = 0; di < items.length; di++) {
    const it = items[di];
    if (it.type === 'row') {
      arr[it.row.rowIndex] = di;
    } else {
      for (let r = it.startRow; r <= it.endRow && r < total; r++) {
        arr[r] = di;
      }
    }
  }
  return arr;
});

const rowToUnifiedDisplayIdx = computed<Int32Array>(() => {
  const total = diffResult.value?.rows.length ?? 0;
  const arr = new Int32Array(total).fill(-1);
  if (viewMode.value !== 'unified') return arr;
  const items = unifiedItems.value;
  for (let di = 0; di < items.length; di++) {
    const it = items[di];
    if (it.type === 'line') {
      if (arr[it.line.row.rowIndex] === -1) {
        arr[it.line.row.rowIndex] = di;
      }
    } else if (it.type === 'fold') {
      for (let r = it.startRow; r <= it.endRow && r < total; r++) {
        arr[r] = di;
      }
    }
  }
  return arr;
});

const activeItemCount = computed(() =>
  viewMode.value === 'sideBySide' ? sideDisplayItems.value.length : unifiedItems.value.length,
);

const vList = useVirtualList({
  scrollEl: scrollContainer,
  count: () => activeItemCount.value,
  estimate: (index: number) => {
    if (viewMode.value === 'sideBySide') {
      const it = sideDisplayItems.value[index];
      return it && it.type === 'fold' ? FOLD_BAR_HEIGHT : baseRowHeight.value;
    }
    const ui = unifiedItems.value[index];
    if (!ui) return baseRowHeight.value;
    if (ui.type === 'fold') return FOLD_BAR_HEIGHT;
    if (ui.type === 'hunkHeader') return UNIFIED_HUNK_HEIGHT;
    return baseRowHeight.value;
  },
  measure: () => wordWrap.value,
  overscan: 18,
});

function sideItemKey(item: DisplayItem): string {
  return item.type === 'fold' ? `f-${item.id}` : `r-${item.row.rowIndex}`;
}

function unifiedItemKey(uItem: UnifiedItem): string {
  if (uItem.type === 'fold') return `uf-${uItem.id}`;
  if (uItem.type === 'hunkHeader') return `uh-${uItem.hunk.id}`;
  return uItem.line.key;
}

watch(
  [sideDisplayItems, unifiedItems, viewMode, wordWrap, baseRowHeight, editRawMode],
  async () => {
    if (editRawMode.value) return;
    vList.rebuild(false);
    await nextTick();
    vList.measureNow();
    scheduleRibbonUpdate();
  },
  { flush: 'post' },
);

watch(
  () => vList.range.value,
  async () => {
    if (wordWrap.value) {
      await nextTick();
      vList.measureNow();
    }
    scheduleRibbonUpdate();
  },
  { flush: 'post' },
);

// Resolve line-anchored bookmarks onto current aligned row indexes
const bookmarkedRows = computed<Set<number>>(() => {
  const set = new Set<number>();
  if (textBookmarks.bookmarkCount.value === 0 || !diffResult.value) return set;
  const leftMap = new Map<number, number>();
  const rightMap = new Map<number, number>();
  for (const r of diffResult.value.rows) {
    if (r.leftLineNo != null) leftMap.set(r.leftLineNo, r.rowIndex);
    if (r.rightLineNo != null) rightMap.set(r.rightLineNo, r.rowIndex);
  }
  for (const ln of textBookmarks.leftBookmarks.value) {
    const rowIdx = leftMap.get(ln);
    if (rowIdx !== undefined) set.add(rowIdx);
  }
  for (const ln of textBookmarks.rightBookmarks.value) {
    const rowIdx = rightMap.get(ln);
    if (rowIdx !== undefined) set.add(rowIdx);
  }
  return set;
});

interface BookmarkListItem {
  key: string;
  side: 'left' | 'right';
  line: number;
  preview: string;
}

const bookmarkListItems = computed<BookmarkListItem[]>(() => {
  const lLines = leftText.value === '' ? [] : leftText.value.split('\n');
  const rLines = rightText.value === '' ? [] : rightText.value.split('\n');
  return textBookmarks.listBookmarks().map((bm) => {
    const src = bm.side === 'left' ? lLines : rLines;
    const rawLine = src[bm.line - 1] ?? '';
    return {
      key: `${bm.side}:${bm.line}`,
      side: bm.side,
      line: bm.line,
      preview: rawLine.trim().slice(0, 64),
    };
  });
});

function jumpToLineForSide(side: 'left' | 'right', lineNo: number) {
  if (isSingleFileMode.value) {
    activePopover.value = null;
    scrollSingleEditorToLine(lineNo);
    return;
  }
  const rows = diffResult.value?.rows ?? [];
  const row = rows.find((r) => (side === 'left' ? r.leftLineNo === lineNo : r.rightLineNo === lineNo));
  if (row) {
    activePopover.value = null;
    jumpToRow(row.rowIndex);
  }
}

function setFilterMode(mode: 'all' | 'diffs' | 'context' | 'same') {
  filterMode.value = mode;
  if (mode !== 'all') {
    collapseUnchanged.value = false;
  }
}

function setViewMode(mode: ViewMode) {
  viewMode.value = mode;
  if (editRawMode.value) editRawMode.value = false;
  if (showMarkdownPreview.value) showMarkdownPreview.value = false;
}

function toggleCollapseUnchanged() {
  if (!collapseUnchanged.value) {
    filterMode.value = 'all';
    expandedFolds.value = new Set();
    collapseUnchanged.value = true;
  } else {
    collapseUnchanged.value = false;
    expandedFolds.value = new Set();
  }
}

function expandFold(id: string) {
  const next = new Set(expandedFolds.value);
  next.add(id);
  expandedFolds.value = next;
}

function expandFoldContaining(rowIndex: number): boolean {
  if (!collapseUnchanged.value) return false;
  for (const item of sideDisplayItems.value) {
    if (item.type === 'fold' && rowIndex >= item.startRow && rowIndex <= item.endRow) {
      const next = new Set(expandedFolds.value);
      next.add(item.id);
      expandedFolds.value = next;
      return true;
    }
  }
  return false;
}

// ---------- O(visible) SVG Bezier Connecting Ribbons ----------

function rowIndexOfDisplayItem(di: number, edge: 'min' | 'max'): number {
  const items = sideDisplayItems.value;
  if (items.length === 0) return 0;
  const clamped = Math.max(0, Math.min(items.length - 1, di));
  const it = items[clamped];
  if (it.type === 'row') return it.row.rowIndex;
  return edge === 'min' ? it.startRow : it.endRow;
}

function updateRibbonsNow() {
  ribbonRafId = null;
  const sc = scrollContainer.value;
  if (!sc) return;

  const totalH = Math.max(sc.scrollHeight, vList.totalHeight.value);
  if (totalH > 0) {
    const topPct = Math.max(0, Math.min(100, (sc.scrollTop / totalH) * 100));
    const heightPct = Math.max(4, Math.min(100, (sc.clientHeight / totalH) * 100));
    if (
      Math.abs(viewportThumb.value.topPct - topPct) > 0.01 ||
      Math.abs(viewportThumb.value.heightPct - heightPct) > 0.01
    ) {
      viewportThumb.value = { topPct, heightPct };
    }
  }

  if (viewMode.value !== 'sideBySide' || editRawMode.value || !diffResult.value) {
    ribbons.value = [];
    return;
  }

  const midEl = sc.querySelector<HTMLElement>('.td-mid');
  if (!midEl) {
    ribbons.value = [];
    return;
  }

  const scRect = sc.getBoundingClientRect();
  const midRect = midEl.getBoundingClientRect();
  const nextLeft = midRect.left - scRect.left;
  const w = Math.max(1, Math.round(midRect.width));
  const vh = Math.max(1, sc.clientHeight);
  if (
    ribbonBox.value.left !== nextLeft ||
    ribbonBox.value.width !== w ||
    ribbonBox.value.height !== vh
  ) {
    ribbonBox.value = {
      left: nextLeft,
      width: w,
      height: vh,
    };
  }

  const spans = hunkRowSpans.value;
  if (spans.length === 0) {
    ribbons.value = [];
    return;
  }

  const { start: vStart, end: vEnd } = vList.range.value;
  if (vEnd <= vStart) {
    ribbons.value = [];
    return;
  }

  const minRow = rowIndexOfDisplayItem(vStart, 'min');
  const maxRow = rowIndexOfDisplayItem(Math.max(vStart, vEnd - 1), 'max');

  let lo = 0;
  let hi = spans.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (spans[mid].hunk.endRow < minRow) lo = mid + 1;
    else hi = mid;
  }

  const rowMap = rowToSideDisplayIdx.value;
  const scrollTop = sc.scrollTop;
  const hunks = diffResult.value.hunks;
  const activeHunkId = activeHunkIdx.value >= 0 ? hunks[activeHunkIdx.value]?.id ?? -1 : -1;
  const clampY = (y: number) => Math.max(-48, Math.min(vh + 48, y));
  const out: RibbonPath[] = [];

  for (let i = lo; i < spans.length; i++) {
    const sp = spans[i];
    const h = sp.hunk;
    if (h.startRow > maxRow) break;

    let ly1 = 0;
    let ly2 = 0;
    let ry1 = 0;
    let ry2 = 0;

    if (sp.lFirst >= 0) {
      const di1 = rowMap[sp.lFirst];
      const di2 = rowMap[sp.lLast];
      if (di1 < 0 || di2 < 0) continue;
      ly1 = vList.offsetOf(di1) - scrollTop;
      ly2 = vList.offsetOf(di2) + vList.heightOf(di2) - scrollTop;
    }

    if (sp.rFirst >= 0) {
      const di1 = rowMap[sp.rFirst];
      const di2 = rowMap[sp.rLast];
      if (di1 < 0 || di2 < 0) continue;
      ry1 = vList.offsetOf(di1) - scrollTop;
      ry2 = vList.offsetOf(di2) + vList.heightOf(di2) - scrollTop;
    }

    if (sp.lFirst < 0 && sp.rFirst >= 0) {
      ly1 = ry1;
      ly2 = ry1 + 2;
    } else if (sp.rFirst < 0 && sp.lFirst >= 0) {
      ry1 = ly1;
      ry2 = ly1 + 2;
    } else if (sp.lFirst < 0 && sp.rFirst < 0) {
      continue;
    }

    if (Math.max(ly2, ry2) < -24 || Math.min(ly1, ry1) > vh + 24) {
      continue;
    }

    const cx1 = +(w * 0.44).toFixed(2);
    const cx2 = +(w * 0.56).toFixed(2);
    const yL1 = +clampY(ly1).toFixed(2);
    const yL2 = +clampY(ly2).toFixed(2);
    const yR1 = +clampY(ry1).toFixed(2);
    const yR2 = +clampY(ry2).toFixed(2);

    const topPath = `M 0 ${yL1} C ${cx1} ${yL1}, ${cx2} ${yR1}, ${w} ${yR1}`;
    const bottomPath = `M 0 ${yL2} C ${cx1} ${yL2}, ${cx2} ${yR2}, ${w} ${yR2}`;
    const fillPath = `${topPath} L ${w} ${yR2} C ${cx2} ${yR2}, ${cx1} ${yL2}, 0 ${yL2} Z`;

    out.push({
      hunkId: h.id,
      kind: h.movedId != null ? 'moved' : h.kind,
      fillPath,
      topPath,
      bottomPath,
      active: h.id === activeHunkId,
      hovered: h.id === hoveredHunkId.value,
    });
  }

  ribbons.value = out;
}

function scheduleRibbonUpdate() {
  if (ribbonRafId != null) return;
  ribbonRafId = window.requestAnimationFrame(updateRibbonsNow);
}

function onScroll() {
  vList.onScroll();
  scheduleRibbonUpdate();
}

function onRowHover(hunkId: number | null | undefined) {
  const next = hunkId ?? null;
  if (hoveredHunkId.value !== next) {
    hoveredHunkId.value = next;
    scheduleRibbonUpdate();
  }
}

const activeRow = computed<ExtendedDiffRow | null>(() => {
  if (!diffResult.value) return null;
  return diffResult.value.rows[activeRowIndex.value] ?? null;
});

// ---------- B7: Row Range Selection & Session Manual Line Ignore ----------
const domSelectedRowRange = ref<[number, number] | null>(null);

function syncDomSelectedRowRange() {
  if (typeof window === 'undefined' || !scrollContainer.value) {
    domSelectedRowRange.value = null;
    return;
  }
  const sel = window.getSelection();
  if (!sel || sel.isCollapsed || sel.rangeCount === 0) {
    domSelectedRowRange.value = null;
    return;
  }
  const findRowAttr = (node: Node | null): number | null => {
    let cur: Node | null = node;
    while (cur && cur !== scrollContainer.value) {
      if (cur instanceof HTMLElement && cur.hasAttribute('data-row')) {
        const parsed = Number.parseInt(cur.getAttribute('data-row') ?? '', 10);
        return Number.isFinite(parsed) ? parsed : null;
      }
      cur = cur.parentNode;
    }
    return null;
  };
  const rA = findRowAttr(sel.anchorNode);
  const rB = findRowAttr(sel.focusNode);
  if (rA !== null && rB !== null && rA !== rB) {
    domSelectedRowRange.value = [Math.min(rA, rB), Math.max(rA, rB)];
  } else {
    domSelectedRowRange.value = null;
  }
}

const effectiveSelectedRowRange = computed<[number, number] | null>(() => {
  if (selectedRowRange.value && selectedRowRange.value[1] > selectedRowRange.value[0]) {
    return selectedRowRange.value;
  }
  if (domSelectedRowRange.value && domSelectedRowRange.value[1] > domSelectedRowRange.value[0]) {
    return domSelectedRowRange.value;
  }
  return null;
});

const hasMultiLineSelection = computed<boolean>(() => effectiveSelectedRowRange.value !== null);

const selectedRowCount = computed<number>(() => {
  const range = effectiveSelectedRowRange.value;
  return range ? range[1] - range[0] + 1 : 0;
});

const canCopySelectedRange = computed<boolean>(() => {
  const range = effectiveSelectedRowRange.value;
  const rows = diffResult.value?.rows;
  if (!range || !rows) return false;
  const end = Math.min(range[1], rows.length - 1);
  for (let i = Math.max(0, range[0]); i <= end; i++) {
    if (rows[i].kind !== 'equal') return true;
  }
  return false;
});

function onDiffRowClick(rowIndex: number, ev: MouseEvent) {
  if (ev.shiftKey && selectedRowAnchor.value !== null) {
    selectedRowRange.value = [
      Math.min(selectedRowAnchor.value, rowIndex),
      Math.max(selectedRowAnchor.value, rowIndex),
    ];
    activeRowIndex.value = rowIndex;
  } else {
    activeRowIndex.value = rowIndex;
    selectedRowAnchor.value = rowIndex;
    selectedRowRange.value = null;
  }
}

function isRowInSelectedRange(rowIndex: number): boolean {
  const range = effectiveSelectedRowRange.value;
  if (!range) return false;
  return rowIndex >= range[0] && rowIndex <= range[1];
}

function ignoreSelectedLines(fallbackRow?: ExtendedDiffRow | null) {
  const rows = diffResult.value?.rows ?? [];
  if (rows.length === 0) return;
  const targetRows: ExtendedDiffRow[] = [];
  const range = selectedRowRange.value;
  if (
    range &&
    (!fallbackRow || (fallbackRow.rowIndex >= range[0] && fallbackRow.rowIndex <= range[1]))
  ) {
    for (let i = range[0]; i <= range[1] && i < rows.length; i++) {
      targetRows.push(rows[i]);
    }
  } else {
    const single = fallbackRow ?? activeRow.value;
    if (single) targetRows.push(single);
  }
  if (targetRows.length === 0) return;

  const lOff = chunkModeActive.value ? chunkLeftStartLine.value - 1 : 0;
  const rOff = chunkModeActive.value ? chunkRightStartLine.value - 1 : 0;
  const nextLeft = new Set(ignoredLeftLines.value);
  const nextRight = new Set(ignoredRightLines.value);
  let added = 0;

  for (const r of targetRows) {
    if (r.leftLineNo != null) {
      const localL = r.leftLineNo - lOff;
      if (localL >= 1 && !nextLeft.has(localL)) {
        nextLeft.add(localL);
        added++;
      }
    }
    if (r.rightLineNo != null) {
      const localR = r.rightLineNo - rOff;
      if (localR >= 1 && !nextRight.has(localR)) {
        nextRight.add(localR);
        added++;
      }
    }
  }

  if (added === 0) {
    emit('notify', tr('选中行已在忽略列表中', 'Selected lines are already ignored'), 'info');
    return;
  }
  ignoredLeftLines.value = Array.from(nextLeft).sort((a, b) => a - b);
  ignoredRightLines.value = Array.from(nextRight).sort((a, b) => a - b);
  selectedRowRange.value = null;
  void computeDiff();
  emit(
    'notify',
    `${tr('本次会话已忽略选中行', 'Ignored selected lines for this session')} (+${added})`,
    'success',
  );
}

function clearManualIgnores() {
  if (manualIgnoreCount.value === 0) return;
  ignoredLeftLines.value = [];
  ignoredRightLines.value = [];
  selectedRowRange.value = null;
  void computeDiff();
  emit('notify', tr('已清除全部手动忽略行', 'Cleared all manual line ignores'), 'info');
}

// ---------- B9: 2-Way Merge Toggle & Hunk Jump ----------
function toggleTwoWayMerge() {
  showTwoWayMerge.value = !showTwoWayMerge.value;
}

function jumpToTwoWayHunk(hunk: TwoWayMergeHunk) {
  const rows = diffResult.value?.rows ?? [];
  const target = rows.find(
    (r) =>
      (hunk.leftLines.length > 0 && r.leftLineNo === hunk.leftStart) ||
      (hunk.rightLines.length > 0 && r.rightLineNo === hunk.rightStart),
  );
  if (target) jumpToRow(target.rowIndex);
}

// ---------- B11: Single-File Editor Line Array ----------
const singleEditorLines = computed<string[]>(() =>
  leftText.value === '' ? [''] : leftText.value.split('\n'),
);
const singleEditorHighlightEnabled = computed<boolean>(
  () => singleEditorLines.value.length <= SINGLE_HIGHLIGHT_MAX_LINES,
);

interface TextFindMatch {
  rowIndex: number;
  side: 'left' | 'right';
  lineNo: number;
  start: number;
  end: number;
}
const MAX_FIND_MATCHES = 50000;

const MAX_SEARCH_REGEX_LEN = 512;

function buildRawSearchRegex(
  query: string,
  opts: { caseSensitive: boolean; wholeWord: boolean; regex: boolean },
): { re: RegExp | null; error: string | null } {
  if (!query) return { re: null, error: null };
  if (opts.regex) {
    const unsafeReason = isPotentiallyUnsafeRegex(query, MAX_SEARCH_REGEX_LEN);
    if (unsafeReason) {
      return { re: null, error: unsafeReason };
    }
  }
  try {
    let pattern = opts.regex ? query : escapeRegExp(query);
    if (opts.wholeWord) {
      pattern = `\\b(?:${pattern})\\b`;
    }
    const flags = opts.caseSensitive ? 'g' : 'gi';
    return { re: new RegExp(pattern, flags), error: null };
  } catch (err) {
    return { re: null, error: err instanceof Error ? err.message : String(err) };
  }
}

const rawFindRegexState = computed(() =>
  buildRawSearchRegex(debouncedFindQuery.value, {
    caseSensitive: findCaseSensitive.value,
    wholeWord: findWholeWord.value,
    regex: findRegex.value,
  }),
);

const findRegexError = computed<string | null>(() => rawFindRegexState.value.error);

const allFindMatches = computed<TextFindMatch[]>(() => {
  const reSrc = rawFindRegexState.value.re;
  if (!reSrc) return [];
  const re = new RegExp(reSrc.source, reSrc.flags);
  const out: TextFindMatch[] = [];
  if (isSingleFileMode.value) {
    const lines = leftText.value === '' ? [] : leftText.value.split('\n');
    for (let i = 0; i < lines.length && out.length < MAX_FIND_MATCHES; i++) {
      const line = lines[i];
      re.lastIndex = 0;
      let m: RegExpExecArray | null;
      while ((m = re.exec(line)) !== null) {
        out.push({
          rowIndex: i,
          side: 'left',
          lineNo: i + 1,
          start: m.index,
          end: m.index + m[0].length,
        });
        if (out.length >= MAX_FIND_MATCHES) break;
        if (m[0].length === 0) {
          re.lastIndex += 1;
          if (re.lastIndex > line.length) break;
        }
      }
    }
    return out;
  }
  if (!diffResult.value) return [];
  const rows = diffResult.value.rows;
  for (let i = 0; i < rows.length && out.length < MAX_FIND_MATCHES; i++) {
    const r = rows[i];
    if (r.leftText && r.leftLineNo != null) {
      re.lastIndex = 0;
      let m: RegExpExecArray | null;
      while ((m = re.exec(r.leftText)) !== null) {
        out.push({
          rowIndex: r.rowIndex,
          side: 'left',
          lineNo: r.leftLineNo,
          start: m.index,
          end: m.index + m[0].length,
        });
        if (out.length >= MAX_FIND_MATCHES) break;
        if (m[0].length === 0) {
          re.lastIndex += 1;
          if (re.lastIndex > r.leftText.length) break;
        }
      }
    }
    if (out.length < MAX_FIND_MATCHES && r.rightText && r.rightLineNo != null) {
      re.lastIndex = 0;
      let m: RegExpExecArray | null;
      while ((m = re.exec(r.rightText)) !== null) {
        out.push({
          rowIndex: r.rowIndex,
          side: 'right',
          lineNo: r.rightLineNo,
          start: m.index,
          end: m.index + m[0].length,
        });
        if (out.length >= MAX_FIND_MATCHES) break;
        if (m[0].length === 0) {
          re.lastIndex += 1;
          if (re.lastIndex > r.rightText.length) break;
        }
      }
    }
  }
  return out;
});

const matchedRowSet = computed<Set<number>>(() => {
  const set = new Set<number>();
  for (const m of allFindMatches.value) set.add(m.rowIndex);
  return set;
});

const totalMatchCount = computed<number>(() => allFindMatches.value.length);

const findMatchCounterText = computed<string>(() => {
  if (findRegexError.value) return t('findInvalidRegex');
  const total = totalMatchCount.value;
  if (total === 0) return '0 / 0';
  const totalLabel = total >= MAX_FIND_MATCHES ? `${MAX_FIND_MATCHES}+` : String(total);
  const cur = activeMatchIndex.value >= 0 && activeMatchIndex.value < total ? activeMatchIndex.value + 1 : 0;
  return `${cur} / ${totalLabel}`;
});

watch([debouncedFindQuery, findCaseSensitive, findWholeWord, findRegex], () => {
  const list = allFindMatches.value;
  if (list.length === 0) {
    activeMatchIndex.value = -1;
    return;
  }
  let idx = list.findIndex((m) => m.rowIndex >= activeRowIndex.value);
  if (idx < 0) idx = 0;
  activeMatchIndex.value = idx;
  if (showFind.value && !findBarRef.value?.isReplaceInputFocused()) {
    jumpToRow(list[idx].rowIndex);
  }
});

watch(allFindMatches, (list) => {
  if (list.length === 0) activeMatchIndex.value = -1;
  else if (activeMatchIndex.value >= list.length) activeMatchIndex.value = list.length - 1;
});

const sortedBookmarks = computed<number[]>(() =>
  Array.from(bookmarkedRows.value).sort((a, b) => a - b),
);

interface MinimapBlock {
  key: string;
  kind: DiffRowKind | 'moved';
  topPct: number;
  heightPct: number;
}

const minimapHunkBlocks = computed<MinimapBlock[]>(() => {
  const hunks = diffResult.value?.hunks ?? [];
  const totalItems = activeItemCount.value;
  if (hunks.length === 0 || totalItems === 0) return [];
  const map = viewMode.value === 'sideBySide' ? rowToSideDisplayIdx.value : rowToUnifiedDisplayIdx.value;

  const maxMarkers = 350;
  const step = hunks.length > maxMarkers ? hunks.length / maxMarkers : 1;
  const count = Math.min(hunks.length, maxMarkers);
  const out: MinimapBlock[] = [];
  for (let i = 0; i < count; i++) {
    const h = hunks[Math.floor(i * step)];
    const startDi = map[h.startRow];
    const endDi = map[h.endRow];
    if (startDi < 0) continue;
    const span = Math.max(1, endDi >= startDi ? endDi - startDi + 1 : 1);
    out.push({
      key: `h-${h.id}`,
      kind: h.movedId != null ? 'moved' : h.kind,
      topPct: (startDi / totalItems) * 100,
      heightPct: Math.max(1.2, (span / totalItems) * 100),
    });
  }
  return out;
});

const minimapMatchPositions = computed<Array<{ key: string; topPct: number }>>(() => {
  const totalItems = activeItemCount.value;
  if (totalItems === 0 || matchedRowSet.value.size === 0) return [];
  const map = viewMode.value === 'sideBySide' ? rowToSideDisplayIdx.value : rowToUnifiedDisplayIdx.value;
  const all = Array.from(matchedRowSet.value);
  const maxMarkers = 300;
  const step = all.length > maxMarkers ? all.length / maxMarkers : 1;
  const count = Math.min(all.length, maxMarkers);
  const out: Array<{ key: string; topPct: number }> = [];
  for (let i = 0; i < count; i++) {
    const rIdx = all[Math.floor(i * step)];
    const di = map[rIdx];
    if (di >= 0) out.push({ key: `m-${rIdx}`, topPct: (di / totalItems) * 100 });
  }
  return out;
});

const minimapBookmarkPositions = computed<Array<{ key: string; topPct: number }>>(() => {
  const totalItems = activeItemCount.value;
  if (totalItems === 0 || sortedBookmarks.value.length === 0) return [];
  const map = viewMode.value === 'sideBySide' ? rowToSideDisplayIdx.value : rowToUnifiedDisplayIdx.value;
  const out: Array<{ key: string; topPct: number }> = [];
  for (const rIdx of sortedBookmarks.value) {
    const di = map[rIdx];
    if (di >= 0) out.push({ key: `b-${rIdx}`, topPct: (di / totalItems) * 100 });
  }
  return out;
});

// ---------- Navigation: Row, Hunk, Moved Block, Bookmark, Go to Line, Find ----------

function scrollToDisplayForRow(rowIndex: number) {
  const map = viewMode.value === 'sideBySide' ? rowToSideDisplayIdx.value : rowToUnifiedDisplayIdx.value;
  const di = map[rowIndex];
  if (di >= 0) {
    vList.scrollToIndex(di, 'center', true);
    scheduleRibbonUpdate();
  }
}

function unfoldCodeRegionsForRow(rowIndex: number): boolean {
  const row = diffResult.value?.rows[rowIndex];
  if (!row) return false;
  let unfolded = false;
  if (row.leftLineNo != null && codeFold.isLineHidden('left', row.leftLineNo)) {
    for (const region of codeFold.leftRegions.value) {
      if (
        codeFold.isCollapsed('left', region.startLine) &&
        row.leftLineNo > region.startLine &&
        row.leftLineNo <= region.endLine
      ) {
        codeFold.setFold('left', region.startLine, false);
        unfolded = true;
      }
    }
  }
  if (row.rightLineNo != null && codeFold.isLineHidden('right', row.rightLineNo)) {
    for (const region of codeFold.rightRegions.value) {
      if (
        codeFold.isCollapsed('right', region.startLine) &&
        row.rightLineNo > region.startLine &&
        row.rightLineNo <= region.endLine
      ) {
        codeFold.setFold('right', region.startLine, false);
        unfolded = true;
      }
    }
  }
  return unfolded;
}

function jumpToRow(rowIndex: number) {
  activeRowIndex.value = rowIndex;
  const codeUnfolded = unfoldCodeRegionsForRow(rowIndex);
  const expanded = expandFoldContaining(rowIndex);
  if (expanded || codeUnfolded) {
    void nextTick(() => {
      vList.rebuild(false);
      scrollToDisplayForRow(rowIndex);
    });
    return;
  }
  const map = viewMode.value === 'sideBySide' ? rowToSideDisplayIdx.value : rowToUnifiedDisplayIdx.value;
  if (map[rowIndex] >= 0) {
    scrollToDisplayForRow(rowIndex);
  } else if (filterMode.value !== 'all') {
    filterMode.value = 'all';
    void nextTick(() => {
      vList.rebuild(false);
      scrollToDisplayForRow(rowIndex);
    });
  }
}

function jumpToMovedTarget(block: MovedBlock, direction: 'toRight' | 'toLeft') {
  const targetRow = direction === 'toRight' ? block.rightStartRow : block.leftStartRow;
  flashMovedId.value = block.id;
  if (flashMovedTimer != null) window.clearTimeout(flashMovedTimer);
  flashMovedTimer = window.setTimeout(() => {
    flashMovedId.value = null;
  }, 1500);
  jumpToRow(targetRow);
}

function jumpActiveRowMovedPartner() {
  const row = activeRow.value;
  if (!row) return;
  if (row.leftMovedId != null) {
    const b = movedBlockMap.value.get(row.leftMovedId);
    if (b) jumpToMovedTarget(b, 'toRight');
  } else if (row.rightMovedId != null) {
    const b = movedBlockMap.value.get(row.rightMovedId);
    if (b) jumpToMovedTarget(b, 'toLeft');
  }
}

function jumpHunk(step: 1 | -1) {
  const rows = diffResult.value?.rows ?? [];
  const rawHunks = diffResult.value?.hunks ?? [];
  const hunks = rawHunks.filter((h) => {
    for (let ri = h.startRow; ri <= h.endRow && ri < rows.length; ri++) {
      const r = rows[ri];
      if (!r.manuallyIgnored && r.kind !== 'equal' && r.kind !== 'unimportant') return true;
    }
    return false;
  });
  if (hunks.length === 0) return;
  let next = activeHunkIdx.value + step;
  if (next >= hunks.length) next = 0;
  if (next < 0) next = hunks.length - 1;
  activeHunkIdx.value = next;
  jumpToRow(hunks[next].startRow);
  recordMacroStepIfActive({ type: step === 1 ? 'nextDiff' : 'prevDiff' });
}

function toggleBookmarkForRow(row: ExtendedDiffRow, preferSide: 'left' | 'right' = 'left') {
  const targetSide: 'left' | 'right' | null =
    preferSide === 'left'
      ? row.leftLineNo != null
        ? 'left'
        : row.rightLineNo != null
          ? 'right'
          : null
      : row.rightLineNo != null
        ? 'right'
        : row.leftLineNo != null
          ? 'left'
          : null;
  if (!targetSide) return;
  const lineNo = targetSide === 'left' ? row.leftLineNo! : row.rightLineNo!;
  textBookmarks.toggleBookmark(targetSide, lineNo);
  recordMacroStepIfActive({ type: 'toggleBookmark', side: targetSide, line: lineNo });
}

function toggleBookmarkAtActiveRow() {
  if (isSingleFileMode.value) {
    const ta = singleEditorTaRef.value;
    const cursorPos = ta ? ta.selectionStart : 0;
    const lineNo = leftText.value.slice(0, cursorPos).split('\n').length;
    textBookmarks.toggleBookmark('left', Math.max(1, lineNo));
    recordMacroStepIfActive({ type: 'toggleBookmark', side: 'left', line: Math.max(1, lineNo) });
    return;
  }
  const row = activeRow.value;
  if (row) toggleBookmarkForRow(row, 'left');
}

function jumpBookmark(step: 1 | -1) {
  if (isSingleFileMode.value) {
    const bms = [...textBookmarks.leftBookmarks.value].sort((a, b) => a - b);
    if (bms.length === 0) {
      emit('notify', t('text.proEditor.noBookmarks'), 'info');
      return;
    }
    const ta = singleEditorTaRef.value;
    const curLine = ta ? leftText.value.slice(0, ta.selectionStart).split('\n').length : 1;
    const target =
      step === 1
        ? bms.find((ln) => ln > curLine) ?? bms[0]
        : [...bms].reverse().find((ln) => ln < curLine) ?? bms[bms.length - 1];
    scrollSingleEditorToLine(target);
    return;
  }
  const list = sortedBookmarks.value;
  if (list.length === 0) {
    emit('notify', t('text.proEditor.noBookmarks'), 'info');
    return;
  }
  if (step === 1) {
    const next = list.find((idx) => idx > activeRowIndex.value) ?? list[0];
    jumpToRow(next);
  } else {
    const prev = [...list].reverse().find((idx) => idx < activeRowIndex.value) ?? list[list.length - 1];
    jumpToRow(prev);
  }
}

function toggleGotoBar() {
  showGoto.value = !showGoto.value;
  if (showGoto.value) {
    void nextTick(() => {
      gotoInputRef.value?.focus();
      gotoInputRef.value?.select();
    });
  }
}

function jumpToLineNumber() {
  const parsed = Number.parseInt(gotoLineInput.value.trim(), 10);
  if (!Number.isFinite(parsed) || parsed < 1) {
    emit('notify', tr('请输入有效的正整数行号', 'Please enter a valid positive line number'), 'info');
    return;
  }
  if (isSingleFileMode.value) {
    scrollSingleEditorToLine(parsed);
    showGoto.value = false;
    return;
  }
  const rows = diffResult.value?.rows ?? [];
  if (rows.length === 0) return;

  const exact = rows.find((r) =>
    gotoSide.value === 'left' ? r.leftLineNo === parsed : r.rightLineNo === parsed,
  );
  if (exact) {
    jumpToRow(exact.rowIndex);
    showGoto.value = false;
    return;
  }

  const lastMatchingSide = [...rows]
    .reverse()
    .find((r) => (gotoSide.value === 'left' ? r.leftLineNo != null : r.rightLineNo != null));
  if (lastMatchingSide) {
    jumpToRow(lastMatchingSide.rowIndex);
    const maxLine = (gotoSide.value === 'left' ? lastMatchingSide.leftLineNo : lastMatchingSide.rightLineNo) ?? 0;
    emit(
      'notify',
      t('msg.text.jumpedMaxLine', { line: maxLine }),
      'info',
    );
  }
}

function onMinimapClick(ev: MouseEvent) {
  const totalItems = activeItemCount.value;
  if (totalItems === 0) return;
  const rect = (ev.currentTarget as HTMLElement).getBoundingClientRect();
  const ratio = Math.max(0, Math.min(1, (ev.clientY - rect.top) / rect.height));
  const di = Math.floor(ratio * (totalItems - 1));
  vList.scrollToIndex(di, 'center', false);
  scheduleRibbonUpdate();
}

function openFindBar(focusReplace = false) {
  showFind.value = true;
  void nextTick(() => {
    if (focusReplace) {
      findBarRef.value?.focusReplace();
    } else {
      findBarRef.value?.focusFind();
    }
  });
}

function findStep(step: 1 | -1) {
  const q = findQuery.value;
  if (!q) return;
  if (!isSingleFileMode.value && (!diffResult.value || diffResult.value.rows.length === 0)) return;
  if (debouncedFindQuery.value !== q) {
    debouncedFindQuery.value = q;
  }
  if (findRegexError.value) {
    emit('notify', `${t('findInvalidRegex')}: ${findRegexError.value}`, 'error');
    return;
  }
  const list = allFindMatches.value;
  if (list.length === 0) {
    activeMatchIndex.value = -1;
    emit('notify', t('msg.text.notFound', { query: q }), 'info');
    return;
  }
  let nextIdx: number;
  if (activeMatchIndex.value >= 0 && activeMatchIndex.value < list.length) {
    nextIdx = (activeMatchIndex.value + step + list.length) % list.length;
  } else if (step === 1) {
    nextIdx = list.findIndex((m) => m.rowIndex >= activeRowIndex.value);
    if (nextIdx < 0) nextIdx = 0;
  } else {
    nextIdx = -1;
    for (let i = list.length - 1; i >= 0; i--) {
      if (list[i].rowIndex <= activeRowIndex.value) {
        nextIdx = i;
        break;
      }
    }
    if (nextIdx < 0) nextIdx = list.length - 1;
  }
  activeMatchIndex.value = nextIdx;
  const hit = list[nextIdx];
  if (isSingleFileMode.value) {
    scrollSingleEditorToLine(hit.lineNo, hit.start, hit.end);
  } else {
    jumpToRow(hit.rowIndex);
  }
}

async function replaceCurrentMatch(advanceAfter: boolean) {
  const side = replaceTargetSide.value;
  if (!guardWritable(side) || computing.value) return;
  const q = findQuery.value;
  if (!q) return;
  if (debouncedFindQuery.value !== q) {
    debouncedFindQuery.value = q;
  }
  const compiled = buildRawSearchRegex(q, {
    caseSensitive: findCaseSensitive.value,
    wholeWord: findWholeWord.value,
    regex: findRegex.value,
  });
  if (compiled.error || !compiled.re) {
    emit('notify', `${t('findInvalidRegex')}${compiled.error ? `: ${compiled.error}` : ''}`, 'error');
    return;
  }
  const list = allFindMatches.value;
  if (list.length === 0) {
    emit('notify', t('msg.text.notFound', { query: q }), 'info');
    return;
  }
  let matchIdx = activeMatchIndex.value;
  if (matchIdx < 0 || matchIdx >= list.length || list[matchIdx].side !== side) {
    const startSearch = matchIdx >= 0 ? matchIdx : 0;
    let picked = -1;
    for (let offset = 0; offset < list.length; offset++) {
      const idx = (startSearch + offset) % list.length;
      if (list[idx].side === side) {
        picked = idx;
        break;
      }
    }
    if (picked < 0) {
      emit(
        'notify',
        t('msg.text.notFoundOnSide', {
          side: side === 'left' ? t('leftSide') : t('rightSide'),
          query: q,
        }),
        'info',
      );
      return;
    }
    matchIdx = picked;
    activeMatchIndex.value = matchIdx;
  }

  const target = list[matchIdx];
  const src = side === 'left' ? leftText.value : rightText.value;
  const lines = src.split('\n');
  const lineIdx = target.lineNo - 1;
  if (lineIdx < 0 || lineIdx >= lines.length) return;
  const line = lines[lineIdx];
  const matchedSlice = line.slice(target.start, target.end);
  let replacement = replaceQuery.value;
  if (findRegex.value) {
    const singleFlags = findCaseSensitive.value ? '' : 'i';
    const singleRe = new RegExp(compiled.re.source, singleFlags);
    replacement = matchedSlice.replace(singleRe, replaceQuery.value);
  }
  lines[lineIdx] = `${line.slice(0, target.start)}${replacement}${line.slice(target.end)}`;
  pushUndo();
  if (side === 'left') {
    leftText.value = lines.join('\n');
    leftDirty.value = true;
  } else {
    rightText.value = lines.join('\n');
    rightDirty.value = true;
  }
  await computeDiff();

  const updatedList = allFindMatches.value;
  if (updatedList.length === 0) {
    activeMatchIndex.value = -1;
    return;
  }
  const cursorCol = target.start + replacement.length;
  let nextIdx = updatedList.findIndex(
    (m) =>
      m.side === side &&
      (m.lineNo > target.lineNo || (m.lineNo === target.lineNo && m.start >= cursorCol)),
  );
  if (nextIdx < 0) {
    nextIdx = updatedList.findIndex((m) => m.side === side);
  }
  if (nextIdx < 0) {
    nextIdx = Math.min(matchIdx, updatedList.length - 1);
  }
  activeMatchIndex.value = nextIdx;
  if (advanceAfter && nextIdx >= 0) {
    const nextHit = updatedList[nextIdx];
    if (isSingleFileMode.value) {
      scrollSingleEditorToLine(nextHit.lineNo, nextHit.start, nextHit.end);
    } else {
      jumpToRow(nextHit.rowIndex);
    }
  }
}

function replaceAll(side: 'left' | 'right') {
  if (!guardWritable(side)) return;
  const q = findQuery.value;
  if (!q || computing.value) return;
  const compiled = buildRawSearchRegex(q, {
    caseSensitive: findCaseSensitive.value,
    wholeWord: findWholeWord.value,
    regex: findRegex.value,
  });
  if (compiled.error || !compiled.re) {
    emit('notify', `${t('findInvalidRegex')}${compiled.error ? `: ${compiled.error}` : ''}`, 'error');
    return;
  }
  const src = side === 'left' ? leftText.value : rightText.value;
  let replacements = 0;
  const singleFlags = findCaseSensitive.value ? '' : 'i';
  const singleRe = findRegex.value ? new RegExp(compiled.re.source, singleFlags) : null;
  const next = src.replace(compiled.re, (match) => {
    replacements += 1;
    return singleRe ? match.replace(singleRe, replaceQuery.value) : replaceQuery.value;
  });
  if (replacements === 0) {
    emit(
      'notify',
      t('msg.text.replaceNoMatch', {
        side: side === 'left' ? t('leftSide') : t('rightSide'),
        query: q,
      }),
      'info',
    );
    return;
  }
  pushUndo();
  if (side === 'left') {
    leftText.value = next;
    leftDirty.value = true;
  } else {
    rightText.value = next;
    rightDirty.value = true;
  }
  recordMacroStepIfActive({
    type: 'replaceRegex',
    side,
    pattern: compiled.re.source,
    replacement: replaceQuery.value,
    flags: compiled.re.flags,
  });
  void computeDiff();
  emit(
    'notify',
    t('msg.text.replacedCount', {
      side: side === 'left' ? t('leftSide') : t('rightSide'),
      count: replacements,
    }),
    'success',
  );
}

// ---------- Export Patch / HTML / Open Apply Patch ----------

async function doCopyDiffMarkdown() {
  try {
    const leftName = leftPathInput.value || leftLabel.value || 'left.txt';
    const rightName = rightPathInput.value || rightLabel.value || 'right.txt';
    const patch = await exportUnifiedPatch(leftName, rightName, leftText.value, rightText.value, 3);
    if (!patch.trim()) {
      emit('notify', tr('两侧内容完全一致，无可复制差异', 'Both sides are identical — no diff to copy'), 'info');
      return;
    }
    const md = `\`\`\`diff\n${patch.trimEnd()}\n\`\`\``;
    await writeClipboardText(md);
    emit('notify', tr('已复制 Markdown Diff 补丁到剪贴板，可直接粘贴到聊天或 PR', 'Copied Markdown diff block to clipboard'), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function doExportPatch() {
  try {
    const leftName = leftPathInput.value || leftLabel.value || 'left.txt';
    const rightName = rightPathInput.value || rightLabel.value || 'right.txt';
    const patch = await exportUnifiedPatch(leftName, rightName, leftText.value, rightText.value, 3);
    const saved = await saveExportReport(`diff-${Date.now()}.patch`, patch, 'Unified Patch', ['patch', 'diff']);
    if (saved) emit('notify', t('msg.text.exportedPatch', { path: saved }), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function doExportHtml() {
  try {
    const leftDisplay = leftPathInput.value || leftLabel.value || 'Left';
    const rightDisplay = rightPathInput.value || rightLabel.value || 'Right';
    const title = `${basename(leftDisplay) || leftDisplay} vs ${basename(rightDisplay) || rightDisplay}`;
    const comments = reviewComments.value;
    const html =
      comments.length > 0
        ? await exportTextDiffHtmlWithComments(
            leftDisplay,
            rightDisplay,
            leftText.value,
            rightText.value,
            buildEffectiveDiffOptions(),
            comments,
            localeTag(),
          )
        : await exportTextDiffHtml(
            title,
            leftDisplay,
            rightDisplay,
            leftText.value,
            rightText.value,
            buildEffectiveDiffOptions(),
          );
    const saved = await saveExportReport(`text-diff-${Date.now()}.html`, html, 'HTML Report', ['html']);
    if (saved) emit('notify', t('msg.text.exportedHtml', { path: saved }), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function doExportRedlineHtml() {
  try {
    const leftDisplay = leftPathInput.value || leftLabel.value || tr('左侧文档', 'Left Document');
    const rightDisplay = rightPathInput.value || rightLabel.value || tr('右侧文档', 'Right Document');
    const leftTitle = basename(leftDisplay) || leftDisplay;
    const rightTitle = basename(rightDisplay) || rightDisplay;
    const comments = reviewComments.value;
    const html =
      comments.length > 0
        ? await exportDocumentRedlineHtmlWithComments(
            leftTitle,
            rightTitle,
            leftText.value,
            rightText.value,
            buildEffectiveDiffOptions(),
            comments,
            localeTag(),
          )
        : await exportDocumentRedlineHtml(
            leftTitle,
            rightTitle,
            leftText.value,
            rightText.value,
            buildEffectiveDiffOptions(),
            localeTag(),
          );
    const saved = await saveExportReport(
      `redline-report-${Date.now()}.html`,
      html,
      'HTML Report',
      ['html'],
    );
    if (saved) {
      emit(
        'notify',
        `${tr('已导出红线修订报告', 'Exported redline report')}: ${saved}`,
        'success',
      );
    }
  } catch (err) {
    emit('notify', localizeDisplayText(err instanceof Error ? err.message : String(err)), 'error');
  }
}

async function doExportDocxRedline() {
  try {
    const leftDisplay = leftPathInput.value || leftLabel.value || tr('左侧文档', 'Left Document');
    const rightDisplay = rightPathInput.value || rightLabel.value || tr('右侧文档', 'Right Document');
    const leftTitle = basename(leftDisplay) || leftDisplay;
    const rightTitle = basename(rightDisplay) || rightDisplay;
    const title = `${leftTitle} vs ${rightTitle}`;
    const outPath = await saveFileDialog(
      tr('导出 Word 修订文档 (.docx)', 'Export Word Redline (.docx)'),
      `redline-${Date.now()}.docx`,
      'Word Document',
      ['docx'],
    );
    if (!outPath) return;
    let author = 'ClearDiff';
    try {
      const savedAuthor = window.localStorage.getItem('cleardiff.reviewAuthor.v1');
      if (savedAuthor && savedAuthor.trim()) author = savedAuthor.trim();
    } catch {
      // ignore storage errors
    }
    const revCount = await exportDocxRedline(
      outPath,
      title,
      author,
      leftText.value,
      rightText.value,
      buildEffectiveDiffOptions(),
      reviewComments.value,
    );
    emit(
      'notify',
      `${tr('已导出 Word 修订文档 (.docx)', 'Exported Word Redline (.docx)')}: ${basename(outPath)} (${revCount})`,
      'success',
    );
  } catch (err) {
    emit('notify', localizeDisplayText(err instanceof Error ? err.message : String(err)), 'error');
  }
}

function openApplyPatchTab() {
  const target = leftPathInput.value.trim();
  const title = target ? `${tr('应用补丁', 'Apply Patch')}: ${basename(target)}` : tr('应用补丁', 'Apply Patch');
  emit('open-tab', 'patchApply', target, '', title);
}

// ---------- Display Formatting & Safe Search Highlighting ----------

function formatDisplayText(s: string): string {
  if (!showWhitespaceLocal.value) return s;
  return s.replace(/ /g, '·').replace(/\t/g, '→   ');
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

const compiledFindInfo = computed<{
  re: RegExp;
  hasHtmlMeta: boolean;
} | null>(() => {
  const rawQuery = debouncedFindQuery.value;
  if (!rawQuery) return null;
  const displayQuery = findRegex.value ? rawQuery : formatDisplayText(rawQuery);
  const built = buildRawSearchRegex(displayQuery, {
    caseSensitive: findCaseSensitive.value,
    wholeWord: findWholeWord.value,
    regex: findRegex.value,
  });
  if (!built.re) return null;
  return {
    re: built.re,
    hasHtmlMeta: findRegex.value || findWholeWord.value || /[&<>"']/.test(displayQuery),
  };
});

const highlightLineCache = new Map<string, string>();
const MAX_HIGHLIGHT_CACHE = 2500;

watch([showWhitespaceLocal, debouncedFindQuery, findCaseSensitive, findWholeWord, findRegex], () => {
  highlightLineCache.clear();
});

function renderHighlightedLine(text: string, lang: string): string {
  const cacheKey = `${lang}\0${text}`;
  const cached = highlightLineCache.get(cacheKey);
  if (cached !== undefined) {
    // Refresh LRU order
    highlightLineCache.delete(cacheKey);
    highlightLineCache.set(cacheKey, cached);
    return cached;
  }

  const display = formatDisplayText(text);
  const findInfo = compiledFindInfo.value;
  let rendered: string;
  if (!findInfo) {
    rendered = highlightCodeLine(display, lang);
  } else {
    const { re, hasHtmlMeta } = findInfo;
    re.lastIndex = 0;
    if (hasHtmlMeta) {
      let result = '';
      let lastIndex = 0;
      let m: RegExpExecArray | null;
      while ((m = re.exec(display)) !== null) {
        if (m[0].length === 0) {
          re.lastIndex += 1;
          if (re.lastIndex > display.length) break;
          continue;
        }
        result += escapeHtml(display.slice(lastIndex, m.index));
        result += `<mark class="find-hl">${escapeHtml(m[0])}</mark>`;
        lastIndex = m.index + m[0].length;
      }
      result += escapeHtml(display.slice(lastIndex));
      rendered = result;
    } else {
      const syntaxHtml = highlightCodeLine(display, lang);
      rendered = syntaxHtml
        .split(/(<[^>]+>|&(?:amp|lt|gt|quot|#39);)/g)
        .map((segment) => {
          if (!segment || segment.startsWith('<') || segment.startsWith('&')) return segment;
          re.lastIndex = 0;
          return segment.replace(re, (match) => (match ? `<mark class="find-hl">${match}</mark>` : ''));
        })
        .join('');
    }
  }

  if (highlightLineCache.size >= MAX_HIGHLIGHT_CACHE) {
    let evict = Math.floor(MAX_HIGHLIGHT_CACHE / 4);
    for (const k of highlightLineCache.keys()) {
      highlightLineCache.delete(k);
      if (--evict <= 0) break;
    }
  }
  highlightLineCache.set(cacheKey, rendered);
  return rendered;
}

interface HighlightSegment {
  text: string;
  matched: boolean;
}

function splitSpanForFind(span: InlineSpan): HighlightSegment[] {
  const display = formatDisplayText(span.text);
  const findInfo = compiledFindInfo.value;
  if (!findInfo || !display) return [{ text: display, matched: false }];

  const re = findInfo.re;
  re.lastIndex = 0;
  const parts: HighlightSegment[] = [];
  let pos = 0;
  let m: RegExpExecArray | null;
  while ((m = re.exec(display)) !== null) {
    if (m[0].length === 0) {
      re.lastIndex += 1;
      if (re.lastIndex > display.length) break;
      continue;
    }
    if (m.index > pos) {
      parts.push({ text: display.slice(pos, m.index), matched: false });
    }
    parts.push({ text: m[0], matched: true });
    pos = m.index + m[0].length;
  }
  if (parts.length === 0) return [{ text: display, matched: false }];
  if (pos < display.length) {
    parts.push({ text: display.slice(pos), matched: false });
  }
  return parts;
}

// ---------- Keyboard Shortcuts ----------

const OPEN_MODAL_SELECTOR =
  '[role="dialog"], .modal-card, .app-dialog-card, .cmd-palette, .cd-buy-card, .cd-fb-card, .cd-rem-card';

function handleKeydown(ev: KeyboardEvent) {
  if (!rootRef.value || rootRef.value.offsetParent === null) return;
  if (document.querySelector(OPEN_MODAL_SELECTOR)) return;

  const activeEl = document.activeElement;
  const inInput =
    activeEl &&
    (activeEl.tagName === 'INPUT' || activeEl.tagName === 'TEXTAREA' || activeEl.tagName === 'SELECT');
  const inForeignInput = inInput && !rootRef.value.contains(activeEl);
  if (inForeignInput) return;

  if (ev.key === 'F7') {
    ev.preventDefault();
    jumpHunk(ev.shiftKey ? -1 : 1);
  } else if (ev.key === 'F2') {
    ev.preventDefault();
    if (ev.ctrlKey || ev.metaKey) {
      toggleBookmarkAtActiveRow();
    } else {
      jumpBookmark(ev.shiftKey ? -1 : 1);
    }
  } else if (ev.altKey && !ev.ctrlKey && !ev.metaKey && !ev.shiftKey && ev.key.toLowerCase() === 'd') {
    ev.preventDefault();
    if (!isSingleFileMode.value) showLineDetails.value = !showLineDetails.value;
  } else if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === 'd') {
    ev.preventDefault();
    openMultiCursorPopover(true);
  } else if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === 'f') {
    ev.preventDefault();
    openFindBar(false);
  } else if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === 'h') {
    ev.preventDefault();
    openFindBar(true);
  } else if (ev.key === 'F3' && findQuery.value.length > 0) {
    ev.preventDefault();
    findStep(ev.shiftKey ? -1 : 1);
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'g') {
    ev.preventDefault();
    toggleGotoBar();
  } else if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && ev.key.toLowerCase() === 's') {
    ev.preventDefault();
    void (async () => {
      if (isSingleFileMode.value) {
        if (leftDirty.value || !leftPathInput.value.trim()) await saveSide('left');
      } else if (chunkModeActive.value) {
        if (leftDirty.value || rightDirty.value) await saveLargeWindowSide('both');
      } else {
        if (leftDirty.value) await saveSide('left');
        if (rightDirty.value) await saveSide('right');
      }
    })();
  } else if ((ev.ctrlKey || ev.metaKey) && !inInput && ev.key.toLowerCase() === 'z') {
    ev.preventDefault();
    if (ev.shiftKey) redo();
    else undo();
  } else if ((ev.ctrlKey || ev.metaKey) && !inInput && ev.key.toLowerCase() === 'y') {
    ev.preventDefault();
    redo();
  } else if (ev.key === 'Escape') {
    if (rowCtxMenu.value) {
      rowCtxMenu.value = null;
    } else if (activePopover.value) {
      activePopover.value = null;
    } else if (showGoto.value) {
      showGoto.value = false;
    } else if (showFind.value) {
      showFind.value = false;
    }
  }
}

function handleDocumentClick(ev: MouseEvent) {
  rowCtxMenu.value = null;
  if (!activePopover.value) return;
  const target = ev.target as Node | null;
  const containerMap: Record<ToolbarPopoverKind, HTMLElement | null> = {
    format: formatMenuRef.value,
    bookmarks: bookmarksMenuRef.value,
    fold: foldMenuRef.value,
    macros: macrosMenuRef.value,
    multicursor: multiCursorMenuRef.value,
    replacements: replacementsMenuRef.value,
    export: exportMenuRef.value,
    selfRange: selfRangeMenuRef.value,
    largeReplace: largeReplaceMenuRef.value,
  };
  const activeContainer = containerMap[activePopover.value];
  if (activeContainer && target && !activeContainer.contains(target)) {
    activePopover.value = null;
  }
}

watch(activePopover, (kind) => {
  if (!kind) return;
  const containerMap: Record<ToolbarPopoverKind, HTMLElement | null> = {
    format: formatMenuRef.value,
    bookmarks: bookmarksMenuRef.value,
    fold: foldMenuRef.value,
    macros: macrosMenuRef.value,
    multicursor: multiCursorMenuRef.value,
    replacements: replacementsMenuRef.value,
    export: exportMenuRef.value,
    selfRange: selfRangeMenuRef.value,
    largeReplace: largeReplaceMenuRef.value,
  };
  void nextTick(() => {
    const container = containerMap[kind];
    const panel = container?.querySelector<HTMLElement>(
      '.pro-popover, .format-popover, .format-menu, [role="region"], [role="menu"]',
    );
    clampPopoverToViewport(panel ?? null);
  });
});

watch(
  scrollContainer,
  (el) => {
    resizeObserver?.disconnect();
    resizeObserver = null;
    if (el) {
      scrollViewportWidth.value = el.clientWidth || 900;
    }
    if (el && typeof ResizeObserver !== 'undefined') {
      resizeObserver = new ResizeObserver(() => {
        scrollViewportWidth.value = el.clientWidth || 900;
        vList.updateRange(true);
        vList.measureNow();
        scheduleRibbonUpdate();
      });
      resizeObserver.observe(el);
      void nextTick(() => {
        vList.rebuild(false);
        vList.measureNow();
        scheduleRibbonUpdate();
      });
    }
  },
  { flush: 'post' },
);

onMounted(() => {
  window.addEventListener('keydown', handleKeydown);
  window.addEventListener('click', handleDocumentClick);
  if (props.enterprisePolicy === undefined) {
    void getEnterprisePolicy()
      .then((pol) => {
        loadedEnterprisePolicy.value = pol;
      })
      .catch(() => {});
  }
  void loadBoth();
});

onBeforeUnmount(() => {
  if (leftDirty.value || rightDirty.value) flushDraftNow();
  if (draftSaveTimer !== null) {
    window.clearTimeout(draftSaveTimer);
    draftSaveTimer = null;
  }
  window.removeEventListener('keydown', handleKeydown);
  window.removeEventListener('click', handleDocumentClick);
  if (ribbonRafId != null) window.cancelAnimationFrame(ribbonRafId);
  if (hScrollRafId != null) window.cancelAnimationFrame(hScrollRafId);
  if (recomputeTimer != null) window.clearTimeout(recomputeTimer);
  if (flashMovedTimer != null) window.clearTimeout(flashMovedTimer);
  if (findDebounceTimer != null) window.clearTimeout(findDebounceTimer);
  resizeObserver?.disconnect();
});
</script>

<template>
  <div ref="rootRef" class="session-view">
    <!-- Main Text Diff Toolbar -->
    <div class="session-toolbar">
      <template v-if="!isSingleFileMode">
        <button class="btn sm" @click="jumpHunk(-1)" :title="`${t('prevDiff')} (Shift+F7)`">
          <Icon name="arrowUp" :size="13" /> {{ t('prevDiff') }}
        </button>
        <button class="btn sm" @click="jumpHunk(1)" :title="`${t('nextDiff')} (F7)`">
          <Icon name="arrowDown" :size="13" /> {{ t('nextDiff') }}
        </button>
      </template>

      <!-- Bookmarks Popover (Ctrl+F2 / F2 / Shift+F2) -->
      <div ref="bookmarksMenuRef" class="pro-dropdown">
        <button
          type="button"
          class="btn sm"
          :class="{ active: activePopover === 'bookmarks' }"
          data-testid="btn-bookmarks-menu"
          :aria-expanded="activePopover === 'bookmarks'"
          :title="t('text.proEditor.toggleBookmark')"
          @click.stop="togglePopover('bookmarks')"
        >
          <span class="bm-btn-dot" aria-hidden="true" />
          <span>{{ t('text.proEditor.bookmarks') }}</span>
          <span v-if="textBookmarks.bookmarkCount.value > 0" class="fold-count-pill">
            {{ textBookmarks.bookmarkCount.value }}
          </span>
        </button>
        <div
          v-if="activePopover === 'bookmarks'"
          class="pro-popover"
          data-testid="bookmarks-popover"
          role="region"
          :aria-label="t('text.proEditor.bookmarks')"
          @click.stop
        >
          <div class="pro-popover-head">
            <span class="pro-popover-title">{{ t('text.proEditor.bookmarks') }}</span>
            <button
              type="button"
              class="btn ghost sm pro-icon-close"
              :aria-label="t('close')"
              @click="activePopover = null"
            >
              <Icon name="close" :size="12" />
            </button>
          </div>
          <div class="pro-popover-actions">
            <button
              type="button"
              class="btn sm"
              data-testid="btn-bookmark-toggle"
              @click="toggleBookmarkAtActiveRow"
            >
              {{ t('text.proEditor.toggleBookmark') }}
            </button>
            <div class="pro-popover-btn-row">
              <button
                type="button"
                class="btn sm"
                data-testid="btn-bookmark-prev"
                :disabled="sortedBookmarks.length === 0"
                @click="jumpBookmark(-1)"
              >
                {{ t('text.proEditor.prevBookmark') }}
              </button>
              <button
                type="button"
                class="btn sm"
                data-testid="btn-bookmark-next"
                :disabled="sortedBookmarks.length === 0"
                @click="jumpBookmark(1)"
              >
                {{ t('text.proEditor.nextBookmark') }}
              </button>
            </div>
          </div>
          <div v-if="bookmarkListItems.length === 0" class="pro-popover-empty">
            {{ t('text.proEditor.noBookmarks') }}
          </div>
          <ul v-else class="pro-popover-list" role="list">
            <li v-for="bm in bookmarkListItems" :key="bm.key" class="pro-popover-list-row">
              <button
                type="button"
                class="pro-popover-item"
                @click="jumpToLineForSide(bm.side, bm.line)"
              >
                <span class="side-pill" :class="bm.side">{{ bm.side === 'left' ? 'L' : 'R' }}{{ bm.line }}</span>
                <span class="pro-item-preview">{{ bm.preview || '—' }}</span>
              </button>
              <button
                type="button"
                class="btn ghost sm pro-item-remove"
                :title="t('trRemove')"
                :aria-label="t('trRemove')"
                @click="textBookmarks.removeBookmark(bm.side, bm.line)"
              >
                <Icon name="close" :size="11" />
              </button>
            </li>
          </ul>
          <div v-if="bookmarkListItems.length > 0" class="pro-popover-foot">
            <button
              type="button"
              class="btn sm danger"
              data-testid="btn-bookmark-clear"
              @click="textBookmarks.clearBookmarks()"
            >
              {{ t('text.proEditor.clearBookmarks') }}
            </button>
          </div>
        </div>
      </div>

      <template v-if="!isSingleFileMode">
        <div class="toolbar-sep" />

        <button class="btn sm" :class="{ active: filterMode === 'all' && !collapseUnchanged }" @click="setFilterMode('all')">{{ t('filterAll') }}</button>
        <button class="btn sm" :class="{ active: filterMode === 'diffs' }" @click="setFilterMode('diffs')">{{ t('filterDiffs') }}</button>
        <button class="btn sm" :class="{ active: filterMode === 'context' }" @click="setFilterMode('context')">{{ t('filterContext') }}</button>
        <button class="btn sm" :class="{ active: filterMode === 'same' }" @click="setFilterMode('same')">{{ t('filterSame') }}</button>

        <div class="toolbar-sep" />

        <!-- Side-by-Side vs Unified Inline Switcher -->
        <div class="view-segmented" role="group" :aria-label="tr('对比视图模式', 'Diff view mode')">
          <button
            class="seg-btn"
            :class="{ active: viewMode === 'sideBySide' && !editRawMode }"
            :title="tr('左右并排对比（含贝塞尔差异连线）', 'Side-by-side comparison with Bezier ribbons')"
            @click="setViewMode('sideBySide')"
          >
            {{ tr('并排', 'Split') }}
          </button>
          <button
            class="seg-btn"
            :class="{ active: viewMode === 'unified' && !editRawMode }"
            :title="tr('统一内联差异视图 (Unified Inline)', 'Unified inline diff view')"
            @click="setViewMode('unified')"
          >
            {{ tr('统一', 'Unified') }}
          </button>
        </div>
        <button
          class="btn sm"
          :class="{ active: collapseUnchanged }"
          :title="tr('折叠未变更代码片段（保留差异块上下 ±3 行上下文，可单独点击展开）', 'Collapse unchanged regions (±3 lines context)')"
          @click="toggleCollapseUnchanged"
        >
          ⋯ {{ tr('折叠未变更', 'Collapse') }}
          <span v-if="collapseUnchanged && collapsedLineTotal > 0" class="fold-count-pill">{{ collapsedLineTotal }}</span>
        </button>

        <!-- Semantic Structure Outline Toggle -->
        <button
          type="button"
          class="btn sm"
          :class="{ active: showSemanticOutline }"
          :aria-pressed="showSemanticOutline"
          data-testid="btn-semantic-outline"
          :title="t('text.semantic.title')"
          @click="toggleSemanticOutline"
        >
          {{ t('text.semantic.toggle') }}
        </button>

        <!-- Sync Code Fold Toggle + Fold All / Unfold All Popover -->
        <div ref="foldMenuRef" class="pro-dropdown fold-split-group">
          <button
            type="button"
            class="btn sm fold-main-btn"
            :class="{ active: codeFold.syncFold.value }"
            :aria-pressed="codeFold.syncFold.value"
            data-testid="btn-sync-fold"
            :title="t('text.proEditor.syncFold')"
            @click="toggleSyncFoldMode"
          >
            {{ t('text.proEditor.syncFold') }}
          </button>
          <button
            type="button"
            class="btn sm fold-caret-btn"
            :class="{ active: activePopover === 'fold' }"
            :aria-expanded="activePopover === 'fold'"
            :aria-label="t('text.proEditor.syncFold')"
            data-testid="btn-fold-menu"
            @click.stop="togglePopover('fold')"
          >
            ▾
          </button>
          <div
            v-if="activePopover === 'fold'"
            class="pro-popover pro-popover-compact"
            data-testid="fold-popover"
            role="region"
            :aria-label="t('text.proEditor.syncFold')"
            @click.stop
          >
            <button
              type="button"
              class="pro-popover-item"
              data-testid="btn-fold-all"
              @click="handleFoldAll"
            >
              {{ t('text.proEditor.foldAll') }}
            </button>
            <button
              type="button"
              class="pro-popover-item"
              data-testid="btn-unfold-all"
              @click="handleUnfoldAll"
            >
              {{ t('text.proEditor.unfoldAll') }}
            </button>
          </div>
        </div>

        <!-- Contextual Rich Office Format & Media Toggle -->
        <button
          v-if="hasOfficeDoc"
          type="button"
          class="btn sm"
          :class="{ active: includeRichDocFormat }"
          :aria-pressed="includeRichDocFormat"
          data-testid="btn-rich-doc-format"
          :title="t('text.docAdv.richFormatTip')"
          @click="toggleRichDocFormat"
        >
          {{ t('text.docAdv.richFormat') }}
        </button>

        <!-- Contextual Visual PDF Page Diff Toggle -->
        <button
          v-if="hasPdfDoc"
          type="button"
          class="btn sm"
          :class="{ active: showPdfVisual }"
          :aria-pressed="showPdfVisual"
          data-testid="btn-pdf-visual"
          :title="t('text.docAdv.pdfVisual')"
          @click="togglePdfVisual"
        >
          {{ t('text.docAdv.pdfVisual') }}
        </button>

        <!-- Contextual Office / OFD / EPUB Visual Page Diff Toggle -->
        <button
          v-if="hasOfficeVisualDoc"
          type="button"
          class="btn sm"
          :class="{ active: showOfficeVisual }"
          :aria-pressed="showOfficeVisual"
          data-testid="btn-office-visual-diff"
          :title="tr('逐页视觉渲染对比 Word / PowerPoint / OFD / EPUB / ODT / RTF 文档版式差异', 'Side-by-side visual page rendering comparison for Office, OFD & EPUB documents')"
          @click="toggleOfficeVisual"
        >
          {{ tr('文档版式视觉对比', 'Visual Page Diff') }}
        </button>

        <!-- Side-by-Side Markdown Rendered Diff Preview Toggle -->
        <button
          type="button"
          class="btn sm"
          :class="{ active: showMarkdownPreview, 'md-detected-btn': isMarkdownDoc && !showMarkdownPreview }"
          :aria-pressed="showMarkdownPreview"
          data-testid="btn-markdown-preview"
          :title="tr('左右并排渲染 Markdown 预览并高亮块级差异（同步滚动）', 'Side-by-side rendered Markdown diff preview with synchronized scroll')"
          @click="toggleMarkdownPreview"
        >
          <Icon name="file" :size="13" /> {{ tr('Markdown 预览对比', 'Markdown Preview') }}
        </button>

        <!-- Contextual Local Offline OCR Action (respects enterprisePolicy.disableOcr) -->
        <button
          v-if="hasOcrEligibleDoc && !ocrDisabledByPolicy"
          type="button"
          class="btn sm"
          :disabled="ocrRunning"
          data-testid="btn-local-ocr"
          :title="t('text.docAdv.ocrRun')"
          @click="runLocalOcr"
        >
          {{ ocrRunning ? t('text.docAdv.ocrRunning') : t('text.docAdv.ocrRun') }}
        </button>

        <button
          v-if="manualAlignAnchors.length > 0 || pendingAlignLeftLine != null"
          class="btn sm active"
          :title="tr('清除全部手动行对齐锚点并恢复自动差异对齐', 'Clear all manual line alignment anchors')"
          @click="clearManualAlignAnchors"
        >
          📌 {{
            pendingAlignLeftLine != null
              ? t('msg.text.pendingAlignClear', { line: pendingAlignLeftLine })
              : t('msg.text.alignedCountClear', { count: manualAlignAnchors.length })
          }}
        </button>
      </template>

      <div class="toolbar-sep" />

      <button
        type="button"
        class="btn sm"
        :class="{ active: isSingleFileMode }"
        data-testid="btn-single-file-edit"
        :title="tr('切换独立单文件文本编辑模式（全宽编辑器）', 'Toggle standalone single-file text edit mode')"
        @click="toggleSingleFileMode"
      >
        <Icon name="file" :size="13" /> {{ tr('单文件编辑', 'Text Edit') }}
      </button>
      <button
        v-if="!isSingleFileMode"
        class="btn sm"
        :class="{ active: editRawMode }"
        @click="editRawMode = !editRawMode; if (editRawMode) { showMarkdownPreview = false; showOfficeVisual = false; }"
      >
        <Icon name="edit" :size="13" /> {{ editRawMode ? tr('退出双栏源码编辑', 'Exit Raw Edit') : tr('直接编辑文本', 'Raw Edit') }}
      </button>
      <button
        class="btn sm"
        :disabled="undoStack.length === 0 || computing"
        :title="tr('撤销 (Ctrl+Z)', 'Undo (Ctrl+Z)')"
        :aria-label="tr('撤销', 'Undo')"
        @click="undo"
      >
        ↶
      </button>
      <button
        class="btn sm"
        :disabled="redoStack.length === 0 || computing"
        :title="tr('重做 (Ctrl+Y)', 'Redo (Ctrl+Y)')"
        :aria-label="tr('重做', 'Redo')"
        @click="redo"
      >
        ↷
      </button>
      <template v-if="!isSingleFileMode">
        <template v-if="hasMultiLineSelection">
          <button
            type="button"
            class="btn sm active"
            data-testid="btn-copy-selection-lr"
            :disabled="computing || rightLocked || !canCopySelectedRange"
            :title="tr('仅将当前选中的多行从左侧复制到右侧', 'Copy only selected lines from Left to Right')"
            @click="copySelectedRows('lr')"
          >
            {{ tr('复制选中行→右', 'Copy Selection → Right') }}
            <span class="fold-count-pill">{{ selectedRowCount }}</span>
          </button>
          <button
            type="button"
            class="btn sm active"
            data-testid="btn-copy-selection-rl"
            :disabled="computing || leftLocked || !canCopySelectedRange"
            :title="tr('仅将当前选中的多行从右侧复制到左侧', 'Copy only selected lines from Right to Left')"
            @click="copySelectedRows('rl')"
          >
            {{ tr('复制选中行←左', 'Copy Selection ← Left') }}
            <span class="fold-count-pill">{{ selectedRowCount }}</span>
          </button>
        </template>
        <template v-else>
          <button
            type="button"
            class="btn sm"
            data-testid="btn-copy-line-lr"
            :disabled="computing || rightLocked || !activeRow || activeRow.kind === 'equal'"
            :title="tr('仅将当前行从左侧复制到右侧（不影响同差异块其他行）', 'Copy only the current line from Left to Right')"
            @click="activeRow && copySingleLine(activeRow, 'lr')"
          >
            {{ tr('复制当前行→右', 'Copy Line → Right') }}
          </button>
          <button
            type="button"
            class="btn sm"
            data-testid="btn-copy-line-rl"
            :disabled="computing || leftLocked || !activeRow || activeRow.kind === 'equal'"
            :title="tr('仅将当前行从右侧复制到左侧（不影响同差异块其他行）', 'Copy only the current line from Right to Left')"
            @click="activeRow && copySingleLine(activeRow, 'rl')"
          >
            {{ tr('复制当前行←左', 'Copy Line ← Left') }}
          </button>
        </template>
        <button class="btn sm" :disabled="computing" @click="copyAll('lr')" :title="tr('全量覆盖右侧', 'Copy all Left to Right')">
          {{ tr('全部 →', 'All →') }}
        </button>
        <button class="btn sm" :disabled="computing" @click="copyAll('rl')" :title="tr('全量覆盖左侧', 'Copy all Right to Left')">
          {{ tr('← 全部', '← All') }}
        </button>
      </template>

      <!-- Structured Format & Semantic Sort Dropdown -->
      <div ref="formatMenuRef" class="format-dropdown">
        <button
          class="btn sm"
          :class="{ active: showFormatMenu }"
          :title="tr('结构化格式化与语义排序（双侧同步执行）', 'Structured formatting and semantic sorting (both sides)')"
          @click.stop="showFormatMenu = !showFormatMenu"
        >
          <Icon name="sparkle" :size="13" /> {{ tr('格式化/排序 ▾', 'Format/Sort ▾') }}
        </button>
        <div v-if="showFormatMenu" class="format-popover">
          <button class="format-item" @click="applyTransform('json')">
            <span>{ } {{ tr('格式化 JSON', 'Format JSON') }}</span>
            <span class="format-hint">{{ tr('2 空格缩进', '2-space indent') }}</span>
          </button>
          <button class="format-item" @click="applyTransform('json-sort')">
            <span>⇅ {{ tr('JSON 键排序对比', 'Sort JSON Keys') }}</span>
            <span class="format-hint">{{ tr('递归按字母序', 'Recursive A-Z') }}</span>
          </button>
          <button class="format-item" @click="applyTransform('xml')">
            <span>&lt;/&gt; {{ tr('格式化 XML', 'Format XML') }}</span>
            <span class="format-hint">{{ tr('标签层级对齐', 'Indent XML tree') }}</span>
          </button>
          <button class="format-item" @click="applyTransform('xml-sort')">
            <span>&lt;/&gt; {{ t('fmtXmlSort') }}</span>
            <span class="format-hint">A-Z attr</span>
          </button>
          <button class="format-item" @click="applyTransform('yaml-sort')">
            <span>YAML {{ t('fmtYamlSort') }}</span>
            <span class="format-hint">A-Z</span>
          </button>
          <button class="format-item" @click="applyTransform('toml-sort')">
            <span>TOML {{ t('fmtTomlSort') }}</span>
            <span class="format-hint">A-Z</span>
          </button>
          <button class="format-item" @click="applyTransform('ini-sort')">
            <span>INI {{ t('fmtIniSort') }}</span>
            <span class="format-hint">A-Z</span>
          </button>
          <div class="format-sep" />
          <button class="format-item" @click="applyTransform('lines-sort')">
            <span>A→Z {{ tr('按行排序', 'Sort Lines') }}</span>
            <span class="format-hint">{{ tr('字母升序', 'Ascending') }}</span>
          </button>
          <button class="format-item" @click="applyTransform('lines-sort-unique')">
            <span>A→Z {{ tr('按行排序并去重', 'Sort & Deduplicate') }}</span>
            <span class="format-hint">{{ tr('移除重复行', 'Remove dupes') }}</span>
          </button>
          <button class="format-item" @click="applyTransform('lines-reverse')">
            <span>⇅ {{ t('fmtReverseLines') }}</span>
          </button>
          <button class="format-item" @click="applyTransform('remove-blank-lines')">
            <span>✂ {{ t('fmtRemoveBlanks') }}</span>
          </button>
          <button class="format-item" @click="applyTransform('trim-trailing')">
            <span>✂ {{ tr('去除行尾空白', 'Trim Trailing WS') }}</span>
            <span class="format-hint">{{ tr('清理空格/Tab', 'Spaces & tabs') }}</span>
          </button>
          <div class="format-sep" />
          <div class="format-dedupe-head" @click.stop>
            <span class="format-dedupe-title">{{ tr('按行去重', 'Dedupe Lines') }}</span>
            <label class="format-dedupe-ci">
              <input
                v-model="dedupeCaseInsensitive"
                type="checkbox"
                data-testid="chk-dedupe-ignore-case"
              />
              {{ tr('忽略大小写', 'Ignore Case') }}
            </label>
          </div>
          <button
            v-if="!isSingleFileMode"
            type="button"
            class="format-item"
            data-testid="btn-dedupe-both"
            @click="applyDedupeLines('both')"
          >
            <span>≡ {{ tr('按行去重 (双侧)', 'Dedupe Lines (Both)') }}</span>
            <span class="format-hint">{{ tr('保留原顺序', 'Keep order') }}</span>
          </button>
          <button
            type="button"
            class="format-item"
            data-testid="btn-dedupe-left"
            @click="applyDedupeLines('left')"
          >
            <span>≡ {{ isSingleFileMode ? tr('按行去重', 'Dedupe Lines') : tr('按行去重 (左侧)', 'Dedupe Lines (Left)') }}</span>
            <span class="format-hint">{{ tr('保留原顺序', 'Keep order') }}</span>
          </button>
          <button
            v-if="!isSingleFileMode"
            type="button"
            class="format-item"
            data-testid="btn-dedupe-right"
            @click="applyDedupeLines('right')"
          >
            <span>≡ {{ tr('按行去重 (右侧)', 'Dedupe Lines (Right)') }}</span>
            <span class="format-hint">{{ tr('保留原顺序', 'Keep order') }}</span>
          </button>
        </div>
      </div>

      <!-- Macros Popover -->
      <div ref="macrosMenuRef" class="pro-dropdown">
        <button
          type="button"
          class="btn sm"
          :class="{ active: activePopover === 'macros' || textMacros.isRecording.value }"
          :aria-expanded="activePopover === 'macros'"
          data-testid="btn-macros-menu"
          :title="t('text.proEditor.macros')"
          @click.stop="togglePopover('macros')"
        >
          <span v-if="textMacros.isRecording.value" class="macro-rec-dot" aria-hidden="true" />
          <span>{{ t('text.proEditor.macros') }}</span>
        </button>
        <div
          v-if="activePopover === 'macros'"
          class="pro-popover"
          data-testid="macros-popover"
          role="region"
          :aria-label="t('text.proEditor.macros')"
          @click.stop
        >
          <div class="pro-popover-head">
            <span class="pro-popover-title">{{ t('text.proEditor.macros') }}</span>
            <button
              type="button"
              class="btn ghost sm pro-icon-close"
              :aria-label="t('close')"
              @click="activePopover = null"
            >
              <Icon name="close" :size="12" />
            </button>
          </div>
          <div class="pro-popover-actions">
            <button
              v-if="!textMacros.isRecording.value"
              type="button"
              class="btn sm primary"
              data-testid="btn-macro-record"
              @click="textMacros.startRecording"
            >
              {{ t('text.proEditor.macroRecord') }}
            </button>
            <div v-else class="pro-popover-btn-row">
              <button
                type="button"
                class="btn sm primary"
                data-testid="btn-macro-stop"
                @click="textMacros.stopAndSave"
              >
                {{ t('text.proEditor.macroStop') }} ({{ textMacros.currentSteps.value.length }})
              </button>
              <button
                type="button"
                class="btn sm"
                @click="textMacros.cancelRecording()"
              >
                {{ t('cancel') }}
              </button>
            </div>
          </div>
          <div v-if="textMacros.macros.value.length === 0" class="pro-popover-empty">
            {{ t('text.proEditor.macroEmpty') }}
          </div>
          <ul v-else class="pro-popover-list" role="list">
            <li v-for="macro in textMacros.macros.value" :key="macro.id" class="pro-popover-list-row">
              <span class="pro-macro-name" :title="macro.name">
                {{ macro.name }}
                <span class="pro-macro-steps">({{ macro.steps.length }})</span>
              </span>
              <button
                type="button"
                class="btn sm"
                :data-testid="`btn-macro-play-${macro.id}`"
                @click="textMacros.playMacro(macro.name)"
              >
                {{ t('text.proEditor.macroPlay') }}
              </button>
              <button
                type="button"
                class="btn sm ghost danger"
                :data-testid="`btn-macro-delete-${macro.id}`"
                @click="textMacros.deleteMacro(macro.name)"
              >
                {{ t('text.proEditor.macroDelete') }}
              </button>
            </li>
          </ul>
        </div>
      </div>

      <!-- Multi-Cursor Quick Replace Popover (Ctrl+D) -->
      <div ref="multiCursorMenuRef" class="pro-dropdown">
        <button
          type="button"
          class="btn sm"
          :class="{ active: activePopover === 'multicursor' }"
          :aria-expanded="activePopover === 'multicursor'"
          data-testid="btn-multicursor-menu"
          :title="t('text.proEditor.multiCursor')"
          :aria-label="t('text.proEditor.multiCursor')"
          @click.stop="activePopover === 'multicursor' ? (activePopover = null) : openMultiCursorPopover(false)"
        >
          Ctrl+D
        </button>
        <div
          v-if="activePopover === 'multicursor'"
          class="pro-popover align-right"
          data-testid="multicursor-popover"
          role="region"
          :aria-label="t('text.proEditor.multiCursor')"
          @click.stop
        >
          <div class="pro-popover-head">
            <span class="pro-popover-title">{{ t('text.proEditor.multiCursor') }}</span>
            <button
              type="button"
              class="btn ghost sm pro-icon-close"
              :aria-label="t('close')"
              @click="activePopover = null"
            >
              <Icon name="close" :size="12" />
            </button>
          </div>
          <div class="pro-popover-form">
            <label class="pro-field-row">
              <span class="pro-field-label">{{ t('replaceSideLabel') }}</span>
              <select v-model="multiCursorSide" class="select pro-field-input">
                <option value="left">{{ t('leftSide') }}</option>
                <option value="right">{{ t('rightSide') }}</option>
              </select>
            </label>
            <input
              ref="multiCursorFindInputRef"
              v-model="multiCursorNeedle"
              class="input mono"
              data-testid="multicursor-find-input"
              :placeholder="t('find')"
              :aria-label="t('find')"
              @keydown.enter.prevent="applyMultiCursorBatchEdit"
            />
            <input
              v-model="multiCursorReplacement"
              class="input mono"
              data-testid="multicursor-replace-input"
              :placeholder="t('replace')"
              :aria-label="t('replace')"
              @keydown.enter.prevent="applyMultiCursorBatchEdit"
            />
            <div class="pro-mc-footer">
              <span class="stat-pill blue" data-testid="multicursor-count">
                {{ t('text.proEditor.multiCursorCount', { count: multiCursorMatchCount }) }}
              </span>
              <button
                type="button"
                class="btn sm primary"
                data-testid="btn-multicursor-apply"
                :disabled="computing || multiCursorMatchCount === 0"
                @click="applyMultiCursorBatchEdit"
              >
                {{ t('text.proEditor.multiCursorApply') }}
              </button>
            </div>
          </div>
        </div>
      </div>

      <div class="toolbar-sep" />

      <template v-if="!isSingleFileMode">
        <button class="btn sm" :class="{ active: showRules }" @click="showRules = !showRules">
          <Icon name="sliders" :size="13" /> {{ t('rules') }}
        </button>

        <!-- Replacement Equivalence Rules Popover -->
        <div ref="replacementsMenuRef" class="pro-dropdown">
          <button
            type="button"
            class="btn sm"
            :class="{ active: activePopover === 'replacements' || replacementRules.length > 0 }"
            :aria-expanded="activePopover === 'replacements'"
            data-testid="btn-replacements-menu"
            :title="t('text.adv.replacements')"
            @click.stop="togglePopover('replacements')"
          >
            <span>{{ t('text.adv.replacements') }}</span>
            <span v-if="replacementRules.length > 0" class="fold-count-pill">{{ replacementRules.length }}</span>
          </button>
          <TextRulesPopover
            v-if="activePopover === 'replacements'"
            v-model:replacement-rules="replacementRules"
            mode="replacements"
            @rule-change="onRuleChange"
            @close="activePopover = null"
            @notify="(m, lv) => emit('notify', m, lv)"
          />
        </div>

        <!-- B6 Line Details Ruler Toggle (Alt+D) -->
        <button
          type="button"
          class="btn sm"
          :class="{ active: showLineDetails }"
          :aria-pressed="showLineDetails"
          data-testid="btn-line-details-toggle"
          :title="`${tr('行详情标尺', 'Line Details')} (Alt+D)`"
          @click="showLineDetails = !showLineDetails"
        >
          {{ tr('行详情标尺', 'Line Details') }}
        </button>

        <!-- B9 2-Way Merge Bottom Output Toggle -->
        <button
          type="button"
          class="btn sm"
          :class="{ active: showTwoWayMerge }"
          :aria-pressed="showTwoWayMerge"
          data-testid="btn-two-way-merge"
          :title="tr('打开底部双路合并输出面板，按差异块选择保留方案并保存', 'Open bottom 2-way merge output panel with per-hunk picker')"
          @click="toggleTwoWayMerge"
        >
          <Icon name="textMerge" :size="13" /> {{ tr('双路合并输出', '2-Way Merge Output') }}
        </button>

        <!-- Compare Selection vs Clipboard -->
        <button
          type="button"
          class="btn sm"
          data-testid="btn-compare-sel-clipboard"
          :title="tr('将当前选中行或当前差异块与剪贴板内容即时对比', 'Compare selected lines or current hunk with clipboard text')"
          @click="compareSelectionWithClipboard()"
        >
          <Icon name="clipboard" :size="13" /> {{ tr('选区与剪贴板对比', 'Selection vs Clipboard') }}
        </button>

        <!-- Compare Two Ranges Within Same File Popover -->
        <div ref="selfRangeMenuRef" class="pro-dropdown">
          <button
            type="button"
            class="btn sm"
            :class="{ active: activePopover === 'selfRange' || scopedCompareBackup?.mode === 'selfRange' }"
            :aria-expanded="activePopover === 'selfRange'"
            data-testid="btn-self-range-compare"
            :title="tr('在同一个文件内选取两段行号范围进行自对比', 'Compare two line ranges within the same file')"
            @click.stop="activePopover === 'selfRange' ? (activePopover = null) : openSelfRangePopover()"
          >
            {{ tr('同文件范围对比', 'Compare Two Ranges') }}
          </button>
          <div
            v-if="activePopover === 'selfRange'"
            class="pro-popover align-right"
            data-testid="self-range-popover"
            role="region"
            :aria-label="tr('同文件两段范围自对比', 'Compare Two Ranges in File')"
            @click.stop
          >
            <div class="pro-popover-head">
              <span class="pro-popover-title">{{ tr('同文件两段范围自对比', 'Compare Two Ranges in File') }}</span>
              <button
                type="button"
                class="btn ghost sm pro-icon-close"
                :aria-label="t('close')"
                @click="activePopover = null"
              >
                <Icon name="close" :size="12" />
              </button>
            </div>
            <div class="pro-popover-form">
              <label class="pro-field-row">
                <span class="pro-field-label">{{ tr('来源侧', 'Side') }}</span>
                <select
                  v-model="selfRangeSide"
                  class="select pro-field-input"
                  data-testid="select-self-range-side"
                >
                  <option value="left">{{ t('leftSide') }}</option>
                  <option value="right">{{ t('rightSide') }}</option>
                </select>
              </label>
              <div class="sr-range-row">
                <span class="sr-range-lbl">{{ tr('范围 A', 'Range A') }}</span>
                <input
                  v-model="selfRangeAStart"
                  type="number"
                  min="1"
                  :max="selfRangeLineTotal"
                  class="input mono sr-num-in"
                  data-testid="input-self-range-a-start"
                  :aria-label="tr('范围 A 起始行', 'Range A start line')"
                />
                <span>..</span>
                <input
                  v-model="selfRangeAEnd"
                  type="number"
                  min="1"
                  :max="selfRangeLineTotal"
                  class="input mono sr-num-in"
                  data-testid="input-self-range-a-end"
                  :aria-label="tr('范围 A 结束行', 'Range A end line')"
                />
              </div>
              <div class="sr-range-row">
                <span class="sr-range-lbl">{{ tr('范围 B', 'Range B') }}</span>
                <input
                  v-model="selfRangeBStart"
                  type="number"
                  min="1"
                  :max="selfRangeLineTotal"
                  class="input mono sr-num-in"
                  data-testid="input-self-range-b-start"
                  :aria-label="tr('范围 B 起始行', 'Range B start line')"
                />
                <span>..</span>
                <input
                  v-model="selfRangeBEnd"
                  type="number"
                  min="1"
                  :max="selfRangeLineTotal"
                  class="input mono sr-num-in"
                  data-testid="input-self-range-b-end"
                  :aria-label="tr('范围 B 结束行', 'Range B end line')"
                />
              </div>
              <div class="pro-mc-footer">
                <span class="sr-total-hint mono">1..{{ selfRangeLineTotal }}</span>
                <button
                  type="button"
                  class="btn sm primary"
                  data-testid="btn-run-self-range-compare"
                  @click="runSelfRangeCompare"
                >
                  {{ tr('开始对比', 'Compare') }}
                </button>
              </div>
            </div>
          </div>
        </div>

        <!-- Inline Diff Review Comments Drawer Toggle -->
        <button
          type="button"
          class="btn sm"
          :class="{ active: showReviewComments }"
          :aria-pressed="showReviewComments"
          data-testid="btn-review-comments"
          :title="tr('打开行内评审批注抽屉，按文件对自动保存并在导出报告与 Word 修订中嵌入', 'Toggle inline review comments drawer (persisted per file pair and embedded in exports)')"
          @click="showReviewComments = !showReviewComments"
        >
          {{ tr('评审批注', 'Review Comments') }}
          <span v-if="reviewComments.length > 0" class="fold-count-pill">
            {{ openReviewCommentCount > 0 ? openReviewCommentCount : reviewComments.length }}
          </span>
        </button>

        <!-- B7 Session Manual Ignore Selected Lines + Clear Badge -->
        <button
          type="button"
          class="btn sm"
          data-testid="btn-ignore-selected-lines"
          :disabled="!activeRow"
          :title="tr('本次会话忽略当前选中行（Shift+点击可多选行）', 'Ignore selected lines for this session (Shift+click for range)')"
          @click="ignoreSelectedLines()"
        >
          {{ tr('本次会话忽略选中行', 'Ignore Selected Lines (Session)') }}
        </button>
        <button
          v-if="manualIgnoreCount > 0"
          type="button"
          class="btn sm active"
          data-testid="btn-clear-manual-ignores"
          :title="tr('清除本次会话全部手动忽略行', 'Clear all session manual line ignores')"
          @click="clearManualIgnores"
        >
          {{ tr('清除手动忽略', 'Clear Manual Ignores') }}
          <span class="fold-count-pill">{{ manualIgnoreCount }}</span>
        </button>
      </template>
      <button
        class="btn sm"
        :class="{ active: showFind }"
        @click="showFind ? (showFind = false) : openFindBar()"
        :title="tr('查找与替换 (Ctrl+F)', 'Find & Replace (Ctrl+F)')"
      >
        <Icon name="search" :size="13" /> {{ t('find') }}
      </button>
      <button class="btn sm" :class="{ active: showGoto }" @click="toggleGotoBar" :title="tr('跳转到指定行 (Ctrl+G)', 'Go to line (Ctrl+G)')">
        # {{ tr('行号', 'Line') }}
      </button>
      <button class="btn sm" :class="{ active: wordWrap }" @click="wordWrap = !wordWrap" :title="tr('切换长行自动软换行', 'Toggle soft line wrap')">
        ↩ {{ tr('软换行', 'Wrap') }}
      </button>
      <button
        class="btn sm"
        :class="{ active: showWhitespaceLocal }"
        @click="showWhitespaceLocal = !showWhitespaceLocal"
        :title="tr('显示空格/制表符', 'Show whitespace symbols')"
        :aria-label="tr('显示空格/制表符', 'Show whitespace symbols')"
      >
        ¶
      </button>
      <button class="btn sm ghost" @click="clearBoth" :title="tr('清空左右两侧内容并重置', 'Clear both sides and reset')">
        <Icon name="trash" :size="13" /> {{ tr('清空重置', 'Clear') }}
      </button>

      <div style="flex: 1" />

      <span
        v-if="!isSingleFileMode && diffResult && (diffResult.movedBlocks?.length ?? 0) > 0"
        class="moved-stat-pill"
        :title="tr('已检测到移动代码块，点击行尾徽标跳转', 'Moved code blocks detected; click badge to jump')"
      >
        ⇄ {{ diffResult.movedBlocks?.length }} {{ tr('移动', 'moved') }}
      </span>
      <span
        v-if="!isSingleFileMode && diffResult?.approximate"
        class="approx-pill"
        :title="tr('大文件已启用快速模式以保持流畅', 'Fast large-file mode active')"
      >
        {{ tr('快速模式', 'Fast Mode') }}
      </span>

      <button
        class="btn sm"
        :class="{ primary: isSingleFileMode && leftDirty }"
        :disabled="!leftDirty && !isSingleFileMode"
        @click="saveSide('left')"
      >
        <Icon name="save" :size="13" /> {{ isSingleFileMode ? tr('保存', 'Save') : t('saveLeft') }}<span v-if="leftDirty">*</span>
      </button>
      <button v-if="!isSingleFileMode" class="btn sm" :disabled="!rightDirty" @click="saveSide('right')">
        <Icon name="save" :size="13" /> {{ t('saveRight') }}<span v-if="rightDirty">*</span>
      </button>

      <!-- Consolidated Export / Patch / Print Popover -->
      <div v-if="!isSingleFileMode" ref="exportMenuRef" class="pro-dropdown">
        <button
          type="button"
          class="btn sm"
          :class="{ active: activePopover === 'export' }"
          :aria-expanded="activePopover === 'export'"
          data-testid="btn-export-menu"
          @click.stop="togglePopover('export')"
        >
          <Icon name="export" :size="12" /> {{ t('exportReport') }} ▾
        </button>
        <div
          v-if="activePopover === 'export'"
          class="pro-popover pro-popover-compact align-right"
          data-testid="export-popover"
          role="region"
          :aria-label="t('exportReport')"
          @click.stop
        >
          <button
            type="button"
            class="pro-popover-item"
            @click="activePopover = null; doCopyDiffMarkdown()"
          >
            <Icon name="clipboard" :size="12" /> {{ t('trCopyDiff') }}
          </button>
          <button
            type="button"
            class="pro-popover-item"
            @click="activePopover = null; openApplyPatchTab()"
          >
            <Icon name="patchApply" :size="12" /> {{ t('trApplyPatch') }}
          </button>
          <button
            type="button"
            class="pro-popover-item"
            @click="activePopover = null; doExportPatch()"
          >
            {{ t('exportPatch') }}
          </button>
          <button
            type="button"
            class="pro-popover-item"
            @click="activePopover = null; doExportHtml()"
          >
            {{ t('exportHtml') }}
          </button>
          <button
            type="button"
            class="pro-popover-item"
            data-testid="btn-export-redline-html"
            :title="tr('导出合同/文档风格的行内删除线与新增下划线修订报告', 'Export document redline HTML report with inline deletions and insertions')"
            @click="activePopover = null; doExportRedlineHtml()"
          >
            {{ tr('导出红线修订报告', 'Export Redline Report') }}
          </button>
          <button
            type="button"
            class="pro-popover-item"
            data-testid="btn-export-docx-redline"
            :title="tr('导出带原生修订追踪与审阅批注的 Word (.docx) 修订文档', 'Export native Word (.docx) track-changes redline document with review comments')"
            @click="activePopover = null; doExportDocxRedline()"
          >
            {{ tr('导出 Word 修订文档 (.docx)', 'Export Word Redline (.docx)') }}
          </button>
          <button
            type="button"
            class="pro-popover-item"
            :title="t('printDiffTitle')"
            @click="activePopover = null; printDiffView()"
          >
            {{ t('printDiffBtn') }}
          </button>
        </div>
      </div>

      <button class="btn sm" @click="emit('save-session', leftPathInput, rightPathInput)">
        <Icon name="pin" :size="13" /> {{ t('saveSession') }}
      </button>
    </div>

    <div v-if="extractionBanner" class="doc-extract-banner" role="note" :title="extractionTitle">
      <span>{{ extractionBanner }}</span>
      <button
        class="btn sm ghost"
        type="button"
        @click="emit('open-tab', 'hexCompare', leftPathInput, rightPathInput)"
      >
        {{ t('docOpenHex') }}
      </button>
    </div>

    <!-- Rules Drawer -->
    <TextRulesPopover
      v-if="showRules && !isSingleFileMode"
      v-model:diff-options="diffOptions"
      v-model:unimportant-regex-input="unimportantRegexInput"
      v-model:ignore-columns-input="ignoreColumnsInput"
      v-model:ignore-delimited-rules="ignoreDelimitedRules"
      mode="rules"
      :parsed-ignore-columns-count="parsedIgnoreColumns.length"
      @rule-change="onRuleChange"
      @notify="(m, lv) => emit('notify', m, lv)"
    />

    <!-- Find & Replace Bar (Modularized Child Component) -->
    <TextFindReplaceBar
      v-if="showFind"
      ref="findBarRef"
      v-model:find-query="findQuery"
      v-model:replace-query="replaceQuery"
      v-model:replace-target-side="replaceTargetSide"
      v-model:find-case-sensitive="findCaseSensitive"
      v-model:find-whole-word="findWholeWord"
      v-model:find-regex="findRegex"
      :debounced-find-query="debouncedFindQuery"
      :find-regex-error="findRegexError"
      :total-match-count="totalMatchCount"
      :matched-row-count="matchedRowSet.size"
      :find-match-counter-text="findMatchCounterText"
      :computing="computing"
      :is-single-file-mode="isSingleFileMode"
      @find-step="findStep"
      @replace-current="replaceCurrentMatch"
      @replace-all="replaceAll"
      @close="showFind = false"
    />

    <!-- Go to Line Bar (Ctrl+G) -->
    <div v-if="showGoto" class="rules-bar">
      <span class="rule-select">
        {{ tr('跳转行号 (Ctrl+G):', 'Go to Line (Ctrl+G):') }}
        <select v-if="!isSingleFileMode" v-model="gotoSide" class="select" style="width: 82px">
          <option value="left">{{ tr('左侧行', 'Left') }}</option>
          <option value="right">{{ tr('右侧行', 'Right') }}</option>
        </select>
      </span>
      <input
        ref="gotoInputRef"
        v-model="gotoLineInput"
        type="number"
        min="1"
        class="input mono"
        style="width: 120px"
        :placeholder="tr('输入行号...', 'Line number...')"
        @keydown.enter.prevent="jumpToLineNumber"
      />
      <button class="btn sm primary" @click="jumpToLineNumber">{{ tr('跳转', 'Go') }}</button>
      <span style="color: var(--text-muted)">
        {{ t('msg.text.leftRightLineTotals', { left: leftLineTotal, right: rightLineTotal }) }}
      </span>
      <button
        class="btn ghost sm"
        style="margin-left: auto"
        :title="tr('关闭跳转栏 (Esc)', 'Close Go to Line (Esc)')"
        :aria-label="tr('关闭跳转栏', 'Close Go to Line')"
        @click="showGoto = false"
      >
        <Icon name="close" :size="13" />
      </button>
    </div>

    <!-- Unsaved Draft Recovery Banner -->
    <div v-if="pendingDraft" class="draft-recovery-banner" role="status">
      <span class="draft-banner-text">
        {{ t('msg.text.draftFoundBanner', { time: formatDraftTime(pendingDraft.savedAt) }) }}
      </span>
      <div class="draft-banner-actions">
        <button class="btn sm primary" @click="restorePendingDraft">
          {{ tr('恢复上次未保存草稿', 'Restore Draft') }}
        </button>
        <button class="btn sm" @click="discardPendingDraft">
          {{ tr('丢弃草稿', 'Discard') }}
        </button>
      </div>
    </div>

    <!-- Dual Path & Encoding Bar (or Full-Width Single File Path Bar in B11 Text Edit Mode) -->
    <div class="path-bar-grid" :class="{ 'single-file': isSingleFileMode }">
      <div class="path-box">
        <span class="side-pill left">{{ isSingleFileMode ? tr('文件', 'FILE') : t('leftSide') }}</span>
        <span v-if="leftLabel && !leftPathInput" class="virtual-label" :title="leftLabel">{{ leftLabel }}</span>
        <span
          v-if="leftConvertedByRule"
          class="converted-rule-badge"
          data-testid="badge-converted-left"
          :title="leftExtractionNote || leftConvertedByRule"
        >
          {{ tr('已转换预览', 'Converted preview') }}: {{ leftConvertedByRule }}
        </span>
        <input
          v-model="leftPathInput"
          class="input mono"
          :list="leftPathAuto.listId"
          autocomplete="off"
          :placeholder="
            leftLabel
              ? tr('输入本地路径以另存或加载...', 'Enter local path to load or save...')
              : isSingleFileMode
                ? tr('文件路径（支持拖拽打开、编码/换行符转换与直接编辑）...', 'File path (drag & drop, encoding/EOL convert & direct edit)...')
                : tr('左侧文件路径 (支持拖拽)...', 'Left file path (drag & drop supported)...')
          "
          @keydown.enter="loadSide('left')"
        />
        <datalist :id="leftPathAuto.listId">
          <option v-for="s in leftPathAuto.suggestions.value" :key="s" :value="s" />
        </datalist>
        <button
          class="btn sm"
          :class="{ active: leftLocked }"
          :title="leftLocked ? tr('左侧已锁定（只读），点击解锁', 'Left is locked (read-only) — click to unlock') : tr('锁定左侧防止误修改', 'Lock Left pane (read-only protection)')"
          @click="toggleLock('left')"
        >
          {{ leftLocked ? '🔒' : '🔓' }}
        </button>
        <button class="btn sm" :disabled="leftLocked" @click="pasteFromClipboard('left')" :title="tr('从剪贴板粘贴到左侧', 'Paste from clipboard to Left')">
          {{ tr('粘贴', 'Paste') }}
        </button>
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
        <button class="btn sm ghost" :disabled="!leftPathInput.trim()" :title="tr('从磁盘重新载入左侧文件', 'Reload Left from disk')" @click="reloadSideFromDisk('left')">
          <Icon name="refresh" :size="12" />
        </button>
        <button class="btn sm ghost" :title="tr('将左侧内容另存为新文件', 'Save Left As...')" @click="saveSide('left', true)">
          <Icon name="save" :size="12" />
        </button>
        <select
          v-model="leftEncoding"
          class="select"
          style="width: 94px"
          :aria-label="tr('左侧文件编码', 'Left encoding')"
          @change="onEncodingChange('left')"
        >
          <option v-for="e in ENCODINGS" :key="e" :value="e">{{ e }}</option>
        </select>
        <select v-model="leftEol" class="select" style="width: 64px" :aria-label="tr('左侧换行符', 'Left EOL')" @change="onEolChange('left')">
          <option value="LF">LF</option>
          <option value="CRLF">CRLF</option>
          <option value="CR">CR</option>
        </select>
      </div>
      <button
        v-if="!isSingleFileMode"
        class="btn ghost sm"
        @click="swapSides"
        :title="t('swap')"
        :aria-label="t('swap')"
      >
        <Icon name="swap" :size="14" />
      </button>
      <div v-if="!isSingleFileMode" class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <span v-if="rightLabel && !rightPathInput" class="virtual-label" :title="rightLabel">{{ rightLabel }}</span>
        <span
          v-if="rightConvertedByRule"
          class="converted-rule-badge"
          data-testid="badge-converted-right"
          :title="rightExtractionNote || rightConvertedByRule"
        >
          {{ tr('已转换预览', 'Converted preview') }}: {{ rightConvertedByRule }}
        </span>
        <input
          v-model="rightPathInput"
          class="input mono"
          :list="rightPathAuto.listId"
          autocomplete="off"
          :placeholder="
            rightLabel
              ? tr('输入本地路径以另存或加载...', 'Enter local path to load or save...')
              : tr('右侧文件路径 (支持拖拽)...', 'Right file path (drag & drop supported)...')
          "
          @keydown.enter="loadSide('right')"
        />
        <datalist :id="rightPathAuto.listId">
          <option v-for="s in rightPathAuto.suggestions.value" :key="s" :value="s" />
        </datalist>
        <button
          class="btn sm"
          :class="{ active: rightLocked }"
          :title="rightLocked ? tr('右侧已锁定（只读），点击解锁', 'Right is locked (read-only) — click to unlock') : tr('锁定右侧防止误修改', 'Lock Right pane (read-only protection)')"
          @click="toggleLock('right')"
        >
          {{ rightLocked ? '🔒' : '🔓' }}
        </button>
        <button class="btn sm" :disabled="rightLocked" @click="pasteFromClipboard('right')" :title="tr('从剪贴板粘贴到右侧', 'Paste from clipboard to Right')">
          {{ tr('粘贴', 'Paste') }}
        </button>
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
        <button class="btn sm ghost" :disabled="!rightPathInput.trim()" :title="tr('从磁盘重新载入右侧文件', 'Reload Right from disk')" @click="reloadSideFromDisk('right')">
          <Icon name="refresh" :size="12" />
        </button>
        <button class="btn sm ghost" :title="tr('将右侧内容另存为新文件', 'Save Right As...')" @click="saveSide('right', true)">
          <Icon name="save" :size="12" />
        </button>
        <select
          v-model="rightEncoding"
          class="select"
          style="width: 94px"
          :aria-label="tr('右侧文件编码', 'Right encoding')"
          @change="onEncodingChange('right')"
        >
          <option v-for="e in ENCODINGS" :key="e" :value="e">{{ e }}</option>
        </select>
        <select v-model="rightEol" class="select" style="width: 64px" :aria-label="tr('右侧换行符', 'Right EOL')" @change="onEolChange('right')">
          <option value="LF">LF</option>
          <option value="CRLF">CRLF</option>
          <option value="CR">CR</option>
        </select>
      </div>
    </div>

    <!-- Scoped Compare Banner (Selection vs Clipboard / Same-File Range Compare) -->
    <div
      v-if="scopedCompareBackup"
      class="scoped-compare-banner"
      data-testid="scoped-compare-banner"
      role="status"
    >
      <span class="scoped-banner-text">{{ scopedCompareBackup.bannerLabel }}</span>
      <button
        type="button"
        class="btn sm primary"
        data-testid="btn-restore-full-file"
        @click="restoreFullFileFromScopedCompare"
      >
        {{ tr('返回原文件', 'Restore Full File') }}
      </button>
    </div>

    <!-- Large-File (>64 MB) Streaming Chunk Navigation & Write-Back Bar (A3) -->
    <div v-if="chunkModeActive && !isSingleFileMode" class="td-chunk-bar">
      <div class="td-chunk-meta">
        <span class="td-chunk-info">
          {{
            t('largeChunkBanner', {
              cur: chunkWindowIndex + 1,
              total: chunkTotalWindows,
              leftStart: chunkLeftStartLine,
              rightStart: chunkRightStartLine,
            })
          }}
        </span>
        <span
          v-if="chunkResyncDeltaLines !== 0"
          class="stat-pill amber mono"
          data-testid="large-resync-delta-badge"
        >
          Δ {{ chunkResyncDeltaLines > 0 ? `+${chunkResyncDeltaLines}` : chunkResyncDeltaLines }} L
        </span>
        <span
          v-if="leftDirty || rightDirty"
          class="stat-pill amber"
          data-testid="large-dirty-indicator"
        >
          {{ tr('窗口待写回修改', 'Pending window edits') }}: {{ Math.max(1, chunkPendingEditCount) }}
        </span>
      </div>
      <div class="td-chunk-actions">
        <button
          v-if="leftDirty || rightDirty"
          type="button"
          class="btn sm primary"
          data-testid="btn-large-save-edits"
          :disabled="chunkSaving"
          :title="tr('将当前窗口内编辑流式写回磁盘大文件 (Ctrl+S)', 'Stream-save current window edits back to disk (Ctrl+S)')"
          @click="saveLargeWindowSide('both')"
        >
          <Icon name="save" :size="12" />
          {{ chunkSaving ? tr('写回中...', 'Saving...') : tr('写回大文件修改', 'Save Window Edits') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :disabled="chunkWindowIndex <= 0"
          @click="loadLargeChunkWindow(chunkWindowIndex - 1)"
        >
          {{ t('largeChunkPrev') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :disabled="chunkWindowIndex + 1 >= chunkTotalWindows"
          @click="loadLargeChunkWindow(chunkWindowIndex + 1)"
        >
          {{ t('largeChunkNext') }}
        </button>
        <button
          type="button"
          class="btn sm primary"
          :disabled="chunkScanningNext || chunkWindowIndex + 1 >= chunkTotalWindows"
          @click="jumpToNextLargeDiffWindow"
        >
          {{ chunkScanningNext ? t('largeChunkScanning') : t('largeChunkNextDiff') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ active: showLargeSearch }"
          data-testid="btn-large-search"
          @click="showLargeSearch = !showLargeSearch"
        >
          <Icon name="search" :size="12" /> {{ t('text.adv.largeSearch') }}
        </button>
        <div ref="largeReplaceMenuRef" class="pro-dropdown">
          <button
            type="button"
            class="btn sm"
            :class="{ active: activePopover === 'largeReplace' }"
            :aria-expanded="activePopover === 'largeReplace'"
            data-testid="btn-large-replace"
            @click.stop="togglePopover('largeReplace')"
          >
            {{ tr('流式批量替换', 'Streaming Replace') }}
          </button>
          <div
            v-if="activePopover === 'largeReplace'"
            class="pro-popover align-right"
            data-testid="large-replace-popover"
            role="region"
            :aria-label="tr('大文件流式批量替换', 'Large-File Streaming Replace')"
            @click.stop
          >
            <div class="pro-popover-head">
              <span class="pro-popover-title">{{ tr('流式批量替换', 'Streaming Replace') }}</span>
              <button
                type="button"
                class="btn ghost sm pro-icon-close"
                :aria-label="t('close')"
                @click="activePopover = null"
              >
                <Icon name="close" :size="12" />
              </button>
            </div>
            <div class="pro-popover-form">
              <label class="pro-field-row">
                <span class="pro-field-label">{{ t('replaceSideLabel') }}</span>
                <select
                  v-model="largeReplaceSide"
                  class="select pro-field-input"
                  data-testid="select-large-replace-side"
                >
                  <option value="left">{{ t('leftSide') }}</option>
                  <option value="right">{{ t('rightSide') }}</option>
                </select>
              </label>
              <input
                v-model="largeReplaceQuery"
                class="input mono"
                data-testid="input-large-replace-query"
                :placeholder="tr('查找文本或正则...', 'Find text or regex...')"
                :aria-label="t('find')"
              />
              <input
                v-model="largeReplaceReplacement"
                class="input mono"
                data-testid="input-large-replace-replacement"
                :placeholder="tr('替换为...', 'Replace with...')"
                :aria-label="t('replace')"
              />
              <div class="lr-check-row">
                <label class="rule-check">
                  <input v-model="largeReplaceCaseSensitive" type="checkbox" data-testid="chk-large-replace-case" />
                  Aa
                </label>
                <label class="rule-check">
                  <input v-model="largeReplaceIsRegex" type="checkbox" data-testid="chk-large-replace-regex" />
                  {{ t('text.adv.isRegex') }}
                </label>
                <label class="rule-check">
                  <input v-model="largeReplaceCreateBak" type="checkbox" data-testid="chk-large-replace-bak" />
                  .bak
                </label>
              </div>
              <button
                type="button"
                class="btn sm primary"
                data-testid="btn-large-replace-run"
                :disabled="largeReplaceRunning || !largeReplaceQuery"
                @click="runLargeTextReplace"
              >
                {{ largeReplaceRunning ? tr('正在流式替换...', 'Replacing...') : tr('执行流式替换', 'Run Streaming Replace') }}
              </button>
            </div>
          </div>
        </div>
        <button
          type="button"
          class="btn sm"
          data-testid="btn-large-export-patch"
          :disabled="largePatchExporting"
          @click="runLargeExportPatch"
        >
          <Icon name="export" :size="12" /> {{ t('text.adv.largeExportPatch') }}
        </button>
        <form style="display: inline-flex; align-items: center; gap: 4px" @submit.prevent="handleJumpChunkSubmit">
          <input
            v-model="chunkJumpInput"
            type="number"
            min="1"
            :max="chunkTotalWindows"
            class="input"
            style="width: 68px; height: 24px; font-size: 11.5px"
            :aria-label="t('largeChunkJumpLabel')"
          />
          <button type="submit" class="btn sm ghost">{{ t('largeChunkJumpLabel') }}</button>
        </form>
      </div>
    </div>

    <!-- Large-File Cross-Window Streaming Search Panel -->
    <div v-if="chunkModeActive && showLargeSearch" class="td-large-search" data-testid="large-search-panel">
      <div class="td-large-search-row">
        <select v-model="largeSearchSide" class="select" style="width: 82px" :aria-label="t('replaceSideLabel')">
          <option value="left">{{ t('leftSide') }}</option>
          <option value="right">{{ t('rightSide') }}</option>
        </select>
        <input
          v-model="largeSearchQuery"
          class="input mono"
          style="width: 240px"
          data-testid="large-search-input"
          :placeholder="t('text.adv.largeSearch')"
          :aria-label="t('text.adv.largeSearch')"
          @keydown.enter.prevent="runLargeTextSearch"
        />
        <label class="rule-check">
          <input v-model="largeSearchRegex" type="checkbox" />
          {{ t('text.adv.isRegex') }}
        </label>
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-large-search-run"
          :disabled="largeSearchRunning || !largeSearchQuery.trim()"
          @click="runLargeTextSearch"
        >
          {{ t('find') }}
        </button>
        <span v-if="largeSearchMatches.length > 0" class="stat-pill blue mono">
          {{ largeSearchMatches.length }}{{ largeSearchTruncated ? '+' : '' }}
        </span>
        <button
          type="button"
          class="btn xs ghost"
          style="margin-inline-start: auto"
          :aria-label="t('close')"
          @click="showLargeSearch = false"
        >
          <Icon name="close" :size="12" />
        </button>
      </div>
      <ul v-if="largeSearchMatches.length > 0" class="td-large-search-list" role="list">
        <li v-for="(m, idx) in largeSearchMatches" :key="`${m.windowIndex}:${m.lineNumber}:${idx}`">
          <button
            type="button"
            class="pro-popover-item"
            @click="jumpToLargeSearchMatch(m)"
          >
            <span class="side-pill" :class="largeSearchSide">L{{ m.lineNumber }} (#{{ m.windowIndex + 1 }})</span>
            <span class="pro-item-preview mono">{{ m.linePreview }}</span>
          </button>
        </li>
      </ul>
    </div>

    <!-- Standalone Single-File Text Editor Workspace (B11) -->
    <div v-if="isSingleFileMode" class="sf-editor-workspace" data-testid="single-file-editor-workspace">
      <div
        v-if="showLineNums && !wordWrap"
        ref="singleEditorGutterRef"
        class="sf-gutter"
        :style="scrollPaneStyle"
      >
        <button
          v-for="(_, idx) in singleEditorLines"
          :key="idx"
          type="button"
          class="sf-ln-btn"
          :class="{ bookmarked: textBookmarks.hasBookmark('left', idx + 1) }"
          :title="t('text.proEditor.toggleBookmark')"
          @click="textBookmarks.toggleBookmark('left', idx + 1)"
        >
          <span v-if="textBookmarks.hasBookmark('left', idx + 1)" class="bm-dot" aria-hidden="true" />
          <span>{{ idx + 1 }}</span>
        </button>
      </div>
      <div class="sf-editor-stage" :style="scrollPaneStyle">
        <pre
          v-if="singleEditorHighlightEnabled"
          ref="singleEditorPreRef"
          class="sf-highlight-backdrop"
          :class="{ wrap: wordWrap }"
          aria-hidden="true"
        ><div
          v-for="(line, idx) in singleEditorLines"
          :key="idx"
          class="sf-hl-line"
          v-html="line ? renderHighlightedLine(line, leftLang) : '&nbsp;'"
        /></pre>
        <textarea
          ref="singleEditorTaRef"
          v-model="leftText"
          class="sf-textarea"
          :class="{ wrap: wordWrap, 'has-overlay': singleEditorHighlightEnabled }"
          :readonly="leftLocked"
          spellcheck="false"
          data-testid="single-file-textarea"
          :placeholder="tr('在此直接编辑文本，支持语法高亮、查找替换、书签、宏与 Ctrl+S 保存...', 'Type or edit text here with syntax highlighting, find & replace, bookmarks, macros & Ctrl+S save...')"
          @blur="rawLeftUndoCaptured = false"
          @input="onRawInput('left')"
          @scroll.passive="onSingleEditorScroll"
        />
      </div>
    </div>

    <!-- Raw Direct Dual Editor Mode -->
    <div v-else-if="editRawMode" class="raw-edit-grid">
      <textarea
        v-model="leftText"
        class="raw-textarea"
        :class="{ wrap: wordWrap }"
        :style="scrollPaneStyle"
        :readonly="leftLocked"
        spellcheck="false"
        :placeholder="tr('在此直接编辑或粘贴左侧文本...', 'Type or paste Left text directly...')"
        @blur="rawLeftUndoCaptured = false"
        @input="onRawInput('left')"
      />
      <textarea
        v-model="rightText"
        class="raw-textarea"
        :class="{ wrap: wordWrap }"
        :style="scrollPaneStyle"
        :readonly="rightLocked"
        spellcheck="false"
        :placeholder="tr('在此直接编辑或粘贴右侧文本...', 'Type or paste Right text directly...')"
        @blur="rawRightUndoCaptured = false"
        @input="onRawInput('right')"
      />
    </div>

    <!-- Visual PDF Page Diff Pane -->
    <PdfVisualComparePane
      v-else-if="showPdfVisual && hasPdfDoc"
      :left-path="leftPathInput"
      :right-path="rightPathInput"
      :left-password="leftPdfPassword"
      :right-password="rightPdfPassword"
      :ocr-disabled="ocrDisabledByPolicy"
      @close="showPdfVisual = false"
      @ocr-text="handleOcrTextApplied"
    />

    <!-- Visual Office / OFD / EPUB Page Diff Pane -->
    <div
      v-else-if="showOfficeVisual && hasOfficeVisualDoc"
      class="ov-pane"
      data-testid="office-visual-pane"
      role="region"
      :aria-label="tr('文档版式视觉对比', 'Visual Page Diff')"
    >
      <div class="ov-toolbar">
        <span class="ov-title">{{ tr('文档版式视觉对比', 'Visual Page Diff') }}</span>
        <div class="ov-nav">
          <button
            type="button"
            class="btn sm"
            data-testid="btn-office-visual-prev"
            :disabled="officeVisualLoading || officeVisualPageIndex <= 0"
            @click="stepOfficeVisualPage(-1)"
          >
            {{ tr('上一页', 'Prev Page') }}
          </button>
          <span class="mono ov-page-label" data-testid="office-visual-page-label">
            {{ officeVisualPageIndex + 1 }} / {{ officeVisualTotalPages }}
          </span>
          <button
            type="button"
            class="btn sm"
            data-testid="btn-office-visual-next"
            :disabled="officeVisualLoading || officeVisualPageIndex + 1 >= officeVisualTotalPages"
            @click="stepOfficeVisualPage(1)"
          >
            {{ tr('下一页', 'Next Page') }}
          </button>
        </div>
        <button
          type="button"
          class="btn sm"
          :class="{ active: officeVisualOverlay }"
          :aria-pressed="officeVisualOverlay"
          data-testid="btn-office-visual-overlay"
          :disabled="!officeVisualResult?.diffOverlayDataUrl"
          @click="officeVisualOverlay = !officeVisualOverlay"
        >
          {{ tr('差异叠加层', 'Diff Overlay') }}
        </button>
        <span
          v-if="officeVisualResult"
          class="stat-pill"
          :class="officeVisualResult.visualIdentical ? 'green' : officeVisualResult.mismatchPercent > 5 ? 'red' : 'amber'"
          data-testid="office-visual-mismatch-pill"
        >
          {{
            officeVisualResult.visualIdentical
              ? tr('0.00% 视觉一致', '0.00% Identical')
              : `${officeVisualResult.mismatchPercent.toFixed(2)}% ${tr('差异', 'Diff')}`
          }}
        </span>
        <span v-if="officeVisualResult?.renderer" class="ov-renderer-tag mono">
          {{ officeVisualResult.renderer }}
        </span>
        <div style="flex: 1" />
        <button
          type="button"
          class="btn sm"
          :disabled="officeVisualLoading"
          @click="loadOfficeVisualPage(officeVisualPageIndex)"
        >
          <Icon name="refresh" :size="12" /> {{ tr('刷新', 'Refresh') }}
        </button>
        <button
          type="button"
          class="btn sm ghost"
          data-testid="btn-office-visual-close"
          :aria-label="t('close')"
          @click="showOfficeVisual = false"
        >
          <Icon name="close" :size="13" />
        </button>
      </div>

      <div v-if="officeVisualLoading" class="ov-state">
        {{ tr('正在渲染文档页面对比...', 'Rendering visual document pages...') }}
      </div>
      <div v-else-if="officeVisualError" class="ov-state ov-error">
        {{ officeVisualError }}
      </div>
      <div v-else-if="officeVisualResult" class="ov-canvas">
        <div v-if="officeVisualOverlay && officeVisualResult.diffOverlayDataUrl" class="ov-overlay-wrap">
          <div class="ov-card-head">
            <span class="side-pill out">{{ tr('差异叠加图', 'Diff Overlay') }}</span>
            <span class="mono ov-dim">{{ officeVisualResult.width }} × {{ officeVisualResult.height }}</span>
          </div>
          <img
            :src="officeVisualResult.diffOverlayDataUrl"
            class="ov-page-img"
            :alt="tr('文档差异叠加预览图', 'Visual page diff overlay')"
          />
        </div>
        <div v-else class="ov-side-grid">
          <div class="ov-page-card">
            <div class="ov-card-head">
              <span class="side-pill left">{{ t('leftSide') }}</span>
              <span class="ov-card-name mono">{{ basename(leftPathInput) || leftLabel || t('leftSide') }}</span>
              <span v-if="officeVisualResult.left" class="mono ov-dim">
                {{ officeVisualResult.left.width }} × {{ officeVisualResult.left.height }}
              </span>
            </div>
            <img
              v-if="officeVisualResult.left?.dataUrl"
              :src="officeVisualResult.left.dataUrl"
              class="ov-page-img"
              :alt="tr('左侧文档页面预览', 'Left document page preview')"
            />
            <div v-else class="ov-missing">
              {{ tr('左侧文档无此页', 'No page on Left document') }}
            </div>
          </div>
          <div class="ov-page-card">
            <div class="ov-card-head">
              <span class="side-pill right">{{ t('rightSide') }}</span>
              <span class="ov-card-name mono">{{ basename(rightPathInput) || rightLabel || t('rightSide') }}</span>
              <span v-if="officeVisualResult.right" class="mono ov-dim">
                {{ officeVisualResult.right.width }} × {{ officeVisualResult.right.height }}
              </span>
            </div>
            <img
              v-if="officeVisualResult.right?.dataUrl"
              :src="officeVisualResult.right.dataUrl"
              class="ov-page-img"
              :alt="tr('右侧文档页面预览', 'Right document page preview')"
            />
            <div v-else class="ov-missing">
              {{ tr('右侧文档无此页', 'No page on Right document') }}
            </div>
          </div>
        </div>
        <div v-if="officeVisualResult.summary" class="ov-summary">
          {{ officeVisualResult.summary }}
        </div>
      </div>
    </div>

    <!-- Zero-XSS Side-by-Side Markdown Rendered Diff Preview -->
    <MarkdownDiffPreview
      v-else-if="showMarkdownPreview"
      :left-text="leftText"
      :right-text="rightText"
      :left-title="basename(leftPathInput) || leftLabel || tr('左侧文档', 'Left Document')"
      :right-title="basename(rightPathInput) || rightLabel || tr('右侧文档', 'Right Document')"
      @close="showMarkdownPreview = false"
      @jump-line="handleMarkdownJumpLine"
    />

    <!-- Synchronized Virtualized Diff Workspace -->
    <div v-else class="td-workspace" @wheel="onWorkspaceWheel">
      <!-- Structural Semantic Outline Drawer -->
      <SemanticOutlineDrawer
        v-if="showSemanticOutline"
        :result="semanticResult"
        :hide-cosmetic="semanticHideCosmetic"
        :active-entry-id="activeSemanticEntryId"
        :loading="semanticLoading"
        @toggle-hide-cosmetic="semanticHideCosmetic = !semanticHideCosmetic"
        @jump="jumpToSemanticEntry"
        @close="showSemanticOutline = false"
      />

      <!-- Vertical Diff Overview Minimap (Aligned with Display Items) -->
      <div
        class="td-minimap"
        :title="tr('点击快速定位差异、书签或搜索匹配位置', 'Click to jump to diff, bookmark, or search match')"
        @click="onMinimapClick"
      >
        <div
          class="td-mini-viewport"
          :style="{ top: `${viewportThumb.topPct}%`, height: `${viewportThumb.heightPct}%` }"
        />
        <div
          v-for="hb in minimapHunkBlocks"
          :key="hb.key"
          class="td-mini-block"
          :class="`k-${hb.kind}`"
          :style="{ top: `${hb.topPct}%`, height: `${hb.heightPct}%` }"
        />
        <div
          v-for="mm in minimapMatchPositions"
          :key="mm.key"
          class="td-mini-mark find"
          :style="{ top: `${mm.topPct}%` }"
        />
        <div
          v-for="bm in minimapBookmarkPositions"
          :key="bm.key"
          class="td-mini-mark bm"
          :style="{ top: `${bm.topPct}%` }"
        />
      </div>

      <!-- Synchronized Virtualized Diff Table -->
      <div
        ref="scrollContainer"
        class="td-scroll"
        :class="{ wrap: wordWrap }"
        :style="scrollPaneStyle"
        @scroll.passive="onScroll"
        @mouseup="syncDomSelectedRowRange"
        @keyup="syncDomSelectedRowRange"
      >
        <div
          v-if="activeItemCount > 0"
          class="td-rows-wrap"
          :style="{ height: `${vList.totalHeight.value}px` }"
        >
          <!-- IntelliJ IDEA SVG Bezier Connecting Ribbons (Sticky Viewport Layer) -->
          <div v-if="viewMode === 'sideBySide'" class="td-ribbon-sticky">
            <svg
              class="td-ribbon-svg"
              :style="{
                left: `${ribbonBox.left}px`,
                width: `${ribbonBox.width}px`,
                height: `${ribbonBox.height}px`,
              }"
              :viewBox="`0 0 ${Math.max(1, ribbonBox.width)} ${Math.max(1, ribbonBox.height)}`"
              preserveAspectRatio="none"
            >
              <g
                v-for="rb in ribbons"
                :key="rb.hunkId"
                :class="['td-ribbon-group', `rk-${rb.kind}`, { active: rb.active, hovered: rb.hovered }]"
              >
                <path :d="rb.fillPath" class="td-ribbon-fill" />
                <path :d="rb.topPath" class="td-ribbon-edge" />
                <path :d="rb.bottomPath" class="td-ribbon-edge" />
              </g>
            </svg>
          </div>

          <!-- Top Virtual Spacer -->
          <div class="td-vpad" :style="{ height: `${vList.padTop.value}px` }" />

          <!-- SIDE-BY-SIDE VIEW (Virtualized) -->
          <template v-if="viewMode === 'sideBySide'">
            <template
              v-for="vi in vList.visibleIndexes.value"
              :key="sideDisplayItems[vi] ? sideItemKey(sideDisplayItems[vi]) : `sv-${vi}`"
            >
              <template v-if="sideDisplayItems[vi]">
                <!-- Collapsible Unchanged Fragment Expand Bar -->
                <div
                  v-if="sideDisplayItems[vi].type === 'fold'"
                  :data-vi="vi"
                  class="td-fold-bar"
                  role="button"
                  tabindex="0"
                  :title="tr('点击展开此未变更代码片段', 'Click to expand unchanged lines')"
                  @click="expandFold((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).id)"
                  @keydown.enter.prevent="expandFold((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).id)"
                  @keydown.space.prevent="expandFold((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).id)"
                >
                  <span class="fold-dots">⋯</span>
                  <span>
                    {{ t('msg.diff.expandUnchanged', { count: (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).count }) }}
                  </span>
                  <span
                    v-if="
                      (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).leftRange ||
                      (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).rightRange
                    "
                    class="fold-range"
                  >
                    ({{
                      [
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).leftRange,
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).rightRange,
                      ]
                        .filter(Boolean)
                        .join(' · ')
                    }})
                  </span>
                  <span class="fold-dots">⋯</span>
                </div>

                <!-- Side-by-Side Row -->
                <div
                  v-else
                  :data-vi="vi"
                  :data-row="(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex"
                  class="td-row"
                  :class="[
                    `k-${(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.kind}`,
                    {
                      'no-ln': !showLineNums,
                      active: activeRowIndex === (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex,
                      'selected-range': isRowInSelectedRange((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex),
                      'manually-ignored': Boolean((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.manuallyIgnored),
                      'find-match': matchedRowSet.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex),
                      bookmarked: bookmarkedRows.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex),
                      'manual-aligned': anchoredRowSet.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex),
                      'hunk-hovered':
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.hunkId != null &&
                        hoveredHunkId === (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.hunkId,
                      'moved-flash':
                        flashMovedId !== null &&
                        ((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftMovedId === flashMovedId ||
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightMovedId === flashMovedId),
                    },
                  ]"
                  @click="onDiffRowClick((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex, $event)"
                  @contextmenu="openRowContextMenu((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, $event)"
                  @mouseenter="onRowHover((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.hunkId)"
                  @mouseleave="onRowHover(null)"
                >
                  <!-- Left Line Number Gutter -->
                  <div
                    v-if="showLineNums"
                    class="td-ln"
                    :class="{
                      bookmarked:
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo != null &&
                        textBookmarks.hasBookmark(
                          'left',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo!,
                        ),
                    }"
                    role="button"
                    tabindex="0"
                    :title="t('text.proEditor.toggleBookmark')"
                    @click.stop="toggleBookmarkForRow((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'left')"
                    @keydown.enter.prevent.stop="toggleBookmarkForRow((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'left')"
                    @keydown.space.prevent.stop="toggleBookmarkForRow((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'left')"
                  >
                    <span
                      v-if="
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo != null &&
                        textBookmarks.hasBookmark(
                          'left',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo!,
                        )
                      "
                      class="bm-dot"
                      aria-hidden="true"
                    />
                    <button
                      v-if="
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo != null &&
                        leftFoldStartMap.has(
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo!,
                        )
                      "
                      type="button"
                      class="td-fold-chevron"
                      :aria-label="t('text.proEditor.syncFold')"
                      @click.stop="
                        codeFold.toggleFold(
                          'left',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo!,
                        )
                      "
                    >
                      {{
                        codeFold.isCollapsed(
                          'left',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo!,
                        )
                          ? '▸'
                          : '▾'
                      }}
                    </button>
                    <span>{{ (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo ?? '' }}</span>
                  </div>

                  <!-- Left Code Cell -->
                  <div
                    class="td-code left"
                    :class="{
                      empty: (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftText == null,
                      moved: (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftMovedId != null,
                      editing: isEditingCell((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex, 'left'),
                    }"
                    :title="tr('双击可直接在行内编辑此行', 'Double-click to edit line inline')"
                    @dblclick.stop="startInlineEdit((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'left')"
                  >
                    <button
                      v-if="
                        !isEditingCell((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex, 'left') &&
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo != null &&
                        codeFold.getFoldedSummary(
                          'left',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo!,
                        )
                      "
                      type="button"
                      class="td-folded-pill"
                      @click.stop="
                        codeFold.toggleFold(
                          'left',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo!,
                        )
                      "
                    >
                      … +{{
                        codeFold.getFoldedSummary(
                          'left',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo!,
                        )?.hiddenCount
                      }}
                    </button>
                    <button
                      v-if="
                        !isEditingCell((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex, 'left') &&
                        leftMovedStartMap.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)
                      "
                      class="moved-jump-chip"
                      :title="tr('跳转到移动位置', 'Go to moved block')"
                      @click.stop="
                        jumpToMovedTarget(
                          leftMovedStartMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!,
                          'toRight',
                        )
                      "
                    >
                      ⇄ {{ t('msg.diff.movedToRight', { line: leftMovedStartMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.rightStartLine }) }}
                    </button>
                    <input
                      v-if="isEditingCell((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex, 'left')"
                      :ref="setInlineInputRef"
                      v-model="editingValue"
                      class="td-inline-input"
                      spellcheck="false"
                      @keydown.enter.prevent.stop="commitInlineEdit"
                      @keydown.escape.prevent.stop="cancelInlineEdit"
                      @blur="commitInlineEdit"
                      @click.stop
                    />
                    <span v-else class="code-line-inner" :style="codeInnerStyle">
                      <template v-if="(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftSpans">
                        <span
                          v-for="(sp, si) in (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftSpans"
                          :key="si"
                          :class="{ 'inline-chg-l': sp.changed }"
                        >
                          <template v-for="(seg, gi) in splitSpanForFind(sp)" :key="gi">
                            <mark v-if="seg.matched" class="find-hl">{{ seg.text }}</mark>
                            <template v-else>{{ seg.text }}</template>
                          </template>
                        </span>
                      </template>
                      <span
                        v-else-if="(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftText != null"
                        v-html="renderHighlightedLine((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftText!, leftLang)"
                      />
                    </span>
                  </div>

                  <!-- Center Hunk & Single-Line Copy Gutter -->
                  <div class="td-mid">
                    <template v-if="hunkStartRowMap.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)">
                      <button
                        class="hunk-btn lr"
                        :disabled="computing || rightLocked"
                        :title="tr('将此差异块从左复制到右（Alt+点击仅复制此行）', 'Copy hunk Left → Right (Alt+Click copies only this line)')"
                        :aria-label="tr('复制差异块 L→R', 'Copy hunk L→R')"
                        @click.stop="
                          $event.altKey
                            ? copySingleLine((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'lr')
                            : copyHunk(hunkStartRowMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!, 'lr')
                        "
                      >
                        →
                      </button>
                      <button
                        class="hunk-btn rl"
                        :disabled="computing || leftLocked"
                        :title="tr('将此差异块从右复制到左（Alt+点击仅复制此行）', 'Copy hunk Right → Left (Alt+Click copies only this line)')"
                        :aria-label="tr('复制差异块 R→L', 'Copy hunk R→L')"
                        @click.stop="
                          $event.altKey
                            ? copySingleLine((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'rl')
                            : copyHunk(hunkStartRowMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!, 'rl')
                        "
                      >
                        ←
                      </button>
                    </template>
                    <template
                      v-else-if="
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.kind !== 'equal' &&
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.kind !== 'unimportant'
                      "
                    >
                      <button
                        class="hunk-btn lr single"
                        :data-testid="`btn-row-copy-lr-${(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex}`"
                        :disabled="computing || rightLocked"
                        :title="tr('复制当前行→右', 'Copy Line → Right')"
                        :aria-label="tr('复制当前行→右', 'Copy Line → Right')"
                        @click.stop="copySingleLine((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'lr')"
                      >
                        →
                      </button>
                      <button
                        class="hunk-btn rl single"
                        :data-testid="`btn-row-copy-rl-${(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex}`"
                        :disabled="computing || leftLocked"
                        :title="tr('复制当前行←左', 'Copy Line ← Left')"
                        :aria-label="tr('复制当前行←左', 'Copy Line ← Left')"
                        @click.stop="copySingleLine((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'rl')"
                      >
                        ←
                      </button>
                    </template>
                  </div>

                  <!-- Right Line Number Gutter -->
                  <div
                    v-if="showLineNums"
                    class="td-ln"
                    :class="{
                      bookmarked:
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo != null &&
                        textBookmarks.hasBookmark(
                          'right',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!,
                        ),
                    }"
                    role="button"
                    tabindex="0"
                    :title="t('text.proEditor.toggleBookmark')"
                    @click.stop="toggleBookmarkForRow((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'right')"
                    @keydown.enter.prevent.stop="toggleBookmarkForRow((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'right')"
                    @keydown.space.prevent.stop="toggleBookmarkForRow((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'right')"
                  >
                    <span
                      v-if="
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo != null &&
                        textBookmarks.hasBookmark(
                          'right',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!,
                        )
                      "
                      class="bm-dot"
                      aria-hidden="true"
                    />
                    <button
                      v-if="
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo != null &&
                        rightFoldStartMap.has(
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!,
                        )
                      "
                      type="button"
                      class="td-fold-chevron"
                      :aria-label="t('text.proEditor.syncFold')"
                      @click.stop="
                        codeFold.toggleFold(
                          'right',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!,
                        )
                      "
                    >
                      {{
                        codeFold.isCollapsed(
                          'right',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!,
                        )
                          ? '▸'
                          : '▾'
                      }}
                    </button>
                    <span>{{ (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo ?? '' }}</span>
                  </div>

                  <!-- Right Code Cell -->
                  <div
                    class="td-code right"
                    :class="{
                      empty: (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightText == null,
                      moved: (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightMovedId != null,
                      editing: isEditingCell((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex, 'right'),
                    }"
                    :title="tr('双击可直接在行内编辑此行', 'Double-click to edit line inline')"
                    @dblclick.stop="startInlineEdit((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row, 'right')"
                  >
                    <button
                      v-if="
                        !isEditingCell((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex, 'right') &&
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo != null &&
                        codeFold.getFoldedSummary(
                          'right',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!,
                        )
                      "
                      type="button"
                      class="td-folded-pill"
                      @click.stop="
                        codeFold.toggleFold(
                          'right',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!,
                        )
                      "
                    >
                      … +{{
                        codeFold.getFoldedSummary(
                          'right',
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!,
                        )?.hiddenCount
                      }}
                    </button>
                    <button
                      v-if="
                        !isEditingCell((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex, 'right') &&
                        rightMovedStartMap.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)
                      "
                      class="moved-jump-chip"
                      :title="tr('跳转到移动原位置', 'Go to moved block origin')"
                      @click.stop="
                        jumpToMovedTarget(
                          rightMovedStartMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!,
                          'toLeft',
                        )
                      "
                    >
                      ⇄ {{ t('msg.diff.movedFromLeft', { line: rightMovedStartMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.leftStartLine }) }}
                    </button>
                    <input
                      v-if="isEditingCell((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex, 'right')"
                      :ref="setInlineInputRef"
                      v-model="editingValue"
                      class="td-inline-input"
                      spellcheck="false"
                      @keydown.enter.prevent.stop="commitInlineEdit"
                      @keydown.escape.prevent.stop="cancelInlineEdit"
                      @blur="commitInlineEdit"
                      @click.stop
                    />
                    <span v-else class="code-line-inner" :style="codeInnerStyle">
                      <template v-if="(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightSpans">
                        <span
                          v-for="(sp, si) in (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightSpans"
                          :key="si"
                          :class="{ 'inline-chg-r': sp.changed }"
                        >
                          <template v-for="(seg, gi) in splitSpanForFind(sp)" :key="gi">
                            <mark v-if="seg.matched" class="find-hl">{{ seg.text }}</mark>
                            <template v-else>{{ seg.text }}</template>
                          </template>
                        </span>
                      </template>
                      <span
                        v-else-if="(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightText != null"
                        v-html="renderHighlightedLine((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightText!, rightLang)"
                      />
                    </span>
                  </div>
                </div>
              </template>
            </template>
          </template>

          <!-- UNIFIED INLINE VIEW (Virtualized) -->
          <template v-else>
            <template
              v-for="vi in vList.visibleIndexes.value"
              :key="unifiedItems[vi] ? unifiedItemKey(unifiedItems[vi]) : `uv-${vi}`"
            >
              <template v-if="unifiedItems[vi]">
                <!-- Collapsible Unchanged Fold Bar -->
                <div
                  v-if="unifiedItems[vi].type === 'fold'"
                  :data-vi="vi"
                  class="td-fold-bar"
                  role="button"
                  tabindex="0"
                  :title="tr('点击展开此未变更代码片段', 'Click to expand unchanged lines')"
                  @click="expandFold((unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).id)"
                  @keydown.enter.prevent="expandFold((unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).id)"
                  @keydown.space.prevent="expandFold((unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).id)"
                >
                  <span class="fold-dots">⋯</span>
                  <span>
                    {{ t('msg.diff.expandUnchanged', { count: (unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).count }) }}
                  </span>
                  <span
                    v-if="
                      (unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).leftRange ||
                      (unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).rightRange
                    "
                    class="fold-range"
                  >
                    ({{
                      [
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).leftRange,
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).rightRange,
                      ]
                        .filter(Boolean)
                        .join(' · ')
                    }})
                  </span>
                  <span class="fold-dots">⋯</span>
                </div>

                <!-- Unified Hunk Header Bar -->
                <div
                  v-else-if="unifiedItems[vi].type === 'hunkHeader'"
                  :data-vi="vi"
                  class="td-unified-hunk"
                >
                  <span class="td-uh-range">
                    @@ -{{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.leftStartLine }},{{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.leftLineCount }} +{{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.rightStartLine }},{{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.rightLineCount }} @@
                  </span>
                  <span
                    class="td-uh-tag"
                    :class="
                      (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.movedId != null
                        ? 'dk-moved'
                        : `dk-${(unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.kind}`
                    "
                  >
                    {{
                      (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.movedId != null
                        ? tr('移动', 'Moved')
                        : (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.kind === 'changed'
                          ? tr('修改', 'Modified')
                          : (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.kind === 'rightOnly'
                            ? tr('仅右侧', 'Right Only')
                            : tr('仅左侧', 'Left Only')
                    }}
                  </span>
                  <div style="flex: 1" />
                  <button
                    class="btn sm"
                    :disabled="computing"
                    :title="tr('将此差异块从左复制到右', 'Apply hunk Left → Right')"
                    @click.stop="copyHunk((unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk, 'lr')"
                  >
                    {{ tr('应用 L→R', 'Apply L→R') }}
                  </button>
                  <button
                    class="btn sm"
                    :disabled="computing"
                    :title="tr('将此差异块从右复制到左', 'Apply hunk Right → Left')"
                    @click.stop="copyHunk((unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk, 'rl')"
                  >
                    {{ tr('应用 R→L', 'Apply R→L') }}
                  </button>
                </div>

                <!-- Unified Inline Row -->
                <div
                  v-else
                  :data-vi="vi"
                  :data-row="(unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex"
                  class="td-urow"
                  :class="[
                    `uk-${(unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.lineKind}`,
                    {
                      'no-ln': !showLineNums,
                      moved: (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.movedId != null,
                      'moved-flash':
                        flashMovedId !== null &&
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.movedId === flashMovedId,
                      active: activeRowIndex === (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex,
                      'selected-range': isRowInSelectedRange((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex),
                      'manually-ignored': Boolean((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.manuallyIgnored),
                      'find-match': matchedRowSet.has((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex),
                      bookmarked: bookmarkedRows.has((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex),
                    },
                  ]"
                  @click="onDiffRowClick((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex, $event)"
                >
                  <div
                    v-if="showLineNums"
                    class="td-ln"
                    :class="{ bookmarked: bookmarkedRows.has((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex) }"
                    role="button"
                    tabindex="0"
                    :title="tr('点击切换行书签 (F2 跳转)', 'Click to toggle bookmark (F2 to jump)')"
                    @click.stop="toggleBookmarkForRow((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row, 'left')"
                    @keydown.enter.prevent.stop="toggleBookmarkForRow((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row, 'left')"
                    @keydown.space.prevent.stop="toggleBookmarkForRow((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row, 'left')"
                  >
                    <span
                      v-if="bookmarkedRows.has((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex)"
                      class="bm-dot"
                      aria-hidden="true"
                    />
                    <span>{{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.leftLineNo ?? '' }}</span>
                  </div>
                  <div
                    v-if="showLineNums"
                    class="td-ln"
                    :class="{ bookmarked: bookmarkedRows.has((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex) }"
                    role="button"
                    tabindex="0"
                    :title="tr('点击切换行书签 (F2 跳转)', 'Click to toggle bookmark (F2 to jump)')"
                    @click.stop="toggleBookmarkForRow((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row, 'right')"
                    @keydown.enter.prevent.stop="toggleBookmarkForRow((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row, 'right')"
                    @keydown.space.prevent.stop="toggleBookmarkForRow((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row, 'right')"
                  >
                    <span>{{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo ?? '' }}</span>
                  </div>
                  <div
                    class="td-uprefix"
                    :class="`pk-${(unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.lineKind}`"
                  >
                    {{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.prefix }}
                  </div>
                  <div
                    class="td-ucode"
                    :class="{
                      editing: isEditingCell(
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex,
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.side === 'left' ? 'left' : 'right',
                      ),
                    }"
                    :title="tr('双击可直接在行内编辑此行', 'Double-click to edit line inline')"
                    @dblclick.stop="
                      startInlineEdit(
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row,
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.side === 'left' ? 'left' : 'right',
                      )
                    "
                  >
                    <div
                      v-if="
                        !isEditingCell(
                          (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex,
                          (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.side === 'left' ? 'left' : 'right',
                        ) &&
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.kind !== 'equal' &&
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.kind !== 'unimportant'
                      "
                      class="td-urow-actions"
                    >
                      <button
                        type="button"
                        class="hunk-btn lr single"
                        :disabled="computing || rightLocked"
                        :title="tr('复制当前行→右', 'Copy Line → Right')"
                        :aria-label="tr('复制当前行→右', 'Copy Line → Right')"
                        @click.stop="copySingleLine((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row, 'lr')"
                      >
                        →
                      </button>
                      <button
                        type="button"
                        class="hunk-btn rl single"
                        :disabled="computing || leftLocked"
                        :title="tr('复制当前行←左', 'Copy Line ← Left')"
                        :aria-label="tr('复制当前行←左', 'Copy Line ← Left')"
                        @click.stop="copySingleLine((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row, 'rl')"
                      >
                        ←
                      </button>
                    </div>
                    <input
                      v-if="
                        isEditingCell(
                          (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex,
                          (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.side === 'left' ? 'left' : 'right',
                        )
                      "
                      :ref="setInlineInputRef"
                      v-model="editingValue"
                      class="td-inline-input"
                      spellcheck="false"
                      @keydown.enter.prevent.stop="commitInlineEdit"
                      @keydown.escape.prevent.stop="cancelInlineEdit"
                      @blur="commitInlineEdit"
                      @click.stop
                    />
                    <span v-else class="code-line-inner" :style="codeInnerStyle">
                      <template v-if="(unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.spans">
                        <span
                          v-for="(sp, si) in (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.spans"
                          :key="si"
                          :class="{
                            'inline-chg-l': sp.changed && (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.lineKind === 'removed',
                            'inline-chg-r': sp.changed && (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.lineKind === 'added',
                          }"
                        >
                          <template v-for="(seg, gi) in splitSpanForFind(sp)" :key="gi">
                            <mark v-if="seg.matched" class="find-hl">{{ seg.text }}</mark>
                            <template v-else>{{ seg.text }}</template>
                          </template>
                        </span>
                      </template>
                      <span
                        v-else
                        v-html="
                          renderHighlightedLine(
                            (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.text,
                            (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.side === 'left' ? leftLang : rightLang,
                          )
                        "
                      />
                    </span>
                  </div>
                </div>
              </template>
            </template>
          </template>
        </div>

        <!-- Distinct Empty / Error / Filtered States -->
        <div v-else-if="diffError" class="empty-state">
          <Icon name="close" :size="32" style="color: var(--diff-red)" />
          <div>{{ tr('差异计算失败：', 'Diff failed: ') }}{{ diffError }}</div>
          <button class="btn sm primary" @click="computeDiff">{{ tr('重试', 'Retry') }}</button>
        </div>
        <div v-else-if="!hasAnyLoadedContent" class="empty-state">
          <Icon name="textCompare" :size="36" style="color: var(--text-muted)" />
          <div>{{ tr('请选择、拖拽或粘贴左右两侧文件以开始文本对比', 'Browse, drop, or paste files on Left and Right to compare') }}</div>
        </div>
        <div v-else-if="filterMode !== 'all' && diffResult && diffResult.rows.length > 0" class="empty-state">
          <Icon name="check" :size="32" style="color: var(--text-muted)" />
          <div>
            {{
              filterMode === 'diffs' || filterMode === 'context'
                ? t('noDiffs')
                : tr('当前筛选条件下没有匹配的行', 'No rows match the active filter')
            }}
          </div>
          <button class="btn sm" @click="setFilterMode('all')">{{ tr('显示全部行', 'Show All Rows') }}</button>
        </div>
        <div v-else class="empty-state">
          <Icon name="check" :size="36" style="color: var(--diff-green)" />
          <div>{{ t('noDiffs') }}</div>
        </div>
      </div>

      <!-- Inline Diff Review Comments Drawer -->
      <ReviewCommentsDrawer
        v-if="showReviewComments"
        :comments="reviewComments"
        :active-left-line="activeRow?.leftLineNo ?? null"
        :active-right-line="activeRow?.rightLineNo ?? null"
        :prefill-nonce="reviewPrefillNonce"
        :prefill-side="reviewPrefillSide"
        :prefill-line-no="reviewPrefillLineNo"
        @add="handleAddReviewComment"
        @toggle-status="handleToggleReviewCommentStatus"
        @delete="handleDeleteReviewComment"
        @jump="handleJumpReviewComment"
        @close="showReviewComments = false"
      />
    </div>

    <!-- Synchronized Horizontal Scroll Track (when soft-wrap is off & lines are long) -->
    <div
      v-if="showHScrollBar && !isSingleFileMode"
      ref="hScrollBarRef"
      class="td-hscroll-bar"
      :title="tr('横向滚动长行（也支持 Shift+滚轮）', 'Horizontal scroll for long lines (Shift+Wheel)')"
      @scroll.passive="onHScrollBar"
    >
      <div :style="{ width: `${hScrollContentWidth}px`, height: '1px' }" />
    </div>

    <!-- Bottom Line Details Dual-Row Char Alignment + Hex Byte Inspector Ruler (B6) -->
    <LineDetailsRuler
      v-if="showLineDetails && activeRow && !isSingleFileMode && !showMarkdownPreview && !(showPdfVisual && hasPdfDoc) && !(showOfficeVisual && hasOfficeVisualDoc)"
      :active-row="activeRow"
      :show-whitespace="showWhitespaceLocal"
      :computing="computing"
      @close="showLineDetails = false"
      @copy-line="(row, dir) => copySingleLine(row, dir)"
      @jump-moved="jumpActiveRowMovedPartner"
    />

    <!-- Bottom 2-Way Merge Output Drawer (B9) -->
    <TwoWayMergeDrawer
      v-if="showTwoWayMerge && !isSingleFileMode && !showMarkdownPreview && !(showPdfVisual && hasPdfDoc) && !(showOfficeVisual && hasOfficeVisualDoc)"
      :left-text="leftText"
      :right-text="rightText"
      :left-path="leftPathInput"
      :right-path="rightPathInput"
      :left-encoding="leftEncoding"
      :left-eol="leftEol"
      :left-bom="leftBom"
      :diff-options="buildEffectiveDiffOptions()"
      :refresh-nonce="twoWayRefreshNonce"
      :editor-style="scrollPaneStyle"
      @close="showTwoWayMerge = false"
      @jump-hunk="jumpToTwoWayHunk"
      @notify="(m, lv) => emit('notify', m, lv)"
    />

    <!-- Diff Row Right-Click Context Menu -->
    <div
      v-if="rowCtxMenu"
      class="td-ctx-menu"
      :style="{ left: `${rowCtxMenu.x}px`, top: `${rowCtxMenu.y}px` }"
      @click.stop
    >
      <button
        class="td-ctx-item"
        :disabled="rowCtxMenu.row.leftText == null"
        @click="copyRowTextToClipboard(rowCtxMenu.row.leftText, t('leftSide')); rowCtxMenu = null"
      >
        {{ tr('复制左侧该行文本', 'Copy Left Line Text') }}
      </button>
      <button
        class="td-ctx-item"
        :disabled="rowCtxMenu.row.rightText == null"
        @click="copyRowTextToClipboard(rowCtxMenu.row.rightText, t('rightSide')); rowCtxMenu = null"
      >
        {{ tr('复制右侧该行文本', 'Copy Right Line Text') }}
      </button>
      <div class="td-ctx-sep" />
      <template v-if="hasMultiLineSelection">
        <button
          class="td-ctx-item"
          data-testid="ctx-copy-selection-lr"
          :disabled="computing || rightLocked || !canCopySelectedRange"
          @click="copySelectedRows('lr'); rowCtxMenu = null"
        >
          {{ tr('复制选中行→右', 'Copy Selection → Right') }} ({{ selectedRowCount }})
        </button>
        <button
          class="td-ctx-item"
          data-testid="ctx-copy-selection-rl"
          :disabled="computing || leftLocked || !canCopySelectedRange"
          @click="copySelectedRows('rl'); rowCtxMenu = null"
        >
          {{ tr('复制选中行←左', 'Copy Selection ← Left') }} ({{ selectedRowCount }})
        </button>
        <div class="td-ctx-sep" />
      </template>
      <button
        class="td-ctx-item"
        :disabled="rowCtxMenu.row.kind === 'equal' || rightLocked"
        @click="copySingleLine(rowCtxMenu.row, 'lr'); rowCtxMenu = null"
      >
        {{ tr('复制当前行→右', 'Copy Line → Right') }}
      </button>
      <button
        class="td-ctx-item"
        :disabled="rowCtxMenu.row.kind === 'equal' || leftLocked"
        @click="copySingleLine(rowCtxMenu.row, 'rl'); rowCtxMenu = null"
      >
        {{ tr('复制当前行←左', 'Copy Line ← Left') }}
      </button>
      <div class="td-ctx-sep" />
      <button
        class="td-ctx-item"
        :disabled="leftLocked"
        @click="startInlineEdit(rowCtxMenu.row, 'left'); rowCtxMenu = null"
      >
        {{ tr('原地编辑左侧该行', 'Edit Left Line Inline') }}
      </button>
      <button
        class="td-ctx-item"
        :disabled="rightLocked"
        @click="startInlineEdit(rowCtxMenu.row, 'right'); rowCtxMenu = null"
      >
        {{ tr('原地编辑右侧该行', 'Edit Right Line Inline') }}
      </button>
      <button
        class="td-ctx-item"
        @click="toggleBookmarkForRow(rowCtxMenu.row, 'left'); rowCtxMenu = null"
      >
        {{ bookmarkedRows.has(rowCtxMenu.row.rowIndex) ? tr('取消行书签', 'Remove Bookmark') : tr('添加行书签 (F2)', 'Toggle Bookmark (F2)') }}
      </button>
      <button
        class="td-ctx-item"
        data-testid="ctx-add-review-comment"
        @click="openReviewCommentForRow(rowCtxMenu.row); rowCtxMenu = null"
      >
        {{ tr('在此行添加评审批注', 'Add Review Comment Here') }}
      </button>
      <div class="td-ctx-sep" />
      <button
        class="td-ctx-item"
        data-testid="ctx-compare-sel-clipboard"
        @click="compareSelectionWithClipboard(rowCtxMenu.row); rowCtxMenu = null"
      >
        {{ tr('选区与剪贴板对比', 'Compare Selection vs Clipboard') }}
      </button>
      <button
        class="td-ctx-item"
        data-testid="ctx-self-range-compare"
        @click="openSelfRangePopover(rowCtxMenu.row); rowCtxMenu = null"
      >
        {{ tr('同文件两段范围自对比', 'Compare Two Ranges in File') }}
      </button>
      <div class="td-ctx-sep" />
      <button
        class="td-ctx-item"
        data-testid="ctx-ignore-selected-lines"
        @click="ignoreSelectedLines(rowCtxMenu.row); rowCtxMenu = null"
      >
        {{ tr('本次会话忽略选中行', 'Ignore Selected Lines (Session)') }}
      </button>
      <button
        v-if="manualIgnoreCount > 0"
        class="td-ctx-item"
        data-testid="ctx-clear-manual-ignores"
        @click="clearManualIgnores(); rowCtxMenu = null"
      >
        {{ tr('清除手动忽略', 'Clear Manual Ignores') }} ({{ manualIgnoreCount }})
      </button>
      <template v-if="!chunkModeActive">
        <div class="td-ctx-sep" />
        <button
          class="td-ctx-item"
          :disabled="rowCtxMenu.row.leftLineNo == null"
          @click="setPendingAlignLeft(rowCtxMenu.row.leftLineNo ?? null); rowCtxMenu = null"
        >
          📌 {{
            rowCtxMenu.row.leftLineNo != null
              ? t('msg.text.ctxAlignPickLeft', { line: rowCtxMenu.row.leftLineNo })
              : tr('手动对齐：选定左侧行', 'Align With: Pick Left Line')
          }}
        </button>
        <button
          v-if="pendingAlignLeftLine != null"
          class="td-ctx-item"
          :disabled="rowCtxMenu.row.rightLineNo == null"
          @click="alignRightWithPendingLeft(rowCtxMenu.row.rightLineNo ?? null); rowCtxMenu = null"
        >
          📌 {{
            t('msg.text.ctxAlignWithRight', {
              left: pendingAlignLeftLine,
              right: rowCtxMenu.row.rightLineNo ?? '?',
            })
          }}
        </button>
        <button
          v-if="manualAlignAnchors.length > 0"
          class="td-ctx-item"
          @click="clearManualAlignAnchors(); rowCtxMenu = null"
        >
          {{ t('msg.text.ctxClearAlignments', { count: manualAlignAnchors.length }) }}
        </button>
      </template>
    </div>
  </div>
</template>

<style scoped>
.doc-extract-banner {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 12px;
  background: var(--accent-soft);
  color: var(--text-secondary);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  line-height: 1.45;
}
.doc-extract-banner span {
  flex: 1;
  min-width: 0;
}
.rules-bar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
}
@media print {
  .session-toolbar,
  .rules-bar,
  .path-bar-grid,
  .td-minimap,
  .td-ctx-menu {
    display: none !important;
  }
}
.rule-check,
.rule-select {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--text-primary);
}
.format-dropdown {
  position: relative;
  display: inline-flex;
}
.format-popover {
  position: absolute;
  top: calc(100% + 4px);
  left: 0;
  z-index: 60;
  min-width: 224px;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 7px;
  box-shadow: var(--shadow-modal);
  padding: 4px;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.format-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  width: 100%;
  padding: 6px 9px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-primary);
  font-family: inherit;
  font-size: 12px;
  text-align: left;
  cursor: pointer;
}
.format-item:hover {
  background: var(--bg-hover);
  color: var(--accent);
}
.format-hint {
  font-size: 11px;
  color: var(--text-muted);
}
.format-sep {
  height: 1px;
  background: var(--border-subtle);
  margin: 3px 4px;
}
.format-dedupe-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 4px 9px 2px;
  font-size: 11px;
  color: var(--text-muted);
}
.format-dedupe-title {
  font-weight: 600;
}
.format-dedupe-ci {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: var(--text-secondary);
  cursor: pointer;
}
.md-detected-btn {
  border-color: var(--accent);
  color: var(--accent-text);
  background: var(--accent-soft);
}

.virtual-label {
  max-width: 180px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  padding: 2px 7px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 600;
  font-family: var(--font-mono);
  background: var(--accent-soft);
  color: var(--accent);
  flex-shrink: 0;
}

.bm-btn-dot {
  display: inline-block;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--diff-blue);
}

.moved-stat-pill {
  font-size: 11px;
  font-weight: 600;
  padding: 2px 7px;
  border-radius: 9px;
  background: var(--diff-moved-bg, rgba(15, 159, 154, 0.13));
  color: var(--diff-moved, #0f9f9a);
  white-space: nowrap;
}
.approx-pill {
  font-size: 11px;
  font-weight: 600;
  padding: 2px 7px;
  border-radius: 9px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  white-space: nowrap;
}

.raw-edit-grid {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 1px;
  background: var(--border);
}
.raw-textarea {
  width: 100%;
  height: 100%;
  resize: none;
  border: none;
  outline: none;
  padding: 10px 12px;
  background: var(--bg-panel);
  color: var(--text-primary);
  font-family: var(--font-mono);
  font-size: 13px;
  line-height: 1.55;
  tab-size: 4;
  white-space: pre;
}
.raw-textarea.wrap {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.td-workspace {
  flex: 1;
  min-height: 0;
  display: flex;
  overflow: hidden;
}
.td-minimap {
  width: 14px;
  background: var(--bg-gutter);
  border-right: 1px solid var(--border);
  position: relative;
  cursor: pointer;
  flex-shrink: 0;
  overflow: hidden;
}
.td-mini-viewport {
  position: absolute;
  left: 0;
  right: 0;
  background: rgba(148, 163, 184, 0.18);
  border-top: 1px solid rgba(148, 163, 184, 0.35);
  border-bottom: 1px solid rgba(148, 163, 184, 0.35);
  pointer-events: none;
}
.td-mini-block {
  position: absolute;
  left: 2px;
  right: 2px;
  border-radius: 1px;
  pointer-events: none;
}
.td-mini-block.k-changed {
  background: var(--diff-red);
}
.td-mini-block.k-leftOnly {
  background: var(--diff-purple);
}
.td-mini-block.k-rightOnly {
  background: var(--diff-green);
}
.td-mini-block.k-moved {
  background: var(--diff-moved, #0f9f9a);
}
.td-mini-mark {
  position: absolute;
  left: 1px;
  right: 1px;
  height: 3px;
  border-radius: 1px;
  pointer-events: none;
}
.td-mini-mark.find {
  background: var(--diff-amber);
}
.td-mini-mark.bm {
  background: var(--diff-blue);
}

.view-segmented {
  display: inline-flex;
  align-items: center;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: 5px;
  padding: 1px;
  gap: 1px;
}
.seg-btn {
  height: 20px;
  padding: 0 7px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 11.2px;
  cursor: pointer;
  white-space: nowrap;
  transition: background 0.12s ease, color 0.12s ease;
}
.seg-btn:hover {
  color: var(--text-primary);
}
.seg-btn.active {
  background: var(--accent-soft);
  color: var(--accent);
  font-weight: 600;
}
.fold-count-pill {
  display: inline-flex;
  align-items: center;
  padding: 0 4px;
  border-radius: 8px;
  background: var(--accent-soft);
  color: var(--accent);
  font-size: 11px;
  font-family: var(--font-mono);
}

.td-scroll {
  flex: 1;
  min-width: 0;
  overflow-y: auto;
  overflow-x: hidden;
  font-family: var(--font-mono);
  line-height: 1.52;
  background: var(--bg-panel);
  position: relative;
}
.td-rows-wrap {
  position: relative;
  min-width: 100%;
}
.td-vpad {
  width: 100%;
  pointer-events: none;
}
.td-hscroll-bar {
  height: 11px;
  overflow-x: auto;
  overflow-y: hidden;
  background: var(--bg-gutter);
  border-top: 1px solid var(--border-subtle);
  flex-shrink: 0;
}

/* Sticky Viewport SVG Layer for Bezier Connecting Ribbons */
.td-ribbon-sticky {
  position: sticky;
  top: 0;
  left: 0;
  height: 0;
  width: 100%;
  overflow: visible;
  z-index: 2;
  pointer-events: none;
}
.td-ribbon-svg {
  position: absolute;
  top: 0;
  display: block;
  overflow: hidden;
  pointer-events: none;
}
.td-ribbon-fill {
  stroke: none;
  transition: fill-opacity 0.12s ease;
}
.td-ribbon-edge {
  fill: none;
  stroke-width: 1;
  vector-effect: non-scaling-stroke;
}
.td-ribbon-group.rk-changed .td-ribbon-fill {
  fill: var(--diff-blue);
  fill-opacity: 0.16;
}
.td-ribbon-group.rk-changed .td-ribbon-edge {
  stroke: var(--diff-blue);
  stroke-opacity: 0.5;
}
.td-ribbon-group.rk-rightOnly .td-ribbon-fill {
  fill: var(--diff-green);
  fill-opacity: 0.17;
}
.td-ribbon-group.rk-rightOnly .td-ribbon-edge {
  stroke: var(--diff-green);
  stroke-opacity: 0.52;
}
.td-ribbon-group.rk-leftOnly .td-ribbon-fill {
  fill: var(--diff-red);
  fill-opacity: 0.15;
}
.td-ribbon-group.rk-leftOnly .td-ribbon-edge {
  stroke: var(--diff-red);
  stroke-opacity: 0.48;
}
.td-ribbon-group.rk-moved .td-ribbon-fill {
  fill: var(--diff-moved, #0f9f9a);
  fill-opacity: 0.18;
}
.td-ribbon-group.rk-moved .td-ribbon-edge {
  stroke: var(--diff-moved, #0f9f9a);
  stroke-opacity: 0.58;
}
.td-ribbon-group.hovered .td-ribbon-fill,
.td-ribbon-group.active .td-ribbon-fill {
  fill-opacity: 0.28;
}
.td-ribbon-group.hovered .td-ribbon-edge,
.td-ribbon-group.active .td-ribbon-edge {
  stroke-opacity: 0.85;
  stroke-width: 1.3;
}

/* Collapsible Unchanged Fragment Expand Bar */
.td-fold-bar {
  position: relative;
  z-index: 3;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  height: 24px;
  padding: 0 12px;
  background: var(--bg-surface);
  border-top: 1px solid var(--border-subtle);
  border-bottom: 1px solid var(--border-subtle);
  color: var(--text-secondary);
  font-family: var(--font-ui);
  font-size: 11.5px;
  cursor: pointer;
  user-select: none;
  transition: background 0.12s ease, color 0.12s ease;
}
.td-fold-bar:hover,
.td-fold-bar:focus-visible {
  background: var(--bg-active);
  color: var(--text-primary);
  outline: none;
}
.fold-dots {
  color: var(--accent);
  font-weight: 700;
  letter-spacing: 2px;
}
.fold-range {
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 11px;
}

/* Unified Inline Diff View */
.td-unified-hunk {
  display: flex;
  align-items: center;
  gap: 8px;
  height: 28px;
  padding: 0 10px;
  background: var(--bg-surface);
  border-top: 1px solid var(--border-subtle);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11px;
}
.td-uh-range {
  font-family: var(--font-mono);
  color: var(--diff-blue);
  font-weight: 600;
}
.td-uh-tag {
  font-size: 11px;
  font-weight: 600;
  padding: 0 6px;
  border-radius: 8px;
}
.td-uh-tag.dk-changed {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.td-uh-tag.dk-rightOnly {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.td-uh-tag.dk-leftOnly {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.td-uh-tag.dk-moved {
  background: var(--diff-moved-bg, rgba(15, 159, 154, 0.14));
  color: var(--diff-moved, #0f9f9a);
}
.td-urow {
  display: grid;
  grid-template-columns: 54px 54px 22px minmax(0, 1fr);
  height: var(--td-row-h, 21px);
  overflow: hidden;
  border-bottom: 1px solid transparent;
}
.td-scroll.wrap .td-urow {
  height: auto;
  min-height: var(--td-row-h, 21px);
  overflow: visible;
}
.td-urow.no-ln {
  grid-template-columns: 22px minmax(0, 1fr);
}
.td-urow.active {
  outline: 1px solid var(--accent);
  outline-offset: -1px;
}
.td-urow.find-match .td-ln {
  box-shadow: inset 2px 0 0 var(--diff-amber);
}
.td-urow.uk-removed .td-ucode,
.td-urow.uk-removed .td-uprefix {
  background: var(--diff-red-bg);
}
.td-urow.uk-added .td-ucode,
.td-urow.uk-added .td-uprefix {
  background: var(--diff-green-bg);
}
.td-urow.uk-unimportant .td-ucode {
  background: var(--diff-unimp-bg);
  color: var(--text-secondary);
}
.td-urow.moved .td-ucode,
.td-urow.moved .td-uprefix {
  background: var(--diff-moved-bg, rgba(15, 159, 154, 0.12));
}
.td-urow.moved .td-uprefix {
  color: var(--diff-moved, #0f9f9a);
}
.td-uprefix {
  display: flex;
  align-items: center;
  justify-content: center;
  font-weight: 700;
  user-select: none;
  color: var(--text-muted);
}
.td-uprefix.pk-removed {
  color: var(--diff-red);
}
.td-uprefix.pk-added {
  color: var(--diff-green);
}
.td-ucode {
  position: relative;
  padding: 0 8px;
  white-space: pre;
  overflow: hidden;
  user-select: text;
}
.td-urow-actions {
  position: absolute;
  inset-inline-end: 6px;
  top: 2px;
  z-index: 4;
  display: inline-flex;
  align-items: center;
  gap: 2px;
}
.td-ucode.editing {
  padding: 0 2px;
}

.td-row {
  display: grid;
  grid-template-columns: 64px minmax(0, 1fr) 46px 64px minmax(0, 1fr);
  height: var(--td-row-h, 21px);
  overflow: hidden;
  border-bottom: 1px solid transparent;
}
.td-scroll.wrap .td-row {
  height: auto;
  min-height: var(--td-row-h, 21px);
  overflow: visible;
}
.td-row.no-ln {
  grid-template-columns: minmax(0, 1fr) 46px minmax(0, 1fr);
}
.td-row.active {
  outline: 1px solid var(--accent);
  outline-offset: -1px;
}
.td-row.moved-flash,
.td-urow.moved-flash {
  box-shadow: inset 0 0 0 1px var(--diff-moved, #0f9f9a);
}
.td-row.find-match .td-ln {
  box-shadow: inset 2px 0 0 var(--diff-amber);
}
.td-row.find-match .td-code {
  box-shadow: inset 0 0 0 1px rgba(245, 158, 11, 0.25);
}
.td-row.manual-aligned {
  box-shadow: inset 0 2px 0 var(--accent);
}

.td-ln {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 2px;
  padding: 0 5px 0 3px;
  text-align: right;
  color: var(--text-muted);
  background: var(--bg-gutter);
  border-right: 1px solid var(--border-subtle);
  font-size: 11.2px;
  user-select: none;
  cursor: pointer;
}
.td-ln:hover,
.td-ln:focus-visible {
  color: var(--text-primary);
  background: var(--bg-hover);
  outline: none;
}
.td-ln.bookmarked {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
  font-weight: 600;
}
.bm-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--diff-blue);
  flex-shrink: 0;
  margin-right: auto;
}

.td-code {
  position: relative;
  padding: 0 8px;
  white-space: pre;
  overflow: hidden;
  text-overflow: clip;
  user-select: text;
}
.code-line-inner {
  display: inline-block;
  min-width: 100%;
}
.td-scroll.wrap .td-code,
.td-scroll.wrap .td-ucode {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  word-break: break-word;
  overflow: visible;
}
.td-scroll.wrap .code-line-inner {
  display: inline;
}
.td-code.editing {
  padding: 0 2px;
}
.td-inline-input {
  width: 100%;
  height: 100%;
  min-height: 19px;
  padding: 0 6px;
  border: 1px solid var(--accent);
  border-radius: 3px;
  background: var(--bg-input);
  color: var(--text-primary);
  font-family: var(--font-mono);
  font-size: inherit;
  line-height: inherit;
  outline: none;
  box-shadow: 0 0 0 2px var(--accent-soft);
}
.td-code.empty {
  background: var(--hatch-bg);
}
.td-row.k-changed .td-code.left,
.td-row.k-leftOnly .td-code.left {
  background: var(--diff-red-bg);
}
.td-row.k-changed .td-code.right,
.td-row.k-rightOnly .td-code.right {
  background: var(--diff-green-bg);
}
.td-row.k-unimportant .td-code {
  background: var(--diff-unimp-bg);
  color: var(--text-secondary);
}

/* Moved-block calm teal styling */
.td-row .td-code.moved:not(.empty) {
  background: var(--diff-moved-bg, rgba(15, 159, 154, 0.12));
  box-shadow: inset 2px 0 0 var(--diff-moved, #0f9f9a);
}
.moved-jump-chip {
  position: absolute;
  right: 6px;
  top: 1px;
  z-index: 3;
  height: 18px;
  padding: 0 6px;
  border: 1px solid var(--diff-moved, #0f9f9a);
  border-radius: 9px;
  background: var(--bg-panel);
  color: var(--diff-moved, #0f9f9a);
  font-family: var(--font-ui);
  font-size: 11px;
  font-weight: 600;
  line-height: 16px;
  cursor: pointer;
  opacity: 0.92;
  transition: background 0.12s ease, color 0.12s ease, opacity 0.12s ease;
}
.moved-jump-chip:hover {
  background: var(--diff-moved, #0f9f9a);
  color: #ffffff;
  opacity: 1;
}
.moved-btn {
  border-color: var(--diff-moved, #0f9f9a);
  color: var(--diff-moved, #0f9f9a);
}

.inline-chg-l {
  background: var(--diff-red-inline);
  border-radius: 2px;
}
.inline-chg-r {
  background: var(--diff-green-inline);
  border-radius: 2px;
}
:deep(mark.find-hl),
mark.find-hl {
  background: var(--find-hit-bg);
  color: var(--find-hit-fg);
  border-radius: 2px;
  padding: 0 1px;
  font-weight: 600;
}

.td-mid {
  background: var(--bg-gutter);
  border-left: 1px solid var(--border-subtle);
  border-right: 1px solid var(--border-subtle);
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 2px;
}
.hunk-btn {
  position: relative;
  z-index: 4;
  width: 19px;
  height: 17px;
  border: 1px solid var(--border);
  border-radius: 3px;
  background: var(--bg-elevated);
  color: var(--text-primary);
  font-size: 11px;
  line-height: 1;
  cursor: pointer;
  padding: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}
.hunk-btn:disabled {
  opacity: 0.4;
  cursor: wait;
}
.hunk-btn.single {
  opacity: 0.42;
  transition: opacity 0.12s ease;
}
.td-row:hover .hunk-btn.single:not(:disabled),
.td-row.active .hunk-btn.single:not(:disabled),
.td-urow:hover .hunk-btn.single:not(:disabled),
.td-urow.active .hunk-btn.single:not(:disabled) {
  opacity: 0.92;
}
.hunk-btn.single:hover:not(:disabled) {
  opacity: 1;
}
.hunk-btn.lr:hover:not(:disabled) {
  background: var(--diff-green-bg);
  border-color: var(--diff-green);
  color: var(--diff-green);
}
.hunk-btn.rl:hover:not(:disabled) {
  background: var(--diff-purple-bg);
  border-color: var(--diff-purple);
  color: var(--diff-purple);
}

.td-ctx-menu {
  position: fixed;
  z-index: 1100;
  min-width: 198px;
  padding: 5px;
  border-radius: 8px;
  background: var(--bg-panel);
  border: 1px solid var(--border-strong);
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  gap: 2px;
}
:global(:root[data-theme='dark']) .td-ctx-menu {
  background: var(--bg-elevated);
}
.td-ctx-item {
  width: 100%;
  padding: 6px 10px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-primary);
  font-size: 12px;
  text-align: left;
  cursor: pointer;
}
.td-ctx-item:hover:not(:disabled) {
  background: var(--bg-hover);
}
.td-ctx-item:disabled {
  opacity: 0.42;
  cursor: not-allowed;
}
.td-ctx-sep {
  height: 1px;
  background: var(--border);
  margin: 3px 4px;
}
.draft-recovery-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 12px;
  background: var(--diff-amber-bg);
  border-bottom: 1px solid var(--diff-amber);
  color: var(--text-primary);
  font-size: 12px;
  flex-wrap: wrap;
}
.draft-banner-text {
  font-weight: 500;
}
.draft-banner-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.td-chunk-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 12px;
  background: var(--bg-elevated);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  flex-wrap: wrap;
}
.td-chunk-meta {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.td-chunk-info {
  font-weight: 600;
  color: var(--accent, #2563eb);
}
.td-chunk-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.td-large-search {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
}
.td-large-search-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.td-large-search-list {
  list-style: none;
  margin: 0;
  padding: 0;
  max-height: 150px;
  overflow-y: auto;
  border-top: 1px solid var(--border-subtle);
}

/* Pro Editor Flat Popovers & Fold Controls */
.pro-dropdown {
  position: relative;
  display: inline-flex;
  align-items: center;
}
.fold-split-group {
  display: inline-flex;
  align-items: center;
}
.fold-main-btn {
  border-start-end-radius: 0;
  border-end-end-radius: 0;
}
.fold-caret-btn {
  border-start-start-radius: 0;
  border-end-start-radius: 0;
  border-inline-start: none;
  padding: 0 5px;
  min-width: 20px;
  justify-content: center;
}
.pro-popover {
  position: absolute;
  top: calc(100% + 5px);
  inset-inline-start: 0;
  z-index: 80;
  width: min(300px, calc(100vw - 24px));
  background: var(--bg-toolbar);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  box-shadow: var(--shadow-modal);
  padding: 8px;
  display: flex;
  flex-direction: column;
  gap: 7px;
  color: var(--text-primary);
}
:global(:root[data-theme='dark']) .pro-popover {
  background: var(--bg-elevated);
}
.pro-popover.align-right {
  inset-inline-start: auto;
  inset-inline-end: 0;
}
.pro-popover-compact {
  width: max-content;
  min-width: 168px;
  max-width: min(240px, calc(100vw - 24px));
  padding: 5px;
  gap: 2px;
}
.pro-popover-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.pro-popover-title {
  font-size: 12px;
  font-weight: 700;
  color: var(--text-primary);
}
.pro-icon-close {
  min-width: 22px;
  min-height: 22px;
  padding: 0 4px;
  justify-content: center;
}
.pro-popover-actions {
  display: flex;
  flex-direction: column;
  gap: 5px;
}
.pro-popover-btn-row {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
}
.pro-popover-btn-row .btn {
  flex: 1 1 auto;
  justify-content: center;
}
.pro-popover-empty {
  font-size: 11.5px;
  color: var(--text-secondary);
  padding: 8px 4px;
  text-align: center;
  line-height: 1.45;
}
.pro-popover-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
  max-height: 220px;
  overflow-y: auto;
}
.pro-popover-list-row {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
}
.pro-popover-item {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  min-width: 0;
  min-height: 26px;
  padding: 4px 8px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-primary);
  font-family: inherit;
  font-size: 12px;
  text-align: start;
  cursor: pointer;
}
.pro-popover-item:hover {
  background: var(--bg-hover);
  color: var(--accent-text);
}
.pro-popover-item:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}
.pro-item-preview {
  font-family: var(--font-mono);
  font-size: 11.2px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex: 1;
  min-width: 0;
}
.pro-item-remove {
  flex-shrink: 0;
  min-width: 22px;
  padding: 0 4px;
  justify-content: center;
}
.pro-popover-foot {
  display: flex;
  justify-content: flex-end;
  padding-top: 4px;
  border-top: 1px solid var(--border-subtle);
}
.pro-macro-name {
  flex: 1;
  min-width: 0;
  font-size: 12px;
  font-weight: 500;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.pro-macro-steps {
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--text-secondary);
}
.macro-rec-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--diff-red);
  flex-shrink: 0;
}
.pro-popover-form {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.pro-field-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.pro-field-label {
  font-size: 11.5px;
  color: var(--text-secondary);
  font-weight: 500;
}
.pro-field-input {
  width: 110px;
}
.pro-mc-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  padding-top: 2px;
}
.td-fold-chevron {
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-size: 11px;
  line-height: 1;
  padding: 0 2px;
  min-width: 14px;
  height: 16px;
  border-radius: 3px;
  cursor: pointer;
  flex-shrink: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}
.td-fold-chevron:hover {
  background: var(--bg-hover);
  color: var(--accent-text);
}
.td-fold-chevron:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 0;
}
.td-folded-pill {
  position: absolute;
  inset-inline-end: 6px;
  top: 1px;
  z-index: 3;
  height: 18px;
  padding: 0 6px;
  border: 1px solid var(--border-strong);
  border-radius: 9px;
  background: var(--bg-elevated);
  color: var(--accent-text);
  font-family: var(--font-mono);
  font-size: 11px;
  font-weight: 600;
  line-height: 16px;
  cursor: pointer;
}
.td-folded-pill:hover {
  background: var(--accent-soft);
  border-color: var(--accent);
}
.td-folded-pill:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

/* A4 / B10: Converted preview badge */
.converted-rule-badge {
  max-width: 190px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  padding: 1px 7px;
  border-radius: 9px;
  font-size: 11px;
  font-weight: 600;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  flex-shrink: 0;
}

/* B11: Single-File Path Bar & Full-Width Editor */
.path-bar-grid.single-file {
  grid-template-columns: 1fr;
}
.sf-editor-workspace {
  flex: 1;
  min-height: 0;
  display: flex;
  overflow: hidden;
  background: var(--bg-panel);
}
.sf-gutter {
  width: 56px;
  flex-shrink: 0;
  overflow: hidden;
  background: var(--bg-gutter);
  border-right: 1px solid var(--border);
  padding: 10px 0;
  font-family: var(--font-mono);
  line-height: 1.52;
  user-select: none;
}
.sf-ln-btn {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 3px;
  width: 100%;
  height: var(--td-row-h, 21px);
  padding: 0 6px 0 3px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 11.2px;
  cursor: pointer;
}
.sf-ln-btn:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.sf-ln-btn.bookmarked {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
  font-weight: 600;
}
.sf-editor-stage {
  position: relative;
  flex: 1;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
  font-family: var(--font-mono);
  line-height: 1.52;
}
.sf-highlight-backdrop {
  position: absolute;
  inset: 0;
  margin: 0;
  padding: 10px 12px;
  overflow: hidden;
  pointer-events: none;
  font-family: inherit;
  font-size: inherit;
  line-height: inherit;
  tab-size: inherit;
  white-space: pre;
  color: var(--text-primary);
}
.sf-highlight-backdrop.wrap {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  word-break: break-word;
}
.sf-hl-line {
  min-height: 1.52em;
}
.sf-textarea {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  margin: 0;
  padding: 10px 12px;
  border: none;
  outline: none;
  resize: none;
  overflow: auto;
  background: transparent;
  color: var(--text-primary);
  caret-color: var(--text-primary);
  font-family: inherit;
  font-size: inherit;
  line-height: inherit;
  tab-size: inherit;
  white-space: pre;
}
.sf-textarea.wrap {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  word-break: break-word;
}
.sf-textarea.has-overlay {
  color: transparent;
}
.sf-textarea.has-overlay::selection {
  background: rgba(59, 130, 246, 0.28);
  color: transparent;
}

/* B7: Selected row range & manually ignored row styling */
.td-row.selected-range,
.td-urow.selected-range {
  box-shadow: inset 3px 0 0 var(--accent);
  background: color-mix(in srgb, var(--accent-soft) 50%, transparent);
}
.td-row.manually-ignored .td-code,
.td-urow.manually-ignored .td-ucode {
  opacity: 0.68;
  font-style: italic;
}

/* Scoped Compare Banner & Self-Range Popover */
.scoped-compare-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 12px;
  background: var(--diff-blue-bg);
  border-bottom: 1px solid var(--accent);
  color: var(--text-primary);
  font-size: 12px;
  flex-shrink: 0;
  flex-wrap: wrap;
}
.scoped-banner-text {
  font-weight: 600;
}
.sr-range-row {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  color: var(--text-secondary);
}
.sr-range-lbl {
  width: 54px;
  font-weight: 600;
  flex-shrink: 0;
}
.sr-num-in {
  width: 70px;
  height: 25px;
  font-size: 11.5px;
}
.sr-total-hint {
  font-size: 11px;
  color: var(--text-muted);
}
.lr-check-row {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}

/* Office / OFD / EPUB Visual Page Preview Pane */
.ov-pane {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  overflow: hidden;
}
.ov-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
  flex-shrink: 0;
}
.ov-title {
  font-size: 12.2px;
  font-weight: 700;
  color: var(--text-primary);
}
.ov-nav {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.ov-page-label {
  font-size: 11.5px;
  color: var(--text-secondary);
  min-width: 48px;
  text-align: center;
}
.ov-renderer-tag {
  font-size: 11px;
  color: var(--text-muted);
  padding: 1px 6px;
  border-radius: 6px;
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
}
.ov-state {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  color: var(--text-secondary);
  font-size: 13px;
}
.ov-error {
  color: var(--diff-red);
}
.ov-canvas {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 12px;
  display: flex;
  flex-direction: column;
  gap: 10px;
  background: var(--bg-surface);
}
.ov-side-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
  align-items: start;
}
@media (max-width: 780px) {
  .ov-side-grid {
    grid-template-columns: 1fr;
  }
}
.ov-page-card,
.ov-overlay-wrap {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
}
.ov-overlay-wrap {
  max-width: 960px;
  width: 100%;
  margin: 0 auto;
}
.ov-card-head {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.ov-card-name {
  flex: 1;
  min-width: 0;
  font-size: 11.5px;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ov-dim {
  font-size: 11px;
  color: var(--text-muted);
  flex-shrink: 0;
}
.ov-page-img {
  display: block;
  max-width: 100%;
  height: auto;
  margin: 0 auto;
  border-radius: 4px;
  border: 1px solid var(--border-subtle);
  background: #ffffff;
}
.ov-missing {
  padding: 40px 16px;
  text-align: center;
  font-size: 12px;
  color: var(--text-muted);
}
.ov-summary {
  padding: 7px 10px;
  border-radius: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
  font-size: 12px;
  color: var(--text-secondary);
}
</style>
