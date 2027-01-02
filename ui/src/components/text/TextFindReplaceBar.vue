<script setup lang="ts">
import { ref } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';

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
  <div class="rules-bar" data-testid="text-find-replace-bar" role="search">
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
</template>

<style scoped>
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
</style>
