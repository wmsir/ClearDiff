<script setup lang="ts">
import { computed, ref, shallowRef, watch } from 'vue';
import Icon from '../Icon.vue';
import { formatLocaleDateTime, t, tr } from '../../i18n';
import {
  checkoutFloatingSeat,
  getAuditLog,
  getSeatLeaseStatus,
  heartbeatFloatingSeat,
  isTauriRuntime,
  releaseFloatingSeat,
  saveExportReport,
  setEnterpriseOfflinePolicy,
  syncSignedCrl,
  verifyAuditLog,
} from '../../api/ipc';
import type {
  AuditLogEntry,
  EffectivePolicyDto,
  SeatLeaseState,
  SignedCrlPayload,
} from '../../api/types';
import { formatUserError } from '../../utils/errors';

const OFFLINE_POLICY_DRAFT_KEY = 'cleardiff.enterpriseOfflinePolicyDraft.v1';

interface OfflineEnterprisePolicyDraft {
  organizationName: string;
  disableTelemetry: boolean;
  disableAutoUpdate: boolean;
  disablePermanentDelete: boolean;
  disableCloudDrives: boolean;
  maxFileSizeMb: number;
  floatingLicenseServerUrl: string;
  lockedFields: string[];
}

const LOCKABLE_POLICY_FIELDS = computed<Array<{ id: string; label: string }>>(() => [
  { id: 'checkUpdates', label: tr('锁定更新检查', 'Lock update checks') },
  { id: 'permanentDelete', label: tr('锁定永久删除开关', 'Lock permanent delete') },
  { id: 'enableAuditLog', label: tr('锁定审计日志', 'Lock audit log') },
  { id: 'maxTextFileMb', label: tr('锁定单文件上限', 'Lock max file size') },
  { id: 'floatingLicenseUrl', label: tr('锁定浮动授权地址', 'Lock floating server URL') },
  { id: 'disableCloudDrives', label: tr('锁定云盘禁用', 'Lock cloud drive block') },
  { id: 'disableOcr', label: tr('锁定 OCR 禁用', 'Lock OCR block') },
]);

const props = withDefaults(
  defineProps<{
    mode?: 'all' | 'seats' | 'policy';
    active?: boolean;
    isHarmony?: boolean;
    isMacAppStore?: boolean;
    enterprisePolicy?: EffectivePolicyDto | null;
    floatingSeatLease?: SeatLeaseState | null;
  }>(),
  {
    mode: 'all',
    active: true,
    isHarmony: false,
    isMacAppStore: false,
    enterprisePolicy: null,
    floatingSeatLease: null,
  },
);

const emit = defineEmits<{
  (e: 'seat-lease-updated', lease: SeatLeaseState | null): void;
  (e: 'offline-policy-changed', disabled: boolean): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const showSeatsSection = computed(
  () => (props.mode === 'all' || props.mode === 'seats') && !props.isMacAppStore && !props.isHarmony,
);
const showPolicyEditor = computed(
  () => (props.mode === 'all' || props.mode === 'policy') && !props.isMacAppStore && !props.isHarmony,
);
const showAuditSection = computed(
  () => (props.mode === 'all' || props.mode === 'policy') && !props.isHarmony && isTauriRuntime(),
);

// --- Floating Seats & Signed CRL State ---
const seatServerUrl = ref('');
const seatLease = shallowRef<SeatLeaseState | null>(null);
const seatBusy = ref(false);
const crlBusy = ref(false);
const lastCrl = shallowRef<SignedCrlPayload | null>(null);
const localOfflinePolicyApplied = ref<boolean | null>(null);

const isEnterpriseOfflineBlocked = computed(() =>
  localOfflinePolicyApplied.value !== null
    ? localOfflinePolicyApplied.value
    : Boolean(props.enterprisePolicy?.disableUpdateChecks),
);

const seatHeartbeatBadge = computed<{ label: string; cls: string }>(() => {
  const lease = seatLease.value;
  if (!lease) {
    return { label: tr('未签出浮动席位', 'No Active Lease'), cls: '' };
  }
  const remainingMs = lease.expiresAt - Date.now();
  if (remainingMs <= 0) {
    return { label: tr('租约已过期', 'Lease Expired'), cls: 'amber' };
  }
  if (remainingMs < 5 * 60 * 1000) {
    return { label: tr('租约即将过期', 'Expiring Soon'), cls: 'amber' };
  }
  return { label: tr('心跳正常', 'Heartbeat Active'), cls: 'green' };
});

watch(
  () => props.floatingSeatLease,
  (next) => {
    if (next !== undefined) {
      seatLease.value = next;
    }
  },
  { immediate: true },
);

watch(
  [() => props.active, showSeatsSection, () => props.enterprisePolicy?.floatingLicenseUrl],
  ([isAct, visible, policyUrl]) => {
    if (!isAct || !visible) return;
    seatServerUrl.value = policyUrl || seatServerUrl.value || '';
    void getSeatLeaseStatus()
      .then((st) => {
        seatLease.value = st ?? null;
        emit('seat-lease-updated', st ?? null);
      })
      .catch(() => {
        seatLease.value = null;
      });
  },
  { immediate: true },
);

async function handleCheckoutSeat() {
  if (seatBusy.value || isEnterpriseOfflineBlocked.value || props.isHarmony || props.isMacAppStore) return;
  seatBusy.value = true;
  try {
    const res = await checkoutFloatingSeat(seatServerUrl.value.trim() || null, 'floating');
    seatLease.value = res;
    emit('seat-lease-updated', res);
    emit(
      'notify',
      t('license.enterprise.seatStatus', { used: res.seatsUsed, total: res.seatsTotal }),
      'success',
    );
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    seatBusy.value = false;
  }
}

async function handleRenewSeat() {
  if (seatBusy.value || isEnterpriseOfflineBlocked.value || props.isHarmony || props.isMacAppStore) return;
  seatBusy.value = true;
  try {
    const res = await heartbeatFloatingSeat(seatServerUrl.value.trim() || null);
    seatLease.value = res;
    emit('seat-lease-updated', res);
    emit(
      'notify',
      `${tr('浮动席位租约续租成功', 'Floating seat lease renewed')} (${res.seatsUsed}/${res.seatsTotal})`,
      'success',
    );
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    seatBusy.value = false;
  }
}

async function handleReleaseSeat() {
  if (seatBusy.value || isEnterpriseOfflineBlocked.value || props.isHarmony || props.isMacAppStore) return;
  seatBusy.value = true;
  try {
    await releaseFloatingSeat(seatServerUrl.value.trim() || null);
    seatLease.value = null;
    emit('seat-lease-updated', null);
    emit('notify', t('license.enterprise.releaseSeat'), 'info');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    seatBusy.value = false;
  }
}

async function handleSyncSignedCrl() {
  if (crlBusy.value || isEnterpriseOfflineBlocked.value || props.isHarmony || props.isMacAppStore) return;
  crlBusy.value = true;
  try {
    const res = await syncSignedCrl(seatServerUrl.value.trim() || null);
    lastCrl.value = res;
    emit('notify', `${t('license.enterprise.syncCrl')} (v${res.version})`, 'success');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    crlBusy.value = false;
  }
}

// --- Offline Enterprise Policy Configurator State ---
function buildPolicyDraftFromEffective(pol?: EffectivePolicyDto | null): OfflineEnterprisePolicyDraft {
  return {
    organizationName: pol?.organizationName || '',
    disableTelemetry: Boolean(pol?.disableUpdateChecks),
    disableAutoUpdate: Boolean(pol?.disableUpdateChecks),
    disablePermanentDelete: Boolean(pol?.disablePermanentDelete),
    disableCloudDrives: Boolean(pol?.disableCloudDrives),
    maxFileSizeMb: pol?.maxTextFileMb && pol.maxTextFileMb >= 16 ? pol.maxTextFileMb : 64,
    floatingLicenseServerUrl: pol?.floatingLicenseUrl || '',
    lockedFields: Array.isArray(pol?.lockedFields) ? [...pol.lockedFields] : [],
  };
}

function loadInitialPolicyDraft(): OfflineEnterprisePolicyDraft {
  const base = buildPolicyDraftFromEffective(props.enterprisePolicy);
  try {
    const raw = localStorage.getItem(OFFLINE_POLICY_DRAFT_KEY);
    if (!raw) return base;
    const parsed = JSON.parse(raw) as Partial<OfflineEnterprisePolicyDraft>;
    if (!parsed || typeof parsed !== 'object') return base;
    return {
      organizationName:
        typeof parsed.organizationName === 'string' ? parsed.organizationName : base.organizationName,
      disableTelemetry:
        typeof parsed.disableTelemetry === 'boolean' ? parsed.disableTelemetry : base.disableTelemetry,
      disableAutoUpdate:
        typeof parsed.disableAutoUpdate === 'boolean' ? parsed.disableAutoUpdate : base.disableAutoUpdate,
      disablePermanentDelete:
        typeof parsed.disablePermanentDelete === 'boolean'
          ? parsed.disablePermanentDelete
          : base.disablePermanentDelete,
      disableCloudDrives:
        typeof parsed.disableCloudDrives === 'boolean' ? parsed.disableCloudDrives : base.disableCloudDrives,
      maxFileSizeMb:
        typeof parsed.maxFileSizeMb === 'number' && Number.isFinite(parsed.maxFileSizeMb)
          ? Math.min(512, Math.max(16, Math.round(parsed.maxFileSizeMb)))
          : base.maxFileSizeMb,
      floatingLicenseServerUrl:
        typeof parsed.floatingLicenseServerUrl === 'string'
          ? parsed.floatingLicenseServerUrl
          : base.floatingLicenseServerUrl,
      lockedFields: Array.isArray(parsed.lockedFields)
        ? parsed.lockedFields.filter((f): f is string => typeof f === 'string')
        : base.lockedFields,
    };
  } catch {
    return base;
  }
}

const policyDraft = ref<OfflineEnterprisePolicyDraft>(loadInitialPolicyDraft());
const policyUrlError = ref('');
const policySavedStatus = ref('');

watch(
  () => props.enterprisePolicy,
  (next) => {
    if (!next) return;
    try {
      if (localStorage.getItem(OFFLINE_POLICY_DRAFT_KEY)) return;
    } catch {
      // ignore
    }
    policyDraft.value = buildPolicyDraftFromEffective(next);
  },
);

function toggleLockedField(fieldId: string, checked: boolean) {
  const next = new Set(policyDraft.value.lockedFields);
  if (checked) next.add(fieldId);
  else next.delete(fieldId);
  policyDraft.value.lockedFields = [...next];
}

function validatePolicyUrl(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed) {
    policyUrlError.value = '';
    return true;
  }
  if (!/^https?:\/\/[^\s]+$/i.test(trimmed)) {
    policyUrlError.value = tr(
      '浮动授权服务器地址必须以 https:// 或 http:// 开头且不含空格',
      'Floating license server URL must start with https:// or http:// and contain no spaces',
    );
    return false;
  }
  policyUrlError.value = '';
  return true;
}

function buildExportablePolicyPayload() {
  const clampedMaxMb = Math.min(512, Math.max(16, Math.round(Number(policyDraft.value.maxFileSizeMb) || 64)));
  const org = policyDraft.value.organizationName.trim();
  const serverUrl = policyDraft.value.floatingLicenseServerUrl.trim().replace(/\/+$/, '');
  const offlineLock = Boolean(policyDraft.value.disableAutoUpdate);

  return {
    ...(org ? { organizationName: org } : {}),
    disableTelemetry: Boolean(policyDraft.value.disableTelemetry),
    disableAutoUpdate: offlineLock,
    disableUpdateChecks: offlineLock,
    disablePermanentDelete: Boolean(policyDraft.value.disablePermanentDelete),
    disableCloudDrives: Boolean(policyDraft.value.disableCloudDrives),
    maxFileSizeMb: clampedMaxMb,
    maxTextFileMb: clampedMaxMb,
    ...(serverUrl
      ? {
          floatingLicenseServerUrl: serverUrl,
          floatingLicenseUrl: serverUrl,
        }
      : {}),
    lockedFields: [...policyDraft.value.lockedFields],
  };
}

function handleSaveOfflinePolicy() {
  if (!validatePolicyUrl(policyDraft.value.floatingLicenseServerUrl)) {
    emit('notify', policyUrlError.value, 'error');
    return;
  }
  policyDraft.value.maxFileSizeMb = Math.min(
    512,
    Math.max(16, Math.round(Number(policyDraft.value.maxFileSizeMb) || 64)),
  );
  const offlineDisabled = Boolean(policyDraft.value.disableAutoUpdate);
  setEnterpriseOfflinePolicy(offlineDisabled);
  localOfflinePolicyApplied.value = offlineDisabled;
  emit('offline-policy-changed', offlineDisabled);
  try {
    localStorage.setItem(OFFLINE_POLICY_DRAFT_KEY, JSON.stringify(policyDraft.value));
  } catch {
    // ignore storage quota errors
  }
  policySavedStatus.value = tr('企业离线策略已应用', 'Offline enterprise policy applied');
  emit('notify', policySavedStatus.value, 'success');
}

async function handleExportPolicyJson() {
  if (!validatePolicyUrl(policyDraft.value.floatingLicenseServerUrl)) {
    emit('notify', policyUrlError.value, 'error');
    return;
  }
  try {
    const payload = buildExportablePolicyPayload();
    const jsonText = JSON.stringify(payload, null, 2);
    const saved = await saveExportReport('policy.json', jsonText, 'JSON', ['json']);
    if (saved) {
      emit(
        'notify',
        `${tr('已导出企业策略文件', 'Exported enterprise policy file')}: ${saved}`,
        'success',
      );
    }
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

function handleResetPolicyDraft() {
  try {
    localStorage.removeItem(OFFLINE_POLICY_DRAFT_KEY);
  } catch {
    // ignore
  }
  policyDraft.value = buildPolicyDraftFromEffective(props.enterprisePolicy);
  policyUrlError.value = '';
  policySavedStatus.value = '';
  const offlineDisabled = Boolean(props.enterprisePolicy?.disableUpdateChecks);
  setEnterpriseOfflinePolicy(offlineDisabled);
  localOfflinePolicyApplied.value = null;
  emit('offline-policy-changed', offlineDisabled);
}

// --- Audit Log Viewer State ---
const auditBusy = ref(false);
const auditEntries = shallowRef<AuditLogEntry[]>([]);
const auditLoading = ref(false);
const auditLimit = ref<number>(100);
const auditSearch = ref('');

const filteredAuditEntries = computed<AuditLogEntry[]>(() => {
  const q = auditSearch.value.trim().toLowerCase();
  if (!q) return auditEntries.value;
  return auditEntries.value.filter((entry) => {
    const hay = [
      entry.timestamp,
      entry.action,
      entry.outcome,
      entry.detail,
      ...(entry.targets ?? []),
      entry.entryHash,
    ]
      .join('\n')
      .toLowerCase();
    return hay.includes(q);
  });
});

function auditOutcomeClass(outcome: string): string {
  const o = (outcome || '').toLowerCase();
  if (o.includes('ok') || o.includes('success') || o.includes('allow')) return 'green';
  if (o.includes('err') || o.includes('fail') || o.includes('deny') || o.includes('block')) return 'red';
  return 'amber';
}

async function refreshAuditLog() {
  if (!isTauriRuntime() || props.isHarmony) return;
  auditLoading.value = true;
  try {
    const rows = await getAuditLog(auditLimit.value);
    auditEntries.value = Array.isArray(rows) ? rows : [];
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    auditLoading.value = false;
  }
}

async function handleVerifyAuditLog() {
  if (auditBusy.value) return;
  auditBusy.value = true;
  try {
    const rep = await verifyAuditLog();
    if (!rep) return;
    if (rep.intact) {
      emit('notify', t('prefAuditVerifyOk', { count: rep.totalEntries }), 'success');
    } else {
      emit('notify', t('prefAuditVerifyBroken', { seq: rep.brokenAtSeq ?? 0 }), 'error');
    }
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    auditBusy.value = false;
  }
}

watch(
  [() => props.active, showAuditSection],
  ([isAct, visible]) => {
    if (isAct && visible) {
      void refreshAuditLog();
    }
  },
  { immediate: true },
);

watch(auditLimit, () => {
  if (props.active && showAuditSection.value) {
    void refreshAuditLog();
  }
});
</script>

<template>
  <!-- Enterprise Floating Seats & Signed CRL Panel -->
  <div
    v-if="showSeatsSection"
    class="pref-shell-card pref-wizard-card"
    data-testid="enterprise-seat-panel"
    style="margin-bottom: 10px"
  >
    <div class="pref-shell-title" style="justify-content: space-between; flex-wrap: wrap">
      <span>{{ t('license.enterprise.seatsTitle') }}</span>
      <div style="display: flex; align-items: center; gap: 6px; flex-wrap: wrap">
        <span
          class="stat-pill"
          :class="seatHeartbeatBadge.cls"
          data-testid="enterprise-heartbeat-badge"
        >
          {{ seatHeartbeatBadge.label }}
        </span>
        <span v-if="seatLease" class="stat-pill green" data-testid="enterprise-seat-status">
          {{ t('license.enterprise.seatStatus', { used: seatLease.seatsUsed, total: seatLease.seatsTotal }) }}
        </span>
      </div>
    </div>
    <div v-if="seatLease" class="form-meta mono" style="margin-top: 2px">
      <div>
        {{ tr('上次心跳', 'Last Heartbeat') }}: {{ formatLocaleDateTime(seatLease.lastHeartbeatAt) }} ·
        {{ tr('租约到期', 'Lease Expires') }}: {{ formatLocaleDateTime(seatLease.expiresAt) }}
      </div>
    </div>
    <div
      v-if="isEnterpriseOfflineBlocked"
      class="pref-shell-desc"
      data-testid="enterprise-offline-blocked"
    >
      {{ t('license.enterprise.offlineBlocked') }}
    </div>
    <label class="form-row">
      <span>{{ t('license.enterprise.serverUrl') }}</span>
      <input
        v-model="seatServerUrl"
        data-testid="input-seat-server-url"
        class="input mono"
        autocorrect="off"
        autocapitalize="none"
        spellcheck="false"
        placeholder="https://license.example.com"
        :disabled="isEnterpriseOfflineBlocked || Boolean(enterprisePolicy?.floatingLicenseUrl)"
      />
    </label>
    <div class="about-links-row" style="margin-top: 2px">
      <button
        type="button"
        class="btn sm primary"
        data-testid="btn-seat-checkout"
        :disabled="seatBusy || isEnterpriseOfflineBlocked"
        @click="handleCheckoutSeat"
      >
        {{ t('license.enterprise.checkoutSeat') }}
      </button>
      <button
        type="button"
        class="btn sm"
        data-testid="btn-seat-renew"
        :disabled="seatBusy || !seatLease || isEnterpriseOfflineBlocked"
        @click="handleRenewSeat"
      >
        {{ tr('立即续租心跳', 'Renew Lease') }}
      </button>
      <button
        type="button"
        class="btn sm"
        data-testid="btn-seat-release"
        :disabled="seatBusy || !seatLease || isEnterpriseOfflineBlocked"
        @click="handleReleaseSeat"
      >
        {{ t('license.enterprise.releaseSeat') }}
      </button>
      <button
        type="button"
        class="btn sm"
        data-testid="btn-sync-crl"
        :disabled="crlBusy || isEnterpriseOfflineBlocked"
        @click="handleSyncSignedCrl"
      >
        {{ t('license.enterprise.syncCrl') }}
      </button>
      <span v-if="lastCrl" class="stat-pill mono">v{{ lastCrl.version }}</span>
    </div>
  </div>

  <!-- Audit Log Viewer Table (Desktop only) -->
  <div
    v-if="showAuditSection"
    class="pref-shell-card pref-wizard-card"
    data-testid="audit-log-viewer"
  >
    <div class="pref-wizard-head">
      <div class="pref-shell-info">
        <div class="pref-shell-title">
          <span>{{ tr('审计日志记录', 'Audit Log Records') }}</span>
          <span class="stat-pill">{{ filteredAuditEntries.length }}</span>
        </div>
        <div class="pref-shell-desc">
          {{
            tr(
              '按倒序查看本机防篡改操作审计记录，包含时间戳、操作类型、目标路径、结果与哈希链前缀。',
              'Inspect tamper-evident local operation audit records with timestamp, action, target paths, outcome, and hash prefix.',
            )
          }}
        </div>
      </div>
      <div style="display: flex; gap: 6px; align-items: center; flex-wrap: wrap">
        <input
          v-model="auditSearch"
          class="input"
          style="width: 165px"
          data-testid="audit-log-search"
          autocorrect="off"
          autocapitalize="none"
          spellcheck="false"
          :placeholder="tr('搜索操作、路径或结果...', 'Filter action, path, outcome...')"
        />
        <select
          v-model.number="auditLimit"
          class="select"
          style="width: 76px"
          data-testid="audit-log-limit"
          :aria-label="tr('显示条数', 'Row Limit')"
        >
          <option :value="50">50</option>
          <option :value="100">100</option>
          <option :value="200">200</option>
        </select>
        <button
          type="button"
          class="btn sm"
          data-testid="btn-audit-refresh"
          :disabled="auditLoading"
          @click="refreshAuditLog"
        >
          <Icon name="refresh" :size="12" />
          {{ auditLoading ? tr('加载中...', 'Loading...') : tr('刷新', 'Refresh') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :disabled="auditBusy"
          @click="handleVerifyAuditLog"
        >
          {{ t('prefAuditVerifyBtn') }}
        </button>
      </div>
    </div>

    <div class="pref-audit-scroll">
      <table class="pref-data-table" data-testid="audit-log-table">
        <thead>
          <tr>
            <th style="width: 145px">{{ tr('时间', 'Timestamp') }}</th>
            <th style="width: 120px">{{ tr('操作', 'Action') }}</th>
            <th>{{ tr('目标路径', 'Target Path') }}</th>
            <th style="width: 78px">{{ tr('结果', 'Outcome') }}</th>
            <th style="width: 96px">{{ tr('哈希前缀', 'Hash') }}</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="filteredAuditEntries.length === 0">
            <td colspan="5" style="text-align: center; padding: 16px; color: var(--text-muted)">
              {{
                auditLoading
                  ? tr('正在读取审计日志...', 'Loading audit log...')
                  : tr('暂无匹配的审计日志记录', 'No matching audit log entries')
              }}
            </td>
          </tr>
          <tr v-for="entry in filteredAuditEntries" :key="`${entry.seq}-${entry.entryHash}`">
            <td class="mono pref-audit-ts" :title="entry.timestamp">
              {{ formatLocaleDateTime(entry.timestamp) }}
            </td>
            <td class="mono">{{ entry.action }}</td>
            <td
              class="mono pref-audit-target"
              :title="(entry.targets ?? []).join(' → ') || entry.detail || ''"
            >
              {{ (entry.targets ?? []).join(' → ') || entry.detail || '—' }}
            </td>
            <td>
              <span class="stat-pill" :class="auditOutcomeClass(entry.outcome)">
                {{ entry.outcome }}
              </span>
            </td>
            <td class="mono pref-audit-hash" :title="entry.entryHash">
              {{ (entry.entryHash || '').slice(0, 12) }}
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  </div>

  <!-- Offline Enterprise Policy Configurator -->
  <div
    v-if="showPolicyEditor"
    class="pref-shell-card pref-wizard-card"
    data-testid="enterprise-policy-editor"
  >
    <div class="pref-wizard-head">
      <div class="pref-shell-info">
        <div class="pref-shell-title">
          <span>{{ tr('离线企业策略配置器', 'Offline Enterprise Policy Editor') }}</span>
          <span class="stat-pill" :class="isEnterpriseOfflineBlocked ? 'amber' : 'blue'">
            {{
              isEnterpriseOfflineBlocked
                ? tr('离线管控已启用', 'Offline Enforced')
                : tr('标准可编辑', 'Configurable')
            }}
          </span>
        </div>
        <div class="pref-shell-desc">
          {{
            tr(
              '供 IT 管理员配置离线安全策略，可立即生效并导出标准 policy.json（部署至系统配置目录即可统一锁定终端策略）。',
              'Configure enterprise offline security controls, apply immediately to this session, and export policy.json for GPO/MDM deployment.',
            )
          }}
        </div>
      </div>
    </div>

    <div class="pref-grid-2">
      <label class="form-row">
        <span>{{ tr('组织名称（可选）', 'Organization Name (Optional)') }}</span>
        <input
          v-model="policyDraft.organizationName"
          data-testid="policy-org-name"
          class="input"
          :placeholder="tr('例如：Acme 研发安全部', 'e.g. Acme IT Security')"
        />
      </label>
      <label class="form-row">
        <span>{{ tr('单文件大小上限 (MB)', 'Max File Size Limit (MB)') }}</span>
        <input
          v-model.number="policyDraft.maxFileSizeMb"
          data-testid="policy-max-file-size-mb"
          type="number"
          min="16"
          max="512"
          class="input"
        />
      </label>
    </div>

    <label class="form-row">
      <span>{{ tr('浮动授权服务器 URL（可选）', 'Floating License Server URL (Optional)') }}</span>
      <input
        v-model="policyDraft.floatingLicenseServerUrl"
        data-testid="policy-floating-license-url"
        class="input mono"
        autocorrect="off"
        autocapitalize="none"
        spellcheck="false"
        :aria-invalid="policyUrlError ? 'true' : undefined"
        placeholder="https://license.internal.example"
        @input="policyUrlError = ''"
      />
    </label>
    <div v-if="policyUrlError" class="dup-err" role="alert">
      {{ policyUrlError }}
    </div>

    <div class="policy-toggle-grid">
      <label class="form-check">
        <input
          v-model="policyDraft.disableTelemetry"
          data-testid="policy-disable-telemetry"
          type="checkbox"
        />
        {{ tr('禁用匿名统计与遥测', 'Disable anonymous telemetry') }}
      </label>
      <label class="form-check">
        <input
          v-model="policyDraft.disableAutoUpdate"
          data-testid="policy-disable-auto-update"
          type="checkbox"
        />
        {{ tr('禁用自动更新与联网核验（纯离线模式）', 'Disable auto-updates & online checks (Air-Gapped)') }}
      </label>
      <label class="form-check">
        <input
          v-model="policyDraft.disablePermanentDelete"
          data-testid="policy-disable-permanent-delete"
          type="checkbox"
        />
        {{ tr('禁止永久删除（强制使用回收站）', 'Disable permanent delete (require Recycle Bin/Trash)') }}
      </label>
      <label class="form-check">
        <input
          v-model="policyDraft.disableCloudDrives"
          data-testid="policy-disable-cloud-drives"
          type="checkbox"
        />
        {{ tr('禁用第三方云盘连接器', 'Disable cloud drive connectors') }}
      </label>
    </div>

    <fieldset class="policy-locked-fieldset" data-testid="policy-locked-fields">
      <legend class="policy-locked-legend">
        {{ tr('锁定终端字段（禁止普通用户修改）', 'Locked Fields (Read-Only for End Users)') }}
      </legend>
      <div class="policy-locked-grid">
        <label v-for="field in LOCKABLE_POLICY_FIELDS" :key="field.id" class="form-check">
          <input
            type="checkbox"
            :data-testid="`policy-lock-${field.id}`"
            :checked="policyDraft.lockedFields.includes(field.id)"
            @change="toggleLockedField(field.id, ($event.target as HTMLInputElement).checked)"
          />
          <span>{{ field.label }}</span>
        </label>
      </div>
    </fieldset>

    <div class="policy-actions-row">
      <div style="display: flex; gap: 6px; flex-wrap: wrap">
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-save-enterprise-policy"
          @click="handleSaveOfflinePolicy"
        >
          <Icon name="check" :size="12" />
          {{ tr('立即应用离线策略', 'Apply Offline Policy') }}
        </button>
        <button
          type="button"
          class="btn sm"
          data-testid="btn-export-enterprise-policy"
          @click="handleExportPolicyJson"
        >
          <Icon name="download" :size="12" />
          {{ tr('导出 policy.json', 'Export policy.json') }}
        </button>
        <button
          type="button"
          class="btn sm ghost"
          data-testid="btn-reset-enterprise-policy"
          @click="handleResetPolicyDraft"
        >
          <Icon name="refresh" :size="12" />
          {{ tr('重置', 'Reset') }}
        </button>
      </div>
      <span v-if="policySavedStatus" class="stat-pill green" role="status">
        {{ policySavedStatus }}
      </span>
    </div>
  </div>
</template>

<style scoped>
.form-row {
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 12px;
  font-weight: 600;
}
.form-check {
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: 12.2px;
  cursor: pointer;
}
.form-meta {
  background: var(--bg-surface);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 8px 10px;
  font-size: 11.5px;
  color: var(--text-secondary);
  word-break: break-all;
}
.pref-grid-2 {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
}
.about-links-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  margin-top: 10px;
}
.dup-err {
  color: var(--diff-red);
  font-size: 12px;
  padding: 6px 10px;
  border-radius: 6px;
  background: var(--diff-red-bg);
}
.pref-shell-card {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}
.pref-shell-info {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.pref-shell-title {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text-primary);
}
.pref-shell-desc {
  font-size: 11.5px;
  line-height: 1.45;
  color: var(--text-secondary);
}
.pref-wizard-card {
  flex-direction: column;
  align-items: stretch;
  gap: 8px;
}
.pref-wizard-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 10px;
}
.pref-audit-scroll {
  max-height: 240px;
  overflow: auto;
  border: 1px solid var(--border-subtle);
  border-radius: 6px;
  background: var(--bg-panel);
}
.pref-data-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 11.8px;
}
.pref-data-table thead th {
  position: sticky;
  top: 0;
  z-index: 1;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  padding: 6px 8px;
  text-align: left;
  font-size: 11.2px;
  font-weight: 700;
  color: var(--text-secondary);
}
.pref-data-table tbody td {
  padding: 5px 8px;
  border-bottom: 1px solid var(--border-subtle);
  vertical-align: middle;
}
.pref-data-table tbody tr:last-child td {
  border-bottom: none;
}
.pref-audit-ts {
  font-size: 11px;
  white-space: nowrap;
  color: var(--text-secondary);
}
.pref-audit-target {
  max-width: 220px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.pref-audit-hash {
  font-size: 11px;
  color: var(--text-muted);
}
.policy-toggle-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(230px, 1fr));
  gap: 6px 12px;
  padding: 2px 0;
}
.policy-locked-fieldset {
  margin: 0;
  padding: 8px 10px;
  border-radius: 6px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-panel);
}
.policy-locked-legend {
  padding: 0 4px;
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-secondary);
}
.policy-locked-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(175px, 1fr));
  gap: 6px 10px;
  margin-top: 4px;
}
.policy-actions-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  padding-top: 2px;
}
</style>
