<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue';
import Icon from './Icon.vue';
import SessionContextMenu, { type SessionCtxMenuState } from './SessionContextMenu.vue';
import SqliteSchemaModal from './table/SqliteSchemaModal.vue';
import LiveDbConnectModal, { type LiveDbTableComparePayload } from './table/LiveDbConnectModal.vue';
import { htmlLangTag, t, tr } from '../i18n';
import {
  applyTableStructuralEdits,
  compareLiveDbTables,
  compareTableFiles,
  compareWorkbookSheets,
  computeTableGroupBy,
  evaluateTableFilterSync,
  exportMergedTable,
  exportTableAsXlsx,
  exportTableDiffHtml as exportTableDiffHtmlIpc,
  mergeTablesThreeWay,
  pickFile,
  saveExportReport,
  saveFileDialog,
  saveTableCellEdits,
} from '../api/ipc';
import type {
  LiveDbConfig,
  SessionKind,
  SheetDiffSummary,
  TableAlignedRow,
  TableCellEdit,
  TableColumnRule,
  TableColumnSummary,
  TableColumnType,
  TableCompareOptions,
  TableCompareResult,
  TableGroupByResult,
  TableMergeResult,
  TableMergeRow,
  TableMergeRowKind,
  TableSortSpec,
  TableStructuralEdit,
} from '../api/types';
import { appConfirm, appPrompt } from '../composables/useAppDialog';
import {
  clearDraftSnapshot,
  formatDraftTime,
  loadDraftSnapshot,
  makeDraftKey,
  saveDraftSnapshot,
  type TableEditDraftSnapshot,
} from '../composables/useDraftRecovery';

// ---------------------------------------------------------------------------
// v1.0.3 IPC contract
// ---------------------------------------------------------------------------
interface TableColumnInfo {
  name: string;
  leftIndex?: number | null;
  rightIndex?: number | null;
  ignored: boolean;
  isKey: boolean;
  hidden?: boolean;
  colType?: TableColumnType;
  diffCells?: number;
}
type TableCompareOptionsV3 = TableCompareOptions & {
  alignByHeader: boolean;
  ignoredColumns: number[];
  columnRules?: TableColumnRule[];
  columnOrder?: number[];
};
type TableCompareResultV3 = TableCompareResult & { columns?: TableColumnInfo[]; alignedByHeader?: boolean };

async function exportTableDiffHtml(res: TableCompareResult, leftLabel: string, rightLabel: string, onlyDiffs: boolean): Promise<string> {
  try {
    return await exportTableDiffHtmlIpc(res, leftLabel, rightLabel, onlyDiffs);
  } catch {
    return buildHtmlReport(res as TableCompareResultV3, leftLabel, rightLabel, onlyDiffs);
  }
}

const props = withDefaults(
  defineProps<{
    leftPath: string;
    rightPath: string;
    refreshNonce?: number;
    refreshPaths?: string[];
    defaultOptions?: Record<string, unknown>;
  }>(),
  { refreshNonce: 0, refreshPaths: () => [], defaultOptions: () => ({}) },
);

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
  (e: 'update-default-options', opts: Record<string, unknown>): void;
  (e: 'dirty-change', dirty: boolean): void;
  (e: 'open-tab', kind: SessionKind, leftPath: string, rightPath: string): void;
}>();



// ---------------------------------------------------------------------------
// Options (persisted per-view through defaultOptions / update-default-options)
// ---------------------------------------------------------------------------
const d = props.defaultOptions ?? {};
const pick = <T,>(k: string, fallback: T): T => (d[k] !== undefined && typeof d[k] === typeof fallback ? (d[k] as T) : fallback);

const TABLE_FILE_EXTENSIONS = [
  'csv',
  'tsv',
  'txt',
  'xlsx',
  'xls',
  'xlsm',
  'xlsb',
  'ods',
  'parquet',
  'json',
  'jsonl',
  'ndjson',
  'md',
  'markdown',
  'html',
  'htm',
  'db',
  'sqlite',
  'sqlite3',
  'sql',
];

type TableViewMode = 'compare' | 'merge3';
type MergeCellChoice = 'left' | 'right' | 'base' | 'custom';
type MergeExportFormat = 'csv' | 'tsv' | 'xlsx' | 'json';

const tableMode = ref<TableViewMode>('compare');
const basePathIn = ref('');
const baseSheet = ref('');
const leftPathIn = ref(props.leftPath);
const rightPathIn = ref(props.rightPath);
const loadedLeftPath = ref('');
const loadedRightPath = ref('');
const loadedDelimiter = ref<string>(pick('delimiter', ''));
const loadedHasHeader = ref<boolean>(pick('hasHeader', true));
let compareSeq = 0;
const loading = ref(false);
const result = shallowRef<TableCompareResultV3 | null>(null);
const filterMode = ref<'all' | 'diffs' | 'same' | 'leftOnly' | 'rightOnly'>('all');
const delimiter = ref<string>(pick('delimiter', ''));
const hasHeader = ref(pick('hasHeader', true));
const alignByHeader = ref(pick('alignByHeader', true));
const keyCols = ref<number[]>([0]);
const ignoredCols = ref<number[]>([]);
const columnRules = ref<Record<number, TableColumnRule>>({});
const columnOrder = ref<number[]>([]);
const showColManager = ref(false);
const showColSummary = ref(pick('showColSummary', true));
const ignoreCase = ref(pick('ignoreCase', false));
const ignoreWhitespace = ref(pick('ignoreWhitespace', true));
const numericTol = ref<string>(pick('numericTol', ''));
const fixedWidthsInput = ref<string>(pick('fixedWidthsInput', ''));
const onlyDiffCols = ref(pick('onlyDiffCols', false));
const compareFormulas = ref(pick('compareFormulas', false));
const sortBeforeCompare = ref(pick('sortBeforeCompare', false));
const normalizeDates = ref(pick('normalizeDates', false));
const normalizeCurrency = ref(pick('normalizeCurrency', false));
const sortSpecs = ref<TableSortSpec[]>([]);
const addSortSelect = ref<string>('');
const filterExpr = ref<string>('');
const showSqliteSchemaModal = ref(false);
const showLiveDbModal = ref(false);
interface LiveDbSessionState {
  leftLabel: string;
  rightLabel: string;
  leftConfig: LiveDbConfig;
  rightConfig: LiveDbConfig;
  leftTable: string;
  rightTable: string;
}
const liveDbSession = shallowRef<LiveDbSessionState | null>(null);
const showGroupByPanel = ref(false);
const groupByCol = ref<number>(0);
const groupByValCol = ref<string>('');
const groupByLoading = ref(false);
const groupByError = ref<string | null>(null);
const groupByResult = shallowRef<TableGroupByResult | null>(null);
let groupBySeq = 0;
const leftSheet = ref<string>('');
const rightSheet = ref<string>('');
const addKeySelect = ref<string>('');

function isSqlitePath(p: string): boolean {
  return /\.(?:db|sqlite|sqlite3|db3|s3db)$/i.test((p || '').trim());
}

const showSqliteSchemaBtn = computed<boolean>(
  () =>
    isSqlitePath(leftPathIn.value) ||
    isSqlitePath(rightPathIn.value) ||
    isSqlitePath(loadedLeftPath.value) ||
    isSqlitePath(loadedRightPath.value),
);

const parsedFixedWidths = computed<number[]>(() => {
  const raw = fixedWidthsInput.value.trim();
  if (!raw) return [];
  const out: number[] = [];
  for (const part of raw.split(/[,;\s]+/)) {
    if (!part) continue;
    const n = Number(part);
    if (Number.isInteger(n) && n > 0 && n <= 10000) {
      out.push(n);
    }
  }
  return out;
});

// 3-Way Table Merge state
let mergeSeq = 0;
const mergeLoading = ref(false);
const mergeExporting = ref(false);
const mergeExportFormat = ref<MergeExportFormat>('csv');
const mergeResult = shallowRef<TableMergeResult | null>(null);
const mergeFilter = ref<'all' | 'conflicts' | 'changed' | 'equal'>('all');
const mergeCellOverrides = shallowRef<Map<string, { value: string; choice: MergeCellChoice }>>(new Map());
const mergeRowIncluded = shallowRef<Map<number, boolean>>(new Map());
const activeConflictIdx = ref<number>(-1);
const mergeInlineEdit = ref<{ rowIndex: number; colIdx: number; value: string } | null>(null);
const mergeInlineInputEl = ref<HTMLInputElement | null>(null);
const mergeTableScrollEl = ref<HTMLDivElement | null>(null);
const mergeRowLimit = ref<number>(500);

const sheetSummaries = shallowRef<SheetDiffSummary[]>([]);
const sheetOverviewLoading = ref(false);
let sheetOverviewSeq = 0;

const selectedRowIdx = ref<number>(-1);
const selectedRowIndices = shallowRef<Set<number>>(new Set());
const selectedColIdx = ref<number>(-1);
const structSide = ref<'left' | 'right'>('left');
const structBusy = ref(false);
const exportingXlsx = ref(false);

watch(
  [
    delimiter,
    hasHeader,
    alignByHeader,
    ignoreCase,
    ignoreWhitespace,
    numericTol,
    fixedWidthsInput,
    showColSummary,
    onlyDiffCols,
    compareFormulas,
    sortBeforeCompare,
    normalizeDates,
    normalizeCurrency,
  ],
  () => {
    emit('update-default-options', {
      delimiter: delimiter.value,
      hasHeader: hasHeader.value,
      alignByHeader: alignByHeader.value,
      ignoreCase: ignoreCase.value,
      ignoreWhitespace: ignoreWhitespace.value,
      numericTol: numericTol.value,
      fixedWidthsInput: fixedWidthsInput.value,
      showColSummary: showColSummary.value,
      onlyDiffCols: onlyDiffCols.value,
      compareFormulas: compareFormulas.value,
      sortBeforeCompare: sortBeforeCompare.value,
      normalizeDates: normalizeDates.value,
      normalizeCurrency: normalizeCurrency.value,
    });
  },
);

watch(
  () => [props.leftPath, props.rightPath],
  async ([l, r]) => {
    const nextL = (l ?? '').trim();
    const nextR = (r ?? '').trim();
    const leftChanged = Boolean(nextL && nextL !== leftPathIn.value.trim());
    const rightChanged = nextR !== rightPathIn.value.trim();
    if (!leftChanged && !rightChanged) return;
    if (pendingCount.value > 0 && !(await confirmDiscardPendingEdits())) return;
    let changed = false;
    if (leftChanged) {
      leftPathIn.value = nextL;
      leftSheet.value = '';
      changed = true;
    }
    if (rightChanged) {
      rightPathIn.value = nextR;
      rightSheet.value = '';
      if (!nextR) {
        result.value = null;
        loadedRightPath.value = '';
        sheetSummaries.value = [];
        clearEdits();
        const key = currentTableDraftKey();
        if (key) clearDraftSnapshot(key);
        lastSavedTableDraftKey = null;
      } else {
        changed = true;
      }
    }
    if (changed && leftPathIn.value.trim() && rightPathIn.value.trim()) {
      liveDbSession.value = null;
      void runCompare(true);
    }
  },
);

// External change auto-refresh (platform contract #54)
watch(
  () => props.refreshNonce,
  async (n, o) => {
    if (!n || n === o || !result.value) return;
    if (pendingCount.value > 0) {
      if (!(await appConfirm(t('externalChangedConfirm'), { title: tr('外部文件已更改', 'External File Changed'), danger: true }))) {
        emit('notify', t('externalChangedKept'), 'info');
        return;
      }
      clearEdits();
    }
    await runCompare();
    emit('notify', t('externalReloaded'), 'info');
  },
);

async function confirmDiscardPendingEdits(): Promise<boolean> {
  if (pendingCount.value === 0) return true;
  const ok = await appConfirm(
    tr('此操作将重新比较并丢弃未保存的单元格编辑，是否继续？', 'This will re-compare and discard unsaved cell edits. Continue?'),
    { title: tr('丢弃未保存编辑', 'Discard Unsaved Edits'), danger: true },
  );
  if (ok) {
    clearEdits();
    const key = currentTableDraftKey();
    if (key) clearDraftSnapshot(key);
    lastSavedTableDraftKey = null;
    pendingTableDraft.value = null;
  }
  return ok;
}

function buildTableCompareOptions(): TableCompareOptionsV3 {
  const tolStr = String(numericTol.value ?? '').trim();
  const tolVal = tolStr === '' ? null : Number(tolStr);
  const activeRules = Object.values(columnRules.value).filter(
    (r) => r.colType !== 'auto' || r.numericTolerance != null || r.ignoreCase != null || r.hidden,
  );
  return {
    delimiter: delimiter.value || null,
    hasHeader: hasHeader.value,
    keyColumns: keyCols.value,
    ignoreCase: ignoreCase.value,
    ignoreWhitespace: ignoreWhitespace.value,
    numericTolerance: tolVal != null && Number.isFinite(tolVal) ? tolVal : null,
    leftSheet: leftSheet.value || null,
    rightSheet: rightSheet.value || null,
    alignByHeader: alignByHeader.value && hasHeader.value,
    ignoredColumns: ignoredCols.value,
    columnRules: activeRules,
    columnOrder: columnOrder.value,
    compareFormulas: compareFormulas.value,
    sortBeforeCompare: sortBeforeCompare.value,
    ...(normalizeDates.value ? { normalizeDates: true } : {}),
    ...(normalizeCurrency.value ? { normalizeCurrency: true } : {}),
    ...(sortSpecs.value.length > 0
      ? {
          sortSpecs: sortSpecs.value.map((s) => ({
            colIndex: s.colIndex,
            descending: Boolean(s.descending),
          })),
        }
      : {}),
    ...(parsedFixedWidths.value.length > 0 ? { fixedWidths: parsedFixedWidths.value } : {}),
  };
}

const liveDbCompareOptions = computed<TableCompareOptions>(() => buildTableCompareOptions());

async function onApplyLiveDbTableResult(
  payload: Partial<LiveDbTableComparePayload> & {
    result: TableCompareResult;
    leftLabel: string;
    rightLabel: string;
  },
) {
  if (pendingCount.value > 0 && !(await confirmDiscardPendingEdits())) return;
  clearEdits();
  compareSeq++;
  tableMode.value = 'compare';
  const res = payload.result as TableCompareResultV3;
  result.value = res;
  leftPathIn.value = payload.leftLabel;
  rightPathIn.value = payload.rightLabel;
  loadedLeftPath.value = payload.leftLabel;
  loadedRightPath.value = payload.rightLabel;
  leftSheet.value = '';
  rightSheet.value = '';
  sheetOverviewSeq++;
  sheetSummaries.value = [];
  if (payload.leftConfig && payload.rightConfig && payload.leftTable && payload.rightTable) {
    liveDbSession.value = {
      leftLabel: payload.leftLabel,
      rightLabel: payload.rightLabel,
      leftConfig: payload.leftConfig,
      rightConfig: payload.rightConfig,
      leftTable: payload.leftTable,
      rightTable: payload.rightTable,
    };
  } else {
    liveDbSession.value = null;
  }
  const colCount = res.headers.length;
  keyCols.value = keyCols.value.filter((c) => c < colCount);
  ignoredCols.value = ignoredCols.value.filter((c) => c < colCount);
  sortSpecs.value = sortSpecs.value.filter((s) => s.colIndex < colCount);
  if (groupByCol.value >= colCount) groupByCol.value = 0;
  if (groupByValCol.value !== '' && Number(groupByValCol.value) >= colCount) {
    groupByValCol.value = '';
  }
  if (showGroupByPanel.value) {
    void runGroupByPivot();
  } else {
    groupByResult.value = null;
  }
  selectedColIdx.value = -1;
  selectedRowIdx.value = -1;
  activeDiffRowIdx.value = -1;
  selectedRowIndices.value = new Set();
  autoSizeColumns();
  showLiveDbModal.value = false;
  const s = res.stats;
  emit(
    'status',
    t('msg.table.compareStatus', {
      total: s.totalRows,
      diffRows: s.diffRows,
      diffCells: s.diffCells,
      leftOnly: s.leftOnlyRows,
      rightOnly: s.rightOnlyRows,
    }),
  );
  emit(
    'notify',
    tr('已载入在线数据库表数据对比结果', 'Loaded live database table comparison result'),
    'success',
  );
}

async function runCompare(skipConfirm = false) {
  const l = leftPathIn.value.trim();
  const r = rightPathIn.value.trim();
  if (!l || !r) return;
  if (!skipConfirm && !(await confirmDiscardPendingEdits())) {
    // Revert delimiter/hasHeader back to the currently loaded snapshot so Save Edits stays consistent
    delimiter.value = loadedDelimiter.value;
    hasHeader.value = loadedHasHeader.value;
    return;
  }
  clearEdits();
  const activeLiveDb =
    liveDbSession.value &&
    liveDbSession.value.leftLabel === l &&
    liveDbSession.value.rightLabel === r
      ? liveDbSession.value
      : null;
  if (!activeLiveDb) {
    liveDbSession.value = null;
    emit('update-paths', l, r);
  }
  const seq = ++compareSeq;
  const pathsChanged = l !== loadedLeftPath.value || r !== loadedRightPath.value;
  loading.value = true;
  try {
    const opts = buildTableCompareOptions();
    const res = (
      activeLiveDb
        ? await compareLiveDbTables(
            activeLiveDb.leftConfig,
            activeLiveDb.rightConfig,
            activeLiveDb.leftTable,
            activeLiveDb.rightTable,
            opts,
          )
        : await compareTableFiles(l, r, opts)
    ) as TableCompareResultV3;
    if (seq !== compareSeq) return;
    result.value = res;
    loadedLeftPath.value = l;
    loadedRightPath.value = r;
    loadedDelimiter.value = delimiter.value;
    loadedHasHeader.value = hasHeader.value;
    if (res.activeLeftSheet) leftSheet.value = res.activeLeftSheet;
    if (res.activeRightSheet) rightSheet.value = res.activeRightSheet;
    const hasMultiSheets =
      !activeLiveDb &&
      ((res.leftSheets?.length ?? 0) > 1 ||
        (res.rightSheets?.length ?? 0) > 1 ||
        (res.leftSheets?.length === 1 && res.rightSheets?.length === 1 && res.leftSheets[0] !== res.rightSheets[0]));
    if (hasMultiSheets) {
      void refreshWorkbookSheetOverview(l, r, opts);
    } else {
      sheetOverviewSeq++;
      sheetSummaries.value = [];
    }
    const colCount = res.headers.length;
    keyCols.value = keyCols.value.filter((c) => c < colCount);
    ignoredCols.value = ignoredCols.value.filter((c) => c < colCount);
    sortSpecs.value = sortSpecs.value.filter((s) => s.colIndex < colCount);
    if (groupByCol.value >= colCount) groupByCol.value = 0;
    if (groupByValCol.value !== '' && Number(groupByValCol.value) >= colCount) {
      groupByValCol.value = '';
    }
    if (showGroupByPanel.value) {
      void runGroupByPivot();
    } else {
      groupByResult.value = null;
    }
    if (selectedColIdx.value >= colCount) selectedColIdx.value = -1;
    if (selectedRowIdx.value >= res.rows.length) selectedRowIdx.value = -1;
    selectedRowIndices.value = new Set();
    autoSizeColumns();
    const s = res.stats;
    checkRecoverableTableDraft();
    emit(
      'status',
      t('msg.table.compareStatus', {
        total: s.totalRows,
        diffRows: s.diffRows,
        diffCells: s.diffCells,
        leftOnly: s.leftOnlyRows,
        rightOnly: s.rightOnlyRows,
      }),
    );
  } catch (err) {
    if (seq !== compareSeq) return;
    if (pathsChanged) {
      result.value = null;
      loadedLeftPath.value = '';
      loadedRightPath.value = '';
      sheetSummaries.value = [];
    }
    emit('notify', String(err), 'error');
  } finally {
    if (seq === compareSeq) loading.value = false;
  }
}

async function refreshWorkbookSheetOverview(l: string, r: string, opts: TableCompareOptionsV3) {
  const seq = ++sheetOverviewSeq;
  sheetOverviewLoading.value = true;
  try {
    const list = await compareWorkbookSheets(l, r, opts);
    if (seq !== sheetOverviewSeq) return;
    sheetSummaries.value = list;
  } catch {
    if (seq !== sheetOverviewSeq) return;
    sheetSummaries.value = [];
  } finally {
    if (seq === sheetOverviewSeq) sheetOverviewLoading.value = false;
  }
}

function sheetStatusLabel(status: string): string {
  if (status === 'modified') return t('table.adv.sheetModified');
  if (status === 'equal') return t('table.adv.sheetEqual');
  if (status === 'leftOnly') return t('table.adv.sheetLeftOnly');
  if (status === 'rightOnly') return t('table.adv.sheetRightOnly');
  return status;
}

function isOverviewSheetActive(sh: SheetDiffSummary): boolean {
  if (sh.status === 'leftOnly') return leftSheet.value === sh.sheetName;
  if (sh.status === 'rightOnly') return rightSheet.value === sh.sheetName;
  return leftSheet.value === sh.sheetName && rightSheet.value === sh.sheetName;
}

async function selectOverviewSheet(sh: SheetDiffSummary) {
  if (isOverviewSheetActive(sh)) return;
  if (!(await confirmDiscardPendingEdits())) return;
  if (sh.status === 'leftOnly') {
    leftSheet.value = sh.sheetName;
  } else if (sh.status === 'rightOnly') {
    rightSheet.value = sh.sheetName;
  } else {
    leftSheet.value = sh.sheetName;
    rightSheet.value = sh.sheetName;
  }
  void runCompare(true);
}

const diffSheets = computed<SheetDiffSummary[]>(() =>
  sheetSummaries.value.filter((sh) => sh.status !== 'equal'),
);

async function jumpToNextDiffSheet() {
  const list = sheetSummaries.value;
  if (list.length === 0 || diffSheets.value.length === 0) {
    emit('notify', tr('没有含差异的工作表或表格', 'No sheets or HTML tables with differences'), 'info');
    return;
  }
  const curIdx = list.findIndex((sh) => isOverviewSheetActive(sh));
  for (let step = 1; step <= list.length; step++) {
    const candidate = list[(curIdx + step + list.length) % list.length];
    if (candidate && candidate.status !== 'equal') {
      await selectOverviewSheet(candidate);
      return;
    }
  }
}

function toggleCompareFormulas() {
  compareFormulas.value = !compareFormulas.value;
  void runCompare();
}

async function browseSide(side: 'base' | 'left' | 'right') {
  try {
    if (side !== 'base' && tableMode.value === 'compare' && !(await confirmDiscardPendingEdits())) return;
    const title =
      side === 'base'
        ? tr('选择基准表格文件', 'Choose base table file')
        : side === 'left'
          ? tr('选择左侧表格文件', 'Choose left table file')
          : tr('选择右侧表格文件', 'Choose right table file');
    const picked = await pickFile(title, 'Table Files', TABLE_FILE_EXTENSIONS);
    if (!picked) return;
    if (side === 'base') {
      basePathIn.value = picked;
      baseSheet.value = '';
    } else if (side === 'left') {
      leftPathIn.value = picked;
      leftSheet.value = '';
    } else {
      rightPathIn.value = picked;
      rightSheet.value = '';
    }
    if (side !== 'base') {
      emit('update-paths', leftPathIn.value.trim(), rightPathIn.value.trim());
    }
    if (tableMode.value === 'merge3') {
      if (basePathIn.value.trim() && leftPathIn.value.trim() && rightPathIn.value.trim()) {
        void runThreeWayMerge();
      }
    } else if (leftPathIn.value.trim() && rightPathIn.value.trim()) {
      void runCompare(true);
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function onOptionChanged() {
  if (tableMode.value === 'merge3') {
    if (basePathIn.value.trim() && leftPathIn.value.trim() && rightPathIn.value.trim()) {
      void runThreeWayMerge();
    }
  } else {
    void runCompare();
  }
}

// ---------------------------------------------------------------------------
// Numeric column summaries (2-Way footer bar)
// ---------------------------------------------------------------------------
const numericColumnSummaries = computed<TableColumnSummary[]>(() =>
  (result.value?.columnSummaries ?? []).filter(
    (s) => s.leftNumericCount > 0 || s.rightNumericCount > 0,
  ),
);

function formatSummaryNumber(val: number | null | undefined): string {
  if (val == null || !Number.isFinite(val)) return '—';
  if (Math.abs(val) >= 1000) {
    return val.toLocaleString(undefined, { maximumFractionDigits: 4 });
  }
  return String(Number(val.toFixed(4)));
}

function formatSummaryDelta(val: number | null | undefined): string {
  if (val == null || !Number.isFinite(val)) return '—';
  if (Math.abs(val) < 1e-12) return '0';
  const sign = val > 0 ? '+' : '-';
  return `${sign}${formatSummaryNumber(Math.abs(val))}`;
}

function summaryDeltaClass(val: number | null | undefined): string {
  if (val == null || !Number.isFinite(val) || Math.abs(val) < 1e-12) return 'delta-zero';
  return val > 0 ? 'delta-pos' : 'delta-neg';
}

// ---------------------------------------------------------------------------
// 3-Way Table Merge (Base / Left / Right)
// ---------------------------------------------------------------------------
function mergeCellKey(rowIndex: number, colIdx: number): string {
  return `${rowIndex}:${colIdx}`;
}

function isMergeRowIncluded(row: TableMergeRow): boolean {
  return mergeRowIncluded.value.get(row.rowIndex) ?? row.includeInOutput;
}

function toggleMergeRowIncluded(row: TableMergeRow) {
  const next = new Map(mergeRowIncluded.value);
  next.set(row.rowIndex, !isMergeRowIncluded(row));
  mergeRowIncluded.value = next;
}

function effectiveMergeCellValue(row: TableMergeRow, colIdx: number): string {
  const ov = mergeCellOverrides.value.get(mergeCellKey(row.rowIndex, colIdx));
  if (ov !== undefined) return ov.value;
  return row.cells[colIdx]?.merged ?? '';
}

function mergeCellChoice(row: TableMergeRow, colIdx: number): MergeCellChoice | null {
  return mergeCellOverrides.value.get(mergeCellKey(row.rowIndex, colIdx))?.choice ?? null;
}

function isMergeCellUnresolved(row: TableMergeRow, colIdx: number): boolean {
  const c = row.cells[colIdx];
  return Boolean(c?.conflict && !mergeCellOverrides.value.has(mergeCellKey(row.rowIndex, colIdx)));
}

function resolveMergeCell(row: TableMergeRow, colIdx: number, choice: 'left' | 'right' | 'base') {
  const c = row.cells[colIdx];
  if (!c) return;
  const val = choice === 'left' ? (c.left ?? '') : choice === 'right' ? (c.right ?? '') : (c.base ?? '');
  const next = new Map(mergeCellOverrides.value);
  next.set(mergeCellKey(row.rowIndex, colIdx), { value: val, choice });
  mergeCellOverrides.value = next;
  if (
    mergeInlineEdit.value &&
    mergeInlineEdit.value.rowIndex === row.rowIndex &&
    mergeInlineEdit.value.colIdx === colIdx
  ) {
    mergeInlineEdit.value = null;
  }
}

function resolveAllMergeConflicts(choice: 'left' | 'right' | 'base') {
  const res = mergeResult.value;
  if (!res) return;
  const next = new Map(mergeCellOverrides.value);
  let resolved = 0;
  for (const row of res.rows) {
    for (let ci = 0; ci < row.cells.length; ci++) {
      const c = row.cells[ci];
      if (!c.conflict) continue;
      const val = choice === 'left' ? (c.left ?? '') : choice === 'right' ? (c.right ?? '') : (c.base ?? '');
      next.set(mergeCellKey(row.rowIndex, ci), { value: val, choice });
      resolved++;
    }
  }
  mergeCellOverrides.value = next;
  mergeInlineEdit.value = null;
  if (resolved > 0) {
    emit(
      'notify',
      tr('已批量处理冲突单元格：', 'Resolved conflicting cells: ') + String(resolved),
      'success',
    );
  }
}

function startMergeInlineEdit(row: TableMergeRow, colIdx: number) {
  mergeInlineEdit.value = {
    rowIndex: row.rowIndex,
    colIdx,
    value: effectiveMergeCellValue(row, colIdx),
  };
  void nextTick(() => {
    mergeInlineInputEl.value?.focus();
    mergeInlineInputEl.value?.select();
  });
}

function commitMergeInlineEdit() {
  const ed = mergeInlineEdit.value;
  if (!ed) return;
  const next = new Map(mergeCellOverrides.value);
  next.set(mergeCellKey(ed.rowIndex, ed.colIdx), { value: ed.value, choice: 'custom' });
  mergeCellOverrides.value = next;
  mergeInlineEdit.value = null;
}

function cancelMergeInlineEdit() {
  mergeInlineEdit.value = null;
}

const mergeConflictCells = computed<Array<{ rowIndex: number; colIdx: number }>>(() => {
  const res = mergeResult.value;
  if (!res) return [];
  const out: Array<{ rowIndex: number; colIdx: number }> = [];
  for (const row of res.rows) {
    for (let ci = 0; ci < row.cells.length; ci++) {
      if (row.cells[ci]?.conflict) {
        out.push({ rowIndex: row.rowIndex, colIdx: ci });
      }
    }
  }
  return out;
});

const unresolvedConflictCount = computed<number>(() => {
  let count = 0;
  for (const item of mergeConflictCells.value) {
    if (!mergeCellOverrides.value.has(mergeCellKey(item.rowIndex, item.colIdx))) {
      count++;
    }
  }
  return count;
});

const activeMergeConflictKey = computed<string>(() => {
  const item = mergeConflictCells.value[activeConflictIdx.value];
  return item ? mergeCellKey(item.rowIndex, item.colIdx) : '';
});

const mergeSummaryCounts = computed(() => {
  const res = mergeResult.value;
  if (!res) {
    return {
      equal: 0,
      autoMerged: 0,
      conflictRows: 0,
      conflictCells: 0,
      unresolvedCells: 0,
      added: 0,
      deleted: 0,
      outputRows: 0,
    };
  }
  const s = res.summary;
  let outputRows = 0;
  for (const row of res.rows) {
    if (isMergeRowIncluded(row)) outputRows++;
  }
  return {
    equal: s.equalRows,
    autoMerged: s.autoLeftRows + s.autoRightRows + s.autoBothSameRows,
    conflictRows: s.conflictRows,
    conflictCells: s.conflictCells,
    unresolvedCells: unresolvedConflictCount.value,
    added: s.addedLeftRows + s.addedRightRows,
    deleted: s.deletedLeftRows + s.deletedRightRows,
    outputRows,
  };
});

const filteredMergeRows = computed<TableMergeRow[]>(() => {
  const res = mergeResult.value;
  if (!res) return [];
  if (mergeFilter.value === 'all') return res.rows;
  if (mergeFilter.value === 'conflicts') return res.rows.filter((r) => r.conflictCount > 0);
  if (mergeFilter.value === 'changed') return res.rows.filter((r) => r.kind !== 'equal');
  return res.rows.filter((r) => r.kind === 'equal');
});

const displayedMergeRows = computed<TableMergeRow[]>(() =>
  filteredMergeRows.value.slice(0, mergeRowLimit.value),
);

function mergeKindBadge(kind: TableMergeRowKind): string {
  switch (kind) {
    case 'equal':
      return '=';
    case 'autoLeft':
      return '←L';
    case 'autoRight':
      return 'R→';
    case 'autoBothSame':
      return '≈';
    case 'conflict':
      return '!';
    case 'addedLeft':
      return '+L';
    case 'addedRight':
      return '+R';
    case 'deletedLeft':
      return '−L';
    case 'deletedRight':
      return '−R';
    default:
      return '·';
  }
}

function mergeKindTitle(kind: TableMergeRowKind): string {
  switch (kind) {
    case 'equal':
      return tr('三方相同', 'Equal across all three');
    case 'autoLeft':
      return tr('自动采用左侧修改', 'Auto-merged from Left');
    case 'autoRight':
      return tr('自动采用右侧修改', 'Auto-merged from Right');
    case 'autoBothSame':
      return tr('左右修改一致，已自动合并', 'Both sides changed identically (auto-merged)');
    case 'conflict':
      return tr('存在冲突，需确认采用值', 'Conflict — choose Left, Right, Base, or edit inline');
    case 'addedLeft':
      return tr('左侧新增行', 'Row added on Left');
    case 'addedRight':
      return tr('右侧新增行', 'Row added on Right');
    case 'deletedLeft':
      return tr('左侧删除行', 'Row deleted on Left');
    case 'deletedRight':
      return tr('右侧删除行', 'Row deleted on Right');
    default:
      return kind;
  }
}

function jumpMergeConflict(step: 1 | -1) {
  const list = mergeConflictCells.value;
  if (list.length === 0) {
    emit('notify', tr('当前三路合并没有冲突单元格', 'No conflicting cells in this 3-way merge'), 'info');
    return;
  }
  if (mergeFilter.value === 'equal') {
    mergeFilter.value = 'all';
  }
  const n = list.length;
  const cur = activeConflictIdx.value;
  let nextIdx = cur < 0 ? (step === 1 ? 0 : n - 1) : (cur + step + n) % n;
  // Prefer next/prev unresolved conflict when some remain
  if (unresolvedConflictCount.value > 0) {
    for (let k = 1; k <= n; k++) {
      const idx = cur < 0 ? (step === 1 ? k - 1 : n - k) : (cur + step * k + n * k) % n;
      const cand = list[idx];
      if (!mergeCellOverrides.value.has(mergeCellKey(cand.rowIndex, cand.colIdx))) {
        nextIdx = idx;
        break;
      }
    }
  }
  activeConflictIdx.value = nextIdx;
  const target = list[nextIdx];
  const visibleIdx = filteredMergeRows.value.findIndex((r) => r.rowIndex === target.rowIndex);
  if (visibleIdx >= mergeRowLimit.value) {
    mergeRowLimit.value = visibleIdx + 100;
  }
  void nextTick(() => {
    const key = mergeCellKey(target.rowIndex, target.colIdx);
    const cellEl = mergeTableScrollEl.value?.querySelector<HTMLElement>(
      `[data-merge-cell="${key}"]`,
    );
    cellEl?.scrollIntoView({ block: 'center', inline: 'center', behavior: 'smooth' });
  });
}

async function runThreeWayMerge() {
  const b = basePathIn.value.trim();
  const l = leftPathIn.value.trim();
  const r = rightPathIn.value.trim();
  if (!b || !l || !r) {
    emit(
      'notify',
      tr('请先选择基准、左侧与右侧三个表格文件', 'Please select Base, Left, and Right table files first'),
      'info',
    );
    return;
  }
  emit('update-paths', l, r);
  const seq = ++mergeSeq;
  mergeLoading.value = true;
  try {
    const tolStr = String(numericTol.value ?? '').trim();
    const tolVal = tolStr === '' ? null : Number(tolStr);
    const opts: TableCompareOptions = {
      delimiter: delimiter.value || null,
      hasHeader: hasHeader.value,
      keyColumns: keyCols.value,
      ignoreCase: ignoreCase.value,
      ignoreWhitespace: ignoreWhitespace.value,
      numericTolerance: tolVal != null && !Number.isNaN(tolVal) ? tolVal : null,
      leftSheet: leftSheet.value || baseSheet.value || null,
      rightSheet: rightSheet.value || baseSheet.value || null,
      alignByHeader: alignByHeader.value && hasHeader.value,
      ignoredColumns: ignoredCols.value,
      compareFormulas: compareFormulas.value,
      sortBeforeCompare: sortBeforeCompare.value,
      ...(normalizeDates.value ? { normalizeDates: true } : {}),
      ...(normalizeCurrency.value ? { normalizeCurrency: true } : {}),
      ...(sortSpecs.value.length > 0
        ? {
            sortSpecs: sortSpecs.value.map((s) => ({
              colIndex: s.colIndex,
              descending: Boolean(s.descending),
            })),
          }
        : {}),
      ...(parsedFixedWidths.value.length > 0 ? { fixedWidths: parsedFixedWidths.value } : {}),
    };
    const res = await mergeTablesThreeWay(b, l, r, opts);
    if (seq !== mergeSeq) return;
    mergeResult.value = res;
    mergeCellOverrides.value = new Map();
    mergeRowIncluded.value = new Map();
    mergeInlineEdit.value = null;
    activeConflictIdx.value = -1;
    mergeRowLimit.value = 500;
    if (res.activeBaseSheet) baseSheet.value = res.activeBaseSheet;
    if (res.activeLeftSheet) leftSheet.value = res.activeLeftSheet;
    if (res.activeRightSheet) rightSheet.value = res.activeRightSheet;
    const s = res.summary;
    emit(
      'status',
      tr('三路合并完成', '3-Way Merge ready') +
        ` · ${tr('总行', 'Rows')}: ${s.totalRows} · ${tr('自动合并', 'Auto')}: ${s.autoLeftRows + s.autoRightRows + s.autoBothSameRows} · ${tr('冲突格', 'Conflicts')}: ${s.conflictCells}`,
    );
  } catch (err) {
    if (seq !== mergeSeq) return;
    emit('notify', String(err), 'error');
  } finally {
    if (seq === mergeSeq) mergeLoading.value = false;
  }
}

async function exportMergedTableFile() {
  const res = mergeResult.value;
  if (!res || mergeExporting.value) return;
  if (unresolvedConflictCount.value > 0) {
    const proceed = await appConfirm(
      tr(
        '仍有未手动解决的冲突单元格，是否按当前显示的合并值导出？',
        'There are unresolved conflict cells. Export using the currently displayed merged values anyway?',
      ),
      { title: tr('导出合并表格', 'Export Merged Table') },
    );
    if (!proceed) return;
  }
  const fmt = mergeExportFormat.value;
  const exts = [fmt, 'csv', 'tsv', 'xlsx', 'json'].filter((v, i, a) => a.indexOf(v) === i);
  mergeExporting.value = true;
  try {
    const outPath = await saveFileDialog(
      tr('导出合并表格', 'Export Merged Table'),
      `merged-table-${Date.now()}.${fmt}`,
      'Table Files',
      exts,
    );
    if (!outPath) return;
    const rowsToExport: string[][] = [];
    for (const row of res.rows) {
      if (!isMergeRowIncluded(row)) continue;
      rowsToExport.push(row.cells.map((_, ci) => effectiveMergeCellValue(row, ci)));
    }
    const sheetName = res.activeLeftSheet ?? res.activeBaseSheet ?? null;
    const written = await exportMergedTable(outPath, res.headers, rowsToExport, sheetName);
    emit(
      'notify',
      tr('已导出合并表格：', 'Exported merged table: ') + `${outPath} (${written})`,
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    mergeExporting.value = false;
  }
}

function setTableMode(nextMode: TableViewMode) {
  if (tableMode.value === nextMode) return;
  tableMode.value = nextMode;
  if (nextMode === 'merge3' && !basePathIn.value.trim() && leftPathIn.value.trim()) {
    // Keep base empty so user explicitly picks or enters Base table
  }
}

// ---------------------------------------------------------------------------
// Columns: key (composite) & ignored
// ---------------------------------------------------------------------------
const columns = computed<TableColumnInfo[]>(() => {
  const res = result.value;
  if (!res) return [];
  if (res.columns && res.columns.length === res.headers.length) return res.columns;
  // Older backend / web fallback: positional mapping
  return res.headers.map((name, i) => ({
    name,
    leftIndex: i,
    rightIndex: i,
    ignored: ignoredCols.value.includes(i),
    isKey: keyCols.value.includes(i),
  }));
});

function colLabel(i: number): string {
  return columns.value[i]?.name || `#${i + 1}`;
}

async function toggleKeyColumn(colIdx: number) {
  if (!(await confirmDiscardPendingEdits())) return;
  keyCols.value = keyCols.value.includes(colIdx) ? keyCols.value.filter((c) => c !== colIdx) : [...keyCols.value, colIdx];
  void runCompare(true);
}

async function addKeyColumn() {
  const v = Number(addKeySelect.value);
  addKeySelect.value = '';
  if (Number.isNaN(v) || keyCols.value.includes(v)) return;
  if (!(await confirmDiscardPendingEdits())) return;
  keyCols.value = [...keyCols.value, v];
  void runCompare(true);
}

async function moveKey(idx: number, dir: -1 | 1) {
  const next = [...keyCols.value];
  const j = idx + dir;
  if (j < 0 || j >= next.length) return;
  if (!(await confirmDiscardPendingEdits())) return;
  [next[idx], next[j]] = [next[j], next[idx]];
  keyCols.value = next;
  void runCompare(true);
}

async function clearKeys() {
  if (!(await confirmDiscardPendingEdits())) return;
  keyCols.value = [];
  void runCompare(true);
}

async function toggleIgnored(colIdx: number) {
  if (!(await confirmDiscardPendingEdits())) return;
  ignoredCols.value = ignoredCols.value.includes(colIdx)
    ? ignoredCols.value.filter((c) => c !== colIdx)
    : [...ignoredCols.value, colIdx];
  void runCompare(true);
}

async function onAlignToggle() {
  if (!(await confirmDiscardPendingEdits())) {
    alignByHeader.value = !alignByHeader.value;
    return;
  }
  // Indices of left columns are identical in both layouts; right-only columns are not, so reset them.
  const leftCount = columns.value.filter((c) => c.leftIndex != null).length;
  ignoredCols.value = ignoredCols.value.filter((c) => c < leftCount);
  keyCols.value = keyCols.value.filter((c) => c < leftCount);
  void runCompare(true);
}

// ---------------------------------------------------------------------------
// Multi-column priority sorting, expression filter & Group-By Pivot
// ---------------------------------------------------------------------------
function sortSpecIndexOf(colIdx: number): number {
  return sortSpecs.value.findIndex((s) => s.colIndex === colIdx);
}

function sortSpecFor(colIdx: number): TableSortSpec | undefined {
  return sortSpecs.value.find((s) => s.colIndex === colIdx);
}

function applySortSpecsUpdate(nextSpecs: TableSortSpec[]) {
  sortSpecs.value = nextSpecs;
  if (tableMode.value === 'compare' && pendingCount.value === 0 && result.value) {
    void runCompare(true);
  }
}

function toggleSort(colIdx: number, ev?: MouseEvent) {
  const cur = [...sortSpecs.value];
  const existingIdx = cur.findIndex((s) => s.colIndex === colIdx);
  if (ev?.shiftKey) {
    if (existingIdx < 0) {
      cur.push({ colIndex: colIdx, descending: false });
    } else if (!cur[existingIdx].descending) {
      cur[existingIdx] = { colIndex: colIdx, descending: true };
    } else {
      cur.splice(existingIdx, 1);
    }
    applySortSpecsUpdate(cur);
    return;
  }
  if (cur.length === 1 && existingIdx === 0) {
    if (!cur[0].descending) {
      applySortSpecsUpdate([{ colIndex: colIdx, descending: true }]);
    } else {
      applySortSpecsUpdate([]);
    }
  } else {
    applySortSpecsUpdate([{ colIndex: colIdx, descending: false }]);
  }
}

function addSortSpecFromSelect() {
  const v = Number(addSortSelect.value);
  addSortSelect.value = '';
  if (Number.isNaN(v) || sortSpecs.value.some((s) => s.colIndex === v)) return;
  applySortSpecsUpdate([...sortSpecs.value, { colIndex: v, descending: false }]);
}

function toggleSortSpecDir(idx: number) {
  const next = sortSpecs.value.map((s, i) =>
    i === idx ? { colIndex: s.colIndex, descending: !s.descending } : s,
  );
  applySortSpecsUpdate(next);
}

function moveSortSpec(idx: number, dir: -1 | 1) {
  const j = idx + dir;
  if (j < 0 || j >= sortSpecs.value.length) return;
  const next = [...sortSpecs.value];
  [next[idx], next[j]] = [next[j], next[idx]];
  applySortSpecsUpdate(next);
}

function removeSortSpec(colIdx: number) {
  applySortSpecsUpdate(sortSpecs.value.filter((s) => s.colIndex !== colIdx));
}

function clearSort() {
  if (sortSpecs.value.length === 0) return;
  applySortSpecsUpdate([]);
}

function formatIntDelta(delta: number): string {
  if (delta === 0) return '0';
  return delta > 0 ? `+${delta}` : String(delta);
}

async function runGroupByPivot() {
  const res = result.value;
  if (!res || res.headers.length === 0) {
    groupByResult.value = null;
    groupByError.value = null;
    return;
  }
  const gc = Math.max(0, Math.min(res.headers.length - 1, groupByCol.value));
  const rawVc = groupByValCol.value.trim();
  const parsedVc = rawVc === '' ? null : Number(rawVc);
  const vc =
    parsedVc !== null && Number.isInteger(parsedVc) && parsedVc >= 0 && parsedVc < res.headers.length
      ? parsedVc
      : null;
  const seq = ++groupBySeq;
  groupByLoading.value = true;
  groupByError.value = null;
  try {
    const pivot = await computeTableGroupBy(res, gc, vc);
    if (seq !== groupBySeq) return;
    groupByResult.value = pivot;
  } catch (err) {
    if (seq !== groupBySeq) return;
    groupByResult.value = null;
    groupByError.value = String(err);
  } finally {
    if (seq === groupBySeq) groupByLoading.value = false;
  }
}

function toggleGroupByPanel() {
  const nextOpen = !showGroupByPanel.value;
  showGroupByPanel.value = nextOpen;
  if (nextOpen && result.value) {
    if (groupByCol.value >= result.value.headers.length) groupByCol.value = 0;
    if (groupByValCol.value === '' && numericColumnSummaries.value.length > 0) {
      const firstNum = numericColumnSummaries.value.find((s) => s.colIndex !== groupByCol.value);
      if (firstNum) {
        groupByValCol.value = String(firstNum.colIndex);
      }
    }
    void runGroupByPivot();
  }
}

function onGroupByOptionChange() {
  if (showGroupByPanel.value && result.value) {
    void runGroupByPivot();
  }
}

const tableCellCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });

function compareTableCellValues(aRaw: string, bRaw: string, dir: 'asc' | 'desc'): number {
  const a = aRaw.trim();
  const b = bRaw.trim();
  if (!a && !b) return 0;
  if (!a) return 1; // keep blanks at bottom regardless of direction
  if (!b) return -1;
  const an = Number(a);
  const bn = Number(b);
  const cmp =
    Number.isFinite(an) && Number.isFinite(bn)
      ? an - bn
      : tableCellCollator.compare(a, b);
  return dir === 'asc' ? cmp : -cmp;
}

function getColRule(colIdx: number): TableColumnRule {
  return (
    columnRules.value[colIdx] ?? {
      colIndex: colIdx,
      colType: 'auto',
      numericTolerance: null,
      ignoreCase: null,
      hidden: false,
    }
  );
}

function updateColRule(colIdx: number, patch: Partial<TableColumnRule>, recompare = true) {
  const cur = getColRule(colIdx);
  columnRules.value = {
    ...columnRules.value,
    [colIdx]: { ...cur, ...patch, colIndex: colIdx },
  };
  if (recompare) void runCompare(true);
}

function moveColumnOrder(displayIdx: number, dir: -1 | 1) {
  const count = columns.value.length;
  if (count <= 1) return;
  const order = columnOrder.value.length === count ? [...columnOrder.value] : Array.from({ length: count }, (_, i) => i);
  const nextIdx = displayIdx + dir;
  if (nextIdx < 0 || nextIdx >= count) return;
  [order[displayIdx], order[nextIdx]] = [order[nextIdx], order[displayIdx]];
  columnOrder.value = order;
  void runCompare(true);
}

function resetColumnRules() {
  columnRules.value = {};
  columnOrder.value = [];
  void runCompare(true);
}

const exprFilterState = computed<{
  rows: TableAlignedRow[];
  error: string | null;
  active: boolean;
  matchedCount: number;
  totalCount: number;
}>(() => {
  if (!result.value) {
    return { rows: [], error: null, active: false, matchedCount: 0, totalCount: 0 };
  }
  let baseRows: TableAlignedRow[];
  if (filterMode.value === 'all') baseRows = result.value.rows;
  else if (filterMode.value === 'diffs') baseRows = result.value.rows.filter((r) => r.status !== 'same');
  else if (filterMode.value === 'leftOnly') baseRows = result.value.rows.filter((r) => r.status === 'leftOnly');
  else if (filterMode.value === 'rightOnly') baseRows = result.value.rows.filter((r) => r.status === 'rightOnly');
  else baseRows = result.value.rows.filter((r) => r.status === 'same');

  const rawExpr = filterExpr.value.trim();
  if (!rawExpr) {
    return {
      rows: baseRows,
      error: null,
      active: false,
      matchedCount: baseRows.length,
      totalCount: baseRows.length,
    };
  }

  const colNames = columns.value.map((c) => c.name);
  try {
    if (baseRows.length === 0) {
      evaluateTableFilterSync(rawExpr, colNames, colNames.map(() => ''));
      return { rows: [], error: null, active: true, matchedCount: 0, totalCount: 0 };
    }
    const matched: TableAlignedRow[] = [];
    for (let i = 0; i < baseRows.length; i++) {
      const row = baseRows[i];
      if (row.status === 'rightOnly') {
        const rightVals = colNames.map((_, ci) => cellView(row, ci).r);
        if (evaluateTableFilterSync(rawExpr, colNames, rightVals)) matched.push(row);
      } else if (row.status === 'leftOnly' || row.status === 'same') {
        const leftVals = colNames.map((_, ci) => cellView(row, ci).l);
        if (evaluateTableFilterSync(rawExpr, colNames, leftVals)) matched.push(row);
      } else {
        const leftVals = colNames.map((_, ci) => cellView(row, ci).l);
        if (evaluateTableFilterSync(rawExpr, colNames, leftVals)) {
          matched.push(row);
        } else {
          const rightVals = colNames.map((_, ci) => cellView(row, ci).r);
          if (evaluateTableFilterSync(rawExpr, colNames, rightVals)) matched.push(row);
        }
      }
    }
    return {
      rows: matched,
      error: null,
      active: true,
      matchedCount: matched.length,
      totalCount: baseRows.length,
    };
  } catch (err) {
    return {
      rows: baseRows,
      error: err instanceof Error ? err.message : String(err),
      active: true,
      matchedCount: 0,
      totalCount: baseRows.length,
    };
  }
});

const visibleRows = computed<TableAlignedRow[]>(() => {
  const rows = exprFilterState.value.rows;
  const specs = sortSpecs.value;
  if (specs.length === 0) return rows;
  return [...rows].sort((ra, rb) => {
    for (let i = 0; i < specs.length; i++) {
      const sp = specs[i];
      const ca = ra.cells[sp.colIndex];
      const cb = rb.cells[sp.colIndex];
      const va = ca?.left ?? ca?.right ?? '';
      const vb = cb?.left ?? cb?.right ?? '';
      const c = compareTableCellValues(va, vb, sp.descending ? 'desc' : 'asc');
      if (c !== 0) return c;
    }
    return ra.rowIndex - rb.rowIndex;
  });
});

const diffColumnSet = computed(() => {
  const set = new Set<number>();
  const res = result.value;
  if (!res) return set;
  for (const row of res.rows) {
    if (row.status === 'same') continue;
    row.cells.forEach((c, i) => {
      if (row.status !== 'diff' || !c.equal) set.add(i);
    });
    if (set.size === res.headers.length) break;
  }
  return set;
});

const shownCols = computed<number[]>(() => {
  const all = columns.value.map((_, i) => i).filter((i) => !columns.value[i]?.hidden && !columnRules.value[i]?.hidden);
  if (!onlyDiffCols.value) return all;
  return all.filter((i) => diffColumnSet.value.has(i) || keyCols.value.includes(i));
});

// ---------------------------------------------------------------------------
// Virtualized grid (rows + columns)
// ---------------------------------------------------------------------------
const HEAD_H = 32;
const ROW_H = 26;
const ROW_H_SPLIT = 44;
const FIXED_W = 44 + 56 + 56;
const OVERSCAN_ROWS = 10;
const OVERSCAN_COLS = 2;

const rootEl = ref<HTMLDivElement | null>(null);
const scrollEl = ref<HTMLDivElement | null>(null);
const scrollTop = ref(0);
const scrollLeft = ref(0);
const viewH = ref(600);
const viewW = ref(1000);
const colWidths = ref<number[]>([]);
let resizeObs: ResizeObserver | null = null;
let scrollRafId: number | null = null;

function onScroll() {
  if (scrollRafId !== null) return;
  scrollRafId = window.requestAnimationFrame(() => {
    scrollRafId = null;
    const el = scrollEl.value;
    if (!el) return;
    scrollTop.value = el.scrollTop;
    scrollLeft.value = el.scrollLeft;
  });
}

function measure() {
  const el = scrollEl.value;
  if (!el) return;
  viewH.value = el.clientHeight;
  viewW.value = el.clientWidth;
}

function textWidth(s: string): number {
  let w = 0;
  for (let i = 0; i < s.length && i < 80; i++) w += s.charCodeAt(i) > 0x2e80 ? 13 : 7.2;
  return w;
}

function autoSizeColumns() {
  const res = result.value;
  if (!res) return;
  const sample = res.rows.slice(0, 300);
  colWidths.value = res.headers.map((h, i) => {
    let w = textWidth(h) + 56;
    for (const row of sample) {
      const c = row.cells[i];
      if (!c) continue;
      w = Math.max(w, textWidth(c.left ?? '') + 22, textWidth(c.right ?? '') + 22);
    }
    return Math.round(Math.min(360, Math.max(72, w)));
  });
}

function rowHeight(row: TableAlignedRow): number {
  return row.status === 'diff' ? ROW_H_SPLIT : ROW_H;
}

const rowOffsets = computed(() => {
  const rows = visibleRows.value;
  const offs = new Float64Array(rows.length + 1);
  for (let i = 0; i < rows.length; i++) offs[i + 1] = offs[i] + rowHeight(rows[i]);
  return offs;
});

const totalHeight = computed(() => rowOffsets.value[visibleRows.value.length] ?? 0);

const colOffsets = computed(() => {
  const cols = shownCols.value;
  const offs = new Float64Array(cols.length + 1);
  for (let i = 0; i < cols.length; i++) offs[i + 1] = offs[i] + (colWidths.value[cols[i]] ?? 120);
  return offs;
});

const totalWidth = computed(() => FIXED_W + (colOffsets.value[shownCols.value.length] ?? 0));

function lowerBound(arr: Float64Array, n: number, value: number): number {
  let lo = 0;
  let hi = n;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (arr[mid + 1] <= value) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

const rowWindow = computed(() => {
  const n = visibleRows.value.length;
  const offs = rowOffsets.value;
  const top = Math.max(0, scrollTop.value - HEAD_H);
  const start = Math.max(0, lowerBound(offs, n, top) - OVERSCAN_ROWS);
  const end = Math.min(n, lowerBound(offs, n, top + viewH.value) + OVERSCAN_ROWS + 1);
  return { start, end };
});

const colWindow = computed(() => {
  const n = shownCols.value.length;
  const offs = colOffsets.value;
  const left = Math.max(0, scrollLeft.value);
  const start = Math.max(0, lowerBound(offs, n, left) - OVERSCAN_COLS);
  const end = Math.min(n, lowerBound(offs, n, left + viewW.value) + OVERSCAN_COLS + 1);
  return { start, end };
});

const renderCols = computed(() => {
  const { start, end } = colWindow.value;
  return shownCols.value.slice(start, end);
});
const leadSpacer = computed(() => colOffsets.value[colWindow.value.start] ?? 0);

const renderRows = computed(() => {
  const { start, end } = rowWindow.value;
  const rows = visibleRows.value;
  const out: Array<{ row: TableAlignedRow; idx: number; top: number; h: number }> = [];
  for (let i = start; i < end; i++) {
    out.push({ row: rows[i], idx: i, top: HEAD_H + rowOffsets.value[i], h: rowOffsets.value[i + 1] - rowOffsets.value[i] });
  }
  return out;
});

// Column resizing
let resizing: { col: number; startX: number; startW: number } | null = null;
let resizeRafId: number | null = null;
let resizePendingX = 0;

function startResize(e: MouseEvent, col: number) {
  e.preventDefault();
  e.stopPropagation();
  resizing = { col, startX: e.clientX, startW: colWidths.value[col] ?? 120 };
  window.addEventListener('mousemove', onResizeMove);
  window.addEventListener('mouseup', stopResize);
}
function onResizeMove(e: MouseEvent) {
  if (!resizing) return;
  resizePendingX = e.clientX;
  if (resizeRafId !== null) return;
  resizeRafId = window.requestAnimationFrame(() => {
    resizeRafId = null;
    if (!resizing) return;
    const next = [...colWidths.value];
    next[resizing.col] = Math.max(48, Math.min(900, resizing.startW + resizePendingX - resizing.startX));
    colWidths.value = next;
  });
}
function stopResize() {
  resizing = null;
  if (resizeRafId !== null) {
    window.cancelAnimationFrame(resizeRafId);
    resizeRafId = null;
  }
  window.removeEventListener('mousemove', onResizeMove);
  window.removeEventListener('mouseup', stopResize);
}

// ---------------------------------------------------------------------------
// Inline cell editing
// ---------------------------------------------------------------------------
const leftEdits = shallowRef<Map<string, string>>(new Map()); // key `${rowNo}:${srcCol}`
const rightEdits = shallowRef<Map<string, string>>(new Map());
const pendingCount = computed(() => leftEdits.value.size + rightEdits.value.size);
watch(pendingCount, (n) => emit('dirty-change', n > 0), { immediate: true });

// Unsaved cell-edit draft auto-recovery
const pendingTableDraft = ref<TableEditDraftSnapshot | null>(null);
let tableDraftTimer: number | null = null;
let lastSavedTableDraftKey: string | null = null;
const sessionCtxMenu = ref<SessionCtxMenuState | null>(null);

function currentTableDraftKey(): string | null {
  return makeDraftKey('tableCompare', loadedLeftPath.value || leftPathIn.value, loadedRightPath.value || rightPathIn.value);
}

function clearOwnTableDraft() {
  if (lastSavedTableDraftKey) clearDraftSnapshot(lastSavedTableDraftKey);
  lastSavedTableDraftKey = null;
}

function flushTableDraftNow() {
  if (tableDraftTimer !== null) {
    window.clearTimeout(tableDraftTimer);
    tableDraftTimer = null;
  }
  const key = currentTableDraftKey();
  if (lastSavedTableDraftKey && lastSavedTableDraftKey !== key) clearOwnTableDraft();
  if (!key) return;
  if (pendingCount.value === 0) {
    if (!pendingTableDraft.value) clearOwnTableDraft();
    return;
  }
  if (
    saveDraftSnapshot<TableEditDraftSnapshot>(key, {
      leftEdits: Array.from(leftEdits.value.entries()),
      rightEdits: Array.from(rightEdits.value.entries()),
      hasHeader: loadedHasHeader.value,
      delimiter: loadedDelimiter.value,
      savedAt: Date.now(),
    })
  ) {
    lastSavedTableDraftKey = key;
  }
}

function scheduleTableDraftSave() {
  if (tableDraftTimer !== null) {
    window.clearTimeout(tableDraftTimer);
    tableDraftTimer = null;
  }
  if (pendingCount.value === 0) {
    if (!pendingTableDraft.value) clearOwnTableDraft();
    return;
  }
  if (pendingTableDraft.value) pendingTableDraft.value = null;
  tableDraftTimer = window.setTimeout(() => {
    tableDraftTimer = null;
    flushTableDraftNow();
  }, 1200);
}

function checkRecoverableTableDraft() {
  if (pendingCount.value > 0) {
    pendingTableDraft.value = null;
    return;
  }
  const key = currentTableDraftKey();
  if (!key) {
    pendingTableDraft.value = null;
    return;
  }
  const draft = loadDraftSnapshot<TableEditDraftSnapshot>(key);
  if (!draft || (draft.leftEdits.length === 0 && draft.rightEdits.length === 0)) {
    if (draft) clearDraftSnapshot(key);
    pendingTableDraft.value = null;
    return;
  }
  pendingTableDraft.value = draft;
}

async function restorePendingTableDraft() {
  const key = currentTableDraftKey();
  const draft = (key ? loadDraftSnapshot<TableEditDraftSnapshot>(key) : null) ?? pendingTableDraft.value;
  pendingTableDraft.value = null;
  if (!draft) return;
  const needRecompare =
    (typeof draft.hasHeader === 'boolean' && draft.hasHeader !== loadedHasHeader.value) ||
    (typeof draft.delimiter === 'string' && draft.delimiter !== loadedDelimiter.value);
  if (needRecompare) {
    if (typeof draft.hasHeader === 'boolean') hasHeader.value = draft.hasHeader;
    if (typeof draft.delimiter === 'string') delimiter.value = draft.delimiter;
    await runCompare(true);
    pendingTableDraft.value = null;
  }
  leftEdits.value = new Map(draft.leftEdits);
  rightEdits.value = new Map(draft.rightEdits);
  if (key) lastSavedTableDraftKey = key;
  emit('notify', t('msg.table.restoredDraft', { count: pendingCount.value }), 'success');
}

function discardPendingTableDraft() {
  const key = currentTableDraftKey();
  pendingTableDraft.value = null;
  if (key) clearDraftSnapshot(key);
  emit('notify', tr('已丢弃未保存的表格草稿', 'Discarded unsaved table draft'), 'info');
}

watch([leftEdits, rightEdits], () => {
  scheduleTableDraftSave();
});

async function swapSides() {
  if (!(await confirmDiscardPendingEdits())) return;
  [leftPathIn.value, rightPathIn.value] = [rightPathIn.value, leftPathIn.value];
  [leftSheet.value, rightSheet.value] = [rightSheet.value, leftSheet.value];
  emit('update-paths', leftPathIn.value.trim(), rightPathIn.value.trim());
  if (leftPathIn.value.trim() && rightPathIn.value.trim()) void runCompare(true);
}

function onViewContextMenu(ev: MouseEvent) {
  const tag = (ev.target as HTMLElement | null)?.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;
  if (window.getSelection()?.toString().trim()) return;
  if (!leftPathIn.value.trim() && !rightPathIn.value.trim()) return;
  ev.preventDefault();
  sessionCtxMenu.value = { x: ev.clientX, y: ev.clientY };
}
const editor = ref<{
  rowIdx: number;
  col: number;
  left: string;
  right: string;
  hasLeft: boolean;
  hasRight: boolean;
} | null>(null);
const editorLeftEl = ref<HTMLInputElement | null>(null);

function extOf(p: string): string {
  return (p.split('.').pop() || '').toLowerCase();
}
function isXlsxPath(p: string): boolean {
  const ext = extOf(p.trim());
  return ext === 'xlsx' || ext === 'xlsm';
}
function isLegacyExcelPath(p: string): boolean {
  const ext = extOf(p.trim());
  return ext === 'xls' || ext === 'xlsb';
}
function isEditablePath(p: string): boolean {
  const trimmed = p.trim();
  if (!trimmed) return false;
  if (trimmed.includes('!/') || trimmed.startsWith('git::')) return false;
  return ['csv', 'tsv', 'txt', 'xlsx', 'xlsm', 'ods', 'json', 'jsonl', 'ndjson', 'md', 'markdown'].includes(
    extOf(trimmed),
  );
}
const leftEditable = computed(() => isEditablePath(loadedLeftPath.value));
const rightEditable = computed(() => isEditablePath(loadedRightPath.value));
const leftIsLegacyExcel = computed(() => isLegacyExcelPath(loadedLeftPath.value));
const rightIsLegacyExcel = computed(() => isLegacyExcelPath(loadedRightPath.value));

function buildPendingStructuralEdits(side: 'left' | 'right'): TableStructuralEdit[] {
  const map = side === 'left' ? leftEdits.value : rightEdits.value;
  const headerOffset = loadedHasHeader.value ? 1 : 0;
  const out: TableStructuralEdit[] = [];
  for (const [k, value] of map.entries()) {
    const [rowNo, col] = k.split(':').map(Number);
    if (!Number.isFinite(rowNo) || !Number.isFinite(col) || rowNo < 1 || col < 0) continue;
    out.push({
      kind: 'updateCell',
      row: rowNo - 1 + headerOffset,
      col,
      value,
    });
  }
  return out;
}

async function saveLegacySideAsXlsx(side: 'left' | 'right') {
  if (exportingXlsx.value) return;
  const path = side === 'left' ? loadedLeftPath.value : loadedRightPath.value;
  if (!path) return;
  const activeSheet =
    side === 'left'
      ? (leftSheet.value || result.value?.activeLeftSheet || null)
      : (rightSheet.value || result.value?.activeRightSheet || null);
  const pendingStructuralEdits = buildPendingStructuralEdits(side);
  exportingXlsx.value = true;
  try {
    const saved = await exportTableAsXlsx(path, activeSheet, pendingStructuralEdits);
    if (saved) {
      if (side === 'left') leftEdits.value = new Map();
      else rightEdits.value = new Map();
      emit('notify', tr('已另存为 .xlsx：', 'Saved as .xlsx: ') + saved, 'success');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    exportingXlsx.value = false;
  }
}

watch([leftEditable, rightEditable], ([le, re]) => {
  if (structSide.value === 'left' && !le && re) structSide.value = 'right';
  else if (structSide.value === 'right' && !re && le) structSide.value = 'left';
});

function resolveStructTarget(): { side: 'left' | 'right'; path: string; sheetName: string | null } | null {
  const side: 'left' | 'right' =
    structSide.value === 'left'
      ? (leftEditable.value ? 'left' : 'right')
      : (rightEditable.value ? 'right' : 'left');
  if (side === 'left' && leftEditable.value && loadedLeftPath.value) {
    return { side: 'left', path: loadedLeftPath.value, sheetName: leftSheet.value || result.value?.activeLeftSheet || null };
  }
  if (side === 'right' && rightEditable.value && loadedRightPath.value) {
    return { side: 'right', path: loadedRightPath.value, sheetName: rightSheet.value || result.value?.activeRightSheet || null };
  }
  return null;
}

function maxDataRowNoForSide(side: 'left' | 'right'): number {
  let max = 0;
  for (const r of result.value?.rows ?? []) {
    const n = side === 'left' ? r.leftRowNo : r.rightRowNo;
    if (n != null && n > max) max = n;
  }
  return max;
}

function sourceColCountForSide(side: 'left' | 'right'): number {
  let maxIdx = -1;
  for (const col of columns.value) {
    const idx = side === 'left' ? col.leftIndex : col.rightIndex;
    if (idx != null && idx > maxIdx) maxIdx = idx;
  }
  return maxIdx + 1;
}

async function runTableStructuralEdit(edit: TableStructuralEdit) {
  if (!result.value || structBusy.value) return;
  const target = resolveStructTarget();
  if (!target) return;
  if (!(await confirmDiscardPendingEdits())) return;
  structBusy.value = true;
  try {
    const res = await applyTableStructuralEdits(target.path, target.sheetName, [edit]);
    emit(
      'notify',
      isXlsxPath(target.path)
        ? t('table.adv.saveXlsxDone')
        : t('msg.table.savedCellEdits', { count: res.appliedEdits }),
      'success',
    );
    await runCompare(true);
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    structBusy.value = false;
  }
}

async function insertTableRow() {
  const target = resolveStructTarget();
  if (!target || !result.value) return;
  const headerOffset = loadedHasHeader.value ? 1 : 0;
  const rowIdx = selectedRowIdx.value >= 0 ? selectedRowIdx.value : activeDiffRowIdx.value;
  const selRow = rowIdx >= 0 ? visibleRows.value[rowIdx] : null;
  const rowNo = selRow ? (target.side === 'left' ? selRow.leftRowNo : selRow.rightRowNo) : null;
  const atRow = rowNo != null ? rowNo + headerOffset : maxDataRowNoForSide(target.side) + headerOffset;
  await runTableStructuralEdit({ kind: 'insertRow', atRow });
}

async function deleteTableRow() {
  const target = resolveStructTarget();
  if (!target || !result.value) return;
  const headerOffset = loadedHasHeader.value ? 1 : 0;
  const rowIdx = selectedRowIdx.value >= 0 ? selectedRowIdx.value : activeDiffRowIdx.value;
  const selRow = rowIdx >= 0 ? visibleRows.value[rowIdx] : null;
  const rowNo = selRow
    ? (target.side === 'left' ? selRow.leftRowNo : selRow.rightRowNo)
    : maxDataRowNoForSide(target.side);
  if (!rowNo || rowNo < 1) return;
  await runTableStructuralEdit({ kind: 'deleteRow', row: rowNo - 1 + headerOffset });
}

async function insertTableCol() {
  const target = resolveStructTarget();
  if (!target || !result.value) return;
  const entered = await appPrompt(t('table.adv.insertCol'), {
    title: t('table.adv.insertCol'),
    defaultValue: '',
  });
  if (entered == null) return;
  const selCol = selectedColIdx.value >= 0 ? columns.value[selectedColIdx.value] : null;
  const srcIdx = selCol ? (target.side === 'left' ? selCol.leftIndex : selCol.rightIndex) : null;
  const atCol = srcIdx != null ? srcIdx + 1 : sourceColCountForSide(target.side);
  await runTableStructuralEdit({
    kind: 'insertCol',
    atCol,
    header: entered.trim() || undefined,
  });
}

async function deleteTableCol() {
  const target = resolveStructTarget();
  if (!target || !result.value) return;
  const colCount = sourceColCountForSide(target.side);
  if (colCount <= 0) return;
  const selCol = selectedColIdx.value >= 0 ? columns.value[selectedColIdx.value] : null;
  const srcIdx = selCol ? (target.side === 'left' ? selCol.leftIndex : selCol.rightIndex) : null;
  const col = srcIdx != null ? srcIdx : colCount - 1;
  await runTableStructuralEdit({ kind: 'deleteCol', col });
}

function clearEdits() {
  leftEdits.value = new Map();
  rightEdits.value = new Map();
  editor.value = null;
}

function editKey(rowNo: number | null | undefined, srcCol: number | null | undefined): string | null {
  if (rowNo == null || srcCol == null) return null;
  return `${rowNo}:${srcCol}`;
}

function cellView(row: TableAlignedRow, ci: number) {
  const c = row.cells[ci];
  const col = columns.value[ci];
  const lk = editKey(row.leftRowNo, col?.leftIndex);
  const rk = editKey(row.rightRowNo, col?.rightIndex);
  const lEdited = lk != null && leftEdits.value.has(lk);
  const rEdited = rk != null && rightEdits.value.has(rk);
  const l = lEdited ? leftEdits.value.get(lk!)! : (c?.left ?? '');
  const r = rEdited ? rightEdits.value.get(rk!)! : (c?.right ?? '');
  let equal = c?.equal ?? true;
  if ((lEdited || rEdited) && row.status !== 'leftOnly' && row.status !== 'rightOnly') {
    if (col?.ignored) {
      equal = true;
    } else {
      const norm = (s: string) => {
        let v = ignoreWhitespace.value ? s.trim() : s;
        if (ignoreCase.value) v = v.toLowerCase();
        return v;
      };
      equal = norm(l) === norm(r);
      if (!equal) {
        const tolRaw = String(numericTol.value ?? '').trim();
        if (tolRaw !== '') {
          const tol = Number(tolRaw);
          const lTrim = l.trim();
          const rTrim = r.trim();
          if (Number.isFinite(tol) && tol >= 0 && lTrim !== '' && rTrim !== '') {
            const ln = Number(lTrim);
            const rn = Number(rTrim);
            if (Number.isFinite(ln) && Number.isFinite(rn) && Math.abs(ln - rn) <= tol) {
              equal = true;
            }
          }
        }
      }
    }
  }
  return { l, r, equal, edited: lEdited || rEdited, ignored: !!col?.ignored };
}

function openEditor(rowIdx: number, ci: number) {
  const row = visibleRows.value[rowIdx];
  const col = columns.value[ci];
  if (!row || !col) return;
  const hasLeft = row.leftRowNo != null && col.leftIndex != null && (leftEditable.value || leftIsLegacyExcel.value);
  const hasRight = row.rightRowNo != null && col.rightIndex != null && (rightEditable.value || rightIsLegacyExcel.value);
  if (!hasLeft && !hasRight) {
    emit(
      'notify',
      tr('当前格式为只读，支持 CSV / TSV / XLSX / ODS / JSON / JSONL / Markdown 原地编辑保存', 'Current format is read-only; CSV / TSV / XLSX / ODS / JSON / JSONL / Markdown support in-place editing'),
      'info',
    );
    return;
  }
  const v = cellView(row, ci);
  editor.value = { rowIdx, col: ci, left: v.l, right: v.r, hasLeft, hasRight };
  void nextTick(() => editorLeftEl.value?.focus());
}

function applyEditor() {
  const ed = editor.value;
  if (!ed) return;
  const row = visibleRows.value[ed.rowIdx];
  const col = columns.value[ed.col];
  if (!row || !col) return;
  const setEdit = (side: 'left' | 'right', value: string) => {
    const rowNo = side === 'left' ? row.leftRowNo : row.rightRowNo;
    const src = side === 'left' ? col.leftIndex : col.rightIndex;
    const key = editKey(rowNo, src);
    if (key == null) return;
    const original = (side === 'left' ? row.cells[ed.col]?.left : row.cells[ed.col]?.right) ?? '';
    const map = new Map(side === 'left' ? leftEdits.value : rightEdits.value);
    if (value === original) map.delete(key);
    else map.set(key, value);
    if (side === 'left') leftEdits.value = map;
    else rightEdits.value = map;
  };
  if (ed.hasLeft) setEdit('left', ed.left);
  if (ed.hasRight) setEdit('right', ed.right);
  editor.value = null;
}

function copyCellAcross(row: TableAlignedRow, ci: number, direction: 'lr' | 'rl') {
  const col = columns.value[ci];
  if (!col || row.status !== 'diff') return;
  const v = cellView(row, ci);
  if (v.equal) return;
  if (direction === 'lr') {
    if (!rightEditable.value || row.rightRowNo == null || col.rightIndex == null) return;
    const key = editKey(row.rightRowNo, col.rightIndex);
    if (!key) return;
    const orig = row.cells[ci]?.right ?? '';
    const map = new Map(rightEdits.value);
    if (v.l === orig) map.delete(key);
    else map.set(key, v.l);
    rightEdits.value = map;
  } else {
    if (!leftEditable.value || row.leftRowNo == null || col.leftIndex == null) return;
    const key = editKey(row.leftRowNo, col.leftIndex);
    if (!key) return;
    const orig = row.cells[ci]?.left ?? '';
    const map = new Map(leftEdits.value);
    if (v.r === orig) map.delete(key);
    else map.set(key, v.r);
    leftEdits.value = map;
  }
}

function copyRowAcross(row: TableAlignedRow, direction: 'lr' | 'rl') {
  if (row.status !== 'diff') return;
  if (direction === 'lr' && (!rightEditable.value || row.rightRowNo == null)) {
    emit(
      'notify',
      tr('右侧格式为只读，支持 CSV / TSV / XLSX / ODS / JSON / JSONL / Markdown 原地编辑保存', 'Right side is read-only; CSV / TSV / XLSX / ODS / JSON / JSONL / Markdown support in-place editing'),
      'info',
    );
    return;
  }
  if (direction === 'rl' && (!leftEditable.value || row.leftRowNo == null)) {
    emit(
      'notify',
      tr('左侧格式为只读，支持 CSV / TSV / XLSX / ODS / JSON / JSONL / Markdown 原地编辑保存', 'Left side is read-only; CSV / TSV / XLSX / ODS / JSON / JSONL / Markdown support in-place editing'),
      'info',
    );
    return;
  }
  const map = new Map(direction === 'lr' ? rightEdits.value : leftEdits.value);
  let changed = 0;
  for (let ci = 0; ci < columns.value.length; ci++) {
    const col = columns.value[ci];
    if (!col || col.ignored) continue;
    const v = cellView(row, ci);
    if (v.equal) continue;
    const rowNo = direction === 'lr' ? row.rightRowNo : row.leftRowNo;
    const srcCol = direction === 'lr' ? col.rightIndex : col.leftIndex;
    const key = editKey(rowNo, srcCol);
    if (!key) continue;
    const val = direction === 'lr' ? v.l : v.r;
    const orig = (direction === 'lr' ? row.cells[ci]?.right : row.cells[ci]?.left) ?? '';
    if (val === orig) map.delete(key);
    else map.set(key, val);
    changed++;
  }
  if (changed > 0) {
    if (direction === 'lr') rightEdits.value = map;
    else leftEdits.value = map;
    emit(
      'notify',
      t('msg.table.stagedRowCopy', { count: changed }),
      'info',
    );
  }
}

function onRowClick(idx: number, row: TableAlignedRow, ev: MouseEvent) {
  const next = new Set(selectedRowIndices.value);
  if (ev.ctrlKey || ev.metaKey) {
    if (next.has(idx)) next.delete(idx);
    else next.add(idx);
    selectedRowIndices.value = next;
    selectedRowIdx.value = idx;
    if (row.status !== 'same') activeDiffRowIdx.value = idx;
    return;
  }
  if (ev.shiftKey && selectedRowIdx.value >= 0) {
    const start = Math.min(selectedRowIdx.value, idx);
    const end = Math.max(selectedRowIdx.value, idx);
    next.clear();
    for (let i = start; i <= end; i++) next.add(i);
    selectedRowIndices.value = next;
    selectedRowIdx.value = idx;
    if (row.status !== 'same') activeDiffRowIdx.value = idx;
    return;
  }
  selectedRowIndices.value = new Set([idx]);
  selectedRowIdx.value = idx;
  if (row.status !== 'same') activeDiffRowIdx.value = idx;
}

const selectedDiffRows = computed<TableAlignedRow[]>(() => {
  const out: TableAlignedRow[] = [];
  for (const idx of selectedRowIndices.value) {
    const row = visibleRows.value[idx];
    if (row && row.status === 'diff') out.push(row);
  }
  return out;
});

function copySelectedRowsAcross(direction: 'lr' | 'rl') {
  const targets =
    selectedDiffRows.value.length > 0
      ? selectedDiffRows.value
      : activeDiffRowIdx.value >= 0 && visibleRows.value[activeDiffRowIdx.value]?.status === 'diff'
        ? [visibleRows.value[activeDiffRowIdx.value]]
        : [];
  if (targets.length === 0) return;
  if (direction === 'lr' && !rightEditable.value) {
    emit(
      'notify',
      tr('右侧格式为只读，支持 CSV / TSV / XLSX / ODS / JSON / JSONL / Markdown 原地编辑保存', 'Right side is read-only; CSV / TSV / XLSX / ODS / JSON / JSONL / Markdown support in-place editing'),
      'info',
    );
    return;
  }
  if (direction === 'rl' && !leftEditable.value) {
    emit(
      'notify',
      tr('左侧格式为只读，支持 CSV / TSV / XLSX / ODS / JSON / JSONL / Markdown 原地编辑保存', 'Left side is read-only; CSV / TSV / XLSX / ODS / JSON / JSONL / Markdown support in-place editing'),
      'info',
    );
    return;
  }
  const map = new Map(direction === 'lr' ? rightEdits.value : leftEdits.value);
  let totalCells = 0;
  let touchedRows = 0;
  for (const row of targets) {
    let rowChanged = 0;
    const rowNo = direction === 'lr' ? row.rightRowNo : row.leftRowNo;
    if (rowNo == null) continue;
    for (let ci = 0; ci < columns.value.length; ci++) {
      const col = columns.value[ci];
      if (!col || col.ignored) continue;
      const v = cellView(row, ci);
      if (v.equal) continue;
      const srcCol = direction === 'lr' ? col.rightIndex : col.leftIndex;
      const key = editKey(rowNo, srcCol);
      if (!key) continue;
      const val = direction === 'lr' ? v.l : v.r;
      const orig = (direction === 'lr' ? row.cells[ci]?.right : row.cells[ci]?.left) ?? '';
      if (val === orig) map.delete(key);
      else map.set(key, val);
      rowChanged++;
      totalCells++;
    }
    if (rowChanged > 0) touchedRows++;
  }
  if (totalCells > 0) {
    if (direction === 'lr') rightEdits.value = map;
    else leftEdits.value = map;
    emit(
      'notify',
      touchedRows > 1
        ? tr('已暂存多行复制：', 'Staged multi-row copy: ') + `${touchedRows} / ${totalCells}`
        : t('msg.table.stagedRowCopy', { count: totalCells }),
      'info',
    );
  }
}

function copyActiveDiffRow(direction: 'lr' | 'rl') {
  copySelectedRowsAcross(direction);
}

const editorBox = computed(() => {
  const ed = editor.value;
  if (!ed) return null;
  const pos = shownCols.value.indexOf(ed.col);
  if (pos < 0) return null;
  const x = FIXED_W + colOffsets.value[pos];
  const y = HEAD_H + rowOffsets.value[ed.rowIdx];
  return { left: `${x}px`, top: `${y}px`, width: `${Math.max(280, colWidths.value[ed.col] ?? 120)}px` };
});

function buildEdits(map: Map<string, string>): TableCellEdit[] {
  return Array.from(map.entries()).map(([k, value]) => {
    const [rowNo, column] = k.split(':').map(Number);
    return { rowNo, column, value };
  });
}

async function saveEdits() {
  if (pendingCount.value === 0) return;
  const legacySides: Array<'left' | 'right'> = [];
  const jobs: Array<{ side: 'left' | 'right'; path: string; edits: TableCellEdit[] }> = [];
  if (leftEdits.value.size && loadedLeftPath.value) {
    if (leftIsLegacyExcel.value) legacySides.push('left');
    else jobs.push({ side: 'left', path: loadedLeftPath.value, edits: buildEdits(leftEdits.value) });
  }
  if (rightEdits.value.size && loadedRightPath.value) {
    if (rightIsLegacyExcel.value) legacySides.push('right');
    else jobs.push({ side: 'right', path: loadedRightPath.value, edits: buildEdits(rightEdits.value) });
  }
  for (const ls of legacySides) {
    await saveLegacySideAsXlsx(ls);
  }
  if (jobs.length === 0) return;
  const summary = jobs.map((j) => `• ${j.path} (${j.edits.length})`).join('\n');
  if (!(await appConfirm(t('msg.table.writeEditsConfirm', { summary }), { title: tr('保存表格修改', 'Save Table Edits') }))) return;
  let total = 0;
  let savedXlsx = false;
  try {
    for (const j of jobs) {
      const sheetName =
        j.side === 'left'
          ? (leftSheet.value || result.value?.activeLeftSheet || null)
          : (rightSheet.value || result.value?.activeRightSheet || null);
      total += await saveTableCellEdits(j.path, loadedDelimiter.value || null, loadedHasHeader.value, j.edits, sheetName);
      if (isXlsxPath(j.path)) savedXlsx = true;
      if (j.side === 'left') leftEdits.value = new Map();
      else rightEdits.value = new Map();
    }
    editor.value = null;
    const key = currentTableDraftKey();
    if (key) clearDraftSnapshot(key);
    lastSavedTableDraftKey = null;
    pendingTableDraft.value = null;
    emit('notify', savedXlsx ? t('table.adv.saveXlsxDone') : t('msg.table.savedCellEdits', { count: total }), 'success');
    await runCompare(true);
  } catch (err) {
    flushTableDraftNow();
    emit('notify', String(err), 'error');
  }
}

async function discardEdits() {
  if (pendingCount.value === 0) return;
  if (!(await appConfirm(tr('放弃所有未保存的单元格编辑？', 'Discard all unsaved cell edits?'), { title: tr('放弃修改', 'Discard Edits'), danger: true }))) return;
  clearEdits();
  const key = currentTableDraftKey();
  if (key) clearDraftSnapshot(key);
  lastSavedTableDraftKey = null;
  pendingTableDraft.value = null;
}

// ---------------------------------------------------------------------------
// Cell search (Ctrl+F)
// ---------------------------------------------------------------------------
const searchOpen = ref(false);
const searchQuery = ref('');
/** Debounced, normalized query actually used for matching (avoids full-grid scans on every keystroke). */
const effectiveQuery = ref('');
const searchInputEl = ref<HTMLInputElement | null>(null);
const activeMatchIdx = ref(0);
const MAX_SEARCH_MATCHES = 10000;
let searchDebounceTimer: number | null = null;

watch(searchQuery, (q) => {
  if (searchDebounceTimer !== null) window.clearTimeout(searchDebounceTimer);
  const norm = q.trim().toLowerCase();
  if (!norm) {
    searchDebounceTimer = null;
    effectiveQuery.value = '';
    return;
  }
  searchDebounceTimer = window.setTimeout(() => {
    searchDebounceTimer = null;
    effectiveQuery.value = norm;
  }, 180);
});

function cellHaystack(row: TableAlignedRow, ci: number, side: 'l' | 'r'): string {
  const c = row.cells[ci];
  const col = columns.value[ci];
  if (side === 'l') {
    const k = editKey(row.leftRowNo, col?.leftIndex);
    return k != null && leftEdits.value.has(k) ? leftEdits.value.get(k)! : (c?.left ?? '');
  }
  const k = editKey(row.rightRowNo, col?.rightIndex);
  return k != null && rightEdits.value.has(k) ? rightEdits.value.get(k)! : (c?.right ?? '');
}

const searchMatches = computed<Array<{ rowIdx: number; colIdx: number }>>(() => {
  const q = effectiveQuery.value;
  if (!q || !result.value) return [];
  const rows = visibleRows.value;
  const cols = shownCols.value;
  const out: Array<{ rowIdx: number; colIdx: number }> = [];
  for (let rIdx = 0; rIdx < rows.length; rIdx++) {
    const row = rows[rIdx];
    const checkL = row.status !== 'rightOnly';
    const checkR = row.status !== 'leftOnly';
    for (let k = 0; k < cols.length; k++) {
      const ci = cols[k];
      const hit =
        (checkL && cellHaystack(row, ci, 'l').toLowerCase().includes(q)) ||
        (checkR && cellHaystack(row, ci, 'r').toLowerCase().includes(q));
      if (hit) {
        out.push({ rowIdx: rIdx, colIdx: ci });
        if (out.length >= MAX_SEARCH_MATCHES) return out;
      }
    }
  }
  return out;
});

const searchCountLabel = computed(() => {
  if (!searchQuery.value.trim()) return '';
  if (effectiveQuery.value !== searchQuery.value.trim().toLowerCase()) return '…';
  const n = searchMatches.value.length;
  if (n === 0) return '0/0';
  const total = n >= MAX_SEARCH_MATCHES ? `${MAX_SEARCH_MATCHES}+` : String(n);
  return `${activeMatchIdx.value + 1}/${total}`;
});

const searchMatchKeySet = computed(() => {
  const s = new Set<string>();
  for (const m of searchMatches.value) s.add(`${m.rowIdx}:${m.colIdx}`);
  return s;
});

const activeMatchKey = computed(() => {
  const m = searchMatches.value[activeMatchIdx.value];
  return m ? `${m.rowIdx}:${m.colIdx}` : '';
});

function scrollToSearchMatch(idx: number) {
  const list = searchMatches.value;
  if (list.length === 0) return;
  const wrapped = ((idx % list.length) + list.length) % list.length;
  activeMatchIdx.value = wrapped;
  const target = list[wrapped];
  const el = scrollEl.value;
  if (!el || !target) return;

  const rowTop = rowOffsets.value[target.rowIdx] ?? 0;
  const rowBot = rowOffsets.value[target.rowIdx + 1] ?? rowTop + ROW_H;
  const visTop = el.scrollTop;
  const visH = Math.max(100, el.clientHeight - HEAD_H);
  if (rowTop < visTop || rowBot > visTop + visH) {
    el.scrollTop = Math.max(0, rowTop - Math.floor(visH / 3));
  }

  const colPos = shownCols.value.indexOf(target.colIdx);
  if (colPos >= 0) {
    const colLeft = colOffsets.value[colPos] ?? 0;
    const colRight = colOffsets.value[colPos + 1] ?? colLeft + 120;
    const visLeft = el.scrollLeft;
    const visW = Math.max(160, el.clientWidth - FIXED_W);
    if (colLeft < visLeft || colRight > visLeft + visW) {
      el.scrollLeft = Math.max(0, colLeft - Math.floor(visW / 4));
    }
  }
}

function jumpSearchMatch(step: 1 | -1) {
  if (searchMatches.value.length === 0) return;
  scrollToSearchMatch(activeMatchIdx.value + step);
}

function openSearch() {
  if (!result.value) return;
  searchOpen.value = true;
  void nextTick(() => {
    searchInputEl.value?.focus();
    searchInputEl.value?.select();
  });
}

function closeSearch() {
  if (searchDebounceTimer !== null) {
    window.clearTimeout(searchDebounceTimer);
    searchDebounceTimer = null;
  }
  searchQuery.value = '';
  effectiveQuery.value = '';
  activeMatchIdx.value = 0;
  searchOpen.value = false;
}

// Jump to the first match only when the query itself changes; edits / filter changes merely clamp the index.
watch(effectiveQuery, () => {
  activeMatchIdx.value = 0;
  void nextTick(() => {
    if (searchMatches.value.length > 0) scrollToSearchMatch(0);
  });
});
watch(searchMatches, (list) => {
  if (list.length === 0) activeMatchIdx.value = 0;
  else if (activeMatchIdx.value >= list.length) activeMatchIdx.value = list.length - 1;
});

// Diff-row navigation (F7 / Shift+F7)
const activeDiffRowIdx = ref<number>(-1);
const diffRowIndices = computed<number[]>(() => {
  const rows = visibleRows.value;
  const out: number[] = [];
  for (let i = 0; i < rows.length; i++) {
    if (rows[i].status !== 'same') out.push(i);
  }
  return out;
});

watch([result, filterMode, filterExpr], () => {
  activeDiffRowIdx.value = -1;
  selectedRowIndices.value = new Set();
});

function jumpDiffRow(step: 1 | -1) {
  const list = diffRowIndices.value;
  if (list.length === 0) {
    emit('notify', t('tblNoDiffRows'), 'info');
    return;
  }
  let nextRowIdx: number;
  const cur = activeDiffRowIdx.value;
  if (step === 1) {
    const found = list.find((idx) => idx > cur);
    if (found !== undefined) {
      nextRowIdx = found;
    } else {
      nextRowIdx = list[0];
      if (cur >= 0 && list.length > 1) {
        emit('notify', tr('已回到首个差异行', 'Wrapped to first diff row'), 'info');
      }
    }
  } else {
    let found = -1;
    for (let i = list.length - 1; i >= 0; i--) {
      if (list[i] < cur) {
        found = list[i];
        break;
      }
    }
    if (found >= 0) {
      nextRowIdx = found;
    } else {
      nextRowIdx = list[list.length - 1];
      if (cur >= 0 && list.length > 1) {
        emit('notify', tr('已回到末尾差异行', 'Wrapped to last diff row'), 'info');
      }
    }
  }
  activeDiffRowIdx.value = nextRowIdx;
  const el = scrollEl.value;
  if (!el) return;
  const rowTop = rowOffsets.value[nextRowIdx] ?? 0;
  const rowBot = rowOffsets.value[nextRowIdx + 1] ?? rowTop + ROW_H;
  const visTop = el.scrollTop;
  const visH = Math.max(100, el.clientHeight - HEAD_H);
  if (rowTop < visTop || rowBot > visTop + visH) {
    el.scrollTop = Math.max(0, rowTop - Math.floor(visH / 3));
  }
}

const OPEN_MODAL_SELECTOR =
  '[role="dialog"], .modal-card, .app-dialog-card, .cmd-palette, .cd-buy-card, .cd-fb-card, .cd-rem-card';

function isBlockedByOverlay(): boolean {
  if (document.querySelector(OPEN_MODAL_SELECTOR)) return true;
  const ae = document.activeElement as HTMLElement | null;
  if (!ae || !rootEl.value) return false;
  const tag = ae.tagName;
  return (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') && !rootEl.value.contains(ae);
}

function onWindowKeydown(e: KeyboardEvent) {
  if (!rootEl.value || rootEl.value.offsetParent === null) return;
  if (isBlockedByOverlay()) return;
  if (tableMode.value === 'merge3') {
    if (!mergeResult.value) return;
    if (e.key === 'F7') {
      e.preventDefault();
      jumpMergeConflict(e.shiftKey ? -1 : 1);
    }
    return;
  }
  if (!result.value) return;
  const key = e.key.toLowerCase();
  if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && key === 's') {
    if (editor.value) applyEditor();
    if (pendingCount.value > 0) {
      e.preventDefault();
      void saveEdits();
    }
    return;
  }
  if (e.altKey && e.shiftKey && !e.ctrlKey && !e.metaKey && e.key === 'ArrowDown') {
    if (sheetSummaries.value.length > 0) {
      e.preventDefault();
      void jumpToNextDiffSheet();
    }
    return;
  }
  if (e.key === 'F7') {
    e.preventDefault();
    jumpDiffRow(e.shiftKey ? -1 : 1);
    return;
  }
  if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && key === 'f') {
    e.preventDefault();
    openSearch();
  } else if (e.key === 'F3' && searchOpen.value) {
    e.preventDefault();
    jumpSearchMatch(e.shiftKey ? -1 : 1);
  } else if (e.key === 'Escape' && searchOpen.value) {
    e.preventDefault();
    closeSearch();
  }
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------
function csvField(v: string): string {
  const trimmed = v.trim();
  const lead = v.trimStart();
  const isPlainNumeric = /^-?\d+(?:\.\d+)?$/.test(trimmed);
  const risky = !isPlainNumeric && (/^[=+\-@\t\r\n]/.test(v) || /^[=+\-@]/.test(lead));
  const s = risky ? `'${v}` : v;
  return /[",\n\r;\t]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
}

async function exportDiffCsv() {
  if (!result.value) return;
  try {
    const cols = shownCols.value;
    const headerLine = [
      'Status',
      'LeftRow',
      'RightRow',
      'Key',
      ...cols.flatMap((ci) => {
        const h = columns.value[ci]?.name ?? result.value!.headers[ci] ?? `#${ci + 1}`;
        return [`${h} (L)`, `${h} (R)`];
      }),
    ]
      .map(csvField)
      .join(',');
    const lines = [headerLine];
    for (const r of visibleRows.value) {
      const vals = [
        r.status,
        String(r.leftRowNo ?? ''),
        String(r.rightRowNo ?? ''),
        r.keyLabel ?? '',
        ...cols.flatMap((ci) => {
          const v = cellView(r, ci);
          return [r.status === 'rightOnly' ? '' : v.l, r.status === 'leftOnly' ? '' : v.r];
        }),
      ];
      lines.push(vals.map(csvField).join(','));
    }
    const saved = await saveExportReport(`table-diff-${Date.now()}.csv`, '\uFEFF' + lines.join('\n'), 'CSV File', ['csv']);
    if (saved) emit('notify', t('msg.table.exportedCsv', { path: saved }), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function esc(s: string): string {
  return s.replace(/[&<>"']/g, (ch) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[ch]!);
}

function buildHtmlReport(res: TableCompareResultV3, leftLabel: string, rightLabel: string, onlyDiffs: boolean): string {
  const s = res.stats;
  const cols = res.columns ?? [];
  const lang = htmlLangTag();
  const title = tr('明镜比对 · 表格对比报告', 'ClearDiff · Table Compare Report');
  const parts: string[] = [];
  parts.push(
    `<!DOCTYPE html><html lang="${lang}"><head><meta charset="utf-8"><title>${esc(title)}</title><style>` +
      `body{font-family:-apple-system,'Segoe UI','Microsoft YaHei',sans-serif;margin:24px;color:#1f2328;background:#fff}h1{font-size:18px;margin:0 0 6px}` +
      `.paths{font-family:Consolas,monospace;font-size:12px;color:#57606a;margin-bottom:12px}.stats span{display:inline-block;margin:0 8px 8px 0;padding:3px 10px;border-radius:12px;background:#f6f8fa;font-size:12px}` +
      `table{border-collapse:collapse;font-size:12px;width:100%}th,td{border:1px solid #d0d7de;padding:4px 8px;text-align:left;vertical-align:top}th{background:#f6f8fa;position:sticky;top:0}` +
      `th.ign{color:#8c959f;text-decoration:line-through}th.key{color:#0969da}tr.leftOnly{background:#fbefff}tr.rightOnly{background:#ddf4ff}td.c{background:#ffebe9}td.n{font-family:Consolas,monospace;color:#57606a;text-align:right}` +
      `del{color:#cf222e;display:block}ins{color:#1a7f37;text-decoration:none;font-weight:600;display:block}` +
      `@media (prefers-color-scheme:dark){body{color:#dfe1e5;background:#1e1f22}.paths,td.n{color:#9da3ae}.stats span,th{background:#2b2d30}th,td{border-color:#393c43}th.key{color:#6aa6ff}tr.leftOnly{background:rgba(168,85,247,.14)}tr.rightOnly{background:rgba(76,141,255,.14)}td.c{background:rgba(235,87,87,.16)}del{color:#f28b82}ins{color:#57c997}}</style></head><body>`,
  );
  parts.push(`<h1>${esc(title)}</h1><div class="paths">L: ${esc(leftLabel)}<br>R: ${esc(rightLabel)}</div>`);
  parts.push(
    `<div class="stats"><span>${tr('总行', 'Total')}: ${s.totalRows}</span><span>${tr('相同', 'Same')}: ${s.sameRows}</span><span>${tr('差异', 'Diff')}: ${s.diffRows} (${s.diffCells} ${tr('格', 'cells')})</span><span>${tr('仅左侧', 'Left only')}: ${s.leftOnlyRows}</span><span>${tr('仅右侧', 'Right only')}: ${s.rightOnlyRows}</span></div>`,
  );
  parts.push(`<table><thead><tr><th>${tr('状态', 'Status')}</th><th>L#</th><th>R#</th>`);
  res.headers.forEach((h, i) => {
    const c = cols[i];
    const cls = c?.ignored ? ' class="ign"' : c?.isKey ? ' class="key"' : '';
    parts.push(`<th${cls}>${esc(h)}</th>`);
  });
  parts.push('</tr></thead><tbody>');
  const sym: Record<string, string> = { same: '=', diff: '≠', leftOnly: 'L', rightOnly: 'R' };
  for (const row of res.rows) {
    if (onlyDiffs && row.status === 'same') continue;
    parts.push(`<tr class="${row.status}"><td>${sym[row.status]}</td><td class="n">${row.leftRowNo ?? ''}</td><td class="n">${row.rightRowNo ?? ''}</td>`);
    for (const c of row.cells) {
      if (row.status === 'diff' && !c.equal) parts.push(`<td class="c"><del>${esc(c.left ?? '')}</del><ins>${esc(c.right ?? '')}</ins></td>`);
      else if (row.status === 'rightOnly') parts.push(`<td>${esc(c.right ?? '')}</td>`);
      else parts.push(`<td>${esc(c.left ?? '')}</td>`);
    }
    parts.push('</tr>');
  }
  parts.push('</tbody></table></body></html>');
  return parts.join('');
}

async function exportDiffHtml() {
  if (!result.value) return;
  try {
    const html = await exportTableDiffHtml(result.value, loadedLeftPath.value || leftPathIn.value.trim(), loadedRightPath.value || rightPathIn.value.trim(), filterMode.value === 'diffs');
    const saved = await saveExportReport(`table-diff-${Date.now()}.html`, html, 'HTML Report', ['html']);
    if (saved) emit('notify', t('msg.table.exportedHtml', { path: saved }), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function statusSymbol(s: string): string {
  return s === 'same' ? '=' : s === 'diff' ? '≠' : s === 'leftOnly' ? 'L' : 'R';
}

onMounted(() => {
  window.addEventListener('keydown', onWindowKeydown);
  measure();
  if (leftPathIn.value && rightPathIn.value) void runCompare();
});

watch(
  scrollEl,
  (el) => {
    resizeObs?.disconnect();
    resizeObs = null;
    if (!el) return;
    measure();
    if (typeof ResizeObserver !== 'undefined') {
      resizeObs = new ResizeObserver(measure);
      resizeObs.observe(el);
    }
  },
  { flush: 'post', immediate: true },
);

onUnmounted(() => {
  if (pendingCount.value > 0) flushTableDraftNow();
  if (tableDraftTimer !== null) {
    window.clearTimeout(tableDraftTimer);
    tableDraftTimer = null;
  }
  window.removeEventListener('keydown', onWindowKeydown);
  if (searchDebounceTimer !== null) {
    window.clearTimeout(searchDebounceTimer);
    searchDebounceTimer = null;
  }
  resizeObs?.disconnect();
  resizeObs = null;
  if (scrollRafId !== null) {
    window.cancelAnimationFrame(scrollRafId);
    scrollRafId = null;
  }
  stopResize();
});
</script>

<template>
  <div ref="rootEl" class="session-view" @contextmenu="onViewContextMenu">
    <div class="session-toolbar">
      <div class="tbl-mode-seg" role="tablist" :aria-label="tr('表格模式', 'Table Mode')">
        <button
          type="button"
          role="tab"
          class="btn sm"
          :class="{ active: tableMode === 'compare' }"
          :aria-selected="tableMode === 'compare'"
          data-testid="btn-table-mode-compare"
          @click="setTableMode('compare')"
        >
          {{ tr('双栏对比', '2-Way Diff') }}
        </button>
        <button
          type="button"
          role="tab"
          class="btn sm"
          :class="{ active: tableMode === 'merge3' }"
          :aria-selected="tableMode === 'merge3'"
          data-testid="btn-table-mode-merge3"
          @click="setTableMode('merge3')"
        >
          {{ tr('三路表格合并', '3-Way Merge') }}
        </button>
      </div>
      <div class="toolbar-sep" />

      <template v-if="tableMode === 'compare'">
        <button class="btn primary sm" :disabled="loading || !leftPathIn || !rightPathIn" @click="runCompare()">
          <Icon name="refresh" :size="13" /> {{ t('compare') }}
        </button>
        <div class="toolbar-sep" />
        <button
          class="btn sm"
          :disabled="!result || diffRowIndices.length === 0"
          :title="`${t('tblPrevDiffRow')} (Shift+F7)`"
          @click="jumpDiffRow(-1)"
        >
          <Icon name="arrowUp" :size="13" />
        </button>
        <button
          class="btn sm"
          :disabled="!result || diffRowIndices.length === 0"
          :title="`${t('tblNextDiffRow')} (F7)`"
          @click="jumpDiffRow(1)"
        >
          <Icon name="arrowDown" :size="13" />
        </button>
        <template v-if="result && (leftEditable || rightEditable)">
          <button
            v-if="rightEditable"
            class="btn sm"
            data-testid="btn-table-copy-rows-lr"
            :disabled="selectedDiffRows.length === 0 && (activeDiffRowIdx == null || visibleRows[activeDiffRowIdx]?.status !== 'diff')"
            :title="tr('将选中差异行（支持 Ctrl/Cmd 多选）左侧差异单元格复制到右侧', 'Copy differing cells of selected diff rows (Ctrl/Cmd multi-select supported) from Left to Right')"
            @click="copyActiveDiffRow('lr')"
          >
            {{ selectedDiffRows.length > 1 ? tr('批量行 L→R', 'Copy Selected L→R') + ` (${selectedDiffRows.length})` : tr('行 L→R', 'Row L→R') }}
          </button>
          <button
            v-if="leftEditable"
            class="btn sm"
            data-testid="btn-table-copy-rows-rl"
            :disabled="selectedDiffRows.length === 0 && (activeDiffRowIdx == null || visibleRows[activeDiffRowIdx]?.status !== 'diff')"
            :title="tr('将选中差异行（支持 Ctrl/Cmd 多选）右侧差异单元格复制到左侧', 'Copy differing cells of selected diff rows (Ctrl/Cmd multi-select supported) from Right to Left')"
            @click="copyActiveDiffRow('rl')"
          >
            {{ selectedDiffRows.length > 1 ? tr('批量行 R→L', 'Copy Selected R→L') + ` (${selectedDiffRows.length})` : tr('行 R→L', 'Row R→L') }}
          </button>
        </template>
        <div class="toolbar-sep" />
        <button class="btn sm" :class="{ active: filterMode === 'all' }" @click="filterMode = 'all'">{{ t('filterAll') }}</button>
        <button class="btn sm" :class="{ active: filterMode === 'diffs' }" @click="filterMode = 'diffs'">{{ t('filterDiffs') }}</button>
        <button class="btn sm" :class="{ active: filterMode === 'same' }" @click="filterMode = 'same'">{{ t('filterSame') }}</button>
        <button class="btn sm" :class="{ active: filterMode === 'leftOnly' }" @click="filterMode = 'leftOnly'">{{ t('tblLeftOnly') }}</button>
        <button class="btn sm" :class="{ active: filterMode === 'rightOnly' }" @click="filterMode = 'rightOnly'">{{ t('tblRightOnly') }}</button>
        <button
          class="btn sm"
          :class="{ active: showColManager }"
          :disabled="!result"
          :title="t('tblColRulesTitle')"
          @click="showColManager = !showColManager"
        >
          <Icon name="sliders" :size="12" /> {{ t('tblColRulesBtn') }}
        </button>
        <button
          v-if="numericColumnSummaries.length > 0"
          type="button"
          class="btn sm"
          :class="{ active: showColSummary }"
          data-testid="btn-table-col-summary"
          :title="tr('展开或折叠数值列统计汇总条', 'Toggle numeric column summary footer bar')"
          @click="showColSummary = !showColSummary"
        >
          Σ {{ tr('数值列汇总', 'Column Summary') }} ({{ numericColumnSummaries.length }})
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ active: showGroupByPanel }"
          :disabled="!result"
          data-testid="btn-table-group-by"
          :title="tr('按指定列分组统计左右计数与数值汇总差值', 'Group rows by a column and compare Left/Right counts & sums')"
          @click="toggleGroupByPanel"
        >
          ⊞ {{ tr('分组汇总', 'Group-By Pivot') }}
        </button>
        <button
          v-if="showSqliteSchemaBtn"
          type="button"
          class="btn sm"
          :class="{ active: showSqliteSchemaModal }"
          :disabled="!leftPathIn.trim() || !rightPathIn.trim()"
          data-testid="btn-table-sqlite-schema"
          :title="tr('对比左右 SQLite 数据库表/视图/索引/触发器 DDL 并生成迁移 SQL', 'Compare SQLite table/view/index/trigger DDL and generate migration SQL')"
          @click="showSqliteSchemaModal = true"
        >
          {{ tr('库结构 DDL 对比', 'Schema DDL Diff') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :class="{ active: showLiveDbModal }"
          data-testid="btn-table-live-db"
          :title="tr('连接在线 PostgreSQL / MySQL 数据库执行库结构对比与表数据对比', 'Connect to live PostgreSQL / MySQL databases for schema diff and table data comparison')"
          @click="showLiveDbModal = true"
        >
          {{ tr('在线数据库对比', 'Live DB') }}
        </button>
      </template>

      <template v-else>
        <button
          type="button"
          class="btn primary sm"
          data-testid="btn-table-run-merge3"
          :disabled="mergeLoading || !basePathIn.trim() || !leftPathIn.trim() || !rightPathIn.trim()"
          @click="runThreeWayMerge"
        >
          <Icon name="refresh" :size="13" />
          {{ mergeLoading ? tr('合并中…', 'Merging…') : tr('运行三路合并', 'Run 3-Way Merge') }}
        </button>
        <div class="toolbar-sep" />
        <button
          type="button"
          class="btn sm"
          data-testid="btn-table-prev-conflict"
          :disabled="!mergeResult || mergeConflictCells.length === 0"
          :title="tr('上一个冲突单元格 (Shift+F7)', 'Previous conflict cell (Shift+F7)')"
          @click="jumpMergeConflict(-1)"
        >
          <Icon name="arrowUp" :size="13" /> {{ tr('上个冲突', 'Prev Conflict') }}
        </button>
        <button
          type="button"
          class="btn sm"
          data-testid="btn-table-next-conflict"
          :disabled="!mergeResult || mergeConflictCells.length === 0"
          :title="tr('下一个冲突单元格 (F7)', 'Next conflict cell (F7)')"
          @click="jumpMergeConflict(1)"
        >
          <Icon name="arrowDown" :size="13" /> {{ tr('下个冲突', 'Next Conflict') }}
        </button>
        <div class="toolbar-sep" />
        <button type="button" class="btn sm" :class="{ active: mergeFilter === 'all' }" @click="mergeFilter = 'all'">
          {{ t('filterAll') }}
        </button>
        <button type="button" class="btn sm" :class="{ active: mergeFilter === 'conflicts' }" @click="mergeFilter = 'conflicts'">
          {{ tr('仅冲突', 'Conflicts') }}
        </button>
        <button type="button" class="btn sm" :class="{ active: mergeFilter === 'changed' }" @click="mergeFilter = 'changed'">
          {{ tr('仅变更', 'Changed') }}
        </button>
        <button type="button" class="btn sm" :class="{ active: mergeFilter === 'equal' }" @click="mergeFilter = 'equal'">
          {{ t('filterSame') }}
        </button>
      </template>

      <div class="toolbar-sep" />
      <select v-model="delimiter" class="select" :title="tr('分隔符', 'Delimiter')" @change="onOptionChanged">
        <option value="">{{ tr('自动分隔符', 'Auto delimiter') }}</option>
        <option value=",">{{ tr('逗号 (,)', 'Comma (,)') }}</option>
        <option value="\t">{{ tr('制表符 (TSV)', 'Tab (TSV)') }}</option>
        <option value=";">{{ tr('分号 (;)', 'Semicolon (;)') }}</option>
        <option value="|">{{ tr('竖线 (|)', 'Pipe (|)') }}</option>
      </select>
      <label class="tbl-opt"><input v-model="hasHeader" type="checkbox" @change="onOptionChanged" /> {{ tr('首行表头', 'Header row') }}</label>
      <label class="tbl-opt" :title="tr('列顺序不同时按表头名称匹配列', 'Match columns by header name when column order differs')">
        <input v-model="alignByHeader" type="checkbox" :disabled="!hasHeader" @change="tableMode === 'compare' ? onAlignToggle() : onOptionChanged()" /> {{ tr('按表头对齐列', 'Align columns by header') }}
      </label>
      <label class="tbl-opt"><input v-model="ignoreCase" type="checkbox" @change="onOptionChanged" /> {{ t('ignoreCase') }}</label>
      <label class="tbl-opt"><input v-model="ignoreWhitespace" type="checkbox" @change="onOptionChanged" /> {{ tr('忽略首尾空格', 'Trim whitespace') }}</label>
      <label
        class="tbl-opt"
        :title="tr('将常见日期格式（如 2026/1/2 与 2026-01-02）标准化后比对', 'Normalize common date formats (e.g. 2026/1/2 vs 2026-01-02) before comparing')"
      >
        <input
          v-model="normalizeDates"
          type="checkbox"
          data-testid="chk-table-norm-dates"
          @change="onOptionChanged"
        />
        {{ tr('日期格式标准化', 'Normalize Dates') }}
      </label>
      <label
        class="tbl-opt"
        :title="tr('忽略货币符号与千分位逗号按数值比对', 'Ignore currency symbols and thousand separators when comparing numeric values')"
      >
        <input
          v-model="normalizeCurrency"
          type="checkbox"
          data-testid="chk-table-norm-currency"
          @change="onOptionChanged"
        />
        {{ tr('货币/千分位标准化', 'Normalize Currency') }}
      </label>
      <label class="tbl-opt">
        {{ t('numericTol') }}:
        <input v-model="numericTol" class="input mono" style="width: 66px" placeholder="0.001" @change="onOptionChanged" />
      </label>
      <label
        class="tbl-opt"
        :title="tr('按固定字符宽度分列（逗号分隔正整数，如 10,12,20）', 'Parse fixed-width text columns (comma-separated positive integers, e.g. 10,12,20)')"
      >
        {{ tr('定宽列', 'Fixed widths') }}:
        <input
          v-model="fixedWidthsInput"
          class="input mono tbl-fw-in"
          data-testid="input-table-fixed-widths"
          placeholder="10,12,20"
          @change="onOptionChanged"
          @keydown.enter="onOptionChanged"
        />
      </label>

      <template v-if="tableMode === 'compare'">
        <label class="tbl-opt"><input v-model="onlyDiffCols" type="checkbox" /> {{ tr('仅差异列', 'Diff columns only') }}</label>
        <label class="tbl-opt" data-testid="chk-table-sort-before-compare" :title="tr('在执行对比前自动按键列/行内容排序', 'Automatically sort rows before comparing')">
          <input v-model="sortBeforeCompare" type="checkbox" @change="runCompare()" />
          {{ tr('比对前排序', 'Sort Before Compare') }}
        </label>
        <button
          type="button"
          class="btn sm"
          :class="{ active: compareFormulas }"
          :aria-pressed="compareFormulas"
          data-testid="btn-table-compare-formulas"
          @click="toggleCompareFormulas"
        >
          ƒx {{ t('table.adv.compareFormulas') }}
        </button>
        <template v-if="result && (leftIsLegacyExcel || rightIsLegacyExcel)">
          <button
            v-if="leftIsLegacyExcel"
            type="button"
            class="btn sm"
            data-testid="btn-table-save-as-xlsx-left"
            :disabled="exportingXlsx"
            :title="tr('将左侧旧版工作簿另存为 .xlsx', 'Save left legacy workbook as .xlsx')"
            @click="saveLegacySideAsXlsx('left')"
          >
            <Icon name="save" :size="12" /> {{ tr('另存为 .xlsx', 'Save As .xlsx') }}<template v-if="rightIsLegacyExcel"> (L)</template>
          </button>
          <button
            v-if="rightIsLegacyExcel"
            type="button"
            class="btn sm"
            data-testid="btn-table-save-as-xlsx-right"
            :disabled="exportingXlsx"
            :title="tr('将右侧旧版工作簿另存为 .xlsx', 'Save right legacy workbook as .xlsx')"
            @click="saveLegacySideAsXlsx('right')"
          >
            <Icon name="save" :size="12" /> {{ tr('另存为 .xlsx', 'Save As .xlsx') }}<template v-if="leftIsLegacyExcel"> (R)</template>
          </button>
        </template>

        <template v-if="result && (leftEditable || rightEditable)">
          <div class="toolbar-sep" />
          <select
            v-if="leftEditable && rightEditable"
            v-model="structSide"
            class="select sm-select"
            data-testid="select-table-struct-side"
            :aria-label="t('replaceSideLabel')"
          >
            <option value="left">{{ t('leftSide') }}</option>
            <option value="right">{{ t('rightSide') }}</option>
          </select>
          <button
            type="button"
            class="btn sm"
            data-testid="btn-table-insert-row"
            :disabled="structBusy"
            @click="insertTableRow"
          >
            + {{ t('table.adv.insertRow') }}
          </button>
          <button
            type="button"
            class="btn sm"
            data-testid="btn-table-delete-row"
            :disabled="structBusy"
            @click="deleteTableRow"
          >
            − {{ t('table.adv.deleteRow') }}
          </button>
          <button
            type="button"
            class="btn sm"
            data-testid="btn-table-insert-col"
            :disabled="structBusy"
            @click="insertTableCol"
          >
            + {{ t('table.adv.insertCol') }}
          </button>
          <button
            type="button"
            class="btn sm"
            data-testid="btn-table-delete-col"
            :disabled="structBusy"
            @click="deleteTableCol"
          >
            − {{ t('table.adv.deleteCol') }}
          </button>
        </template>

        <div style="flex: 1" />
        <template v-if="pendingCount > 0">
          <button class="btn sm primary" :title="tr('保存表格编辑 (Ctrl+S)', 'Save table edits (Ctrl+S)')" @click="saveEdits">
            <Icon name="save" :size="13" /> {{ tr('保存编辑', 'Save edits') }} ({{ pendingCount }})
          </button>
          <button class="btn sm" @click="discardEdits">{{ tr('放弃', 'Discard') }}</button>
          <div class="toolbar-sep" />
        </template>
        <button
          class="btn sm"
          :class="{ active: searchOpen }"
          :disabled="!result"
          :title="tr('查找单元格 (Ctrl+F)', 'Find in cells (Ctrl+F)')"
          @click="searchOpen ? closeSearch() : openSearch()"
        >
          <Icon name="search" :size="13" /> {{ tr('查找', 'Find') }}
        </button>
        <button class="btn sm" :disabled="!result" @click="exportDiffCsv">
          <Icon name="download" :size="13" /> {{ t('exportCsv') }}
        </button>
        <button class="btn sm" :disabled="!result" @click="exportDiffHtml">
          <Icon name="download" :size="13" /> {{ t('exportHtml') }}
        </button>
        <button class="btn sm" :disabled="!leftPathIn || !rightPathIn" @click="emit('save-session', leftPathIn, rightPathIn)">
          <Icon name="save" :size="13" /> {{ t('saveSession') }}
        </button>
      </template>

      <template v-else>
        <div style="flex: 1" />
        <select
          v-model="mergeExportFormat"
          class="select sm-select"
          data-testid="select-table-merge-export-fmt"
          :title="tr('选择合并表格导出格式', 'Choose merged table export format')"
          :aria-label="tr('合并导出格式', 'Merged export format')"
        >
          <option value="csv">.csv</option>
          <option value="tsv">.tsv</option>
          <option value="xlsx">.xlsx</option>
          <option value="json">.json</option>
        </select>
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-table-export-merged"
          :disabled="!mergeResult || mergeExporting"
          @click="exportMergedTableFile"
        >
          <Icon name="download" :size="13" />
          {{ mergeExporting ? tr('导出中…', 'Exporting…') : tr('导出合并表格', 'Export Merged Table') }}
        </button>
      </template>
    </div>

    <!-- Unsaved Table Edit Draft Recovery Banner -->
    <div v-if="tableMode === 'compare' && pendingTableDraft" class="draft-recovery-banner" role="status">
      <span class="draft-banner-text">
        {{
          t('msg.table.draftFoundBanner', {
            count: pendingTableDraft.leftEdits.length + pendingTableDraft.rightEdits.length,
            time: formatDraftTime(pendingTableDraft.savedAt),
          })
        }}
      </span>
      <div class="draft-banner-actions">
        <button class="btn sm primary" @click="restorePendingTableDraft">
          {{ tr('恢复上次未保存草稿', 'Restore Draft') }}
        </button>
        <button class="btn sm" @click="discardPendingTableDraft">
          {{ tr('丢弃草稿', 'Discard') }}
        </button>
      </div>
    </div>

    <!-- 2-Way Path Bar -->
    <div v-if="tableMode === 'compare'" class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input v-model="leftPathIn" class="input mono" :placeholder="tr('左侧 CSV / TSV / XLSX / ODS / Parquet / JSON / JSONL / SQLite / SQL / Markdown / HTML...', 'Left CSV / TSV / XLSX / ODS / Parquet / JSON / JSONL / SQLite / SQL / Markdown / HTML...')" @keydown.enter="runCompare()" />
        <select v-if="result && result.leftSheets.length > 0" v-model="leftSheet" class="select" style="width: 110px" @change="runCompare()">
          <option v-for="sh in result.leftSheets" :key="sh" :value="sh">{{ sh }}</option>
        </select>
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <button
        class="btn ghost sm"
        :title="t('swap')"
        :aria-label="t('swap')"
        :disabled="!leftPathIn && !rightPathIn"
        @click="swapSides"
      >
        <Icon name="swap" :size="14" />
      </button>
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input v-model="rightPathIn" class="input mono" :placeholder="tr('右侧 CSV / TSV / XLSX / ODS / Parquet / JSON / JSONL / SQLite / SQL / Markdown / HTML...', 'Right CSV / TSV / XLSX / ODS / Parquet / JSON / JSONL / SQLite / SQL / Markdown / HTML...')" @keydown.enter="runCompare()" />
        <select v-if="result && result.rightSheets.length > 0" v-model="rightSheet" class="select" style="width: 110px" @change="runCompare()">
          <option v-for="sh in result.rightSheets" :key="sh" :value="sh">{{ sh }}</option>
        </select>
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
    </div>

    <!-- 3-Way Merge Path Bar (Base / Left / Right) -->
    <div v-else class="path-bar-grid three-col tbl-merge-paths">
      <div class="path-box">
        <span class="side-pill base">{{ tr('基准表格', 'Base') }}</span>
        <input
          v-model="basePathIn"
          class="input mono"
          data-testid="input-table-base-path"
          :placeholder="tr('基准 CSV / TSV / XLSX / Parquet / JSONL / SQLite / Markdown...', 'Base CSV / TSV / XLSX / Parquet / JSONL / SQLite / Markdown...')"
          @keydown.enter="runThreeWayMerge"
        />
        <select
          v-if="mergeResult && mergeResult.baseSheets.length > 1"
          v-model="baseSheet"
          class="select tbl-sheet-sel"
          @change="runThreeWayMerge"
        >
          <option v-for="sh in mergeResult.baseSheets" :key="`b-${sh}`" :value="sh">{{ sh }}</option>
        </select>
        <button type="button" class="btn sm" data-testid="btn-table-browse-base" @click="browseSide('base')">{{ t('browse') }}</button>
      </div>
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input
          v-model="leftPathIn"
          class="input mono"
          data-testid="input-table-merge-left-path"
          :placeholder="tr('左侧表格文件路径...', 'Left table file path...')"
          @keydown.enter="runThreeWayMerge"
        />
        <select
          v-if="mergeResult && mergeResult.leftSheets.length > 1"
          v-model="leftSheet"
          class="select tbl-sheet-sel"
          @change="runThreeWayMerge"
        >
          <option v-for="sh in mergeResult.leftSheets" :key="`ml-${sh}`" :value="sh">{{ sh }}</option>
        </select>
        <button type="button" class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input
          v-model="rightPathIn"
          class="input mono"
          data-testid="input-table-merge-right-path"
          :placeholder="tr('右侧表格文件路径...', 'Right table file path...')"
          @keydown.enter="runThreeWayMerge"
        />
        <select
          v-if="mergeResult && mergeResult.rightSheets.length > 1"
          v-model="rightSheet"
          class="select tbl-sheet-sel"
          @change="runThreeWayMerge"
        >
          <option v-for="sh in mergeResult.rightSheets" :key="`mr-${sh}`" :value="sh">{{ sh }}</option>
        </select>
        <button type="button" class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
    </div>

    <!-- ==================== 2-WAY COMPARE WORKSPACE ==================== -->
    <template v-if="tableMode === 'compare'">
    <!-- Multi-Sheet Workbook Diff Overview Strip -->
    <div
      v-if="result && (sheetSummaries.length > 0 || sheetOverviewLoading)"
      class="tbl-sheet-overview"
      data-testid="table-sheet-overview"
      role="tablist"
      :aria-label="t('table.adv.sheetOverview')"
    >
      <span class="tbl-sheet-overview-label">{{ t('table.adv.sheetOverview') }}:</span>
      <button
        v-for="sh in sheetSummaries"
        :key="sh.sheetName"
        type="button"
        role="tab"
        class="tbl-sheet-tab"
        :class="[`sh-${sh.status}`, { active: isOverviewSheetActive(sh) }]"
        :aria-selected="isOverviewSheetActive(sh)"
        :data-testid="`sheet-tab-${sh.sheetName}`"
        @click="selectOverviewSheet(sh)"
      >
        <span class="tbl-sheet-name">{{ sh.sheetName }}</span>
        <span class="tbl-sheet-badge" :class="`sh-${sh.status}`">
          {{ sheetStatusLabel(sh.status) }}<template v-if="sh.status === 'modified' && sh.diffRows > 0"> ({{ sh.diffRows }})</template>
        </span>
      </button>
      <button
        type="button"
        class="btn xs"
        data-testid="btn-table-next-diff-sheet"
        style="margin-left: auto"
        :disabled="diffSheets.length === 0"
        :title="tr('跳转到下一个含差异的工作表或 HTML 表格 (Alt+Shift+Down)', 'Jump to next differing sheet / HTML table (Alt+Shift+Down)')"
        @click="jumpToNextDiffSheet"
      >
        <Icon name="arrowDown" :size="11" /> {{ tr('下个差异表', 'Next Diff Sheet') }}
      </button>
    </div>

    <!-- Stats, composite key & ignored columns -->
    <div v-if="result" class="tbl-stats">
      <span class="stat-pill">{{ tr('总行', 'Rows') }}: {{ result.stats.totalRows }}</span>
      <span class="stat-pill green">{{ tr('相同', 'Same') }}: {{ result.stats.sameRows }}</span>
      <span class="stat-pill red">{{ tr('差异行', 'Diff') }}: {{ result.stats.diffRows }} ({{ result.stats.diffCells }} {{ tr('格', 'cells') }})</span>
      <span class="stat-pill purple">{{ tr('仅左侧', 'Left only') }}: {{ result.stats.leftOnlyRows }}</span>
      <span class="stat-pill blue">{{ tr('仅右侧', 'Right only') }}: {{ result.stats.rightOnlyRows }}</span>
      <span v-if="result.alignedByHeader" class="stat-pill">{{ tr('已按表头对齐', 'Aligned by header') }}</span>
      <div class="tbl-expr-box">
        <span class="tbl-expr-lbl">{{ tr('表达式筛选', 'Filter Expr') }}:</span>
        <input
          v-model="filterExpr"
          type="text"
          class="input mono tbl-expr-input"
          :class="{ 'is-invalid': Boolean(exprFilterState.error) }"
          data-testid="input-table-filter-expr"
          :placeholder="tr('$2 > 100 && status != \'OK\'', '$2 > 100 && status != \'OK\'')"
          :title="tr('支持 $1/$2 列号或列名，运算符 == != > >= < <= contains startswith endswith && || !', 'Supports $1/$2 column refs or header names, operators == != > >= < <= contains startswith endswith && || !')"
          @keydown.esc.stop="filterExpr = ''"
        />
        <button
          v-if="filterExpr"
          type="button"
          class="btn xs ghost"
          data-testid="btn-table-filter-expr-clear"
          :title="tr('清空筛选表达式', 'Clear filter expression')"
          :aria-label="tr('清空筛选表达式', 'Clear filter expression')"
          @click="filterExpr = ''"
        >
          ×
        </button>
        <span
          v-if="exprFilterState.error"
          class="tbl-expr-err"
          data-testid="table-filter-expr-error"
          role="alert"
          :title="exprFilterState.error"
        >
          ⚠ {{ exprFilterState.error }}
        </span>
        <span
          v-else-if="exprFilterState.active"
          class="stat-pill blue"
          data-testid="table-filter-expr-count"
        >
          {{ tr('匹配', 'Matched') }}: {{ exprFilterState.matchedCount }} / {{ exprFilterState.totalCount }}
        </span>
      </div>
      <div v-if="searchOpen" class="tbl-search-bar">
        <Icon name="search" :size="12" />
        <input
          ref="searchInputEl"
          v-model="searchQuery"
          class="input tbl-search-input"
          :placeholder="tr('搜索单元格内容... (Enter 下一个 / Esc 关闭)', 'Search cell text... (Enter next / Esc close)')"
          @keydown.enter.exact.prevent="jumpSearchMatch(1)"
          @keydown.shift.enter.prevent="jumpSearchMatch(-1)"
          @keydown.esc.stop="closeSearch"
        />
        <span class="tbl-search-count" aria-live="polite">{{ searchCountLabel }}</span>
        <button
          class="btn xs"
          :disabled="searchMatches.length === 0"
          :title="tr('上一个匹配 (Shift+Enter)', 'Previous match (Shift+Enter)')"
          @click="jumpSearchMatch(-1)"
        >↑</button>
        <button
          class="btn xs"
          :disabled="searchMatches.length === 0"
          :title="tr('下一个匹配 (Enter)', 'Next match (Enter)')"
          @click="jumpSearchMatch(1)"
        >↓</button>
        <button
          class="btn xs"
          :title="tr('关闭查找 (Esc)', 'Close search (Esc)')"
          @click="closeSearch"
        >×</button>
      </div>
    </div>
    <div v-if="result" class="tbl-keys">
      <span class="kb-label">🔑 {{ tr('主键列', 'Key columns') }}:</span>
      <span v-if="keyCols.length === 0" class="kb-muted">{{ tr('按行号顺序对齐', 'Aligned by row order') }}</span>
      <span v-for="(c, i) in keyCols" :key="`k${c}`" class="chip key">
        <button v-if="i > 0" class="chip-btn" :title="tr('前移', 'Move left')" :aria-label="tr('前移', 'Move left')" @click="moveKey(i, -1)">‹</button>
        {{ colLabel(c) }}
        <button v-if="i < keyCols.length - 1" class="chip-btn" :title="tr('后移', 'Move right')" :aria-label="tr('后移', 'Move right')" @click="moveKey(i, 1)">›</button>
        <button class="chip-btn" :title="tr('移除', 'Remove')" :aria-label="tr('移除主键列', 'Remove key column')" @click="toggleKeyColumn(c)">×</button>
      </span>
      <select v-model="addKeySelect" class="select sm-select" :title="tr('添加主键列（支持组合主键）', 'Add key column (composite keys supported)')" @change="addKeyColumn">
        <option value="">+ {{ tr('添加主键列', 'Add key column') }}</option>
        <template v-for="(col, i) in columns" :key="`ak${i}`">
          <option v-if="!keyCols.includes(i)" :value="String(i)">{{ col.name }}</option>
        </template>
      </select>
      <button v-if="keyCols.length" class="btn xs" @click="clearKeys">{{ tr('清除主键', 'Clear keys') }}</button>
      <span class="kb-sep" />
      <span class="kb-label">{{ tr('忽略列', 'Ignored') }}:</span>
      <span v-if="ignoredCols.length === 0" class="kb-muted">{{ tr('无（点击列头 ⊘ 忽略）', 'none (click ⊘ in a header)') }}</span>
      <span v-for="c in ignoredCols" :key="`i${c}`" class="chip ign">
        {{ colLabel(c) }}
        <button class="chip-btn" :title="tr('恢复比较', 'Compare again')" :aria-label="tr('恢复比较', 'Compare again')" @click="toggleIgnored(c)">×</button>
      </span>
      <span class="kb-sep" />
      <span class="kb-label">{{ tr('多列排序', 'Multi-Sort') }}:</span>
      <span v-if="sortSpecs.length === 0" class="kb-muted">{{ tr('无（点击列头或 Shift+单击添加）', 'none (click header or Shift+Click to add)') }}</span>
      <span
        v-for="(spec, idx) in sortSpecs"
        :key="`sort-${spec.colIndex}`"
        class="chip sort"
        :data-testid="`badge-sort-spec-${idx}`"
      >
        <button
          v-if="idx > 0"
          type="button"
          class="chip-btn"
          :title="tr('提高排序优先级', 'Move sort priority up')"
          :aria-label="tr('提高排序优先级', 'Move sort priority up')"
          @click="moveSortSpec(idx, -1)"
        >‹</button>
        <button
          type="button"
          class="chip-sort-toggle"
          :data-testid="`btn-sort-spec-toggle-${idx}`"
          :title="tr('点击切换升序 / 降序', 'Click to toggle ascending / descending')"
          @click="toggleSortSpecDir(idx)"
        >
          #{{ idx + 1 }} {{ colLabel(spec.colIndex) }} {{ spec.descending ? '▼' : '▲' }}
        </button>
        <button
          v-if="idx < sortSpecs.length - 1"
          type="button"
          class="chip-btn"
          :title="tr('降低排序优先级', 'Move sort priority down')"
          :aria-label="tr('降低排序优先级', 'Move sort priority down')"
          @click="moveSortSpec(idx, 1)"
        >›</button>
        <button
          type="button"
          class="chip-btn"
          :title="tr('移除此排序列', 'Remove sort column')"
          :aria-label="tr('移除此排序列', 'Remove sort column')"
          @click="removeSortSpec(spec.colIndex)"
        >×</button>
      </span>
      <select
        v-model="addSortSelect"
        class="select sm-select"
        data-testid="select-add-sort-spec"
        :title="tr('添加多列排序优先级字段', 'Add multi-column priority sort column')"
        @change="addSortSpecFromSelect"
      >
        <option value="">+ {{ tr('添加排序列', 'Add sort col') }}</option>
        <template v-for="(col, i) in columns" :key="`as${i}`">
          <option v-if="!sortSpecs.some((s) => s.colIndex === i)" :value="String(i)">{{ col.name }}</option>
        </template>
      </select>
      <button v-if="sortSpecs.length > 0" type="button" class="btn xs" @click="clearSort">
        {{ tr('清除排序', 'Clear sort') }}
      </button>
      <span v-if="selectedRowIndices.size > 1" class="stat-pill blue" data-testid="table-multi-select-pill">
        {{ tr('已多选行', 'Selected Rows') }}: {{ selectedRowIndices.size }}
        <button type="button" class="chip-btn" :aria-label="tr('清除行多选', 'Clear row selection')" @click="selectedRowIndices = new Set()">×</button>
      </span>
      <span v-if="leftEditable || rightEditable" class="kb-hint">{{ tr('点击列头排序 · Ctrl+单击多选行 · 双击单元格编辑 · Ctrl+S 保存', 'Click header to sort · Ctrl+Click multi-select rows · Double-click cell to edit · Ctrl+S to save') }}</span>
    </div>

    <!-- Collapsible Per-Column Rules & Reorder Manager -->
    <div v-if="result && showColManager" class="tbl-col-mgr">
      <div class="tbl-cm-head">
        <strong>{{ t('tblColRulesTitle') }}</strong>
        <button class="btn xs" @click="resetColumnRules">{{ t('tblColReset') }}</button>
        <div style="flex: 1" />
        <button class="btn xs ghost" :aria-label="t('close')" @click="showColManager = false">×</button>
      </div>
      <div class="tbl-cm-list">
        <div v-for="(col, i) in columns" :key="`cm-${i}-${col.name}`" class="tbl-cm-row">
          <div class="tbl-cm-order">
            <button class="btn xs" :disabled="i === 0" @click="moveColumnOrder(i, -1)">‹</button>
            <button class="btn xs" :disabled="i === columns.length - 1" @click="moveColumnOrder(i, 1)">›</button>
          </div>
          <label class="tbl-cm-vis">
            <input
              type="checkbox"
              :checked="!getColRule(i).hidden"
              @change="updateColRule(i, { hidden: !($event.target as HTMLInputElement).checked }, false)"
            />
            <span class="mono tbl-cm-name">{{ col.name }}</span>
          </label>
          <span v-if="col.diffCells" class="stat-pill red">{{ col.diffCells }}</span>
          <select
            class="select sm-select"
            :value="getColRule(i).colType"
            @change="updateColRule(i, { colType: ($event.target as HTMLSelectElement).value as TableColumnType })"
          >
            <option value="auto">{{ t('tblTypeAuto') }}</option>
            <option value="text">{{ t('tblTypeText') }}</option>
            <option value="number">{{ t('tblTypeNumber') }}</option>
            <option value="date">{{ t('tblTypeDate') }}</option>
          </select>
          <input
            type="text"
            class="input mono tbl-cm-tol"
            :value="getColRule(i).numericTolerance ?? ''"
            :placeholder="t('numericTol')"
            @change="
              (() => {
                const raw = ($event.target as HTMLInputElement).value.trim();
                const parsed = raw === '' ? null : Number(raw);
                updateColRule(i, { numericTolerance: parsed != null && Number.isFinite(parsed) ? parsed : null });
              })()
            "
          />
          <label class="tbl-cm-ic">
            <input
              type="checkbox"
              :checked="Boolean(getColRule(i).ignoreCase)"
              @change="updateColRule(i, { ignoreCase: ($event.target as HTMLInputElement).checked ? true : null })"
            />
            Aa
          </label>
        </div>
      </div>
    </div>

    <div v-if="result" ref="scrollEl" class="tbl-scroll" @scroll.passive="onScroll">
      <div class="tbl-canvas" :style="{ height: `${HEAD_H + totalHeight}px`, width: `${totalWidth}px` }">
        <!-- Header -->
        <div class="tbl-head" :style="{ width: `${totalWidth}px`, height: `${HEAD_H}px` }">
          <div class="fx">
            <div class="c-st">{{ tr('状态', 'St') }}</div>
            <div class="c-rn">L#</div>
            <div class="c-rn">R#</div>
          </div>
          <div :style="{ width: `${leadSpacer}px`, flex: 'none' }" />
          <div
            v-for="ci in renderCols"
            :key="ci"
            class="h-cell"
            :class="{ 'is-key': keyCols.includes(ci), 'is-ign': ignoredCols.includes(ci), 'side-l': columns[ci]?.rightIndex == null, 'side-r': columns[ci]?.leftIndex == null, 'is-selected-col': selectedColIdx === ci }"
            :style="{ width: `${colWidths[ci] ?? 120}px` }"
            :title="columns[ci]?.rightIndex == null ? tr('仅左侧存在此列', 'Column only on the left') : columns[ci]?.leftIndex == null ? tr('仅右侧存在此列', 'Column only on the right') : columns[ci]?.name"
            @click="selectedColIdx = ci"
          >
            <span
              class="h-name h-sortable"
              :title="tr('点击按该列排序（Shift+单击追加多列优先级排序）', 'Click to sort by this column (Shift+Click to add multi-column priority sort)')"
              @click="toggleSort(ci, $event)"
            >
              {{ keyCols.includes(ci) ? '🔑 ' : '' }}{{ columns[ci]?.name }}<span v-if="columns[ci]?.diffCells" class="h-diff-badge">{{ columns[ci]?.diffCells }}</span><span v-if="sortSpecFor(ci)" class="h-sort-ind"><template v-if="sortSpecs.length > 1"> #{{ sortSpecIndexOf(ci) + 1 }}</template>{{ sortSpecFor(ci)?.descending ? ' ▼' : ' ▲' }}</span>
            </span>
            <button
              class="h-btn"
              :class="{ on: keyCols.includes(ci) }"
              :title="tr('切换主键列', 'Toggle key column')"
              :aria-label="tr('切换主键列', 'Toggle key column')"
              @click="toggleKeyColumn(ci)"
            >🔑</button>
            <button
              class="h-btn"
              :class="{ on: ignoredCols.includes(ci) }"
              :title="tr('忽略/恢复此列', 'Ignore / compare this column')"
              :aria-label="tr('忽略/恢复此列', 'Ignore / compare this column')"
              @click="toggleIgnored(ci)"
            >⊘</button>
            <span class="h-resize" @mousedown="startResize($event, ci)" />
          </div>
        </div>

        <!-- Body (virtualized) -->
        <div
          v-for="item in renderRows"
          :key="item.row.rowIndex"
          class="t-row"
          :class="[
            `tr-${item.row.status}`,
            {
              'tr-active-diff': item.idx === activeDiffRowIdx || item.idx === selectedRowIdx,
              'tr-multi-selected': selectedRowIndices.has(item.idx),
            },
          ]"
          :style="{ top: `${item.top}px`, height: `${item.h}px`, width: `${totalWidth}px` }"
          @click="onRowClick(item.idx, item.row, $event)"
        >
          <div class="fx">
            <div class="c-st">
              <span class="st-dot" :class="`tr-${item.row.status}`">{{ statusSymbol(item.row.status) }}</span>
              <span v-if="item.row.status === 'diff' && (leftEditable || rightEditable)" class="row-copy-btns">
                <button
                  v-if="rightEditable"
                  class="rc-btn"
                  :title="tr('整行 L→R', 'Copy row L→R')"
                  @click.stop="copyRowAcross(item.row, 'lr')"
                >→</button>
                <button
                  v-if="leftEditable"
                  class="rc-btn"
                  :title="tr('整行 R→L', 'Copy row R→L')"
                  @click.stop="copyRowAcross(item.row, 'rl')"
                >←</button>
              </span>
            </div>
            <div class="c-rn">{{ item.row.leftRowNo ?? '' }}</div>
            <div class="c-rn">{{ item.row.rightRowNo ?? '' }}</div>
          </div>
          <div :style="{ width: `${leadSpacer}px`, flex: 'none' }" />
          <template v-for="ci in renderCols" :key="ci">
            <div
              v-for="(v, vi) in [cellView(item.row, ci)]"
              :key="`${ci}:${vi}`"
              class="t-cell selectable"
              :class="{
                'cell-diff': !v.equal && (item.row.status === 'diff' || v.edited),
                'cell-edited': v.edited,
                'cell-ign': v.ignored,
                'cell-search-match': searchMatchKeySet.has(`${item.idx}:${ci}`),
                'cell-search-active': activeMatchKey === `${item.idx}:${ci}`,
              }"
              :style="{ width: `${colWidths[ci] ?? 120}px` }"
              :title="item.row.status === 'diff' && !v.equal ? `L: ${v.l}\nR: ${v.r}` : undefined"
              @click="selectedColIdx = ci"
              @dblclick="openEditor(item.idx, ci)"
            >
              <template v-if="item.row.status === 'leftOnly'"><span class="val-l">{{ v.l }}</span></template>
              <template v-else-if="item.row.status === 'rightOnly'"><span class="val-r">{{ v.r }}</span></template>
              <template v-else-if="v.equal">{{ v.l }}</template>
              <div v-else-if="item.h > ROW_H" class="cell-split">
                <div class="val-l">{{ v.l || '∅' }}</div>
                <div class="val-r">{{ v.r || '∅' }}</div>
              </div>
              <template v-else><span class="val-l">{{ v.l || '∅' }}</span> → <span class="val-r">{{ v.r || '∅' }}</span></template>
              <span
                v-if="item.row.status === 'diff' && !v.equal && (leftEditable || rightEditable)"
                class="cell-copy-btns"
              >
                <button
                  v-if="rightEditable && item.row.rightRowNo != null && columns[ci]?.rightIndex != null"
                  class="cc-btn"
                  :title="tr('复制此单元格 L→R', 'Copy cell L→R')"
                  @click.stop="copyCellAcross(item.row, ci, 'lr')"
                >→</button>
                <button
                  v-if="leftEditable && item.row.leftRowNo != null && columns[ci]?.leftIndex != null"
                  class="cc-btn"
                  :title="tr('复制此单元格 R→L', 'Copy cell R→L')"
                  @click.stop="copyCellAcross(item.row, ci, 'rl')"
                >←</button>
              </span>
            </div>
          </template>
        </div>

        <!-- Inline editor -->
        <div v-if="editor && editorBox" class="cell-editor" :style="editorBox" @keydown.esc.stop="editor = null">
          <div class="ed-title">{{ columns[editor.col]?.name }}</div>
          <label v-if="editor.hasLeft" class="ed-row">
            <span class="side-pill left">L</span>
            <input ref="editorLeftEl" v-model="editor.left" class="input mono" @keydown.enter="applyEditor" />
          </label>
          <label v-if="editor.hasRight" class="ed-row">
            <span class="side-pill right">R</span>
            <input
              :ref="(el) => { if (!editor?.hasLeft) editorLeftEl = el as HTMLInputElement | null; }"
              v-model="editor.right"
              class="input mono"
              @keydown.enter="applyEditor"
            />
          </label>
          <div class="ed-actions">
            <button v-if="editor.hasLeft && editor.hasRight" class="btn xs" :title="tr('左侧值复制到右侧', 'Copy left value to right')" @click="editor.right = editor.left">L → R</button>
            <button v-if="editor.hasLeft && editor.hasRight" class="btn xs" :title="tr('右侧值复制到左侧', 'Copy right value to left')" @click="editor.left = editor.right">L ← R</button>
            <div style="flex: 1" />
            <button class="btn xs" @click="editor = null">{{ tr('取消', 'Cancel') }}</button>
            <button class="btn xs primary" @click="applyEditor">{{ tr('应用', 'Apply') }}</button>
          </div>
        </div>
      </div>
      <div v-if="visibleRows.length === 0" class="tbl-empty">{{ tr('没有符合筛选条件的行', 'No rows match the current filter') }}</div>
    </div>

    <!-- Toggleable Group-By Pivot Drawer -->
    <div
      v-if="result && showGroupByPanel"
      class="tbl-pivot-drawer"
      data-testid="table-group-by-panel"
    >
      <div class="tbl-pivot-head">
        <strong>⊞ {{ tr('分组汇总对比 (Group-By Pivot)', 'Group-By Pivot Summary') }}</strong>
        <label class="tbl-opt">
          {{ tr('分组列', 'Group Column') }}:
          <select
            v-model.number="groupByCol"
            class="select sm-select"
            data-testid="select-group-by-col"
            @change="onGroupByOptionChange"
          >
            <option v-for="(h, i) in result.headers" :key="`gbc-${i}`" :value="i">{{ h }}</option>
          </select>
        </label>
        <label class="tbl-opt">
          {{ tr('数值列', 'Value Column') }}:
          <select
            v-model="groupByValCol"
            class="select sm-select"
            data-testid="select-group-by-val-col"
            @change="onGroupByOptionChange"
          >
            <option value="">{{ tr('（仅计数）', '(Count Only)') }}</option>
            <option v-for="(h, i) in result.headers" :key="`gbv-${i}`" :value="String(i)">{{ h }}</option>
          </select>
        </label>
        <button
          type="button"
          class="btn xs"
          data-testid="btn-group-by-compute"
          :disabled="groupByLoading"
          @click="runGroupByPivot"
        >
          <Icon name="refresh" :size="11" /> {{ tr('刷新汇总', 'Compute') }}
        </button>
        <span v-if="groupByResult" class="stat-pill blue">
          {{ tr('分组数', 'Groups') }}: {{ groupByResult.totalGroups }}
        </span>
        <span v-if="groupByResult?.truncated" class="stat-pill amber">
          {{ tr('已截断上限', 'Truncated') }}
        </span>
        <div style="flex: 1" />
        <button
          type="button"
          class="btn xs ghost"
          :aria-label="t('close')"
          @click="showGroupByPanel = false"
        >
          ×
        </button>
      </div>
      <div
        class="tbl-pivot-body"
        tabindex="0"
        role="region"
        :aria-label="tr('分组汇总结果表', 'Group-By Pivot Table')"
      >
        <div v-if="groupByLoading" class="tbl-pivot-msg">
          {{ tr('正在计算分组汇总...', 'Computing group-by pivot...') }}
        </div>
        <div v-else-if="groupByError" class="tbl-pivot-msg tbl-pivot-err">
          {{ groupByError }}
        </div>
        <table v-else-if="groupByResult && groupByResult.groups.length > 0" class="tbl-pivot-table">
          <thead>
            <tr>
              <th>{{ groupByResult.groupColName || tr('分组键', 'Key') }}</th>
              <th class="num">{{ tr('左计数', 'Left Count') }}</th>
              <th class="num">{{ tr('右计数', 'Right Count') }}</th>
              <th class="num">{{ tr('Δ 计数', 'Δ Count') }}</th>
              <th class="num">{{ tr('左合计', 'Left Sum') }}</th>
              <th class="num">{{ tr('右合计', 'Right Sum') }}</th>
              <th class="num">{{ tr('Δ 合计', 'Δ Sum') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="g in groupByResult.groups"
              :key="`grp-${g.key}`"
              :class="{ 'pivot-row-diff': g.countDelta !== 0 || (g.sumDelta != null && Math.abs(g.sumDelta) > 1e-12) }"
            >
              <td class="mono pivot-key" :title="g.key">{{ g.key || tr('（空）', '(empty)') }}</td>
              <td class="mono num">{{ g.leftCount }}</td>
              <td class="mono num">{{ g.rightCount }}</td>
              <td class="mono num" :class="summaryDeltaClass(g.countDelta)">{{ formatIntDelta(g.countDelta) }}</td>
              <td class="mono num" :title="g.leftAvg != null ? `Avg: ${formatSummaryNumber(g.leftAvg)}` : ''">
                {{ formatSummaryNumber(g.leftSum) }}
              </td>
              <td class="mono num" :title="g.rightAvg != null ? `Avg: ${formatSummaryNumber(g.rightAvg)}` : ''">
                {{ formatSummaryNumber(g.rightSum) }}
              </td>
              <td class="mono num" :class="summaryDeltaClass(g.sumDelta)">
                {{ formatSummaryDelta(g.sumDelta) }}
              </td>
            </tr>
          </tbody>
        </table>
        <div v-else class="tbl-pivot-msg">
          {{ tr('无可分组汇总的行数据', 'No rows available for group-by pivot') }}
        </div>
      </div>
    </div>

    <!-- Collapsible Numeric Column Summary Footer Bar -->
    <div
      v-if="result && numericColumnSummaries.length > 0"
      class="tbl-summary-footer"
      data-testid="table-column-summary-bar"
    >
      <div class="tbl-summary-head">
        <button
          type="button"
          class="tbl-summary-toggle"
          data-testid="btn-table-col-summary-collapse"
          :aria-expanded="showColSummary"
          @click="showColSummary = !showColSummary"
        >
          <span class="tbl-summary-caret">{{ showColSummary ? '▾' : '▸' }}</span>
          <strong>{{ tr('数值列汇总', 'Column Summary') }}</strong>
          <span class="stat-pill blue">{{ numericColumnSummaries.length }}</span>
        </button>
        <span class="tbl-summary-legend">
          {{ tr('左合计 · 右合计 · 差值 Δ · 均值 · 最小/最大', 'Left Sum · Right Sum · Delta Δ · Avg · Min / Max') }}
        </span>
      </div>
      <div
        v-if="showColSummary"
        class="tbl-summary-strip"
        tabindex="0"
        role="region"
        :aria-label="tr('数值列统计汇总条', 'Numeric Column Summary Strip')"
      >
        <div
          v-for="cs in numericColumnSummaries"
          :key="`sum-${cs.colIndex}-${cs.name}`"
          class="tbl-sum-card"
          :data-testid="`col-summary-card-${cs.colIndex}`"
        >
          <div class="tbl-sum-card-head">
            <span class="tbl-sum-col-name" :title="cs.name">{{ cs.name }}</span>
            <span class="tbl-sum-counts mono">L:{{ cs.leftNumericCount }} / R:{{ cs.rightNumericCount }}</span>
          </div>
          <div class="tbl-sum-grid mono">
            <div class="tbl-sum-kv">
              <span class="tbl-sum-k">{{ tr('左合计', 'Left Sum') }}</span>
              <span class="tbl-sum-v">{{ formatSummaryNumber(cs.leftSum) }}</span>
            </div>
            <div class="tbl-sum-kv">
              <span class="tbl-sum-k">{{ tr('右合计', 'Right Sum') }}</span>
              <span class="tbl-sum-v">{{ formatSummaryNumber(cs.rightSum) }}</span>
            </div>
            <div class="tbl-sum-kv">
              <span class="tbl-sum-k">{{ tr('差值 Δ', 'Delta Δ') }}</span>
              <span class="tbl-sum-v" :class="summaryDeltaClass(cs.sumDelta)">
                {{ formatSummaryDelta(cs.sumDelta) }}
              </span>
            </div>
            <div class="tbl-sum-kv">
              <span class="tbl-sum-k">{{ tr('均值', 'Avg') }}</span>
              <span class="tbl-sum-v">
                {{ formatSummaryNumber(cs.leftAvg) }} / {{ formatSummaryNumber(cs.rightAvg) }}
              </span>
            </div>
            <div class="tbl-sum-kv tbl-sum-kv-wide">
              <span class="tbl-sum-k">{{ tr('最小 / 最大', 'Min / Max') }}</span>
              <span class="tbl-sum-v">
                L {{ formatSummaryNumber(cs.leftMin) }}~{{ formatSummaryNumber(cs.leftMax) }} · R {{ formatSummaryNumber(cs.rightMin) }}~{{ formatSummaryNumber(cs.rightMax) }}
              </span>
            </div>
          </div>
        </div>
      </div>
    </div>

    <div v-if="!result" class="empty-state">
      <Icon name="tableCompare" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('tableCompare') }}</div>
      <div>{{ tr('支持 CSV / TSV / 定宽文本 / Apache Parquet (.parquet) / JSON / JSONL / SQLite (.db/.sqlite/.sqlite3) / Markdown 表格 / HTML 表格 / Excel (.xlsx/.xls) / ODS 以及在线 PostgreSQL / MySQL 数据库直连对比', 'Supports CSV / TSV / Fixed-Width / Apache Parquet (.parquet) / JSON / JSONL / SQLite (.db/.sqlite/.sqlite3) / Markdown tables / HTML tables / Excel (.xlsx/.xls) / ODS, plus live PostgreSQL / MySQL database diff') }}</div>
    </div>
    </template>

    <!-- ==================== 3-WAY TABLE MERGE WORKSPACE ==================== -->
    <template v-else>
      <div v-if="mergeResult" class="tbl-stats tbl-merge-summary" data-testid="table-merge-summary">
        <span class="stat-pill green">{{ tr('相同', 'Equal') }}: {{ mergeSummaryCounts.equal }}</span>
        <span class="stat-pill blue">{{ tr('自动合并', 'Auto-Merged') }}: {{ mergeSummaryCounts.autoMerged }}</span>
        <span
          class="stat-pill"
          :class="mergeSummaryCounts.unresolvedCells > 0 ? 'red' : 'green'"
          data-testid="table-merge-conflicts-pill"
        >
          {{ tr('冲突', 'Conflicts') }}: {{ mergeSummaryCounts.unresolvedCells }} / {{ mergeSummaryCounts.conflictCells }}
        </span>
        <span class="stat-pill purple">{{ tr('新增', 'Added') }}: {{ mergeSummaryCounts.added }}</span>
        <span class="stat-pill amber">{{ tr('删除', 'Deleted') }}: {{ mergeSummaryCounts.deleted }}</span>
        <span class="stat-pill">{{ tr('输出行', 'Output') }}: {{ mergeSummaryCounts.outputRows }}</span>
        <template v-if="mergeConflictCells.length > 0">
          <div class="tbl-merge-batch-actions">
            <button
              type="button"
              class="btn xs"
              data-testid="btn-merge-all-left"
              @click="resolveAllMergeConflicts('left')"
            >
              {{ tr('冲突全选左侧', 'All Left') }}
            </button>
            <button
              type="button"
              class="btn xs"
              data-testid="btn-merge-all-right"
              @click="resolveAllMergeConflicts('right')"
            >
              {{ tr('冲突全选右侧', 'All Right') }}
            </button>
            <button
              type="button"
              class="btn xs"
              data-testid="btn-merge-all-base"
              @click="resolveAllMergeConflicts('base')"
            >
              {{ tr('冲突全选基准', 'All Base') }}
            </button>
          </div>
        </template>
      </div>

      <div
        v-if="mergeResult"
        ref="mergeTableScrollEl"
        class="tbl-merge-wrap"
        tabindex="0"
        role="region"
        :aria-label="tr('三路合并表格结果', '3-Way Merged Table Grid')"
        data-testid="table-merge-grid"
      >
        <table class="tbl-merge-table">
          <thead>
            <tr>
              <th class="tm-sticky-inc" :title="tr('是否包含在导出结果中', 'Include row in exported output')">✓</th>
              <th class="tm-sticky-st">{{ tr('状态', 'Status') }}</th>
              <th class="tm-sticky-rn">B / L / R</th>
              <th v-for="(hdr, ci) in mergeResult.headers" :key="`mh-${ci}`" class="tm-col-th">
                {{ hdr }}
              </th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="row in displayedMergeRows"
              :key="`mr-${row.rowIndex}`"
              class="tm-row"
              :class="[
                `tm-kind-${row.kind}`,
                { 'tm-row-excluded': !isMergeRowIncluded(row) },
              ]"
            >
              <td class="tm-sticky-inc">
                <input
                  type="checkbox"
                  :checked="isMergeRowIncluded(row)"
                  :aria-label="tr('包含此行', 'Include row')"
                  @change="toggleMergeRowIncluded(row)"
                />
              </td>
              <td class="tm-sticky-st">
                <span class="tm-kind-pill" :class="`tm-kind-${row.kind}`" :title="mergeKindTitle(row.kind)">
                  {{ mergeKindBadge(row.kind) }}
                </span>
              </td>
              <td class="tm-sticky-rn mono">
                {{ row.baseRowNo ?? '·' }}/{{ row.leftRowNo ?? '·' }}/{{ row.rightRowNo ?? '·' }}
              </td>
              <td
                v-for="(cell, ci) in row.cells"
                :key="`mc-${row.rowIndex}-${ci}`"
                class="tm-cell selectable"
                :data-merge-cell="`${row.rowIndex}:${ci}`"
                :class="{
                  'tm-cell-conflict': isMergeCellUnresolved(row, ci),
                  'tm-cell-resolved': cell.conflict && !isMergeCellUnresolved(row, ci),
                  'tm-cell-active-conflict': activeMergeConflictKey === `${row.rowIndex}:${ci}`,
                  'tm-cell-auto-left': !cell.conflict && cell.status === 'autoLeft',
                  'tm-cell-auto-right': !cell.conflict && cell.status === 'autoRight',
                  'tm-cell-edited': !cell.conflict && mergeCellChoice(row, ci) === 'custom',
                }"
                @dblclick="startMergeInlineEdit(row, ci)"
              >
                <template
                  v-if="
                    mergeInlineEdit &&
                    mergeInlineEdit.rowIndex === row.rowIndex &&
                    mergeInlineEdit.colIdx === ci
                  "
                >
                  <div class="tm-inline-editor">
                    <input
                      ref="mergeInlineInputEl"
                      v-model="mergeInlineEdit.value"
                      class="input mono tm-inline-in"
                      data-testid="input-merge-inline-edit"
                      @keydown.enter.prevent="commitMergeInlineEdit"
                      @keydown.esc.stop.prevent="cancelMergeInlineEdit"
                    />
                    <button type="button" class="btn xs primary" @click="commitMergeInlineEdit">✓</button>
                    <button type="button" class="btn xs" @click="cancelMergeInlineEdit">×</button>
                  </div>
                </template>
                <template v-else-if="cell.conflict">
                  <div class="tm-conflict-box">
                    <div class="tm-conflict-current">
                      <span class="tm-conflict-val mono">{{ effectiveMergeCellValue(row, ci) || '∅' }}</span>
                      <span
                        v-if="mergeCellChoice(row, ci)"
                        class="tm-choice-tag"
                        :class="`choice-${mergeCellChoice(row, ci)}`"
                      >
                        {{
                          mergeCellChoice(row, ci) === 'left'
                            ? tr('已用左', 'Left')
                            : mergeCellChoice(row, ci) === 'right'
                              ? tr('已用右', 'Right')
                              : mergeCellChoice(row, ci) === 'base'
                                ? tr('已用基准', 'Base')
                                : tr('已编辑', 'Edited')
                        }}
                      </span>
                    </div>
                    <div class="tm-conflict-sources mono">
                      <span class="tm-src base" :title="cell.base ?? ''">B: {{ cell.base ?? '∅' }}</span>
                      <span class="tm-src left" :title="cell.left ?? ''">L: {{ cell.left ?? '∅' }}</span>
                      <span class="tm-src right" :title="cell.right ?? ''">R: {{ cell.right ?? '∅' }}</span>
                    </div>
                    <div class="tm-conflict-actions">
                      <button
                        type="button"
                        class="tm-pick-btn left"
                        :class="{ active: mergeCellChoice(row, ci) === 'left' }"
                        data-testid="btn-merge-use-left"
                        @click.stop="resolveMergeCell(row, ci, 'left')"
                      >
                        {{ tr('用左侧', 'Use Left') }}
                      </button>
                      <button
                        type="button"
                        class="tm-pick-btn right"
                        :class="{ active: mergeCellChoice(row, ci) === 'right' }"
                        data-testid="btn-merge-use-right"
                        @click.stop="resolveMergeCell(row, ci, 'right')"
                      >
                        {{ tr('用右侧', 'Use Right') }}
                      </button>
                      <button
                        type="button"
                        class="tm-pick-btn base"
                        :class="{ active: mergeCellChoice(row, ci) === 'base' }"
                        data-testid="btn-merge-use-base"
                        @click.stop="resolveMergeCell(row, ci, 'base')"
                      >
                        {{ tr('用基准', 'Use Base') }}
                      </button>
                      <button
                        type="button"
                        class="tm-pick-btn"
                        data-testid="btn-merge-edit-cell"
                        @click.stop="startMergeInlineEdit(row, ci)"
                      >
                        {{ tr('编辑', 'Edit') }}
                      </button>
                    </div>
                  </div>
                </template>
                <template v-else>
                  <div class="tm-plain-cell" :title="effectiveMergeCellValue(row, ci)">
                    {{ effectiveMergeCellValue(row, ci) }}
                  </div>
                </template>
              </td>
            </tr>
          </tbody>
        </table>
        <div v-if="displayedMergeRows.length === 0" class="tbl-merge-empty">
          {{ tr('没有符合筛选条件的合并行', 'No merged rows match the current filter') }}
        </div>
        <div v-else-if="filteredMergeRows.length > displayedMergeRows.length" class="tbl-merge-more">
          <span>
            {{ tr('当前显示前', 'Showing first') }} {{ displayedMergeRows.length }} / {{ filteredMergeRows.length }}
          </span>
          <button type="button" class="btn xs" @click="mergeRowLimit += 500">
            {{ tr('加载更多 (+500)', 'Load More (+500)') }}
          </button>
          <button type="button" class="btn xs" @click="mergeRowLimit = filteredMergeRows.length">
            {{ tr('全部显示', 'Show All') }}
          </button>
        </div>
      </div>

      <div v-else class="empty-state">
        <Icon name="tableCompare" :size="44" />
        <div style="font-size: 14px; font-weight: 600">{{ tr('三路表格合并 (基准 / 左侧 / 右侧)', '3-Way Table Merge (Base / Left / Right)') }}</div>
        <div>
          {{
            tr(
              '选择基准、左侧和右侧表格（支持 CSV / TSV / 定宽文本 / XLSX / ODS / JSON / JSONL / SQLite / Markdown），一键自动合并非冲突改动，逐项解决单元格冲突并导出最终表格。',
              'Choose Base, Left, and Right tables (CSV / TSV / Fixed-Width / XLSX / ODS / JSON / JSONL / SQLite / Markdown) to auto-merge non-conflicting edits, resolve cell conflicts cleanly, and export the merged table.',
            )
          }}
        </div>
      </div>
    </template>
    <SqliteSchemaModal
      :open="showSqliteSchemaModal"
      :left-path="leftPathIn"
      :right-path="rightPathIn"
      @close="showSqliteSchemaModal = false"
      @notify="(m, lv) => emit('notify', m, lv)"
    />
    <LiveDbConnectModal
      :open="showLiveDbModal"
      :compare-options="liveDbCompareOptions"
      @close="showLiveDbModal = false"
      @notify="(m, lv) => emit('notify', m, lv)"
      @apply-table-result="onApplyLiveDbTableResult"
    />
    <SessionContextMenu
      :menu="sessionCtxMenu"
      :left-path="leftPathIn"
      :right-path="rightPathIn"
      :can-swap="true"
      :can-open-text="true"
      :can-open-hex="true"
      @close="sessionCtxMenu = null"
      @swap="swapSides"
      @open-tab="(kind, l, r) => emit('open-tab', kind, l, r)"
      @notify="(m, lv) => emit('notify', m, lv)"
    />
  </div>
</template>

<style scoped>
.tbl-col-mgr {
  border-bottom: 1px solid var(--border);
  background: var(--bg-surface);
  padding: 6px 12px 8px;
  max-height: 210px;
  overflow: auto;
}
.tbl-cm-head {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
  margin-bottom: 6px;
}
.tbl-cm-list {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(330px, 1fr));
  gap: 5px 10px;
}
.tbl-cm-row {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 3px 6px;
  border-radius: 5px;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
  font-size: 11.5px;
}
.tbl-cm-order {
  display: inline-flex;
  gap: 2px;
}
.tbl-cm-vis {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  min-width: 90px;
  flex: 1;
  overflow: hidden;
}
.tbl-cm-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.tbl-cm-tol {
  width: 60px;
  height: 22px;
  font-size: 11px;
  padding: 0 4px;
}
.tbl-cm-ic {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  font-size: 11px;
}
.h-diff-badge {
  display: inline-block;
  margin-left: 4px;
  padding: 0 4px;
  border-radius: 8px;
  font-size: 11px;
  font-weight: 700;
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.tbl-opt {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
}
.tbl-stats,
.tbl-keys {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.tbl-sheet-overview {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  overflow-x: auto;
  flex-wrap: wrap;
}
.tbl-sheet-overview-label {
  font-weight: 600;
  color: var(--text-secondary);
  white-space: nowrap;
}
.tbl-sheet-tab {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 3px 8px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
  color: var(--text-primary);
  font-size: 11.5px;
  cursor: pointer;
  white-space: nowrap;
}
.tbl-sheet-tab:hover {
  border-color: var(--accent);
}
.tbl-sheet-tab.active {
  border-color: var(--accent);
  background: var(--accent-soft);
  font-weight: 600;
}
.tbl-sheet-badge {
  padding: 1px 6px;
  border-radius: 9px;
  font-size: 11px;
  font-weight: 600;
}
.tbl-sheet-badge.sh-modified {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.tbl-sheet-badge.sh-equal {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.tbl-sheet-badge.sh-leftOnly {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.tbl-sheet-badge.sh-rightOnly {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.h-cell.is-selected-col {
  background: var(--accent-soft);
}
.tbl-keys {
  padding-top: 3px;
  padding-bottom: 4px;
}
.kb-label {
  color: var(--text-secondary);
  font-weight: 600;
}
.kb-muted,
.kb-hint {
  color: var(--text-muted);
}
.kb-hint {
  margin-left: auto;
}
.kb-sep {
  width: 1px;
  height: 14px;
  background: var(--border);
  margin: 0 4px;
}
.chip {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 1px 4px 1px 8px;
  border-radius: 10px;
  font-size: 11.5px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
}
.chip.key {
  color: var(--accent);
  border-color: var(--accent);
  background: var(--accent-soft);
}
.chip.ign {
  color: var(--text-muted);
  text-decoration: line-through;
}
.chip.sort {
  color: var(--diff-blue);
  border-color: var(--diff-blue);
  background: var(--diff-blue-bg);
}
.chip-btn {
  border: none;
  background: transparent;
  color: inherit;
  cursor: pointer;
  padding: 0 3px;
  font-size: 12px;
  line-height: 1;
  border-radius: 6px;
}
.chip-btn:hover {
  background: var(--bg-hover);
}
.sm-select {
  height: 22px;
  font-size: 11.5px;
  padding: 0 4px;
}
.tbl-scroll {
  flex: 1;
  overflow: auto;
  position: relative;
  background: var(--bg-panel);
  outline: none;
}
.tbl-canvas {
  position: relative;
  font-size: 12.2px;
  min-width: 100%;
}
.tbl-head {
  position: sticky;
  top: 0;
  z-index: 3;
  display: flex;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
}
.fx {
  position: sticky;
  left: 0;
  z-index: 2;
  display: flex;
  flex: none;
  background: inherit;
  box-shadow: 1px 0 0 var(--border);
}
.tbl-head .fx {
  background: var(--bg-toolbar);
}
.c-st,
.c-rn {
  flex: none;
  display: flex;
  align-items: center;
  border-right: 1px solid var(--border-subtle);
}
.c-st {
  width: 44px;
  justify-content: center;
  position: relative;
}
.row-copy-btns {
  display: none;
  position: absolute;
  inset: 0;
  align-items: center;
  justify-content: center;
  gap: 2px;
  background: var(--bg-surface);
}
.t-row:hover .row-copy-btns {
  display: flex;
}
.rc-btn,
.cc-btn {
  border: 1px solid var(--border-strong);
  background: var(--bg-panel);
  color: var(--text-primary);
  border-radius: 3px;
  cursor: pointer;
  font-size: 11px;
  line-height: 1;
  padding: 2px 3px;
}
.rc-btn:hover,
.cc-btn:hover {
  border-color: var(--accent);
  color: var(--accent);
  background: var(--accent-soft);
}
.c-rn {
  width: 56px;
  justify-content: flex-end;
  padding-right: 6px;
  font-family: var(--font-mono);
  color: var(--text-muted);
  font-size: 11px;
}
.tbl-head .c-st,
.tbl-head .c-rn {
  font-weight: 600;
  color: var(--text-secondary);
}
.h-cell {
  position: relative;
  flex: none;
  display: flex;
  align-items: center;
  gap: 2px;
  padding: 0 4px 0 9px;
  border-right: 1px solid var(--border-subtle);
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
}
.h-cell.is-key {
  color: var(--accent);
  box-shadow: inset 0 -2px 0 var(--accent);
}
.h-cell.is-ign .h-name {
  color: var(--text-muted);
  text-decoration: line-through;
}
.h-cell.side-l {
  box-shadow: inset 0 -2px 0 var(--diff-purple);
}
.h-cell.side-r {
  box-shadow: inset 0 -2px 0 var(--diff-blue);
}
.h-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.h-sortable {
  cursor: pointer;
  user-select: none;
}
.h-sortable:hover {
  color: var(--accent);
}
.h-sort-ind {
  color: var(--accent);
  font-size: 11px;
}
.h-btn {
  flex: none;
  border: none;
  background: transparent;
  cursor: pointer;
  font-size: 11px;
  padding: 1px 3px;
  border-radius: 4px;
  opacity: 0;
  color: var(--text-secondary);
}
.h-cell:hover .h-btn,
.h-btn.on,
.h-btn:focus-visible {
  opacity: 1;
}
.h-btn:hover {
  background: var(--bg-hover);
}
.h-btn.on {
  color: var(--accent);
}
.h-resize {
  position: absolute;
  top: 0;
  right: 0;
  width: 6px;
  height: 100%;
  cursor: col-resize;
}
.h-resize:hover {
  background: var(--accent-soft);
}
.t-row {
  position: absolute;
  left: 0;
  display: flex;
  border-bottom: 1px solid var(--border-subtle);
  background: var(--bg-panel);
}
.t-row:hover {
  background: var(--bg-hover);
}
.t-cell {
  position: relative;
  flex: none;
  padding: 4px 9px;
  border-right: 1px solid var(--border-subtle);
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
  line-height: 17px;
}
.cell-copy-btns {
  display: none;
  position: absolute;
  top: 2px;
  right: 3px;
  gap: 2px;
}
.t-cell:hover .cell-copy-btns {
  display: inline-flex;
}
.tr-leftOnly {
  background: var(--diff-purple-bg);
}
.tr-rightOnly {
  background: var(--diff-blue-bg);
}
.cell-diff {
  background: var(--diff-red-bg);
}
.cell-edited {
  box-shadow: inset 0 0 0 1px var(--diff-amber);
  background: var(--diff-amber-bg);
}
.cell-ign {
  color: var(--text-muted);
}
.cell-search-match {
  background: var(--find-hit-bg);
  color: var(--find-hit-fg);
  box-shadow: inset 0 0 0 1px var(--find-active-border);
}
.cell-search-active {
  background: var(--find-active-bg);
  color: var(--find-hit-fg);
  box-shadow: inset 0 0 0 2px var(--find-active-border);
}
.tbl-search-bar {
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 6px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
}
.tbl-search-input {
  width: 210px;
  height: 22px;
  font-size: 11.5px;
  padding: 0 6px;
  border: none;
  background: transparent;
}
.tbl-search-input:focus {
  outline: none;
}
.tbl-search-count {
  min-width: 34px;
  text-align: center;
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--text-secondary);
}
.cell-split {
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.cell-split > div {
  overflow: hidden;
  text-overflow: ellipsis;
}
.val-l {
  color: var(--diff-red);
}
.val-r {
  color: var(--diff-green);
  font-weight: 600;
}
.t-row.tr-active-diff {
  box-shadow: inset 0 0 0 2px var(--accent);
  z-index: 2;
}
.t-row.tr-multi-selected {
  background: var(--accent-soft);
  box-shadow: inset 0 0 0 1px var(--accent);
}
.st-dot {
  display: inline-block;
  width: 20px;
  height: 18px;
  line-height: 18px;
  text-align: center;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 700;
}
.st-dot.tr-diff {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.st-dot.tr-leftOnly {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.st-dot.tr-rightOnly {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.st-dot.tr-same {
  color: var(--text-muted);
}
.cell-editor {
  position: absolute;
  z-index: 5;
  display: flex;
  flex-direction: column;
  gap: 5px;
  padding: 8px;
  background: var(--bg-panel);
  border: 1px solid var(--accent);
  border-radius: 6px;
  box-shadow: 0 6px 20px rgba(0, 0, 0, 0.16);
}
.ed-title {
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
}
.ed-row {
  display: flex;
  align-items: center;
  gap: 6px;
}
.ed-row .input {
  flex: 1;
}
.ed-actions {
  display: flex;
  gap: 5px;
  align-items: center;
}
.tbl-empty {
  position: absolute;
  top: 60px;
  left: 0;
  right: 0;
  text-align: center;
  color: var(--text-muted);
  font-size: 12.5px;
}
.draft-recovery-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 12px;
  background: var(--diff-amber-bg);
  border-bottom: 1px solid var(--diff-amber);
  color: var(--text-primary);
  font-size: 12px;
  flex-wrap: wrap;
}
.draft-banner-text {
  font-weight: 500;
}
.draft-banner-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

/* Mode Toggle & Fixed-Width Control */
.tbl-mode-seg {
  display: inline-flex;
  align-items: center;
  gap: 3px;
}
.tbl-fw-in {
  width: 82px;
}
.tbl-sheet-sel {
  width: 96px;
  flex-shrink: 0;
}
.tbl-merge-paths {
  gap: 6px;
}
@media (max-width: 980px) {
  .tbl-merge-paths.three-col {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
}

/* Collapsible Numeric Column Summary Footer Bar */
.tbl-summary-footer {
  flex-shrink: 0;
  border-top: 1px solid var(--border-strong);
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
}
.tbl-summary-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 4px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.5px;
}
.tbl-summary-toggle {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  border: none;
  background: transparent;
  color: var(--text-primary);
  font-family: inherit;
  font-size: 12px;
  cursor: pointer;
  padding: 1px 4px;
  border-radius: 4px;
}
.tbl-summary-toggle:hover {
  background: var(--bg-hover);
}
.tbl-summary-caret {
  font-size: 11px;
  color: var(--text-secondary);
}
.tbl-summary-legend {
  font-size: 11px;
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.tbl-summary-strip {
  display: flex;
  align-items: stretch;
  gap: 8px;
  padding: 6px 12px 8px;
  overflow-x: auto;
  overflow-y: hidden;
  overscroll-behavior: contain;
  scrollbar-gutter: stable;
}
.tbl-sum-card {
  flex: 0 0 auto;
  min-width: 248px;
  max-width: 310px;
  padding: 6px 9px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.tbl-sum-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 11.5px;
}
.tbl-sum-col-name {
  font-weight: 700;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.tbl-sum-counts {
  font-size: 10.5px;
  color: var(--text-muted);
  flex-shrink: 0;
}
.tbl-sum-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 2px 10px;
  font-size: 11px;
  font-variant-numeric: tabular-nums;
}
.tbl-sum-kv {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 6px;
  min-width: 0;
}
.tbl-sum-kv-wide {
  grid-column: span 2;
  border-top: 1px dashed var(--border-subtle);
  padding-top: 2px;
  margin-top: 1px;
}
.tbl-sum-k {
  color: var(--text-muted);
  font-family: var(--font-ui);
  font-size: 10.5px;
  flex-shrink: 0;
}
.tbl-sum-v {
  color: var(--text-primary);
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.tbl-sum-v.delta-pos {
  color: var(--diff-green);
}
.tbl-sum-v.delta-neg {
  color: var(--diff-red);
}
.tbl-sum-v.delta-zero {
  color: var(--text-secondary);
}

/* 3-Way Table Merge Grid */
.tbl-merge-summary {
  gap: 6px;
}
.tbl-merge-batch-actions {
  margin-inline-start: auto;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
}
.tbl-merge-wrap {
  flex: 1;
  min-height: 0;
  overflow: auto;
  background: var(--bg-panel);
  overscroll-behavior: contain;
  scrollbar-gutter: stable;
}
.tbl-merge-table {
  width: 100%;
  border-collapse: separate;
  border-spacing: 0;
  font-size: 12px;
}
.tbl-merge-table thead th {
  position: sticky;
  top: 0;
  z-index: 3;
  padding: 6px 8px;
  text-align: left;
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-secondary);
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  border-right: 1px solid var(--border-subtle);
  white-space: nowrap;
}
.tbl-merge-table td {
  padding: 4px 8px;
  border-bottom: 1px solid var(--border-subtle);
  border-right: 1px solid var(--border-subtle);
  vertical-align: top;
  background: var(--bg-panel);
  color: var(--text-primary);
}
.tm-sticky-inc,
.tm-sticky-st,
.tm-sticky-rn {
  position: sticky;
  z-index: 2;
  white-space: nowrap;
  text-align: center;
}
.tbl-merge-table thead .tm-sticky-inc,
.tbl-merge-table thead .tm-sticky-st,
.tbl-merge-table thead .tm-sticky-rn {
  z-index: 4;
}
.tm-sticky-inc {
  left: 0;
  width: 30px;
  min-width: 30px;
}
.tm-sticky-st {
  left: 30px;
  width: 48px;
  min-width: 48px;
}
.tm-sticky-rn {
  left: 78px;
  width: 78px;
  min-width: 78px;
  font-size: 11px;
  color: var(--text-muted);
  box-shadow: 1px 0 0 var(--border);
}
.tm-row-excluded td {
  opacity: 0.55;
  text-decoration: line-through;
}
.tm-kind-pill {
  display: inline-block;
  min-width: 26px;
  padding: 1px 5px;
  border-radius: 4px;
  font-size: 10.5px;
  font-weight: 700;
  text-align: center;
}
.tm-kind-pill.tm-kind-equal {
  background: var(--bg-elevated);
  color: var(--text-muted);
}
.tm-kind-pill.tm-kind-autoLeft,
.tm-kind-pill.tm-kind-addedLeft {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.tm-kind-pill.tm-kind-autoRight,
.tm-kind-pill.tm-kind-autoBothSame,
.tm-kind-pill.tm-kind-addedRight {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.tm-kind-pill.tm-kind-conflict {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.tm-kind-pill.tm-kind-deletedLeft,
.tm-kind-pill.tm-kind-deletedRight {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.tm-col-th {
  min-width: 120px;
}
.tm-plain-cell {
  max-width: 280px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  line-height: 18px;
}
.tm-cell.tm-cell-auto-left {
  background: var(--diff-blue-bg);
}
.tm-cell.tm-cell-auto-right {
  background: var(--diff-green-bg);
}
.tm-cell.tm-cell-edited {
  background: var(--diff-amber-bg);
  box-shadow: inset 0 0 0 1px var(--diff-amber);
}
.tm-cell.tm-cell-conflict {
  background: var(--diff-red-bg);
  box-shadow: inset 0 0 0 1.5px var(--diff-red);
  min-width: 220px;
}
.tm-cell.tm-cell-resolved {
  background: var(--diff-green-bg);
  box-shadow: inset 0 0 0 1px var(--diff-green);
  min-width: 220px;
}
.tm-cell.tm-cell-active-conflict {
  box-shadow: inset 0 0 0 2.5px var(--accent);
}
.tm-conflict-box {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.tm-conflict-current {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.tm-conflict-val {
  font-weight: 700;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 180px;
}
.tm-choice-tag {
  font-size: 10px;
  font-weight: 700;
  padding: 1px 5px;
  border-radius: 8px;
  flex-shrink: 0;
  background: var(--bg-elevated);
  color: var(--text-secondary);
}
.tm-choice-tag.choice-left {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.tm-choice-tag.choice-right {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.tm-choice-tag.choice-base {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.tm-choice-tag.choice-custom {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.tm-conflict-sources {
  display: flex;
  flex-direction: column;
  gap: 1px;
  font-size: 10.5px;
  color: var(--text-secondary);
}
.tm-src {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 240px;
}
.tm-src.base {
  color: var(--diff-amber);
}
.tm-src.left {
  color: var(--diff-blue);
}
.tm-src.right {
  color: var(--diff-green);
}
.tm-conflict-actions {
  display: flex;
  align-items: center;
  gap: 3px;
  flex-wrap: wrap;
}
.tm-pick-btn {
  border: 1px solid var(--border-strong);
  background: var(--bg-panel);
  color: var(--text-primary);
  border-radius: 4px;
  font-family: inherit;
  font-size: 10.5px;
  line-height: 1.2;
  padding: 2px 5px;
  cursor: pointer;
}
.tm-pick-btn:hover {
  border-color: var(--accent);
  color: var(--accent-text);
}
.tm-pick-btn.left.active {
  background: var(--diff-blue-bg);
  border-color: var(--diff-blue);
  color: var(--diff-blue);
  font-weight: 700;
}
.tm-pick-btn.right.active {
  background: var(--diff-green-bg);
  border-color: var(--diff-green);
  color: var(--diff-green);
  font-weight: 700;
}
.tm-pick-btn.base.active {
  background: var(--diff-amber-bg);
  border-color: var(--diff-amber);
  color: var(--diff-amber);
  font-weight: 700;
}
.tm-inline-editor {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 180px;
}
.tm-inline-in {
  flex: 1;
  min-width: 100px;
  height: 22px;
  font-size: 11.5px;
  padding: 0 5px;
}
.tbl-merge-empty,
.tbl-merge-more {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 14px;
  color: var(--text-muted);
  font-size: 12px;
}

/* Expression Filter Bar */
.tbl-expr-box {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
  margin-inline-start: 4px;
}
.tbl-expr-lbl {
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
}
.tbl-expr-input {
  width: 220px;
  height: 22px;
  font-size: 11.5px;
  padding: 0 7px;
}
.tbl-expr-input.is-invalid {
  border-color: var(--diff-red);
  box-shadow: 0 0 0 1px var(--diff-red);
}
.tbl-expr-err {
  font-size: 11px;
  color: var(--diff-red);
  font-weight: 600;
  max-width: 280px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.chip-sort-toggle {
  border: none;
  background: transparent;
  color: inherit;
  font-family: inherit;
  font-size: 11.5px;
  font-weight: 600;
  cursor: pointer;
  padding: 0 3px;
}
.chip-sort-toggle:hover {
  text-decoration: underline;
}

/* Group-By Pivot Drawer */
.tbl-pivot-drawer {
  flex-shrink: 0;
  border-top: 1px solid var(--border-strong);
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  max-height: 240px;
}
.tbl-pivot-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.tbl-pivot-body {
  flex: 1;
  min-height: 0;
  overflow: auto;
  background: var(--bg-panel);
  overscroll-behavior: contain;
}
.tbl-pivot-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 11.5px;
  font-variant-numeric: tabular-nums;
}
.tbl-pivot-table th {
  position: sticky;
  top: 0;
  z-index: 1;
  text-align: left;
  padding: 5px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  color: var(--text-secondary);
  font-weight: 600;
  white-space: nowrap;
}
.tbl-pivot-table td {
  padding: 4px 10px;
  border-bottom: 1px solid var(--border-subtle);
  color: var(--text-primary);
}
.tbl-pivot-table th.num,
.tbl-pivot-table td.num {
  text-align: right;
  white-space: nowrap;
}
.tbl-pivot-table tr.pivot-row-diff {
  background: var(--diff-amber-bg);
}
.tbl-pivot-table td.delta-pos {
  color: var(--diff-green);
  font-weight: 600;
}
.tbl-pivot-table td.delta-neg {
  color: var(--diff-red);
  font-weight: 600;
}
.tbl-pivot-table td.delta-zero {
  color: var(--text-muted);
}
.pivot-key {
  max-width: 240px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-weight: 600;
}
.tbl-pivot-msg {
  padding: 16px;
  text-align: center;
  color: var(--text-muted);
  font-size: 12px;
}
.tbl-pivot-err {
  color: var(--diff-red);
}
</style>
