<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, triggerRef, watch } from 'vue';
import Icon from './Icon.vue';
import SessionContextMenu, { type SessionCtxMenuState } from './SessionContextMenu.vue';
import { t, tr } from '../i18n';
import {
  exportThreeWayMergeHtml,
  isTauriRuntime,
  mergeThreeWayEx,
  mergeThreeWayStructured,
  pickFile,
  readLargeTextThreeWayWindow,
  readTextFile,
  saveExportReport,
  saveFileDialog,
  saveTextFile,
} from '../api/ipc';
import { isDocumentPath, plainExportName } from '../utils/documentKinds';
import type {
  InlineSpan,
  MergeHunk,
  MergeOptions,
  MergeRegexRule,
  MergeResolution,
  SessionKind,
  StructuredFormat,
  StructuredMergeResult,
  ThreeWayAlignmentAnchor,
  ThreeWayMergeResult,
} from '../api/types';
import { basename, countLines, detectLanguage, highlightCodeLine } from '../utils/format';
import { clampPopoverToViewport } from '../utils/popoverPosition';
import { isPotentiallyUnsafeRegex } from '../utils/safeRegex';
import { appConfirm } from '../composables/useAppDialog';
import {
  clearDraftSnapshot,
  formatDraftTime,
  loadDraftSnapshot,
  makeDraftKey,
  MAX_DRAFT_TEXT_CHARS,
  saveDraftSnapshot,
  type TextMergeDraftSnapshot,
} from '../composables/useDraftRecovery';



const ENCODINGS = ['UTF-8', 'UTF-8 BOM', 'GB18030', 'UTF-16 LE', 'UTF-16 BE', 'Windows-1252'];

const props = defineProps<{
  leftPath: string;
  basePath: string;
  rightPath: string;
  outputPath?: string;
  initialLeftText?: string;
  initialBaseText?: string;
  initialRightText?: string;
  fontSize?: number;
  fontFamily?: string;
  tabSize?: number;
  wordWrap?: boolean;
  showLineNumbers?: boolean;
  refreshNonce?: number;
  refreshPaths?: string[];
  defaultOptions?: Record<string, unknown>;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string, base?: string, output?: string): void;
  (e: 'save-session', left: string, right: string, base?: string, output?: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
  (e: 'update-default-options', opts: Record<string, unknown>): void;
  (e: 'dirty-change', dirty: boolean): void;
  (e: 'open-tab', kind: SessionKind, leftPath: string, rightPath: string): void;
}>();

const rootRef = ref<HTMLElement | null>(null);
const leftPathIn = ref(props.leftPath);
const basePathIn = ref(props.basePath);
const rightPathIn = ref(props.rightPath);
const outputPathIn = ref(props.outputPath || '');

const leftText = ref('');
const baseText = ref('');
const rightText = ref('');
const leftSourceFormat = ref('');
const baseSourceFormat = ref('');
const rightSourceFormat = ref('');
const leftExtractionNote = ref('');
const baseExtractionNote = ref('');
const rightExtractionNote = ref('');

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
  const ids = [
    ...new Set([leftSourceFormat.value, baseSourceFormat.value, rightSourceFormat.value].filter(Boolean)),
  ];
  if (ids.length === 0) return '';
  return t('docExtractBanner').replace('{format}', ids.map(formatDisplay).join(' / '));
});
const extractionTitle = computed(() =>
  [leftExtractionNote.value, baseExtractionNote.value, rightExtractionNote.value].filter(Boolean).join('\n'),
);

const localWordWrap = ref(Boolean(props.wordWrap));
const mergeIgnoreCase = ref(false);
const mergeIgnoreWhitespace = ref(false);
const mergeAutoResolveWordLevel = ref(false);
const onlyConflicts = ref(false);
const showLineNums = computed(() => props.showLineNumbers !== false);

// ---------- Regex Auto-Resolve Rules Popover (v1.13) ----------
interface EditableMergeRegexRule extends MergeRegexRule {
  id: string;
  enabled: boolean;
}

const showRegexRulesPopover = ref(false);
const regexRulesPopoverRef = ref<HTMLElement | null>(null);
const regexAutoResolveRules = ref<EditableMergeRegexRule[]>([]);
const newRegexRulePattern = ref('');
const newRegexRulePrefer = ref<'left' | 'right' | 'base'>('left');
const newRegexRuleCaseInsensitive = ref(false);
const newRegexRuleError = ref<string | null>(null);
let nextRegexRuleId = 1;

const enabledRegexRules = computed<MergeRegexRule[]>(() =>
  regexAutoResolveRules.value
    .filter((r) => r.enabled && r.pattern.trim().length > 0)
    .map((r) => ({
      pattern: r.pattern.trim(),
      prefer: r.prefer,
      caseInsensitive: Boolean(r.caseInsensitive),
    })),
);

function clampRegexRulesPopover() {
  if (!showRegexRulesPopover.value) return;
  void nextTick(() => {
    const panel = regexRulesPopoverRef.value?.querySelector<HTMLElement>('.tm-regex-popover') ?? null;
    clampPopoverToViewport(panel);
  });
}

watch(showRegexRulesPopover, (isOpen) => {
  if (!isOpen) return;
  showStructuredPopover.value = false;
  clampRegexRulesPopover();
});

function addRegexAutoResolveRule() {
  const pattern = newRegexRulePattern.value.trim();
  if (!pattern) {
    newRegexRuleError.value = tr('请输入正则表达式', 'Enter a regular expression pattern');
    return;
  }
  const unsafe = isPotentiallyUnsafeRegex(pattern);
  if (unsafe) {
    newRegexRuleError.value = tr('正则表达式存在性能风险，请简化后再添加', 'Unsafe regex pattern; simplify before adding');
    return;
  }
  try {
    new RegExp(pattern, newRegexRuleCaseInsensitive.value ? 'i' : '');
  } catch {
    newRegexRuleError.value = tr('无效的正则表达式语法', 'Invalid regular expression syntax');
    return;
  }
  newRegexRuleError.value = null;
  regexAutoResolveRules.value = [
    ...regexAutoResolveRules.value,
    {
      id: `rr-${nextRegexRuleId++}`,
      pattern,
      prefer: newRegexRulePrefer.value,
      caseInsensitive: newRegexRuleCaseInsensitive.value,
      enabled: true,
    },
  ];
  newRegexRulePattern.value = '';
  void recomputeMerge();
}

function toggleRegexAutoResolveRule(id: string) {
  regexAutoResolveRules.value = regexAutoResolveRules.value.map((r) =>
    r.id === id ? { ...r, enabled: !r.enabled } : r,
  );
  void recomputeMerge();
}

function deleteRegexAutoResolveRule(id: string) {
  regexAutoResolveRules.value = regexAutoResolveRules.value.filter((r) => r.id !== id);
  void recomputeMerge();
}

function clearRegexAutoResolveRules() {
  if (regexAutoResolveRules.value.length === 0) return;
  regexAutoResolveRules.value = [];
  void recomputeMerge();
}

function regexPreferLabel(prefer: 'left' | 'right' | 'base'): string {
  if (prefer === 'left') return tr('采用左侧', 'Prefer Left');
  if (prefer === 'right') return tr('采用右侧', 'Prefer Right');
  return tr('保留基准', 'Prefer Base');
}

// ---------- Large-File (>64 MB) 3-Way Window Streaming Mode ----------
const largeThreeWayActive = ref(false);
const largeThreeWayWindowIdx = ref(0);
const largeThreeWayTotalWindows = ref(1);
const largeThreeWayLinesPerWindow = ref(2000);
const largeThreeWayBaseStart = ref(1);
const largeThreeWayLeftStart = ref(1);
const largeThreeWayRightStart = ref(1);

async function loadLargeThreeWayWindow(targetIdx: number) {
  const lPath = leftPathIn.value.trim();
  const bPath = basePathIn.value.trim();
  const rPath = rightPathIn.value.trim();
  if (!lPath || !bPath || !rPath || !isTauriRuntime()) return;
  try {
    const win = await readLargeTextThreeWayWindow(
      bPath,
      lPath,
      rPath,
      Math.max(0, targetIdx),
      largeThreeWayLinesPerWindow.value,
    );
    largeThreeWayActive.value = true;
    largeThreeWayWindowIdx.value = win.windowIndex;
    largeThreeWayTotalWindows.value = Math.max(1, win.totalWindows);
    largeThreeWayLinesPerWindow.value = win.linesPerWindow;
    largeThreeWayBaseStart.value = win.baseStartLine;
    largeThreeWayLeftStart.value = win.leftStartLine;
    largeThreeWayRightStart.value = win.rightStartLine;
    leftText.value = win.leftLines.join('\n');
    baseText.value = win.baseLines.join('\n');
    rightText.value = win.rightLines.join('\n');
    leftSourceFormat.value = '';
    baseSourceFormat.value = '';
    rightSourceFormat.value = '';
    await recomputeMerge();
    if (topScrollEl.value) topScrollEl.value.scrollTop = 0;
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------- O(visible) Sticky-Viewport 3-Way SVG Bezier Diff Bridge Ribbons ----------
type MergeRibbonTone = 'conflict' | 'left' | 'right' | 'wordMerged' | 'resolved';

interface MergeRibbonPath {
  key: string;
  hunkId: number;
  tone: MergeRibbonTone;
  fillPath: string;
  topPath: string;
  bottomPath: string;
  active: boolean;
  hovered: boolean;
}

const showMergeRibbons = ref(true);
const hoveredMergeHunkId = ref<number | null>(null);
const tmRibbonBox = ref({ width: 0, height: 0 });
const tmRibbons = shallowRef<MergeRibbonPath[]>([]);
let tmRibbonRafId: number | null = null;

function resolveMergeRibbonTone(hunk: MergeHunk): MergeRibbonTone {
  if (hunk.wordAutoMerged) return 'wordMerged';
  if (hunk.regexAutoResolved) return 'resolved';
  if (hunk.kind === 'conflict') {
    return hunk.resolution !== 'unresolved' ? 'resolved' : 'conflict';
  }
  if (hunk.kind === 'leftChanged') return 'left';
  if (hunk.kind === 'rightChanged') return 'right';
  return 'wordMerged';
}

function measurePaneBand(
  paneEl: HTMLElement | null,
  lineCount: number,
  scTop: number,
  fallbackTop: number,
): [number, number] {
  if (!paneEl) return [fallbackTop, fallbackTop + 2.5];
  if (lineCount <= 0) {
    const y = paneEl.getBoundingClientRect().top - scTop + 4;
    return [y, y + 2.5];
  }
  const firstLine = paneEl.firstElementChild as HTMLElement | null;
  const lastLine = paneEl.lastElementChild as HTMLElement | null;
  if (firstLine && lastLine) {
    const y1 = firstLine.getBoundingClientRect().top - scTop;
    const y2 = lastLine.getBoundingClientRect().bottom - scTop;
    if (y2 > y1) return [y1, y2];
  }
  const rect = paneEl.getBoundingClientRect();
  const y1 = rect.top - scTop;
  const y2 = Math.max(y1 + 4, rect.bottom - scTop);
  return [y1, y2];
}

function buildBridgePath(
  x1: number,
  x2: number,
  y1Top: number,
  y1Bot: number,
  y2Top: number,
  y2Bot: number,
): { fillPath: string; topPath: string; bottomPath: string } {
  const span = Math.max(1, x2 - x1);
  const cx1 = +(x1 + span * 0.44).toFixed(2);
  const cx2 = +(x1 + span * 0.56).toFixed(2);
  const sx1 = +x1.toFixed(2);
  const sx2 = +x2.toFixed(2);
  const t1 = +y1Top.toFixed(2);
  const b1 = +y1Bot.toFixed(2);
  const t2 = +y2Top.toFixed(2);
  const b2 = +y2Bot.toFixed(2);
  const topPath = `M ${sx1} ${t1} C ${cx1} ${t1}, ${cx2} ${t2}, ${sx2} ${t2}`;
  const bottomPath = `M ${sx1} ${b1} C ${cx1} ${b1}, ${cx2} ${b2}, ${sx2} ${b2}`;
  const fillPath = `${topPath} L ${sx2} ${b2} C ${cx2} ${b2}, ${cx1} ${b1}, ${sx1} ${b1} Z`;
  return { fillPath, topPath, bottomPath };
}

function updateMergeRibbonsNow() {
  tmRibbonRafId = null;
  const sc = topScrollEl.value;
  if (!sc || !showMergeRibbons.value || !result.value) {
    if (tmRibbons.value.length > 0) tmRibbons.value = [];
    return;
  }

  const vw = Math.max(1, sc.clientWidth);
  const vh = Math.max(1, sc.clientHeight);
  if (tmRibbonBox.value.width !== vw || tmRibbonBox.value.height !== vh) {
    tmRibbonBox.value = { width: vw, height: vh };
  }

  const hunks = result.value.hunks;
  if (hunks.length === 0) {
    if (tmRibbons.value.length > 0) tmRibbons.value = [];
    return;
  }

  const blocks = sc.querySelectorAll<HTMLElement>('.merge-hunk-block');
  if (blocks.length === 0) {
    if (tmRibbons.value.length > 0) tmRibbons.value = [];
    return;
  }

  const scrollTop = sc.scrollTop;
  const minOffset = scrollTop - 48;
  const maxOffset = scrollTop + vh + 48;

  // Binary search first visible hunk block in O(log N)
  let lo = 0;
  let hi = blocks.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const el = blocks[mid];
    if (el.offsetTop + el.offsetHeight < minOffset) lo = mid + 1;
    else hi = mid;
  }

  const scRect = sc.getBoundingClientRect();
  let lbX1 = 0;
  let lbX2 = 0;
  let brX1 = 0;
  let brX2 = 0;
  let bridgesMeasured = false;
  const clampY = (y: number) => Math.max(-48, Math.min(vh + 48, y));
  const out: MergeRibbonPath[] = [];

  for (let i = lo; i < blocks.length; i++) {
    const block = blocks[i];
    if (block.offsetTop > maxOffset) break;

    const hunkIdxAttr = block.getAttribute('data-merge-hunk');
    if (hunkIdxAttr == null) continue;
    const hunkId = Number.parseInt(hunkIdxAttr, 10);
    const hunk = hunks[hunkId] ?? hunks.find((item) => item.id === hunkId);
    if (!hunk || hunk.kind === 'equal') continue;

    const cols = block.querySelector<HTMLElement>('.mh-cols');
    if (!cols) continue;

    if (!bridgesMeasured) {
      const lbBridge = cols.querySelector<HTMLElement>('.mh-bridge-lb');
      const brBridge = cols.querySelector<HTMLElement>('.mh-bridge-br');
      if (!lbBridge || !brBridge) {
        if (tmRibbons.value.length > 0) tmRibbons.value = [];
        return;
      }
      const lbRect = lbBridge.getBoundingClientRect();
      const brRect = brBridge.getBoundingClientRect();
      lbX1 = lbRect.left - scRect.left;
      lbX2 = lbRect.right - scRect.left;
      brX1 = brRect.left - scRect.left;
      brX2 = brRect.right - scRect.left;
      if (lbX2 <= lbX1 || brX2 <= brX1) {
        if (tmRibbons.value.length > 0) tmRibbons.value = [];
        return;
      }
      bridgesMeasured = true;
    }

    const colsTop = cols.getBoundingClientRect().top - scRect.top;
    const leftPane = cols.querySelector<HTMLElement>('.mh-pane.left');
    const basePane = cols.querySelector<HTMLElement>('.mh-pane.base');
    const rightPane = cols.querySelector<HTMLElement>('.mh-pane.right');

    const [lY1Raw, lY2Raw] = measurePaneBand(leftPane, hunk.leftLines.length, scRect.top, colsTop + 4);
    const [bY1Raw, bY2Raw] = measurePaneBand(basePane, hunk.baseLines.length, scRect.top, colsTop + 4);
    const [rY1Raw, rY2Raw] = measurePaneBand(rightPane, hunk.rightLines.length, scRect.top, colsTop + 4);

    if (Math.max(lY2Raw, bY2Raw, rY2Raw) < -24 || Math.min(lY1Raw, bY1Raw, rY1Raw) > vh + 24) {
      continue;
    }

    const lY1 = clampY(lY1Raw);
    const lY2 = clampY(lY2Raw);
    const bY1 = clampY(bY1Raw);
    const bY2 = clampY(bY2Raw);
    const rY1 = clampY(rY1Raw);
    const rY2 = clampY(rY2Raw);

    const tone = resolveMergeRibbonTone(hunk);
    const isActive = activeConflictHunkId.value === hunk.id;
    const isHovered = hoveredMergeHunkId.value === hunk.id;

    const connectLeftBase =
      hunk.kind === 'leftChanged' ||
      hunk.kind === 'bothSame' ||
      hunk.kind === 'conflict' ||
      Boolean(hunk.wordAutoMerged);
    const connectBaseRight =
      hunk.kind === 'rightChanged' ||
      hunk.kind === 'bothSame' ||
      hunk.kind === 'conflict' ||
      Boolean(hunk.wordAutoMerged);

    if (connectLeftBase) {
      const p = buildBridgePath(lbX1, lbX2, lY1, lY2, bY1, bY2);
      out.push({
        key: `lb-${hunk.id}`,
        hunkId: hunk.id,
        tone,
        ...p,
        active: isActive,
        hovered: isHovered,
      });
    }
    if (connectBaseRight) {
      const p = buildBridgePath(brX1, brX2, bY1, bY2, rY1, rY2);
      out.push({
        key: `br-${hunk.id}`,
        hunkId: hunk.id,
        tone,
        ...p,
        active: isActive,
        hovered: isHovered,
      });
    }
  }

  tmRibbons.value = out;
}

function scheduleMergeRibbonUpdate() {
  if (!showMergeRibbons.value) {
    if (tmRibbons.value.length > 0) tmRibbons.value = [];
    return;
  }
  if (tmRibbonRafId != null) return;
  tmRibbonRafId = window.requestAnimationFrame(updateMergeRibbonsNow);
}

function onMergeTopScroll() {
  updateTopViewportThumb();
  scheduleMergeRibbonUpdate();
}

function onMergeHunkHover(hunkId: number | null) {
  if (hoveredMergeHunkId.value !== hunkId) {
    hoveredMergeHunkId.value = hunkId;
    scheduleMergeRibbonUpdate();
  }
}

function toggleMergeRibbons() {
  showMergeRibbons.value = !showMergeRibbons.value;
  if (!showMergeRibbons.value) {
    tmRibbons.value = [];
  } else {
    void nextTick(scheduleMergeRibbonUpdate);
  }
}

// ---------- Tree-Aware Structured 3-Way Semantic Merge (v1.10) ----------
const showStructuredPopover = ref(false);
const structuredPopoverRef = ref<HTMLElement | null>(null);
watch(showStructuredPopover, (isOpen) => {
  if (!isOpen) return;
  showRegexRulesPopover.value = false;
  void nextTick(() => {
    const panel = structuredPopoverRef.value?.querySelector<HTMLElement>('.tm-struct-popover') ?? null;
    clampPopoverToViewport(panel);
  });
});
const structuredFormat = ref<StructuredFormat>('auto');
const structuredRunning = ref(false);
const structuredResult = shallowRef<StructuredMergeResult | null>(null);
const structuredConflictsExpanded = ref(true);

const structuredFileHint = computed<string | null>(() => {
  const candidate =
    leftPathIn.value.trim() ||
    basePathIn.value.trim() ||
    rightPathIn.value.trim() ||
    outputPathIn.value.trim();
  return candidate || null;
});

async function runStructuredMerge() {
  if (structuredRunning.value) return;
  structuredRunning.value = true;
  try {
    const res = await mergeThreeWayStructured(
      leftText.value,
      baseText.value,
      rightText.value,
      structuredFormat.value,
      structuredFileHint.value,
    );
    structuredResult.value = res;
    structuredConflictsExpanded.value = res.conflicts.length > 0;
    showStructuredPopover.value = false;
    if (!res.usedStructuredEngine) {
      emit(
        'notify',
        tr(
          '未能按结构化格式解析当前内容，已回退至行级三路合并结果',
          'Could not parse as structured format; fell back to line-based 3-way merge',
        ),
        'info',
      );
    } else if (res.conflictCount === 0) {
      emit(
        'notify',
        `${tr('结构化语义合并完成，无冲突', 'Structured semantic merge completed with no conflicts')} (${res.format.toUpperCase()})`,
        'success',
      );
    } else {
      emit(
        'notify',
        `${tr('结构化语义合并完成', 'Structured semantic merge finished')}: ${res.autoMergedPaths} ${tr('处自动合并', 'auto-merged')}, ${res.conflictCount} ${tr('处路径冲突', 'path conflicts')}`,
        'info',
      );
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    structuredRunning.value = false;
  }
}

async function applyStructuredMergeResult() {
  const res = structuredResult.value;
  if (!res) return;
  if (!(await confirmOverwriteFreeEdit())) return;
  pushMergeUndo();
  customOutputText.value = res.mergedText;
  customOutputMode.value = true;
  customOutputDirty.value = true;
  hasManualResolutions.value = true;
  updateStatus();
  emit(
    'notify',
    `${tr('已将结构化合并结果写入合并输出编辑器', 'Applied structured merge result to merged output editor')} (${res.format.toUpperCase()})`,
    'success',
  );
}

// ---------- 3-Way Manual Block Alignment Anchors (B9) ----------
const manualAnchors = ref<ThreeWayAlignmentAnchor[]>([]);
const showAnchorBar = ref(false);
const anchorLeftInput = ref('');
const anchorBaseInput = ref('');
const anchorRightInput = ref('');

function parsePositiveLineOpt(raw: string | number): number | null {
  const trimmed = String(raw ?? '').trim();
  if (!trimmed) return null;
  const n = Number.parseInt(trimmed, 10);
  if (!Number.isFinite(n) || n < 1) return null;
  return n;
}

function addManualAnchorFromInputs() {
  const leftLine = parsePositiveLineOpt(anchorLeftInput.value);
  const baseLine = parsePositiveLineOpt(anchorBaseInput.value);
  const rightLine = parsePositiveLineOpt(anchorRightInput.value);
  const filledCount = (leftLine != null ? 1 : 0) + (baseLine != null ? 1 : 0) + (rightLine != null ? 1 : 0);
  if (filledCount < 2) {
    emit(
      'notify',
      tr('请至少在两栏输入有效的正整数行号（1 起始）', 'Enter at least two valid 1-based line numbers'),
      'info',
    );
    return;
  }
  upsertThreeWayAnchor({ baseLine, leftLine, rightLine });
  anchorLeftInput.value = '';
  anchorBaseInput.value = '';
  anchorRightInput.value = '';
}

function upsertThreeWayAnchor(anchor: ThreeWayAlignmentAnchor) {
  const next = manualAnchors.value.filter(
    (a) =>
      !(
        (a.baseLine ?? null) === (anchor.baseLine ?? null) &&
        (a.leftLine ?? null) === (anchor.leftLine ?? null) &&
        (a.rightLine ?? null) === (anchor.rightLine ?? null)
      ),
  );
  next.push({
    baseLine: anchor.baseLine ?? null,
    leftLine: anchor.leftLine ?? null,
    rightLine: anchor.rightLine ?? null,
  });
  next.sort(
    (a, b) =>
      (a.baseLine ?? a.leftLine ?? a.rightLine ?? 0) -
      (b.baseLine ?? b.leftLine ?? b.rightLine ?? 0),
  );
  manualAnchors.value = next;
  void recomputeMerge();
  emit(
    'notify',
    `${tr('已添加手动对齐锚点', 'Added alignment anchor')}: L${anchor.leftLine ?? '-'} · B${anchor.baseLine ?? '-'} · R${anchor.rightLine ?? '-'}`,
    'success',
  );
}

function pinHunkStartAnchor(hunk: MergeHunk) {
  showAnchorBar.value = true;
  upsertThreeWayAnchor({
    leftLine: hunk.leftStart >= 1 ? hunk.leftStart : null,
    baseLine: hunk.baseStart >= 1 ? hunk.baseStart : null,
    rightLine: hunk.rightStart >= 1 ? hunk.rightStart : null,
  });
}

function pickLineForAnchor(side: 'left' | 'base' | 'right', lineNo: number) {
  if (!showAnchorBar.value) return;
  if (side === 'left') anchorLeftInput.value = String(lineNo);
  else if (side === 'base') anchorBaseInput.value = String(lineNo);
  else anchorRightInput.value = String(lineNo);
}

function removeManualAnchor(idx: number) {
  manualAnchors.value = manualAnchors.value.filter((_, i) => i !== idx);
  void recomputeMerge();
}

function clearManualAnchors() {
  if (manualAnchors.value.length === 0) return;
  manualAnchors.value = [];
  void recomputeMerge();
  emit('notify', tr('已清除全部手动对齐锚点', 'Cleared all alignment anchors'), 'info');
}

// ---------- Syntax Highlighting (safe single-pass LRU cache) ----------
const mergeLang = computed<string>(() => {
  for (const p of [leftPathIn.value, basePathIn.value, rightPathIn.value, outputPathIn.value]) {
    const detected = detectLanguage(p.trim());
    if (detected !== 'plaintext') return detected;
  }
  return 'plaintext';
});

const mergeHighlightCache = new Map<string, string>();
const MAX_MERGE_HIGHLIGHT_CACHE = 2500;

watch(mergeLang, () => {
  mergeHighlightCache.clear();
});

function renderMergeCode(text: string): string {
  if (!text) return '&nbsp;';
  const lang = mergeLang.value;
  const key = `${lang}\0${text}`;
  const cached = mergeHighlightCache.get(key);
  if (cached !== undefined) {
    mergeHighlightCache.delete(key);
    mergeHighlightCache.set(key, cached);
    return cached;
  }
  const rendered = highlightCodeLine(text, lang);
  if (mergeHighlightCache.size >= MAX_MERGE_HIGHLIGHT_CACHE) {
    let evict = Math.floor(MAX_MERGE_HIGHLIGHT_CACHE / 4);
    for (const k of mergeHighlightCache.keys()) {
      mergeHighlightCache.delete(k);
      if (--evict <= 0) break;
    }
  }
  mergeHighlightCache.set(key, rendered);
  return rendered;
}

// ---------- Unchanged Context Code Folding ----------
const MERGE_FOLD_CONTEXT = 3;
const MERGE_FOLD_MIN_LINES = 8;
const foldUnchangedHunks = ref(false);
const expandedEqualHunks = shallowRef<Set<number>>(new Set());

function toggleFoldUnchangedHunks() {
  foldUnchangedHunks.value = !foldUnchangedHunks.value;
  expandedEqualHunks.value = new Set();
  void nextTick(() => {
    updateTopViewportThumb();
    scheduleMergeRibbonUpdate();
  });
}

function expandEqualHunk(hunkId: number) {
  const next = new Set(expandedEqualHunks.value);
  next.add(hunkId);
  expandedEqualHunks.value = next;
  void nextTick(() => {
    updateTopViewportThumb();
    scheduleMergeRibbonUpdate();
  });
}

function isEqualHunkFolded(hunk: MergeHunk): boolean {
  if (!foldUnchangedHunks.value || hunk.kind !== 'equal') return false;
  if (expandedEqualHunks.value.has(hunk.id)) return false;
  const maxLen = Math.max(hunk.leftLines.length, hunk.baseLines.length, hunk.rightLines.length);
  return maxLen > MERGE_FOLD_MIN_LINES;
}

function getEqualFoldInfo(hunk: MergeHunk): { headCount: number; hiddenCount: number; tailStart: number } {
  const total = Math.max(hunk.leftLines.length, hunk.baseLines.length, hunk.rightLines.length);
  const headCount = MERGE_FOLD_CONTEXT;
  const tailStart = Math.max(headCount, total - MERGE_FOLD_CONTEXT);
  return {
    headCount,
    hiddenCount: Math.max(0, tailStart - headCount),
    tailStart,
  };
}

// ---------- Interactive Conflict & Diff Minimap ----------
interface MergeMinimapMarker {
  id: number;
  kind: MergeHunk['kind'];
  resolved: boolean;
  topPct: number;
  heightPct: number;
}

const topScrollEl = ref<HTMLElement | null>(null);
const topViewportThumb = ref({ topPct: 0, heightPct: 100 });
let topScrollResizeObs: ResizeObserver | null = null;

function updateTopViewportThumb() {
  const el = topScrollEl.value;
  if (!el || el.scrollHeight <= 0) {
    topViewportThumb.value = { topPct: 0, heightPct: 100 };
    return;
  }
  const sh = el.scrollHeight;
  const ch = el.clientHeight;
  const topPct = Math.max(0, Math.min(100, (el.scrollTop / sh) * 100));
  const heightPct = Math.max(4, Math.min(100, (ch / sh) * 100));
  topViewportThumb.value = { topPct, heightPct };
}

function hunkVisualLines(h: MergeHunk): number {
  if (isEqualHunkFolded(h)) {
    return MERGE_FOLD_CONTEXT * 2 + 1;
  }
  return Math.max(1, h.leftLines.length, h.baseLines.length, h.rightLines.length);
}

const minimapMarkers = computed<MergeMinimapMarker[]>(() => {
  const hunks = visibleMergeHunks.value;
  if (hunks.length === 0) return [];
  let totalWeight = 0;
  const weights = hunks.map((h) => {
    const w = hunkVisualLines(h);
    totalWeight += w;
    return w;
  });
  if (totalWeight <= 0) return [];
  const out: MergeMinimapMarker[] = [];
  let cursor = 0;
  for (let i = 0; i < hunks.length; i++) {
    const h = hunks[i];
    const w = weights[i];
    if (h.kind !== 'equal') {
      out.push({
        id: h.id,
        kind: h.kind,
        resolved: h.kind === 'conflict' && h.resolution !== 'unresolved',
        topPct: (cursor / totalWeight) * 100,
        heightPct: Math.max(1.2, (w / totalWeight) * 100),
      });
    }
    cursor += w;
  }
  return out;
});

function jumpToMergeHunk(hunkId: number) {
  const h = result.value?.hunks.find((item) => item.id === hunkId);
  if (h?.kind === 'conflict') {
    activeConflictHunkId.value = hunkId;
  }
  const el = rootRef.value?.querySelector(`[data-merge-hunk="${hunkId}"]`) as HTMLElement | null;
  if (el) el.scrollIntoView({ block: 'center', behavior: 'smooth' });
}

function onMinimapClick(ev: MouseEvent) {
  const rail = ev.currentTarget as HTMLElement | null;
  const scroller = topScrollEl.value;
  if (!rail || !scroller) return;
  const rect = rail.getBoundingClientRect();
  if (rect.height <= 0) return;
  const ratio = Math.max(0, Math.min(1, (ev.clientY - rect.top) / rect.height));
  scroller.scrollTop = Math.max(0, ratio * scroller.scrollHeight - scroller.clientHeight / 2);
  updateTopViewportThumb();
}

watch(topScrollEl, (el) => {
  topScrollResizeObs?.disconnect();
  topScrollResizeObs = null;
  if (!el) return;
  updateTopViewportThumb();
  scheduleMergeRibbonUpdate();
  if (typeof ResizeObserver !== 'undefined') {
    topScrollResizeObs = new ResizeObserver(() => {
      updateTopViewportThumb();
      scheduleMergeRibbonUpdate();
    });
    topScrollResizeObs.observe(el);
  }
});

/** Lightweight character/prefix-suffix inline diff highlighting for 3-way conflict panes vs Base. */
function inlineSpansAgainst(line: string, refLine: string | undefined): InlineSpan[] {
  if (refLine === undefined || refLine === line) return [{ text: line || ' ', changed: false }];
  let p = 0;
  const maxP = Math.min(line.length, refLine.length);
  while (p < maxP && line.charCodeAt(p) === refLine.charCodeAt(p)) p++;
  let s = 0;
  while (
    s < line.length - p &&
    s < refLine.length - p &&
    line.charCodeAt(line.length - 1 - s) === refLine.charCodeAt(refLine.length - 1 - s)
  ) {
    s++;
  }
  const out: InlineSpan[] = [];
  if (p > 0) out.push({ text: line.slice(0, p), changed: false });
  const mid = line.slice(p, line.length - s);
  if (mid.length > 0) out.push({ text: mid, changed: true });
  if (s > 0) out.push({ text: line.slice(line.length - s), changed: false });
  return out.length > 0 ? out : [{ text: line || ' ', changed: false }];
}

const hunkInlineSpanCache = new WeakMap<
  MergeHunk,
  { left: Map<number, InlineSpan[]>; right: Map<number, InlineSpan[]> }
>();

function getHunkInlineSpans(
  hunk: MergeHunk,
  side: 'left' | 'right',
  lineIdx: number,
  line: string,
): InlineSpan[] {
  let entry = hunkInlineSpanCache.get(hunk);
  if (!entry) {
    entry = { left: new Map(), right: new Map() };
    hunkInlineSpanCache.set(hunk, entry);
  }
  const sideCache = entry[side];
  const cached = sideCache.get(lineIdx);
  if (cached) return cached;
  const spans = inlineSpansAgainst(line, hunk.baseLines[lineIdx]);
  sideCache.set(lineIdx, spans);
  return spans;
}

async function doExportMergeHtml() {
  if (!result.value) return;
  try {
    const html = await exportThreeWayMergeHtml(
      t('textMerge'),
      leftPathIn.value || 'LEFT',
      basePathIn.value || 'BASE',
      rightPathIn.value || 'RIGHT',
      result.value,
    );
    const saved = await saveExportReport(`merge-report-${Date.now()}.html`, html, 'HTML Report', ['html']);
    if (saved) emit('notify', `${t('exportHtml')}: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}
watch(
  () => props.wordWrap,
  (v) => {
    if (v != null) localWordWrap.value = v;
  },
);

// Preserved encoding / EOL / BOM from source files (prefer Left -> Base -> Right)
const outputEncoding = ref('UTF-8');
const outputEol = ref('LF');
const outputBom = ref(false);

const result = shallowRef<ThreeWayMergeResult | null>(null);
const customOutputMode = ref(false);
const customOutputText = ref('');
const customOutputDirty = ref(false);
const hasManualResolutions = ref(false);
const activeConflictHunkId = ref<number | null>(null);

watch([localWordWrap, showLineNums, activeConflictHunkId, onlyConflicts], () => {
  void nextTick(() => {
    updateTopViewportThumb();
    scheduleMergeRibbonUpdate();
  });
});

interface MergeUndoSnapshot {
  hunkStates: Array<{ id: number; resolution: MergeResolution }>;
  customOutputMode: boolean;
  customOutputText: string | null;
  customOutputDirty: boolean;
  hasManualResolutions: boolean;
}

const initialHunkMergedLines = new WeakMap<MergeHunk, string[]>();
const undoStack = shallowRef<MergeUndoSnapshot[]>([]);
const redoStack = shallowRef<MergeUndoSnapshot[]>([]);
const MAX_UNDO_STEPS = 50;
const MAX_UNDO_CUSTOM_TEXT_CHARS = 8 * 1024 * 1024;
let customUndoCaptured = false;
let customUndoResetTimer: number | null = null;
const customGutterEl = ref<HTMLElement | null>(null);
const customEditorEl = ref<HTMLTextAreaElement | null>(null);
const previewScrollEl = ref<HTMLElement | null>(null);
const previewScrollTop = ref(0);
const previewViewportH = ref(360);
const customEditorScrollTop = ref(0);
const customEditorViewportH = ref(360);
let previewResizeObserver: ResizeObserver | null = null;
let customEditorResizeObserver: ResizeObserver | null = null;

function trimUndoHistory(stack: MergeUndoSnapshot[]): MergeUndoSnapshot[] {
  const sliced = stack.length > MAX_UNDO_STEPS ? stack.slice(-MAX_UNDO_STEPS) : stack;
  let totalChars = 0;
  for (const s of sliced) totalChars += s.customOutputText ? s.customOutputText.length : 0;
  if (totalChars <= MAX_UNDO_CUSTOM_TEXT_CHARS || sliced.length <= 1) return sliced;
  let start = 0;
  while (totalChars > MAX_UNDO_CUSTOM_TEXT_CHARS && start < sliced.length - 1) {
    const ct = sliced[start].customOutputText;
    if (ct) totalChars -= ct.length;
    start++;
  }
  return sliced.slice(start);
}

function captureMergeSnapshot(): MergeUndoSnapshot {
  const hunks = result.value?.hunks ?? [];
  const storeCustomText = customOutputMode.value || customOutputDirty.value;
  return {
    hunkStates: hunks.map((h) => ({
      id: h.id,
      resolution: h.resolution,
    })),
    customOutputMode: customOutputMode.value,
    customOutputText: storeCustomText ? customOutputText.value : null,
    customOutputDirty: customOutputDirty.value,
    hasManualResolutions: hasManualResolutions.value,
  };
}

function restoreMergeSnapshot(snap: MergeUndoSnapshot) {
  if (result.value) {
    const byId = new Map(snap.hunkStates.map((s) => [s.id, s]));
    for (const h of result.value.hunks) {
      const saved = byId.get(h.id);
      if (saved) {
        if (
          saved.resolution === 'takeLeft' ||
          saved.resolution === 'takeRight' ||
          saved.resolution === 'takeBase' ||
          saved.resolution === 'takeLeftRight' ||
          saved.resolution === 'takeRightLeft'
        ) {
          applyHunkChoice(h, saved.resolution);
        } else {
          h.resolution = saved.resolution;
          const orig = initialHunkMergedLines.get(h);
          if (orig) h.mergedLines = orig;
        }
      }
    }
    result.value.mergedText = rebuildMergedText();
    triggerRef(result);
  }
  customOutputMode.value = snap.customOutputMode;
  customOutputText.value = snap.customOutputText ?? (result.value?.mergedText ?? '');
  customOutputDirty.value = snap.customOutputDirty;
  hasManualResolutions.value = snap.hasManualResolutions;
  customUndoCaptured = false;
  updateStatus();
  void nextTick(scheduleMergeRibbonUpdate);
}

function pushMergeUndo() {
  undoStack.value = trimUndoHistory([...undoStack.value, captureMergeSnapshot()]);
  redoStack.value = [];
}

function undoMerge() {
  const list = undoStack.value;
  if (list.length === 0) return;
  const prev = list[list.length - 1];
  undoStack.value = list.slice(0, -1);
  redoStack.value = trimUndoHistory([...redoStack.value, captureMergeSnapshot()]);
  restoreMergeSnapshot(prev);
}

function redoMerge() {
  const list = redoStack.value;
  if (list.length === 0) return;
  const next = list[list.length - 1];
  redoStack.value = list.slice(0, -1);
  undoStack.value = trimUndoHistory([...undoStack.value, captureMergeSnapshot()]);
  restoreMergeSnapshot(next);
}

function onCustomEditorBeforeEdit() {
  if (!customUndoCaptured) {
    pushMergeUndo();
    customUndoCaptured = true;
  }
  if (customUndoResetTimer !== null) {
    window.clearTimeout(customUndoResetTimer);
  }
  customUndoResetTimer = window.setTimeout(() => {
    customUndoResetTimer = null;
    customUndoCaptured = false;
  }, 850);
}

function onCustomEditorInput(ev: Event) {
  const val = (ev.target as HTMLTextAreaElement).value;
  if (!customUndoCaptured) {
    pushMergeUndo();
    customUndoCaptured = true;
  }
  customOutputText.value = val;
  customOutputDirty.value = true;
  if (customUndoResetTimer !== null) {
    window.clearTimeout(customUndoResetTimer);
  }
  customUndoResetTimer = window.setTimeout(() => {
    customUndoResetTimer = null;
    customUndoCaptured = false;
  }, 850);
}

function onCustomEditorBlur() {
  customUndoCaptured = false;
  if (customUndoResetTimer !== null) {
    window.clearTimeout(customUndoResetTimer);
    customUndoResetTimer = null;
  }
}

function onCustomEditorScroll() {
  const ta = customEditorEl.value;
  if (!ta) return;
  customEditorScrollTop.value = ta.scrollTop;
  if (ta.clientHeight > 0) customEditorViewportH.value = ta.clientHeight;
  if (customGutterEl.value) {
    customGutterEl.value.scrollTop = ta.scrollTop;
  }
}

function onPreviewScroll() {
  const el = previewScrollEl.value;
  if (!el) return;
  previewScrollTop.value = el.scrollTop;
  if (el.clientHeight > 0) previewViewportH.value = el.clientHeight;
}

let mergeSeq = 0;

const previewLineHeightPx = computed(() => Math.max(18, Math.round((props.fontSize || 12.5) * 1.55)));

const codePaneStyle = computed<Record<string, string>>(() => {
  const s: Record<string, string> = {
    fontSize: `${props.fontSize || 12.5}px`,
    lineHeight: `${previewLineHeightPx.value}px`,
    tabSize: String(props.tabSize || 4),
  };
  if (props.fontFamily && props.fontFamily.trim()) {
    s.fontFamily = props.fontFamily.trim();
  }
  return s;
});

function hasUnsavedWork(): boolean {
  return customOutputDirty.value || hasManualResolutions.value;
}
watch([customOutputDirty, hasManualResolutions], () => emit('dirty-change', hasUnsavedWork()), { immediate: true });

watch(
  () => [props.leftPath, props.basePath, props.rightPath, props.outputPath],
  async ([l, b, r, o]) => {
    const nextL = (l ?? '').trim();
    const nextB = (b ?? '').trim();
    const nextR = (r ?? '').trim();
    const nextO = (o ?? '').trim();
    const sourceChanged =
      (Boolean(nextL) && nextL !== leftPathIn.value.trim()) ||
      (Boolean(nextB) && nextB !== basePathIn.value.trim()) ||
      (Boolean(nextR) && nextR !== rightPathIn.value.trim());
    if (sourceChanged && hasUnsavedWork()) {
      const ok = await appConfirm(
        tr('切换源文件将丢失当前未保存的合并修改或冲突选择，确定继续吗？', 'Switching source files discards unsaved merge edits and conflict choices. Continue?'),
        { title: tr('丢弃未保存合并修改', 'Discard Unsaved Merge'), danger: true },
      );
      if (!ok) return;
    }
    let changed = false;
    if (nextL && nextL !== leftPathIn.value.trim()) {
      leftPathIn.value = nextL;
      changed = true;
    }
    if (nextB && nextB !== basePathIn.value.trim()) {
      basePathIn.value = nextB;
      changed = true;
    }
    if (nextR && nextR !== rightPathIn.value.trim()) {
      rightPathIn.value = nextR;
      changed = true;
    }
    if (nextO && nextO !== outputPathIn.value.trim()) {
      outputPathIn.value = nextO;
    }
    if (changed && (leftPathIn.value.trim() || basePathIn.value.trim() || rightPathIn.value.trim())) {
      void loadAllAndMerge(false);
    }
  },
);

watch(
  () => [props.initialLeftText, props.initialBaseText, props.initialRightText],
  ([lText, bText, rText]) => {
    if (lText === undefined && bText === undefined && rText === undefined) return;
    if (leftPathIn.value.trim() || basePathIn.value.trim() || rightPathIn.value.trim()) return;
    leftText.value = lText ?? '';
    baseText.value = bText ?? '';
    rightText.value = rText ?? '';
    if (props.outputPath && props.outputPath.trim()) {
      outputPathIn.value = props.outputPath.trim();
    }
    void recomputeMerge();
  },
);

watch(
  () => props.refreshNonce,
  async (n, o) => {
    if (!n || n === o) return;
    if (hasUnsavedWork()) {
      const confirmMsg =
        t('externalChangedConfirm') !== 'externalChangedConfirm'
          ? t('externalChangedConfirm')
          : tr(
              '文件已在外部修改，是否放弃未保存的合并编辑并重新载入？',
              'File changed on disk. Discard unsaved merge edits and reload?',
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
    await loadAllAndMerge(false);
    const reloadedMsg =
      t('externalReloaded') !== 'externalReloaded'
        ? t('externalReloaded')
        : tr('文件已在外部修改，已刷新', 'File changed on disk — reloaded');
    emit('notify', reloadedMsg, 'info');
  },
);

async function loadAllAndMerge(promptIfDirty = false) {
  if (promptIfDirty && hasUnsavedWork()) {
    const ok = await appConfirm(
      tr(
        '当前存在手动解决的冲突或自由编辑内容，重新合并将覆盖这些更改，是否继续？',
        'Re-merging will overwrite your manual conflict resolutions or free edits. Continue?',
      ),
      { title: tr('重新合并确认', 'Confirm Re-merge'), danger: true },
    );
    if (!ok) return;
  }

  const seq = ++mergeSeq;
  const lPath = leftPathIn.value.trim();
  const bPath = basePathIn.value.trim();
  const rPath = rightPathIn.value.trim();
  try {
    const hasPaths = Boolean(lPath || bPath || rPath);
    largeThreeWayActive.value = false;

    let detectedMeta: { encoding: string; eol: string; bom: boolean } | null = null;

    if (lPath) {
      const doc = await readTextFile(lPath);
      if (seq !== mergeSeq) return;
      leftText.value = doc.content;
      leftSourceFormat.value = doc.sourceFormat || '';
      leftExtractionNote.value = doc.extractionNote || '';
      detectedMeta = {
        encoding: doc.hasBom && doc.encoding === 'UTF-8' ? 'UTF-8 BOM' : doc.encoding,
        eol: doc.lineEnding === 'MIXED' ? 'LF' : doc.lineEnding,
        bom: doc.hasBom,
      };
    } else {
      leftSourceFormat.value = '';
      leftExtractionNote.value = '';
    }
    if (bPath) {
      const doc = await readTextFile(bPath);
      if (seq !== mergeSeq) return;
      baseText.value = doc.content;
      baseSourceFormat.value = doc.sourceFormat || '';
      baseExtractionNote.value = doc.extractionNote || '';
      if (!detectedMeta) {
        detectedMeta = {
          encoding: doc.hasBom && doc.encoding === 'UTF-8' ? 'UTF-8 BOM' : doc.encoding,
          eol: doc.lineEnding === 'MIXED' ? 'LF' : doc.lineEnding,
          bom: doc.hasBom,
        };
      }
    } else {
      baseSourceFormat.value = '';
      baseExtractionNote.value = '';
    }
    if (rPath) {
      const doc = await readTextFile(rPath);
      if (seq !== mergeSeq) return;
      rightText.value = doc.content;
      rightSourceFormat.value = doc.sourceFormat || '';
      rightExtractionNote.value = doc.extractionNote || '';
      if (!detectedMeta) {
        detectedMeta = {
          encoding: doc.hasBom && doc.encoding === 'UTF-8' ? 'UTF-8 BOM' : doc.encoding,
          eol: doc.lineEnding === 'MIXED' ? 'LF' : doc.lineEnding,
          bom: doc.hasBom,
        };
      }
    } else {
      rightSourceFormat.value = '';
      rightExtractionNote.value = '';
    }

    if (detectedMeta) {
      outputEncoding.value = detectedMeta.encoding;
      outputEol.value = detectedMeta.eol;
      outputBom.value = detectedMeta.bom;
    }

    if (hasPaths) {
      emit('update-paths', leftPathIn.value, rightPathIn.value, basePathIn.value, outputPathIn.value);
    }
    await recomputeMerge(seq);
  } catch (err) {
    const msg = String(err);
    if (
      isTauriRuntime() &&
      lPath &&
      bPath &&
      rPath &&
      (msg.includes('超过文本对比上限') || msg.includes('exceeds') || msg.includes('FileTooLarge'))
    ) {
      await loadLargeThreeWayWindow(0);
      return;
    }
    emit('notify', msg, 'error');
  }
}

async function recomputeMerge(existingSeq?: number) {
  const seq = existingSeq ?? ++mergeSeq;
  try {
    const activeRegexRules = enabledRegexRules.value;
    const mergeOpts: MergeOptions = {
      ignoreCase: mergeIgnoreCase.value,
      ignoreWhitespace: mergeIgnoreWhitespace.value,
      autoResolveWordLevel: mergeAutoResolveWordLevel.value,
      ...(manualAnchors.value.length > 0
        ? { manualAnchors: manualAnchors.value.map((a) => ({ ...a })) }
        : {}),
      ...(activeRegexRules.length > 0
        ? { regexAutoResolveRules: activeRegexRules }
        : {}),
    };
    const merged = await mergeThreeWayEx(leftText.value, baseText.value, rightText.value, mergeOpts);
    if (seq !== mergeSeq) return;
    result.value = merged;
    structuredResult.value = null;
    customOutputText.value = merged.mergedText;
    customOutputDirty.value = false;
    hasManualResolutions.value = false;
    activeConflictHunkId.value = null;
    expandedEqualHunks.value = new Set();
    undoStack.value = [];
    redoStack.value = [];
    customUndoCaptured = false;
    updateStatus();
    checkRecoverableMergeDraft();
    void nextTick(() => {
      updateTopViewportThumb();
      scheduleMergeRibbonUpdate();
    });
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------- Unsaved Merge Draft Auto-Recovery ----------
const pendingMergeDraft = ref<TextMergeDraftSnapshot | null>(null);
let mergeDraftTimer: number | null = null;
let lastSavedMergeDraftKey: string | null = null;

function currentMergeDraftKey(): string | null {
  return makeDraftKey('textMerge', leftPathIn.value, rightPathIn.value, basePathIn.value, outputPathIn.value);
}

function clearOwnMergeDraft() {
  if (lastSavedMergeDraftKey) clearDraftSnapshot(lastSavedMergeDraftKey);
  lastSavedMergeDraftKey = null;
}

function flushMergeDraftNow() {
  if (mergeDraftTimer !== null) {
    window.clearTimeout(mergeDraftTimer);
    mergeDraftTimer = null;
  }
  const key = currentMergeDraftKey();
  if (lastSavedMergeDraftKey && lastSavedMergeDraftKey !== key) clearOwnMergeDraft();
  if (!key) return;
  if (!hasUnsavedWork()) {
    if (!pendingMergeDraft.value) clearOwnMergeDraft();
    return;
  }
  const snapshotText = customOutputMode.value || customOutputDirty.value ? customOutputText.value : rebuildMergedText();
  if (snapshotText.length > MAX_DRAFT_TEXT_CHARS) {
    clearDraftSnapshot(key);
    lastSavedMergeDraftKey = null;
    return;
  }
  if (
    saveDraftSnapshot<TextMergeDraftSnapshot>(key, {
      customOutputText: snapshotText,
      savedAt: Date.now(),
    })
  ) {
    lastSavedMergeDraftKey = key;
  }
}

function scheduleMergeDraftSave() {
  if (mergeDraftTimer !== null) {
    window.clearTimeout(mergeDraftTimer);
    mergeDraftTimer = null;
  }
  if (!hasUnsavedWork()) {
    if (!pendingMergeDraft.value) clearOwnMergeDraft();
    return;
  }
  mergeDraftTimer = window.setTimeout(() => {
    mergeDraftTimer = null;
    flushMergeDraftNow();
  }, 1200);
}

function checkRecoverableMergeDraft() {
  if (customOutputDirty.value) {
    pendingMergeDraft.value = null;
    return;
  }
  const key = currentMergeDraftKey();
  if (!key) {
    pendingMergeDraft.value = null;
    return;
  }
  const draft = loadDraftSnapshot<TextMergeDraftSnapshot>(key);
  if (!draft || draft.customOutputText === customOutputText.value) {
    if (draft) clearDraftSnapshot(key);
    pendingMergeDraft.value = null;
    return;
  }
  pendingMergeDraft.value = draft;
}

function restorePendingMergeDraft() {
  const key = currentMergeDraftKey();
  const draft = (key ? loadDraftSnapshot<TextMergeDraftSnapshot>(key) : null) ?? pendingMergeDraft.value;
  pendingMergeDraft.value = null;
  if (!draft) return;
  pushMergeUndo();
  customOutputText.value = draft.customOutputText;
  customOutputMode.value = true;
  customOutputDirty.value = true;
  if (key) lastSavedMergeDraftKey = key;
  emit('notify', tr('已恢复上次未保存的合并草稿', 'Restored previous unsaved merge draft'), 'success');
}

function discardPendingMergeDraft() {
  const key = currentMergeDraftKey();
  pendingMergeDraft.value = null;
  if (key) clearDraftSnapshot(key);
  emit('notify', tr('已丢弃未保存草稿', 'Discarded unsaved draft'), 'info');
}

watch([customOutputText, customOutputDirty, hasManualResolutions], () => {
  if (pendingMergeDraft.value && hasUnsavedWork()) pendingMergeDraft.value = null;
  scheduleMergeDraftSave();
});

watch([leftPathIn, rightPathIn, basePathIn, outputPathIn], () => {
  const key = currentMergeDraftKey();
  if (lastSavedMergeDraftKey && lastSavedMergeDraftKey !== key) {
    clearOwnMergeDraft();
    if (hasUnsavedWork()) scheduleMergeDraftSave();
  }
  if (key === null || (pendingMergeDraft.value && !loadDraftSnapshot<TextMergeDraftSnapshot>(key))) {
    pendingMergeDraft.value = null;
  }
});

function updateStatus() {
  if (!result.value) return;
  const total = allConflictHunks.value.length;
  const unresolved = unresolvedConflicts.value.length;
  const resolved = total - unresolved;
  emit(
    'status',
    t('msg.tmerge.status', {
      autoMerged: result.value.autoMergedCount,
      resolved,
      total,
      unresolved,
    }),
  );
}

const unresolvedConflicts = computed(() =>
  (result.value?.hunks ?? []).filter((h) => h.kind === 'conflict' && h.resolution === 'unresolved'),
);

const allConflictHunks = computed(() =>
  (result.value?.hunks ?? []).filter((h) => h.kind === 'conflict'),
);

const resolvedConflictsCount = computed(
  () => allConflictHunks.value.length - unresolvedConflicts.value.length,
);

const wordAutoMergedCount = computed<number>(
  () => (result.value?.hunks ?? []).filter((h) => Boolean(h.wordAutoMerged)).length,
);

const regexAutoResolvedCount = computed<number>(
  () => (result.value?.hunks ?? []).filter((h) => Boolean(h.regexAutoResolved)).length,
);

watch(
  () => [regexAutoResolveRules.value.length, regexAutoResolvedCount.value, wordAutoMergedCount.value],
  () => {
    clampRegexRulesPopover();
  },
);

const visibleMergeHunks = computed<MergeHunk[]>(() => {
  const hunks = result.value?.hunks ?? [];
  if (!onlyConflicts.value) return hunks;
  return hunks.filter((h) => h.kind === 'conflict' && h.resolution === 'unresolved');
});

const mergedPreviewLines = computed<string[]>(() => {
  const txt = mergedPreviewText.value;
  return txt === '' ? [''] : txt.split('\n');
});

const PREVIEW_VIRTUAL_THRESHOLD = 300;
const PREVIEW_OVERSCAN = 30;

const usePreviewVirtual = computed(
  () => !localWordWrap.value && mergedPreviewLines.value.length > PREVIEW_VIRTUAL_THRESHOLD,
);

const previewVirtualStart = computed(() => {
  if (!usePreviewVirtual.value) return 0;
  return Math.max(0, Math.floor(previewScrollTop.value / previewLineHeightPx.value) - PREVIEW_OVERSCAN);
});

const previewVirtualEnd = computed(() => {
  const total = mergedPreviewLines.value.length;
  if (!usePreviewVirtual.value) return total;
  const count = Math.ceil(previewViewportH.value / previewLineHeightPx.value) + PREVIEW_OVERSCAN * 2;
  return Math.min(total, previewVirtualStart.value + count);
});

const visiblePreviewLines = computed<Array<{ idx: number; text: string }>>(() => {
  const src = mergedPreviewLines.value;
  const start = previewVirtualStart.value;
  const end = previewVirtualEnd.value;
  const out: Array<{ idx: number; text: string }> = [];
  for (let i = start; i < end; i++) {
    out.push({ idx: i, text: src[i] });
  }
  return out;
});

const previewTopPadPx = computed(() =>
  usePreviewVirtual.value ? previewVirtualStart.value * previewLineHeightPx.value : 0,
);
const previewBottomPadPx = computed(() =>
  usePreviewVirtual.value
    ? Math.max(0, (mergedPreviewLines.value.length - previewVirtualEnd.value) * previewLineHeightPx.value)
    : 0,
);

const customOutputLineCount = computed<number>(() => Math.max(1, countLines(customOutputText.value)));

const customGutterWindow = computed(() => {
  const total = customOutputLineCount.value;
  const lh = previewLineHeightPx.value;
  if (total <= PREVIEW_VIRTUAL_THRESHOLD) {
    const lines: number[] = new Array(total);
    for (let i = 0; i < total; i++) lines[i] = i + 1;
    return { topPad: 0, bottomPad: 0, lines };
  }
  const start = Math.max(0, Math.floor(customEditorScrollTop.value / lh) - PREVIEW_OVERSCAN);
  const count = Math.ceil(customEditorViewportH.value / lh) + PREVIEW_OVERSCAN * 2;
  const end = Math.min(total, start + count);
  const lines: number[] = new Array(Math.max(0, end - start));
  for (let i = start; i < end; i++) lines[i - start] = i + 1;
  return {
    topPad: start * lh,
    bottomPad: Math.max(0, (total - end) * lh),
    lines,
  };
});

watch(previewScrollEl, (el) => {
  if (tmRibbonRafId != null) {
    window.cancelAnimationFrame(tmRibbonRafId);
    tmRibbonRafId = null;
  }
  previewResizeObserver?.disconnect();
  previewResizeObserver = null;
  if (!el) return;
  previewViewportH.value = el.clientHeight || 360;
  previewScrollTop.value = el.scrollTop;
  if (typeof ResizeObserver !== 'undefined') {
    previewResizeObserver = new ResizeObserver(() => {
      if (previewScrollEl.value && previewScrollEl.value.clientHeight > 0) {
        previewViewportH.value = previewScrollEl.value.clientHeight;
      }
    });
    previewResizeObserver.observe(el);
  }
});

watch(customEditorEl, (el) => {
  customEditorResizeObserver?.disconnect();
  customEditorResizeObserver = null;
  if (!el) return;
  customEditorViewportH.value = el.clientHeight || 360;
  customEditorScrollTop.value = el.scrollTop;
  if (typeof ResizeObserver !== 'undefined') {
    customEditorResizeObserver = new ResizeObserver(() => {
      if (customEditorEl.value && customEditorEl.value.clientHeight > 0) {
        customEditorViewportH.value = customEditorEl.value.clientHeight;
      }
    });
    customEditorResizeObserver.observe(el);
  }
});

watch(result, () => {
  previewScrollTop.value = 0;
  if (previewScrollEl.value) previewScrollEl.value.scrollTop = 0;
});

function rebuildMergedText(): string {
  if (!result.value) return '';
  return result.value.hunks.flatMap((h) => h.mergedLines).join('\n');
}

const mergedPreviewText = computed<string>(() => {
  if (customOutputMode.value || customOutputDirty.value) {
    return customOutputText.value;
  }
  if (!result.value) return '';
  return result.value.mergedText;
});

const mergedLineCount = computed<number>(() => countLines(mergedPreviewText.value));

async function confirmOverwriteFreeEdit(): Promise<boolean> {
  if (!customOutputDirty.value) return true;
  return appConfirm(
    tr(
      '你已在「自由编辑输出」中手动修改了合并文本，应用块选择将覆盖自由编辑内容，是否继续？',
      'Applying a hunk resolution will overwrite your manual edits in Free Edit output. Continue?',
    ),
    { title: tr('覆盖自由编辑内容', 'Overwrite Free Edit Output'), danger: true },
  );
}

function applyHunkChoice(hunk: MergeHunk, choice: MergeResolution) {
  if (!initialHunkMergedLines.has(hunk)) {
    initialHunkMergedLines.set(hunk, hunk.mergedLines);
  }
  hunk.resolution = choice;
  if (choice === 'takeLeft') hunk.mergedLines = [...hunk.leftLines];
  else if (choice === 'takeRight') hunk.mergedLines = [...hunk.rightLines];
  else if (choice === 'takeBase') hunk.mergedLines = [...hunk.baseLines];
  else if (choice === 'takeLeftRight') hunk.mergedLines = [...hunk.leftLines, ...hunk.rightLines];
  else if (choice === 'takeRightLeft') hunk.mergedLines = [...hunk.rightLines, ...hunk.leftLines];
}

async function resolveHunk(hunk: MergeHunk, choice: MergeResolution, skipConfirm = false) {
  if (!skipConfirm && !(await confirmOverwriteFreeEdit())) return;
  pushMergeUndo();
  applyHunkChoice(hunk, choice);
  hasManualResolutions.value = true;
  if (result.value) {
    result.value.mergedText = rebuildMergedText();
    customOutputText.value = result.value.mergedText;
    customOutputDirty.value = false;
    triggerRef(result);
    void nextTick(scheduleMergeRibbonUpdate);
  }
  updateStatus();
}

async function resolveAllConflicts(choice: 'takeLeft' | 'takeRight' | 'takeBase') {
  if (!(await confirmOverwriteFreeEdit())) return;
  const conflicts = allConflictHunks.value;
  if (conflicts.length === 0) return;
  pushMergeUndo();
  for (const h of conflicts) {
    applyHunkChoice(h, choice);
  }
  hasManualResolutions.value = true;
  if (result.value) {
    result.value.mergedText = rebuildMergedText();
    customOutputText.value = result.value.mergedText;
    customOutputDirty.value = false;
    triggerRef(result);
    void nextTick(scheduleMergeRibbonUpdate);
  }
  updateStatus();
  const choiceLabel =
    choice === 'takeLeft'
      ? tr('采用左侧', 'Take Left')
      : choice === 'takeRight'
        ? tr('采用右侧', 'Take Right')
        : tr('保留基准', 'Take Base');
  emit(
    'notify',
    t('msg.tmerge.resolvedAll', { choice: choiceLabel }),
    'success',
  );
}

function jumpConflict(step: 1 | -1) {
  const all = allConflictHunks.value;
  if (all.length === 0) return;
  const unresolved = unresolvedConflicts.value;
  const list = unresolved.length > 0 ? unresolved : all;
  const curId = activeConflictHunkId.value;
  let target: MergeHunk;
  if (curId === null) {
    target = step === 1 ? list[0] : list[list.length - 1];
  } else if (step === 1) {
    target = list.find((h) => h.id > curId) ?? list[0];
  } else {
    target = [...list].reverse().find((h) => h.id < curId) ?? list[list.length - 1];
  }
  activeConflictHunkId.value = target.id;
  const el = rootRef.value?.querySelector(`[data-merge-hunk="${target.id}"]`) as HTMLElement | null;
  if (el) el.scrollIntoView({ block: 'center', behavior: 'smooth' });
}

async function browse(which: 'left' | 'base' | 'right') {
  if (hasUnsavedWork()) {
    const ok = await appConfirm(
      tr('切换文件将丢失当前未保存的合并修改或冲突选择，确定继续吗？', 'Changing files discards unsaved merge edits and conflict choices. Continue?'),
      { title: tr('丢弃未保存合并修改', 'Discard Unsaved Merge'), danger: true },
    );
    if (!ok) return;
  }
  const title =
    which === 'left'
      ? tr('选择左侧文件', 'Select Left File')
      : which === 'base'
        ? tr('选择基准文件', 'Select Base File')
        : tr('选择右侧文件', 'Select Right File');
  const picked = await pickFile(title);
  if (!picked) return;
  if (which === 'left') leftPathIn.value = picked;
  else if (which === 'base') basePathIn.value = picked;
  else rightPathIn.value = picked;
  await loadAllAndMerge(false);
}

async function saveMergedOutput() {
  if (unresolvedConflicts.value.length > 0 && !customOutputDirty.value) {
    const ok = await appConfirm(
      t('msg.tmerge.saveWithConflictsConfirm', { count: unresolvedConflicts.value.length }),
      { title: tr('存在未解决冲突', 'Unresolved Conflicts'), danger: true },
    );
    if (!ok) return;
  }
  let target = outputPathIn.value.trim();
  const hasExtractedSource = Boolean(
    leftSourceFormat.value || baseSourceFormat.value || rightSourceFormat.value,
  );
  const blockedDocument = isDocumentPath(target);
  const needDialog = !target || blockedDocument;
  if (blockedDocument) {
    emit('notify', t('mergeDocSaveBlocked'), 'info');
  }
  if (needDialog) {
    const docCandidate = [outputPathIn.value, leftPathIn.value, basePathIn.value, rightPathIn.value]
      .map((p) => p.trim())
      .find((p) => p && isDocumentPath(p));
    const anyCandidate = [outputPathIn.value, leftPathIn.value, basePathIn.value, rightPathIn.value]
      .map((p) => p.trim())
      .find(Boolean);
    const defaultName =
      docCandidate
        ? plainExportName(docCandidate)
        : hasExtractedSource && anyCandidate
          ? plainExportName(anyCandidate)
          : anyCandidate
            ? `${basename(anyCandidate).replace(/\.[^.]+$/, '') || 'merged'}.txt`
            : 'merged.txt';
    const picked = await saveFileDialog(tr('保存三路合并结果', 'Save 3-Way Merge Result'), defaultName);
    if (!picked) return;
    target = picked;
  }
  if (isDocumentPath(target)) {
    emit('notify', t('mergeDocSaveBlocked'), 'error');
    return;
  }
  const finalContent = customOutputMode.value || customOutputDirty.value ? customOutputText.value : rebuildMergedText();
  try {
    const enc = outputEncoding.value;
    const eol = outputEol.value;
    const bom = enc === 'UTF-8 BOM' || outputBom.value;
    const saved = await saveTextFile(target, finalContent, enc, eol, bom);
    const resolvedTarget = saved.path || target;
    if (needDialog && resolvedTarget) {
      outputPathIn.value = resolvedTarget;
      emit('update-paths', leftPathIn.value, rightPathIn.value, basePathIn.value, outputPathIn.value);
    }
    customOutputDirty.value = false;
    hasManualResolutions.value = false;
    pendingMergeDraft.value = null;
    const draftKey = currentMergeDraftKey();
    if (draftKey) clearDraftSnapshot(draftKey);
    emit(
      'notify',
      t('msg.tmerge.savedResult', { name: basename(resolvedTarget), encoding: enc, eol }),
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------- Search (Ctrl+F / F3) & Context Menu ----------
const mergeSearchOpen = ref(false);
const mergeSearchQuery = ref('');
const debouncedMergeSearchQuery = ref('');
let mergeSearchDebounceTimer: number | null = null;
const mergeSearchInputEl = ref<HTMLInputElement | null>(null);
const mergeSearchIdx = ref(0);
const sessionCtxMenu = ref<SessionCtxMenuState | null>(null);

watch(mergeSearchQuery, (val) => {
  if (mergeSearchDebounceTimer !== null) {
    window.clearTimeout(mergeSearchDebounceTimer);
    mergeSearchDebounceTimer = null;
  }
  if (!val.trim()) {
    debouncedMergeSearchQuery.value = '';
    return;
  }
  mergeSearchDebounceTimer = window.setTimeout(() => {
    mergeSearchDebounceTimer = null;
    debouncedMergeSearchQuery.value = val;
  }, 120);
});

function linesContainLower(lines: string[], qLower: string): boolean {
  for (let i = 0; i < lines.length; i++) {
    if (lines[i].toLowerCase().includes(qLower)) return true;
  }
  return false;
}

const mergeHunkMatches = computed<number[]>(() => {
  const q = debouncedMergeSearchQuery.value.trim().toLowerCase();
  if (!q || !result.value) return [];
  const ids: number[] = [];
  for (const h of result.value.hunks) {
    if (
      linesContainLower(h.leftLines, q) ||
      linesContainLower(h.baseLines, q) ||
      linesContainLower(h.rightLines, q) ||
      linesContainLower(h.mergedLines, q)
    ) {
      ids.push(h.id);
    }
  }
  return ids;
});

const mergeFreeEditMatches = computed<Array<{ start: number; end: number }>>(() => {
  const q = debouncedMergeSearchQuery.value.trim().toLowerCase();
  if (!q || !customOutputMode.value) return [];
  const hay = customOutputText.value.toLowerCase();
  const hits: Array<{ start: number; end: number }> = [];
  let from = 0;
  while (from <= hay.length && hits.length < 5000) {
    const pos = hay.indexOf(q, from);
    if (pos < 0) break;
    hits.push({ start: pos, end: pos + q.length });
    from = pos + Math.max(1, q.length);
  }
  return hits;
});

const mergeSearchMatches = computed(() =>
  customOutputMode.value ? mergeFreeEditMatches.value : mergeHunkMatches.value,
);

const mergeSearchHunkSet = computed(() => new Set(mergeHunkMatches.value));
const activeSearchHunkId = computed<number | null>(() => {
  if (customOutputMode.value) return null;
  const id = mergeHunkMatches.value[mergeSearchIdx.value];
  return id !== undefined ? id : null;
});

function scrollToMergeMatch(idx: number, focusEditor = false) {
  const list = mergeSearchMatches.value;
  if (list.length === 0) return;
  const wrapped = ((idx % list.length) + list.length) % list.length;
  mergeSearchIdx.value = wrapped;
  if (customOutputMode.value) {
    const hit = mergeFreeEditMatches.value[wrapped];
    const ta = customEditorEl.value;
    if (hit && ta) {
      // Approximate line scroll inside textarea without stealing focus from the Find input
      const lineIdx = customOutputText.value.slice(0, hit.start).split('\n').length - 1;
      const lineH = Math.max(18, Math.round((props.fontSize || 12.5) * 1.55));
      ta.scrollTop = Math.max(0, lineIdx * lineH - Math.floor(ta.clientHeight / 3));
      if (customGutterEl.value) {
        customGutterEl.value.scrollTop = ta.scrollTop;
      }
      if (focusEditor) {
        ta.focus();
        ta.setSelectionRange(hit.start, hit.end);
      }
    }
    return;
  }
  const hunkId = mergeHunkMatches.value[wrapped];
  const el = rootRef.value?.querySelector(`[data-merge-hunk="${hunkId}"]`) as HTMLElement | null;
  if (el) el.scrollIntoView({ block: 'center', behavior: 'smooth' });
}

function jumpMergeSearch(step: 1 | -1, focusEditor = false) {
  if (mergeSearchMatches.value.length === 0) return;
  scrollToMergeMatch(mergeSearchIdx.value + step, focusEditor);
}

function openMergeSearch() {
  mergeSearchOpen.value = true;
  void nextTick(() => {
    mergeSearchInputEl.value?.focus();
    mergeSearchInputEl.value?.select();
  });
}

function closeMergeSearch(focusActiveMatch = false) {
  const hit =
    focusActiveMatch && customOutputMode.value
      ? mergeFreeEditMatches.value[mergeSearchIdx.value] ?? null
      : null;
  mergeSearchQuery.value = '';
  debouncedMergeSearchQuery.value = '';
  if (mergeSearchDebounceTimer !== null) {
    window.clearTimeout(mergeSearchDebounceTimer);
    mergeSearchDebounceTimer = null;
  }
  mergeSearchIdx.value = 0;
  mergeSearchOpen.value = false;
  if (focusActiveMatch && customOutputMode.value && customEditorEl.value) {
    const ta = customEditorEl.value;
    void nextTick(() => {
      ta.focus();
      if (hit) {
        ta.setSelectionRange(hit.start, hit.end);
      }
    });
  }
}

watch([debouncedMergeSearchQuery, customOutputMode], () => {
  mergeSearchIdx.value = 0;
  if (mergeSearchMatches.value.length > 0) scrollToMergeMatch(0, false);
});

watch(mergeSearchMatches, (list) => {
  if (list.length === 0) mergeSearchIdx.value = 0;
  else if (mergeSearchIdx.value >= list.length) mergeSearchIdx.value = list.length - 1;
});

watch(outputPathIn, (nextOut) => {
  emit('update-paths', leftPathIn.value, rightPathIn.value, basePathIn.value, nextOut);
});

async function swapLeftRight() {
  if (hasUnsavedWork()) {
    const ok = await appConfirm(
      tr('交换左右两侧将重新计算三路合并并放弃当前未保存修改，是否继续？', 'Swapping Left & Right will re-run the 3-way merge and discard unsaved edits. Continue?'),
      { title: tr('交换左右两侧', 'Swap Left & Right'), danger: true },
    );
    if (!ok) return;
  }
  [leftPathIn.value, rightPathIn.value] = [rightPathIn.value, leftPathIn.value];
  [leftText.value, rightText.value] = [rightText.value, leftText.value];
  [leftSourceFormat.value, rightSourceFormat.value] = [rightSourceFormat.value, leftSourceFormat.value];
  [leftExtractionNote.value, rightExtractionNote.value] = [rightExtractionNote.value, leftExtractionNote.value];
  if (manualAnchors.value.length > 0) {
    manualAnchors.value = manualAnchors.value.map((a) => ({
      baseLine: a.baseLine ?? null,
      leftLine: a.rightLine ?? null,
      rightLine: a.leftLine ?? null,
    }));
  }
  emit('update-paths', leftPathIn.value, rightPathIn.value, basePathIn.value, outputPathIn.value);
  void recomputeMerge();
}

function onMergeContextMenu(ev: MouseEvent) {
  const tag = (ev.target as HTMLElement | null)?.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;
  if (window.getSelection()?.toString().trim()) return;
  if (!leftPathIn.value.trim() && !rightPathIn.value.trim() && !basePathIn.value.trim()) return;
  ev.preventDefault();
  sessionCtxMenu.value = { x: ev.clientX, y: ev.clientY };
}

function handleKeydown(ev: KeyboardEvent) {
  if (!rootRef.value || rootRef.value.offsetParent === null) return;
  if (document.querySelector('.modal-card, .app-dialog-card, .cmd-palette')) return;
  const activeEl = document.activeElement;
  const inInput =
    activeEl &&
    (activeEl.tagName === 'INPUT' || activeEl.tagName === 'TEXTAREA' || activeEl.tagName === 'SELECT');
  const inForeignInput = inInput && !rootRef.value.contains(activeEl);
  if (inForeignInput) return;

  if (ev.key === 'F7') {
    ev.preventDefault();
    jumpConflict(ev.shiftKey ? -1 : 1);
  } else if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === 'f') {
    ev.preventDefault();
    openMergeSearch();
  } else if (ev.key === 'F3' && mergeSearchQuery.value.trim()) {
    ev.preventDefault();
    jumpMergeSearch(ev.shiftKey ? -1 : 1, !inInput);
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 's') {
    ev.preventDefault();
    void saveMergedOutput();
  } else if ((ev.ctrlKey || ev.metaKey) && !inInput && ev.key.toLowerCase() === 'z') {
    ev.preventDefault();
    if (ev.shiftKey) redoMerge();
    else undoMerge();
  } else if ((ev.ctrlKey || ev.metaKey) && !inInput && ev.key.toLowerCase() === 'y') {
    ev.preventDefault();
    redoMerge();
  } else if (ev.key === 'Escape' && showRegexRulesPopover.value) {
    ev.preventDefault();
    showRegexRulesPopover.value = false;
  } else if (ev.key === 'Escape' && showStructuredPopover.value) {
    ev.preventDefault();
    showStructuredPopover.value = false;
  } else if (ev.key === 'Escape' && mergeSearchOpen.value) {
    ev.preventDefault();
    closeMergeSearch(true);
  } else if (ev.key === 'Escape' && showAnchorBar.value) {
    ev.preventDefault();
    showAnchorBar.value = false;
  }
}

function handleDocumentClick(ev: MouseEvent) {
  const target = ev.target as Node | null;
  if (
    showStructuredPopover.value &&
    structuredPopoverRef.value &&
    target &&
    !structuredPopoverRef.value.contains(target)
  ) {
    showStructuredPopover.value = false;
  }
  if (
    showRegexRulesPopover.value &&
    regexRulesPopoverRef.value &&
    target &&
    !regexRulesPopoverRef.value.contains(target)
  ) {
    showRegexRulesPopover.value = false;
  }
}

onMounted(() => {
  window.addEventListener('keydown', handleKeydown);
  window.addEventListener('click', handleDocumentClick);
  if (leftPathIn.value || basePathIn.value || rightPathIn.value) {
    void loadAllAndMerge(false);
  } else if (
    props.initialLeftText !== undefined ||
    props.initialBaseText !== undefined ||
    props.initialRightText !== undefined
  ) {
    leftText.value = props.initialLeftText ?? '';
    baseText.value = props.initialBaseText ?? '';
    rightText.value = props.initialRightText ?? '';
    void recomputeMerge();
  }
});

onBeforeUnmount(() => {
  if (hasUnsavedWork()) flushMergeDraftNow();
  if (mergeDraftTimer !== null) {
    window.clearTimeout(mergeDraftTimer);
    mergeDraftTimer = null;
  }
  if (customUndoResetTimer !== null) {
    window.clearTimeout(customUndoResetTimer);
    customUndoResetTimer = null;
  }
  if (mergeSearchDebounceTimer !== null) {
    window.clearTimeout(mergeSearchDebounceTimer);
    mergeSearchDebounceTimer = null;
  }
  if (tmRibbonRafId != null) {
    window.cancelAnimationFrame(tmRibbonRafId);
    tmRibbonRafId = null;
  }
  previewResizeObserver?.disconnect();
  previewResizeObserver = null;
  customEditorResizeObserver?.disconnect();
  customEditorResizeObserver = null;
  topScrollResizeObs?.disconnect();
  topScrollResizeObs = null;
  window.removeEventListener('keydown', handleKeydown);
  window.removeEventListener('click', handleDocumentClick);
});
</script>

<template>
  <div ref="rootRef" class="session-view" @contextmenu="onMergeContextMenu">
    <div class="session-toolbar">
      <button class="btn primary sm" @click="loadAllAndMerge(true)">
        <Icon name="refresh" :size="13" /> {{ tr('重新合并', 'Re-Merge') }}
      </button>
      <button
        class="btn sm"
        :title="t('swap')"
        :aria-label="t('swap')"
        :disabled="!leftPathIn && !rightPathIn && !leftText && !rightText"
        @click="swapLeftRight"
      >
        <Icon name="swap" :size="13" /> {{ t('swap') }}
      </button>
      <div class="toolbar-sep" />
      <button
        class="btn sm"
        :disabled="allConflictHunks.length === 0"
        :title="`${t('prevConflict')} (Shift+F7)`"
        @click="jumpConflict(-1)"
      >
        <Icon name="arrowUp" :size="13" /> {{ t('prevConflict') }}
      </button>
      <button
        class="btn sm"
        :disabled="allConflictHunks.length === 0"
        :title="`${t('nextConflict')} (F7)`"
        @click="jumpConflict(1)"
      >
        <Icon name="arrowDown" :size="13" /> {{ t('nextConflict') }}
      </button>

      <span v-if="allConflictHunks.length === 0" class="stat-pill green">
        {{ tr('✓ 无冲突', '✓ No conflicts') }}
      </span>
      <template v-else-if="unresolvedConflicts.length > 0">
        <span class="stat-pill red">
          {{ t('mergeUnresolvedProgress').replace('{unresolved}', String(unresolvedConflicts.length)) }}
        </span>
        <span class="stat-pill green">
          {{
            t('mergeResolvedProgress')
              .replace('{resolved}', String(resolvedConflictsCount))
              .replace('{total}', String(allConflictHunks.length))
          }}
        </span>
      </template>
      <span v-else class="stat-pill green">
        {{ t('mergeAllConflictsResolved').replace('{total}', String(allConflictHunks.length)) }}
      </span>

      <div class="toolbar-sep" />
      <button
        class="btn sm"
        :disabled="undoStack.length === 0"
        :title="`${t('mergeUndo')} (Ctrl+Z)`"
        :aria-label="t('mergeUndo')"
        @click="undoMerge"
      >
        ↶
      </button>
      <button
        class="btn sm"
        :disabled="redoStack.length === 0"
        :title="`${t('mergeRedo')} (Ctrl+Y)`"
        :aria-label="t('mergeRedo')"
        @click="redoMerge"
      >
        ↷
      </button>
      <button class="btn sm" :disabled="allConflictHunks.length === 0" @click="resolveAllConflicts('takeLeft')">
        {{ tr('全部采用左侧', 'All Left') }}
      </button>
      <button class="btn sm" :disabled="allConflictHunks.length === 0" @click="resolveAllConflicts('takeRight')">
        {{ tr('全部采用右侧', 'All Right') }}
      </button>
      <button
        class="btn sm"
        :class="{ active: localWordWrap }"
        :title="tr('切换长行自动软换行', 'Toggle soft line wrap')"
        @click="localWordWrap = !localWordWrap"
      >
        ↩ {{ tr('软换行', 'Wrap') }}
      </button>
      <button
        type="button"
        class="btn sm"
        :class="{ active: foldUnchangedHunks }"
        :aria-pressed="foldUnchangedHunks"
        data-testid="btn-merge-fold-toggle"
        :title="t('collapseUnchanged')"
        @click="toggleFoldUnchangedHunks"
      >
        ⋯ {{ t('collapseUnchanged') }}
      </button>
      <label class="tm-rule-check">
        <input v-model="mergeIgnoreCase" type="checkbox" @change="recomputeMerge()" /> {{ t('ignoreCase') }}
      </label>
      <label class="tm-rule-check">
        <input v-model="mergeIgnoreWhitespace" type="checkbox" @change="recomputeMerge()" /> {{ t('wsAll') }}
      </label>
      <label
        class="tm-rule-check"
        :title="tr('仅显示当前未解决的冲突块，便于聚焦处理剩余冲突', 'Filter rendered merge view to show only unresolved conflict hunks')"
      >
        <input
          v-model="onlyConflicts"
          type="checkbox"
          data-testid="chk-tm-only-conflicts"
        />
        {{ tr('仅看冲突块', 'Only Conflicts') }}
      </label>
      <label
        class="tm-rule-check tm-word-merge-check"
        :title="tr('当左右两侧修改同一行内的不同词段时，自动执行行内词级三路合并以减少冲突', 'Auto-resolve non-overlapping intra-line word edits into clean merged lines')"
      >
        <input
          v-model="mergeAutoResolveWordLevel"
          type="checkbox"
          data-testid="chk-tm-word-auto-merge"
          @change="recomputeMerge()"
        />
        {{ tr('行内词级自动合并', 'Word-Level Auto-Merge') }}
      </label>
      <span
        v-if="wordAutoMergedCount > 0"
        class="tm-word-merged-pill"
        data-testid="stat-tm-word-merged-count"
      >
        {{ wordAutoMergedCount }} {{ tr('词级合并', 'Word-Merged') }}
      </span>
      <span
        v-if="regexAutoResolvedCount > 0"
        class="tm-regex-resolved-pill"
        data-testid="stat-tm-regex-resolved-count"
      >
        {{ regexAutoResolvedCount }} {{ tr('正则消解', 'Regex-Resolved') }}
      </span>

      <!-- Regex Auto-Resolve Rules Popover -->
      <div ref="regexRulesPopoverRef" class="tm-struct-dropdown">
        <button
          type="button"
          class="btn sm"
          :class="{ active: showRegexRulesPopover || enabledRegexRules.length > 0 }"
          :aria-expanded="showRegexRulesPopover"
          data-testid="btn-tm-regex-rules"
          :title="tr('配置正则规则自动消解匹配模式的冲突块（如版本号、时间戳、注释）', 'Configure regex rules to automatically resolve matching conflict hunks')"
          @click.stop="showRegexRulesPopover = !showRegexRulesPopover"
        >
          {{ tr('正则自动消解', 'Regex Auto-Resolve') }}
          <span v-if="enabledRegexRules.length > 0" class="anchor-count-pill">
            {{ enabledRegexRules.length }}
          </span>
        </button>
        <div
          v-if="showRegexRulesPopover"
          class="tm-regex-popover"
          data-testid="tm-regex-rules-popover"
          role="region"
          :aria-label="tr('正则自动消解规则', 'Regex Auto-Resolve Rules')"
          @click.stop
        >
          <div class="tm-struct-pop-head">
            <span class="tm-struct-pop-title">{{ tr('正则自动消解规则', 'Regex Auto-Resolve Rules') }}</span>
            <button
              type="button"
              class="btn ghost xs"
              :aria-label="t('close')"
              @click="showRegexRulesPopover = false"
            >
              <Icon name="close" :size="12" />
            </button>
          </div>
          <div class="tm-regex-form">
            <input
              v-model="newRegexRulePattern"
              class="input mono"
              data-testid="input-tm-regex-pattern"
              :placeholder="tr('正则模式（如 ^version\\s*=）...', 'Regex pattern (e.g. ^version\\s*=)...')"
              :aria-label="tr('正则模式', 'Regex pattern')"
              @keydown.enter.prevent="addRegexAutoResolveRule"
            />
            <div class="tm-regex-form-row">
              <select
                v-model="newRegexRulePrefer"
                class="select"
                data-testid="select-tm-regex-prefer"
                :aria-label="tr('消解策略', 'Preference')"
              >
                <option value="left">{{ tr('采用左侧', 'Prefer Left') }}</option>
                <option value="right">{{ tr('采用右侧', 'Prefer Right') }}</option>
                <option value="base">{{ tr('保留基准', 'Prefer Base') }}</option>
              </select>
              <label class="tm-rule-check">
                <input
                  v-model="newRegexRuleCaseInsensitive"
                  type="checkbox"
                  data-testid="chk-tm-regex-ci"
                />
                {{ tr('忽略大小写', 'Ignore Case') }}
              </label>
              <button
                type="button"
                class="btn sm primary"
                data-testid="btn-tm-regex-add"
                @click="addRegexAutoResolveRule"
              >
                {{ tr('添加', 'Add') }}
              </button>
            </div>
            <div v-if="newRegexRuleError" class="tm-regex-error" data-testid="tm-regex-error">
              {{ newRegexRuleError }}
            </div>
          </div>

          <div v-if="regexAutoResolveRules.length === 0" class="tm-regex-empty">
            {{ tr('尚未配置正则自动消解规则', 'No regex auto-resolve rules configured yet') }}
          </div>
          <ul v-else class="tm-regex-list" role="list">
            <li
              v-for="rule in regexAutoResolveRules"
              :key="rule.id"
              class="tm-regex-item"
              data-testid="tm-regex-rule-item"
            >
              <input
                type="checkbox"
                :checked="rule.enabled"
                :data-testid="`chk-tm-regex-toggle-${rule.id}`"
                :aria-label="tr('启用规则', 'Enable rule')"
                @change="toggleRegexAutoResolveRule(rule.id)"
              />
              <code class="tm-regex-pat mono" :class="{ disabled: !rule.enabled }" :title="rule.pattern">
                {{ rule.pattern }}
              </code>
              <span class="stat-pill blue">{{ regexPreferLabel(rule.prefer) }}</span>
              <span v-if="rule.caseInsensitive" class="tm-regex-ci-tag mono" :title="tr('忽略大小写', 'Case-insensitive')">i</span>
              <button
                type="button"
                class="btn ghost xs"
                :data-testid="`btn-tm-regex-del-${rule.id}`"
                :aria-label="t('trRemove')"
                @click="deleteRegexAutoResolveRule(rule.id)"
              >
                ×
              </button>
            </li>
          </ul>
          <div v-if="regexAutoResolveRules.length > 0" class="tm-regex-foot">
            <button
              type="button"
              class="btn xs ghost"
              data-testid="btn-tm-regex-clear"
              @click="clearRegexAutoResolveRules"
            >
              {{ tr('清空规则', 'Clear Rules') }}
            </button>
          </div>
        </div>
      </div>
      <button
        type="button"
        class="btn sm"
        :class="{ active: showMergeRibbons }"
        :aria-pressed="showMergeRibbons"
        data-testid="btn-tm-toggle-ribbons"
        :title="tr('显示/隐藏三栏间平滑贝塞尔差异桥接连线', 'Toggle smooth Bezier diff bridge ribbons between Left, Base & Right')"
        @click="toggleMergeRibbons"
      >
        ∿ {{ tr('差异连线', 'Ribbons') }}
      </button>
      <button
        type="button"
        class="btn sm"
        :class="{ active: showAnchorBar || manualAnchors.length > 0 }"
        data-testid="btn-merge-align-anchor"
        :title="tr('通过手动对齐锚点固定左侧、基准、右侧对应行号以隔离区块', 'Pin (Left, Base, Right) line anchors to isolate merge segments')"
        @click="showAnchorBar = !showAnchorBar"
      >
        📌 {{ tr('手动对齐锚点', 'Align Anchor') }}
        <span v-if="manualAnchors.length > 0" class="anchor-count-pill">{{ manualAnchors.length }}</span>
      </button>

      <!-- Tree-Aware Structured 3-Way Semantic Merge Popover -->
      <div ref="structuredPopoverRef" class="tm-struct-dropdown">
        <button
          type="button"
          class="btn sm"
          :class="{ active: showStructuredPopover || Boolean(structuredResult) }"
          :aria-expanded="showStructuredPopover"
          data-testid="btn-structured-merge"
          :title="tr('按 JSON / YAML / XML / TOML 语法树自动合并不同路径改动并精准列出路径级冲突', 'Merge JSON / YAML / XML / TOML by syntax tree and isolate path-level conflicts')"
          @click.stop="showStructuredPopover = !showStructuredPopover"
        >
          {{ tr('结构化语义合并', 'Structured Merge') }}
        </button>
        <div
          v-if="showStructuredPopover"
          class="tm-struct-popover"
          data-testid="structured-merge-popover"
          role="region"
          :aria-label="tr('结构化语义合并', 'Structured Merge')"
          @click.stop
        >
          <div class="tm-struct-pop-head">
            <span class="tm-struct-pop-title">{{ tr('结构化语义合并', 'Structured Merge') }}</span>
            <button
              type="button"
              class="btn ghost xs"
              :aria-label="t('close')"
              @click="showStructuredPopover = false"
            >
              <Icon name="close" :size="12" />
            </button>
          </div>
          <label class="tm-struct-field">
            <span>{{ tr('结构格式', 'Format') }}</span>
            <select
              v-model="structuredFormat"
              class="select"
              data-testid="select-structured-format"
              :aria-label="tr('结构格式', 'Format')"
            >
              <option value="auto">{{ tr('自动识别 (Auto)', 'Auto Detect') }}</option>
              <option value="json">JSON</option>
              <option value="yaml">YAML</option>
              <option value="xml">XML</option>
              <option value="toml">TOML</option>
            </select>
          </label>
          <div v-if="structuredFileHint" class="tm-struct-hint mono" :title="structuredFileHint">
            {{ tr('参考文件', 'Hint') }}: {{ basename(structuredFileHint) }}
          </div>
          <button
            type="button"
            class="btn sm primary tm-struct-run-btn"
            data-testid="btn-run-structured-merge"
            :disabled="structuredRunning || (!leftText && !baseText && !rightText)"
            @click="runStructuredMerge"
          >
            {{ structuredRunning ? tr('正在分析树结构...', 'Analyzing tree...') : tr('执行结构化合并', 'Run Structured Merge') }}
          </button>
        </div>
      </div>

      <button class="btn sm" :class="{ active: customOutputMode }" @click="customOutputMode = !customOutputMode">
        <Icon name="edit" :size="13" />
        {{ customOutputMode ? tr('返回块视图', 'Block Preview') : tr('自由编辑输出', 'Free Edit Output') }}
      </button>
      <span v-if="customOutputDirty" class="stat-pill amber">
        {{ tr('已自由编辑', 'Custom Edited') }}
      </span>

      <div style="flex: 1" />
      <button
        class="btn sm"
        :class="{ active: mergeSearchOpen }"
        :disabled="!result"
        :title="tr('在合并块中查找 (Ctrl+F)', 'Find in merge hunks (Ctrl+F)')"
        @click="mergeSearchOpen ? closeMergeSearch() : openMergeSearch()"
      >
        <Icon name="search" :size="13" /> {{ tr('查找', 'Find') }}
      </button>
      <button
        class="btn sm"
        :disabled="!result"
        :title="t('exportHtml')"
        @click="doExportMergeHtml"
      >
        <Icon name="download" :size="13" /> {{ t('exportHtml') }}
      </button>
      <button class="btn primary sm" :title="tr('保存合并输出 (Ctrl+S)', 'Save Merged Output (Ctrl+S)')" @click="saveMergedOutput">
        <Icon name="save" :size="13" /> {{ tr('保存合并输出', 'Save Merged') }}
      </button>
      <button
        class="btn sm"
        @click="emit('save-session', leftPathIn, rightPathIn, basePathIn, outputPathIn)"
      >
        <Icon name="pin" :size="13" /> {{ t('saveSession') }}
      </button>
    </div>

    <!-- Extracted Document Read-Only Banner -->
    <div v-if="extractionBanner" class="doc-extract-banner" role="note" :title="extractionTitle">
      <span>{{ extractionBanner }}</span>
      <button
        v-if="leftPathIn.trim() && rightPathIn.trim()"
        class="btn sm ghost"
        type="button"
        @click="emit('open-tab', 'hexCompare', leftPathIn.trim(), rightPathIn.trim())"
      >
        {{ t('docOpenHex') }}
      </button>
    </div>

    <!-- Large-File (>64 MB) 3-Way Window Navigation Bar -->
    <div v-if="largeThreeWayActive" class="tm-large-window-bar" data-testid="tm-large-window-bar">
      <span class="mono">
        {{ tr('大文件三路分窗模式', 'Large 3-Way Window') }}
        #{{ largeThreeWayWindowIdx + 1 }}/{{ largeThreeWayTotalWindows }}
        (L{{ largeThreeWayLeftStart }} · B{{ largeThreeWayBaseStart }} · R{{ largeThreeWayRightStart }})
      </span>
      <div class="tm-large-window-actions">
        <button
          type="button"
          class="btn xs"
          :disabled="largeThreeWayWindowIdx <= 0"
          @click="loadLargeThreeWayWindow(largeThreeWayWindowIdx - 1)"
        >
          {{ tr('上一窗口', 'Prev Window') }}
        </button>
        <button
          type="button"
          class="btn xs"
          :disabled="largeThreeWayWindowIdx + 1 >= largeThreeWayTotalWindows"
          @click="loadLargeThreeWayWindow(largeThreeWayWindowIdx + 1)"
        >
          {{ tr('下一窗口', 'Next Window') }}
        </button>
      </div>
    </div>

    <!-- Inline Search Bar (Ctrl+F) -->
    <div v-if="mergeSearchOpen" class="merge-search-bar">
      <Icon name="search" :size="13" />
      <input
        ref="mergeSearchInputEl"
        v-model="mergeSearchQuery"
        class="input merge-search-input"
        :placeholder="tr('在左/基准/右及合并结果中搜索... (Enter / F3 下一个，Esc 关闭)', 'Find across left/base/right & merged output... (Enter / F3 next, Esc close)')"
        @keydown.enter.exact.prevent="jumpMergeSearch(1, false)"
        @keydown.shift.enter.prevent="jumpMergeSearch(-1, false)"
        @keydown.esc.stop="closeMergeSearch(true)"
      />
      <span class="merge-search-count" aria-live="polite">
        {{ mergeSearchQuery.trim() ? (mergeSearchMatches.length ? `${mergeSearchIdx + 1}/${mergeSearchMatches.length}` : '0/0') : '' }}
      </span>
      <button class="btn xs" :disabled="mergeSearchMatches.length === 0" :aria-label="tr('上一个匹配', 'Previous match')" @click="jumpMergeSearch(-1, true)">↑</button>
      <button class="btn xs" :disabled="mergeSearchMatches.length === 0" :aria-label="tr('下一个匹配', 'Next match')" @click="jumpMergeSearch(1, true)">↓</button>
      <button class="btn xs" :aria-label="tr('关闭查找', 'Close search')" @click="closeMergeSearch(false)">×</button>
    </div>

    <!-- Manual Block Alignment Anchors Bar (B9) -->
    <div v-if="showAnchorBar || manualAnchors.length > 0" class="merge-anchor-bar" data-testid="merge-anchor-bar">
      <div v-if="showAnchorBar" class="merge-anchor-form">
        <span class="anchor-bar-lbl">📌 {{ tr('手动对齐锚点', 'Align Anchor') }}:</span>
        <label class="anchor-field">
          <span>L</span>
          <input
            v-model="anchorLeftInput"
            type="number"
            min="1"
            class="input mono anchor-num-in"
            data-testid="input-anchor-left"
            :placeholder="tr('左行', 'Left')"
            @keydown.enter.prevent="addManualAnchorFromInputs"
          />
        </label>
        <label class="anchor-field">
          <span>B</span>
          <input
            v-model="anchorBaseInput"
            type="number"
            min="1"
            class="input mono anchor-num-in"
            data-testid="input-anchor-base"
            :placeholder="tr('基准行', 'Base')"
            @keydown.enter.prevent="addManualAnchorFromInputs"
          />
        </label>
        <label class="anchor-field">
          <span>R</span>
          <input
            v-model="anchorRightInput"
            type="number"
            min="1"
            class="input mono anchor-num-in"
            data-testid="input-anchor-right"
            :placeholder="tr('右行', 'Right')"
            @keydown.enter.prevent="addManualAnchorFromInputs"
          />
        </label>
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-add-merge-anchor"
          @click="addManualAnchorFromInputs"
        >
          {{ tr('固定锚点', 'Pin Anchor') }}
        </button>
        <span class="anchor-hint">{{ tr('点击任意行号可自动填入', 'Click any line number to fill') }}</span>
      </div>
      <div v-if="manualAnchors.length > 0" class="merge-anchor-badges" data-testid="merge-anchor-badges">
        <span
          v-for="(anchor, idx) in manualAnchors"
          :key="`${anchor.leftLine}-${anchor.baseLine}-${anchor.rightLine}-${idx}`"
          class="anchor-badge mono"
        >
          L{{ anchor.leftLine ?? '-' }} · B{{ anchor.baseLine ?? '-' }} · R{{ anchor.rightLine ?? '-' }}
          <button
            type="button"
            class="anchor-badge-rm"
            :data-testid="`btn-remove-merge-anchor-${idx}`"
            :aria-label="t('trRemove')"
            @click="removeManualAnchor(idx)"
          >
            ×
          </button>
        </span>
        <button
          type="button"
          class="btn xs ghost"
          data-testid="btn-clear-merge-anchors"
          @click="clearManualAnchors"
        >
          {{ tr('清除全部', 'Clear All') }}
        </button>
      </div>
    </div>

    <!-- Tree-Aware Structured Semantic Merge Summary & Conflicts Banner -->
    <div
      v-if="structuredResult"
      class="tm-struct-banner"
      data-testid="structured-merge-banner"
      role="region"
      :aria-label="tr('结构化语义合并结果', 'Structured Merge Result')"
    >
      <div class="tm-struct-banner-head">
        <div class="tm-struct-banner-stats">
          <span class="tm-struct-banner-title">{{ tr('结构化语义合并', 'Structured Merge') }}</span>
          <span class="stat-pill blue mono" data-testid="structured-merge-format">
            {{ structuredResult.format.toUpperCase() }}
          </span>
          <span
            class="stat-pill"
            :class="structuredResult.usedStructuredEngine ? 'green' : 'amber'"
            data-testid="structured-merge-engine"
          >
            {{
              structuredResult.usedStructuredEngine
                ? tr('树级语义引擎', 'Tree-Aware Engine')
                : tr('行级回退', 'Line Fallback')
            }}
          </span>
          <span class="stat-pill blue" data-testid="structured-merge-automerged">
            {{ structuredResult.autoMergedPaths }} {{ tr('处路径自动合并', 'paths auto-merged') }}
          </span>
          <span
            class="stat-pill"
            :class="structuredResult.conflictCount > 0 ? 'red' : 'green'"
            data-testid="structured-merge-conflicts-count"
          >
            {{ structuredResult.conflictCount }} {{ tr('处路径冲突', 'conflicts') }}
          </span>
        </div>
        <div class="tm-struct-banner-actions">
          <button
            v-if="structuredResult.conflicts.length > 0"
            type="button"
            class="btn xs"
            data-testid="btn-toggle-structured-conflicts"
            @click="structuredConflictsExpanded = !structuredConflictsExpanded"
          >
            {{
              structuredConflictsExpanded
                ? tr('收起冲突列表', 'Hide Conflicts')
                : tr('展开冲突列表', 'Show Conflicts')
            }}
            ({{ structuredResult.conflicts.length }})
          </button>
          <button
            type="button"
            class="btn sm primary"
            data-testid="btn-apply-structured-merge"
            @click="applyStructuredMergeResult"
          >
            {{ tr('应用结构化合并结果', 'Apply Structured Result') }}
          </button>
          <button
            type="button"
            class="btn xs ghost"
            :aria-label="t('close')"
            @click="structuredResult = null"
          >
            <Icon name="close" :size="12" />
          </button>
        </div>
      </div>

      <div
        v-if="structuredResult.conflicts.length > 0 && structuredConflictsExpanded"
        class="tm-struct-conflicts"
        data-testid="structured-conflicts-list"
      >
        <div
          v-for="(conflict, cIdx) in structuredResult.conflicts"
          :key="`${conflict.path}-${cIdx}`"
          class="tm-struct-conflict-item"
          data-testid="structured-conflict-item"
        >
          <div class="tm-sc-head">
            <span class="tm-sc-path mono">{{ conflict.path }}</span>
            <span class="tm-sc-reason">{{ conflict.reason }}</span>
          </div>
          <div class="tm-sc-vals">
            <div class="tm-sc-val base">
              <span class="tm-sc-lbl">BASE</span>
              <code class="mono">{{ conflict.baseValue ?? '∅' }}</code>
            </div>
            <div class="tm-sc-val left">
              <span class="tm-sc-lbl">LEFT</span>
              <code class="mono">{{ conflict.leftValue ?? '∅' }}</code>
            </div>
            <div class="tm-sc-val right">
              <span class="tm-sc-lbl">RIGHT</span>
              <code class="mono">{{ conflict.rightValue ?? '∅' }}</code>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- Unsaved Merge Draft Recovery Banner -->
    <div v-if="pendingMergeDraft" class="draft-recovery-banner" role="status">
      <span class="draft-banner-text">
        {{ t('msg.tmerge.draftFoundBanner', { time: formatDraftTime(pendingMergeDraft.savedAt) }) }}
      </span>
      <div class="draft-banner-actions">
        <button class="btn sm primary" @click="restorePendingMergeDraft">
          {{ tr('恢复上次未保存草稿', 'Restore Draft') }}
        </button>
        <button class="btn sm" @click="discardPendingMergeDraft">
          {{ tr('丢弃草稿', 'Discard') }}
        </button>
      </div>
    </div>

    <!-- Three-Way File Path Bar -->
    <div class="path-bar-grid three-col">
      <div class="path-box">
        <span class="side-pill left">LEFT</span>
        <input
          v-model="leftPathIn"
          class="input mono"
          :placeholder="
            props.initialLeftText !== undefined
              ? tr('Git Ours (:2:) 已载入内存...', 'Git Ours (:2:) loaded in memory...')
              : tr('左侧文件 (Ours)...', 'Left file (Ours)...')
          "
          @keydown.enter="loadAllAndMerge(true)"
        />
        <button
          class="btn sm"
          :title="tr('浏览左侧文件', 'Browse Left file')"
          :aria-label="tr('浏览左侧文件', 'Browse Left file')"
          @click="browse('left')"
        >
          ...
        </button>
      </div>
      <div class="path-box">
        <span class="side-pill base">BASE</span>
        <input
          v-model="basePathIn"
          class="input mono"
          :placeholder="
            props.initialBaseText !== undefined
              ? tr('Git Base (:1:) 已载入内存...', 'Git Base (:1:) loaded in memory...')
              : tr('基准文件 (Ancestor)...', 'Base file (Ancestor)...')
          "
          @keydown.enter="loadAllAndMerge(true)"
        />
        <button
          class="btn sm"
          :title="tr('浏览基准文件', 'Browse Base file')"
          :aria-label="tr('浏览基准文件', 'Browse Base file')"
          @click="browse('base')"
        >
          ...
        </button>
      </div>
      <div class="path-box">
        <span class="side-pill right">RIGHT</span>
        <input
          v-model="rightPathIn"
          class="input mono"
          :placeholder="
            props.initialRightText !== undefined
              ? tr('Git Theirs (:3:) 已载入内存...', 'Git Theirs (:3:) loaded in memory...')
              : tr('右侧文件 (Theirs)...', 'Right file (Theirs)...')
          "
          @keydown.enter="loadAllAndMerge(true)"
        />
        <button
          class="btn sm"
          :title="tr('浏览右侧文件', 'Browse Right file')"
          :aria-label="tr('浏览右侧文件', 'Browse Right file')"
          @click="browse('right')"
        >
          ...
        </button>
      </div>
    </div>

    <!-- Top 3-Pane Aligned Hunks + Interactive Minimap + Bottom Merged Output -->
    <div v-if="result" class="merge-layout">
      <div class="merge-top-stage">
      <!-- Top 3 synchronized columns -->
      <div ref="topScrollEl" class="merge-top-scroll" @scroll.passive="onMergeTopScroll">
        <!-- Sticky-Viewport O(visible) SVG Bezier Diff Bridge Ribbons -->
        <div v-if="showMergeRibbons" class="tm-ribbon-sticky">
          <svg
            class="tm-ribbon-svg"
            data-testid="tm-bezier-ribbons"
            :style="{
              width: `${tmRibbonBox.width}px`,
              height: `${tmRibbonBox.height}px`,
            }"
            :viewBox="`0 0 ${Math.max(1, tmRibbonBox.width)} ${Math.max(1, tmRibbonBox.height)}`"
            preserveAspectRatio="none"
            aria-hidden="true"
          >
            <g
              v-for="rb in tmRibbons"
              :key="rb.key"
              :class="['tm-ribbon-group', `tmr-${rb.tone}`, { active: rb.active, hovered: rb.hovered }]"
            >
              <path :d="rb.fillPath" class="tm-ribbon-fill" />
              <path :d="rb.topPath" class="tm-ribbon-edge" />
              <path :d="rb.bottomPath" class="tm-ribbon-edge" />
            </g>
          </svg>
        </div>

        <div
          v-if="onlyConflicts && visibleMergeHunks.length === 0"
          class="tm-only-conflicts-empty"
          data-testid="tm-only-conflicts-empty"
        >
          <span>{{ tr('✓ 当前没有未解决的冲突块', '✓ No unresolved conflicts remaining') }}</span>
          <button
            type="button"
            class="btn sm"
            data-testid="btn-tm-show-all-hunks"
            @click="onlyConflicts = false"
          >
            {{ tr('显示全部区块', 'Show All Hunks') }}
          </button>
        </div>

        <div
          v-for="hunk in visibleMergeHunks"
          :key="hunk.id"
          :data-merge-hunk="hunk.id"
          class="merge-hunk-block"
          :class="[
            `mk-${hunk.kind}`,
            {
              resolved: hunk.kind === 'conflict' && hunk.resolution !== 'unresolved',
              'is-word-merged': Boolean(hunk.wordAutoMerged),
              'is-regex-resolved': Boolean(hunk.regexAutoResolved),
              'merge-hunk-active': activeConflictHunkId === hunk.id,
              'merge-hunk-match': !customOutputMode && mergeSearchHunkSet.has(hunk.id),
              'merge-hunk-match-active': activeSearchHunkId === hunk.id,
            },
          ]"
          @mouseenter="onMergeHunkHover(hunk.kind !== 'equal' ? hunk.id : null)"
          @mouseleave="onMergeHunkHover(null)"
        >
          <!-- Conflict Action Bar -->
          <div v-if="hunk.kind !== 'equal'" class="mh-bar">
            <span class="mh-title">
              <template v-if="hunk.kind === 'conflict'">
                ⚠ {{ t('msg.tmerge.conflictHunkNum', { num: hunk.id + 1 }) }} ({{ hunk.resolution === 'unresolved' ? t('unresolved') : t('resolved') }})
              </template>
              <template v-else-if="hunk.kind === 'leftChanged'">
                ← {{ tr('左侧修改（已自动合并）', 'Left changed (auto-merged)') }}
              </template>
              <template v-else-if="hunk.kind === 'rightChanged'">
                → {{ tr('右侧修改（已自动合并）', 'Right changed (auto-merged)') }}
              </template>
              <template v-else>{{ tr('双方一致修改', 'Both modified identically') }}</template>
              <span
                v-if="hunk.wordAutoMerged"
                class="tm-word-merged-pill"
                data-testid="badge-tm-word-merged"
              >
                {{ tr('词级合并', 'Word-Merged') }}
              </span>
              <span
                v-if="hunk.regexAutoResolved"
                class="tm-regex-resolved-pill"
                data-testid="badge-tm-regex-resolved"
              >
                {{ tr('正则消解', 'Regex-Resolved') }}
              </span>
            </span>
            <div class="mh-actions">
              <button
                type="button"
                class="btn sm ghost"
                data-testid="btn-pin-hunk-anchor"
                :title="tr('将此块起始行固定为对齐锚点', 'Pin block start lines as alignment anchor')"
                @click="pinHunkStartAnchor(hunk)"
              >
                📌
              </button>
              <button class="btn sm" :class="{ active: hunk.resolution === 'takeLeft' }" @click="resolveHunk(hunk, 'takeLeft')">{{ t('takeLeft') }}</button>
              <button class="btn sm" :class="{ active: hunk.resolution === 'takeBase' }" @click="resolveHunk(hunk, 'takeBase')">{{ t('takeBase') }}</button>
              <button class="btn sm" :class="{ active: hunk.resolution === 'takeRight' }" @click="resolveHunk(hunk, 'takeRight')">{{ t('takeRight') }}</button>
              <button class="btn sm" :class="{ active: hunk.resolution === 'takeLeftRight' }" @click="resolveHunk(hunk, 'takeLeftRight')">{{ t('takeBothLR') }}</button>
              <button class="btn sm" :class="{ active: hunk.resolution === 'takeRightLeft' }" @click="resolveHunk(hunk, 'takeRightLeft')">{{ t('takeBothRL') }}</button>
            </div>
          </div>

          <template v-if="isEqualHunkFolded(hunk)">
            <div class="mh-cols" :class="{ 'with-ribbons': showMergeRibbons }">
              <div class="mh-pane left selectable" :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }" :style="codePaneStyle">
                <div v-for="(line, li) in hunk.leftLines.slice(0, getEqualFoldInfo(hunk).headCount)" :key="`h-${li}`" class="mh-line" :class="{ 'no-ln': !showLineNums }">
                  <span v-if="showLineNums" class="mh-ln">{{ hunk.leftStart + li }}</span>
                  <span class="mh-code" v-html="renderMergeCode(line)" />
                </div>
              </div>
              <div v-if="showMergeRibbons" class="mh-bridge mh-bridge-lb" aria-hidden="true" />
              <div class="mh-pane base selectable" :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }" :style="codePaneStyle">
                <div v-for="(line, bi) in hunk.baseLines.slice(0, getEqualFoldInfo(hunk).headCount)" :key="`h-${bi}`" class="mh-line" :class="{ 'no-ln': !showLineNums }">
                  <span v-if="showLineNums" class="mh-ln">{{ hunk.baseStart + bi }}</span>
                  <span class="mh-code" v-html="renderMergeCode(line)" />
                </div>
              </div>
              <div v-if="showMergeRibbons" class="mh-bridge mh-bridge-br" aria-hidden="true" />
              <div class="mh-pane right selectable" :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }" :style="codePaneStyle">
                <div v-for="(line, ri) in hunk.rightLines.slice(0, getEqualFoldInfo(hunk).headCount)" :key="`h-${ri}`" class="mh-line" :class="{ 'no-ln': !showLineNums }">
                  <span v-if="showLineNums" class="mh-ln">{{ hunk.rightStart + ri }}</span>
                  <span class="mh-code" v-html="renderMergeCode(line)" />
                </div>
              </div>
            </div>
            <button
              type="button"
              class="merge-fold-bar"
              data-testid="merge-fold-bar"
              @click="expandEqualHunk(hunk.id)"
            >
              ⋯ {{ getEqualFoldInfo(hunk).hiddenCount }} · {{ t('expandAll') }}
            </button>
            <div class="mh-cols" :class="{ 'with-ribbons': showMergeRibbons }">
              <div class="mh-pane left selectable" :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }" :style="codePaneStyle">
                <div v-for="(line, li) in hunk.leftLines.slice(getEqualFoldInfo(hunk).tailStart)" :key="`t-${li}`" class="mh-line" :class="{ 'no-ln': !showLineNums }">
                  <span v-if="showLineNums" class="mh-ln">{{ hunk.leftStart + getEqualFoldInfo(hunk).tailStart + li }}</span>
                  <span class="mh-code" v-html="renderMergeCode(line)" />
                </div>
              </div>
              <div v-if="showMergeRibbons" class="mh-bridge mh-bridge-lb" aria-hidden="true" />
              <div class="mh-pane base selectable" :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }" :style="codePaneStyle">
                <div v-for="(line, bi) in hunk.baseLines.slice(getEqualFoldInfo(hunk).tailStart)" :key="`t-${bi}`" class="mh-line" :class="{ 'no-ln': !showLineNums }">
                  <span v-if="showLineNums" class="mh-ln">{{ hunk.baseStart + getEqualFoldInfo(hunk).tailStart + bi }}</span>
                  <span class="mh-code" v-html="renderMergeCode(line)" />
                </div>
              </div>
              <div v-if="showMergeRibbons" class="mh-bridge mh-bridge-br" aria-hidden="true" />
              <div class="mh-pane right selectable" :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }" :style="codePaneStyle">
                <div v-for="(line, ri) in hunk.rightLines.slice(getEqualFoldInfo(hunk).tailStart)" :key="`t-${ri}`" class="mh-line" :class="{ 'no-ln': !showLineNums }">
                  <span v-if="showLineNums" class="mh-ln">{{ hunk.rightStart + getEqualFoldInfo(hunk).tailStart + ri }}</span>
                  <span class="mh-code" v-html="renderMergeCode(line)" />
                </div>
              </div>
            </div>
          </template>

          <div v-else class="mh-cols" :class="{ 'with-ribbons': showMergeRibbons }">
            <div class="mh-pane left selectable" :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }" :style="codePaneStyle">
              <template v-if="hunk.leftLines.length > 0">
                <div v-for="(line, li) in hunk.leftLines" :key="li" class="mh-line" :class="{ 'no-ln': !showLineNums }">
                  <span
                    v-if="showLineNums"
                    class="mh-ln"
                    :class="{ pickable: showAnchorBar }"
                    :title="showAnchorBar ? tr('点击填入左侧锚点行号', 'Click to fill Left anchor line') : undefined"
                    @click="pickLineForAnchor('left', hunk.leftStart + li)"
                  >{{ hunk.leftStart + li }}</span>
                  <span v-if="hunk.kind !== 'equal'" class="mh-code">
                    <span
                      v-for="(sp, si) in getHunkInlineSpans(hunk, 'left', li, line)"
                      :key="si"
                      :class="{ 'mh-hl-l': sp.changed }"
                      v-html="renderMergeCode(sp.text)"
                    />
                  </span>
                  <span v-else class="mh-code" v-html="renderMergeCode(line)" />
                </div>
              </template>
              <div v-else class="mh-line" :class="{ 'no-ln': !showLineNums }">
                <span v-if="showLineNums" class="mh-ln" />
                <span class="mh-code">&nbsp;</span>
              </div>
            </div>
            <div v-if="showMergeRibbons" class="mh-bridge mh-bridge-lb" aria-hidden="true" />
            <div class="mh-pane base selectable" :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }" :style="codePaneStyle">
              <template v-if="hunk.baseLines.length > 0">
                <div v-for="(line, bi) in hunk.baseLines" :key="bi" class="mh-line" :class="{ 'no-ln': !showLineNums }">
                  <span
                    v-if="showLineNums"
                    class="mh-ln"
                    :class="{ pickable: showAnchorBar }"
                    :title="showAnchorBar ? tr('点击填入基准锚点行号', 'Click to fill Base anchor line') : undefined"
                    @click="pickLineForAnchor('base', hunk.baseStart + bi)"
                  >{{ hunk.baseStart + bi }}</span>
                  <span class="mh-code" v-html="renderMergeCode(line)" />
                </div>
              </template>
              <div v-else class="mh-line" :class="{ 'no-ln': !showLineNums }">
                <span v-if="showLineNums" class="mh-ln" />
                <span class="mh-code">&nbsp;</span>
              </div>
            </div>
            <div v-if="showMergeRibbons" class="mh-bridge mh-bridge-br" aria-hidden="true" />
            <div class="mh-pane right selectable" :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }" :style="codePaneStyle">
              <template v-if="hunk.rightLines.length > 0">
                <div v-for="(line, ri) in hunk.rightLines" :key="ri" class="mh-line" :class="{ 'no-ln': !showLineNums }">
                  <span
                    v-if="showLineNums"
                    class="mh-ln"
                    :class="{ pickable: showAnchorBar }"
                    :title="showAnchorBar ? tr('点击填入右侧锚点行号', 'Click to fill Right anchor line') : undefined"
                    @click="pickLineForAnchor('right', hunk.rightStart + ri)"
                  >{{ hunk.rightStart + ri }}</span>
                  <span v-if="hunk.kind !== 'equal'" class="mh-code">
                    <span
                      v-for="(sp, si) in getHunkInlineSpans(hunk, 'right', ri, line)"
                      :key="si"
                      :class="{ 'mh-hl-r': sp.changed }"
                      v-html="renderMergeCode(sp.text)"
                    />
                  </span>
                  <span v-else class="mh-code" v-html="renderMergeCode(line)" />
                </div>
              </template>
              <div v-else class="mh-line" :class="{ 'no-ln': !showLineNums }">
                <span v-if="showLineNums" class="mh-ln" />
                <span class="mh-code">&nbsp;</span>
              </div>
            </div>
          </div>
        </div>
      </div>

      <!-- Interactive Conflict & Diff Minimap -->
      <div
        class="merge-minimap"
        data-testid="merge-minimap"
        role="navigation"
        :aria-label="t('text.adv.minimap')"
        :title="t('text.adv.minimap')"
        @click="onMinimapClick"
      >
        <div
          class="merge-minimap-thumb"
          :style="{ top: `${topViewportThumb.topPct}%`, height: `${topViewportThumb.heightPct}%` }"
        />
        <button
          v-for="m in minimapMarkers"
          :key="m.id"
          type="button"
          class="merge-minimap-marker"
          :class="[`mm-${m.kind}`, { resolved: m.resolved, active: activeConflictHunkId === m.id }]"
          :data-testid="`merge-minimap-marker-${m.id}`"
          :style="{ top: `${m.topPct}%`, height: `${m.heightPct}%` }"
          :title="`${t('text.adv.minimap')} #${m.id + 1}`"
          :aria-label="`${t('text.adv.minimap')} #${m.id + 1}`"
          @click.stop="jumpToMergeHunk(m.id)"
        />
      </div>
      </div>

      <!-- Bottom Merged Output Pane -->
      <div class="merge-output-pane">
        <div class="mo-header">
          <div class="mo-header-left">
            <span class="side-pill out">{{ t('outputSide') }}</span>
            <input
              v-model="outputPathIn"
              class="input mono"
              style="width: 320px"
              :placeholder="tr('输出保存路径...', 'Output save path...')"
            />
            <select
              v-model="outputEncoding"
              class="select"
              style="width: 96px"
              :title="tr('输出文件编码', 'Output file encoding')"
              :aria-label="tr('输出文件编码', 'Output file encoding')"
            >
              <option v-for="e in ENCODINGS" :key="e" :value="e">{{ e }}</option>
            </select>
            <select
              v-model="outputEol"
              class="select"
              style="width: 66px"
              :title="tr('输出换行符', 'Output line ending')"
              :aria-label="tr('输出换行符', 'Output line ending')"
            >
              <option value="LF">LF</option>
              <option value="CRLF">CRLF</option>
              <option value="CR">CR</option>
            </select>
          </div>
          <span style="color: var(--text-muted); font-size: 11.5px">
            {{ t('msg.tmerge.totalLines', { count: mergedLineCount }) }}
          </span>
        </div>
        <div v-if="customOutputMode" class="mo-editor-wrap">
          <div
            v-if="showLineNums && !localWordWrap"
            ref="customGutterEl"
            class="mo-editor-gutter"
            :style="codePaneStyle"
            aria-hidden="true"
          >
            <div v-if="customGutterWindow.topPad > 0" :style="{ height: `${customGutterWindow.topPad}px` }" />
            <div v-for="ln in customGutterWindow.lines" :key="ln">{{ ln }}</div>
            <div v-if="customGutterWindow.bottomPad > 0" :style="{ height: `${customGutterWindow.bottomPad}px` }" />
          </div>
          <textarea
            ref="customEditorEl"
            :value="customOutputText"
            class="mo-editor"
            :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }"
            :style="codePaneStyle"
            spellcheck="false"
            @beforeinput="onCustomEditorBeforeEdit"
            @input="onCustomEditorInput"
            @blur="onCustomEditorBlur"
            @scroll.passive="onCustomEditorScroll"
          />
        </div>
        <div
          v-else-if="showLineNums"
          ref="previewScrollEl"
          class="mo-preview mo-preview-lines selectable"
          :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }"
          :style="codePaneStyle"
          @scroll.passive="onPreviewScroll"
        >
          <div v-if="previewTopPadPx > 0" :style="{ height: `${previewTopPadPx}px` }" aria-hidden="true" />
          <div
            v-for="row in visiblePreviewLines"
            :key="row.idx"
            class="mo-line"
            :style="usePreviewVirtual ? { height: `${previewLineHeightPx}px` } : undefined"
          >
            <span class="mo-ln">{{ row.idx + 1 }}</span>
            <span class="mo-code" v-html="renderMergeCode(row.text)" />
          </div>
          <div v-if="previewBottomPadPx > 0" :style="{ height: `${previewBottomPadPx}px` }" aria-hidden="true" />
        </div>
        <div
          v-else
          ref="previewScrollEl"
          class="mo-preview mo-preview-lines selectable"
          :class="{ wrap: localWordWrap, 'no-wrap': !localWordWrap }"
          :style="codePaneStyle"
          @scroll.passive="onPreviewScroll"
        >
          <div v-if="previewTopPadPx > 0" :style="{ height: `${previewTopPadPx}px` }" aria-hidden="true" />
          <div
            v-for="row in visiblePreviewLines"
            :key="row.idx"
            class="mo-line mo-line-noln"
            :style="usePreviewVirtual ? { height: `${previewLineHeightPx}px` } : undefined"
          >
            <span class="mo-code" v-html="renderMergeCode(row.text)" />
          </div>
          <div v-if="previewBottomPadPx > 0" :style="{ height: `${previewBottomPadPx}px` }" aria-hidden="true" />
        </div>
      </div>
    </div>

    <div v-else class="empty-state">
      <Icon name="textMerge" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('textMerge') }}</div>
      <div>{{ tr('选择左侧 (Left)、基准 (Base)、右侧 (Right) 三个文件即可启动三路合并', 'Select Left, Base, and Right files to start a 3-way merge') }}</div>
    </div>
    <SessionContextMenu
      :menu="sessionCtxMenu"
      :left-path="leftPathIn"
      :right-path="rightPathIn"
      :base-path="basePathIn"
      :can-swap="true"
      :can-open-text="true"
      @close="sessionCtxMenu = null"
      @swap="swapLeftRight"
      @open-tab="(kind, l, r) => emit('open-tab', kind, l, r)"
      @notify="(m, lv) => emit('notify', m, lv)"
    />
  </div>
</template>

<style scoped>
.tm-rule-check {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 12px;
  color: var(--text-primary);
}
.mh-hl-l {
  background: var(--diff-red-bg);
  border-radius: 2px;
  box-shadow: inset 0 -1px 0 var(--diff-red);
}
.mh-hl-r {
  background: var(--diff-green-bg);
  border-radius: 2px;
  box-shadow: inset 0 -1px 0 var(--diff-green);
}
.merge-layout {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.merge-top-stage {
  flex: 1.25;
  min-height: 160px;
  display: flex;
  overflow: hidden;
  border-bottom: 2px solid var(--border);
}
.merge-top-scroll {
  position: relative;
  flex: 1;
  min-width: 0;
  overflow: auto;
}
.tm-ribbon-sticky {
  position: sticky;
  top: 0;
  left: 0;
  height: 0;
  width: 100%;
  overflow: visible;
  z-index: 3;
  pointer-events: none;
}
.tm-ribbon-svg {
  position: absolute;
  top: 0;
  left: 0;
  display: block;
  overflow: hidden;
  pointer-events: none;
}
.tm-ribbon-fill {
  stroke: none;
  transition: fill-opacity 0.12s ease;
}
.tm-ribbon-edge {
  fill: none;
  stroke-width: 1;
  vector-effect: non-scaling-stroke;
}
.tm-ribbon-group.tmr-conflict .tm-ribbon-fill {
  fill: var(--diff-red);
  fill-opacity: 0.2;
}
.tm-ribbon-group.tmr-conflict .tm-ribbon-edge {
  stroke: var(--diff-red);
  stroke-opacity: 0.6;
}
.tm-ribbon-group.tmr-left .tm-ribbon-fill {
  fill: var(--diff-blue);
  fill-opacity: 0.18;
}
.tm-ribbon-group.tmr-left .tm-ribbon-edge {
  stroke: var(--diff-blue);
  stroke-opacity: 0.56;
}
.tm-ribbon-group.tmr-right .tm-ribbon-fill {
  fill: var(--diff-green);
  fill-opacity: 0.19;
}
.tm-ribbon-group.tmr-right .tm-ribbon-edge {
  stroke: var(--diff-green);
  stroke-opacity: 0.56;
}
.tm-ribbon-group.tmr-wordMerged .tm-ribbon-fill {
  fill: var(--diff-teal, #0d9488);
  fill-opacity: 0.2;
}
.tm-ribbon-group.tmr-wordMerged .tm-ribbon-edge {
  stroke: var(--diff-teal, #0d9488);
  stroke-opacity: 0.62;
}
.tm-ribbon-group.tmr-resolved .tm-ribbon-fill {
  fill: var(--diff-green);
  fill-opacity: 0.14;
}
.tm-ribbon-group.tmr-resolved .tm-ribbon-edge {
  stroke: var(--diff-green);
  stroke-opacity: 0.45;
}
.tm-ribbon-group.hovered .tm-ribbon-fill,
.tm-ribbon-group.active .tm-ribbon-fill {
  fill-opacity: 0.34;
}
.tm-ribbon-group.hovered .tm-ribbon-edge,
.tm-ribbon-group.active .tm-ribbon-edge {
  stroke-opacity: 0.9;
  stroke-width: 1.35;
}
.tm-word-merged-pill {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 1px 7px;
  margin-inline-start: 6px;
  border-radius: 10px;
  background: rgba(13, 148, 136, 0.14);
  border: 1px solid rgba(13, 148, 136, 0.48);
  color: #0f766e;
  font-size: 11px;
  font-weight: 600;
  line-height: 1.4;
}
:global(:root[data-theme='dark']) .tm-word-merged-pill {
  background: rgba(45, 212, 191, 0.16);
  border-color: rgba(45, 212, 191, 0.5);
  color: #5eead4;
}
.merge-hunk-block.is-word-merged .mh-bar {
  background: rgba(13, 148, 136, 0.1);
}
.tm-regex-resolved-pill {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 1px 7px;
  margin-inline-start: 6px;
  border-radius: 10px;
  background: var(--diff-purple-bg);
  border: 1px solid color-mix(in srgb, var(--diff-purple) 50%, transparent);
  color: var(--diff-purple);
  font-size: 11px;
  font-weight: 600;
  line-height: 1.4;
}
.merge-hunk-block.is-regex-resolved .mh-bar {
  background: color-mix(in srgb, var(--diff-purple-bg) 75%, transparent);
}
.tm-only-conflicts-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 40px 16px;
  font-size: 13px;
  color: var(--text-secondary);
}
.tm-regex-popover {
  position: absolute;
  top: calc(100% + 5px);
  inset-inline-start: 0;
  z-index: 82;
  width: min(370px, calc(100vw - 24px));
  background: var(--bg-toolbar);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  box-shadow: var(--shadow-modal);
  padding: 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  color: var(--text-primary);
}
:global(:root[data-theme='dark']) .tm-regex-popover {
  background: var(--bg-elevated);
}
.tm-regex-form {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.tm-regex-form-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.tm-regex-form-row .select {
  flex: 1;
  min-width: 108px;
}
.tm-regex-error {
  font-size: 11.5px;
  color: var(--diff-red);
}
.tm-regex-empty {
  font-size: 11.8px;
  color: var(--text-muted);
  text-align: center;
  padding: 6px 0;
}
.tm-regex-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 180px;
  overflow-y: auto;
}
.tm-regex-item {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 4px 6px;
  border-radius: 5px;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
}
.tm-regex-pat {
  flex: 1;
  min-width: 0;
  font-size: 11.5px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.tm-regex-pat.disabled {
  opacity: 0.5;
  text-decoration: line-through;
}
.tm-regex-ci-tag {
  font-size: 10.5px;
  font-weight: 700;
  padding: 0 4px;
  border-radius: 4px;
  background: var(--bg-surface);
  border: 1px solid var(--border);
  color: var(--text-secondary);
}
.tm-regex-foot {
  display: flex;
  justify-content: flex-end;
  padding-top: 4px;
  border-top: 1px solid var(--border-subtle);
}
.tm-large-window-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 5px 12px;
  background: var(--diff-amber-bg);
  border-bottom: 1px solid var(--border);
  font-size: 11.8px;
  color: var(--text-primary);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.tm-large-window-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.merge-minimap {
  position: relative;
  width: 18px;
  flex-shrink: 0;
  background: var(--bg-surface);
  border-inline-start: 1px solid var(--border);
  cursor: pointer;
  user-select: none;
}
.merge-minimap-thumb {
  position: absolute;
  left: 0;
  right: 0;
  background: var(--accent-soft);
  border-top: 1px solid var(--accent);
  border-bottom: 1px solid var(--accent);
  pointer-events: none;
  opacity: 0.6;
}
.merge-minimap-marker {
  position: absolute;
  left: 2px;
  right: 2px;
  min-height: 4px;
  padding: 0;
  border: none;
  border-radius: 2px;
  cursor: pointer;
  background: var(--diff-amber);
}
.merge-minimap-marker.mm-conflict {
  background: var(--diff-red);
}
.merge-minimap-marker.mm-conflict.resolved {
  background: var(--diff-green);
}
.merge-minimap-marker.mm-leftChanged {
  background: var(--diff-purple);
}
.merge-minimap-marker.mm-rightChanged {
  background: var(--diff-blue);
}
.merge-minimap-marker.active {
  outline: 1.5px solid var(--text-primary);
  z-index: 2;
}
.merge-fold-bar {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 100%;
  height: 24px;
  border: none;
  border-top: 1px dashed var(--border);
  border-bottom: 1px dashed var(--border);
  background: var(--bg-surface);
  color: var(--accent-text);
  font-size: 11.5px;
  font-weight: 600;
  cursor: pointer;
}
.merge-fold-bar:hover {
  background: var(--accent-soft);
}
.mo-line-noln {
  grid-template-columns: 1fr;
}
.merge-hunk-block {
  border-bottom: 1px solid var(--border-subtle);
  content-visibility: auto;
  contain-intrinsic-size: auto 120px;
}
.mh-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 4px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  gap: 8px;
  flex-wrap: wrap;
}
.merge-hunk-block.mk-conflict .mh-bar {
  background: var(--diff-red-bg);
}
.merge-hunk-block.mk-conflict.resolved .mh-bar {
  background: var(--diff-green-bg);
}
.mh-title {
  font-weight: 600;
  font-size: 11.5px;
}
.mh-actions {
  display: flex;
  gap: 4px;
  flex-wrap: wrap;
}
.mh-cols {
  display: grid;
  grid-template-columns: 1fr 1fr 1fr;
  gap: 1px;
  background: var(--border);
}
.mh-cols.with-ribbons {
  grid-template-columns: minmax(0, 1fr) 26px minmax(0, 1fr) 26px minmax(0, 1fr);
}
.mh-bridge {
  background: var(--bg-surface);
  pointer-events: none;
  min-height: 100%;
}
.mh-pane {
  margin: 0;
  padding: 4px 0;
  min-width: 0;
  background: var(--bg-panel);
  font-family: var(--font-mono);
  font-size: 12.2px;
  line-height: 1.5;
}
.mh-pane.no-wrap {
  overflow-x: auto;
}
.mh-line {
  display: grid;
  grid-template-columns: 38px 1fr;
  min-height: 1.5em;
}
.mh-line.no-ln {
  grid-template-columns: 1fr;
}
.mh-ln {
  padding: 0 6px 0 4px;
  text-align: right;
  color: var(--text-muted);
  user-select: none;
  border-right: 1px solid var(--border-subtle);
  flex-shrink: 0;
  font-size: 0.9em;
}
.mh-code {
  padding: 0 10px;
  min-width: 0;
}
.mh-pane.wrap .mh-code {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  word-break: break-word;
}
.mh-pane.no-wrap .mh-code {
  white-space: pre;
}
.merge-hunk-active {
  box-shadow: inset 3px 0 0 var(--accent);
}
.doc-extract-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 12px;
  background: var(--diff-blue-bg);
  border-bottom: 1px solid var(--border);
  color: var(--text-primary);
  font-size: 12px;
  line-height: 1.45;
  flex-shrink: 0;
}
.mk-leftChanged .mh-pane.left {
  background: var(--diff-purple-bg);
}
.mk-rightChanged .mh-pane.right {
  background: var(--diff-blue-bg);
}
.mk-conflict .mh-pane.left,
.mk-conflict .mh-pane.right {
  background: var(--diff-red-bg);
}
.mk-conflict.resolved .mh-pane.left,
.mk-conflict.resolved .mh-pane.right {
  background: var(--diff-green-bg);
}

.merge-output-pane {
  flex: 1;
  min-height: 140px;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
}
.mo-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 5px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.mo-header-left {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.mo-editor-wrap {
  flex: 1;
  min-height: 0;
  display: flex;
  overflow: hidden;
  background: var(--bg-panel);
}
.mo-editor-gutter {
  width: 44px;
  padding: 8px 6px 8px 4px;
  text-align: right;
  color: var(--text-muted);
  background: var(--bg-gutter);
  border-right: 1px solid var(--border-subtle);
  font-family: var(--font-mono);
  font-size: 12.5px;
  line-height: 1.55;
  overflow: hidden;
  user-select: none;
  flex-shrink: 0;
}
.mo-editor,
.mo-preview {
  flex: 1;
  min-width: 0;
  margin: 0;
  padding: 8px 12px;
  overflow: auto;
  background: var(--bg-panel);
  color: var(--text-primary);
  border: none;
  outline: none;
  resize: none;
  font-family: var(--font-mono);
  font-size: 12.5px;
  line-height: 1.55;
}
.mo-editor.wrap,
.mo-preview.wrap {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.mo-editor.no-wrap,
.mo-preview.no-wrap {
  white-space: pre;
  overflow-x: auto;
}
.mo-preview-lines {
  padding: 6px 0;
}
.mo-line {
  display: grid;
  grid-template-columns: 44px 1fr;
  min-height: 1.55em;
}
.mo-ln {
  padding: 0 8px 0 4px;
  text-align: right;
  color: var(--text-muted);
  background: var(--bg-gutter);
  border-right: 1px solid var(--border-subtle);
  user-select: none;
  font-size: 0.9em;
}
.mo-code {
  padding: 0 12px;
  min-width: 0;
}
.mo-preview.wrap .mo-code {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.mo-preview.no-wrap .mo-code {
  white-space: pre;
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
.merge-search-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
}
.merge-search-input {
  width: 300px;
  max-width: 55vw;
  height: 24px;
  font-size: 12px;
}
.merge-search-count {
  min-width: 38px;
  text-align: center;
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--text-secondary);
}
.merge-hunk-match {
  box-shadow: inset 0 0 0 1px var(--find-active-border);
  background: var(--find-hit-bg);
}
.merge-hunk-match-active {
  box-shadow: inset 0 0 0 2px var(--find-active-border);
  background: var(--find-active-bg);
}
.anchor-count-pill {
  display: inline-flex;
  align-items: center;
  padding: 0 5px;
  border-radius: 8px;
  background: var(--accent-soft);
  color: var(--accent);
  font-size: 11px;
  font-family: var(--font-mono);
}
.merge-anchor-bar {
  display: flex;
  flex-direction: column;
  gap: 5px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  flex-shrink: 0;
}
.merge-anchor-form {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.anchor-bar-lbl {
  font-weight: 600;
  color: var(--text-primary);
}
.anchor-field {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-weight: 600;
  color: var(--text-secondary);
}
.anchor-num-in {
  width: 74px;
  height: 24px;
  font-size: 11.5px;
}
.anchor-hint {
  font-size: 11px;
  color: var(--text-muted);
}
.merge-anchor-badges {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.anchor-badge {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 7px;
  border-radius: 10px;
  background: var(--accent-soft);
  border: 1px solid var(--accent);
  color: var(--accent);
  font-size: 11px;
  font-weight: 600;
}
.anchor-badge-rm {
  border: none;
  background: transparent;
  color: inherit;
  cursor: pointer;
  padding: 0 2px;
  font-size: 13px;
  line-height: 1;
}
.anchor-badge-rm:hover {
  color: var(--diff-red);
}
.mh-ln.pickable {
  cursor: pointer;
}
.mh-ln.pickable:hover {
  background: var(--accent-soft);
  color: var(--accent);
}

/* Tree-Aware Structured 3-Way Semantic Merge */
.tm-struct-dropdown {
  position: relative;
  display: inline-flex;
  align-items: center;
}
.tm-struct-popover {
  position: absolute;
  top: calc(100% + 5px);
  inset-inline-start: 0;
  z-index: 80;
  width: min(260px, calc(100vw - 24px));
  background: var(--bg-toolbar);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  box-shadow: var(--shadow-modal);
  padding: 9px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  color: var(--text-primary);
}
:global(:root[data-theme='dark']) .tm-struct-popover {
  background: var(--bg-elevated);
}
.tm-struct-pop-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.tm-struct-pop-title {
  font-size: 12px;
  font-weight: 700;
  color: var(--text-primary);
}
.tm-struct-field {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 11.8px;
  color: var(--text-secondary);
}
.tm-struct-field .select {
  min-width: 136px;
}
.tm-struct-hint {
  font-size: 11px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.tm-struct-run-btn {
  width: 100%;
  justify-content: center;
}
.tm-struct-banner {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 7px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  flex-shrink: 0;
}
.tm-struct-banner-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.tm-struct-banner-stats,
.tm-struct-banner-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.tm-struct-banner-title {
  font-weight: 700;
  color: var(--text-primary);
}
.tm-struct-conflicts {
  display: flex;
  flex-direction: column;
  gap: 6px;
  max-height: 190px;
  overflow-y: auto;
  padding-top: 4px;
  border-top: 1px dashed var(--border-subtle);
}
.tm-struct-conflict-item {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 6px 8px;
  border-radius: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--border);
}
.tm-sc-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.tm-sc-path {
  font-size: 11.8px;
  font-weight: 700;
  color: var(--text-primary);
}
.tm-sc-reason {
  font-size: 11px;
  color: var(--diff-red);
  background: var(--diff-red-bg);
  padding: 1px 6px;
  border-radius: 8px;
}
.tm-sc-vals {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 6px;
}
@media (max-width: 780px) {
  .tm-sc-vals {
    grid-template-columns: 1fr;
  }
}
.tm-sc-val {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 4px 6px;
  border-radius: 4px;
  border: 1px solid var(--border-subtle);
  min-width: 0;
}
.tm-sc-val.base {
  background: var(--bg-surface);
}
.tm-sc-val.left {
  background: var(--diff-purple-bg);
}
.tm-sc-val.right {
  background: var(--diff-blue-bg);
}
.tm-sc-lbl {
  font-size: 10px;
  font-weight: 700;
  color: var(--text-muted);
}
.tm-sc-val code {
  font-size: 11.2px;
  color: var(--text-primary);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  max-height: 54px;
  overflow-y: auto;
}
</style>
