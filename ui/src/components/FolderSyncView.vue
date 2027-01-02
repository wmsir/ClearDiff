<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, triggerRef, useId, watch } from 'vue';
import Icon from './Icon.vue';
import SessionContextMenu, { type SessionCtxMenuState } from './SessionContextMenu.vue';
import RealtimeSyncBar from './folder/RealtimeSyncBar.vue';
import { localeTag, t, tr } from '../i18n';
import {
  cancelScanJob,
  detectSessionKind,
  executeFolderSync,
  exportSyncPlanHtml,
  isHarmonyRuntime,
  isTauriRuntime,
  loadSessionStore,
  pickFolder,
  planFolderSync,
  saveExportReport,
} from '../api/ipc';
import type {
  CompareCriteria,
  FolderCompareOptions,
  RealtimeSyncEventPayload,
  SessionKind,
  SyncActionItem,
  SyncConflictPolicy,
  SyncExecutionReport,
  SyncOptions,
  SyncPlan,
  SyncPreset,
} from '../api/types';
import { basename, formatBytes } from '../utils/format';
import { appConfirm } from '../composables/useAppDialog';

const CRITERIA_VALUES: readonly CompareCriteria[] = ['timestampSize', 'binary', 'crc32', 'sha256', 'rulesBased'];
const PRESET_VALUES: readonly SyncPreset[] = [
  'updateLeftToRight',
  'updateRightToLeft',
  'mirrorLeftToRight',
  'mirrorRightToLeft',
  'twoWayUpdate',
];
const PARALLEL_VALUES = [1, 2, 4, 8] as const;
const CONFLICT_POLICY_VALUES: readonly SyncConflictPolicy[] = [
  'skip',
  'keepNewer',
  'keepLarger',
  'renameBoth',
];
const ROW_HEIGHT = 31;
const VIRTUAL_THRESHOLD = 250;
const VIRTUAL_OVERSCAN = 14;

const props = defineProps<{
  leftPath: string;
  rightPath: string;
  refreshNonce?: number;
  refreshPaths?: string[];
  defaultOptions?: Record<string, unknown>;
  permanentDelete?: boolean;
  confirmBeforeDelete?: boolean;
  timestampToleranceSecs?: number;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
  (e: 'update-default-options', opts: Record<string, unknown>): void;
  (e: 'open-tab', kind: SessionKind, leftPath: string, rightPath: string, title?: string): void;
}>();



function readEnumOpt<T>(key: string, allowed: readonly T[], fallback: T): T {
  const v = props.defaultOptions?.[key];
  return allowed.includes(v as T) ? (v as T) : fallback;
}

const maxMbpsInputId = useId();
const parallelSelectId = useId();
const conflictPolicySelectId = useId();

const leftInput = ref(props.leftPath);
const rightInput = ref(props.rightPath);
const sessionCtxMenu = ref<SessionCtxMenuState | null>(null);

function swapSides() {
  [leftInput.value, rightInput.value] = [rightInput.value, leftInput.value];
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) void previewSync();
}

function onSyncContextMenu(ev: MouseEvent) {
  const tag = (ev.target as HTMLElement | null)?.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;
  if (window.getSelection()?.toString().trim()) return;
  if (!leftInput.value.trim() && !rightInput.value.trim()) return;
  ev.preventDefault();
  sessionCtxMenu.value = { x: ev.clientX, y: ev.clientY };
}
const preset = ref<SyncPreset>(readEnumOpt('folderSync.preset', PRESET_VALUES, 'updateLeftToRight'));
const criteria = ref<CompareCriteria>(readEnumOpt('folderSync.criteria', CRITERIA_VALUES, 'timestampSize'));
const maskInput = ref(
  typeof props.defaultOptions?.['folderSync.masks'] === 'string'
    ? (props.defaultOptions['folderSync.masks'] as string)
    : '',
);
const backupDirInput = ref(
  typeof props.defaultOptions?.['folderSync.backupDir'] === 'string'
    ? (props.defaultOptions['folderSync.backupDir'] as string)
    : '',
);
const syncPermissions = ref(
  typeof props.defaultOptions?.['folderSync.syncPermissions'] === 'boolean'
    ? (props.defaultOptions['folderSync.syncPermissions'] as boolean)
    : false,
);
const verifyAfterCopy = ref(
  typeof props.defaultOptions?.['folderSync.verifyAfterCopy'] === 'boolean'
    ? (props.defaultOptions['folderSync.verifyAfterCopy'] as boolean)
    : false,
);
const useStatefulTwoWayDb = ref(
  typeof props.defaultOptions?.['folderSync.useStatefulTwoWayDb'] === 'boolean'
    ? (props.defaultOptions['folderSync.useStatefulTwoWayDb'] as boolean)
    : false,
);
const syncWinAttributes = ref(
  typeof props.defaultOptions?.['folderSync.syncWinAttributes'] === 'boolean'
    ? (props.defaultOptions['folderSync.syncWinAttributes'] as boolean)
    : false,
);
const maxMbps = ref<string>(
  typeof props.defaultOptions?.['folderSync.maxMbps'] === 'string'
    ? (props.defaultOptions['folderSync.maxMbps'] as string)
    : typeof props.defaultOptions?.['folderSync.maxMbps'] === 'number' &&
        (props.defaultOptions['folderSync.maxMbps'] as number) > 0
      ? String(props.defaultOptions['folderSync.maxMbps'])
      : '',
);
const maxParallelJobs = ref<number>(
  readEnumOpt('folderSync.maxParallelJobs', PARALLEL_VALUES, 4),
);
const parallelUserConfigured = ref(
  typeof props.defaultOptions?.['folderSync.maxParallelJobs'] === 'number',
);
const conflictPolicy = ref<SyncConflictPolicy>(
  readEnumOpt('folderSync.conflictPolicy', CONFLICT_POLICY_VALUES, 'skip'),
);
const hasRemoteRoot = computed(
  () => leftInput.value.trim().startsWith('remote://') || rightInput.value.trim().startsWith('remote://'),
);
const loading = ref(false);
const activeScanJobId = ref<string | null>(null);
const executing = ref(false);
const exportingReport = ref(false);
const plan = shallowRef<SyncPlan | null>(null);
const lastReport = shallowRef<SyncExecutionReport | null>(null);
const lastRunVerified = ref(false);

function makeScanJobId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  return `fs-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 9)}`;
}

function cancelSyncScan() {
  const jobId = activeScanJobId.value;
  activeScanJobId.value = null;
  previewSeq++;
  loading.value = false;
  if (jobId) {
    void cancelScanJob(jobId);
  }
  emit('status', tr('已取消同步目录扫描', 'Folder sync scan cancelled'));
  emit('notify', tr('已取消当前同步预览扫描', 'Cancelled sync preview scan'), 'info');
}

// Store-backed preferences fallback when parent doesn't pass explicit props
const storePermanentDelete = ref(false);
const storeConfirmDelete = ref(true);
const storeTimestampTolerance = ref(2);
const localPermanentOverride = ref<boolean | null>(null);

const forcePermanentDelete = computed(() => !isTauriRuntime() && !isHarmonyRuntime());
const effectivePermanentDelete = computed(
  () => forcePermanentDelete.value || (localPermanentOverride.value ?? props.permanentDelete ?? storePermanentDelete.value),
);
const effectiveConfirmDelete = computed(() => props.confirmBeforeDelete ?? storeConfirmDelete.value);
const effectiveToleranceSecs = computed(() => props.timestampToleranceSecs ?? storeTimestampTolerance.value);

// Virtual scroll state
const tableWrapRef = ref<HTMLElement | null>(null);
const scrollTop = ref(0);
const viewportHeight = ref(640);

let previewSeq = 0;

function persistOptions() {
  emit('update-default-options', {
    ...(props.defaultOptions ?? {}),
    'folderSync.preset': preset.value,
    'folderSync.criteria': criteria.value,
    'folderSync.masks': maskInput.value,
    'folderSync.backupDir': backupDirInput.value.trim(),
    'folderSync.syncPermissions': syncPermissions.value,
    'folderSync.verifyAfterCopy': verifyAfterCopy.value,
    'folderSync.useStatefulTwoWayDb': useStatefulTwoWayDb.value,
    'folderSync.syncWinAttributes': syncWinAttributes.value,
    'folderSync.maxMbps': String(maxMbps.value ?? '').trim(),
    'folderSync.maxParallelJobs': maxParallelJobs.value,
    'folderSync.conflictPolicy': conflictPolicy.value,
  });
}

function computeMaxBytesPerSec(): number | null {
  const trimmed = String(maxMbps.value ?? '').trim();
  if (!trimmed) return null;
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed <= 0) return null;
  return Math.max(1024, Math.round(parsed * 1024 * 1024));
}

const currentSyncOptions = computed<SyncOptions>(() => {
  const opts: SyncOptions = {
    permanentDelete: effectivePermanentDelete.value,
    backupDir: backupDirInput.value.trim() || null,
    syncPermissions: syncPermissions.value,
    verifyAfterCopy: verifyAfterCopy.value,
  };
  const bps = computeMaxBytesPerSec();
  if (bps !== null) {
    opts.maxBytesPerSec = bps;
  }
  if (parallelUserConfigured.value) {
    opts.maxParallelJobs = maxParallelJobs.value;
  }
  if (syncWinAttributes.value) {
    opts.syncWinAttributes = true;
  }
  if (useStatefulTwoWayDb.value) {
    opts.useStatefulTwoWayDb = true;
  }
  if (conflictPolicy.value !== 'skip') {
    opts.conflictPolicy = conflictPolicy.value;
  }
  return opts;
});

function onParallelJobsChanged() {
  parallelUserConfigured.value = true;
  persistOptions();
}

function onStatefulTwoWayChanged() {
  persistOptions();
  if (leftInput.value.trim() && rightInput.value.trim()) {
    void previewSync();
  }
}

function onSyncWinAttrsChanged() {
  persistOptions();
  if (leftInput.value.trim() && rightInput.value.trim()) {
    void previewSync();
  }
}

async function exportSyncHtmlReport() {
  if (!plan.value || exportingReport.value) return;
  exportingReport.value = true;
  try {
    const html = await exportSyncPlanHtml(plan.value, lastReport.value, localeTag());
    const saved = await saveExportReport(
      `folder-sync-report-${Date.now()}.html`,
      html,
      'HTML Report',
      ['html'],
    );
    if (saved) {
      emit(
        'notify',
        tr('已导出同步 HTML 报告：', 'Exported sync HTML report: ') + saved,
        'success',
      );
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    exportingReport.value = false;
  }
}

async function browseBackupDir() {
  const dir = await pickFolder(t('folder.adv.backupDir'));
  if (!dir) return;
  backupDirInput.value = dir;
  persistOptions();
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
  () => [props.leftPath, props.rightPath],
  ([l, r]) => {
    let changed = false;
    const nextL = (l ?? '').trim();
    const nextR = (r ?? '').trim();
    if (nextL && nextL !== leftInput.value.trim()) {
      leftInput.value = nextL;
      changed = true;
    }
    if (r === '') {
      if (rightInput.value.trim()) {
        rightInput.value = '';
        plan.value = null;
        lastReport.value = null;
      }
    } else if (nextR && nextR !== rightInput.value.trim()) {
      rightInput.value = nextR;
      changed = true;
    }
    if (changed && leftInput.value.trim() && rightInput.value.trim()) {
      void previewSync();
    }
  },
);

watch(
  () => props.refreshNonce,
  (n, old) => {
    if (n === undefined || n === old || !plan.value || executing.value) return;
    const roots = [plan.value.leftRoot, plan.value.rightRoot];
    const paths = props.refreshPaths ?? [];
    if (paths.length > 0 && !paths.some((p) => roots.some((r) => isUnder(p, r)))) return;
    void previewSync({ silent: true, preserveReport: true }).then((ok) => {
      if (!ok) return;
      const msg = t('externalReloaded');
      emit(
        'notify',
        msg === 'externalReloaded'
          ? tr('文件已在外部修改，已刷新同步预览', 'Files changed on disk — sync preview reloaded')
          : msg,
        'info',
      );
    });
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
      if (ex && !exclude.includes(ex)) exclude.push(ex);
    } else if (!include.includes(s)) {
      include.push(s);
    }
  }
  return { include, exclude };
}

function buildCompareOpts(): FolderCompareOptions {
  const { include, exclude } = parseMasks(maskInput.value);
  return {
    criteria: criteria.value,
    timestampToleranceSecs: effectiveToleranceSecs.value,
    includeMasks: include,
    excludeMasks: exclude,
    ignoreEmptyDirs: false,
    followSymlinks: false,
    maxDepth: null,
    compareWinAttributes: syncWinAttributes.value,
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

async function hydratePrefs() {
  try {
    const store = await loadSessionStore();
    const prefs = store.preferences as unknown as Record<string, unknown>;
    if (typeof prefs.permanentDelete === 'boolean') storePermanentDelete.value = prefs.permanentDelete;
    if (typeof prefs.confirmBeforeDelete === 'boolean') storeConfirmDelete.value = prefs.confirmBeforeDelete;
    if (typeof prefs.timestampToleranceSecs === 'number') storeTimestampTolerance.value = prefs.timestampToleranceSecs;
  } catch {
    // Keep safe defaults
  }
}

async function previewSync(opts: { silent?: boolean; preserveReport?: boolean } = {}): Promise<boolean> {
  const l = opts.silent && plan.value ? plan.value.leftRoot : leftInput.value.trim();
  const r = opts.silent && plan.value ? plan.value.rightRoot : rightInput.value.trim();
  if (!l || !r) return false;
  const rootsChanged =
    !plan.value ||
    normPath(plan.value.leftRoot) !== normPath(l) ||
    normPath(plan.value.rightRoot) !== normPath(r);
  if (!opts.silent) {
    emit('update-paths', l, r);
    persistOptions();
    if (activeScanJobId.value) {
      void cancelScanJob(activeScanJobId.value);
    }
    activeScanJobId.value = makeScanJobId();
    loading.value = true;
  }
  if (!opts.preserveReport) {
    lastReport.value = null;
  }
  const seq = ++previewSeq;
  try {
    const nextPlan = await planFolderSync(
      l,
      r,
      preset.value,
      buildCompareOpts(),
      useStatefulTwoWayDb.value,
    );
    if (seq !== previewSeq) return false;
    plan.value = nextPlan;
    if (!opts.silent) {
      emit(
        'status',
        t('msg.sync.previewReady', { count: nextPlan.items.length }),
      );
    }
    return true;
  } catch (err) {
    if (seq === previewSeq) {
      if (rootsChanged) plan.value = null;
      emit('notify', String(err), 'error');
    }
    return false;
  } finally {
    if (seq === previewSeq && !opts.silent) {
      loading.value = false;
      activeScanJobId.value = null;
    }
  }
}

async function runSyncNow() {
  if (!plan.value) return;
  const enabledItems = plan.value.items.filter((i) => i.enabled && isActionSelectable(i.action));
  const conflictCountToResolve =
    conflictPolicy.value !== 'skip'
      ? plan.value.items.filter((i) => i.action === 'conflict').length
      : 0;
  if (enabledItems.length === 0 && conflictCountToResolve === 0) {
    emit('notify', tr('没有勾选任何同步项', 'No sync actions selected'), 'info');
    return;
  }
  const copyLR = enabledItems.filter((i) => i.action === 'copyLeftToRight').length;
  const copyRL = enabledItems.filter((i) => i.action === 'copyRightToLeft').length;
  const delL = enabledItems.filter((i) => i.action === 'deleteLeft').length;
  const delR = enabledItems.filter((i) => i.action === 'deleteRight').length;
  const hasDeletes = delL + delR > 0;
  const permanent = effectivePermanentDelete.value;

  if (hasDeletes || effectiveConfirmDelete.value) {
    const delMode = permanent
      ? tr('永久删除（不可恢复）', 'PERMANENT DELETE (cannot be undone)')
      : tr('移至系统回收站', 'Move to OS Recycle Bin / Trash');
    const summaryLines = [
      t('msg.sync.confirmHeader'),
      `• L → R: ${copyLR}   |   R → L: ${copyRL}`,
      hasDeletes
        ? t('msg.sync.confirmDeletesLine', { delLeft: delL, delRight: delR, mode: delMode })
        : '',
    ].filter(Boolean);
    if (!(await appConfirm(summaryLines.join('\n'), {
      title: tr('执行同步确认', 'Confirm Folder Sync'),
      danger: hasDeletes && permanent,
    }))) return;
  }

  executing.value = true;
  const doVerify = verifyAfterCopy.value;
  try {
    const syncOpts: SyncOptions = {
      ...currentSyncOptions.value,
      permanentDelete: permanent,
      verifyAfterCopy: doVerify,
    };
    const report = await executeFolderSync(
      plan.value.leftRoot,
      plan.value.rightRoot,
      plan.value.items,
      syncOpts,
    );
    lastReport.value = report;
    lastRunVerified.value = doVerify;
    const verifyFail = report.verificationFailures ?? 0;
    const verifiedCount = report.verifiedFiles ?? 0;
    const totalErrCount = report.errors.length + verifyFail;
    const baseNotify = totalErrCount > 0
      ? t('msg.sync.doneWithErrors', {
          copied: report.copiedFiles,
          bytes: formatBytes(report.bytesTransferred),
          deleted: report.deletedItems,
          errors: totalErrCount,
        })
      : t('msg.sync.done', {
          copied: report.copiedFiles,
          bytes: formatBytes(report.bytesTransferred),
          deleted: report.deletedItems,
        });
    const verifySuffix =
      doVerify || verifiedCount > 0 || verifyFail > 0
        ? ' · '
          + tr('已校验 ', 'Verified ')
          + String(verifiedCount)
          + (verifyFail > 0
            ? ' / ' + tr('校验失败 ', 'Verify Failed ') + String(verifyFail)
            : '')
        : '';
    const conflictCopiesSuffix =
      (report.conflictCopiesCreated ?? 0) > 0
        ? ' · ' + tr('冲突副本 ', 'Conflict Copies ') + String(report.conflictCopiesCreated)
        : '';
    emit(
      'notify',
      baseNotify + verifySuffix + conflictCopiesSuffix,
      totalErrCount > 0 ? 'error' : 'success',
    );
    // Preserve lastReport (and any errors) while refreshing the preview list!
    await previewSync({ preserveReport: true });
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    executing.value = false;
  }
}

async function onScheduledTriggerSync() {
  if (executing.value || loading.value) return;
  const l = leftInput.value.trim();
  const r = rightInput.value.trim();
  if (!l || !r) return;
  const refreshed = await previewSync({ silent: true, preserveReport: true });
  if (!refreshed || !plan.value) return;
  const enabledItems = plan.value.items.filter((i) => i.enabled && isActionSelectable(i.action));
  const conflictCountToResolve =
    conflictPolicy.value !== 'skip'
      ? plan.value.items.filter((i) => i.action === 'conflict').length
      : 0;
  if (enabledItems.length === 0 && conflictCountToResolve === 0) {
    emit('status', tr('定时自动同步检查：两侧目录已一致，无需变更', 'Scheduled sync check: folders already in sync'));
    return;
  }
  executing.value = true;
  const doVerify = verifyAfterCopy.value;
  try {
    const syncOpts: SyncOptions = {
      ...currentSyncOptions.value,
      verifyAfterCopy: doVerify,
    };
    const report = await executeFolderSync(
      plan.value.leftRoot,
      plan.value.rightRoot,
      plan.value.items,
      syncOpts,
    );
    lastReport.value = report;
    lastRunVerified.value = doVerify;
    const totalErrCount = report.errors.length + (report.verificationFailures ?? 0);
    emit(
      'notify',
      tr('定时自动同步完成：复制 ', 'Scheduled sync done: copied ')
        + String(report.copiedFiles)
        + tr(' / 删除 ', ' / deleted ')
        + String(report.deletedItems)
        + (totalErrCount > 0 ? tr(' / 错误 ', ' / errors ') + String(totalErrCount) : ''),
      totalErrCount > 0 ? 'error' : 'success',
    );
    await previewSync({ silent: true, preserveReport: true });
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    executing.value = false;
  }
}

function onRealtimeSynced(payload: RealtimeSyncEventPayload) {
  if (payload.errors.length > 0) {
    emit(
      'notify',
      tr('实时自动同步出现异常：', 'Real-time auto-sync error: ') + payload.errors[0],
      'error',
    );
  } else {
    emit(
      'status',
      tr('实时自动同步已更新：复制 ', 'Real-time auto-sync updated: copied ')
        + String(payload.copiedFiles)
        + tr(' / 删除 ', ' / deleted ')
        + String(payload.deletedItems),
    );
  }
  if (!executing.value && !loading.value) {
    void previewSync({ silent: true, preserveReport: true });
  }
}

async function browseSide(side: 'left' | 'right') {
  const dir = await pickFolder(
    side === 'left' ? tr('选择左侧目录', 'Select left folder') : tr('选择右侧目录', 'Select right folder'),
  );
  if (!dir) return;
  if (side === 'left') leftInput.value = dir;
  else rightInput.value = dir;
  emit('update-paths', leftInput.value.trim(), rightInput.value.trim());
  if (leftInput.value.trim() && rightInput.value.trim()) void previewSync();
}

function isActionSelectable(action: SyncActionItem['action']): boolean {
  return action !== 'conflict' && action !== 'skip';
}

function toggleAll(val: boolean) {
  if (!plan.value) return;
  let changed = false;
  for (const item of plan.value.items) {
    if (isActionSelectable(item.action) && item.enabled !== val) {
      item.enabled = val;
      changed = true;
    }
  }
  if (changed) triggerRef(plan);
}

function toggleItemRow(item: SyncActionItem) {
  if (isActionSelectable(item.action)) {
    item.enabled = !item.enabled;
    triggerRef(plan);
  }
}

function setItemEnabled(item: SyncActionItem, enabled: boolean) {
  if (isActionSelectable(item.action) && item.enabled !== enabled) {
    item.enabled = enabled;
    triggerRef(plan);
  }
}

const resolvableConflictCount = computed(() =>
  conflictPolicy.value !== 'skip'
    ? (plan.value?.items.filter((i) => i.action === 'conflict').length ?? 0)
    : 0,
);

const activeItemsCount = computed(
  () =>
    (plan.value?.items.filter((i) => i.enabled && isActionSelectable(i.action)).length ?? 0) +
    resolvableConflictCount.value,
);

function joinRootAndRel(root: string, rel: string): string {
  const cleanRel = rel.replace(/^[/\\]+/, '');
  if (!root) return cleanRel;
  if (root.includes('\\') && !root.startsWith('demo://') && !root.startsWith('remote://')) {
    return `${root.replace(/[\\/]+$/, '')}\\${cleanRel.replace(/\//g, '\\')}`;
  }
  return `${root.replace(/\/+$/, '')}/${cleanRel.replace(/\\/g, '/')}`;
}

async function inspectSyncItem(item: SyncActionItem) {
  if (!plan.value || item.isDir) return;
  if (/文件\s*vs\s*文件夹|file\s*vs\s*folder/i.test(item.reason)) {
    emit('notify', tr('类型冲突（文件与文件夹同名），无法直接对比内容', 'Type conflict (file vs folder) — cannot open file diff'), 'info');
    return;
  }
  const fullL = joinRootAndRel(plan.value.leftRoot, item.relPath);
  const fullR = joinRootAndRel(plan.value.rightRoot, item.relPath);
  let lPath = fullL;
  let rPath = fullR;
  const reason = item.reason || '';
  if (item.action === 'deleteLeft') {
    rPath = '';
  } else if (item.action === 'deleteRight') {
    lPath = '';
  } else if (item.action === 'copyLeftToRight' && /仅左侧|镜像新增|left\s*only/i.test(reason)) {
    rPath = '';
  } else if (item.action === 'copyRightToLeft' && /仅右侧|镜像新增|right\s*only/i.test(reason)) {
    lPath = '';
  }
  const probeL = lPath || rPath;
  const probeR = rPath || lPath;
  const detected = await detectSessionKind(probeL, probeR);
  const finalKind: SessionKind = detected === 'folderCompare' ? 'textCompare' : detected;
  emit('open-tab', finalKind, lPath, rPath, basename(item.relPath));
}

// Virtual windowing for large sync plans (> 250 items)
const planItems = computed(() => plan.value?.items ?? []);
const useVirtual = computed(() => planItems.value.length > VIRTUAL_THRESHOLD);
const virtualStart = computed(() => {
  if (!useVirtual.value) return 0;
  return Math.max(0, Math.floor(scrollTop.value / ROW_HEIGHT) - VIRTUAL_OVERSCAN);
});
const virtualEnd = computed(() => {
  if (!useVirtual.value) return planItems.value.length;
  const count = Math.ceil(viewportHeight.value / ROW_HEIGHT) + VIRTUAL_OVERSCAN * 2;
  return Math.min(planItems.value.length, virtualStart.value + count);
});
const renderedItems = computed(() =>
  useVirtual.value ? planItems.value.slice(virtualStart.value, virtualEnd.value) : planItems.value,
);
const topSpacerHeight = computed(() => (useVirtual.value ? virtualStart.value * ROW_HEIGHT : 0));
const bottomSpacerHeight = computed(() =>
  useVirtual.value ? (planItems.value.length - virtualEnd.value) * ROW_HEIGHT : 0,
);

let syncScrollRafId: number | null = null;
let syncTableResizeObs: ResizeObserver | null = null;

watch(
  tableWrapRef,
  (el) => {
    syncTableResizeObs?.disconnect();
    syncTableResizeObs = null;
    if (!el) return;
    viewportHeight.value = el.clientHeight || 640;
    scrollTop.value = el.scrollTop;
    if (typeof ResizeObserver !== 'undefined') {
      syncTableResizeObs = new ResizeObserver(() => {
        if (tableWrapRef.value && tableWrapRef.value.clientHeight > 0) {
          viewportHeight.value = tableWrapRef.value.clientHeight;
        }
      });
      syncTableResizeObs.observe(el);
    }
  },
  { flush: 'post' },
);

watch(plan, () => {
  scrollTop.value = 0;
  if (tableWrapRef.value) tableWrapRef.value.scrollTop = 0;
});

function onTableScroll() {
  if (syncScrollRafId !== null) return;
  syncScrollRafId = window.requestAnimationFrame(() => {
    syncScrollRafId = null;
    if (tableWrapRef.value) {
      scrollTop.value = tableWrapRef.value.scrollTop;
      viewportHeight.value = tableWrapRef.value.clientHeight || 640;
    }
  });
}

onBeforeUnmount(() => {
  if (activeScanJobId.value) {
    void cancelScanJob(activeScanJobId.value);
    activeScanJobId.value = null;
  }
  if (syncScrollRafId !== null) {
    window.cancelAnimationFrame(syncScrollRafId);
    syncScrollRafId = null;
  }
  syncTableResizeObs?.disconnect();
  syncTableResizeObs = null;
});

function actionLabel(a: SyncActionItem['action']): string {
  switch (a) {
    case 'copyLeftToRight': return tr('复制到右侧 →', 'Copy to Right →');
    case 'copyRightToLeft': return tr('← 复制到左侧', '← Copy to Left');
    case 'deleteLeft': return tr('删除左侧', 'Delete Left');
    case 'deleteRight': return tr('删除右侧', 'Delete Right');
    case 'conflict':
      if (conflictPolicy.value === 'keepNewer') return tr('冲突 · 保留较新', 'Conflict (Keep Newer)');
      if (conflictPolicy.value === 'keepLarger') return tr('冲突 · 保留较大', 'Conflict (Keep Larger)');
      if (conflictPolicy.value === 'renameBoth') return tr('冲突 · 保留双副本', 'Conflict (Keep Both)');
      return tr('冲突跳过', 'Conflict (Skip)');
    default: return tr('跳过', 'Skip');
  }
}

onMounted(() => {
  void hydratePrefs();
  if (leftInput.value && rightInput.value) void previewSync();
});
</script>

<template>
  <div class="session-view" @contextmenu="onSyncContextMenu">
    <div class="session-toolbar">
      <select v-model="preset" class="select" @change="previewSync()">
        <option value="updateLeftToRight">{{ t('presetUpdateLR') }}</option>
        <option value="updateRightToLeft">{{ t('presetUpdateRL') }}</option>
        <option value="mirrorLeftToRight">{{ t('presetMirrorLR') }}</option>
        <option value="mirrorRightToLeft">{{ t('presetMirrorRL') }}</option>
        <option value="twoWayUpdate">{{ t('presetTwoWay') }}</option>
      </select>

      <select
        v-model="criteria"
        class="select"
        :title="tr('文件比较方式', 'Comparison criteria')"
        @change="previewSync()"
      >
        <option value="timestampSize">{{ t('criteriaTimeSize') }}</option>
        <option value="binary">{{ t('criteriaBinary') }}</option>
        <option value="crc32">{{ t('criteriaCrc') }}</option>
        <option value="sha256">{{ t('criteriaSha256') }}</option>
        <option value="rulesBased">{{ t('criteriaRules') }}</option>
      </select>

      <input
        v-model="maskInput"
        class="input mono sync-mask-input"
        placeholder="*.ts;*.rs;-node_modules"
        :title="tr('过滤掩码，用分号分隔，-开头表示排除（回车刷新预览）', 'Filter masks separated by ; — prefix - to exclude (Enter to preview)')"
        @keydown.enter="previewSync()"
      />

      <button class="btn" :disabled="loading || !leftInput || !rightInput" @click="previewSync()">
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
      <button class="btn sm" :disabled="!plan" @click="toggleAll(true)">{{ tr('全选', 'Select All') }}</button>
      <button class="btn sm" :disabled="!plan" @click="toggleAll(false)">{{ tr('全不选', 'Select None') }}</button>

      <label
        v-if="!forcePermanentDelete"
        class="sync-del-mode"
        :title="tr('默认将删除的文件移入系统回收站；勾选后改为永久删除', 'Deletions go to OS Recycle Bin / Trash by default; check to delete permanently')"
      >
        <input
          type="checkbox"
          :checked="effectivePermanentDelete"
          @change="localPermanentOverride = ($event.target as HTMLInputElement).checked"
        />
        {{ tr('永久删除', 'Permanent Delete') }}
      </label>

      <div style="flex: 1" />
      <button
        type="button"
        class="btn sm"
        data-testid="btn-sync-export-html"
        :disabled="!plan || exportingReport"
        :title="tr('导出当前同步计划与执行结果为独立 HTML 报告', 'Export current sync plan and execution summary as an HTML report')"
        @click="exportSyncHtmlReport"
      >
        <Icon name="download" :size="13" />
        {{ tr('导出同步报告 (HTML)', 'Export Sync Report') }}
      </button>
      <button class="btn sm" :disabled="!leftInput || !rightInput" @click="emit('save-session', leftInput, rightInput)">
        <Icon name="save" :size="13" />
        {{ t('saveSession') }}
      </button>
    </div>

    <div class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input
          v-model="leftInput"
          class="input mono"
          :placeholder="tr('左侧源目录...', 'Left source folder...')"
          @keydown.enter="previewSync()"
        />
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <button
        type="button"
        class="btn ghost sm"
        :disabled="!leftInput && !rightInput"
        :title="tr('交换左右两侧文件夹', 'Swap Left and Right folders')"
        :aria-label="tr('交换左右两侧文件夹', 'Swap Left and Right folders')"
        @click="swapSides"
      >
        ⇄
      </button>
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input
          v-model="rightInput"
          class="input mono"
          :placeholder="tr('右侧目标目录...', 'Right target folder...')"
          @keydown.enter="previewSync()"
        />
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
    </div>

    <div class="sync-adv-bar">
      <div class="sync-backup-box">
        <span class="sync-adv-label">{{ t('folder.adv.backupDir') }}</span>
        <input
          v-model="backupDirInput"
          class="input mono sync-backup-input"
          data-testid="sync-backup-dir-input"
          :placeholder="t('folder.adv.backupDirPlaceholder')"
          @change="persistOptions"
        />
        <button
          type="button"
          class="btn sm"
          data-testid="btn-sync-pick-backup-dir"
          @click="browseBackupDir"
        >
          {{ t('browse') }}
        </button>
        <button
          v-if="backupDirInput.trim()"
          type="button"
          class="btn sm ghost"
          :aria-label="t('close')"
          @click="backupDirInput = ''; persistOptions()"
        >
          <Icon name="close" :size="11" />
        </button>
      </div>
      <label
        class="sync-del-mode sync-stateful-check"
        :class="{ 'is-highlighted': preset === 'twoWayUpdate' }"
        :title="
          tr(
            '记录上次同步基线状态，在双向同步模式下准确识别并传播单侧删除操作',
            'Track the last synced baseline to accurately propagate deletions during two-way sync',
          )
        "
      >
        <input
          v-model="useStatefulTwoWayDb"
          type="checkbox"
          data-testid="chk-sync-stateful-db"
          @change="onStatefulTwoWayChanged"
        />
        {{ tr('有状态双向同步（准确传播删除）', 'Stateful Two-Way Sync (Track Deletions)') }}
      </label>
      <label
        class="sync-del-mode"
        :title="tr('同步复制文件时同步保留只读/隐藏/系统/归档等文件属性', 'Preserve Read-Only / Hidden / System / Archive file attributes when copying')"
      >
        <input
          v-model="syncWinAttributes"
          type="checkbox"
          data-testid="chk-sync-win-attrs"
          @change="onSyncWinAttrsChanged"
        />
        {{ tr('同步文件属性', 'Sync Attributes') }}
      </label>
      <div class="sync-compact-field">
        <label :for="maxMbpsInputId" class="sync-adv-label">
          {{ tr('限速 (MB/s)', 'Speed Limit') }}
        </label>
        <input
          :id="maxMbpsInputId"
          v-model="maxMbps"
          type="number"
          min="0"
          step="0.5"
          class="input mono sync-mbps-input"
          data-testid="input-sync-max-mbps"
          placeholder="0"
          :title="tr('限制文件传输速率（单位 MB/s，0 或留空为不限速）', 'Limit copy throughput in MB/s (0 or blank for unlimited)')"
          @change="persistOptions"
        />
      </div>
      <div class="sync-compact-field">
        <label :for="parallelSelectId" class="sync-adv-label">
          {{ tr('并发数', 'Concurrency') }}
        </label>
        <select
          :id="parallelSelectId"
          v-model.number="maxParallelJobs"
          class="select sync-parallel-select"
          data-testid="select-sync-parallel"
          :title="tr('同时执行文件复制的最大并发任务数', 'Maximum parallel file copy workers')"
          @change="onParallelJobsChanged"
        >
          <option v-for="n in PARALLEL_VALUES" :key="n" :value="n">{{ n }}</option>
        </select>
      </div>
      <div class="sync-compact-field">
        <label :for="conflictPolicySelectId" class="sync-adv-label">
          {{ tr('冲突处理策略', 'Conflict Policy') }}
        </label>
        <select
          :id="conflictPolicySelectId"
          v-model="conflictPolicy"
          class="select sync-conflict-select"
          data-testid="select-sync-conflict-policy"
          :title="tr('当两侧同时修改同一文件时的零数据丢失冲突处理策略', 'Zero-data-loss conflict resolution policy when both sides modified the same file')"
          @change="persistOptions"
        >
          <option value="skip">{{ tr('跳过冲突', 'Skip') }}</option>
          <option value="keepNewer">{{ tr('保留较新', 'Keep Newer') }}</option>
          <option value="keepLarger">{{ tr('保留较大', 'Keep Larger') }}</option>
          <option value="renameBoth">{{ tr('双方重命名保留副本', 'Keep Both Copies') }}</option>
        </select>
      </div>
      <label class="sync-del-mode">
        <input
          v-model="syncPermissions"
          type="checkbox"
          data-testid="chk-sync-permissions"
          @change="persistOptions"
        />
        {{ t('folder.adv.comparePermissions') }}
      </label>
      <label
        class="sync-del-mode"
        :title="tr('每次复制文件完成后重新核验源与目标的 SHA-256 哈希，确保零损传输', 'Re-compute and compare SHA-256 hashes after each file copy to guarantee integrity')"
      >
        <input
          v-model="verifyAfterCopy"
          type="checkbox"
          data-testid="chk-sync-verify-copy"
          @change="persistOptions"
        />
        {{ tr('复制后校验 SHA-256', 'Verify SHA-256 after copy') }}
      </label>
      <span v-if="hasRemoteRoot" class="stat-pill blue" data-testid="sync-remote-badge">
        <Icon name="globe" :size="11" />
        {{ t('folder.adv.remoteSync') }}
      </span>
    </div>

    <!-- Real-Time Auto-Sync Watch & Scheduled Sync Timer Bar -->
    <RealtimeSyncBar
      :left-root="leftInput.trim()"
      :right-root="rightInput.trim()"
      :preset="preset"
      :sync-options="currentSyncOptions"
      :use-stateful-two-way-db="useStatefulTwoWayDb"
      :has-remote-root="hasRemoteRoot"
      :busy="loading || executing"
      @trigger-sync="onScheduledTriggerSync"
      @realtime-synced="onRealtimeSynced"
      @notify="(msg, lv) => emit('notify', msg, lv)"
    />

    <!-- Scanning Progress Banner -->
    <div v-if="loading" class="sync-scan-banner" data-testid="sync-scan-banner" role="status">
      <span class="sync-scan-spinner" aria-hidden="true" />
      <span>{{ tr('正在扫描两侧目录并生成同步计划...', 'Scanning folders and building sync plan...') }}</span>
      <button
        type="button"
        class="btn sm danger"
        data-testid="btn-cancel-sync-scan"
        @click="cancelSyncScan"
      >
        <Icon name="close" :size="12" /> {{ tr('取消扫描', 'Cancel Scan') }}
      </button>
    </div>

    <div v-if="plan" class="sync-summary">
      <span class="stat-pill green">L → R {{ tr('复制', 'Copy') }}: {{ plan.copyToRightCount }}</span>
      <span class="stat-pill blue">R → L {{ tr('复制', 'Copy') }}: {{ plan.copyToLeftCount }}</span>
      <span class="stat-pill red">{{ tr('删除左侧', 'Delete L') }}: {{ plan.deleteLeftCount }}</span>
      <span class="stat-pill red">{{ tr('删除右侧', 'Delete R') }}: {{ plan.deleteRightCount }}</span>
      <span v-if="plan.conflictCount" class="stat-pill amber">{{ tr('冲突', 'Conflicts') }}: {{ plan.conflictCount }}</span>
      <span class="stat-pill">{{ tr('预计传输', 'Est. Transfer') }}: {{ formatBytes(plan.totalTransferBytes) }}</span>
      <span class="stat-pill" :class="forcePermanentDelete ? 'amber' : ''">
        {{
          forcePermanentDelete
            ? tr('删除模式: 永久（无回收站）', 'Delete: Permanent (no Trash)')
            : effectivePermanentDelete
              ? tr('删除模式: 永久', 'Delete: Permanent')
              : tr('删除模式: 回收站', 'Delete: Trash')
        }}
      </span>
      <span
        v-if="plan?.truncated"
        class="stat-pill amber"
        :title="tr('目录条目过多已截断；为防止误删，镜像删除操作已自动禁用', 'Directory listing was truncated; mirror deletions were automatically disabled for safety')"
      >
        ⚠ {{ tr('目录已截断 · 已保护禁用镜像删除', 'Truncated · Mirror Deletes Disabled') }}
      </span>
      <span
        v-if="lastReport"
        class="stat-pill"
        data-testid="sync-last-report-pill"
        :class="lastReport.errors.length || (lastReport.verificationFailures ?? 0) > 0 ? 'red' : 'green'"
        style="margin-left: auto"
      >
        {{ tr('上次执行', 'Last run') }}:
        {{ tr('复制', 'Copied') }} {{ lastReport.copiedFiles }}
        / {{ tr('删除', 'Deleted') }} {{ lastReport.deletedItems }}
        <template v-if="lastReport.backedUpCount">
          / {{ t('folder.adv.backupDir') }} {{ lastReport.backedUpCount }}
        </template>
        <template
          v-if="
            lastRunVerified ||
            (lastReport.verifiedFiles ?? 0) > 0 ||
            (lastReport.verificationFailures ?? 0) > 0
          "
        >
          / {{ tr('SHA-256 已校验', 'Verified') }} {{ lastReport.verifiedFiles ?? 0 }}
          <template v-if="(lastReport.verificationFailures ?? 0) > 0">
            / {{ tr('校验失败', 'Verify Failed') }} {{ lastReport.verificationFailures }}
          </template>
        </template>
        / {{ tr('错误', 'Errors') }} {{ lastReport.errors.length }}
      </span>
      <span
        v-if="lastReport && (lastReport.conflictCopiesCreated ?? 0) > 0"
        class="stat-pill purple"
        data-testid="sync-conflict-copies-pill"
        :title="tr('冲突处理策略自动重命名保留的副本数量', 'Conflict copies preserved with unique names to avoid data loss')"
      >
        {{ tr('冲突副本', 'Conflict Copies') }}: {{ lastReport.conflictCopiesCreated }}
      </span>
    </div>

    <!-- Visible Error Drawer from Last Sync Execution -->
    <div
      v-if="lastReport && (lastReport.errors.length > 0 || (lastReport.verificationFailures ?? 0) > 0)"
      class="sync-errors-box"
    >
      <div class="sync-errors-head">
        <span>
          {{
            t('msg.sync.lastErrorsHeader', {
              count: lastReport.errors.length + (lastReport.verificationFailures ?? 0),
            })
          }}
        </span>
        <button class="btn sm ghost" :title="tr('关闭错误面板', 'Dismiss errors')" :aria-label="tr('关闭错误面板', 'Dismiss errors')" @click="lastReport = null">
          <Icon name="close" :size="11" />
        </button>
      </div>
      <div class="sync-errors-list">
        <div v-if="(lastReport.verificationFailures ?? 0) > 0" class="sync-error-line mono">
          {{ tr('SHA-256 校验失败文件数：', 'Post-copy SHA-256 verification failures: ') }}{{ lastReport.verificationFailures }}
        </div>
        <div v-for="(err, idx) in lastReport.errors" :key="idx" class="sync-error-line mono">{{ err }}</div>
      </div>
    </div>

    <div v-if="plan && plan.items.length > 0" ref="tableWrapRef" class="sync-table-wrap" @scroll.passive="onTableScroll">
      <table class="sync-table">
        <thead>
          <tr>
            <th style="width: 64px; text-align: center; white-space: nowrap">{{ tr('执行', 'Run') }}</th>
            <th style="width: 38%">{{ tr('相对路径', 'Relative Path') }}</th>
            <th style="width: 16%">{{ tr('同步动作', 'Action') }}</th>
            <th style="width: 11%; text-align: right">{{ tr('大小', 'Size') }}</th>
            <th>{{ tr('原因说明', 'Reason') }}</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="topSpacerHeight > 0" aria-hidden="true">
            <td colspan="5" :style="{ height: `${topSpacerHeight}px`, padding: 0, border: 'none' }" />
          </tr>
          <tr
            v-for="item in renderedItems"
            :key="item.relPath + item.action"
            tabindex="0"
            :class="{ 'sync-file-row': !item.isDir }"
            :title="!item.isDir ? t('syncRowDblClickTip') : undefined"
            @keydown.space.prevent="toggleItemRow(item)"
            @dblclick="inspectSyncItem(item)"
          >
            <td style="text-align: center" @dblclick.stop>
              <input
                :checked="item.enabled"
                type="checkbox"
                :disabled="!isActionSelectable(item.action)"
                @change="setItemEnabled(item, ($event.target as HTMLInputElement).checked)"
              />
            </td>
            <td class="mono">{{ item.relPath }}</td>
            <td>
              <span class="act-badge" :class="item.action">{{ actionLabel(item.action) }}</span>
            </td>
            <td class="mono" style="text-align: right">{{ item.isDir ? 'DIR' : formatBytes(item.size) }}</td>
            <td style="color: var(--text-secondary)">{{ item.reason }}</td>
          </tr>
          <tr v-if="bottomSpacerHeight > 0" aria-hidden="true">
            <td colspan="5" :style="{ height: `${bottomSpacerHeight}px`, padding: 0, border: 'none' }" />
          </tr>
        </tbody>
      </table>
    </div>

    <div v-else-if="plan && plan.items.length === 0" class="empty-state">
      <Icon name="check" :size="40" style="color: var(--diff-green)" />
      <div style="font-size: 14px; font-weight: 600">
        {{ tr('两侧目录已满足当前同步策略，无需执行任何文件变更', 'Both folders already satisfy the selected sync strategy — no changes needed') }}
      </div>
    </div>

    <div v-else class="empty-state">
      <Icon name="folderSync" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('folderSync') }}</div>
      <div>
        {{ t('msg.sync.emptyHint', { action: t('syncPreview') }) }}
      </div>
    </div>
    <SessionContextMenu
      :menu="sessionCtxMenu"
      :left-path="leftInput"
      :right-path="rightInput"
      :can-swap="true"
      :can-open-folder="true"
      @close="sessionCtxMenu = null"
      @swap="swapSides"
      @open-tab="(kind, l, r) => emit('open-tab', kind as 'folderCompare', l, r)"
      @notify="(m, lv) => emit('notify', m, lv)"
    />
  </div>
</template>

<style scoped>
.sync-mask-input {
  width: 145px;
}
.sync-adv-bar {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 5px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.sync-backup-box {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: 1;
  min-width: 260px;
}
.sync-adv-label {
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-secondary);
  white-space: nowrap;
}
.sync-backup-input {
  flex: 1;
  min-width: 180px;
}
.sync-del-mode {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 11.5px;
  color: var(--text-secondary);
  cursor: pointer;
  white-space: nowrap;
}
.sync-stateful-check {
  padding: 2px 6px;
  border-radius: 5px;
  border: 1px solid transparent;
  transition: background 0.14s ease, border-color 0.14s ease, color 0.14s ease;
}
.sync-stateful-check.is-highlighted {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent-text);
  font-weight: 600;
}
.sync-compact-field {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  white-space: nowrap;
}
.sync-mbps-input {
  width: 68px;
  height: 24px;
  text-align: right;
}
.sync-parallel-select {
  height: 24px;
  font-size: 11.5px;
  padding: 0 6px;
}
.sync-conflict-select {
  height: 24px;
  font-size: 11.5px;
  padding: 0 6px;
}
.sync-summary {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.sync-scan-banner {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 12px;
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  font-weight: 500;
  flex-shrink: 0;
}
.sync-scan-banner .btn {
  margin-left: auto;
}
.sync-scan-spinner {
  width: 12px;
  height: 12px;
  border-radius: 50%;
  border: 2px solid currentColor;
  border-top-color: transparent;
  animation: sync-spin 0.8s linear infinite;
  flex-shrink: 0;
}
@keyframes sync-spin {
  to {
    transform: rotate(360deg);
  }
}
.sync-errors-box {
  background: var(--diff-red-bg);
  border-bottom: 1px solid var(--border);
  padding: 6px 12px;
  max-height: 150px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.sync-errors-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 12px;
  font-weight: 600;
  color: var(--diff-red);
}
.sync-errors-list {
  overflow: auto;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.sync-error-line {
  font-size: 11.2px;
  color: var(--diff-red);
  word-break: break-all;
}
.sync-table-wrap {
  flex: 1;
  overflow: auto;
  min-height: 0;
}
.sync-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12.2px;
}
.sync-table th {
  position: sticky;
  top: 0;
  z-index: 2;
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
.sync-table tr.sync-file-row {
  cursor: pointer;
}
.sync-table tbody tr:focus-visible {
  outline: 1.5px solid var(--accent);
  outline-offset: -1.5px;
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
