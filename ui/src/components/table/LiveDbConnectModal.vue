<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import {
  compareLiveDbSchemas,
  compareLiveDbTables,
  listLiveDbTables,
  saveExportReport,
  testLiveDbConnection,
  writeClipboardText,
} from '../../api/ipc';
import type {
  LiveDbConfig,
  LiveDbConnectionStatus,
  LiveDbKind,
  LiveDbSchemaDiffItem,
  LiveDbSchemaDiffKind,
  LiveDbSchemaDiffResult,
  LiveDbTableInfo,
  TableCompareOptions,
  TableCompareResult,
} from '../../api/types';

export interface LiveDbTableComparePayload {
  result: TableCompareResult;
  leftLabel: string;
  rightLabel: string;
  leftConfig: LiveDbConfig;
  rightConfig: LiveDbConfig;
  leftTable: string;
  rightTable: string;
}

interface SideFormState {
  kind: LiveDbKind;
  host: string;
  port: string | number;
  database: string;
  schema: string;
  username: string;
  password: string;
  maxRows: string | number;
}

const props = withDefaults(
  defineProps<{
    open: boolean;
    compareOptions?: TableCompareOptions | null;
  }>(),
  { compareOptions: null },
);

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'apply-table-result', payload: LiveDbTableComparePayload): void;
}>();

const titleId = useId();

function makeDefaultSide(): SideFormState {
  return {
    kind: 'postgres',
    host: '127.0.0.1',
    port: '5432',
    database: '',
    schema: 'public',
    username: 'postgres',
    password: '',
    maxRows: '10000',
  };
}

// Connection state is strictly memory-only — passwords are never persisted to storage.
const leftForm = ref<SideFormState>(makeDefaultSide());
const rightForm = ref<SideFormState>(makeDefaultSide());
const formsCollapsed = ref(false);

const activeTab = ref<'schema' | 'data'>('schema');

const leftTesting = ref(false);
const rightTesting = ref(false);
const leftStatus = shallowRef<LiveDbConnectionStatus | null>(null);
const rightStatus = shallowRef<LiveDbConnectionStatus | null>(null);
const leftError = ref<string | null>(null);
const rightError = ref<string | null>(null);

const leftTablesLoading = ref(false);
const rightTablesLoading = ref(false);
const leftTables = shallowRef<LiveDbTableInfo[]>([]);
const rightTables = shallowRef<LiveDbTableInfo[]>([]);
const leftSelectedTable = ref('');
const rightSelectedTable = ref('');

// Schema diff state
const schemaLoading = ref(false);
const schemaError = ref<string | null>(null);
const schemaResult = shallowRef<LiveDbSchemaDiffResult | null>(null);
const statusFilter = ref<'all' | 'diffs' | LiveDbSchemaDiffKind>('all');
const searchText = ref('');
const selectedItemKey = ref('');
const migrationDir = ref<'lr' | 'rl'>('lr');
const savingSql = ref(false);

// Table data diff state
const tableDiffLoading = ref(false);
const tableDiffError = ref<string | null>(null);

let schemaSeq = 0;
let dataSeq = 0;

function defaultPortForKind(kind: LiveDbKind): number {
  return kind === 'mysql' ? 3306 : 5432;
}

function onKindChange(side: 'left' | 'right') {
  const form = side === 'left' ? leftForm.value : rightForm.value;
  const curPort = String(form.port ?? '').trim();
  if (curPort === '' || curPort === '5432' || curPort === '3306') {
    form.port = String(defaultPortForKind(form.kind));
  }
  const curUser = form.username.trim();
  if (form.kind === 'mysql' && (curUser === '' || curUser === 'postgres')) {
    form.username = 'root';
  } else if (form.kind === 'postgres' && (curUser === '' || curUser === 'root')) {
    form.username = 'postgres';
  }
  const curSchema = form.schema.trim();
  if (form.kind === 'mysql' && curSchema === 'public') {
    form.schema = '';
  } else if (form.kind === 'postgres' && curSchema === '') {
    form.schema = 'public';
  }
  if (side === 'left') {
    leftStatus.value = null;
    leftError.value = null;
  } else {
    rightStatus.value = null;
    rightError.value = null;
  }
}

function copyLeftConfigToRight() {
  const l = leftForm.value;
  rightForm.value = {
    kind: l.kind,
    host: l.host,
    port: l.port,
    database: l.database,
    schema: l.schema,
    username: l.username,
    password: rightForm.value.password,
    maxRows: l.maxRows,
  };
  rightStatus.value = null;
  rightError.value = null;
}

function parsePort(raw: string | number | null | undefined, kind: LiveDbKind): number {
  const trimmed = String(raw ?? '').trim();
  if (!trimmed) return defaultPortForKind(kind);
  const parsed = Number(trimmed);
  if (Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535) {
    return parsed;
  }
  return defaultPortForKind(kind);
}

function parseMaxRows(raw: string | number | null | undefined): number {
  const trimmed = String(raw ?? '').trim();
  if (!trimmed) return 10000;
  const parsed = Number(trimmed);
  if (Number.isFinite(parsed) && parsed >= 1) {
    return Math.min(500000, Math.round(parsed));
  }
  return 10000;
}

function buildConfig(form: SideFormState): LiveDbConfig {
  const schemaVal = form.schema.trim();
  return {
    kind: form.kind,
    host: form.host.trim(),
    port: parsePort(form.port, form.kind),
    database: form.database.trim(),
    username: form.username.trim(),
    password: form.password,
    schema: schemaVal ? schemaVal : null,
    maxRows: parseMaxRows(form.maxRows),
  };
}

function validateSideConfig(form: SideFormState, sideLabel: string): string | null {
  if (!form.host.trim()) {
    return sideLabel + ': ' + tr('请输入主机地址', 'Please enter a host address');
  }
  if (!form.database.trim()) {
    return sideLabel + ': ' + tr('请输入数据库名', 'Please enter a database name');
  }
  if (!form.username.trim()) {
    return sideLabel + ': ' + tr('请输入用户名', 'Please enter a username');
  }
  const portText = String(form.port ?? '').trim();
  if (portText !== '') {
    const portNum = Number(portText);
    if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) {
      return sideLabel + ': ' + tr('端口须为 1–65535 之间的整数', 'Port must be an integer between 1 and 65535');
    }
  }
  return null;
}

function formatTableIdentifier(tbl: LiveDbTableInfo): string {
  return tbl.schema && tbl.schema.trim() ? `${tbl.schema.trim()}.${tbl.name}` : tbl.name;
}

function buildDisplayLabel(cfg: LiveDbConfig, tableName: string): string {
  const scheme = cfg.kind === 'mysql' ? 'mysql' : 'postgres';
  return `${scheme}://${cfg.host}:${cfg.port}/${cfg.database}/${tableName}`;
}

async function runTestConnection(side: 'left' | 'right') {
  const isLeft = side === 'left';
  const form = isLeft ? leftForm.value : rightForm.value;
  const sideLabel = isLeft ? tr('左侧数据库', 'Left DB') : tr('右侧数据库', 'Right DB');
  const errMsg = validateSideConfig(form, sideLabel);
  if (errMsg) {
    if (isLeft) leftError.value = errMsg;
    else rightError.value = errMsg;
    emit('notify', errMsg, 'error');
    return;
  }
  if (isLeft) {
    leftTesting.value = true;
    leftError.value = null;
  } else {
    rightTesting.value = true;
    rightError.value = null;
  }
  try {
    const status = await testLiveDbConnection(buildConfig(form));
    if (isLeft) leftStatus.value = status;
    else rightStatus.value = status;
    emit(
      'notify',
      sideLabel +
        ' · ' +
        tr('连接成功', 'Connected') +
        ` (${status.database}, ${status.tableCount} ${tr('张表', 'tables')}, ${status.latencyMs}ms)`,
      'success',
    );
  } catch (err) {
    const msg = String(err);
    if (isLeft) {
      leftStatus.value = null;
      leftError.value = msg;
    } else {
      rightStatus.value = null;
      rightError.value = msg;
    }
    emit('notify', msg, 'error');
  } finally {
    if (isLeft) leftTesting.value = false;
    else rightTesting.value = false;
  }
}

async function runListTables(side: 'left' | 'right') {
  const isLeft = side === 'left';
  const form = isLeft ? leftForm.value : rightForm.value;
  const sideLabel = isLeft ? tr('左侧数据库', 'Left DB') : tr('右侧数据库', 'Right DB');
  const errMsg = validateSideConfig(form, sideLabel);
  if (errMsg) {
    if (isLeft) leftError.value = errMsg;
    else rightError.value = errMsg;
    emit('notify', errMsg, 'error');
    return;
  }
  if (isLeft) {
    leftTablesLoading.value = true;
    leftError.value = null;
  } else {
    rightTablesLoading.value = true;
    rightError.value = null;
  }
  try {
    const list = await listLiveDbTables(buildConfig(form));
    if (isLeft) {
      leftTables.value = list;
      if (list.length > 0 && !leftSelectedTable.value.trim()) {
        leftSelectedTable.value = formatTableIdentifier(list[0]);
      }
    } else {
      rightTables.value = list;
      if (list.length > 0 && !rightSelectedTable.value.trim()) {
        const leftName = leftSelectedTable.value.trim().split('.').pop()?.toLowerCase();
        const match = leftName
          ? list.find((it) => it.name.toLowerCase() === leftName)
          : undefined;
        rightSelectedTable.value = formatTableIdentifier(match ?? list[0]);
      }
    }
    emit(
      'notify',
      sideLabel + ' · ' + tr('已加载表列表：', 'Loaded table list: ') + String(list.length),
      'success',
    );
  } catch (err) {
    const msg = String(err);
    if (isLeft) leftError.value = msg;
    else rightError.value = msg;
    emit('notify', msg, 'error');
  } finally {
    if (isLeft) leftTablesLoading.value = false;
    else rightTablesLoading.value = false;
  }
}

async function loadBothTableLists() {
  await Promise.all([runListTables('left'), runListTables('right')]);
}

function schemaItemKey(item: LiveDbSchemaDiffItem): string {
  return `${item.schema || ''}::${item.name}`;
}

function schemaStatusLabel(status: LiveDbSchemaDiffKind): string {
  if (status === 'equal') return tr('相同', 'Equal');
  if (status === 'modified') return tr('已修改', 'Modified');
  if (status === 'leftOnly') return tr('仅左侧', 'Left Only');
  return tr('仅右侧', 'Right Only');
}

async function runCompareSchemas() {
  const errL = validateSideConfig(leftForm.value, tr('左侧数据库', 'Left DB'));
  const errR = validateSideConfig(rightForm.value, tr('右侧数据库', 'Right DB'));
  if (errL || errR) {
    schemaError.value = errL ?? errR;
    emit('notify', schemaError.value!, 'error');
    return;
  }
  const seq = ++schemaSeq;
  schemaLoading.value = true;
  schemaError.value = null;
  try {
    const res = await compareLiveDbSchemas(
      buildConfig(leftForm.value),
      buildConfig(rightForm.value),
    );
    if (seq !== schemaSeq) return;
    schemaResult.value = res;
    if (res.items.length > 0) {
      const firstDiff = res.items.find((it) => it.status !== 'equal') ?? res.items[0];
      selectedItemKey.value = schemaItemKey(firstDiff);
    } else {
      selectedItemKey.value = '';
    }
    emit(
      'notify',
      tr('库结构对比完成', 'Schema comparison completed') +
        ` (${res.modifiedCount} ${tr('修改', 'modified')}, ${res.leftOnlyCount} L, ${res.rightOnlyCount} R)`,
      'success',
    );
  } catch (err) {
    if (seq !== schemaSeq) return;
    schemaResult.value = null;
    schemaError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    if (seq === schemaSeq) schemaLoading.value = false;
  }
}

const filteredSchemaItems = computed<LiveDbSchemaDiffItem[]>(() => {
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
    if (q) {
      const hay = `${item.schema}.${item.name}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });
});

const selectedSchemaItem = computed<LiveDbSchemaDiffItem | null>(() => {
  const list = filteredSchemaItems.value;
  if (list.length === 0) return null;
  return list.find((it) => schemaItemKey(it) === selectedItemKey.value) ?? list[0];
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
    emit(
      'notify',
      tr('当前方向没有需要执行的迁移 SQL', 'No migration SQL generated for this direction'),
      'info',
    );
    return;
  }
  await copyTextSafe(
    sql,
    migrationDir.value === 'lr'
      ? tr('迁移 SQL (左 → 右)', 'Migration SQL (Left → Right)')
      : tr('迁移 SQL (右 → 左)', 'Migration SQL (Right → Left)'),
  );
}

async function saveMigrationSql() {
  const sql = activeMigrationSql.value;
  if (!sql.trim() || savingSql.value) return;
  savingSql.value = true;
  try {
    const dirTag = migrationDir.value === 'lr' ? 'left-to-right' : 'right-to-left';
    const saved = await saveExportReport(
      `livedb-migration-${dirTag}-${Date.now()}.sql`,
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

const commonTablePairs = computed<Array<{ name: string; leftId: string; rightId: string }>>(() => {
  if (leftTables.value.length === 0 || rightTables.value.length === 0) return [];
  const rightByName = new Map<string, LiveDbTableInfo>();
  for (const rt of rightTables.value) {
    rightByName.set(rt.name.toLowerCase(), rt);
  }
  const out: Array<{ name: string; leftId: string; rightId: string }> = [];
  for (const lt of leftTables.value) {
    const match = rightByName.get(lt.name.toLowerCase());
    if (match) {
      out.push({
        name: lt.name,
        leftId: formatTableIdentifier(lt),
        rightId: formatTableIdentifier(match),
      });
    }
  }
  return out.slice(0, 24);
});

const selectedLeftTableMeta = computed<LiveDbTableInfo | null>(() => {
  const cur = leftSelectedTable.value.trim();
  if (!cur) return null;
  return leftTables.value.find((it) => formatTableIdentifier(it) === cur || it.name === cur) ?? null;
});

const selectedRightTableMeta = computed<LiveDbTableInfo | null>(() => {
  const cur = rightSelectedTable.value.trim();
  if (!cur) return null;
  return rightTables.value.find((it) => formatTableIdentifier(it) === cur || it.name === cur) ?? null;
});

function pickCommonPair(pair: { leftId: string; rightId: string }) {
  leftSelectedTable.value = pair.leftId;
  rightSelectedTable.value = pair.rightId;
}

async function runCompareTableData() {
  const errL = validateSideConfig(leftForm.value, tr('左侧数据库', 'Left DB'));
  const errR = validateSideConfig(rightForm.value, tr('右侧数据库', 'Right DB'));
  if (errL || errR) {
    tableDiffError.value = errL ?? errR;
    emit('notify', tableDiffError.value!, 'error');
    return;
  }
  const lTbl = leftSelectedTable.value.trim();
  const rTbl = rightSelectedTable.value.trim();
  if (!lTbl || !rTbl) {
    tableDiffError.value = tr('请选择或输入左右两侧要对比的数据表名', 'Please choose or enter both Left and Right table names');
    emit('notify', tableDiffError.value, 'error');
    return;
  }
  const seq = ++dataSeq;
  tableDiffLoading.value = true;
  tableDiffError.value = null;
  const leftCfg = buildConfig(leftForm.value);
  const rightCfg = buildConfig(rightForm.value);
  try {
    const res = await compareLiveDbTables(
      leftCfg,
      rightCfg,
      lTbl,
      rTbl,
      props.compareOptions ?? null,
    );
    if (seq !== dataSeq) return;
    emit('apply-table-result', {
      result: res,
      leftLabel: buildDisplayLabel(leftCfg, lTbl),
      rightLabel: buildDisplayLabel(rightCfg, rTbl),
      leftConfig: leftCfg,
      rightConfig: rightCfg,
      leftTable: lTbl,
      rightTable: rTbl,
    });
  } catch (err) {
    if (seq !== dataSeq) return;
    tableDiffError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    if (seq === dataSeq) tableDiffLoading.value = false;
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

watch(
  () => props.open,
  (isOpen) => {
    if (isOpen) {
      schemaError.value = null;
      tableDiffError.value = null;
    }
  },
);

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
    class="ldb-overlay"
    role="dialog"
    aria-modal="true"
    :aria-labelledby="titleId"
    data-testid="live-db-connect-modal"
    @click.self="emit('close')"
  >
    <div class="ldb-card modal-card">
      <!-- Header -->
      <div class="ldb-head">
        <Icon name="tableCompare" :size="15" />
        <strong :id="titleId">{{ tr('在线数据库连接与对比 (PostgreSQL / MySQL)', 'Live Database Connect & Diff (PostgreSQL / MySQL)') }}</strong>
        <span class="ldb-sec-badge">
          {{ tr('密码仅驻留内存', 'Password memory-only') }}
        </span>
        <div style="flex: 1" />
        <button
          type="button"
          class="btn xs"
          data-testid="btn-livedb-toggle-forms"
          @click="formsCollapsed = !formsCollapsed"
        >
          {{ formsCollapsed ? tr('展开连接配置', 'Show Connections') : tr('折叠连接配置', 'Collapse Connections') }}
        </button>
        <button
          type="button"
          class="btn xs"
          data-testid="btn-livedb-copy-lr"
          :title="tr('将左侧连接信息（不含密码）复制到右侧', 'Copy Left connection fields (excluding password) to Right')"
          @click="copyLeftConfigToRight"
        >
          {{ tr('左 → 右配置', 'Copy L → R') }}
        </button>
        <button
          type="button"
          class="btn xs ghost"
          data-testid="btn-live-db-close"
          :aria-label="t('close')"
          @click="emit('close')"
        >
          ×
        </button>
      </div>

      <!-- Scrollable Body -->
      <div class="ldb-body">
        <!-- Dual Side Connection Forms -->
        <div v-if="!formsCollapsed" class="ldb-conn-grid">
          <!-- Left DB Form -->
          <div class="ldb-side-card" data-testid="livedb-left-card">
            <div class="ldb-side-head">
              <span class="side-pill left">{{ tr('左侧数据库', 'Left DB') }}</span>
              <select
                v-model="leftForm.kind"
                class="select ldb-kind-sel"
                data-testid="select-livedb-left-kind"
                :aria-label="tr('左侧数据库引擎', 'Left DB Engine')"
                @change="onKindChange('left')"
              >
                <option value="postgres">PostgreSQL</option>
                <option value="mysql">MySQL</option>
              </select>
              <div style="flex: 1" />
              <button
                type="button"
                class="btn xs"
                data-testid="btn-livedb-left-test"
                :disabled="leftTesting"
                @click="runTestConnection('left')"
              >
                {{ leftTesting ? tr('测试中…', 'Testing…') : tr('测试连接', 'Test') }}
              </button>
              <button
                type="button"
                class="btn xs"
                data-testid="btn-livedb-left-tables"
                :disabled="leftTablesLoading"
                @click="runListTables('left')"
              >
                {{ leftTablesLoading ? tr('加载中…', 'Loading…') : tr('加载表列表', 'List Tables') }}
              </button>
            </div>
            <div class="ldb-form-grid">
              <label class="ldb-field ldb-span-2">
                <span>{{ tr('主机', 'Host') }}</span>
                <input
                  v-model="leftForm.host"
                  type="text"
                  class="input mono"
                  data-testid="input-livedb-left-host"
                  placeholder="127.0.0.1"
                />
              </label>
              <label class="ldb-field">
                <span>{{ tr('端口', 'Port') }}</span>
                <input
                  v-model="leftForm.port"
                  type="number"
                  min="1"
                  max="65535"
                  class="input mono"
                  data-testid="input-livedb-left-port"
                  :placeholder="String(defaultPortForKind(leftForm.kind))"
                />
              </label>
              <label class="ldb-field ldb-span-2">
                <span>{{ tr('数据库', 'Database') }}</span>
                <input
                  v-model="leftForm.database"
                  type="text"
                  class="input mono"
                  data-testid="input-livedb-left-database"
                  placeholder="app_prod"
                />
              </label>
              <label class="ldb-field">
                <span>Schema</span>
                <input
                  v-model="leftForm.schema"
                  type="text"
                  class="input mono"
                  data-testid="input-livedb-left-schema"
                  :placeholder="leftForm.kind === 'postgres' ? 'public' : tr('可选', 'Optional')"
                />
              </label>
              <label class="ldb-field">
                <span>{{ tr('用户名', 'Username') }}</span>
                <input
                  v-model="leftForm.username"
                  type="text"
                  class="input mono"
                  data-testid="input-livedb-left-user"
                  autocomplete="off"
                />
              </label>
              <label class="ldb-field">
                <span>{{ tr('密码', 'Password') }}</span>
                <input
                  v-model="leftForm.password"
                  type="password"
                  class="input mono"
                  data-testid="input-livedb-left-password"
                  autocomplete="new-password"
                  :placeholder="tr('仅内存保存', 'Memory-only')"
                />
              </label>
              <label class="ldb-field">
                <span>{{ tr('最大行数', 'Max Rows') }}</span>
                <input
                  v-model="leftForm.maxRows"
                  type="number"
                  min="1"
                  max="500000"
                  class="input mono"
                  data-testid="input-livedb-left-maxrows"
                  placeholder="10000"
                />
              </label>
            </div>
            <div v-if="leftStatus" class="ldb-conn-status ok mono" data-testid="livedb-left-status">
              ✓ {{ leftStatus.serverVersion }} · {{ leftStatus.database }} ({{ leftStatus.tableCount }} {{ tr('表', 'tables') }}, {{ leftStatus.latencyMs }}ms)
            </div>
            <div v-else-if="leftError" class="ldb-conn-status err" data-testid="livedb-left-error">
              ⚠ {{ leftError }}
            </div>
          </div>

          <!-- Right DB Form -->
          <div class="ldb-side-card" data-testid="livedb-right-card">
            <div class="ldb-side-head">
              <span class="side-pill right">{{ tr('右侧数据库', 'Right DB') }}</span>
              <select
                v-model="rightForm.kind"
                class="select ldb-kind-sel"
                data-testid="select-livedb-right-kind"
                :aria-label="tr('右侧数据库引擎', 'Right DB Engine')"
                @change="onKindChange('right')"
              >
                <option value="postgres">PostgreSQL</option>
                <option value="mysql">MySQL</option>
              </select>
              <div style="flex: 1" />
              <button
                type="button"
                class="btn xs"
                data-testid="btn-livedb-right-test"
                :disabled="rightTesting"
                @click="runTestConnection('right')"
              >
                {{ rightTesting ? tr('测试中…', 'Testing…') : tr('测试连接', 'Test') }}
              </button>
              <button
                type="button"
                class="btn xs"
                data-testid="btn-livedb-right-tables"
                :disabled="rightTablesLoading"
                @click="runListTables('right')"
              >
                {{ rightTablesLoading ? tr('加载中…', 'Loading…') : tr('加载表列表', 'List Tables') }}
              </button>
            </div>
            <div class="ldb-form-grid">
              <label class="ldb-field ldb-span-2">
                <span>{{ tr('主机', 'Host') }}</span>
                <input
                  v-model="rightForm.host"
                  type="text"
                  class="input mono"
                  data-testid="input-livedb-right-host"
                  placeholder="127.0.0.1"
                />
              </label>
              <label class="ldb-field">
                <span>{{ tr('端口', 'Port') }}</span>
                <input
                  v-model="rightForm.port"
                  type="number"
                  min="1"
                  max="65535"
                  class="input mono"
                  data-testid="input-livedb-right-port"
                  :placeholder="String(defaultPortForKind(rightForm.kind))"
                />
              </label>
              <label class="ldb-field ldb-span-2">
                <span>{{ tr('数据库', 'Database') }}</span>
                <input
                  v-model="rightForm.database"
                  type="text"
                  class="input mono"
                  data-testid="input-livedb-right-database"
                  placeholder="app_staging"
                />
              </label>
              <label class="ldb-field">
                <span>Schema</span>
                <input
                  v-model="rightForm.schema"
                  type="text"
                  class="input mono"
                  data-testid="input-livedb-right-schema"
                  :placeholder="rightForm.kind === 'postgres' ? 'public' : tr('可选', 'Optional')"
                />
              </label>
              <label class="ldb-field">
                <span>{{ tr('用户名', 'Username') }}</span>
                <input
                  v-model="rightForm.username"
                  type="text"
                  class="input mono"
                  data-testid="input-livedb-right-user"
                  autocomplete="off"
                />
              </label>
              <label class="ldb-field">
                <span>{{ tr('密码', 'Password') }}</span>
                <input
                  v-model="rightForm.password"
                  type="password"
                  class="input mono"
                  data-testid="input-livedb-right-password"
                  autocomplete="new-password"
                  :placeholder="tr('仅内存保存', 'Memory-only')"
                />
              </label>
              <label class="ldb-field">
                <span>{{ tr('最大行数', 'Max Rows') }}</span>
                <input
                  v-model="rightForm.maxRows"
                  type="number"
                  min="1"
                  max="500000"
                  class="input mono"
                  data-testid="input-livedb-right-maxrows"
                  placeholder="10000"
                />
              </label>
            </div>
            <div v-if="rightStatus" class="ldb-conn-status ok mono" data-testid="livedb-right-status">
              ✓ {{ rightStatus.serverVersion }} · {{ rightStatus.database }} ({{ rightStatus.tableCount }} {{ tr('表', 'tables') }}, {{ rightStatus.latencyMs }}ms)
            </div>
            <div v-else-if="rightError" class="ldb-conn-status err" data-testid="livedb-right-error">
              ⚠ {{ rightError }}
            </div>
          </div>
        </div>

        <!-- Collapsed Connection Bar Summary -->
        <div v-else class="ldb-collapsed-bar mono">
          <span>
            <span class="side-pill left">L</span>
            {{ leftForm.kind }}://{{ leftForm.host }}:{{ parsePort(leftForm.port, leftForm.kind) }}/{{ leftForm.database || '—' }}
          </span>
          <span>
            <span class="side-pill right">R</span>
            {{ rightForm.kind }}://{{ rightForm.host }}:{{ parsePort(rightForm.port, rightForm.kind) }}/{{ rightForm.database || '—' }}
          </span>
        </div>

        <!-- Result Mode Tabs -->
        <div class="ldb-tabbar" role="tablist" :aria-label="tr('在线数据库对比模式', 'Live DB Compare Mode')">
          <button
            type="button"
            role="tab"
            class="btn sm"
            :class="{ active: activeTab === 'schema' }"
            :aria-selected="activeTab === 'schema'"
            data-testid="tab-livedb-schema"
            @click="activeTab = 'schema'"
          >
            {{ tr('库结构对比', 'Schema Diff') }}
          </button>
          <button
            type="button"
            role="tab"
            class="btn sm"
            :class="{ active: activeTab === 'data' }"
            :aria-selected="activeTab === 'data'"
            data-testid="tab-livedb-data"
            @click="activeTab = 'data'"
          >
            {{ tr('表数据对比', 'Table Data Diff') }}
          </button>
          <div style="flex: 1" />
          <button
            v-if="activeTab === 'schema'"
            type="button"
            class="btn sm primary"
            data-testid="btn-livedb-compare-schemas"
            :disabled="schemaLoading"
            @click="runCompareSchemas"
          >
            <Icon name="refresh" :size="12" />
            {{ schemaLoading ? tr('对比中…', 'Comparing…') : tr('运行库结构对比', 'Compare Schemas') }}
          </button>
          <button
            v-else
            type="button"
            class="btn sm"
            data-testid="btn-livedb-load-both-tables"
            :disabled="leftTablesLoading || rightTablesLoading"
            @click="loadBothTableLists"
          >
            <Icon name="refresh" :size="12" />
            {{ tr('刷新双侧表列表', 'Refresh Both Table Lists') }}
          </button>
        </div>

        <!-- Tab 1: Schema Diff -->
        <div v-if="activeTab === 'schema'" class="ldb-schema-pane" data-testid="livedb-schema-pane">
          <div v-if="schemaError" class="ldb-empty ldb-err" data-testid="livedb-schema-error">
            {{ schemaError }}
          </div>
          <div v-else-if="schemaLoading" class="ldb-empty">
            {{ tr('正在拉取并比对双侧数据库表结构与列定义...', 'Fetching and comparing database table schemas and columns...') }}
          </div>
          <div v-else-if="!schemaResult" class="ldb-empty">
            {{ tr('填写左右数据库连接参数后，点击「运行库结构对比」查看表结构差异、列变更与双向迁移 SQL。', 'Configure Left and Right databases, then click "Compare Schemas" to inspect table deltas, column changes, and bidirectional migration SQL.') }}
          </div>
          <template v-else>
            <!-- Summary Pills -->
            <div class="ldb-summary-bar" data-testid="livedb-schema-summary">
              <span class="stat-pill green" data-testid="livedb-pill-equal">
                {{ tr('相同', 'Equal') }}: {{ schemaResult.equalCount }}
              </span>
              <span class="stat-pill amber" data-testid="livedb-pill-modified">
                {{ tr('已修改', 'Modified') }}: {{ schemaResult.modifiedCount }}
              </span>
              <span class="stat-pill purple" data-testid="livedb-pill-left-only">
                {{ tr('仅左侧', 'Left Only') }}: {{ schemaResult.leftOnlyCount }}
              </span>
              <span class="stat-pill blue" data-testid="livedb-pill-right-only">
                {{ tr('仅右侧', 'Right Only') }}: {{ schemaResult.rightOnlyCount }}
              </span>
              <span class="stat-pill">
                {{ tr('对象总数', 'Total') }}: {{ schemaResult.items.length }}
              </span>
            </div>

            <!-- Filter Bar -->
            <div class="ldb-filter-bar">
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
              <input
                v-model="searchText"
                type="text"
                class="input ldb-search-in"
                data-testid="input-livedb-schema-search"
                :placeholder="tr('筛选表名...', 'Filter table name...')"
              />
            </div>

            <!-- Split Object List + Column Deltas & Side-by-Side DDL -->
            <div class="ldb-schema-split">
              <div class="ldb-obj-list" data-testid="livedb-schema-object-list">
                <div v-if="filteredSchemaItems.length === 0" class="ldb-list-empty">
                  {{ tr('没有匹配的数据库表对象', 'No matching database table objects') }}
                </div>
                <button
                  v-for="item in filteredSchemaItems"
                  :key="schemaItemKey(item)"
                  type="button"
                  class="ldb-obj-item"
                  :class="{ active: selectedSchemaItem && schemaItemKey(selectedSchemaItem) === schemaItemKey(item) }"
                  :data-testid="`livedb-obj-${item.name}`"
                  @click="selectedItemKey = schemaItemKey(item)"
                >
                  <div class="ldb-obj-top">
                    <span class="ldb-obj-name mono" :title="item.schema ? `${item.schema}.${item.name}` : item.name">
                      {{ item.schema ? `${item.schema}.${item.name}` : item.name }}
                    </span>
                    <span class="ldb-st-pill" :class="`st-${item.status}`">
                      {{ schemaStatusLabel(item.status) }}
                    </span>
                  </div>
                  <div
                    v-if="item.addedColumns.length > 0 || item.removedColumns.length > 0 || item.modifiedColumns.length > 0"
                    class="ldb-col-deltas"
                  >
                    <span v-for="col in item.addedColumns" :key="`a-${col}`" class="ldb-col-chip added mono">+{{ col }}</span>
                    <span v-for="col in item.removedColumns" :key="`r-${col}`" class="ldb-col-chip removed mono">-{{ col }}</span>
                    <span v-for="col in item.modifiedColumns" :key="`m-${col}`" class="ldb-col-chip modified mono">~{{ col }}</span>
                  </div>
                </button>
              </div>

              <div class="ldb-obj-detail">
                <template v-if="selectedSchemaItem">
                  <div class="ldb-detail-head">
                    <strong class="mono">
                      {{ selectedSchemaItem.schema ? `${selectedSchemaItem.schema}.${selectedSchemaItem.name}` : selectedSchemaItem.name }}
                    </strong>
                    <span class="ldb-st-pill" :class="`st-${selectedSchemaItem.status}`">
                      {{ schemaStatusLabel(selectedSchemaItem.status) }}
                    </span>
                  </div>
                  <div
                    v-if="
                      selectedSchemaItem.addedColumns.length > 0 ||
                      selectedSchemaItem.removedColumns.length > 0 ||
                      selectedSchemaItem.modifiedColumns.length > 0
                    "
                    class="ldb-detail-deltas"
                  >
                    <span v-for="c in selectedSchemaItem.addedColumns" :key="`da-${c}`" class="ldb-col-chip added mono">
                      +{{ c }}
                    </span>
                    <span v-for="c in selectedSchemaItem.removedColumns" :key="`dr-${c}`" class="ldb-col-chip removed mono">
                      -{{ c }}
                    </span>
                    <span v-for="c in selectedSchemaItem.modifiedColumns" :key="`dm-${c}`" class="ldb-col-chip modified mono">
                      ~{{ c }}
                    </span>
                  </div>
                  <div class="ldb-ddl-grid" data-testid="livedb-ddl-preview">
                    <div class="ldb-ddl-box">
                      <div class="ldb-ddl-head">
                        <span class="side-pill left">{{ tr('左侧 DDL', 'Left DDL') }}</span>
                        <button
                          v-if="selectedSchemaItem.leftDdl"
                          type="button"
                          class="btn xs ghost"
                          @click="copyTextSafe(selectedSchemaItem.leftDdl, selectedSchemaItem.name + ' (L)')"
                        >
                          <Icon name="copy" :size="11" /> {{ tr('复制', 'Copy') }}
                        </button>
                      </div>
                      <pre class="ldb-sql-pre selectable mono">{{ selectedSchemaItem.leftDdl || tr('（左侧不存在此表）', '(Table not present on Left)') }}</pre>
                    </div>
                    <div class="ldb-ddl-box">
                      <div class="ldb-ddl-head">
                        <span class="side-pill right">{{ tr('右侧 DDL', 'Right DDL') }}</span>
                        <button
                          v-if="selectedSchemaItem.rightDdl"
                          type="button"
                          class="btn xs ghost"
                          @click="copyTextSafe(selectedSchemaItem.rightDdl, selectedSchemaItem.name + ' (R)')"
                        >
                          <Icon name="copy" :size="11" /> {{ tr('复制', 'Copy') }}
                        </button>
                      </div>
                      <pre class="ldb-sql-pre selectable mono">{{ selectedSchemaItem.rightDdl || tr('（右侧不存在此表）', '(Table not present on Right)') }}</pre>
                    </div>
                  </div>
                </template>
                <div v-else class="ldb-empty">
                  {{ tr('请在左侧列表选择一个表查看详细 DDL 与列变更', 'Select a table on the left to inspect DDL and column deltas') }}
                </div>
              </div>
            </div>

            <!-- Bidirectional Migration SQL Panel -->
            <div class="ldb-migration-card" data-testid="livedb-migration-pane">
              <div class="ldb-mig-toolbar">
                <strong>{{ tr('双向迁移 SQL', 'Migration SQL') }}</strong>
                <div class="ldb-mig-dir-group" role="tablist" :aria-label="tr('迁移方向', 'Migration Direction')">
                  <button
                    type="button"
                    role="tab"
                    class="btn xs"
                    :class="{ active: migrationDir === 'lr' }"
                    :aria-selected="migrationDir === 'lr'"
                    data-testid="btn-livedb-mig-lr"
                    @click="migrationDir = 'lr'"
                  >
                    {{ tr('左 → 右 (Left → Right)', 'Left → Right') }}
                  </button>
                  <button
                    type="button"
                    role="tab"
                    class="btn xs"
                    :class="{ active: migrationDir === 'rl' }"
                    :aria-selected="migrationDir === 'rl'"
                    data-testid="btn-livedb-mig-rl"
                    @click="migrationDir = 'rl'"
                  >
                    {{ tr('右 → 左 (Right → Left)', 'Right → Left') }}
                  </button>
                </div>
                <div style="flex: 1" />
                <button
                  type="button"
                  class="btn xs"
                  data-testid="btn-livedb-mig-copy"
                  :disabled="!activeMigrationSql.trim()"
                  @click="copyMigrationSql"
                >
                  <Icon name="copy" :size="11" /> {{ tr('复制 SQL', 'Copy SQL') }}
                </button>
                <button
                  type="button"
                  class="btn xs primary"
                  data-testid="btn-livedb-mig-save"
                  :disabled="!activeMigrationSql.trim() || savingSql"
                  @click="saveMigrationSql"
                >
                  <Icon name="save" :size="11" /> {{ tr('保存 .sql', 'Save .sql') }}
                </button>
              </div>
              <pre
                class="ldb-mig-pre selectable mono"
                data-testid="livedb-migration-sql-code"
              >{{ activeMigrationSql.trim() || tr('-- 两个数据库结构一致，无需执行迁移 SQL。', '-- Database schemas match; no migration SQL needed.') }}</pre>
            </div>
          </template>
        </div>

        <!-- Tab 2: Table Data Diff -->
        <div v-else class="ldb-data-pane" data-testid="livedb-data-pane">
          <div class="ldb-table-pick-grid">
            <div class="ldb-table-pick-card">
              <div class="ldb-pick-head">
                <span class="side-pill left">{{ tr('左侧数据表', 'Left Table') }}</span>
                <span v-if="leftTables.length > 0" class="stat-pill">{{ leftTables.length }} {{ tr('张表', 'tables') }}</span>
              </div>
              <select
                v-if="leftTables.length > 0"
                v-model="leftSelectedTable"
                class="select mono"
                data-testid="select-livedb-left-table"
                :aria-label="tr('选择左侧数据表', 'Select Left Table')"
              >
                <option value="">{{ tr('-- 请选择数据表 --', '-- Select table --') }}</option>
                <option
                  v-for="tbl in leftTables"
                  :key="`lt-${formatTableIdentifier(tbl)}`"
                  :value="formatTableIdentifier(tbl)"
                >
                  {{ formatTableIdentifier(tbl) }} (~{{ tbl.rowEstimate.toLocaleString() }} rows, {{ tbl.columns.length }} cols)
                </option>
              </select>
              <input
                v-model="leftSelectedTable"
                type="text"
                class="input mono"
                data-testid="input-livedb-left-table"
                :placeholder="tr('例如 public.users 或 users', 'e.g. public.users or users')"
              />
              <div v-if="selectedLeftTableMeta" class="ldb-col-preview">
                <span
                  v-for="col in selectedLeftTableMeta.columns.slice(0, 12)"
                  :key="`lc-${col.name}`"
                  class="ldb-col-tag mono"
                  :class="{ pk: col.isPrimaryKey }"
                  :title="`${col.name}: ${col.dataType}`"
                >
                  {{ col.isPrimaryKey ? '🔑 ' : '' }}{{ col.name }}
                </span>
                <span v-if="selectedLeftTableMeta.columns.length > 12" class="ldb-col-more">
                  +{{ selectedLeftTableMeta.columns.length - 12 }}
                </span>
              </div>
            </div>

            <div class="ldb-table-pick-card">
              <div class="ldb-pick-head">
                <span class="side-pill right">{{ tr('右侧数据表', 'Right Table') }}</span>
                <span v-if="rightTables.length > 0" class="stat-pill">{{ rightTables.length }} {{ tr('张表', 'tables') }}</span>
              </div>
              <select
                v-if="rightTables.length > 0"
                v-model="rightSelectedTable"
                class="select mono"
                data-testid="select-livedb-right-table"
                :aria-label="tr('选择右侧数据表', 'Select Right Table')"
              >
                <option value="">{{ tr('-- 请选择数据表 --', '-- Select table --') }}</option>
                <option
                  v-for="tbl in rightTables"
                  :key="`rt-${formatTableIdentifier(tbl)}`"
                  :value="formatTableIdentifier(tbl)"
                >
                  {{ formatTableIdentifier(tbl) }} (~{{ tbl.rowEstimate.toLocaleString() }} rows, {{ tbl.columns.length }} cols)
                </option>
              </select>
              <input
                v-model="rightSelectedTable"
                type="text"
                class="input mono"
                data-testid="input-livedb-right-table"
                :placeholder="tr('例如 public.users 或 users', 'e.g. public.users or users')"
              />
              <div v-if="selectedRightTableMeta" class="ldb-col-preview">
                <span
                  v-for="col in selectedRightTableMeta.columns.slice(0, 12)"
                  :key="`rc-${col.name}`"
                  class="ldb-col-tag mono"
                  :class="{ pk: col.isPrimaryKey }"
                  :title="`${col.name}: ${col.dataType}`"
                >
                  {{ col.isPrimaryKey ? '🔑 ' : '' }}{{ col.name }}
                </span>
                <span v-if="selectedRightTableMeta.columns.length > 12" class="ldb-col-more">
                  +{{ selectedRightTableMeta.columns.length - 12 }}
                </span>
              </div>
            </div>
          </div>

          <div v-if="commonTablePairs.length > 0" class="ldb-common-pairs">
            <span class="ldb-common-lbl">{{ tr('同名表快捷匹配', 'Quick Match Common Tables') }}:</span>
            <button
              v-for="pair in commonTablePairs"
              :key="`cp-${pair.name}`"
              type="button"
              class="btn xs mono"
              :class="{ active: leftSelectedTable === pair.leftId && rightSelectedTable === pair.rightId }"
              @click="pickCommonPair(pair)"
            >
              {{ pair.name }}
            </button>
          </div>

          <div v-if="tableDiffError" class="ldb-conn-status err" data-testid="livedb-table-error">
            ⚠ {{ tableDiffError }}
          </div>

          <div class="ldb-data-actions">
            <span class="ldb-data-hint">
              {{ tr('对比结果将直接载入完整表格视图，支持差异筛选、数值列汇总、分组透视与 CSV/HTML 导出。', 'Results load straight into the full Table Compare grid with filters, numeric summaries, Group-By pivot, and CSV/HTML exports.') }}
            </span>
            <button
              type="button"
              class="btn primary"
              data-testid="btn-livedb-compare-tables"
              :disabled="tableDiffLoading || !leftSelectedTable.trim() || !rightSelectedTable.trim()"
              @click="runCompareTableData"
            >
              <Icon name="tableCompare" :size="13" />
              {{ tableDiffLoading ? tr('正在拉取表数据对比…', 'Comparing Live Tables…') : tr('对比表数据并载入网格', 'Compare Table Data') }}
            </button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.ldb-overlay {
  position: fixed;
  inset: 0;
  z-index: 1200;
  background: rgba(15, 23, 42, 0.56);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
  overscroll-behavior: contain;
}
.ldb-card {
  width: min(960px, 96vw);
  max-width: 960px;
  max-height: 86vh;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  overscroll-behavior: contain;
}
.ldb-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.ldb-sec-badge {
  font-size: 10.5px;
  font-weight: 600;
  padding: 1px 7px;
  border-radius: 10px;
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.ldb-body {
  flex: 1;
  min-height: 0;
  overflow: auto;
  display: flex;
  flex-direction: column;
  overscroll-behavior: contain;
}
.ldb-conn-grid {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
  padding: 10px 14px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
}
@media (max-width: 780px) {
  .ldb-conn-grid {
    grid-template-columns: 1fr;
  }
}
.ldb-side-card {
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-panel);
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.ldb-side-head {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.ldb-kind-sel {
  height: 24px;
  font-size: 11.5px;
  padding: 0 6px;
}
.ldb-form-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 6px;
}
.ldb-field {
  display: flex;
  flex-direction: column;
  gap: 2px;
  font-size: 11px;
  color: var(--text-secondary);
}
.ldb-field .input {
  height: 26px;
  font-size: 11.5px;
  padding: 0 7px;
}
.ldb-span-2 {
  grid-column: span 2;
}
.ldb-conn-status {
  font-size: 11px;
  padding: 4px 8px;
  border-radius: 5px;
  word-break: break-word;
}
.ldb-conn-status.ok {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.ldb-conn-status.err {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.ldb-collapsed-bar {
  display: flex;
  align-items: center;
  gap: 14px;
  padding: 6px 14px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  color: var(--text-secondary);
  flex-wrap: wrap;
}
.ldb-tabbar {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 7px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.ldb-schema-pane {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
}
.ldb-empty {
  padding: 26px 18px;
  text-align: center;
  color: var(--text-secondary);
  font-size: 12.5px;
}
.ldb-err {
  color: var(--diff-red);
}
.ldb-summary-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 7px 14px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  flex-wrap: wrap;
}
.ldb-filter-bar {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 6px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.ldb-search-in {
  margin-inline-start: auto;
  width: 190px;
  height: 24px;
  font-size: 11.5px;
  padding: 0 8px;
}
.ldb-schema-split {
  display: grid;
  grid-template-columns: minmax(220px, 280px) minmax(0, 1fr);
  min-height: 210px;
  max-height: 300px;
  border-bottom: 1px solid var(--border);
}
@media (max-width: 720px) {
  .ldb-schema-split {
    grid-template-columns: 1fr;
    max-height: none;
  }
}
.ldb-obj-list {
  border-inline-end: 1px solid var(--border);
  overflow: auto;
  background: var(--bg-surface);
  padding: 6px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.ldb-list-empty {
  padding: 16px 8px;
  text-align: center;
  color: var(--text-muted);
  font-size: 12px;
}
.ldb-obj-item {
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
.ldb-obj-item:hover {
  border-color: var(--accent);
}
.ldb-obj-item.active {
  border-color: var(--accent);
  background: var(--accent-soft);
}
.ldb-obj-top {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.ldb-obj-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
  font-weight: 600;
}
.ldb-st-pill {
  flex: none;
  font-size: 10px;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 9px;
}
.ldb-st-pill.st-equal {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.ldb-st-pill.st-modified {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.ldb-st-pill.st-leftOnly {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.ldb-st-pill.st-rightOnly {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.ldb-col-deltas,
.ldb-detail-deltas {
  display: flex;
  flex-wrap: wrap;
  gap: 3px;
}
.ldb-col-chip {
  font-size: 10.5px;
  font-weight: 600;
  padding: 0 5px;
  border-radius: 4px;
}
.ldb-col-chip.added {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.ldb-col-chip.removed {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.ldb-col-chip.modified {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.ldb-obj-detail {
  min-width: 0;
  overflow: auto;
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.ldb-detail-head {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12.5px;
}
.ldb-ddl-grid {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 8px;
  flex: 1;
  min-height: 0;
}
@media (max-width: 720px) {
  .ldb-ddl-grid {
    grid-template-columns: 1fr;
  }
}
.ldb-ddl-box {
  border: 1px solid var(--border);
  border-radius: 6px;
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  min-height: 110px;
}
.ldb-ddl-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 4px 8px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
}
.ldb-sql-pre {
  margin: 0;
  padding: 8px;
  font-size: 11px;
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-word;
  overflow: auto;
  flex: 1;
  color: var(--text-primary);
}
.ldb-migration-card {
  display: flex;
  flex-direction: column;
  background: var(--bg-surface);
}
.ldb-mig-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 7px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 12px;
  flex-wrap: wrap;
}
.ldb-mig-dir-group {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.ldb-mig-pre {
  margin: 0;
  padding: 10px 14px;
  font-size: 11.5px;
  line-height: 1.5;
  max-height: 200px;
  overflow: auto;
  white-space: pre-wrap;
  word-break: break-word;
  background: var(--bg-panel);
  color: var(--text-primary);
}

/* Tab 2: Table Data Diff */
.ldb-data-pane {
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.ldb-table-pick-grid {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
}
@media (max-width: 720px) {
  .ldb-table-pick-grid {
    grid-template-columns: 1fr;
  }
}
.ldb-table-pick-card {
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-surface);
  padding: 10px;
  display: flex;
  flex-direction: column;
  gap: 7px;
}
.ldb-pick-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.ldb-col-preview {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
}
.ldb-col-tag {
  font-size: 10.5px;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
  color: var(--text-secondary);
}
.ldb-col-tag.pk {
  border-color: var(--accent);
  color: var(--accent-text);
  font-weight: 600;
}
.ldb-col-more {
  font-size: 10.5px;
  color: var(--text-muted);
  padding: 1px 4px;
}
.ldb-common-pairs {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 5px;
  padding: 8px 10px;
  border-radius: 7px;
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
}
.ldb-common-lbl {
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-secondary);
  margin-inline-end: 4px;
}
.ldb-data-actions {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  padding-top: 4px;
}
.ldb-data-hint {
  font-size: 11.5px;
  color: var(--text-muted);
  flex: 1;
  min-width: 200px;
}
</style>
