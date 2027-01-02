<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { localizeDisplayText, t, tr } from '../../i18n';
import { compareCrossFormatConfigs, writeClipboardText } from '../../api/ipc';
import type {
  CrossFormatChangeKind,
  CrossFormatCompareResult,
  CrossFormatDiffEntry,
} from '../../api/types';
import { basename } from '../../utils/format';

type ConfigFormatOption = 'auto' | 'json' | 'yaml' | 'toml' | 'ini';
type EntryFilterKind = 'all' | 'diffs' | CrossFormatChangeKind;

const props = defineProps<{
  open: boolean;
  leftText: string;
  rightText: string;
  leftPath?: string;
  rightPath?: string;
  leftLabel?: string;
  rightLabel?: string;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const titleId = useId();
const tableCaptionId = useId();

const leftFormat = ref<ConfigFormatOption>('auto');
const rightFormat = ref<ConfigFormatOption>('auto');
const activeTab = ref<'entries' | 'canonical'>('entries');
const statusFilter = ref<EntryFilterKind>('all');
const searchQuery = ref('');
const loading = ref(false);
const error = ref<string | null>(null);
const result = shallowRef<CrossFormatCompareResult | null>(null);

let compareSeq = 0;

const leftDisplayName = computed(
  () => basename((props.leftPath ?? '').trim()) || (props.leftLabel ?? '').trim() || t('leftSide'),
);
const rightDisplayName = computed(
  () => basename((props.rightPath ?? '').trim()) || (props.rightLabel ?? '').trim() || t('rightSide'),
);

async function runCompare() {
  const seq = ++compareSeq;
  if (!props.leftText.trim() && !props.rightText.trim()) {
    result.value = null;
    error.value = tr(
      '请先在左右两侧加载或输入 JSON / YAML / TOML / INI 配置内容',
      'Load or paste JSON / YAML / TOML / INI configuration content on both sides first',
    );
    return;
  }
  loading.value = true;
  error.value = null;
  try {
    const res = await compareCrossFormatConfigs(
      props.leftText,
      props.rightText,
      leftFormat.value,
      rightFormat.value,
      (props.leftPath ?? '').trim() || null,
      (props.rightPath ?? '').trim() || null,
    );
    if (seq !== compareSeq) return;
    result.value = res;
  } catch (err) {
    if (seq !== compareSeq) return;
    result.value = null;
    error.value = localizeDisplayText(err instanceof Error ? err.message : String(err));
  } finally {
    if (seq === compareSeq) loading.value = false;
  }
}

watch(
  () =>
    [
      props.open,
      props.leftText,
      props.rightText,
      props.leftPath,
      props.rightPath,
      leftFormat.value,
      rightFormat.value,
    ] as const,
  ([isOpen]) => {
    if (isOpen) {
      void runCompare();
    }
  },
  { immediate: true },
);

const filteredEntries = computed<CrossFormatDiffEntry[]>(() => {
  const res = result.value;
  if (!res) return [];
  const q = searchQuery.value.trim().toLowerCase();
  return res.entries.filter((entry) => {
    if (statusFilter.value === 'diffs' && entry.kind === 'equal') return false;
    if (
      statusFilter.value !== 'all' &&
      statusFilter.value !== 'diffs' &&
      entry.kind !== statusFilter.value
    ) {
      return false;
    }
    if (q) {
      const hay = `${entry.path} ${entry.leftValue ?? ''} ${entry.rightValue ?? ''} ${entry.leftType ?? ''} ${entry.rightType ?? ''}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });
});

function toggleSummaryFilter(kind: CrossFormatChangeKind) {
  statusFilter.value = statusFilter.value === kind ? 'all' : kind;
  activeTab.value = 'entries';
}

function statusLabel(kind: CrossFormatChangeKind): string {
  switch (kind) {
    case 'added':
      return tr('新增', 'Added');
    case 'removed':
      return tr('移除', 'Removed');
    case 'modified':
      return tr('修改', 'Modified');
    case 'typeChanged':
      return tr('类型变更', 'Type Changed');
    case 'equal':
      return tr('一致', 'Equal');
  }
}

function statusTone(kind: CrossFormatChangeKind): string {
  switch (kind) {
    case 'added':
      return 'green';
    case 'removed':
      return 'red';
    case 'modified':
      return 'amber';
    case 'typeChanged':
      return 'purple';
    case 'equal':
      return 'blue';
  }
}

async function copyText(text: string, label: string) {
  if (!text) return;
  try {
    await writeClipboardText(text);
    emit('notify', tr('已复制到剪贴板：', 'Copied to clipboard: ') + label, 'success');
  } catch (err) {
    emit('notify', localizeDisplayText(err instanceof Error ? err.message : String(err)), 'error');
  }
}

function onWindowKeydown(e: KeyboardEvent) {
  if (!props.open) return;
  if (e.key === 'Escape') {
    e.preventDefault();
    e.stopPropagation();
    emit('close');
  }
}

onMounted(() => {
  window.addEventListener('keydown', onWindowKeydown);
});

onUnmounted(() => {
  window.removeEventListener('keydown', onWindowKeydown);
});
</script>

<template>
  <div
    v-if="open"
    class="cf-overlay"
    role="dialog"
    aria-modal="true"
    :aria-labelledby="titleId"
    data-testid="cross-format-compare-modal"
    @mousedown.self="emit('close')"
  >
    <div class="cf-card modal-card">
      <div class="cf-head">
        <Icon name="sparkle" :size="15" />
        <strong :id="titleId" class="cf-title">
          {{ tr('跨格式结构化配置对比', 'Cross-Format Structured Config Compare') }}
        </strong>
        <div
          class="cf-tabs"
          role="tablist"
          :aria-label="tr('配置对比视图切换', 'Config diff view switch')"
        >
          <button
            type="button"
            role="tab"
            class="btn sm"
            :class="{ active: activeTab === 'entries' }"
            :aria-selected="activeTab === 'entries'"
            data-testid="tab-crossfmt-entries"
            @click="activeTab = 'entries'"
          >
            {{ tr('键路径差异', 'Key-Path Diff') }}
          </button>
          <button
            type="button"
            role="tab"
            class="btn sm"
            :class="{ active: activeTab === 'canonical' }"
            :aria-selected="activeTab === 'canonical'"
            data-testid="tab-crossfmt-canonical"
            @click="activeTab = 'canonical'"
          >
            {{ tr('规范化源码视图', 'Canonical View') }}
          </button>
        </div>
        <div style="flex: 1" />
        <button
          type="button"
          class="btn sm"
          :disabled="loading"
          data-testid="btn-crossfmt-refresh"
          @click="runCompare"
        >
          <Icon name="refresh" :size="12" /> {{ tr('重新对比', 'Compare') }}
        </button>
        <button
          type="button"
          class="btn sm ghost"
          data-testid="btn-crossfmt-close"
          :aria-label="t('close')"
          @click="emit('close')"
        >
          <Icon name="close" :size="13" />
        </button>
      </div>

      <!-- Format Picker Bar -->
      <div class="cf-controls">
        <label class="cf-fmt-field">
          <span class="side-pill left">{{ t('leftSide') }}</span>
          <span class="cf-file-hint mono" :title="leftPath || leftDisplayName">{{ leftDisplayName }}</span>
          <select
            v-model="leftFormat"
            class="select"
            data-testid="select-crossfmt-left"
            :aria-label="tr('左侧配置格式', 'Left config format')"
          >
            <option value="auto">{{ tr('自动检测 (Auto)', 'Auto Detect') }}</option>
            <option value="json">JSON</option>
            <option value="yaml">YAML</option>
            <option value="toml">TOML</option>
            <option value="ini">INI</option>
          </select>
        </label>

        <span class="cf-arrow" aria-hidden="true">⇄</span>

        <label class="cf-fmt-field">
          <span class="side-pill right">{{ t('rightSide') }}</span>
          <span class="cf-file-hint mono" :title="rightPath || rightDisplayName">{{ rightDisplayName }}</span>
          <select
            v-model="rightFormat"
            class="select"
            data-testid="select-crossfmt-right"
            :aria-label="tr('右侧配置格式', 'Right config format')"
          >
            <option value="auto">{{ tr('自动检测 (Auto)', 'Auto Detect') }}</option>
            <option value="json">JSON</option>
            <option value="yaml">YAML</option>
            <option value="toml">TOML</option>
            <option value="ini">INI</option>
          </select>
        </label>

        <span
          v-if="result"
          class="cf-detected-badge mono"
          data-testid="crossfmt-detected-formats"
        >
          {{ result.leftFormat.toUpperCase() }} ↔ {{ result.rightFormat.toUpperCase() }}
        </span>
      </div>

      <!-- Summary Pills -->
      <div v-if="result" class="cf-summary-bar" data-testid="crossfmt-summary-bar">
        <button
          type="button"
          class="cf-pill-btn stat-pill green"
          :class="{ selected: statusFilter === 'added' }"
          data-testid="pill-crossfmt-added"
          @click="toggleSummaryFilter('added')"
        >
          + {{ tr('新增', 'Added') }}: {{ result.addedCount }}
        </button>
        <button
          type="button"
          class="cf-pill-btn stat-pill red"
          :class="{ selected: statusFilter === 'removed' }"
          data-testid="pill-crossfmt-removed"
          @click="toggleSummaryFilter('removed')"
        >
          − {{ tr('移除', 'Removed') }}: {{ result.removedCount }}
        </button>
        <button
          type="button"
          class="cf-pill-btn stat-pill amber"
          :class="{ selected: statusFilter === 'modified' }"
          data-testid="pill-crossfmt-modified"
          @click="toggleSummaryFilter('modified')"
        >
          ~ {{ tr('修改', 'Modified') }}: {{ result.modifiedCount }}
        </button>
        <button
          type="button"
          class="cf-pill-btn stat-pill purple"
          :class="{ selected: statusFilter === 'typeChanged' }"
          data-testid="pill-crossfmt-type-changed"
          @click="toggleSummaryFilter('typeChanged')"
        >
          ⇄ {{ tr('类型变更', 'Type Changed') }}: {{ result.typeChangedCount }}
        </button>
        <button
          type="button"
          class="cf-pill-btn stat-pill blue"
          :class="{ selected: statusFilter === 'equal' }"
          data-testid="pill-crossfmt-equal"
          @click="toggleSummaryFilter('equal')"
        >
          = {{ tr('一致', 'Equal') }}: {{ result.equalCount }}
        </button>
      </div>

      <!-- Body -->
      <div class="cf-body">
        <div v-if="loading" class="cf-state">
          {{ tr('正在解析并规范化配置树...', 'Parsing and normalizing configuration trees...') }}
        </div>
        <div v-else-if="error" class="cf-state cf-error" data-testid="crossfmt-error">
          {{ error }}
        </div>
        <template v-else-if="result">
          <!-- Tab 1: Structured Key-Path Diff Table -->
          <div v-if="activeTab === 'entries'" class="cf-entries-pane">
            <div class="cf-filter-row">
              <select
                v-model="statusFilter"
                class="select"
                data-testid="select-crossfmt-status-filter"
                :aria-label="tr('按差异状态筛选', 'Filter by diff status')"
              >
                <option value="all">{{ tr('全部键路径', 'All Keys') }} ({{ result.entries.length }})</option>
                <option value="diffs">{{ tr('仅差异项', 'Differences Only') }}</option>
                <option value="added">{{ tr('新增', 'Added') }} ({{ result.addedCount }})</option>
                <option value="removed">{{ tr('移除', 'Removed') }} ({{ result.removedCount }})</option>
                <option value="modified">{{ tr('修改', 'Modified') }} ({{ result.modifiedCount }})</option>
                <option value="typeChanged">{{ tr('类型变更', 'Type Changed') }} ({{ result.typeChangedCount }})</option>
                <option value="equal">{{ tr('一致', 'Equal') }} ({{ result.equalCount }})</option>
              </select>
              <input
                v-model="searchQuery"
                type="search"
                class="input cf-search-in"
                data-testid="input-crossfmt-search"
                :placeholder="tr('按键路径或值过滤...', 'Filter by key path or value...')"
                :aria-label="tr('按键路径或值过滤', 'Filter by key path or value')"
              />
              <span class="cf-count-note">
                {{ filteredEntries.length }} / {{ result.entries.length }}
              </span>
            </div>

            <div
              tabindex="0"
              role="region"
              :aria-labelledby="tableCaptionId"
              class="cf-table-wrap"
              data-testid="crossfmt-entries-table"
            >
              <table class="cf-table">
                <caption :id="tableCaptionId" class="sr-only">
                  {{ tr('跨格式结构化配置键路径差异表', 'Cross-format structured configuration key-path diff table') }}
                </caption>
                <thead>
                  <tr>
                    <th scope="col" class="col-path">{{ tr('键路径', 'Path') }}</th>
                    <th scope="col" class="col-status">{{ tr('状态', 'Status') }}</th>
                    <th scope="col" class="col-val">{{ tr('左侧值', 'Left') }}</th>
                    <th scope="col" class="col-val">{{ tr('右侧值', 'Right') }}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-if="filteredEntries.length === 0">
                    <td colspan="4" class="cf-empty-cell">
                      {{ tr('当前筛选条件下无匹配键路径', 'No key paths match the current filter') }}
                    </td>
                  </tr>
                  <tr
                    v-for="(entry, idx) in filteredEntries"
                    :key="`${entry.path}-${idx}`"
                    class="cf-row"
                    :class="`cf-kind-${entry.kind}`"
                    data-testid="crossfmt-entry-row"
                  >
                    <th scope="row" class="col-path mono">
                      <button
                        type="button"
                        class="cf-path-btn mono"
                        :title="tr('点击复制键路径', 'Click to copy key path')"
                        @click="copyText(entry.path, entry.path)"
                      >
                        {{ entry.path }}
                      </button>
                    </th>
                    <td class="col-status">
                      <span class="stat-pill" :class="statusTone(entry.kind)">
                        {{ statusLabel(entry.kind) }}
                      </span>
                    </td>
                    <td class="col-val mono">
                      <div class="cf-val-cell">
                        <span v-if="entry.leftType && entry.kind === 'typeChanged'" class="cf-type-tag">
                          {{ entry.leftType }}
                        </span>
                        <code class="cf-code-val">{{ entry.leftValue ?? '—' }}</code>
                      </div>
                    </td>
                    <td class="col-val mono">
                      <div class="cf-val-cell">
                        <span v-if="entry.rightType && entry.kind === 'typeChanged'" class="cf-type-tag">
                          {{ entry.rightType }}
                        </span>
                        <code class="cf-code-val">{{ entry.rightValue ?? '—' }}</code>
                      </div>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>

          <!-- Tab 2: Canonical Sorted Source View -->
          <div v-else class="cf-canonical-pane" data-testid="crossfmt-canonical-view">
            <div class="cf-canon-actions">
              <span class="cf-canon-hint">
                {{
                  tr(
                    '已将两侧配置递归按键名排序并规范化为统一结构，便于逐行核对实际语义差异',
                    'Both configs are normalized with recursively sorted keys for semantic line-by-line inspection',
                  )
                }}
              </span>
              <div class="cf-canon-btns">
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-crossfmt-copy-left"
                  @click="copyText(result.canonicalLeft, leftDisplayName)"
                >
                  <Icon name="copy" :size="12" /> {{ tr('复制左侧规范化文本', 'Copy Canonical Left') }}
                </button>
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-crossfmt-copy-right"
                  @click="copyText(result.canonicalRight, rightDisplayName)"
                >
                  <Icon name="copy" :size="12" /> {{ tr('复制右侧规范化文本', 'Copy Canonical Right') }}
                </button>
              </div>
            </div>

            <div class="cf-canon-grid">
              <div class="cf-canon-col">
                <div class="cf-canon-head">
                  <span class="side-pill left">{{ t('leftSide') }}</span>
                  <span class="mono cf-canon-name">{{ leftDisplayName }} ({{ result.leftFormat.toUpperCase() }})</span>
                </div>
                <pre class="cf-canon-pre mono selectable" data-testid="crossfmt-canonical-left">{{ result.canonicalLeft }}</pre>
              </div>
              <div class="cf-canon-col">
                <div class="cf-canon-head">
                  <span class="side-pill right">{{ t('rightSide') }}</span>
                  <span class="mono cf-canon-name">{{ rightDisplayName }} ({{ result.rightFormat.toUpperCase() }})</span>
                </div>
                <pre class="cf-canon-pre mono selectable" data-testid="crossfmt-canonical-right">{{ result.canonicalRight }}</pre>
              </div>
            </div>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.cf-overlay {
  position: fixed;
  inset: 0;
  z-index: 940;
  background: rgba(15, 23, 42, 0.42);
  backdrop-filter: blur(3px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
  overscroll-behavior: contain;
}
:global(:root[data-theme='dark']) .cf-overlay {
  background: rgba(0, 0, 0, 0.62);
}
.cf-card {
  width: min(1080px, 95vw);
  height: min(86vh, 820px);
  max-width: 95vw;
  max-height: 90vh;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  overscroll-behavior: contain;
}
.cf-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
  flex-shrink: 0;
}
.cf-title {
  font-size: 13.5px;
  font-weight: 700;
  color: var(--text-primary);
}
.cf-tabs {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  margin-inline-start: 6px;
}
.cf-controls {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px 14px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
  flex-shrink: 0;
}
.cf-fmt-field {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.cf-file-hint {
  max-width: 170px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 11.5px;
  color: var(--text-secondary);
}
.cf-arrow {
  color: var(--text-muted);
  font-size: 13px;
}
.cf-detected-badge {
  margin-inline-start: auto;
  font-size: 11px;
  font-weight: 600;
  padding: 2px 8px;
  border-radius: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  color: var(--text-secondary);
}
.cf-summary-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 7px 14px;
  background: var(--bg-panel);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
  flex-shrink: 0;
}
.cf-pill-btn {
  border: 1px solid transparent;
  cursor: pointer;
  transition: border-color 0.12s ease, transform 0.12s ease;
}
.cf-pill-btn:hover {
  border-color: currentColor;
}
.cf-pill-btn.selected {
  border-color: currentColor;
  box-shadow: 0 0 0 1.5px currentColor;
}
.cf-body {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  background: var(--bg-panel);
}
.cf-state {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  font-size: 13px;
  color: var(--text-secondary);
  text-align: center;
}
.cf-error {
  color: var(--diff-red);
}
.cf-entries-pane {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.cf-filter-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 14px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  flex-wrap: wrap;
  flex-shrink: 0;
}
.cf-search-in {
  flex: 1;
  min-width: 180px;
  max-width: 360px;
}
.cf-count-note {
  margin-inline-start: auto;
  font-size: 11.5px;
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
}
.cf-table-wrap {
  flex: 1;
  min-height: 0;
  overflow: auto;
  container-type: inline-size;
}
.cf-table {
  width: 100%;
  border-collapse: separate;
  border-spacing: 0;
  font-size: 12px;
}
.cf-table thead {
  position: sticky;
  inset-block-start: 0;
  z-index: 2;
  background: var(--bg-toolbar);
}
.cf-table th,
.cf-table td {
  padding: 6px 10px;
  border-bottom: 1px solid var(--border-subtle);
  text-align: start;
  vertical-align: top;
}
.cf-table thead th {
  font-weight: 700;
  font-size: 11.5px;
  color: var(--text-secondary);
  border-bottom: 1px solid var(--border);
}
.col-path {
  width: 28%;
  min-width: 160px;
}
.col-status {
  width: 118px;
  white-space: nowrap;
}
.col-val {
  width: 30%;
  min-width: 160px;
}
.cf-path-btn {
  border: none;
  background: transparent;
  padding: 0;
  margin: 0;
  color: var(--text-primary);
  font-weight: 600;
  font-size: 11.8px;
  text-align: start;
  cursor: pointer;
  word-break: break-word;
}
.cf-path-btn:hover {
  color: var(--accent-text);
  text-decoration: underline;
}
.cf-val-cell {
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.cf-type-tag {
  align-self: flex-start;
  font-size: 10px;
  font-weight: 700;
  text-transform: uppercase;
  padding: 0 5px;
  border-radius: 4px;
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.cf-code-val {
  font-size: 11.5px;
  color: var(--text-primary);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  max-height: 76px;
  overflow-y: auto;
}
.cf-row.cf-kind-added {
  background: color-mix(in srgb, var(--diff-green-bg) 55%, transparent);
}
.cf-row.cf-kind-removed {
  background: color-mix(in srgb, var(--diff-red-bg) 55%, transparent);
}
.cf-row.cf-kind-modified {
  background: color-mix(in srgb, var(--diff-amber-bg) 45%, transparent);
}
.cf-row.cf-kind-typeChanged {
  background: color-mix(in srgb, var(--diff-purple-bg) 50%, transparent);
}
.cf-empty-cell {
  text-align: center;
  padding: 28px 12px;
  color: var(--text-muted);
}

/* Canonical View */
.cf-canonical-pane {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.cf-canon-actions {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 14px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  flex-wrap: wrap;
  flex-shrink: 0;
}
.cf-canon-hint {
  font-size: 11.8px;
  color: var(--text-secondary);
}
.cf-canon-btns {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.cf-canon-grid {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 1px;
  background: var(--border);
  overflow: hidden;
}
@media (max-width: 780px) {
  .cf-canon-grid {
    grid-template-columns: 1fr;
    overflow-y: auto;
  }
}
.cf-canon-col {
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  overflow: hidden;
}
.cf-canon-head {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  flex-shrink: 0;
}
.cf-canon-name {
  font-size: 11.5px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.cf-canon-pre {
  flex: 1;
  min-height: 0;
  margin: 0;
  padding: 10px 12px;
  overflow: auto;
  font-size: 12px;
  line-height: 1.52;
  color: var(--text-primary);
  white-space: pre;
}
.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  padding: 0;
  margin: -1px;
  overflow: hidden;
  clip: rect(0, 0, 0, 0);
  white-space: nowrap;
  border: 0;
}
</style>
