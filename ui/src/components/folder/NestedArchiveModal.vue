<script setup lang="ts">
import { useId } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import type { NestedArchiveEntry } from '../../api/types';
import { formatBytes, formatTime } from '../../utils/format';

export interface NestedArchiveModalState {
  stack: Array<{ label: string; virtualPath: string }>;
  entries: NestedArchiveEntry[];
  loading: boolean;
  error: string | null;
}

const titleId = useId();

defineProps<{
  modal: NestedArchiveModalState | null;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'navigate', index: number): void;
  (e: 'open-entry', item: NestedArchiveEntry): void;
}>();
</script>

<template>
  <div
    v-if="modal"
    class="fc-nested-overlay"
    role="dialog"
    aria-modal="true"
    :aria-labelledby="titleId"
    data-testid="nested-archive-modal"
    @click.self="emit('close')"
  >
    <div class="fc-nested-card">
      <div class="fc-nested-head">
        <Icon name="archive" :size="15" />
        <strong :id="titleId">{{ tr('嵌套压缩包浏览', 'Nested Archive Inspector') }}</strong>
        <nav class="fc-nested-crumbs" :aria-label="tr('压缩包路径导航', 'Archive path breadcrumb')">
          <button
            v-for="(crumb, idx) in modal.stack"
            :key="crumb.virtualPath + idx"
            type="button"
            class="btn xs ghost"
            @click="emit('navigate', idx)"
          >
            {{ idx > 0 ? '› ' : '' }}{{ crumb.label }}
          </button>
        </nav>
        <div style="flex: 1" />
        <button type="button" class="btn xs ghost" :aria-label="t('close')" @click="emit('close')">
          ×
        </button>
      </div>
      <div class="fc-nested-body">
        <div v-if="modal.loading" class="fc-nested-empty">
          {{ tr('正在读取压缩包内容...', 'Reading nested archive entries...') }}
        </div>
        <div v-else-if="modal.error" class="fc-nested-empty fc-nested-error">
          {{ modal.error }}
        </div>
        <div v-else-if="modal.entries.length === 0" class="fc-nested-empty">
          {{ tr('压缩包为空', 'Archive is empty') }}
        </div>
        <table v-else class="fc-nested-table">
          <thead>
            <tr>
              <th>{{ tr('条目路径', 'Entry Path') }}</th>
              <th style="width: 90px; text-align: right">{{ tr('大小', 'Size') }}</th>
              <th style="width: 140px">{{ tr('修改时间', 'Modified') }}</th>
              <th style="width: 100px; text-align: center">{{ tr('操作', 'Action') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="item in modal.entries" :key="item.fullVirtualPath">
              <td class="mono">
                <Icon
                  :name="item.isDir ? 'folder' : item.isNestedArchive ? 'archive' : 'file'"
                  :size="13"
                />
                {{ item.relPath }}
              </td>
              <td class="mono" style="text-align: right">
                {{ item.isDir ? 'DIR' : formatBytes(item.size) }}
              </td>
              <td class="mono">{{ item.modifiedMs ? formatTime(item.modifiedMs) : '—' }}</td>
              <td style="text-align: center">
                <button
                  v-if="!item.isDir"
                  type="button"
                  class="btn xs"
                  @click="emit('open-entry', item)"
                >
                  {{ item.isNestedArchive ? tr('展开', 'Inspect') : tr('打开', 'Open') }}
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>
  </div>
</template>

<style scoped>
.fc-nested-overlay {
  position: fixed;
  inset: 0;
  z-index: 120;
  background: rgba(0, 0, 0, 0.55);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
  overscroll-behavior: contain;
}
.fc-nested-card {
  width: min(820px, 94vw);
  max-height: 82vh;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  overscroll-behavior: contain;
}
.fc-nested-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
}
.fc-nested-crumbs {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex-wrap: wrap;
  min-width: 0;
}
.fc-nested-body {
  overflow: auto;
  padding: 10px 14px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.fc-nested-empty {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 10px;
  flex-wrap: wrap;
  font-size: 12.5px;
  color: var(--text-secondary);
  padding: 20px 12px;
}
.fc-nested-error {
  color: var(--diff-red);
}
.fc-nested-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
}
.fc-nested-table th,
.fc-nested-table td {
  text-align: left;
  padding: 5px 8px;
  border-bottom: 1px solid var(--border-subtle);
  word-break: break-all;
}
</style>
