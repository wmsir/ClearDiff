<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { diffTexts } from '../api/ipc';
import type {
  AlignedDiffRow,
  DiffHunkSummary,
  DiffRowKind,
  InlineSpan,
  TextDiffOptions,
  TextDiffResult,
  WhitespaceRule,
} from '../api/types';
import { detectLanguage, escapeHtml, highlightCodeLine } from '../utils/format';

export interface IdeaBlameLine {
  lineNo: number;
  hash?: string;
  shortHash: string;
  author: string;
  date: string;
  summary: string;
}

type ExtendedDiffOptions = TextDiffOptions & {
  wordLevelInline?: boolean;
  ignoreNumbers?: boolean;
};

type ViewMode = 'sideBySide' | 'unified';

type DisplayItem =
  | { type: 'row'; row: AlignedDiffRow }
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
  row: AlignedDiffRow;
  hunk?: DiffHunkSummary | null;
  hunkKind: DiffRowKind;
  lineKind: 'equal' | 'unimportant' | 'removed' | 'added';
  prefix: ' ' | '-' | '+';
  leftLineNo: number | null;
  rightLineNo: number | null;
  text: string;
  spans: InlineSpan[] | null;
  side: 'left' | 'right' | 'both';
}

type UnifiedItem =
  | { type: 'fold'; id: string; startRow: number; endRow: number; count: number; leftRange: string; rightRange: string }
  | { type: 'hunkHeader'; hunk: DiffHunkSummary }
  | { type: 'line'; line: UnifiedDisplayLine };

interface RibbonPath {
  hunkId: number;
  kind: DiffRowKind;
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

const CONTEXT_LINES = 3;
const MIN_FOLD_LINES = 4;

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
    fileIndex?: number;
    totalFiles?: number;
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
    fileIndex: undefined,
    totalFiles: undefined,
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
}>();

const rootRef = ref<HTMLElement | null>(null);
const scrollContainer = ref<HTMLElement | null>(null);
const findInputRef = ref<HTMLInputElement | null>(null);

// Local working copy of right text to keep undo/redo responsive even before parent echoes back
const workingRightText = ref<string>(props.rightText);
const undoStack = ref<string[]>([]);
const redoStack = ref<string[]>([]);
let lastEmittedRight: string | null = null;

// View & Diff Controls
const viewMode = ref<ViewMode>('sideBySide');
const collapseUnchanged = ref(false);
const expandedFolds = ref<Set<string>>(new Set());
const showRulesBar = ref(false);
const showFindBar = ref(false);
const wordWrap = ref(false);
const showWhitespace = ref(false);
const findQuery = ref('');
const findCaseSensitive = ref(false);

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
});

const diffResult = ref<TextDiffResult | null>(null);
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
const ribbons = ref<RibbonPath[]>([]);
const viewportThumb = ref({ topPct: 0, heightPct: 100 });

let rowElMap = new Map<number, HTMLElement>();
let firstMidEl: HTMLElement | null = null;
let ribbonRafId: number | null = null;
let resizeObserver: ResizeObserver | null = null;
let diffSeq = 0;

// ---------- Language & Metadata ----------

function inferLanguage(hint: string, content: string): string {
  if (props.language && props.language !== 'plaintext') return props.language;
  const cleanHint = hint.includes(':') ? (hint.split(':').pop() ?? hint).trim() : hint.trim();
  const fromHint = cleanHint ? detectLanguage(cleanHint) : 'plaintext';
  if (fromHint !== 'plaintext') return fromHint;
  const trimmed = content.trim();
  if (
    (trimmed.startsWith('{') && trimmed.endsWith('}')) ||
    (trimmed.startsWith('[') && trimmed.endsWith(']'))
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

const leftLineCount = computed(() => (props.leftText === '' ? 0 : props.leftText.split('\n').length));
const rightLineCount = computed(() =>
  workingRightText.value === '' ? 0 : workingRightText.value.split('\n').length,
);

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
  try {
    const opts: ExtendedDiffOptions = { ...diffOptions.value };
    const res = await diffTexts(props.leftText, workingRightText.value, opts);
    if (seq !== diffSeq) return;
    diffResult.value = res;
    if (activeRowIndex.value >= res.rows.length) {
      activeRowIndex.value = Math.max(0, res.rows.length - 1);
    }
    if (activeHunkIdx.value >= res.hunks.length) {
      activeHunkIdx.value = res.hunks.length > 0 ? res.hunks.length - 1 : -1;
    }
    await nextTick();
    rebuildRowElMap();
    scheduleRibbonUpdate();
  } catch {
    // Keep previous state safely if transient diff error occurs
  } finally {
    if (seq === diffSeq) computing.value = false;
  }
}

watch(
  () => props.rightText,
  (val) => {
    if (lastEmittedRight !== null && val === lastEmittedRight) {
      lastEmittedRight = null;
      return;
    }
    workingRightText.value = val;
    undoStack.value = [];
    redoStack.value = [];
    cancelInlineEdit();
    void computeDiff();
  },
);

watch(
  () => [props.leftText, props.leftLabel, props.rightLabel],
  () => {
    expandedFolds.value = new Set();
    activeRowIndex.value = 0;
    activeHunkIdx.value = -1;
    pinnedBlame.value = null;
    cancelInlineEdit();
    void computeDiff().then(() => {
      if (scrollContainer.value) {
        scrollContainer.value.scrollTop = 0;
      }
      scheduleRibbonUpdate();
    });
  },
);

watch([viewMode, collapseUnchanged, wordWrap, () => props.showBlame, () => props.fontSize], async () => {
  await nextTick();
  rebuildRowElMap();
  scheduleRibbonUpdate();
});

// ---------- Hunk Lookups & Folding ----------

const hunkById = computed<Map<number, DiffHunkSummary>>(() => {
  const map = new Map<number, DiffHunkSummary>();
  for (const h of diffResult.value?.hunks ?? []) {
    map.set(h.id, h);
  }
  return map;
});

const hunkStartRowMap = computed<Map<number, DiffHunkSummary>>(() => {
  const map = new Map<number, DiffHunkSummary>();
  for (const h of diffResult.value?.hunks ?? []) {
    map.set(h.startRow, h);
  }
  return map;
});

function rowSemanticKind(row: AlignedDiffRow): DiffRowKind {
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
        },
      });
      idx++;
      continue;
    }

    // Collect full hunk block so all '-' lines appear before '+' lines
    const hId = row.hunkId;
    const hunk = hunkById.value.get(hId) ?? null;
    const hunkRows: AlignedDiffRow[] = [];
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
          },
        });
      }
    }
  }
  return out;
});

function expandFold(id: string) {
  const next = new Set(expandedFolds.value);
  next.add(id);
  expandedFolds.value = next;
  void nextTick(() => {
    rebuildRowElMap();
    scheduleRibbonUpdate();
  });
}

function toggleCollapseUnchanged() {
  collapseUnchanged.value = !collapseUnchanged.value;
  if (collapseUnchanged.value) {
    expandedFolds.value = new Set();
  }
  void nextTick(() => {
    rebuildRowElMap();
    scheduleRibbonUpdate();
  });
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

// ---------- SVG Bezier Connecting Ribbons ----------

function rebuildRowElMap() {
  rowElMap = new Map<number, HTMLElement>();
  firstMidEl = null;
  const sc = scrollContainer.value;
  if (!sc || viewMode.value !== 'sideBySide') return;
  const rowEls = sc.querySelectorAll<HTMLElement>('[data-row]');
  for (const el of rowEls) {
    const idx = Number(el.dataset.row);
    if (Number.isFinite(idx)) {
      rowElMap.set(idx, el);
    }
  }
  firstMidEl = sc.querySelector<HTMLElement>('.idea-mid');
}

function updateRibbonsNow() {
  ribbonRafId = null;
  const sc = scrollContainer.value;
  if (!sc) return;

  // Update overview minimap viewport indicator
  if (sc.scrollHeight > 0) {
    const topPct = (sc.scrollTop / sc.scrollHeight) * 100;
    const heightPct = Math.max(4, Math.min(100, (sc.clientHeight / sc.scrollHeight) * 100));
    viewportThumb.value = { topPct, heightPct };
  }

  if (viewMode.value !== 'sideBySide' || !diffResult.value) {
    ribbons.value = [];
    return;
  }

  if (!firstMidEl || !firstMidEl.isConnected) {
    rebuildRowElMap();
  }
  if (!firstMidEl) {
    ribbons.value = [];
    return;
  }

  const scRect = sc.getBoundingClientRect();
  const midRect = firstMidEl.getBoundingClientRect();
  const w = Math.max(1, Math.round(midRect.width));
  const vh = Math.max(1, sc.clientHeight);
  ribbonBox.value = {
    left: midRect.left - scRect.left,
    width: w,
    height: vh,
  };

  const rows = diffResult.value.rows;
  const hunks = diffResult.value.hunks;
  const out: RibbonPath[] = [];
  const activeHunk = activeHunkIdx.value >= 0 ? hunks[activeHunkIdx.value]?.id ?? -1 : -1;

  for (const h of hunks) {
    let lFirstIdx = -1;
    let lLastIdx = -1;
    let rFirstIdx = -1;
    let rLastIdx = -1;

    for (let ri = h.startRow; ri <= h.endRow && ri < rows.length; ri++) {
      const r = rows[ri];
      if (r.leftText != null) {
        if (lFirstIdx < 0) lFirstIdx = ri;
        lLastIdx = ri;
      }
      if (r.rightText != null) {
        if (rFirstIdx < 0) rFirstIdx = ri;
        rLastIdx = ri;
      }
    }

    const startEl = rowElMap.get(h.startRow);
    if (!startEl) continue;

    let ly1 = 0;
    let ly2 = 0;
    let ry1 = 0;
    let ry2 = 0;

    if (lFirstIdx >= 0) {
      const el1 = rowElMap.get(lFirstIdx);
      const el2 = rowElMap.get(lLastIdx);
      if (!el1 || !el2) continue;
      ly1 = el1.getBoundingClientRect().top - scRect.top;
      ly2 = el2.getBoundingClientRect().bottom - scRect.top;
    }

    if (rFirstIdx >= 0) {
      const el1 = rowElMap.get(rFirstIdx);
      const el2 = rowElMap.get(rLastIdx);
      if (!el1 || !el2) continue;
      ry1 = el1.getBoundingClientRect().top - scRect.top;
      ry2 = el2.getBoundingClientRect().bottom - scRect.top;
    }

    if (lFirstIdx < 0 && rFirstIdx >= 0) {
      // Pure insertion on right -> crisp 2px pinch on left edge at top of insertion
      ly1 = ry1;
      ly2 = ry1 + 2;
    } else if (rFirstIdx < 0 && lFirstIdx >= 0) {
      // Pure deletion on left -> crisp 2px pinch on right edge at top of deletion
      ry1 = ly1;
      ry2 = ly1 + 2;
    } else if (lFirstIdx < 0 && rFirstIdx < 0) {
      continue;
    }

    if (Math.max(ly2, ry2) < -24 || Math.min(ly1, ry1) > vh + 24) {
      continue;
    }

    const cx1 = +(w * 0.44).toFixed(2);
    const cx2 = +(w * 0.56).toFixed(2);
    const yL1 = +ly1.toFixed(2);
    const yL2 = +ly2.toFixed(2);
    const yR1 = +ry1.toFixed(2);
    const yR2 = +ry2.toFixed(2);

    const topPath = `M 0 ${yL1} C ${cx1} ${yL1}, ${cx2} ${yR1}, ${w} ${yR1}`;
    const bottomPath = `M 0 ${yL2} C ${cx1} ${yL2}, ${cx2} ${yR2}, ${w} ${yR2}`;
    const fillPath = `${topPath} L ${w} ${yR2} C ${cx2} ${yR2}, ${cx1} ${yL2}, 0 ${yL2} Z`;

    out.push({
      hunkId: h.id,
      kind: h.kind,
      fillPath,
      topPath,
      bottomPath,
      active: h.id === activeHunk,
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
  scheduleRibbonUpdate();
}

// ---------- Editable Working Tree Hunk Apply / Revert / Inline Edit ----------

function commitRightChange(nextText: string) {
  if (!props.rightEditable || nextText === workingRightText.value) return;
  undoStack.value.push(workingRightText.value);
  if (undoStack.value.length > 60) undoStack.value.shift();
  redoStack.value = [];
  workingRightText.value = nextText;
  lastEmittedRight = nextText;
  emit('update:rightText', nextText);
  void computeDiff();
}

function applyHunkToRight(hunk: DiffHunkSummary) {
  if (!props.rightEditable) return;
  cancelInlineEdit();
  const lLines = props.leftText === '' ? [] : props.leftText.split('\n');
  const rLines = workingRightText.value === '' ? [] : workingRightText.value.split('\n');
  const lStart = Math.max(0, hunk.leftStartLine - 1);
  const rStart = Math.max(0, hunk.rightStartLine - 1);
  const srcSlice = lLines.slice(lStart, lStart + hunk.leftLineCount);
  rLines.splice(rStart, hunk.rightLineCount, ...srcSlice);
  commitRightChange(rLines.join('\n'));
}

function revertRightHunk(hunk: DiffHunkSummary) {
  // Reverts this working-tree hunk back to match Left (deletes rightOnly additions, restores leftOnly deletions, or reverts changed lines)
  applyHunkToRight(hunk);
}

function findRightInsertIndex(rowIndex: number): number {
  const rows = diffResult.value?.rows ?? [];
  for (let i = rowIndex - 1; i >= 0; i--) {
    const ln = rows[i].rightLineNo;
    if (ln != null) return ln;
  }
  return 0;
}

function applySingleLineToRight(row: AlignedDiffRow) {
  if (!props.rightEditable || row.kind === 'equal') return;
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
  if (!props.rightEditable) return;
  const prev = undoStack.value.pop();
  if (prev === undefined) return;
  redoStack.value.push(workingRightText.value);
  workingRightText.value = prev;
  lastEmittedRight = prev;
  emit('update:rightText', prev);
  void computeDiff();
}

function redoRight() {
  if (!props.rightEditable) return;
  const next = redoStack.value.pop();
  if (next === undefined) return;
  undoStack.value.push(workingRightText.value);
  workingRightText.value = next;
  lastEmittedRight = next;
  emit('update:rightText', next);
  void computeDiff();
}

function isEditingRight(rowIndex: number): boolean {
  return editingCell.value !== null && editingCell.value.rowIndex === rowIndex;
}

function startInlineEditRight(row: AlignedDiffRow) {
  if (!props.rightEditable) return;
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

// ---------- Find & Highlighting ----------

const activeRow = computed<AlignedDiffRow | null>(() => {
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

function rowMatchesFind(r: AlignedDiffRow, q: string): boolean {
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

const trimmedFindQuery = computed(() => findQuery.value.trim());

const matchedRowSet = computed<Set<number>>(() => {
  const q = trimmedFindQuery.value;
  const set = new Set<number>();
  if (!q || !diffResult.value) return set;
  for (const r of diffResult.value.rows) {
    if (rowMatchesFind(r, q)) set.add(r.rowIndex);
  }
  return set;
});

const totalMatchCount = computed<number>(() => {
  const q = trimmedFindQuery.value;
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

const minimapMatchRows = computed<number[]>(() => {
  const all = Array.from(matchedRowSet.value);
  const maxMarkers = 260;
  if (all.length <= maxMarkers) return all;
  const step = all.length / maxMarkers;
  const sampled: number[] = [];
  for (let i = 0; i < maxMarkers; i++) {
    sampled.push(all[Math.floor(i * step)]);
  }
  return sampled;
});

function formatDisplayText(s: string): string {
  if (!showWhitespace.value) return s;
  return s.replace(/ /g, '·').replace(/\t/g, '→   ');
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function renderHighlightedLine(text: string): string {
  const display = formatDisplayText(text);
  const rawQuery = trimmedFindQuery.value;
  if (!rawQuery) {
    return highlightCodeLine(display, resolvedLanguage.value);
  }
  const displayQuery = formatDisplayText(rawQuery);
  const flags = findCaseSensitive.value ? 'g' : 'gi';
  const re = new RegExp(escapeRegExp(displayQuery), flags);
  if (/[&<>"']/.test(displayQuery)) {
    let result = '';
    let lastIndex = 0;
    let m: RegExpExecArray | null;
    while ((m = re.exec(display)) !== null) {
      result += escapeHtml(display.slice(lastIndex, m.index));
      result += `<mark class="find-hl">${escapeHtml(m[0])}</mark>`;
      lastIndex = m.index + m[0].length;
      if (m[0].length === 0) break;
    }
    result += escapeHtml(display.slice(lastIndex));
    return result;
  }

  const syntaxHtml = highlightCodeLine(display, resolvedLanguage.value);
  return syntaxHtml
    .split(/(<[^>]+>|&(?:amp|lt|gt|quot|#39);)/g)
    .map((seg) => {
      if (!seg || seg.startsWith('<') || seg.startsWith('&')) return seg;
      return seg.replace(re, '<mark class="find-hl">$&</mark>');
    })
    .join('');
}

function splitSpanForFind(span: InlineSpan): HighlightSegment[] {
  const display = formatDisplayText(span.text);
  const rawQuery = trimmedFindQuery.value;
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

// ---------- Navigation: Seamless F7/Shift+F7, Minimap, Find ----------

function jumpToRow(rowIndex: number) {
  activeRowIndex.value = rowIndex;
  const expanded = expandFoldContaining(rowIndex);
  const scrollNow = () => {
    const el = scrollContainer.value?.querySelector(`[data-row="${rowIndex}"]`) as HTMLElement | null;
    if (el) {
      el.scrollIntoView({ block: 'center', behavior: 'smooth' });
    }
    scheduleRibbonUpdate();
  };
  if (expanded) {
    void nextTick(() => {
      rebuildRowElMap();
      scrollNow();
    });
  } else {
    scrollNow();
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
  if (!diffResult.value || diffResult.value.rows.length === 0) return;
  const rect = (ev.currentTarget as HTMLElement).getBoundingClientRect();
  const ratio = Math.max(0, Math.min(1, (ev.clientY - rect.top) / rect.height));
  const idx = Math.floor(ratio * (diffResult.value.rows.length - 1));
  jumpToRow(idx);
}

function openFindBar() {
  showFindBar.value = true;
  void nextTick(() => {
    findInputRef.value?.focus();
    findInputRef.value?.select();
  });
}

function findStep(step: 1 | -1) {
  const q = trimmedFindQuery.value;
  if (!q || !diffResult.value || diffResult.value.rows.length === 0) return;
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

function onWhitespaceChange(ev: Event) {
  diffOptions.value.whitespace = (ev.target as HTMLSelectElement).value as WhitespaceRule;
  void computeDiff();
}

function toggleWordLevel(wordLevel: boolean) {
  if (diffOptions.value.wordLevelInline === wordLevel) return;
  diffOptions.value.wordLevelInline = wordLevel;
  void computeDiff();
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

  const activeEl = document.activeElement;
  const inForeignInput =
    activeEl &&
    (activeEl.tagName === 'INPUT' || activeEl.tagName === 'TEXTAREA' || activeEl.tagName === 'SELECT') &&
    !rootRef.value.contains(activeEl);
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
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'f') {
    ev.preventDefault();
    openFindBar();
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 's') {
    if (props.rightEditable) {
      ev.preventDefault();
      emit('save-right');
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
  if (typeof ResizeObserver !== 'undefined' && scrollContainer.value) {
    resizeObserver = new ResizeObserver(() => {
      rebuildRowElMap();
      scheduleRibbonUpdate();
    });
    resizeObserver.observe(scrollContainer.value);
  }
  void computeDiff();
});

onBeforeUnmount(() => {
  window.removeEventListener('keydown', handleKeydown);
  if (ribbonRafId != null) window.cancelAnimationFrame(ribbonRafId);
  resizeObserver?.disconnect();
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
          title="上一个文件 (Alt+Left)"
          @click="emit('prev-file')"
        >
          <Icon name="arrowLeft" :size="13" />
        </button>
        <span class="idea-counter-pill" title="当前文件序号 / 变更总数">{{ fileCounterLabel }}</span>
        <button
          class="btn sm"
          :disabled="!canNextFile"
          title="下一个文件 (Alt+Right)"
          @click="emit('next-file')"
        >
          <Icon name="arrowRight" :size="13" />
        </button>
      </div>

      <!-- Hunk Navigation (Shift+F7 / F7) -->
      <div class="idea-btn-group">
        <button class="btn sm" title="上一处差异 (Shift+F7，首块可自动切至上一文件)" @click="jumpHunk(-1)">
          <Icon name="arrowUp" :size="13" />
        </button>
        <span class="idea-counter-pill hunk" title="当前差异块 / 差异块总数">
          <template v-if="diffResult && diffResult.hunks.length > 0">
            {{ activeHunkIdx >= 0 ? activeHunkIdx + 1 : 0 }}/{{ diffResult.hunks.length }} 差异
          </template>
          <template v-else>0 差异</template>
        </span>
        <button class="btn sm" title="下一处差异 (F7，末块可自动切至下一文件)" @click="jumpHunk(1)">
          <Icon name="arrowDown" :size="13" />
        </button>
      </div>

      <div class="toolbar-sep" />

      <!-- Side-by-Side vs Unified Segmented Switcher -->
      <div class="idea-segmented" role="group" aria-label="视图模式">
        <button
          class="seg-btn"
          :class="{ active: viewMode === 'sideBySide' }"
          title="左右并排对比视图（带 IDEA 贝塞尔连线）"
          @click="viewMode = 'sideBySide'"
        >
          并排
        </button>
        <button
          class="seg-btn"
          :class="{ active: viewMode === 'unified' }"
          title="统一内联差异视图 (Unified Inline)"
          @click="viewMode = 'unified'"
        >
          统一
        </button>
      </div>

      <!-- Collapse Unchanged Fragments -->
      <button
        class="btn sm"
        :class="{ active: collapseUnchanged }"
        title="折叠未变更代码片段（每个差异块保留上下 ±3 行上下文）"
        @click="toggleCollapseUnchanged"
      >
        ⋯ 折叠未变更
        <span v-if="collapseUnchanged && collapsedLineTotal > 0" class="mini-badge">{{ collapsedLineTotal }}</span>
      </button>

      <!-- Whitespace Quick Selector -->
      <select
        :value="diffOptions.whitespace"
        class="select idea-ws-select"
        title="空白字符比较策略"
        @change="onWhitespaceChange"
      >
        <option value="exact">空白: 严格</option>
        <option value="ignoreLeading">忽略行首空白</option>
        <option value="ignoreTrailing">忽略行尾空白</option>
        <option value="ignoreChanges">忽略空白变化</option>
        <option value="ignoreAll">忽略全部空白</option>
      </select>

      <!-- Word vs Char Inline Diff -->
      <div class="idea-segmented" role="group" aria-label="内联高亮粒度">
        <button
          class="seg-btn"
          :class="{ active: !!diffOptions.wordLevelInline }"
          title="词级内联差异高亮 (Word)"
          @click="toggleWordLevel(true)"
        >
          词级
        </button>
        <button
          class="seg-btn"
          :class="{ active: !diffOptions.wordLevelInline }"
          title="字符级内联差异高亮 (Char)"
          @click="toggleWordLevel(false)"
        >
          字符
        </button>
      </div>

      <!-- Rules Bar Toggle -->
      <button
        class="btn sm"
        :class="{ active: showRulesBar }"
        title="展开更多 IDEA Diff 忽略规则（大小写 / 空行 / 数字 / 注释 / 算法）"
        @click="showRulesBar = !showRulesBar"
      >
        <Icon name="sliders" :size="13" /> 规则
      </button>

      <!-- Soft Wrap & Whitespace Symbols -->
      <button
        class="btn sm"
        :class="{ active: wordWrap }"
        title="软换行 (Soft Wrap)"
        @click="wordWrap = !wordWrap"
      >
        ↩ 换行
      </button>
      <button
        class="btn sm"
        :class="{ active: showWhitespace }"
        title="显示空格与制表符 (¶)"
        @click="showWhitespace = !showWhitespace"
      >
        ¶
      </button>
      <button
        class="btn sm"
        :class="{ active: showFindBar }"
        title="查找代码 (Ctrl+F)"
        @click="showFindBar ? (showFindBar = false) : openFindBar()"
      >
        <Icon name="search" :size="13" />
      </button>

      <div class="idea-spacer" />

      <!-- Right-side VCS & Edit Actions -->
      <button
        class="btn sm"
        :class="{ active: showBlame }"
        title="切换 Git Blame / 逐行提交注解槽"
        @click="emit('toggle-blame')"
      >
        Blame
      </button>
      <button
        class="btn sm"
        :class="{ active: showHistory }"
        title="切换当前文件提交历史抽屉"
        @click="emit('toggle-history')"
      >
        历史
      </button>

      <template v-if="rightEditable">
        <div class="toolbar-sep" />
        <button
          class="btn sm"
          :disabled="undoStack.length === 0"
          title="撤销右侧修改"
          @click="undoRight"
        >
          ↶
        </button>
        <button
          class="btn sm"
          :disabled="redoStack.length === 0"
          title="重做右侧修改"
          @click="redoRight"
        >
          ↷
        </button>
        <button
          class="btn sm"
          :class="{ primary: rightDirty }"
          :disabled="!rightDirty"
          title="保存右侧工作区文件 (Ctrl+S)"
          @click="emit('save-right')"
        >
          <Icon name="save" :size="13" /> 保存<span v-if="rightDirty">*</span>
        </button>
      </template>

      <button
        class="btn sm ghost"
        title="在独立文本对比标签页中打开"
        @click="emit('open-external')"
      >
        <Icon name="textCompare" :size="13" /> 独立标签
      </button>
    </div>

    <!-- Collapsible IDEA Diff Rules Strip -->
    <div v-if="showRulesBar" class="idea-subbar">
      <label class="rule-check">
        <input v-model="diffOptions.ignoreCase" type="checkbox" @change="computeDiff" />
        忽略大小写
      </label>
      <label class="rule-check">
        <input v-model="diffOptions.ignoreBlankLines" type="checkbox" @change="computeDiff" />
        忽略空行
      </label>
      <label class="rule-check">
        <input v-model="diffOptions.ignoreNumbers" type="checkbox" @change="computeDiff" />
        忽略数字
      </label>
      <label class="rule-check">
        <input v-model="diffOptions.ignoreComments" type="checkbox" @change="computeDiff" />
        忽略注释
      </label>
      <label class="rule-check">
        <input v-model="diffOptions.ignoreLineEndings" type="checkbox" @change="computeDiff" />
        忽略换行符
      </label>
      <label class="rule-select">
        算法:
        <select v-model="diffOptions.algorithm" class="select" @change="computeDiff">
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
        placeholder="查找代码 (Enter 下一个 / Shift+Enter 上一个)..."
        @keydown.enter.prevent="findStep($event.shiftKey ? -1 : 1)"
        @keydown.escape.prevent="showFindBar = false"
      />
      <button
        class="btn sm"
        :class="{ active: findCaseSensitive }"
        title="区分大小写"
        @click="findCaseSensitive = !findCaseSensitive"
      >
        Aa
      </button>
      <span
        v-if="trimmedFindQuery"
        class="stat-pill"
        :class="totalMatchCount > 0 ? 'amber' : 'red'"
        :title="`匹配分布在 ${matchedRowSet.size} 行`"
      >
        {{ totalMatchCount }} 处匹配
      </span>
      <button class="btn sm" :disabled="totalMatchCount === 0" title="上一个 (Shift+Enter)" @click="findStep(-1)">
        上一个
      </button>
      <button class="btn sm" :disabled="totalMatchCount === 0" title="下一个 (Enter)" @click="findStep(1)">
        下一个
      </button>
      <button class="btn ghost sm" style="margin-left: auto" title="关闭查找 (Esc)" @click="showFindBar = false">
        <Icon name="close" :size="13" />
      </button>
    </div>

    <!-- Side-by-Side / Unified Pane Header Strip -->
    <div class="idea-pane-headers" :class="{ unified: viewMode === 'unified', 'with-blame': showBlame && viewMode === 'sideBySide' }">
      <template v-if="viewMode === 'sideBySide'">
        <div class="pane-hdr left">
          <span class="side-pill left">左</span>
          <span class="pane-label mono" :title="leftLabel">{{ leftLabel || '左侧基准' }}</span>
          <span class="pane-meta">{{ leftLineCount }} 行</span>
          <span v-if="diffResult && diffResult.stats.leftOnlyLines > 0" class="stat-pill red">
            -{{ diffResult.stats.leftOnlyLines }}
          </span>
        </div>
        <div class="pane-hdr-mid">
          <span v-if="diffResult && diffResult.stats.changedLines > 0" class="mid-chip" title="修改行数">
            ~{{ diffResult.stats.changedLines }}
          </span>
        </div>
        <div class="pane-hdr right">
          <span class="side-pill right">右</span>
          <span class="pane-label mono" :title="rightLabel">{{ rightLabel || '右侧目标' }}</span>
          <span v-if="rightEditable" class="editable-badge" title="支持点击中间箭头应用/还原块，或双击右侧行直接编辑">
            可编辑
          </span>
          <span v-if="rightDirty" class="dirty-badge">● 未保存</span>
          <span class="pane-meta">{{ rightLineCount }} 行</span>
          <span v-if="diffResult && diffResult.stats.rightOnlyLines > 0" class="stat-pill green">
            +{{ diffResult.stats.rightOnlyLines }}
          </span>
          <span v-if="resolvedLanguage !== 'plaintext'" class="lang-chip">{{ resolvedLanguage }}</span>
        </div>
      </template>
      <template v-else>
        <div class="pane-hdr unified-hdr">
          <span class="side-pill left">左</span>
          <span class="pane-label mono" :title="leftLabel">{{ leftLabel }}</span>
          <span class="hdr-arrow">→</span>
          <span class="side-pill right">右</span>
          <span class="pane-label mono" :title="rightLabel">{{ rightLabel }}</span>
          <span v-if="rightEditable" class="editable-badge">可编辑</span>
          <span v-if="rightDirty" class="dirty-badge">● 未保存</span>
          <div class="idea-spacer" />
          <span v-if="diffResult" class="stat-pill green">+{{ diffResult.stats.rightOnlyLines }}</span>
          <span v-if="diffResult" class="stat-pill blue">~{{ diffResult.stats.changedLines }}</span>
          <span v-if="diffResult" class="stat-pill red">-{{ diffResult.stats.leftOnlyLines }}</span>
          <span v-if="resolvedLanguage !== 'plaintext'" class="lang-chip">{{ resolvedLanguage }}</span>
        </div>
      </template>
    </div>

    <!-- Main Diff Viewport + Right-Edge Overview Minimap -->
    <div class="idea-stage">
      <!-- Loading Overlay -->
      <div v-if="loading" class="idea-loading-overlay">
        <span class="idea-spinner" />
        <span>正在加载文件差异...</span>
      </div>

      <!-- Diff Scroll Area -->
      <div
        ref="scrollContainer"
        class="idea-scroll"
        :class="{ wrap: wordWrap }"
        :style="{ fontSize: `${fontSize}px` }"
        @scroll="onScroll"
      >
        <div v-if="diffResult && diffResult.rows.length > 0" class="idea-rows-wrap">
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
              <g v-for="rb in ribbons" :key="rb.hunkId" :class="['ribbon-group', `rk-${rb.kind}`, { active: rb.active, hovered: rb.hovered }]">
                <path :d="rb.fillPath" class="ribbon-fill" />
                <path :d="rb.topPath" class="ribbon-edge" />
                <path :d="rb.bottomPath" class="ribbon-edge" />
              </g>
            </svg>
          </div>

          <!-- SIDE-BY-SIDE VIEW -->
          <template v-if="viewMode === 'sideBySide'">
            <template v-for="(item, dIdx) in sideDisplayItems" :key="item.type === 'fold' ? `f-${item.id}` : `r-${item.row.rowIndex}`">
              <!-- Collapsed Unchanged Expand Bar -->
              <div
                v-if="item.type === 'fold'"
                class="idea-fold-bar"
                title="点击展开此未变更代码片段"
                @click="expandFold(item.id)"
              >
                <span class="fold-dots">⋯</span>
                <span class="fold-text">展开 {{ item.count }} 行未变更代码</span>
                <span v-if="item.leftRange || item.rightRange" class="fold-range">
                  ({{ [item.leftRange, item.rightRange].filter(Boolean).join(' · ') }})
                </span>
                <span class="fold-dots">⋯</span>
              </div>

              <!-- Side-by-Side Code Row -->
              <div
                v-else
                :data-row="item.row.rowIndex"
                class="idea-row"
                :class="[
                  `sem-${rowSemanticKind(item.row)}`,
                  `k-${item.row.kind}`,
                  {
                    'with-blame': showBlame,
                    active: activeRowIndex === item.row.rowIndex,
                    'find-match': matchedRowSet.has(item.row.rowIndex),
                    'hunk-hovered': item.row.hunkId != null && hoveredHunkId === item.row.hunkId,
                  },
                ]"
                @click="activeRowIndex = item.row.rowIndex"
                @mouseenter="onRowHover(item.row.hunkId)"
                @mouseleave="onRowHover(null)"
              >
                <!-- Left Line Number -->
                <div class="idea-ln">{{ item.row.leftLineNo ?? '' }}</div>

                <!-- Left Code Cell -->
                <div class="idea-code left" :class="{ empty: item.row.leftText == null }">
                  <template v-if="item.row.leftSpans">
                    <span
                      v-for="(sp, si) in item.row.leftSpans"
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
                    v-else-if="item.row.leftText != null"
                    v-html="renderHighlightedLine(item.row.leftText)"
                  />
                </div>

                <!-- Center 44px IDEA Divider Gutter (SVG ribbons paint behind z-index 4 buttons!) -->
                <div class="idea-mid">
                  <template v-if="hunkStartRowMap.has(item.row.rowIndex)">
                    <template v-if="rightEditable">
                      <button
                        v-if="hunkStartRowMap.get(item.row.rowIndex)!.leftLineCount > 0"
                        class="idea-hunk-btn apply"
                        title="应用左侧变更到工作区 (L → R)"
                        @click.stop="applyHunkToRight(hunkStartRowMap.get(item.row.rowIndex)!)"
                      >
                        »
                      </button>
                      <button
                        v-if="hunkStartRowMap.get(item.row.rowIndex)!.rightLineCount > 0"
                        class="idea-hunk-btn revert"
                        title="还原/撤销右侧工作区此差异块"
                        @click.stop="revertRightHunk(hunkStartRowMap.get(item.row.rowIndex)!)"
                      >
                        «
                      </button>
                    </template>
                    <span
                      v-else
                      class="idea-hunk-dot"
                      :class="`dk-${hunkStartRowMap.get(item.row.rowIndex)!.kind}`"
                      :title="`差异块 #${hunkStartRowMap.get(item.row.rowIndex)!.id + 1}`"
                    />
                  </template>
                </div>

                <!-- Optional IDEA Git Blame Gutter -->
                <div
                  v-if="showBlame"
                  class="idea-blame"
                  :class="{
                    empty: item.row.rightLineNo == null || !blameMap.has(item.row.rightLineNo),
                    cont: isSameBlameAsPrevRow(dIdx, item.row.rightLineNo),
                  }"
                  :style="
                    item.row.rightLineNo != null && blameMap.has(item.row.rightLineNo)
                      ? { '--blame-bar': blameAccentColor(blameMap.get(item.row.rightLineNo)!.shortHash) }
                      : undefined
                  "
                  :title="
                    item.row.rightLineNo != null && blameMap.has(item.row.rightLineNo)
                      ? formatBlameTooltip(blameMap.get(item.row.rightLineNo)!)
                      : ''
                  "
                  @click.stop="
                    item.row.rightLineNo != null && blameMap.has(item.row.rightLineNo)
                      ? (pinnedBlame = blameMap.get(item.row.rightLineNo)!)
                      : null
                  "
                >
                  <template v-if="item.row.rightLineNo != null && blameMap.has(item.row.rightLineNo)">
                    <template v-if="!isSameBlameAsPrevRow(dIdx, item.row.rightLineNo)">
                      <span class="blame-sha">{{ blameMap.get(item.row.rightLineNo)!.shortHash }}</span>
                      <span class="blame-author">{{ blameMap.get(item.row.rightLineNo)!.author }}</span>
                      <span class="blame-date">{{ formatBlameDate(blameMap.get(item.row.rightLineNo)!.date) }}</span>
                    </template>
                  </template>
                </div>

                <!-- Right Line Number -->
                <div class="idea-ln">{{ item.row.rightLineNo ?? '' }}</div>

                <!-- Right Code Cell (Double-click editable when rightEditable) -->
                <div
                  class="idea-code right"
                  :class="{
                    empty: item.row.rightText == null,
                    editable: rightEditable,
                    editing: isEditingRight(item.row.rowIndex),
                  }"
                  :title="rightEditable ? '双击可直接编辑工作区此行' : undefined"
                  @dblclick.stop="startInlineEditRight(item.row)"
                >
                  <input
                    v-if="isEditingRight(item.row.rowIndex)"
                    :ref="setInlineInputRef"
                    v-model="editingValue"
                    class="idea-inline-input"
                    spellcheck="false"
                    @keydown.enter.prevent.stop="commitInlineEdit"
                    @keydown.escape.prevent.stop="cancelInlineEdit"
                    @blur="commitInlineEdit"
                    @click.stop
                  />
                  <template v-else-if="item.row.rightSpans">
                    <span
                      v-for="(sp, si) in item.row.rightSpans"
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
                    v-else-if="item.row.rightText != null"
                    v-html="renderHighlightedLine(item.row.rightText)"
                  />
                </div>
              </div>
            </template>
          </template>

          <!-- UNIFIED INLINE VIEW -->
          <template v-else>
            <template
              v-for="uItem in unifiedItems"
              :key="
                uItem.type === 'fold'
                  ? `uf-${uItem.id}`
                  : uItem.type === 'hunkHeader'
                    ? `uh-${uItem.hunk.id}`
                    : uItem.line.key
              "
            >
              <!-- Collapsed Unchanged Fold Bar -->
              <div
                v-if="uItem.type === 'fold'"
                class="idea-fold-bar"
                title="点击展开此未变更代码片段"
                @click="expandFold(uItem.id)"
              >
                <span class="fold-dots">⋯</span>
                <span class="fold-text">展开 {{ uItem.count }} 行未变更代码</span>
                <span v-if="uItem.leftRange || uItem.rightRange" class="fold-range">
                  ({{ [uItem.leftRange, uItem.rightRange].filter(Boolean).join(' · ') }})
                </span>
                <span class="fold-dots">⋯</span>
              </div>

              <!-- Compact Unified Hunk Bar -->
              <div v-else-if="uItem.type === 'hunkHeader'" class="idea-unified-hunk">
                <span class="uh-range mono">
                  @@ -{{ uItem.hunk.leftStartLine }},{{ uItem.hunk.leftLineCount }} +{{ uItem.hunk.rightStartLine }},{{ uItem.hunk.rightLineCount }} @@
                </span>
                <span class="uh-tag" :class="`dk-${uItem.hunk.kind}`">
                  {{
                    uItem.hunk.kind === 'changed'
                      ? '修改'
                      : uItem.hunk.kind === 'rightOnly'
                        ? '新增'
                        : '删除'
                  }}
                </span>
                <div class="idea-spacer" />
                <template v-if="rightEditable">
                  <button
                    v-if="uItem.hunk.leftLineCount > 0"
                    class="btn sm"
                    title="应用左侧变更到此工作区位置"
                    @click.stop="applyHunkToRight(uItem.hunk)"
                  >
                    » 应用左侧
                  </button>
                  <button
                    v-if="uItem.hunk.rightLineCount > 0"
                    class="btn sm"
                    title="还原/移除右侧工作区此块变更"
                    @click.stop="revertRightHunk(uItem.hunk)"
                  >
                    « 还原此块
                  </button>
                </template>
              </div>

              <!-- Unified Line Row -->
              <div
                v-else
                :data-row="uItem.line.row.rowIndex"
                class="idea-urow"
                :class="[
                  `uk-${uItem.line.lineKind}`,
                  {
                    'with-blame': showBlame,
                    active: activeRowIndex === uItem.line.row.rowIndex,
                    'find-match': matchedRowSet.has(uItem.line.row.rowIndex),
                  },
                ]"
                @click="activeRowIndex = uItem.line.row.rowIndex"
              >
                <div
                  v-if="showBlame"
                  class="idea-blame"
                  :class="{ empty: uItem.line.rightLineNo == null || !blameMap.has(uItem.line.rightLineNo) }"
                  :style="
                    uItem.line.rightLineNo != null && blameMap.has(uItem.line.rightLineNo)
                      ? { '--blame-bar': blameAccentColor(blameMap.get(uItem.line.rightLineNo)!.shortHash) }
                      : undefined
                  "
                  :title="
                    uItem.line.rightLineNo != null && blameMap.has(uItem.line.rightLineNo)
                      ? formatBlameTooltip(blameMap.get(uItem.line.rightLineNo)!)
                      : ''
                  "
                  @click.stop="
                    uItem.line.rightLineNo != null && blameMap.has(uItem.line.rightLineNo)
                      ? (pinnedBlame = blameMap.get(uItem.line.rightLineNo)!)
                      : null
                  "
                >
                  <template v-if="uItem.line.rightLineNo != null && blameMap.has(uItem.line.rightLineNo)">
                    <span class="blame-sha">{{ blameMap.get(uItem.line.rightLineNo)!.shortHash }}</span>
                    <span class="blame-author">{{ blameMap.get(uItem.line.rightLineNo)!.author }}</span>
                    <span class="blame-date">{{ formatBlameDate(blameMap.get(uItem.line.rightLineNo)!.date) }}</span>
                  </template>
                </div>
                <div class="idea-ln">{{ uItem.line.leftLineNo ?? '' }}</div>
                <div class="idea-ln">{{ uItem.line.rightLineNo ?? '' }}</div>
                <div class="idea-uprefix" :class="`pk-${uItem.line.lineKind}`">{{ uItem.line.prefix }}</div>
                <div
                  class="idea-ucode"
                  :class="{ editable: rightEditable && uItem.line.side !== 'left' }"
                  @dblclick.stop="uItem.line.side !== 'left' ? startInlineEditRight(uItem.line.row) : undefined"
                >
                  <input
                    v-if="uItem.line.side !== 'left' && isEditingRight(uItem.line.row.rowIndex)"
                    :ref="setInlineInputRef"
                    v-model="editingValue"
                    class="idea-inline-input"
                    spellcheck="false"
                    @keydown.enter.prevent.stop="commitInlineEdit"
                    @keydown.escape.prevent.stop="cancelInlineEdit"
                    @blur="commitInlineEdit"
                    @click.stop
                  />
                  <template v-else-if="uItem.line.spans">
                    <span
                      v-for="(sp, si) in uItem.line.spans"
                      :key="si"
                      :class="{
                        'inline-u-rem': sp.changed && uItem.line.lineKind === 'removed',
                        'inline-u-add': sp.changed && uItem.line.lineKind === 'added',
                      }"
                    >
                      <template v-for="(seg, gi) in splitSpanForFind(sp)" :key="gi">
                        <mark v-if="seg.matched" class="find-hl">{{ seg.text }}</mark>
                        <template v-else>{{ seg.text }}</template>
                      </template>
                    </span>
                  </template>
                  <span v-else v-html="renderHighlightedLine(uItem.line.text)" />
                </div>
              </div>
            </template>
          </template>
        </div>

        <!-- Empty State -->
        <div v-else-if="!loading && !computing" class="empty-state">
          <Icon name="check" :size="32" style="color: var(--diff-green)" />
          <div>{{ !leftText && !workingRightText ? '两侧文件内容均为空' : '内容完全一致，未发现差异' }}</div>
        </div>
      </div>

      <!-- Right-Edge Vertical Overview Diff Minimap (IDEA Error/Diff Stripe) -->
      <div
        class="idea-minimap"
        title="点击快速跳转至对应差异或匹配位置"
        @click="onMinimapClick"
      >
        <div
          class="minimap-viewport"
          :style="{ top: `${viewportThumb.topPct}%`, height: `${viewportThumb.heightPct}%` }"
        />
        <template v-if="diffResult && diffResult.rows.length > 0">
          <div
            v-for="h in diffResult.hunks"
            :key="`mh-${h.id}`"
            class="mini-block"
            :class="`mk-${h.kind}`"
            :style="{
              top: `${(h.startRow / diffResult.rows.length) * 100}%`,
              height: `${Math.max(1.4, ((h.endRow - h.startRow + 1) / diffResult.rows.length) * 100)}%`,
            }"
          />
          <div
            v-for="mIdx in minimapMatchRows"
            :key="`mm-${mIdx}`"
            class="mini-find-mark"
            :style="{ top: `${(mIdx / diffResult.rows.length) * 100}%` }"
          />
        </template>
      </div>
    </div>

    <!-- Pinned Blame Commit Details Bar (when user clicks a blame cell) -->
    <div v-if="pinnedBlame" class="idea-blame-detail">
      <span
        class="blame-dot"
        :style="{ background: blameAccentColor(pinnedBlame.shortHash) }"
      />
      <code class="blame-detail-sha">{{ pinnedBlame.shortHash }}</code>
      <span class="blame-detail-author">{{ pinnedBlame.author }}</span>
      <span class="blame-detail-date">{{ pinnedBlame.date }}</span>
      <span class="blame-detail-summary selectable">{{ pinnedBlame.summary }}</span>
      <button class="btn ghost sm" style="margin-left: auto" @click="pinnedBlame = null">
        <Icon name="close" :size="12" />
      </button>
    </div>

    <!-- Compact Bottom Active-Line Character Diff Inspector -->
    <div v-if="activeRow" class="idea-line-inspector">
      <div class="li-bar">
        <span class="li-title">当前行对齐检视</span>
        <span class="li-pos">左行 {{ activeRow.leftLineNo ?? '-' }} · 右行 {{ activeRow.rightLineNo ?? '-' }}</span>
        <span v-if="diffResult && diffResult.stats.totalHunks === 0" class="stat-pill green">内容一致</span>
        <div class="idea-spacer" />
        <button
          v-if="rightEditable && activeRow.kind !== 'equal'"
          class="btn sm"
          title="仅将当前选中行从左侧应用到右侧工作区"
          @click="applySingleLineToRight(activeRow)"
        >
          » 应用当前行 L→R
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
  padding-right: 14px; /* match right-edge minimap width */
}
.idea-pane-headers.with-blame {
  grid-template-columns: 50px minmax(0, 1fr) 44px 172px 50px minmax(0, 1fr);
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
.pane-hdr-mid {
  grid-column: 3 / 4;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--bg-gutter);
  border-left: 1px solid var(--border-subtle);
  border-right: 1px solid var(--border-subtle);
}
.pane-hdr.right {
  grid-column: 4 / -1;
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
  overflow: auto;
  font-family: var(--font-mono);
  line-height: 1.52;
  background: var(--bg-panel);
  position: relative;
}

.idea-rows-wrap {
  position: relative;
  min-width: 100%;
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
.idea-fold-bar:hover {
  background: var(--bg-active);
  color: var(--text-primary);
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
  min-height: 21px;
  border-bottom: 1px solid transparent;
}
.idea-row.with-blame {
  grid-template-columns: 50px minmax(0, 1fr) 44px 172px 50px minmax(0, 1fr);
}
.idea-row.active {
  outline: 1px solid var(--accent);
  outline-offset: -1px;
}
.idea-row.find-match .idea-ln {
  box-shadow: inset 2px 0 0 var(--diff-amber);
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
  padding: 0 8px;
  white-space: pre;
  overflow-x: hidden;
  text-overflow: clip;
  user-select: text;
}
.idea-scroll.wrap .idea-code,
.idea-scroll.wrap .idea-ucode {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  word-break: break-word;
}
.idea-code.empty {
  background: var(--hatch-bg);
}
.idea-code.editing {
  padding: 0 2px;
}

/* Semantic IDEA Row Colors (Blue Modified, Green Added, Red/Gray Deleted) */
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
  background: #fde047;
  color: #111318;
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
  width: 18px;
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
.idea-row:hover .idea-hunk-btn,
.idea-row.hunk-hovered .idea-hunk-btn {
  opacity: 1;
}
.idea-hunk-btn.apply:hover {
  background: var(--diff-blue-bg);
  border-color: var(--diff-blue);
  color: var(--diff-blue);
}
.idea-hunk-btn.revert:hover {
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
  min-height: 20px;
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
  padding: 3px 10px;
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

.idea-urow {
  display: grid;
  grid-template-columns: 46px 46px 22px minmax(0, 1fr);
  min-height: 21px;
  border-bottom: 1px solid transparent;
}
.idea-urow.with-blame {
  grid-template-columns: 172px 46px 46px 22px minmax(0, 1fr);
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
  overflow-x: hidden;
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
