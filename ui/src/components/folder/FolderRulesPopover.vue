<script setup lang="ts">
import { nextTick, ref, watch } from 'vue';
import Icon from '../Icon.vue';
import { tr } from '../../i18n';
import { clampPopoverToViewport } from '../../utils/popoverPosition';
import type {
  AlignmentOverrideRule,
  ArchiveCompareMode,
  ManualAlignmentPair,
} from '../../api/types';

const props = defineProps<{
  open: boolean;
  activeRuleBadgeCount: number;
  normalizeUnicodeFilenames: boolean;
  ignoreFolderStructure: boolean;
  compareExtendedAttrs: boolean;
  compareWinAttributes: boolean;
  respectGitignore?: boolean;
  ignoreDstOneHour: boolean;
  timezoneOffsetHours: number;
  archiveCompareMode: ArchiveCompareMode;
  contentIncludeKeyword: string;
  contentExcludeKeyword: string;
  contentKeywordCaseSensitive: boolean;
  alignmentOverrides: AlignmentOverrideRule[];
  manualAlignments: ManualAlignmentPair[];
  ignoredRelPaths: string[];
  canCompare: boolean;
}>();

const emit = defineEmits<{
  (e: 'toggle'): void;
  (e: 'update:normalizeUnicodeFilenames', value: boolean): void;
  (e: 'update:ignoreFolderStructure', value: boolean): void;
  (e: 'update:compareExtendedAttrs', value: boolean): void;
  (e: 'update:compareWinAttributes', value: boolean): void;
  (e: 'update:respectGitignore', value: boolean): void;
  (e: 'update:ignoreDstOneHour', value: boolean): void;
  (e: 'update:timezoneOffsetHours', value: number): void;
  (e: 'update:archiveCompareMode', value: ArchiveCompareMode): void;
  (e: 'update:contentIncludeKeyword', value: string): void;
  (e: 'update:contentExcludeKeyword', value: string): void;
  (e: 'update:contentKeywordCaseSensitive', value: boolean): void;
  (e: 'rule-changed'): void;
  (e: 'add-alignment-override', leftPattern: string, rightPattern: string): void;
  (e: 'toggle-alignment-override', index: number): void;
  (e: 'remove-alignment-override', index: number): void;
  (e: 'remove-manual-alignment', index: number): void;
  (e: 'clear-manual-alignments'): void;
  (e: 'clear-ignored-paths'): void;
  (e: 'apply-and-compare'): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const newAlignLeftPattern = ref('');
const newAlignRightPattern = ref('');
const popoverEl = ref<HTMLElement | null>(null);

watch(
  () => props.open,
  (isOpen) => {
    if (!isOpen) return;
    void nextTick(() => clampPopoverToViewport(popoverEl.value));
  },
  { immediate: true },
);

function onToggleNormalizeUnicode(ev: Event) {
  emit('update:normalizeUnicodeFilenames', (ev.target as HTMLInputElement).checked);
  emit('rule-changed');
}

function onToggleIgnoreStructure(ev: Event) {
  emit('update:ignoreFolderStructure', (ev.target as HTMLInputElement).checked);
  emit('rule-changed');
}

function onToggleCompareExtendedAttrs(ev: Event) {
  emit('update:compareExtendedAttrs', (ev.target as HTMLInputElement).checked);
  emit('rule-changed');
}

function onToggleCompareWinAttributes(ev: Event) {
  emit('update:compareWinAttributes', (ev.target as HTMLInputElement).checked);
  emit('rule-changed');
}

function onToggleRespectGitignore(ev: Event) {
  emit('update:respectGitignore', (ev.target as HTMLInputElement).checked);
  emit('rule-changed');
}

function onToggleIgnoreDst(ev: Event) {
  emit('update:ignoreDstOneHour', (ev.target as HTMLInputElement).checked);
  emit('rule-changed');
}

function onTimezoneOffsetChange(ev: Event) {
  const input = ev.target as HTMLInputElement;
  const parsed = Number.parseInt(input.value, 10);
  const clamped = Number.isFinite(parsed) ? Math.max(-24, Math.min(24, parsed)) : 0;
  input.value = String(clamped);
  emit('update:timezoneOffsetHours', clamped);
  emit('rule-changed');
}

function resetTimezoneOffset() {
  if (props.timezoneOffsetHours === 0) return;
  emit('update:timezoneOffsetHours', 0);
  emit('rule-changed');
}

function onArchiveCompareModeChange(ev: Event) {
  emit('update:archiveCompareMode', (ev.target as HTMLSelectElement).value as ArchiveCompareMode);
  emit('rule-changed');
}

function onIncludeKeywordInput(ev: Event) {
  emit('update:contentIncludeKeyword', (ev.target as HTMLInputElement).value);
}

function onExcludeKeywordInput(ev: Event) {
  emit('update:contentExcludeKeyword', (ev.target as HTMLInputElement).value);
}

function onToggleKeywordCase(ev: Event) {
  emit('update:contentKeywordCaseSensitive', (ev.target as HTMLInputElement).checked);
}

function submitAlignmentOverride() {
  const lp = newAlignLeftPattern.value.trim();
  const rp = newAlignRightPattern.value.trim();
  if (!lp || !rp) {
    emit(
      'notify',
      tr('请输入左侧和右侧文件名匹配规则', 'Please enter both left and right filename patterns'),
      'info',
    );
    return;
  }
  emit('add-alignment-override', lp, rp);
  newAlignLeftPattern.value = '';
  newAlignRightPattern.value = '';
}
</script>

<template>
  <div class="fc-rules-group" @click.stop>
    <button
      type="button"
      class="btn sm"
      data-testid="btn-fc-rules-panel"
      :class="{ active: open || activeRuleBadgeCount > 0 }"
      :aria-expanded="open"
      aria-haspopup="dialog"
      :title="
        tr(
          '比较规则、对齐覆盖、扩展属性、编码规范化、忽略目录结构与内容关键词过滤',
          'Compare rules, alignment overrides, extended attrs, Unicode normalization, ignore structure & content keyword filters',
        )
      "
      @click="emit('toggle')"
    >
      <Icon name="sliders" :size="12" />
      {{ tr('规则与对齐', 'Rules & Alignment') }}
      <span v-if="activeRuleBadgeCount > 0" class="fc-rules-pill-count">{{ activeRuleBadgeCount }}</span>
    </button>

    <div
      v-if="open"
      ref="popoverEl"
      class="fc-rules-popover"
      data-testid="fc-rules-popover"
      role="region"
      :aria-label="tr('规则与对齐设置', 'Rules & Alignment Settings')"
      @click.stop
    >
      <div class="fc-rules-section-title">{{ tr('目录与归档比对规则', 'Folder & Archive Rules') }}</div>
      <label class="fc-rules-check">
        <input
          :checked="props.normalizeUnicodeFilenames"
          type="checkbox"
          data-testid="chk-fc-normalize-unicode"
          @change="onToggleNormalizeUnicode"
        />
        {{ tr('Unicode 文件名规范化 (NFC/NFD)', 'Normalize Unicode Filenames (NFC/NFD)') }}
      </label>
      <label class="fc-rules-check">
        <input
          :checked="props.ignoreFolderStructure"
          type="checkbox"
          data-testid="chk-fc-ignore-structure"
          @change="onToggleIgnoreStructure"
        />
        {{ tr('忽略文件夹结构（跨目录按文件名匹配）', 'Ignore Folder Structure (Match by Filename)') }}
      </label>
      <label class="fc-rules-check">
        <input
          :checked="props.compareExtendedAttrs"
          type="checkbox"
          data-testid="chk-fc-compare-xattr"
          @change="onToggleCompareExtendedAttrs"
        />
        {{ tr('比对扩展属性 (xattr / NTFS ADS)', 'Compare Extended Attrs (xattr / NTFS ADS)') }}
      </label>
      <label
        class="fc-rules-check"
        :title="
          tr(
            '比对文件只读(R)、隐藏(H)、系统(S)、归档(A)属性差异',
            'Compare Read-Only (R), Hidden (H), System (S), and Archive (A) file attributes',
          )
        "
      >
        <input
          :checked="props.compareWinAttributes"
          type="checkbox"
          data-testid="chk-fc-win-attrs"
          @change="onToggleCompareWinAttributes"
        />
        {{ tr('比对文件属性 (只读/隐藏/系统/归档)', 'Compare File Attributes (RHSA)') }}
      </label>
      <label
        class="fc-rules-check"
        :title="
          tr(
            '自动读取目录中的 .gitignore 文件并排除被忽略的路径',
            'Automatically honor .gitignore rules when scanning folders',
          )
        "
      >
        <input
          :checked="Boolean(props.respectGitignore)"
          type="checkbox"
          data-testid="chk-fc-respect-gitignore"
          @change="onToggleRespectGitignore"
        />
        {{ tr('遵循 .gitignore 规则', 'Respect .gitignore') }}
      </label>
      <div class="fc-rules-row">
        <span class="fc-rules-label">{{ tr('压缩包比对模式', 'Archive Compare Mode') }}</span>
        <select
          :value="props.archiveCompareMode"
          class="select"
          data-testid="select-fc-archive-mode"
          @change="onArchiveCompareModeChange"
        >
          <option value="expand">{{ tr('展开压缩包', 'Expand') }}</option>
          <option value="binary">{{ tr('按二进制比对', 'Binary') }}</option>
          <option value="documentText">{{ tr('提取文档文本', 'Document Text') }}</option>
        </select>
      </div>

      <div class="fc-rules-section-title">{{ tr('时间戳与时区偏移', 'Timestamp & Timezone') }}</div>
      <label
        class="fc-rules-check"
        :title="tr('容忍因夏令时切换导致的恰好 ±1 小时修改时间差', 'Ignore exact ±1 hour timestamp shifts caused by daylight saving time')"
      >
        <input
          :checked="props.ignoreDstOneHour"
          type="checkbox"
          data-testid="chk-fc-ignore-dst"
          @change="onToggleIgnoreDst"
        />
        {{ tr('忽略夏令时 ±1 小时偏差', 'Ignore DST ±1h offset') }}
      </label>
      <div class="fc-rules-row">
        <span class="fc-rules-label">{{ tr('时区偏移（小时）', 'Timezone offset (hours)') }}</span>
        <div class="fc-tz-wrap">
          <input
            :value="props.timezoneOffsetHours"
            type="number"
            min="-24"
            max="24"
            step="1"
            class="input mono fc-tz-input"
            data-testid="input-fc-tz-offset"
            :title="tr('将左侧文件修改时间偏移指定小时数（范围 -24 至 +24）', 'Shift left timestamps by the specified hours (-24 to +24)')"
            @change="onTimezoneOffsetChange"
            @keydown.enter="onTimezoneOffsetChange"
          />
          <button
            v-if="props.timezoneOffsetHours !== 0"
            type="button"
            class="btn sm ghost"
            data-testid="btn-fc-tz-reset"
            :title="tr('重置为 0 小时', 'Reset to 0 hours')"
            @click="resetTimezoneOffset"
          >
            0
          </button>
        </div>
      </div>

      <div class="fc-rules-section-title">{{ tr('文件内容关键词过滤', 'Content Keyword Filter') }}</div>
      <div class="fc-rules-grid">
        <input
          :value="props.contentIncludeKeyword"
          class="input mono"
          data-testid="input-fc-content-include"
          :placeholder="tr('包含关键词...', 'Include keyword...')"
          @input="onIncludeKeywordInput"
          @keydown.enter="emit('apply-and-compare')"
        />
        <input
          :value="props.contentExcludeKeyword"
          class="input mono"
          data-testid="input-fc-content-exclude"
          :placeholder="tr('排除关键词...', 'Exclude keyword...')"
          @input="onExcludeKeywordInput"
          @keydown.enter="emit('apply-and-compare')"
        />
      </div>
      <label class="fc-rules-check">
        <input
          :checked="props.contentKeywordCaseSensitive"
          type="checkbox"
          @change="onToggleKeywordCase"
        />
        {{ tr('关键词区分大小写', 'Case-sensitive keyword match') }}
      </label>

      <div class="fc-rules-section-title">{{ tr('文件名对齐覆盖规则', 'Alignment Override Rules') }}</div>
      <div class="fc-rules-add-row">
        <input
          v-model="newAlignLeftPattern"
          class="input mono"
          data-testid="input-fc-align-left"
          placeholder="*.ts"
          @keydown.enter="submitAlignmentOverride"
        />
        <span>→</span>
        <input
          v-model="newAlignRightPattern"
          class="input mono"
          data-testid="input-fc-align-right"
          placeholder="*.js"
          @keydown.enter="submitAlignmentOverride"
        />
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-fc-add-align-override"
          :aria-label="tr('添加对齐规则', 'Add alignment rule')"
          @click="submitAlignmentOverride"
        >
          +
        </button>
      </div>
      <div v-if="alignmentOverrides.length > 0" class="fc-rules-list">
        <div v-for="(rule, idx) in alignmentOverrides" :key="`ov-${idx}`" class="fc-rule-item">
          <input
            type="checkbox"
            :checked="rule.enabled"
            @change="emit('toggle-alignment-override', idx)"
          />
          <span class="mono fc-rule-pat">{{ rule.leftPattern }} → {{ rule.rightPattern }}</span>
          <button
            type="button"
            class="fc-rule-del"
            :aria-label="tr('删除规则', 'Remove rule')"
            @click="emit('remove-alignment-override', idx)"
          >
            <Icon name="close" :size="11" />
          </button>
        </div>
      </div>

      <template v-if="manualAlignments.length > 0">
        <div class="fc-rules-section-title">
          {{ tr('手动对齐配对', 'Manual Alignments') }} ({{ manualAlignments.length }})
        </div>
        <div class="fc-rules-list">
          <div v-for="(pair, idx) in manualAlignments" :key="`ma-${idx}`" class="fc-rule-item">
            <span class="mono fc-rule-pat">{{ pair.leftRel }} ↔ {{ pair.rightRel }}</span>
            <button
              type="button"
              class="fc-rule-del"
              :aria-label="tr('移除对齐', 'Remove alignment')"
              @click="emit('remove-manual-alignment', idx)"
            >
              <Icon name="close" :size="11" />
            </button>
          </div>
        </div>
        <button type="button" class="btn xs ghost" @click="emit('clear-manual-alignments')">
          {{ tr('清除全部手动对齐', 'Clear Manual Alignments') }}
        </button>
      </template>

      <template v-if="ignoredRelPaths.length > 0">
        <div class="fc-rules-section-title">
          {{ tr('本次会话已忽略项', 'Session Ignored Items') }} ({{ ignoredRelPaths.length }})
        </div>
        <button type="button" class="btn xs ghost" @click="emit('clear-ignored-paths')">
          {{ tr('清除会话忽略', 'Clear Session Ignored') }}
        </button>
      </template>

      <div class="fc-rules-foot">
        <button
          type="button"
          class="btn sm primary"
          :disabled="!canCompare"
          @click="emit('apply-and-compare')"
        >
          {{ tr('应用并重新比对', 'Apply & Compare') }}
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.fc-rules-group {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.fc-rules-pill-count {
  margin-left: 3px;
  padding: 0 5px;
  border-radius: 8px;
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
  font-size: 11px;
  font-weight: 700;
}
.fc-rules-popover {
  position: absolute;
  top: calc(100% + 5px);
  left: 0;
  z-index: 900;
  width: min(370px, calc(100vw - 24px));
  max-height: min(460px, calc(100vh - 96px));
  overflow: auto;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.fc-rules-section-title {
  font-size: 11px;
  font-weight: 600;
  color: var(--text-muted);
  margin-top: 4px;
}
.fc-rules-check {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  color: var(--text-secondary);
  cursor: pointer;
}
.fc-rules-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 11.5px;
  color: var(--text-secondary);
}
.fc-rules-label {
  white-space: nowrap;
}
.fc-tz-wrap {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.fc-tz-input {
  width: 74px;
  text-align: right;
}
.fc-rules-grid {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 6px;
}
.fc-rules-add-row {
  display: flex;
  align-items: center;
  gap: 5px;
}
.fc-rules-add-row .input {
  flex: 1;
  min-width: 0;
}
.fc-rules-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 120px;
  overflow: auto;
}
.fc-rule-item {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 3px 6px;
  border-radius: 5px;
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
  font-size: 11.5px;
}
.fc-rule-pat {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.fc-rule-del {
  width: 22px;
  height: 22px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
}
.fc-rule-del:hover {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.fc-rules-foot {
  display: flex;
  justify-content: flex-end;
  padding-top: 4px;
  border-top: 1px solid var(--border-subtle);
}
</style>
