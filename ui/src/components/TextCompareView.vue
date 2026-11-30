<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { t } from '../i18n';
import {
  diffTexts,
  exportTextDiffHtml,
  exportUnifiedPatch,
  pickFile,
  readTextFile,
  saveExportReport,
  saveTextFile,
} from '../api/ipc';
import type {
  AlignedDiffRow,
  DiffHunkSummary,
  TextDiffOptions,
  TextDiffResult,
} from '../api/types';
import { basename, detectLanguage, highlightCodeLine } from '../utils/format';

const props = defineProps<{
  leftPath: string;
  rightPath: string;
  fontSize?: number;
  showWhitespace?: boolean;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
}>();

const leftPathInput = ref(props.leftPath);
const rightPathInput = ref(props.rightPath);
const leftText = ref('');
const rightText = ref('');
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
const editRawMode = ref(false);
const showRules = ref(false);
const showFind = ref(false);
const findQuery = ref('');
const replaceQuery = ref('');
const showWhitespaceLocal = ref(Boolean(props.showWhitespace));
const unimportantRegexInput = ref('');

const diffOptions = ref<TextDiffOptions>({
  ignoreCase: false,
  whitespace: 'exact',
  ignoreBlankLines: false,
  ignoreLineEndings: true,
  ignoreComments: false,
  unimportantRegexes: [],
  algorithm: 'myers',
  computeInline: true,
});

const diffResult = ref<TextDiffResult | null>(null);
const activeRowIndex = ref<number>(0);
const activeHunkIdx = ref<number>(-1);
const scrollContainer = ref<HTMLElement | null>(null);
const undoStack = ref<Array<{ left: string; right: string }>>([]);
const redoStack = ref<Array<{ left: string; right: string }>>([]);

const ENCODINGS = ['UTF-8', 'UTF-8 BOM', 'GB18030', 'UTF-16 LE', 'UTF-16 BE', 'Windows-1252'];

watch(
  () => props.showWhitespace,
  (v) => {
    if (v != null) showWhitespaceLocal.value = v;
  },
);

let recomputeTimer: number | null = null;
function scheduleRecompute() {
  if (recomputeTimer != null) window.clearTimeout(recomputeTimer);
  recomputeTimer = window.setTimeout(() => {
    void computeDiff();
  }, 120);
}

async function computeDiff() {
  const opts: TextDiffOptions = {
    ...diffOptions.value,
    unimportantRegexes: unimportantRegexInput.value
      .split('\n')
      .map((s) => s.trim())
      .filter(Boolean),
  };
  try {
    const res = await diffTexts(leftText.value, rightText.value, opts);
    diffResult.value = res;
    const s = res.stats;
    emit(
      'status',
      `文本对比 · ${s.totalHunks} 处差异块 · 修改 ${s.changedLines} 行 · 仅左 ${s.leftOnlyLines} · 仅右 ${s.rightOnlyLines} · 相同 ${s.sameLines}`,
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function loadSide(side: 'left' | 'right', encodingOverride?: string | null) {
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
      leftDirty.value = false;
    } else {
      rightText.value = doc.content;
      rightEncoding.value = doc.hasBom && doc.encoding === 'UTF-8' ? 'UTF-8 BOM' : doc.encoding;
      rightEol.value = doc.lineEnding === 'MIXED' ? 'LF' : doc.lineEnding;
      rightBom.value = doc.hasBom;
      rightLang.value = doc.language;
      rightDirty.value = false;
    }
    emit('update-paths', leftPathInput.value, rightPathInput.value);
    await computeDiff();
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function loadBoth() {
  if (leftPathInput.value.trim()) await loadSide('left');
  if (rightPathInput.value.trim()) await loadSide('right');
  if (!leftPathInput.value.trim() && !rightPathInput.value.trim()) {
    await computeDiff();
  }
}

async function browseSide(side: 'left' | 'right') {
  const picked = await pickFile(side === 'left' ? '选择左侧文件' : '选择右侧文件');
  if (!picked) return;
  if (side === 'left') {
    leftPathInput.value = picked;
    leftLang.value = detectLanguage(picked);
    await loadSide('left');
  } else {
    rightPathInput.value = picked;
    rightLang.value = detectLanguage(picked);
    await loadSide('right');
  }
}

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
  [leftPathInput.value, rightPathInput.value] = [rightPathInput.value, leftPathInput.value];
  [leftText.value, rightText.value] = [rightText.value, leftText.value];
  [leftEncoding.value, rightEncoding.value] = [rightEncoding.value, leftEncoding.value];
  [leftEol.value, rightEol.value] = [rightEol.value, leftEol.value];
  [leftLang.value, rightLang.value] = [rightLang.value, leftLang.value];
  emit('update-paths', leftPathInput.value, rightPathInput.value);
  void computeDiff();
}

function copyHunk(hunk: DiffHunkSummary, direction: 'lr' | 'rl') {
  pushUndo();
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

function copyAll(direction: 'lr' | 'rl') {
  pushUndo();
  if (direction === 'lr') {
    rightText.value = leftText.value;
    rightDirty.value = true;
  } else {
    leftText.value = rightText.value;
    leftDirty.value = true;
  }
  void computeDiff();
}

async function saveSide(side: 'left' | 'right') {
  const path = (side === 'left' ? leftPathInput.value : rightPathInput.value).trim();
  if (!path) {
    emit('notify', '请先指定保存文件路径', 'error');
    return;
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

const hunkStartRowMap = computed<Map<number, DiffHunkSummary>>(() => {
  const map = new Map<number, DiffHunkSummary>();
  if (!diffResult.value) return map;
  for (const h of diffResult.value.hunks) {
    map.set(h.startRow, h);
  }
  return map;
});

const activeRow = computed<AlignedDiffRow | null>(() => {
  if (!diffResult.value) return null;
  return diffResult.value.rows[activeRowIndex.value] ?? null;
});

function jumpToRow(rowIndex: number) {
  activeRowIndex.value = rowIndex;
  const el = scrollContainer.value?.querySelector(`[data-row="${rowIndex}"]`) as HTMLElement | null;
  if (el) el.scrollIntoView({ block: 'center', behavior: 'smooth' });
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

function onMinimapClick(ev: MouseEvent) {
  if (!diffResult.value || diffResult.value.rows.length === 0) return;
  const rect = (ev.currentTarget as HTMLElement).getBoundingClientRect();
  const ratio = Math.max(0, Math.min(1, (ev.clientY - rect.top) / rect.height));
  const idx = Math.floor(ratio * (diffResult.value.rows.length - 1));
  jumpToRow(idx);
}

function findNext() {
  const q = findQuery.value.trim().toLowerCase();
  if (!q || !diffResult.value) return;
  const rows = diffResult.value.rows;
  for (let offset = 1; offset <= rows.length; offset++) {
    const idx = (activeRowIndex.value + offset) % rows.length;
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

async function doExportPatch() {
  try {
    const patch = await exportUnifiedPatch(
      leftPathInput.value || 'left.txt',
      rightPathInput.value || 'right.txt',
      leftText.value,
      rightText.value,
      3,
    );
    const saved = await saveExportReport(`diff-${Date.now()}.patch`, patch, 'Unified Patch', ['patch', 'diff']);
    if (saved) emit('notify', `补丁文件已导出: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function doExportHtml() {
  try {
    const title = `${basename(leftPathInput.value) || 'Left'} vs ${basename(rightPathInput.value) || 'Right'}`;
    const html = await exportTextDiffHtml(
      title,
      leftPathInput.value || 'Left',
      rightPathInput.value || 'Right',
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

function formatDisplayText(s: string): string {
  if (!showWhitespaceLocal.value) return s;
  return s.replace(/ /g, '·').replace(/\t/g, '→   ');
}

function handleKeydown(ev: KeyboardEvent) {
  if (ev.key === 'F7') {
    ev.preventDefault();
    jumpHunk(ev.shiftKey ? -1 : 1);
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'f') {
    ev.preventDefault();
    showFind.value = !showFind.value;
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 's') {
    ev.preventDefault();
    if (leftDirty.value) void saveSide('left');
    if (rightDirty.value) void saveSide('right');
  }
}

function handleDrop(side: 'left' | 'right', ev: DragEvent) {
  ev.preventDefault();
  const file = ev.dataTransfer?.files?.[0];
  if (!file) return;
  const reader = new FileReader();
  reader.onload = () => {
    const text = typeof reader.result === 'string' ? reader.result : '';
    if (side === 'left') {
      leftPathInput.value = file.name;
      leftText.value = text;
      leftLang.value = detectLanguage(file.name);
      leftDirty.value = true;
    } else {
      rightPathInput.value = file.name;
      rightText.value = text;
      rightLang.value = detectLanguage(file.name);
      rightDirty.value = true;
    }
    void computeDiff();
  };
  reader.readAsText(file);
}

onMounted(() => {
  window.addEventListener('keydown', handleKeydown);
  void loadBoth();
});

onBeforeUnmount(() => {
  window.removeEventListener('keydown', handleKeydown);
});
</script>

<template>
  <div class="session-view">
    <!-- Main Text Diff Toolbar -->
    <div class="session-toolbar">
      <button class="btn sm" @click="jumpHunk(-1)" :title="`${t('prevDiff')} (Shift+F7)`">
        <Icon name="arrowUp" :size="13" /> {{ t('prevDiff') }}
      </button>
      <button class="btn sm" @click="jumpHunk(1)" :title="`${t('nextDiff')} (F7)`">
        <Icon name="arrowDown" :size="13" /> {{ t('nextDiff') }}
      </button>
      <div class="toolbar-sep" />

      <button class="btn sm" :class="{ active: filterMode === 'all' }" @click="filterMode = 'all'">{{ t('filterAll') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'diffs' }" @click="filterMode = 'diffs'">{{ t('filterDiffs') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'context' }" @click="filterMode = 'context'">{{ t('filterContext') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'same' }" @click="filterMode = 'same'">{{ t('filterSame') }}</button>

      <div class="toolbar-sep" />

      <button class="btn sm" :class="{ active: editRawMode }" @click="editRawMode = !editRawMode">
        <Icon name="edit" :size="13" /> {{ editRawMode ? '退出双栏源码编辑' : '直接编辑文本' }}
      </button>
      <button class="btn sm" :disabled="undoStack.length === 0" @click="undo" title="撤销">↶</button>
      <button class="btn sm" :disabled="redoStack.length === 0" @click="redo" title="重做">↷</button>
      <button class="btn sm" @click="copyAll('lr')" title="全量覆盖右侧">全部 →</button>
      <button class="btn sm" @click="copyAll('rl')" title="全量覆盖左侧">← 全部</button>

      <div class="toolbar-sep" />

      <button class="btn sm" :class="{ active: showRules }" @click="showRules = !showRules">
        <Icon name="sliders" :size="13" /> {{ t('rules') }}
      </button>
      <button class="btn sm" :class="{ active: showFind }" @click="showFind = !showFind">
        <Icon name="search" :size="13" /> {{ t('find') }}
      </button>
      <button class="btn sm" :class="{ active: showWhitespaceLocal }" @click="showWhitespaceLocal = !showWhitespaceLocal" title="显示空格/制表符">
        ¶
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
      <input v-model="findQuery" class="input" style="width: 210px" placeholder="查找文本..." @keydown.enter="findNext" />
      <button class="btn sm" @click="findNext">查找下一个</button>
      <input v-model="replaceQuery" class="input" style="width: 190px" placeholder="替换为..." />
      <button class="btn sm" @click="replaceAll('left')">全部替换(左)</button>
      <button class="btn sm" @click="replaceAll('right')">全部替换(右)</button>
      <button class="btn ghost sm" style="margin-left: auto" @click="showFind = false">
        <Icon name="close" :size="13" />
      </button>
    </div>

    <!-- Dual Path & Encoding Bar -->
    <div class="path-bar-grid">
      <div class="path-box" @dragover.prevent @drop="handleDrop('left', $event)">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input v-model="leftPathInput" class="input mono" placeholder="左侧文件路径 (支持拖拽)..." @keydown.enter="loadSide('left')" />
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
        <select v-model="leftEncoding" class="select" style="width: 96px" @change="loadSide('left', leftEncoding)">
          <option v-for="e in ENCODINGS" :key="e" :value="e">{{ e }}</option>
        </select>
        <select v-model="leftEol" class="select" style="width: 68px">
          <option value="LF">LF</option>
          <option value="CRLF">CRLF</option>
          <option value="CR">CR</option>
        </select>
      </div>
      <button class="btn ghost sm" @click="swapSides" :title="t('swap')">
        <Icon name="swap" :size="14" />
      </button>
      <div class="path-box" @dragover.prevent @drop="handleDrop('right', $event)">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input v-model="rightPathInput" class="input mono" placeholder="右侧文件路径 (支持拖拽)..." @keydown.enter="loadSide('right')" />
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
        <select v-model="rightEncoding" class="select" style="width: 96px" @change="loadSide('right', rightEncoding)">
          <option v-for="e in ENCODINGS" :key="e" :value="e">{{ e }}</option>
        </select>
        <select v-model="rightEol" class="select" style="width: 68px">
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
        spellcheck="false"
        placeholder="在此直接编辑或粘贴左侧文本..."
        @input="leftDirty = true; scheduleRecompute()"
      />
      <textarea
        v-model="rightText"
        class="raw-textarea"
        spellcheck="false"
        placeholder="在此直接编辑或粘贴右侧文本..."
        @input="rightDirty = true; scheduleRecompute()"
      />
    </div>

    <!-- Synchronized Beyond Compare Diff Workspace -->
    <div v-else class="td-workspace">
      <!-- Vertical Diff Overview Minimap -->
      <div class="td-minimap" title="点击快速定位差异位置" @click="onMinimapClick">
        <template v-if="diffResult && diffResult.rows.length > 0">
          <div
            v-for="h in diffResult.hunks"
            :key="h.id"
            class="td-mini-block"
            :class="`k-${h.kind}`"
            :style="{
              top: `${(h.startRow / diffResult.rows.length) * 100}%`,
              height: `${Math.max(1.2, ((h.endRow - h.startRow + 1) / diffResult.rows.length) * 100)}%`,
            }"
          />
        </template>
      </div>

      <!-- Synchronized Side-by-Side Diff Table -->
      <div
        ref="scrollContainer"
        class="td-scroll"
        :style="{ fontSize: `${fontSize || 13}px` }"
        @dragover.prevent
      >
        <div
          v-for="row in visibleRows"
          :key="row.rowIndex"
          :data-row="row.rowIndex"
          class="td-row"
          :class="[`k-${row.kind}`, { active: activeRowIndex === row.rowIndex }]"
          @click="activeRowIndex = row.rowIndex"
        >
          <!-- Left Gutter + Code -->
          <div class="td-ln">{{ row.leftLineNo ?? '' }}</div>
          <div class="td-code left" :class="{ empty: row.leftText == null }">
            <template v-if="row.leftSpans">
              <span
                v-for="(sp, si) in row.leftSpans"
                :key="si"
                :class="{ 'inline-chg-l': sp.changed }"
              >{{ formatDisplayText(sp.text) }}</span>
            </template>
            <span
              v-else-if="row.leftText != null"
              v-html="highlightCodeLine(formatDisplayText(row.leftText), leftLang)"
            />
          </div>

          <!-- Center Hunk Merge Gutter (Iconic BC Arrows) -->
          <div class="td-mid">
            <template v-if="hunkStartRowMap.has(row.rowIndex)">
              <button
                class="hunk-btn lr"
                title="将此差异块从左复制到右"
                @click.stop="copyHunk(hunkStartRowMap.get(row.rowIndex)!, 'lr')"
              >→</button>
              <button
                class="hunk-btn rl"
                title="将此差异块从右复制到左"
                @click.stop="copyHunk(hunkStartRowMap.get(row.rowIndex)!, 'rl')"
              >←</button>
            </template>
          </div>

          <!-- Right Gutter + Code -->
          <div class="td-ln">{{ row.rightLineNo ?? '' }}</div>
          <div class="td-code right" :class="{ empty: row.rightText == null }">
            <template v-if="row.rightSpans">
              <span
                v-for="(sp, si) in row.rightSpans"
                :key="si"
                :class="{ 'inline-chg-r': sp.changed }"
              >{{ formatDisplayText(sp.text) }}</span>
            </template>
            <span
              v-else-if="row.rightText != null"
              v-html="highlightCodeLine(formatDisplayText(row.rightText), rightLang)"
            />
          </div>
        </div>

        <div v-if="visibleRows.length === 0" class="empty-state">
          <Icon name="check" :size="36" style="color: var(--diff-green)" />
          <div>{{ t('noDiffs') }}</div>
        </div>
      </div>
    </div>

    <!-- Iconic Beyond Compare Bottom Line-by-Line Detail Inspector -->
    <div v-if="activeRow" class="line-detail-panel">
      <div class="ld-header">
        <span>{{ t('lineDetail') }}</span>
        <span style="color: var(--text-muted)">
          左行 {{ activeRow.leftLineNo ?? '-' }} · 右行 {{ activeRow.rightLineNo ?? '-' }}
        </span>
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
}
.td-mini-block {
  position: absolute;
  left: 2px;
  right: 2px;
  border-radius: 1px;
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

.td-scroll {
  flex: 1;
  overflow: auto;
  font-family: var(--font-mono);
  line-height: 1.52;
  background: var(--bg-panel);
}
.td-row {
  display: grid;
  grid-template-columns: 50px minmax(0, 1fr) 46px 50px minmax(0, 1fr);
  border-bottom: 1px solid transparent;
  min-height: 21px;
}
.td-row.active {
  outline: 1px solid var(--accent);
  outline-offset: -1px;
}
.td-ln {
  padding: 0 8px 0 4px;
  text-align: right;
  color: var(--text-muted);
  background: var(--bg-gutter);
  border-right: 1px solid var(--border-subtle);
  font-size: 11.2px;
  user-select: none;
}
.td-code {
  padding: 0 8px;
  white-space: pre;
  overflow-x: hidden;
  text-overflow: clip;
  user-select: text;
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
  justify-content: space-between;
  padding: 3px 10px;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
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
