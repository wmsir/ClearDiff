<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { t } from '../i18n';
import {
  compareFolders,
  copyPath,
  deletePath,
  detectSessionKind,
  exportFolderDiffHtml,
  pickFolder,
  revealInExplorer,
  saveExportReport,
  touchPath,
} from '../api/ipc';
import type {
  CompareCriteria,
  FolderCompareOptions,
  FolderCompareResult,
  FolderEntryNode,
  SessionKind,
} from '../api/types';
import { basename, formatBytes, formatTime } from '../utils/format';

const props = defineProps<{
  leftPath: string;
  rightPath: string;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'open-tab', kind: SessionKind, left: string, right: string, title?: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
}>();

const leftInput = ref(props.leftPath);
const rightInput = ref(props.rightPath);
const loading = ref(false);
const result = ref<FolderCompareResult | null>(null);
const filterMode = ref<'all' | 'diffs' | 'same' | 'leftOrphan' | 'rightOrphan' | 'newer'>('all');
const criteria = ref<CompareCriteria>('timestampSize');
const maskInput = ref('');
const ignoreEmptyDirs = ref(false);
const collapsedDirs = ref<Set<string>>(new Set());
const selectedRels = ref<Set<string>>(new Set());
const activeRel = ref<string | null>(null);
const ctxMenu = ref<{ x: number; y: number; entry: FolderEntryNode } | null>(null);

watch(
  () => [props.leftPath, props.rightPath],
  ([l, r]) => {
    if (l && l !== leftInput.value) leftInput.value = l;
    if (r && r !== rightInput.value) rightInput.value = r;
  },
);

function parseMasks(raw: string): { include: string[]; exclude: string[] } {
  const include: string[] = [];
  const exclude: string[] = ['.git', '.DS_Store', 'Thumbs.db'];
  for (const token of raw.split(/[;,]+/)) {
    const s = token.trim();
    if (!s) continue;
    if (s.startsWith('-')) {
      const ex = s.slice(1).trim();
      if (ex) exclude.push(ex);
    } else {
      include.push(s);
    }
  }
  return { include, exclude };
}

async function runCompare() {
  const l = leftInput.value.trim();
  const r = rightInput.value.trim();
  if (!l || !r) return;
  emit('update-paths', l, r);
  loading.value = true;
  emit('status', '正在对比文件夹...');
  try {
    const { include, exclude } = parseMasks(maskInput.value);
    const opts: FolderCompareOptions = {
      criteria: criteria.value,
      timestampToleranceSecs: 2,
      includeMasks: include,
      excludeMasks: exclude,
      ignoreEmptyDirs: ignoreEmptyDirs.value,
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
    result.value = await compareFolders(l, r, opts);
    selectedRels.value.clear();
    const s = result.value.stats;
    emit(
      'status',
      `对比完成 (${s.elapsedMs}ms) · 共 ${s.totalItems} 文件 · 差异 ${s.diffFiles + s.leftNewerFiles + s.rightNewerFiles} · 仅左 ${s.leftOrphanFiles} · 仅右 ${s.rightOrphanFiles}`,
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    loading.value = false;
  }
}

async function browseSide(side: 'left' | 'right') {
  const dir = await pickFolder(side === 'left' ? '选择左侧文件夹' : '选择右侧文件夹');
  if (!dir) return;
  if (side === 'left') leftInput.value = dir;
  else rightInput.value = dir;
  if (leftInput.value && rightInput.value) void runCompare();
}

function swapSides() {
  const tmp = leftInput.value;
  leftInput.value = rightInput.value;
  rightInput.value = tmp;
  if (leftInput.value && rightInput.value) void runCompare();
}

function toggleDir(rel: string) {
  const next = new Set(collapsedDirs.value);
  if (next.has(rel)) next.delete(rel);
  else next.add(rel);
  collapsedDirs.value = next;
}

function expandAll() {
  collapsedDirs.value = new Set();
}

function collapseAll() {
  if (!result.value) return;
  const dirs = new Set<string>();
  for (const e of result.value.entries) {
    if (e.isDir) dirs.add(e.relPath);
  }
  collapsedDirs.value = dirs;
}

const visibleEntries = computed<FolderEntryNode[]>(() => {
  if (!result.value) return [];
  const collapsed = collapsedDirs.value;
  const fm = filterMode.value;

  return result.value.entries.filter((e) => {
    // Check if any ancestor directory is collapsed
    let p = e.parentRel;
    while (p) {
      if (collapsed.has(p)) return false;
      const idx = p.lastIndexOf('/');
      p = idx >= 0 ? p.slice(0, idx) : '';
    }
    if (fm === 'all') return true;
    if (fm === 'diffs') return e.status !== 'same';
    if (fm === 'same') return e.status === 'same';
    if (fm === 'leftOrphan') return e.status === 'leftOrphan' || (e.isDir && e.status === 'diff');
    if (fm === 'rightOrphan') return e.status === 'rightOrphan' || (e.isDir && e.status === 'diff');
    if (fm === 'newer') return e.status === 'leftNewer' || e.status === 'rightNewer' || e.status === 'diff';
    return true;
  });
});

function selectRow(entry: FolderEntryNode, ev: MouseEvent) {
  ctxMenu.value = null;
  activeRel.value = entry.relPath;
  const next = new Set(selectedRels.value);
  if (ev.ctrlKey || ev.metaKey) {
    if (next.has(entry.relPath)) next.delete(entry.relPath);
    else next.add(entry.relPath);
  } else {
    next.clear();
    next.add(entry.relPath);
  }
  selectedRels.value = next;
}

const selectedEntries = computed<FolderEntryNode[]>(() => {
  if (!result.value) return [];
  return result.value.entries.filter((e) => selectedRels.value.has(e.relPath));
});

async function openEntryDiff(entry: FolderEntryNode) {
  if (entry.isDir) {
    toggleDir(entry.relPath);
    return;
  }
  const lPath = entry.left?.fullPath ?? '';
  const rPath = entry.right?.fullPath ?? '';
  if (entry.isArchive && lPath && rPath) {
    emit('open-tab', 'folderCompare', lPath, rPath, `${entry.name} (ZIP)`);
    return;
  }
  const kind = await detectSessionKind(lPath || rPath, rPath || lPath);
  const finalKind: SessionKind = kind === 'folderCompare' ? 'textCompare' : kind;
  emit('open-tab', finalKind, lPath, rPath, entry.name);
}

function joinChild(root: string, rel: string): string {
  const sep = root.includes('\\') ? '\\' : '/';
  const cleanRoot = root.replace(/[\\/]+$/, '');
  const cleanRel = rel.replace(/\//g, sep);
  return `${cleanRoot}${sep}${cleanRel}`;
}

async function copySelected(direction: 'lr' | 'rl') {
  if (!result.value || selectedEntries.value.length === 0) return;
  let copied = 0;
  for (const e of selectedEntries.value) {
    try {
      if (direction === 'lr' && e.left) {
        const dst = e.right?.fullPath || joinChild(result.value.rightRoot, e.relPath);
        await copyPath(e.left.fullPath, dst);
        copied++;
      } else if (direction === 'rl' && e.right) {
        const dst = e.left?.fullPath || joinChild(result.value.leftRoot, e.relPath);
        await copyPath(e.right.fullPath, dst);
        copied++;
      }
    } catch (err) {
      emit('notify', `复制失败 (${e.name}): ${String(err)}`, 'error');
    }
  }
  if (copied > 0) {
    emit('notify', `已复制 ${copied} 项`, 'success');
    await runCompare();
  }
}

async function deleteSelected(side: 'left' | 'right') {
  if (selectedEntries.value.length === 0) return;
  const targets = selectedEntries.value
    .map((e) => (side === 'left' ? e.left?.fullPath : e.right?.fullPath))
    .filter((p): p is string => Boolean(p));
  if (targets.length === 0) return;
  const ok = window.confirm(
    `确定要永久删除${side === 'left' ? '左侧' : '右侧'}选中的 ${targets.length} 项吗？\n${targets.slice(0, 4).join('\n')}`,
  );
  if (!ok) return;
  let count = 0;
  for (const p of targets) {
    try {
      await deletePath(p);
      count++;
    } catch (err) {
      emit('notify', String(err), 'error');
    }
  }
  emit('notify', `已删除 ${count} 项`, 'success');
  await runCompare();
}

async function touchSelected(direction: 'lr' | 'rl') {
  let count = 0;
  for (const e of selectedEntries.value) {
    if (!e.left || !e.right) continue;
    try {
      if (direction === 'lr') await touchPath(e.right.fullPath, e.left.modifiedMs);
      else await touchPath(e.left.fullPath, e.right.modifiedMs);
      count++;
    } catch (err) {
      emit('notify', String(err), 'error');
    }
  }
  if (count > 0) {
    emit('notify', `已同步 ${count} 项时间戳`, 'success');
    await runCompare();
  }
}

async function exportHtmlReport() {
  if (!result.value) return;
  try {
    const title = `${basename(result.value.leftRoot)} vs ${basename(result.value.rightRoot)}`;
    const html = await exportFolderDiffHtml(title, result.value);
    const saved = await saveExportReport(`folder-diff-${Date.now()}.html`, html, 'HTML Report', ['html']);
    if (saved) emit('notify', `文件夹对比报告已导出: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function openContextMenu(entry: FolderEntryNode, ev: MouseEvent) {
  ev.preventDefault();
  if (!selectedRels.value.has(entry.relPath)) {
    selectedRels.value = new Set([entry.relPath]);
    activeRel.value = entry.relPath;
  }
  ctxMenu.value = { x: ev.clientX, y: ev.clientY, entry };
}

function statusLabel(st: FolderEntryNode['status']): string {
  switch (st) {
    case 'same': return t('identical');
    case 'diff': return t('different');
    case 'leftNewer': return t('leftNewer');
    case 'rightNewer': return t('rightNewer');
    case 'leftOrphan': return t('leftOrphan');
    case 'rightOrphan': return t('rightOrphan');
    default: return 'ERR';
  }
}

onMounted(() => {
  if (leftInput.value && rightInput.value) {
    void runCompare();
  }
});
</script>

<template>
  <div class="session-view" @click="ctxMenu = null">
    <!-- Action Toolbar -->
    <div class="session-toolbar">
      <button class="btn primary" :disabled="loading || !leftInput || !rightInput" @click="runCompare">
        <Icon name="refresh" :size="14" />
        {{ t('compare') }}
      </button>
      <button class="btn" @click="swapSides" :title="t('swap')">
        <Icon name="swap" :size="14" />
      </button>
      <div class="toolbar-sep" />

      <!-- Filter Pills -->
      <button class="btn sm" :class="{ active: filterMode === 'all' }" @click="filterMode = 'all'">{{ t('filterAll') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'diffs' }" @click="filterMode = 'diffs'">{{ t('filterDiffs') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'same' }" @click="filterMode = 'same'">{{ t('filterSame') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'newer' }" @click="filterMode = 'newer'">{{ t('filterNewer') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'leftOrphan' }" @click="filterMode = 'leftOrphan'">{{ t('filterLeftOrphan') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'rightOrphan' }" @click="filterMode = 'rightOrphan'">{{ t('filterRightOrphan') }}</button>

      <div class="toolbar-sep" />

      <!-- Criteria & Mask -->
      <select v-model="criteria" class="select" @change="runCompare">
        <option value="timestampSize">{{ t('criteriaTimeSize') }}</option>
        <option value="binary">{{ t('criteriaBinary') }}</option>
        <option value="crc32">{{ t('criteriaCrc') }}</option>
        <option value="sha256">{{ t('criteriaSha256') }}</option>
        <option value="rulesBased">{{ t('criteriaRules') }}</option>
      </select>

      <input
        v-model="maskInput"
        class="input mono"
        style="width: 170px"
        placeholder="*.ts;*.rs;-node_modules"
        title="文件过滤掩码，用分号分隔，-开头表示排除"
        @keydown.enter="runCompare"
      />

      <div class="toolbar-sep" />

      <button class="btn sm" :disabled="selectedEntries.length === 0" @click="copySelected('lr')">
        {{ t('copyLeftToRight') }}
      </button>
      <button class="btn sm" :disabled="selectedEntries.length === 0" @click="copySelected('rl')">
        {{ t('copyRightToLeft') }}
      </button>
      <button class="btn sm" @click="expandAll">{{ t('expandAll') }}</button>
      <button class="btn sm" @click="collapseAll">{{ t('collapseAll') }}</button>

      <div style="flex: 1" />

      <button
        class="btn sm"
        :disabled="!leftInput || !rightInput"
        @click="emit('open-tab', 'folderSync', leftInput, rightInput, `同步: ${basename(leftInput)}`)"
      >
        <Icon name="folderSync" :size="13" />
        {{ t('openSyncTab') }}
      </button>
      <button class="btn sm" :disabled="!result" @click="exportHtmlReport">
        <Icon name="download" :size="13" />
        {{ t('exportHtml') }}
      </button>
      <button class="btn sm" :disabled="!leftInput || !rightInput" @click="emit('save-session', leftInput, rightInput)">
        <Icon name="save" :size="13" />
        {{ t('saveSession') }}
      </button>
    </div>

    <!-- Dual Folder Path Inputs -->
    <div class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input
          v-model="leftInput"
          class="input mono"
          placeholder="输入左侧目录或 .zip 压缩包路径..."
          @keydown.enter="runCompare"
        />
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <button class="btn ghost sm" @click="swapSides" :title="t('swap')">
        <Icon name="swap" :size="14" />
      </button>
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input
          v-model="rightInput"
          class="input mono"
          placeholder="输入右侧目录或 .zip 压缩包路径..."
          @keydown.enter="runCompare"
        />
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
    </div>

    <!-- Stats Strip -->
    <div v-if="result" class="fc-stats-bar">
      <span class="stat-pill">总文件: {{ result.stats.totalItems }}</span>
      <span class="stat-pill green">相同: {{ result.stats.sameFiles }}</span>
      <span class="stat-pill red">差异: {{ result.stats.diffFiles }}</span>
      <span class="stat-pill amber">左侧较新: {{ result.stats.leftNewerFiles }}</span>
      <span class="stat-pill blue">右侧较新: {{ result.stats.rightNewerFiles }}</span>
      <span class="stat-pill purple">仅左侧: {{ result.stats.leftOrphanFiles }}</span>
      <span class="stat-pill blue">仅右侧: {{ result.stats.rightOrphanFiles }}</span>
      <span style="margin-left: auto; color: var(--text-muted)">
        左 {{ formatBytes(result.stats.totalLeftBytes) }} / 右 {{ formatBytes(result.stats.totalRightBytes) }} · {{ result.stats.elapsedMs }} ms
      </span>
    </div>

    <!-- Main Split Tree Table -->
    <div v-if="result" class="fc-table-wrap">
      <table class="fc-table">
        <thead>
          <tr>
            <th style="width: 30%">左侧名称 / Path</th>
            <th style="width: 8%; text-align: right">大小</th>
            <th style="width: 12%">修改时间</th>
            <th style="width: 9%; text-align: center">状态</th>
            <th style="width: 21%">右侧名称 / Path</th>
            <th style="width: 8%; text-align: right">大小</th>
            <th style="width: 12%">修改时间</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="entry in visibleEntries"
            :key="entry.relPath"
            class="fc-row"
            :class="[`st-${entry.status}`, { selected: selectedRels.has(entry.relPath) }]"
            @click="selectRow(entry, $event)"
            @dblclick="openEntryDiff(entry)"
            @contextmenu="openContextMenu(entry, $event)"
          >
            <!-- Left Side -->
            <td class="fc-name-cell" :class="{ missing: !entry.left }">
              <div class="fc-indent" :style="{ paddingLeft: `${entry.depth * 18 + 6}px` }">
                <button
                  v-if="entry.isDir"
                  class="fc-twisty"
                  @click.stop="toggleDir(entry.relPath)"
                >
                  <Icon :name="collapsedDirs.has(entry.relPath) ? 'chevronRight' : 'chevronDown'" :size="12" />
                </button>
                <span v-else class="fc-twisty-spacer" />
                <Icon
                  :name="entry.isDir ? 'folder' : entry.isArchive ? 'archive' : 'file'"
                  :size="14"
                  class="fc-item-icon"
                />
                <span class="fc-label">{{ entry.left ? entry.name : '—' }}</span>
              </div>
            </td>
            <td class="fc-num">{{ entry.left && !entry.isDir ? formatBytes(entry.left.size) : '' }}</td>
            <td class="fc-time">{{ entry.left && !entry.isDir ? formatTime(entry.left.modifiedMs) : '' }}</td>

            <!-- Center Status -->
            <td class="fc-status-cell">
              <span class="fc-badge" :class="`st-${entry.status}`" :title="entry.detail || ''">
                {{ statusLabel(entry.status) }}
              </span>
            </td>

            <!-- Right Side -->
            <td class="fc-name-cell" :class="{ missing: !entry.right }">
              <div class="fc-indent" :style="{ paddingLeft: `${entry.depth * 18 + 6}px` }">
                <Icon
                  v-if="entry.right"
                  :name="entry.isDir ? 'folder' : entry.isArchive ? 'archive' : 'file'"
                  :size="14"
                  class="fc-item-icon"
                />
                <span class="fc-label">{{ entry.right ? entry.name : '—' }}</span>
              </div>
            </td>
            <td class="fc-num">{{ entry.right && !entry.isDir ? formatBytes(entry.right.size) : '' }}</td>
            <td class="fc-time">{{ entry.right && !entry.isDir ? formatTime(entry.right.modifiedMs) : '' }}</td>
          </tr>
        </tbody>
      </table>
    </div>

    <div v-else class="empty-state">
      <Icon name="folderCompare" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('folderCompare') }}</div>
      <div>{{ t('pasteOrDrop') }}</div>
    </div>

    <!-- Context Menu -->
    <div
      v-if="ctxMenu"
      class="fc-ctx-menu"
      :style="{ left: `${ctxMenu.x}px`, top: `${ctxMenu.y}px` }"
      @click.stop
    >
      <button v-if="!ctxMenu.entry.isDir" class="fc-ctx-item" @click="openEntryDiff(ctxMenu.entry); ctxMenu = null">
        <Icon name="textCompare" :size="13" /> {{ t('openDiffTab') }}
      </button>
      <button class="fc-ctx-item" :disabled="!ctxMenu.entry.left" @click="copySelected('lr'); ctxMenu = null">
        <Icon name="arrowRight" :size="13" /> {{ t('copyLeftToRight') }}
      </button>
      <button class="fc-ctx-item" :disabled="!ctxMenu.entry.right" @click="copySelected('rl'); ctxMenu = null">
        <Icon name="arrowLeft" :size="13" /> {{ t('copyRightToLeft') }}
      </button>
      <button
        v-if="ctxMenu.entry.left && ctxMenu.entry.right"
        class="fc-ctx-item"
        @click="touchSelected('lr'); ctxMenu = null"
      >
        <Icon name="refresh" :size="13" /> {{ t('touchTimestamp') }} (L → R)
      </button>
      <div class="fc-ctx-sep" />
      <button
        v-if="ctxMenu.entry.left"
        class="fc-ctx-item"
        @click="revealInExplorer(ctxMenu.entry.left.fullPath); ctxMenu = null"
      >
        <Icon name="folder" :size="13" /> {{ t('openInExplorer') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.right"
        class="fc-ctx-item"
        @click="revealInExplorer(ctxMenu.entry.right.fullPath); ctxMenu = null"
      >
        <Icon name="folder" :size="13" /> {{ t('openInExplorer') }} ({{ t('rightSide') }})
      </button>
      <div class="fc-ctx-sep" />
      <button class="fc-ctx-item danger" :disabled="!ctxMenu.entry.left" @click="deleteSelected('left'); ctxMenu = null">
        <Icon name="trash" :size="13" /> {{ t('deleteLeft') }}
      </button>
      <button class="fc-ctx-item danger" :disabled="!ctxMenu.entry.right" @click="deleteSelected('right'); ctxMenu = null">
        <Icon name="trash" :size="13" /> {{ t('deleteRight') }}
      </button>
    </div>
  </div>
</template>

<style scoped>
.fc-stats-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-shrink: 0;
  flex-wrap: wrap;
}
.fc-table-wrap {
  flex: 1;
  overflow: auto;
  min-height: 0;
}
.fc-table {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
  font-size: 12.2px;
}
.fc-table thead th {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  font-weight: 600;
  text-align: left;
  padding: 6px 8px;
  border-bottom: 1px solid var(--border);
  border-right: 1px solid var(--border-subtle);
  white-space: nowrap;
}
.fc-row {
  cursor: pointer;
  border-bottom: 1px solid var(--border-subtle);
}
.fc-row:hover {
  background: var(--bg-hover);
}
.fc-row.selected {
  background: var(--bg-active) !important;
}
.fc-row td {
  padding: 4px 8px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  border-right: 1px solid var(--border-subtle);
}
.fc-name-cell.missing {
  background: var(--hatch-bg);
  color: var(--text-muted);
}
.fc-indent {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
}
.fc-label {
  overflow: hidden;
  text-overflow: ellipsis;
}
.fc-twisty {
  width: 16px;
  height: 16px;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  padding: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}
.fc-twisty-spacer {
  width: 16px;
  flex-shrink: 0;
}
.fc-num,
.fc-time {
  font-family: var(--font-mono);
  font-size: 11.2px;
  color: var(--text-secondary);
}
.fc-num {
  text-align: right;
}
.fc-status-cell {
  text-align: center;
}
.fc-badge {
  display: inline-block;
  padding: 1px 6px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 600;
}
.fc-row.st-diff .fc-label,
.fc-badge.st-diff {
  color: var(--diff-red);
}
.fc-badge.st-diff {
  background: var(--diff-red-bg);
}
.fc-row.st-leftNewer .fc-label,
.fc-badge.st-leftNewer {
  color: var(--diff-amber);
}
.fc-badge.st-leftNewer {
  background: var(--diff-amber-bg);
}
.fc-row.st-rightNewer .fc-label,
.fc-badge.st-rightNewer {
  color: var(--diff-green);
}
.fc-badge.st-rightNewer {
  background: var(--diff-green-bg);
}
.fc-row.st-leftOrphan .fc-label,
.fc-badge.st-leftOrphan {
  color: var(--diff-purple);
}
.fc-badge.st-leftOrphan {
  background: var(--diff-purple-bg);
}
.fc-row.st-rightOrphan .fc-label,
.fc-badge.st-rightOrphan {
  color: var(--diff-blue);
}
.fc-badge.st-rightOrphan {
  background: var(--diff-blue-bg);
}
.fc-badge.st-same {
  color: var(--text-muted);
}

.fc-ctx-menu {
  position: fixed;
  z-index: 950;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 7px;
  padding: 4px;
  min-width: 190px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.fc-ctx-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 10px;
  border: none;
  background: transparent;
  color: var(--text-primary);
  font-size: 12px;
  text-align: left;
  border-radius: 4px;
  cursor: pointer;
}
.fc-ctx-item:hover:not(:disabled) {
  background: var(--bg-hover);
}
.fc-ctx-item:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
.fc-ctx-item.danger {
  color: var(--diff-red);
}
.fc-ctx-sep {
  height: 1px;
  background: var(--border);
  margin: 3px 4px;
}
</style>
