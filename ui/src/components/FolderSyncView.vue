<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { t } from '../i18n';
import { executeFolderSync, pickFolder, planFolderSync } from '../api/ipc';
import type {
  FolderCompareOptions,
  SyncActionItem,
  SyncExecutionReport,
  SyncPlan,
  SyncPreset,
} from '../api/types';
import { formatBytes } from '../utils/format';

const props = defineProps<{
  leftPath: string;
  rightPath: string;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
}>();

const leftInput = ref(props.leftPath);
const rightInput = ref(props.rightPath);
const preset = ref<SyncPreset>('updateLeftToRight');
const loading = ref(false);
const executing = ref(false);
const plan = ref<SyncPlan | null>(null);
const lastReport = ref<SyncExecutionReport | null>(null);

watch(
  () => [props.leftPath, props.rightPath],
  ([l, r]) => {
    let changed = false;
    const nextL = (l ?? '').trim();
    const nextR = (r ?? '').trim();
    if (nextL && nextL !== leftInput.value.trim()) {
      leftInput.value = nextL;
      changed = true;
    }
    if (nextR && nextR !== rightInput.value.trim()) {
      rightInput.value = nextR;
      changed = true;
    }
    if (changed && leftInput.value.trim() && rightInput.value.trim()) {
      void previewSync();
    }
  },
);

const defaultCompareOpts: FolderCompareOptions = {
  criteria: 'timestampSize',
  timestampToleranceSecs: 2,
  includeMasks: [],
  excludeMasks: ['.git', '.DS_Store', 'Thumbs.db'],
  ignoreEmptyDirs: false,
  followSymlinks: false,
  maxDepth: null,
  textRules: {
    ignoreCase: false,
    whitespace: 'exact',
    ignoreBlankLines: false,
    ignoreLineEndings: true,
    ignoreComments: false,
    unimportantRegexes: [],
    algorithm: 'myers',
    computeInline: false,
  },
};

async function previewSync() {
  const l = leftInput.value.trim();
  const r = rightInput.value.trim();
  if (!l || !r) return;
  emit('update-paths', l, r);
  loading.value = true;
  lastReport.value = null;
  try {
    plan.value = await planFolderSync(l, r, preset.value, defaultCompareOpts);
    emit('status', `同步预览已生成：待执行动作 ${plan.value.items.length} 项`);
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    loading.value = false;
  }
}

async function runSyncNow() {
  if (!plan.value) return;
  const enabledCount = plan.value.items.filter((i) => i.enabled).length;
  if (enabledCount === 0) {
    emit('notify', '没有勾选任何同步项', 'info');
    return;
  }
  const hasDeletes = plan.value.items.some(
    (i) => i.enabled && (i.action === 'deleteLeft' || i.action === 'deleteRight'),
  );
  if (hasDeletes) {
    const ok = window.confirm('本次镜像同步包含删除操作，确定继续执行吗？');
    if (!ok) return;
  }
  executing.value = true;
  try {
    lastReport.value = await executeFolderSync(
      plan.value.leftRoot,
      plan.value.rightRoot,
      plan.value.items,
    );
    emit(
      'notify',
      `同步完成：复制 ${lastReport.value.copiedFiles} 文件 (${formatBytes(lastReport.value.bytesTransferred)})，删除 ${lastReport.value.deletedItems} 项`,
      lastReport.value.errors.length ? 'error' : 'success',
    );
    await previewSync();
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    executing.value = false;
  }
}

async function browseSide(side: 'left' | 'right') {
  const dir = await pickFolder(side === 'left' ? '选择左侧目录' : '选择右侧目录');
  if (!dir) return;
  if (side === 'left') leftInput.value = dir;
  else rightInput.value = dir;
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) void previewSync();
}

function toggleAll(val: boolean) {
  if (!plan.value) return;
  for (const item of plan.value.items) {
    if (item.action !== 'conflict') item.enabled = val;
  }
}

const activeItemsCount = computed(() => plan.value?.items.filter((i) => i.enabled).length ?? 0);

function actionLabel(a: SyncActionItem['action']): string {
  switch (a) {
    case 'copyLeftToRight': return '复制到右侧 →';
    case 'copyRightToLeft': return '← 复制到左侧';
    case 'deleteLeft': return '删除左侧';
    case 'deleteRight': return '删除右侧';
    case 'conflict': return '冲突跳过';
    default: return '跳过';
  }
}

onMounted(() => {
  if (leftInput.value && rightInput.value) void previewSync();
});
</script>

<template>
  <div class="session-view">
    <div class="session-toolbar">
      <select v-model="preset" class="select" @change="previewSync">
        <option value="updateLeftToRight">{{ t('presetUpdateLR') }}</option>
        <option value="updateRightToLeft">{{ t('presetUpdateRL') }}</option>
        <option value="mirrorLeftToRight">{{ t('presetMirrorLR') }}</option>
        <option value="mirrorRightToLeft">{{ t('presetMirrorRL') }}</option>
        <option value="twoWayUpdate">{{ t('presetTwoWay') }}</option>
      </select>

      <button class="btn" :disabled="loading || !leftInput || !rightInput" @click="previewSync">
        <Icon name="refresh" :size="14" />
        {{ t('syncPreview') }}
      </button>

      <button
        class="btn primary"
        :disabled="executing || !plan || activeItemsCount === 0"
        @click="runSyncNow"
      >
        <Icon name="play" :size="13" />
        {{ t('syncNow') }} ({{ activeItemsCount }})
      </button>

      <div class="toolbar-sep" />
      <button class="btn sm" :disabled="!plan" @click="toggleAll(true)">全选</button>
      <button class="btn sm" :disabled="!plan" @click="toggleAll(false)">全不选</button>

      <div style="flex: 1" />
      <button class="btn sm" :disabled="!leftInput || !rightInput" @click="emit('save-session', leftInput, rightInput)">
        <Icon name="save" :size="13" />
        {{ t('saveSession') }}
      </button>
    </div>

    <div class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input v-model="leftInput" class="input mono" placeholder="左侧源目录..." @keydown.enter="previewSync" />
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <Icon name="folderSync" :size="16" />
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input v-model="rightInput" class="input mono" placeholder="右侧目标目录..." @keydown.enter="previewSync" />
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
    </div>

    <div v-if="plan" class="sync-summary">
      <span class="stat-pill green">L → R 复制: {{ plan.copyToRightCount }}</span>
      <span class="stat-pill blue">R → L 复制: {{ plan.copyToLeftCount }}</span>
      <span class="stat-pill red">删除左侧: {{ plan.deleteLeftCount }}</span>
      <span class="stat-pill red">删除右侧: {{ plan.deleteRightCount }}</span>
      <span v-if="plan.conflictCount" class="stat-pill amber">冲突: {{ plan.conflictCount }}</span>
      <span class="stat-pill">预计传输: {{ formatBytes(plan.totalTransferBytes) }}</span>
      <span v-if="lastReport" class="stat-pill green" style="margin-left: auto">
        上次执行：复制 {{ lastReport.copiedFiles }} / 删除 {{ lastReport.deletedItems }} / 错误 {{ lastReport.errors.length }}
      </span>
    </div>

    <div v-if="plan && plan.items.length > 0" class="sync-table-wrap">
      <table class="sync-table">
        <thead>
          <tr>
            <th style="width: 44px; text-align: center">执行</th>
            <th style="width: 38%">相对路径</th>
            <th style="width: 15%">同步动作</th>
            <th style="width: 11%; text-align: right">大小</th>
            <th>原因说明</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="item in plan.items" :key="item.relPath + item.action">
            <td style="text-align: center">
              <input
                v-model="item.enabled"
                type="checkbox"
                :disabled="item.action === 'conflict'"
              />
            </td>
            <td class="mono">{{ item.relPath }}</td>
            <td>
              <span class="act-badge" :class="item.action">{{ actionLabel(item.action) }}</span>
            </td>
            <td class="mono" style="text-align: right">{{ item.isDir ? 'DIR' : formatBytes(item.size) }}</td>
            <td style="color: var(--text-secondary)">{{ item.reason }}</td>
          </tr>
        </tbody>
      </table>
    </div>

    <div v-else-if="plan && plan.items.length === 0" class="empty-state">
      <Icon name="check" :size="40" style="color: var(--diff-green)" />
      <div style="font-size: 14px; font-weight: 600">两侧目录已满足当前同步策略，无需执行任何文件变更</div>
    </div>

    <div v-else class="empty-state">
      <Icon name="folderSync" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('folderSync') }}</div>
      <div>选择左侧与右侧目录后，点击「{{ t('syncPreview') }}」查看安全预演清单</div>
    </div>
  </div>
</template>

<style scoped>
.sync-summary {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.sync-table-wrap {
  flex: 1;
  overflow: auto;
}
.sync-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12.2px;
}
.sync-table th {
  position: sticky;
  top: 0;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  padding: 7px 10px;
  text-align: left;
  border-bottom: 1px solid var(--border);
}
.sync-table td {
  padding: 6px 10px;
  border-bottom: 1px solid var(--border-subtle);
}
.sync-table tr:hover {
  background: var(--bg-hover);
}
.mono {
  font-family: var(--font-mono);
  font-size: 11.6px;
}
.act-badge {
  display: inline-block;
  padding: 2px 8px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 600;
}
.act-badge.copyLeftToRight {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.act-badge.copyRightToLeft {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.act-badge.deleteLeft,
.act-badge.deleteRight {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.act-badge.conflict {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
</style>
