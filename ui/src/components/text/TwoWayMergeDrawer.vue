<script setup lang="ts">
import { computed, onMounted, ref, shallowRef, triggerRef, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import { mergeTwoWayLines, saveFileDialog, saveTextFile } from '../../api/ipc';
import type {
  TwoWayMergeChoice,
  TwoWayMergeHunk,
  TwoWayMergeResult,
} from '../../api/types';
import { isDocumentPath, plainExportName } from '../../utils/documentKinds';
import { basename } from '../../utils/format';
import type { ExtendedDiffOptions } from '../../utils/movedBlocks';

const props = defineProps<{
  leftText: string;
  rightText: string;
  leftPath: string;
  rightPath: string;
  leftEncoding: string;
  leftEol: string;
  leftBom: boolean;
  diffOptions: ExtendedDiffOptions;
  refreshNonce: number;
  editorStyle?: Record<string, string>;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'jump-hunk', hunk: TwoWayMergeHunk): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const twoWayMergeResult = shallowRef<TwoWayMergeResult | null>(null);
const twoWayMergedText = ref('');
const twoWayCustomEdited = ref(false);
const twoWayLoading = ref(false);
let twoWaySeq = 0;

const twoWayDiffHunks = computed<TwoWayMergeHunk[]>(() =>
  (twoWayMergeResult.value?.hunks ?? []).filter((h) => h.kind !== 'equal'),
);

async function refreshTwoWayMerge(force = false) {
  if (!force && twoWayCustomEdited.value) return;
  const seq = ++twoWaySeq;
  twoWayLoading.value = true;
  try {
    const res = await mergeTwoWayLines(props.leftText, props.rightText, props.diffOptions);
    if (seq !== twoWaySeq) return;
    twoWayMergeResult.value = res;
    twoWayMergedText.value = res.mergedText;
    twoWayCustomEdited.value = false;
  } catch (err) {
    if (seq !== twoWaySeq) return;
    emit('notify', String(err), 'error');
  } finally {
    if (seq === twoWaySeq) twoWayLoading.value = false;
  }
}

function rebuildTwoWayMergedOutput() {
  const res = twoWayMergeResult.value;
  if (!res) return;
  let unresolved = 0;
  for (const h of res.hunks) {
    if (h.kind !== 'equal' && h.choice === 'unresolved') unresolved++;
  }
  res.unresolvedCount = unresolved;
  res.mergedText = res.hunks.flatMap((h) => h.mergedLines).join('\n');
  twoWayMergedText.value = res.mergedText;
  twoWayCustomEdited.value = false;
  triggerRef(twoWayMergeResult);
}

function applyTwoWayHunkChoice(hunk: TwoWayMergeHunk, choice: TwoWayMergeChoice) {
  hunk.choice = choice;
  if (choice === 'left') hunk.mergedLines = [...hunk.leftLines];
  else if (choice === 'right') hunk.mergedLines = [...hunk.rightLines];
  else if (choice === 'bothLeftFirst') hunk.mergedLines = [...hunk.leftLines, ...hunk.rightLines];
  else if (choice === 'bothRightFirst') hunk.mergedLines = [...hunk.rightLines, ...hunk.leftLines];
  else if (choice === 'neither') hunk.mergedLines = [];
  rebuildTwoWayMergedOutput();
}

function applyAllTwoWayChoices(choice: 'left' | 'right' | 'bothLeftFirst' | 'neither') {
  const res = twoWayMergeResult.value;
  if (!res) return;
  for (const h of res.hunks) {
    if (h.kind === 'equal') continue;
    h.choice = choice;
    if (choice === 'left') h.mergedLines = [...h.leftLines];
    else if (choice === 'right') h.mergedLines = [...h.rightLines];
    else if (choice === 'bothLeftFirst') h.mergedLines = [...h.leftLines, ...h.rightLines];
    else if (choice === 'neither') h.mergedLines = [];
  }
  rebuildTwoWayMergedOutput();
}

async function saveTwoWayMergedOutput() {
  const candidate = props.leftPath.trim() || props.rightPath.trim();
  const baseName = candidate ? basename(candidate) : 'merged.txt';
  const suggested = isDocumentPath(candidate) ? plainExportName(candidate) : `merged-${baseName}`;
  const picked = await saveFileDialog(tr('保存合并输出', 'Save Merged Output'), suggested);
  if (!picked) return;
  if (isDocumentPath(picked)) {
    emit('notify', t('docOverwriteBlocked'), 'error');
    return;
  }
  try {
    const enc = props.leftEncoding || 'UTF-8';
    const eol = props.leftEol || 'LF';
    const bom = enc === 'UTF-8 BOM' || props.leftBom;
    const saved = await saveTextFile(picked, twoWayMergedText.value, enc, eol, bom);
    emit(
      'notify',
      `${tr('已保存双路合并输出', 'Saved 2-way merged output')}: ${basename(saved.path || picked)}`,
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

watch(
  () => props.refreshNonce,
  () => {
    if (!twoWayCustomEdited.value) {
      void refreshTwoWayMerge(false);
    }
  },
);

onMounted(() => {
  void refreshTwoWayMerge(true);
});
</script>

<template>
  <div class="twm-drawer" data-testid="two-way-merge-drawer">
    <div class="twm-header">
      <div class="twm-hdr-left">
        <Icon name="textMerge" :size="13" />
        <span class="twm-title">{{ tr('双路合并输出', '2-Way Merge Output') }}</span>
        <span v-if="twoWayMergeResult" class="stat-pill blue">
          {{ twoWayDiffHunks.length }} {{ tr('差异块', 'hunks') }}
        </span>
        <span
          v-if="twoWayMergeResult && twoWayMergeResult.unresolvedCount > 0"
          class="stat-pill amber"
        >
          {{ twoWayMergeResult.unresolvedCount }} {{ tr('待决', 'unresolved') }}
        </span>
        <span v-if="twoWayCustomEdited" class="stat-pill amber">
          {{ tr('已手动编辑', 'Edited') }}
        </span>
      </div>
      <div class="twm-hdr-actions">
        <button
          type="button"
          class="btn xs"
          :disabled="twoWayDiffHunks.length === 0"
          @click="applyAllTwoWayChoices('left')"
        >
          {{ tr('全部左侧', 'All Left') }}
        </button>
        <button
          type="button"
          class="btn xs"
          :disabled="twoWayDiffHunks.length === 0"
          @click="applyAllTwoWayChoices('right')"
        >
          {{ tr('全部右侧', 'All Right') }}
        </button>
        <button
          type="button"
          class="btn xs"
          :disabled="twoWayLoading"
          @click="refreshTwoWayMerge(true)"
        >
          <Icon name="refresh" :size="11" /> {{ tr('重置', 'Reset') }}
        </button>
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-save-two-way-merge"
          @click="saveTwoWayMergedOutput"
        >
          <Icon name="save" :size="12" /> {{ tr('保存合并输出', 'Save Merged Output') }}
        </button>
        <button
          type="button"
          class="btn xs ghost"
          :aria-label="t('close')"
          @click="emit('close')"
        >
          <Icon name="close" :size="12" />
        </button>
      </div>
    </div>

    <div class="twm-body">
      <div class="twm-hunks-col">
        <div v-if="twoWayDiffHunks.length === 0" class="twm-empty">
          {{ tr('当前两侧无差异块，合并输出与原文完全一致。', 'No differing hunks — merged output matches both sides.') }}
        </div>
        <div
          v-for="hunk in twoWayDiffHunks"
          :key="hunk.id"
          class="twm-hunk-card"
          :class="`choice-${hunk.choice}`"
          @click="emit('jump-hunk', hunk)"
        >
          <div class="twm-hc-top">
            <span class="mono twm-hc-id">#{{ hunk.id + 1 }}</span>
            <span class="mono twm-hc-range">
              L{{ hunk.leftStart }} ({{ hunk.leftLines.length }}) · R{{ hunk.rightStart }} ({{ hunk.rightLines.length }})
            </span>
          </div>
          <div class="twm-pills" @click.stop>
            <button
              type="button"
              class="twm-pill"
              :class="{ active: hunk.choice === 'left' }"
              :data-testid="`twm-hunk-${hunk.id}-left`"
              @click="applyTwoWayHunkChoice(hunk, 'left')"
            >
              {{ tr('左侧', 'Left') }}
            </button>
            <button
              type="button"
              class="twm-pill"
              :class="{ active: hunk.choice === 'right' }"
              :data-testid="`twm-hunk-${hunk.id}-right`"
              @click="applyTwoWayHunkChoice(hunk, 'right')"
            >
              {{ tr('右侧', 'Right') }}
            </button>
            <button
              type="button"
              class="twm-pill"
              :class="{ active: hunk.choice === 'bothLeftFirst' }"
              :data-testid="`twm-hunk-${hunk.id}-both`"
              @click="applyTwoWayHunkChoice(hunk, 'bothLeftFirst')"
            >
              {{ tr('双方', 'Both') }}
            </button>
            <button
              type="button"
              class="twm-pill"
              :class="{ active: hunk.choice === 'neither' }"
              :data-testid="`twm-hunk-${hunk.id}-neither`"
              @click="applyTwoWayHunkChoice(hunk, 'neither')"
            >
              {{ tr('丢弃', 'Neither') }}
            </button>
          </div>
        </div>
      </div>
      <div class="twm-output-col">
        <textarea
          v-model="twoWayMergedText"
          class="twm-textarea"
          :style="editorStyle"
          spellcheck="false"
          data-testid="two-way-merge-textarea"
          :placeholder="tr('在此审阅或微调最终双路合并输出...', 'Review or edit the final 2-way merged output here...')"
          @input="twoWayCustomEdited = true"
        />
      </div>
    </div>
  </div>
</template>

<style scoped>
@media print {
  .twm-drawer {
    display: none !important;
  }
}

.twm-drawer {
  display: flex;
  flex-direction: column;
  height: 220px;
  min-height: 150px;
  border-top: 2px solid var(--accent);
  background: var(--bg-panel);
  flex-shrink: 0;
}

.twm-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 4px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}

.twm-hdr-left,
.twm-hdr-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.twm-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
}

.twm-body {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: minmax(250px, 42%) minmax(0, 58%);
  gap: 1px;
  background: var(--border);
}

.twm-hunks-col {
  overflow-y: auto;
  padding: 6px;
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.twm-empty {
  font-size: 12px;
  color: var(--text-secondary);
  padding: 12px 8px;
  text-align: center;
}

.twm-hunk-card {
  padding: 5px 8px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
  cursor: pointer;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.twm-hunk-card:hover {
  border-color: var(--accent);
}

.twm-hc-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 11px;
}

.twm-hc-id {
  font-weight: 700;
  color: var(--text-primary);
}

.twm-hc-range {
  color: var(--text-muted);
}

.twm-pills {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
}

.twm-pill {
  height: 20px;
  padding: 0 7px;
  border-radius: 9px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  color: var(--text-secondary);
  font-size: 11px;
  cursor: pointer;
}

.twm-pill:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}

.twm-pill.active {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent);
  font-weight: 600;
}

.twm-output-col {
  display: flex;
  min-height: 0;
  background: var(--bg-panel);
}

.twm-textarea {
  flex: 1;
  width: 100%;
  height: 100%;
  border: none;
  outline: none;
  resize: none;
  padding: 8px 10px;
  background: var(--bg-panel);
  color: var(--text-primary);
  font-family: var(--font-mono);
  line-height: 1.5;
  white-space: pre;
}
</style>
