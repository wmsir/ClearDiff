<script setup lang="ts">
import { computed, ref } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import type { DelimitedIgnoreRule, ReplacementRule } from '../../api/types';
import type { ExtendedDiffOptions } from '../../utils/movedBlocks';
import { isPotentiallyUnsafeRegex } from '../../utils/safeRegex';

interface GrammarPreset {
  id: string;
  labelKey: string;
  regex: string;
}

const GRAMMAR_PRESETS: GrammarPreset[] = [
  { id: 'isoTs', labelKey: 'grammarIsoTimestamp', regex: '\\d{4}-\\d{2}-\\d{2}[T ]\\d{2}:\\d{2}:\\d{2}(?:\\.\\d+)?(?:Z|[+-]\\d{2}:?\\d{2})?' },
  { id: 'uuid', labelKey: 'grammarUuid', regex: '[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}' },
  { id: 'hexHash', labelKey: 'grammarHexHash', regex: '\\b[0-9a-fA-F]{7,40}\\b' },
  { id: 'ipv4', labelKey: 'grammarIpv4', regex: '\\b(?:\\d{1,3}\\.){3}\\d{1,3}\\b' },
  { id: 'semver', labelKey: 'grammarSemver', regex: '\\bv?\\d+\\.\\d+\\.\\d+(?:[-+][0-9A-Za-z.-]+)?\\b' },
];

const props = withDefaults(
  defineProps<{
    mode?: 'rules' | 'replacements';
    diffOptions?: ExtendedDiffOptions;
    unimportantRegexInput?: string;
    ignoreColumnsInput?: string;
    parsedIgnoreColumnsCount?: number;
    ignoreDelimitedRules?: DelimitedIgnoreRule[];
    replacementRules?: ReplacementRule[];
  }>(),
  {
    mode: 'rules',
    unimportantRegexInput: '',
    ignoreColumnsInput: '',
    parsedIgnoreColumnsCount: 0,
    ignoreDelimitedRules: () => [],
    replacementRules: () => [],
  },
);

const emit = defineEmits<{
  (e: 'update:diffOptions', val: ExtendedDiffOptions): void;
  (e: 'update:unimportantRegexInput', val: string): void;
  (e: 'update:ignoreColumnsInput', val: string): void;
  (e: 'update:ignoreDelimitedRules', val: DelimitedIgnoreRule[]): void;
  (e: 'update:replacementRules', val: ReplacementRule[]): void;
  (e: 'rule-change'): void;
  (e: 'close'): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const newDelimStart = ref('');
const newDelimEnd = ref('');
const newDelimCaseInsensitive = ref(false);
const newDelimMultiline = ref(true);

const newReplLeft = ref('');
const newReplRight = ref('');
const newReplRegex = ref(false);

function updateOption<K extends keyof ExtendedDiffOptions>(key: K, value: ExtendedDiffOptions[K]) {
  if (!props.diffOptions) return;
  emit('update:diffOptions', {
    ...props.diffOptions,
    [key]: value,
  });
  emit('rule-change');
}

const codeStructurePresetActive = computed<boolean>(() =>
  Boolean(
    props.diffOptions?.ignoreComments &&
      props.diffOptions?.ignoreStrings &&
      props.diffOptions?.ignoreIdentifiers &&
      !props.diffOptions?.ignoreKeywords,
  ),
);

function toggleCodeStructurePreset() {
  if (!props.diffOptions) return;
  const enable = !codeStructurePresetActive.value;
  emit('update:diffOptions', {
    ...props.diffOptions,
    ignoreComments: enable,
    ignoreStrings: enable,
    ignoreIdentifiers: enable,
    ignoreKeywords: false,
  });
  emit('rule-change');
}

function onUnimportantRegexChange(ev: Event) {
  const val = (ev.target as HTMLInputElement).value;
  emit('update:unimportantRegexInput', val);
  emit('rule-change');
}

function onIgnoreColumnsInput(ev: Event) {
  emit('update:ignoreColumnsInput', (ev.target as HTMLInputElement).value);
}

function onIgnoreColumnsChange(ev: Event) {
  emit('update:ignoreColumnsInput', (ev.target as HTMLInputElement).value);
  emit('rule-change');
}

function isGrammarPresetActive(regex: string): boolean {
  return props.unimportantRegexInput
    .split(/\n|;/)
    .map((s) => s.trim())
    .includes(regex);
}

function toggleGrammarPreset(regex: string) {
  const parts = props.unimportantRegexInput
    .split(/\n|;/)
    .map((s) => s.trim())
    .filter(Boolean);
  const idx = parts.indexOf(regex);
  if (idx >= 0) {
    parts.splice(idx, 1);
  } else {
    parts.push(regex);
  }
  emit('update:unimportantRegexInput', parts.join('; '));
  emit('rule-change');
}

function addDelimitedIgnoreRule() {
  const start = newDelimStart.value;
  const end = newDelimEnd.value;
  if (!start || !end) {
    emit('notify', tr('请输入定界块的起始与结束标记', 'Enter both start and end delimiters'), 'info');
    return;
  }
  emit('update:ignoreDelimitedRules', [
    ...props.ignoreDelimitedRules,
    {
      start,
      end,
      caseInsensitive: newDelimCaseInsensitive.value,
      multiline: newDelimMultiline.value,
    },
  ]);
  newDelimStart.value = '';
  newDelimEnd.value = '';
  emit('rule-change');
}

function removeDelimitedIgnoreRule(idx: number) {
  emit(
    'update:ignoreDelimitedRules',
    props.ignoreDelimitedRules.filter((_, i) => i !== idx),
  );
  emit('rule-change');
}

function addReplacementRule() {
  const leftPattern = newReplLeft.value;
  const rightPattern = newReplRight.value;
  if (!leftPattern) return;
  if (newReplRegex.value) {
    if (isPotentiallyUnsafeRegex(leftPattern)) {
      emit('notify', t('findInvalidRegex'), 'error');
      return;
    }
    try {
      new RegExp(leftPattern);
    } catch {
      emit('notify', t('findInvalidRegex'), 'error');
      return;
    }
  }
  emit('update:replacementRules', [
    ...props.replacementRules,
    { leftPattern, rightPattern, isRegex: newReplRegex.value },
  ]);
  newReplLeft.value = '';
  newReplRight.value = '';
  emit('rule-change');
}

function removeReplacementRule(idx: number) {
  emit(
    'update:replacementRules',
    props.replacementRules.filter((_, i) => i !== idx),
  );
  emit('rule-change');
}
</script>

<template>
  <!-- Replacement Equivalence Rules Popover -->
  <div
    v-if="mode === 'replacements'"
    class="pro-popover align-right"
    data-testid="replacements-popover"
    role="region"
    :aria-label="t('text.adv.replacements')"
    @click.stop
  >
    <div class="pro-popover-head">
      <span class="pro-popover-title">{{ t('text.adv.replacements') }}</span>
      <button
        type="button"
        class="btn ghost sm pro-icon-close"
        :aria-label="t('close')"
        @click="emit('close')"
      >
        <Icon name="close" :size="12" />
      </button>
    </div>
    <div class="pro-popover-form">
      <input
        v-model="newReplLeft"
        class="input mono"
        data-testid="replacement-left-input"
        :placeholder="t('text.adv.leftPattern')"
        :aria-label="t('text.adv.leftPattern')"
        @keydown.enter.prevent="addReplacementRule"
      />
      <input
        v-model="newReplRight"
        class="input mono"
        data-testid="replacement-right-input"
        :placeholder="t('text.adv.rightPattern')"
        :aria-label="t('text.adv.rightPattern')"
        @keydown.enter.prevent="addReplacementRule"
      />
      <div class="pro-mc-footer">
        <label class="rule-check">
          <input
            v-model="newReplRegex"
            type="checkbox"
            data-testid="replacement-regex-checkbox"
          />
          {{ t('text.adv.isRegex') }}
        </label>
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-add-replacement"
          :disabled="!newReplLeft"
          @click="addReplacementRule"
        >
          {{ t('text.adv.addReplacement') }}
        </button>
      </div>
    </div>
    <ul v-if="replacementRules.length > 0" class="pro-popover-list" role="list">
      <li
        v-for="(rule, idx) in replacementRules"
        :key="`${idx}:${rule.leftPattern}:${rule.rightPattern}`"
        class="pro-popover-list-row"
      >
        <span class="pro-item-preview mono" :title="`${rule.leftPattern} → ${rule.rightPattern}`">
          {{ rule.leftPattern }} → {{ rule.rightPattern }}
        </span>
        <span v-if="rule.isRegex" class="stat-pill blue mono">.*</span>
        <button
          type="button"
          class="btn ghost sm pro-item-remove"
          :data-testid="`btn-remove-replacement-${idx}`"
          :title="t('trRemove')"
          :aria-label="t('trRemove')"
          @click="removeReplacementRule(idx)"
        >
          <Icon name="close" :size="11" />
        </button>
      </li>
    </ul>
  </div>

  <!-- Full Comparison Rules Drawer -->
  <div v-else-if="diffOptions" class="rules-bar" data-testid="text-rules-bar">
    <label class="rule-check">
      <input
        type="checkbox"
        :checked="diffOptions.ignoreCase"
        @change="updateOption('ignoreCase', ($event.target as HTMLInputElement).checked)"
      />
      {{ t('ignoreCase') }}
    </label>
    <label class="rule-check">
      <input
        type="checkbox"
        :checked="diffOptions.ignoreBlankLines"
        @change="updateOption('ignoreBlankLines', ($event.target as HTMLInputElement).checked)"
      />
      {{ t('ignoreBlankLines') }}
    </label>
    <label class="rule-check">
      <input
        type="checkbox"
        :checked="diffOptions.ignoreComments"
        @change="updateOption('ignoreComments', ($event.target as HTMLInputElement).checked)"
      />
      {{ t('ignoreComments') }}
    </label>
    <label class="rule-check">
      <input
        type="checkbox"
        :checked="diffOptions.ignoreLineEndings"
        @change="updateOption('ignoreLineEndings', ($event.target as HTMLInputElement).checked)"
      />
      {{ t('ignoreLineEndings') }}
    </label>
    <label
      class="rule-check"
      :title="tr('按完整单词而非单字符高亮行内差异', 'Highlight intra-line diffs by word instead of character')"
    >
      <input
        type="checkbox"
        :checked="Boolean(diffOptions.wordLevelInline)"
        @change="updateOption('wordLevelInline', ($event.target as HTMLInputElement).checked)"
      />
      {{ tr('词级内联差异', 'Word Inline') }}
    </label>
    <label
      class="rule-check"
      :title="tr('比较行时忽略纯数字差异', 'Ignore numeric differences while comparing lines')"
    >
      <input
        type="checkbox"
        :checked="Boolean(diffOptions.ignoreNumbers)"
        @change="updateOption('ignoreNumbers', ($event.target as HTMLInputElement).checked)"
      />
      {{ tr('忽略数字', 'Ignore Numbers') }}
    </label>
    <label
      class="rule-check"
      :title="tr('比较代码时忽略字符串字面量内容差异', 'Ignore string literal differences while comparing code')"
    >
      <input
        type="checkbox"
        data-testid="chk-ignore-strings"
        :checked="Boolean(diffOptions.ignoreStrings)"
        @change="updateOption('ignoreStrings', ($event.target as HTMLInputElement).checked)"
      />
      {{ tr('忽略字符串', 'Ignore Strings') }}
    </label>
    <label
      class="rule-check"
      :title="tr('比较代码时忽略编程语言及 SQL 关键字修饰符差异', 'Ignore language and SQL keyword differences while comparing code')"
    >
      <input
        type="checkbox"
        data-testid="chk-ignore-keywords"
        :checked="Boolean(diffOptions.ignoreKeywords)"
        @change="updateOption('ignoreKeywords', ($event.target as HTMLInputElement).checked)"
      />
      {{ tr('忽略关键字', 'Ignore Keywords') }}
    </label>
    <label
      class="rule-check"
      :title="tr('比较代码时忽略变量与标识符重命名差异，仅关注结构与字面值变化', 'Ignore identifier renaming differences to focus on code structure and values')"
    >
      <input
        type="checkbox"
        data-testid="chk-ignore-identifiers"
        :checked="Boolean(diffOptions.ignoreIdentifiers)"
        @change="updateOption('ignoreIdentifiers', ($event.target as HTMLInputElement).checked)"
      />
      {{ tr('忽略标识符', 'Ignore Identifiers') }}
    </label>
    <button
      type="button"
      class="btn xs"
      :class="{ active: codeStructurePresetActive }"
      :aria-pressed="codeStructurePresetActive"
      data-testid="btn-code-structure-preset"
      :title="tr('一键启用忽略注释、字符串与标识符，专注代码控制流与结构差异', 'Quickly toggle ignoring comments, strings, and identifiers to focus on code structure')"
      @click="toggleCodeStructurePreset"
    >
      {{ tr('代码结构优先', 'Code Structure Preset') }}
    </button>
    <label
      class="rule-check"
      :title="tr('检测从一处移除并在另一处插入的相同代码块', 'Detect blocks removed in one place and inserted elsewhere')"
    >
      <input
        type="checkbox"
        :checked="Boolean(diffOptions.detectMoved)"
        @change="updateOption('detectMoved', ($event.target as HTMLInputElement).checked)"
      />
      {{ tr('检测移动块', 'Detect Moved') }}
    </label>
    <label v-if="diffOptions.detectMoved" class="rule-select">
      {{ tr('最少行', 'Min lines') }}:
      <select
        class="select"
        :value="diffOptions.movedMinLines"
        @change="updateOption('movedMinLines', Number(($event.target as HTMLSelectElement).value))"
      >
        <option :value="2">2</option>
        <option :value="3">3</option>
        <option :value="4">4</option>
        <option :value="5">5</option>
      </select>
    </label>
    <label class="rule-select">
      {{ t('whitespace') }}:
      <select
        class="select"
        :value="diffOptions.whitespace"
        @change="updateOption('whitespace', ($event.target as HTMLSelectElement).value as ExtendedDiffOptions['whitespace'])"
      >
        <option value="exact">{{ t('wsExact') }}</option>
        <option value="ignoreLeading">{{ t('wsLeading') }}</option>
        <option value="ignoreTrailing">{{ t('wsTrailing') }}</option>
        <option value="ignoreChanges">{{ t('wsChanges') }}</option>
        <option value="ignoreAll">{{ t('wsAll') }}</option>
      </select>
    </label>
    <label class="rule-select">
      {{ tr('算法', 'Algorithm') }}:
      <select
        class="select"
        data-testid="select-diff-algorithm"
        :value="diffOptions.algorithm"
        @change="updateOption('algorithm', ($event.target as HTMLSelectElement).value as ExtendedDiffOptions['algorithm'])"
      >
        <option value="myers">{{ tr('Myers (默认)', 'Myers (Default)') }}</option>
        <option value="patience">{{ tr('Patience (结构对齐)', 'Patience (Structural)') }}</option>
        <option value="histogram">{{ t('text.adv.algoHistogram') }}</option>
      </select>
    </label>
    <input
      :value="unimportantRegexInput"
      class="input mono"
      style="width: 210px"
      :placeholder="tr('忽略正则如 timestamp=\\d+', 'Ignore regex e.g. timestamp=\\d+')"
      @input="emit('update:unimportantRegexInput', ($event.target as HTMLInputElement).value)"
      @change="onUnimportantRegexChange"
    />
    <!-- B8: Ignore Column Ranges -->
    <label
      class="rule-select"
      :title="tr('输入逗号分隔的 1 起始列区间（如 1-23, 80-100）', 'Comma-separated 1-based column ranges (e.g. 1-23, 80-100)')"
    >
      {{ tr('按列号忽略', 'Ignore Columns') }}:
      <input
        :value="ignoreColumnsInput"
        class="input mono"
        style="width: 146px"
        data-testid="input-ignore-columns"
        placeholder="1-23, 80-100"
        @input="onIgnoreColumnsInput"
        @change="onIgnoreColumnsChange"
        @keydown.enter.prevent="onIgnoreColumnsChange"
      />
      <span v-if="parsedIgnoreColumnsCount > 0" class="fold-count-pill">
        {{ parsedIgnoreColumnsCount }}
      </span>
    </label>

    <div class="grammar-presets-row">
      <span class="grammar-presets-label">{{ t('grammarPresetsLabel') }}:</span>
      <button
        v-for="gp in GRAMMAR_PRESETS"
        :key="gp.id"
        type="button"
        class="btn xs"
        :class="{ active: isGrammarPresetActive(gp.regex) }"
        :title="gp.regex"
        @click="toggleGrammarPreset(gp.regex)"
      >
        {{ t(gp.labelKey) }}
      </button>
    </div>

    <!-- B8: Ignore Delimited Blocks / Headers -->
    <div class="rules-delim-row" data-testid="delimited-ignore-controls">
      <span class="grammar-presets-label">{{ tr('忽略定界块/页眉', 'Ignore Delimited Blocks') }}:</span>
      <input
        v-model="newDelimStart"
        class="input mono"
        style="width: 108px"
        data-testid="input-delim-start"
        :placeholder="tr('起始如 Page ', 'Start e.g. Page ')"
        @keydown.enter.prevent="addDelimitedIgnoreRule"
      />
      <span class="delim-arrow">..</span>
      <input
        v-model="newDelimEnd"
        class="input mono"
        style="width: 108px"
        data-testid="input-delim-end"
        :placeholder="tr('结束如 ---', 'End e.g. ---')"
        @keydown.enter.prevent="addDelimitedIgnoreRule"
      />
      <label class="rule-check">
        <input v-model="newDelimCaseInsensitive" type="checkbox" />
        {{ tr('忽略大小写', 'Ignore Case') }}
      </label>
      <label class="rule-check">
        <input v-model="newDelimMultiline" type="checkbox" />
        {{ tr('跨行', 'Multiline') }}
      </label>
      <button
        type="button"
        class="btn xs primary"
        data-testid="btn-add-delim-rule"
        :disabled="!newDelimStart || !newDelimEnd"
        @click="addDelimitedIgnoreRule"
      >
        {{ tr('添加规则', 'Add') }}
      </button>
      <div v-if="ignoreDelimitedRules.length > 0" class="delim-chips">
        <span
          v-for="(dr, dIdx) in ignoreDelimitedRules"
          :key="`${dIdx}:${dr.start}:${dr.end}`"
          class="delim-chip mono"
        >
          {{ dr.start }} .. {{ dr.end }}
          <span v-if="dr.multiline" class="delim-flag">M</span>
          <span v-if="dr.caseInsensitive" class="delim-flag">i</span>
          <button
            type="button"
            class="delim-chip-rm"
            :data-testid="`btn-remove-delim-rule-${dIdx}`"
            :aria-label="t('trRemove')"
            @click="removeDelimitedIgnoreRule(dIdx)"
          >
            ×
          </button>
        </span>
      </div>
    </div>
  </div>
</template>

<style scoped>
@media print {
  .rules-bar {
    display: none !important;
  }
}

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

.fold-count-pill {
  display: inline-flex;
  align-items: center;
  padding: 0 4px;
  border-radius: 8px;
  background: var(--accent-soft);
  color: var(--accent);
  font-size: 11px;
  font-family: var(--font-mono);
}

.grammar-presets-row {
  display: inline-flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 5px;
}

.grammar-presets-label {
  font-size: 11px;
  color: var(--text-muted);
}

.rules-delim-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  flex-basis: 100%;
  padding-top: 4px;
  border-top: 1px dashed var(--border-subtle);
}

.delim-arrow {
  color: var(--text-muted);
  font-weight: 700;
}

.delim-chips {
  display: inline-flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 5px;
}

.delim-chip {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 1px 6px;
  border-radius: 9px;
  background: var(--accent-soft);
  border: 1px solid var(--accent);
  color: var(--accent);
  font-size: 11px;
}

.delim-flag {
  font-size: 10px;
  font-weight: 700;
  padding: 0 3px;
  border-radius: 3px;
  background: var(--bg-panel);
}

.delim-chip-rm {
  border: none;
  background: transparent;
  color: inherit;
  cursor: pointer;
  padding: 0 2px;
  font-size: 12px;
  line-height: 1;
}

.delim-chip-rm:hover {
  color: var(--diff-red);
}

.pro-popover {
  position: absolute;
  top: calc(100% + 5px);
  inset-inline-start: 0;
  z-index: 80;
  width: min(300px, calc(100vw - 24px));
  background: var(--bg-toolbar);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  box-shadow: var(--shadow-modal);
  padding: 8px;
  display: flex;
  flex-direction: column;
  gap: 7px;
  color: var(--text-primary);
}

:global(:root[data-theme='dark']) .pro-popover {
  background: var(--bg-elevated);
}

.pro-popover.align-right {
  inset-inline-start: auto;
  inset-inline-end: 0;
}

.pro-popover-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.pro-popover-title {
  font-size: 12px;
  font-weight: 700;
  color: var(--text-primary);
}

.pro-icon-close {
  min-width: 22px;
  min-height: 22px;
  padding: 0 4px;
  justify-content: center;
}

.pro-popover-form {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.pro-mc-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  padding-top: 2px;
}

.pro-popover-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
  max-height: 220px;
  overflow-y: auto;
}

.pro-popover-list-row {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
}

.pro-item-preview {
  font-family: var(--font-mono);
  font-size: 11.2px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex: 1;
  min-width: 0;
}

.pro-item-remove {
  flex-shrink: 0;
  min-width: 22px;
  padding: 0 4px;
  justify-content: center;
}
</style>
