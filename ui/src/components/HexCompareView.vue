<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue';
import Icon from './Icon.vue';
import SessionContextMenu, { type SessionCtxMenuState } from './SessionContextMenu.vue';
import HexAnalysisDrawer from './hex/HexAnalysisDrawer.vue';
import { t, tr } from '../i18n';
import {
  applyBinaryPatch,
  applyHexEdits,
  compareFileInfo,
  computeFileChecksums,
  decodeHexBytesAsText,
  exportBinaryPatch,
  exportHexDiffHtml,
  findAndReplaceHex,
  findHexPattern,
  findHexRegexAscii,
  findHexWildcardPattern,
  findNextHexDiff,
  inspectBinaryStructure,
  mergeHexThreeWay,
  patchHexFile,
  pickFile,
  readHexDiffOnlyPage,
  readHexDualSlice,
  readHexPage,
  readHexThreeWayPage,
  saveExportReport,
  saveFileDialog,
  scanHexAligned,
  scanHexDiff,
  writeClipboardText,
  type DualFileChecksumsDto,
} from '../api/ipc';
import type {
  BinaryFieldNode,
  BinaryPatchApplyReport,
  BinaryPatchFormat,
  BinaryPatchReport,
  BinaryStructureReport,
  FileInfoCompare,
  HexAlignedScan,
  HexAlignSegment,
  HexBytePatch,
  HexDiffOnlyPage,
  HexDualSlice,
  HexEditOp,
  HexPageResult,
  HexPatternSearchResult,
  HexScanSummary,
  HexSearchMode,
  HexSegmentKind,
  HexTextEncoding,
  HexThreeWayByteStatus,
  HexThreeWayPage,
  SessionKind,
} from '../api/types';

type HexSearchModeEx = HexSearchMode | 'wildcard' | 'regexAscii';
import { formatBytes } from '../utils/format';
import { clampPopoverToViewport } from '../utils/popoverPosition';
import { appConfirm, appPrompt } from '../composables/useAppDialog';

type HexHistoryEntry =
  | {
      kind: 'patch';
      prevLeft: Map<number, number>;
      prevRight: Map<number, number>;
      nextLeft: Map<number, number>;
      nextRight: Map<number, number>;
    }
  | {
      kind: 'structural';
      side: 'left' | 'right';
      path: string;
      forwardOp: HexEditOp;
      inverseOp: HexEditOp;
    };

interface FlatBinaryFieldRow {
  key: string;
  node: BinaryFieldNode;
  depth: number;
  hasChildren: boolean;
  isExpanded: boolean;
}

// ---------------------------------------------------------------------------
// Props / Emits / Localization
// ---------------------------------------------------------------------------
const props = withDefaults(
  defineProps<{
    leftPath: string;
    rightPath: string;
    refreshNonce?: number;
    refreshPaths?: string[];
    defaultOptions?: Record<string, unknown>;
  }>(),
  { refreshNonce: 0, refreshPaths: () => [], defaultOptions: () => ({}) },
);

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
  (e: 'update-default-options', opts: Record<string, unknown>): void;
  (e: 'dirty-change', dirty: boolean): void;
  (e: 'open-tab', kind: SessionKind, leftPath: string, rightPath: string): void;
}>();



const d = props.defaultOptions ?? {};
const initBpr = d.bytesPerRow === 8 || d.bytesPerRow === 16 || d.bytesPerRow === 32 ? (d.bytesPerRow as 8 | 16 | 32) : 16;
const initResync = typeof d.resyncEnabled === 'boolean' ? d.resyncEnabled : false;
const initResyncWindow = typeof d.resyncWindow === 'number' && d.resyncWindow >= 64 ? d.resyncWindow : 1024;
const initLittleEndian = typeof d.littleEndian === 'boolean' ? d.littleEndian : true;
const VALID_HEX_TEXT_ENCODINGS: readonly HexTextEncoding[] = ['ascii', 'utf8', 'utf16le', 'gbk', 'ebcdic'];
const initTextEncoding: HexTextEncoding =
  typeof d.textEncoding === 'string' && (VALID_HEX_TEXT_ENCODINGS as readonly string[]).includes(d.textEncoding)
    ? (d.textEncoding as HexTextEncoding)
    : 'ascii';

const ROWS_PER_PAGE = 128;

// Paths (separate live input vs loaded paths so uncommitted path edits never patch the wrong file)
const leftPathIn = ref(props.leftPath);
const rightPathIn = ref(props.rightPath);
const loadedLeftPath = ref('');
const loadedRightPath = ref('');

// Options
const bytesPerRow = ref<8 | 16 | 32>(initBpr);
const byteGroupSize = ref<1 | 2 | 4 | 8>(8);
const textEncoding = ref<HexTextEncoding>(initTextEncoding);
const resyncEnabled = ref(initResync);
const resyncWindow = ref(initResyncWindow);
const resyncMinMatch = ref(8);
const littleEndian = ref(initLittleEndian);

// v1.13.0 Manual Byte Offset Shift Anchors (Left +N / Right +M)
const leftShiftInput = ref<string | number>('0');
const rightShiftInput = ref<string | number>('0');
let shiftReloadTimer: ReturnType<typeof setTimeout> | null = null;

function parseOffsetShift(raw: unknown): number {
  const s = String(raw ?? '').trim();
  if (!s) return 0;
  const n = /^0x/i.test(s) ? parseInt(s.slice(2), 16) : parseInt(s, 10);
  if (!Number.isFinite(n) || n < 0) return 0;
  return Math.min(Math.floor(n), Number.MAX_SAFE_INTEGER);
}

const leftOffsetShift = computed(() => parseOffsetShift(leftShiftInput.value));
const rightOffsetShift = computed(() => parseOffsetShift(rightShiftInput.value));
const hasManualShift = computed(() => leftOffsetShift.value > 0 || rightOffsetShift.value > 0);
const showDualOffsets = computed(
  () => !diffRowsOnly.value && (resyncEnabled.value || hasManualShift.value),
);

async function applyManualShiftNow() {
  if (!loadedLeftPath.value || !loadedRightPath.value) return;
  if (hasManualShift.value && resyncEnabled.value) {
    resyncEnabled.value = false;
    alignedScan.value = null;
  }
  if (hasManualShift.value && diffRowsOnly.value) {
    diffRowsOnly.value = false;
  }
  const maxVis = Math.max(0, totalVisualSize.value - 1);
  if (selAnchor.value > maxVis) selAnchor.value = maxVis;
  if (selFocus.value > maxVis) selFocus.value = maxVis;
  const targetStart = Math.min(currentVisualOffset.value, maxVis);
  await loadPage(targetStart);
}

function resetManualShifts() {
  if (shiftReloadTimer !== null) {
    clearTimeout(shiftReloadTimer);
    shiftReloadTimer = null;
  }
  leftShiftInput.value = '0';
  rightShiftInput.value = '0';
  void applyManualShiftNow();
}

watch([leftOffsetShift, rightOffsetShift], () => {
  if (!loadedLeftPath.value || !loadedRightPath.value) return;
  if (shiftReloadTimer !== null) clearTimeout(shiftReloadTimer);
  shiftReloadTimer = setTimeout(() => {
    shiftReloadTimer = null;
    void applyManualShiftNow();
  }, 120);
});
const fileInfoModal = shallowRef<FileInfoCompare | null>(null);
const fileInfoLoading = ref(false);
const pageSize = computed(() => ROWS_PER_PAGE * bytesPerRow.value);

const TEXT_ENCODING_LABELS: Record<HexTextEncoding, string> = {
  ascii: 'ASCII',
  utf8: 'UTF-8',
  utf16le: 'UTF-16LE',
  gbk: 'GBK',
  ebcdic: 'EBCDIC',
};
const textEncodingLabel = computed(() => TEXT_ENCODING_LABELS[textEncoding.value] ?? 'ASCII');
const isSingleByteTextEncoding = computed(
  () => textEncoding.value === 'ascii' || textEncoding.value === 'ebcdic',
);

watch([bytesPerRow, resyncEnabled, resyncWindow, littleEndian, textEncoding], () => {
  emit('update-default-options', {
    bytesPerRow: bytesPerRow.value,
    resyncEnabled: resyncEnabled.value,
    resyncWindow: resyncWindow.value,
    littleEndian: littleEndian.value,
    textEncoding: textEncoding.value,
  });
});

// Loaded data state
const loading = ref(false);
const scanProgressPct = ref<number | null>(null);
const summary = shallowRef<HexScanSummary | null>(null);
const alignedScan = shallowRef<HexAlignedScan | null>(null);
const page = shallowRef<HexPageResult | null>(null);
const dualSlice = shallowRef<HexDualSlice | null>(null);
const currentVisualOffset = ref(0);
let loadSeq = 0;
let pageSeq = 0;

// Undo / Redo & structural byte edit state
const MAX_HEX_HISTORY = 100;
const hexUndoStack = shallowRef<HexHistoryEntry[]>([]);
const hexRedoStack = shallowRef<HexHistoryEntry[]>([]);
const hexEditBusy = ref(false);

// Binary Structure Template Drawer state
const showStructDrawer = ref(false);
const showAnalysisDrawer = ref(false);
const structSide = ref<'left' | 'right'>('left');
const structLoading = ref(false);
const structReport = shallowRef<BinaryStructureReport | null>(null);
const collapsedStructKeys = shallowRef<Set<string>>(new Set());
let structSeq = 0;

const flatStructNodes = computed<FlatBinaryFieldRow[]>(() => {
  const report = structReport.value;
  if (!report || !report.nodes.length) return [];
  const collapsed = collapsedStructKeys.value;
  const out: FlatBinaryFieldRow[] = [];
  const walk = (nodes: BinaryFieldNode[], depth: number, prefix: string) => {
    for (let i = 0; i < nodes.length; i++) {
      const node = nodes[i];
      const key = `${prefix}/${i}:${node.name}:${node.offset}`;
      const hasChildren = Array.isArray(node.children) && node.children.length > 0;
      const isExpanded = hasChildren && !collapsed.has(key);
      out.push({ key, node, depth, hasChildren, isExpanded });
      if (isExpanded) {
        walk(node.children, depth + 1, key);
      }
    }
  };
  walk(report.nodes, 0, '');
  return out;
});

const scanTruncated = computed(
  () => Boolean(summary.value?.truncatedRanges || (resyncEnabled.value && alignedScan.value?.truncated)),
);

// Selection range (in visual slots: equal to file offset in positional mode)
const selSide = ref<'left' | 'right'>('left');
const selAnchor = ref(0);
const selFocus = ref(0);
const isDragging = ref(false);
const pendingNibble = ref<{ side: 'left' | 'right'; fileOffset: number; high: number } | null>(null);

const selRange = computed(() => {
  const start = Math.min(selAnchor.value, selFocus.value);
  const end = Math.max(selAnchor.value, selFocus.value);
  return { start, end, length: end - start + 1 };
});

const analysisSelectionOffsets = computed(() => {
  const mapped = mapVisualSlot(selRange.value.start);
  const active =
    selSide.value === 'left'
      ? (mapped.leftOff ?? mapped.rightOff ?? selRange.value.start)
      : (mapped.rightOff ?? mapped.leftOff ?? selRange.value.start);
  return {
    activeOffset: active,
    leftOffset: mapped.leftOff,
    rightOffset: mapped.rightOff,
  };
});

async function jumpFromAnalysisDrawer(offset: number, side: 'left' | 'right' = 'left', length = 1) {
  if (!hasLoadedData.value) return;
  if (diffRowsOnly.value) {
    diffRowsOnly.value = false;
  }
  const vis = resyncEnabled.value ? fileOffsetToVisual(side, offset) : offset;
  selSide.value = side;
  await navigateToVisualRange(vis, Math.min(Math.max(1, length), 64));
}

// Pending patches (keyed by REAL file offset per side)
const pendingLeftPatches = shallowRef<Map<number, number>>(new Map());
const pendingRightPatches = shallowRef<Map<number, number>>(new Map());
const hasPendingPatches = computed(() => pendingLeftPatches.value.size > 0 || pendingRightPatches.value.size > 0);
watch(hasPendingPatches, (d) => emit('dirty-change', d), { immediate: true });

// Navigation / Search / Bookmarks
const activeRangeIdx = ref(-1);
const gotoHexInput = ref('0x00000000');
const findInput = ref('');
const hexRootEl = ref<HTMLDivElement | null>(null);
const hexGotoInputEl = ref<HTMLInputElement | null>(null);
const hexFindInputEl = ref<HTMLInputElement | null>(null);
const sessionCtxMenu = ref<SessionCtxMenuState | null>(null);

async function swapSides() {
  if (
    hasPendingPatches.value &&
    !(await appConfirm(
      tr('交换文件将丢弃未保存的字节修改，继续？', 'Swapping files discards unsaved byte patches. Continue?'),
      { title: tr('丢弃未保存修改', 'Discard Unsaved Patches'), danger: true },
    ))
  ) {
    return;
  }
  [leftPathIn.value, rightPathIn.value] = [rightPathIn.value, leftPathIn.value];
  emit('update-paths', leftPathIn.value.trim(), rightPathIn.value.trim());
  if (leftPathIn.value.trim() && rightPathIn.value.trim()) void loadAll({ forceDiscard: true });
}

function onHexContextMenu(ev: MouseEvent) {
  const tag = (ev.target as HTMLElement | null)?.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;
  if (window.getSelection()?.toString().trim()) return;
  if (!leftPathIn.value.trim() && !rightPathIn.value.trim()) return;
  ev.preventDefault();
  sessionCtxMenu.value = { x: ev.clientX, y: ev.clientY };
}
const findMode = ref<HexSearchModeEx>('hex');
const findSide = ref<'left' | 'right'>('left');
const findRegexCaseSensitive = ref(true);
const patternSearchBusy = ref(false);
const patternSearchSide = ref<'left' | 'right'>('left');
const patternSearchResult = shallowRef<HexPatternSearchResult | null>(null);
const activePatternMatchIdx = ref(-1);
let lastPatternSearchKey = '';
const copyFormat = ref<'hex' | 'c' | 'base64'>('hex');

watch(findMode, (mode) => {
  if (mode !== 'wildcard' && mode !== 'regexAscii') {
    patternSearchResult.value = null;
    activePatternMatchIdx.value = -1;
    lastPatternSearchKey = '';
  }
});

// v1.9 Hex/ASCII/UTF-8 Replace + Diff-Only Fold View (B13)
const showReplaceBar = ref(false);
const replaceInput = ref('');
const hexReplaceBusy = ref(false);

const diffRowsOnly = ref(false);
const diffContextRows = ref<0 | 2 | 4>(2);
const diffOnlyPage = shallowRef<HexDiffOnlyPage | null>(null);
const diffOnlyPageIndex = ref(0);
const diffOnlyLoading = ref(false);
let diffOnlySeq = 0;

async function loadDiffOnlyPage(pageIdx = 0) {
  const l = loadedLeftPath.value;
  const r = loadedRightPath.value;
  if (!l || !r) return;
  const seq = ++diffOnlySeq;
  diffOnlyLoading.value = true;
  try {
    const res = await readHexDiffOnlyPage(
      l,
      r,
      bytesPerRow.value,
      diffContextRows.value,
      Math.max(0, pageIdx),
      ROWS_PER_PAGE,
    );
    if (seq !== diffOnlySeq) return;
    diffOnlyPage.value = res;
    diffOnlyPageIndex.value = res.pageIndex;
  } catch (err) {
    if (seq !== diffOnlySeq) return;
    emit('notify', String(err), 'error');
  } finally {
    if (seq === diffOnlySeq) diffOnlyLoading.value = false;
  }
}

async function toggleDiffRowsOnly() {
  diffRowsOnly.value = !diffRowsOnly.value;
  if (diffRowsOnly.value) {
    await loadDiffOnlyPage(0);
  }
}

async function onChangeDiffContextRows() {
  if (diffRowsOnly.value) {
    await loadDiffOnlyPage(0);
  }
}

async function jumpOutOfDiffOnlyToOffset(offset: number) {
  diffRowsOnly.value = false;
  const vis = resyncEnabled.value ? fileOffsetToVisual('left', offset) : offset;
  await navigateToVisualRange(vis, 1);
}

async function doReplaceHex(replaceAll: boolean) {
  const targetPath = findSide.value === 'left' ? loadedLeftPath.value : loadedRightPath.value;
  if (!targetPath || hexReplaceBusy.value) return;
  if (findMode.value === 'wildcard' || findMode.value === 'regexAscii') {
    emit(
      'notify',
      tr(
        '通配符与正则模式仅支持查找，请先切换为 Hex / ASCII / UTF-8 后再执行替换',
        'Wildcard and Regex modes are search-only; switch to Hex / ASCII / UTF-8 to replace',
      ),
      'info',
    );
    return;
  }
  const replaceMode: HexSearchMode = findMode.value;
  const findPattern = findInput.value.trim();
  if (!findPattern) {
    emit('notify', tr('请输入要查找的字节或文本模式', 'Please enter a find pattern first'), 'info');
    return;
  }
  const targetPatches = findSide.value === 'left' ? pendingLeftPatches.value : pendingRightPatches.value;
  if (targetPatches.size > 0) {
    const ok = await appConfirm(
      tr('查找并替换将直接写入文件并丢弃当前侧未保存的手动字节修改，是否继续？', 'Find & Replace writes directly to disk and discards unsaved manual byte patches on this side. Continue?'),
      { title: tr('查找并替换确认', 'Confirm Find & Replace'), danger: true },
    );
    if (!ok) return;
  }
  hexReplaceBusy.value = true;
  try {
    const report = await findAndReplaceHex(
      targetPath,
      findPattern,
      replaceInput.value,
      replaceMode,
      replaceAll,
    );
    if (report.replacedCount === 0) {
      emit('notify', tr('未找到可替换的匹配项', 'No matching occurrences found to replace'), 'info');
      return;
    }
    emit(
      'notify',
      tr('已完成替换，共替换处数：', 'Replacement complete, replaced occurrences: ')
        + `${report.replacedCount} (${formatBytes(report.oldSize)} → ${formatBytes(report.newSize)})`,
      'success',
    );
    await loadAll({
      forceDiscard: true,
      keepOffset: true,
      preserveSide: findSide.value === 'left' ? 'right' : 'left',
    });
    if (report.firstOffset != null && !diffRowsOnly.value) {
      const vis = fileOffsetToVisual(findSide.value, report.firstOffset);
      selSide.value = findSide.value;
      await navigateToVisualRange(vis, 1);
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    hexReplaceBusy.value = false;
  }
}

interface HexBookmark {
  id: number;
  offset: number;
  side: 'left' | 'right';
  label: string;
}
const HEX_BOOKMARKS_STORAGE_PREFIX = 'cleardiff.hex.bookmarks.v1:';
let nextBookmarkId = 1;
const bookmarks = ref<HexBookmark[]>([]);
const bookmarkSet = computed(() => new Set(bookmarks.value.map((b) => `${b.side}:${b.offset}`)));
const showBookmarkPopover = ref(false);
const bookmarkLabelInput = ref('');
const bookmarkPopoverEl = ref<HTMLElement | null>(null);
const bookmarkTriggerWrapEl = ref<HTMLElement | null>(null);

function bookmarkStorageKey(l: string, r: string): string {
  return `${HEX_BOOKMARKS_STORAGE_PREFIX}${l}||${r}`;
}

function loadBookmarksForPair(l: string, r: string) {
  if (!l || !r || typeof localStorage === 'undefined') {
    bookmarks.value = [];
    return;
  }
  try {
    const raw = localStorage.getItem(bookmarkStorageKey(l, r));
    if (!raw) {
      bookmarks.value = [];
      return;
    }
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) {
      bookmarks.value = [];
      return;
    }
    const list: HexBookmark[] = [];
    for (const item of parsed) {
      if (
        item &&
        typeof item === 'object' &&
        typeof item.offset === 'number' &&
        Number.isFinite(item.offset) &&
        item.offset >= 0 &&
        (item.side === 'left' || item.side === 'right')
      ) {
        const label =
          typeof item.label === 'string' && item.label.trim()
            ? item.label.trim().slice(0, 48)
            : `0x${toOffsetHex(item.offset)}`;
        list.push({
          id: nextBookmarkId++,
          offset: Math.floor(item.offset),
          side: item.side,
          label,
        });
      }
    }
    bookmarks.value = list.sort((a, b) => a.offset - b.offset);
  } catch {
    bookmarks.value = [];
  }
}

function persistBookmarksForCurrentPair() {
  const l = loadedLeftPath.value;
  const r = loadedRightPath.value;
  if (!l || !r || typeof localStorage === 'undefined') return;
  try {
    const serialized = bookmarks.value.map((b) => ({
      offset: b.offset,
      side: b.side,
      label: b.label,
    }));
    if (serialized.length === 0) {
      localStorage.removeItem(bookmarkStorageKey(l, r));
    } else {
      localStorage.setItem(bookmarkStorageKey(l, r), JSON.stringify(serialized));
    }
  } catch {
    // Ignore storage quota / private mode failures
  }
}

// ---------------------------------------------------------------------------
// 3-Way Hex Compare & Auto-Merge State (v1.12.0)
// ---------------------------------------------------------------------------
const threeWayMode = ref(false);
const basePathIn = ref('');
const threeWayPage = shallowRef<HexThreeWayPage | null>(null);
const threeWayOffset = ref(0);
const threeWayLoading = ref(false);
const threeWayMerging = ref(false);
const threeWayConflictPolicy = ref<'left' | 'right' | 'base'>('left');
const threeWayOverrides = shallowRef<Map<number, number>>(new Map());
let threeWaySeq = 0;

interface ThreeWayBytePopoverState {
  offset: number;
  baseVal: number | null;
  leftVal: number | null;
  rightVal: number | null;
  mergedVal: number | null;
  status: HexThreeWayByteStatus;
  x: number;
  y: number;
}
const threeWayBytePopover = ref<ThreeWayBytePopoverState | null>(null);
const threeWayBytePopoverEl = ref<HTMLElement | null>(null);
const threeWayCustomHexInput = ref('');

interface ThreeWayCell {
  offset: number;
  baseByte: number | null;
  leftByte: number | null;
  rightByte: number | null;
  mergedByte: number | null;
  status: HexThreeWayByteStatus;
  overridden: boolean;
}

interface ThreeWayRow {
  offset: number;
  cells: ThreeWayCell[];
}

const threeWayTotalSize = computed(() => {
  const p = threeWayPage.value;
  if (!p) return 0;
  return Math.max(p.baseSize, p.leftSize, p.rightSize);
});

const threeWayStats = computed(() => {
  const p = threeWayPage.value;
  const stats = { equal: 0, autoLeft: 0, autoRight: 0, autoBothSame: 0, conflict: 0 };
  if (!p) return stats;
  for (const st of p.statuses) {
    if (st === 'equal') stats.equal++;
    else if (st === 'autoLeft') stats.autoLeft++;
    else if (st === 'autoRight') stats.autoRight++;
    else if (st === 'autoBothSame') stats.autoBothSame++;
    else if (st === 'conflict') stats.conflict++;
  }
  return stats;
});

const threeWayRows = computed<ThreeWayRow[]>(() => {
  const p = threeWayPage.value;
  if (!p) return [];
  const bpr = bytesPerRow.value;
  const overrides = threeWayOverrides.value;
  const policy = threeWayConflictPolicy.value;
  const count = p.statuses.length;
  const rowCount = Math.ceil(count / bpr);
  const out: ThreeWayRow[] = [];

  for (let r = 0; r < rowCount; r++) {
    const rowOff = p.offset + r * bpr;
    const cells: ThreeWayCell[] = [];
    for (let c = 0; c < bpr; c++) {
      const idx = r * bpr + c;
      if (idx >= count) break;
      const absOff = p.offset + idx;
      const baseByte = idx < p.baseBytes.length ? p.baseBytes[idx] : null;
      const leftByte = idx < p.leftBytes.length ? p.leftBytes[idx] : null;
      const rightByte = idx < p.rightBytes.length ? p.rightBytes[idx] : null;
      const status = p.statuses[idx];
      const overridden = overrides.has(absOff);
      let mergedByte: number | null;
      if (overridden) {
        mergedByte = overrides.get(absOff)!;
      } else if (status === 'conflict') {
        mergedByte =
          policy === 'left'
            ? leftByte
            : policy === 'right'
              ? rightByte
              : baseByte;
      } else {
        mergedByte = idx < p.mergedBytes.length ? p.mergedBytes[idx] : null;
      }
      cells.push({
        offset: absOff,
        baseByte,
        leftByte,
        rightByte,
        mergedByte,
        status,
        overridden,
      });
    }
    out.push({ offset: rowOff, cells });
  }
  return out;
});

function toggleThreeWayMode() {
  threeWayMode.value = !threeWayMode.value;
  threeWayBytePopover.value = null;
  if (threeWayMode.value) {
    diffRowsOnly.value = false;
    if (basePathIn.value.trim() && (loadedLeftPath.value || leftPathIn.value.trim()) && (loadedRightPath.value || rightPathIn.value.trim())) {
      void loadThreeWayPage(0);
    }
  }
}

async function browseBase() {
  try {
    const picked = await pickFile(tr('选择基准 (Base) 二进制文件', 'Choose Base binary file'));
    if (!picked) return;
    basePathIn.value = picked;
    if ((loadedLeftPath.value || leftPathIn.value.trim()) && (loadedRightPath.value || rightPathIn.value.trim())) {
      await loadThreeWayPage(0);
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function loadThreeWayPage(offset = 0) {
  const b = basePathIn.value.trim();
  const l = (loadedLeftPath.value || leftPathIn.value).trim();
  const r = (loadedRightPath.value || rightPathIn.value).trim();
  if (!b || !l || !r) {
    emit(
      'notify',
      tr('请先指定基准 (Base)、左侧与右侧二进制文件路径', 'Please specify Base, Left, and Right binary file paths first'),
      'info',
    );
    return;
  }
  const bpr = bytesPerRow.value;
  const alignedOff = Math.max(0, Math.floor(offset / bpr) * bpr);
  const seq = ++threeWaySeq;
  threeWayLoading.value = true;
  threeWayBytePopover.value = null;
  try {
    const res = await readHexThreeWayPage(b, l, r, alignedOff, pageSize.value);
    if (seq !== threeWaySeq) return;
    threeWayPage.value = res;
    threeWayOffset.value = res.offset;
  } catch (err) {
    if (seq !== threeWaySeq) return;
    emit('notify', String(err), 'error');
  } finally {
    if (seq === threeWaySeq) threeWayLoading.value = false;
  }
}

function openThreeWayBytePicker(cell: ThreeWayCell, ev: MouseEvent) {
  threeWayBytePopover.value = {
    offset: cell.offset,
    baseVal: cell.baseByte,
    leftVal: cell.leftByte,
    rightVal: cell.rightByte,
    mergedVal: cell.mergedByte,
    status: cell.status,
    x: ev.clientX,
    y: ev.clientY,
  };
  threeWayCustomHexInput.value = cell.mergedByte != null ? toHex(cell.mergedByte) : '00';
  void nextTick(() => {
    clampPopoverToViewport(threeWayBytePopoverEl.value, 12);
  });
}

function setThreeWayOverride(offset: number, val: number | null) {
  if (val == null) return;
  const next = new Map(threeWayOverrides.value);
  next.set(offset, val & 0xff);
  threeWayOverrides.value = next;
  threeWayBytePopover.value = null;
}

function applyThreeWayCustomHexOverride() {
  const pop = threeWayBytePopover.value;
  if (!pop) return;
  const clean = threeWayCustomHexInput.value.trim().replace(/^0x/i, '');
  if (!/^[0-9a-fA-F]{1,2}$/.test(clean)) {
    emit('notify', tr('请输入合法的十六进制字节 (00–FF)', 'Enter a valid hex byte (00–FF)'), 'error');
    return;
  }
  setThreeWayOverride(pop.offset, parseInt(clean, 16));
}

function clearThreeWayOverride(offset: number) {
  const next = new Map(threeWayOverrides.value);
  next.delete(offset);
  threeWayOverrides.value = next;
  threeWayBytePopover.value = null;
}

function clearAllThreeWayOverrides() {
  threeWayOverrides.value = new Map();
  threeWayBytePopover.value = null;
}

function scrollToThreeWayOffset(offset: number) {
  const container = scrollEl.value;
  if (!container || !threeWayPage.value) return;
  const bpr = bytesPerRow.value;
  const rowOff =
    threeWayPage.value.offset +
    Math.floor((offset - threeWayPage.value.offset) / bpr) * bpr;
  const rowEl = container.querySelector<HTMLElement>(`[data-tw-row="${rowOff}"]`);
  rowEl?.scrollIntoView({ block: 'center', behavior: 'smooth' });
}

async function exportThreeWayMerged() {
  const b = basePathIn.value.trim();
  const l = (loadedLeftPath.value || leftPathIn.value).trim();
  const r = (loadedRightPath.value || rightPathIn.value).trim();
  if (!b || !l || !r || threeWayMerging.value) return;
  try {
    const outPath = await saveFileDialog(
      tr('导出三路合并二进制文件', 'Export 3-Way Merged Binary'),
      'merged-output.bin',
      'Binary File',
      ['bin'],
    );
    if (!outPath) return;
    threeWayMerging.value = true;
    const overrides: HexBytePatch[] = Array.from(threeWayOverrides.value.entries()).map(
      ([offset, value]) => ({ offset, value }),
    );
    const report = await mergeHexThreeWay(
      b,
      l,
      r,
      outPath,
      threeWayConflictPolicy.value,
      overrides,
    );
    emit(
      'notify',
      tr('三路二进制合并已导出', '3-Way merged binary exported') +
        `: ${report.outputPath} (${formatBytes(report.outputSize)}, ` +
        `Eq=${report.equalBytes}, L=${report.autoLeftBytes}, R=${report.autoRightBytes}, ` +
        `Conflict=${report.conflictBytes}, SHA-256=${report.sha256.slice(0, 12)}…)`,
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    threeWayMerging.value = false;
  }
}

// ---------------------------------------------------------------------------
// IPS / BPS Binary Patch Modal State (v1.12.0)
// ---------------------------------------------------------------------------
const showBinaryPatchModal = ref(false);
const patchExportFormat = ref<BinaryPatchFormat>('bps');
const patchExportBusy = ref(false);
const lastExportPatchReport = shallowRef<BinaryPatchReport | null>(null);
const applyPatchPathIn = ref('');
const patchApplyBusy = ref(false);
const lastApplyPatchReport = shallowRef<BinaryPatchApplyReport | null>(null);

function openBinaryPatchModal() {
  showBinaryPatchModal.value = true;
}

async function browsePatchFile() {
  try {
    const picked = await pickFile(
      tr('选择二进制补丁文件 (.bps / .ips)', 'Choose Binary Patch File (.bps / .ips)'),
      'Binary Patch',
      ['bps', 'ips'],
    );
    if (picked) applyPatchPathIn.value = picked;
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function handleExportBinaryPatch() {
  const src = (loadedLeftPath.value || leftPathIn.value).trim();
  const dst = (loadedRightPath.value || rightPathIn.value).trim();
  if (!src || !dst || patchExportBusy.value) return;
  const fmt = patchExportFormat.value;
  try {
    const patchPath = await saveFileDialog(
      tr('导出二进制补丁', 'Export Binary Patch'),
      fmt === 'bps' ? 'binary-diff.bps' : 'binary-diff.ips',
      fmt === 'bps' ? 'BPS Binary Patch' : 'IPS Binary Patch',
      [fmt],
    );
    if (!patchPath) return;
    patchExportBusy.value = true;
    const report = await exportBinaryPatch(src, dst, patchPath, fmt);
    lastExportPatchReport.value = report;
    emit(
      'notify',
      tr('二进制补丁导出成功', 'Binary patch exported') +
        ` [${report.format.toUpperCase()}] ${report.patchPath} (${formatBytes(report.patchSize)}, ` +
        `${report.hunkCount} hunks, CRC32=${report.patchCrc32})`,
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    patchExportBusy.value = false;
  }
}

async function handleApplyBinaryPatch() {
  const src = (loadedLeftPath.value || leftPathIn.value).trim();
  const patchPath = applyPatchPathIn.value.trim();
  if (!src || !patchPath || patchApplyBusy.value) {
    emit(
      'notify',
      tr('请先加载左侧源文件并选择 .bps / .ips 补丁文件', 'Please load the Left source file and select a .bps / .ips patch file'),
      'info',
    );
    return;
  }
  try {
    const outPath = await saveFileDialog(
      tr('保存打补丁后的新二进制文件', 'Save Patched Binary File'),
      'patched-output.bin',
      'Binary File',
      ['bin'],
    );
    if (!outPath) return;
    patchApplyBusy.value = true;
    const report = await applyBinaryPatch(src, patchPath, outPath);
    lastApplyPatchReport.value = report;
    const crcNote = report.crcVerified
      ? tr('CRC32 校验通过', 'CRC32 Verified')
      : tr('输出 CRC32', 'Output CRC32');
    emit(
      'notify',
      tr('补丁应用成功', 'Binary patch applied') +
        ` [${report.format.toUpperCase()}] ${report.outputPath} (${formatBytes(report.outputSize)}, ` +
        `${report.appliedHunks} hunks, ${crcNote}: ${report.outputCrc32})`,
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    patchApplyBusy.value = false;
  }
}

async function loadPatchedOutputToRight() {
  const out = lastApplyPatchReport.value?.outputPath;
  if (!out) return;
  rightPathIn.value = out;
  showBinaryPatchModal.value = false;
  await loadAll({ forceDiscard: true });
}

const checksums = ref<DualFileChecksumsDto | null>(null);
const checksumLoading = ref(false);
let checksumSeq = 0;

async function computeChecksums() {
  const l = loadedLeftPath.value;
  const r = loadedRightPath.value;
  if (!l || !r) return;
  const seq = ++checksumSeq;
  checksumLoading.value = true;
  try {
    const res = await computeFileChecksums(l, r);
    if (seq !== checksumSeq) return;
    checksums.value = res;
  } catch (err) {
    if (seq !== checksumSeq) return;
    emit('notify', String(err), 'error');
  } finally {
    if (seq === checksumSeq) checksumLoading.value = false;
  }
}

async function copyChecksumValue(label: string, val: string) {
  if (!val) return;
  try {
    await writeClipboardText(val);
    emit('notify', t('msg.hex.copiedChecksum', { label, val }), 'info');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

const scrollEl = ref<HTMLDivElement | null>(null);

// ---------------------------------------------------------------------------
// Aligned visual timeline (resync mode)
// ---------------------------------------------------------------------------
interface VisualSegment {
  seg: HexAlignSegment;
  visStart: number;
  visLen: number;
}

const visualSegments = computed<VisualSegment[]>(() => {
  if (!resyncEnabled.value || !alignedScan.value) return [];
  const out: VisualSegment[] = [];
  let v = 0;
  for (const seg of alignedScan.value.segments) {
    const visLen = Math.max(seg.leftLen, seg.rightLen);
    if (visLen === 0) continue;
    out.push({ seg, visStart: v, visLen });
    v += visLen;
  }
  return out;
});

const totalVisualSize = computed(() => {
  if (resyncEnabled.value && alignedScan.value) {
    const last = visualSegments.value[visualSegments.value.length - 1];
    return last ? last.visStart + last.visLen : 0;
  }
  if (hasManualShift.value) {
    const ls = summary.value?.leftSize ?? dualSlice.value?.leftSize ?? page.value?.leftSize ?? 0;
    const rs = summary.value?.rightSize ?? dualSlice.value?.rightSize ?? page.value?.rightSize ?? 0;
    return Math.max(0, Math.max(ls - leftOffsetShift.value, rs - rightOffsetShift.value));
  }
  return summary.value?.maxSize ?? 0;
});

function findVisualSegmentIndex(visPos: number): number {
  const arr = visualSegments.value;
  let lo = 0;
  let hi = arr.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const s = arr[mid];
    if (visPos < s.visStart) hi = mid - 1;
    else if (visPos >= s.visStart + s.visLen) lo = mid + 1;
    else return mid;
  }
  return -1;
}

function mapVisualSlot(visPos: number): {
  leftOff: number | null;
  rightOff: number | null;
  kind: HexSegmentKind;
} {
  if (!resyncEnabled.value || !alignedScan.value) {
    const ls = summary.value?.leftSize ?? dualSlice.value?.leftSize ?? page.value?.leftSize ?? 0;
    const rs = summary.value?.rightSize ?? dualSlice.value?.rightSize ?? page.value?.rightSize ?? 0;
    const lOff = visPos + leftOffsetShift.value;
    const rOff = visPos + rightOffsetShift.value;
    return {
      leftOff: lOff < ls ? lOff : null,
      rightOff: rOff < rs ? rOff : null,
      kind: 'equal',
    };
  }
  const idx = findVisualSegmentIndex(visPos);
  if (idx < 0) return { leftOff: null, rightOff: null, kind: 'equal' };
  const vs = visualSegments.value[idx];
  const rel = visPos - vs.visStart;
  return {
    leftOff: rel < vs.seg.leftLen ? vs.seg.leftOffset + rel : null,
    rightOff: rel < vs.seg.rightLen ? vs.seg.rightOffset + rel : null,
    kind: vs.seg.kind,
  };
}

function fileOffsetToVisual(side: 'left' | 'right', fileOff: number): number {
  if (!resyncEnabled.value || !alignedScan.value) {
    const shift = side === 'left' ? leftOffsetShift.value : rightOffsetShift.value;
    return Math.max(0, fileOff - shift);
  }
  for (const vs of visualSegments.value) {
    const start = side === 'left' ? vs.seg.leftOffset : vs.seg.rightOffset;
    const len = side === 'left' ? vs.seg.leftLen : vs.seg.rightLen;
    if (len > 0 && fileOff >= start && fileOff < start + len) {
      return vs.visStart + (fileOff - start);
    }
  }
  return Math.max(0, totalVisualSize.value - 1);
}

// ---------------------------------------------------------------------------
// Load / Paging
// ---------------------------------------------------------------------------
watch(
  () => [props.leftPath, props.rightPath],
  async ([l, r]) => {
    const nextL = (l ?? '').trim();
    const nextR = (r ?? '').trim();
    const leftChanged = !!nextL && nextL !== leftPathIn.value.trim();
    const rightChanged = r === '' ? rightPathIn.value.trim() !== '' : (!!nextR && nextR !== rightPathIn.value.trim());
    if (!leftChanged && !rightChanged) return;
    if (hasPendingPatches.value && !(await appConfirm(tr('切换文件将丢弃未保存的字节修改，继续？', 'Switching files discards unsaved byte patches. Continue?'), { title: tr('丢弃未保存修改', 'Discard Unsaved Patches'), danger: true }))) {
      return;
    }
    if (leftChanged) leftPathIn.value = nextL;
    if (rightChanged) rightPathIn.value = r === '' ? '' : nextR;
    if (leftPathIn.value.trim() && rightPathIn.value.trim()) {
      void loadAll({ forceDiscard: true });
    } else if (r === '') {
      summary.value = null;
      alignedScan.value = null;
      page.value = null;
      dualSlice.value = null;
      loadedLeftPath.value = '';
      loadedRightPath.value = '';
      pendingLeftPatches.value = new Map();
      pendingRightPatches.value = new Map();
    }
  },
);

// External change auto-refresh (platform contract #54)
watch(
  () => props.refreshNonce,
  async (n, o) => {
    if (!n || n === o || (!summary.value && !alignedScan.value)) return;
    if (hasPendingPatches.value) {
      if (!(await appConfirm(t('externalChangedConfirm'), { title: tr('外部文件已更改', 'External File Changed'), danger: true }))) {
        emit('notify', t('externalChangedKept'), 'info');
        return;
      }
    }
    await loadAll({ forceDiscard: true, keepOffset: true });
    emit('notify', t('externalReloaded'), 'info');
  },
);

async function loadAll(
  opts: { forceDiscard?: boolean; keepOffset?: boolean; preserveSide?: 'left' | 'right'; keepHistory?: boolean } = {},
) {
  const l = opts.preserveSide ? loadedLeftPath.value : leftPathIn.value.trim();
  const r = opts.preserveSide ? loadedRightPath.value : rightPathIn.value.trim();
  if (!l || !r) {
    if (l || r) {
      emit('update-paths', l, r);
      emit('status', tr('十六进制对比 · 请继续选择或拖入另一侧二进制文件', 'Hex compare · Select or drop the other binary file'));
    }
    return;
  }
  if (!opts.forceDiscard && !opts.preserveSide && hasPendingPatches.value) {
    if (!(await appConfirm(tr('重新扫描将丢弃未保存的字节修改，继续？', 'Re-comparing discards unsaved byte patches. Continue?'), { title: tr('丢弃未保存修改', 'Discard Unsaved Patches'), danger: true }))) {
      return;
    }
  }
  emit('update-paths', l, r);
  const seq = ++loadSeq;
  const pathsChanged = l !== loadedLeftPath.value || r !== loadedRightPath.value;
  loading.value = true;
  scanProgressPct.value = null;
  const onProgress = (scanned: number, total: number) => {
    if (seq !== loadSeq || total <= 0) return;
    scanProgressPct.value = Math.min(100, Math.round((scanned / total) * 100));
  };
  try {
    const scanPromise = scanHexDiff(l, r, { onProgress });
    const resyncPromise = resyncEnabled.value
      ? scanHexAligned(l, r, { window: resyncWindow.value, minMatch: resyncMinMatch.value, onProgress })
      : Promise.resolve(null);
    const [scanRes, alignedRes] = await Promise.all([scanPromise, resyncPromise]);
    if (seq !== loadSeq) return;
    summary.value = scanRes;
    alignedScan.value = alignedRes;
    loadedLeftPath.value = l;
    loadedRightPath.value = r;
    pendingNibble.value = null;
    if (opts.preserveSide === 'left') {
      pendingRightPatches.value = new Map();
    } else if (opts.preserveSide === 'right') {
      pendingLeftPatches.value = new Map();
    } else {
      pendingLeftPatches.value = new Map();
      pendingRightPatches.value = new Map();
    }
    if (pathsChanged || !opts.keepHistory) {
      hexUndoStack.value = [];
      hexRedoStack.value = [];
    }
    if (pathsChanged) {
      loadBookmarksForPair(l, r);
      activeRangeIdx.value = -1;
      structReport.value = null;
      collapsedStructKeys.value = new Set();
      leftShiftInput.value = '0';
      rightShiftInput.value = '0';
      patternSearchResult.value = null;
      activePatternMatchIdx.value = -1;
      lastPatternSearchKey = '';
    }
    checksums.value = null;
    checksumSeq++;
    const targetVis = opts.keepOffset ? Math.min(currentVisualOffset.value, Math.max(0, totalVisualSize.value - 1)) : 0;
    if (!opts.keepOffset) {
      selAnchor.value = 0;
      selFocus.value = 0;
    }
    await loadPage(targetVis);
    if (seq !== loadSeq) return;
    if (diffRowsOnly.value) {
      await loadDiffOnlyPage(0);
    }
    emitStatus();
    if (showStructDrawer.value) {
      void loadBinaryStructure();
    }
  } catch (err) {
    if (seq !== loadSeq) return;
    if (pathsChanged) {
      summary.value = null;
      alignedScan.value = null;
      page.value = null;
      dualSlice.value = null;
      loadedLeftPath.value = '';
      loadedRightPath.value = '';
    }
    emit('notify', String(err), 'error');
  } finally {
    if (seq === loadSeq) {
      loading.value = false;
      scanProgressPct.value = null;
    }
  }
}

function emitStatus() {
  if (resyncEnabled.value && alignedScan.value) {
    const a = alignedScan.value;
    emit(
      'status',
      t('msg.hex.resyncStatus', {
        leftSize: formatBytes(a.leftSize),
        rightSize: formatBytes(a.rightSize),
        segments: a.diffSegments,
        resyncs: a.resyncPoints,
      }),
    );
  } else if (summary.value) {
    const s = summary.value;
    emit(
      'status',
      t('msg.hex.compareStatus', {
        leftSize: formatBytes(s.leftSize),
        rightSize: formatBytes(s.rightSize),
        diffBytes: s.diffBytes,
        ranges: s.diffRanges.length,
        plus: s.truncatedRanges ? '+' : '',
      }),
    );
  }
}

async function loadPage(visOffset: number, scrollTargetVis?: number) {
  const l = loadedLeftPath.value;
  const r = loadedRightPath.value;
  if (!l || !r) return;
  const bpr = bytesPerRow.value;
  const maxStart = Math.max(0, totalVisualSize.value - 1);
  const clamped = Math.max(0, Math.min(visOffset, maxStart));
  const aligned = Math.floor(clamped / bpr) * bpr;
  const seq = ++pageSeq;
  try {
    if (resyncEnabled.value && alignedScan.value) {
      const endVis = Math.min(totalVisualSize.value, aligned + pageSize.value);
      let lMin = Infinity;
      let lMax = 0;
      let rMin = Infinity;
      let rMax = 0;
      const startSeg = findVisualSegmentIndex(aligned);
      if (startSeg >= 0) {
        for (let idx = startSeg; idx < visualSegments.value.length; idx++) {
          const vs = visualSegments.value[idx];
          if (vs.visStart >= endVis) break;
          const overlapStart = Math.max(aligned, vs.visStart) - vs.visStart;
          const overlapEnd = Math.min(endVis, vs.visStart + vs.visLen) - vs.visStart;
          if (vs.seg.leftLen > overlapStart) {
            const lo = vs.seg.leftOffset + overlapStart;
            const hi = vs.seg.leftOffset + Math.min(vs.seg.leftLen, overlapEnd);
            if (lo < lMin) lMin = lo;
            if (hi > lMax) lMax = hi;
          }
          if (vs.seg.rightLen > overlapStart) {
            const ro = vs.seg.rightOffset + overlapStart;
            const hi = vs.seg.rightOffset + Math.min(vs.seg.rightLen, overlapEnd);
            if (ro < rMin) rMin = ro;
            if (hi > rMax) rMax = hi;
          }
        }
      }
      const leftStart = lMin === Infinity ? 0 : lMin;
      const leftLen = lMin === Infinity ? 0 : Math.max(0, lMax - lMin);
      const rightStart = rMin === Infinity ? 0 : rMin;
      const rightLen = rMin === Infinity ? 0 : Math.max(0, rMax - rMin);
      const slice = await readHexDualSlice(l, leftStart, leftLen, r, rightStart, rightLen);
      if (seq !== pageSeq) return;
      currentVisualOffset.value = aligned;
      dualSlice.value = slice;
      page.value = null;
    } else if (hasManualShift.value) {
      const slice = await readHexDualSlice(
        l,
        aligned + leftOffsetShift.value,
        pageSize.value,
        r,
        aligned + rightOffsetShift.value,
        pageSize.value,
      );
      if (seq !== pageSeq) return;
      currentVisualOffset.value = aligned;
      dualSlice.value = slice;
      page.value = null;
    } else {
      const p = await readHexPage(l, r, aligned, pageSize.value);
      if (seq !== pageSeq) return;
      currentVisualOffset.value = aligned;
      page.value = p;
      dualSlice.value = null;
    }
    if (scrollTargetVis != null) {
      await nextTick();
      scrollToVisualOffset(scrollTargetVis);
    }
  } catch (err) {
    if (seq !== pageSeq) return;
    emit('notify', String(err), 'error');
  }
}

function scrollToVisualOffset(visOffset: number) {
  const container = scrollEl.value;
  if (!container) return;
  const rowStart = currentVisualOffset.value + Math.floor((visOffset - currentVisualOffset.value) / bytesPerRow.value) * bytesPerRow.value;
  const rowEl = container.querySelector<HTMLElement>(`[data-row-vis="${rowStart}"]`);
  rowEl?.scrollIntoView({ block: 'center', behavior: 'smooth' });
}

async function onToggleResync() {
  if (!loadedLeftPath.value || !loadedRightPath.value) return;
  const seq = ++loadSeq;
  loading.value = true;
  scanProgressPct.value = null;
  try {
    if (resyncEnabled.value) {
      alignedScan.value = await scanHexAligned(loadedLeftPath.value, loadedRightPath.value, {
        window: resyncWindow.value,
        minMatch: resyncMinMatch.value,
        onProgress: (scanned, total) => {
          if (seq !== loadSeq || total <= 0) return;
          scanProgressPct.value = Math.min(100, Math.round((scanned / total) * 100));
        },
      });
    } else {
      alignedScan.value = null;
    }
    if (seq !== loadSeq) return;
    activeRangeIdx.value = -1;
    selAnchor.value = 0;
    selFocus.value = 0;
    await loadPage(0);
    emitStatus();
  } catch (err) {
    if (seq !== loadSeq) return;
    emit('notify', String(err), 'error');
  } finally {
    if (seq === loadSeq) {
      loading.value = false;
      scanProgressPct.value = null;
    }
  }
}

async function onChangeBytesPerRow() {
  if (threeWayMode.value && threeWayPage.value) {
    await loadThreeWayPage(threeWayOffset.value);
    return;
  }
  if (!loadedLeftPath.value || !loadedRightPath.value) return;
  if (diffRowsOnly.value) {
    await loadDiffOnlyPage(0);
    return;
  }
  const keepVis = selFocus.value;
  const pageStart = Math.floor(keepVis / pageSize.value) * pageSize.value;
  await loadPage(pageStart, keepVis);
}

async function browseSide(side: 'left' | 'right') {
  try {
    const picked = await pickFile(side === 'left' ? tr('选择左侧二进制文件', 'Choose left binary file') : tr('选择右侧二进制文件', 'Choose right binary file'));
    if (!picked) return;
    if (hasPendingPatches.value && !(await appConfirm(tr('切换文件将丢弃未保存的字节修改，继续？', 'Switching files discards unsaved byte patches. Continue?'), { title: tr('丢弃未保存修改', 'Discard Unsaved Patches'), danger: true }))) {
      return;
    }
    if (side === 'left') leftPathIn.value = picked;
    else rightPathIn.value = picked;
    emit('update-paths', leftPathIn.value.trim(), rightPathIn.value.trim());
    if (leftPathIn.value.trim() && rightPathIn.value.trim()) {
      await loadAll({ forceDiscard: true });
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------------------------------------------------------------------------
// Byte lookup & Grid rows
// ---------------------------------------------------------------------------
function getEffectiveByteByFileOffset(side: 'left' | 'right', fileOffset: number | null): number | null {
  if (fileOffset == null || fileOffset < 0) return null;
  const patchMap = side === 'left' ? pendingLeftPatches.value : pendingRightPatches.value;
  if (patchMap.has(fileOffset)) return patchMap.get(fileOffset)!;
  if (dualSlice.value) {
    const base = side === 'left' ? dualSlice.value.leftOffset : dualSlice.value.rightOffset;
    const arr = side === 'left' ? dualSlice.value.leftBytes : dualSlice.value.rightBytes;
    const rel = fileOffset - base;
    return rel >= 0 && rel < arr.length ? arr[rel] : null;
  }
  if (!page.value) return null;
  const rel = fileOffset - page.value.offset;
  const arr = side === 'left' ? page.value.leftBytes : page.value.rightBytes;
  return rel >= 0 && rel < arr.length ? arr[rel] : null;
}

interface HexCell {
  vis: number;
  leftOff: number | null;
  rightOff: number | null;
  lb: number | null;
  rb: number | null;
  diff: boolean;
  kind: HexSegmentKind;
}

interface HexRow {
  visStart: number;
  leftOff: number | null;
  rightOff: number | null;
  cells: HexCell[];
  hasBookmark: boolean;
  hasDiff: boolean;
  leftChars: string[];
  rightChars: string[];
  leftDecodedText: string;
  rightDecodedText: string;
}

function sanitizeDecodedDisplay(raw: string): string {
  return raw.replace(/[\x00-\x1f\x7f]/g, '.');
}

function decodeCellsSingleByte(cells: HexCell[], side: 'left' | 'right', enc: HexTextEncoding): string[] {
  const bytes: number[] = [];
  for (let i = 0; i < cells.length; i++) {
    const b = side === 'left' ? cells[i].lb : cells[i].rb;
    if (b != null) bytes.push(b);
  }
  if (bytes.length === 0) return cells.map(() => ' ');
  const decoded = sanitizeDecodedDisplay(decodeHexBytesAsText(bytes, enc));
  const out: string[] = new Array(cells.length);
  let k = 0;
  for (let i = 0; i < cells.length; i++) {
    const b = side === 'left' ? cells[i].lb : cells[i].rb;
    out[i] = b == null ? ' ' : (decoded[k++] ?? '.');
  }
  return out;
}

function decodeCellsMultiByte(cells: HexCell[], side: 'left' | 'right', enc: HexTextEncoding): string {
  const bytes: number[] = [];
  for (let i = 0; i < cells.length; i++) {
    const b = side === 'left' ? cells[i].lb : cells[i].rb;
    if (b != null) bytes.push(b);
  }
  if (bytes.length === 0) return '';
  return sanitizeDecodedDisplay(decodeHexBytesAsText(bytes, enc));
}

function decodeDiffOnlySideChars(bytes: number[], bpr: number): string[] {
  const decoded = bytes.length > 0 ? sanitizeDecodedDisplay(decodeHexBytesAsText(bytes, textEncoding.value)) : '';
  const out: string[] = new Array(bpr);
  for (let i = 0; i < bpr; i++) {
    out[i] = i < bytes.length ? (decoded[i] ?? '.') : ' ';
  }
  return out;
}

function decodeDiffOnlySideText(bytes: number[]): string {
  if (bytes.length === 0) return '';
  return sanitizeDecodedDisplay(decodeHexBytesAsText(bytes, textEncoding.value));
}

const hasLoadedData = computed(() => Boolean(page.value || dualSlice.value));

const headerCols = computed(() => Array.from({ length: bytesPerRow.value }, (_, i) => i.toString(16).toUpperCase().padStart(2, '0')));

const rows = computed<HexRow[]>(() => {
  if (!hasLoadedData.value) return [];
  const bpr = bytesPerRow.value;
  const enc = textEncoding.value;
  const singleByte = enc === 'ascii' || enc === 'ebcdic';
  const visStart = currentVisualOffset.value;
  const avail = Math.max(0, Math.min(pageSize.value, totalVisualSize.value - visStart));
  const rowCount = Math.ceil(avail / bpr);
  const bset = bookmarkSet.value;
  const out: HexRow[] = [];

  for (let r = 0; r < rowCount; r++) {
    const rowVis = visStart + r * bpr;
    const cells: HexCell[] = [];
    let firstLeft: number | null = null;
    let firstRight: number | null = null;
    let hasBm = false;
    let rowDiff = false;
    for (let c = 0; c < bpr; c++) {
      const vis = rowVis + c;
      if (vis >= totalVisualSize.value) {
        cells.push({ vis, leftOff: null, rightOff: null, lb: null, rb: null, diff: false, kind: 'equal' });
        continue;
      }
      const mapped = mapVisualSlot(vis);
      const lb = getEffectiveByteByFileOffset('left', mapped.leftOff);
      const rb = getEffectiveByteByFileOffset('right', mapped.rightOff);
      if (firstLeft == null && mapped.leftOff != null) firstLeft = mapped.leftOff;
      if (firstRight == null && mapped.rightOff != null) firstRight = mapped.rightOff;
      if (
        (mapped.leftOff != null && bset.has(`left:${mapped.leftOff}`)) ||
        (mapped.rightOff != null && bset.has(`right:${mapped.rightOff}`))
      ) {
        hasBm = true;
      }
      const diff = resyncEnabled.value ? mapped.kind !== 'equal' || lb !== rb : lb !== rb;
      if (diff) rowDiff = true;
      cells.push({
        vis,
        leftOff: mapped.leftOff,
        rightOff: mapped.rightOff,
        lb,
        rb,
        diff,
        kind: mapped.kind,
      });
    }
    const leftChars = singleByte ? decodeCellsSingleByte(cells, 'left', enc) : [];
    const rightChars = singleByte ? decodeCellsSingleByte(cells, 'right', enc) : [];
    const leftDecodedText = singleByte ? '' : decodeCellsMultiByte(cells, 'left', enc);
    const rightDecodedText = singleByte ? '' : decodeCellsMultiByte(cells, 'right', enc);
    out.push({
      visStart: rowVis,
      leftOff: firstLeft,
      rightOff: firstRight,
      cells,
      hasBookmark: hasBm,
      hasDiff: rowDiff,
      leftChars,
      rightChars,
      leftDecodedText,
      rightDecodedText,
    });
  }
  return out;
});

function toHex(b: number | null, isGap = false): string {
  if (b == null) return isGap ? '··' : '  ';
  return b.toString(16).toUpperCase().padStart(2, '0');
}

function toOffsetHex(n: number | null): string {
  if (n == null) return '········';
  return n.toString(16).toUpperCase().padStart(8, '0');
}

// ---------------------------------------------------------------------------
// Selection & Clipboard (Hex / C array / Base64)
// ---------------------------------------------------------------------------
function onCellMouseDown(e: MouseEvent, side: 'left' | 'right', vis: number) {
  if (e.button !== 0 || vis >= totalVisualSize.value) return;
  pendingNibble.value = null;
  selSide.value = side;
  if (e.shiftKey) {
    selFocus.value = vis;
  } else {
    selAnchor.value = vis;
    selFocus.value = vis;
    isDragging.value = true;
  }
}

let dragFocusRaf: number | null = null;
let pendingDragVis: number | null = null;

function onCellMouseEnter(vis: number) {
  if (!isDragging.value || vis >= totalVisualSize.value) return;
  pendingDragVis = vis;
  if (dragFocusRaf != null) return;
  dragFocusRaf = requestAnimationFrame(() => {
    dragFocusRaf = null;
    if (pendingDragVis != null && isDragging.value) {
      selFocus.value = pendingDragVis;
    }
    pendingDragVis = null;
  });
}

function stopDrag() {
  isDragging.value = false;
  if (dragFocusRaf != null) {
    cancelAnimationFrame(dragFocusRaf);
    dragFocusRaf = null;
  }
  pendingDragVis = null;
}

function isInSelection(vis: number): boolean {
  return vis >= selRange.value.start && vis <= selRange.value.end;
}

function isBookmarked(side: 'left' | 'right', fileOff: number | null): boolean {
  return fileOff != null && bookmarkSet.value.has(`${side}:${fileOff}`);
}

const MAX_COPY_BYTES = 64 * 1024;

async function collectSelectedBytes(side: 'left' | 'right'): Promise<number[]> {
  const { start, end } = selRange.value;
  const count = end - start + 1;
  if (count <= 0) return [];
  if (count > MAX_COPY_BYTES) {
    throw new Error(t('msg.hex.copyLimit', { max: MAX_COPY_BYTES }));
  }
  const pageStart = currentVisualOffset.value;
  const pageEnd = pageStart + pageSize.value - 1;
  const inCurrentPage = start >= pageStart && end <= pageEnd;

  if (inCurrentPage) {
    const out: number[] = [];
    for (let vis = start; vis <= end; vis++) {
      const m = mapVisualSlot(vis);
      const off = side === 'left' ? m.leftOff : m.rightOff;
      const b = getEffectiveByteByFileOffset(side, off);
      if (b != null) out.push(b);
    }
    return out;
  }

  // Cross-page selection: fetch directly from disk and overlay pending patches
  const path = side === 'left' ? loadedLeftPath.value : loadedRightPath.value;
  const patches = side === 'left' ? pendingLeftPatches.value : pendingRightPatches.value;
  if (!resyncEnabled.value) {
    const sideShift = side === 'left' ? leftOffsetShift.value : rightOffsetShift.value;
    const fileStart = start + sideShift;
    const fetched = await readHexPage(path, path, fileStart, Math.max(16, count));
    const slice = fetched.leftBytes.slice(0, count);
    return slice.map((b, i) => (patches.has(fileStart + i) ? patches.get(fileStart + i)! : b));
  }
  let minOff = Infinity;
  let maxOff = -1;
  const offs: number[] = [];
  for (let vis = start; vis <= end; vis++) {
    const m = mapVisualSlot(vis);
    const off = side === 'left' ? m.leftOff : m.rightOff;
    if (off != null) {
      offs.push(off);
      if (off < minOff) minOff = off;
      if (off > maxOff) maxOff = off;
    }
  }
  if (offs.length === 0) return [];
  const span = maxOff - minOff + 1;
  if (span > MAX_COPY_BYTES) {
    throw new Error(t('msg.hex.copyLimit', { max: MAX_COPY_BYTES }));
  }
  const fetched = await readHexPage(path, path, minOff, Math.max(16, span));
  return offs
    .map((off) => {
      if (patches.has(off)) return patches.get(off)!;
      const rel = off - minOff;
      return rel >= 0 && rel < fetched.leftBytes.length ? fetched.leftBytes[rel] : -1;
    })
    .filter((b) => b >= 0);
}

function bytesToBase64(bytes: number[]): string {
  let bin = '';
  const CHUNK = 0x8000;
  for (let i = 0; i < bytes.length; i += CHUNK) {
    bin += String.fromCharCode(...bytes.slice(i, i + CHUNK));
  }
  return btoa(bin);
}

function formatBytesAs(bytes: number[], fmt: 'hex' | 'c' | 'base64'): string {
  if (fmt === 'hex') return bytes.map((b) => b.toString(16).toUpperCase().padStart(2, '0')).join(' ');
  if (fmt === 'base64') return bytesToBase64(bytes);
  const lines: string[] = [];
  for (let i = 0; i < bytes.length; i += 12) {
    lines.push('  ' + bytes.slice(i, i + 12).map((b) => `0x${b.toString(16).toUpperCase().padStart(2, '0')}`).join(', '));
  }
  return `const unsigned char data[${bytes.length}] = {\n${lines.join(',\n')}\n};`;
}

async function copyText(text: string) {
  await writeClipboardText(text);
}

async function copySelection(fmt: 'hex' | 'c' | 'base64' = copyFormat.value) {
  if (!hasLoadedData.value) return;
  try {
    const bytes = await collectSelectedBytes(selSide.value);
    if (bytes.length === 0) {
      emit('notify', tr('选区内没有可复制的字节', 'No bytes in the current selection'), 'info');
      return;
    }
    await copyText(formatBytesAs(bytes, fmt));
    const label = fmt === 'hex' ? 'Hex' : fmt === 'c' ? 'C Array' : 'Base64';
    emit('notify', t('msg.hex.copiedBytesAs', { count: bytes.length, label }), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------------------------------------------------------------------------
// Bookmarks
// ---------------------------------------------------------------------------
function currentSelectedFileOffset(): { side: 'left' | 'right'; offset: number } | null {
  const m = mapVisualSlot(selFocus.value);
  const preferred = selSide.value === 'left' ? m.leftOff : m.rightOff;
  if (preferred != null) return { side: selSide.value, offset: preferred };
  const other: 'left' | 'right' = selSide.value === 'left' ? 'right' : 'left';
  const fallback = other === 'left' ? m.leftOff : m.rightOff;
  return fallback != null ? { side: other, offset: fallback } : null;
}

function toggleBookmarkAtCursor() {
  const cur = currentSelectedFileOffset();
  if (!cur) return;
  const existing = bookmarks.value.findIndex((b) => b.side === cur.side && b.offset === cur.offset);
  if (existing >= 0) {
    bookmarks.value = bookmarks.value.filter((_, i) => i !== existing);
  } else {
    bookmarks.value = [
      ...bookmarks.value,
      { id: nextBookmarkId++, offset: cur.offset, side: cur.side, label: `0x${toOffsetHex(cur.offset)}` },
    ].sort((a, b) => a.offset - b.offset);
  }
  persistBookmarksForCurrentPair();
}

function toggleBookmarkPopover() {
  showBookmarkPopover.value = !showBookmarkPopover.value;
  if (showBookmarkPopover.value) {
    const cur = currentSelectedFileOffset();
    if (cur) {
      const existing = bookmarks.value.find((b) => b.side === cur.side && b.offset === cur.offset);
      bookmarkLabelInput.value = existing ? existing.label : '';
    } else {
      bookmarkLabelInput.value = '';
    }
    void nextTick(() => {
      clampPopoverToViewport(bookmarkPopoverEl.value, 12);
    });
  }
}

function addOrUpdateLabeledBookmark() {
  const cur = currentSelectedFileOffset();
  if (!cur) return;
  const label = bookmarkLabelInput.value.trim().slice(0, 48) || `0x${toOffsetHex(cur.offset)}`;
  const existingIdx = bookmarks.value.findIndex((b) => b.side === cur.side && b.offset === cur.offset);
  if (existingIdx >= 0) {
    const updated = [...bookmarks.value];
    updated[existingIdx] = { ...updated[existingIdx], label };
    bookmarks.value = updated;
  } else {
    bookmarks.value = [
      ...bookmarks.value,
      { id: nextBookmarkId++, offset: cur.offset, side: cur.side, label },
    ].sort((a, b) => a.offset - b.offset);
  }
  persistBookmarksForCurrentPair();
  bookmarkLabelInput.value = '';
  emit(
    'notify',
    tr('已保存偏移书签', 'Saved offset bookmark') + ` (${cur.side === 'left' ? 'L' : 'R'}:0x${toOffsetHex(cur.offset)} · ${label})`,
    'success',
  );
}

function clearAllBookmarks() {
  bookmarks.value = [];
  persistBookmarksForCurrentPair();
}

function toggleBookmarkAtRow(row: HexRow) {
  const side: 'left' | 'right' = row.leftOff != null ? 'left' : 'right';
  const off = row.leftOff ?? row.rightOff;
  if (off == null) return;
  const existing = bookmarks.value.findIndex((b) => b.side === side && b.offset === off);
  if (existing >= 0) {
    bookmarks.value = bookmarks.value.filter((_, i) => i !== existing);
  } else {
    bookmarks.value = [...bookmarks.value, { id: nextBookmarkId++, offset: off, side, label: `0x${toOffsetHex(off)}` }].sort(
      (a, b) => a.offset - b.offset,
    );
  }
  persistBookmarksForCurrentPair();
}

async function jumpToBookmark(bm: HexBookmark) {
  if (threeWayMode.value) threeWayMode.value = false;
  if (diffRowsOnly.value) diffRowsOnly.value = false;
  const vis = fileOffsetToVisual(bm.side, bm.offset);
  selSide.value = bm.side;
  selAnchor.value = vis;
  selFocus.value = vis;
  const targetPage = Math.floor(vis / pageSize.value) * pageSize.value;
  if (targetPage !== currentVisualOffset.value) {
    await loadPage(targetPage, vis);
  } else {
    scrollToVisualOffset(vis);
  }
  showBookmarkPopover.value = false;
}

async function jumpBookmarkStep(dir: 1 | -1) {
  const list = bookmarks.value;
  if (list.length === 0) return;
  const cur = currentSelectedFileOffset()?.offset ?? -1;
  let target: HexBookmark;
  if (dir === 1) {
    target = list.find((b) => b.offset > cur) ?? list[0];
  } else {
    target = [...list].reverse().find((b) => b.offset < cur) ?? list[list.length - 1];
  }
  await jumpToBookmark(target);
}

function removeBookmark(id: number) {
  bookmarks.value = bookmarks.value.filter((b) => b.id !== id);
  persistBookmarksForCurrentPair();
}

function onHexDocumentPointerDown(ev: MouseEvent) {
  const target = ev.target as Node | null;
  if (showBookmarkPopover.value && bookmarkTriggerWrapEl.value && target && !bookmarkTriggerWrapEl.value.contains(target)) {
    showBookmarkPopover.value = false;
  }
  if (threeWayBytePopover.value && threeWayBytePopoverEl.value && target && !threeWayBytePopoverEl.value.contains(target)) {
    threeWayBytePopover.value = null;
  }
}

// ---------------------------------------------------------------------------
// Jump Next / Prev Diff (smooth cross-page)
// ---------------------------------------------------------------------------
async function navigateToVisualRange(visStart: number, visLen = 1) {
  const safeStart = Math.max(0, Math.min(visStart, Math.max(0, totalVisualSize.value - 1)));
  const safeEnd = Math.min(totalVisualSize.value - 1, safeStart + Math.max(1, visLen) - 1);
  selAnchor.value = safeStart;
  selFocus.value = visLen <= 64 ? safeEnd : safeStart;
  const targetPage = Math.floor(safeStart / pageSize.value) * pageSize.value;
  if (targetPage !== currentVisualOffset.value) {
    await loadPage(targetPage, safeStart);
  } else {
    await nextTick();
    scrollToVisualOffset(safeStart);
  }
}

async function jumpDiffRange(step: 1 | -1) {
  const cur =
    step === 1
      ? (selRange.value ? selRange.value.end : selFocus.value)
      : (selRange.value ? selRange.value.start : selFocus.value);

  if (resyncEnabled.value && alignedScan.value) {
    const diffs = visualSegments.value.filter((vs) => vs.seg.kind !== 'equal');
    if (diffs.length === 0) return;
    let idx: number;
    if (step === 1) {
      idx = diffs.findIndex((d) => d.visStart > cur);
      if (idx < 0) {
        idx = 0;
        emit('notify', tr('已回到首个差异段', 'Wrapped to first diff segment'), 'info');
      }
    } else {
      idx = -1;
      for (let i = diffs.length - 1; i >= 0; i--) {
        if (diffs[i].visStart < cur) {
          idx = i;
          break;
        }
      }
      if (idx < 0) {
        idx = diffs.length - 1;
        emit('notify', tr('已回到末尾差异段', 'Wrapped to last diff segment'), 'info');
      }
    }
    activeRangeIdx.value = idx;
    await navigateToVisualRange(diffs[idx].visStart, Math.min(diffs[idx].visLen, 64));
    return;
  }

  if (!resyncEnabled.value && hasManualShift.value) {
    const pageDiffVis: number[] = [];
    for (const row of rows.value) {
      for (const c of row.cells) {
        if (c.diff && c.vis < totalVisualSize.value) pageDiffVis.push(c.vis);
      }
    }
    if (pageDiffVis.length === 0) {
      emit('notify', tr('当前偏移对齐页内无字节差异', 'No byte differences on the current shifted page'), 'info');
      return;
    }
    let targetVis: number | undefined;
    if (step === 1) {
      targetVis = pageDiffVis.find((v) => v > cur) ?? pageDiffVis[0];
    } else {
      for (let i = pageDiffVis.length - 1; i >= 0; i--) {
        if (pageDiffVis[i] < cur) {
          targetVis = pageDiffVis[i];
          break;
        }
      }
      if (targetVis === undefined) targetVis = pageDiffVis[pageDiffVis.length - 1];
    }
    await navigateToVisualRange(targetVis, 1);
    return;
  }

  const s = summary.value;
  if (!s || s.diffBytes === 0) return;

  // Use streaming search when ranges are truncated (large files with >20k diff segments)
  if (s.truncatedRanges) {
    let hit = await findNextHexDiff(loadedLeftPath.value, loadedRightPath.value, cur, step === -1);
    if (!hit) {
      hit = await findNextHexDiff(loadedLeftPath.value, loadedRightPath.value, null, step === -1);
      if (hit) emit('notify', step === 1 ? tr('已回到首个差异', 'Wrapped to first diff') : tr('已回到末尾差异', 'Wrapped to last diff'), 'info');
    }
    if (hit) {
      await navigateToVisualRange(hit.startOffset, Math.min(hit.length, 64));
      return;
    }
  }

  const ranges = s.diffRanges;
  if (ranges.length === 0) return;
  let nextIdx = -1;
  if (step === 1) {
    nextIdx = ranges.findIndex((r) => r.startOffset > cur);
    if (nextIdx < 0) {
      nextIdx = 0;
      if (ranges.length > 1) emit('notify', tr('已回到首个差异', 'Wrapped to first diff'), 'info');
    }
  } else {
    for (let i = ranges.length - 1; i >= 0; i--) {
      if (ranges[i].startOffset < cur) {
        nextIdx = i;
        break;
      }
    }
    if (nextIdx < 0) {
      nextIdx = ranges.length - 1;
      if (ranges.length > 1) emit('notify', tr('已回到末尾差异', 'Wrapped to last diff'), 'info');
    }
  }
  activeRangeIdx.value = nextIdx;
  const r = ranges[nextIdx];
  await navigateToVisualRange(r.startOffset, Math.min(r.length, 64));
}

// ---------------------------------------------------------------------------
// Goto & Find (with validation, wrap-around, and error handling)
// ---------------------------------------------------------------------------
async function doGotoOffset() {
  if (!hasLoadedData.value) return;
  const raw = gotoHexInput.value.trim();
  const isDec = raw.startsWith('#');
  const val = isDec ? parseInt(raw.slice(1), 10) : parseInt(raw.replace(/^0x/i, ''), 16);
  if (Number.isNaN(val) || val < 0) {
    emit('notify', tr('请输入合法的十六进制偏移 (如 0x100) 或十进制 (#256)', 'Enter a valid hex offset (e.g. 0x100) or decimal (#256)'), 'error');
    return;
  }
  const sideSize = selSide.value === 'left' ? summary.value?.leftSize ?? 0 : summary.value?.rightSize ?? 0;
  const maxBound = Math.max(0, (resyncEnabled.value ? sideSize : totalVisualSize.value) - 1);
  const bounded = Math.min(val, maxBound);
  if (val > maxBound) {
    emit('notify', t('msg.hex.offsetClamped', { offset: toOffsetHex(bounded) }), 'info');
  }
  const vis = resyncEnabled.value ? fileOffsetToVisual(selSide.value, bounded) : bounded;
  await navigateToVisualRange(vis, 1);
}

function parseSearchPattern(): number[] | null {
  const raw = findInput.value.trim();
  if (!raw) return null;
  if (findMode.value === 'ascii' || findMode.value === 'utf8') {
    return Array.from(new TextEncoder().encode(raw));
  }
  const compact = raw.replace(/0x/gi, '').replace(/[\s,_-]+/g, '');
  if (!compact || compact.length % 2 !== 0 || !/^[0-9a-fA-F]+$/.test(compact)) {
    emit('notify', tr('请输入偶数位十六进制字节 (例如 DE AD BE EF 或 DEADBEEF)', 'Enter an even number of hex digits (e.g. DE AD BE EF or DEADBEEF)'), 'error');
    return null;
  }
  const bytes: number[] = [];
  for (let i = 0; i < compact.length; i += 2) {
    bytes.push(parseInt(compact.slice(i, i + 2), 16));
  }
  return bytes;
}

async function jumpToPatternMatch(idx: number) {
  const res = patternSearchResult.value;
  if (!res || idx < 0 || idx >= res.matches.length) return;
  const match = res.matches[idx];
  const byteLen = Math.max(1, match.matchedHex.trim().split(/\s+/).filter(Boolean).length);
  if (threeWayMode.value) threeWayMode.value = false;
  if (diffRowsOnly.value) diffRowsOnly.value = false;
  activePatternMatchIdx.value = idx;
  selSide.value = patternSearchSide.value;
  const vis = fileOffsetToVisual(patternSearchSide.value, match.offset);
  await navigateToVisualRange(vis, Math.min(byteLen, 64));
}

function stepPatternMatch(delta: 1 | -1) {
  const res = patternSearchResult.value;
  if (!res || res.matches.length === 0) return;
  const len = res.matches.length;
  const cur = activePatternMatchIdx.value < 0 ? 0 : activePatternMatchIdx.value;
  const next = (cur + delta + len) % len;
  void jumpToPatternMatch(next);
}

async function doFindHex() {
  const targetPath = findSide.value === 'left' ? loadedLeftPath.value : loadedRightPath.value;
  if (!targetPath) return;

  if (findMode.value === 'wildcard' || findMode.value === 'regexAscii') {
    const query = findInput.value.trim();
    if (!query || patternSearchBusy.value) return;
    const searchKey = `${findMode.value}|${findSide.value}|${findRegexCaseSensitive.value ? '1' : '0'}|${query}`;
    if (
      searchKey === lastPatternSearchKey &&
      patternSearchResult.value &&
      patternSearchResult.value.matches.length > 0
    ) {
      stepPatternMatch(1);
      return;
    }
    patternSearchBusy.value = true;
    try {
      const res =
        findMode.value === 'wildcard'
          ? await findHexWildcardPattern(targetPath, query, 0, 200)
          : await findHexRegexAscii(targetPath, query, findRegexCaseSensitive.value, 0, 200);
      patternSearchResult.value = res;
      patternSearchSide.value = findSide.value;
      lastPatternSearchKey = searchKey;
      if (res.matches.length > 0) {
        await jumpToPatternMatch(0);
        emit(
          'notify',
          `${tr('匹配成功，命中数量', 'Pattern search matched')}: ${res.totalMatches}${res.truncated ? '+' : ''}`,
          'success',
        );
      } else {
        activePatternMatchIdx.value = -1;
        emit('notify', tr('未找到匹配的字节序列', 'No matching byte pattern found'), 'info');
      }
    } catch (err) {
      emit('notify', String(err), 'error');
    } finally {
      patternSearchBusy.value = false;
    }
    return;
  }

  patternSearchResult.value = null;
  activePatternMatchIdx.value = -1;
  lastPatternSearchKey = '';

  const pattern = parseSearchPattern();
  if (!pattern || pattern.length === 0) return;
  try {
    const m = mapVisualSlot(selFocus.value);
    const curOff = findSide.value === 'left' ? m.leftOff : m.rightOff;
    const startOff = curOff != null ? curOff + 1 : 0;
    let hit = await findHexPattern(targetPath, pattern, startOff);
    let wrapped = false;
    if (hit == null && startOff > 0) {
      hit = await findHexPattern(targetPath, pattern, 0);
      wrapped = hit != null;
    }
    if (hit != null) {
      const vis = fileOffsetToVisual(findSide.value, hit);
      selSide.value = findSide.value;
      await navigateToVisualRange(vis, pattern.length);
      emit(
        'notify',
        wrapped
          ? t('msg.hex.searchWrapped', { offset: toOffsetHex(hit) })
          : t('msg.hex.searchFound', { offset: toOffsetHex(hit) }),
        'success',
      );
    } else {
      emit('notify', tr('未找到匹配字节序列', 'Byte sequence not found'), 'info');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------------------------------------------------------------------------
// Editing, Structural Insert/Delete, Undo/Redo & Binary Structure Inspector
// ---------------------------------------------------------------------------
function pushHexHistory(entry: HexHistoryEntry) {
  const next = [...hexUndoStack.value, entry];
  hexUndoStack.value = next.length > MAX_HEX_HISTORY ? next.slice(-MAX_HEX_HISTORY) : next;
  hexRedoStack.value = [];
}

function applyPatch(side: 'left' | 'right', fileOffset: number, value: number, coalesceWithTop = false) {
  const prevLeft = new Map(pendingLeftPatches.value);
  const prevRight = new Map(pendingRightPatches.value);
  let nextLeft = prevLeft;
  let nextRight = prevRight;
  if (side === 'left') {
    nextLeft = new Map(prevLeft);
    nextLeft.set(fileOffset, value);
    pendingLeftPatches.value = nextLeft;
  } else {
    nextRight = new Map(prevRight);
    nextRight.set(fileOffset, value);
    pendingRightPatches.value = nextRight;
  }
  const stack = hexUndoStack.value;
  if (coalesceWithTop && stack.length > 0 && stack[stack.length - 1].kind === 'patch') {
    const top = stack[stack.length - 1] as Extract<HexHistoryEntry, { kind: 'patch' }>;
    const updated = [...stack.slice(0, -1), { ...top, nextLeft: new Map(nextLeft), nextRight: new Map(nextRight) }];
    hexUndoStack.value = updated;
    hexRedoStack.value = [];
  } else {
    pushHexHistory({
      kind: 'patch',
      prevLeft,
      prevRight,
      nextLeft: new Map(nextLeft),
      nextRight: new Map(nextRight),
    });
  }
}

/** O(N) batch patch helper: clones the patch Map ONCE instead of per-byte O(N²) copying. */
function applyPatchesBatch(side: 'left' | 'right', entries: ReadonlyArray<readonly [number, number]>) {
  if (entries.length === 0) return;
  const prevLeft = new Map(pendingLeftPatches.value);
  const prevRight = new Map(pendingRightPatches.value);
  const src = side === 'left' ? prevLeft : prevRight;
  const next = new Map(src);
  for (let i = 0; i < entries.length; i++) {
    next.set(entries[i][0], entries[i][1]);
  }
  if (side === 'left') {
    pendingLeftPatches.value = next;
    pushHexHistory({
      kind: 'patch',
      prevLeft,
      prevRight,
      nextLeft: new Map(next),
      nextRight: prevRight,
    });
  } else {
    pendingRightPatches.value = next;
    pushHexHistory({
      kind: 'patch',
      prevLeft,
      prevRight,
      nextLeft: prevLeft,
      nextRight: new Map(next),
    });
  }
}

function parseHexByteSequence(raw: string): number[] | null {
  const compact = raw.trim().replace(/0x/gi, '').replace(/[\s,_-]+/g, '');
  if (!compact || compact.length % 2 !== 0 || !/^[0-9a-fA-F]+$/.test(compact)) {
    return null;
  }
  const bytes: number[] = [];
  for (let i = 0; i < compact.length; i += 2) {
    bytes.push(parseInt(compact.slice(i, i + 2), 16));
  }
  return bytes;
}

async function insertBytesAtCursor() {
  if (!hasLoadedData.value || hexEditBusy.value) return;
  const cur = currentSelectedFileOffset() ?? { side: selSide.value, offset: 0 };
  const path = cur.side === 'left' ? loadedLeftPath.value : loadedRightPath.value;
  if (!path) return;
  const raw = await appPrompt(t('hexFillPrompt'), {
    title: t('hex.adv.insertBytes'),
    defaultValue: '00',
  });
  if (raw == null) return;
  const bytes = parseHexByteSequence(raw);
  if (!bytes || bytes.length === 0) {
    emit('notify', t('hexFillInvalid'), 'error');
    return;
  }
  hexEditBusy.value = true;
  try {
    const forwardOp: HexEditOp = { kind: 'insert', offset: cur.offset, bytes };
    const inverseOp: HexEditOp = { kind: 'delete', offset: cur.offset, length: bytes.length };
    await applyHexEdits(path, [forwardOp]);
    pushHexHistory({ kind: 'structural', side: cur.side, path, forwardOp, inverseOp });
    emit('notify', `${t('hex.adv.insertBytes')} (+${bytes.length} B)`, 'success');
    await loadAll({
      forceDiscard: true,
      keepOffset: true,
      preserveSide: cur.side === 'left' ? 'right' : 'left',
      keepHistory: true,
    });
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    hexEditBusy.value = false;
  }
}

async function deleteSelectedBytes() {
  if (!hasLoadedData.value || hexEditBusy.value) return;
  const side = selSide.value;
  const path = side === 'left' ? loadedLeftPath.value : loadedRightPath.value;
  if (!path) return;

  const { start, end } = selRange.value;
  const rawOffsets: number[] = [];
  for (let vis = start; vis <= end && rawOffsets.length <= 65536; vis++) {
    const m = mapVisualSlot(vis);
    const off = side === 'left' ? m.leftOff : m.rightOff;
    if (off != null) rawOffsets.push(off);
  }
  if (rawOffsets.length === 0) return;
  if (rawOffsets.length > 65536) {
    emit('notify', t('hexFillTooLarge'), 'error');
    return;
  }
  const offset = rawOffsets[0];
  let contiguousLen = 1;
  while (
    contiguousLen < rawOffsets.length &&
    rawOffsets[contiguousLen] === offset + contiguousLen
  ) {
    contiguousLen++;
  }

  hexEditBusy.value = true;
  try {
    const fetched = await readHexPage(path, path, offset, Math.max(16, contiguousLen));
    const deletedBytes = fetched.leftBytes.slice(0, contiguousLen);
    if (deletedBytes.length === 0) return;
    const forwardOp: HexEditOp = { kind: 'delete', offset, length: deletedBytes.length };
    const inverseOp: HexEditOp = { kind: 'insert', offset, bytes: deletedBytes };
    await applyHexEdits(path, [forwardOp]);
    pushHexHistory({ kind: 'structural', side, path, forwardOp, inverseOp });
    emit('notify', `${t('hex.adv.deleteBytes')} (-${deletedBytes.length} B)`, 'success');
    await loadAll({
      forceDiscard: true,
      keepOffset: true,
      preserveSide: side === 'left' ? 'right' : 'left',
      keepHistory: true,
    });
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    hexEditBusy.value = false;
  }
}

async function undoHexEdit() {
  if (hexEditBusy.value) return;
  const stack = hexUndoStack.value;
  if (stack.length === 0) return;
  const entry = stack[stack.length - 1];
  pendingNibble.value = null;

  if (entry.kind === 'patch') {
    hexUndoStack.value = stack.slice(0, -1);
    hexRedoStack.value = [...hexRedoStack.value, entry].slice(-MAX_HEX_HISTORY);
    pendingLeftPatches.value = new Map(entry.prevLeft);
    pendingRightPatches.value = new Map(entry.prevRight);
    return;
  }

  hexEditBusy.value = true;
  try {
    await applyHexEdits(entry.path, [entry.inverseOp]);
    hexUndoStack.value = stack.slice(0, -1);
    hexRedoStack.value = [...hexRedoStack.value, entry].slice(-MAX_HEX_HISTORY);
    await loadAll({
      forceDiscard: true,
      keepOffset: true,
      preserveSide: entry.side === 'left' ? 'right' : 'left',
      keepHistory: true,
    });
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    hexEditBusy.value = false;
  }
}

async function redoHexEdit() {
  if (hexEditBusy.value) return;
  const stack = hexRedoStack.value;
  if (stack.length === 0) return;
  const entry = stack[stack.length - 1];
  pendingNibble.value = null;

  if (entry.kind === 'patch') {
    hexRedoStack.value = stack.slice(0, -1);
    hexUndoStack.value = [...hexUndoStack.value, entry].slice(-MAX_HEX_HISTORY);
    pendingLeftPatches.value = new Map(entry.nextLeft);
    pendingRightPatches.value = new Map(entry.nextRight);
    return;
  }

  hexEditBusy.value = true;
  try {
    await applyHexEdits(entry.path, [entry.forwardOp]);
    hexRedoStack.value = stack.slice(0, -1);
    hexUndoStack.value = [...hexUndoStack.value, entry].slice(-MAX_HEX_HISTORY);
    await loadAll({
      forceDiscard: true,
      keepOffset: true,
      preserveSide: entry.side === 'left' ? 'right' : 'left',
      keepHistory: true,
    });
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    hexEditBusy.value = false;
  }
}

async function loadBinaryStructure() {
  const path = structSide.value === 'left' ? loadedLeftPath.value : loadedRightPath.value;
  if (!path) {
    structReport.value = null;
    return;
  }
  const seq = ++structSeq;
  structLoading.value = true;
  try {
    const rep = await inspectBinaryStructure(path);
    if (seq !== structSeq) return;
    structReport.value = rep;
    collapsedStructKeys.value = new Set();
  } catch (err) {
    if (seq !== structSeq) return;
    structReport.value = null;
    emit('notify', String(err), 'error');
  } finally {
    if (seq === structSeq) structLoading.value = false;
  }
}

function toggleStructDrawer() {
  showStructDrawer.value = !showStructDrawer.value;
  if (showStructDrawer.value) {
    void loadBinaryStructure();
  }
}

function setStructSide(side: 'left' | 'right') {
  if (structSide.value === side) return;
  structSide.value = side;
  if (showStructDrawer.value) {
    void loadBinaryStructure();
  }
}

function toggleStructNode(key: string) {
  const next = new Set(collapsedStructKeys.value);
  if (next.has(key)) next.delete(key);
  else next.add(key);
  collapsedStructKeys.value = next;
}

async function jumpToStructNode(node: BinaryFieldNode) {
  const vis = fileOffsetToVisual(structSide.value, node.offset);
  selSide.value = structSide.value;
  await navigateToVisualRange(vis, Math.min(Math.max(1, node.length), 64));
}

async function editByte(side: 'left' | 'right', fileOffset: number | null) {
  if (fileOffset == null) return;
  const cur = getEffectiveByteByFileOffset(side, fileOffset);
  const sideLabel = side === 'left' ? tr('左侧', 'Left') : tr('右侧', 'Right');
  const input = await appPrompt(
    t('msg.hex.editBytePrompt', { side: sideLabel, offset: toOffsetHex(fileOffset) }),
    cur != null ? toHex(cur) : '00',
    { title: tr('修改字节', 'Edit Byte') },
  );
  if (input == null) return;
  const clean = input.trim().replace(/^0x/i, '');
  if (!/^[0-9a-fA-F]{1,2}$/.test(clean)) {
    emit('notify', tr('请输入合法的十六进制字节 (00–FF)', 'Enter a valid hex byte (00–FF)'), 'error');
    return;
  }
  applyPatch(side, fileOffset, parseInt(clean, 16));
}

function copySelectedBytesAcross(direction: 'lr' | 'rl') {
  const { start, end } = selRange.value;
  const count = end - start + 1;
  if (count > pageSize.value) {
    emit('notify', tr('请先缩小当前页内的选区再复制', 'Select bytes within the current page to copy across'), 'info');
    return;
  }
  const batch: Array<[number, number]> = [];
  for (let vis = start; vis <= end; vis++) {
    const m = mapVisualSlot(vis);
    if (direction === 'lr') {
      const val = getEffectiveByteByFileOffset('left', m.leftOff);
      const dstOff = resyncEnabled.value || hasManualShift.value ? m.rightOff : m.leftOff;
      if (val != null && dstOff != null) {
        batch.push([dstOff, val]);
      }
    } else {
      const val = getEffectiveByteByFileOffset('right', m.rightOff);
      const dstOff = resyncEnabled.value || hasManualShift.value ? m.leftOff : m.rightOff;
      if (val != null && dstOff != null) {
        batch.push([dstOff, val]);
      }
    }
  }
  if (batch.length > 0) {
    applyPatchesBatch(direction === 'lr' ? 'right' : 'left', batch);
    emit('notify', t('msg.hex.stagedCopyBytes', { count: batch.length }), 'info');
  }
}

async function savePatches(side: 'left' | 'right') {
  const map = side === 'left' ? pendingLeftPatches.value : pendingRightPatches.value;
  const path = side === 'left' ? loadedLeftPath.value : loadedRightPath.value;
  if (map.size === 0 || !path) return;
  const patches: HexBytePatch[] = Array.from(map.entries()).map(([offset, value]) => ({ offset, value }));
  try {
    await patchHexFile(path, patches);
    emit('notify', t('msg.hex.savedBytePatches', { count: patches.length }), 'success');
    // Preserve the OTHER side's unsaved patches and keep current page offset!
    await loadAll({ forceDiscard: true, keepOffset: true, preserveSide: side === 'left' ? 'right' : 'left' });
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------------------------------------------------------------------------
// Keyboard navigation & inline hex editing
// ---------------------------------------------------------------------------
function focusHexFind() {
  hexFindInputEl.value?.focus();
  hexFindInputEl.value?.select();
}

function focusHexGoto() {
  hexGotoInputEl.value?.focus();
  hexGotoInputEl.value?.select();
}

function onHexWindowKeydown(e: KeyboardEvent) {
  if (!hexRootEl.value || hexRootEl.value.offsetParent === null) return;
  if (e.key === 'Escape') {
    if (showBinaryPatchModal.value) {
      showBinaryPatchModal.value = false;
      return;
    }
    if (threeWayBytePopover.value) {
      threeWayBytePopover.value = null;
      return;
    }
    if (showBookmarkPopover.value) {
      showBookmarkPopover.value = false;
      return;
    }
  }
  if (document.querySelector('.modal-card, .app-dialog-card, .cmd-palette')) return;
  const targetEl = (e.target as HTMLElement | null) ?? (document.activeElement as HTMLElement | null);
  const tag = targetEl?.tagName;
  const inInput = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
  const inForeignInput = inInput && (!targetEl || !hexRootEl.value.contains(targetEl));
  if (inForeignInput) return;

  const key = e.key.toLowerCase();
  if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && key === 's') {
    if (hasPendingPatches.value) {
      e.preventDefault();
      void (async () => {
        if (pendingLeftPatches.value.size > 0) await savePatches('left');
        if (pendingRightPatches.value.size > 0) await savePatches('right');
      })();
    }
    return;
  }
  if (e.key === 'F7') {
    e.preventDefault();
    void jumpDiffRange(e.shiftKey ? -1 : 1);
    return;
  }
  if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && key === 'g') {
    e.preventDefault();
    focusHexGoto();
    return;
  }
  if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && key === 'f') {
    e.preventDefault();
    focusHexFind();
    return;
  }
  if (e.key === 'F3' && findInput.value.trim() && hasLoadedData.value) {
    e.preventDefault();
    void doFindHex();
    return;
  }
  if (inInput) return;
  if ((e.ctrlKey || e.metaKey) && !e.altKey && key === 'z') {
    e.preventDefault();
    if (e.shiftKey) void redoHexEdit();
    else void undoHexEdit();
    return;
  }
  if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && key === 'y') {
    e.preventDefault();
    void redoHexEdit();
    return;
  }
  if (e.key === 'F2' && hasLoadedData.value) {
    e.preventDefault();
    void jumpBookmarkStep(e.shiftKey ? -1 : 1);
    return;
  }
  if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && key === 'b' && hasLoadedData.value) {
    e.preventDefault();
    toggleBookmarkAtCursor();
  }
}

function onKeydown(e: KeyboardEvent) {
  const tag = (e.target as HTMLElement | null)?.tagName;
  const inInput = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
  if (inInput || !hasLoadedData.value) return;

  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'c') {
    e.preventDefault();
    void copySelection(copyFormat.value);
    return;
  }
  if (e.key === 'Enter') {
    e.preventDefault();
    const cur = currentSelectedFileOffset();
    if (cur) editByte(cur.side, cur.offset);
    return;
  }
  if (e.key === 'Escape') {
    pendingNibble.value = null;
    return;
  }

  // Arrow navigation (with Shift for range selection)
  const bpr = bytesPerRow.value;
  let delta = 0;
  if (e.key === 'ArrowRight') delta = 1;
  else if (e.key === 'ArrowLeft') delta = -1;
  else if (e.key === 'ArrowDown') delta = bpr;
  else if (e.key === 'ArrowUp') delta = -bpr;
  if (delta !== 0) {
    e.preventDefault();
    pendingNibble.value = null;
    const next = Math.max(0, Math.min(totalVisualSize.value - 1, selFocus.value + delta));
    selFocus.value = next;
    if (!e.shiftKey) selAnchor.value = next;
    const targetPage = Math.floor(next / pageSize.value) * pageSize.value;
    if (targetPage !== currentVisualOffset.value) {
      void loadPage(targetPage, next);
    } else {
      scrollToVisualOffset(next);
    }
    return;
  }

  // Direct two-nibble hex typing on focused byte
  if (!e.ctrlKey && !e.metaKey && !e.altKey && /^[0-9a-fA-F]$/.test(e.key)) {
    const cur = currentSelectedFileOffset();
    if (!cur) return;
    e.preventDefault();
    const nib = parseInt(e.key, 16);
    if (pendingNibble.value && pendingNibble.value.side === cur.side && pendingNibble.value.fileOffset === cur.offset) {
      const byteVal = (pendingNibble.value.high << 4) | nib;
      pendingNibble.value = null;
      applyPatch(cur.side, cur.offset, byteVal, true);
      if (selFocus.value + 1 < totalVisualSize.value) {
        selFocus.value += 1;
        selAnchor.value = selFocus.value;
      }
    } else {
      const existing = getEffectiveByteByFileOffset(cur.side, cur.offset) ?? 0;
      pendingNibble.value = { side: cur.side, fileOffset: cur.offset, high: nib };
      applyPatch(cur.side, cur.offset, (nib << 4) | (existing & 0x0f), false);
    }
  }
}

// ---------------------------------------------------------------------------
// Live Multi-Type Data Inspector (both Left & Right, LE/BE toggle)
// ---------------------------------------------------------------------------
const HEX_UTF8_DECODER = new TextDecoder('utf-8', { fatal: false });

const inspector = computed(() => {
  const m = mapVisualSlot(selFocus.value);
  const le = littleEndian.value;
  const readBytes = (side: 'left' | 'right', startOff: number | null): Uint8Array => {
    if (startOff == null) return new Uint8Array(0);
    const buf = new Uint8Array(8);
    let len = 0;
    for (let i = 0; i < 8; i++) {
      const b = getEffectiveByteByFileOffset(side, startOff + i);
      if (b == null) break;
      buf[i] = b;
      len++;
    }
    return buf.subarray(0, len);
  };
  const decode = (bytes: Uint8Array) => {
    if (bytes.length === 0) return null;
    const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    let utf8Char = '';
    try {
      const dec = HEX_UTF8_DECODER.decode(bytes.subarray(0, Math.min(4, bytes.length)));
      const first = Array.from(dec)[0] ?? '';
      utf8Char = first && first.charCodeAt(0) >= 0x20 ? first : '·';
    } catch {
      utf8Char = '·';
    }
    let utf16Char = '';
    if (bytes.length >= 2) {
      const code = dv.getUint16(0, le);
      utf16Char = code >= 0x20 && code !== 0x7f ? String.fromCharCode(code) : '·';
    }
    let i64: string | null = null;
    let u64: string | null = null;
    let f64: string | null = null;
    if (bytes.length >= 8) {
      try {
        i64 = dv.getBigInt64(0, le).toString();
        u64 = dv.getBigUint64(0, le).toString();
      } catch {
        // BigInt unsupported fallback
      }
      f64 = dv.getFloat64(0, le).toPrecision(8);
    }
    const u32 = bytes.length >= 4 ? dv.getUint32(0, le) : null;
    const unixTime =
      u32 != null && u32 >= 946684800 && u32 <= 2524608000
        ? new Date(u32 * 1000).toISOString().slice(0, 19).replace('T', ' ')
        : null;
    return {
      u8: bytes[0],
      i8: dv.getInt8(0),
      bin: bytes[0].toString(2).padStart(8, '0'),
      u16: bytes.length >= 2 ? dv.getUint16(0, le) : null,
      i16: bytes.length >= 2 ? dv.getInt16(0, le) : null,
      u32,
      i32: bytes.length >= 4 ? dv.getInt32(0, le) : null,
      u64,
      i64,
      f32: bytes.length >= 4 ? dv.getFloat32(0, le).toPrecision(6) : null,
      f64,
      utf8: utf8Char,
      utf16: utf16Char,
      unixTime,
    };
  };
  return {
    leftOffsetHex: `0x${toOffsetHex(m.leftOff)}`,
    rightOffsetHex: `0x${toOffsetHex(m.rightOff)}`,
    left: decode(readBytes('left', m.leftOff)),
    right: decode(readBytes('right', m.rightOff)),
  };
});

async function fillSelectionWithByte() {
  if (!hasLoadedData.value) return;
  const raw = await appPrompt(
    t('hexFillPrompt'),
    { title: t('hexFillBtn'), defaultValue: '00' },
  );
  if (raw == null) return;
  const clean = raw.trim().replace(/^0x/i, '');
  if (!/^[0-9a-fA-F]{1,2}$/.test(clean)) {
    emit('notify', t('hexFillInvalid'), 'error');
    return;
  }
  const val = parseInt(clean, 16);
  const { start, end } = selRange.value;
  if (end - start + 1 > 65536) {
    emit('notify', t('hexFillTooLarge'), 'error');
    return;
  }
  const batch: Array<[number, number]> = [];
  for (let vis = start; vis <= end; vis++) {
    const m = mapVisualSlot(vis);
    const off = selSide.value === 'left' ? m.leftOff : m.rightOff;
    if (off != null) {
      batch.push([off, val]);
    }
  }
  if (batch.length > 0) {
    applyPatchesBatch(selSide.value, batch);
    emit('notify', `${t('hexFillDone')} (${batch.length} B = 0x${val.toString(16).toUpperCase().padStart(2, '0')})`, 'success');
  }
}

async function exportHexHtmlReport() {
  if (!hasLoadedData.value || !loadedLeftPath.value || !loadedRightPath.value) return;
  try {
    const html = await exportHexDiffHtml(
      loadedLeftPath.value,
      loadedRightPath.value,
      currentVisualOffset.value,
      Math.min(65536, Math.max(pageSize.value, 16384)),
      bytesPerRow.value,
    );
    const saved = await saveExportReport('hex-diff-report.html', html, 'HTML Report', ['html']);
    if (saved) emit('notify', `${t('exportHtml')}: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function openFileInfoCompare() {
  const l = loadedLeftPath.value || leftPathIn.value.trim();
  const r = loadedRightPath.value || rightPathIn.value.trim();
  if (!l || !r || fileInfoLoading.value) return;
  fileInfoLoading.value = true;
  try {
    fileInfoModal.value = await compareFileInfo(l, r);
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    fileInfoLoading.value = false;
  }
}

const totalPages = computed(() => {
  if (threeWayMode.value && threeWayPage.value) {
    return Math.max(1, Math.ceil(threeWayTotalSize.value / pageSize.value));
  }
  return diffRowsOnly.value && diffOnlyPage.value
    ? Math.max(1, diffOnlyPage.value.totalPages)
    : Math.max(1, Math.ceil(totalVisualSize.value / pageSize.value));
});
const currentPageNum = computed(() => {
  if (threeWayMode.value && threeWayPage.value) {
    return Math.floor(threeWayOffset.value / pageSize.value) + 1;
  }
  return diffRowsOnly.value && diffOnlyPage.value
    ? diffOnlyPage.value.pageIndex + 1
    : Math.floor(currentVisualOffset.value / pageSize.value) + 1;
});

function goPrevPage() {
  if (threeWayMode.value && threeWayPage.value) {
    void loadThreeWayPage(Math.max(0, threeWayOffset.value - pageSize.value));
    return;
  }
  if (diffRowsOnly.value && diffOnlyPage.value) {
    if (diffOnlyPage.value.pageIndex > 0) {
      void loadDiffOnlyPage(diffOnlyPage.value.pageIndex - 1);
    }
    return;
  }
  void loadPage(currentVisualOffset.value - pageSize.value);
}

function goNextPage() {
  if (threeWayMode.value && threeWayPage.value) {
    if (threeWayOffset.value + pageSize.value < threeWayTotalSize.value) {
      void loadThreeWayPage(threeWayOffset.value + pageSize.value);
    }
    return;
  }
  if (diffRowsOnly.value && diffOnlyPage.value) {
    if (diffOnlyPage.value.pageIndex + 1 < diffOnlyPage.value.totalPages) {
      void loadDiffOnlyPage(diffOnlyPage.value.pageIndex + 1);
    }
    return;
  }
  void loadPage(currentVisualOffset.value + pageSize.value);
}

// Active 16-byte window & current selection bytes for HexAnalysisDrawer Tab 6
const activeInspectBytes = computed<number[]>(() => {
  if (!hasLoadedData.value) return [];
  const side = selSide.value;
  const startOff = analysisSelectionOffsets.value.activeOffset;
  if (startOff == null || startOff < 0) return [];
  const out: number[] = [];
  for (let i = 0; i < 16; i++) {
    const b = getEffectiveByteByFileOffset(side, startOff + i);
    if (b == null) break;
    out.push(b);
  }
  return out;
});

const activeSelectionBytes = computed<number[]>(() => {
  if (!hasLoadedData.value) return [];
  const side = selSide.value;
  const { start, end } = selRange.value;
  const capEnd = Math.min(end, start + 4095);
  const out: number[] = [];
  for (let vis = start; vis <= capEnd; vis++) {
    const m = mapVisualSlot(vis);
    const off = side === 'left' ? m.leftOff : m.rightOff;
    const b = getEffectiveByteByFileOffset(side, off);
    if (b != null) out.push(b);
  }
  return out;
});

const gridStyle = computed(() => {
  const asciiW = `${bytesPerRow.value * 8 + 20}px`;
  if (showDualOffsets.value) {
    return { gridTemplateColumns: `82px auto ${asciiW} 8px 82px auto ${asciiW}` };
  }
  return { gridTemplateColumns: `82px auto ${asciiW} 8px auto ${asciiW}` };
});

async function exportHexSummary() {
  if (!hasLoadedData.value) return;
  const lines: string[] = [
    tr('明镜比对 ClearDiff — 十六进制对比摘要', 'ClearDiff — Hex Compare Summary'),
    '========================================',
    `${tr('左侧文件', 'Left File')}:  ${loadedLeftPath.value || leftPathIn.value}`,
    `${tr('右侧文件', 'Right File')}: ${loadedRightPath.value || rightPathIn.value}`,
  ];
  if (resyncEnabled.value && alignedScan.value) {
    const a = alignedScan.value;
    lines.push(
      `${tr('对比模式', 'Mode')}:       ${tr('内容重同步', 'Content Resync')}`,
      `${tr('文件大小', 'Sizes')}:      L=${formatBytes(a.leftSize)} (${a.leftSize} B)  |  R=${formatBytes(a.rightSize)} (${a.rightSize} B)`,
      `${tr('差异统计', 'Diff Stats')}: ${a.diffSegments} ${tr('段差异', 'diff segment(s)')}, L=${a.leftDiffBytes} B, R=${a.rightDiffBytes} B, ${tr('重同步点', 'resync points')}=${a.resyncPoints}`,
      '',
      tr('--- 差异段列表 (最多显示前 200 条) ---', '--- Diff Segments (up to 200) ---'),
    );
    let shown = 0;
    for (const seg of a.segments) {
      if (seg.kind === 'equal') continue;
      if (shown >= 200) {
        lines.push(t('msg.hex.moreSegmentsOmitted', { count: a.diffSegments - shown }));
        break;
      }
      lines.push(
        `#${shown + 1} [${seg.kind.toUpperCase()}] L:0x${toOffsetHex(seg.leftOffset)} (${seg.leftLen} B)  ⇄  R:0x${toOffsetHex(seg.rightOffset)} (${seg.rightLen} B)`,
      );
      shown++;
    }
  } else if (summary.value) {
    const s = summary.value;
    lines.push(
      `${tr('对比模式', 'Mode')}:       ${tr('按偏移逐字节对比', 'Offset Positional Compare')}`,
      `${tr('文件大小', 'Sizes')}:      L=${formatBytes(s.leftSize)} (${s.leftSize} B)  |  R=${formatBytes(s.rightSize)} (${s.rightSize} B)`,
      `${tr('差异统计', 'Diff Stats')}: ${s.diffBytes} ${tr('字节不同', 'differing byte(s)')}, ${s.diffRanges.length} ${tr('段差异区间', 'diff range(s)')}`,
      '',
      tr('--- 差异区间列表 (最多显示前 200 条) ---', '--- Diff Ranges (up to 200) ---'),
    );
    const cap = Math.min(s.diffRanges.length, 200);
    for (let i = 0; i < cap; i++) {
      const r = s.diffRanges[i];
      lines.push(`#${i + 1} 0x${toOffsetHex(r.startOffset)} .. 0x${toOffsetHex(r.startOffset + r.length - 1)} (${r.length} B)`);
    }
    if (s.diffRanges.length > cap) {
      lines.push(t('msg.hex.moreRangesOmitted', { count: s.diffRanges.length - cap }));
    }
  }
  try {
    const saved = await saveExportReport('hex-diff-summary.txt', `${lines.join('\n')}\n`, 'Text Report', ['txt']);
    if (saved) {
      emit('notify', t('msg.hex.exportedSummary', { path: saved }), 'success');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

onMounted(() => {
  window.addEventListener('mouseup', stopDrag);
  window.addEventListener('keydown', onHexWindowKeydown);
  window.addEventListener('mousedown', onHexDocumentPointerDown);
  if (leftPathIn.value.trim() && rightPathIn.value.trim()) void loadAll();
});

onUnmounted(() => {
  window.removeEventListener('mouseup', stopDrag);
  window.removeEventListener('keydown', onHexWindowKeydown);
  window.removeEventListener('mousedown', onHexDocumentPointerDown);
  if (shiftReloadTimer !== null) {
    clearTimeout(shiftReloadTimer);
    shiftReloadTimer = null;
  }
});
</script>

<template>
  <div ref="hexRootEl" class="session-view" tabindex="0" @keydown="onKeydown" @contextmenu="onHexContextMenu">
    <div class="session-toolbar">
      <button class="btn primary sm" :disabled="loading" @click="loadAll()">
        <Icon name="refresh" :size="13" /> {{ t('compare') }}
      </button>
      <div class="toolbar-sep" />
      <button
        class="btn sm"
        :disabled="(!summary || summary.diffBytes === 0) && (!alignedScan || alignedScan.diffSegments === 0)"
        :title="`${t('prevDiff')} (Shift+F7)`"
        @click="jumpDiffRange(-1)"
      >
        <Icon name="arrowUp" :size="13" /> {{ t('prevDiff') }}
      </button>
      <button
        class="btn sm"
        :disabled="(!summary || summary.diffBytes === 0) && (!alignedScan || alignedScan.diffSegments === 0)"
        :title="`${t('nextDiff')} (F7)`"
        @click="jumpDiffRange(1)"
      >
        <Icon name="arrowDown" :size="13" /> {{ t('nextDiff') }}
      </button>
      <div class="toolbar-sep" />
      <label class="hx-opt" :title="tr('每行显示的字节数', 'Bytes displayed per row')">
        <select v-model.number="bytesPerRow" class="select sm-select" @change="onChangeBytesPerRow">
          <option :value="8">8 B/{{ tr('行', 'row') }}</option>
          <option :value="16">16 B/{{ tr('行', 'row') }}</option>
          <option :value="32">32 B/{{ tr('行', 'row') }}</option>
        </select>
      </label>
      <label class="hx-opt" :title="t('hexGroupTitle')">
        <select v-model.number="byteGroupSize" class="select sm-select">
          <option :value="1">{{ t('hexGroup1') }}</option>
          <option :value="2">{{ t('hexGroup2') }}</option>
          <option :value="4">{{ t('hexGroup4') }}</option>
          <option :value="8">{{ t('hexGroup8') }}</option>
        </select>
      </label>
      <label class="hx-opt" :title="tr('右侧文本预览列编码格式', 'Text preview column encoding')">
        <select
          v-model="textEncoding"
          class="select sm-select"
          data-testid="select-hex-text-encoding"
          :aria-label="tr('文本预览列编码', 'Text column encoding')"
        >
          <option value="ascii">ASCII</option>
          <option value="utf8">UTF-8</option>
          <option value="utf16le">UTF-16LE</option>
          <option value="gbk">GBK</option>
          <option value="ebcdic">EBCDIC</option>
        </select>
      </label>
      <label class="hx-opt" :title="tr('对存在小段插入/删除的文件启用对齐重同步', 'Align files with small insertions or deletions using bounded resync')">
        <input v-model="resyncEnabled" type="checkbox" @change="onToggleResync" /> {{ tr('插入/删除重同步', 'Resync (Ins/Del)') }}
      </label>
      <select
        v-if="resyncEnabled"
        v-model.number="resyncWindow"
        class="select sm-select"
        :title="tr('重同步搜索窗口大小', 'Resync look-ahead window')"
        @change="onToggleResync"
      >
        <option :value="256">±256 B</option>
        <option :value="1024">±1 KB</option>
        <option :value="4096">±4 KB</option>
        <option :value="16384">±16 KB</option>
      </select>
      <div
        class="hx-shift-group"
        :title="tr('独立设置左右文件起始字节偏移以对齐固件或协议头', 'Shift Left / Right byte read offsets independently to align firmware or packet headers')"
      >
        <label class="hx-shift-lbl">
          <span>{{ tr('左偏移', 'Left') }} +</span>
          <input
            v-model="leftShiftInput"
            type="number"
            min="0"
            step="1"
            class="input mono hx-shift-input"
            data-testid="input-hex-left-shift"
            :aria-label="tr('左侧字节偏移锚点 (+N)', 'Left byte offset shift (+N)')"
            @keydown.enter="applyManualShiftNow"
          />
        </label>
        <label class="hx-shift-lbl">
          <span>{{ tr('右偏移', 'Right') }} +</span>
          <input
            v-model="rightShiftInput"
            type="number"
            min="0"
            step="1"
            class="input mono hx-shift-input"
            data-testid="input-hex-right-shift"
            :aria-label="tr('右侧字节偏移锚点 (+M)', 'Right byte offset shift (+M)')"
            @keydown.enter="applyManualShiftNow"
          />
        </label>
        <button
          type="button"
          class="btn xs"
          data-testid="btn-hex-reset-shift"
          :disabled="!hasManualShift"
          :title="tr('重置左右手动偏移为 0', 'Reset manual byte shifts to 0')"
          @click="resetManualShifts"
        >
          0
        </button>
      </div>
      <button
        type="button"
        class="btn sm"
        data-testid="btn-hex-diff-only"
        :class="{ active: diffRowsOnly }"
        :disabled="!hasLoadedData || diffOnlyLoading"
        :title="tr('折叠相同字节行，仅展示存在差异的行及上下文', 'Fold identical byte rows and show only differing rows with context')"
        @click="toggleDiffRowsOnly"
      >
        {{ tr('仅显示差异行', 'Diff Rows Only') }}
      </button>
      <select
        v-if="diffRowsOnly"
        v-model.number="diffContextRows"
        class="select sm-select"
        data-testid="select-hex-diff-context"
        :title="tr('差异行前后保留的上下文行数', 'Context rows kept around each diff row')"
        @change="onChangeDiffContextRows"
      >
        <option :value="0">{{ tr('上下文 0 行', '0 ctx') }}</option>
        <option :value="2">{{ tr('上下文 2 行', '2 ctx') }}</option>
        <option :value="4">{{ tr('上下文 4 行', '4 ctx') }}</option>
      </select>
      <div class="toolbar-sep" />
      <input
        ref="hexGotoInputEl"
        v-model="gotoHexInput"
        class="input mono"
        style="width: 100px"
        placeholder="0x00000000"
        :aria-label="t('hexGotoOffset')"
        :title="t('hexGotoOffset')"
        @keydown.enter="doGotoOffset"
      />
      <button class="btn sm" :disabled="!hasLoadedData" @click="doGotoOffset">{{ tr('跳转', 'Go') }}</button>
      <select v-model="findMode" class="select sm-select" data-testid="select-hex-find-mode" :title="tr('查找与替换格式', 'Search & replace mode')">
        <option value="hex">Hex</option>
        <option value="ascii">ASCII</option>
        <option value="utf8">UTF-8</option>
        <option value="wildcard">{{ tr('通配符 Hex', 'Wildcard Hex') }}</option>
        <option value="regexAscii">{{ tr('正则 ASCII', 'Regex ASCII') }}</option>
      </select>
      <select v-model="findSide" class="select sm-select" :title="tr('查找与替换目标侧', 'Search & replace target side')">
        <option value="left">{{ tr('左', 'L') }}</option>
        <option value="right">{{ tr('右', 'R') }}</option>
      </select>
      <input
        ref="hexFindInputEl"
        v-model="findInput"
        class="input mono"
        style="width: 132px"
        :placeholder="
          findMode === 'hex'
            ? 'DE AD BE EF'
            : findMode === 'wildcard'
              ? '48 8B ?? 4?'
              : findMode === 'regexAscii'
                ? 'HTTP/[0-9]\\.[0-9]'
                : findMode === 'utf8'
                  ? 'UTF-8...'
                  : 'ASCII...'
        "
        :aria-label="tr('查找字节序列 (Ctrl+F，F3 查找下一个)', 'Find byte sequence (Ctrl+F, F3 for next)')"
        :title="tr('查找字节序列 (Ctrl+F，F3 查找下一个)', 'Find byte sequence (Ctrl+F, F3 for next)')"
        @keydown.enter="doFindHex"
      />
      <button
        v-if="findMode === 'regexAscii'"
        type="button"
        class="btn xs"
        :class="{ active: findRegexCaseSensitive }"
        data-testid="btn-hex-regex-case"
        :title="tr('切换正则匹配区分大小写', 'Toggle regex case sensitivity')"
        @click="findRegexCaseSensitive = !findRegexCaseSensitive"
      >
        Aa
      </button>
      <button class="btn sm" data-testid="btn-hex-find" :disabled="!hasLoadedData || patternSearchBusy" @click="doFindHex">
        {{ patternSearchBusy ? '…' : t('find') }}
      </button>
      <button
        type="button"
        class="btn sm"
        data-testid="btn-hex-toggle-replace"
        :class="{ active: showReplaceBar }"
        :disabled="!hasLoadedData"
        :title="tr('展开或收起十六进制/文本替换栏', 'Toggle Hex / ASCII / UTF-8 replace bar')"
        @click="showReplaceBar = !showReplaceBar"
      >
        {{ tr('替换', 'Replace') }}
      </button>

      <div style="flex: 1" />
      <button
        class="btn sm"
        :disabled="
          threeWayMode
            ? !threeWayPage || threeWayOffset <= 0
            : diffRowsOnly
              ? !diffOnlyPage || diffOnlyPage.pageIndex <= 0
              : currentVisualOffset === 0
        "
        @click="goPrevPage"
      >
        {{ tr('上一页', 'Prev') }}
      </button>
      <span style="font-size: 11.5px; color: var(--text-secondary)">
        {{ t('msg.hex.pageOf', { current: currentPageNum, total: totalPages }) }}
      </span>
      <button
        class="btn sm"
        :disabled="
          threeWayMode
            ? !threeWayPage || threeWayOffset + pageSize >= threeWayTotalSize
            : diffRowsOnly
              ? !diffOnlyPage || diffOnlyPage.pageIndex + 1 >= diffOnlyPage.totalPages
              : !hasLoadedData || currentVisualOffset + pageSize >= totalVisualSize
        "
        @click="goNextPage"
      >
        {{ tr('下一页', 'Next') }}
      </button>
      <div class="toolbar-sep" />
      <button
        type="button"
        class="btn sm"
        :class="{ active: threeWayMode }"
        data-testid="btn-hex-three-way"
        :title="tr('切换三路二进制对比与自动合并模式', 'Toggle 3-Way Hex Compare & Auto-Merge mode')"
        @click="toggleThreeWayMode"
      >
        <Icon name="textMerge" :size="12" /> {{ tr('三路二进制合并', '3-Way Hex Merge') }}
      </button>
      <button
        type="button"
        class="btn sm"
        :class="{ active: showBinaryPatchModal }"
        data-testid="btn-hex-binary-patch"
        :title="tr('导出或应用标准 IPS / BPS 二进制补丁文件', 'Export or apply standard IPS / BPS binary patch files')"
        @click="openBinaryPatchModal"
      >
        <Icon name="patchApply" :size="12" /> {{ tr('二进制补丁 (IPS/BPS)', 'Binary Patch') }}
      </button>
      <button
        type="button"
        class="btn sm"
        :class="{ active: showAnalysisDrawer }"
        :disabled="!hasLoadedData"
        data-testid="btn-hex-analysis-drawer"
        :title="tr('打开或收起二进制分析面板（哈希校验、信息熵、字符串、结构模板、反汇编、高级检视与代码导出）', 'Toggle Binary Analysis drawer (Checksums, Entropy, Strings, Custom Template, Disassembly, Extended Inspector & Code Export)')"
        @click="showAnalysisDrawer = !showAnalysisDrawer"
      >
        <Icon name="sliders" :size="12" /> {{ tr('二进制分析', 'Binary Analysis') }}
      </button>
      <button
        class="btn sm"
        :class="{ active: showStructDrawer }"
        :disabled="!hasLoadedData"
        data-testid="btn-hex-struct-template"
        :title="t('hex.adv.structTemplate')"
        @click="toggleStructDrawer"
      >
        {{ t('hex.adv.structTemplate') }}
      </button>
      <button
        class="btn sm"
        :disabled="!hasLoadedData || fileInfoLoading"
        :title="t('fileInfoBtnTitle')"
        @click="openFileInfoCompare"
      >
        {{ fileInfoLoading ? '…' : t('fileInfoBtn') }}
      </button>
      <button
        class="btn sm"
        :disabled="!hasLoadedData"
        :title="t('exportHtml')"
        @click="exportHexHtmlReport"
      >
        <Icon name="export" :size="13" /> HTML
      </button>
      <button
        class="btn sm"
        :disabled="!hasLoadedData"
        :title="tr('导出十六进制差异摘要 (.txt)', 'Export hex diff summary (.txt)')"
        @click="exportHexSummary"
      >
        <Icon name="export" :size="13" /> {{ t('exportReport') }}
      </button>
      <button
        class="btn sm"
        :disabled="!leftPathIn || !rightPathIn"
        @click="emit('save-session', leftPathIn, rightPathIn)"
      >
        <Icon name="save" :size="13" /> {{ t('saveSession') }}
      </button>
    </div>

    <!-- Hex / ASCII / UTF-8 Find & Replace Bar (B13) -->
    <div v-if="hasLoadedData && showReplaceBar" class="hex-replace-bar" data-testid="hex-replace-bar">
      <span class="hx-replace-label">{{ tr('替换为', 'Replace with') }}:</span>
      <select v-model="findMode" class="select sm-select" :title="tr('编码模式', 'Encoding mode')">
        <option value="hex">Hex</option>
        <option value="ascii">ASCII</option>
        <option value="utf8">UTF-8</option>
      </select>
      <select v-model="findSide" class="select sm-select" :title="tr('目标文件侧', 'Target side')">
        <option value="left">{{ t('leftSide') }}</option>
        <option value="right">{{ t('rightSide') }}</option>
      </select>
      <input
        v-model="replaceInput"
        class="input mono hx-replace-input"
        data-testid="hex-replace-input"
        :placeholder="findMode === 'hex' ? 'CA FE BA BE' : findMode === 'utf8' ? 'UTF-8...' : 'ASCII...'"
        @keydown.enter="doReplaceHex(false)"
      />
      <button
        type="button"
        class="btn xs primary"
        data-testid="btn-hex-replace-first"
        :disabled="hexReplaceBusy || !findInput.trim()"
        @click="doReplaceHex(false)"
      >
        {{ tr('替换首处', 'Replace First') }}
      </button>
      <button
        type="button"
        class="btn xs"
        data-testid="btn-hex-replace-all"
        :disabled="hexReplaceBusy || !findInput.trim()"
        @click="doReplaceHex(true)"
      >
        {{ tr('全部替换', 'Replace All') }}
      </button>
      <button
        type="button"
        class="btn xs ghost"
        style="margin-left: auto"
        :aria-label="t('close')"
        @click="showReplaceBar = false"
      >
        ×
      </button>
    </div>

    <!-- Wildcard Hex / Regex ASCII Pattern Search Match Jump Bar -->
    <div
      v-if="hasLoadedData && patternSearchResult"
      class="hex-pattern-bar"
      data-testid="hex-pattern-matches-bar"
    >
      <span class="stat-pill blue mono">
        {{ patternSearchSide === 'left' ? 'L' : 'R' }} ·
        {{ patternSearchResult.totalMatches }}{{ patternSearchResult.truncated ? '+' : '' }}
        {{ tr('处匹配', 'matches') }}
      </span>
      <template v-if="patternSearchResult.matches.length > 0">
        <button
          type="button"
          class="btn xs"
          :title="tr('上一处匹配', 'Previous match')"
          @click="stepPatternMatch(-1)"
        >
          ‹
        </button>
        <button
          type="button"
          class="btn xs"
          :title="tr('下一处匹配', 'Next match')"
          @click="stepPatternMatch(1)"
        >
          ›
        </button>
        <div class="hx-match-chips">
          <button
            v-for="(m, idx) in patternSearchResult.matches.slice(0, 60)"
            :key="`${m.offset}-${idx}`"
            type="button"
            class="hx-match-chip mono"
            :class="{ active: activePatternMatchIdx === idx }"
            data-testid="hex-pattern-match-chip"
            :title="m.previewAscii ? `${m.matchedHex}  |  ${m.previewAscii}` : m.matchedHex"
            @click="jumpToPatternMatch(idx)"
          >
            <span>0x{{ toOffsetHex(m.offset) }}</span>
            <span v-if="m.previewAscii" class="hx-match-preview">{{ m.previewAscii.slice(0, 12) }}</span>
          </button>
          <span
            v-if="patternSearchResult.matches.length > 60"
            class="stat-pill mono"
          >
            +{{ patternSearchResult.matches.length - 60 }}
          </span>
        </div>
      </template>
      <span v-else class="hx-match-empty">
        {{ tr('未找到匹配项', 'No matches found') }}
      </span>
      <button
        type="button"
        class="btn xs ghost"
        style="margin-inline-start: auto"
        :aria-label="t('close')"
        @click="patternSearchResult = null; activePatternMatchIdx = -1; lastPatternSearchKey = ''"
      >
        ×
      </button>
    </div>

    <!-- Secondary action bar: selection copy, bookmarks, byte copy & save -->
    <div v-if="hasLoadedData" class="hex-subbar">
      <span class="stat-pill">
        {{ tr('选区', 'Sel') }}: {{ selSide === 'left' ? 'L' : 'R' }} · {{ selRange.length }} B
      </span>
      <select v-model="copyFormat" class="select sm-select" :title="tr('复制格式', 'Copy format')">
        <option value="hex">Hex</option>
        <option value="c">C Array</option>
        <option value="base64">Base64</option>
      </select>
      <button class="btn xs" :title="tr('复制选区 (Ctrl+C)', 'Copy selection (Ctrl+C)')" @click="copySelection(copyFormat)">
        {{ tr('复制选区', 'Copy') }}
      </button>
      <div class="toolbar-sep" />
      <div ref="bookmarkTriggerWrapEl" class="hx-pop-anchor">
        <button
          type="button"
          class="btn xs"
          :class="{ active: showBookmarkPopover }"
          data-testid="btn-hex-bookmark"
          :title="tr('管理并持久化偏移书签 (Ctrl+B 快速切换)', 'Manage persisted offset bookmarks (Ctrl+B quick toggle)')"
          @click="toggleBookmarkPopover"
        >
          ★ {{ tr('书签', 'Bookmark') }}<template v-if="bookmarks.length"> ({{ bookmarks.length }})</template>
        </button>
        <div
          v-if="showBookmarkPopover"
          ref="bookmarkPopoverEl"
          class="hx-popover"
          data-testid="hex-bookmark-popover"
          role="dialog"
          :aria-label="tr('偏移书签管理', 'Hex Offset Bookmarks')"
        >
          <div class="hx-pop-head">
            <strong>{{ tr('偏移书签 (按文件对持久保存)', 'Offset Bookmarks (Persisted)') }}</strong>
            <button type="button" class="btn xs ghost" :aria-label="t('close')" @click="showBookmarkPopover = false">×</button>
          </div>
          <div class="hx-pop-row">
            <span class="stat-pill mono">
              {{ currentSelectedFileOffset()?.side === 'right' ? 'R' : 'L' }}:0x{{ toOffsetHex(currentSelectedFileOffset()?.offset ?? 0) }}
            </span>
            <input
              v-model="bookmarkLabelInput"
              class="input hx-pop-input"
              data-testid="input-hex-bookmark-label"
              maxlength="48"
              :placeholder="tr('书签短标签（如 Header / CRC）', 'Short label (e.g. Header / CRC)')"
              @keydown.enter.prevent="addOrUpdateLabeledBookmark"
            />
            <button
              type="button"
              class="btn xs primary"
              data-testid="btn-hex-bookmark-add"
              @click="addOrUpdateLabeledBookmark"
            >
              {{ tr('保存', 'Save') }}
            </button>
          </div>
          <div v-if="bookmarks.length === 0" class="hx-pop-empty">
            {{ tr('当前文件对暂无书签，选中字节后输入标签即可保存', 'No bookmarks yet — select any offset and add a label') }}
          </div>
          <div v-else class="hx-pop-list">
            <div v-for="bm in bookmarks" :key="bm.id" class="hx-pop-bm-item">
              <button type="button" class="hx-pop-bm-jump" @click="jumpToBookmark(bm)">
                <span class="side-pill" :class="bm.side">{{ bm.side === 'left' ? 'L' : 'R' }}</span>
                <span class="mono hx-pop-bm-off">0x{{ toOffsetHex(bm.offset) }}</span>
                <span class="hx-pop-bm-lbl">{{ bm.label }}</span>
              </button>
              <button type="button" class="btn xs ghost" :aria-label="tr('删除书签', 'Remove bookmark')" @click="removeBookmark(bm.id)">×</button>
            </div>
            <div class="hx-pop-foot">
              <button type="button" class="btn xs danger" @click="clearAllBookmarks">
                {{ tr('清空全部', 'Clear All') }}
              </button>
            </div>
          </div>
        </div>
      </div>
      <button
        class="btn xs"
        :class="{ active: !!checksums }"
        :disabled="checksumLoading"
        :title="tr('流式计算并比对左右文件 CRC32 与 SHA-256 校验和', 'Compute and compare streaming CRC32 & SHA-256 checksums for both files')"
        @click="checksums ? (checksums = null) : computeChecksums()"
      >
        # {{ checksumLoading ? tr('计算中…', 'Hashing…') : tr('校验和 (CRC32/SHA-256)', 'Checksums') }}
      </button>
      <button v-if="bookmarks.length" class="btn xs" :title="tr('上一个书签 (Shift+F2)', 'Previous bookmark (Shift+F2)')" @click="jumpBookmarkStep(-1)">‹</button>
      <button v-if="bookmarks.length" class="btn xs" :title="tr('下一个书签 (F2)', 'Next bookmark (F2)')" @click="jumpBookmarkStep(1)">›</button>
      <span v-for="bm in bookmarks" :key="bm.id" class="bm-chip" @click="jumpToBookmark(bm)">
        <span>{{ bm.side === 'left' ? 'L' : 'R' }}:{{ bm.label }}</span>
        <button class="bm-x" :aria-label="tr('删除书签', 'Remove bookmark')" @click.stop="removeBookmark(bm.id)">×</button>
      </span>
      <div style="flex: 1" />
      <span v-if="loading" class="stat-pill blue" data-testid="hex-scan-progress" role="status">
        {{ t('hex.adv.scanProgress') }}<template v-if="scanProgressPct !== null"> ({{ scanProgressPct }}%)</template>
      </span>
      <span v-if="resyncEnabled && alignedScan" class="stat-pill blue">
        {{ t('msg.hex.resyncBadge', { resyncs: alignedScan.resyncPoints, segments: alignedScan.diffSegments }) }}
      </span>
      <span
        v-if="scanTruncated"
        class="stat-pill amber"
        data-testid="hex-scan-truncated"
        role="status"
      >
        ⚠ {{ t('hex.adv.scanTruncated') }}
      </span>
      <button
        class="btn xs"
        data-testid="btn-hex-undo"
        :disabled="hexUndoStack.length === 0 || hexEditBusy"
        :title="`${t('hex.adv.undo')} (Ctrl+Z)`"
        :aria-label="t('hex.adv.undo')"
        @click="undoHexEdit"
      >
        ↶ {{ t('hex.adv.undo') }}
      </button>
      <button
        class="btn xs"
        data-testid="btn-hex-redo"
        :disabled="hexRedoStack.length === 0 || hexEditBusy"
        :title="`${t('hex.adv.redo')} (Ctrl+Y)`"
        :aria-label="t('hex.adv.redo')"
        @click="redoHexEdit"
      >
        ↷ {{ t('hex.adv.redo') }}
      </button>
      <button
        class="btn xs"
        data-testid="btn-hex-insert"
        :disabled="!hasLoadedData || hexEditBusy"
        :title="t('hex.adv.insertBytes')"
        @click="insertBytesAtCursor"
      >
        + {{ t('hex.adv.insertBytes') }}
      </button>
      <button
        class="btn xs"
        data-testid="btn-hex-delete"
        :disabled="!hasLoadedData || hexEditBusy"
        :title="t('hex.adv.deleteBytes')"
        @click="deleteSelectedBytes"
      >
        − {{ t('hex.adv.deleteBytes') }}
      </button>
      <button class="btn xs" @click="copySelectedBytesAcross('lr')">{{ tr('复制字节 →', 'Copy →') }}</button>
      <button class="btn xs" @click="copySelectedBytesAcross('rl')">{{ tr('← 复制字节', '← Copy') }}</button>
      <button class="btn xs" :title="t('hexFillTitle')" @click="fillSelectionWithByte">{{ t('hexFillBtn') }}</button>
      <button class="btn xs" :class="{ primary: pendingLeftPatches.size > 0 }" :disabled="pendingLeftPatches.size === 0" @click="savePatches('left')">
        {{ tr('保存左侧', 'Save L') }} ({{ pendingLeftPatches.size }})
      </button>
      <button class="btn xs" :class="{ primary: pendingRightPatches.size > 0 }" :disabled="pendingRightPatches.size === 0" @click="savePatches('right')">
        {{ tr('保存右侧', 'Save R') }} ({{ pendingRightPatches.size }})
      </button>
    </div>

    <!-- Streaming CRC32 & SHA-256 File Checksum Strip -->
    <div v-if="hasLoadedData && checksums" class="hex-checksum-bar">
      <span class="stat-pill" :class="checksums.identical ? 'green' : 'red'">
        {{ checksums.identical ? tr('✓ 哈希完全一致', '✓ Checksums Match') : tr('✕ 哈希不一致', '✕ Checksums Differ') }}
      </span>
      <span class="chk-item">
        <strong>L</strong>
        <button class="chk-chip mono" :title="tr('点击复制左侧 CRC32', 'Click to copy Left CRC32')" @click="copyChecksumValue('L CRC32', checksums.left.crc32)">
          CRC32: {{ checksums.left.crc32 }}
        </button>
        <button v-if="checksums.left.sha256" class="chk-chip mono" :title="checksums.left.sha256" @click="copyChecksumValue('L SHA-256', checksums.left.sha256)">
          SHA-256: {{ checksums.left.sha256.slice(0, 16) }}…
        </button>
      </span>
      <span class="chk-item">
        <strong>R</strong>
        <button class="chk-chip mono" :title="tr('点击复制右侧 CRC32', 'Click to copy Right CRC32')" @click="copyChecksumValue('R CRC32', checksums.right.crc32)">
          CRC32: {{ checksums.right.crc32 }}
        </button>
        <button v-if="checksums.right.sha256" class="chk-chip mono" :title="checksums.right.sha256" @click="copyChecksumValue('R SHA-256', checksums.right.sha256)">
          SHA-256: {{ checksums.right.sha256.slice(0, 16) }}…
        </button>
      </span>
      <button class="btn xs ghost" style="margin-left: auto" :aria-label="tr('关闭校验和条', 'Close checksum bar')" @click="checksums = null">×</button>
    </div>

    <div class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input v-model="leftPathIn" class="input mono" :placeholder="tr('左侧二进制文件路径...', 'Left binary file path...')" @keydown.enter="loadAll()" />
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <button
        type="button"
        class="btn ghost sm"
        :disabled="!leftPathIn && !rightPathIn"
        :title="tr('交换左右两侧文件', 'Swap Left and Right files')"
        :aria-label="tr('交换左右两侧文件', 'Swap Left and Right files')"
        @click="swapSides"
      >
        ⇄
      </button>
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input v-model="rightPathIn" class="input mono" :placeholder="tr('右侧二进制文件路径...', 'Right binary file path...')" @keydown.enter="loadAll()" />
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
    </div>

    <!-- 3-Way Hex Base Picker & Auto-Merge Strip -->
    <div v-if="threeWayMode" class="hex-three-way-bar" data-testid="hex-three-way-bar">
      <div class="hx-tw-row">
        <div class="path-box" style="flex: 1; min-width: 240px">
          <span class="side-pill base">{{ tr('基准 Base', 'Base') }}</span>
          <input
            v-model="basePathIn"
            class="input mono"
            data-testid="input-hex-base-path"
            :placeholder="tr('基准 (Base) 二进制文件路径...', 'Base binary file path...')"
            @keydown.enter="loadThreeWayPage(0)"
          />
          <button type="button" class="btn sm" @click="browseBase">{{ t('browse') }}</button>
        </div>
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-hex-load-three-way"
          :disabled="threeWayLoading || !basePathIn.trim() || !leftPathIn.trim() || !rightPathIn.trim()"
          @click="loadThreeWayPage(0)"
        >
          <Icon name="refresh" :size="12" />
          {{ threeWayLoading ? tr('加载中…', 'Loading…') : tr('加载三路页', 'Load 3-Way') }}
        </button>
        <label class="hx-opt" :title="tr('冲突字节默认合并策略', 'Default merge policy for conflicting bytes')">
          <span>{{ tr('冲突策略', 'Conflict Policy') }}:</span>
          <select
            v-model="threeWayConflictPolicy"
            class="select sm-select"
            data-testid="select-hex-three-way-policy"
          >
            <option value="left">{{ tr('取左侧', 'Take Left') }}</option>
            <option value="right">{{ tr('取右侧', 'Take Right') }}</option>
            <option value="base">{{ tr('保留基准', 'Keep Base') }}</option>
          </select>
        </label>
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-hex-export-three-way"
          :disabled="threeWayMerging || !basePathIn.trim() || !leftPathIn.trim() || !rightPathIn.trim()"
          @click="exportThreeWayMerged"
        >
          <Icon name="export" :size="12" />
          {{ threeWayMerging ? tr('合并导出中…', 'Exporting…') : tr('导出合并二进制', 'Export Merged Binary') }}
        </button>
      </div>
      <div v-if="threeWayPage" class="hx-tw-stats">
        <span class="stat-pill mono">{{ tr('相同', 'Equal') }}: {{ threeWayStats.equal }}</span>
        <span class="stat-pill blue mono">{{ tr('自动取左', 'AutoLeft') }}: {{ threeWayStats.autoLeft }}</span>
        <span class="stat-pill green mono">{{ tr('自动取右', 'AutoRight') }}: {{ threeWayStats.autoRight }}</span>
        <span class="stat-pill purple mono">{{ tr('双侧一致改', 'AutoBothSame') }}: {{ threeWayStats.autoBothSame }}</span>
        <span class="stat-pill red mono">{{ tr('冲突', 'Conflict') }}: {{ threeWayStats.conflict }}</span>
        <span v-if="threeWayOverrides.size > 0" class="stat-pill amber mono">
          {{ tr('手动覆写', 'Overrides') }}: {{ threeWayOverrides.size }}
        </span>
        <button
          v-if="threeWayOverrides.size > 0"
          type="button"
          class="btn xs ghost"
          @click="clearAllThreeWayOverrides"
        >
          {{ tr('清除覆写', 'Clear Overrides') }}
        </button>
        <template v-if="threeWayPage.conflictOffsets.length > 0">
          <span class="hx-tw-hint">{{ tr('点击冲突偏移快速定位或选择字节：', 'Jump to conflicts:') }}</span>
          <button
            v-for="off in threeWayPage.conflictOffsets.slice(0, 12)"
            :key="`tw-c-${off}`"
            type="button"
            class="hx-tw-conflict-chip mono"
            @click="scrollToThreeWayOffset(off)"
          >
            0x{{ toOffsetHex(off) }}
          </button>
          <span v-if="threeWayPage.conflictOffsets.length > 12" class="stat-pill red mono">
            +{{ threeWayPage.conflictOffsets.length - 12 }}
          </span>
        </template>
      </div>
    </div>

    <!-- 3-Way Hex Compare & Auto-Merge Grid -->
    <div v-if="threeWayMode" class="hex-main-body">
      <div ref="scrollEl" class="hex-scroll" data-testid="hex-three-way-grid">
        <div v-if="threeWayLoading" class="hex-fold-empty">
          {{ tr('正在加载三路二进制对比页…', 'Loading 3-way binary compare page…') }}
        </div>
        <div v-else-if="!threeWayPage" class="hex-fold-empty">
          {{ tr('请选择基准 (Base) 文件并点击「加载三路页」开始三路字节比对与合并', 'Choose a Base file and click Load 3-Way to inspect and merge bytes') }}
        </div>
        <template v-else>
          <div class="hx-tw-grid-row header">
            <div class="hx-off">{{ tr('偏移', 'Offset') }}</div>
            <div class="hx-tw-col-hdr">{{ tr('基准 (Base)', 'Base') }}</div>
            <div class="hx-tw-col-hdr">{{ tr('左侧 (Left)', 'Left') }}</div>
            <div class="hx-tw-col-hdr">{{ tr('右侧 (Right)', 'Right') }}</div>
            <div class="hx-tw-col-hdr">{{ tr('合并预览 (点击可覆写)', 'Merged (Click to Pick)') }}</div>
          </div>
          <div
            v-for="row in threeWayRows"
            :key="`tw-${row.offset}`"
            :data-tw-row="row.offset"
            class="hx-tw-grid-row"
          >
            <div class="hx-off">{{ toOffsetHex(row.offset) }}</div>
            <div class="hx-bytes">
              <span
                v-for="(c, idx) in row.cells"
                :key="`tw-b-${c.offset}`"
                class="hx-b"
                :class="[`tw-${c.status}`, { gap: byteGroupSize > 1 && idx > 0 && idx % byteGroupSize === 0 }]"
                :title="`Base @ 0x${toOffsetHex(c.offset)} [${c.status}]`"
                @click="openThreeWayBytePicker(c, $event)"
              >{{ toHex(c.baseByte) }}</span>
            </div>
            <div class="hx-bytes">
              <span
                v-for="(c, idx) in row.cells"
                :key="`tw-l-${c.offset}`"
                class="hx-b"
                :class="[`tw-${c.status}`, { gap: byteGroupSize > 1 && idx > 0 && idx % byteGroupSize === 0 }]"
                :title="`Left @ 0x${toOffsetHex(c.offset)} [${c.status}]`"
                @click="openThreeWayBytePicker(c, $event)"
              >{{ toHex(c.leftByte) }}</span>
            </div>
            <div class="hx-bytes">
              <span
                v-for="(c, idx) in row.cells"
                :key="`tw-r-${c.offset}`"
                class="hx-b"
                :class="[`tw-${c.status}`, { gap: byteGroupSize > 1 && idx > 0 && idx % byteGroupSize === 0 }]"
                :title="`Right @ 0x${toOffsetHex(c.offset)} [${c.status}]`"
                @click="openThreeWayBytePicker(c, $event)"
              >{{ toHex(c.rightByte) }}</span>
            </div>
            <div class="hx-bytes">
              <span
                v-for="(c, idx) in row.cells"
                :key="`tw-m-${c.offset}`"
                class="hx-b"
                :class="[
                  `tw-${c.status}`,
                  {
                    'tw-overridden': c.overridden,
                    gap: byteGroupSize > 1 && idx > 0 && idx % byteGroupSize === 0,
                  },
                ]"
                :data-testid="c.status === 'conflict' ? 'hex-tw-conflict-cell' : undefined"
                :title="tr('点击选择该偏移的合并字节来源 (左 / 右 / 基准 / 自定义)', 'Click to pick Left / Right / Base / custom byte override')"
                @click="openThreeWayBytePicker(c, $event)"
              >{{ toHex(c.mergedByte) }}</span>
            </div>
          </div>
        </template>
      </div>
    </div>

    <!-- Dual Hex + ASCII Grid + Optional Binary Structure Drawer -->
    <div v-else-if="hasLoadedData" class="hex-main-body">
      <div ref="scrollEl" class="hex-scroll" :class="{ 'no-select': isDragging }">
      <div class="hex-row header" :style="gridStyle">
        <div class="hx-off">{{ showDualOffsets ? tr('左偏移', 'L Offset') : tr('偏移', 'Offset') }}</div>
        <div class="hx-bytes">
          <span v-for="(h, i) in headerCols" :key="i" class="hx-b hdr" :class="{ gap: byteGroupSize > 1 && i > 0 && i % byteGroupSize === 0 }">{{ h }}</span>
        </div>
        <div class="hx-ascii">{{ textEncodingLabel }} ({{ tr('左', 'L') }})</div>
        <div class="hx-div" />
        <div v-if="showDualOffsets" class="hx-off">{{ tr('右偏移', 'R Offset') }}</div>
        <div class="hx-bytes">
          <span v-for="(h, i) in headerCols" :key="i" class="hx-b hdr" :class="{ gap: byteGroupSize > 1 && i > 0 && i % byteGroupSize === 0 }">{{ h }}</span>
        </div>
        <div class="hx-ascii">{{ textEncodingLabel }} ({{ tr('右', 'R') }})</div>
      </div>

      <!-- Diff Rows Only Fold View (B13) -->
      <template v-if="diffRowsOnly">
        <div v-if="diffOnlyLoading" class="hex-fold-empty">
          {{ tr('正在提取差异行...', 'Loading diff-only rows...') }}
        </div>
        <div v-else-if="diffOnlyPage && diffOnlyPage.rows.length === 0" class="hex-fold-empty">
          {{ tr('两侧文件字节完全一致，无差异行', 'Files are byte-identical — no differing rows') }}
        </div>
        <template v-else-if="diffOnlyPage">
          <template v-for="drow in diffOnlyPage.rows" :key="`do-${drow.offset}`">
            <button
              v-if="drow.skippedEqualRows > 0"
              type="button"
              class="hex-fold-divider"
              data-testid="hex-fold-divider"
              :title="tr('点击跳转到该偏移处并退出折叠视图', 'Click to jump to this offset in full view')"
              @click="jumpOutOfDiffOnlyToOffset(drow.gapStartOffset)"
            >
              ⋯ {{ drow.skippedEqualRows }} {{ tr('行相同数据已折叠', 'identical rows skipped') }} (0x{{ toOffsetHex(drow.gapStartOffset) }}) ⋯
            </button>
            <div class="hex-row" :class="{ 'hex-row-diff-only': drow.hasDiff }" :style="gridStyle">
              <div class="hx-off">{{ toOffsetHex(drow.offset) }}</div>
              <div class="hx-bytes">
                <span
                  v-for="idx in bytesPerRow"
                  :key="`dl-${idx}`"
                  class="hx-b"
                  :class="{
                    diff: (drow.leftBytes[idx - 1] ?? null) !== (drow.rightBytes[idx - 1] ?? null),
                    gap: byteGroupSize > 1 && (idx - 1) > 0 && (idx - 1) % byteGroupSize === 0,
                  }"
                  @dblclick="editByte('left', idx - 1 < drow.leftBytes.length ? drow.offset + idx - 1 : null)"
                >{{ toHex(idx - 1 < drow.leftBytes.length ? drow.leftBytes[idx - 1] : null) }}</span>
              </div>
              <div class="hx-ascii" :class="{ 'hx-text-multibyte': !isSingleByteTextEncoding }">
                <template v-if="isSingleByteTextEncoding">
                  <span
                    v-for="(ch, idx) in decodeDiffOnlySideChars(drow.leftBytes, bytesPerRow)"
                    :key="`dla-${idx}`"
                    :class="{ diff: (drow.leftBytes[idx] ?? null) !== (drow.rightBytes[idx] ?? null) }"
                  >{{ ch }}</span>
                </template>
                <span
                  v-else
                  class="hx-decoded-span"
                  :class="{ diff: drow.hasDiff }"
                  :title="decodeDiffOnlySideText(drow.leftBytes)"
                >{{ decodeDiffOnlySideText(drow.leftBytes) }}</span>
              </div>
              <div class="hx-div" />
              <div class="hx-bytes">
                <span
                  v-for="idx in bytesPerRow"
                  :key="`dr-${idx}`"
                  class="hx-b"
                  :class="{
                    diff: (drow.leftBytes[idx - 1] ?? null) !== (drow.rightBytes[idx - 1] ?? null),
                    gap: byteGroupSize > 1 && (idx - 1) > 0 && (idx - 1) % byteGroupSize === 0,
                  }"
                  @dblclick="editByte('right', idx - 1 < drow.rightBytes.length ? drow.offset + idx - 1 : null)"
                >{{ toHex(idx - 1 < drow.rightBytes.length ? drow.rightBytes[idx - 1] : null) }}</span>
              </div>
              <div class="hx-ascii" :class="{ 'hx-text-multibyte': !isSingleByteTextEncoding }">
                <template v-if="isSingleByteTextEncoding">
                  <span
                    v-for="(ch, idx) in decodeDiffOnlySideChars(drow.rightBytes, bytesPerRow)"
                    :key="`dra-${idx}`"
                    :class="{ diff: (drow.leftBytes[idx] ?? null) !== (drow.rightBytes[idx] ?? null) }"
                  >{{ ch }}</span>
                </template>
                <span
                  v-else
                  class="hx-decoded-span"
                  :class="{ diff: drow.hasDiff }"
                  :title="decodeDiffOnlySideText(drow.rightBytes)"
                >{{ decodeDiffOnlySideText(drow.rightBytes) }}</span>
              </div>
            </div>
          </template>
          <button
            v-if="diffOnlyPage.trailingSkippedEqualRows > 0"
            type="button"
            class="hex-fold-divider"
            data-testid="hex-fold-divider-trailing"
            @click="jumpOutOfDiffOnlyToOffset(diffOnlyPage.trailingGapStartOffset)"
          >
            ⋯ {{ diffOnlyPage.trailingSkippedEqualRows }} {{ tr('行相同数据已折叠', 'identical rows skipped') }} (0x{{ toOffsetHex(diffOnlyPage.trailingGapStartOffset) }}) ⋯
          </button>
        </template>
      </template>

      <template v-else>
      <div v-for="row in rows" :key="row.visStart" :data-row-vis="row.visStart" class="hex-row" :style="gridStyle">
        <div
          class="hx-off clickable"
          :class="{ bookmarked: row.hasBookmark }"
          :title="tr('点击切换该行书签', 'Click to toggle bookmark on this row')"
          @click="toggleBookmarkAtRow(row)"
        >{{ row.hasBookmark ? '★' : '' }}{{ toOffsetHex(row.leftOff) }}</div>

        <!-- Left Hex Bytes -->
        <div class="hx-bytes">
          <span
            v-for="(c, idx) in row.cells"
            :key="idx"
            class="hx-b"
            :class="{
              diff: c.diff && c.kind !== 'insert',
              ins: resyncEnabled && c.kind === 'insert',
              del: resyncEnabled && c.kind === 'delete',
              gapCell: resyncEnabled && c.leftOff == null && c.vis < totalVisualSize,
              sel: isInSelection(c.vis),
              selActive: selFocus === c.vis && selSide === 'left',
              gap: byteGroupSize > 1 && idx > 0 && idx % byteGroupSize === 0,
              dirty: c.leftOff != null && pendingLeftPatches.has(c.leftOff),
              bm: isBookmarked('left', c.leftOff),
            }"
            :title="tr('单击/拖动/Shift 选择，直接键入十六进制或双击编辑', 'Click/drag/Shift to select; type hex or double-click to edit')"
            @mousedown="onCellMouseDown($event, 'left', c.vis)"
            @mouseenter="onCellMouseEnter(c.vis)"
            @dblclick="editByte('left', c.leftOff)"
          >{{ toHex(c.lb, resyncEnabled && c.leftOff == null && c.vis < totalVisualSize) }}</span>
        </div>

        <!-- Left Decoded Text Preview -->
        <div class="hx-ascii" :class="{ 'hx-text-multibyte': !isSingleByteTextEncoding }">
          <template v-if="isSingleByteTextEncoding">
            <span
              v-for="(c, idx) in row.cells"
              :key="idx"
              :class="{
                diff: c.diff && c.kind !== 'insert',
                del: resyncEnabled && c.kind === 'delete',
                sel: isInSelection(c.vis),
              }"
              @mousedown="onCellMouseDown($event, 'left', c.vis)"
              @mouseenter="onCellMouseEnter(c.vis)"
            >{{ row.leftChars[idx] ?? ' ' }}</span>
          </template>
          <span
            v-else
            class="hx-decoded-span"
            :class="{ diff: row.hasDiff }"
            :title="row.leftDecodedText"
            @mousedown="onCellMouseDown($event, 'left', row.visStart)"
          >{{ row.leftDecodedText }}</span>
        </div>

        <div class="hx-div" />

        <div v-if="showDualOffsets" class="hx-off">{{ toOffsetHex(row.rightOff) }}</div>

        <!-- Right Hex Bytes -->
        <div class="hx-bytes">
          <span
            v-for="(c, idx) in row.cells"
            :key="idx"
            class="hx-b"
            :class="{
              diff: c.diff && c.kind !== 'delete',
              ins: resyncEnabled && c.kind === 'insert',
              del: resyncEnabled && c.kind === 'delete',
              gapCell: resyncEnabled && c.rightOff == null && c.vis < totalVisualSize,
              sel: isInSelection(c.vis),
              selActive: selFocus === c.vis && selSide === 'right',
              gap: byteGroupSize > 1 && idx > 0 && idx % byteGroupSize === 0,
              dirty: c.rightOff != null && pendingRightPatches.has(c.rightOff),
              bm: isBookmarked('right', c.rightOff),
            }"
            :title="tr('单击/拖动/Shift 选择，直接键入十六进制或双击编辑', 'Click/drag/Shift to select; type hex or double-click to edit')"
            @mousedown="onCellMouseDown($event, 'right', c.vis)"
            @mouseenter="onCellMouseEnter(c.vis)"
            @dblclick="editByte('right', c.rightOff)"
          >{{ toHex(c.rb, resyncEnabled && c.rightOff == null && c.vis < totalVisualSize) }}</span>
        </div>

        <!-- Right Decoded Text Preview -->
        <div class="hx-ascii" :class="{ 'hx-text-multibyte': !isSingleByteTextEncoding }">
          <template v-if="isSingleByteTextEncoding">
            <span
              v-for="(c, idx) in row.cells"
              :key="idx"
              :class="{
                diff: c.diff && c.kind !== 'delete',
                ins: resyncEnabled && c.kind === 'insert',
                sel: isInSelection(c.vis),
              }"
              @mousedown="onCellMouseDown($event, 'right', c.vis)"
              @mouseenter="onCellMouseEnter(c.vis)"
            >{{ row.rightChars[idx] ?? ' ' }}</span>
          </template>
          <span
            v-else
            class="hx-decoded-span"
            :class="{ diff: row.hasDiff }"
            :title="row.rightDecodedText"
            @mousedown="onCellMouseDown($event, 'right', row.visStart)"
          >{{ row.rightDecodedText }}</span>
        </div>
      </div>
      </template>
      </div>

      <aside
        v-if="showStructDrawer"
        class="hex-struct-drawer"
        data-testid="hex-struct-drawer"
        role="region"
        :aria-label="t('hex.adv.structTemplate')"
      >
        <div class="hex-struct-head">
          <strong>{{ t('hex.adv.structTemplate') }}</strong>
          <span v-if="structReport?.formatName" class="stat-pill blue mono">{{ structReport.formatName }}</span>
          <div style="flex: 1" />
          <div class="hex-struct-side-switch">
            <button
              type="button"
              class="btn xs"
              :class="{ active: structSide === 'left' }"
              @click="setStructSide('left')"
            >
              {{ t('leftSide') }}
            </button>
            <button
              type="button"
              class="btn xs"
              :class="{ active: structSide === 'right' }"
              @click="setStructSide('right')"
            >
              {{ t('rightSide') }}
            </button>
          </div>
          <button
            type="button"
            class="btn xs ghost"
            :aria-label="t('close')"
            @click="showStructDrawer = false"
          >
            <Icon name="close" :size="12" />
          </button>
        </div>
        <div class="hex-struct-body">
          <div v-if="structLoading" class="hex-struct-empty">
            {{ t('hex.adv.scanProgress') }}
          </div>
          <div v-else-if="flatStructNodes.length === 0" class="hex-struct-empty">
            {{ t('hex.adv.structEmpty') }}
          </div>
          <div v-else class="hex-struct-tree" role="tree">
            <div
              v-for="item in flatStructNodes"
              :key="item.key"
              class="hex-struct-row"
              role="treeitem"
              :aria-expanded="item.hasChildren ? item.isExpanded : undefined"
              :style="{ paddingInlineStart: `${8 + item.depth * 14}px` }"
              @click="jumpToStructNode(item.node)"
            >
              <button
                v-if="item.hasChildren"
                type="button"
                class="hex-struct-toggle"
                :aria-label="item.node.name"
                @click.stop="toggleStructNode(item.key)"
              >
                {{ item.isExpanded ? '▾' : '▸' }}
              </button>
              <span v-else class="hex-struct-leaf-spacer" aria-hidden="true" />
              <span class="hex-struct-name" :title="item.node.name">{{ item.node.name }}</span>
              <span class="hex-struct-type mono">{{ item.node.fieldType }}</span>
              <span class="hex-struct-off mono">0x{{ toOffsetHex(item.node.offset) }}</span>
              <span class="hex-struct-val mono" :title="item.node.valueDisplay">{{ item.node.valueDisplay }}</span>
            </div>
          </div>
        </div>
      </aside>
    </div>

    <div v-else class="empty-state">
      <Icon name="hexCompare" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('hexCompare') }}</div>
      <div>{{ tr('选择任意二进制文件进行分页字节对比：支持拖选/Shift选区复制、书签、8/16/32列宽、插入/删除重同步及原地编辑', 'Compare binary files page by page: range select & copy (Hex/C/Base64), bookmarks, 8/16/32 bytes/row, ins/del resync, and inline byte editing') }}</div>
    </div>

    <!-- Collapsible Binary Analysis Drawer (Checksums / Entropy / Strings / Template / Disasm / Inspector & Export) -->
    <HexAnalysisDrawer
      v-if="hasLoadedData && showAnalysisDrawer"
      :left-path="loadedLeftPath"
      :right-path="loadedRightPath"
      :selection-offset="analysisSelectionOffsets.activeOffset"
      :selection-length="selRange.length"
      :selection-side="selSide"
      :selection-left-offset="analysisSelectionOffsets.leftOffset"
      :selection-right-offset="analysisSelectionOffsets.rightOffset"
      :active-bytes="activeInspectBytes"
      :selection-bytes="activeSelectionBytes"
      :little-endian="littleEndian"
      @close="showAnalysisDrawer = false"
      @jump-offset="jumpFromAnalysisDrawer"
      @patch-byte="(side, off, val) => applyPatch(side, off, val)"
      @update:little-endian="(val) => (littleEndian = val)"
      @notify="(msg, lv) => emit('notify', msg, lv)"
    />

    <!-- Bottom Multi-Type Data Inspector -->
    <div v-if="hasLoadedData" class="hex-inspector">
      <span class="stat-pill blue">
        {{ t('dataInspector') }} @ L:{{ inspector.leftOffsetHex }}<template v-if="resyncEnabled || hasManualShift"> / R:{{ inspector.rightOffsetHex }}</template>
      </span>
      <button class="btn xs" :title="tr('切换大小端字节序', 'Toggle endianness')" @click="littleEndian = !littleEndian">
        {{ littleEndian ? 'LE' : 'BE' }}
      </button>
      <span v-if="inspector.left" class="insp-group">
        <strong>L:</strong>
        U8={{ inspector.left.u8 }} · I8={{ inspector.left.i8 }} · Bin={{ inspector.left.bin }}
        <template v-if="inspector.left.u16 != null"> · U16={{ inspector.left.u16 }} · I16={{ inspector.left.i16 }}</template>
        <template v-if="inspector.left.u32 != null"> · U32={{ inspector.left.u32 }} · I32={{ inspector.left.i32 }}</template>
        <template v-if="inspector.left.u64 != null"> · U64={{ inspector.left.u64 }} · I64={{ inspector.left.i64 }}</template>
        <template v-if="inspector.left.f32 != null"> · F32={{ inspector.left.f32 }}</template>
        <template v-if="inspector.left.f64 != null"> · F64={{ inspector.left.f64 }}</template>
        · UTF8={{ inspector.left.utf8 }}<template v-if="inspector.left.utf16"> · UTF16={{ inspector.left.utf16 }}</template>
        <template v-if="inspector.left.unixTime"> · Time={{ inspector.left.unixTime }}</template>
      </span>
      <span v-if="inspector.right" class="insp-group">
        <strong>R:</strong>
        U8={{ inspector.right.u8 }} · I8={{ inspector.right.i8 }} · Bin={{ inspector.right.bin }}
        <template v-if="inspector.right.u16 != null"> · U16={{ inspector.right.u16 }} · I16={{ inspector.right.i16 }}</template>
        <template v-if="inspector.right.u32 != null"> · U32={{ inspector.right.u32 }} · I32={{ inspector.right.i32 }}</template>
        <template v-if="inspector.right.u64 != null"> · U64={{ inspector.right.u64 }} · I64={{ inspector.right.i64 }}</template>
        <template v-if="inspector.right.f32 != null"> · F32={{ inspector.right.f32 }}</template>
        <template v-if="inspector.right.f64 != null"> · F64={{ inspector.right.f64 }}</template>
        · UTF8={{ inspector.right.utf8 }}<template v-if="inspector.right.utf16"> · UTF16={{ inspector.right.utf16 }}</template>
        <template v-if="inspector.right.unixTime"> · Time={{ inspector.right.unixTime }}</template>
      </span>
    </div>

    <!-- Anchored 3-Way Byte Override Popover (viewport-clamped) -->
    <div
      v-if="threeWayBytePopover"
      ref="threeWayBytePopoverEl"
      class="hx-tw-popover"
      data-testid="hex-tw-override-popover"
      role="dialog"
      :style="{ left: `${threeWayBytePopover.x}px`, top: `${threeWayBytePopover.y + 8}px` }"
      :aria-label="tr('选择合并字节来源', 'Pick merged byte source')"
    >
      <div class="hx-pop-head">
        <strong class="mono">0x{{ toOffsetHex(threeWayBytePopover.offset) }}</strong>
        <span class="stat-pill" :class="threeWayBytePopover.status === 'conflict' ? 'red' : 'blue'">
          {{ threeWayBytePopover.status }}
        </span>
        <button type="button" class="btn xs ghost" :aria-label="t('close')" @click="threeWayBytePopover = null">×</button>
      </div>
      <div class="hx-tw-pick-btns">
        <button
          type="button"
          class="btn xs"
          data-testid="btn-hex-tw-pick-left"
          :disabled="threeWayBytePopover.leftVal == null"
          @click="setThreeWayOverride(threeWayBytePopover.offset, threeWayBytePopover.leftVal)"
        >
          {{ tr('取左侧', 'Left') }} ({{ toHex(threeWayBytePopover.leftVal) }})
        </button>
        <button
          type="button"
          class="btn xs"
          data-testid="btn-hex-tw-pick-right"
          :disabled="threeWayBytePopover.rightVal == null"
          @click="setThreeWayOverride(threeWayBytePopover.offset, threeWayBytePopover.rightVal)"
        >
          {{ tr('取右侧', 'Right') }} ({{ toHex(threeWayBytePopover.rightVal) }})
        </button>
        <button
          type="button"
          class="btn xs"
          data-testid="btn-hex-tw-pick-base"
          :disabled="threeWayBytePopover.baseVal == null"
          @click="setThreeWayOverride(threeWayBytePopover.offset, threeWayBytePopover.baseVal)"
        >
          {{ tr('取基准', 'Base') }} ({{ toHex(threeWayBytePopover.baseVal) }})
        </button>
      </div>
      <div class="hx-pop-row">
        <input
          v-model="threeWayCustomHexInput"
          class="input mono"
          style="width: 72px; height: 22px"
          maxlength="4"
          placeholder="00"
          @keydown.enter.prevent="applyThreeWayCustomHexOverride"
        />
        <button type="button" class="btn xs primary" @click="applyThreeWayCustomHexOverride">
          {{ tr('自定义覆写', 'Custom') }}
        </button>
        <button
          v-if="threeWayOverrides.has(threeWayBytePopover.offset)"
          type="button"
          class="btn xs ghost"
          @click="clearThreeWayOverride(threeWayBytePopover.offset)"
        >
          {{ tr('还原', 'Reset') }}
        </button>
      </div>
    </div>

    <!-- IPS / BPS Binary Patch Export & Apply Modal -->
    <div
      v-if="showBinaryPatchModal"
      class="hx-info-overlay"
      role="dialog"
      aria-modal="true"
      data-testid="hex-binary-patch-modal"
      @click.self="showBinaryPatchModal = false"
    >
      <div class="hx-info-card hx-patch-card">
        <div class="hx-info-head">
          <Icon name="patchApply" :size="15" />
          <strong>{{ tr('二进制补丁工具 (IPS / BPS)', 'Binary Patch Workbench (IPS / BPS)') }}</strong>
          <div style="flex: 1" />
          <button
            type="button"
            class="btn xs ghost"
            :aria-label="t('close')"
            @click="showBinaryPatchModal = false"
          >
            ×
          </button>
        </div>
        <div class="hx-info-body hx-patch-body">
          <!-- Section 1: Export Left -> Right as IPS/BPS -->
          <section class="hx-patch-section">
            <div class="hx-patch-sec-title">
              <strong>1. {{ tr('导出当前差异补丁 (左 → 右)', 'Export Diff Patch (Left → Right)') }}</strong>
              <span class="stat-pill mono">Left → Right</span>
            </div>
            <div class="hx-patch-desc">
              {{ tr('将左侧文件到右侧文件的字节差异编码为标准 .bps（支持大文件与三重 CRC32 校验）或 .ips 补丁文件。', 'Encode Left → Right byte differences as a standard .bps (arbitrary size + 3x CRC32 verification) or .ips patch.') }}
            </div>
            <div class="hx-patch-row">
              <select
                v-model="patchExportFormat"
                class="select sm-select"
                data-testid="select-hex-patch-format"
              >
                <option value="bps">BPS (.bps · CRC32)</option>
                <option value="ips">IPS (.ips · ≤16 MiB)</option>
              </select>
              <button
                type="button"
                class="btn sm primary"
                data-testid="btn-hex-export-patch"
                :disabled="patchExportBusy || !leftPathIn.trim() || !rightPathIn.trim()"
                @click="handleExportBinaryPatch"
              >
                <Icon name="export" :size="12" />
                {{ patchExportBusy ? tr('生成中…', 'Exporting…') : tr('导出补丁文件', 'Export Patch') }}
              </button>
            </div>
            <div v-if="lastExportPatchReport" class="hx-patch-report mono">
              <div>
                <span class="stat-pill green">{{ lastExportPatchReport.format.toUpperCase() }}</span>
                {{ lastExportPatchReport.patchPath }}
              </div>
              <div class="hx-patch-meta">
                {{ tr('补丁体积', 'Patch Size') }}: {{ formatBytes(lastExportPatchReport.patchSize) }}
                · {{ tr('块数', 'Hunks') }}: {{ lastExportPatchReport.hunkCount }}
                · Src CRC32: {{ lastExportPatchReport.sourceCrc32 }}
                · Dst CRC32: {{ lastExportPatchReport.targetCrc32 }}
                · Patch CRC32: {{ lastExportPatchReport.patchCrc32 }}
              </div>
            </div>
          </section>

          <!-- Section 2: Apply IPS/BPS Patch onto Left -->
          <section class="hx-patch-section">
            <div class="hx-patch-sec-title">
              <strong>2. {{ tr('将已有补丁应用到左侧文件', 'Apply Existing Patch onto Left File') }}</strong>
              <span class="stat-pill blue mono">Left + Patch → Output</span>
            </div>
            <div class="hx-patch-desc">
              {{ tr('自动识别 .bps 或 .ips 格式，将补丁应用至左侧源文件并输出新二进制文件，BPS 格式自动校验源码与目标 CRC32。', 'Auto-detects .bps or .ips format, applies onto Left source file to produce a new binary, with automatic CRC32 verification for BPS.') }}
            </div>
            <div class="hx-patch-row">
              <input
                v-model="applyPatchPathIn"
                class="input mono"
                style="flex: 1"
                data-testid="input-hex-apply-patch-path"
                :placeholder="tr('选择 .bps 或 .ips 补丁文件路径...', 'Select .bps or .ips patch file path...')"
              />
              <button type="button" class="btn sm" @click="browsePatchFile">{{ t('browse') }}</button>
              <button
                type="button"
                class="btn sm primary"
                data-testid="btn-hex-apply-patch"
                :disabled="patchApplyBusy || !leftPathIn.trim() || !applyPatchPathIn.trim()"
                @click="handleApplyBinaryPatch"
              >
                <Icon name="check" :size="12" />
                {{ patchApplyBusy ? tr('应用中…', 'Applying…') : tr('应用补丁并保存', 'Apply Patch') }}
              </button>
            </div>
            <div v-if="lastApplyPatchReport" class="hx-patch-report mono">
              <div style="display: flex; align-items: center; gap: 6px; flex-wrap: wrap">
                <span class="stat-pill" :class="lastApplyPatchReport.crcVerified ? 'green' : 'blue'">
                  {{ lastApplyPatchReport.crcVerified ? tr('✓ CRC32 校验通过', '✓ CRC32 Verified') : lastApplyPatchReport.format.toUpperCase() }}
                </span>
                <span>{{ lastApplyPatchReport.outputPath }}</span>
                <button
                  type="button"
                  class="btn xs"
                  style="margin-inline-start: auto"
                  @click="loadPatchedOutputToRight"
                >
                  {{ tr('加载到右侧对比', 'Load to Right Side') }}
                </button>
              </div>
              <div class="hx-patch-meta">
                {{ tr('输出体积', 'Output Size') }}: {{ formatBytes(lastApplyPatchReport.outputSize) }}
                · {{ tr('应用块数', 'Hunks') }}: {{ lastApplyPatchReport.appliedHunks }}
                · Output CRC32: {{ lastApplyPatchReport.outputCrc32 }}
                · SHA-256: {{ lastApplyPatchReport.outputSha256.slice(0, 16) }}…
              </div>
            </div>
          </section>
        </div>
      </div>
    </div>

    <!-- Version / Audio Metadata Inspector Modal -->
    <div v-if="fileInfoModal" class="hx-info-overlay" role="dialog" aria-modal="true" @click.self="fileInfoModal = null">
      <div class="hx-info-card">
        <div class="hx-info-head">
          <strong>{{ t('fileInfoModalTitle') }}</strong>
          <span class="stat-pill" :class="fileInfoModal.differingRows > 0 ? 'amber' : 'green'">
            {{ fileInfoModal.left.format }} ⇄ {{ fileInfoModal.right.format }} · {{ fileInfoModal.differingRows }} {{ t('fileInfoDiffCount') }}
          </span>
          <div style="flex: 1" />
          <button class="btn xs ghost" :aria-label="t('close')" @click="fileInfoModal = null">×</button>
        </div>
        <div class="hx-info-body">
          <table class="hx-info-table">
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
    <SessionContextMenu
      :menu="sessionCtxMenu"
      :left-path="leftPathIn"
      :right-path="rightPathIn"
      :can-swap="true"
      :can-open-text="true"
      @close="sessionCtxMenu = null"
      @swap="swapSides"
      @open-tab="(kind, l, r) => emit('open-tab', kind, l, r)"
      @notify="(m, lv) => emit('notify', m, lv)"
    />
  </div>
</template>

<style scoped>
.hx-opt {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
}
.sm-select {
  height: 24px;
  font-size: 11.5px;
  padding: 0 4px;
}
.hex-subbar {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 4px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.bm-chip {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 1px 4px 1px 7px;
  border-radius: 10px;
  border: 1px solid var(--accent);
  background: var(--accent-soft);
  color: var(--accent);
  font-family: var(--font-mono);
  font-size: 11px;
  cursor: pointer;
}
.bm-x {
  border: none;
  background: transparent;
  color: inherit;
  cursor: pointer;
  padding: 0 2px;
  font-size: 12px;
  line-height: 1;
}
.hex-main-body {
  flex: 1;
  min-height: 0;
  display: flex;
  overflow: hidden;
}
.hex-scroll {
  flex: 1;
  min-width: 0;
  overflow: auto;
  font-family: var(--font-mono);
  font-size: 12.2px;
  background: var(--bg-panel);
}
.hex-struct-drawer {
  width: 340px;
  min-width: 260px;
  max-width: 44%;
  display: flex;
  flex-direction: column;
  border-inline-start: 1px solid var(--border);
  background: var(--bg-surface);
  flex-shrink: 0;
}
.hex-struct-head {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  color: var(--text-primary);
}
.hex-struct-side-switch {
  display: inline-flex;
  gap: 3px;
}
.hex-struct-body {
  flex: 1;
  min-height: 0;
  overflow: auto;
  background: var(--bg-panel);
}
.hex-struct-empty {
  padding: 18px 12px;
  text-align: center;
  font-size: 12px;
  color: var(--text-secondary);
}
.hex-struct-tree {
  display: flex;
  flex-direction: column;
}
.hex-struct-row {
  display: flex;
  align-items: center;
  gap: 6px;
  padding-top: 4px;
  padding-bottom: 4px;
  padding-inline-end: 8px;
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.5px;
  color: var(--text-primary);
  cursor: pointer;
}
.hex-struct-row:hover {
  background: var(--bg-hover);
}
.hex-struct-toggle {
  width: 16px;
  height: 16px;
  padding: 0;
  border: none;
  border-radius: 3px;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  font-size: 11px;
  flex-shrink: 0;
}
.hex-struct-toggle:hover {
  background: var(--bg-elevated);
  color: var(--accent);
}
.hex-struct-leaf-spacer {
  width: 16px;
  flex-shrink: 0;
}
.hex-struct-name {
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 120px;
}
.hex-struct-type {
  font-size: 11px;
  padding: 0 4px;
  border-radius: 4px;
  background: var(--bg-elevated);
  color: var(--text-secondary);
  flex-shrink: 0;
}
.hex-struct-off {
  font-size: 11px;
  color: var(--accent);
  flex-shrink: 0;
}
.hex-struct-val {
  font-size: 11px;
  color: var(--text-secondary);
  margin-inline-start: auto;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 110px;
}
.hex-scroll.no-select {
  user-select: none;
}
.hx-info-overlay {
  position: fixed;
  inset: 0;
  z-index: 120;
  background: rgba(0, 0, 0, 0.55);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
}
.hx-info-card {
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
.hx-info-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
}
.hx-info-body {
  overflow: auto;
  padding: 8px 14px 14px;
}
.hx-info-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
}
.hx-info-table th,
.hx-info-table td {
  text-align: left;
  padding: 5px 8px;
  border-bottom: 1px solid var(--border-subtle);
  word-break: break-all;
}
.hx-info-table tr.diff {
  background: var(--diff-red-bg);
}
.hex-row {
  display: grid;
  align-items: center;
  padding: 2px 10px;
  border-bottom: 1px solid var(--border-subtle);
  white-space: pre;
}
.hex-row.header {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  font-weight: 600;
  padding: 5px 10px;
  border-bottom: 1px solid var(--border);
}
.hx-off {
  color: var(--text-muted);
}
.hx-off.clickable {
  cursor: pointer;
}
.hx-off.bookmarked {
  color: var(--accent);
  font-weight: 700;
}
.hx-bytes {
  display: flex;
  gap: 4px;
}
.hx-b {
  display: inline-block;
  width: 20px;
  text-align: center;
  border-radius: 3px;
  cursor: pointer;
  position: relative;
}
.hx-b.hdr {
  cursor: default;
}
.hx-b.gap {
  margin-left: 8px;
}
.hx-b.diff,
.hx-ascii .diff {
  background: var(--diff-red-bg);
  color: var(--diff-red);
  font-weight: 700;
}
.hx-b.ins,
.hx-ascii .ins {
  background: var(--diff-green-bg);
  color: var(--diff-green);
  font-weight: 700;
}
.hx-b.del,
.hx-ascii .del {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
  font-weight: 700;
}
.hx-b.gapCell {
  background: transparent;
  color: var(--text-muted);
  font-weight: 400;
  opacity: 0.55;
}
.hx-b.sel,
.hx-ascii .sel {
  background: var(--accent-soft);
  box-shadow: inset 0 0 0 1px var(--accent);
}
.hx-b.selActive {
  outline: 2px solid var(--accent);
  z-index: 1;
}
.hx-b.dirty {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.hx-b.bm::after {
  content: '';
  position: absolute;
  top: 1px;
  right: 1px;
  width: 4px;
  height: 4px;
  border-radius: 50%;
  background: var(--accent);
}
.hx-ascii {
  padding-left: 10px;
  letter-spacing: 0.5px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
}
.hx-ascii.hx-text-multibyte {
  letter-spacing: 0;
}
.hx-decoded-span {
  display: inline-block;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  vertical-align: bottom;
  cursor: pointer;
  border-radius: 2px;
  padding: 0 2px;
}
.hx-div {
  height: 100%;
  border-left: 1px solid var(--border);
}
.hex-inspector {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-top: 1px solid var(--border);
  font-family: var(--font-mono);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.insp-group {
  color: var(--text-secondary);
}
.hex-checksum-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 11px;
  flex-wrap: wrap;
}
.chk-item {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--text-secondary);
}
.chk-chip {
  border: 1px solid var(--border);
  background: var(--bg-panel);
  color: var(--text-primary);
  border-radius: 4px;
  padding: 1px 6px;
  font-size: 11px;
  cursor: pointer;
}
.chk-chip:hover {
  border-color: var(--accent);
  color: var(--accent);
}
.hex-replace-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.hx-replace-label {
  font-weight: 600;
  color: var(--text-secondary);
}
.hx-replace-input {
  width: 170px;
  height: 24px;
  font-size: 11.5px;
}
.hex-fold-divider {
  display: block;
  width: 100%;
  border: none;
  border-bottom: 1px dashed var(--border);
  background: var(--bg-surface);
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 11px;
  padding: 4px 12px;
  text-align: center;
  cursor: pointer;
}
.hex-fold-divider:hover {
  background: var(--bg-hover);
  color: var(--accent);
}
.hex-fold-empty {
  padding: 36px 16px;
  text-align: center;
  color: var(--text-secondary);
  font-family: var(--font-sans);
  font-size: 12.5px;
}

/* Persisted Offset Bookmark Popover */
.hx-pop-anchor {
  position: relative;
  display: inline-flex;
}
.hx-popover {
  position: absolute;
  top: calc(100% + 6px);
  left: 0;
  z-index: 60;
  width: 340px;
  max-width: 92vw;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 8px;
  box-shadow: var(--shadow-modal);
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.hx-pop-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  font-size: 11.8px;
  color: var(--text-primary);
}
.hx-pop-row {
  display: flex;
  align-items: center;
  gap: 5px;
}
.hx-pop-input {
  flex: 1;
  min-width: 0;
  height: 24px;
  font-size: 11.5px;
}
.hx-pop-empty {
  font-size: 11.2px;
  color: var(--text-muted);
  padding: 6px 2px;
}
.hx-pop-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 200px;
  overflow-y: auto;
}
.hx-pop-bm-item {
  display: flex;
  align-items: center;
  gap: 4px;
}
.hx-pop-bm-jump {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 6px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-panel);
  color: var(--text-primary);
  border-radius: 5px;
  padding: 3px 6px;
  cursor: pointer;
  font-size: 11.2px;
  text-align: left;
}
.hx-pop-bm-jump:hover {
  border-color: var(--accent);
  background: var(--bg-hover);
}
.hx-pop-bm-off {
  color: var(--accent-text);
  flex-shrink: 0;
}
.hx-pop-bm-lbl {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.hx-pop-foot {
  display: flex;
  justify-content: flex-end;
  padding-top: 4px;
  border-top: 1px solid var(--border-subtle);
}

/* 3-Way Hex Compare & Auto-Merge */
.hex-three-way-bar {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
}
.hx-tw-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.hx-tw-stats {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.hx-tw-hint {
  font-size: 11px;
  color: var(--text-secondary);
}
.hx-tw-conflict-chip {
  border: 1px solid var(--diff-red);
  background: var(--diff-red-bg);
  color: var(--diff-red);
  border-radius: 4px;
  padding: 1px 6px;
  font-size: 10.8px;
  cursor: pointer;
}
.hx-tw-conflict-chip:hover {
  filter: brightness(1.06);
}
.hx-tw-grid-row {
  display: grid;
  grid-template-columns: 82px repeat(4, minmax(220px, max-content));
  align-items: center;
  gap: 12px;
  padding: 2px 10px;
  border-bottom: 1px solid var(--border-subtle);
  white-space: pre;
}
.hx-tw-grid-row.header {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  font-weight: 600;
  padding: 5px 10px;
  border-bottom: 1px solid var(--border);
}
.hx-tw-col-hdr {
  font-family: var(--font-sans);
  font-size: 11.5px;
}
.hx-b.tw-autoLeft {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
  font-weight: 600;
}
.hx-b.tw-autoRight {
  background: var(--diff-green-bg);
  color: var(--diff-green);
  font-weight: 600;
}
.hx-b.tw-autoBothSame {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
  font-weight: 600;
}
.hx-b.tw-conflict {
  background: var(--diff-red-bg);
  color: var(--diff-red);
  font-weight: 700;
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--diff-red) 55%, transparent);
}
.hx-b.tw-overridden {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  font-weight: 700;
  box-shadow: inset 0 0 0 1px var(--diff-amber);
}
.hx-tw-popover {
  position: fixed;
  z-index: 130;
  width: 290px;
  max-width: 92vw;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 8px;
  box-shadow: var(--shadow-modal);
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.hx-tw-pick-btns {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
}

/* IPS / BPS Binary Patch Modal */
.hx-patch-card {
  width: min(680px, 94vw);
}
.hx-patch-body {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding: 14px;
}
.hx-patch-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-surface);
}
.hx-patch-sec-title {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 12.5px;
}
.hx-patch-desc {
  font-size: 11.6px;
  color: var(--text-secondary);
  line-height: 1.45;
}
.hx-patch-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.hx-patch-report {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 7px 9px;
  border-radius: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
  font-size: 11.2px;
  word-break: break-all;
}
.hx-patch-meta {
  color: var(--text-secondary);
}

/* v1.13.0 Manual Offset Shift Anchor & Pattern Match Jump Chips */
.hx-shift-group {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 1px 5px;
  border-radius: 5px;
  background: var(--bg-surface);
  border: 1px solid var(--border);
}
.hx-shift-lbl {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  font-size: 11px;
  color: var(--text-secondary);
  white-space: nowrap;
}
.hx-shift-input {
  width: 56px;
  height: 20px;
  padding: 0 4px;
  font-size: 11px;
}
.hex-pattern-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 4px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 11.2px;
  flex-wrap: nowrap;
  overflow: hidden;
}
.hx-match-chips {
  display: flex;
  align-items: center;
  gap: 4px;
  overflow-x: auto;
  min-width: 0;
  flex: 1;
  scrollbar-width: thin;
}
.hx-match-chip {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 1px 6px;
  border-radius: 4px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
  color: var(--text-primary);
  font-size: 10.8px;
  cursor: pointer;
  white-space: nowrap;
  flex-shrink: 0;
}
.hx-match-chip:hover {
  border-color: var(--accent);
  color: var(--accent-text);
}
.hx-match-chip.active {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent-text);
  font-weight: 700;
}
.hx-match-preview {
  color: var(--text-muted);
  font-size: 10.2px;
  max-width: 84px;
  overflow: hidden;
  text-overflow: ellipsis;
}
.hx-match-empty {
  color: var(--text-muted);
  font-size: 11.2px;
}
</style>
