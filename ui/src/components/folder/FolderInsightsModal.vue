<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import { analyzeFolderInsights, deletePath } from '../../api/ipc';
import type {
  DuplicateFileEntry,
  DuplicateFileGroup,
  FolderInsightsReport,
} from '../../api/types';
import { formatBytes, formatTime } from '../../utils/format';
import { appConfirm } from '../../composables/useAppDialog';

const props = defineProps<{
  open: boolean;
  leftPath: string;
  rightPath: string;
  leftReadOnly?: boolean;
  rightReadOnly?: boolean;
  permanentDelete?: boolean;
  confirmBeforeDelete?: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'jump-to', relPath: string): void;
  (e: 'deleted', side: 'left' | 'right', relPath: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

type InsightsTab = 'duplicates' | 'breakdown' | 'largest';

const titleId = useId();
const activeTab = ref<InsightsTab>('duplicates');
const loading = ref(false);
const error = ref<string | null>(null);
const report = shallowRef<FolderInsightsReport | null>(null);
const expandedHashes = ref<Set<string>>(new Set());
const deletingKey = ref<string | null>(null);

let activeAbort: AbortController | null = null;
let analysisSeq = 0;

const EXT_BAR_COLORS = [
  'var(--accent)',
  'var(--diff-green)',
  'var(--diff-purple)',
  'var(--diff-amber)',
  'var(--diff-moved)',
  'var(--diff-blue)',
];

const leftSharePercent = computed(() => {
  const rep = report.value;
  if (!rep || rep.totalBytes <= 0) return 50;
  return Math.max(0, Math.min(100, (rep.leftBytes / rep.totalBytes) * 100));
});

const rightSharePercent = computed(() => {
  const rep = report.value;
  if (!rep || rep.totalBytes <= 0) return 50;
  return Math.max(0, Math.min(100, 100 - leftSharePercent.value));
});

function isSideReadOnly(side: 'left' | 'right'): boolean {
  return side === 'left' ? Boolean(props.leftReadOnly) : Boolean(props.rightReadOnly);
}

function barColor(index: number): string {
  return EXT_BAR_COLORS[index % EXT_BAR_COLORS.length];
}

function formatExtLabel(ext: string): string {
  const clean = ext.trim();
  if (!clean || clean === '(none)') return tr('(无扩展名)', '(no ext)');
  return clean.startsWith('.') ? clean : `.${clean}`;
}

function formatPercent(val: number): string {
  if (!Number.isFinite(val)) return '0.0%';
  return `${val.toFixed(1)}%`;
}

function shareOfTotal(bytes: number): string {
  const total = report.value?.totalBytes ?? 0;
  if (total <= 0) return '0.0%';
  return `${((bytes / total) * 100).toFixed(1)}%`;
}

function toggleGroup(sha256: string) {
  const next = new Set(expandedHashes.value);
  if (next.has(sha256)) next.delete(sha256);
  else next.add(sha256);
  expandedHashes.value = next;
}

function expandAllGroups() {
  const groups = report.value?.duplicateGroups ?? [];
  expandedHashes.value = new Set(groups.map((g) => g.sha256));
}

function collapseAllGroups() {
  expandedHashes.value = new Set();
}

function abortCurrentAnalysis() {
  if (activeAbort) {
    activeAbort.abort();
    activeAbort = null;
  }
}

async function runAnalysis() {
  const l = props.leftPath.trim();
  const r = props.rightPath.trim();
  if (!l || !r) {
    error.value = tr('请先选择左侧和右侧目录', 'Please select both left and right folders first');
    report.value = null;
    return;
  }
  abortCurrentAnalysis();
  const ctrl = new AbortController();
  activeAbort = ctrl;
  const seq = ++analysisSeq;
  loading.value = true;
  error.value = null;
  try {
    const res = await analyzeFolderInsights(l, r, null, { signal: ctrl.signal });
    if (seq !== analysisSeq) return;
    report.value = res;
    expandedHashes.value = new Set(res.duplicateGroups.slice(0, 3).map((g) => g.sha256));
  } catch (err) {
    if ((err as { name?: string })?.name === 'AbortError' || seq !== analysisSeq) return;
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    if (activeAbort === ctrl) activeAbort = null;
    if (seq === analysisSeq) loading.value = false;
  }
}

function onJumpToRel(relPath: string) {
  emit('jump-to', relPath);
  emit('close');
}

async function onDeleteDuplicate(entry: DuplicateFileEntry, group: DuplicateFileGroup) {
  if (deletingKey.value || isSideReadOnly(entry.side)) return;
  const permanent = Boolean(props.permanentDelete);
  const needConfirm = props.confirmBeforeDelete !== false;
  if (needConfirm) {
    const sideName = entry.side === 'left' ? t('leftSide') : t('rightSide');
    const lastCopyWarn =
      group.entries.length <= 1
        ? '\n' + tr('注意：这是该哈希组的最后一份副本！', 'Warning: this is the last remaining copy in this group!')
        : '';
    const modeHint = permanent
      ? tr('此操作将永久删除文件且不可恢复。', 'This will permanently delete the file and cannot be undone.')
      : tr('文件将被移至系统回收站。', 'The file will be moved to the system Recycle Bin / Trash.');
    const msg =
      tr('确定删除以下重复副本？', 'Delete this duplicate file?')
      + `\n[${sideName}] ${entry.fullPath}\n`
      + modeHint
      + lastCopyWarn;
    const ok = await appConfirm(msg, {
      title: permanent
        ? tr('永久删除重复文件', 'Permanently Delete Duplicate')
        : tr('删除重复文件', 'Delete Duplicate File'),
      danger: permanent || group.entries.length <= 1,
    });
    if (!ok) return;
  }

  const key = `${entry.side}:${entry.fullPath}`;
  deletingKey.value = key;
  try {
    await deletePath(entry.fullPath, permanent);
    emit(
      'notify',
      (permanent
        ? tr('已永久删除重复文件：', 'Permanently deleted duplicate: ')
        : tr('已移至回收站：', 'Moved duplicate to Trash: ')) + entry.relPath,
      'success',
    );
    emit('deleted', entry.side, entry.relPath);
    await runAnalysis();
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    deletingKey.value = null;
  }
}

function onKeyDown(ev: KeyboardEvent) {
  if (!props.open) return;
  if (ev.key === 'Escape' && !document.querySelector('.app-dialog-card')) {
    ev.stopPropagation();
    emit('close');
  }
}

watch(
  () => props.open,
  (isOpen) => {
    if (isOpen) {
      window.addEventListener('keydown', onKeyDown);
      void runAnalysis();
    } else {
      window.removeEventListener('keydown', onKeyDown);
      abortCurrentAnalysis();
    }
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeyDown);
  abortCurrentAnalysis();
});
</script>

<template>
  <div
    v-if="open"
    class="fi-overlay"
    role="dialog"
    aria-modal="true"
    :aria-labelledby="titleId"
    data-testid="folder-insights-modal"
    @click.self="emit('close')"
  >
    <div class="fi-card">
      <div class="fi-head">
        <div class="fi-title-wrap">
          <Icon name="sliders" :size="15" />
          <strong :id="titleId">{{ tr('空间分布与重复文件分析', 'Folder Insights & Duplicate Finder') }}</strong>
          <span v-if="report" class="stat-pill">
            {{ report.totalFiles }} {{ tr('个文件', 'files') }} · {{ formatBytes(report.totalBytes) }}
          </span>
        </div>
        <div class="fi-head-actions">
          <button
            type="button"
            class="btn sm"
            data-testid="btn-fi-refresh"
            :disabled="loading"
            @click="runAnalysis"
          >
            <Icon name="refresh" :size="12" />
            {{ tr('重新分析', 'Refresh') }}
          </button>
          <button
            type="button"
            class="btn sm ghost"
            data-testid="btn-fi-close"
            :aria-label="t('close')"
            @click="emit('close')"
          >
            <Icon name="close" :size="13" />
          </button>
        </div>
      </div>

      <div class="fi-tabs" role="tablist">
        <button
          type="button"
          role="tab"
          class="fi-tab"
          data-testid="tab-fi-duplicates"
          :class="{ active: activeTab === 'duplicates' }"
          :aria-selected="activeTab === 'duplicates'"
          @click="activeTab = 'duplicates'"
        >
          <Icon name="duplicate" :size="13" />
          {{ tr('重复文件', 'Duplicates') }}
          <span v-if="report" class="fi-tab-badge" :class="{ warn: report.duplicateGroups.length > 0 }">
            {{ report.duplicateGroups.length }}
          </span>
        </button>
        <button
          type="button"
          role="tab"
          class="fi-tab"
          data-testid="tab-fi-breakdown"
          :class="{ active: activeTab === 'breakdown' }"
          :aria-selected="activeTab === 'breakdown'"
          @click="activeTab = 'breakdown'"
        >
          <Icon name="folder" :size="13" />
          {{ tr('空间分布', 'Size Breakdown') }}
          <span v-if="report" class="fi-tab-badge">
            {{ report.extensionBreakdown.length }}
          </span>
        </button>
        <button
          type="button"
          role="tab"
          class="fi-tab"
          data-testid="tab-fi-largest"
          :class="{ active: activeTab === 'largest' }"
          :aria-selected="activeTab === 'largest'"
          @click="activeTab = 'largest'"
        >
          <Icon name="file" :size="13" />
          {{ tr('最大文件', 'Largest Files') }}
          <span v-if="report" class="fi-tab-badge">
            {{ report.largestFiles.length }}
          </span>
        </button>
      </div>

      <div v-if="report?.truncated" class="fi-trunc-banner" role="status">
        <span>⚠ {{ tr('目录文件数量超过分析上限，结果仅统计已扫描部分', 'File count exceeded scan limit; insights reflect scanned entries only') }}</span>
      </div>

      <div class="fi-body">
        <div v-if="loading" class="fi-state" data-testid="fi-loading">
          <span class="fi-spinner" aria-hidden="true" />
          <span>{{ tr('正在计算 SHA-256 哈希与空间分布...', 'Computing SHA-256 hashes and size breakdown...') }}</span>
        </div>

        <div v-else-if="error" class="fi-state fi-error" data-testid="fi-error">
          <span>{{ error }}</span>
          <button type="button" class="btn sm" @click="runAnalysis">
            {{ tr('重试', 'Retry') }}
          </button>
        </div>

        <template v-else-if="report">
          <!-- Tab 1: Duplicates -->
          <div v-if="activeTab === 'duplicates'" class="fi-pane" data-testid="fi-pane-duplicates">
            <div class="fi-summary-grid">
              <div class="fi-stat-card">
                <div class="fi-stat-label">{{ tr('重复文件组', 'Duplicate Groups') }}</div>
                <div class="fi-stat-value">{{ report.duplicateGroups.length }}</div>
              </div>
              <div class="fi-stat-card">
                <div class="fi-stat-label">{{ tr('冗余文件数', 'Redundant Files') }}</div>
                <div class="fi-stat-value">{{ report.totalDuplicateFiles }}</div>
              </div>
              <div class="fi-stat-card" :class="{ highlight: report.totalWastedBytes > 0 }">
                <div class="fi-stat-label">{{ tr('可回收空间', 'Reclaimable Space') }}</div>
                <div class="fi-stat-value mono">{{ formatBytes(report.totalWastedBytes) }}</div>
              </div>
            </div>

            <div v-if="report.duplicateGroups.length === 0" class="fi-empty-box">
              <Icon name="check" :size="28" style="color: var(--diff-green)" />
              <div class="fi-empty-title">{{ tr('未检测到内容重复的文件', 'No duplicate files detected') }}</div>
              <div class="fi-empty-sub">
                {{ tr('左右两侧扫描的文件内容均具有唯一 SHA-256 摘要', 'All scanned files have unique SHA-256 content hashes') }}
              </div>
            </div>

            <template v-else>
              <div class="fi-subbar">
                <span class="fi-subbar-hint">
                  {{ tr('按可回收空间从高到低排序，展开组可定位或安全清理多余副本', 'Sorted by reclaimable space; expand any group to locate or safely remove redundant copies') }}
                </span>
                <div class="fi-subbar-btns">
                  <button type="button" class="btn sm ghost" @click="expandAllGroups">
                    {{ tr('全部展开', 'Expand All') }}
                  </button>
                  <button type="button" class="btn sm ghost" @click="collapseAllGroups">
                    {{ tr('全部折叠', 'Collapse All') }}
                  </button>
                </div>
              </div>

              <div class="fi-dup-list">
                <div
                  v-for="group in report.duplicateGroups"
                  :key="group.sha256"
                  class="fi-dup-group"
                  data-testid="fi-dup-group"
                >
                  <button
                    type="button"
                    class="fi-dup-head"
                    :aria-expanded="expandedHashes.has(group.sha256)"
                    @click="toggleGroup(group.sha256)"
                  >
                    <Icon
                      :name="expandedHashes.has(group.sha256) ? 'chevronDown' : 'chevronRight'"
                      :size="13"
                    />
                    <span class="fi-hash-pill mono" :title="`SHA-256: ${group.sha256}`">
                      {{ group.sha256.slice(0, 12) }}
                    </span>
                    <span class="stat-pill blue">
                      {{ group.entries.length }} {{ tr('份副本', 'copies') }}
                    </span>
                    <span class="fi-dup-size mono">
                      {{ tr('单文件', 'Each') }}: {{ formatBytes(group.sizeBytes) }}
                    </span>
                    <span class="stat-pill amber fi-dup-waste">
                      {{ tr('可回收', 'Reclaim') }} {{ formatBytes(group.wastedBytes) }}
                    </span>
                  </button>

                  <div v-if="expandedHashes.has(group.sha256)" class="fi-dup-entries">
                    <div
                      v-for="entry in group.entries"
                      :key="`${entry.side}:${entry.fullPath}`"
                      class="fi-dup-row"
                    >
                      <span class="side-pill" :class="entry.side">
                        {{ entry.side === 'left' ? t('leftSide') : t('rightSide') }}
                      </span>
                      <span class="fi-entry-path mono" :title="entry.fullPath">
                        {{ entry.relPath }}
                      </span>
                      <span class="fi-entry-time mono">
                        {{ entry.modifiedMs ? formatTime(entry.modifiedMs) : '—' }}
                      </span>
                      <div class="fi-entry-actions">
                        <button
                          type="button"
                          class="btn sm ghost"
                          :title="tr('在对比列表中定位该文件', 'Jump to this file in folder view')"
                          @click="onJumpToRel(entry.relPath)"
                        >
                          {{ tr('定位', 'Locate') }}
                        </button>
                        <button
                          type="button"
                          class="btn sm danger"
                          :disabled="deletingKey !== null || isSideReadOnly(entry.side)"
                          :title="
                            isSideReadOnly(entry.side)
                              ? tr('压缩包内文件为只读，无法删除', 'Read-only archive entry cannot be deleted')
                              : tr('删除此重复副本', 'Delete this duplicate copy')
                          "
                          @click="onDeleteDuplicate(entry, group)"
                        >
                          <Icon name="trash" :size="11" />
                          {{ tr('删除', 'Delete') }}
                        </button>
                      </div>
                    </div>
                  </div>
                </div>
              </div>
            </template>
          </div>

          <!-- Tab 2: Size Breakdown -->
          <div v-else-if="activeTab === 'breakdown'" class="fi-pane" data-testid="fi-pane-breakdown">
            <div class="fi-side-compare">
              <div class="fi-side-compare-labels">
                <span>
                  <span class="side-pill left">{{ t('leftSide') }}</span>
                  <strong class="mono">{{ formatBytes(report.leftBytes) }}</strong>
                  <span class="fi-muted">({{ formatPercent(leftSharePercent) }})</span>
                </span>
                <span>
                  <span class="side-pill right">{{ t('rightSide') }}</span>
                  <strong class="mono">{{ formatBytes(report.rightBytes) }}</strong>
                  <span class="fi-muted">({{ formatPercent(rightSharePercent) }})</span>
                </span>
              </div>
              <div class="fi-split-bar" aria-hidden="true">
                <div class="fi-split-left" :style="{ width: `${leftSharePercent}%` }" />
                <div class="fi-split-right" :style="{ width: `${rightSharePercent}%` }" />
              </div>
            </div>

            <div class="fi-section">
              <div class="fi-section-title">{{ tr('按文件扩展名空间分布', 'Space Usage by File Extension') }}</div>
              <div v-if="report.extensionBreakdown.length === 0" class="fi-empty-inline">
                {{ tr('暂无可统计的文件扩展名数据', 'No file extension data available') }}
              </div>
              <div v-else class="fi-ext-chart">
                <div
                  v-for="(item, idx) in report.extensionBreakdown"
                  :key="item.extension + idx"
                  class="fi-ext-row"
                >
                  <span class="fi-ext-name mono" :title="formatExtLabel(item.extension)">
                    {{ formatExtLabel(item.extension) }}
                  </span>
                  <span class="fi-ext-count mono">
                    {{ item.fileCount }} {{ tr('个', 'files') }}
                  </span>
                  <div class="fi-ext-track">
                    <div
                      class="fi-ext-fill"
                      :style="{
                        width: `${Math.max(1.5, Math.min(100, item.percent))}%`,
                        background: barColor(idx),
                      }"
                    />
                  </div>
                  <span class="fi-ext-bytes mono">{{ formatBytes(item.totalBytes) }}</span>
                  <span class="fi-ext-pct mono">{{ formatPercent(item.percent) }}</span>
                </div>
              </div>
            </div>

            <div class="fi-section">
              <div class="fi-section-title">{{ tr('占用空间最大的目录排行', 'Top Largest Directories') }}</div>
              <div v-if="report.largestDirs.length === 0" class="fi-empty-inline">
                {{ tr('暂无子目录空间数据', 'No directory breakdown available') }}
              </div>
              <div v-else class="fi-table-wrap">
                <table class="fi-table">
                  <thead>
                    <tr>
                      <th style="width: 78px">{{ tr('侧别', 'Side') }}</th>
                      <th>{{ tr('目录相对路径', 'Directory Path') }}</th>
                      <th style="width: 82px; text-align: right">{{ tr('文件数', 'Files') }}</th>
                      <th style="width: 108px; text-align: right">{{ tr('占用大小', 'Total Size') }}</th>
                      <th style="width: 72px; text-align: right">{{ tr('占比', 'Share') }}</th>
                    </tr>
                  </thead>
                  <tbody>
                    <tr v-for="(dir, idx) in report.largestDirs" :key="`${dir.side}:${dir.relPath}:${idx}`">
                      <td>
                        <span class="side-pill" :class="dir.side">
                          {{ dir.side === 'left' ? t('leftSide') : t('rightSide') }}
                        </span>
                      </td>
                      <td class="mono fi-path-cell" :title="dir.relPath || '/'">
                        {{ dir.relPath || '/' }}
                      </td>
                      <td class="mono fi-num-cell">{{ dir.fileCount }}</td>
                      <td class="mono fi-num-cell">{{ formatBytes(dir.totalBytes) }}</td>
                      <td class="mono fi-num-cell">{{ shareOfTotal(dir.totalBytes) }}</td>
                    </tr>
                  </tbody>
                </table>
              </div>
            </div>
          </div>

          <!-- Tab 3: Largest Files -->
          <div v-else class="fi-pane" data-testid="fi-pane-largest">
            <div v-if="report.largestFiles.length === 0" class="fi-empty-box">
              <Icon name="file" :size="28" />
              <div class="fi-empty-title">{{ tr('暂无文件数据', 'No files found') }}</div>
            </div>
            <div v-else class="fi-table-wrap">
              <table class="fi-table">
                <thead>
                  <tr>
                    <th style="width: 48px; text-align: right">#</th>
                    <th style="width: 78px">{{ tr('侧别', 'Side') }}</th>
                    <th style="width: 112px; text-align: right">{{ tr('大小', 'Size') }}</th>
                    <th>{{ tr('相对路径', 'Relative Path') }}</th>
                    <th style="width: 76px; text-align: center">{{ tr('操作', 'Action') }}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="(file, idx) in report.largestFiles" :key="`${file.side}:${file.fullPath}`">
                    <td class="mono fi-num-cell fi-muted">{{ idx + 1 }}</td>
                    <td>
                      <span class="side-pill" :class="file.side">
                        {{ file.side === 'left' ? t('leftSide') : t('rightSide') }}
                      </span>
                    </td>
                    <td class="mono fi-num-cell">
                      <strong>{{ formatBytes(file.sizeBytes) }}</strong>
                    </td>
                    <td class="mono fi-path-cell" :title="file.fullPath">
                      {{ file.relPath }}
                    </td>
                    <td style="text-align: center">
                      <button
                        type="button"
                        class="btn sm ghost"
                        @click="onJumpToRel(file.relPath)"
                      >
                        {{ tr('定位', 'Locate') }}
                      </button>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.fi-overlay {
  position: fixed;
  inset: 0;
  z-index: 125;
  background: rgba(0, 0, 0, 0.56);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 12px;
  overscroll-behavior: contain;
}
.fi-card {
  width: min(920px, calc(100vw - 24px));
  max-height: min(84vh, calc(100vh - 24px));
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  min-width: 0;
}
.fi-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.fi-title-wrap {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  flex-wrap: wrap;
}
.fi-head-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
}
.fi-tabs {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 6px 14px 0;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
  overflow-x: auto;
}
.fi-tab {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 7px 12px;
  border: none;
  border-bottom: 2px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 12.2px;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  transition: color 0.12s ease, border-color 0.12s ease, background 0.12s ease;
}
.fi-tab:hover {
  color: var(--text-primary);
  background: var(--bg-hover);
  border-radius: 6px 6px 0 0;
}
.fi-tab.active {
  color: var(--accent-text);
  border-bottom-color: var(--accent);
  font-weight: 600;
}
.fi-tab-badge {
  padding: 1px 6px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  background: var(--bg-elevated);
  color: var(--text-secondary);
}
.fi-tab-badge.warn {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.fi-trunc-banner {
  padding: 6px 14px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  border-bottom: 1px solid var(--border);
  font-size: 11.8px;
  flex-shrink: 0;
}
.fi-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.fi-state {
  flex: 1;
  min-height: 220px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 10px;
  flex-wrap: wrap;
  color: var(--text-secondary);
  font-size: 12.5px;
}
.fi-error {
  color: var(--diff-red);
}
.fi-spinner {
  width: 15px;
  height: 15px;
  border-radius: 50%;
  border: 2px solid var(--accent);
  border-top-color: transparent;
  animation: fi-spin 0.8s linear infinite;
}
@keyframes fi-spin {
  to {
    transform: rotate(360deg);
  }
}
.fi-pane {
  display: flex;
  flex-direction: column;
  gap: 12px;
  min-width: 0;
}
.fi-summary-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 10px;
}
.fi-stat-card {
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.fi-stat-card.highlight {
  border-color: var(--diff-amber);
  background: var(--diff-amber-bg);
}
.fi-stat-label {
  font-size: 11.5px;
  color: var(--text-muted);
  font-weight: 500;
}
.fi-stat-value {
  font-size: 18px;
  font-weight: 700;
  color: var(--text-primary);
  font-variant-numeric: tabular-nums;
}
.fi-stat-card.highlight .fi-stat-value {
  color: var(--diff-amber);
}
.fi-subbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.fi-subbar-hint {
  font-size: 11.5px;
  color: var(--text-muted);
}
.fi-subbar-btns {
  display: inline-flex;
  gap: 4px;
}
.fi-dup-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.fi-dup-group {
  border: 1px solid var(--border);
  border-radius: 8px;
  overflow: hidden;
  background: var(--bg-panel);
}
.fi-dup-head {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  padding: 8px 10px;
  border: none;
  background: var(--bg-surface);
  color: var(--text-primary);
  font-family: inherit;
  font-size: 12px;
  text-align: left;
  cursor: pointer;
  transition: background 0.12s ease;
}
.fi-dup-head:hover {
  background: var(--bg-hover);
}
.fi-hash-pill {
  padding: 2px 7px;
  border-radius: 4px;
  background: var(--bg-elevated);
  border: 1px solid var(--border);
  color: var(--text-secondary);
  font-size: 11.2px;
}
.fi-dup-size {
  font-size: 11.5px;
  color: var(--text-secondary);
}
.fi-dup-waste {
  margin-left: auto;
}
.fi-dup-entries {
  display: flex;
  flex-direction: column;
  border-top: 1px solid var(--border-subtle);
}
.fi-dup-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 10px;
  border-bottom: 1px solid var(--border-subtle);
  font-size: 12px;
  min-width: 0;
}
.fi-dup-row:last-child {
  border-bottom: none;
}
.fi-dup-row:hover {
  background: var(--bg-hover);
}
.fi-entry-path {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-primary);
}
.fi-entry-time {
  font-size: 11px;
  color: var(--text-muted);
  white-space: nowrap;
  flex-shrink: 0;
}
.fi-entry-actions {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}
.fi-empty-box {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 36px 16px;
  border: 1px dashed var(--border);
  border-radius: 8px;
  color: var(--text-secondary);
  text-align: center;
}
.fi-empty-title {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--text-primary);
}
.fi-empty-sub {
  font-size: 11.8px;
  color: var(--text-muted);
}
.fi-empty-inline {
  font-size: 12px;
  color: var(--text-muted);
  padding: 12px 4px;
}
.fi-side-compare {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}
.fi-side-compare-labels {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 12px;
}
.fi-side-compare-labels > span {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.fi-split-bar {
  height: 8px;
  border-radius: 999px;
  overflow: hidden;
  display: flex;
  background: var(--bg-elevated);
}
.fi-split-left {
  background: var(--accent);
  height: 100%;
  transition: width 0.2s ease;
}
.fi-split-right {
  background: var(--diff-green);
  height: 100%;
  transition: width 0.2s ease;
}
.fi-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}
.fi-section-title {
  font-size: 12px;
  font-weight: 700;
  color: var(--text-secondary);
}
.fi-ext-chart {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}
.fi-ext-row {
  display: grid;
  grid-template-columns: minmax(72px, 110px) 74px minmax(80px, 1fr) 86px 52px;
  align-items: center;
  gap: 8px;
  font-size: 11.8px;
}
.fi-ext-name {
  font-weight: 600;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.fi-ext-count {
  color: var(--text-muted);
  text-align: right;
  white-space: nowrap;
}
.fi-ext-track {
  height: 10px;
  border-radius: 999px;
  background: var(--bg-elevated);
  overflow: hidden;
}
.fi-ext-fill {
  height: 100%;
  border-radius: 999px;
  transition: width 0.2s ease;
}
.fi-ext-bytes {
  text-align: right;
  color: var(--text-primary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.fi-ext-pct {
  text-align: right;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.fi-table-wrap {
  border: 1px solid var(--border);
  border-radius: 8px;
  overflow-x: auto;
  background: var(--bg-panel);
}
.fi-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
  table-layout: fixed;
}
.fi-table th {
  padding: 7px 10px;
  text-align: left;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  font-weight: 600;
  border-bottom: 1px solid var(--border);
  white-space: nowrap;
}
.fi-table td {
  padding: 6px 10px;
  border-bottom: 1px solid var(--border-subtle);
  vertical-align: middle;
}
.fi-table tbody tr:last-child td {
  border-bottom: none;
}
.fi-table tbody tr:hover {
  background: var(--bg-hover);
}
.fi-path-cell {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.fi-num-cell {
  text-align: right;
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}
.fi-muted {
  color: var(--text-muted);
}
.mono {
  font-family: var(--font-mono);
  font-size: 11.4px;
}
@media (max-width: 720px) {
  .fi-summary-grid {
    grid-template-columns: 1fr;
  }
  .fi-ext-row {
    grid-template-columns: 76px 56px 1fr 74px 46px;
    gap: 6px;
  }
  .fi-entry-time {
    display: none;
  }
}
</style>
