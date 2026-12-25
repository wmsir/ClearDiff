<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue';
import Icon from './Icon.vue';
import { tr } from '../i18n';
import { diffTexts } from '../api/ipc';
import type { DiffRowKind, InlineSpan, WhitespaceRule } from '../api/types';
import { countLines, detectLanguage, escapeHtml, highlightCodeLine } from '../utils/format';
import {
  annotateMovedBlocks,
  type ExtendedDiffHunk,
  type ExtendedDiffOptions,
  type ExtendedDiffRow,
  type ExtendedTextDiffResult,
  type MovedBlock,
} from '../utils/movedBlocks';
import { useVirtualList } from '../composables/useVirtualList';

export interface IdeaBlameLine {
  lineNo: number;
  hash?: string;
  shortHash: string;
  author: string;
  date: string;
  summary: string;
}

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
  hunk?: ExtendedDiffHunk | null;
  hunkKind: DiffRowKind;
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

interface HighlightSegment {
  text: string;
  matched: boolean;
}

interface InlineEditState {
  rowIndex: number;
  lineNo: number | null;
  originalValue: string;
}

interface HunkRowSpan {
  hunk: ExtendedDiffHunk;
  lFirst: number;
  lLast: number;
  rFirst: number;
  rLast: number;
}

const CONTEXT_LINES = 3;
const MIN_FOLD_LINES = 4;
const FOLD_BAR_HEIGHT = 24;
const UNIFIED_HUNK_HEIGHT = 28;



const props = withDefaults(
  defineProps<{
    leftText: string;
    rightText: string;
    leftLabel: string;
    rightLabel: string;
    language?: string;
    rightEditable?: boolean;
    rightDirty?: boolean;
    blameLines?: IdeaBlameLine[];
    showBlame?: boolean;
    showHistory?: boolean;
    loading?: boolean;
    fontSize?: number;
    fontFamily?: string;
    tabSize?: number;
    wordWrap?: boolean;
    showLineNumbers?: boolean;
    hideVcsActions?: boolean;
    fileIndex?: number;
    totalFiles?: number;
    defaultOptions?: Record<string, unknown>;
  }>(),
  {
    language: '',
    rightEditable: false,
    rightDirty: false,
    blameLines: () => [],
    showBlame: false,
    showHistory: false,
    loading: false,
    fontSize: 13,
    fontFamily: '',
    tabSize: 4,
    wordWrap: false,
    showLineNumbers: true,
    hideVcsActions: false,
    fileIndex: undefined,
    totalFiles: undefined,
    defaultOptions: undefined,
  },
);

const emit = defineEmits<{
  (e: 'update:rightText', newRightText: string): void;
  (e: 'save-right'): void;
  (e: 'prev-file'): void;
  (e: 'next-file'): void;
  (e: 'open-external'): void;
  (e: 'toggle-blame'): void;
  (e: 'toggle-history'): void;
  (e: 'update-default-options', opts: Record<string, unknown>): void;
}>();

const rootRef = ref<HTMLElement | null>(null);
const scrollContainer = ref<HTMLElement | null>(null);
const hScrollBarRef = ref<HTMLElement | null>(null);
const findInputRef = ref<HTMLInputElement | null>(null);

// Local working copy of right text to keep undo/redo responsive even before parent echoes back
const workingRightText = ref<string>(props.rightText);
const undoStack = shallowRef<string[]>([]);
const redoStack = shallowRef<string[]>([]);
const MAX_UNDO_TOTAL_CHARS = 16 * 1024 * 1024; // ~32 MB UTF-16 budget
let lastEmittedRight: string | null = null;

// View & Diff Controls
const viewMode = ref<ViewMode>('sideBySide');
const collapseUnchanged = ref(false);
const expandedFolds = shallowRef<Set<string>>(new Set());
const showRulesBar = ref(false);
const showFindBar = ref(false);
const wordWrap = ref(Boolean(props.wordWrap));
const showWhitespace = ref(false);
const findQuery = ref('');
const debouncedFindQuery = ref('');
const findCaseSensitive = ref(false);
const hScrollPx = ref(0);
const scrollViewportWidth = ref(900);
const diffError = ref<string | null>(null);
const flashMovedId = ref<number | null>(null);
let flashMovedTimer: number | null = null;
let findDebounceTimer: number | null = null;

const diffOptions = ref<ExtendedDiffOptions>({
  ignoreCase: false,
  whitespace: 'exact',
  ignoreBlankLines: false,
  ignoreLineEndings: true,
  ignoreComments: false,
  unimportantRegexes: [],
  algorithm: 'myers',
  computeInline: true,
  wordLevelInline: true,
  ignoreNumbers: false,
  detectMoved: true,
  movedMinLines: 3,
});

function applyInitialDefaultOptions(raw: Record<string, unknown> | undefined) {
  if (!raw) return;
  if (typeof raw.ignoreCase === 'boolean') diffOptions.value.ignoreCase = raw.ignoreCase;
  if (typeof raw.ignoreBlankLines === 'boolean') diffOptions.value.ignoreBlankLines = raw.ignoreBlankLines;
  if (typeof raw.ignoreComments === 'boolean') diffOptions.value.ignoreComments = raw.ignoreComments;
  if (typeof raw.ignoreNumbers === 'boolean') diffOptions.value.ignoreNumbers = raw.ignoreNumbers;
  if (typeof raw.ignoreLineEndings === 'boolean') diffOptions.value.ignoreLineEndings = raw.ignoreLineEndings;
  if (typeof raw.wordLevelInline === 'boolean') diffOptions.value.wordLevelInline = raw.wordLevelInline;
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
  if (raw.algorithm === 'myers' || raw.algorithm === 'patience') {
    diffOptions.value.algorithm = raw.algorithm;
  }
}

applyInitialDefaultOptions(props.defaultOptions);

function emitDefaultOptions() {
  emit('update-default-options', {
    ignoreCase: diffOptions.value.ignoreCase,
    whitespace: diffOptions.value.whitespace,
    ignoreBlankLines: diffOptions.value.ignoreBlankLines,
    ignoreComments: diffOptions.value.ignoreComments,
    ignoreNumbers: diffOptions.value.ignoreNumbers,
    ignoreLineEndings: diffOptions.value.ignoreLineEndings,
    wordLevelInline: diffOptions.value.wordLevelInline,
    algorithm: diffOptions.value.algorithm,
    detectMoved: diffOptions.value.detectMoved,
    movedMinLines: diffOptions.value.movedMinLines,
  });
}

const diffResult = shallowRef<ExtendedTextDiffResult | null>(null);
const computing = ref(false);
const activeRowIndex = ref(0);
const activeHunkIdx = ref(-1);
const hoveredHunkId = ref<number | null>(null);

// Inline editing on right side (only when rightEditable is true)
const editingCell = ref<InlineEditState | null>(null);
const editingValue = ref('');
let activeInlineInput: HTMLInputElement | null = null;

function setInlineInputRef(el: unknown) {
  activeInlineInput = el instanceof HTMLInputElement ? el : null;
}

// Active blame tooltip popover
const pinnedBlame = ref<IdeaBlameLine | null>(null);

// SVG Bezier Ribbon state
const ribbonBox = ref({ left: 0, width: 44, height: 0 });
const ribbons = shallowRef<RibbonPath[]>([]);
const viewportThumb = ref({ topPct: 0, heightPct: 100 });

let ribbonRafId: number | null = null;
let resizeObserver: ResizeObserver | null = null;
let diffSeq = 0;

// ---------- Language, Font & Metadata ----------

const resolvedFontSize = computed(() => Math.max(10, Math.min(26, props.fontSize || 13)));
const baseRowHeight = computed(() => Math.max(21, Math.round(resolvedFontSize.value * 1.52) + 1));

const scrollPaneStyle = computed<Record<string, string>>(() => {
  const s: Record<string, string> = {
    fontSize: `${resolvedFontSize.value}px`,
    '--idea-row-h': `${baseRowHeight.value}px`,
    tabSize: String(props.tabSize || 4),
  };
  if (props.fontFamily && props.fontFamily.trim()) {
    s['--font-mono'] = props.fontFamily.trim();
    s.fontFamily = props.fontFamily.trim();
  }
  return s;
});

function inferLanguage(hint: string, content: string): string {
  if (props.language && props.language !== 'plaintext') return props.language;
  const cleanHint = hint.includes(':') ? (hint.split(':').pop() ?? hint).trim() : hint.trim();
  const fromHint = cleanHint ? detectLanguage(cleanHint) : 'plaintext';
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
  if (trimmed.startsWith('<') && trimmed.endsWith('>')) return 'xml';
  return 'plaintext';
}

const resolvedLanguage = computed(() =>
  inferLanguage(props.rightLabel || props.leftLabel, props.rightText || props.leftText),
);

const leftLineCount = computed(() => countLines(props.leftText));
const rightLineCount = computed(() => countLines(workingRightText.value));

const hasFileNav = computed(() => props.totalFiles != null && props.totalFiles > 0);
const canPrevFile = computed(
  () => hasFileNav.value && (props.fileIndex == null || props.fileIndex > 0),
);
const canNextFile = computed(
  () =>
    hasFileNav.value &&
    props.totalFiles != null &&
    (props.fileIndex == null || props.fileIndex < props.totalFiles - 1),
);
const fileCounterLabel = computed(() => {
  if (!hasFileNav.value || props.totalFiles == null) return '';
  const idx = props.fileIndex != null ? props.fileIndex + 1 : 1;
  return `${idx} / ${props.totalFiles}`;
});

// ---------- Blame Map & Deterministic IDEA Hue ----------

const blameMap = computed<Map<number, IdeaBlameLine>>(() => {
  const map = new Map<number, IdeaBlameLine>();
  for (const b of props.blameLines ?? []) {
    map.set(b.lineNo, b);
  }
  return map;
});

const BLAME_PALETTE = [
  '#3b82f6',
  '#10b981',
  '#a855f7',
  '#f59e0b',
  '#ec4899',
  '#06b6d4',
  '#8b5cf6',
  '#84cc16',
  '#f97316',
  '#14b8a6',
];

function blameAccentColor(shortHash: string): string {
  let hash = 0;
  for (let i = 0; i < shortHash.length; i++) {
    hash = (hash * 31 + shortHash.charCodeAt(i)) | 0;
  }
  return BLAME_PALETTE[Math.abs(hash) % BLAME_PALETTE.length];
}

function formatBlameDate(raw: string): string {
  if (!raw) return '';
  const m = raw.match(/(\d{4})-(\d{2})-(\d{2})/);
  if (m) return `${m[1].slice(2)}-${m[2]}-${m[3]}`;
  return raw.slice(0, 10);
}

function formatBlameTooltip(b: IdeaBlameLine): string {
  return `${b.shortHash} · ${b.author} · ${b.date}\n${b.summary}`;
}

function isSameBlameAsPrevRow(displayIdx: number, lineNo: number | null | undefined): boolean {
  if (lineNo == null || displayIdx <= 0) return false;
  const cur = blameMap.value.get(lineNo);
  if (!cur) return false;
  const prevItem = sideDisplayItems.value[displayIdx - 1];
  if (!prevItem || prevItem.type !== 'row') return false;
  const prevLn = prevItem.row.rightLineNo;
  if (prevLn == null) return false;
  const prev = blameMap.value.get(prevLn);
  return prev != null && prev.shortHash === cur.shortHash;
}

// ---------- Diff Computation ----------

async function computeDiff() {
  const seq = ++diffSeq;
  computing.value = true;
  diffError.value = null;
  try {
    const opts: ExtendedDiffOptions = { ...diffOptions.value };
    const rawRes = await diffTexts(props.leftText, workingRightText.value, opts);
    if (seq !== diffSeq) return;
    const res = annotateMovedBlocks(rawRes, opts);
    diffResult.value = res;
    if (activeRowIndex.value >= res.rows.length) {
      activeRowIndex.value = Math.max(0, res.rows.length - 1);
    }
    if (activeHunkIdx.value >= res.hunks.length) {
      activeHunkIdx.value = res.hunks.length > 0 ? res.hunks.length - 1 : -1;
    }
    await nextTick();
    vList.rebuild(false);
    await nextTick();
    vList.measureNow();
    scheduleRibbonUpdate();
  } catch (err) {
    if (seq === diffSeq) {
      diffError.value = String(err);
    }
  } finally {
    if (seq === diffSeq) computing.value = false;
  }
}

watch(
  () => props.wordWrap,
  (v) => {
    wordWrap.value = Boolean(v);
  },
);

watch(
  () => [props.leftText, props.rightText, props.leftLabel, props.rightLabel] as const,
  (
    [nextLeft, nextRight, nextLeftLabel, nextRightLabel],
    [prevLeft, prevRight, prevLeftLabel, prevRightLabel],
  ) => {
    const rightChanged = nextRight !== prevRight;
    const contextChanged =
      nextLeft !== prevLeft ||
      nextLeftLabel !== prevLeftLabel ||
      nextRightLabel !== prevRightLabel;
    if (rightChanged) {
      if (lastEmittedRight !== null && nextRight === lastEmittedRight) {
        lastEmittedRight = null;
        if (!contextChanged) return;
      } else {
        workingRightText.value = nextRight;
        undoStack.value = [];
        redoStack.value = [];
      }
    }
    if (contextChanged) {
      expandedFolds.value = new Set();
      activeRowIndex.value = 0;
      activeHunkIdx.value = -1;
      pinnedBlame.value = null;
      hScrollPx.value = 0;
      if (hScrollBarRef.value) hScrollBarRef.value.scrollLeft = 0;
    }
    cancelInlineEdit();
    void computeDiff().then(() => {
      if (contextChanged) {
        if (scrollContainer.value) {
          scrollContainer.value.scrollTop = 0;
        }
        vList.updateRange(true);
        scheduleRibbonUpdate();
      }
    });
  },
);

// Debounce Find query to keep typing smooth on 100k-line files
watch(findQuery, (q) => {
  if (findDebounceTimer != null) window.clearTimeout(findDebounceTimer);
  const trimmed = q.trim();
  if (!trimmed) {
    debouncedFindQuery.value = '';
    return;
  }
  const rowCount = diffResult.value?.rows.length ?? 0;
  const delay = rowCount > 5000 ? 150 : 60;
  findDebounceTimer = window.setTimeout(() => {
    debouncedFindQuery.value = trimmed;
  }, delay);
});

// ---------- Hunk Lookups, Moved Blocks & Folding ----------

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

/** Precomputed per-hunk left/right row spans so ribbon rendering is O(visible hunks) on scroll. */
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
  const tabSz = props.tabSize ?? 4;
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
    const lnW = props.showLineNumbers ? 92 : 0;
    const blameW = props.showBlame ? 172 : 0;
    return Math.max(120, vw - lnW - blameW - 26);
  }
  const lnW = props.showLineNumbers ? 100 : 0;
  const blameW = props.showBlame ? 172 : 0;
  return Math.max(120, Math.floor((vw - lnW - blameW - 48) / 2));
});

const hScrollOverflowPx = computed<number>(() => {
  const charPx = resolvedFontSize.value * 0.62;
  const needed = Math.round(maxLineCols.value * charPx + 36);
  return Math.max(0, needed - codeColumnWidth.value);
});

const hScrollContentWidth = computed<number>(() => scrollViewportWidth.value + hScrollOverflowPx.value);

const showHScrollBar = computed<boolean>(() => !wordWrap.value && hScrollOverflowPx.value > 0);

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

function onStageWheel(ev: WheelEvent) {
  if (wordWrap.value || !showHScrollBar.value || !hScrollBarRef.value) return;
  const delta = ev.shiftKey && Math.abs(ev.deltaY) > 0 ? ev.deltaY : ev.deltaX;
  if (Math.abs(delta) > 0 && (ev.shiftKey || Math.abs(ev.deltaX) > Math.abs(ev.deltaY))) {
    ev.preventDefault();
    hScrollBarRef.value.scrollLeft = Math.max(0, hScrollBarRef.value.scrollLeft + delta);
    hScrollPx.value = hScrollBarRef.value.scrollLeft;
  }
}

function rowSemanticKind(row: ExtendedDiffRow): DiffRowKind {
  if (row.hunkId != null) {
    const h = hunkById.value.get(row.hunkId);
    if (h) return h.kind;
  }
  return row.kind;
}

const sideDisplayItems = computed<DisplayItem[]>(() => {
  const rows = diffResult.value?.rows ?? [];
  if (rows.length === 0) return [];
  const hunks = diffResult.value?.hunks ?? [];

  if (!collapseUnchanged.value || hunks.length === 0) {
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
    const id = `${start}-${end}`;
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
      items.push({ type: 'fold', id, startRow: start, endRow: end, count, leftRange, rightRange });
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
          hunkKind: row.kind,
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

    const hk = hunk?.kind ?? row.kind;
    for (const r of hunkRows) {
      if (r.leftText != null) {
        out.push({
          type: 'line',
          line: {
            key: `rem-${r.rowIndex}`,
            row: r,
            hunk,
            hunkKind: hk,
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
            hunkKind: hk,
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

/** O(1) lookup from aligned rowIndex -> index in `sideDisplayItems`. */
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

/** O(1) lookup from aligned rowIndex -> index in `unifiedItems`. */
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

// ---------- Virtualization ----------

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
  [sideDisplayItems, unifiedItems, viewMode, wordWrap, baseRowHeight],
  async () => {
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

function expandFold(id: string) {
  const next = new Set(expandedFolds.value);
  next.add(id);
  expandedFolds.value = next;
}

function toggleCollapseUnchanged() {
  collapseUnchanged.value = !collapseUnchanged.value;
  if (collapseUnchanged.value) {
    expandedFolds.value = new Set();
  }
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

  if (viewMode.value !== 'sideBySide' || !diffResult.value) {
    ribbons.value = [];
    return;
  }

  const midEl = sc.querySelector<HTMLElement>('.idea-mid');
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

  // Binary search first hunk whose endRow >= minRow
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

// ---------- Editable Working Tree Hunk Apply / Revert / Inline Edit ----------

function trimRightUndoBudget(stack: string[]): string[] {
  const next = stack.slice(-60);
  let totalChars = 0;
  for (const s of next) totalChars += s.length;
  while (next.length > 1 && totalChars > MAX_UNDO_TOTAL_CHARS) {
    const dropped = next.shift();
    if (dropped) totalChars -= dropped.length;
  }
  return next;
}

function commitRightChange(nextText: string) {
  if (!props.rightEditable || nextText === workingRightText.value) return;
  undoStack.value = trimRightUndoBudget([...undoStack.value, workingRightText.value]);
  redoStack.value = [];
  workingRightText.value = nextText;
  lastEmittedRight = nextText;
  emit('update:rightText', nextText);
  void computeDiff();
}

function applyHunkToRight(hunk: ExtendedDiffHunk) {
  if (!props.rightEditable || computing.value) return;
  cancelInlineEdit();
  const lLines = props.leftText === '' ? [] : props.leftText.split('\n');
  const rLines = workingRightText.value === '' ? [] : workingRightText.value.split('\n');
  const lStart = Math.max(0, hunk.leftStartLine - 1);
  const rStart = Math.max(0, hunk.rightStartLine - 1);
  const srcSlice = lLines.slice(lStart, lStart + hunk.leftLineCount);
  rLines.splice(rStart, hunk.rightLineCount, ...srcSlice);
  commitRightChange(rLines.join('\n'));
}

function findRightInsertIndex(rowIndex: number): number {
  const rows = diffResult.value?.rows ?? [];
  for (let i = rowIndex - 1; i >= 0; i--) {
    const ln = rows[i].rightLineNo;
    if (ln != null) return ln;
  }
  return 0;
}

function applySingleLineToRight(row: ExtendedDiffRow) {
  if (!props.rightEditable || computing.value || row.kind === 'equal') return;
  cancelInlineEdit();
  const lLines = props.leftText === '' ? [] : props.leftText.split('\n');
  const rLines = workingRightText.value === '' ? [] : workingRightText.value.split('\n');

  if (row.leftLineNo != null && row.rightLineNo != null) {
    rLines[row.rightLineNo - 1] = lLines[row.leftLineNo - 1] ?? '';
  } else if (row.leftLineNo != null && row.rightLineNo == null) {
    const insertAt = findRightInsertIndex(row.rowIndex);
    rLines.splice(insertAt, 0, lLines[row.leftLineNo - 1] ?? '');
  } else if (row.leftLineNo == null && row.rightLineNo != null) {
    rLines.splice(row.rightLineNo - 1, 1);
  }
  commitRightChange(rLines.join('\n'));
}

function undoRight() {
  if (!props.rightEditable || computing.value) return;
  const list = undoStack.value;
  if (list.length === 0) return;
  const prev = list[list.length - 1];
  undoStack.value = list.slice(0, -1);
  redoStack.value = trimRightUndoBudget([...redoStack.value, workingRightText.value]);
  workingRightText.value = prev;
  lastEmittedRight = prev;
  emit('update:rightText', prev);
  void computeDiff();
}

function redoRight() {
  if (!props.rightEditable || computing.value) return;
  const list = redoStack.value;
  if (list.length === 0) return;
  const next = list[list.length - 1];
  redoStack.value = list.slice(0, -1);
  undoStack.value = trimRightUndoBudget([...undoStack.value, workingRightText.value]);
  workingRightText.value = next;
  lastEmittedRight = next;
  emit('update:rightText', next);
  void computeDiff();
}

function isEditingRight(rowIndex: number): boolean {
  return editingCell.value !== null && editingCell.value.rowIndex === rowIndex;
}

function startInlineEditRight(row: ExtendedDiffRow) {
  if (!props.rightEditable || computing.value) return;
  activeRowIndex.value = row.rowIndex;
  editingCell.value = {
    rowIndex: row.rowIndex,
    lineNo: row.rightLineNo ?? null,
    originalValue: row.rightText ?? '',
  };
  editingValue.value = row.rightText ?? '';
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

  const lines = workingRightText.value === '' ? [] : workingRightText.value.split('\n');
  if (state.lineNo !== null) {
    lines[state.lineNo - 1] = nextVal;
  } else {
    const insertAt = findRightInsertIndex(state.rowIndex);
    lines.splice(insertAt, 0, nextVal);
  }
  commitRightChange(lines.join('\n'));
}

// ---------- Find, Minimap & Highlighting ----------

const activeRow = computed<ExtendedDiffRow | null>(() => {
  if (!diffResult.value) return null;
  return diffResult.value.rows[activeRowIndex.value] ?? null;
});

function countOccurrences(haystack: string, needle: string): number {
  if (!needle) return 0;
  let count = 0;
  let pos = 0;
  while (pos <= haystack.length - needle.length) {
    const found = haystack.indexOf(needle, pos);
    if (found < 0) break;
    count++;
    pos = found + needle.length;
  }
  return count;
}

function rowMatchesFind(r: ExtendedDiffRow, q: string): boolean {
  if (!q) return false;
  if (findCaseSensitive.value) {
    return Boolean((r.leftText && r.leftText.includes(q)) || (r.rightText && r.rightText.includes(q)));
  }
  const ql = q.toLowerCase();
  return Boolean(
    (r.leftText && r.leftText.toLowerCase().includes(ql)) ||
      (r.rightText && r.rightText.toLowerCase().includes(ql)),
  );
}

const matchedRowSet = computed<Set<number>>(() => {
  const q = debouncedFindQuery.value;
  const set = new Set<number>();
  if (!q || !diffResult.value) return set;
  for (const r of diffResult.value.rows) {
    if (rowMatchesFind(r, q)) set.add(r.rowIndex);
  }
  return set;
});

const totalMatchCount = computed<number>(() => {
  const q = debouncedFindQuery.value;
  if (!q || !diffResult.value) return 0;
  const needle = findCaseSensitive.value ? q : q.toLowerCase();
  let count = 0;
  for (const r of diffResult.value.rows) {
    if (r.leftText) {
      count += countOccurrences(findCaseSensitive.value ? r.leftText : r.leftText.toLowerCase(), needle);
    }
    if (r.rightText) {
      count += countOccurrences(findCaseSensitive.value ? r.rightText : r.rightText.toLowerCase(), needle);
    }
  }
  return count;
});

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
    const span = Math.max(1, (endDi >= startDi ? endDi - startDi + 1 : 1));
    out.push({
      key: `mh-${h.id}`,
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
  const maxMarkers = 260;
  const step = all.length > maxMarkers ? all.length / maxMarkers : 1;
  const count = Math.min(all.length, maxMarkers);
  const out: Array<{ key: string; topPct: number }> = [];
  for (let i = 0; i < count; i++) {
    const rIdx = all[Math.floor(i * step)];
    const di = map[rIdx];
    if (di >= 0) {
      out.push({ key: `mm-${rIdx}`, topPct: (di / totalItems) * 100 });
    }
  }
  return out;
});

function formatDisplayText(s: string): string {
  if (!showWhitespace.value) return s;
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
  const displayQuery = formatDisplayText(rawQuery);
  const flags = findCaseSensitive.value ? 'g' : 'gi';
  return {
    re: new RegExp(escapeRegExp(displayQuery), flags),
    hasHtmlMeta: /[&<>"']/.test(displayQuery),
  };
});

const highlightLineCache = new Map<string, string>();
const MAX_HIGHLIGHT_CACHE = 2500;

watch([resolvedLanguage, showWhitespace, debouncedFindQuery, findCaseSensitive], () => {
  highlightLineCache.clear();
});

function renderHighlightedLine(text: string): string {
  const cached = highlightLineCache.get(text);
  if (cached !== undefined) {
    highlightLineCache.delete(text);
    highlightLineCache.set(text, cached);
    return cached;
  }

  const display = formatDisplayText(text);
  const findInfo = compiledFindInfo.value;
  let rendered: string;
  if (!findInfo) {
    rendered = highlightCodeLine(display, resolvedLanguage.value);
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
      const syntaxHtml = highlightCodeLine(display, resolvedLanguage.value);
      rendered = syntaxHtml
        .split(/(<[^>]+>|&(?:amp|lt|gt|quot|#39);)/g)
        .map((seg) => {
          if (!seg || seg.startsWith('<') || seg.startsWith('&')) return seg;
          re.lastIndex = 0;
          return seg.replace(re, (match) => (match ? `<mark class="find-hl">${match}</mark>` : ''));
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
  highlightLineCache.set(text, rendered);
  return rendered;
}

function splitSpanForFind(span: InlineSpan): HighlightSegment[] {
  const display = formatDisplayText(span.text);
  const rawQuery = debouncedFindQuery.value;
  if (!rawQuery) return [{ text: display, matched: false }];

  const displayQuery = formatDisplayText(rawQuery);
  const hay = findCaseSensitive.value ? display : display.toLowerCase();
  const needle = findCaseSensitive.value ? displayQuery : displayQuery.toLowerCase();
  if (!needle || !hay.includes(needle)) {
    return [{ text: display, matched: false }];
  }

  const parts: HighlightSegment[] = [];
  let pos = 0;
  while (pos < display.length) {
    const idx = hay.indexOf(needle, pos);
    if (idx < 0) {
      parts.push({ text: display.slice(pos), matched: false });
      break;
    }
    if (idx > pos) parts.push({ text: display.slice(pos, idx), matched: false });
    parts.push({ text: display.slice(idx, idx + displayQuery.length), matched: true });
    pos = idx + displayQuery.length;
  }
  return parts;
}

// ---------- Navigation: Virtual-Safe Jump, Moved Block Jump, F7, Minimap, Find ----------

function scrollToRowDisplayIndex(rowIndex: number) {
  const map = viewMode.value === 'sideBySide' ? rowToSideDisplayIdx.value : rowToUnifiedDisplayIdx.value;
  const di = map[rowIndex];
  if (di >= 0) {
    vList.scrollToIndex(di, 'center', true);
    scheduleRibbonUpdate();
  }
}

function jumpToRow(rowIndex: number) {
  activeRowIndex.value = rowIndex;
  const expanded = expandFoldContaining(rowIndex);
  if (expanded) {
    void nextTick(() => {
      vList.rebuild(false);
      scrollToRowDisplayIndex(rowIndex);
    });
  } else {
    scrollToRowDisplayIndex(rowIndex);
  }
}

function jumpToLine(side: 'left' | 'right', lineNo: number) {
  const rows = diffResult.value?.rows ?? [];
  if (rows.length === 0) return;
  const exact = rows.find((r) => (side === 'left' ? r.leftLineNo === lineNo : r.rightLineNo === lineNo));
  if (exact) {
    jumpToRow(exact.rowIndex);
    return;
  }
  let best = rows[0];
  for (const r of rows) {
    const ln = side === 'left' ? r.leftLineNo : r.rightLineNo;
    if (ln != null && ln <= lineNo) best = r;
  }
  jumpToRow(best.rowIndex);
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
  const hunks = diffResult.value?.hunks ?? [];
  if (hunks.length === 0) {
    if (step === 1 && canNextFile.value) emit('next-file');
    else if (step === -1 && canPrevFile.value) emit('prev-file');
    return;
  }

  let next = activeHunkIdx.value + step;
  if (step === 1 && next >= hunks.length) {
    if (canNextFile.value) {
      emit('next-file');
      return;
    }
    next = 0;
  } else if (step === -1 && next < 0) {
    if (activeHunkIdx.value === 0 && canPrevFile.value) {
      emit('prev-file');
      return;
    }
    next = hunks.length - 1;
  }

  activeHunkIdx.value = next;
  jumpToRow(hunks[next].startRow);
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

function openFindBar() {
  showFindBar.value = true;
  void nextTick(() => {
    findInputRef.value?.focus();
    findInputRef.value?.select();
  });
}

function findStep(step: 1 | -1) {
  const q = findQuery.value.trim();
  if (!q || !diffResult.value || diffResult.value.rows.length === 0) return;
  debouncedFindQuery.value = q;
  const rows = diffResult.value.rows;
  const n = rows.length;
  for (let offset = 1; offset <= n; offset++) {
    const idx = (activeRowIndex.value + step * offset + n) % n;
    if (rowMatchesFind(rows[idx], q)) {
      jumpToRow(idx);
      return;
    }
  }
}

function onRuleChange() {
  emitDefaultOptions();
  void computeDiff();
}

function onWhitespaceChange(ev: Event) {
  diffOptions.value.whitespace = (ev.target as HTMLSelectElement).value as WhitespaceRule;
  onRuleChange();
}

function toggleWordLevel(wordLevel: boolean) {
  if (diffOptions.value.wordLevelInline === wordLevel) return;
  diffOptions.value.wordLevelInline = wordLevel;
  onRuleChange();
}

function onRowHover(hunkId: number | null | undefined) {
  const next = hunkId ?? null;
  if (hoveredHunkId.value !== next) {
    hoveredHunkId.value = next;
    scheduleRibbonUpdate();
  }
}

// ---------- Keyboard Shortcuts ----------

function handleKeydown(ev: KeyboardEvent) {
  if (!rootRef.value || rootRef.value.offsetParent === null) return;
  if (ev.defaultPrevented) return;
  if (document.querySelector('.modal-card, .app-dialog-card, .cmd-palette')) return;

  const activeEl = document.activeElement;
  const inInput =
    activeEl &&
    (activeEl.tagName === 'INPUT' || activeEl.tagName === 'TEXTAREA' || activeEl.tagName === 'SELECT');
  const inForeignInput = inInput && !rootRef.value.contains(activeEl);
  if (inForeignInput) return;

  if (ev.key === 'F7') {
    ev.preventDefault();
    jumpHunk(ev.shiftKey ? -1 : 1);
  } else if (ev.altKey && ev.key === 'ArrowLeft') {
    if (canPrevFile.value) {
      ev.preventDefault();
      emit('prev-file');
    }
  } else if (ev.altKey && ev.key === 'ArrowRight') {
    if (canNextFile.value) {
      ev.preventDefault();
      emit('next-file');
    }
  } else if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === 'f') {
    ev.preventDefault();
    openFindBar();
  } else if (ev.key === 'F3' && showFindBar.value) {
    ev.preventDefault();
    findStep(ev.shiftKey ? -1 : 1);
  } else if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === 's') {
    if (props.rightEditable) {
      ev.preventDefault();
      emit('save-right');
    }
  } else if ((ev.ctrlKey || ev.metaKey) && !inInput && ev.key.toLowerCase() === 'z') {
    if (props.rightEditable) {
      ev.preventDefault();
      if (ev.shiftKey) redoRight();
      else undoRight();
    }
  } else if ((ev.ctrlKey || ev.metaKey) && !inInput && ev.key.toLowerCase() === 'y') {
    if (props.rightEditable) {
      ev.preventDefault();
      redoRight();
    }
  } else if (ev.key === 'Escape') {
    if (editingCell.value) {
      cancelInlineEdit();
    } else if (pinnedBlame.value) {
      pinnedBlame.value = null;
    } else if (showFindBar.value) {
      showFindBar.value = false;
    }
  }
}

onMounted(() => {
  window.addEventListener('keydown', handleKeydown);
  if (scrollContainer.value) {
    scrollViewportWidth.value = scrollContainer.value.clientWidth || 900;
  }
  if (typeof ResizeObserver !== 'undefined' && scrollContainer.value) {
    resizeObserver = new ResizeObserver(() => {
      if (scrollContainer.value) {
        scrollViewportWidth.value = scrollContainer.value.clientWidth || 900;
      }
      vList.updateRange(true);
      vList.measureNow();
      scheduleRibbonUpdate();
    });
    resizeObserver.observe(scrollContainer.value);
  }
  void computeDiff();
});

onBeforeUnmount(() => {
  window.removeEventListener('keydown', handleKeydown);
  if (ribbonRafId != null) window.cancelAnimationFrame(ribbonRafId);
  if (hScrollRafId != null) window.cancelAnimationFrame(hScrollRafId);
  if (flashMovedTimer != null) window.clearTimeout(flashMovedTimer);
  if (findDebounceTimer != null) window.clearTimeout(findDebounceTimer);
  resizeObserver?.disconnect();
});

defineExpose({
  jumpToRow,
  jumpToLine,
  jumpHunk,
});
</script>

<template>
  <div ref="rootRef" class="idea-pane">
    <!-- Top IntelliJ IDEA Diff Toolbar -->
    <div class="idea-toolbar">
      <!-- File Navigation (3 / 12) -->
      <div v-if="hasFileNav" class="idea-btn-group">
        <button
          class="btn sm"
          :disabled="!canPrevFile"
          :title="tr('上一个文件 (Alt+Left)', 'Previous File (Alt+Left)')"
          :aria-label="tr('上一个文件', 'Previous File')"
          @click="emit('prev-file')"
        >
          <Icon name="arrowLeft" :size="13" />
        </button>
        <span class="idea-counter-pill" :title="tr('当前文件序号 / 变更总数', 'Current file / total changed files')">
          {{ fileCounterLabel }}
        </span>
        <button
          class="btn sm"
          :disabled="!canNextFile"
          :title="tr('下一个文件 (Alt+Right)', 'Next File (Alt+Right)')"
          :aria-label="tr('下一个文件', 'Next File')"
          @click="emit('next-file')"
        >
          <Icon name="arrowRight" :size="13" />
        </button>
      </div>

      <!-- Hunk Navigation (Shift+F7 / F7) -->
      <div class="idea-btn-group">
        <button
          class="btn sm"
          :title="tr('上一处差异 (Shift+F7，首块可自动切至上一文件)', 'Previous Diff (Shift+F7)')"
          :aria-label="tr('上一处差异', 'Previous Diff')"
          @click="jumpHunk(-1)"
        >
          <Icon name="arrowUp" :size="13" />
        </button>
        <span class="idea-counter-pill hunk" :title="tr('当前差异块 / 差异块总数', 'Active hunk / total hunks')">
          <template v-if="diffResult && diffResult.hunks.length > 0">
            {{ activeHunkIdx >= 0 ? activeHunkIdx + 1 : 0 }}/{{ diffResult.hunks.length }} {{ tr('差异', 'diffs') }}
          </template>
          <template v-else>{{ tr('0 差异', '0 diffs') }}</template>
        </span>
        <button
          class="btn sm"
          :title="tr('下一处差异 (F7，末块可自动切至下一文件)', 'Next Diff (F7)')"
          :aria-label="tr('下一处差异', 'Next Diff')"
          @click="jumpHunk(1)"
        >
          <Icon name="arrowDown" :size="13" />
        </button>
      </div>

      <div class="toolbar-sep" />

      <!-- Side-by-Side vs Unified Segmented Switcher -->
      <div class="idea-segmented" role="group" :aria-label="tr('视图模式', 'View mode')">
        <button
          class="seg-btn"
          :class="{ active: viewMode === 'sideBySide' }"
          :title="tr('左右并排对比视图（带贝塞尔差异连线）', 'Side-by-side view with Bezier ribbons')"
          @click="viewMode = 'sideBySide'"
        >
          {{ tr('并排', 'Split') }}
        </button>
        <button
          class="seg-btn"
          :class="{ active: viewMode === 'unified' }"
          :title="tr('统一内联差异视图 (Unified Inline)', 'Unified inline diff view')"
          @click="viewMode = 'unified'"
        >
          {{ tr('统一', 'Unified') }}
        </button>
      </div>

      <!-- Collapse Unchanged Fragments -->
      <button
        class="btn sm"
        :class="{ active: collapseUnchanged }"
        :title="tr('折叠未变更代码片段（每个差异块保留上下 ±3 行上下文）', 'Collapse unchanged regions (±3 context lines)')"
        @click="toggleCollapseUnchanged"
      >
        ⋯ {{ tr('折叠未变更', 'Collapse') }}
        <span v-if="collapseUnchanged && collapsedLineTotal > 0" class="mini-badge">{{ collapsedLineTotal }}</span>
      </button>

      <!-- Whitespace Quick Selector -->
      <select
        :value="diffOptions.whitespace"
        class="select idea-ws-select"
        :title="tr('空白字符比较策略', 'Whitespace comparison rule')"
        :aria-label="tr('空白字符比较策略', 'Whitespace comparison rule')"
        @change="onWhitespaceChange"
      >
        <option value="exact">{{ tr('空白: 严格', 'WS: Exact') }}</option>
        <option value="ignoreLeading">{{ tr('忽略行首空白', 'Ignore Leading WS') }}</option>
        <option value="ignoreTrailing">{{ tr('忽略行尾空白', 'Ignore Trailing WS') }}</option>
        <option value="ignoreChanges">{{ tr('忽略空白变化', 'Ignore WS Changes') }}</option>
        <option value="ignoreAll">{{ tr('忽略全部空白', 'Ignore All WS') }}</option>
      </select>

      <!-- Word vs Char Inline Diff -->
      <div class="idea-segmented" role="group" :aria-label="tr('内联高亮粒度', 'Inline highlight granularity')">
        <button
          class="seg-btn"
          :class="{ active: !!diffOptions.wordLevelInline }"
          :title="tr('词级内联差异高亮 (Word)', 'Word-level inline diff')"
          @click="toggleWordLevel(true)"
        >
          {{ tr('词级', 'Word') }}
        </button>
        <button
          class="seg-btn"
          :class="{ active: !diffOptions.wordLevelInline }"
          :title="tr('字符级内联差异高亮 (Char)', 'Character-level inline diff')"
          @click="toggleWordLevel(false)"
        >
          {{ tr('字符', 'Char') }}
        </button>
      </div>

      <!-- Rules Bar Toggle -->
      <button
        class="btn sm"
        :class="{ active: showRulesBar }"
        :title="tr('展开更多 Diff 规则（大小写 / 空行 / 移动块 / 数字 / 注释 / 算法）', 'More diff rules (case / blanks / moved blocks / algorithm)')"
        @click="showRulesBar = !showRulesBar"
      >
        <Icon name="sliders" :size="13" /> {{ tr('规则', 'Rules') }}
      </button>

      <!-- Soft Wrap & Whitespace Symbols -->
      <button
        class="btn sm"
        :class="{ active: wordWrap }"
        :title="tr('软换行 (Soft Wrap)', 'Toggle soft wrap')"
        @click="wordWrap = !wordWrap"
      >
        ↩ {{ tr('换行', 'Wrap') }}
      </button>
      <button
        class="btn sm"
        :class="{ active: showWhitespace }"
        :title="tr('显示空格与制表符 (¶)', 'Show whitespace symbols')"
        :aria-label="tr('显示空格与制表符', 'Show whitespace symbols')"
        @click="showWhitespace = !showWhitespace"
      >
        ¶
      </button>
      <button
        class="btn sm"
        :class="{ active: showFindBar }"
        :title="tr('查找代码 (Ctrl+F)', 'Find (Ctrl+F)')"
        :aria-label="tr('查找代码', 'Find')"
        @click="showFindBar ? (showFindBar = false) : openFindBar()"
      >
        <Icon name="search" :size="13" />
      </button>

      <div class="idea-spacer" />

      <!-- Right-side VCS & Edit Actions -->
      <template v-if="!hideVcsActions">
        <button
          class="btn sm"
          :class="{ active: showBlame }"
          :title="tr('切换 Git Blame / 逐行提交注解槽', 'Toggle Git Blame gutter')"
          @click="emit('toggle-blame')"
        >
          Blame
        </button>
        <button
          class="btn sm"
          :class="{ active: showHistory }"
          :title="tr('切换当前文件提交历史抽屉', 'Toggle file commit history')"
          @click="emit('toggle-history')"
        >
          {{ tr('历史', 'History') }}
        </button>
      </template>

      <template v-if="rightEditable">
        <div v-if="!hideVcsActions" class="toolbar-sep" />
        <button
          class="btn sm"
          :disabled="undoStack.length === 0 || computing"
          :title="tr('撤销右侧修改 (Ctrl+Z)', 'Undo right edit (Ctrl+Z)')"
          :aria-label="tr('撤销', 'Undo')"
          @click="undoRight"
        >
          ↶
        </button>
        <button
          class="btn sm"
          :disabled="redoStack.length === 0 || computing"
          :title="tr('重做右侧修改 (Ctrl+Y)', 'Redo right edit (Ctrl+Y)')"
          :aria-label="tr('重做', 'Redo')"
          @click="redoRight"
        >
          ↷
        </button>
        <button
          class="btn sm"
          :class="{ primary: rightDirty }"
          :disabled="!rightDirty"
          :title="tr('保存右侧文件 (Ctrl+S)', 'Save right file (Ctrl+S)')"
          @click="emit('save-right')"
        >
          <Icon name="save" :size="13" /> {{ tr('保存', 'Save') }}<span v-if="rightDirty">*</span>
        </button>
      </template>

      <button
        v-if="!hideVcsActions"
        class="btn sm ghost"
        :title="tr('在独立文本对比标签页中打开', 'Open in standalone Text Compare tab')"
        @click="emit('open-external')"
      >
        <Icon name="textCompare" :size="13" /> {{ tr('独立标签', 'Open Tab') }}
      </button>
    </div>

    <!-- Collapsible IDEA Diff Rules Strip -->
    <div v-if="showRulesBar" class="idea-subbar">
      <label class="rule-check">
        <input v-model="diffOptions.ignoreCase" type="checkbox" @change="onRuleChange" />
        {{ tr('忽略大小写', 'Ignore Case') }}
      </label>
      <label class="rule-check">
        <input v-model="diffOptions.ignoreBlankLines" type="checkbox" @change="onRuleChange" />
        {{ tr('忽略空行', 'Ignore Blank Lines') }}
      </label>
      <label class="rule-check">
        <input v-model="diffOptions.ignoreNumbers" type="checkbox" @change="onRuleChange" />
        {{ tr('忽略数字', 'Ignore Numbers') }}
      </label>
      <label class="rule-check">
        <input v-model="diffOptions.ignoreComments" type="checkbox" @change="onRuleChange" />
        {{ tr('忽略注释', 'Ignore Comments') }}
      </label>
      <label class="rule-check">
        <input v-model="diffOptions.ignoreLineEndings" type="checkbox" @change="onRuleChange" />
        {{ tr('忽略换行符', 'Ignore Line Endings') }}
      </label>
      <label class="rule-check" :title="tr('检测在文件中被整体移动的代码块', 'Detect blocks moved to another location')">
        <input v-model="diffOptions.detectMoved" type="checkbox" @change="onRuleChange" />
        {{ tr('检测移动块', 'Detect Moved') }}
      </label>
      <label v-if="diffOptions.detectMoved" class="rule-select">
        {{ tr('最少行', 'Min lines') }}:
        <select v-model.number="diffOptions.movedMinLines" class="select" @change="onRuleChange">
          <option :value="2">2</option>
          <option :value="3">3</option>
          <option :value="4">4</option>
          <option :value="5">5</option>
        </select>
      </label>
      <label class="rule-select">
        {{ tr('算法', 'Algorithm') }}:
        <select v-model="diffOptions.algorithm" class="select" @change="onRuleChange">
          <option value="myers">Myers</option>
          <option value="patience">Patience</option>
        </select>
      </label>
    </div>

    <!-- Find Bar (Ctrl+F) -->
    <div v-if="showFindBar" class="idea-subbar find-bar">
      <Icon name="search" :size="13" style="color: var(--text-muted)" />
      <input
        ref="findInputRef"
        v-model="findQuery"
        class="input"
        style="width: 230px"
        :placeholder="tr('查找代码 (Enter 下一个 / Shift+Enter 上一个)...', 'Find code (Enter next / Shift+Enter prev)...')"
        @keydown.enter.prevent="findStep($event.shiftKey ? -1 : 1)"
        @keydown.escape.prevent="showFindBar = false"
      />
      <button
        class="btn sm"
        :class="{ active: findCaseSensitive }"
        :title="tr('区分大小写', 'Case Sensitive')"
        @click="findCaseSensitive = !findCaseSensitive"
      >
        Aa
      </button>
      <span
        v-if="debouncedFindQuery"
        class="stat-pill"
        :class="totalMatchCount > 0 ? 'amber' : 'red'"
        :title="tr(`匹配分布在 ${matchedRowSet.size} 行`, `Matches across ${matchedRowSet.size} rows`)"
      >
        {{ tr(`${totalMatchCount} 处匹配`, `${totalMatchCount} matches`) }}
      </span>
      <button
        class="btn sm"
        :disabled="totalMatchCount === 0"
        :title="tr('上一个 (Shift+Enter)', 'Previous match (Shift+Enter)')"
        @click="findStep(-1)"
      >
        {{ tr('上一个', 'Prev') }}
      </button>
      <button
        class="btn sm"
        :disabled="totalMatchCount === 0"
        :title="tr('下一个 (Enter)', 'Next match (Enter)')"
        @click="findStep(1)"
      >
        {{ tr('下一个', 'Next') }}
      </button>
      <button
        class="btn ghost sm"
        style="margin-left: auto"
        :title="tr('关闭查找 (Esc)', 'Close Find (Esc)')"
        :aria-label="tr('关闭查找', 'Close Find')"
        @click="showFindBar = false"
      >
        <Icon name="close" :size="13" />
      </button>
    </div>

    <!-- Diff Error Banner -->
    <div v-if="diffError" class="idea-error-bar">
      <span>{{ tr('差异计算失败：', 'Diff computation failed: ') }}{{ diffError }}</span>
      <button class="btn sm" @click="computeDiff">{{ tr('重试', 'Retry') }}</button>
    </div>

    <!-- Side-by-Side / Unified Pane Header Strip -->
    <div
      class="idea-pane-headers"
      :class="{
        unified: viewMode === 'unified',
        'with-blame': showBlame && viewMode === 'sideBySide',
        'no-ln': !showLineNumbers && viewMode === 'sideBySide',
      }"
    >
      <template v-if="viewMode === 'sideBySide'">
        <div class="pane-hdr left">
          <span class="side-pill left">{{ tr('左', 'L') }}</span>
          <span class="pane-label mono" :title="leftLabel">{{ leftLabel || tr('左侧基准', 'Left Base') }}</span>
          <span class="pane-meta">{{ tr(`${leftLineCount} 行`, `${leftLineCount} lines`) }}</span>
          <span v-if="diffResult && diffResult.stats.leftOnlyLines > 0" class="stat-pill red">
            -{{ diffResult.stats.leftOnlyLines }}
          </span>
        </div>
        <div class="pane-hdr-mid">
          <span v-if="diffResult && diffResult.stats.changedLines > 0" class="mid-chip" :title="tr('修改行数', 'Modified lines')">
            ~{{ diffResult.stats.changedLines }}
          </span>
        </div>
        <div class="pane-hdr right">
          <span class="side-pill right">{{ tr('右', 'R') }}</span>
          <span class="pane-label mono" :title="rightLabel">{{ rightLabel || tr('右侧目标', 'Right Target') }}</span>
          <span
            v-if="rightEditable"
            class="editable-badge"
            :title="tr('支持点击中间箭头应用/还原块，或双击右侧行直接编辑', 'Apply/revert hunks or double-click right lines to edit')"
          >
            {{ tr('可编辑', 'Editable') }}
          </span>
          <span v-if="rightDirty" class="dirty-badge">● {{ tr('未保存', 'Unsaved') }}</span>
          <span
            v-if="diffResult && (diffResult.movedBlocks?.length ?? 0) > 0"
            class="moved-stat-pill"
            :title="tr('已检测到移动代码块，点击行尾徽标跳转', 'Moved code blocks detected; click badge to jump')"
          >
            ⇄ {{ diffResult.movedBlocks?.length }} {{ tr('移动', 'moved') }}
          </span>
          <span
            v-if="diffResult?.approximate"
            class="approx-pill"
            :title="tr('大文件已启用快速对比上限，部分行内高亮已跳过以保持流畅', 'Large-file fast mode active; some inline highlights skipped for speed')"
          >
            {{ tr('快速模式', 'Fast Mode') }}
          </span>
          <span class="pane-meta">{{ tr(`${rightLineCount} 行`, `${rightLineCount} lines`) }}</span>
          <span v-if="diffResult && diffResult.stats.rightOnlyLines > 0" class="stat-pill green">
            +{{ diffResult.stats.rightOnlyLines }}
          </span>
          <span v-if="resolvedLanguage !== 'plaintext'" class="lang-chip">{{ resolvedLanguage }}</span>
        </div>
      </template>
      <template v-else>
        <div class="pane-hdr unified-hdr">
          <span class="side-pill left">{{ tr('左', 'L') }}</span>
          <span class="pane-label mono" :title="leftLabel">{{ leftLabel }}</span>
          <span class="hdr-arrow">→</span>
          <span class="side-pill right">{{ tr('右', 'R') }}</span>
          <span class="pane-label mono" :title="rightLabel">{{ rightLabel }}</span>
          <span v-if="rightEditable" class="editable-badge">{{ tr('可编辑', 'Editable') }}</span>
          <span v-if="rightDirty" class="dirty-badge">● {{ tr('未保存', 'Unsaved') }}</span>
          <div class="idea-spacer" />
          <span v-if="diffResult && (diffResult.movedBlocks?.length ?? 0) > 0" class="moved-stat-pill">
            ⇄ {{ diffResult.movedBlocks?.length }} {{ tr('移动', 'moved') }}
          </span>
          <span v-if="diffResult" class="stat-pill green">+{{ diffResult.stats.rightOnlyLines }}</span>
          <span v-if="diffResult" class="stat-pill blue">~{{ diffResult.stats.changedLines }}</span>
          <span v-if="diffResult" class="stat-pill red">-{{ diffResult.stats.leftOnlyLines }}</span>
          <span v-if="resolvedLanguage !== 'plaintext'" class="lang-chip">{{ resolvedLanguage }}</span>
        </div>
      </template>
    </div>

    <!-- Main Diff Viewport + Right-Edge Overview Minimap -->
    <div class="idea-stage" @wheel="onStageWheel">
      <!-- Loading Overlay -->
      <div v-if="loading" class="idea-loading-overlay">
        <span class="idea-spinner" />
        <span>{{ tr('正在加载文件差异...', 'Loading file diff...') }}</span>
      </div>

      <!-- Virtualized Diff Scroll Area -->
      <div
        ref="scrollContainer"
        class="idea-scroll"
        :class="{ wrap: wordWrap }"
        :style="scrollPaneStyle"
        @scroll.passive="onScroll"
      >
        <div
          v-if="activeItemCount > 0"
          class="idea-rows-wrap"
          :style="{ height: `${vList.totalHeight.value}px` }"
        >
          <!-- Sticky Viewport SVG Layer for IntelliJ IDEA Bezier Connecting Ribbons -->
          <div v-if="viewMode === 'sideBySide'" class="idea-ribbon-sticky">
            <svg
              class="idea-ribbon-svg"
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
                :class="['ribbon-group', `rk-${rb.kind}`, { active: rb.active, hovered: rb.hovered }]"
              >
                <path :d="rb.fillPath" class="ribbon-fill" />
                <path :d="rb.topPath" class="ribbon-edge" />
                <path :d="rb.bottomPath" class="ribbon-edge" />
              </g>
            </svg>
          </div>

          <!-- Top Virtual Spacer -->
          <div class="idea-vpad" :style="{ height: `${vList.padTop.value}px` }" />

          <!-- SIDE-BY-SIDE VIEW (Virtualized) -->
          <template v-if="viewMode === 'sideBySide'">
            <template
              v-for="vi in vList.visibleIndexes.value"
              :key="sideDisplayItems[vi] ? sideItemKey(sideDisplayItems[vi]) : `sv-${vi}`"
            >
              <template v-if="sideDisplayItems[vi]">
                <!-- Collapsed Unchanged Expand Bar -->
                <div
                  v-if="sideDisplayItems[vi].type === 'fold'"
                  :data-vi="vi"
                  class="idea-fold-bar"
                  role="button"
                  tabindex="0"
                  :title="tr('点击展开此未变更代码片段', 'Click to expand unchanged lines')"
                  @click="expandFold((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).id)"
                  @keydown.enter.prevent="expandFold((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).id)"
                  @keydown.space.prevent="expandFold((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).id)"
                >
                  <span class="fold-dots">⋯</span>
                  <span class="fold-text">
                    {{
                      tr(
                        `展开 ${(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).count} 行未变更代码`,
                        `Expand ${(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'fold' }>).count} unchanged lines`,
                      )
                    }}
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

                <!-- Side-by-Side Code Row -->
                <div
                  v-else
                  :data-vi="vi"
                  :data-row="(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex"
                  class="idea-row"
                  :class="[
                    `sem-${rowSemanticKind((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row)}`,
                    `k-${(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.kind}`,
                    {
                      'with-blame': showBlame,
                      'no-ln': !showLineNumbers,
                      active: activeRowIndex === (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex,
                      'find-match': matchedRowSet.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex),
                      'hunk-hovered':
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.hunkId != null &&
                        hoveredHunkId === (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.hunkId,
                      'left-moved': (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftMovedId != null,
                      'right-moved': (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightMovedId != null,
                      'moved-flash':
                        flashMovedId !== null &&
                        ((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftMovedId === flashMovedId ||
                          (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightMovedId === flashMovedId),
                    },
                  ]"
                  @click="activeRowIndex = (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex"
                  @mouseenter="onRowHover((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.hunkId)"
                  @mouseleave="onRowHover(null)"
                >
                  <!-- Left Line Number -->
                  <div v-if="showLineNumbers" class="idea-ln">
                    {{ (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftLineNo ?? '' }}
                  </div>

                  <!-- Left Code Cell -->
                  <div
                    class="idea-code left"
                    :class="{
                      empty: (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftText == null,
                      moved: (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftMovedId != null,
                    }"
                  >
                    <button
                      v-if="leftMovedStartMap.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)"
                      class="moved-jump-chip"
                      :title="tr('跳转到右侧移动目标位置', 'Go to moved block on Right')"
                      @click.stop="
                        jumpToMovedTarget(
                          leftMovedStartMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!,
                          'toRight',
                        )
                      "
                    >
                      ⇄ {{
                        tr(
                          `移至 R${leftMovedStartMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.rightStartLine}`,
                          `Moved → R${leftMovedStartMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.rightStartLine}`,
                        )
                      }}
                    </button>
                    <span class="code-line-inner" :style="codeInnerStyle">
                      <template v-if="(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftSpans">
                        <span
                          v-for="(sp, si) in (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftSpans"
                          :key="si"
                          :class="{ 'inline-mod-l': sp.changed }"
                        >
                          <template v-for="(seg, gi) in splitSpanForFind(sp)" :key="gi">
                            <mark v-if="seg.matched" class="find-hl">{{ seg.text }}</mark>
                            <template v-else>{{ seg.text }}</template>
                          </template>
                        </span>
                      </template>
                      <span
                        v-else-if="(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftText != null"
                        v-html="renderHighlightedLine((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.leftText!)"
                      />
                    </span>
                  </div>

                  <!-- Center 44px IDEA Divider Gutter -->
                  <div class="idea-mid">
                    <template v-if="hunkStartRowMap.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)">
                      <template v-if="rightEditable">
                        <button
                          v-if="hunkStartRowMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.leftLineCount > 0"
                          class="idea-hunk-btn apply"
                          :disabled="computing"
                          :title="
                            hunkStartRowMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.rightLineCount > 0
                              ? tr('应用左侧内容覆盖右侧 (还原此块)', 'Apply Left over Right (Revert hunk)')
                              : tr('恢复左侧删除行到右侧', 'Restore deleted lines to Right')
                          "
                          :aria-label="tr('应用左侧到此块', 'Apply Left hunk')"
                          @click.stop="applyHunkToRight(hunkStartRowMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!)"
                        >
                          »
                        </button>
                        <button
                          v-else
                          class="idea-hunk-btn revert"
                          :disabled="computing"
                          :title="tr('撤销右侧新增块', 'Revert added lines on Right')"
                          :aria-label="tr('撤销右侧新增块', 'Revert added lines')"
                          @click.stop="applyHunkToRight(hunkStartRowMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!)"
                        >
                          ×
                        </button>
                      </template>
                      <span
                        v-else
                        class="idea-hunk-dot"
                        :class="
                          hunkStartRowMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.movedId != null
                            ? 'dk-moved'
                            : `dk-${hunkStartRowMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.kind}`
                        "
                        :title="
                          tr(
                            `差异块 #${hunkStartRowMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.id + 1}`,
                            `Diff hunk #${hunkStartRowMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.id + 1}`,
                          )
                        "
                      />
                    </template>
                  </div>

                  <!-- Optional IDEA Git Blame Gutter -->
                  <div
                    v-if="showBlame"
                    class="idea-blame"
                    :class="{
                      empty:
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo == null ||
                        !blameMap.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!),
                      cont: isSameBlameAsPrevRow(vi, (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo),
                    }"
                    :style="
                      (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo != null &&
                      blameMap.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!)
                        ? {
                            '--blame-bar': blameAccentColor(
                              blameMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!)!.shortHash,
                            ),
                          }
                        : undefined
                    "
                    :title="
                      (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo != null &&
                      blameMap.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!)
                        ? formatBlameTooltip(blameMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!)!)
                        : ''
                    "
                    @click.stop="
                      (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo != null &&
                      blameMap.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!)
                        ? (pinnedBlame = blameMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!)!)
                        : null
                    "
                  >
                    <template
                      v-if="
                        (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo != null &&
                        blameMap.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!)
                      "
                    >
                      <template
                        v-if="!isSameBlameAsPrevRow(vi, (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo)"
                      >
                        <span class="blame-sha">
                          {{ blameMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!)!.shortHash }}
                        </span>
                        <span class="blame-author">
                          {{ blameMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!)!.author }}
                        </span>
                        <span class="blame-date">
                          {{ formatBlameDate(blameMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo!)!.date) }}
                        </span>
                      </template>
                    </template>
                  </div>

                  <!-- Right Line Number -->
                  <div v-if="showLineNumbers" class="idea-ln">
                    {{ (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightLineNo ?? '' }}
                  </div>

                  <!-- Right Code Cell (Double-click editable when rightEditable) -->
                  <div
                    class="idea-code right"
                    :class="{
                      empty: (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightText == null,
                      moved: (sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightMovedId != null,
                      editable: rightEditable,
                      editing: isEditingRight((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex),
                    }"
                    :title="rightEditable ? tr('双击可直接编辑右侧此行', 'Double-click to edit this line') : undefined"
                    @dblclick.stop="startInlineEditRight((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row)"
                  >
                    <button
                      v-if="
                        !isEditingRight((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex) &&
                        rightMovedStartMap.has((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)
                      "
                      class="moved-jump-chip"
                      :title="tr('跳转到左侧移动原位置', 'Go to moved block origin on Left')"
                      @click.stop="
                        jumpToMovedTarget(
                          rightMovedStartMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!,
                          'toLeft',
                        )
                      "
                    >
                      ⇄ {{
                        tr(
                          `来自 L${rightMovedStartMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.leftStartLine}`,
                          `From L${rightMovedStartMap.get((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)!.leftStartLine}`,
                        )
                      }}
                    </button>
                    <input
                      v-if="isEditingRight((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rowIndex)"
                      :ref="setInlineInputRef"
                      v-model="editingValue"
                      class="idea-inline-input"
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
                          :class="{ 'inline-mod-r': sp.changed }"
                        >
                          <template v-for="(seg, gi) in splitSpanForFind(sp)" :key="gi">
                            <mark v-if="seg.matched" class="find-hl">{{ seg.text }}</mark>
                            <template v-else>{{ seg.text }}</template>
                          </template>
                        </span>
                      </template>
                      <span
                        v-else-if="(sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightText != null"
                        v-html="renderHighlightedLine((sideDisplayItems[vi] as Extract<DisplayItem, { type: 'row' }>).row.rightText!)"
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
                <!-- Collapsed Unchanged Fold Bar -->
                <div
                  v-if="unifiedItems[vi].type === 'fold'"
                  :data-vi="vi"
                  class="idea-fold-bar"
                  role="button"
                  tabindex="0"
                  :title="tr('点击展开此未变更代码片段', 'Click to expand unchanged lines')"
                  @click="expandFold((unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).id)"
                  @keydown.enter.prevent="expandFold((unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).id)"
                  @keydown.space.prevent="expandFold((unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).id)"
                >
                  <span class="fold-dots">⋯</span>
                  <span class="fold-text">
                    {{
                      tr(
                        `展开 ${(unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).count} 行未变更代码`,
                        `Expand ${(unifiedItems[vi] as Extract<UnifiedItem, { type: 'fold' }>).count} unchanged lines`,
                      )
                    }}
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

                <!-- Compact Unified Hunk Bar -->
                <div
                  v-else-if="unifiedItems[vi].type === 'hunkHeader'"
                  :data-vi="vi"
                  class="idea-unified-hunk"
                >
                  <span class="uh-range mono">
                    @@ -{{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.leftStartLine }},{{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.leftLineCount }} +{{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.rightStartLine }},{{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.rightLineCount }} @@
                  </span>
                  <span
                    class="uh-tag"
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
                            ? tr('新增', 'Added')
                            : tr('删除', 'Removed')
                    }}
                  </span>
                  <div class="idea-spacer" />
                  <template v-if="rightEditable">
                    <button
                      v-if="(unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk.leftLineCount > 0"
                      class="btn sm"
                      :disabled="computing"
                      :title="tr('将左侧内容应用到右侧（还原此块）', 'Apply Left to Right (Revert hunk)')"
                      @click.stop="applyHunkToRight((unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk)"
                    >
                      » {{ tr('应用左侧', 'Apply Left') }}
                    </button>
                    <button
                      v-else
                      class="btn sm"
                      :disabled="computing"
                      :title="tr('移除右侧新增块', 'Revert added lines on Right')"
                      @click.stop="applyHunkToRight((unifiedItems[vi] as Extract<UnifiedItem, { type: 'hunkHeader' }>).hunk)"
                    >
                      × {{ tr('撤销新增', 'Revert Add') }}
                    </button>
                  </template>
                </div>

                <!-- Unified Line Row -->
                <div
                  v-else
                  :data-vi="vi"
                  :data-row="(unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex"
                  class="idea-urow"
                  :class="[
                    `uk-${(unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.lineKind}`,
                    {
                      'with-blame': showBlame,
                      'no-ln': !showLineNumbers,
                      moved: (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.movedId != null,
                      'moved-flash':
                        flashMovedId !== null &&
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.movedId === flashMovedId,
                      active: activeRowIndex === (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex,
                      'find-match': matchedRowSet.has((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex),
                    },
                  ]"
                  @click="activeRowIndex = (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex"
                >
                  <div
                    v-if="showBlame"
                    class="idea-blame"
                    :class="{
                      empty:
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo == null ||
                        !blameMap.has((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo!),
                    }"
                    :style="
                      (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo != null &&
                      blameMap.has((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo!)
                        ? {
                            '--blame-bar': blameAccentColor(
                              blameMap.get((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo!)!.shortHash,
                            ),
                          }
                        : undefined
                    "
                    :title="
                      (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo != null &&
                      blameMap.has((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo!)
                        ? formatBlameTooltip(blameMap.get((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo!)!)
                        : ''
                    "
                    @click.stop="
                      (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo != null &&
                      blameMap.has((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo!)
                        ? (pinnedBlame = blameMap.get((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo!)!)
                        : null
                    "
                  >
                    <template
                      v-if="
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo != null &&
                        blameMap.has((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo!)
                      "
                    >
                      <span class="blame-sha">
                        {{ blameMap.get((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo!)!.shortHash }}
                      </span>
                      <span class="blame-author">
                        {{ blameMap.get((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo!)!.author }}
                      </span>
                      <span class="blame-date">
                        {{ formatBlameDate(blameMap.get((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo!)!.date) }}
                      </span>
                    </template>
                  </div>
                  <div v-if="showLineNumbers" class="idea-ln">
                    {{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.leftLineNo ?? '' }}
                  </div>
                  <div v-if="showLineNumbers" class="idea-ln">
                    {{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.rightLineNo ?? '' }}
                  </div>
                  <div
                    class="idea-uprefix"
                    :class="`pk-${(unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.lineKind}`"
                  >
                    {{ (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.prefix }}
                  </div>
                  <div
                    class="idea-ucode"
                    :class="{
                      editable: rightEditable && (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.side !== 'left',
                    }"
                    @dblclick.stop="
                      (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.side !== 'left'
                        ? startInlineEditRight((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row)
                        : undefined
                    "
                  >
                    <input
                      v-if="
                        (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.side !== 'left' &&
                        isEditingRight((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.row.rowIndex)
                      "
                      :ref="setInlineInputRef"
                      v-model="editingValue"
                      class="idea-inline-input"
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
                            'inline-u-rem': sp.changed && (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.lineKind === 'removed',
                            'inline-u-add': sp.changed && (unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.lineKind === 'added',
                          }"
                        >
                          <template v-for="(seg, gi) in splitSpanForFind(sp)" :key="gi">
                            <mark v-if="seg.matched" class="find-hl">{{ seg.text }}</mark>
                            <template v-else>{{ seg.text }}</template>
                          </template>
                        </span>
                      </template>
                      <span v-else v-html="renderHighlightedLine((unifiedItems[vi] as Extract<UnifiedItem, { type: 'line' }>).line.text)" />
                    </span>
                  </div>
                </div>
              </template>
            </template>
          </template>
        </div>

        <!-- Empty State -->
        <div v-else-if="!loading && !computing" class="empty-state">
          <Icon name="check" :size="32" style="color: var(--diff-green)" />
          <div>
            {{
              !leftText && !workingRightText
                ? tr('两侧文件内容均为空', 'Both sides are empty')
                : tr('内容完全一致，未发现差异', 'Files are identical — no differences')
            }}
          </div>
        </div>
      </div>

      <!-- Right-Edge Vertical Overview Diff Minimap (Aligned to Display Items) -->
      <div
        class="idea-minimap"
        :title="tr('点击快速跳转至对应差异或匹配位置', 'Click to jump to diff or search match')"
        @click="onMinimapClick"
      >
        <div
          class="minimap-viewport"
          :style="{ top: `${viewportThumb.topPct}%`, height: `${viewportThumb.heightPct}%` }"
        />
        <div
          v-for="mb in minimapHunkBlocks"
          :key="mb.key"
          class="mini-block"
          :class="`mk-${mb.kind}`"
          :style="{ top: `${mb.topPct}%`, height: `${mb.heightPct}%` }"
        />
        <div
          v-for="mm in minimapMatchPositions"
          :key="mm.key"
          class="mini-find-mark"
          :style="{ top: `${mm.topPct}%` }"
        />
      </div>
    </div>

    <!-- Synchronized Horizontal Scroll Track (when soft-wrap is off & lines are long) -->
    <div
      v-if="showHScrollBar"
      ref="hScrollBarRef"
      class="idea-hscroll-bar"
      :title="tr('横向滚动长行（也支持 Shift+滚轮）', 'Horizontal scroll for long lines (Shift+Wheel)')"
      @scroll.passive="onHScrollBar"
    >
      <div :style="{ width: `${hScrollContentWidth}px`, height: '1px' }" />
    </div>

    <!-- Pinned Blame Commit Details Bar -->
    <div v-if="pinnedBlame" class="idea-blame-detail">
      <span class="blame-dot" :style="{ background: blameAccentColor(pinnedBlame.shortHash) }" />
      <code class="blame-detail-sha">{{ pinnedBlame.shortHash }}</code>
      <span class="blame-detail-author">{{ pinnedBlame.author }}</span>
      <span class="blame-detail-date">{{ pinnedBlame.date }}</span>
      <span class="blame-detail-summary selectable">{{ pinnedBlame.summary }}</span>
      <button
        class="btn ghost sm"
        style="margin-left: auto"
        :aria-label="tr('关闭提交详情', 'Close blame details')"
        @click="pinnedBlame = null"
      >
        <Icon name="close" :size="12" />
      </button>
    </div>

    <!-- Compact Bottom Active-Line Character Diff Inspector -->
    <div v-if="activeRow" class="idea-line-inspector">
      <div class="li-bar">
        <span class="li-title">{{ tr('当前行对齐检视', 'Active Line Inspector') }}</span>
        <span class="li-pos">
          {{ tr('左行', 'L') }} {{ activeRow.leftLineNo ?? '-' }} · {{ tr('右行', 'R') }} {{ activeRow.rightLineNo ?? '-' }}
        </span>
        <span v-if="diffResult && diffResult.stats.totalHunks === 0" class="stat-pill green">
          {{ tr('内容一致', 'Identical') }}
        </span>
        <button
          v-if="activeRow.leftMovedId != null || activeRow.rightMovedId != null"
          class="btn sm moved-btn"
          @click="jumpActiveRowMovedPartner"
        >
          ⇄ {{ tr('跳转到移动位置', 'Go to moved block') }}
        </button>
        <div class="idea-spacer" />
        <button
          v-if="rightEditable && activeRow.kind !== 'equal'"
          class="btn sm"
          :disabled="computing"
          :title="tr('仅将当前选中行从左侧应用到右侧', 'Apply only active line from Left to Right')"
          @click="applySingleLineToRight(activeRow)"
        >
          » {{ tr('应用当前行 L→R', 'Apply Line L→R') }}
        </button>
      </div>
      <div class="li-row left">
        <span class="li-tag left">L</span>
        <code class="li-code selectable">
          <template v-if="activeRow.leftSpans">
            <span v-for="(sp, i) in activeRow.leftSpans" :key="i" :class="{ 'inline-mod-l': sp.changed }">{{ sp.text }}</span>
          </template>
          <template v-else>{{ activeRow.leftText ?? '' }}</template>
        </code>
      </div>
      <div class="li-row right">
        <span class="li-tag right">R</span>
        <code class="li-code selectable">
          <template v-if="activeRow.rightSpans">
            <span v-for="(sp, i) in activeRow.rightSpans" :key="i" :class="{ 'inline-mod-r': sp.changed }">{{ sp.text }}</span>
          </template>
          <template v-else>{{ activeRow.rightText ?? '' }}</template>
        </code>
      </div>
    </div>
  </div>
</template>

<style scoped>
.idea-pane {
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  min-height: 0;
  min-width: 0;
  overflow: hidden;
  background: var(--bg-panel);
  color: var(--text-primary);
}

.idea-toolbar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 5px;
  padding: 5px 8px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}

.idea-btn-group {
  display: inline-flex;
  align-items: center;
  gap: 2px;
}

.idea-counter-pill {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  height: 22px;
  padding: 0 7px;
  border-radius: 4px;
  background: var(--bg-input);
  border: 1px solid var(--border-subtle);
  color: var(--text-secondary);
  font-family: var(--font-mono);
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
}

.idea-counter-pill.hunk {
  min-width: 58px;
}

.idea-segmented {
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

.idea-ws-select {
  height: 22px;
  font-size: 11.2px;
  padding: 0 6px;
}

.mini-badge {
  display: inline-flex;
  align-items: center;
  padding: 0 4px;
  border-radius: 8px;
  background: var(--accent-soft);
  color: var(--accent);
  font-size: 10px;
  font-family: var(--font-mono);
}

.idea-spacer {
  flex: 1;
  min-width: 6px;
}

.idea-subbar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
  padding: 5px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11.8px;
  flex-shrink: 0;
}

.idea-subbar.find-bar {
  gap: 6px;
}

.idea-error-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 5px 10px;
  background: var(--diff-red-bg);
  color: var(--diff-red);
  border-bottom: 1px solid var(--border);
  font-size: 11.8px;
  flex-shrink: 0;
}

.rule-check,
.rule-select {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--text-primary);
  cursor: pointer;
}

/* Pane Headers */
.idea-pane-headers {
  display: grid;
  grid-template-columns: 50px minmax(0, 1fr) 44px 50px minmax(0, 1fr);
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
  padding-right: 14px;
}
.idea-pane-headers.with-blame {
  grid-template-columns: 50px minmax(0, 1fr) 44px 172px 50px minmax(0, 1fr);
}
.idea-pane-headers.no-ln {
  grid-template-columns: minmax(0, 1fr) 44px minmax(0, 1fr);
}
.idea-pane-headers.no-ln.with-blame {
  grid-template-columns: minmax(0, 1fr) 44px 172px minmax(0, 1fr);
}
.idea-pane-headers.unified {
  grid-template-columns: 1fr;
}

.pane-hdr {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  padding: 4px 10px;
  font-size: 11.5px;
}
.pane-hdr.left {
  grid-column: 1 / 3;
}
.idea-pane-headers.no-ln .pane-hdr.left {
  grid-column: 1 / 2;
}
.pane-hdr-mid {
  grid-column: 3 / 4;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--bg-gutter);
  border-left: 1px solid var(--border-subtle);
  border-right: 1px solid var(--border-subtle);
}
.idea-pane-headers.no-ln .pane-hdr-mid {
  grid-column: 2 / 3;
}
.pane-hdr.right {
  grid-column: 4 / -1;
}
.idea-pane-headers.no-ln .pane-hdr.right {
  grid-column: 3 / -1;
}

.mid-chip {
  font-family: var(--font-mono);
  font-size: 10.5px;
  font-weight: 600;
  color: var(--diff-blue);
}

.pane-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-primary);
  font-weight: 600;
}

.pane-meta {
  color: var(--text-muted);
  font-size: 11px;
  flex-shrink: 0;
}

.hdr-arrow {
  color: var(--text-muted);
  font-weight: 700;
  flex-shrink: 0;
}

.editable-badge {
  font-size: 10px;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 9px;
  background: var(--diff-green-bg);
  color: var(--diff-green);
  flex-shrink: 0;
}

.dirty-badge {
  font-size: 10.5px;
  font-weight: 600;
  color: var(--diff-amber);
  flex-shrink: 0;
}

.moved-stat-pill {
  font-size: 10.2px;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 9px;
  background: var(--diff-moved-bg, rgba(15, 159, 154, 0.13));
  color: var(--diff-moved, #0f9f9a);
  flex-shrink: 0;
}

.approx-pill {
  font-size: 10px;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 9px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  flex-shrink: 0;
}

.lang-chip {
  font-size: 10px;
  font-family: var(--font-mono);
  text-transform: uppercase;
  padding: 1px 5px;
  border-radius: 4px;
  background: var(--bg-elevated);
  color: var(--text-secondary);
  flex-shrink: 0;
}

.mono {
  font-family: var(--font-mono);
}

/* Main Stage */
.idea-stage {
  position: relative;
  flex: 1;
  min-height: 0;
  display: flex;
  overflow: hidden;
}

.idea-loading-overlay {
  position: absolute;
  inset: 0;
  z-index: 20;
  background: rgba(128, 138, 155, 0.14);
  backdrop-filter: blur(2px);
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  color: var(--text-primary);
  font-size: 12.5px;
}

.idea-spinner {
  width: 14px;
  height: 14px;
  border: 2px solid var(--border);
  border-top-color: var(--accent);
  border-radius: 50%;
  animation: idea-spin 0.7s linear infinite;
}

@keyframes idea-spin {
  to {
    transform: rotate(360deg);
  }
}

.idea-scroll {
  flex: 1;
  min-width: 0;
  overflow-y: auto;
  overflow-x: hidden;
  font-family: var(--font-mono);
  line-height: 1.52;
  background: var(--bg-panel);
  position: relative;
}

.idea-rows-wrap {
  position: relative;
  min-width: 100%;
}

.idea-vpad {
  width: 100%;
  pointer-events: none;
}

/* Horizontal Scroll Track */
.idea-hscroll-bar {
  height: 11px;
  overflow-x: auto;
  overflow-y: hidden;
  background: var(--bg-gutter);
  border-top: 1px solid var(--border-subtle);
  flex-shrink: 0;
}

/* Sticky Viewport SVG Bezier Connecting Ribbons */
.idea-ribbon-sticky {
  position: sticky;
  top: 0;
  left: 0;
  height: 0;
  width: 100%;
  overflow: visible;
  z-index: 2;
  pointer-events: none;
}

.idea-ribbon-svg {
  position: absolute;
  top: 0;
  display: block;
  overflow: hidden;
  pointer-events: none;
}

.ribbon-fill {
  stroke: none;
  transition: fill-opacity 0.12s ease;
}

.ribbon-edge {
  fill: none;
  stroke-width: 1;
  vector-effect: non-scaling-stroke;
}

.ribbon-group.rk-changed .ribbon-fill {
  fill: var(--diff-blue);
  fill-opacity: 0.16;
}
.ribbon-group.rk-changed .ribbon-edge {
  stroke: var(--diff-blue);
  stroke-opacity: 0.5;
}

.ribbon-group.rk-rightOnly .ribbon-fill {
  fill: var(--diff-green);
  fill-opacity: 0.17;
}
.ribbon-group.rk-rightOnly .ribbon-edge {
  stroke: var(--diff-green);
  stroke-opacity: 0.52;
}

.ribbon-group.rk-leftOnly .ribbon-fill {
  fill: var(--diff-red);
  fill-opacity: 0.15;
}
.ribbon-group.rk-leftOnly .ribbon-edge {
  stroke: var(--diff-red);
  stroke-opacity: 0.48;
}

.ribbon-group.rk-moved .ribbon-fill {
  fill: var(--diff-moved, #0f9f9a);
  fill-opacity: 0.18;
}
.ribbon-group.rk-moved .ribbon-edge {
  stroke: var(--diff-moved, #0f9f9a);
  stroke-opacity: 0.58;
}

.ribbon-group.hovered .ribbon-fill,
.ribbon-group.active .ribbon-fill {
  fill-opacity: 0.28;
}
.ribbon-group.hovered .ribbon-edge,
.ribbon-group.active .ribbon-edge {
  stroke-opacity: 0.85;
  stroke-width: 1.3;
}

/* Collapsed Unchanged Bar */
.idea-fold-bar {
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
.idea-fold-bar:hover,
.idea-fold-bar:focus-visible {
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
  font-size: 10.8px;
}

/* Side-by-Side Diff Row */
.idea-row {
  display: grid;
  grid-template-columns: 50px minmax(0, 1fr) 44px 50px minmax(0, 1fr);
  height: var(--idea-row-h, 21px);
  overflow: hidden;
  border-bottom: 1px solid transparent;
}
.idea-scroll.wrap .idea-row {
  height: auto;
  min-height: var(--idea-row-h, 21px);
  overflow: visible;
}
.idea-row.with-blame {
  grid-template-columns: 50px minmax(0, 1fr) 44px 172px 50px minmax(0, 1fr);
}
.idea-row.no-ln {
  grid-template-columns: minmax(0, 1fr) 44px minmax(0, 1fr);
}
.idea-row.no-ln.with-blame {
  grid-template-columns: minmax(0, 1fr) 44px 172px minmax(0, 1fr);
}
.idea-row.active {
  outline: 1px solid var(--accent);
  outline-offset: -1px;
}
.idea-row.find-match .idea-ln {
  box-shadow: inset 2px 0 0 var(--diff-amber);
}
.idea-row.moved-flash,
.idea-urow.moved-flash {
  box-shadow: inset 0 0 0 1px var(--diff-moved, #0f9f9a);
}

.idea-ln {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  padding: 0 7px 0 4px;
  color: var(--text-muted);
  background: var(--bg-gutter);
  border-right: 1px solid var(--border-subtle);
  font-size: 11px;
  user-select: none;
}

.idea-code {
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
.idea-scroll.wrap .idea-code,
.idea-scroll.wrap .idea-ucode {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  word-break: break-word;
  overflow: visible;
}
.idea-scroll.wrap .code-line-inner {
  display: inline;
}
.idea-code.empty {
  background: var(--hatch-bg);
}
.idea-code.editing {
  padding: 0 2px;
}

/* Semantic IDEA Row Colors */
.idea-row.sem-changed .idea-code.left:not(.empty),
.idea-row.sem-changed .idea-code.right:not(.empty) {
  background: var(--diff-blue-bg);
}
.idea-row.sem-rightOnly .idea-code.right:not(.empty) {
  background: var(--diff-green-bg);
}
.idea-row.sem-leftOnly .idea-code.left:not(.empty) {
  background: var(--diff-red-bg);
}
.idea-row.k-unimportant .idea-code {
  background: var(--diff-unimp-bg);
  color: var(--text-secondary);
}

/* Moved-block calm teal styling (overrides changed/added/deleted per side) */
.idea-row .idea-code.moved:not(.empty) {
  background: var(--diff-moved-bg, rgba(15, 159, 154, 0.12));
  box-shadow: inset 2px 0 0 var(--diff-moved, #0f9f9a);
}
.idea-urow.moved .idea-ucode,
.idea-urow.moved .idea-uprefix {
  background: var(--diff-moved-bg, rgba(15, 159, 154, 0.12));
}
.idea-urow.moved .idea-uprefix {
  color: var(--diff-moved, #0f9f9a);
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
  font-size: 10px;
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

/* Inline Word / Char Highlight Spans */
.inline-mod-l {
  background: rgba(59, 130, 246, 0.24);
  border-bottom: 1px solid var(--diff-blue);
  border-radius: 2px;
}
.inline-mod-r {
  background: rgba(59, 130, 246, 0.26);
  border-bottom: 1px solid var(--diff-blue);
  border-radius: 2px;
}
.inline-u-rem {
  background: var(--diff-red-inline);
  border-radius: 2px;
}
.inline-u-add {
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

/* Center 44px Divider Gutter */
.idea-mid {
  background: var(--bg-gutter);
  border-left: 1px solid var(--border-subtle);
  border-right: 1px solid var(--border-subtle);
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 2px;
}

.idea-hunk-btn {
  position: relative;
  z-index: 4;
  width: 19px;
  height: 17px;
  border: 1px solid var(--border);
  border-radius: 3px;
  background: var(--bg-elevated);
  color: var(--text-primary);
  font-size: 11px;
  font-weight: 700;
  line-height: 1;
  cursor: pointer;
  padding: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  opacity: 0.88;
  transition: opacity 0.12s ease, background 0.12s ease, border-color 0.12s ease, color 0.12s ease;
}
.idea-hunk-btn:disabled {
  opacity: 0.4;
  cursor: wait;
}
.idea-row:hover .idea-hunk-btn:not(:disabled),
.idea-row.hunk-hovered .idea-hunk-btn:not(:disabled) {
  opacity: 1;
}
.idea-hunk-btn.apply:hover:not(:disabled) {
  background: var(--diff-blue-bg);
  border-color: var(--diff-blue);
  color: var(--diff-blue);
}
.idea-hunk-btn.revert:hover:not(:disabled) {
  background: var(--diff-red-bg);
  border-color: var(--diff-red);
  color: var(--diff-red);
}

.idea-hunk-dot {
  position: relative;
  z-index: 4;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  opacity: 0.7;
}
.idea-hunk-dot.dk-changed {
  background: var(--diff-blue);
}
.idea-hunk-dot.dk-rightOnly {
  background: var(--diff-green);
}
.idea-hunk-dot.dk-leftOnly {
  background: var(--diff-red);
}
.idea-hunk-dot.dk-moved {
  background: var(--diff-moved, #0f9f9a);
}

/* IDEA Git Blame Gutter */
.idea-blame {
  display: flex;
  align-items: center;
  gap: 5px;
  padding: 0 6px 0 7px;
  background: var(--bg-gutter);
  border-right: 1px solid var(--border-subtle);
  border-left: 3px solid var(--blame-bar, transparent);
  font-family: var(--font-ui);
  font-size: 10.6px;
  color: var(--text-secondary);
  overflow: hidden;
  white-space: nowrap;
  user-select: none;
  cursor: pointer;
}
.idea-blame.empty {
  border-left-color: transparent;
  cursor: default;
}
.idea-blame.cont {
  opacity: 0.55;
}
.idea-blame:not(.empty):hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.blame-sha {
  font-family: var(--font-mono);
  font-size: 10px;
  color: var(--accent);
  flex-shrink: 0;
}
.blame-author {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.blame-date {
  font-family: var(--font-mono);
  font-size: 10px;
  color: var(--text-muted);
  flex-shrink: 0;
}

/* Inline Editor */
.idea-inline-input {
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

/* Unified Inline View */
.idea-unified-hunk {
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
.uh-range {
  color: var(--diff-blue);
  font-weight: 600;
}
.uh-tag {
  font-size: 10px;
  font-weight: 600;
  padding: 0 6px;
  border-radius: 8px;
}
.uh-tag.dk-changed {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.uh-tag.dk-rightOnly {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.uh-tag.dk-leftOnly {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.uh-tag.dk-moved {
  background: var(--diff-moved-bg, rgba(15, 159, 154, 0.14));
  color: var(--diff-moved, #0f9f9a);
}

.idea-urow {
  display: grid;
  grid-template-columns: 46px 46px 22px minmax(0, 1fr);
  height: var(--idea-row-h, 21px);
  overflow: hidden;
  border-bottom: 1px solid transparent;
}
.idea-scroll.wrap .idea-urow {
  height: auto;
  min-height: var(--idea-row-h, 21px);
  overflow: visible;
}
.idea-urow.with-blame {
  grid-template-columns: 172px 46px 46px 22px minmax(0, 1fr);
}
.idea-urow.no-ln {
  grid-template-columns: 22px minmax(0, 1fr);
}
.idea-urow.no-ln.with-blame {
  grid-template-columns: 172px 22px minmax(0, 1fr);
}
.idea-urow.active {
  outline: 1px solid var(--accent);
  outline-offset: -1px;
}
.idea-urow.uk-removed .idea-ucode,
.idea-urow.uk-removed .idea-uprefix {
  background: var(--diff-red-bg);
}
.idea-urow.uk-added .idea-ucode,
.idea-urow.uk-added .idea-uprefix {
  background: var(--diff-green-bg);
}
.idea-urow.uk-unimportant .idea-ucode {
  background: var(--diff-unimp-bg);
  color: var(--text-secondary);
}

.idea-uprefix {
  display: flex;
  align-items: center;
  justify-content: center;
  font-weight: 700;
  user-select: none;
  color: var(--text-muted);
}
.idea-uprefix.pk-removed {
  color: var(--diff-red);
}
.idea-uprefix.pk-added {
  color: var(--diff-green);
}
.idea-ucode {
  padding: 0 8px;
  white-space: pre;
  overflow: hidden;
  user-select: text;
}

/* Right-Edge Vertical Overview Diff Minimap */
.idea-minimap {
  width: 14px;
  background: var(--bg-gutter);
  border-left: 1px solid var(--border);
  position: relative;
  cursor: pointer;
  flex-shrink: 0;
  overflow: hidden;
}
.minimap-viewport {
  position: absolute;
  left: 0;
  right: 0;
  background: rgba(148, 163, 184, 0.18);
  border-top: 1px solid rgba(148, 163, 184, 0.35);
  border-bottom: 1px solid rgba(148, 163, 184, 0.35);
  pointer-events: none;
}
.mini-block {
  position: absolute;
  left: 2px;
  right: 2px;
  border-radius: 1px;
  pointer-events: none;
}
.mini-block.mk-changed {
  background: var(--diff-blue);
}
.mini-block.mk-rightOnly {
  background: var(--diff-green);
}
.mini-block.mk-leftOnly {
  background: var(--diff-red);
}
.mini-block.mk-moved {
  background: var(--diff-moved, #0f9f9a);
}
.mini-find-mark {
  position: absolute;
  left: 1px;
  right: 1px;
  height: 3px;
  border-radius: 1px;
  background: var(--diff-amber);
  pointer-events: none;
}

/* Pinned Blame Detail Bar */
.idea-blame-detail {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px 10px;
  background: var(--bg-elevated);
  border-top: 1px solid var(--border);
  font-size: 11.5px;
  flex-shrink: 0;
}
.blame-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  flex-shrink: 0;
}
.blame-detail-sha {
  font-family: var(--font-mono);
  color: var(--accent);
  font-weight: 600;
}
.blame-detail-author {
  font-weight: 600;
  color: var(--text-primary);
}
.blame-detail-date {
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 11px;
}
.blame-detail-summary {
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* Compact Bottom Active-Line Character Diff Inspector */
.idea-line-inspector {
  border-top: 1px solid var(--border);
  background: var(--bg-surface);
  flex-shrink: 0;
}
.li-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 2px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11px;
}
.li-title {
  font-weight: 600;
  color: var(--text-secondary);
}
.li-pos {
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 10.8px;
}
.li-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 1px 10px;
  font-family: var(--font-mono);
  font-size: 11.8px;
  white-space: pre;
  overflow-x: auto;
}
.li-row.left {
  border-bottom: 1px solid var(--border-subtle);
}
.li-tag {
  font-size: 9.8px;
  font-weight: 700;
  padding: 0 5px;
  border-radius: 3px;
  flex-shrink: 0;
}
.li-tag.left {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.li-tag.right {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.li-code {
  flex: 1;
}
</style>
