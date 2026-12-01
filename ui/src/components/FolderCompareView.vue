<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import { invoke } from '@tauri-apps/api/core';
import Icon from './Icon.vue';
import { activeLocale, t } from '../i18n';
import {
  compareFolders,
  copyPath,
  deletePath,
  detectSessionKind,
  exportFolderDiffHtml,
  isTauriRuntime,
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

type FilterMode = 'all' | 'diffs' | 'same' | 'leftOrphan' | 'rightOrphan' | 'newer';
type SortKey =
  | 'default'
  | 'leftName'
  | 'leftSize'
  | 'leftTime'
  | 'status'
  | 'rightName'
  | 'rightSize'
  | 'rightTime';
type SortDir = 'asc' | 'desc';

const STATUS_ORDER: Record<FolderEntryNode['status'], number> = {
  diff: 0,
  leftNewer: 1,
  rightNewer: 2,
  leftOrphan: 3,
  rightOrphan: 4,
  error: 5,
  same: 6,
};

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
const filterMode = ref<FilterMode>('all');
const criteria = ref<CompareCriteria>('timestampSize');
const maskInput = ref('');
const ignoreEmptyDirs = ref(false);
const flattenView = ref(false);
const searchQuery = ref('');
const sortKey = ref<SortKey>('default');
const sortDir = ref<SortDir>('asc');
const collapsedDirs = ref<Set<string>>(new Set());
const selectedRels = ref<Set<string>>(new Set());
const activeRel = ref<string | null>(null);
const ctxMenu = ref<{ x: number; y: number; entry: FolderEntryNode } | null>(null);

function tr(zh: string, en: string): string {
  return activeLocale.value === 'en-US' ? en : zh;
}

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
      void runCompare();
    }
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
  emit('status', tr('正在对比文件夹...', 'Comparing folders...'));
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
    selectedRels.value = new Set();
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
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
}

function swapSides() {
  const tmp = leftInput.value;
  leftInput.value = rightInput.value;
  rightInput.value = tmp;
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) void runCompare();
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

function toggleSort(key: Exclude<SortKey, 'default'>) {
  if (sortKey.value !== key) {
    sortKey.value = key;
    sortDir.value = 'asc';
  } else if (sortDir.value === 'asc') {
    sortDir.value = 'desc';
  } else {
    sortKey.value = 'default';
    sortDir.value = 'asc';
  }
}

function sortIndicator(key: Exclude<SortKey, 'default'>): string {
  if (sortKey.value !== key) return '';
  return sortDir.value === 'asc' ? ' ▲' : ' ▼';
}

function compareNullableNumber(a: number | null, b: number | null, dir: SortDir): number {
  if (a === null && b === null) return 0;
  if (a === null) return 1;
  if (b === null) return -1;
  return dir === 'asc' ? a - b : b - a;
}

function compareNullableString(a: string | null, b: string | null, dir: SortDir): number {
  if (a === null && b === null) return 0;
  if (a === null) return 1;
  if (b === null) return -1;
  const cmp = a.localeCompare(b, undefined, { sensitivity: 'base', numeric: true });
  return dir === 'asc' ? cmp : -cmp;
}

function compareEntries(a: FolderEntryNode, b: FolderEntryNode): number {
  const dir = sortDir.value;
  const key = sortKey.value;
  const flat = flattenView.value;
  let diff = 0;

  switch (key) {
    case 'leftName':
      diff = compareNullableString(
        a.left ? (flat ? a.relPath : a.name) : null,
        b.left ? (flat ? b.relPath : b.name) : null,
        dir,
      );
      break;
    case 'rightName':
      diff = compareNullableString(
        a.right ? (flat ? a.relPath : a.name) : null,
        b.right ? (flat ? b.relPath : b.name) : null,
        dir,
      );
      break;
    case 'leftSize':
      diff = compareNullableNumber(
        a.left && !a.isDir ? a.left.size : null,
        b.left && !b.isDir ? b.left.size : null,
        dir,
      );
      break;
    case 'rightSize':
      diff = compareNullableNumber(
        a.right && !a.isDir ? a.right.size : null,
        b.right && !b.isDir ? b.right.size : null,
        dir,
      );
      break;
    case 'leftTime':
      diff = compareNullableNumber(
        a.left && !a.isDir ? a.left.modifiedMs : null,
        b.left && !b.isDir ? b.left.modifiedMs : null,
        dir,
      );
      break;
    case 'rightTime':
      diff = compareNullableNumber(
        a.right && !a.isDir ? a.right.modifiedMs : null,
        b.right && !b.isDir ? b.right.modifiedMs : null,
        dir,
      );
      break;
    case 'status': {
      const sa = STATUS_ORDER[a.status] ?? 99;
      const sb = STATUS_ORDER[b.status] ?? 99;
      diff = dir === 'asc' ? sa - sb : sb - sa;
      break;
    }
    default:
      return 0;
  }

  if (diff !== 0) return diff;
  return a.relPath.localeCompare(b.relPath, undefined, { sensitivity: 'base', numeric: true });
}

function sortTreeEntries(
  entries: FolderEntryNode[],
  cmp: (a: FolderEntryNode, b: FolderEntryNode) => number,
): FolderEntryNode[] {
  const present = new Set(entries.map((e) => e.relPath));
  const childrenByParent = new Map<string, FolderEntryNode[]>();

  for (const e of entries) {
    const parentKey = e.parentRel && present.has(e.parentRel) ? e.parentRel : '';
    const list = childrenByParent.get(parentKey);
    if (list) list.push(e);
    else childrenByParent.set(parentKey, [e]);
  }

  for (const list of childrenByParent.values()) {
    list.sort((a, b) => {
      if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
      return cmp(a, b);
    });
  }

  const ordered: FolderEntryNode[] = [];
  const visit = (parentKey: string) => {
    const list = childrenByParent.get(parentKey);
    if (!list) return;
    for (const item of list) {
      ordered.push(item);
      if (item.isDir) visit(item.relPath);
    }
  };
  visit('');
  return ordered;
}

function matchesFilterMode(e: FolderEntryNode, fm: FilterMode): boolean {
  if (fm === 'all') return true;
  if (fm === 'diffs') return e.status !== 'same';
  if (fm === 'same') return e.status === 'same';
  if (fm === 'leftOrphan') return e.status === 'leftOrphan' || (e.isDir && e.status === 'diff');
  if (fm === 'rightOrphan') return e.status === 'rightOrphan' || (e.isDir && e.status === 'diff');
  if (fm === 'newer') return e.status === 'leftNewer' || e.status === 'rightNewer' || e.status === 'diff';
  return true;
}

const visibleEntries = computed<FolderEntryNode[]>(() => {
  if (!result.value) return [];
  const collapsed = collapsedDirs.value;
  const fm = filterMode.value;
  const q = searchQuery.value.trim().toLowerCase();

  if (flattenView.value) {
    const flat = result.value.entries.filter((e) => {
      if (e.isDir) return false;
      if (!matchesFilterMode(e, fm)) return false;
      if (q && !e.relPath.toLowerCase().includes(q) && !e.name.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
    return sortKey.value === 'default' ? flat : [...flat].sort(compareEntries);
  }

  let filtered: FolderEntryNode[];
  if (q) {
    // Keep matching rows plus their ancestor folders (ignoring collapsed state while searching)
    const includedRels = new Set<string>();
    for (const e of result.value.entries) {
      if (!matchesFilterMode(e, fm)) continue;
      if (e.relPath.toLowerCase().includes(q) || e.name.toLowerCase().includes(q)) {
        includedRels.add(e.relPath);
        let p = e.parentRel;
        while (p) {
          includedRels.add(p);
          const idx = p.lastIndexOf('/');
          p = idx >= 0 ? p.slice(0, idx) : '';
        }
      }
    }
    filtered = result.value.entries.filter((e) => includedRels.has(e.relPath));
  } else {
    filtered = result.value.entries.filter((e) => {
      let p = e.parentRel;
      while (p) {
        if (collapsed.has(p)) return false;
        const idx = p.lastIndexOf('/');
        p = idx >= 0 ? p.slice(0, idx) : '';
      }
      return matchesFilterMode(e, fm);
    });
  }

  if (sortKey.value === 'default') return filtered;
  return sortTreeEntries(filtered, compareEntries);
});

function selectRow(entry: FolderEntryNode, ev: MouseEvent) {
  ctxMenu.value = null;
  const next = new Set(selectedRels.value);

  if (ev.shiftKey && activeRel.value) {
    const list = visibleEntries.value;
    const anchorIdx = list.findIndex((e) => e.relPath === activeRel.value);
    const targetIdx = list.findIndex((e) => e.relPath === entry.relPath);
    if (anchorIdx >= 0 && targetIdx >= 0) {
      const [start, end] = anchorIdx <= targetIdx ? [anchorIdx, targetIdx] : [targetIdx, anchorIdx];
      if (!(ev.ctrlKey || ev.metaKey)) next.clear();
      for (let i = start; i <= end; i++) {
        next.add(list[i].relPath);
      }
      selectedRels.value = next;
      return;
    }
  }

  activeRel.value = entry.relPath;
  if (ev.ctrlKey || ev.metaKey) {
    if (next.has(entry.relPath)) next.delete(entry.relPath);
    else next.add(entry.relPath);
  } else {
    next.clear();
    next.add(entry.relPath);
  }
  selectedRels.value = next;
}

function batchSelect(mode: 'diffs' | 'leftOrphan' | 'rightOrphan' | 'newer' | 'invert' | 'clear') {
  if (!result.value) return;
  if (mode === 'clear') {
    selectedRels.value = new Set();
    return;
  }
  const candidates = visibleEntries.value.filter((e) => !e.isDir);
  const next = new Set<string>();
  if (mode === 'invert') {
    for (const e of candidates) {
      if (!selectedRels.value.has(e.relPath)) {
        next.add(e.relPath);
      }
    }
  } else {
    for (const e of candidates) {
      if (
        (mode === 'diffs' && e.status !== 'same') ||
        (mode === 'leftOrphan' && e.status === 'leftOrphan') ||
        (mode === 'rightOrphan' && e.status === 'rightOrphan') ||
        (mode === 'newer' && (e.status === 'leftNewer' || e.status === 'rightNewer'))
      ) {
        next.add(e.relPath);
      }
    }
  }
  selectedRels.value = next;
  emit('status', tr(`已选中 ${next.size} 个文件`, `Selected ${next.size} file(s)`));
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

async function copyFullPathToClipboard(path: string, sideLabel: string) {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(path);
    } else {
      const ta = document.createElement('textarea');
      ta.value = path;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      document.execCommand('copy');
      document.body.removeChild(ta);
    }
    emit('notify', tr(`已复制${sideLabel}完整路径: ${path}`, `Copied ${sideLabel} path: ${path}`), 'success');
  } catch (err) {
    emit('notify', tr(`复制路径失败: ${String(err)}`, `Copy path failed: ${String(err)}`), 'error');
  }
}

async function renameSideEntry(entry: FolderEntryNode, side: 'left' | 'right') {
  const meta = side === 'left' ? entry.left : entry.right;
  if (!meta) return;
  if (meta.isArchiveEntry) {
    emit('notify', tr('暂不支持直接重命名压缩包内条目', 'Cannot rename entries inside archives'), 'error');
    return;
  }
  const sideLabel = side === 'left' ? t('leftSide') : t('rightSide');
  const nextRaw = window.prompt(
    tr(`重命名${sideLabel}项目 "${entry.name}" 为：`, `Rename ${sideLabel} item "${entry.name}" to:`),
    entry.name,
  );
  if (nextRaw === null) return;
  const newName = nextRaw.trim();
  if (!newName || newName === entry.name) return;
  if (newName === '.' || newName === '..' || /[\\/\0]/.test(newName)) {
    emit('notify', tr('新名称不能包含路径分隔符或非法字符', 'Invalid name: path separators are not allowed'), 'error');
    return;
  }
  if (!isTauriRuntime()) {
    emit(
      'notify',
      tr('本地文件重命名需在桌面客户端中执行', 'Local rename requires the desktop client'),
      'info',
    );
    return;
  }
  try {
    const renamed = await invoke<string>('rename_path_cmd', {
      src: meta.fullPath,
      newName,
    });
    emit('notify', tr(`已重命名为: ${basename(renamed)}`, `Renamed to: ${basename(renamed)}`), 'success');
    await runCompare();
  } catch (err) {
    emit('notify', tr(`重命名失败: ${String(err)}`, `Rename failed: ${String(err)}`), 'error');
  }
}

function escapeCsvField(value: string): string {
  if (/[",\r\n]/.test(value)) {
    return `"${value.replace(/"/g, '""')}"`;
  }
  return value;
}

function buildFolderDiffCsv(res: FolderCompareResult): string {
  const lines: string[] = [
    'Relative Path,Type,Status,Left Size,Left Modified,Right Size,Right Modified,Detail',
  ];
  for (const e of res.entries) {
    const entryType = e.isDir ? 'dir' : e.isArchive ? 'archive' : 'file';
    const leftSize = e.left && !e.isDir ? String(e.left.size) : '';
    const leftMod = e.left && !e.isDir ? formatTime(e.left.modifiedMs) : '';
    const rightSize = e.right && !e.isDir ? String(e.right.size) : '';
    const rightMod = e.right && !e.isDir ? formatTime(e.right.modifiedMs) : '';
    const detail = e.detail ?? '';
    lines.push(
      [
        escapeCsvField(e.relPath),
        entryType,
        e.status,
        leftSize,
        escapeCsvField(leftMod),
        rightSize,
        escapeCsvField(rightMod),
        escapeCsvField(detail),
      ].join(','),
    );
  }
  return `\uFEFF${lines.join('\n')}\n`;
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

async function exportCsvReport() {
  if (!result.value) return;
  try {
    const csv = buildFolderDiffCsv(result.value);
    const saved = await saveExportReport(`folder-diff-${Date.now()}.csv`, csv, 'CSV Report', ['csv']);
    if (saved) emit('notify', tr(`CSV 对比报告已导出: ${saved}`, `CSV report exported: ${saved}`), 'success');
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
  const menuW = 225;
  const menuH = 360;
  const x = Math.max(6, Math.min(ev.clientX, window.innerWidth - menuW));
  const y = Math.max(6, Math.min(ev.clientY, window.innerHeight - menuH));
  ctxMenu.value = { x, y, entry };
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
        style="width: 155px"
        placeholder="*.ts;*.rs;-node_modules"
        title="文件过滤掩码，用分号分隔，-开头表示排除"
        @keydown.enter="runCompare"
      />

      <!-- Live Quick Search -->
      <div class="fc-search-box">
        <Icon name="search" :size="12" class="fc-search-icon" />
        <input
          v-model="searchQuery"
          class="input fc-search-input"
          :placeholder="tr('快速搜索文件名/路径...', 'Quick filter files...')"
          :title="tr('实时按文件名或相对路径过滤列表', 'Filter entries live by filename or relative path')"
        />
        <button
          v-if="searchQuery"
          class="fc-search-clear"
          :title="tr('清除搜索', 'Clear search')"
          @click="searchQuery = ''"
        >
          <Icon name="close" :size="11" />
        </button>
      </div>

      <div class="toolbar-sep" />

      <button
        class="btn sm"
        :class="{ active: flattenView }"
        :title="tr('隐藏文件夹层级，平铺显示全部文件以便跨目录对比与排序', 'Flatten nested folders to compare and sort all files directly')"
        @click="flattenView = !flattenView"
      >
        <Icon name="sliders" :size="12" />
        {{ tr('平铺文件', 'Flatten') }}
      </button>
      <button class="btn sm" :disabled="selectedEntries.length === 0" @click="copySelected('lr')">
        {{ t('copyLeftToRight') }}
      </button>
      <button class="btn sm" :disabled="selectedEntries.length === 0" @click="copySelected('rl')">
        {{ t('copyRightToLeft') }}
      </button>
      <button class="btn sm" :disabled="flattenView" @click="expandAll">{{ t('expandAll') }}</button>
      <button class="btn sm" :disabled="flattenView" @click="collapseAll">{{ t('collapseAll') }}</button>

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
      <button class="btn sm" :disabled="!result" @click="exportCsvReport">
        <Icon name="download" :size="13" />
        {{ t('exportCsv') }}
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

    <!-- Stats & Batch Quick-Select Strip -->
    <div v-if="result" class="fc-stats-bar">
      <span class="stat-pill">总文件: {{ result.stats.totalItems }}</span>
      <span class="stat-pill green">相同: {{ result.stats.sameFiles }}</span>
      <span class="stat-pill red">差异: {{ result.stats.diffFiles }}</span>
      <span class="stat-pill amber">左侧较新: {{ result.stats.leftNewerFiles }}</span>
      <span class="stat-pill blue">右侧较新: {{ result.stats.rightNewerFiles }}</span>
      <span class="stat-pill purple">仅左侧: {{ result.stats.leftOrphanFiles }}</span>
      <span class="stat-pill blue">仅右侧: {{ result.stats.rightOrphanFiles }}</span>

      <div class="toolbar-sep" />

      <div class="fc-quick-select">
        <span class="fc-qs-label">{{ tr('快选:', 'Select:') }}</span>
        <button class="btn sm ghost" @click="batchSelect('diffs')">{{ tr('选差异', 'Diffs') }}</button>
        <button class="btn sm ghost" @click="batchSelect('leftOrphan')">{{ tr('选仅左', 'Left Only') }}</button>
        <button class="btn sm ghost" @click="batchSelect('rightOrphan')">{{ tr('选仅右', 'Right Only') }}</button>
        <button class="btn sm ghost" @click="batchSelect('newer')">{{ tr('选较新', 'Newer') }}</button>
        <button class="btn sm ghost" @click="batchSelect('invert')">{{ tr('反选', 'Invert') }}</button>
        <button
          v-if="selectedRels.size > 0"
          class="btn sm ghost"
          @click="batchSelect('clear')"
        >
          {{ tr(`清空(${selectedRels.size})`, `Clear(${selectedRels.size})`) }}
        </button>
      </div>

      <span style="margin-left: auto; color: var(--text-muted)">
        <template v-if="searchQuery || flattenView || filterMode !== 'all'">
          {{ tr(`显示 ${visibleEntries.length} 项`, `${visibleEntries.length} shown`) }} ·
        </template>
        左 {{ formatBytes(result.stats.totalLeftBytes) }} / 右 {{ formatBytes(result.stats.totalRightBytes) }} · {{ result.stats.elapsedMs }} ms
      </span>
    </div>

    <!-- Main Split Tree Table -->
    <div v-if="result" class="fc-table-wrap">
      <table class="fc-table">
        <thead>
          <tr>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'leftName' }"
              style="width: 30%"
              :title="tr('点击按左侧名称排序', 'Sort by left name')"
              @click="toggleSort('leftName')"
            >
              左侧名称 / Path<span class="fc-sort-ind">{{ sortIndicator('leftName') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'leftSize' }"
              style="width: 8%; text-align: right"
              :title="tr('点击按左侧大小排序', 'Sort by left size')"
              @click="toggleSort('leftSize')"
            >
              大小<span class="fc-sort-ind">{{ sortIndicator('leftSize') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'leftTime' }"
              style="width: 12%"
              :title="tr('点击按左侧修改时间排序', 'Sort by left modified time')"
              @click="toggleSort('leftTime')"
            >
              修改时间<span class="fc-sort-ind">{{ sortIndicator('leftTime') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'status' }"
              style="width: 9%; text-align: center"
              :title="tr('点击按对比状态排序', 'Sort by diff status')"
              @click="toggleSort('status')"
            >
              状态<span class="fc-sort-ind">{{ sortIndicator('status') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'rightName' }"
              style="width: 21%"
              :title="tr('点击按右侧名称排序', 'Sort by right name')"
              @click="toggleSort('rightName')"
            >
              右侧名称 / Path<span class="fc-sort-ind">{{ sortIndicator('rightName') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'rightSize' }"
              style="width: 8%; text-align: right"
              :title="tr('点击按右侧大小排序', 'Sort by right size')"
              @click="toggleSort('rightSize')"
            >
              大小<span class="fc-sort-ind">{{ sortIndicator('rightSize') }}</span>
            </th>
            <th
              class="fc-sortable"
              :class="{ sorted: sortKey === 'rightTime' }"
              style="width: 12%"
              :title="tr('点击按右侧修改时间排序', 'Sort by right modified time')"
              @click="toggleSort('rightTime')"
            >
              修改时间<span class="fc-sort-ind">{{ sortIndicator('rightTime') }}</span>
            </th>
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
            <td
              class="fc-name-cell"
              :class="{ missing: !entry.left }"
              :title="entry.left?.fullPath || entry.relPath"
            >
              <div
                class="fc-indent"
                :style="{ paddingLeft: flattenView ? '6px' : `${entry.depth * 18 + 6}px` }"
              >
                <template v-if="!flattenView">
                  <button
                    v-if="entry.isDir"
                    class="fc-twisty"
                    @click.stop="toggleDir(entry.relPath)"
                  >
                    <Icon :name="collapsedDirs.has(entry.relPath) ? 'chevronRight' : 'chevronDown'" :size="12" />
                  </button>
                  <span v-else class="fc-twisty-spacer" />
                </template>
                <Icon
                  :name="entry.isDir ? 'folder' : entry.isArchive ? 'archive' : 'file'"
                  :size="14"
                  class="fc-item-icon"
                />
                <span class="fc-label">
                  <template v-if="entry.left">
                    <span v-if="flattenView && entry.parentRel" class="fc-rel-prefix">{{ entry.parentRel }}/</span>{{ entry.name }}
                  </template>
                  <template v-else>—</template>
                </span>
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
            <td
              class="fc-name-cell"
              :class="{ missing: !entry.right }"
              :title="entry.right?.fullPath || entry.relPath"
            >
              <div
                class="fc-indent"
                :style="{ paddingLeft: flattenView ? '6px' : `${entry.depth * 18 + 6}px` }"
              >
                <Icon
                  v-if="entry.right"
                  :name="entry.isDir ? 'folder' : entry.isArchive ? 'archive' : 'file'"
                  :size="14"
                  class="fc-item-icon"
                />
                <span class="fc-label">
                  <template v-if="entry.right">
                    <span v-if="flattenView && entry.parentRel" class="fc-rel-prefix">{{ entry.parentRel }}/</span>{{ entry.name }}
                  </template>
                  <template v-else>—</template>
                </span>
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
        @click="copyFullPathToClipboard(ctxMenu.entry.left.fullPath, t('leftSide')); ctxMenu = null"
      >
        <Icon name="file" :size="13" /> {{ tr('复制完整路径', 'Copy Full Path') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.right"
        class="fc-ctx-item"
        @click="copyFullPathToClipboard(ctxMenu.entry.right.fullPath, t('rightSide')); ctxMenu = null"
      >
        <Icon name="file" :size="13" /> {{ tr('复制完整路径', 'Copy Full Path') }} ({{ t('rightSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.left && !ctxMenu.entry.left.isArchiveEntry"
        class="fc-ctx-item"
        @click="renameSideEntry(ctxMenu.entry, 'left'); ctxMenu = null"
      >
        <Icon name="edit" :size="13" /> {{ tr('重命名', 'Rename') }} ({{ t('leftSide') }})
      </button>
      <button
        v-if="ctxMenu.entry.right && !ctxMenu.entry.right.isArchiveEntry"
        class="fc-ctx-item"
        @click="renameSideEntry(ctxMenu.entry, 'right'); ctxMenu = null"
      >
        <Icon name="edit" :size="13" /> {{ tr('重命名', 'Rename') }} ({{ t('rightSide') }})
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
.fc-search-box {
  position: relative;
  display: inline-flex;
  align-items: center;
}
.fc-search-icon {
  position: absolute;
  left: 7px;
  color: var(--text-muted);
  pointer-events: none;
}
.fc-search-input {
  width: 165px;
  padding-left: 24px;
  padding-right: 22px;
}
.fc-search-clear {
  position: absolute;
  right: 4px;
  width: 16px;
  height: 16px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  border-radius: 3px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  padding: 0;
}
.fc-search-clear:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.fc-stats-bar {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 5px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-shrink: 0;
  flex-wrap: wrap;
}
.fc-quick-select {
  display: inline-flex;
  align-items: center;
  gap: 2px;
}
.fc-qs-label {
  color: var(--text-muted);
  font-size: 11px;
  margin-right: 2px;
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
.fc-table thead th.fc-sortable {
  cursor: pointer;
  user-select: none;
  transition: background 0.12s ease, color 0.12s ease;
}
.fc-table thead th.fc-sortable:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.fc-table thead th.fc-sortable.sorted {
  color: var(--accent);
}
.fc-sort-ind {
  font-size: 10px;
  color: var(--accent);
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
.fc-rel-prefix {
  color: var(--text-muted);
  font-size: 11.2px;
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
  min-width: 210px;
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
