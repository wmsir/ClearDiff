<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { t } from '../i18n';
import { mergeThreeWay, pickFile, readTextFile, saveFileDialog, saveTextFile } from '../api/ipc';
import type { MergeHunk, MergeResolution, ThreeWayMergeResult } from '../api/types';
import { basename } from '../utils/format';

const props = defineProps<{
  leftPath: string;
  basePath: string;
  rightPath: string;
  outputPath?: string;
  initialLeftText?: string;
  initialBaseText?: string;
  initialRightText?: string;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string, base?: string, output?: string): void;
  (e: 'save-session', left: string, right: string, base?: string, output?: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
}>();

const leftPathIn = ref(props.leftPath);
const basePathIn = ref(props.basePath);
const rightPathIn = ref(props.rightPath);
const outputPathIn = ref(props.outputPath || '');

const leftText = ref('');
const baseText = ref('');
const rightText = ref('');
const result = ref<ThreeWayMergeResult | null>(null);
const customOutputMode = ref(false);
const customOutputText = ref('');
const activeConflictIdx = ref(-1);

watch(
  () => [props.leftPath, props.basePath, props.rightPath, props.outputPath],
  ([l, b, r, o]) => {
    let changed = false;
    const nextL = (l ?? '').trim();
    const nextB = (b ?? '').trim();
    const nextR = (r ?? '').trim();
    const nextO = (o ?? '').trim();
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
      void loadAllAndMerge();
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

async function loadAllAndMerge() {
  try {
    const hasPaths = Boolean(
      leftPathIn.value.trim() || basePathIn.value.trim() || rightPathIn.value.trim(),
    );
    if (leftPathIn.value.trim()) leftText.value = (await readTextFile(leftPathIn.value.trim())).content;
    if (basePathIn.value.trim()) baseText.value = (await readTextFile(basePathIn.value.trim())).content;
    if (rightPathIn.value.trim()) rightText.value = (await readTextFile(rightPathIn.value.trim())).content;
    if (hasPaths) {
      emit('update-paths', leftPathIn.value, rightPathIn.value, basePathIn.value, outputPathIn.value);
    }
    await recomputeMerge();
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function recomputeMerge() {
  try {
    result.value = await mergeThreeWay(leftText.value, baseText.value, rightText.value);
    customOutputText.value = result.value.mergedText;
    updateStatus();
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function updateStatus() {
  if (!result.value) return;
  const unresolved = unresolvedConflicts.value.length;
  emit(
    'status',
    `三路合并 · 自动合并 ${result.value.autoMergedCount} 块 · 未解决冲突 ${unresolved} 处`,
  );
}

const unresolvedConflicts = computed(() =>
  (result.value?.hunks ?? []).filter((h) => h.kind === 'conflict' && h.resolution === 'unresolved'),
);

const allConflictHunks = computed(() =>
  (result.value?.hunks ?? []).filter((h) => h.kind === 'conflict'),
);

function rebuildMergedText(): string {
  if (!result.value) return '';
  return result.value.hunks.flatMap((h) => h.mergedLines).join('\n');
}

function resolveHunk(hunk: MergeHunk, choice: MergeResolution) {
  hunk.resolution = choice;
  if (choice === 'takeLeft') hunk.mergedLines = [...hunk.leftLines];
  else if (choice === 'takeRight') hunk.mergedLines = [...hunk.rightLines];
  else if (choice === 'takeBase') hunk.mergedLines = [...hunk.baseLines];
  else if (choice === 'takeLeftRight') hunk.mergedLines = [...hunk.leftLines, ...hunk.rightLines];
  else if (choice === 'takeRightLeft') hunk.mergedLines = [...hunk.rightLines, ...hunk.leftLines];
  if (result.value) {
    result.value.mergedText = rebuildMergedText();
    customOutputText.value = result.value.mergedText;
  }
  updateStatus();
}

function resolveAllConflicts(choice: 'takeLeft' | 'takeRight' | 'takeBase') {
  for (const h of allConflictHunks.value) {
    resolveHunk(h, choice);
  }
  emit('notify', `已将全部冲突设为「${choice === 'takeLeft' ? '采用左侧' : choice === 'takeRight' ? '采用右侧' : '保留基准'}」`, 'success');
}

function jumpConflict(step: 1 | -1) {
  const list = allConflictHunks.value;
  if (list.length === 0) return;
  let next = activeConflictIdx.value + step;
  if (next >= list.length) next = 0;
  if (next < 0) next = list.length - 1;
  activeConflictIdx.value = next;
  const el = document.querySelector(`[data-merge-hunk="${list[next].id}"]`) as HTMLElement | null;
  if (el) el.scrollIntoView({ block: 'center', behavior: 'smooth' });
}

async function browse(which: 'left' | 'base' | 'right') {
  const picked = await pickFile(`选择${which === 'left' ? '左侧' : which === 'base' ? '基准' : '右侧'}文件`);
  if (!picked) return;
  if (which === 'left') leftPathIn.value = picked;
  else if (which === 'base') basePathIn.value = picked;
  else rightPathIn.value = picked;
  await loadAllAndMerge();
}

async function saveMergedOutput() {
  if (unresolvedConflicts.value.length > 0) {
    const ok = window.confirm(`当前仍有 ${unresolvedConflicts.value.length} 处未解决冲突（含冲突标记），确定仍要保存吗？`);
    if (!ok) return;
  }
  let target = outputPathIn.value.trim();
  if (!target) {
    const picked = await saveFileDialog('保存三路合并结果', 'merged.txt');
    if (!picked) return;
    target = picked;
    outputPathIn.value = target;
  }
  const finalContent = customOutputMode.value ? customOutputText.value : rebuildMergedText();
  try {
    await saveTextFile(target, finalContent, 'UTF-8', 'LF', false);
    emit('notify', `合并结果已保存至 ${basename(target)}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

onMounted(() => {
  if (leftPathIn.value || basePathIn.value || rightPathIn.value) {
    void loadAllAndMerge();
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
</script>

<template>
  <div class="session-view">
    <div class="session-toolbar">
      <button class="btn primary sm" @click="loadAllAndMerge">
        <Icon name="refresh" :size="13" /> 重新合并
      </button>
      <div class="toolbar-sep" />
      <button class="btn sm" :disabled="allConflictHunks.length === 0" @click="jumpConflict(-1)">
        <Icon name="arrowUp" :size="13" /> {{ t('prevConflict') }}
      </button>
      <button class="btn sm" :disabled="allConflictHunks.length === 0" @click="jumpConflict(1)">
        <Icon name="arrowDown" :size="13" /> {{ t('nextConflict') }}
      </button>

      <span class="stat-pill" :class="unresolvedConflicts.length > 0 ? 'red' : 'green'">
        {{ unresolvedConflicts.length > 0 ? `${unresolvedConflicts.length} 处未解决冲突` : '✓ 无未解决冲突' }}
      </span>

      <div class="toolbar-sep" />
      <button class="btn sm" :disabled="allConflictHunks.length === 0" @click="resolveAllConflicts('takeLeft')">全部采用左侧</button>
      <button class="btn sm" :disabled="allConflictHunks.length === 0" @click="resolveAllConflicts('takeRight')">全部采用右侧</button>
      <button class="btn sm" :class="{ active: customOutputMode }" @click="customOutputMode = !customOutputMode">
        <Icon name="edit" :size="13" /> {{ customOutputMode ? '返回块视图' : '自由编辑输出' }}
      </button>

      <div style="flex: 1" />
      <button class="btn primary sm" @click="saveMergedOutput">
        <Icon name="save" :size="13" /> 保存合并输出
      </button>
    </div>

    <!-- Three-Way File Path Bar -->
    <div class="path-bar-grid three-col">
      <div class="path-box">
        <span class="side-pill left">LEFT</span>
        <input
          v-model="leftPathIn"
          class="input mono"
          :placeholder="props.initialLeftText !== undefined ? 'Git Ours (:2:) 已载入内存...' : '左侧文件 (Ours)...'"
          @keydown.enter="loadAllAndMerge"
        />
        <button class="btn sm" @click="browse('left')">...</button>
      </div>
      <div class="path-box">
        <span class="side-pill base">BASE</span>
        <input
          v-model="basePathIn"
          class="input mono"
          :placeholder="props.initialBaseText !== undefined ? 'Git Base (:1:) 已载入内存...' : '基准文件 (Ancestor)...'"
          @keydown.enter="loadAllAndMerge"
        />
        <button class="btn sm" @click="browse('base')">...</button>
      </div>
      <div class="path-box">
        <span class="side-pill right">RIGHT</span>
        <input
          v-model="rightPathIn"
          class="input mono"
          :placeholder="props.initialRightText !== undefined ? 'Git Theirs (:3:) 已载入内存...' : '右侧文件 (Theirs)...'"
          @keydown.enter="loadAllAndMerge"
        />
        <button class="btn sm" @click="browse('right')">...</button>
      </div>
    </div>

    <!-- Top 3-Pane Aligned Hunks + Bottom Merged Output -->
    <div v-if="result" class="merge-layout">
      <!-- Top 3 synchronized columns -->
      <div class="merge-top-scroll">
        <div
          v-for="hunk in result.hunks"
          :key="hunk.id"
          :data-merge-hunk="hunk.id"
          class="merge-hunk-block"
          :class="[`mk-${hunk.kind}`, { resolved: hunk.kind === 'conflict' && hunk.resolution !== 'unresolved' }]"
        >
          <!-- Conflict Action Bar -->
          <div v-if="hunk.kind !== 'equal'" class="mh-bar">
            <span class="mh-title">
              <template v-if="hunk.kind === 'conflict'">
                ⚠ 冲突块 #{{ hunk.id + 1 }} ({{ hunk.resolution === 'unresolved' ? t('unresolved') : t('resolved') }})
              </template>
              <template v-else-if="hunk.kind === 'leftChanged'">← 左侧修改（已自动合并）</template>
              <template v-else-if="hunk.kind === 'rightChanged'">→ 右侧修改（已自动合并）</template>
              <template v-else>双方一致修改</template>
            </span>
            <div class="mh-actions">
              <button class="btn sm" :class="{ active: hunk.resolution === 'takeLeft' }" @click="resolveHunk(hunk, 'takeLeft')">{{ t('takeLeft') }}</button>
              <button class="btn sm" :class="{ active: hunk.resolution === 'takeBase' }" @click="resolveHunk(hunk, 'takeBase')">{{ t('takeBase') }}</button>
              <button class="btn sm" :class="{ active: hunk.resolution === 'takeRight' }" @click="resolveHunk(hunk, 'takeRight')">{{ t('takeRight') }}</button>
              <button class="btn sm" :class="{ active: hunk.resolution === 'takeLeftRight' }" @click="resolveHunk(hunk, 'takeLeftRight')">{{ t('takeBothLR') }}</button>
              <button class="btn sm" :class="{ active: hunk.resolution === 'takeRightLeft' }" @click="resolveHunk(hunk, 'takeRightLeft')">{{ t('takeBothRL') }}</button>
            </div>
          </div>

          <div class="mh-cols">
            <pre class="mh-pane left selectable">{{ hunk.leftLines.join('\n') || ' ' }}</pre>
            <pre class="mh-pane base selectable">{{ hunk.baseLines.join('\n') || ' ' }}</pre>
            <pre class="mh-pane right selectable">{{ hunk.rightLines.join('\n') || ' ' }}</pre>
          </div>
        </div>
      </div>

      <!-- Bottom Merged Output Pane -->
      <div class="merge-output-pane">
        <div class="mo-header">
          <div style="display: flex; align-items: center; gap: 8px">
            <span class="side-pill out">{{ t('outputSide') }}</span>
            <input v-model="outputPathIn" class="input mono" style="width: 360px" placeholder="输出保存路径..." />
          </div>
          <span style="color: var(--text-muted); font-size: 11.5px">
            共 {{ (customOutputMode ? customOutputText : rebuildMergedText()).split('\n').length }} 行
          </span>
        </div>
        <textarea
          v-if="customOutputMode"
          v-model="customOutputText"
          class="mo-editor"
          spellcheck="false"
        />
        <pre v-else class="mo-preview selectable">{{ rebuildMergedText() }}</pre>
      </div>
    </div>

    <div v-else class="empty-state">
      <Icon name="textMerge" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('textMerge') }}</div>
      <div>选择左侧 (Left)、基准 (Base)、右侧 (Right) 三个文件即可启动三路合并</div>
    </div>
  </div>
</template>

<style scoped>
.merge-layout {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.merge-top-scroll {
  flex: 1.25;
  min-height: 160px;
  overflow: auto;
  border-bottom: 2px solid var(--border);
}
.merge-hunk-block {
  border-bottom: 1px solid var(--border-subtle);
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
.mh-pane {
  margin: 0;
  padding: 4px 10px;
  background: var(--bg-panel);
  font-family: var(--font-mono);
  font-size: 12.2px;
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-all;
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
  padding: 5px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
}
.mo-editor,
.mo-preview {
  flex: 1;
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
</style>
