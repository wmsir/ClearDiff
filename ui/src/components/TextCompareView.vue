<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { t } from '../i18n';
import {
  diffTexts,
  exportTextDiffHtml,
  exportUnifiedPatch,
  pickFile,
  readTextFile,
  saveExportReport,
  saveFileDialog,
  saveTextFile,
} from '../api/ipc';
import type {
  AlignedDiffRow,
  DiffHunkSummary,
  DiffRowKind,
  InlineSpan,
  TextDiffOptions,
  TextDiffResult,
} from '../api/types';
import { basename, detectLanguage, escapeHtml, highlightCodeLine } from '../utils/format';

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
  hunk: DiffHunkSummary | null;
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

const CONTEXT_LINES = 3;
const MIN_FOLD_LINES = 4;

type TransformKind =
  | 'json'
  | 'json-sort'
  | 'xml'
  | 'lines-sort'
  | 'lines-sort-unique'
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
  showWhitespace?: boolean;
  initialLeftText?: string;
  initialRightText?: string;
  initialLeftLabel?: string;
  initialRightLabel?: string;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
}>();

const rootRef = ref<HTMLElement | null>(null);
const leftPathInput = ref(props.leftPath);
const rightPathInput = ref(props.rightPath);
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
const leftLang = ref('plaintext');
const rightLang = ref('plaintext');

const filterMode = ref<'all' | 'diffs' | 'context' | 'same'>('all');
const viewMode = ref<ViewMode>('sideBySide');
const collapseUnchanged = ref(false);
const expandedFolds = ref<Set<string>>(new Set());
const hoveredHunkId = ref<number | null>(null);
const editRawMode = ref(false);
const wordWrap = ref(false);
const showRules = ref(false);
const showFind = ref(false);
const showGoto = ref(false);
const showFormatMenu = ref(false);
const findQuery = ref('');
const replaceQuery = ref('');
const gotoLineInput = ref('');
const gotoSide = ref<'left' | 'right'>('left');
const showWhitespaceLocal = ref(Boolean(props.showWhitespace));
const unimportantRegexInput = ref('');

const findInputRef = ref<HTMLInputElement | null>(null);
const gotoInputRef = ref<HTMLInputElement | null>(null);
const formatMenuRef = ref<HTMLElement | null>(null);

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
});

const diffResult = ref<TextDiffResult | null>(null);
const activeRowIndex = ref<number>(0);
const activeHunkIdx = ref<number>(-1);
const scrollContainer = ref<HTMLElement | null>(null);
const undoStack = ref<Array<{ left: string; right: string }>>([]);
const redoStack = ref<Array<{ left: string; right: string }>>([]);

// IntelliJ IDEA SVG Bezier Ribbon state
const ribbonBox = ref({ left: 0, width: 46, height: 0 });
const ribbons = ref<RibbonPath[]>([]);
const viewportThumb = ref({ topPct: 0, heightPct: 100 });
let rowElMap = new Map<number, HTMLElement>();
let firstMidEl: HTMLElement | null = null;
let ribbonRafId: number | null = null;
let resizeObserver: ResizeObserver | null = null;

// Bookmarks keyed by aligned rowIndex
const bookmarkedRows = ref<Set<number>>(new Set());

// Inline single-line editing state
const editingCell = ref<InlineEditState | null>(null);
const editingValue = ref('');
let activeInlineInput: HTMLInputElement | null = null;

function setInlineInputRef(el: unknown) {
  activeInlineInput = el instanceof HTMLInputElement ? el : null;
}

const ENCODINGS = ['UTF-8', 'UTF-8 BOM', 'GB18030', 'UTF-16 LE', 'UTF-16 BE', 'Windows-1252'];

watch(
  () => props.showWhitespace,
  (v) => {
    if (v != null) showWhitespaceLocal.value = v;
  },
);

watch(
  () => [props.leftPath, props.rightPath],
  async ([nextLeft, nextRight]) => {
    const l = (nextLeft ?? '').trim();
    const r = (nextRight ?? '').trim();
    let needLeft = false;
    let needRight = false;

    if (l && l !== leftPathInput.value.trim()) {
      leftPathInput.value = l;
      needLeft = true;
    }
    if (r && r !== rightPathInput.value.trim()) {
      rightPathInput.value = r;
      needRight = true;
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

function inferLanguage(hint: string, content: string): string {
  const fromHint = hint ? detectLanguage(hint) : 'plaintext';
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
  if (trimmed.startsWith('<') && trimmed.endsWith('>')) {
    return 'xml';
  }
  return 'plaintext';
}

// ---------- Structured Formatting & Semantic Sort Helpers (mirrors cleardiff-diff::transform) ----------

function sortJsonKeysDeep(value: unknown): unknown {
  if (Array.isArray(value)) {
    return value.map(sortJsonKeysDeep);
  }
  if (value !== null && typeof value === 'object') {
    const obj = value as Record<string, unknown>;
    const sorted: Record<string, unknown> = {};
    for (const key of Object.keys(obj).sort()) {
      sorted[key] = sortJsonKeysDeep(obj[key]);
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
        if (endIdx < 0) throw new Error('XML 注释未闭合 (<!--)');
        tokens.push({ kind: 'special', raw: input.slice(i, endIdx + 3) });
        i = endIdx + 3;
      } else if (input.startsWith('<![CDATA[', i)) {
        const endIdx = input.indexOf(']]>', i + 9);
        if (endIdx < 0) throw new Error('XML CDATA 段落未闭合');
        tokens.push({ kind: 'special', raw: input.slice(i, endIdx + 3) });
        i = endIdx + 3;
      } else if (input.startsWith('<?', i)) {
        const endIdx = input.indexOf('?>', i + 2);
        if (endIdx < 0) throw new Error('XML 处理指令未闭合 (<?)');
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
        if (foundEnd < 0) throw new Error('XML 声明未闭合');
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
        if (foundEnd < 0) throw new Error('XML 标签未闭合');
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
      const chunk = input.slice(i, end).trim();
      if (chunk.length > 0) {
        tokens.push({ kind: 'text', raw: chunk });
      }
      i = end;
    }
  }

  return tokens;
}

function formatXmlTs(text: string): string {
  const trimmed = text.replace(/^\uFEFF/, '').trim();
  if (!trimmed) return '';
  if (!trimmed.includes('<')) {
    throw new Error('输入内容不包含有效的 XML 标签');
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
        next1.kind === 'text' &&
        !next1.raw.includes('\n') &&
        next2 &&
        next2.kind === 'close' &&
        next2.name === cur.name
      ) {
        lines.push(`${'  '.repeat(depth)}${cur.raw}${next1.raw}${next2.raw}`);
        idx += 3;
        continue;
      }
      lines.push(`${'  '.repeat(depth)}${cur.raw}`);
      depth += 1;
      idx += 1;
    } else if (cur.kind === 'close') {
      depth = Math.max(0, depth - 1);
      lines.push(`${'  '.repeat(depth)}${cur.raw}`);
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
    case 'lines-sort':
      return sortLinesTs(text, false);
    case 'lines-sort-unique':
      return sortLinesTs(text, true);
    case 'trim-trailing':
      return trimTrailingWhitespaceTs(text);
  }
}

const TRANSFORM_LABELS: Record<TransformKind, string> = {
  json: '格式化 JSON',
  'json-sort': 'JSON 键排序对比',
  xml: '格式化 XML',
  'lines-sort': '按行排序',
  'lines-sort-unique': '按行排序并去重',
  'trim-trailing': '去除行尾空白',
};

function applyTransform(kind: TransformKind) {
  showFormatMenu.value = false;
  const hasLeft = leftText.value.trim().length > 0;
  const hasRight = rightText.value.trim().length > 0;
  if (!hasLeft && !hasRight) {
    emit('notify', '请先加载或粘贴需要处理的文本', 'info');
    return;
  }

  let nextLeft = leftText.value;
  let nextRight = rightText.value;

  if (hasLeft) {
    try {
      nextLeft = runTransformOnText(leftText.value, kind);
    } catch (err) {
      emit('notify', `左侧${TRANSFORM_LABELS[kind]}失败: ${String(err)}`, 'error');
      return;
    }
  }
  if (hasRight) {
    try {
      nextRight = runTransformOnText(rightText.value, kind);
    } catch (err) {
      emit('notify', `右侧${TRANSFORM_LABELS[kind]}失败: ${String(err)}`, 'error');
      return;
    }
  }

  if (nextLeft === leftText.value && nextRight === rightText.value) {
    emit('notify', `双侧内容已满足「${TRANSFORM_LABELS[kind]}」，无需变更`, 'info');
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
  } else if (kind === 'xml') {
    if (hasLeft) leftLang.value = 'xml';
    if (hasRight) rightLang.value = 'xml';
  }
  void computeDiff();
  emit('notify', `已完成双侧「${TRANSFORM_LABELS[kind]}」（可撤销）`, 'success');
}

// ---------- Diff Computation & File I/O ----------

let recomputeTimer: number | null = null;
function scheduleRecompute() {
  if (recomputeTimer != null) window.clearTimeout(recomputeTimer);
  recomputeTimer = window.setTimeout(() => {
    void computeDiff();
  }, 120);
}

async function computeDiff() {
  const opts: ExtendedDiffOptions = {
    ...diffOptions.value,
    unimportantRegexes: unimportantRegexInput.value
      .split('\n')
      .map((s) => s.trim())
      .filter(Boolean),
  };
  try {
    const res = await diffTexts(leftText.value, rightText.value, opts);
    diffResult.value = res;
    if (bookmarkedRows.value.size > 0) {
      const pruned = new Set<number>();
      for (const idx of bookmarkedRows.value) {
        if (idx >= 0 && idx < res.rows.length) pruned.add(idx);
      }
      if (pruned.size !== bookmarkedRows.value.size) {
        bookmarkedRows.value = pruned;
      }
    }
    if (activeRowIndex.value >= res.rows.length && res.rows.length > 0) {
      activeRowIndex.value = res.rows.length - 1;
    }
    const s = res.stats;
    emit(
      'status',
      `文本对比 · ${s.totalHunks} 处差异块 · 修改 ${s.changedLines} 行 · 仅左 ${s.leftOnlyLines} · 仅右 ${s.rightOnlyLines} · 相同 ${s.sameLines}`,
    );
    await nextTick();
    rebuildRowElMap();
    scheduleRibbonUpdate();
  } catch (err) {
    emit('notify', String(err), 'error');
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
    const doc = await readTextFile(path, encodingOverride);
    if (side === 'left') {
      leftText.value = doc.content;
      leftEncoding.value = doc.hasBom && doc.encoding === 'UTF-8' ? 'UTF-8 BOM' : doc.encoding;
      leftEol.value = doc.lineEnding === 'MIXED' ? 'LF' : doc.lineEnding;
      leftBom.value = doc.hasBom;
      leftLang.value = doc.language;
      leftLabel.value = '';
      leftDirty.value = false;
    } else {
      rightText.value = doc.content;
      rightEncoding.value = doc.hasBom && doc.encoding === 'UTF-8' ? 'UTF-8 BOM' : doc.encoding;
      rightEol.value = doc.lineEnding === 'MIXED' ? 'LF' : doc.lineEnding;
      rightBom.value = doc.hasBom;
      rightLang.value = doc.language;
      rightLabel.value = '';
      rightDirty.value = false;
    }
    if (!skipPostActions) {
      emit('update-paths', leftPathInput.value, rightPathInput.value);
      await computeDiff();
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
}

async function browseSide(side: 'left' | 'right') {
  const picked = await pickFile(side === 'left' ? '选择左侧文件' : '选择右侧文件');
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
  let clipText: string | null = null;
  if (typeof navigator !== 'undefined' && navigator.clipboard?.readText) {
    try {
      clipText = await navigator.clipboard.readText();
    } catch {
      clipText = null;
    }
  }
  if (clipText === null) {
    const manual = window.prompt(
      side === 'left'
        ? '当前环境限制自动读取剪贴板，请按 Ctrl+V 粘贴左侧文本：'
        : '当前环境限制自动读取剪贴板，请按 Ctrl+V 粘贴右侧文本：',
      '',
    );
    if (manual === null) return;
    clipText = manual;
  }
  if (clipText.length === 0) {
    emit('notify', '剪贴板内容为空', 'info');
    return;
  }

  pushUndo();
  if (side === 'left') {
    leftText.value = clipText;
    if (!leftPathInput.value.trim()) leftLabel.value = '剪贴板 (左)';
    leftLang.value = inferLanguage(leftPathInput.value || leftLabel.value, clipText);
    leftDirty.value = Boolean(leftPathInput.value.trim());
  } else {
    rightText.value = clipText;
    if (!rightPathInput.value.trim()) rightLabel.value = '剪贴板 (右)';
    rightLang.value = inferLanguage(rightPathInput.value || rightLabel.value, clipText);
    rightDirty.value = Boolean(rightPathInput.value.trim());
  }
  await computeDiff();
  const lineCount = clipText.split('\n').length;
  emit('notify', `已粘贴到${side === 'left' ? '左侧' : '右侧'} (${lineCount} 行)`, 'success');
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
  leftDirty.value = false;
  rightDirty.value = false;
  bookmarkedRows.value = new Set();
  expandedFolds.value = new Set();
  activeRowIndex.value = 0;
  activeHunkIdx.value = -1;
  emit('update-paths', '', '');
  void computeDiff();
  emit('notify', '已清空两侧对比内容（可点击撤销恢复）', 'info');
}

// ---------- Undo / Redo / Swap / Hunk & Single-Line Copy ----------

function pushUndo() {
  undoStack.value.push({ left: leftText.value, right: rightText.value });
  if (undoStack.value.length > 50) undoStack.value.shift();
  redoStack.value = [];
}

function undo() {
  const prev = undoStack.value.pop();
  if (!prev) return;
  redoStack.value.push({ left: leftText.value, right: rightText.value });
  leftText.value = prev.left;
  rightText.value = prev.right;
  leftDirty.value = true;
  rightDirty.value = true;
  void computeDiff();
}

function redo() {
  const next = redoStack.value.pop();
  if (!next) return;
  undoStack.value.push({ left: leftText.value, right: rightText.value });
  leftText.value = next.left;
  rightText.value = next.right;
  leftDirty.value = true;
  rightDirty.value = true;
  void computeDiff();
}

function swapSides() {
  pushUndo();
  cancelInlineEdit();
  [leftPathInput.value, rightPathInput.value] = [rightPathInput.value, leftPathInput.value];
  [leftLabel.value, rightLabel.value] = [rightLabel.value, leftLabel.value];
  [leftText.value, rightText.value] = [rightText.value, leftText.value];
  [leftEncoding.value, rightEncoding.value] = [rightEncoding.value, leftEncoding.value];
  [leftEol.value, rightEol.value] = [rightEol.value, leftEol.value];
  [leftLang.value, rightLang.value] = [rightLang.value, leftLang.value];
  [leftDirty.value, rightDirty.value] = [rightDirty.value, leftDirty.value];
  emit('update-paths', leftPathInput.value, rightPathInput.value);
  void computeDiff();
}

function copyHunk(hunk: DiffHunkSummary, direction: 'lr' | 'rl') {
  pushUndo();
  cancelInlineEdit();
  const lLines = leftText.value === '' ? [] : leftText.value.split('\n');
  const rLines = rightText.value === '' ? [] : rightText.value.split('\n');

  const lStart = Math.max(0, hunk.leftStartLine - 1);
  const rStart = Math.max(0, hunk.rightStartLine - 1);

  if (direction === 'lr') {
    const srcSlice = lLines.slice(lStart, lStart + hunk.leftLineCount);
    rLines.splice(rStart, hunk.rightLineCount, ...srcSlice);
    rightText.value = rLines.join('\n');
    rightDirty.value = true;
  } else {
    const srcSlice = rLines.slice(rStart, rStart + hunk.rightLineCount);
    lLines.splice(lStart, hunk.leftLineCount, ...srcSlice);
    leftText.value = lLines.join('\n');
    leftDirty.value = true;
  }
  void computeDiff();
}

function findInsertIndex(rowIndex: number, side: 'left' | 'right'): number {
  const rows = diffResult.value?.rows ?? [];
  for (let i = rowIndex - 1; i >= 0; i--) {
    const ln = side === 'left' ? rows[i].leftLineNo : rows[i].rightLineNo;
    if (ln != null) return ln;
  }
  return 0;
}

function copySingleLine(row: AlignedDiffRow, direction: 'lr' | 'rl') {
  if (row.kind === 'equal') return;
  pushUndo();
  cancelInlineEdit();

  const lLines = leftText.value === '' ? [] : leftText.value.split('\n');
  const rLines = rightText.value === '' ? [] : rightText.value.split('\n');

  if (direction === 'lr') {
    if (row.leftLineNo != null && row.rightLineNo != null) {
      rLines[row.rightLineNo - 1] = lLines[row.leftLineNo - 1] ?? '';
    } else if (row.leftLineNo != null && row.rightLineNo == null) {
      const insertAt = findInsertIndex(row.rowIndex, 'right');
      rLines.splice(insertAt, 0, lLines[row.leftLineNo - 1] ?? '');
    } else if (row.leftLineNo == null && row.rightLineNo != null) {
      rLines.splice(row.rightLineNo - 1, 1);
    }
    rightText.value = rLines.join('\n');
    rightDirty.value = true;
  } else {
    if (row.leftLineNo != null && row.rightLineNo != null) {
      lLines[row.leftLineNo - 1] = rLines[row.rightLineNo - 1] ?? '';
    } else if (row.rightLineNo != null && row.leftLineNo == null) {
      const insertAt = findInsertIndex(row.rowIndex, 'left');
      lLines.splice(insertAt, 0, rLines[row.rightLineNo - 1] ?? '');
    } else if (row.rightLineNo == null && row.leftLineNo != null) {
      lLines.splice(row.leftLineNo - 1, 1);
    }
    leftText.value = lLines.join('\n');
    leftDirty.value = true;
  }
  void computeDiff();
}

function copyAll(direction: 'lr' | 'rl') {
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

function startInlineEdit(row: AlignedDiffRow, side: 'left' | 'right') {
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

  // No-op if nothing actually changed on an existing line, or empty insert on a hatched cell
  if (state.lineNo !== null && nextVal === state.originalValue) return;
  if (state.lineNo === null && nextVal === '') return;

  pushUndo();
  const source = state.side === 'left' ? leftText.value : rightText.value;
  const lines = source === '' ? [] : source.split('\n');

  if (state.lineNo !== null) {
    lines[state.lineNo - 1] = nextVal;
  } else {
    const insertAt = findInsertIndex(state.rowIndex, state.side);
    lines.splice(insertAt, 0, nextVal);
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

// ---------- Save Side ----------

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

async function saveSide(side: 'left' | 'right') {
  let path = (side === 'left' ? leftPathInput.value : rightPathInput.value).trim();
  const isVirtual = isVirtualReadOnlyPath(path);
  if (!path || isVirtual) {
    const labelHint = side === 'left' ? leftLabel.value : rightLabel.value;
    const labelName = basename(labelHint.includes(':') ? (labelHint.split(':').pop() ?? '') : labelHint);
    const defaultName =
      (isVirtual ? extractVirtualFileName(path) : '') ||
      labelName ||
      (side === 'left' ? 'left.txt' : 'right.txt');
    const picked = await saveFileDialog(
      side === 'left'
        ? (isVirtual ? '另存为左侧文件' : '保存左侧文件')
        : (isVirtual ? '另存为右侧文件' : '保存右侧文件'),
      defaultName,
    );
    if (!picked) {
      emit(
        'notify',
        isVirtual ? '只读虚拟路径不可直接覆盖，已取消另存为' : '请先指定保存文件路径',
        'info',
      );
      return;
    }
    path = picked;
    if (side === 'left') {
      leftPathInput.value = path;
      leftLabel.value = '';
    } else {
      rightPathInput.value = path;
      rightLabel.value = '';
    }
    emit('update-paths', leftPathInput.value, rightPathInput.value);
  }
  try {
    const content = side === 'left' ? leftText.value : rightText.value;
    const enc = side === 'left' ? leftEncoding.value : rightEncoding.value;
    const eol = side === 'left' ? leftEol.value : rightEol.value;
    const bom = enc === 'UTF-8 BOM' || (side === 'left' ? leftBom.value : rightBom.value);
    await saveTextFile(path, content, enc, eol, bom);
    if (side === 'left') leftDirty.value = false;
    else rightDirty.value = false;
    emit('notify', `已保存 ${basename(path)} (${enc} / ${eol})`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------- Computed Rows, Bookmarks, Search Highlights ----------

const leftLineTotal = computed<number>(() => (leftText.value === '' ? 0 : leftText.value.split('\n').length));
const rightLineTotal = computed<number>(() => (rightText.value === '' ? 0 : rightText.value.split('\n').length));

const visibleRows = computed<AlignedDiffRow[]>(() => {
  if (!diffResult.value) return [];
  const all = diffResult.value.rows;
  const fm = filterMode.value;
  if (fm === 'all') return all;
  if (fm === 'diffs') return all.filter((r) => r.kind !== 'equal' && r.kind !== 'unimportant');
  if (fm === 'same') return all.filter((r) => r.kind === 'equal' || r.kind === 'unimportant');
  // Context (±3 lines around diffs)
  const keep = new Set<number>();
  for (let i = 0; i < all.length; i++) {
    if (all[i].kind !== 'equal' && all[i].kind !== 'unimportant') {
      for (let j = Math.max(0, i - 3); j <= Math.min(all.length - 1, i + 3); j++) keep.add(j);
    }
  }
  return all.filter((_, idx) => keep.has(idx));
});

const hunkById = computed<Map<number, DiffHunkSummary>>(() => {
  const map = new Map<number, DiffHunkSummary>();
  if (!diffResult.value) return map;
  for (const h of diffResult.value.hunks) {
    map.set(h.id, h);
  }
  return map;
});

const hunkStartRowMap = computed<Map<number, DiffHunkSummary>>(() => {
  const map = new Map<number, DiffHunkSummary>();
  if (!diffResult.value) return map;
  for (const h of diffResult.value.hunks) {
    map.set(h.startRow, h);
  }
  return map;
});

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
        },
      });
      idx++;
      continue;
    }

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
          },
        });
      }
    }
  }
  return out;
});

function setFilterMode(mode: 'all' | 'diffs' | 'context' | 'same') {
  filterMode.value = mode;
  if (mode !== 'all') {
    collapseUnchanged.value = false;
  }
  void nextTick(() => {
    rebuildRowElMap();
    scheduleRibbonUpdate();
  });
}

function setViewMode(mode: ViewMode) {
  viewMode.value = mode;
  if (editRawMode.value) editRawMode.value = false;
  void nextTick(() => {
    rebuildRowElMap();
    scheduleRibbonUpdate();
  });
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
  void nextTick(() => {
    rebuildRowElMap();
    scheduleRibbonUpdate();
  });
}

function expandFold(id: string) {
  const next = new Set(expandedFolds.value);
  next.add(id);
  expandedFolds.value = next;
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

// ---------- IntelliJ IDEA SVG Bezier Connecting Ribbons ----------

function rebuildRowElMap() {
  rowElMap = new Map<number, HTMLElement>();
  firstMidEl = null;
  const sc = scrollContainer.value;
  if (!sc || viewMode.value !== 'sideBySide' || editRawMode.value) return;
  const rowEls = sc.querySelectorAll<HTMLElement>('[data-row]');
  for (const el of rowEls) {
    const idx = Number(el.dataset.row);
    if (Number.isFinite(idx)) {
      rowElMap.set(idx, el);
    }
  }
  firstMidEl = sc.querySelector<HTMLElement>('.td-mid');
}

function updateRibbonsNow() {
  ribbonRafId = null;
  const sc = scrollContainer.value;
  if (!sc) return;

  if (sc.scrollHeight > 0) {
    const topPct = (sc.scrollTop / sc.scrollHeight) * 100;
    const heightPct = Math.max(4, Math.min(100, (sc.clientHeight / sc.scrollHeight) * 100));
    viewportThumb.value = { topPct, heightPct };
  }

  if (viewMode.value !== 'sideBySide' || editRawMode.value || !diffResult.value) {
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

    if (!rowElMap.has(h.startRow)) continue;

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
      ly1 = ry1;
      ly2 = ry1 + 2;
    } else if (rFirstIdx < 0 && lFirstIdx >= 0) {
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

function onRowHover(hunkId: number | null | undefined) {
  const next = hunkId ?? null;
  if (hoveredHunkId.value !== next) {
    hoveredHunkId.value = next;
    scheduleRibbonUpdate();
  }
}

const activeRow = computed<AlignedDiffRow | null>(() => {
  if (!diffResult.value) return null;
  return diffResult.value.rows[activeRowIndex.value] ?? null;
});

function countOccurrences(haystackLower: string, needleLower: string): number {
  if (!needleLower) return 0;
  let count = 0;
  let pos = 0;
  while (pos <= haystackLower.length - needleLower.length) {
    const found = haystackLower.indexOf(needleLower, pos);
    if (found < 0) break;
    count += 1;
    pos = found + needleLower.length;
  }
  return count;
}

const normalizedFindQuery = computed(() => findQuery.value.trim().toLowerCase());

const matchedRowSet = computed<Set<number>>(() => {
  const q = normalizedFindQuery.value;
  const set = new Set<number>();
  if (!q || !diffResult.value) return set;
  for (const r of diffResult.value.rows) {
    if (
      (r.leftText && r.leftText.toLowerCase().includes(q)) ||
      (r.rightText && r.rightText.toLowerCase().includes(q))
    ) {
      set.add(r.rowIndex);
    }
  }
  return set;
});

const totalMatchCount = computed<number>(() => {
  const q = normalizedFindQuery.value;
  if (!q || !diffResult.value) return 0;
  let count = 0;
  for (const r of diffResult.value.rows) {
    if (r.leftText) count += countOccurrences(r.leftText.toLowerCase(), q);
    if (r.rightText) count += countOccurrences(r.rightText.toLowerCase(), q);
  }
  return count;
});

const sortedBookmarks = computed<number[]>(() =>
  Array.from(bookmarkedRows.value).sort((a, b) => a - b),
);

const minimapMatchRows = computed<number[]>(() => {
  const all = Array.from(matchedRowSet.value);
  const maxMarkers = 300;
  if (all.length <= maxMarkers) return all;
  const step = all.length / maxMarkers;
  const sampled: number[] = [];
  for (let i = 0; i < maxMarkers; i++) {
    sampled.push(all[Math.floor(i * step)]);
  }
  return sampled;
});

// ---------- Navigation: Row, Hunk, Bookmark, Go to Line, Find ----------

function jumpToRow(rowIndex: number) {
  activeRowIndex.value = rowIndex;
  const expanded = expandFoldContaining(rowIndex);
  if (expanded) {
    void nextTick(() => {
      rebuildRowElMap();
      const target = scrollContainer.value?.querySelector(`[data-row="${rowIndex}"]`) as HTMLElement | null;
      if (target) target.scrollIntoView({ block: 'center', behavior: 'smooth' });
      scheduleRibbonUpdate();
    });
    return;
  }
  const el = scrollContainer.value?.querySelector(`[data-row="${rowIndex}"]`) as HTMLElement | null;
  if (el) {
    el.scrollIntoView({ block: 'center', behavior: 'smooth' });
    scheduleRibbonUpdate();
  } else if (filterMode.value !== 'all') {
    filterMode.value = 'all';
    void nextTick(() => {
      rebuildRowElMap();
      const target = scrollContainer.value?.querySelector(`[data-row="${rowIndex}"]`) as HTMLElement | null;
      if (target) target.scrollIntoView({ block: 'center', behavior: 'smooth' });
      scheduleRibbonUpdate();
    });
  }
}

function jumpHunk(step: 1 | -1) {
  const hunks = diffResult.value?.hunks ?? [];
  if (hunks.length === 0) return;
  let next = activeHunkIdx.value + step;
  if (next >= hunks.length) next = 0;
  if (next < 0) next = hunks.length - 1;
  activeHunkIdx.value = next;
  jumpToRow(hunks[next].startRow);
}

function toggleBookmark(rowIndex: number) {
  const next = new Set(bookmarkedRows.value);
  if (next.has(rowIndex)) {
    next.delete(rowIndex);
  } else {
    next.add(rowIndex);
  }
  bookmarkedRows.value = next;
}

function jumpBookmark(step: 1 | -1) {
  const list = sortedBookmarks.value;
  if (list.length === 0) {
    emit('notify', '暂无行书签，点击行号列即可添加书签', 'info');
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
    emit('notify', '请输入有效的正整数行号', 'info');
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

  // Fallback: jump to the last row that has a line number on that side
  const lastMatchingSide = [...rows]
    .reverse()
    .find((r) => (gotoSide.value === 'left' ? r.leftLineNo != null : r.rightLineNo != null));
  if (lastMatchingSide) {
    jumpToRow(lastMatchingSide.rowIndex);
    const maxLine = gotoSide.value === 'left' ? lastMatchingSide.leftLineNo : lastMatchingSide.rightLineNo;
    emit('notify', `超出最大行号，已跳转至第 ${maxLine} 行`, 'info');
  }
}

function onMinimapClick(ev: MouseEvent) {
  if (!diffResult.value || diffResult.value.rows.length === 0) return;
  const rect = (ev.currentTarget as HTMLElement).getBoundingClientRect();
  const ratio = Math.max(0, Math.min(1, (ev.clientY - rect.top) / rect.height));
  const idx = Math.floor(ratio * (diffResult.value.rows.length - 1));
  jumpToRow(idx);
}

function openFindBar() {
  showFind.value = true;
  void nextTick(() => {
    findInputRef.value?.focus();
    findInputRef.value?.select();
  });
}

function findStep(step: 1 | -1) {
  const q = normalizedFindQuery.value;
  if (!q || !diffResult.value || diffResult.value.rows.length === 0) return;
  const rows = diffResult.value.rows;
  const n = rows.length;
  for (let offset = 1; offset <= n; offset++) {
    const idx = (activeRowIndex.value + step * offset + n) % n;
    const r = rows[idx];
    if (
      (r.leftText && r.leftText.toLowerCase().includes(q)) ||
      (r.rightText && r.rightText.toLowerCase().includes(q))
    ) {
      jumpToRow(idx);
      return;
    }
  }
  emit('notify', `未找到 "${findQuery.value}"`, 'info');
}

function replaceAll(side: 'left' | 'right') {
  const q = findQuery.value;
  if (!q) return;
  pushUndo();
  if (side === 'left') {
    leftText.value = leftText.value.split(q).join(replaceQuery.value);
    leftDirty.value = true;
  } else {
    rightText.value = rightText.value.split(q).join(replaceQuery.value);
    rightDirty.value = true;
  }
  void computeDiff();
}

// ---------- Export Patch / HTML ----------

async function doExportPatch() {
  try {
    const leftName = leftPathInput.value || leftLabel.value || 'left.txt';
    const rightName = rightPathInput.value || rightLabel.value || 'right.txt';
    const patch = await exportUnifiedPatch(leftName, rightName, leftText.value, rightText.value, 3);
    const saved = await saveExportReport(`diff-${Date.now()}.patch`, patch, 'Unified Patch', ['patch', 'diff']);
    if (saved) emit('notify', `补丁文件已导出: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function doExportHtml() {
  try {
    const leftDisplay = leftPathInput.value || leftLabel.value || 'Left';
    const rightDisplay = rightPathInput.value || rightLabel.value || 'Right';
    const title = `${basename(leftDisplay) || leftDisplay} vs ${basename(rightDisplay) || rightDisplay}`;
    const html = await exportTextDiffHtml(
      title,
      leftDisplay,
      rightDisplay,
      leftText.value,
      rightText.value,
      diffOptions.value,
    );
    const saved = await saveExportReport(`text-diff-${Date.now()}.html`, html, 'HTML Report', ['html']);
    if (saved) emit('notify', `HTML 对比报告已导出: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------- Display Formatting & Safe Search Highlighting ----------

function formatDisplayText(s: string): string {
  if (!showWhitespaceLocal.value) return s;
  return s.replace(/ /g, '·').replace(/\t/g, '→   ');
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function renderHighlightedLine(text: string, lang: string): string {
  const display = formatDisplayText(text);
  const rawQuery = findQuery.value.trim();
  if (!rawQuery) {
    return highlightCodeLine(display, lang);
  }

  const displayQuery = formatDisplayText(rawQuery);
  const hasHtmlMeta = /[&<>"']/.test(displayQuery);
  const re = new RegExp(escapeRegExp(displayQuery), 'gi');

  if (hasHtmlMeta) {
    // Render safely from raw text when query contains HTML metacharacters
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

  // Preserve syntax tokens while wrapping matches only in plain-text segments (skip tags & entities)
  const syntaxHtml = highlightCodeLine(display, lang);
  return syntaxHtml
    .split(/(<[^>]+>|&(?:amp|lt|gt|quot|#39);)/g)
    .map((segment) => {
      if (!segment || segment.startsWith('<') || segment.startsWith('&')) return segment;
      return segment.replace(re, '<mark class="find-hl">$&</mark>');
    })
    .join('');
}

interface HighlightSegment {
  text: string;
  matched: boolean;
}

function splitSpanForFind(span: InlineSpan): HighlightSegment[] {
  const display = formatDisplayText(span.text);
  const rawQuery = findQuery.value.trim();
  if (!rawQuery) return [{ text: display, matched: false }];

  const displayQuery = formatDisplayText(rawQuery);
  const lower = display.toLowerCase();
  const qLower = displayQuery.toLowerCase();
  if (!qLower || !lower.includes(qLower)) {
    return [{ text: display, matched: false }];
  }

  const parts: HighlightSegment[] = [];
  let pos = 0;
  while (pos < display.length) {
    const idx = lower.indexOf(qLower, pos);
    if (idx < 0) {
      parts.push({ text: display.slice(pos), matched: false });
      break;
    }
    if (idx > pos) {
      parts.push({ text: display.slice(pos, idx), matched: false });
    }
    parts.push({ text: display.slice(idx, idx + displayQuery.length), matched: true });
    pos = idx + displayQuery.length;
  }
  return parts;
}

// ---------- Keyboard Shortcuts & Drag-Drop ----------

function handleKeydown(ev: KeyboardEvent) {
  // Ignore when this tab is hidden (App.vue keeps tabs mounted via v-show)
  if (!rootRef.value || rootRef.value.offsetParent === null) return;

  if (ev.key === 'F7') {
    ev.preventDefault();
    jumpHunk(ev.shiftKey ? -1 : 1);
  } else if (ev.key === 'F2') {
    ev.preventDefault();
    if (ev.ctrlKey || ev.metaKey) {
      toggleBookmark(activeRowIndex.value);
    } else {
      jumpBookmark(ev.shiftKey ? -1 : 1);
    }
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'f') {
    ev.preventDefault();
    openFindBar();
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'g') {
    ev.preventDefault();
    toggleGotoBar();
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 's') {
    ev.preventDefault();
    if (leftDirty.value) void saveSide('left');
    if (rightDirty.value) void saveSide('right');
  } else if (ev.key === 'Escape') {
    if (showFormatMenu.value) {
      showFormatMenu.value = false;
    } else if (showGoto.value) {
      showGoto.value = false;
    } else if (showFind.value) {
      showFind.value = false;
    }
  }
}

function handleDocumentClick(ev: MouseEvent) {
  if (!showFormatMenu.value) return;
  const target = ev.target as Node | null;
  if (formatMenuRef.value && target && !formatMenuRef.value.contains(target)) {
    showFormatMenu.value = false;
  }
}

watch(
  scrollContainer,
  (el) => {
    resizeObserver?.disconnect();
    resizeObserver = null;
    if (el && typeof ResizeObserver !== 'undefined') {
      resizeObserver = new ResizeObserver(() => {
        rebuildRowElMap();
        scheduleRibbonUpdate();
      });
      resizeObserver.observe(el);
      void nextTick(() => {
        rebuildRowElMap();
        scheduleRibbonUpdate();
      });
    }
  },
  { flush: 'post' },
);

watch([viewMode, filterMode, collapseUnchanged, wordWrap, editRawMode, () => props.fontSize], async () => {
  await nextTick();
  rebuildRowElMap();
  scheduleRibbonUpdate();
});

onMounted(() => {
  window.addEventListener('keydown', handleKeydown);
  window.addEventListener('click', handleDocumentClick);
  void loadBoth();
});

onBeforeUnmount(() => {
  window.removeEventListener('keydown', handleKeydown);
  window.removeEventListener('click', handleDocumentClick);
  if (ribbonRafId != null) window.cancelAnimationFrame(ribbonRafId);
  resizeObserver?.disconnect();
});
</script>

<template>
  <div ref="rootRef" class="session-view">
    <!-- Main Text Diff Toolbar -->
    <div class="session-toolbar">
      <button class="btn sm" @click="jumpHunk(-1)" :title="`${t('prevDiff')} (Shift+F7)`">
        <Icon name="arrowUp" :size="13" /> {{ t('prevDiff') }}
      </button>
      <button class="btn sm" @click="jumpHunk(1)" :title="`${t('nextDiff')} (F7)`">
        <Icon name="arrowDown" :size="13" /> {{ t('nextDiff') }}
      </button>
      <button
        class="btn sm"
        :disabled="bookmarkedRows.size === 0"
        @click="jumpBookmark(1)"
        title="跳转下一书签 (F2 / Shift+F2；点击行号列切换书签)"
      >
        <span class="bm-btn-dot" /> 下一书签<span v-if="bookmarkedRows.size > 0"> ({{ bookmarkedRows.size }})</span>
      </button>
      <div class="toolbar-sep" />

      <button class="btn sm" :class="{ active: filterMode === 'all' && !collapseUnchanged }" @click="setFilterMode('all')">{{ t('filterAll') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'diffs' }" @click="setFilterMode('diffs')">{{ t('filterDiffs') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'context' }" @click="setFilterMode('context')">{{ t('filterContext') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'same' }" @click="setFilterMode('same')">{{ t('filterSame') }}</button>

      <div class="toolbar-sep" />

      <!-- Side-by-Side vs Unified Inline Switcher -->
      <div class="view-segmented" role="group" aria-label="对比视图模式">
        <button
          class="seg-btn"
          :class="{ active: viewMode === 'sideBySide' && !editRawMode }"
          title="左右并排对比（含 IDEA 贝塞尔差异连线）"
          @click="setViewMode('sideBySide')"
        >
          并排
        </button>
        <button
          class="seg-btn"
          :class="{ active: viewMode === 'unified' && !editRawMode }"
          title="统一内联差异视图 (Unified Inline)"
          @click="setViewMode('unified')"
        >
          统一
        </button>
      </div>
      <button
        class="btn sm"
        :class="{ active: collapseUnchanged }"
        title="折叠未变更代码片段（保留差异块上下 ±3 行上下文，可单独点击展开）"
        @click="toggleCollapseUnchanged"
      >
        ⋯ 折叠未变更
        <span v-if="collapseUnchanged && collapsedLineTotal > 0" class="fold-count-pill">{{ collapsedLineTotal }}</span>
      </button>

      <div class="toolbar-sep" />

      <button class="btn sm" :class="{ active: editRawMode }" @click="editRawMode = !editRawMode">
        <Icon name="edit" :size="13" /> {{ editRawMode ? '退出双栏源码编辑' : '直接编辑文本' }}
      </button>
      <button class="btn sm" :disabled="undoStack.length === 0" @click="undo" title="撤销">↶</button>
      <button class="btn sm" :disabled="redoStack.length === 0" @click="redo" title="重做">↷</button>
      <button class="btn sm" @click="copyAll('lr')" title="全量覆盖右侧">全部 →</button>
      <button class="btn sm" @click="copyAll('rl')" title="全量覆盖左侧">← 全部</button>

      <!-- Structured Format & Semantic Sort Dropdown -->
      <div ref="formatMenuRef" class="format-dropdown">
        <button
          class="btn sm"
          :class="{ active: showFormatMenu }"
          title="结构化格式化与语义排序（双侧同步执行）"
          @click.stop="showFormatMenu = !showFormatMenu"
        >
          <Icon name="sparkle" :size="13" /> 格式化/排序 ▾
        </button>
        <div v-if="showFormatMenu" class="format-popover">
          <button class="format-item" @click="applyTransform('json')">
            <span>{ } 格式化 JSON</span>
            <span class="format-hint">2 空格缩进</span>
          </button>
          <button class="format-item" @click="applyTransform('json-sort')">
            <span>⇅ JSON 键排序对比</span>
            <span class="format-hint">递归按字母序</span>
          </button>
          <button class="format-item" @click="applyTransform('xml')">
            <span>&lt;/&gt; 格式化 XML</span>
            <span class="format-hint">标签层级对齐</span>
          </button>
          <div class="format-sep" />
          <button class="format-item" @click="applyTransform('lines-sort')">
            <span>A→Z 按行排序</span>
            <span class="format-hint">字母升序</span>
          </button>
          <button class="format-item" @click="applyTransform('lines-sort-unique')">
            <span>A→Z 按行排序并去重</span>
            <span class="format-hint">移除重复行</span>
          </button>
          <button class="format-item" @click="applyTransform('trim-trailing')">
            <span>✂ 去除行尾空白</span>
            <span class="format-hint">清理空格/Tab</span>
          </button>
        </div>
      </div>

      <div class="toolbar-sep" />

      <button class="btn sm" :class="{ active: showRules }" @click="showRules = !showRules">
        <Icon name="sliders" :size="13" /> {{ t('rules') }}
      </button>
      <button class="btn sm" :class="{ active: showFind }" @click="showFind ? (showFind = false) : openFindBar()" title="查找与替换 (Ctrl+F)">
        <Icon name="search" :size="13" /> {{ t('find') }}
      </button>
      <button class="btn sm" :class="{ active: showGoto }" @click="toggleGotoBar" title="跳转到指定行 (Ctrl+G)">
        # 行号
      </button>
      <button class="btn sm" :class="{ active: wordWrap }" @click="wordWrap = !wordWrap" title="切换长行自动软换行">
        ↩ 软换行
      </button>
      <button class="btn sm" :class="{ active: showWhitespaceLocal }" @click="showWhitespaceLocal = !showWhitespaceLocal" title="显示空格/制表符">
        ¶
      </button>
      <button class="btn sm ghost" @click="clearBoth" title="清空左右两侧内容并重置">
        <Icon name="trash" :size="13" /> 清空重置
      </button>

      <div style="flex: 1" />

      <button class="btn sm" :disabled="!leftDirty" @click="saveSide('left')">
        <Icon name="save" :size="13" /> {{ t('saveLeft') }}<span v-if="leftDirty">*</span>
      </button>
      <button class="btn sm" :disabled="!rightDirty" @click="saveSide('right')">
        <Icon name="save" :size="13" /> {{ t('saveRight') }}<span v-if="rightDirty">*</span>
      </button>
      <button class="btn sm" @click="doExportPatch">{{ t('exportPatch') }}</button>
      <button class="btn sm" @click="doExportHtml">{{ t('exportHtml') }}</button>
      <button class="btn sm" @click="emit('save-session', leftPathInput, rightPathInput)">
        <Icon name="pin" :size="13" /> {{ t('saveSession') }}
      </button>
    </div>

    <!-- Rules Drawer -->
    <div v-if="showRules" class="rules-bar">
      <label class="rule-check"><input v-model="diffOptions.ignoreCase" type="checkbox" @change="computeDiff" /> {{ t('ignoreCase') }}</label>
      <label class="rule-check"><input v-model="diffOptions.ignoreBlankLines" type="checkbox" @change="computeDiff" /> {{ t('ignoreBlankLines') }}</label>
      <label class="rule-check"><input v-model="diffOptions.ignoreComments" type="checkbox" @change="computeDiff" /> {{ t('ignoreComments') }}</label>
      <label class="rule-check"><input v-model="diffOptions.ignoreLineEndings" type="checkbox" @change="computeDiff" /> {{ t('ignoreLineEndings') }}</label>
      <label class="rule-check" title="按完整单词而非单字符高亮行内差异 (IntelliJ IDEA 风格)">
        <input v-model="diffOptions.wordLevelInline" type="checkbox" @change="computeDiff" />
        词级内联差异
      </label>
      <label class="rule-check" title="比较行时忽略纯数字/小数差异">
        <input v-model="diffOptions.ignoreNumbers" type="checkbox" @change="computeDiff" />
        忽略数字
      </label>
      <label class="rule-select">
        {{ t('whitespace') }}:
        <select v-model="diffOptions.whitespace" class="select" @change="computeDiff">
          <option value="exact">{{ t('wsExact') }}</option>
          <option value="ignoreLeading">{{ t('wsLeading') }}</option>
          <option value="ignoreTrailing">{{ t('wsTrailing') }}</option>
          <option value="ignoreChanges">{{ t('wsChanges') }}</option>
          <option value="ignoreAll">{{ t('wsAll') }}</option>
        </select>
      </label>
      <label class="rule-select">
        算法:
        <select v-model="diffOptions.algorithm" class="select" @change="computeDiff">
          <option value="myers">Myers (默认)</option>
          <option value="patience">Patience (结构对齐)</option>
        </select>
      </label>
      <input
        v-model="unimportantRegexInput"
        class="input mono"
        style="width: 210px"
        placeholder="忽略正则如 timestamp=\d+"
        @change="computeDiff"
      />
    </div>

    <!-- Find & Replace Bar -->
    <div v-if="showFind" class="rules-bar">
      <input
        ref="findInputRef"
        v-model="findQuery"
        class="input"
        style="width: 210px"
        placeholder="查找文本 (Enter 下一个 / Shift+Enter 上一个)..."
        @keydown.enter.prevent="findStep($event.shiftKey ? -1 : 1)"
      />
      <span
        v-if="findQuery.trim()"
        class="stat-pill"
        :class="totalMatchCount > 0 ? 'amber' : 'red'"
        :title="`共分布在 ${matchedRowSet.size} 行`"
      >
        {{ totalMatchCount }} 处匹配
      </span>
      <button class="btn sm" @click="findStep(-1)" title="查找上一个 (Shift+Enter)">上一个</button>
      <button class="btn sm" @click="findStep(1)" title="查找下一个 (Enter)">下一个</button>
      <input v-model="replaceQuery" class="input" style="width: 180px" placeholder="替换为..." />
      <button class="btn sm" @click="replaceAll('left')">全部替换(左)</button>
      <button class="btn sm" @click="replaceAll('right')">全部替换(右)</button>
      <button class="btn ghost sm" style="margin-left: auto" @click="showFind = false">
        <Icon name="close" :size="13" />
      </button>
    </div>

    <!-- Go to Line Bar (Ctrl+G) -->
    <div v-if="showGoto" class="rules-bar">
      <span class="rule-select">
        跳转行号 (Ctrl+G):
        <select v-model="gotoSide" class="select" style="width: 82px">
          <option value="left">左侧行</option>
          <option value="right">右侧行</option>
        </select>
      </span>
      <input
        ref="gotoInputRef"
        v-model="gotoLineInput"
        type="number"
        min="1"
        class="input mono"
        style="width: 120px"
        placeholder="输入行号..."
        @keydown.enter.prevent="jumpToLineNumber"
      />
      <button class="btn sm primary" @click="jumpToLineNumber">跳转</button>
      <span style="color: var(--text-muted)">
        共左侧 {{ leftLineTotal }} 行 · 右侧 {{ rightLineTotal }} 行
      </span>
      <button class="btn ghost sm" style="margin-left: auto" @click="showGoto = false">
        <Icon name="close" :size="13" />
      </button>
    </div>

    <!-- Dual Path & Encoding Bar -->
    <div class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <span v-if="leftLabel && !leftPathInput" class="virtual-label" :title="leftLabel">{{ leftLabel }}</span>
        <input
          v-model="leftPathInput"
          class="input mono"
          :placeholder="leftLabel ? '输入本地路径以另存或加载...' : '左侧文件路径 (支持拖拽)...'"
          @keydown.enter="loadSide('left')"
        />
        <button class="btn sm" @click="pasteFromClipboard('left')" title="从剪贴板粘贴到左侧">粘贴</button>
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
        <select v-model="leftEncoding" class="select" style="width: 94px" @change="loadSide('left', leftEncoding)">
          <option v-for="e in ENCODINGS" :key="e" :value="e">{{ e }}</option>
        </select>
        <select v-model="leftEol" class="select" style="width: 64px">
          <option value="LF">LF</option>
          <option value="CRLF">CRLF</option>
          <option value="CR">CR</option>
        </select>
      </div>
      <button class="btn ghost sm" @click="swapSides" :title="t('swap')">
        <Icon name="swap" :size="14" />
      </button>
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <span v-if="rightLabel && !rightPathInput" class="virtual-label" :title="rightLabel">{{ rightLabel }}</span>
        <input
          v-model="rightPathInput"
          class="input mono"
          :placeholder="rightLabel ? '输入本地路径以另存或加载...' : '右侧文件路径 (支持拖拽)...'"
          @keydown.enter="loadSide('right')"
        />
        <button class="btn sm" @click="pasteFromClipboard('right')" title="从剪贴板粘贴到右侧">粘贴</button>
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
        <select v-model="rightEncoding" class="select" style="width: 94px" @change="loadSide('right', rightEncoding)">
          <option v-for="e in ENCODINGS" :key="e" :value="e">{{ e }}</option>
        </select>
        <select v-model="rightEol" class="select" style="width: 64px">
          <option value="LF">LF</option>
          <option value="CRLF">CRLF</option>
          <option value="CR">CR</option>
        </select>
      </div>
    </div>

    <!-- Raw Direct Dual Editor Mode -->
    <div v-if="editRawMode" class="raw-edit-grid">
      <textarea
        v-model="leftText"
        class="raw-textarea"
        :class="{ wrap: wordWrap }"
        spellcheck="false"
        placeholder="在此直接编辑或粘贴左侧文本..."
        @input="leftDirty = true; scheduleRecompute()"
      />
      <textarea
        v-model="rightText"
        class="raw-textarea"
        :class="{ wrap: wordWrap }"
        spellcheck="false"
        placeholder="在此直接编辑或粘贴右侧文本..."
        @input="rightDirty = true; scheduleRecompute()"
      />
    </div>

    <!-- Synchronized Diff Workspace (Side-by-Side with IDEA Bezier Ribbons / Unified Inline) -->
    <div v-else class="td-workspace">
      <!-- Vertical Diff Overview Minimap (Hunks + Search Matches + Bookmarks + Viewport Thumb) -->
      <div class="td-minimap" title="点击快速定位差异、书签或搜索匹配位置" @click="onMinimapClick">
        <div
          class="td-mini-viewport"
          :style="{ top: `${viewportThumb.topPct}%`, height: `${viewportThumb.heightPct}%` }"
        />
        <template v-if="diffResult && diffResult.rows.length > 0">
          <div
            v-for="h in diffResult.hunks"
            :key="`h-${h.id}`"
            class="td-mini-block"
            :class="`k-${h.kind}`"
            :style="{
              top: `${(h.startRow / diffResult.rows.length) * 100}%`,
              height: `${Math.max(1.2, ((h.endRow - h.startRow + 1) / diffResult.rows.length) * 100)}%`,
            }"
          />
          <div
            v-for="mIdx in minimapMatchRows"
            :key="`m-${mIdx}`"
            class="td-mini-mark find"
            :style="{ top: `${(mIdx / diffResult.rows.length) * 100}%` }"
          />
          <div
            v-for="bIdx in sortedBookmarks"
            :key="`b-${bIdx}`"
            class="td-mini-mark bm"
            :style="{ top: `${(bIdx / diffResult.rows.length) * 100}%` }"
          />
        </template>
      </div>

      <!-- Synchronized Diff Table (Side-by-Side or Unified Inline) -->
      <div
        ref="scrollContainer"
        class="td-scroll"
        :class="{ wrap: wordWrap }"
        :style="{ fontSize: `${fontSize || 13}px` }"
        @scroll="onScroll"
      >
        <div v-if="sideDisplayItems.length > 0" class="td-rows-wrap">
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

          <!-- SIDE-BY-SIDE VIEW -->
          <template v-if="viewMode === 'sideBySide'">
            <template
              v-for="item in sideDisplayItems"
              :key="item.type === 'fold' ? `f-${item.id}` : `r-${item.row.rowIndex}`"
            >
              <!-- Collapsible Unchanged Fragment Expand Bar -->
              <div
                v-if="item.type === 'fold'"
                class="td-fold-bar"
                title="点击展开此未变更代码片段"
                @click="expandFold(item.id)"
              >
                <span class="fold-dots">⋯</span>
                <span>展开 {{ item.count }} 行未变更代码</span>
                <span v-if="item.leftRange || item.rightRange" class="fold-range">
                  ({{ [item.leftRange, item.rightRange].filter(Boolean).join(' · ') }})
                </span>
                <span class="fold-dots">⋯</span>
              </div>

              <!-- Side-by-Side Row -->
              <div
                v-else
                :data-row="item.row.rowIndex"
                class="td-row"
                :class="[
                  `k-${item.row.kind}`,
                  {
                    active: activeRowIndex === item.row.rowIndex,
                    'find-match': matchedRowSet.has(item.row.rowIndex),
                    bookmarked: bookmarkedRows.has(item.row.rowIndex),
                    'hunk-hovered': item.row.hunkId != null && hoveredHunkId === item.row.hunkId,
                  },
                ]"
                @click="activeRowIndex = item.row.rowIndex"
                @mouseenter="onRowHover(item.row.hunkId)"
                @mouseleave="onRowHover(null)"
              >
                <!-- Left Line Number Gutter (click to toggle bookmark) -->
                <div
                  class="td-ln"
                  :class="{ bookmarked: bookmarkedRows.has(item.row.rowIndex) }"
                  title="点击切换行书签 (F2 跳转)"
                  @click.stop="toggleBookmark(item.row.rowIndex)"
                >
                  <span v-if="bookmarkedRows.has(item.row.rowIndex)" class="bm-dot" aria-hidden="true" />
                  <span>{{ item.row.leftLineNo ?? '' }}</span>
                </div>

                <!-- Left Code Cell (double-click for inline line editing) -->
                <div
                  class="td-code left"
                  :class="{ empty: item.row.leftText == null, editing: isEditingCell(item.row.rowIndex, 'left') }"
                  title="双击可直接在行内编辑此行"
                  @dblclick.stop="startInlineEdit(item.row, 'left')"
                >
                  <input
                    v-if="isEditingCell(item.row.rowIndex, 'left')"
                    :ref="setInlineInputRef"
                    v-model="editingValue"
                    class="td-inline-input"
                    spellcheck="false"
                    @keydown.enter.prevent.stop="commitInlineEdit"
                    @keydown.escape.prevent.stop="cancelInlineEdit"
                    @blur="commitInlineEdit"
                    @click.stop
                  />
                  <template v-else-if="item.row.leftSpans">
                    <span
                      v-for="(sp, si) in item.row.leftSpans"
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
                    v-else-if="item.row.leftText != null"
                    v-html="renderHighlightedLine(item.row.leftText, leftLang)"
                  />
                </div>

                <!-- Center Hunk & Single-Line Copy Gutter (Iconic BC Arrows + IDEA Bezier Ribbons) -->
                <div class="td-mid">
                  <template v-if="hunkStartRowMap.has(item.row.rowIndex)">
                    <button
                      class="hunk-btn lr"
                      title="将此差异块从左复制到右"
                      @click.stop="copyHunk(hunkStartRowMap.get(item.row.rowIndex)!, 'lr')"
                    >→</button>
                    <button
                      class="hunk-btn rl"
                      title="将此差异块从右复制到左"
                      @click.stop="copyHunk(hunkStartRowMap.get(item.row.rowIndex)!, 'rl')"
                    >←</button>
                  </template>
                  <template v-else-if="item.row.kind !== 'equal' && item.row.kind !== 'unimportant'">
                    <button
                      class="hunk-btn lr single"
                      title="仅复制此行 L→R"
                      @click.stop="copySingleLine(item.row, 'lr')"
                    >→</button>
                    <button
                      class="hunk-btn rl single"
                      title="仅复制此行 R→L"
                      @click.stop="copySingleLine(item.row, 'rl')"
                    >←</button>
                  </template>
                </div>

                <!-- Right Line Number Gutter (click to toggle bookmark) -->
                <div
                  class="td-ln"
                  :class="{ bookmarked: bookmarkedRows.has(item.row.rowIndex) }"
                  title="点击切换行书签 (F2 跳转)"
                  @click.stop="toggleBookmark(item.row.rowIndex)"
                >
                  <span v-if="bookmarkedRows.has(item.row.rowIndex)" class="bm-dot" aria-hidden="true" />
                  <span>{{ item.row.rightLineNo ?? '' }}</span>
                </div>

                <!-- Right Code Cell (double-click for inline line editing) -->
                <div
                  class="td-code right"
                  :class="{ empty: item.row.rightText == null, editing: isEditingCell(item.row.rowIndex, 'right') }"
                  title="双击可直接在行内编辑此行"
                  @dblclick.stop="startInlineEdit(item.row, 'right')"
                >
                  <input
                    v-if="isEditingCell(item.row.rowIndex, 'right')"
                    :ref="setInlineInputRef"
                    v-model="editingValue"
                    class="td-inline-input"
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
                      :class="{ 'inline-chg-r': sp.changed }"
                    >
                      <template v-for="(seg, gi) in splitSpanForFind(sp)" :key="gi">
                        <mark v-if="seg.matched" class="find-hl">{{ seg.text }}</mark>
                        <template v-else>{{ seg.text }}</template>
                      </template>
                    </span>
                  </template>
                  <span
                    v-else-if="item.row.rightText != null"
                    v-html="renderHighlightedLine(item.row.rightText, rightLang)"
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
              <!-- Collapsible Unchanged Fold Bar -->
              <div
                v-if="uItem.type === 'fold'"
                class="td-fold-bar"
                title="点击展开此未变更代码片段"
                @click="expandFold(uItem.id)"
              >
                <span class="fold-dots">⋯</span>
                <span>展开 {{ uItem.count }} 行未变更代码</span>
                <span v-if="uItem.leftRange || uItem.rightRange" class="fold-range">
                  ({{ [uItem.leftRange, uItem.rightRange].filter(Boolean).join(' · ') }})
                </span>
                <span class="fold-dots">⋯</span>
              </div>

              <!-- Unified Hunk Header Bar with Hunk Copy Controls -->
              <div v-else-if="uItem.type === 'hunkHeader'" class="td-unified-hunk">
                <span class="td-uh-range">
                  @@ -{{ uItem.hunk.leftStartLine }},{{ uItem.hunk.leftLineCount }} +{{ uItem.hunk.rightStartLine }},{{ uItem.hunk.rightLineCount }} @@
                </span>
                <span class="td-uh-tag" :class="`dk-${uItem.hunk.kind}`">
                  {{ uItem.hunk.kind === 'changed' ? '修改' : uItem.hunk.kind === 'rightOnly' ? '仅右侧' : '仅左侧' }}
                </span>
                <div style="flex: 1" />
                <button
                  class="btn sm"
                  title="将此差异块从左复制到右"
                  @click.stop="copyHunk(uItem.hunk, 'lr')"
                >
                  应用 L→R
                </button>
                <button
                  class="btn sm"
                  title="将此差异块从右复制到左"
                  @click.stop="copyHunk(uItem.hunk, 'rl')"
                >
                  应用 R→L
                </button>
              </div>

              <!-- Unified Inline Row -->
              <div
                v-else
                :data-row="uItem.line.row.rowIndex"
                class="td-urow"
                :class="[
                  `uk-${uItem.line.lineKind}`,
                  {
                    active: activeRowIndex === uItem.line.row.rowIndex,
                    'find-match': matchedRowSet.has(uItem.line.row.rowIndex),
                    bookmarked: bookmarkedRows.has(uItem.line.row.rowIndex),
                  },
                ]"
                @click="activeRowIndex = uItem.line.row.rowIndex"
              >
                <div
                  class="td-ln"
                  :class="{ bookmarked: bookmarkedRows.has(uItem.line.row.rowIndex) }"
                  title="点击切换行书签 (F2 跳转)"
                  @click.stop="toggleBookmark(uItem.line.row.rowIndex)"
                >
                  <span v-if="bookmarkedRows.has(uItem.line.row.rowIndex)" class="bm-dot" aria-hidden="true" />
                  <span>{{ uItem.line.leftLineNo ?? '' }}</span>
                </div>
                <div
                  class="td-ln"
                  :class="{ bookmarked: bookmarkedRows.has(uItem.line.row.rowIndex) }"
                  title="点击切换行书签 (F2 跳转)"
                  @click.stop="toggleBookmark(uItem.line.row.rowIndex)"
                >
                  <span>{{ uItem.line.rightLineNo ?? '' }}</span>
                </div>
                <div class="td-uprefix" :class="`pk-${uItem.line.lineKind}`">{{ uItem.line.prefix }}</div>
                <div
                  class="td-ucode"
                  :class="{
                    editing: isEditingCell(uItem.line.row.rowIndex, uItem.line.side === 'left' ? 'left' : 'right'),
                  }"
                  title="双击可直接在行内编辑此行"
                  @dblclick.stop="startInlineEdit(uItem.line.row, uItem.line.side === 'left' ? 'left' : 'right')"
                >
                  <input
                    v-if="isEditingCell(uItem.line.row.rowIndex, uItem.line.side === 'left' ? 'left' : 'right')"
                    :ref="setInlineInputRef"
                    v-model="editingValue"
                    class="td-inline-input"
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
                        'inline-chg-l': sp.changed && uItem.line.lineKind === 'removed',
                        'inline-chg-r': sp.changed && uItem.line.lineKind === 'added',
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
                    v-html="renderHighlightedLine(uItem.line.text, uItem.line.side === 'left' ? leftLang : rightLang)"
                  />
                </div>
              </div>
            </template>
          </template>
        </div>

        <div v-if="sideDisplayItems.length === 0" class="empty-state">
          <Icon name="check" :size="36" style="color: var(--diff-green)" />
          <div>{{ t('noDiffs') }}</div>
        </div>
      </div>
    </div>

    <!-- Iconic Beyond Compare Bottom Line-by-Line Detail Inspector + Single-Line Copy -->
    <div v-if="activeRow" class="line-detail-panel">
      <div class="ld-header">
        <div class="ld-header-left">
          <span>{{ t('lineDetail') }}</span>
          <span class="ld-hint">（双击正文行可实时编辑）</span>
        </div>
        <div class="ld-header-actions">
          <button
            class="btn sm"
            :disabled="activeRow.kind === 'equal'"
            title="仅将当前选中行从左侧复制到右侧"
            @click="copySingleLine(activeRow, 'lr')"
          >
            复制当前行 L→R
          </button>
          <button
            class="btn sm"
            :disabled="activeRow.kind === 'equal'"
            title="仅将当前选中行从右侧复制到左侧"
            @click="copySingleLine(activeRow, 'rl')"
          >
            复制当前行 R→L
          </button>
          <span style="color: var(--text-muted)">
            左行 {{ activeRow.leftLineNo ?? '-' }} · 右行 {{ activeRow.rightLineNo ?? '-' }}
          </span>
        </div>
      </div>
      <div class="ld-line left">
        <span class="ld-tag left">L</span>
        <code class="ld-code selectable">
          <template v-if="activeRow.leftSpans">
            <span v-for="(sp, i) in activeRow.leftSpans" :key="i" :class="{ 'inline-chg-l': sp.changed }">{{ sp.text }}</span>
          </template>
          <template v-else>{{ activeRow.leftText ?? '' }}</template>
        </code>
      </div>
      <div class="ld-line right">
        <span class="ld-tag right">R</span>
        <code class="ld-code selectable">
          <template v-if="activeRow.rightSpans">
            <span v-for="(sp, i) in activeRow.rightSpans" :key="i" :class="{ 'inline-chg-r': sp.changed }">{{ sp.text }}</span>
          </template>
          <template v-else>{{ activeRow.rightText ?? '' }}</template>
        </code>
      </div>
    </div>
  </div>
</template>

<style scoped>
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
  font-size: 10.8px;
  color: var(--text-muted);
}
.format-sep {
  height: 1px;
  background: var(--border-subtle);
  margin: 3px 4px;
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
  font-size: 10px;
  font-family: var(--font-mono);
}

.td-scroll {
  flex: 1;
  overflow: auto;
  font-family: var(--font-mono);
  line-height: 1.52;
  background: var(--bg-panel);
  position: relative;
}
.td-rows-wrap {
  position: relative;
  min-width: 100%;
}

/* Sticky Viewport SVG Layer for IntelliJ IDEA Bezier Connecting Ribbons */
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
.td-fold-bar:hover {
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

/* Unified Inline Diff View */
.td-unified-hunk {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 3px 10px;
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
  font-size: 10px;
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
.td-urow {
  display: grid;
  grid-template-columns: 54px 54px 22px minmax(0, 1fr);
  border-bottom: 1px solid transparent;
  min-height: 21px;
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
  padding: 0 8px;
  white-space: pre;
  overflow-x: hidden;
  user-select: text;
}
.td-ucode.editing {
  padding: 0 2px;
}
.td-row {
  display: grid;
  grid-template-columns: 54px minmax(0, 1fr) 46px 54px minmax(0, 1fr);
  border-bottom: 1px solid transparent;
  min-height: 21px;
}
.td-row.active {
  outline: 1px solid var(--accent);
  outline-offset: -1px;
}
.td-row.find-match .td-ln {
  box-shadow: inset 2px 0 0 var(--diff-amber);
}
.td-row.find-match .td-code {
  box-shadow: inset 0 0 0 1px rgba(245, 158, 11, 0.25);
}

.td-ln {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 4px;
  padding: 0 7px 0 4px;
  text-align: right;
  color: var(--text-muted);
  background: var(--bg-gutter);
  border-right: 1px solid var(--border-subtle);
  font-size: 11.2px;
  user-select: none;
  cursor: pointer;
}
.td-ln:hover {
  color: var(--text-primary);
  background: var(--bg-hover);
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
  padding: 0 8px;
  white-space: pre;
  overflow-x: hidden;
  text-overflow: clip;
  user-select: text;
}
.td-scroll.wrap .td-code,
.td-scroll.wrap .td-ucode {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  word-break: break-word;
}
.td-code.editing {
  padding: 0 2px;
}
.td-inline-input {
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
  background: #fde047;
  color: #111318;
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
.hunk-btn.single {
  opacity: 0;
  transition: opacity 0.12s ease;
}
.td-row:hover .hunk-btn.single,
.td-row.active .hunk-btn.single {
  opacity: 0.85;
}
.hunk-btn.single:hover {
  opacity: 1;
}
.hunk-btn.lr:hover {
  background: var(--diff-green-bg);
  border-color: var(--diff-green);
  color: var(--diff-green);
}
.hunk-btn.rl:hover {
  background: var(--diff-purple-bg);
  border-color: var(--diff-purple);
  color: var(--diff-purple);
}

.line-detail-panel {
  border-top: 1px solid var(--border);
  background: var(--bg-surface);
  flex-shrink: 0;
}
.ld-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 3px 10px;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
}
.ld-header-left {
  display: flex;
  align-items: center;
  gap: 6px;
}
.ld-hint {
  font-weight: 400;
  color: var(--text-muted);
}
.ld-header-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}
.ld-line {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 2px 10px;
  font-family: var(--font-mono);
  font-size: 12.2px;
  white-space: pre;
  overflow-x: auto;
}
.ld-line.left {
  border-bottom: 1px solid var(--border-subtle);
}
.ld-tag {
  font-size: 10px;
  font-weight: 700;
  padding: 0 5px;
  border-radius: 3px;
  flex-shrink: 0;
}
.ld-tag.left {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.ld-tag.right {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.ld-code {
  flex: 1;
}
</style>
