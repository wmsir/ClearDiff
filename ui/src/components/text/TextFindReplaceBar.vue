<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, watch } from 'vue';
import Icon from '../Icon.vue';
import { localizeDisplayText, t, tr } from '../../i18n';
import { replaceTextWithCaptures } from '../../api/ipc';
import type { RegexReplaceResult } from '../../api/types';

const props = defineProps<{
  findQuery: string;
  replaceQuery: string;
  replaceTargetSide: 'left' | 'right';
  findCaseSensitive: boolean;
  findWholeWord: boolean;
  findRegex: boolean;
  debouncedFindQuery: string;
  findRegexError: string | null;
  totalMatchCount: number;
  matchedRowCount: number;
  findMatchCounterText: string;
  computing: boolean;
  isSingleFileMode: boolean;
  leftText?: string;
  rightText?: string;
}>();

const emit = defineEmits<{
  (e: 'update:findQuery', value: string): void;
  (e: 'update:replaceQuery', value: string): void;
  (e: 'update:replaceTargetSide', value: 'left' | 'right'): void;
  (e: 'update:findCaseSensitive', value: boolean): void;
  (e: 'update:findWholeWord', value: boolean): void;
  (e: 'update:findRegex', value: boolean): void;
  (e: 'find-step', step: 1 | -1): void;
  (e: 'replace-current', advanceAfter: boolean): void;
  (e: 'replace-all', side: 'left' | 'right'): void;
  (e: 'close'): void;
}>();

const findInputRef = ref<HTMLInputElement | null>(null);
const replaceInputRef = ref<HTMLInputElement | null>(null);

const showCapturePreview = ref(false);
const capturePreviewLoading = ref(false);
const capturePreviewError = ref<string | null>(null);
const capturePreviewResult = shallowRef<RegexReplaceResult | null>(null);
let capturePreviewSeq = 0;
let capturePreviewTimer: number | null = null;

const previewSide = computed<'left' | 'right'>(() =>
  props.isSingleFileMode ? 'left' : props.replaceTargetSide,
);

const previewSourceText = computed<string>(() =>
  previewSide.value === 'left' ? (props.leftText ?? '') : (props.rightText ?? ''),
);

const previewSamples = computed<Array<[number, string, string]>>(() =>
  (capturePreviewResult.value?.previewSamples ?? []).slice(0, 5),
);

async function runCapturePreview() {
  const seq = ++capturePreviewSeq;
  const query = props.findQuery;
  if (!query) {
    capturePreviewResult.value = null;
    capturePreviewError.value = tr('请先输入查找表达式', 'Enter a search pattern first');
    return;
  }
  if (props.findRegexError) {
    capturePreviewResult.value = null;
    capturePreviewError.value = props.findRegexError;
    return;
  }
  capturePreviewLoading.value = true;
  capturePreviewError.value = null;
  try {
    const res = await replaceTextWithCaptures(
      previewSourceText.value,
      query,
      props.replaceQuery,
      props.findCaseSensitive,
      props.findRegex,
      props.findWholeWord,
      false,
    );
    if (seq !== capturePreviewSeq) return;
    capturePreviewResult.value = res;
  } catch (err) {
    if (seq !== capturePreviewSeq) return;
    capturePreviewResult.value = null;
    capturePreviewError.value = localizeDisplayText(err instanceof Error ? err.message : String(err));
  } finally {
    if (seq === capturePreviewSeq) capturePreviewLoading.value = false;
  }
}

function toggleCapturePreview() {
  showCapturePreview.value = !showCapturePreview.value;
  if (showCapturePreview.value) {
    void runCapturePreview();
  } else {
    capturePreviewSeq += 1;
    capturePreviewLoading.value = false;
  }
}

watch(
  () =>
    [
      props.findQuery,
      props.replaceQuery,
      props.replaceTargetSide,
      props.findCaseSensitive,
      props.findWholeWord,
      props.findRegex,
      props.findRegexError,
      props.leftText,
      props.rightText,
      props.isSingleFileMode,
    ] as const,
  () => {
    if (!showCapturePreview.value) return;
    if (capturePreviewTimer !== null) {
      window.clearTimeout(capturePreviewTimer);
    }
    capturePreviewTimer = window.setTimeout(() => {
      capturePreviewTimer = null;
      void runCapturePreview();
    }, 140);
  },
);

onBeforeUnmount(() => {
  if (capturePreviewTimer !== null) {
    window.clearTimeout(capturePreviewTimer);
    capturePreviewTimer = null;
  }
});

function focusFind() {
  findInputRef.value?.focus();
  findInputRef.value?.select();
}

function focusReplace() {
  if (props.findQuery.length > 0 && replaceInputRef.value) {
    replaceInputRef.value.focus();
    replaceInputRef.value.select();
  } else {
    focusFind();
  }
}

function isReplaceInputFocused(): boolean {
  return Boolean(replaceInputRef.value && document.activeElement === replaceInputRef.value);
}

defineExpose({
  focusFind,
  focusReplace,
  isReplaceInputFocused,
});
</script>

<template>
  <div class="find-replace-wrap" data-testid="text-find-replace-bar" role="search">
    <div class="rules-bar">
    <input
      ref="findInputRef"
      :value="findQuery"
      class="input"
      style="width: 196px"
      data-testid="find-query-input"
      :placeholder="tr('查找文本 (Enter 下一个 / Shift+Enter 上一个)...', 'Find text (Enter next / Shift+Enter prev)...')"
      :aria-label="t('find')"
      @input="emit('update:findQuery', ($event.target as HTMLInputElement).value)"
      @keydown.enter.prevent="emit('find-step', $event.shiftKey ? -1 : 1)"
      @keydown.esc.stop.prevent="emit('close')"
    />
    <button
      type="button"
      class="btn sm"
      :class="{ active: findCaseSensitive }"
      :aria-pressed="findCaseSensitive"
      data-testid="btn-find-case"
      :title="tr('区分大小写', 'Match Case')"
      @click="emit('update:findCaseSensitive', !findCaseSensitive)"
    >
      Aa
    </button>
    <button
      type="button"
      class="btn sm mono"
      :class="{ active: findWholeWord }"
      :aria-pressed="findWholeWord"
      data-testid="btn-find-whole-word"
      :title="t('findWholeWord')"
      @click="emit('update:findWholeWord', !findWholeWord)"
    >
      \b
    </button>
    <button
      type="button"
      class="btn sm mono"
      :class="{ active: findRegex }"
      :aria-pressed="findRegex"
      data-testid="btn-find-regex"
      :title="t('findRegex')"
      @click="emit('update:findRegex', !findRegex)"
    >
      .*
    </button>
    <span
      v-if="debouncedFindQuery"
      class="stat-pill"
      :class="!findRegexError && totalMatchCount > 0 ? 'amber' : 'red'"
      data-testid="find-match-counter"
      aria-live="polite"
      :title="findRegexError || t('msg.text.acrossRows', { count: matchedRowCount })"
    >
      {{ findMatchCounterText }}
    </span>
    <button
      type="button"
      class="btn sm"
      data-testid="btn-find-prev"
      :title="tr('查找上一个 (Shift+Enter / Shift+F3)', 'Previous match (Shift+Enter / Shift+F3)')"
      @click="emit('find-step', -1)"
    >
      {{ tr('上一个', 'Prev') }}
    </button>
    <button
      type="button"
      class="btn sm"
      data-testid="btn-find-next"
      :title="tr('查找下一个 (Enter / F3)', 'Next match (Enter / F3)')"
      @click="emit('find-step', 1)"
    >
      {{ tr('下一个', 'Next') }}
    </button>
    <input
      ref="replaceInputRef"
      :value="replaceQuery"
      class="input"
      style="width: 155px"
      data-testid="replace-query-input"
      :placeholder="tr('替换为...', 'Replace with...')"
      :aria-label="t('replace')"
      @input="emit('update:replaceQuery', ($event.target as HTMLInputElement).value)"
      @keydown.enter.prevent="emit('replace-current', true)"
      @keydown.esc.stop.prevent="emit('close')"
    />
    <select
      v-if="!isSingleFileMode"
      :value="replaceTargetSide"
      class="select"
      style="width: 72px"
      data-testid="select-replace-side"
      :aria-label="t('replaceSideLabel')"
      :title="t('replaceSideLabel')"
      @change="emit('update:replaceTargetSide', ($event.target as HTMLSelectElement).value as 'left' | 'right')"
    >
      <option value="left">{{ t('leftSide') }}</option>
      <option value="right">{{ t('rightSide') }}</option>
    </select>
    <button
      type="button"
      class="btn sm"
      data-testid="btn-replace-one"
      :disabled="computing || !!findRegexError || totalMatchCount === 0"
      @click="emit('replace-current', false)"
    >
      {{ t('replaceOne') }}
    </button>
    <button
      type="button"
      class="btn sm"
      data-testid="btn-replace-next"
      :disabled="computing || !!findRegexError || totalMatchCount === 0"
      @click="emit('replace-current', true)"
    >
      {{ t('replaceAndNext') }}
    </button>
    <button
      type="button"
      class="btn sm"
      :class="{ active: showCapturePreview }"
      :aria-pressed="showCapturePreview"
      data-testid="btn-find-capture-preview"
      :disabled="computing || !findQuery || !!findRegexError"
      :title="tr('预览正则捕获组 ($1/$2、$&、$$) 替换前后的样本行与命中总数', 'Preview regex capture-group ($1/$2, $&, $$) replacement samples and total match count')"
      @click="toggleCapturePreview"
    >
      {{ tr('捕获组预览 ($1/$2)', 'Preview Captures') }}
    </button>
    <button
      type="button"
      class="btn sm"
      data-testid="btn-replace-all-left"
      :disabled="computing || !!findRegexError"
      @click="emit('replace-all', 'left')"
    >
      {{ isSingleFileMode ? tr('全部替换', 'Replace All') : tr('全部替换(左)', 'Replace All (L)') }}
    </button>
    <button
      v-if="!isSingleFileMode"
      type="button"
      class="btn sm"
      data-testid="btn-replace-all-right"
      :disabled="computing || !!findRegexError"
      @click="emit('replace-all', 'right')"
    >
      {{ tr('全部替换(右)', 'Replace All (R)') }}
    </button>
    <button
      type="button"
      class="btn ghost sm"
      style="margin-left: auto"
      data-testid="btn-find-close"
      :title="tr('关闭查找栏 (Esc)', 'Close Find (Esc)')"
      :aria-label="tr('关闭查找栏', 'Close Find')"
      @click="emit('close')"
    >
      <Icon name="close" :size="13" />
    </button>
    </div>

    <!-- Inline Regex Capture-Group Replacement Preview Strip -->
    <div
      v-if="showCapturePreview"
      class="capture-preview-strip"
      data-testid="find-capture-preview-strip"
      role="region"
      :aria-label="tr('捕获组替换预览', 'Capture-Group Replacement Preview')"
    >
      <div class="cp-head">
        <span class="cp-title">{{ tr('捕获组替换预览', 'Capture Preview') }}</span>
        <span class="side-pill" :class="previewSide">
          {{ previewSide === 'left' ? t('leftSide') : t('rightSide') }}
        </span>
        <span class="cp-hint mono">$1..$9 · $&amp; · $$</span>
        <span
          v-if="capturePreviewResult"
          class="stat-pill"
          :class="capturePreviewResult.replacementCount > 0 ? 'green' : 'amber'"
          data-testid="find-capture-total"
        >
          {{ capturePreviewResult.replacementCount }} {{ tr('处匹配', 'matches') }}
        </span>
        <div style="flex: 1" />
        <button
          v-if="capturePreviewResult && capturePreviewResult.replacementCount > 0"
          type="button"
          class="btn sm primary"
          data-testid="btn-find-capture-apply"
          :disabled="computing || !!findRegexError"
          @click="emit('replace-all', previewSide)"
        >
          {{ tr('应用全部替换', 'Apply Replace All') }}
        </button>
        <button
          type="button"
          class="btn sm ghost"
          data-testid="btn-find-capture-close"
          :aria-label="t('close')"
          @click="showCapturePreview = false"
        >
          <Icon name="close" :size="12" />
        </button>
      </div>

      <div v-if="capturePreviewLoading" class="cp-state">
        {{ tr('正在计算捕获组替换预览...', 'Computing capture-group preview...') }}
      </div>
      <div v-else-if="capturePreviewError" class="cp-state cp-error" data-testid="find-capture-error">
        {{ capturePreviewError }}
      </div>
      <div
        v-else-if="!capturePreviewResult || capturePreviewResult.replacementCount === 0"
        class="cp-state"
        data-testid="find-capture-empty"
      >
        {{ tr('当前目标侧无可替换匹配项', 'No matching text on the target side') }}
      </div>
      <div v-else class="cp-samples">
        <div
          v-for="(sample, idx) in previewSamples"
          :key="`${sample[0]}-${idx}`"
          class="cp-sample-row mono"
          data-testid="find-capture-sample-row"
        >
          <span class="cp-ln">L{{ sample[0] }}</span>
          <span class="cp-before" :title="sample[1]">{{ sample[1] }}</span>
          <span class="cp-arrow" aria-hidden="true">→</span>
          <span class="cp-after" :title="sample[2]">{{ sample[2] }}</span>
        </div>
        <div
          v-if="capturePreviewResult.replacementCount > previewSamples.length"
          class="cp-more"
        >
          {{ tr('仅展示前 5 行变更样本，完整替换将作用于全部命中项', 'Showing first 5 sample lines; Replace All updates all matches') }}
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.find-replace-wrap {
  display: flex;
  flex-direction: column;
  flex-shrink: 0;
}
.rules-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  flex-wrap: wrap;
}
.capture-preview-strip {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 7px 12px;
  background: var(--bg-panel);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
}
.cp-head {
  display: flex;
  align-items: center;
  gap: 7px;
  flex-wrap: wrap;
}
.cp-title {
  font-weight: 700;
  color: var(--text-primary);
}
.cp-hint {
  font-size: 11px;
  color: var(--text-muted);
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
}
.cp-state {
  font-size: 11.8px;
  color: var(--text-secondary);
  padding: 2px 0;
}
.cp-error {
  color: var(--diff-red);
}
.cp-samples {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.cp-sample-row {
  display: grid;
  grid-template-columns: 44px minmax(0, 1fr) auto minmax(0, 1fr);
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  line-height: 1.45;
}
.cp-ln {
  color: var(--text-muted);
  text-align: right;
  user-select: none;
}
.cp-before,
.cp-after {
  padding: 2px 6px;
  border-radius: 4px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: pre;
  min-width: 0;
}
.cp-before {
  background: var(--diff-red-bg);
  color: var(--text-primary);
}
.cp-after {
  background: var(--diff-green-bg);
  color: var(--text-primary);
}
.cp-arrow {
  color: var(--text-muted);
  font-weight: 700;
}
.cp-more {
  font-size: 11px;
  color: var(--text-muted);
  padding-top: 2px;
}
</style>
