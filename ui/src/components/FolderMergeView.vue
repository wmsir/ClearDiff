<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, triggerRef, watch } from 'vue';
import Icon from './Icon.vue';
import { t, tr } from '../i18n';
import {
  compareFoldersThreeWay,
  detectSessionKind,
  executeFolderMerge,
  isTauriRuntime,
  pickFolder,
  revealInExplorer,
} from '../api/ipc';
import type { CompareCriteria, FolderCompareOptions, SessionKind, SideFileMeta } from '../api/types';
import { basename, formatBytes, formatTime } from '../utils/format';
import { appConfirm } from '../composables/useAppDialog';
import { useVirtualList } from '../composables/useVirtualList';

// ---------------------------------------------------------------------------
// Local IPC contract (not yet wired into ui/src/api/**)
// ---------------------------------------------------------------------------
type FolderMergeStatus =
  | 'unchanged'
  | 'changedLeft'
  | 'changedRight'
  | 'changedBothSame'
  | 'conflict'
  | 'addedLeft'
  | 'addedRight'
  | 'addedBothSame'
  | 'deletedLeft'
  | 'deletedRight'
  | 'deletedBoth';
type FolderMergeAction = 'takeLeft' | 'takeRight' | 'takeBase' | 'delete' | 'mergeText' | 'unresolved' | 'skip';

interface FolderMergeEntry {
  relPath: string;
  name: string;
  parentRel: string;
  depth: number;
  isDir: boolean;
  status: FolderMergeStatus;
  action: FolderMergeAction;
  left?: SideFileMeta | null;
  base?: SideFileMeta | null;
  right?: SideFileMeta | null;
  isText: boolean;
  autoMergeable?: boolean | null;
  detail?: string | null;
}
interface FolderMergeStats {
  totalFiles: number;
  unchanged: number;
  changedLeft: number;
  changedRight: number;
  changedBothSame: number;
  conflicts: number;
  addedLeft: number;
  addedRight: number;
  addedBothSame: number;
  deletedLeft: number;
  deletedRight: number;
  deletedBoth: number;
  autoMergeableConflicts: number;
  elapsedMs: number;
}
interface FolderMergePlan {
  leftRoot: string;
  baseRoot: string;
  rightRoot: string;
  entries: FolderMergeEntry[];
  stats: FolderMergeStats;
  permanentDelete: boolean;
  truncated?: boolean;
}
interface FolderMergeConflict {
  relPath: string;
  reason: string;
  leftPath?: string | null;
  basePath?: string | null;
  rightPath?: string | null;
  outputPath: string;
  isText: boolean;
}
interface FolderMergeReport {
  outputRoot: string;
  writtenFiles: number;
  autoMergedFiles: number;
  deletedItems: number;
  createdDirs: number;
  skippedItems: number;
  bytesWritten: number;
  conflicts: FolderMergeConflict[];
  errors: string[];
}

type FilterMode = 'all' | 'changes' | 'conflicts' | 'leftChanges' | 'rightChanges';
type Side = 'left' | 'base' | 'right';

const FILTER_MODES: FilterMode[] = ['all', 'changes', 'conflicts', 'leftChanges', 'rightChanges'];
const CRITERIA: CompareCriteria[] = ['timestampSize', 'binary', 'crc32', 'sha256', 'rulesBased'];
const OPT_FILTER = 'folderMerge.filter';
const OPT_CRITERIA = 'folderMerge.criteria';
const OPT_MASKS = 'folderMerge.masks';

const LEFT_TOUCHED = new Set<FolderMergeStatus>([
  'changedLeft',
  'changedBothSame',
  'conflict',
  'addedLeft',
  'addedBothSame',
  'deletedLeft',
  'deletedBoth',
]);
const RIGHT_TOUCHED = new Set<FolderMergeStatus>([
  'changedRight',
  'changedBothSame',
  'conflict',
  'addedRight',
  'addedBothSame',
  'deletedRight',
  'deletedBoth',
]);

const props = defineProps<{
  leftPath: string;
  rightPath: string;
  basePath?: string | null;
  outputPath?: string | null;
  refreshNonce?: number;
  refreshPaths?: string[];
  defaultOptions?: Record<string, unknown>;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string, base?: string, output?: string): void;
  (
    e: 'open-tab',
    kind: SessionKind | 'folderMerge',
    left: string,
    right: string,
    title?: string,
    base?: string,
    output?: string,
  ): void;
  (e: 'save-session', left: string, right: string, base?: string, output?: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
  (e: 'update-default-options', opts: Record<string, unknown>): void;
}>();



function readOpt<T>(key: string, allowed: readonly T[], fallback: T): T {
  const v = props.defaultOptions?.[key];
  return allowed.includes(v as T) ? (v as T) : fallback;
}

const leftInput = ref(props.leftPath ?? '');
const baseInput = ref(props.basePath ?? '');
const rightInput = ref(props.rightPath ?? '');
const outputInput = ref(props.outputPath ?? '');
const filterMode = ref<FilterMode>(readOpt(OPT_FILTER, FILTER_MODES, 'all'));
const criteria = ref<CompareCriteria>(readOpt(OPT_CRITERIA, CRITERIA, 'timestampSize'));
const maskInput = ref(typeof props.defaultOptions?.[OPT_MASKS] === 'string' ? (props.defaultOptions[OPT_MASKS] as string) : '');
const searchQuery = ref('');
const debouncedSearchQuery = ref('');
let searchDebounceTimer: number | null = null;
watch(searchQuery, (val) => {
  if (searchDebounceTimer !== null) {
    window.clearTimeout(searchDebounceTimer);
    searchDebounceTimer = null;
  }
  if (!val.trim()) {
    debouncedSearchQuery.value = '';
    return;
  }
  searchDebounceTimer = window.setTimeout(() => {
    searchDebounceTimer = null;
    debouncedSearchQuery.value = val;
  }, 120);
});
const loading = ref(false);
const executing = ref(false);
const plan = shallowRef<FolderMergePlan | null>(null);
const defaultActions = shallowRef<Map<string, FolderMergeAction>>(new Map());
const report = shallowRef<FolderMergeReport | null>(null);
const confirmOpen = ref(false);
const collapsedDirs = shallowRef<Set<string>>(new Set());
const selectedRels = shallowRef<Set<string>>(new Set());
const activeRel = ref<string | null>(null);
const ctxMenu = ref<{ x: number; y: number; entry: FolderMergeEntry } | null>(null);
let compareSeq = 0;

const allPathsSet = computed(
  () => Boolean(leftInput.value.trim() && baseInput.value.trim() && rightInput.value.trim()),
);

// ---------------------------------------------------------------------------
// Props sync & option persistence
// ---------------------------------------------------------------------------
watch(
  () => [props.leftPath, props.basePath, props.rightPath, props.outputPath] as const,
  ([l, b, r, o]) => {
    let changed = false;
    const sync = (next: string | null | undefined, target: typeof leftInput) => {
      const v = (next ?? '').trim();
      if (v && v !== target.value.trim()) {
        target.value = v;
        changed = true;
      }
    };
    sync(l, leftInput);
    sync(b, baseInput);
    sync(r, rightInput);
    const nextOut = (o ?? '').trim();
    if (nextOut && nextOut !== outputInput.value.trim()) outputInput.value = nextOut;
    if (changed && allPathsSet.value) void runCompare();
  },
);

function persistOptions() {
  emit('update-default-options', {
    ...(props.defaultOptions ?? {}),
    [OPT_FILTER]: filterMode.value,
    [OPT_CRITERIA]: criteria.value,
    [OPT_MASKS]: maskInput.value,
  });
}

watch(filterMode, persistOptions);
watch(criteria, () => {
  persistOptions();
  if (plan.value) void runCompare();
});

function emitPaths() {
  emit(
    'update-paths',
    leftInput.value.trim(),
    rightInput.value.trim(),
    baseInput.value.trim(),
    outputInput.value.trim(),
  );
}

// ---------------------------------------------------------------------------
// Compare
// ---------------------------------------------------------------------------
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

function buildOptions(): FolderCompareOptions {
  const { include, exclude } = parseMasks(maskInput.value);
  return {
    criteria: criteria.value,
    timestampToleranceSecs: 2,
    includeMasks: include,
    excludeMasks: exclude,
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
}

const forcePermanentDelete = computed(() => !isTauriRuntime());

const manualOverrideCount = computed(() => {
  if (!plan.value) return 0;
  let count = 0;
  for (const e of plan.value.entries) {
    const def = defaultActions.value.get(e.relPath);
    if (def && e.action !== def) count++;
  }
  return count;
});

async function confirmDiscardOverrides(): Promise<boolean> {
  if (manualOverrideCount.value === 0) return true;
  return appConfirm(
    tr(
      `当前有 ${manualOverrideCount.value} 项手动调整的合并动作，重新对比将清除这些覆盖设置，确定继续吗？`,
      `${manualOverrideCount.value} manual merge action override(s) will be cleared on recompare. Continue?`,
    ),
    {
      title: tr('清除手动合并覆盖', 'Discard Manual Overrides'),
      danger: true,
    },
  );
}

async function runCompare(opts: { silent?: boolean; forceDiscard?: boolean } = {}): Promise<boolean> {
  const l = opts.silent && plan.value ? plan.value.leftRoot : leftInput.value.trim();
  const b = opts.silent && plan.value ? plan.value.baseRoot : baseInput.value.trim();
  const r = opts.silent && plan.value ? plan.value.rightRoot : rightInput.value.trim();
  if (!l || !b || !r) {
    if (!opts.silent) {
      emit('notify', tr('请先设置左侧、基准与右侧三个文件夹', 'Set the Left, Base and Right folders first'), 'info');
    }
    return false;
  }
  if (!opts.silent && !opts.forceDiscard && !(await confirmDiscardOverrides())) {
    return false;
  }
  if (!opts.silent) {
    emitPaths();
    persistOptions();
    report.value = null;
  }
  const seq = ++compareSeq;
  const previous = plan.value;
  if (!opts.silent) {
    loading.value = true;
    emit('status', tr('正在进行三方文件夹对比...', 'Comparing three folders...'));
  }
  try {
    const next = await compareFoldersThreeWay(l, b, r, buildOptions());
    if (seq !== compareSeq) return false;
    const defaults = new Map<string, FolderMergeAction>();
    for (const e of next.entries) defaults.set(e.relPath, e.action);
    // On silent (external) refresh keep user overrides whose status did not change.
    if (opts.silent && previous) {
      const prevByRel = new Map(previous.entries.map((e) => [e.relPath, e] as const));
      for (const e of next.entries) {
        const old = prevByRel.get(e.relPath);
        if (!old || old.status !== e.status) continue;
        if (old.action !== defaultActions.value.get(old.relPath) && allowedActions(e).includes(old.action)) {
          e.action = old.action;
        }
      }
    } else {
      selectedRels.value = new Set();
      activeRel.value = null;
    }
    defaultActions.value = defaults;
    plan.value = next;
    if (!opts.silent) {
      const s = next.stats;
      emit(
        'status',
        tr(
          `三方对比完成 (${s.elapsedMs}ms) · 共 ${s.totalFiles} 文件 · 冲突 ${s.conflicts}（可自动合并 ${s.autoMergeableConflicts}）`,
          `3-way compare done (${s.elapsedMs}ms) · ${s.totalFiles} files · ${s.conflicts} conflicts (${s.autoMergeableConflicts} auto-mergeable)`,
        ),
      );
    }
    return true;
  } catch (err) {
    if (seq === compareSeq) emit('notify', String(err), 'error');
    return false;
  } finally {
    if (seq === compareSeq) loading.value = false;
  }
}

function normPath(p: string): string {
  return p.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

function isUnder(path: string, root: string): boolean {
  const p = normPath(path);
  const r = normPath(root);
  return Boolean(r) && (p === r || p.startsWith(`${r}/`) || r.startsWith(`${p}/`));
}

watch(
  () => props.refreshNonce,
  (n, old) => {
    if (n === undefined || n === old || !plan.value || executing.value) return;
    const roots = [plan.value.leftRoot, plan.value.baseRoot, plan.value.rightRoot];
    const paths = props.refreshPaths ?? [];
    if (paths.length && !paths.some((p) => roots.some((r) => isUnder(p, r)))) return;
    void runCompare({ silent: true }).then((ok) => {
      if (!ok) return;
      const msg = t('externalReloaded');
      emit(
        'notify',
        msg === 'externalReloaded'
          ? tr('检测到外部文件变更，已自动重新对比', 'External changes detected, comparison reloaded')
          : msg,
        'info',
      );
    });
  },
);

async function browseSide(side: Side | 'output') {
  if (side !== 'output' && !(await confirmDiscardOverrides())) return;
  const titles: Record<Side | 'output', string> = {
    left: tr('选择左侧文件夹', 'Select left folder'),
    base: tr('选择基准（共同祖先）文件夹', 'Select base (ancestor) folder'),
    right: tr('选择右侧文件夹', 'Select right folder'),
    output: tr('选择合并输出文件夹', 'Select merge output folder'),
  };
  let dir: string | null = null;
  try {
    dir = await pickFolder(titles[side]);
  } catch (err) {
    emit('notify', String(err), 'error');
    return;
  }
  if (!dir) return;
  if (side === 'left') leftInput.value = dir;
  else if (side === 'base') baseInput.value = dir;
  else if (side === 'right') rightInput.value = dir;
  else outputInput.value = dir;
  emitPaths();
  if (side !== 'output' && allPathsSet.value) void runCompare({ forceDiscard: true });
}

function outputSameAsLeft() {
  if (!leftInput.value.trim()) return;
  outputInput.value = leftInput.value.trim();
  emitPaths();
}

// ---------------------------------------------------------------------------
// Tree helpers
// ---------------------------------------------------------------------------
function parentOf(rel: string): string {
  const idx = rel.lastIndexOf('/');
  return idx >= 0 ? rel.slice(0, idx) : '';
}

function isUnresolved(e: FolderMergeEntry): boolean {
  return e.action === 'unresolved';
}

function isConflictLike(e: FolderMergeEntry): boolean {
  return e.status === 'conflict' || e.action === 'unresolved';
}

/** Aggregated descendant counts per directory (files only). */
const dirAggregates = computed(() => {
  const agg = new Map<string, { changes: number; conflicts: number }>();
  if (!plan.value) return agg;
  for (const e of plan.value.entries) {
    if (e.isDir) continue;
    const changed = e.status !== 'unchanged';
    const conflict = isUnresolved(e);
    if (!changed && !conflict) continue;
    let p = e.parentRel;
    while (p) {
      let a = agg.get(p);
      if (!a) {
        a = { changes: 0, conflicts: 0 };
        agg.set(p, a);
      }
      if (changed) a.changes++;
      if (conflict) a.conflicts++;
      p = parentOf(p);
    }
  }
  return agg;
});

function matchesFilter(e: FolderMergeEntry, fm: FilterMode): boolean {
  switch (fm) {
    case 'changes':
      return e.status !== 'unchanged';
    case 'conflicts':
      return isConflictLike(e);
    case 'leftChanges':
      return LEFT_TOUCHED.has(e.status);
    case 'rightChanges':
      return RIGHT_TOUCHED.has(e.status);
    default:
      return true;
  }
}

const visibleEntries = computed<FolderMergeEntry[]>(() => {
  if (!plan.value) return [];
  const entries = plan.value.entries;
  const fm = filterMode.value;
  const q = debouncedSearchQuery.value.trim().toLowerCase();
  const collapsed = collapsedDirs.value;

  const hiddenByCollapse = (e: FolderMergeEntry) => {
    let p = e.parentRel;
    while (p) {
      if (collapsed.has(p)) return true;
      p = parentOf(p);
    }
    return false;
  };

  if (fm === 'all' && !q) return entries.filter((e) => !hiddenByCollapse(e));

  const included = new Set<string>();
  for (const e of entries) {
    if (!matchesFilter(e, fm)) continue;
    if (q && !e.relPath.toLowerCase().includes(q) && !e.name.toLowerCase().includes(q)) continue;
    included.add(e.relPath);
    let p = e.parentRel;
    while (p) {
      included.add(p);
      p = parentOf(p);
    }
  }
  return entries.filter((e) => included.has(e.relPath) && (q ? true : !hiddenByCollapse(e)));
});

const FM_ROW_HEIGHT = 28;
const tableWrapEl = ref<HTMLElement | null>(null);
const fmVirtual = useVirtualList({
  scrollEl: tableWrapEl,
  count: () => visibleEntries.value.length,
  estimate: () => FM_ROW_HEIGHT,
  measure: () => false,
  overscan: 20,
  headerOffset: () => 30,
});
const virtualVisibleEntries = computed<FolderMergeEntry[]>(() => {
  const list = visibleEntries.value;
  if (list.length <= 120) return list;
  const { start, end } = fmVirtual.range.value;
  return list.slice(start, end);
});
const fmTopSpacer = computed(() => {
  if (visibleEntries.value.length <= 120) return 0;
  return fmVirtual.padTop.value;
});
const fmBottomSpacer = computed(() => {
  const len = visibleEntries.value.length;
  if (len <= 120) return 0;
  const end = fmVirtual.range.value.end;
  return Math.max(0, (len - end) * FM_ROW_HEIGHT);
});

watch(
  () => visibleEntries.value.length,
  () => {
    fmVirtual.rebuild(false);
  },
  { flush: 'post' },
);
let fmResizeObserver: ResizeObserver | null = null;
watch(
  tableWrapEl,
  (el) => {
    fmResizeObserver?.disconnect();
    fmResizeObserver = null;
    if (el) {
      fmVirtual.rebuild(false);
      if (typeof ResizeObserver !== 'undefined') {
        fmResizeObserver = new ResizeObserver(() => fmVirtual.updateRange(true));
        fmResizeObserver.observe(el);
      }
    }
  },
  { flush: 'post' },
);
onBeforeUnmount(() => {
  fmResizeObserver?.disconnect();
  fmResizeObserver = null;
});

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
  if (!plan.value) return;
  collapsedDirs.value = new Set(plan.value.entries.filter((e) => e.isDir).map((e) => e.relPath));
}

function selectRow(entry: FolderMergeEntry, ev: MouseEvent) {
  ctxMenu.value = null;
  const next = new Set(selectedRels.value);
  if (ev.shiftKey && activeRel.value) {
    const list = visibleEntries.value;
    const a = list.findIndex((e) => e.relPath === activeRel.value);
    const b = list.findIndex((e) => e.relPath === entry.relPath);
    if (a >= 0 && b >= 0) {
      const [start, end] = a <= b ? [a, b] : [b, a];
      if (!(ev.ctrlKey || ev.metaKey)) next.clear();
      for (let i = start; i <= end; i++) next.add(list[i].relPath);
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

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------
function allowedActions(e: FolderMergeEntry): FolderMergeAction[] {
  const list: FolderMergeAction[] = [];
  if (e.left) list.push('takeLeft');
  if (e.right) list.push('takeRight');
  if (e.base) list.push('takeBase');
  list.push('delete');
  if (e.isText && !e.isDir) list.push('mergeText');
  list.push('unresolved', 'skip');
  return list;
}

function actionOptions(e: FolderMergeEntry): FolderMergeAction[] {
  const list = allowedActions(e);
  return list.includes(e.action) ? list : [e.action, ...list];
}

function actionLabel(a: FolderMergeAction): string {
  switch (a) {
    case 'takeLeft': return tr('采用左侧', 'Take Left');
    case 'takeRight': return tr('采用右侧', 'Take Right');
    case 'takeBase': return tr('采用基准', 'Take Base');
    case 'delete': return tr('删除', 'Delete');
    case 'mergeText': return tr('文本自动合并', 'Merge Text');
    case 'unresolved': return tr('未解决（冲突）', 'Unresolved');
    default: return tr('跳过', 'Skip');
  }
}

function statusLabel(s: FolderMergeStatus): string {
  switch (s) {
    case 'unchanged': return tr('未变更', 'Unchanged');
    case 'changedLeft': return tr('左侧修改', 'Changed L');
    case 'changedRight': return tr('右侧修改', 'Changed R');
    case 'changedBothSame': return tr('两侧同改', 'Both (same)');
    case 'conflict': return tr('冲突', 'Conflict');
    case 'addedLeft': return tr('左侧新增', 'Added L');
    case 'addedRight': return tr('右侧新增', 'Added R');
    case 'addedBothSame': return tr('两侧同增', 'Added both');
    case 'deletedLeft': return tr('左侧删除', 'Deleted L');
    case 'deletedRight': return tr('右侧删除', 'Deleted R');
    default: return tr('两侧删除', 'Deleted both');
  }
}

function descendantsOf(dir: FolderMergeEntry): FolderMergeEntry[] {
  if (!plan.value) return [];
  const prefix = `${dir.relPath}/`;
  return plan.value.entries.filter((e) => e.relPath.startsWith(prefix));
}

/** Sets an action on an entry; directories cascade to every descendant where the action is valid. */
function applyAction(entry: FolderMergeEntry, action: FolderMergeAction, notifyPlan = true): number {
  let changed = 0;
  const targets = entry.isDir ? [entry, ...descendantsOf(entry)] : [entry];
  for (const e of targets) {
    if (!allowedActions(e).includes(action)) continue;
    if (e.action !== action) {
      e.action = action;
      changed++;
    }
  }
  if (changed > 0 && notifyPlan) triggerRef(plan);
  return changed;
}

function applyToSelection(action: FolderMergeAction) {
  if (!plan.value) return;
  const targets = plan.value.entries.filter((e) => selectedRels.value.has(e.relPath));
  let changed = 0;
  for (const e of targets) changed += applyAction(e, action, false);
  if (changed > 0) triggerRef(plan);
  emit(
    'status',
    tr(`已将 ${changed} 项设为「${actionLabel(action)}」`, `Set ${changed} item(s) to "${actionLabel(action)}"`),
  );
}

function onRowActionChange(entry: FolderMergeEntry, ev: Event) {
  const value = (ev.target as HTMLSelectElement).value as FolderMergeAction;
  applyAction(entry, value);
}

function resetSelectionToDefault() {
  if (!plan.value) return;
  const sel = selectedRels.value;
  let changed = false;
  for (const e of plan.value.entries) {
    let inSel = sel.has(e.relPath);
    if (!inSel) {
      let p = e.parentRel;
      while (p) {
        if (sel.has(p)) {
          inSel = true;
          break;
        }
        p = parentOf(p);
      }
    }
    if (!inSel) continue;
    const d = defaultActions.value.get(e.relPath);
    if (d && e.action !== d) {
      e.action = d;
      changed = true;
    }
  }
  if (changed) triggerRef(plan);
}

function autoMerge() {
  if (!plan.value) return;
  let restored = 0;
  for (const e of plan.value.entries) {
    const d = defaultActions.value.get(e.relPath);
    if (d && e.action !== d) {
      e.action = d;
      restored++;
    }
  }
  if (restored > 0) triggerRef(plan);
  emit(
    'notify',
    tr(
      `已恢复自动合并方案（重置 ${restored} 项手动覆盖）· 未解决冲突 ${unresolvedCount.value} 项`,
      `Auto-merge plan restored (${restored} override(s) reset) · ${unresolvedCount.value} unresolved conflict(s)`,
    ),
    'info',
  );
}

const overrideCount = manualOverrideCount;

const unresolvedCount = computed(
  () => plan.value?.entries.filter((e) => !e.isDir && e.action === 'unresolved').length ?? 0,
);

const selectedEntries = computed<FolderMergeEntry[]>(() => {
  if (!plan.value) return [];
  return plan.value.entries.filter((e) => selectedRels.value.has(e.relPath));
});

const actionSummary = computed(() => {
  const s = { takeLeft: 0, takeRight: 0, takeBase: 0, mergeText: 0, deleteFiles: 0, deleteDirs: 0, skip: 0, unresolved: 0 };
  if (!plan.value) return s;
  for (const e of plan.value.entries) {
    if (e.action === 'delete') {
      if (e.isDir) s.deleteDirs++;
      else s.deleteFiles++;
      continue;
    }
    if (e.isDir) continue;
    switch (e.action) {
      case 'takeLeft': s.takeLeft++; break;
      case 'takeRight': s.takeRight++; break;
      case 'takeBase': s.takeBase++; break;
      case 'mergeText': s.mergeText++; break;
      case 'unresolved': s.unresolved++; break;
      default: s.skip++;
    }
  }
  return s;
});

const outputCollision = computed<string | null>(() => {
  const o = outputInput.value.trim();
  if (!o) return null;
  const no = normPath(o);
  const leftRoot = plan.value?.leftRoot ?? leftInput.value;
  const rightRoot = plan.value?.rightRoot ?? rightInput.value;
  const baseRoot = plan.value?.baseRoot ?? baseInput.value;
  if (no === normPath(leftRoot)) return t('leftSide');
  if (no === normPath(rightRoot)) return t('rightSide');
  if (no === normPath(baseRoot)) return t('baseSide');
  return null;
});

// ---------------------------------------------------------------------------
// Execute
// ---------------------------------------------------------------------------
function requestMerge() {
  if (!plan.value) return;
  if (!outputInput.value.trim()) {
    emit('notify', tr('请先设置合并输出文件夹', 'Set the merge output folder first'), 'info');
    return;
  }
  confirmOpen.value = true;
}

async function executeMerge() {
  confirmOpen.value = false;
  if (!plan.value) return;
  const outputDir = outputInput.value.trim();
  if (!outputDir) return;
  const inPlace = Boolean(outputCollision.value);
  const plainPlan: FolderMergePlan = plan.value;
  emitPaths();
  executing.value = true;
  emit('status', tr('正在执行三方文件夹合并...', 'Executing folder merge...'));
  try {
    const res = await executeFolderMerge(plainPlan, outputDir);
    report.value = res;
    const hasProblems = res.errors.length > 0;
    emit(
      'notify',
      tr(
        `合并完成：写入 ${res.writtenFiles} 文件（自动合并 ${res.autoMergedFiles}），删除 ${res.deletedItems} 项，冲突 ${res.conflicts.length}，错误 ${res.errors.length}`,
        `Merge finished: ${res.writtenFiles} written (${res.autoMergedFiles} auto-merged), ${res.deletedItems} deleted, ${res.conflicts.length} conflicts, ${res.errors.length} errors`,
      ),
      hasProblems ? 'error' : 'success',
    );
    emit('status', tr(`合并输出: ${res.outputRoot}`, `Merge output: ${res.outputRoot}`));
    if (inPlace) await runCompare({ silent: true });
  } catch (err) {
    emit('notify', tr(`合并失败: ${String(err)}`, `Merge failed: ${String(err)}`), 'error');
  } finally {
    executing.value = false;
  }
}

// ---------------------------------------------------------------------------
// Open sub-comparisons
// ---------------------------------------------------------------------------
function joinChild(root: string, rel: string): string {
  const sep = root.includes('\\') ? '\\' : '/';
  const cleanRoot = root.replace(/[\\/]+$/, '');
  return `${cleanRoot}${sep}${rel.replace(/\//g, sep)}`;
}

function canOpenTextMerge(e: FolderMergeEntry): boolean {
  return !e.isDir && e.isText && Boolean(e.left && e.right);
}

function openTextMerge(e: FolderMergeEntry) {
  if (!e.left || !e.right) return;
  const out = outputInput.value.trim();
  emit(
    'open-tab',
    'textMerge',
    e.left.fullPath,
    e.right.fullPath,
    `${e.name} (3-way)`,
    e.base?.fullPath ?? '',
    out ? joinChild(out, e.relPath) : undefined,
  );
}

function relevantPair(e: FolderMergeEntry): [string, string] {
  const l = e.left?.fullPath ?? '';
  const b = e.base?.fullPath ?? '';
  const r = e.right?.fullPath ?? '';
  let pair: [string, string];
  switch (e.status) {
    case 'changedLeft': pair = [b, l]; break;
    case 'changedRight': pair = [b, r]; break;
    case 'deletedLeft': pair = [b, r]; break;
    case 'deletedRight': pair = [l, b]; break;
    default: pair = [l, r];
  }
  const pool = [l, b, r].filter(Boolean);
  if (!pair[0]) pair[0] = pool.find((p) => p !== pair[1]) ?? pair[1];
  if (!pair[1]) pair[1] = pool.find((p) => p !== pair[0]) ?? pair[0];
  return pair;
}

async function openCompare(e: FolderMergeEntry) {
  const [a, b] = relevantPair(e);
  if (!a && !b) return;
  let kind: SessionKind = 'textCompare';
  if (!e.isText) {
    try {
      const detected = await detectSessionKind(a || b, b || a);
      if (
        detected !== 'folderCompare' &&
        detected !== 'folderSync' &&
        detected !== 'textMerge' &&
        detected !== 'gitCompare'
      ) {
        kind = detected;
      }
    } catch {
      kind = 'textCompare';
    }
  }
  emit('open-tab', kind, a, b, e.name);
}

function onRowDblClick(e: FolderMergeEntry) {
  if (e.isDir) {
    toggleDir(e.relPath);
    return;
  }
  if ((e.status === 'conflict' || e.status === 'changedBothSame') && canOpenTextMerge(e)) {
    openTextMerge(e);
    return;
  }
  void openCompare(e);
}

function openConflict(c: FolderMergeConflict) {
  const name = basename(c.relPath) || c.relPath;
  if (c.isText && c.leftPath && c.rightPath) {
    emit('open-tab', 'textMerge', c.leftPath, c.rightPath, `${name} (3-way)`, c.basePath ?? '', c.outputPath || undefined);
    return;
  }
  const a = c.leftPath || c.basePath || '';
  const b = c.rightPath || c.basePath || '';
  if (a || b) emit('open-tab', 'textCompare', a || b, b || a, name);
}

async function reveal(path?: string | null) {
  if (!path) return;
  try {
    const mode = await revealInExplorer(path);
    if (mode === 'copied') {
      emit('notify', tr(`已复制路径，可在文件管理器中定位: ${path}`, `Copied path to clipboard: ${path}`), 'info');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function openContextMenu(entry: FolderMergeEntry, ev: MouseEvent) {
  ev.preventDefault();
  if (!selectedRels.value.has(entry.relPath)) {
    selectedRels.value = new Set([entry.relPath]);
    activeRel.value = entry.relPath;
  }
  const menuW = 240;
  const menuH = 400;
  ctxMenu.value = {
    x: Math.max(6, Math.min(ev.clientX, window.innerWidth - menuW)),
    y: Math.max(6, Math.min(ev.clientY, window.innerHeight - menuH)),
    entry,
  };
}

function ctxRun(fn: () => void) {
  fn();
  ctxMenu.value = null;
}

function sideMeta(e: FolderMergeEntry, side: Side): SideFileMeta | null | undefined {
  return side === 'left' ? e.left : side === 'base' ? e.base : e.right;
}

function sideTouched(e: FolderMergeEntry, side: Side): boolean {
  if (side === 'left') return LEFT_TOUCHED.has(e.status);
  if (side === 'right') return RIGHT_TOUCHED.has(e.status);
  return false;
}

function saveSession() {
  emit(
    'save-session',
    leftInput.value.trim(),
    rightInput.value.trim(),
    baseInput.value.trim(),
    outputInput.value.trim(),
  );
}

const fmRootEl = ref<HTMLDivElement | null>(null);
const fmSearchInputEl = ref<HTMLInputElement | null>(null);

function onKeyDown(ev: KeyboardEvent) {
  if (!fmRootEl.value || fmRootEl.value.offsetParent === null) return;
  if (ev.key === 'Escape') {
    if (ctxMenu.value) ctxMenu.value = null;
    else if (confirmOpen.value) confirmOpen.value = false;
    return;
  }
  if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === 'f') {
    if (document.querySelector('.modal-card, .app-dialog-card, .cmd-palette')) return;
    ev.preventDefault();
    fmSearchInputEl.value?.focus();
    fmSearchInputEl.value?.select();
  }
}

async function swapLeftRight() {
  if (!(await confirmDiscardOverrides())) return;
  [leftInput.value, rightInput.value] = [rightInput.value, leftInput.value];
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim(), baseInput.value.trim(), outputInput.value.trim());
  if (allPathsSet.value) void runCompare({ forceDiscard: true });
}

onMounted(() => {
  window.addEventListener('keydown', onKeyDown);
  if (allPathsSet.value) void runCompare();
});

onBeforeUnmount(() => {
  if (searchDebounceTimer !== null) {
    window.clearTimeout(searchDebounceTimer);
    searchDebounceTimer = null;
  }
  window.removeEventListener('keydown', onKeyDown);
});
</script>

<template>
  <div ref="fmRootEl" class="session-view fm-root" @click="ctxMenu = null">
    <!-- Toolbar -->
    <div class="session-toolbar">
      <button class="btn" :disabled="loading || !allPathsSet" @click="runCompare()">
        <Icon name="refresh" :size="14" />
        {{ plan ? tr('重新对比', 'Recompare') : t('compare') }}
      </button>
      <button
        type="button"
        class="btn sm"
        :disabled="loading || executing || (!leftInput.trim() && !rightInput.trim())"
        :title="tr('交换左侧与右侧文件夹', 'Swap Left and Right folders')"
        @click="swapLeftRight"
      >
        ⇄ {{ tr('交换左右', 'Swap L⇄R') }}
      </button>
      <button
        class="btn"
        :disabled="!plan || executing"
        :title="tr('将每一项恢复为默认自动合并方案（清除手动覆盖）', 'Reset every row to the automatic merge plan (clears manual overrides)')"
        @click="autoMerge"
      >
        <Icon name="sparkle" :size="13" />
        {{ tr('自动合并', 'Auto-merge') }}
      </button>
      <button
        class="btn primary"
        :disabled="!plan || executing || !outputInput.trim()"
        :title="outputInput.trim() ? '' : tr('请先设置输出文件夹', 'Set the output folder first')"
        @click="requestMerge"
      >
        <Icon name="play" :size="13" />
        {{ executing ? tr('正在合并...', 'Merging...') : tr('合并到输出', 'Merge to Output') }}
      </button>

      <div class="toolbar-sep" />

      <button class="btn sm" :class="{ active: filterMode === 'all' }" @click="filterMode = 'all'">
        {{ tr('全部', 'All') }}
      </button>
      <button class="btn sm" :class="{ active: filterMode === 'changes' }" @click="filterMode = 'changes'">
        {{ tr('变更', 'Changes') }}
      </button>
      <button class="btn sm" :class="{ active: filterMode === 'conflicts' }" @click="filterMode = 'conflicts'">
        {{ tr('冲突', 'Conflicts') }}
        <span v-if="unresolvedCount" class="fm-count">{{ unresolvedCount }}</span>
      </button>
      <button class="btn sm" :class="{ active: filterMode === 'leftChanges' }" @click="filterMode = 'leftChanges'">
        {{ tr('左侧变更', 'Left changes') }}
      </button>
      <button class="btn sm" :class="{ active: filterMode === 'rightChanges' }" @click="filterMode = 'rightChanges'">
        {{ tr('右侧变更', 'Right changes') }}
      </button>

      <div class="toolbar-sep" />

      <select v-model="criteria" class="select" :title="tr('文件比较方式', 'File comparison criteria')">
        <option value="timestampSize">{{ t('criteriaTimeSize') }}</option>
        <option value="binary">{{ t('criteriaBinary') }}</option>
        <option value="crc32">{{ t('criteriaCrc') }}</option>
        <option value="sha256">{{ t('criteriaSha256') }}</option>
        <option value="rulesBased">{{ t('criteriaRules') }}</option>
      </select>
      <input
        v-model="maskInput"
        class="input mono fm-mask"
        placeholder="*.ts;*.rs;-node_modules"
        :title="tr('文件过滤掩码，用分号分隔，-开头表示排除（回车重新对比）', 'File masks separated by ; — prefix with - to exclude (Enter to recompare)')"
        @keydown.enter="runCompare()"
      />

      <div class="fm-search-box">
        <Icon name="search" :size="12" class="fm-search-icon" />
        <input
          ref="fmSearchInputEl"
          v-model="searchQuery"
          class="input fm-search-input"
          :placeholder="tr('快速搜索文件名/路径... (Ctrl+F)', 'Quick filter files... (Ctrl+F)')"
          :aria-label="tr('按文件名或路径过滤', 'Filter by filename or path')"
          @keydown.esc.stop="searchQuery = ''; ($event.target as HTMLInputElement).blur()"
        />
        <button v-if="searchQuery" class="fm-search-clear" :title="tr('清除搜索', 'Clear search')" :aria-label="tr('清除搜索', 'Clear search')" @click="searchQuery = ''">
          <Icon name="close" :size="11" />
        </button>
      </div>

      <button class="btn sm" :disabled="!plan" @click="expandAll">{{ t('expandAll') }}</button>
      <button class="btn sm" :disabled="!plan" @click="collapseAll">{{ t('collapseAll') }}</button>

      <div style="flex: 1" />

      <button class="btn sm" :disabled="!allPathsSet" @click="saveSession">
        <Icon name="save" :size="13" />
        {{ t('saveSession') }}
      </button>
    </div>

    <!-- Path boxes -->
    <div class="fm-paths">
      <div class="path-box">
        <span class="side-pill left">{{ tr('左侧', 'Left') }}</span>
        <input
          v-model="leftInput"
          class="input mono"
          :placeholder="tr('左侧（我的）文件夹...', 'Left (mine) folder...')"
          @keydown.enter="runCompare()"
        />
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <div class="path-box">
        <span class="side-pill base">{{ tr('基准', 'Base') }}</span>
        <input
          v-model="baseInput"
          class="input mono"
          :placeholder="tr('基准（共同祖先）文件夹...', 'Base (common ancestor) folder...')"
          @keydown.enter="runCompare()"
        />
        <button class="btn sm" @click="browseSide('base')">{{ t('browse') }}</button>
      </div>
      <div class="path-box">
        <span class="side-pill right">{{ tr('右侧', 'Right') }}</span>
        <input
          v-model="rightInput"
          class="input mono"
          :placeholder="tr('右侧（他人的）文件夹...', 'Right (theirs) folder...')"
          @keydown.enter="runCompare()"
        />
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
      <div class="path-box">
        <span class="side-pill out">{{ tr('输出', 'Output') }}</span>
        <input
          v-model="outputInput"
          class="input mono"
          :class="{ 'fm-input-warn': plan && !outputInput.trim() }"
          :placeholder="tr('合并输出文件夹（必填）...', 'Merge output folder (required)...')"
          @change="emitPaths"
        />
        <button
          class="btn sm"
          :disabled="!leftInput.trim()"
          :title="tr('输出到左侧文件夹（原地合并）', 'Write output into the Left folder (in-place merge)')"
          @click="outputSameAsLeft"
        >
          {{ tr('同左侧', '= Left') }}
        </button>
        <button class="btn sm" @click="browseSide('output')">{{ t('browse') }}</button>
      </div>
    </div>

    <!-- Stats -->
    <div v-if="plan" class="fm-stats-bar">
      <span class="stat-pill">{{ tr('文件', 'Files') }}: {{ plan.stats.totalFiles }}</span>
      <span class="stat-pill">{{ tr('未变更', 'Unchanged') }}: {{ plan.stats.unchanged }}</span>
      <span class="stat-pill blue">{{ tr('左改', 'Changed L') }}: {{ plan.stats.changedLeft }}</span>
      <span class="stat-pill green">{{ tr('右改', 'Changed R') }}: {{ plan.stats.changedRight }}</span>
      <span class="stat-pill purple">{{ tr('同改', 'Both same') }}: {{ plan.stats.changedBothSame }}</span>
      <span class="stat-pill red">
        {{ tr('冲突', 'Conflicts') }}: {{ plan.stats.conflicts }}
        <template v-if="plan.stats.autoMergeableConflicts">
          ({{ tr('可自动合并', 'auto') }} {{ plan.stats.autoMergeableConflicts }})
        </template>
      </span>
      <span class="stat-pill blue">{{ tr('左增', 'Added L') }}: {{ plan.stats.addedLeft }}</span>
      <span class="stat-pill green">{{ tr('右增', 'Added R') }}: {{ plan.stats.addedRight }}</span>
      <span
        v-if="plan?.truncated"
        class="stat-pill amber"
        :title="tr('目录条目超过上限已截断，请检查子目录后再执行删除类操作', 'Directory listing was truncated; verify subfolders before executing deletions')"
      >
        ⚠ {{ tr('目录已截断', 'Truncated') }}
      </span>
      <span v-if="plan.stats.addedBothSame" class="stat-pill purple">{{ tr('同增', 'Added both') }}: {{ plan.stats.addedBothSame }}</span>
      <span class="stat-pill amber">
        {{ tr('删除', 'Deleted') }} L/R/{{ tr('双', 'both') }}: {{ plan.stats.deletedLeft }}/{{ plan.stats.deletedRight }}/{{ plan.stats.deletedBoth }}
      </span>
      <span style="margin-left: auto; color: var(--text-muted)">
        <template v-if="unresolvedCount">
          <span class="fm-unresolved-note">{{ tr(`未解决 ${unresolvedCount}`, `${unresolvedCount} unresolved`) }}</span> ·
        </template>
        <template v-if="overrideCount">{{ tr(`手动覆盖 ${overrideCount}`, `${overrideCount} override(s)`) }} · </template>
        <template v-if="searchQuery || filterMode !== 'all'">
          {{ tr(`显示 ${visibleEntries.length} 项`, `${visibleEntries.length} shown`) }} ·
        </template>
        {{ plan.stats.elapsedMs }} ms
      </span>
    </div>

    <!-- Report -->
    <div v-if="report" class="fm-report">
      <div class="fm-report-head">
        <Icon :name="report.errors.length ? 'close' : 'check'" :size="14" :class="report.errors.length ? 'fm-err' : 'fm-ok'" />
        <strong>{{ tr('合并报告', 'Merge report') }}</strong>
        <span class="stat-pill green">{{ tr('写入', 'Written') }} {{ report.writtenFiles }}</span>
        <span class="stat-pill purple">{{ tr('自动合并', 'Auto-merged') }} {{ report.autoMergedFiles }}</span>
        <span class="stat-pill red">{{ tr('删除', 'Deleted') }} {{ report.deletedItems }}</span>
        <span class="stat-pill">{{ tr('新建目录', 'Dirs created') }} {{ report.createdDirs }}</span>
        <span class="stat-pill">{{ tr('跳过', 'Skipped') }} {{ report.skippedItems }}</span>
        <span class="stat-pill">{{ formatBytes(report.bytesWritten) }}</span>
        <span v-if="report.conflicts.length" class="stat-pill amber">{{ tr('冲突', 'Conflicts') }} {{ report.conflicts.length }}</span>
        <span v-if="report.errors.length" class="stat-pill red">{{ tr('错误', 'Errors') }} {{ report.errors.length }}</span>
        <div style="flex: 1" />
        <button class="btn sm ghost" @click="reveal(report.outputRoot)">
          <Icon name="folder" :size="12" /> {{ t('openInExplorer') }}
        </button>
        <button class="btn sm ghost" :title="tr('关闭报告', 'Dismiss report')" :aria-label="tr('关闭报告', 'Dismiss report')" @click="report = null">
          <Icon name="close" :size="12" />
        </button>
      </div>
      <div v-if="report.conflicts.length || report.errors.length" class="fm-report-body">
        <div v-if="report.conflicts.length" class="fm-report-col">
          <div class="fm-report-title">
            {{ tr('待手动解决的冲突（点击打开三方文本合并）', 'Conflicts to resolve (click to open 3-way text merge)') }}
          </div>
          <button
            v-for="c in report.conflicts"
            :key="c.relPath"
            class="fm-conflict-item"
            :title="c.outputPath"
            @click="openConflict(c)"
          >
            <Icon :name="c.isText ? 'textMerge' : 'file'" :size="12" />
            <span class="fm-conflict-path">{{ c.relPath }}</span>
            <span class="fm-conflict-reason">{{ c.reason }}</span>
          </button>
        </div>
        <div v-if="report.errors.length" class="fm-report-col">
          <div class="fm-report-title fm-err">{{ tr('错误', 'Errors') }}</div>
          <div v-for="(err, i) in report.errors" :key="i" class="fm-error-item">{{ err }}</div>
        </div>
      </div>
    </div>

    <!-- Tree table (virtualized for large folder merges) -->
    <div v-if="plan && plan.entries.length" ref="tableWrapEl" class="fm-table-wrap" @scroll.passive="fmVirtual.onScroll()">
      <table class="fm-table">
        <thead>
          <tr>
            <th style="width: 28%">{{ tr('名称', 'Name') }}</th>
            <th style="width: 14%">{{ tr('左侧', 'Left') }}</th>
            <th style="width: 14%">{{ tr('基准', 'Base') }}</th>
            <th style="width: 14%">{{ tr('右侧', 'Right') }}</th>
            <th style="width: 13%; text-align: center">{{ tr('状态', 'Status') }}</th>
            <th style="width: 17%">{{ tr('合并动作', 'Action') }}</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="fmTopSpacer > 0" class="fm-vspacer" aria-hidden="true">
            <td colspan="6" :style="{ height: `${fmTopSpacer}px`, padding: 0, border: 'none' }" />
          </tr>
          <tr
            v-for="entry in virtualVisibleEntries"
            :key="entry.relPath"
            class="fm-row"
            :class="[
              `st-${entry.status}`,
              {
                selected: selectedRels.has(entry.relPath),
                unresolved: entry.action === 'unresolved',
                'conflict-resolved': entry.status === 'conflict' && entry.action !== 'unresolved',
                'act-delete': entry.action === 'delete',
                'dir-conflicts': entry.isDir && (dirAggregates.get(entry.relPath)?.conflicts ?? 0) > 0,
              },
            ]"
            @click="selectRow(entry, $event)"
            @dblclick="onRowDblClick(entry)"
            @contextmenu="openContextMenu(entry, $event)"
          >
            <td class="fm-name-cell" :title="entry.relPath">
              <div class="fm-indent" :style="{ paddingLeft: `${entry.depth * 18 + 6}px` }">
                <button
                  v-if="entry.isDir"
                  class="fm-twisty"
                  :aria-label="collapsedDirs.has(entry.relPath) ? tr('展开文件夹', 'Expand folder') : tr('收起文件夹', 'Collapse folder')"
                  @click.stop="toggleDir(entry.relPath)"
                >
                  <Icon :name="collapsedDirs.has(entry.relPath) ? 'chevronRight' : 'chevronDown'" :size="12" />
                </button>
                <span v-else class="fm-twisty-spacer" />
                <Icon :name="entry.isDir ? 'folder' : 'file'" :size="14" class="fm-item-icon" />
                <span class="fm-label">{{ entry.name }}</span>
              </div>
            </td>
            <td
              v-for="side in (['left', 'base', 'right'] as Side[])"
              :key="side"
              class="fm-side-cell"
              :class="[{ missing: !sideMeta(entry, side), touched: sideTouched(entry, side) }, `side-${side}`]"
              :title="sideMeta(entry, side)?.fullPath ?? ''"
            >
              <template v-if="sideMeta(entry, side)">
                <template v-if="!entry.isDir">
                  <span class="fm-size">{{ formatBytes(sideMeta(entry, side)?.size) }}</span>
                  <span class="fm-time">{{ formatTime(sideMeta(entry, side)?.modifiedMs) }}</span>
                </template>
                <span v-else class="fm-time">{{ tr('目录', 'DIR') }}</span>
              </template>
              <template v-else>—</template>
            </td>
            <td class="fm-status-cell">
              <template v-if="entry.isDir && collapsedDirs.has(entry.relPath) && dirAggregates.get(entry.relPath)">
                <span
                  v-if="dirAggregates.get(entry.relPath)!.conflicts"
                  class="fm-badge st-conflict"
                  :title="tr('折叠目录内的未解决冲突', 'Unresolved conflicts inside')"
                >
                  ⚠ {{ dirAggregates.get(entry.relPath)!.conflicts }}
                </span>
                <span class="fm-badge fm-agg" :title="tr('折叠目录内的变更文件数', 'Changed files inside')">
                  Δ {{ dirAggregates.get(entry.relPath)!.changes }}
                </span>
              </template>
              <template v-else>
                <span class="fm-badge" :class="`st-${entry.status}`" :title="entry.detail || ''">
                  {{ statusLabel(entry.status) }}
                </span>
                <span
                  v-if="entry.status === 'conflict' && entry.autoMergeable"
                  class="fm-auto-hint"
                  :title="tr('文本变更不重叠，可自动合并', 'Non-overlapping text changes — auto-mergeable')"
                >
                  <Icon name="sparkle" :size="10" />
                </span>
              </template>
            </td>
            <td class="fm-action-cell" @click.stop @dblclick.stop>
              <select
                class="select fm-action-select"
                :class="`act-${entry.action}`"
                :value="entry.action"
                :title="entry.isDir ? tr('目录动作会应用到其全部子项', 'Folder actions cascade to all children') : ''"
                @change="onRowActionChange(entry, $event)"
              >
                <option v-for="a in actionOptions(entry)" :key="a" :value="a">{{ actionLabel(a) }}</option>
              </select>
              <span
                v-if="defaultActions.get(entry.relPath) !== entry.action"
                class="fm-override-dot"
                :title="tr(`已手动覆盖（默认：${actionLabel(defaultActions.get(entry.relPath) ?? 'skip')}）`, `Overridden (default: ${actionLabel(defaultActions.get(entry.relPath) ?? 'skip')})`)"
              />
            </td>
          </tr>
          <tr v-if="fmBottomSpacer > 0" class="fm-vspacer" aria-hidden="true">
            <td colspan="6" :style="{ height: `${fmBottomSpacer}px`, padding: 0, border: 'none' }" />
          </tr>
        </tbody>
      </table>
      <div v-if="!visibleEntries.length" class="fm-no-match">
        {{ tr('当前筛选条件下没有条目', 'No entries match the current filter') }}
      </div>
    </div>

    <div v-else-if="plan" class="empty-state">
      <Icon name="check" :size="40" style="color: var(--diff-green)" />
      <div style="font-size: 14px; font-weight: 600">{{ tr('三个文件夹均为空，无需合并', 'All three folders are empty — nothing to merge') }}</div>
    </div>

    <div v-else class="empty-state">
      <Icon name="textMerge" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ tr('三方文件夹合并', '3-way Folder Merge') }}</div>
      <div>
        {{ loading
          ? tr('正在对比...', 'Comparing...')
          : tr('设置左侧、基准、右侧文件夹后点击「对比」，再选择输出文件夹执行合并', 'Set Left, Base and Right folders and press Compare, then choose an Output folder to merge') }}
      </div>
    </div>

    <!-- Context menu -->
    <div
      v-if="ctxMenu"
      class="fm-ctx-menu"
      :style="{ left: `${ctxMenu.x}px`, top: `${ctxMenu.y}px` }"
      @click.stop
    >
      <template v-if="!ctxMenu.entry.isDir">
        <button
          class="fm-ctx-item"
          :disabled="!canOpenTextMerge(ctxMenu.entry)"
          @click="ctxRun(() => openTextMerge(ctxMenu!.entry))"
        >
          <Icon name="textMerge" :size="13" /> {{ tr('打开三方文本合并', 'Open 3-way Text Merge') }}
        </button>
        <button class="fm-ctx-item" @click="ctxRun(() => void openCompare(ctxMenu!.entry))">
          <Icon name="textCompare" :size="13" /> {{ tr('打开对比', 'Open Compare') }}
        </button>
        <div class="fm-ctx-sep" />
      </template>
      <button class="fm-ctx-item" :disabled="!selectedEntries.some((e) => e.left)" @click="ctxRun(() => applyToSelection('takeLeft'))">
        <Icon name="arrowRight" :size="13" /> {{ actionLabel('takeLeft') }}
      </button>
      <button class="fm-ctx-item" :disabled="!selectedEntries.some((e) => e.right)" @click="ctxRun(() => applyToSelection('takeRight'))">
        <Icon name="arrowLeft" :size="13" /> {{ actionLabel('takeRight') }}
      </button>
      <button class="fm-ctx-item" :disabled="!selectedEntries.some((e) => e.base)" @click="ctxRun(() => applyToSelection('takeBase'))">
        <Icon name="arrowDown" :size="13" /> {{ actionLabel('takeBase') }}
      </button>
      <button
        v-if="selectedEntries.some((e) => e.isText && !e.isDir)"
        class="fm-ctx-item"
        @click="ctxRun(() => applyToSelection('mergeText'))"
      >
        <Icon name="sparkle" :size="13" /> {{ actionLabel('mergeText') }}
      </button>
      <button class="fm-ctx-item" @click="ctxRun(() => applyToSelection('skip'))">
        <Icon name="close" :size="13" /> {{ actionLabel('skip') }}
      </button>
      <button class="fm-ctx-item" @click="ctxRun(() => applyToSelection('unresolved'))">
        <Icon name="pin" :size="13" /> {{ tr('标记为未解决', 'Mark Unresolved') }}
      </button>
      <button class="fm-ctx-item" @click="ctxRun(resetSelectionToDefault)">
        <Icon name="refresh" :size="13" /> {{ tr('恢复默认动作', 'Reset to Default Action') }}
      </button>
      <button class="fm-ctx-item danger" @click="ctxRun(() => applyToSelection('delete'))">
        <Icon name="trash" :size="13" /> {{ tr('在输出中删除', 'Delete in Output') }}
      </button>
      <div class="fm-ctx-sep" />
      <button v-if="ctxMenu.entry.left" class="fm-ctx-item" @click="ctxRun(() => void reveal(ctxMenu!.entry.left?.fullPath))">
        <Icon name="folder" :size="13" /> {{ t('openInExplorer') }} ({{ tr('左侧', 'Left') }})
      </button>
      <button v-if="ctxMenu.entry.base" class="fm-ctx-item" @click="ctxRun(() => void reveal(ctxMenu!.entry.base?.fullPath))">
        <Icon name="folder" :size="13" /> {{ t('openInExplorer') }} ({{ tr('基准', 'Base') }})
      </button>
      <button v-if="ctxMenu.entry.right" class="fm-ctx-item" @click="ctxRun(() => void reveal(ctxMenu!.entry.right?.fullPath))">
        <Icon name="folder" :size="13" /> {{ t('openInExplorer') }} ({{ tr('右侧', 'Right') }})
      </button>
    </div>

    <!-- Confirm dialog -->
    <div v-if="confirmOpen && plan" class="modal-backdrop" @mousedown.self="confirmOpen = false">
      <div class="modal-card fm-confirm" role="dialog" aria-modal="true">
        <div class="modal-header">
          <span>{{ tr('确认执行三方文件夹合并', 'Confirm 3-way folder merge') }}</span>
          <button class="btn sm ghost" :aria-label="tr('关闭', 'Close')" :title="tr('关闭', 'Close')" @click="confirmOpen = false"><Icon name="close" :size="12" /></button>
        </div>
        <div class="modal-body fm-confirm-body">
          <div class="fm-confirm-target">
            <span class="side-pill out">{{ tr('输出', 'Output') }}</span>
            <span class="mono">{{ outputInput.trim() }}</span>
          </div>
          <div v-if="outputCollision" class="fm-warn-box">
            {{ tr(`输出文件夹与「${outputCollision}」相同，将直接覆盖其中的文件（原地合并）。`, `The output folder is the ${outputCollision} folder — files there will be overwritten in place.`) }}
          </div>
          <table class="fm-confirm-table">
            <tbody>
              <tr><td>{{ actionLabel('takeLeft') }}</td><td>{{ actionSummary.takeLeft }}</td></tr>
              <tr><td>{{ actionLabel('takeRight') }}</td><td>{{ actionSummary.takeRight }}</td></tr>
              <tr><td>{{ actionLabel('takeBase') }}</td><td>{{ actionSummary.takeBase }}</td></tr>
              <tr><td>{{ actionLabel('mergeText') }}</td><td>{{ actionSummary.mergeText }}</td></tr>
              <tr :class="{ 'fm-danger-row': actionSummary.deleteFiles + actionSummary.deleteDirs > 0 }">
                <td>{{ tr('删除（文件 / 目录）', 'Delete (files / folders)') }}</td>
                <td>{{ actionSummary.deleteFiles }} / {{ actionSummary.deleteDirs }}</td>
              </tr>
              <tr><td>{{ actionLabel('skip') }}</td><td>{{ actionSummary.skip }}</td></tr>
              <tr :class="{ 'fm-warn-row': actionSummary.unresolved > 0 }">
                <td>{{ tr('未解决冲突', 'Unresolved conflicts') }}</td>
                <td>{{ actionSummary.unresolved }}</td>
              </tr>
            </tbody>
          </table>
          <div v-if="actionSummary.unresolved" class="fm-warn-box">
            {{ tr('未解决的冲突不会被自动写入，执行后会列在报告中，可逐个打开三方文本合并手动解决。', 'Unresolved conflicts are not written automatically; they will be listed in the report so you can resolve each in the 3-way text merge.') }}
          </div>
          <div
            v-if="forcePermanentDelete && actionSummary.deleteFiles + actionSummary.deleteDirs > 0"
            class="fm-warn-box"
          >
            {{
              tr(
                '注意：当前平台不支持系统回收站，上述删除项将被永久删除且不可恢复，请仔细核对后再执行。',
                'Warning: Deletions on this platform bypass Recycle Bin and are PERMANENT (cannot be undone).',
              )
            }}
          </div>
          <label v-else-if="actionSummary.deleteFiles + actionSummary.deleteDirs > 0" class="fm-check">
            <input v-model="plan.permanentDelete" type="checkbox" />
            {{ tr('永久删除（不移入回收站）', 'Delete permanently (skip Recycle Bin)') }}
          </label>
        </div>
        <div class="modal-footer">
          <button class="btn" @click="confirmOpen = false">{{ tr('取消', 'Cancel') }}</button>
          <button class="btn primary" :disabled="executing" @click="executeMerge">
            <Icon name="play" :size="12" /> {{ tr('开始合并', 'Merge') }}
          </button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.fm-paths {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 6px 12px;
  padding: 6px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
@media (min-width: 1500px) {
  .fm-paths {
    grid-template-columns: repeat(4, minmax(0, 1fr));
  }
}
.fm-input-warn {
  border-color: var(--diff-amber) !important;
}
.fm-mask {
  width: 150px;
}
.fm-count {
  margin-left: 3px;
  padding: 0 5px;
  border-radius: 8px;
  background: var(--diff-red-bg);
  color: var(--diff-red);
  font-size: 11px;
  font-weight: 700;
}
.fm-search-box {
  position: relative;
  display: inline-flex;
  align-items: center;
}
.fm-search-icon {
  position: absolute;
  left: 7px;
  color: var(--text-muted);
  pointer-events: none;
}
.fm-search-input {
  width: 160px;
  padding-left: 24px;
  padding-right: 22px;
}
.fm-search-clear {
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
.fm-search-clear:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.fm-stats-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-shrink: 0;
  flex-wrap: wrap;
}
.fm-unresolved-note {
  color: var(--diff-red);
  font-weight: 600;
}

/* Report */
.fm-report {
  flex-shrink: 0;
  max-height: 32%;
  display: flex;
  flex-direction: column;
  border-bottom: 1px solid var(--border);
  background: var(--bg-toolbar);
}
.fm-report-head {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 12px;
  font-size: 12px;
  flex-wrap: wrap;
}
.fm-report-body {
  display: flex;
  gap: 12px;
  padding: 0 12px 8px;
  overflow: auto;
  min-height: 0;
}
.fm-report-col {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.fm-report-title {
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
  margin-bottom: 2px;
}
.fm-conflict-item {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 3px 6px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-primary);
  font-size: 11.6px;
  text-align: left;
  cursor: pointer;
}
.fm-conflict-item:hover {
  background: var(--diff-amber-bg);
}
.fm-conflict-path {
  font-family: var(--font-mono);
  color: var(--diff-amber);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.fm-conflict-reason {
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.fm-error-item {
  font-family: var(--font-mono);
  font-size: 11.2px;
  color: var(--diff-red);
  padding: 2px 6px;
  word-break: break-all;
}
.fm-ok {
  color: var(--diff-green);
}
.fm-err {
  color: var(--diff-red);
}

/* Table */
.fm-table-wrap {
  flex: 1;
  overflow: auto;
  min-height: 0;
}
.fm-table {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
  font-size: 12.2px;
}
.fm-table thead th {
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
.fm-row {
  cursor: pointer;
  height: 28px;
  border-bottom: 1px solid var(--border-subtle);
}
.fm-row:hover {
  background: var(--bg-hover);
}
.fm-row.unresolved {
  background: var(--diff-red-bg);
}
.fm-row.conflict-resolved {
  background: var(--diff-amber-bg);
}
.fm-row.selected {
  background: var(--bg-active) !important;
}
.fm-row td {
  padding: 3px 8px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  border-right: 1px solid var(--border-subtle);
}
.fm-indent {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
}
.fm-label {
  overflow: hidden;
  text-overflow: ellipsis;
}
.fm-row.st-unchanged .fm-label {
  color: var(--text-secondary);
}
.fm-row.st-changedLeft .fm-label,
.fm-row.st-addedLeft .fm-label {
  color: var(--diff-blue);
}
.fm-row.st-changedRight .fm-label,
.fm-row.st-addedRight .fm-label {
  color: var(--diff-green);
}
.fm-row.st-changedBothSame .fm-label,
.fm-row.st-addedBothSame .fm-label {
  color: var(--diff-purple);
}
.fm-row.st-conflict .fm-label,
.fm-row.dir-conflicts .fm-label {
  color: var(--diff-red);
  font-weight: 600;
}
.fm-row.st-deletedLeft .fm-label,
.fm-row.st-deletedRight .fm-label,
.fm-row.st-deletedBoth .fm-label {
  color: var(--diff-amber);
}
.fm-row.act-delete .fm-label {
  text-decoration: line-through;
}
.fm-twisty {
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
.fm-twisty-spacer {
  width: 16px;
  flex-shrink: 0;
}
.fm-item-icon {
  color: var(--text-secondary);
}
.fm-side-cell {
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--text-secondary);
}
.fm-side-cell.missing {
  background: var(--hatch-bg);
  color: var(--text-muted);
  text-align: center;
}
.fm-side-cell.touched.side-left:not(.missing) .fm-size {
  color: var(--diff-blue);
  font-weight: 600;
}
.fm-side-cell.touched.side-right:not(.missing) .fm-size {
  color: var(--diff-green);
  font-weight: 600;
}
.fm-size {
  display: inline-block;
  min-width: 58px;
  margin-right: 6px;
  text-align: right;
}
.fm-time {
  color: var(--text-muted);
}
.fm-status-cell {
  text-align: center;
}
.fm-badge {
  display: inline-block;
  padding: 1px 6px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 600;
  margin: 0 1px;
}
.fm-badge.st-unchanged {
  color: var(--text-muted);
}
.fm-badge.st-changedLeft,
.fm-badge.st-addedLeft {
  color: var(--diff-blue);
  background: var(--diff-blue-bg);
}
.fm-badge.st-changedRight,
.fm-badge.st-addedRight {
  color: var(--diff-green);
  background: var(--diff-green-bg);
}
.fm-badge.st-changedBothSame,
.fm-badge.st-addedBothSame {
  color: var(--diff-purple);
  background: var(--diff-purple-bg);
}
.fm-badge.st-conflict {
  color: var(--diff-red);
  background: var(--diff-red-bg);
}
.fm-badge.st-deletedLeft,
.fm-badge.st-deletedRight,
.fm-badge.st-deletedBoth {
  color: var(--diff-amber);
  background: var(--diff-amber-bg);
}
.fm-badge.fm-agg {
  color: var(--diff-amber);
  background: var(--diff-amber-bg);
}
.fm-auto-hint {
  display: inline-flex;
  vertical-align: middle;
  margin-left: 3px;
  color: var(--diff-green);
}
.fm-action-cell {
  position: relative;
}
.fm-action-select {
  width: 100%;
  height: 22px;
  padding-top: 0;
  padding-bottom: 0;
  font-size: 11.5px;
}
.fm-action-select.act-unresolved {
  color: var(--diff-red);
  border-color: var(--diff-red);
  font-weight: 600;
}
.fm-action-select.act-delete {
  color: var(--diff-red);
}
.fm-action-select.act-mergeText {
  color: var(--diff-purple);
}
.fm-override-dot {
  position: absolute;
  top: 4px;
  right: 4px;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--accent);
  pointer-events: auto;
}
.fm-no-match {
  padding: 24px;
  text-align: center;
  color: var(--text-muted);
  font-size: 12px;
}

/* Context menu */
.fm-ctx-menu {
  position: fixed;
  z-index: 950;
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 7px;
  padding: 4px;
  min-width: 220px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.fm-ctx-item {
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
.fm-ctx-item:hover:not(:disabled) {
  background: var(--bg-hover);
}
.fm-ctx-item:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
.fm-ctx-item.danger {
  color: var(--diff-red);
}
.fm-ctx-sep {
  height: 1px;
  background: var(--border);
  margin: 3px 4px;
}

/* Confirm dialog */
.fm-confirm {
  width: 480px;
}
.fm-confirm-body {
  display: flex;
  flex-direction: column;
  gap: 10px;
  font-size: 12.5px;
}
.fm-confirm-target {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.fm-confirm-target .mono {
  font-family: var(--font-mono);
  font-size: 11.6px;
  word-break: break-all;
}
.fm-confirm-table {
  width: 100%;
  border-collapse: collapse;
}
.fm-confirm-table td {
  padding: 4px 8px;
  border-bottom: 1px solid var(--border-subtle);
}
.fm-confirm-table td:last-child {
  text-align: right;
  font-family: var(--font-mono);
  font-weight: 600;
}
.fm-danger-row td {
  color: var(--diff-red);
}
.fm-warn-row td {
  color: var(--diff-amber);
}
.fm-warn-box {
  padding: 7px 10px;
  border-radius: 6px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  font-size: 12px;
  line-height: 1.5;
}
.fm-check {
  display: flex;
  align-items: center;
  gap: 6px;
  color: var(--text-secondary);
  cursor: pointer;
}
</style>
