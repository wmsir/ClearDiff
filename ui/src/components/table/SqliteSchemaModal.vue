<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import { compareSqliteSchemas, saveExportReport, writeClipboardText } from '../../api/ipc';
import type { SqliteSchemaDiffItem, SqliteSchemaDiffKind, SqliteSchemaDiffResult } from '../../api/types';

const props = defineProps<{
  open: boolean;
  leftPath: string;
  rightPath: string;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const titleId = useId();
const loading = ref(false);
const error = ref<string | null>(null);
const schemaResult = shallowRef<SqliteSchemaDiffResult | null>(null);
const activeTab = ref<'objects' | 'migration'>('objects');
const statusFilter = ref<'all' | 'diffs' | SqliteSchemaDiffKind>('all');
const typeFilter = ref<'all' | 'table' | 'view' | 'index' | 'trigger'>('all');
const searchText = ref('');
const selectedKey = ref<string>('');
const migrationDir = ref<'lr' | 'rl'>('lr');
const savingSql = ref(false);

let loadSeq = 0;

function itemKey(item: SqliteSchemaDiffItem): string {
  return `${item.objType.toLowerCase()}::${item.name}`;
}

function normalizedType(objType: string): 'table' | 'view' | 'index' | 'trigger' {
  const low = (objType || '').toLowerCase();
  if (low === 'view') return 'view';
  if (low === 'index') return 'index';
  if (low === 'trigger') return 'trigger';
  return 'table';
}

function typeBadgeLabel(objType: string): string {
  return (objType || 'TABLE').toUpperCase();
}

function statusLabel(status: SqliteSchemaDiffKind): string {
  if (status === 'equal') return tr('相同', 'Equal');
  if (status === 'modified') return tr('已修改', 'Modified');
  if (status === 'leftOnly') return tr('仅左侧', 'Left Only');
  return tr('仅右侧', 'Right Only');
}

async function loadSchemaDiff() {
  const l = props.leftPath.trim();
  const r = props.rightPath.trim();
  if (!l || !r) {
    schemaResult.value = null;
    error.value = tr('请先选择左侧与右侧数据库文件', 'Please select both Left and Right database files first');
    return;
  }
  const seq = ++loadSeq;
  loading.value = true;
  error.value = null;
  try {
    const res = await compareSqliteSchemas(l, r);
    if (seq !== loadSeq) return;
    schemaResult.value = res;
    if (res.items.length > 0) {
      const firstDiff = res.items.find((it) => it.status !== 'equal') ?? res.items[0];
      selectedKey.value = itemKey(firstDiff);
    } else {
      selectedKey.value = '';
    }
  } catch (err) {
    if (seq !== loadSeq) return;
    schemaResult.value = null;
    error.value = String(err);
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

watch(
  () => [props.open, props.leftPath, props.rightPath] as const,
  ([isOpen]) => {
    if (isOpen) {
      void loadSchemaDiff();
    }
  },
  { immediate: true },
);

const filteredItems = computed<SqliteSchemaDiffItem[]>(() => {
  const res = schemaResult.value;
  if (!res) return [];
  const q = searchText.value.trim().toLowerCase();
  return res.items.filter((item) => {
    if (statusFilter.value === 'diffs' && item.status === 'equal') return false;
    if (
      statusFilter.value !== 'all' &&
      statusFilter.value !== 'diffs' &&
      item.status !== statusFilter.value
    ) {
      return false;
    }
    if (typeFilter.value !== 'all' && normalizedType(item.objType) !== typeFilter.value) {
      return false;
    }
    if (q) {
      const hay = `${item.name} ${item.tblName} ${item.objType}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });
});

const selectedItem = computed<SqliteSchemaDiffItem | null>(() => {
  const list = filteredItems.value;
  if (list.length === 0) return null;
  const hit = list.find((it) => itemKey(it) === selectedKey.value);
  return hit ?? list[0];
});

const activeMigrationSql = computed<string>(() => {
  const res = schemaResult.value;
  if (!res) return '';
  return migrationDir.value === 'lr' ? res.migrationSqlLr : res.migrationSqlRl;
});

async function copyTextSafe(text: string, label: string) {
  if (!text) return;
  try {
    await writeClipboardText(text);
    emit('notify', tr('已复制到剪贴板：', 'Copied to clipboard: ') + label, 'success');
  } catch {
    try {
      await navigator.clipboard.writeText(text);
      emit('notify', tr('已复制到剪贴板：', 'Copied to clipboard: ') + label, 'success');
    } catch (err) {
      emit('notify', String(err), 'error');
    }
  }
}

async function copyMigrationSql() {
  const sql = activeMigrationSql.value;
  if (!sql.trim()) {
    emit('notify', tr('当前方向没有需要执行的迁移 SQL', 'No migration SQL generated for this direction'), 'info');
    return;
  }
  await copyTextSafe(
    sql,
    migrationDir.value === 'lr' ? tr('迁移 SQL (左 → 右)', 'Migration SQL (Left → Right)') : tr('迁移 SQL (右 → 左)', 'Migration SQL (Right → Left)'),
  );
}

async function saveMigrationSql() {
  const sql = activeMigrationSql.value;
  if (!sql.trim() || savingSql.value) return;
  savingSql.value = true;
  try {
    const dirTag = migrationDir.value === 'lr' ? 'left-to-right' : 'right-to-left';
    const saved = await saveExportReport(
      `schema-migration-${dirTag}-${Date.now()}.sql`,
      sql,
      'SQL Script',
      ['sql'],
    );
    if (saved) {
      emit('notify', tr('已保存迁移 SQL：', 'Saved migration SQL: ') + saved, 'success');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    savingSql.value = false;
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
    class="ssm-overlay"
    role="dialog"
    aria-modal="true"
    :aria-labelledby="titleId"
    data-testid="sqlite-schema-modal"
    @click.self="emit('close')"
  >
    <div class="ssm-card modal-card">
      <div class="ssm-head">
        <Icon name="tableCompare" :size="15" />
        <strong :id="titleId">{{ tr('库结构 DDL 对比与迁移 SQL', 'Schema DDL Diff & Migration SQL') }}</strong>
        <div class="ssm-tabs" role="tablist" :aria-label="tr('结构对比视图切换', 'Schema diff views')">
          <button
            type="button"
            role="tab"
            class="btn xs"
            :class="{ active: activeTab === 'objects' }"
            :aria-selected="activeTab === 'objects'"
            data-testid="tab-sqlite-schema-objects"
            @click="activeTab = 'objects'"
          >
            {{ tr('对象结构对比', 'Schema Objects') }}
          </button>
          <button
            type="button"
            role="tab"
            class="btn xs"
            :class="{ active: activeTab === 'migration' }"
            :aria-selected="activeTab === 'migration'"
            data-testid="tab-sqlite-migration-sql"
            @click="activeTab = 'migration'"
          >
            {{ tr('迁移 SQL', 'Migration SQL') }}
          </button>
        </div>
        <div style="flex: 1" />
        <button
          type="button"
          class="btn xs"
          :disabled="loading"
          :title="tr('重新读取库结构', 'Reload schema diff')"
          @click="loadSchemaDiff"
        >
          <Icon name="refresh" :size="12" /> {{ tr('刷新', 'Refresh') }}
        </button>
        <button
          type="button"
          class="btn xs ghost"
          data-testid="btn-sqlite-schema-close"
          :aria-label="t('close')"
          @click="emit('close')"
        >
          ×
        </button>
      </div>

      <div class="ssm-paths mono">
        <span class="ssm-path-item"><span class="side-pill left">L</span> {{ leftPath }}</span>
        <span class="ssm-path-item"><span class="side-pill right">R</span> {{ rightPath }}</span>
      </div>

      <div v-if="schemaResult" class="ssm-summary" data-testid="sqlite-schema-summary">
        <span class="stat-pill green" data-testid="sqlite-pill-equal">
          {{ tr('相同', 'Equal') }}: {{ schemaResult.equalCount }}
        </span>
        <span class="stat-pill amber" data-testid="sqlite-pill-modified">
          {{ tr('已修改', 'Modified') }}: {{ schemaResult.modifiedCount }}
        </span>
        <span class="stat-pill purple" data-testid="sqlite-pill-left-only">
          {{ tr('仅左侧', 'Left Only') }}: {{ schemaResult.leftOnlyCount }}
        </span>
        <span class="stat-pill blue" data-testid="sqlite-pill-right-only">
          {{ tr('仅右侧', 'Right Only') }}: {{ schemaResult.rightOnlyCount }}
        </span>
        <span class="stat-pill">
          {{ tr('对象总数', 'Total Objects') }}: {{ schemaResult.items.length }}
        </span>
      </div>

      <div v-if="loading" class="ssm-empty">
        {{ tr('正在解析左右数据库 DDL 结构...', 'Analyzing database DDL schema objects...') }}
      </div>
      <div v-else-if="error" class="ssm-empty ssm-error" data-testid="sqlite-schema-error">
        {{ error }}
      </div>
      <template v-else-if="schemaResult">
        <!-- Tab 1: Schema Objects & Side-by-Side DDL -->
        <div v-if="activeTab === 'objects'" class="ssm-objects-pane">
          <div class="ssm-filter-bar">
            <div class="ssm-filter-group">
              <button
                type="button"
                class="btn xs"
                :class="{ active: statusFilter === 'all' }"
                @click="statusFilter = 'all'"
              >
                {{ tr('全部', 'All') }}
              </button>
              <button
                type="button"
                class="btn xs"
                :class="{ active: statusFilter === 'diffs' }"
                @click="statusFilter = 'diffs'"
              >
                {{ tr('仅差异', 'Diffs Only') }}
              </button>
              <button
                type="button"
                class="btn xs"
                :class="{ active: statusFilter === 'modified' }"
                @click="statusFilter = 'modified'"
              >
                {{ tr('已修改', 'Modified') }}
              </button>
              <button
                type="button"
                class="btn xs"
                :class="{ active: statusFilter === 'leftOnly' }"
                @click="statusFilter = 'leftOnly'"
              >
                {{ tr('仅左侧', 'Left Only') }}
              </button>
              <button
                type="button"
                class="btn xs"
                :class="{ active: statusFilter === 'rightOnly' }"
                @click="statusFilter = 'rightOnly'"
              >
                {{ tr('仅右侧', 'Right Only') }}
              </button>
              <button
                type="button"
                class="btn xs"
                :class="{ active: statusFilter === 'equal' }"
                @click="statusFilter = 'equal'"
              >
                {{ tr('相同', 'Equal') }}
              </button>
            </div>
            <select
              v-model="typeFilter"
              class="select ssm-type-select"
              data-testid="select-sqlite-obj-type"
              :aria-label="tr('按对象类型筛选', 'Filter by object type')"
            >
              <option value="all">{{ tr('全部类型', 'All Types') }}</option>
              <option value="table">TABLE</option>
              <option value="view">VIEW</option>
              <option value="index">INDEX</option>
              <option value="trigger">TRIGGER</option>
            </select>
            <input
              v-model="searchText"
              type="text"
              class="input ssm-search-in"
              data-testid="input-sqlite-obj-search"
              :placeholder="tr('筛选对象名或表名...', 'Filter object or table name...')"
            />
          </div>

          <div class="ssm-split">
            <div class="ssm-list" data-testid="sqlite-schema-object-list">
              <div v-if="filteredItems.length === 0" class="ssm-list-empty">
                {{ tr('没有匹配的库结构对象', 'No matching schema objects') }}
              </div>
              <button
                v-for="item in filteredItems"
                :key="itemKey(item)"
                type="button"
                class="ssm-obj-item"
                :class="{ active: selectedItem && itemKey(selectedItem) === itemKey(item) }"
                :data-testid="`sqlite-obj-${item.name}`"
                @click="selectedKey = itemKey(item)"
              >
                <div class="ssm-obj-top">
                  <span class="ssm-type-badge" :class="`type-${normalizedType(item.objType)}`">
                    {{ typeBadgeLabel(item.objType) }}
                  </span>
                  <span class="ssm-obj-name mono" :title="item.name">{{ item.name }}</span>
                  <span class="ssm-st-pill" :class="`st-${item.status}`">
                    {{ statusLabel(item.status) }}
                  </span>
                </div>
                <div v-if="item.tblName && item.tblName !== item.name" class="ssm-obj-tbl mono">
                  → {{ item.tblName }}
                </div>
                <div
                  v-if="item.addedColumns.length > 0 || item.removedColumns.length > 0"
                  class="ssm-col-deltas"
                >
                  <span v-for="col in item.addedColumns" :key="`add-${col}`" class="ssm-col-chip added mono">
                    +{{ col }}
                  </span>
                  <span v-for="col in item.removedColumns" :key="`rem-${col}`" class="ssm-col-chip removed mono">
                    -{{ col }}
                  </span>
                </div>
              </button>
            </div>

            <div class="ssm-detail">
              <template v-if="selectedItem">
                <div class="ssm-detail-head">
                  <span class="ssm-type-badge" :class="`type-${normalizedType(selectedItem.objType)}`">
                    {{ typeBadgeLabel(selectedItem.objType) }}
                  </span>
                  <strong class="mono">{{ selectedItem.name }}</strong>
                  <span v-if="selectedItem.tblName && selectedItem.tblName !== selectedItem.name" class="ssm-detail-tbl mono">
                    ({{ tr('所属表', 'Table') }}: {{ selectedItem.tblName }})
                  </span>
                  <span class="ssm-st-pill" :class="`st-${selectedItem.status}`">
                    {{ statusLabel(selectedItem.status) }}
                  </span>
                </div>

                <div
                  v-if="selectedItem.addedColumns.length > 0 || selectedItem.removedColumns.length > 0"
                  class="ssm-detail-cols"
                >
                  <span v-if="selectedItem.addedColumns.length > 0" class="ssm-detail-col-group">
                    <span class="ssm-col-group-lbl">{{ tr('右侧新增列', 'Added Columns') }}:</span>
                    <span v-for="c in selectedItem.addedColumns" :key="`da-${c}`" class="ssm-col-chip added mono">+{{ c }}</span>
                  </span>
                  <span v-if="selectedItem.removedColumns.length > 0" class="ssm-detail-col-group">
                    <span class="ssm-col-group-lbl">{{ tr('右侧移除列', 'Removed Columns') }}:</span>
                    <span v-for="c in selectedItem.removedColumns" :key="`dr-${c}`" class="ssm-col-chip removed mono">-{{ c }}</span>
                  </span>
                </div>

                <div class="ssm-ddl-grid" data-testid="sqlite-ddl-preview">
                  <div class="ssm-ddl-col">
                    <div class="ssm-ddl-col-head">
                      <span class="side-pill left">{{ tr('左侧 DDL', 'Left DDL') }}</span>
                      <button
                        v-if="selectedItem.leftSql"
                        type="button"
                        class="btn xs ghost"
                        @click="copyTextSafe(selectedItem.leftSql, selectedItem.name + ' (L)')"
                      >
                        <Icon name="copy" :size="11" /> {{ tr('复制', 'Copy') }}
                      </button>
                    </div>
                    <pre class="ssm-sql-pre selectable mono">{{ selectedItem.leftSql || tr('（左侧不存在此对象）', '(Object not present on Left)') }}</pre>
                  </div>
                  <div class="ssm-ddl-col">
                    <div class="ssm-ddl-col-head">
                      <span class="side-pill right">{{ tr('右侧 DDL', 'Right DDL') }}</span>
                      <button
                        v-if="selectedItem.rightSql"
                        type="button"
                        class="btn xs ghost"
                        @click="copyTextSafe(selectedItem.rightSql, selectedItem.name + ' (R)')"
                      >
                        <Icon name="copy" :size="11" /> {{ tr('复制', 'Copy') }}
                      </button>
                    </div>
                    <pre class="ssm-sql-pre selectable mono">{{ selectedItem.rightSql || tr('（右侧不存在此对象）', '(Object not present on Right)') }}</pre>
                  </div>
                </div>
              </template>
              <div v-else class="ssm-empty">
                {{ tr('请在左侧列表选择一个结构对象查看 DDL 对比', 'Select a schema object on the left to inspect its DDL') }}
              </div>
            </div>
          </div>
        </div>

        <!-- Tab 2: Migration SQL -->
        <div v-else class="ssm-migration-pane" data-testid="sqlite-migration-pane">
          <div class="ssm-mig-toolbar">
            <div class="ssm-mig-dir-group" role="tablist" :aria-label="tr('迁移方向', 'Migration Direction')">
              <button
                type="button"
                role="tab"
                class="btn sm"
                :class="{ active: migrationDir === 'lr' }"
                :aria-selected="migrationDir === 'lr'"
                data-testid="btn-sqlite-mig-lr"
                @click="migrationDir = 'lr'"
              >
                {{ tr('左库 → 右库 (Left → Right)', 'Left → Right') }}
              </button>
              <button
                type="button"
                role="tab"
                class="btn sm"
                :class="{ active: migrationDir === 'rl' }"
                :aria-selected="migrationDir === 'rl'"
                data-testid="btn-sqlite-mig-rl"
                @click="migrationDir = 'rl'"
              >
                {{ tr('右库 → 左库 (Right → Left)', 'Right → Left') }}
              </button>
            </div>
            <div style="flex: 1" />
            <button
              type="button"
              class="btn sm"
              data-testid="btn-sqlite-mig-copy"
              :disabled="!activeMigrationSql.trim()"
              @click="copyMigrationSql"
            >
              <Icon name="copy" :size="12" /> {{ tr('复制 SQL', 'Copy SQL') }}
            </button>
            <button
              type="button"
              class="btn sm primary"
              data-testid="btn-sqlite-mig-save"
              :disabled="!activeMigrationSql.trim() || savingSql"
              @click="saveMigrationSql"
            >
              <Icon name="save" :size="12" /> {{ tr('保存 .sql', 'Save .sql') }}
            </button>
          </div>
          <pre
            class="ssm-mig-pre selectable mono"
            data-testid="sqlite-migration-sql-code"
          >{{ activeMigrationSql.trim() || tr('-- 两个数据库结构完全一致，无需执行迁移语句。', '-- Database schemas are identical; no migration SQL needed.') }}</pre>
        </div>
      </template>
    </div>
  </div>
</template>

<style scoped>
.ssm-overlay {
  position: fixed;
  inset: 0;
  z-index: 1200;
  background: rgba(15, 23, 42, 0.56);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
  overscroll-behavior: contain;
}
.ssm-card {
  width: min(940px, 95vw);
  max-width: 940px;
  height: min(680px, 84vh);
  max-height: 84vh;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  overscroll-behavior: contain;
}
.ssm-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.ssm-tabs {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  margin-inline-start: 6px;
}
.ssm-paths {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 5px 14px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11px;
  color: var(--text-secondary);
  flex-wrap: wrap;
}
.ssm-path-item {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  max-width: 48%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ssm-summary {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 14px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.ssm-empty {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  text-align: center;
  color: var(--text-secondary);
  font-size: 12.5px;
}
.ssm-error {
  color: var(--diff-red);
}
.ssm-objects-pane {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.ssm-filter-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.ssm-filter-group {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
}
.ssm-type-select {
  height: 24px;
  font-size: 11.5px;
  padding: 0 6px;
}
.ssm-search-in {
  margin-inline-start: auto;
  width: 210px;
  height: 24px;
  font-size: 11.5px;
  padding: 0 8px;
}
.ssm-split {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: minmax(250px, 310px) minmax(0, 1fr);
}
@media (max-width: 760px) {
  .ssm-split {
    grid-template-columns: 1fr;
    grid-template-rows: 200px minmax(0, 1fr);
  }
}
.ssm-list {
  border-inline-end: 1px solid var(--border);
  overflow: auto;
  background: var(--bg-surface);
  padding: 6px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.ssm-list-empty {
  padding: 20px 10px;
  text-align: center;
  color: var(--text-muted);
  font-size: 12px;
}
.ssm-obj-item {
  width: 100%;
  text-align: left;
  border: 1px solid var(--border-subtle);
  background: var(--bg-panel);
  color: var(--text-primary);
  border-radius: 6px;
  padding: 6px 8px;
  cursor: pointer;
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-family: inherit;
}
.ssm-obj-item:hover {
  border-color: var(--accent);
}
.ssm-obj-item.active {
  border-color: var(--accent);
  background: var(--accent-soft);
}
.ssm-obj-top {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.ssm-obj-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
  font-weight: 600;
}
.ssm-obj-tbl {
  font-size: 10.5px;
  color: var(--text-muted);
  padding-inline-start: 2px;
}
.ssm-type-badge {
  flex: none;
  font-size: 10px;
  font-weight: 700;
  padding: 1px 5px;
  border-radius: 4px;
  letter-spacing: 0.02em;
}
.ssm-type-badge.type-table {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.ssm-type-badge.type-view {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.ssm-type-badge.type-index {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.ssm-type-badge.type-trigger {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.ssm-st-pill {
  flex: none;
  font-size: 10.5px;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 9px;
}
.ssm-st-pill.st-equal {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.ssm-st-pill.st-modified {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.ssm-st-pill.st-leftOnly {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.ssm-st-pill.st-rightOnly {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.ssm-col-deltas {
  display: flex;
  flex-wrap: wrap;
  gap: 3px;
}
.ssm-col-chip {
  font-size: 10.5px;
  font-weight: 600;
  padding: 0 5px;
  border-radius: 4px;
}
.ssm-col-chip.added {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.ssm-col-chip.removed {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.ssm-detail {
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  padding: 10px 12px;
  gap: 8px;
  overflow: auto;
}
.ssm-detail-head {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 12.5px;
}
.ssm-detail-tbl {
  font-size: 11px;
  color: var(--text-muted);
}
.ssm-detail-cols {
  display: flex;
  flex-wrap: wrap;
  gap: 8px 14px;
  padding: 6px 8px;
  border-radius: 6px;
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
  font-size: 11px;
}
.ssm-detail-col-group {
  display: inline-flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px;
}
.ssm-col-group-lbl {
  color: var(--text-secondary);
  font-weight: 600;
}
.ssm-ddl-grid {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
}
@media (max-width: 680px) {
  .ssm-ddl-grid {
    grid-template-columns: 1fr;
  }
}
.ssm-ddl-col {
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  border: 1px solid var(--border);
  border-radius: 6px;
  overflow: hidden;
  background: var(--bg-surface);
}
.ssm-ddl-col-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  padding: 5px 8px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
}
.ssm-sql-pre {
  margin: 0;
  flex: 1;
  min-height: 160px;
  padding: 10px;
  overflow: auto;
  font-size: 11.5px;
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-word;
  color: var(--text-primary);
  background: var(--bg-panel);
}
.ssm-migration-pane {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  padding: 10px 14px 14px;
  gap: 8px;
}
.ssm-mig-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.ssm-mig-dir-group {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.ssm-mig-pre {
  margin: 0;
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 12px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  color: var(--text-primary);
  font-size: 12px;
  line-height: 1.55;
  white-space: pre-wrap;
  word-break: break-word;
}
</style>
