<script setup lang="ts">
import { computed, onMounted, ref, shallowRef, watch } from 'vue';
import Icon from './Icon.vue';
import { localizeDisplayText, t, tr } from '../i18n';
import {
  applyRegEdits,
  compareRegistrySources,
  listLiveRegistryHives,
  pickFile,
} from '../api/ipc';
import type {
  RegCompareResult,
  RegDiffStatus,
  RegEditOp,
  RegValueDiffRow,
  RegValueEntry,
  RegValueType,
} from '../api/types';
import { appConfirm } from '../composables/useAppDialog';
import { formatUserError } from '../utils/errors';

const DEMO_REG_LEFT = 'demo://registry-baseline.reg';
const DEMO_REG_RIGHT = 'demo://registry-current.reg';

const props = defineProps<{
  leftPath: string;
  rightPath: string;
  refreshNonce?: number;
  refreshPaths?: string[];
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
}>();

type RegFilterMode = 'all' | 'diff' | 'modified' | 'leftOnly' | 'rightOnly';

interface RegTreeNode {
  path: string;
  name: string;
  depth: number;
  hasChildren: boolean;
  isActualKey: boolean;
  diffCount: number;
  modifiedCount: number;
  leftOnlyCount: number;
  rightOnlyCount: number;
}

const VALUE_TYPE_OPTIONS: Array<{ value: RegValueType; label: string }> = [
  { value: 'string', label: 'REG_SZ' },
  { value: 'expandString', label: 'REG_EXPAND_SZ' },
  { value: 'dword', label: 'REG_DWORD' },
  { value: 'qword', label: 'REG_QWORD' },
  { value: 'multiString', label: 'REG_MULTI_SZ' },
  { value: 'binary', label: 'REG_BINARY' },
  { value: 'none', label: 'REG_NONE' },
];

const leftInput = ref(props.leftPath || '');
const rightInput = ref(props.rightPath || '');
const maxDepth = ref(4);
const filterMode = ref<RegFilterMode>('all');
const searchQuery = ref('');
const includeSubkeys = ref(true);
const selectedKeyPath = ref<string>('');
const collapsedNodes = ref<Set<string>>(new Set());

const liveHives = ref<string[]>([]);
const leftHivePick = ref('');
const rightHivePick = ref('');

const loading = ref(false);
const editingBusy = ref(false);
const errorMsg = ref('');
const result = shallowRef<RegCompareResult | null>(null);

// Demo mutable state for interactive offline demonstration
const demoRows = ref<RegValueDiffRow[] | null>(null);

// Inline value editor modal state
const editorOpen = ref(false);
const editorSide = ref<'left' | 'right'>('right');
const editorIsNew = ref(false);
const editorKeyPath = ref('');
const editorValueName = ref('');
const editorValueType = ref<RegValueType>('string');
const editorDataDisplay = ref('');

const isDemoMode = computed(
  () =>
    leftInput.value.trim() === DEMO_REG_LEFT &&
    rightInput.value.trim() === DEMO_REG_RIGHT,
);

function buildDemoCompareResult(): RegCompareResult {
  const rows: RegValueDiffRow[] =
    demoRows.value ?? [
      {
        keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiffDemo\\Preferences',
        valueName: 'Theme',
        status: 'modified',
        left: { name: 'Theme', valueType: 'string', dataDisplay: 'light', rawHex: '' },
        right: { name: 'Theme', valueType: 'string', dataDisplay: 'dark', rawHex: '' },
      },
      {
        keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiffDemo\\Preferences',
        valueName: 'FontSize',
        status: 'modified',
        left: { name: 'FontSize', valueType: 'dword', dataDisplay: '0x0000000d (13)', rawHex: '0d,00,00,00' },
        right: { name: 'FontSize', valueType: 'dword', dataDisplay: '0x0000000f (15)', rawHex: '0f,00,00,00' },
      },
      {
        keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiffDemo\\Preferences',
        valueName: 'AutoBackup',
        status: 'rightOnly',
        left: null,
        right: { name: 'AutoBackup', valueType: 'dword', dataDisplay: '0x00000001 (1)', rawHex: '01,00,00,00' },
      },
      {
        keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiffDemo\\Preferences',
        valueName: 'LegacyFlag',
        status: 'leftOnly',
        left: { name: 'LegacyFlag', valueType: 'dword', dataDisplay: '0x00000000 (0)', rawHex: '00,00,00,00' },
        right: null,
      },
      {
        keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiffDemo\\Paths',
        valueName: '@',
        status: 'equal',
        left: { name: '@', valueType: 'expandString', dataDisplay: '%USERPROFILE%\\Documents', rawHex: '' },
        right: { name: '@', valueType: 'expandString', dataDisplay: '%USERPROFILE%\\Documents', rawHex: '' },
      },
      {
        keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiffDemo\\Paths',
        valueName: 'SearchRoots',
        status: 'modified',
        left: { name: 'SearchRoots', valueType: 'multiString', dataDisplay: 'C:\\Work\\Alpha\nC:\\Work\\Beta', rawHex: '' },
        right: { name: 'SearchRoots', valueType: 'multiString', dataDisplay: 'C:\\Work\\Alpha\nC:\\Work\\Release', rawHex: '' },
      },
      {
        keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiffDemo\\Security',
        valueName: 'HashSalt',
        status: 'equal',
        left: { name: 'HashSalt', valueType: 'binary', dataDisplay: '4a 9f 10 c2', rawHex: '4a,9f,10,c2' },
        right: { name: 'HashSalt', valueType: 'binary', dataDisplay: '4a 9f 10 c2', rawHex: '4a,9f,10,c2' },
      },
    ];
  demoRows.value = rows;
  const keySet = new Set<string>();
  const diffKeySet = new Set<string>();
  let equalValues = 0;
  let modifiedValues = 0;
  let leftOnlyValues = 0;
  let rightOnlyValues = 0;
  for (const r of rows) {
    keySet.add(r.keyPath);
    if (r.status === 'equal') equalValues++;
    else {
      diffKeySet.add(r.keyPath);
      if (r.status === 'modified') modifiedValues++;
      else if (r.status === 'leftOnly') leftOnlyValues++;
      else if (r.status === 'rightOnly') rightOnlyValues++;
    }
  }
  return {
    leftSource: DEMO_REG_LEFT,
    rightSource: DEMO_REG_RIGHT,
    leftIsLive: false,
    rightIsLive: false,
    totalKeys: keySet.size,
    diffKeys: diffKeySet.size,
    equalValues,
    modifiedValues,
    leftOnlyValues,
    rightOnlyValues,
    rows,
    keyPaths: Array.from(keySet).sort(),
  };
}

function valueTypeBadgeLabel(vt?: RegValueType | null): string {
  switch (vt) {
    case 'string':
      return 'REG_SZ';
    case 'expandString':
      return 'REG_EXPAND_SZ';
    case 'dword':
      return 'REG_DWORD';
    case 'qword':
      return 'REG_QWORD';
    case 'multiString':
      return 'REG_MULTI_SZ';
    case 'binary':
      return 'REG_BINARY';
    case 'none':
      return 'REG_NONE';
    case 'deleteMarker':
      return 'DELETE';
    default:
      return 'REG_SZ';
  }
}

function valueTypeBadgeClass(vt?: RegValueType | null): string {
  switch (vt) {
    case 'dword':
    case 'qword':
      return 'blue';
    case 'binary':
    case 'none':
      return 'purple';
    case 'expandString':
    case 'multiString':
      return 'green';
    case 'deleteMarker':
      return 'red';
    default:
      return '';
  }
}

function displayValueName(name: string): string {
  return !name || name === '@' ? tr('(默认)', '(Default)') : name;
}

function formatEntryDisplay(entry: RegValueEntry | null): string {
  if (!entry) return '—';
  if (entry.valueType === 'binary' || entry.valueType === 'none') {
    return entry.dataDisplay || entry.rawHex || '(empty)';
  }
  return entry.dataDisplay;
}

function formatStatusLabel(status: RegDiffStatus): string {
  switch (status) {
    case 'equal':
      return tr('相同', 'Equal');
    case 'modified':
      return tr('已修改', 'Modified');
    case 'leftOnly':
      return tr('仅左侧', 'Left Only');
    case 'rightOnly':
      return tr('仅右侧', 'Right Only');
  }
}

const hiveQuickOptions = computed(() => {
  const opts: Array<{ label: string; value: string }> = [];
  if (liveHives.value.length === 0) return opts;
  opts.push({ label: 'HKCU\\Software', value: 'reg://HKEY_CURRENT_USER\\Software' });
  opts.push({ label: 'HKCU\\Environment', value: 'reg://HKEY_CURRENT_USER\\Environment' });
  for (const h of liveHives.value) {
    opts.push({ label: h, value: `reg://${h}` });
  }
  return opts;
});

function applyQuickHive(side: 'left' | 'right') {
  const chosen = side === 'left' ? leftHivePick.value : rightHivePick.value;
  if (!chosen) return;
  if (side === 'left') {
    leftInput.value = chosen;
    leftHivePick.value = '';
  } else {
    rightInput.value = chosen;
    rightHivePick.value = '';
  }
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) {
    void runCompare();
  }
}

async function browseRegFile(side: 'left' | 'right') {
  const title =
    side === 'left'
      ? tr('选择左侧 .reg 注册表文件', 'Select Left .reg Registry File')
      : tr('选择右侧 .reg 注册表文件', 'Select Right .reg Registry File');
  const picked = await pickFile(title, 'Registry Files', ['reg']);
  if (!picked) return;
  if (side === 'left') leftInput.value = picked;
  else rightInput.value = picked;
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) {
    void runCompare();
  }
}

function swapSides() {
  const prevL = leftInput.value;
  leftInput.value = rightInput.value;
  rightInput.value = prevL;
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) {
    void runCompare();
  }
}

function loadSampleDemo() {
  demoRows.value = null;
  leftInput.value = DEMO_REG_LEFT;
  rightInput.value = DEMO_REG_RIGHT;
  emit('update-paths', DEMO_REG_LEFT, DEMO_REG_RIGHT);
  void runCompare();
}

async function runCompare() {
  const left = leftInput.value.trim();
  const right = rightInput.value.trim();
  if (!left || !right) {
    errorMsg.value = tr('请同时指定左侧与右侧注册表路径或 .reg 文件', 'Please specify both Left and Right registry sources or .reg files');
    return;
  }
  loading.value = true;
  errorMsg.value = '';
  try {
    emit('update-paths', left, right);
    const res = isDemoMode.value
      ? buildDemoCompareResult()
      : await compareRegistrySources(left, right, maxDepth.value);
    result.value = res;
    if (
      selectedKeyPath.value &&
      !res.keyPaths.some((k) => k.toLowerCase() === selectedKeyPath.value.toLowerCase())
    ) {
      selectedKeyPath.value = '';
    }
    emit(
      'status',
      `${tr('注册表对比', 'Registry Compare')}: ${res.totalKeys} ${tr('个键', 'keys')} · ${res.diffKeys} ${tr('个差异键', 'diff keys')} · ${res.modifiedValues} ${tr('处修改', 'modified')}`,
    );
  } catch (err) {
    const msg = localizeDisplayText(formatUserError(err));
    errorMsg.value = msg;
    emit('notify', msg, 'error');
  } finally {
    loading.value = false;
  }
}

// Build hierarchical key path tree with subtree diff counts
const keyTreeNodes = computed<RegTreeNode[]>(() => {
  const res = result.value;
  if (!res) return [];

  const actualKeys = new Set(res.keyPaths.map((k) => k.toLowerCase()));
  const nodeMap = new Map<
    string,
    {
      path: string;
      name: string;
      depth: number;
      parentPath: string;
      children: Set<string>;
      isActualKey: boolean;
      modified: number;
      leftOnly: number;
      rightOnly: number;
    }
  >();

  const ensurePath = (fullPath: string) => {
    const segments = fullPath.split('\\').filter(Boolean);
    let acc = '';
    for (let i = 0; i < segments.length; i++) {
      const parent = acc;
      acc = acc ? `${acc}\\${segments[i]}` : segments[i];
      const lower = acc.toLowerCase();
      if (!nodeMap.has(lower)) {
        nodeMap.set(lower, {
          path: acc,
          name: segments[i],
          depth: i,
          parentPath: parent,
          children: new Set(),
          isActualKey: actualKeys.has(lower),
          modified: 0,
          leftOnly: 0,
          rightOnly: 0,
        });
      } else if (actualKeys.has(lower)) {
        nodeMap.get(lower)!.isActualKey = true;
      }
      if (parent) {
        nodeMap.get(parent.toLowerCase())?.children.add(lower);
      }
    }
  };

  for (const kp of res.keyPaths) {
    ensurePath(kp);
  }
  for (const row of res.rows) {
    ensurePath(row.keyPath);
    if (row.status === 'equal') continue;
    // Bubble diff counts up to ancestor nodes
    const segs = row.keyPath.split('\\').filter(Boolean);
    let acc = '';
    for (const seg of segs) {
      acc = acc ? `${acc}\\${seg}` : seg;
      const entry = nodeMap.get(acc.toLowerCase());
      if (!entry) continue;
      if (row.status === 'modified') entry.modified += 1;
      else if (row.status === 'leftOnly') entry.leftOnly += 1;
      else if (row.status === 'rightOnly') entry.rightOnly += 1;
    }
  }

  // DFS flatten respecting collapsed state and active filter
  const out: RegTreeNode[] = [];
  const roots = Array.from(nodeMap.values())
    .filter((n) => n.depth === 0)
    .sort((a, b) => a.name.localeCompare(b.name));

  const matchesTreeFilter = (n: { modified: number; leftOnly: number; rightOnly: number }) => {
    if (filterMode.value === 'all') return true;
    if (filterMode.value === 'diff') return n.modified + n.leftOnly + n.rightOnly > 0;
    if (filterMode.value === 'modified') return n.modified > 0;
    if (filterMode.value === 'leftOnly') return n.leftOnly > 0;
    if (filterMode.value === 'rightOnly') return n.rightOnly > 0;
    return true;
  };

  const visit = (lowerKey: string) => {
    const node = nodeMap.get(lowerKey);
    if (!node || !matchesTreeFilter(node)) return;
    const childKeys = Array.from(node.children)
      .filter((ck) => {
        const c = nodeMap.get(ck);
        return c ? matchesTreeFilter(c) : false;
      })
      .sort((a, b) => {
        const na = nodeMap.get(a)?.name ?? a;
        const nb = nodeMap.get(b)?.name ?? b;
        return na.localeCompare(nb);
      });
    out.push({
      path: node.path,
      name: node.name,
      depth: node.depth,
      hasChildren: childKeys.length > 0,
      isActualKey: node.isActualKey,
      diffCount: node.modified + node.leftOnly + node.rightOnly,
      modifiedCount: node.modified,
      leftOnlyCount: node.leftOnly,
      rightOnlyCount: node.rightOnly,
    });
    if (!collapsedNodes.value.has(node.path.toLowerCase())) {
      for (const ck of childKeys) visit(ck);
    }
  };

  for (const r of roots) {
    visit(r.path.toLowerCase());
  }
  return out;
});

function toggleNodeCollapse(nodePath: string) {
  const key = nodePath.toLowerCase();
  const next = new Set(collapsedNodes.value);
  if (next.has(key)) next.delete(key);
  else next.add(key);
  collapsedNodes.value = next;
}

function expandAllKeys() {
  collapsedNodes.value = new Set();
}

function collapseAllKeys() {
  const next = new Set<string>();
  for (const n of keyTreeNodes.value) {
    if (n.hasChildren) next.add(n.path.toLowerCase());
  }
  collapsedNodes.value = next;
}

const filteredRows = computed<RegValueDiffRow[]>(() => {
  const res = result.value;
  if (!res) return [];
  const q = searchQuery.value.trim().toLowerCase();
  const selLower = selectedKeyPath.value.toLowerCase();

  return res.rows.filter((row) => {
    if (filterMode.value === 'diff' && row.status === 'equal') return false;
    if (filterMode.value === 'modified' && row.status !== 'modified') return false;
    if (filterMode.value === 'leftOnly' && row.status !== 'leftOnly') return false;
    if (filterMode.value === 'rightOnly' && row.status !== 'rightOnly') return false;

    if (selLower) {
      const rowKeyLower = row.keyPath.toLowerCase();
      if (includeSubkeys.value) {
        if (rowKeyLower !== selLower && !rowKeyLower.startsWith(`${selLower}\\`)) return false;
      } else if (rowKeyLower !== selLower) {
        return false;
      }
    }

    if (q) {
      const hay = [
        row.keyPath,
        row.valueName,
        row.left?.dataDisplay ?? '',
        row.left?.rawHex ?? '',
        row.right?.dataDisplay ?? '',
        row.right?.rawHex ?? '',
        valueTypeBadgeLabel(row.left?.valueType ?? row.right?.valueType),
      ]
        .join('\n')
        .toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });
});

function applyDemoOp(side: 'left' | 'right', op: RegEditOp): number {
  if (!demoRows.value) return 0;
  const rows = [...demoRows.value];
  const kpLower = op.keyPath.toLowerCase();
  const vnLower = (op.valueName ?? '').toLowerCase();

  const recomputeStatus = (l: RegValueEntry | null, r: RegValueEntry | null): RegDiffStatus => {
    if (l && r) {
      return l.valueType === r.valueType && l.dataDisplay === r.dataDisplay ? 'equal' : 'modified';
    }
    return l ? 'leftOnly' : 'rightOnly';
  };

  if (op.deleteKey) {
    const nextRows: RegValueDiffRow[] = [];
    for (const r of rows) {
      if (r.keyPath.toLowerCase() === kpLower || r.keyPath.toLowerCase().startsWith(`${kpLower}\\`)) {
        const l = side === 'left' ? null : r.left;
        const rr = side === 'right' ? null : r.right;
        if (l || rr) nextRows.push({ ...r, left: l, right: rr, status: recomputeStatus(l, rr) });
      } else {
        nextRows.push(r);
      }
    }
    demoRows.value = nextRows;
    return 1;
  }

  const idx = rows.findIndex(
    (r) => r.keyPath.toLowerCase() === kpLower && r.valueName.toLowerCase() === vnLower,
  );
  if (op.deleteValue) {
    if (idx >= 0) {
      const cur = rows[idx];
      const l = side === 'left' ? null : cur.left;
      const rr = side === 'right' ? null : cur.right;
      if (!l && !rr) rows.splice(idx, 1);
      else rows[idx] = { ...cur, left: l, right: rr, status: recomputeStatus(l, rr) };
      demoRows.value = rows;
      return 1;
    }
    return 0;
  }

  const newEntry: RegValueEntry = {
    name: op.valueName || '@',
    valueType: op.valueType || 'string',
    dataDisplay: op.dataDisplay ?? '',
    rawHex: op.valueType === 'binary' || op.valueType === 'none' ? (op.dataDisplay ?? '') : '',
  };
  if (idx >= 0) {
    const cur = rows[idx];
    const l = side === 'left' ? newEntry : cur.left;
    const rr = side === 'right' ? newEntry : cur.right;
    rows[idx] = { ...cur, left: l, right: rr, status: recomputeStatus(l, rr) };
  } else {
    const l = side === 'left' ? newEntry : null;
    const rr = side === 'right' ? newEntry : null;
    rows.push({
      keyPath: op.keyPath,
      valueName: newEntry.name,
      left: l,
      right: rr,
      status: recomputeStatus(l, rr),
    });
  }
  demoRows.value = rows;
  return 1;
}

async function executeRegOp(side: 'left' | 'right', op: RegEditOp, successLabel: string) {
  if (editingBusy.value) return;
  const target = side === 'left' ? leftInput.value.trim() : rightInput.value.trim();
  if (!target) return;
  editingBusy.value = true;
  try {
    if (isDemoMode.value) {
      applyDemoOp(side, op);
    } else {
      await applyRegEdits(target, [op]);
    }
    emit('notify', successLabel, 'success');
    await runCompare();
  } catch (err) {
    emit('notify', localizeDisplayText(formatUserError(err)), 'error');
  } finally {
    editingBusy.value = false;
  }
}

async function copyRowSide(row: RegValueDiffRow, direction: 'leftToRight' | 'rightToLeft') {
  const srcEntry = direction === 'leftToRight' ? row.left : row.right;
  const targetSide: 'left' | 'right' = direction === 'leftToRight' ? 'right' : 'left';
  if (!srcEntry) {
    const ok = await appConfirm(
      `${tr('源侧不存在此值，将在目标侧删除键值', 'Value does not exist on the source side; this will delete it on the target side')}:\n${row.keyPath}\\${displayValueName(row.valueName)}`,
      {
        title: tr('确认删除注册表值', 'Confirm Delete Registry Value'),
        confirmText: tr('删除', 'Delete'),
        danger: true,
      },
    );
    if (!ok) return;
    await executeRegOp(
      targetSide,
      { keyPath: row.keyPath, valueName: row.valueName, deleteValue: true },
      tr('已同步删除目标侧注册表值', 'Deleted registry value on target side'),
    );
    return;
  }
  const dataVal =
    srcEntry.valueType === 'binary' || srcEntry.valueType === 'none'
      ? srcEntry.rawHex || srcEntry.dataDisplay
      : srcEntry.dataDisplay;
  await executeRegOp(
    targetSide,
    {
      keyPath: row.keyPath,
      valueName: row.valueName,
      valueType: srcEntry.valueType,
      dataDisplay: dataVal,
      deleteValue: srcEntry.valueType === 'deleteMarker',
    },
    direction === 'leftToRight'
      ? tr('已将注册表值复制到右侧', 'Copied registry value Left → Right')
      : tr('已将注册表值复制到左侧', 'Copied registry value Right → Left'),
  );
}

async function deleteRowValue(row: RegValueDiffRow, side: 'left' | 'right') {
  const sideName = side === 'left' ? t('leftSide') : t('rightSide');
  const ok = await appConfirm(
    `${tr('确定从目标侧删除此注册表值吗？', 'Delete this registry value from the selected side?')}\n[${sideName}] ${row.keyPath}\n${displayValueName(row.valueName)}`,
    {
      title: tr('删除注册表值', 'Delete Registry Value'),
      confirmText: tr('删除', 'Delete'),
      danger: true,
    },
  );
  if (!ok) return;
  await executeRegOp(
    side,
    { keyPath: row.keyPath, valueName: row.valueName, deleteValue: true },
    `${tr('已删除注册表值', 'Deleted registry value')}: ${displayValueName(row.valueName)}`,
  );
}

async function deleteSelectedKey(side: 'left' | 'right') {
  const kp = selectedKeyPath.value.trim();
  if (!kp) return;
  const sideName = side === 'left' ? t('leftSide') : t('rightSide');
  const ok = await appConfirm(
    `${tr('确定删除整个注册表键及其所有键值吗？此操作不可撤销。', 'Delete the entire registry key and all its values? This cannot be undone.')}\n[${sideName}] ${kp}`,
    {
      title: tr('删除注册表键', 'Delete Registry Key'),
      confirmText: tr('删除键', 'Delete Key'),
      danger: true,
    },
  );
  if (!ok) return;
  await executeRegOp(
    side,
    { keyPath: kp, deleteKey: true },
    `${tr('已删除注册表键', 'Deleted registry key')}: ${kp}`,
  );
}

function openValueEditor(side: 'left' | 'right', row?: RegValueDiffRow) {
  editorSide.value = side;
  if (row) {
    const entry = side === 'left' ? row.left : row.right;
    const fallbackEntry = row.left ?? row.right;
    editorIsNew.value = !entry;
    editorKeyPath.value = row.keyPath;
    editorValueName.value = row.valueName;
    editorValueType.value =
      entry?.valueType && entry.valueType !== 'deleteMarker'
        ? entry.valueType
        : fallbackEntry?.valueType && fallbackEntry.valueType !== 'deleteMarker'
          ? fallbackEntry.valueType
          : 'string';
    editorDataDisplay.value = entry
      ? entry.valueType === 'binary' || entry.valueType === 'none'
        ? entry.rawHex || entry.dataDisplay
        : entry.dataDisplay
      : '';
  } else {
    editorIsNew.value = true;
    editorKeyPath.value =
      selectedKeyPath.value || result.value?.keyPaths[0] || 'HKEY_CURRENT_USER\\Software\\MyApp';
    editorValueName.value = '';
    editorValueType.value = 'string';
    editorDataDisplay.value = '';
  }
  editorOpen.value = true;
}

async function submitValueEditor() {
  const kp = editorKeyPath.value.trim();
  if (!kp) {
    emit('notify', tr('请输入注册表键路径', 'Please enter a registry key path'), 'error');
    return;
  }
  const vn = editorValueName.value.trim() || '@';
  editorOpen.value = false;
  await executeRegOp(
    editorSide.value,
    {
      keyPath: kp,
      valueName: vn,
      valueType: editorValueType.value,
      dataDisplay: editorDataDisplay.value,
      deleteValue: false,
      deleteKey: false,
    },
    `${tr('已保存注册表键值', 'Saved registry value')}: ${displayValueName(vn)}`,
  );
}

watch(
  () => [props.leftPath, props.rightPath, props.refreshNonce] as const,
  ([newL, newR]) => {
    const lChanged = newL !== leftInput.value;
    const rChanged = newR !== rightInput.value;
    if (lChanged) leftInput.value = newL || '';
    if (rChanged) rightInput.value = newR || '';
    if (leftInput.value.trim() && rightInput.value.trim()) {
      void runCompare();
    }
  },
  { immediate: true },
);

onMounted(async () => {
  try {
    liveHives.value = await listLiveRegistryHives();
  } catch {
    liveHives.value = [];
  }
});
</script>

<template>
  <div class="session-view reg-view" data-testid="registry-compare-view">
    <!-- Top Action Toolbar -->
    <div class="session-toolbar">
      <button
        type="button"
        class="btn primary sm"
        data-testid="btn-reg-compare"
        :disabled="loading || !leftInput.trim() || !rightInput.trim()"
        @click="runCompare"
      >
        <Icon name="refresh" :size="12" />
        {{ loading ? tr('比对中...', 'Comparing...') : tr('开始对比', 'Compare') }}
      </button>
      <button type="button" class="btn sm" :title="tr('交换左右两侧', 'Swap Left & Right')" @click="swapSides">
        <Icon name="swap" :size="12" /> {{ tr('交换', 'Swap') }}
      </button>
      <button
        type="button"
        class="btn sm"
        :disabled="!leftInput.trim() && !rightInput.trim()"
        @click="emit('save-session', leftInput.trim(), rightInput.trim())"
      >
        <Icon name="save" :size="12" /> {{ t('saveSession') }}
      </button>

      <div class="toolbar-sep" />

      <!-- Filter Pills -->
      <div class="reg-filter-group" role="group">
        <button
          type="button"
          class="btn sm"
          :class="{ active: filterMode === 'all' }"
          @click="filterMode = 'all'"
        >
          {{ tr('全部', 'All') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ active: filterMode === 'diff' }"
          @click="filterMode = 'diff'"
        >
          {{ tr('仅差异', 'Diff Only') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ active: filterMode === 'modified' }"
          @click="filterMode = 'modified'"
        >
          {{ tr('已修改', 'Modified') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ active: filterMode === 'leftOnly' }"
          @click="filterMode = 'leftOnly'"
        >
          {{ tr('仅左侧', 'Left Only') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ active: filterMode === 'rightOnly' }"
          @click="filterMode = 'rightOnly'"
        >
          {{ tr('仅右侧', 'Right Only') }}
        </button>
      </div>

      <div class="toolbar-sep" />

      <label class="reg-depth-label">
        <span>{{ tr('最大深度', 'Max Depth') }}</span>
        <select v-model.number="maxDepth" class="select reg-depth-select">
          <option v-for="d in [1, 2, 3, 4, 5, 6, 7, 8]" :key="d" :value="d">{{ d }}</option>
        </select>
      </label>

      <input
        v-model="searchQuery"
        class="input reg-search-input"
        data-testid="reg-search-input"
        :placeholder="tr('搜索键路径、值名称或值数据...', 'Search key, value name or data...')"
      />

      <button
        v-if="result"
        type="button"
        class="btn sm"
        data-testid="btn-reg-add-value"
        :disabled="editingBusy"
        @click="openValueEditor('right')"
      >
        <Icon name="plus" :size="12" /> {{ tr('新增键值', 'Add Value') }}
      </button>
    </div>

    <!-- Dual Path Input Bar (.reg files + Live Windows Registry Hive Quick-Picker) -->
    <div class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input
          v-model="leftInput"
          class="input mono"
          data-testid="reg-left-input"
          :placeholder="tr('输入 .reg 文件路径或 reg://HKCU\\Software\\...', 'Path to .reg file or reg://HKCU\\Software\\...')"
          @keydown.enter="runCompare"
        />
        <select
          v-if="hiveQuickOptions.length > 0"
          v-model="leftHivePick"
          class="select reg-hive-select"
          data-testid="reg-left-hive-select"
          :title="tr('选择本机实时注册表分支', 'Pick Live Registry Hive')"
          @change="applyQuickHive('left')"
        >
          <option value="">{{ tr('实时分支...', 'Live Hive...') }}</option>
          <option v-for="opt in hiveQuickOptions" :key="`lh-${opt.value}`" :value="opt.value">
            {{ opt.label }}
          </option>
        </select>
        <button type="button" class="btn sm" @click="browseRegFile('left')">
          <Icon name="folder" :size="12" /> .reg
        </button>
      </div>

      <button type="button" class="btn ghost sm" :title="tr('交换左右两侧', 'Swap Left & Right')" @click="swapSides">
        <Icon name="swap" :size="13" />
      </button>

      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input
          v-model="rightInput"
          class="input mono"
          data-testid="reg-right-input"
          :placeholder="tr('输入 .reg 文件路径或 reg://HKCU\\Software\\...', 'Path to .reg file or reg://HKCU\\Software\\...')"
          @keydown.enter="runCompare"
        />
        <select
          v-if="hiveQuickOptions.length > 0"
          v-model="rightHivePick"
          class="select reg-hive-select"
          data-testid="reg-right-hive-select"
          :title="tr('选择本机实时注册表分支', 'Pick Live Registry Hive')"
          @change="applyQuickHive('right')"
        >
          <option value="">{{ tr('实时分支...', 'Live Hive...') }}</option>
          <option v-for="opt in hiveQuickOptions" :key="`rh-${opt.value}`" :value="opt.value">
            {{ opt.label }}
          </option>
        </select>
        <button type="button" class="btn sm" @click="browseRegFile('right')">
          <Icon name="folder" :size="12" /> .reg
        </button>
      </div>
    </div>

    <!-- Summary Stats Bar -->
    <div v-if="result" class="reg-stats-bar" data-testid="reg-stats-bar">
      <span class="stat-pill">{{ tr('总键数', 'Total Keys') }}: {{ result.totalKeys }}</span>
      <span class="stat-pill amber">{{ tr('差异键', 'Diff Keys') }}: {{ result.diffKeys }}</span>
      <span class="stat-pill green">{{ tr('相同值', 'Equal') }}: {{ result.equalValues }}</span>
      <span class="stat-pill red">{{ tr('已修改', 'Modified') }}: {{ result.modifiedValues }}</span>
      <span class="stat-pill blue">{{ tr('仅左侧', 'Left Only') }}: {{ result.leftOnlyValues }}</span>
      <span class="stat-pill purple">{{ tr('仅右侧', 'Right Only') }}: {{ result.rightOnlyValues }}</span>
      <span v-if="result.leftIsLive || result.rightIsLive" class="reg-live-note">
        {{ tr('安全保护：实时注册表写入仅允许 HKEY_CURRENT_USER 子键', 'Safety guard: live registry edits are restricted to HKEY_CURRENT_USER subkeys') }}
      </span>
    </div>

    <div v-if="errorMsg" class="reg-error-bar" role="alert">
      <span>{{ errorMsg }}</span>
    </div>

    <!-- Empty State -->
    <div v-if="!result && !loading" class="empty-state">
      <Icon name="sliders" :size="36" style="opacity: 0.55" />
      <h3 style="margin: 0">{{ tr('注册表对比与编辑', 'Registry Compare & Edit') }}</h3>
      <p style="margin: 0; max-width: 480px; line-height: 1.6">
        {{
          tr(
            '选择两份 .reg 注册表导出文件，或在 Windows 上直接输入 reg://HKCU\\Software\\... 对比本机实时注册表分支，支持按类型编辑与双向同步键值。',
            'Choose two .reg export files, or enter reg://HKCU\\Software\\... on Windows to compare live registry hives with typed value editing and sync.',
          )
        }}
      </p>
      <div style="display: flex; gap: 8px; flex-wrap: wrap; justify-content: center; margin-top: 6px">
        <button type="button" class="btn primary" @click="browseRegFile('left')">
          <Icon name="folder" :size="13" /> {{ tr('选择左侧 .reg 文件', 'Open Left .reg') }}
        </button>
        <button type="button" class="btn" @click="loadSampleDemo">
          <Icon name="sparkle" :size="13" /> {{ tr('加载示例注册表对比', 'Load Sample Registry Demo') }}
        </button>
      </div>
    </div>

    <!-- Split Workspace: Collapsible Key Path Tree (Left) + Side-by-Side Value Diff Table (Right) -->
    <div v-else-if="result" class="reg-split">
      <!-- Left Collapsible Key Tree -->
      <aside class="reg-tree-pane" data-testid="reg-key-tree">
        <div class="reg-tree-head">
          <strong>{{ tr('键路径树', 'Key Path Tree') }}</strong>
          <div class="reg-tree-head-actions">
            <button type="button" class="btn ghost sm" :title="tr('全部展开', 'Expand All')" @click="expandAllKeys">
              +
            </button>
            <button type="button" class="btn ghost sm" :title="tr('全部折叠', 'Collapse All')" @click="collapseAllKeys">
              −
            </button>
          </div>
        </div>

        <div class="reg-tree-opts">
          <button
            type="button"
            class="reg-tree-item"
            :class="{ active: !selectedKeyPath }"
            @click="selectedKeyPath = ''"
          >
            <span class="reg-tree-name">{{ tr('全部键', 'All Keys') }} ({{ result.totalKeys }})</span>
          </button>
          <label class="reg-subkey-check">
            <input v-model="includeSubkeys" type="checkbox" />
            <span>{{ tr('包含子键', 'Include Subkeys') }}</span>
          </label>
        </div>

        <div class="reg-tree-scroll">
          <div
            v-for="node in keyTreeNodes"
            :key="node.path"
            class="reg-tree-item"
            :class="{ active: selectedKeyPath.toLowerCase() === node.path.toLowerCase() }"
            :style="{ paddingLeft: `${8 + node.depth * 14}px` }"
            :title="node.path"
            @click="selectedKeyPath = node.path"
          >
            <button
              v-if="node.hasChildren"
              type="button"
              class="reg-tree-chevron"
              :aria-label="collapsedNodes.has(node.path.toLowerCase()) ? tr('展开', 'Expand') : tr('折叠', 'Collapse')"
              @click.stop="toggleNodeCollapse(node.path)"
            >
              <Icon
                :name="collapsedNodes.has(node.path.toLowerCase()) ? 'chevronRight' : 'chevronDown'"
                :size="11"
              />
            </button>
            <span v-else class="reg-tree-spacer" />
            <span class="reg-tree-name mono">{{ node.name }}</span>
            <span v-if="node.diffCount > 0" class="reg-tree-dot" :title="`${node.diffCount}`">
              {{ node.diffCount }}
            </span>
          </div>
        </div>

        <div v-if="selectedKeyPath" class="reg-tree-footer">
          <div class="reg-selected-key mono" :title="selectedKeyPath">{{ selectedKeyPath }}</div>
          <div class="reg-tree-footer-btns">
            <button
              type="button"
              class="btn sm danger"
              :disabled="editingBusy"
              @click="deleteSelectedKey('left')"
            >
              {{ tr('删左键', 'Del Left Key') }}
            </button>
            <button
              type="button"
              class="btn sm danger"
              :disabled="editingBusy"
              @click="deleteSelectedKey('right')"
            >
              {{ tr('删右键', 'Del Right Key') }}
            </button>
          </div>
        </div>
      </aside>

      <!-- Right Side-by-Side Typed Value Diff Table -->
      <section class="reg-table-pane">
        <div class="reg-table-scroll">
          <table class="reg-table" data-testid="reg-value-table">
            <thead>
              <tr>
                <th style="width: 24%">{{ tr('键 / 值名称', 'Key / Value Name') }}</th>
                <th style="width: 11%">{{ tr('类型', 'Type') }}</th>
                <th style="width: 26%">{{ tr('左侧值', 'Left Value') }}</th>
                <th style="width: 13%; text-align: center">{{ tr('操作', 'Actions') }}</th>
                <th style="width: 26%">{{ tr('右侧值', 'Right Value') }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="filteredRows.length === 0">
                <td colspan="5" class="reg-table-empty">
                  {{ tr('当前筛选条件下没有匹配的注册表值', 'No registry values match the current filter') }}
                </td>
              </tr>
              <tr
                v-for="row in filteredRows"
                :key="`${row.keyPath}\0${row.valueName}`"
                class="reg-row"
                :class="`status-${row.status}`"
              >
                <td class="reg-cell-name">
                  <div class="reg-val-name mono">{{ displayValueName(row.valueName) }}</div>
                  <div class="reg-key-sub mono" :title="row.keyPath">{{ row.keyPath }}</div>
                </td>
                <td>
                  <span
                    class="stat-pill mono reg-type-pill"
                    :class="valueTypeBadgeClass(row.left?.valueType ?? row.right?.valueType)"
                  >
                    {{ valueTypeBadgeLabel(row.left?.valueType ?? row.right?.valueType) }}
                  </span>
                  <div class="reg-status-sub">{{ formatStatusLabel(row.status) }}</div>
                </td>
                <td class="reg-cell-val mono" :class="{ missing: !row.left }">
                  <div class="reg-val-text" :title="formatEntryDisplay(row.left)">
                    {{ formatEntryDisplay(row.left) }}
                  </div>
                  <div class="reg-cell-hover-acts">
                    <button
                      type="button"
                      class="btn ghost sm"
                      :title="tr('编辑左侧值', 'Edit Left Value')"
                      :disabled="editingBusy"
                      @click="openValueEditor('left', row)"
                    >
                      <Icon name="edit" :size="11" />
                    </button>
                    <button
                      v-if="row.left"
                      type="button"
                      class="btn ghost sm danger"
                      :title="tr('删除左侧值', 'Delete Left Value')"
                      :disabled="editingBusy"
                      @click="deleteRowValue(row, 'left')"
                    >
                      <Icon name="trash" :size="11" />
                    </button>
                  </div>
                </td>
                <td class="reg-cell-actions">
                  <div class="reg-sync-btns">
                    <button
                      type="button"
                      class="btn sm"
                      :title="tr('复制 左侧 → 右侧', 'Copy Left → Right')"
                      :disabled="editingBusy || row.status === 'equal'"
                      @click="copyRowSide(row, 'leftToRight')"
                    >
                      →
                    </button>
                    <button
                      type="button"
                      class="btn sm"
                      :title="tr('复制 右侧 → 左侧', 'Copy Right → Left')"
                      :disabled="editingBusy || row.status === 'equal'"
                      @click="copyRowSide(row, 'rightToLeft')"
                    >
                      ←
                    </button>
                  </div>
                </td>
                <td class="reg-cell-val mono" :class="{ missing: !row.right }">
                  <div class="reg-val-text" :title="formatEntryDisplay(row.right)">
                    {{ formatEntryDisplay(row.right) }}
                  </div>
                  <div class="reg-cell-hover-acts">
                    <button
                      type="button"
                      class="btn ghost sm"
                      :title="tr('编辑右侧值', 'Edit Right Value')"
                      :disabled="editingBusy"
                      @click="openValueEditor('right', row)"
                    >
                      <Icon name="edit" :size="11" />
                    </button>
                    <button
                      v-if="row.right"
                      type="button"
                      class="btn ghost sm danger"
                      :title="tr('删除右侧值', 'Delete Right Value')"
                      :disabled="editingBusy"
                      @click="deleteRowValue(row, 'right')"
                    >
                      <Icon name="trash" :size="11" />
                    </button>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </section>
    </div>

    <!-- Inline Value Edit Modal -->
    <div v-if="editorOpen" class="modal-backdrop" @mousedown.self="editorOpen = false">
      <div class="modal-card" role="dialog" aria-modal="true" style="width: 500px">
        <div class="modal-header">
          <span>
            {{ editorIsNew ? tr('新增注册表值', 'Add Registry Value') : tr('编辑注册表值', 'Edit Registry Value') }}
          </span>
          <button type="button" class="btn ghost sm" :aria-label="t('close')" @click="editorOpen = false">
            <Icon name="close" :size="14" />
          </button>
        </div>
        <form class="modal-body reg-edit-form" @submit.prevent="submitValueEditor">
          <label class="reg-form-row">
            <span>{{ tr('目标侧', 'Target Side') }}</span>
            <select v-model="editorSide" class="select">
              <option value="left">{{ t('leftSide') }} ({{ leftInput }})</option>
              <option value="right">{{ t('rightSide') }} ({{ rightInput }})</option>
            </select>
          </label>
          <label class="reg-form-row">
            <span>{{ tr('键路径', 'Key Path') }}</span>
            <input v-model="editorKeyPath" required class="input mono" placeholder="HKEY_CURRENT_USER\Software\..." />
          </label>
          <div class="reg-edit-grid-2">
            <label class="reg-form-row">
              <span>{{ tr('值名称（留空或 @ 表示默认值）', 'Value Name (@ or blank for Default)') }}</span>
              <input v-model="editorValueName" class="input mono" placeholder="@" />
            </label>
            <label class="reg-form-row">
              <span>{{ tr('值类型', 'Value Type') }}</span>
              <select v-model="editorValueType" class="select mono">
                <option v-for="opt in VALUE_TYPE_OPTIONS" :key="opt.value" :value="opt.value">
                  {{ opt.label }}
                </option>
              </select>
            </label>
          </div>
          <label class="reg-form-row">
            <span>{{ tr('值数据', 'Value Data') }}</span>
            <textarea
              v-model="editorDataDisplay"
              rows="4"
              class="input mono reg-edit-textarea"
              :placeholder="
                editorValueType === 'dword' || editorValueType === 'qword'
                  ? '0x00000001 / 1'
                  : editorValueType === 'binary'
                    ? '01,02,0a,ff'
                    : ''
              "
            />
          </label>
          <div class="modal-footer" style="margin: 6px -16px -16px">
            <button type="button" class="btn" @click="editorOpen = false">{{ t('cancel') }}</button>
            <button type="submit" class="btn primary" :disabled="editingBusy">{{ t('save') }}</button>
          </div>
        </form>
      </div>
    </div>
  </div>
</template>

<style scoped>
.reg-filter-group {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  flex-wrap: wrap;
}
.reg-depth-label {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 11.5px;
  color: var(--text-secondary);
}
.reg-depth-select {
  width: 56px;
  height: 23px;
  padding: 0 5px;
}
.reg-search-input {
  width: 210px;
  max-width: 100%;
  height: 23px;
}
.reg-hive-select {
  width: 122px;
  flex-shrink: 0;
}
.reg-stats-bar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  padding: 5px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.reg-live-note {
  margin-left: auto;
  font-size: 11px;
  color: var(--text-muted);
}
.reg-error-bar {
  padding: 7px 12px;
  background: var(--diff-red-bg);
  color: var(--diff-red);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  flex-shrink: 0;
}
.reg-split {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: 280px 1fr;
  overflow: hidden;
}
.reg-tree-pane {
  display: flex;
  flex-direction: column;
  min-height: 0;
  background: var(--bg-surface);
  border-right: 1px solid var(--border);
}
.reg-tree-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 6px 10px;
  border-bottom: 1px solid var(--border);
  font-size: 12px;
}
.reg-tree-head-actions {
  display: flex;
  gap: 2px;
}
.reg-tree-opts {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 4px 6px;
  border-bottom: 1px solid var(--border-subtle);
}
.reg-subkey-check {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 3px 8px;
  font-size: 11.5px;
  color: var(--text-secondary);
  cursor: pointer;
}
.reg-tree-scroll {
  flex: 1;
  overflow-y: auto;
  padding: 4px;
}
.reg-tree-item {
  width: 100%;
  border: none;
  background: transparent;
  color: var(--text-primary);
  display: flex;
  align-items: center;
  gap: 5px;
  padding: 5px 8px;
  border-radius: 5px;
  cursor: pointer;
  font-size: 11.8px;
  text-align: left;
}
.reg-tree-item:hover {
  background: var(--bg-hover);
}
.reg-tree-item.active {
  background: var(--accent-soft);
  color: var(--accent-text);
  font-weight: 600;
}
.reg-tree-chevron {
  border: none;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  padding: 1px;
  display: inline-flex;
  align-items: center;
  flex-shrink: 0;
}
.reg-tree-spacer {
  width: 13px;
  flex-shrink: 0;
}
.reg-tree-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.reg-tree-dot {
  flex-shrink: 0;
  font-size: 10.5px;
  font-weight: 700;
  padding: 0 5px;
  border-radius: 999px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.reg-tree-footer {
  padding: 8px;
  border-top: 1px solid var(--border);
  background: var(--bg-toolbar);
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.reg-selected-key {
  font-size: 11px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.reg-tree-footer-btns {
  display: flex;
  gap: 6px;
}
.reg-table-pane {
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
}
.reg-table-scroll {
  flex: 1;
  overflow: auto;
}
.reg-table {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
  font-size: 12px;
}
.reg-table thead th {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  padding: 7px 10px;
  text-align: left;
  font-size: 11.5px;
  font-weight: 700;
  color: var(--text-secondary);
}
.reg-table tbody td {
  padding: 7px 10px;
  border-bottom: 1px solid var(--border-subtle);
  vertical-align: top;
  word-break: break-word;
}
.reg-table-empty {
  text-align: center;
  padding: 36px 12px !important;
  color: var(--text-muted);
}
.reg-row.status-modified td {
  background: var(--diff-modified-bg, var(--diff-blue-bg));
}
.reg-row.status-leftOnly td {
  background: var(--diff-removed-bg, var(--diff-red-bg));
}
.reg-row.status-rightOnly td {
  background: var(--diff-added-bg, var(--diff-green-bg));
}
.reg-val-name {
  font-weight: 600;
  color: var(--text-primary);
}
.reg-key-sub {
  font-size: 10.5px;
  color: var(--text-muted);
  margin-top: 2px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.reg-type-pill {
  font-size: 10.5px;
  padding: 1px 6px;
}
.reg-status-sub {
  font-size: 10.5px;
  color: var(--text-muted);
  margin-top: 3px;
}
.reg-cell-val {
  position: relative;
}
.reg-cell-val.missing {
  color: var(--text-muted);
  font-style: italic;
}
.reg-val-text {
  white-space: pre-wrap;
  max-height: 76px;
  overflow: auto;
  line-height: 1.45;
  padding-right: 44px;
}
.reg-cell-hover-acts {
  position: absolute;
  top: 5px;
  right: 6px;
  display: inline-flex;
  gap: 2px;
  opacity: 0.35;
  transition: opacity 0.12s ease;
}
.reg-row:hover .reg-cell-hover-acts,
.reg-row:focus-within .reg-cell-hover-acts {
  opacity: 1;
}
.reg-cell-actions {
  text-align: center;
  vertical-align: middle !important;
}
.reg-sync-btns {
  display: inline-flex;
  gap: 4px;
  justify-content: center;
}
.reg-edit-form {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.reg-edit-grid-2 {
  display: grid;
  grid-template-columns: 1fr 160px;
  gap: 10px;
}
.reg-form-row {
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 12px;
  font-weight: 600;
}
.reg-edit-textarea {
  height: auto;
  padding: 7px 9px;
  resize: vertical;
  line-height: 1.45;
}
@media (max-width: 960px) {
  .reg-split {
    grid-template-columns: 220px 1fr;
  }
  .reg-search-input {
    width: 150px;
  }
}
</style>
