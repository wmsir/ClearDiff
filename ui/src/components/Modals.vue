<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, shallowRef, watch } from 'vue';
import Icon from './Icon.vue';
import {
  formatLocaleDateTime,
  localizeDisplayText,
  localeNativeName,
  selectBilingualLegalText,
  SUPPORTED_LOCALES,
  t,
  tr,
} from '../i18n';
import {
  activateLicense,
  checkoutFloatingSeat,
  configureIdeVcsTool,
  deletePath,
  detectIdeVcsIntegrations,
  findDuplicateFiles,
  getAuditLog,
  getIdeIntegrationSnippets,
  getSeatLeaseStatus,
  heartbeatFloatingSeat,
  importExternalConfig,
  isAppStoreBuild,
  isHarmonyRuntime,
  isTauriRuntime,
  openExternalUrl,
  pickFile,
  pickFolder,
  previewExternalConversion,
  readTextFile,
  releaseFloatingSeat,
  removeLicense,
  revealInExplorer,
  revokeHarmonyPrivacyConsent,
  saveExportReport,
  storekitEntitlementStatus,
  storekitPurchaseProduct,
  storekitQueryProducts,
  storekitRestorePurchases,
  syncSignedCrl,
  verifyAuditLog,
  verifyLicenseOnline,
  writeClipboardText,
} from '../api/ipc';
import type {
  AppInfoDto,
  AppPreferences,
  AuditLogEntry,
  ConvertedFileResult,
  DiffColorPalette,
  DuplicateGroup,
  EffectivePolicyDto,
  FileFormatConversionRule,
  IdeIntegrationSnippetDto,
  IdeVcsIntegrationReport,
  IdeVcsToolStatus,
  LicenseStatusDto,
  RecentComparison,
  SavedSession,
  SeatLeaseState,
  SessionKind,
  SessionStoreData,
  ShellMenuStatus,
  SignedCrlPayload,
  StoreKitEntitlementStatus,
  StoreKitProduct,
} from '../api/types';
import { basename, formatBytes } from '../utils/format';
import { formatUserError } from '../utils/errors';
import { appConfirm, appPrompt } from '../composables/useAppDialog';

export type ActiveModal =
  | null
  | 'palette'
  | 'saveSession'
  | 'preferences'
  | 'shortcuts'
  | 'about'
  | 'duplicates';

const props = defineProps<{
  modal: ActiveModal;
  preferences: AppPreferences;
  appInfo: AppInfoDto | null;
  saveDraft: { kind: SessionKind; leftPath: string; rightPath: string; basePath?: string; outputPath?: string };
  sessions?: SavedSession[];
  recents?: RecentComparison[];
  checkingUpdates?: boolean;
  shellMenuStatus?: ShellMenuStatus | null;
  shellMenuBusy?: boolean;
  licenseStatus?: LicenseStatusDto | null;
  enterprisePolicy?: EffectivePolicyDto | null;
  floatingSeatLease?: SeatLeaseState | null;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'open-about'): void;
  (e: 'run-command', cmdId: string): void;
  (e: 'open-saved', session: SavedSession): void;
  (e: 'open-recent', recent: RecentComparison): void;
  (e: 'save-session-confirm', name: string, folder: string, notes: string): void;
  (e: 'save-preferences', prefs: AppPreferences): void;
  (e: 'reset-view-defaults'): void;
  (e: 'check-updates'): void;
  (e: 'export-diagnostics'): void;
  (e: 'toggle-shell-menu'): void;
  (e: 'open-compare', leftPath: string, rightPath: string): void;
  (e: 'license-updated', status: LicenseStatusDto): void;
  (e: 'seat-lease-updated', lease: SeatLeaseState | null): void;
  (e: 'open-checkout'): void;
  (e: 'store-updated', store: SessionStoreData): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const paletteQuery = ref('');
const activeCmdIndex = ref(0);
const paletteInputRef = ref<HTMLInputElement | null>(null);
const cmdListRef = ref<HTMLDivElement | null>(null);
const isHarmony = computed(() => isHarmonyRuntime());
const isMacAppStore = computed(
  () => isAppStoreBuild() || props.appInfo?.distributionChannel === 'macAppStore',
);
const APP_VERSION = __APP_VERSION__;
const prefTab = ref<'general' | 'advanced' | 'updates' | 'legal'>('general');
const prefLegalTab = ref<'summary' | 'privacy' | 'terms' | 'notices'>('privacy');
const aboutLegalTab = ref<'summary' | 'license' | 'privacy' | 'terms' | 'notices'>('summary');
const ideSnippets = ref<IdeIntegrationSnippetDto[]>([]);
const ideVcsReport = shallowRef<IdeVcsIntegrationReport | null>(null);
const ideVcsLoading = ref(false);
const ideVcsBusyId = ref<string | null>(null);
const ideVcsTools = computed<IdeVcsToolStatus[]>(() => ideVcsReport.value?.tools ?? []);

const seatServerUrl = ref('');
const seatLease = shallowRef<SeatLeaseState | null>(null);
const seatBusy = ref(false);
const crlBusy = ref(false);
const lastCrl = shallowRef<SignedCrlPayload | null>(null);
const isEnterpriseOfflineBlocked = computed(() => Boolean(props.enterprisePolicy?.disableUpdateChecks));

const masProducts = shallowRef<StoreKitProduct[]>([]);
const masEntitlement = shallowRef<StoreKitEntitlementStatus | null>(null);
const masBusy = ref(false);
const masVisibleProducts = computed<StoreKitProduct[]>(() =>
  masProducts.value.length > 0 ? masProducts.value : masEntitlement.value?.products ?? [],
);

const licenseBusy = ref(false);
const importBusy = ref(false);
const auditBusy = ref(false);
const auditEntries = shallowRef<AuditLogEntry[]>([]);
const auditLoading = ref(false);
const auditLimit = ref<number>(100);
const auditSearch = ref('');
const webCertInputRef = ref<HTMLInputElement | null>(null);

// Floating seat heartbeat badge state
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

async function refreshAuditLog() {
  if (!isTauriRuntime() || isHarmony.value) return;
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

watch(auditLimit, () => {
  if (props.modal === 'preferences' && prefTab.value === 'updates') {
    void refreshAuditLog();
  }
});

function auditOutcomeClass(outcome: string): string {
  const o = (outcome || '').toLowerCase();
  if (o.includes('ok') || o.includes('success') || o.includes('allow')) return 'green';
  if (o.includes('err') || o.includes('fail') || o.includes('deny') || o.includes('block')) return 'red';
  return 'amber';
}

// B10: Default File Format Converters presets (aligned with core converter defaults)
const DEFAULT_CONVERTER_PRESETS: FileFormatConversionRule[] = [
  {
    id: 'builtin-ipynb',
    name: 'Jupyter Notebook (.ipynb)',
    extensions: ['ipynb'],
    builtin: 'ipynb_code',
    command: '',
    args: [],
    timeoutSecs: 10,
    enabled: true,
  },
  {
    id: 'preset-plist',
    name: 'Property List (.plist -> XML)',
    extensions: ['plist'],
    builtin: null,
    command: 'plutil',
    args: ['-convert', 'xml1', '-o', '-', '{input}'],
    timeoutSecs: 10,
    enabled: false,
  },
  {
    id: 'preset-java-class',
    name: 'Java Class Disassembly (.class)',
    extensions: ['class'],
    builtin: null,
    command: 'javap',
    args: ['-c', '-p', '{input}'],
    timeoutSecs: 15,
    enabled: false,
  },
  {
    id: 'preset-sqlite',
    name: 'SQLite Schema & Dump (.sqlite/.db)',
    extensions: ['sqlite', 'db'],
    builtin: null,
    command: 'sqlite3',
    args: ['-readonly', '{input}', '.dump'],
    timeoutSecs: 20,
    enabled: false,
  },
  {
    id: 'preset-protobuf',
    name: 'Protobuf Wire Decode (.pb)',
    extensions: ['pb'],
    builtin: null,
    command: 'protoc',
    args: ['--decode_raw'],
    timeoutSecs: 10,
    enabled: false,
  },
];

function cloneConverterRules(rules?: FileFormatConversionRule[] | null): FileFormatConversionRule[] {
  const source = Array.isArray(rules) && rules.length > 0 ? rules : DEFAULT_CONVERTER_PRESETS;
  return source.map((r) => ({
    id: r.id,
    name: r.name,
    extensions: [...(r.extensions ?? [])],
    builtin: r.builtin ?? null,
    command: r.command ?? '',
    args: [...(r.args ?? [])],
    timeoutSecs: Number(r.timeoutSecs) || 10,
    enabled: Boolean(r.enabled),
  }));
}

const converterEditorOpen = ref(false);
const converterEditingId = ref<string | null>(null);
const convFormName = ref('');
const convFormExtensions = ref('');
const convFormCommand = ref('');
const convFormArgs = ref('');
const convFormTimeout = ref(10);
const convFormEnabled = ref(true);

const convPreviewBusy = ref(false);
const convPreviewResult = shallowRef<ConvertedFileResult | null>(null);
const convPreviewFile = ref('');

function openNewConverterForm() {
  converterEditingId.value = null;
  convFormName.value = '';
  convFormExtensions.value = '';
  convFormCommand.value = '';
  convFormArgs.value = '{input}';
  convFormTimeout.value = 10;
  convFormEnabled.value = true;
  converterEditorOpen.value = true;
}

function openEditConverterForm(rule: FileFormatConversionRule) {
  converterEditingId.value = rule.id;
  convFormName.value = rule.name;
  convFormExtensions.value = rule.extensions.join(', ');
  convFormCommand.value = rule.command;
  convFormArgs.value = rule.args.join(' ');
  convFormTimeout.value = rule.timeoutSecs || 10;
  convFormEnabled.value = rule.enabled;
  converterEditorOpen.value = true;
}

function saveConverterForm() {
  const name = convFormName.value.trim();
  const extensions = convFormExtensions.value
    .split(/[,\s;]+/)
    .map((s) => s.trim().replace(/^\./, '').toLowerCase())
    .filter(Boolean);
  if (!name || extensions.length === 0) {
    emit(
      'notify',
      tr('请填写转换器名称和至少一个文件扩展名', 'Please enter a converter name and at least one extension'),
      'error',
    );
    return;
  }
  const existing = (localPrefs.value.fileFormatConverters ?? []).find(
    (r) => r.id === converterEditingId.value,
  );
  const isBuiltin = Boolean(existing?.builtin);
  const command = isBuiltin ? '' : convFormCommand.value.trim();
  if (!isBuiltin && !command) {
    emit('notify', tr('请填写外部转换命令路径或名称', 'Please enter an external converter command'), 'error');
    return;
  }
  const args = isBuiltin
    ? []
    : convFormArgs.value
        .trim()
        .split(/\s+/)
        .filter(Boolean);
  const rule: FileFormatConversionRule = {
    id: existing?.id || `custom-${Date.now().toString(36)}`,
    name,
    extensions,
    builtin: existing?.builtin ?? null,
    command,
    args,
    timeoutSecs: Math.min(120, Math.max(2, Number(convFormTimeout.value) || 10)),
    enabled: convFormEnabled.value,
  };
  const list = [...(localPrefs.value.fileFormatConverters ?? [])];
  const idx = list.findIndex((r) => r.id === rule.id);
  if (idx >= 0) list[idx] = rule;
  else list.push(rule);
  localPrefs.value.fileFormatConverters = list;
  converterEditorOpen.value = false;
}

function deleteConverterRule(id: string) {
  localPrefs.value.fileFormatConverters = (localPrefs.value.fileFormatConverters ?? []).filter(
    (r) => r.id !== id || Boolean(r.builtin),
  );
}

function resetConverterPresets() {
  localPrefs.value.fileFormatConverters = cloneConverterRules(DEFAULT_CONVERTER_PRESETS);
  convPreviewResult.value = null;
}

async function handleTestConversion(rule?: FileFormatConversionRule) {
  if (convPreviewBusy.value) return;
  const exts = rule?.extensions?.length ? rule.extensions : undefined;
  const picked = await pickFile(
    tr('选择要测试转换的文件', 'Select File to Test Conversion'),
    rule?.name || tr('全部文件', 'All Files'),
    exts,
  );
  if (!picked) return;
  convPreviewBusy.value = true;
  convPreviewFile.value = picked;
  convPreviewResult.value = null;
  try {
    const res = await previewExternalConversion(picked, rule ?? null);
    if (!res) {
      emit('notify', tr('未匹配到可用的转换规则', 'No matching file format conversion rule found'), 'info');
      return;
    }
    convPreviewResult.value = res;
    emit(
      'notify',
      `${tr('转换预览成功', 'Conversion preview succeeded')}: ${res.ruleName} (${res.elapsedMs}ms)`,
      'success',
    );
  } catch (err) {
    emit('notify', localizeDisplayText(formatUserError(err)), 'error');
  } finally {
    convPreviewBusy.value = false;
  }
}

// B18: Custom Keybindings Remapper
interface KeybindingActionDef {
  id: string;
  defaultCombo: string;
  label: string;
}

const KEYBINDING_ACTIONS = computed<KeybindingActionDef[]>(() => [
  { id: 'nextDiff', defaultCombo: 'F7', label: tr('跳转到下一个差异', 'Next Difference') },
  { id: 'prevDiff', defaultCombo: 'Shift+F7', label: tr('跳转到上一个差异', 'Previous Difference') },
  { id: 'save', defaultCombo: 'Ctrl+S', label: tr('保存当前文件', 'Save Current File') },
  { id: 'find', defaultCombo: 'Ctrl+F', label: tr('查找内容', 'Find') },
  { id: 'swapSides', defaultCombo: 'Ctrl+Shift+S', label: tr('交换左右两侧', 'Swap Left & Right Sides') },
  { id: 'newTab', defaultCombo: 'Ctrl+T', label: tr('新建标签页 / 返回主页', 'New Tab / Home') },
  { id: 'closeTab', defaultCombo: 'Ctrl+W', label: tr('关闭当前标签页', 'Close Active Tab') },
  { id: 'commandPalette', defaultCombo: 'Ctrl+K', label: tr('打开命令面板', 'Open Command Palette') },
  { id: 'lineDetails', defaultCombo: 'Alt+D', label: tr('切换行详情标尺', 'Toggle Line Details Ruler') },
  { id: 'preferences', defaultCombo: 'Ctrl+,', label: tr('打开偏好设置', 'Open Preferences') },
]);

const recordingActionId = ref<string | null>(null);
const keybindingConflictMsg = ref('');

function effectiveKeybinding(actionId: string): string {
  const custom = localPrefs.value.customKeybindings?.[actionId];
  if (custom && custom.trim()) return custom.trim();
  return KEYBINDING_ACTIONS.value.find((a) => a.id === actionId)?.defaultCombo ?? '';
}

function normalizeKeyComboFromEvent(ev: KeyboardEvent): string | null {
  const rawKey = ev.key;
  if (
    rawKey === 'Control' ||
    rawKey === 'Shift' ||
    rawKey === 'Alt' ||
    rawKey === 'Meta' ||
    rawKey === 'Dead'
  ) {
    return null;
  }
  const parts: string[] = [];
  if (ev.ctrlKey || ev.metaKey) parts.push('Ctrl');
  if (ev.altKey) parts.push('Alt');
  if (ev.shiftKey) parts.push('Shift');

  let keyName = rawKey;
  if (keyName === ' ') keyName = 'Space';
  else if (keyName.length === 1) keyName = keyName.toUpperCase();
  parts.push(keyName);
  return parts.join('+');
}

function startRecordingKeybinding(actionId: string) {
  keybindingConflictMsg.value = '';
  recordingActionId.value = recordingActionId.value === actionId ? null : actionId;
}

function handleRecordKeydown(ev: KeyboardEvent, actionId: string) {
  if (recordingActionId.value !== actionId) return;
  ev.preventDefault();
  ev.stopPropagation();
  if (ev.key === 'Escape') {
    recordingActionId.value = null;
    keybindingConflictMsg.value = '';
    return;
  }
  const combo = normalizeKeyComboFromEvent(ev);
  if (!combo) return;

  const conflict = KEYBINDING_ACTIONS.value.find(
    (a) => a.id !== actionId && effectiveKeybinding(a.id).toLowerCase() === combo.toLowerCase(),
  );
  if (conflict) {
    keybindingConflictMsg.value = `${tr('快捷键冲突', 'Shortcut conflict')}: ${combo} (${conflict.label})`;
    return;
  }
  keybindingConflictMsg.value = '';
  const map = { ...(localPrefs.value.customKeybindings ?? {}) };
  const def = KEYBINDING_ACTIONS.value.find((a) => a.id === actionId)?.defaultCombo;
  if (def && combo.toLowerCase() === def.toLowerCase()) {
    delete map[actionId];
  } else {
    map[actionId] = combo;
  }
  localPrefs.value.customKeybindings = map;
  recordingActionId.value = null;
}

function clearSingleKeybinding(actionId: string) {
  const map = { ...(localPrefs.value.customKeybindings ?? {}) };
  delete map[actionId];
  localPrefs.value.customKeybindings = map;
  keybindingConflictMsg.value = '';
}

function resetAllKeybindings() {
  localPrefs.value.customKeybindings = {};
  recordingActionId.value = null;
  keybindingConflictMsg.value = '';
}

// B18: Custom Diff Highlight Color Palette
type PaletteFieldKey = keyof DiffColorPalette;

const PALETTE_FIELDS = computed<
  Array<{
    key: PaletteFieldKey;
    fallbackHex: string;
    label: string;
  }>
>(() => [
  { key: 'addedBg', fallbackHex: '#ebfaf0', label: tr('新增行背景', 'Added Background') },
  { key: 'removedBg', fallbackHex: '#ffeff1', label: tr('删除行背景', 'Removed Background') },
  { key: 'modifiedBg', fallbackHex: '#edf4ff', label: tr('修改行背景', 'Modified Background') },
  { key: 'unimportantBg', fallbackHex: '#f2f3ff', label: tr('次要差异背景', 'Unimportant Background') },
  { key: 'conflictBg', fallbackHex: '#fef3c7', label: tr('冲突行背景', 'Conflict Background') },
]);

function palettePickerHex(key: PaletteFieldKey, fallback: string): string {
  const val = localPrefs.value.diffPalette?.[key];
  if (val && /^#[0-9a-fA-F]{6}$/.test(val.trim())) return val.trim();
  return fallback;
}

function setPaletteField(key: PaletteFieldKey, hex: string) {
  localPrefs.value.diffPalette = {
    ...(localPrefs.value.diffPalette ?? {}),
    [key]: hex,
  };
}

function clearPaletteField(key: PaletteFieldKey) {
  const next: DiffColorPalette = { ...(localPrefs.value.diffPalette ?? {}) };
  delete next[key];
  localPrefs.value.diffPalette = next;
}

function resetDiffPaletteDefaults() {
  localPrefs.value.diffPalette = {};
}

function sessionIconName(kind: SessionKind): string {
  if (kind === 'textEdit') return 'edit';
  if (kind === 'registryCompare') return 'sliders';
  return kind;
}

function sessionKindLabel(kind: SessionKind): string {
  if (kind === 'textEdit') return tr('单文件编辑', 'Text Edit');
  if (kind === 'registryCompare') return tr('注册表对比', 'Registry Compare');
  return t(kind);
}

function isPolicyLocked(field: string): boolean {
  return Boolean(props.enterprisePolicy?.lockedFields?.includes(field));
}

function formatEpochDate(ms?: number): string {
  if (!ms || ms <= 0) return t('licensePerpetual');
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return '-';
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, '0');
  const day = String(d.getDate()).padStart(2, '0');
  return `${y}-${m}-${day}`;
}

function licenseEditionLabel(edition?: string): string {
  switch (edition) {
    case 'proYearly':
      return t('licenseEditionProYearly');
    case 'proLifetime':
      return t('licenseEditionProLifetime');
    case 'team':
      return t('licenseEditionTeam');
    case 'enterprise':
      return t('licenseEditionEnterprise');
    default:
      return t('licenseEditionNoncommercial');
  }
}

async function handleImportLicenseFile() {
  if (licenseBusy.value) return;
  if (isTauriRuntime()) {
    const picked = await pickFile(t('licenseImportFileBtn'), 'ClearDiff License', ['cdlic', 'lic', 'txt', 'json']);
    if (!picked) return;
    licenseBusy.value = true;
    try {
      const st = await activateLicense(picked);
      emit('license-updated', st);
      emit(
        'notify',
        t('licenseActivatedToast', {
          licensee: st.licensee || '-',
          edition: licenseEditionLabel(st.edition),
        }),
        'success',
      );
    } catch (err) {
      emit('notify', formatUserError(err), 'error');
    } finally {
      licenseBusy.value = false;
    }
    return;
  }
  webCertInputRef.value?.click();
}

async function handleWebCertFileSelected(ev: Event) {
  const input = ev.target as HTMLInputElement | null;
  const file = input?.files?.[0];
  if (input) input.value = '';
  if (!file) return;
  licenseBusy.value = true;
  try {
    const text = await file.text();
    const st = await activateLicense(text);
    emit('license-updated', st);
    emit(
      'notify',
      t('licenseActivatedToast', {
        licensee: st.licensee || '-',
        edition: licenseEditionLabel(st.edition),
      }),
      'success',
    );
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    licenseBusy.value = false;
  }
}

async function handlePasteLicenseToken() {
  if (licenseBusy.value) return;
  const entered = await appPrompt(t('licensePastePrompt'), {
    title: t('licensePasteTitle'),
    placeholder: 'CD-XXXX-XXXX-XXXX-XXXX / FWP-XXXX-XXXX-XXXX-XXXX / CLEARDIFF1....',
  });
  if (!entered || !entered.trim()) return;
  licenseBusy.value = true;
  try {
    const st = await activateLicense(entered.trim());
    emit('license-updated', st);
    emit(
      'notify',
      t('licenseActivatedToast', {
        licensee: st.licensee || '-',
        edition: licenseEditionLabel(st.edition),
      }),
      'success',
    );
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    licenseBusy.value = false;
  }
}

async function handleRemoveLicense() {
  if (licenseBusy.value) return;
  const ok = await appConfirm(
    tr(
      '确定移除当前工作区已激活的商业授权证书吗？移除后可随时重新导入恢复。',
      'Remove the active commercial license certificate from this workspace? You can re-import it anytime.',
    ),
    {
      title: t('licenseRemoveBtn'),
      confirmText: t('licenseRemoveBtn'),
      danger: true,
    },
  );
  if (!ok) return;
  licenseBusy.value = true;
  try {
    const st = await removeLicense();
    emit('license-updated', st);
    emit('notify', t('licenseRemovedToast'), 'info');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    licenseBusy.value = false;
  }
}

async function handleVerifyLicenseOnline() {
  if (licenseBusy.value || isHarmony.value) return;
  licenseBusy.value = true;
  try {
    const st = await verifyLicenseOnline();
    emit('license-updated', st);
    if (st.state === 'revoked') {
      emit('notify', st.error || t('licenseRevokedTag'), 'error');
    } else {
      emit('notify', t('licenseVerifyOnlineOk'), 'success');
    }
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    licenseBusy.value = false;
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

async function handleImportExternalConfig() {
  if (importBusy.value) return;
  const picked = await pickFile(t('prefMigrationBtn'), 'Session / Filter Config', ['xml', 'WinMerge', 'winmerge', 'flt']);
  if (!picked) return;
  importBusy.value = true;
  try {
    const res = await importExternalConfig(picked);
    emit('store-updated', res.store);
    emit(
      'notify',
      t('prefMigrationSuccess', {
        sessions: res.importedSessions,
        presets: res.importedPresets,
        format: res.sourceFormat,
      }),
      'success',
    );
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    importBusy.value = false;
  }
}

async function handleCopyIdeCommand(toolName: string, cmd: string) {
  try {
    await writeClipboardText(cmd);
    emit('notify', t('prefIdeCopied', { tool: toolName }), 'success');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

async function refreshIdeVcsIntegrations() {
  if (isHarmony.value || isMacAppStore.value) return;
  ideVcsLoading.value = true;
  try {
    const report = await detectIdeVcsIntegrations();
    ideVcsReport.value =
      report && Array.isArray(report.tools)
        ? report
        : { platform: props.appInfo?.platform || 'web', executablePath: null, tools: [] };
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    ideVcsLoading.value = false;
  }
}

async function handleConfigureIdeVcsTool(tool: IdeVcsToolStatus, enable: boolean) {
  if (ideVcsBusyId.value || isHarmony.value || isMacAppStore.value) return;
  ideVcsBusyId.value = tool.id;
  try {
    const updated = await configureIdeVcsTool(tool.id, enable);
    if (ideVcsReport.value) {
      ideVcsReport.value = {
        ...ideVcsReport.value,
        tools: ideVcsReport.value.tools.map((item) => (item.id === updated.id ? updated : item)),
      };
    }
    emit(
      'notify',
      `${updated.name}: ${
        updated.registered ? t('prefs.integrations.registered') : t('prefs.integrations.available')
      }`,
      'success',
    );
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    ideVcsBusyId.value = null;
  }
}

async function handleCheckoutSeat() {
  if (seatBusy.value || isEnterpriseOfflineBlocked.value || isHarmony.value || isMacAppStore.value) return;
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
  if (seatBusy.value || isEnterpriseOfflineBlocked.value || isHarmony.value || isMacAppStore.value) return;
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
  if (seatBusy.value || isEnterpriseOfflineBlocked.value || isHarmony.value || isMacAppStore.value) return;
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
  if (crlBusy.value || isEnterpriseOfflineBlocked.value || isHarmony.value || isMacAppStore.value) return;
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

async function hydrateMasStoreState() {
  if (!isMacAppStore.value || isHarmony.value) return;
  masBusy.value = true;
  try {
    const [ent, prods] = await Promise.all([
      storekitEntitlementStatus().catch(() => null),
      storekitQueryProducts().catch(() => []),
    ]);
    masEntitlement.value = ent;
    masProducts.value = Array.isArray(prods) ? prods : [];
  } finally {
    masBusy.value = false;
  }
}

async function handleMasPurchase(productId: string) {
  if (masBusy.value || !isMacAppStore.value || isHarmony.value) return;
  masBusy.value = true;
  try {
    const res = await storekitPurchaseProduct(productId);
    if (res.ok) {
      masEntitlement.value = await storekitEntitlementStatus().catch(() => masEntitlement.value);
      emit('notify', t('licenseActiveTag'), 'success');
    } else if (res.error) {
      emit('notify', localizeDisplayText(res.error), 'error');
    }
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    masBusy.value = false;
  }
}

async function handleMasRestore() {
  if (masBusy.value || !isMacAppStore.value || isHarmony.value) return;
  masBusy.value = true;
  try {
    const ent = await storekitRestorePurchases();
    masEntitlement.value = ent;
    emit(
      'notify',
      ent.entitled ? t('licenseActiveTag') : t('license.enterprise.masRestore'),
      ent.entitled ? 'success' : 'info',
    );
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  } finally {
    masBusy.value = false;
  }
}

const HARMONY_PRIVACY_TEXT = `明镜比对 ClearDiff 隐私政策（生效日期：2026 年 12 月 12 日）

一、运营主体
本应用（包名：cn.fwpt.cleardiff）由 fwpt.cn（主体备案号：陕ICP备2026025219号-1）开发与运营。

二、纯本地离线声明（零个人信息收集、零网络通信）
1. 本应用为纯本地离线文件与目录对比合并工具，所有文件夹对比、三方合并、文本差异分析、补丁应用、CSV/JSON 表格比对、十六进制字节比对、图片像素对比及重复文件 SHA-256 扫描均完全在您的本机完成。
2. 本应用不要求注册或登录账号，不收集、不上传、不存储、不共享任何个人身份信息、文件内容、目录路径、设备标识符或使用行为日志。
3. 会话收藏与偏好设置仅保存在本机专属应用目录，绝不发送至任何外部服务器。

三、系统权限与文件访问声明
1. 最小必要权限原则：本应用未申请网络访问、通讯录、位置、相机、麦克风、短信、后台剪贴板读取或全盘存储扫描等任何敏感权限；仅声明 1 项系统授予的「持久化文件访问」权限（FILE_ACCESS_PERSIST），专门用于记住您主动选择过的文件或文件夹授权，使应用重启后仍可直接重新打开「最近对比」与「已保存会话」。
2. 用户主动授权访问：本应用绝不主动扫描或读取未经您选择的任何目录；仅在您主动调用系统文件/目录选择器、右键对比、拖入文件、分享或「打开方式」时，访问您明确指定的目标。
3. 剪贴板写入：仅在您主动点击复制或定位路径按钮时写入系统剪贴板，绝不在后台读取剪贴板。

四、第三方组件与广告声明
本应用未集成任何第三方广告、统计分析或推送组件，零广告、无站外下载导流。应用更新仅通过华为应用市场官方渠道分发。

五、您的权利与联系方式
您可随时在此处查阅完整条款或点击「撤回隐私同意」（立即清空全部本地会话配置、授权缓存与本地运行缓存并退回首次启动确认页）。联系邮箱：admin@fwpt.cn（15 个工作日内回复）。在线隐私政策地址：https://fwpt.cn/cleardiff-privacy.html`;

const HARMONY_TERMS_TEXT = `明镜比对 ClearDiff 用户服务协议（更新日期：2026 年 12 月 12 日）

1. 服务说明
明镜比对 ClearDiff（cn.fwpt.cleardiff，由 fwpt.cn 开发与运营）为开发者、运维与办公用户提供纯本地离线的文件、目录、文本、三路合并、补丁、表格、十六进制及图片对比工具。

2. 本地文件操作提示
文件夹同步、三方文件夹合并、原地编辑保存、重命名及删除操作会直接修改您主动授权选定的本地目录或文件。执行批量同步、覆盖或删除前，请仔细核对预览清单并做好重要文件备份。

3. 知识产权与责任边界
本软件的代码、界面设计与文档归运营主体及对应开源许可权利人所有。对于因用户误操作、硬件故障或不可抗力导致的本地数据损失，运营方提供合理技术说明但不承担间接损失赔偿责任。

4. 法律适用与联系
本协议适用中华人民共和国法律。在线条款地址：https://fwpt.cn/cleardiff-terms.html，技术支持邮箱：admin@fwpt.cn。`;

const HARMONY_PRIVACY_TEXT_EN = `ClearDiff Privacy Policy (Effective: Dec 12, 2026)

1. Operator
ClearDiff (cn.fwpt.cleardiff) is developed and operated by fwpt.cn (ICP: 陕ICP备2026025219号-1).

2. 100% Local Offline & Zero Data Collection
- All folder compare, sync, 3-way merge, text diff, patch apply, table, hex, image pixel compare, and duplicate scan computations run completely locally offline.
- No account registration or sign-in is required. We do not collect, transmit, store, or share any personal data, device identifiers, file contents, or usage telemetry.
- Saved sessions and preferences stay strictly inside the local app sandbox and are never uploaded.

3. Minimal System Permissions
- Zero network or sensitive permissions are requested (no internet, contacts, location, camera, microphone, or background clipboard access).
- Only one system-granted permission (FILE_ACCESS_PERSIST) is declared solely to remember files and folders you explicitly chose via the system picker, context menu, drag-and-drop, or Share / Open With so Recent Comparisons and Saved Sessions reopen cleanly after restart.

4. Your Rights & Contact
You may review these policies anytime here or click "Revoke Privacy Consent" to immediately revoke all persisted grants, erase all local settings/cache, and return to the startup consent screen. Contact: admin@fwpt.cn. Online Policy: https://fwpt.cn/cleardiff-privacy.html`;

const HARMONY_TERMS_TEXT_EN = `ClearDiff Terms of Service (Updated: Dec 12, 2026)

1. Scope
ClearDiff (cn.fwpt.cleardiff) provides a free, ad-free, 100% offline file and folder comparison and merge workbench.

2. Local File Safety Notice
Folder sync, 3-way folder merge, in-place save, rename, and delete modify the local files/folders you explicitly selected. Always review the dry-run preview and maintain backups of important files.

3. Governing Law & Contact
Governed by the laws of the People's Republic of China. Online Terms: https://fwpt.cn/cleardiff-terms.html. Support: admin@fwpt.cn.`;

const DESKTOP_PRIVACY_TEXT = `明镜比对 ClearDiff 桌面端隐私政策（生效日期：2026 年 12 月 13 日）

一、运营主体
本软件（Windows / macOS / Linux 桌面版，标识：cn.fwpt.cleardiff）由 fwpt.cn（明镜比对 ClearDiff 开发团队，网站备案号：陕ICP备2026025219号-1）独立开发与运营。

二、核心比对纯本地计算（免登录、绝不上传文件内容）
1. 所有文件夹比较/同步/三方合并、文本与超 64MB 大文件分段比较、三路合并、补丁、办公文档正文比对、表格/Excel、十六进制、图片、Git 仓库审查及无头 CLI 报告均完全在本机离线执行，无需登录账号即可完整使用。
2. 任何情况下绝不向 FWPT 服务器上传您对比的文件内容、目录路径或 Git 凭据。
3. 会话收藏、过滤预设与偏好设置仅存储于本机应用数据目录（便携版存于同目录 cleardiff-workspace/）。

三、可选账号、意见反馈与可控联网功能（可随时关闭或注销）
1. 可选 FWPT OneID 通行证与意见反馈：仅在您主动注册/登录 OneID 或提交反馈时，通过 HTTPS (PKCE S256) 收集用户名、邮箱、密码（服务端加盐单向哈希存储）及反馈内容与可选诊断摘要；本地访问/刷新令牌托管于操作系统凭据库（Windows 凭据管理器 / macOS 钥匙串 / Linux 密钥环），便携模式仅驻留内存不写入 U 盘。您可在「账号与反馈 → 账号安全」随时永久注销账号。
2. 可选匿名版本活跃统计（默认关闭）：仅在您于「偏好设置」主动勾选开启且企业策略未禁联时，才向 fwpt.cn/api/v1/inquiry/device-ping 发送随机匿名 deviceId、版本号、系统/架构、渠道与语言（绝不含屏幕分辨率、文件内容或个人身份）；关闭时立即清除本地随机 deviceId。
3. 版本更新检查与可选证书吊销核验：桌面直装版默认开启后台自动检查更新（仅请求 fwpt.cn 公开更新清单，可随时在「偏好设置 → 更新与集成」中关闭或切换通道）；商业授权 .cdlic 默认纯离线数字签名验签，用户可手动点击或自愿开启定期在线吊销核验（校验服务端数字签名回执）。
4. 远程对比连接：用户主动配置 FTP/FTPS、SFTP、WebDAV 或 S3 时直连用户目标服务器，不经由 FWPT 中转，远程密钥托管于本机系统凭据库。

四、数据保存期限与注销规则
• OneID 账号资料：账号存续期间保存；永久注销后令牌立即作废，个人资料在 15 个工作日内永久删除或匿名化。
• 意见反馈记录：最长保存 24 个月，账号注销后 15 个工作日内脱敏/清理个人标识。
• 商业订单与开票台账：依据《电子商务法》及财税法规保留不少于 3 年；原始网络访问日志依《网络安全法》保留 6 个月（180 天）后自动滚动删除。
• 本地 logs/ 日志与可选 audit.jsonl 审计日志仅存于本机、绝不自动上报。

五、联系与在线全文
完整跨平台隐私政策：https://fwpt.cn/cleardiff-privacy.html ｜ 隐私合规邮箱：admin@fwpt.cn（15 个工作日内回复）`;

const DESKTOP_PRIVACY_TEXT_EN = `ClearDiff Desktop Privacy Policy (Effective: Dec 13, 2026)

1. Operator
ClearDiff Desktop (Windows / macOS / Linux, ID: cn.fwpt.cleardiff) is operated by fwpt.cn (ICP: 陕ICP备2026025219号-1).

2. 100% Local Core Computation (No Login Required, Zero File Uploads)
- All folder, text, >64 MB chunked large-file, 3-way merge, patch, Office/PDF, table/Excel, hex, image, Git review, and headless CLI operations run locally. File contents and local paths are NEVER uploaded.

3. Optional Network Features (All Controllable / Opt-Out)
- Optional FWPT OneID Account & Feedback: Only when you voluntarily sign in or register, ClearDiff uses HTTPS + OAuth2 PKCE (S256) to process username, email, password (salted one-way hash server-side), and submitted feedback. Local tokens are stored in your OS Credential Manager / Keychain / Keyring (RAM-only in portable mode, never written to USB drives). Self-service permanent deletion is available inside the app.
- Optional Anonymous Version Heartbeat (OFF by default): Only sent if you explicitly opt in under Preferences (and not blocked by enterprise policy). Sends only a random deviceId, app version, OS/arch, channel, and locale — NEVER screen resolution, files, or account data. Turning it off immediately erases the local deviceId.
- Update Checks & Optional Online License Revocation Check: Direct desktop builds automatically check fwpt.cn for signed updates by default and can be disabled anytime in Preferences → Updates & Integration (or policy.json). Commercial .cdlic licenses verify offline via digital signature by default; manual or opt-in periodic online status verification validates signed revocation attestations.
- Remote Compare (FTP/FTPS, SFTP, WebDAV, S3): Connects directly to your own server without FWPT relay; secrets are stored in your OS credential vault.

4. Data Retention & Deletion
- OneID accounts: tokens revoked immediately upon deletion; personal data deleted or anonymized within 15 business days.
- Feedback tickets: retained up to 24 months (personal identifiers scrubbed on account deletion).
- Commercial orders & invoices: retained >= 3 years per PRC E-Commerce & tax law; security IP logs retained 180 days per PRC Cybersecurity Law.
- Local rolling logs & optional audit.jsonl stay strictly on-device and are never auto-uploaded.

5. Contact & Online Policy
https://fwpt.cn/cleardiff-privacy.html · Support: admin@fwpt.cn`;

const DESKTOP_EULA_TEXT = `明镜比对 ClearDiff 最终用户许可协议 EULA 与账号条款（更新日期：2026 年 12 月 13 日）

1. 授权模式、明码标价与数字签名离线授权证书
- 非商业免费使用：依据 PolyForm Noncommercial License 1.0.0（原文），个人学习、学术研究、非营利及符合协议的公共机构可在严格非商业目的下免费使用。（v1.0.16 及此前历史版本保留发布时的 MIT 许可。）
- 商业授权与离线证书：企业内部生产、商业交付、CI/CD 无头流水线、商用分发或 OEM 用途须取得商业授权（个人 Pro ¥29/年且累计满 3 年自动转永久，或 ¥79 永久买断；团队版 ¥199/席位含无头 CLI；企业站点与信创定制）。官网付款后自动签发数字签名离线 .cdlic 证书。

2. FWPT OneID 可选账号与意见反馈条款
- 核心比对功能免登录离线使用；OneID 仅作为可选账号用于意见反馈与官方回复追踪。您应妥善保管密码，不得发布违法侵权内容；可随时在客户端自助永久注销账号（个人资料 15 个工作日内删除或匿名化，不影响已购离线 .cdlic 证书）。

3. 本地及远程文件操作与责任上限
文件夹同步、三方合并、原地编辑保存、重命名、删除及桌面端远程对比同步（FTP/FTPS、SFTP、WebDAV、S3）会直接修改您选定的本地或远程目标。执行前请核对预览并备份重要数据。对付费商业授权的累计赔偿责任上限不超过您就当前授权周期实际支付的授权费用。

4. 升级、14 日退款与证书吊销机制
- 同主版本（v1.x）内修复与常规迭代免费；付款后 14 个自然日内因重大缺陷导致在受支持系统无法安装/启动且 7 个工作日内无法解决的，支持 100% 全额退款。
- 退款后服务端立即标记对应证书为已吊销；纯离线环境不强制联网校验，联网桌面端支持手动或自愿开启定期在线吊销核验。无论是否联网，退款后均不得继续将该证书用于商业用途。

5. 在线全文与法律适用
适用中华人民共和国法律。在线条款：https://fwpt.cn/cleardiff-terms.html ｜ 商业与支持：admin@fwpt.cn`;

const DESKTOP_EULA_TEXT_EN = `ClearDiff End User License Agreement & Account Terms (Updated: Dec 13, 2026)

1. License Scope & Digitally Signed Offline Certificates
- Noncommercial personal, academic, nonprofit, and qualifying public-sector use is free verbatim under PolyForm Noncommercial License 1.0.0 (v1.0.16 and earlier remain MIT).
- Commercial, enterprise internal production, CI/CD CLI automation, OEM, or monetized use requires a Commercial License (Personal Pro CNY 29/yr auto-upgrading to lifetime after 3 cumulative years or CNY 79 lifetime; Team CNY 199/seat incl. headless CLI; Enterprise custom), delivered as digitally signed offline .cdlic certificates.

2. Optional FWPT OneID Account & Feedback Terms
- Core comparison requires zero login. Desktop users may optionally use FWPT OneID for tracked feedback & replies. Self-service permanent account deletion is available in-app (erased/anonymized within 15 business days; offline .cdlic certificates remain unaffected).

3. Local & Remote File Safety and Liability Cap
Sync, 3-way merge, save, rename, delete, and remote compare/sync (FTP/FTPS, SFTP, WebDAV, S3) modify targets you choose. Always verify previews and maintain backups. Aggregate liability for paid licenses is capped at fees paid for the current term.

4. Upgrades, 14-Day Refund & Revocation
Minor/patch updates within v1.x are free. Full refund within 14 calendar days for verified unresolved critical defects (within 7 business days). Refunded certificates are revoked in the official ledger; offline clients are never forced online while networked clients support optional signed online revocation checks, and continued commercial use of a refunded license is prohibited.

5. Governing Law & Contact
Laws of the People's Republic of China. Online Terms: https://fwpt.cn/cleardiff-terms.html · admin@fwpt.cn`;

const MAS_PRIVACY_TEXT = `明镜比对 ClearDiff（Mac App Store 沙盒版）隐私政策（生效日期：2026 年 12 月 15 日）

一、运营主体
本应用（标识：cn.fwpt.cleardiff）由 fwpt.cn 开发与运营。

二、纯本地沙盒计算与安全书签（零强制登录、零匿名统计）
1. 所有文件夹比较/同步/三方合并、文本与超 64MB 大文件分段比较、三路合并、补丁预览应用、Office/PDF 正文提取、表格/Excel、十六进制与图片像素对比均在 macOS App Sandbox 内纯本地执行，绝不上传任何文件内容或目录路径。
2. 应用通过 macOS 安全作用域书签（Security-Scoped Bookmarks）仅记忆您主动通过系统面板或拖拽授权的文件/目录，以便重启后重新打开已保存会话与最近记录。
3. Mac App Store 版本完全关闭匿名版本统计，不向外部服务器发送任何分析或设备心跳，且完全通过 App Store 渠道分发更新。

三、可选联网功能（仅在用户主动触发时发生）
1. 可选 FWPT OneID 意见反馈：仅当您主动注册/登录反馈账号时使用 HTTPS (PKCE S256) 提交反馈，令牌存放在 macOS 钥匙串中，可随时在应用内一键永久注销账号。
2. 远程对比（FTP/FTPS、SFTP、WebDAV、S3）：仅在您主动配置连接时直连您的目标服务器（SFTP 严格校验 SHA-256 主机指纹），密钥托管在 macOS 钥匙串中。

四、联系与隐私政策全文
在线隐私政策：https://fwpt.cn/cleardiff-privacy.html ｜ 支持邮箱：admin@fwpt.cn`;

const MAS_PRIVACY_TEXT_EN = `ClearDiff (Mac App Store Edition) Privacy Policy (Effective: Dec 15, 2026)

1. Operator
ClearDiff (cn.fwpt.cleardiff) is developed and operated by fwpt.cn.

2. 100% Local Sandboxed Core & Security-Scoped Bookmarks (Zero Telemetry)
- All folder compare/sync/3-way merge, text & >64 MB chunked diff, 3-way text merge, patch preview/apply, Office/PDF body extraction, table/Excel, hex, and picture comparisons run locally inside the macOS App Sandbox. File contents and paths are never uploaded.
- ClearDiff stores macOS Security-Scoped Bookmarks exclusively for files and folders you explicitly choose so Saved Sessions and Recent Comparisons reopen cleanly after restart.
- Anonymous telemetry and external update checks are completely disabled in the Mac App Store edition.

3. Optional User-Initiated Network Features
- Optional FWPT OneID Feedback: Only when you voluntarily sign in to submit tracked feedback (tokens stored in macOS Keychain; permanent in-app account deletion built in).
- Remote Compare (FTP/FTPS, SFTP with TOFU host key verification, WebDAV, S3): Connects directly to your own servers; credentials are stored in macOS Keychain.

4. Contact & Full Policy
https://fwpt.cn/cleardiff-privacy.html · Support: admin@fwpt.cn`;

const MAS_EULA_TEXT = `明镜比对 ClearDiff（Mac App Store 版）使用条款（更新日期：2026 年 12 月 15 日）

1. 许可范围
本应用通过 Apple Mac App Store 分发，同时适用 Apple 标准许可应用最终用户许可协议（Standard EULA）。应用内不含外部授权码机制、无防拷贝锁、无第三方广告与站外支付导流。

2. 文件操作安全提示
文件夹同步、三方合并、原地编辑保存、删除与用户主动发起的远程连接操作会修改您明确授权选定的目标文件或目录。请在大规模同步或删除前核对预览并保留重要数据备份。

3. 技术支持与隐私政策
文档与帮助：https://fwpt.cn/cleardiff-docs.html ｜ 隐私政策：https://fwpt.cn/cleardiff-privacy.html ｜ 邮箱：admin@fwpt.cn`;

const MAS_EULA_TEXT_EN = `ClearDiff (Mac App Store Edition) Terms of Use (Updated: Dec 15, 2026)

1. License
Distributed via the Apple Mac App Store under Apple's Standard Licensed Application End User License Agreement (EULA). Contains zero external license codes, zero copy-protection keys, zero ads, and zero external purchase links.

2. File Safety Notice
Folder sync, 3-way merge, in-place save, delete, and user-initiated Remote Compare operations modify targets you explicitly select. Always review previews and maintain backups of important files.

3. Support & Privacy
Docs: https://fwpt.cn/cleardiff-docs.html · Privacy: https://fwpt.cn/cleardiff-privacy.html · Support: admin@fwpt.cn`;

const HARMONY_NOTICES_SUMMARY = `明镜比对 ClearDiff 开源与第三方组件声明

本应用严格遵守所使用全部开源与标准组件的原始许可协议，不包含任何第三方商业广告、数据追踪、统计分析或推送组件。
所有组件版权均归原权利人所有，完整版权清单与许可条款可查阅官方声明页面（https://fwpt.cn/cleardiff-notices.html）及随附文档。`;

const HARMONY_NOTICES_SUMMARY_EN = `ClearDiff Open-Source & Third-Party Notices

ClearDiff complies with the original open-source licenses of all included standard components and contains zero third-party advertising, analytics, tracking, or push components.
All third-party copyrights belong to their respective authors. Full attribution notices are available at https://fwpt.cn/cleardiff-notices.html and in the accompanying documentation.`;

const THIRD_PARTY_NOTICES_SUMMARY = `明镜比对 ClearDiff 第三方开源组件声明

本软件遵循所使用全部第三方开源组件的原始开源许可协议（主要为 MIT、Apache-2.0、BSD-2-Clause、BSD-3-Clause、ISC、MPL-2.0 与 Unicode-3.0）。
所有组件版权均归其各自权利人所有。完整版权归属清单与许可原文已随官方安装包附带于 THIRD-PARTY-NOTICES.md，也可访问 https://fwpt.cn/cleardiff-notices.html 查阅。`;

const THIRD_PARTY_NOTICES_SUMMARY_EN = `ClearDiff Third-Party Open-Source Notices

ClearDiff complies with the original open-source licenses of all included third-party components (primarily MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, MPL-2.0, and Unicode-3.0).
All third-party copyrights belong to their respective authors. The complete attribution inventory is bundled in THIRD-PARTY-NOTICES.md and published at https://fwpt.cn/cleardiff-notices.html.`;

async function handleOpenLink(url: string) {
  try {
    await openExternalUrl(url);
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

async function handleRevokeHarmonyPrivacy() {
  const ok = await appConfirm(t('revokePrivacyConfirmMsg'), {
    title: t('revokePrivacyConfirmTitle'),
    confirmText: t('revokePrivacyConfirmOk'),
    danger: true,
  });
  if (!ok) return;
  try {
    localStorage.clear();
  } catch {
    // ignore storage error
  }
  const revoked = revokeHarmonyPrivacyConsent();
  if (!revoked) {
    emit('notify', t('revokePrivacyFailed'), 'error');
  }
}

const sessionName = ref('');
const sessionFolder = ref('');
const sessionNotes = ref('');
const sessionNameInputRef = ref<HTMLInputElement | null>(null);

function buildLocalPrefs(src: AppPreferences): AppPreferences {
  return {
    locale: src.locale || 'auto',
    theme: src.theme || 'light',
    fontSize: src.fontSize ?? 13,
    tabSize: src.tabSize ?? 4,
    showLineNumbers: src.showLineNumbers ?? true,
    showWhitespace: src.showWhitespace ?? false,
    wordWrap: src.wordWrap ?? false,
    confirmBeforeDelete: src.confirmBeforeDelete ?? true,
    timestampToleranceSecs: src.timestampToleranceSecs ?? 2,
    editorFontFamily: src.editorFontFamily ?? '',
    checkUpdates: src.checkUpdates ?? true,
    updateChannel: src.updateChannel === 'beta' ? 'beta' : 'stable',
    desktopPrivacyAck: src.desktopPrivacyAck ?? true,
    autoRefresh: src.autoRefresh ?? true,
    viewDefaults: src.viewDefaults ?? {},
    skippedUpdateVersion: src.skippedUpdateVersion ?? '',
    permanentDelete: src.permanentDelete ?? false,
    enableAuditLog: src.enableAuditLog ?? false,
    maxTextFileMb: src.maxTextFileMb ?? 64,
    allowAnonymousTelemetry: src.allowAnonymousTelemetry ?? false,
    onlineLicenseRevocationCheck: src.onlineLicenseRevocationCheck ?? false,
    restoreLastTabs: src.restoreLastTabs ?? true,
    reduceMotion: src.reduceMotion ?? false,
    createBakOnSave: src.createBakOnSave ?? false,
    customKeybindings: { ...(src.customKeybindings ?? {}) },
    diffPalette: { ...(src.diffPalette ?? {}) },
    fileFormatConverters: cloneConverterRules(src.fileFormatConverters),
    alignmentOverrides: Array.isArray(src.alignmentOverrides) ? [...src.alignmentOverrides] : [],
  };
}

const localPrefs = ref<AppPreferences>(buildLocalPrefs(props.preferences));

const FONT_PRESETS = [
  { labelKey: 'prefFontSystemDefault', value: '' },
  { label: 'JetBrains Mono', value: "'JetBrains Mono', monospace" },
  { label: 'Cascadia Code', value: "'Cascadia Code', monospace" },
  { label: 'Fira Code', value: "'Fira Code', monospace" },
  { label: 'Consolas', value: "Consolas, 'Courier New', monospace" },
  { label: 'SF Mono / Menlo', value: "'SF Mono', Menlo, Monaco, monospace" },
];

const dupRootInput = ref('');
const dupScanning = ref(false);
const dupSearched = ref(false);
const dupGroups = shallowRef<DuplicateGroup[]>([]);
const dupError = ref('');
let dupAbortCtrl: AbortController | null = null;
let dupScanSeq = 0;

function cancelDuplicateScan(silent = false) {
  if (dupAbortCtrl) {
    dupAbortCtrl.abort();
    dupAbortCtrl = null;
  }
  dupScanSeq += 1;
  const wasScanning = dupScanning.value;
  dupScanning.value = false;
  if (!silent && wasScanning) {
    emit('notify', tr('已取消重复文件扫描', 'Cancelled duplicate file scan'), 'info');
  }
}

onBeforeUnmount(() => {
  cancelDuplicateScan(true);
});

watch(
  () => props.preferences,
  (next) => {
    localPrefs.value = buildLocalPrefs(next);
  },
  { deep: true },
);

watch(
  () => props.modal,
  async (next, prev) => {
    if (prev === 'duplicates' && next !== 'duplicates') {
      cancelDuplicateScan(true);
    }
    if (next === 'palette') {
      paletteQuery.value = '';
      activeCmdIndex.value = 0;
      await nextTick();
      paletteInputRef.value?.focus();
    } else if (next === 'saveSession') {
      sessionFolder.value = t('sessionFolderDefault');
      await nextTick();
      sessionNameInputRef.value?.focus();
    } else if (next === 'preferences') {
      prefTab.value = 'general';
      prefLegalTab.value = 'privacy';
      recordingActionId.value = null;
      keybindingConflictMsg.value = '';
      converterEditorOpen.value = false;
      convPreviewResult.value = null;
      localPrefs.value = buildLocalPrefs(props.preferences);
      if (isTauriRuntime() && !isMacAppStore.value && ideSnippets.value.length === 0) {
        ideSnippets.value = await getIdeIntegrationSnippets().catch(() => []);
      }
    } else if (next === 'about') {
      aboutLegalTab.value = 'summary';
      if (isMacAppStore.value && !isHarmony.value) {
        void hydrateMasStoreState();
      } else if (!isMacAppStore.value && !isHarmony.value) {
        seatServerUrl.value = props.enterprisePolicy?.floatingLicenseUrl || '';
        void getSeatLeaseStatus()
          .then((st) => {
            seatLease.value = st ?? null;
            emit('seat-lease-updated', st ?? null);
          })
          .catch(() => {
            seatLease.value = null;
          });
      }
    }
  },
  { immediate: true },
);

watch(
  [() => props.modal, prefTab],
  ([modalVal, tabVal]) => {
    if (modalVal === 'preferences' && tabVal === 'updates') {
      if (!isHarmony.value && !isMacAppStore.value) {
        void refreshIdeVcsIntegrations();
      }
      if (!isHarmony.value && isTauriRuntime()) {
        void refreshAuditLog();
      }
    }
  },
);

const commands = computed(() => {
  const list: Array<{ id: string; label: string; icon: string; kbd?: string }> = [
    { id: 'new:folderCompare', label: `${t('cmdNewPrefix')}${t('folderCompare')}`, icon: 'folderCompare' },
    { id: 'new:folderSync', label: `${t('cmdNewPrefix')}${t('folderSync')}`, icon: 'folderSync' },
    { id: 'new:folderMerge', label: `${t('cmdNewPrefix')}${t('folderMerge')}`, icon: 'folderMerge' },
    { id: 'new:textCompare', label: `${t('cmdNewPrefix')}${t('textCompare')}`, icon: 'textCompare' },
    { id: 'new:textEdit', label: `${t('cmdNewPrefix')}${tr('单文件编辑', 'Text Edit')}`, icon: 'edit' },
    { id: 'new:textMerge', label: `${t('cmdNewPrefix')}${t('textMerge')}`, icon: 'textMerge' },
    { id: 'new:patchApply', label: `${t('cmdNewPrefix')}${t('patchApply')}`, icon: 'patchApply' },
    { id: 'new:tableCompare', label: `${t('cmdNewPrefix')}${t('tableCompare')}`, icon: 'tableCompare' },
    { id: 'new:hexCompare', label: `${t('cmdNewPrefix')}${t('hexCompare')}`, icon: 'hexCompare' },
    { id: 'new:pictureCompare', label: `${t('cmdNewPrefix')}${t('pictureCompare')}`, icon: 'pictureCompare' },
    { id: 'new:registryCompare', label: `${t('cmdNewPrefix')}${tr('注册表对比', 'Registry Compare')}`, icon: 'sliders' },
    ...(isMacAppStore.value
      ? []
      : [{ id: 'new:gitCompare', label: `${t('cmdNewPrefix')}${t('gitCompare')}`, icon: 'gitCompare' }]),
    { id: 'action:clipboardCompare', label: t('clipboardCompare'), icon: 'clipboard', kbd: 'Ctrl+Shift+V' },
    { id: 'modal:duplicates', label: `${t('cmdToolPrefix')}${t('duplicateFinder')} (SHA-256)`, icon: 'duplicate' },
    { id: 'tab:home', label: t('cmdGoHome'), icon: 'home' },
    { id: 'tab:reopenClosed', label: t('cmdReopenClosed'), icon: 'refresh', kbd: 'Ctrl+Shift+T' },
    { id: 'tab:duplicateActive', label: t('cmdDuplicateTab'), icon: 'copy' },
    { id: 'tab:closeActive', label: t('cmdCloseActive'), icon: 'close', kbd: 'Ctrl+W' },
    { id: 'tab:closeOthers', label: t('cmdCloseOthers'), icon: 'close' },
    { id: 'tab:closeAll', label: t('cmdCloseAll'), icon: 'close' },
    { id: 'sessions:export', label: t('cmdExportSessions'), icon: 'download' },
    { id: 'sessions:import', label: t('cmdImportSessions'), icon: 'folder' },
    { id: 'demo:folderCompare', label: `${t('cmdDemoPrefix')}${t('folderCompare')}`, icon: 'sparkle' },
    { id: 'demo:folderMerge', label: `${t('cmdDemoPrefix')}${t('folderMerge')}`, icon: 'sparkle' },
    { id: 'demo:textCompare', label: `${t('cmdDemoPrefix')}${t('textCompare')}`, icon: 'sparkle' },
    { id: 'demo:textMerge', label: `${t('cmdDemoPrefix')}${t('textMerge')}`, icon: 'sparkle' },
    { id: 'demo:patchApply', label: `${t('cmdDemoPrefix')}${t('patchApply')}`, icon: 'sparkle' },
    { id: 'demo:tableCompare', label: `${t('cmdDemoPrefix')}${t('tableCompare')}`, icon: 'sparkle' },
    { id: 'demo:hexCompare', label: `${t('cmdDemoPrefix')}${t('hexCompare')}`, icon: 'sparkle' },
    { id: 'demo:pictureCompare', label: `${t('cmdDemoPrefix')}${t('pictureCompare')}`, icon: 'sparkle' },
    ...(isMacAppStore.value
      ? []
      : [{ id: 'demo:gitCompare', label: `${t('cmdDemoPrefix')}${t('gitCompare')}`, icon: 'sparkle' }]),
    { id: 'theme:light', label: `${t('cmdThemePrefix')}${t('themeLight')}`, icon: 'sun' },
    { id: 'theme:dark', label: `${t('cmdThemePrefix')}${t('themeDark')}`, icon: 'moon' },
    { id: 'theme:eyecare', label: `${t('cmdThemePrefix')}${t('themeEyecare')}`, icon: 'leaf' },
    { id: 'lang:toggle', label: t('cmdToggleLang'), icon: 'globe' },
    { id: 'modal:preferences', label: t('cmdOpenPrefs'), icon: 'settings' },
    { id: 'modal:shortcuts', label: t('cmdOpenShortcuts'), icon: 'keyboard', kbd: 'F1' },
    { id: 'modal:about', label: isHarmony.value ? t('privacyAndAbout') : t('about'), icon: 'check' },
  ];
  if (!isHarmony.value) {
    if (!isMacAppStore.value) {
      list.push({ id: 'action:checkUpdates', label: t('cmdCheckUpdates'), icon: 'update' });
    }
    list.push({ id: 'action:exportDiagnostics', label: t('cmdExportDiagnostics'), icon: 'download' });
  }
  return list;
});

type PaletteEntry =
  | {
      kind: 'command';
      key: string;
      id: string;
      label: string;
      subtitle?: string;
      icon: string;
      badge?: string;
      kbd?: string;
      searchText: string;
    }
  | {
      kind: 'saved';
      key: string;
      session: SavedSession;
      label: string;
      subtitle: string;
      icon: string;
      badge: string;
      kbd?: string;
      searchText: string;
    }
  | {
      kind: 'recent';
      key: string;
      recent: RecentComparison;
      label: string;
      subtitle: string;
      icon: string;
      badge: string;
      kbd?: string;
      searchText: string;
    };

const cmdItems = computed<PaletteEntry[]>(() => {
  const entries: PaletteEntry[] = commands.value.map((c) => ({
    kind: 'command',
    key: `cmd:${c.id}`,
    id: c.id,
    label: c.label,
    icon: c.icon,
    kbd: c.kbd,
    searchText: `${c.label} ${c.id}`.toLowerCase(),
  }));

  for (const s of props.sessions ?? []) {
    const pair = [s.leftPath, s.rightPath].filter(Boolean).join(' ⇄ ');
    const subtitle = s.folder ? `${s.folder} · ${pair}` : pair;
    entries.push({
      kind: 'saved',
      key: `saved:${s.id}`,
      session: s,
      label: s.name || pair || sessionKindLabel(s.kind),
      subtitle,
      icon: sessionIconName(s.kind),
      badge: t('cmdSavedBadge'),
      searchText: `${s.name} ${s.folder} ${s.notes} ${s.kind} ${sessionKindLabel(s.kind)} ${s.leftPath} ${s.rightPath} ${s.basePath ?? ''}`.toLowerCase(),
    });
  }

  for (const r of props.recents ?? []) {
    const leftName = basename(r.leftPath) || r.leftPath;
    const rightName = basename(r.rightPath) || r.rightPath;
    const label = [leftName, rightName].filter(Boolean).join(' ⇄ ') || sessionKindLabel(r.kind);
    const subtitle = [r.leftPath, r.rightPath].filter(Boolean).join(' ⇄ ');
    entries.push({
      kind: 'recent',
      key: `recent:${r.id}`,
      recent: r,
      label,
      subtitle,
      icon: sessionIconName(r.kind),
      badge: t('cmdRecentBadge'),
      searchText: `${r.kind} ${sessionKindLabel(r.kind)} ${r.leftPath} ${r.rightPath} ${r.basePath ?? ''}`.toLowerCase(),
    });
  }

  return entries;
});

const filteredCommands = computed<PaletteEntry[]>(() => {
  const q = paletteQuery.value.trim().toLowerCase();
  if (!q) {
    const cmds = cmdItems.value.filter((item) => item.kind === 'command');
    const saved = cmdItems.value.filter((item) => item.kind === 'saved').slice(0, 6);
    const recents = cmdItems.value.filter((item) => item.kind === 'recent').slice(0, 6);
    return [...cmds, ...saved, ...recents];
  }
  const tokens = q.split(/\s+/).filter(Boolean);
  return cmdItems.value.filter((item) => tokens.every((tok) => item.searchText.includes(tok)));
});

watch(filteredCommands, (list) => {
  if (activeCmdIndex.value >= list.length) {
    activeCmdIndex.value = Math.max(0, list.length - 1);
  }
});

function scrollActiveCmdIntoView() {
  void nextTick(() => {
    const el = cmdListRef.value?.querySelector<HTMLElement>('.cmd-item.selected');
    el?.scrollIntoView({ block: 'nearest' });
  });
}

function executePaletteEntry(entry: PaletteEntry) {
  emit('close');
  if (entry.kind === 'command') {
    emit('run-command', entry.id);
  } else if (entry.kind === 'saved') {
    emit('open-saved', entry.session);
  } else {
    emit('open-recent', entry.recent);
  }
}

function handlePaletteKeydown(ev: KeyboardEvent) {
  const len = filteredCommands.value.length;
  if (len === 0) return;
  if (ev.key === 'ArrowDown') {
    ev.preventDefault();
    activeCmdIndex.value = (activeCmdIndex.value + 1) % len;
    scrollActiveCmdIntoView();
  } else if (ev.key === 'ArrowUp') {
    ev.preventDefault();
    activeCmdIndex.value = (activeCmdIndex.value - 1 + len) % len;
    scrollActiveCmdIntoView();
  } else if (ev.key === 'Home') {
    ev.preventDefault();
    activeCmdIndex.value = 0;
    scrollActiveCmdIntoView();
  } else if (ev.key === 'End') {
    ev.preventDefault();
    activeCmdIndex.value = len - 1;
    scrollActiveCmdIntoView();
  } else if (ev.key === 'Enter') {
    ev.preventDefault();
    const chosen = filteredCommands.value[activeCmdIndex.value];
    if (chosen) {
      executePaletteEntry(chosen);
    }
  }
}

const savedViewDefaultsCount = computed(() =>
  Object.keys(localPrefs.value.viewDefaults ?? {}).length,
);

const ALLOWED_THEMES = new Set(['auto', 'light', 'dark', 'eyecare']);
const ALLOWED_LOCALES = new Set<string>(['auto', ...SUPPORTED_LOCALES]);

async function handleExportPreferences() {
  try {
    const payload = JSON.stringify(
      {
        format: 'cleardiff-preferences',
        version: 1,
        exportedAt: new Date().toISOString(),
        preferences: localPrefs.value,
      },
      null,
      2,
    );
    const saved = await saveExportReport(
      'cleardiff-preferences.json',
      payload,
      'JSON',
      ['json'],
    );
    if (saved) {
      emit('notify', t('prefSettingsExported', { path: saved }), 'success');
    }
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

function applyImportedPreferencesJson(rawText: string) {
  let parsed: unknown;
  try {
    parsed = JSON.parse(rawText);
  } catch {
    emit('notify', t('prefSettingsImportInvalid'), 'error');
    return;
  }
  if (!parsed || typeof parsed !== 'object') {
    emit('notify', t('prefSettingsImportInvalid'), 'error');
    return;
  }
  const obj = parsed as Record<string, unknown>;
  const src =
    obj.format === 'cleardiff-preferences' && obj.preferences && typeof obj.preferences === 'object'
      ? (obj.preferences as Record<string, unknown>)
      : obj;

  const next = buildLocalPrefs(localPrefs.value);
  if (typeof src.locale === 'string' && ALLOWED_LOCALES.has(src.locale)) {
    next.locale = src.locale as AppPreferences['locale'];
  }
  if (typeof src.theme === 'string' && ALLOWED_THEMES.has(src.theme)) {
    next.theme = src.theme as AppPreferences['theme'];
  }
  if (typeof src.fontSize === 'number' && Number.isFinite(src.fontSize)) {
    next.fontSize = Math.min(24, Math.max(10, Math.round(src.fontSize)));
  }
  if (src.tabSize === 2 || src.tabSize === 4 || src.tabSize === 8) {
    next.tabSize = src.tabSize;
  }
  if (typeof src.timestampToleranceSecs === 'number' && Number.isFinite(src.timestampToleranceSecs)) {
    next.timestampToleranceSecs = Math.min(60, Math.max(0, Math.round(src.timestampToleranceSecs)));
  }
  if (typeof src.editorFontFamily === 'string') {
    next.editorFontFamily = src.editorFontFamily.slice(0, 200);
  }
  if (typeof src.showLineNumbers === 'boolean') next.showLineNumbers = src.showLineNumbers;
  if (typeof src.showWhitespace === 'boolean') next.showWhitespace = src.showWhitespace;
  if (typeof src.wordWrap === 'boolean') next.wordWrap = src.wordWrap;
  if (typeof src.confirmBeforeDelete === 'boolean') next.confirmBeforeDelete = src.confirmBeforeDelete;
  if (typeof src.autoRefresh === 'boolean') next.autoRefresh = src.autoRefresh;
  if (typeof src.restoreLastTabs === 'boolean') next.restoreLastTabs = src.restoreLastTabs;
  if (typeof src.reduceMotion === 'boolean') next.reduceMotion = src.reduceMotion;
  if (typeof src.createBakOnSave === 'boolean') next.createBakOnSave = src.createBakOnSave;
  if (src.customKeybindings && typeof src.customKeybindings === 'object' && !Array.isArray(src.customKeybindings)) {
    const cleanKb: Record<string, string> = {};
    for (const [k, v] of Object.entries(src.customKeybindings as Record<string, unknown>)) {
      if (typeof v === 'string' && v.trim()) cleanKb[k] = v.trim().slice(0, 48);
    }
    next.customKeybindings = cleanKb;
  }
  if (src.diffPalette && typeof src.diffPalette === 'object' && !Array.isArray(src.diffPalette)) {
    const pal = src.diffPalette as Record<string, unknown>;
    const cleanPal: DiffColorPalette = {};
    for (const field of PALETTE_FIELDS.value) {
      const raw = pal[field.key];
      if (typeof raw === 'string' && /^#[0-9a-fA-F]{6}$/.test(raw.trim())) {
        cleanPal[field.key] = raw.trim();
      }
    }
    next.diffPalette = cleanPal;
  }
  if (Array.isArray(src.fileFormatConverters)) {
    next.fileFormatConverters = cloneConverterRules(src.fileFormatConverters as FileFormatConversionRule[]);
  }
  if (!isPolicyLocked('permanentDelete') && typeof src.permanentDelete === 'boolean') {
    next.permanentDelete = src.permanentDelete;
  }
  if (!isPolicyLocked('checkUpdates') && typeof src.checkUpdates === 'boolean') {
    next.checkUpdates = src.checkUpdates;
  }
  if (!isPolicyLocked('enableAuditLog') && typeof src.enableAuditLog === 'boolean') {
    next.enableAuditLog = src.enableAuditLog;
  }
  if (!isPolicyLocked('maxTextFileMb') && typeof src.maxTextFileMb === 'number' && Number.isFinite(src.maxTextFileMb)) {
    const cap = props.enterprisePolicy?.maxTextFileMb || 256;
    next.maxTextFileMb = Math.min(cap, Math.max(16, Math.round(src.maxTextFileMb)));
  }
  localPrefs.value = next;
  emit('save-preferences', { ...next });
  emit('notify', t('prefSettingsImported'), 'success');
}

async function handleImportPreferences() {
  try {
    if (isTauriRuntime()) {
      const picked = await pickFile(t('prefImportSettings'), 'JSON', ['json']);
      if (!picked) return;
      const doc = await readTextFile(picked);
      applyImportedPreferencesJson(doc.content);
      return;
    }
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = '.json,application/json';
    input.onchange = async () => {
      const file = input.files?.[0];
      if (!file) return;
      const text = await file.text();
      applyImportedPreferencesJson(text);
    };
    input.click();
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

const selectedFontPreset = computed({
  get() {
    const cur = (localPrefs.value.editorFontFamily ?? '').trim();
    const match = FONT_PRESETS.find((p) => p.value === cur);
    return match ? match.value : '__custom__';
  },
  set(val: string) {
    if (val !== '__custom__') {
      localPrefs.value.editorFontFamily = val;
    }
  },
});

const DUP_PAGE_SIZE = 100;
const dupDisplayLimit = ref(DUP_PAGE_SIZE);
const visibleDupGroups = computed(() => dupGroups.value.slice(0, dupDisplayLimit.value));

const dupWastedBytes = computed(() =>
  dupGroups.value.reduce((acc, g) => acc + g.size * Math.max(0, g.paths.length - 1), 0),
);

async function browseDupFolder() {
  const title = tr('选择要扫描重复文件的文件夹', 'Select Folder to Scan for Duplicates');
  const picked = await pickFolder(title);
  if (!picked) return;
  dupRootInput.value = picked;
  await scanDuplicates();
}

async function scanDuplicates() {
  const root = dupRootInput.value.trim();
  if (!root) return;
  cancelDuplicateScan(true);
  const abortCtrl = new AbortController();
  dupAbortCtrl = abortCtrl;
  const seq = ++dupScanSeq;
  dupScanning.value = true;
  dupError.value = '';
  dupSearched.value = false;
  try {
    const groups = await findDuplicateFiles(root, { signal: abortCtrl.signal });
    if (seq !== dupScanSeq) return;
    dupDisplayLimit.value = DUP_PAGE_SIZE;
    dupGroups.value = groups;
    dupSearched.value = true;
  } catch (err) {
    if ((err as { name?: string })?.name === 'AbortError' || seq !== dupScanSeq) {
      return;
    }
    const msg = formatUserError(err);
    dupError.value = msg;
    emit('notify', msg, 'error');
  } finally {
    if (dupAbortCtrl === abortCtrl) {
      dupAbortCtrl = null;
    }
    if (seq === dupScanSeq) {
      dupScanning.value = false;
    }
  }
}

async function handleRevealPath(p: string) {
  try {
    const mode = await revealInExplorer(p);
    if (mode === 'copied') {
      emit('notify', t('dupCopiedPath', { path: p }), 'info');
    }
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

async function removeDuplicateFile(groupSha: string, filePath: string) {
  const permanent = isHarmony.value || !isTauriRuntime() || Boolean(props.preferences.permanentDelete);
  if (props.preferences.confirmBeforeDelete !== false || permanent) {
    const warnMsg = permanent
      ? t('dupPermWarn', { path: filePath })
      : `${t('dupDeleteConfirm')}\n${filePath}`;
    const ok = await appConfirm(warnMsg, {
      title: permanent ? t('dupConfirmPermTitle') : t('dupConfirmDelTitle'),
      danger: true,
    });
    if (!ok) return;
  }
  try {
    await deletePath(filePath, permanent);
    dupGroups.value = dupGroups.value
      .map((g) => (g.sha256 === groupSha ? { ...g, paths: g.paths.filter((p) => p !== filePath) } : g))
      .filter((g) => g.paths.length >= 2);
    emit('notify', `${t('dupDeletedToast')}: ${filePath}`, 'success');
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

function submitSaveSession() {
  const finalName = sessionName.value.trim() || `${sessionKindLabel(props.saveDraft.kind)} ${new Date().toLocaleTimeString()}`;
  const finalFolder = sessionFolder.value.trim() || t('sessionFolderDefault');
  emit('save-session-confirm', finalName, finalFolder, sessionNotes.value.trim());
  sessionName.value = '';
  sessionNotes.value = '';
}

function applyPreferences() {
  const sanitized: AppPreferences = {
    ...localPrefs.value,
    fontSize: Math.min(24, Math.max(10, Number(localPrefs.value.fontSize) || 13)),
    tabSize: Math.min(16, Math.max(1, Number(localPrefs.value.tabSize) || 4)),
    timestampToleranceSecs: Math.min(3600, Math.max(0, Number(localPrefs.value.timestampToleranceSecs) || 0)),
    editorFontFamily: (localPrefs.value.editorFontFamily ?? '').trim(),
    maxTextFileMb: Math.min(512, Math.max(16, Number(localPrefs.value.maxTextFileMb) || 64)),
  };
  emit('save-preferences', sanitized);
  emit('close');
}
</script>

<template>
  <div v-if="modal" class="modal-backdrop" @mousedown.self="emit('close')">
    <!-- Command Palette -->
    <div v-if="modal === 'palette'" class="modal-card" role="dialog" aria-modal="true">
      <div class="modal-header">
        <span><Icon name="search" :size="15" /> {{ t('commandPalette') }} (Ctrl+K)</span>
        <button class="btn ghost sm" :title="t('close')" :aria-label="t('close')" @click="emit('close')">
          <Icon name="close" :size="14" />
        </button>
      </div>
      <div class="modal-body" style="padding: 12px">
        <input
          ref="paletteInputRef"
          v-model="paletteQuery"
          class="input"
          style="width: 100%; height: 32px; margin-bottom: 10px"
          :placeholder="t('searchPlaceholder')"
          @keydown="handlePaletteKeydown"
        />
        <div ref="cmdListRef" class="cmd-list" role="listbox">
          <button
            v-for="(c, idx) in filteredCommands"
            :key="c.key"
            class="cmd-item"
            :class="{ selected: idx === activeCmdIndex }"
            role="option"
            :aria-selected="idx === activeCmdIndex"
            @mouseenter="activeCmdIndex = idx"
            @click="executePaletteEntry(c)"
          >
            <Icon :name="c.icon" :size="14" style="flex-shrink: 0" />
            <span class="cmd-main">
              <span class="cmd-title">{{ c.label }}</span>
              <span v-if="c.subtitle" class="cmd-sub mono">{{ c.subtitle }}</span>
            </span>
            <span v-if="c.badge" class="cmd-badge" :class="c.kind">{{ c.badge }}</span>
            <kbd v-if="c.kbd" class="cmd-kbd">{{ c.kbd }}</kbd>
          </button>
          <div v-if="filteredCommands.length === 0" class="cmd-empty">{{ t('cmdNoMatches') }}</div>
        </div>
      </div>
    </div>

    <!-- Save Session Modal -->
    <div v-else-if="modal === 'saveSession'" class="modal-card" role="dialog" aria-modal="true">
      <div class="modal-header">
        <span>{{ t('saveSession') }}</span>
        <button class="btn ghost sm" :title="t('close')" :aria-label="t('close')" @click="emit('close')">
          <Icon name="close" :size="14" />
        </button>
      </div>
      <form class="modal-body form-stack" @submit.prevent="submitSaveSession">
        <label class="form-row">
          <span>{{ t('sessionNameLabel') }}</span>
          <input
            ref="sessionNameInputRef"
            v-model="sessionName"
            class="input"
            :placeholder="t('sessionNamePlaceholder')"
          />
        </label>
        <label class="form-row">
          <span>{{ t('sessionFolderLabel') }}</span>
          <input v-model="sessionFolder" class="input" />
        </label>
        <div class="form-meta mono">
          <div>{{ t('leftSide') }}: {{ saveDraft.leftPath || '-' }}</div>
          <div>{{ t('rightSide') }}: {{ saveDraft.rightPath || '-' }}</div>
          <div v-if="saveDraft.basePath">{{ t('baseSide') }}: {{ saveDraft.basePath }}</div>
          <div v-if="saveDraft.outputPath">{{ t('outputSide') }}: {{ saveDraft.outputPath }}</div>
        </div>
        <label class="form-row">
          <span>{{ t('sessionNotesLabel') }}</span>
          <input v-model="sessionNotes" class="input" :placeholder="t('sessionNotesPlaceholder')" />
        </label>
        <div class="modal-footer modal-footer-inline">
          <button type="button" class="btn" @click="emit('close')">{{ t('cancel') }}</button>
          <button type="submit" class="btn primary">{{ t('save') }}</button>
        </div>
      </form>
    </div>

    <!-- Preferences Modal (3-Tab Studio Settings: General, Updates & Integration, Privacy & Terms) -->
    <div v-else-if="modal === 'preferences'" class="modal-card modal-prefs" role="dialog" aria-modal="true">
      <div class="modal-header">
        <span><Icon name="settings" :size="15" /> {{ t('preferences') }}</span>
        <button class="btn ghost sm" :title="t('close')" :aria-label="t('close')" @click="emit('close')">
          <Icon name="close" :size="14" />
        </button>
      </div>
      <div class="pref-tabs-bar" role="tablist">
        <button
          type="button"
          role="tab"
          class="pref-tab-btn"
          :class="{ active: prefTab === 'general' }"
          :aria-selected="prefTab === 'general'"
          @click="prefTab = 'general'"
        >
          {{ t('prefTabGeneral') }}
        </button>
        <button
          type="button"
          role="tab"
          class="pref-tab-btn"
          data-testid="pref-tab-advanced"
          :class="{ active: prefTab === 'advanced' }"
          :aria-selected="prefTab === 'advanced'"
          @click="prefTab = 'advanced'"
        >
          {{ tr('快捷键与转换器', 'Keybindings & Converters') }}
        </button>
        <button
          type="button"
          role="tab"
          class="pref-tab-btn"
          data-testid="pref-tab-updates"
          :class="{ active: prefTab === 'updates' }"
          :aria-selected="prefTab === 'updates'"
          @click="prefTab = 'updates'"
        >
          {{ t('prefTabUpdatesSecurity') }}
        </button>
        <button
          type="button"
          role="tab"
          class="pref-tab-btn"
          :class="{ active: prefTab === 'legal' }"
          :aria-selected="prefTab === 'legal'"
          @click="prefTab = 'legal'"
        >
          {{ t('prefTabLegalTerms') }}
        </button>
      </div>

      <div class="modal-body form-stack">
        <div v-if="enterprisePolicy?.active" class="form-meta" style="border-color: var(--accent)">
          🔒 {{ t('policyBannerActive', { org: enterprisePolicy.organizationName || 'IT' }) }}
        </div>

        <!-- Tab 1: General & Display -->
        <template v-if="prefTab === 'general'">
          <div class="pref-grid-2">
            <label class="form-row">
              <span>{{ t('prefLocale') }}</span>
              <select v-model="localPrefs.locale" class="select">
                <option value="auto">{{ t('prefLocaleAuto') }}</option>
                <option v-for="loc in SUPPORTED_LOCALES" :key="loc" :value="loc">
                  {{ localeNativeName(loc) }}
                </option>
              </select>
            </label>
            <label class="form-row">
              <span>{{ t('prefTheme') }}</span>
              <select v-model="localPrefs.theme" class="select">
                <option value="auto">{{ t('themeAuto') }}</option>
                <option value="light">{{ t('themeLight') }}</option>
                <option value="dark">{{ t('themeDark') }}</option>
                <option value="eyecare">{{ t('themeEyecare') }}</option>
              </select>
            </label>
          </div>

          <label class="form-row">
            <span>{{ t('prefFontFamily') }}</span>
            <div class="pref-font-row">
              <select v-model="selectedFontPreset" class="select">
                <option v-for="p in FONT_PRESETS" :key="p.value" :value="p.value">
                  {{ p.labelKey ? t(p.labelKey) : p.label }}
                </option>
                <option value="__custom__">{{ t('customEllipsis') }}</option>
              </select>
              <input
                v-model="localPrefs.editorFontFamily"
                class="input mono"
                :placeholder="t('prefFontCustomPlaceholder')"
              />
            </div>
          </label>

          <div class="pref-grid-3">
            <label class="form-row">
              <span>{{ t('prefFontSize') }}</span>
              <input v-model.number="localPrefs.fontSize" type="number" min="10" max="24" class="input" />
            </label>
            <label class="form-row">
              <span>{{ t('prefTabSize') }}</span>
              <select v-model.number="localPrefs.tabSize" class="select">
                <option :value="2">2</option>
                <option :value="4">4</option>
                <option :value="8">8</option>
              </select>
            </label>
            <label class="form-row">
              <span>{{ t('prefTimestampTol') }}</span>
              <input v-model.number="localPrefs.timestampToleranceSecs" type="number" min="0" max="60" class="input" />
            </label>
          </div>

          <div class="pref-checks">
            <label class="form-check">
              <input v-model="localPrefs.showLineNumbers" type="checkbox" /> {{ t('prefShowLineNumbers') }}
            </label>
            <label class="form-check">
              <input v-model="localPrefs.showWhitespace" type="checkbox" /> {{ t('prefShowWhitespace') }}
            </label>
            <label class="form-check">
              <input v-model="localPrefs.wordWrap" type="checkbox" /> {{ t('prefWordWrap') }}
            </label>
            <label class="form-check">
              <input v-model="localPrefs.restoreLastTabs" type="checkbox" /> {{ t('prefRestoreLastTabs') }}
            </label>
            <label class="form-check">
              <input v-model="localPrefs.reduceMotion" type="checkbox" /> {{ t('prefReduceMotion') }}
            </label>
            <label class="form-check">
              <input v-model="localPrefs.confirmBeforeDelete" type="checkbox" /> {{ t('prefConfirmBeforeDelete') }}
            </label>
            <label class="form-check">
              <input
                v-model="localPrefs.createBakOnSave"
                type="checkbox"
                data-testid="pref-create-bak-on-save"
              />
              {{ tr('保存修改文件前自动生成 .bak 备份', 'Auto-create .bak backup before saving') }}
            </label>
            <label v-if="!isHarmony" class="form-check">
              <input v-model="localPrefs.permanentDelete" type="checkbox" :disabled="isPolicyLocked('permanentDelete')" />
              {{ t('prefPermanentDelete') }}
              <span v-if="isPolicyLocked('permanentDelete')" class="stat-pill amber">{{ t('policyLockedTag') }}</span>
            </label>
            <label v-if="!isHarmony" class="form-check">
              <input v-model="localPrefs.autoRefresh" type="checkbox" /> {{ t('prefAutoRefresh') }}
            </label>
            <div v-if="!isHarmony" class="pref-channel-row" style="padding-left: 0; margin-top: 2px">
              <span>
                {{ t('prefMaxTextFileMb') }}
                <span v-if="isPolicyLocked('maxTextFileMb')" class="stat-pill amber">{{ t('policyLockedTag') }}</span>
              </span>
              <input
                v-model.number="localPrefs.maxTextFileMb"
                type="number"
                min="16"
                :max="enterprisePolicy?.maxTextFileMb || 256"
                :disabled="isPolicyLocked('maxTextFileMb')"
                class="input"
                style="width: 110px"
              />
            </div>
          </div>

          <div v-if="savedViewDefaultsCount > 0" class="pref-reset-row">
            <button type="button" class="btn sm" @click="emit('reset-view-defaults')">
              <Icon name="refresh" :size="12" /> {{ t('prefViewDefaultsReset') }} ({{ savedViewDefaultsCount }})
            </button>
          </div>

          <!-- B18: Custom Diff Highlight Color Palette -->
          <div class="pref-shell-card pref-wizard-card" data-testid="diff-palette-panel">
            <div class="pref-wizard-head">
              <div class="pref-shell-info">
                <div class="pref-shell-title">
                  <span>{{ tr('自定义差异高亮配色', 'Custom Diff Highlight Palette') }}</span>
                </div>
                <div class="pref-shell-desc">
                  {{
                    tr(
                      '按需覆盖新增、删除、修改、次要差异与冲突行的背景色，未设置时自动跟随当前主题。',
                      'Override background highlight colors for added, removed, modified, unimportant, and conflict lines; unset items follow the active theme.',
                    )
                  }}
                </div>
              </div>
              <button
                type="button"
                class="btn sm"
                data-testid="btn-diff-palette-reset"
                @click="resetDiffPaletteDefaults"
              >
                <Icon name="refresh" :size="12" /> {{ tr('恢复默认配色', 'Reset Defaults') }}
              </button>
            </div>
            <div class="pref-palette-grid">
              <div v-for="field in PALETTE_FIELDS" :key="field.key" class="pref-palette-row">
                <span class="pref-palette-label">{{ field.label }}</span>
                <div class="pref-palette-ctrl">
                  <input
                    type="color"
                    class="pref-color-input"
                    :data-testid="`palette-color-${field.key}`"
                    :value="palettePickerHex(field.key, field.fallbackHex)"
                    @input="setPaletteField(field.key, ($event.target as HTMLInputElement).value)"
                  />
                  <span class="mono pref-palette-hex">
                    {{ localPrefs.diffPalette?.[field.key] || tr('主题默认', 'Default') }}
                  </span>
                  <button
                    v-if="localPrefs.diffPalette?.[field.key]"
                    type="button"
                    class="btn ghost sm"
                    :title="tr('恢复此项默认颜色', 'Reset color')"
                    @click="clearPaletteField(field.key)"
                  >
                    <Icon name="close" :size="11" />
                  </button>
                </div>
              </div>
            </div>
          </div>
        </template>

        <!-- Tab 2: Custom Keybindings & External File Format Converters (B10 & B18) -->
        <template v-else-if="prefTab === 'advanced'">
          <!-- B18: Custom Keybindings Remapper -->
          <div class="pref-shell-card pref-wizard-card" data-testid="keybindings-remapper">
            <div class="pref-wizard-head">
              <div class="pref-shell-info">
                <div class="pref-shell-title">
                  <span>{{ tr('自定义快捷键映射', 'Custom Keybindings') }}</span>
                </div>
                <div class="pref-shell-desc">
                  {{
                    tr(
                      '点击任意快捷键按钮后直接按下新组合键即可录制，自动检测按键冲突（按 Esc 取消）。',
                      'Click any shortcut badge and press a new key combination to record it with automatic conflict detection (Esc to cancel).',
                    )
                  }}
                </div>
              </div>
              <button
                type="button"
                class="btn sm"
                data-testid="btn-keybindings-reset"
                @click="resetAllKeybindings"
              >
                <Icon name="refresh" :size="12" /> {{ tr('恢复默认快捷键', 'Reset Defaults') }}
              </button>
            </div>

            <div v-if="keybindingConflictMsg" class="dup-err" role="alert">
              {{ keybindingConflictMsg }}
            </div>

            <div class="pref-kb-table-wrap">
              <table class="pref-data-table">
                <thead>
                  <tr>
                    <th>{{ tr('功能操作', 'Action') }}</th>
                    <th style="width: 190px">{{ tr('当前快捷键', 'Shortcut') }}</th>
                    <th style="width: 72px; text-align: right">{{ tr('重置', 'Reset') }}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="act in KEYBINDING_ACTIONS" :key="act.id">
                    <td>{{ act.label }}</td>
                    <td>
                      <button
                        type="button"
                        class="btn sm mono pref-kb-btn"
                        :class="{ active: recordingActionId === act.id }"
                        :data-testid="`kb-record-${act.id}`"
                        @click="startRecordingKeybinding(act.id)"
                        @keydown="handleRecordKeydown($event, act.id)"
                      >
                        {{
                          recordingActionId === act.id
                            ? tr('请按下组合键...', 'Press keys...')
                            : effectiveKeybinding(act.id)
                        }}
                      </button>
                    </td>
                    <td style="text-align: right">
                      <button
                        v-if="localPrefs.customKeybindings?.[act.id]"
                        type="button"
                        class="btn ghost sm"
                        :title="tr('恢复默认', 'Reset')"
                        @click="clearSingleKeybinding(act.id)"
                      >
                        <Icon name="refresh" :size="11" />
                      </button>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>

          <!-- B10: File Format Converters Pipeline -->
          <div class="pref-shell-card pref-wizard-card" data-testid="file-converters-panel">
            <div class="pref-wizard-head">
              <div class="pref-shell-info">
                <div class="pref-shell-title">
                  <span>{{ tr('文件格式转换器', 'File Format Converters') }}</span>
                </div>
                <div class="pref-shell-desc">
                  {{
                    tr(
                      '对比前自动将特定格式转换为可读文本（内置 .ipynb 解析器；桌面端可按需启用外部命令行工具，安全超时保护）。',
                      'Automatically convert structured or binary formats to readable text before comparing (built-in .ipynb parser; optional external CLI rules on desktop).',
                    )
                  }}
                </div>
              </div>
              <div style="display: flex; gap: 6px; flex-wrap: wrap">
                <button
                  type="button"
                  class="btn sm primary"
                  data-testid="btn-converter-add"
                  @click="openNewConverterForm"
                >
                  <Icon name="plus" :size="12" /> {{ tr('新增规则', 'Add Rule') }}
                </button>
                <button
                  type="button"
                  class="btn sm"
                  :disabled="convPreviewBusy"
                  data-testid="btn-converter-test-any"
                  @click="handleTestConversion()"
                >
                  {{ convPreviewBusy ? tr('转换中...', 'Converting...') : tr('测试转换预览', 'Test Conversion') }}
                </button>
                <button type="button" class="btn sm ghost" @click="resetConverterPresets">
                  {{ tr('恢复预设', 'Restore Presets') }}
                </button>
              </div>
            </div>

            <div class="pref-wizard-list">
              <div
                v-for="rule in localPrefs.fileFormatConverters ?? []"
                :key="rule.id"
                class="pref-wizard-row"
              >
                <label class="form-check" style="margin-right: 4px">
                  <input v-model="rule.enabled" type="checkbox" />
                </label>
                <div class="pref-wizard-tool">
                  <div class="pref-wizard-tool-top">
                    <strong>{{ rule.name }}</strong>
                    <span class="stat-pill blue mono">.{{ rule.extensions.join(', .') }}</span>
                    <span v-if="rule.builtin" class="stat-pill green">{{ tr('内置', 'Built-in') }}</span>
                    <span v-else class="stat-pill mono">{{ rule.timeoutSecs }}s</span>
                  </div>
                  <div v-if="!rule.builtin" class="pref-wizard-detail mono">
                    {{ rule.command }} {{ rule.args.join(' ') }}
                  </div>
                </div>
                <div style="display: flex; gap: 4px; flex-shrink: 0">
                  <button
                    type="button"
                    class="btn sm"
                    :disabled="convPreviewBusy"
                    @click="handleTestConversion(rule)"
                  >
                    {{ tr('测试转换预览', 'Test Conversion') }}
                  </button>
                  <button
                    type="button"
                    class="btn sm ghost"
                    :title="tr('编辑规则', 'Edit Rule')"
                    @click="openEditConverterForm(rule)"
                  >
                    <Icon name="edit" :size="12" />
                  </button>
                  <button
                    v-if="!rule.builtin"
                    type="button"
                    class="btn sm ghost danger"
                    :title="tr('删除规则', 'Delete Rule')"
                    @click="deleteConverterRule(rule.id)"
                  >
                    <Icon name="trash" :size="12" />
                  </button>
                </div>
              </div>
            </div>

            <!-- Inline Add/Edit Converter Rule Form -->
            <div v-if="converterEditorOpen" class="pref-conv-editor" data-testid="converter-rule-editor">
              <div class="pref-grid-2">
                <label class="form-row">
                  <span>{{ tr('规则名称', 'Rule Name') }}</span>
                  <input v-model="convFormName" class="input" placeholder="Custom Decoder (.dat)" />
                </label>
                <label class="form-row">
                  <span>{{ tr('扩展名（逗号分隔）', 'Extensions (comma-separated)') }}</span>
                  <input v-model="convFormExtensions" class="input mono" placeholder="plist, pb, sqlite" />
                </label>
              </div>
              <div class="pref-grid-3">
                <label class="form-row">
                  <span>{{ tr('命令', 'Command') }}</span>
                  <input v-model="convFormCommand" class="input mono" placeholder="sqlite3" />
                </label>
                <label class="form-row">
                  <span>{{ tr('参数（可用 {input}）', 'Arguments ({input} placeholder)') }}</span>
                  <input v-model="convFormArgs" class="input mono" placeholder="-readonly {input} .dump" />
                </label>
                <label class="form-row">
                  <span>{{ tr('超时 (秒)', 'Timeout (s)') }}</span>
                  <input v-model.number="convFormTimeout" type="number" min="2" max="120" class="input" />
                </label>
              </div>
              <div style="display: flex; align-items: center; justify-content: space-between; gap: 8px">
                <label class="form-check">
                  <input v-model="convFormEnabled" type="checkbox" />
                  {{ tr('启用此转换规则', 'Enable this converter rule') }}
                </label>
                <div style="display: flex; gap: 6px">
                  <button type="button" class="btn sm" @click="converterEditorOpen = false">
                    {{ t('cancel') }}
                  </button>
                  <button type="button" class="btn sm primary" @click="saveConverterForm">
                    {{ t('save') }}
                  </button>
                </div>
              </div>
            </div>

            <!-- Test Conversion Preview Result -->
            <div v-if="convPreviewResult" class="pref-conv-preview" data-testid="converter-preview-result">
              <div class="pref-conv-preview-head">
                <span>
                  <strong>{{ convPreviewResult.ruleName }}</strong>
                  · <span class="mono">{{ basename(convPreviewFile) }}</span>
                </span>
                <div style="display: flex; gap: 6px; align-items: center">
                  <span class="stat-pill blue mono">{{ convPreviewResult.suggestedLanguage }}</span>
                  <span class="stat-pill mono">{{ convPreviewResult.elapsedMs }} ms</span>
                  <span v-if="convPreviewResult.truncated" class="stat-pill amber">
                    {{ tr('已截断预览', 'Truncated') }}
                  </span>
                  <button type="button" class="btn ghost sm" @click="convPreviewResult = null">
                    <Icon name="close" :size="11" />
                  </button>
                </div>
              </div>
              <pre class="pref-conv-preview-pre mono">{{ convPreviewResult.content.slice(0, 4000) }}</pre>
            </div>
          </div>
        </template>

        <!-- Tab 2: Updates, Security & Integration -->
        <template v-else-if="prefTab === 'updates'">
          <div v-if="!isHarmony && !isMacAppStore" class="pref-shell-card" style="flex-direction: column; align-items: stretch; gap: 10px">
            <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap">
              <label class="form-check">
                <input v-model="localPrefs.checkUpdates" type="checkbox" :disabled="isPolicyLocked('checkUpdates')" />
                <strong>{{ t('prefCheckUpdates') }}</strong>
                <span v-if="isPolicyLocked('checkUpdates')" class="stat-pill amber">{{ t('policyLockedTag') }}</span>
              </label>
              <button type="button" class="btn sm" :disabled="checkingUpdates || isPolicyLocked('checkUpdates')" @click="emit('check-updates')">
                <Icon name="update" :size="12" />
                {{ checkingUpdates ? t('checkingUpdates') : t('checkUpdates') }}
              </button>
            </div>
            <div class="pref-channel-row" style="padding-left: 0">
              <span>{{ t('prefUpdateChannel') }}</span>
              <select v-model="localPrefs.updateChannel" class="select" style="width: 190px">
                <option value="stable">{{ t('prefChannelStable') }}</option>
                <option value="beta">{{ t('prefChannelBeta') }}</option>
              </select>
            </div>
          </div>

          <div class="pref-checks">
            <label v-if="!isHarmony && !isMacAppStore" class="form-check">
              <input
                v-model="localPrefs.allowAnonymousTelemetry"
                type="checkbox"
                :disabled="isPolicyLocked('checkUpdates')"
              />
              {{ t('prefAllowTelemetry') }}
            </label>
            <label v-if="!isHarmony && !isMacAppStore && isTauriRuntime()" class="form-check">
              <input
                v-model="localPrefs.onlineLicenseRevocationCheck"
                type="checkbox"
                :disabled="isPolicyLocked('checkUpdates')"
              />
              {{ t('prefOnlineRevocationCheck') }}
            </label>
            <div v-if="!isHarmony && isTauriRuntime()" class="pref-channel-row" style="padding-left: 0">
              <label class="form-check">
                <input v-model="localPrefs.enableAuditLog" type="checkbox" :disabled="isPolicyLocked('enableAuditLog')" />
                {{ t('prefEnableAuditLog') }}
                <span v-if="isPolicyLocked('enableAuditLog')" class="stat-pill amber">{{ t('policyLockedTag') }}</span>
              </label>
              <button type="button" class="btn sm" :disabled="auditBusy" @click="handleVerifyAuditLog">
                {{ t('prefAuditVerifyBtn') }}
              </button>
            </div>
          </div>

          <!-- A6: Audit Log Viewer Table (Desktop only) -->
          <div
            v-if="!isHarmony && isTauriRuntime()"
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

          <div v-if="shellMenuStatus?.supported" class="pref-shell-card">
            <div class="pref-shell-info">
              <div class="pref-shell-title">
                <span>{{ t('osContextMenuTitle') }}</span>
                <span class="stat-pill" :class="shellMenuStatus.registered ? 'green' : ''">
                  {{ shellMenuStatus.registered ? t('osContextMenuEnabled') : t('osContextMenuDisabled') }}
                </span>
              </div>
              <div class="pref-shell-desc">{{ t('osContextMenuDesc') }}</div>
            </div>
            <button
              type="button"
              class="btn sm"
              :class="shellMenuStatus.registered ? '' : 'primary'"
              :disabled="shellMenuBusy"
              @click="emit('toggle-shell-menu')"
            >
              {{ shellMenuBusy ? t('osContextMenuBusy') : shellMenuStatus.registered ? t('osContextMenuRemove') : t('osContextMenuEnable') }}
            </button>
          </div>

          <div v-if="!isHarmony && isTauriRuntime()" class="pref-shell-card">
            <div class="pref-shell-info">
              <div class="pref-shell-title"><span>{{ t('prefMigrationTitle') }}</span></div>
              <div class="pref-shell-desc">{{ t('prefMigrationDesc') }}</div>
            </div>
            <button type="button" class="btn sm" :disabled="importBusy" @click="handleImportExternalConfig">
              <Icon name="folder" :size="12" /> {{ t('prefMigrationBtn') }}
            </button>
          </div>

          <div
            v-if="!isHarmony && !isMacAppStore"
            class="pref-shell-card pref-wizard-card"
            data-testid="ide-vcs-wizard"
          >
            <div class="pref-wizard-head">
              <div class="pref-shell-info">
                <div class="pref-shell-title"><span>{{ t('prefs.integrations.title') }}</span></div>
                <div class="pref-shell-desc">{{ t('prefs.integrations.subtitle') }}</div>
              </div>
              <button
                type="button"
                class="btn sm"
                data-testid="btn-ide-vcs-refresh"
                :disabled="ideVcsLoading"
                @click="refreshIdeVcsIntegrations"
              >
                <Icon name="refresh" :size="12" />
                {{ t('prefs.integrations.refresh') }}
              </button>
            </div>
            <div v-if="ideVcsTools.length > 0" class="pref-wizard-list">
              <div v-for="tool in ideVcsTools" :key="tool.id" class="pref-wizard-row">
                <div class="pref-wizard-tool">
                  <div class="pref-wizard-tool-top">
                    <strong>{{ tool.name }}</strong>
                    <span
                      class="stat-pill"
                      :class="tool.registered ? 'green' : tool.installed && tool.supported ? 'blue' : ''"
                    >
                      {{
                        tool.registered
                          ? t('prefs.integrations.registered')
                          : tool.installed && tool.supported
                            ? t('prefs.integrations.available')
                            : t('prefs.integrations.notInstalled')
                      }}
                    </span>
                  </div>
                  <div v-if="tool.detail" class="pref-wizard-detail">{{ localizeDisplayText(tool.detail) }}</div>
                </div>
                <button
                  type="button"
                  class="btn sm"
                  :class="tool.registered ? '' : 'primary'"
                  :data-testid="`btn-ide-vcs-${tool.id}`"
                  :disabled="ideVcsBusyId !== null || (!tool.registered && (!tool.supported || !tool.installed))"
                  @click="handleConfigureIdeVcsTool(tool, !tool.registered)"
                >
                  {{ tool.registered ? t('prefs.integrations.unregister') : t('prefs.integrations.register') }}
                </button>
              </div>
            </div>
          </div>

          <div v-if="!isHarmony && !isMacAppStore && ideSnippets.length > 0" class="pref-shell-card" style="flex-direction: column; align-items: stretch">
            <div class="pref-shell-info">
              <div class="pref-shell-title"><span>{{ t('prefIdeTitle') }}</span></div>
              <div class="pref-shell-desc">{{ t('prefIdeDesc') }}</div>
            </div>
            <div style="display: flex; flex-direction: column; gap: 6px; margin-top: 4px">
              <div v-for="sn in ideSnippets" :key="sn.id" style="display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: 12px">
                <strong>{{ sn.toolName }}</strong>
                <div style="display: flex; gap: 6px">
                  <button type="button" class="btn sm" @click="handleCopyIdeCommand(sn.toolName, sn.diffCommand)">
                    {{ t('prefIdeCopyDiff') }}
                  </button>
                  <button type="button" class="btn sm" @click="handleCopyIdeCommand(sn.toolName, sn.mergeCommand)">
                    {{ t('prefIdeCopyMerge') }}
                  </button>
                </div>
              </div>
            </div>
          </div>
        </template>

        <!-- Tab 3: Privacy Policy, EULA & Open-Source Notices (directly readable inside Settings) -->
        <template v-else>
          <div class="form-meta" style="line-height: 1.6">
            {{ t('prefLegalIntro') }}
          </div>
          <div class="harmony-legal-box" style="margin-top: 0">
            <div class="harmony-legal-tabs">
              <button
                type="button"
                class="btn sm"
                :class="prefLegalTab === 'privacy' ? 'primary' : ''"
                @click="prefLegalTab = 'privacy'"
              >
                {{ t('aboutPrivacyTab') }}
              </button>
              <button
                type="button"
                class="btn sm"
                :class="prefLegalTab === 'terms' ? 'primary' : ''"
                @click="prefLegalTab = 'terms'"
              >
                {{ isHarmony ? t('aboutTermsHarmonyTab') : t('aboutTermsDesktopTab') }}
              </button>
              <button
                type="button"
                class="btn sm"
                :class="prefLegalTab === 'summary' ? 'primary' : ''"
                @click="prefLegalTab = 'summary'"
              >
                {{ t('aboutComplianceSummaryTab') }}
              </button>
              <button
                type="button"
                class="btn sm"
                :class="prefLegalTab === 'notices' ? 'primary' : ''"
                @click="prefLegalTab = 'notices'"
              >
                {{ t('aboutOpenSourceNotices') }}
              </button>
            </div>
            <div class="harmony-legal-scroll pref-legal-scroll">
              <template v-if="prefLegalTab === 'summary'">
                <template v-if="isHarmony">
                  <p style="margin: 0 0 6px 0"><strong>{{ t('aboutSummaryHarmony1Title') }}</strong>{{ t('aboutSummaryHarmony1Body') }}</p>
                  <p style="margin: 0 0 6px 0"><strong>{{ t('aboutSummaryHarmony2Title') }}</strong>{{ t('aboutSummaryHarmony2Body') }}</p>
                  <p style="margin: 0"><strong>{{ t('aboutSummaryHarmony3Title') }}</strong>{{ t('aboutSummaryHarmony3Body') }}</p>
                </template>
                <template v-else>
                  <p style="margin: 0 0 6px 0"><strong>{{ t('aboutSummaryDesktop1Title') }}</strong>{{ t('aboutSummaryDesktop1Body') }}</p>
                  <p style="margin: 0 0 6px 0"><strong>{{ t('aboutSummaryDesktop2Title') }}</strong>{{ t('aboutSummaryDesktop2Body') }}</p>
                  <p style="margin: 0"><strong>{{ t('aboutSummaryDesktop3Title') }}</strong>{{ t('aboutSummaryDesktop3Body') }}</p>
                </template>
              </template>
              <pre v-else-if="prefLegalTab === 'privacy'" class="harmony-legal-pre">{{ isHarmony
                ? selectBilingualLegalText(HARMONY_PRIVACY_TEXT, HARMONY_PRIVACY_TEXT_EN)
                : isMacAppStore
                  ? selectBilingualLegalText(MAS_PRIVACY_TEXT, MAS_PRIVACY_TEXT_EN)
                  : selectBilingualLegalText(DESKTOP_PRIVACY_TEXT, DESKTOP_PRIVACY_TEXT_EN) }}</pre>
              <pre v-else-if="prefLegalTab === 'terms'" class="harmony-legal-pre">{{ isHarmony
                ? selectBilingualLegalText(HARMONY_TERMS_TEXT, HARMONY_TERMS_TEXT_EN)
                : isMacAppStore
                  ? selectBilingualLegalText(MAS_EULA_TEXT, MAS_EULA_TEXT_EN)
                  : selectBilingualLegalText(DESKTOP_EULA_TEXT, DESKTOP_EULA_TEXT_EN) }}</pre>
              <pre v-else class="harmony-legal-pre">{{ isHarmony
                ? selectBilingualLegalText(HARMONY_NOTICES_SUMMARY, HARMONY_NOTICES_SUMMARY_EN)
                : selectBilingualLegalText(THIRD_PARTY_NOTICES_SUMMARY, THIRD_PARTY_NOTICES_SUMMARY_EN) }}</pre>
            </div>
          </div>

          <div class="about-links-row" style="margin-top: 2px">
            <template v-if="!isHarmony">
              <button type="button" class="btn sm" @click="handleOpenLink('https://fwpt.cn/cleardiff-privacy.html')">
                <Icon name="externalLink" :size="12" /> {{ t('aboutPrivacyTab') }}
              </button>
              <button type="button" class="btn sm" @click="handleOpenLink('https://fwpt.cn/cleardiff-terms.html')">
                <Icon name="externalLink" :size="12" /> {{ t('aboutTermsDesktopTab') }}
              </button>
              <button type="button" class="btn sm" @click="handleOpenLink('https://fwpt.cn/cleardiff-docs.html')">
                <Icon name="externalLink" :size="12" /> {{ t('aboutDocs') }}
              </button>
              <button type="button" class="btn sm" @click="emit('export-diagnostics')">
                <Icon name="download" :size="12" /> {{ t('aboutExportDiagnostics') }}
              </button>
            </template>
            <button v-else type="button" class="btn sm danger" @click="handleRevokeHarmonyPrivacy">
              {{ t('aboutRevokePrivacyBtn') }}
            </button>
            <button type="button" class="btn sm" @click="emit('open-about')">
              {{ t('prefOpenAboutLicense') }}
            </button>
          </div>
        </template>
      </div>
      <div class="modal-footer" style="justify-content: space-between">
        <div style="display: flex; gap: 6px">
          <button type="button" class="btn sm" @click="handleExportPreferences">
            <Icon name="download" :size="12" /> {{ t('prefExportSettings') }}
          </button>
          <button type="button" class="btn sm" @click="handleImportPreferences">
            <Icon name="folder" :size="12" /> {{ t('prefImportSettings') }}
          </button>
        </div>
        <div style="display: flex; gap: 8px">
          <button class="btn" @click="emit('close')">{{ t('cancel') }}</button>
          <button class="btn primary" @click="applyPreferences">{{ t('apply') }}</button>
        </div>
      </div>
    </div>

    <!-- Shortcuts Modal -->
    <div v-else-if="modal === 'shortcuts'" class="modal-card modal-wide" role="dialog" aria-modal="true">
      <div class="modal-header">
        <span><Icon name="keyboard" :size="15" /> {{ t('shortcuts') }}</span>
        <button class="btn ghost sm" :title="t('close')" :aria-label="t('close')" @click="emit('close')">
          <Icon name="close" :size="14" />
        </button>
      </div>
      <div class="modal-body">
        <table class="sc-table">
          <tbody>
            <tr><td><kbd>Ctrl/⌘ + K</kbd></td><td>{{ t('scPalette') }}</td></tr>
            <tr><td><kbd>Ctrl/⌘ + Shift + V</kbd></td><td>{{ t('scClipboard') }}</td></tr>
            <tr><td><kbd>F7</kbd> / <kbd>Shift + F7</kbd></td><td>{{ t('scNextPrevDiff') }}</td></tr>
            <tr><td><kbd>Alt + ←</kbd> / <kbd>Alt + →</kbd></td><td>{{ t('scGitSwitchFile') }}</td></tr>
            <tr><td><kbd>F2</kbd> / <kbd>Shift + F2</kbd></td><td>{{ t('scBookmark') }}</td></tr>
            <tr><td><kbd>Ctrl/⌘ + G</kbd></td><td>{{ t('scGotoLine') }}</td></tr>
            <tr><td><kbd>Ctrl/⌘ + F</kbd></td><td>{{ t('scFindAllViews') }}</td></tr>
            <tr><td><kbd>F3</kbd> / <kbd>Shift + F3</kbd></td><td>{{ t('scNextPrevMatch') }}</td></tr>
            <tr><td><kbd>Ctrl/⌘ + Z</kbd> / <kbd>Ctrl/⌘ + Y</kbd></td><td>{{ t('scUndoRedo') }}</td></tr>
            <tr><td><kbd>Ctrl/⌘ + S</kbd></td><td>{{ t('scSave') }}</td></tr>
            <tr><td><kbd>Ctrl/⌘ + +</kbd> / <kbd>-</kbd> / <kbd>0</kbd></td><td>{{ t('scZoomFont') }}</td></tr>
            <tr><td><kbd>Ctrl/⌘ + W</kbd> / <kbd>{{ t('shortcutMiddleClick') }}</kbd></td><td>{{ t('scCloseTab') }}</td></tr>
            <tr><td><kbd>Ctrl/⌘ + Shift + T</kbd></td><td>{{ t('scReopenClosedTab') }}</td></tr>
            <tr><td><kbd>Ctrl + Tab</kbd> / <kbd>Ctrl + 1–9</kbd></td><td>{{ t('scSwitchTabs') }}</td></tr>
            <tr><td><kbd>{{ t('shortcutDragDrop') }}</kbd></td><td>{{ t('scDragDrop') }}</td></tr>
            <tr><td><kbd>F1</kbd></td><td>{{ t('scHelp') }}</td></tr>
            <tr><td><kbd>Esc</kbd></td><td>{{ t('scEsc') }}</td></tr>
          </tbody>
        </table>
      </div>
      <div class="modal-footer">
        <button class="btn primary" @click="emit('close')">{{ t('close') }}</button>
      </div>
    </div>

    <!-- Duplicate File Finder Modal -->
    <div v-else-if="modal === 'duplicates'" class="modal-card modal-wide" role="dialog" aria-modal="true">
      <div class="modal-header">
        <span><Icon name="duplicate" :size="15" /> {{ t('duplicateFinder') }}</span>
        <button class="btn ghost sm" :title="t('close')" :aria-label="t('close')" @click="emit('close')">
          <Icon name="close" :size="14" />
        </button>
      </div>
      <div class="modal-body dup-body">
        <div class="dup-bar">
          <input
            v-model="dupRootInput"
            class="input mono"
            style="flex: 1"
            :placeholder="t('duplicateRootPlaceholder')"
            @keydown.enter="scanDuplicates"
          />
          <button class="btn" @click="browseDupFolder">
            <Icon name="folder" :size="13" /> {{ t('browse') }}
          </button>
          <button class="btn primary" :disabled="dupScanning || !dupRootInput.trim()" @click="scanDuplicates">
            <Icon name="search" :size="13" />
            {{ dupScanning ? t('duplicateScanning') : t('duplicateScan') }}
          </button>
          <button v-if="dupScanning" type="button" class="btn danger" @click="cancelDuplicateScan(false)">
            <Icon name="close" :size="12" /> {{ t('cancel') }}
          </button>
        </div>

        <div v-if="dupError" class="dup-err">{{ dupError }}</div>

        <div v-if="dupSearched" class="dup-summary">
          <span class="stat-pill blue">{{ t('duplicateGroupsCount') }}: {{ dupGroups.length }}</span>
          <span class="stat-pill amber">{{ t('duplicateWastedSpace') }}: {{ formatBytes(dupWastedBytes) }}</span>
        </div>

        <div v-if="dupSearched && dupGroups.length === 0" class="dup-empty">
          <Icon name="check" :size="26" />
          <div>{{ t('duplicateNoResults') }}</div>
        </div>

        <div v-else-if="dupGroups.length > 0" class="dup-groups">
          <div v-for="group in visibleDupGroups" :key="group.sha256" class="dup-group-card">
            <div class="dup-group-head">
              <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
                <span class="stat-pill purple">{{ group.paths.length }} {{ t('dupCopiesUnit') }}</span>
                <span class="stat-pill">{{ formatBytes(group.size) }} / {{ t('dupPerCopy') }}</span>
                <span class="stat-pill amber">{{ t('dupRedundant') }} {{ formatBytes(group.size * (group.paths.length - 1)) }}</span>
                <span class="mono dup-sha" :title="group.sha256">SHA256: {{ group.sha256.slice(0, 12) }}</span>
              </div>
              <button
                v-if="group.paths.length >= 2"
                class="btn sm"
                @click="emit('open-compare', group.paths[0], group.paths[1]); emit('close')"
              >
                <Icon name="textCompare" :size="12" /> {{ t('duplicateOpenCompare') }}
              </button>
            </div>
            <div class="dup-paths">
              <div v-for="p in group.paths" :key="p" class="dup-path-row">
                <span class="mono dup-path-text" :title="p">{{ p }}</span>
                <div class="dup-path-actions">
                  <button
                    class="btn ghost sm"
                    :title="t('openInExplorer')"
                    :aria-label="t('openInExplorer')"
                    @click="handleRevealPath(p)"
                  >
                    <Icon name="folder" :size="12" />
                  </button>
                  <button
                    class="btn ghost sm danger"
                    :title="t('duplicateDeleteFile')"
                    :aria-label="t('duplicateDeleteFile')"
                    @click="removeDuplicateFile(group.sha256, p)"
                  >
                    <Icon name="trash" :size="12" />
                  </button>
                </div>
              </div>
            </div>
          </div>
          <div
            v-if="dupGroups.length > dupDisplayLimit"
            style="display: flex; align-items: center; justify-content: center; gap: 10px; padding: 10px 0"
          >
            <span style="font-size: 12px; color: var(--text-muted)">
              {{ t('msg.dup.showingGroups', { visible: visibleDupGroups.length, total: dupGroups.length }) }}
            </span>
            <button class="btn sm" @click="dupDisplayLimit += DUP_PAGE_SIZE">
              {{ t('msg.dup.showMore', { count: Math.min(DUP_PAGE_SIZE, dupGroups.length - dupDisplayLimit) }) }}
            </button>
          </div>
        </div>
      </div>
      <div class="modal-footer">
        <button class="btn primary" @click="emit('close')">{{ t('close') }}</button>
      </div>
    </div>

    <!-- About & Privacy Compliance Modal -->
    <div v-else-if="modal === 'about'" class="modal-card modal-wide" role="dialog" aria-modal="true">
      <div class="modal-header">
        <span>{{ isHarmony ? t('privacyAndAbout') : t('about') }}</span>
        <button class="btn ghost sm" :title="t('close')" :aria-label="t('close')" @click="emit('close')">
          <Icon name="close" :size="14" />
        </button>
      </div>
      <div class="modal-body" style="line-height: 1.7">
        <input
          ref="webCertInputRef"
          type="file"
          accept=".cdlic,.lic,.json,.txt"
          style="display: none"
          @change="handleWebCertFileSelected"
        />
        <h3 style="margin: 0 0 6px 0">{{ t('appName') }} v{{ appInfo?.version || APP_VERSION }}</h3>
        <p style="margin: 0 0 10px 0; color: var(--text-secondary)">
          {{ isHarmony ? t('aboutHarmonyDesc') : t('aboutDesc') }}
        </p>

        <!-- Digitally Signed Offline License Status Card (strictly hidden in Mac App Store builds per Guidelines 2.4.5(vi) & 3.1.1) -->
        <div v-if="!isMacAppStore" class="pref-shell-card" style="flex-direction: column; align-items: stretch; margin-bottom: 10px">
          <div class="pref-shell-title" style="justify-content: space-between; flex-wrap: wrap">
            <span>{{ t('licenseCardTitle') }}</span>
            <span
              class="stat-pill"
              :class="
                licenseStatus?.state === 'active'
                  ? 'green'
                  : licenseStatus?.state === 'expired' ||
                      licenseStatus?.state === 'revoked' ||
                      licenseStatus?.state === 'invalid'
                    ? 'amber'
                    : 'blue'
              "
            >
              {{
                licenseStatus?.state === 'active'
                  ? t('licenseActiveTag')
                  : licenseStatus?.state === 'expired'
                    ? t('licenseExpiredTag')
                    : licenseStatus?.state === 'revoked'
                      ? t('licenseRevokedTag')
                      : licenseStatus?.state === 'invalid'
                        ? t('licenseInvalidTag')
                        : t('licenseNoncommercialTag')
              }}
            </span>
          </div>
          <div v-if="licenseStatus?.verifiedBySignature" class="form-meta mono" style="margin-top: 4px">
            <div>{{ t('licenseEditionLabel') }}: {{ licenseEditionLabel(licenseStatus.edition) }}</div>
            <div>{{ t('licenseeLabel') }}: {{ licenseStatus.licensee }} <span v-if="licenseStatus.email">({{ licenseStatus.email }})</span></div>
            <div>{{ t('licenseIdLabel') }}: {{ licenseStatus.licenseId }} · {{ t('licenseSeatsLabel') }}: {{ licenseStatus.seats === 0 ? t('licenseSeatsUnlimited') : licenseStatus.seats }}</div>
            <div>{{ t('licenseExpiryLabel') }}: {{ formatEpochDate(licenseStatus.expiresAt) }} · {{ t('licenseMaintenanceLabel') }}: {{ formatEpochDate(licenseStatus.maintenanceUntil) }}</div>
            <div>{{ licenseStatus.source === 'system' ? t('licenseSourceSystem') : t('licenseSourceWorkspace') }}</div>
            <div v-if="licenseStatus.error" style="color: var(--diff-amber, #d97706); margin-top: 4px">
              {{ localizeDisplayText(licenseStatus.error) }}
            </div>
          </div>
          <div v-else class="pref-shell-desc">
            {{ licenseStatus?.error ? localizeDisplayText(licenseStatus.error) : t('licenseGentleReminder') }}
          </div>
          <div class="about-links-row" style="margin-top: 6px">
            <button type="button" class="btn sm primary" :disabled="licenseBusy" @click="handleImportLicenseFile">
              {{ t('licenseImportFileBtn') }}
            </button>
            <button type="button" class="btn sm" :disabled="licenseBusy" @click="handlePasteLicenseToken">
              {{ t('licensePasteTokenBtn') }}
            </button>
            <button
              v-if="!isHarmony && isTauriRuntime() && licenseStatus?.verifiedBySignature"
              type="button"
              class="btn sm"
              :disabled="licenseBusy || Boolean(enterprisePolicy?.disableUpdateChecks)"
              @click="handleVerifyLicenseOnline"
            >
              {{ t('licenseVerifyOnlineBtn') }}
            </button>
            <button
              v-if="!isHarmony && !isMacAppStore && !enterprisePolicy?.disableUpdateChecks"
              type="button"
              class="btn sm primary"
              @click="emit('open-checkout')"
            >
              <Icon name="sparkle" :size="12" /> {{ t('licenseBuyOnlineBtn') }}
            </button>
            <button
              v-if="!isHarmony && !isMacAppStore && !enterprisePolicy?.disableUpdateChecks"
              type="button"
              class="btn sm"
              @click="handleOpenLink('https://fwpt.cn/cleardiff.html#pricing')"
            >
              <Icon name="externalLink" :size="12" /> {{ tr('官网定价', 'Web Pricing') }}
            </button>
            <button
              v-if="licenseStatus?.source === 'workspace'"
              type="button"
              class="btn sm danger"
              :disabled="licenseBusy"
              @click="handleRemoveLicense"
            >
              {{ t('licenseRemoveBtn') }}
            </button>
          </div>
        </div>

        <!-- Enterprise Floating Seats & Signed CRL Panel (Desktop Non-MAS & Non-Harmony only) -->
        <div
          v-if="!isMacAppStore && !isHarmony"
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

        <!-- Mac App Store In-App Upgrade Panel (STRICTLY MAS & Non-Harmony; zero external purchase/key UI) -->
        <div
          v-if="isMacAppStore && !isHarmony"
          class="pref-shell-card pref-wizard-card"
          data-testid="mas-upgrade-panel"
          style="margin-bottom: 10px"
        >
          <div class="pref-shell-title" style="justify-content: space-between; flex-wrap: wrap">
            <span>{{ t('license.enterprise.masUpgradeTitle') }}</span>
            <span v-if="masEntitlement?.entitled" class="stat-pill green">
              {{ t('licenseActiveTag') }}
            </span>
          </div>
          <div v-if="masVisibleProducts.length > 0" class="pref-wizard-list">
            <div v-for="prod in masVisibleProducts" :key="prod.productId" class="pref-wizard-row">
              <div class="pref-wizard-tool">
                <div class="pref-wizard-tool-top">
                  <strong>{{ prod.displayName }}</strong>
                  <span class="stat-pill blue">{{ prod.displayPrice }}</span>
                </div>
                <div v-if="prod.description" class="pref-wizard-detail">{{ prod.description }}</div>
              </div>
              <button
                type="button"
                class="btn sm primary"
                :data-testid="`btn-mas-purchase-${prod.productId}`"
                :disabled="masBusy || !prod.isAvailable"
                @click="handleMasPurchase(prod.productId)"
              >
                {{ t('license.enterprise.masPurchase') }}
              </button>
            </div>
          </div>
          <div class="about-links-row" style="margin-top: 2px">
            <button
              type="button"
              class="btn sm"
              data-testid="btn-mas-restore"
              :disabled="masBusy"
              @click="handleMasRestore"
            >
              {{ t('license.enterprise.masRestore') }}
            </button>
          </div>
        </div>

        <div class="form-meta mono">
          <template v-if="!isHarmony">
            <div>{{ t('aboutPlatform') }}: {{ appInfo?.platform === 'windows' ? 'Windows' : appInfo?.platform === 'macos' ? (isMacAppStore ? 'macOS (App Store)' : 'macOS') : appInfo?.platform === 'linux' ? 'Linux' : t('aboutOfflineWorkbench') }} ({{ appInfo?.arch || '-' }})</div>
            <div>{{ t('aboutStorageMode') }}: {{ appInfo?.portable ? t('aboutPortableOn') : t('aboutPortableOff') }}</div>
            <div>{{ t('aboutWorkspace') }}: {{ appInfo?.workspaceDir || '-' }}</div>
            <div>{{ t('aboutOperatorDesktop') }}</div>
            <div>{{ t('aboutCliGui') }}: ClearDiff &lt;left&gt; &lt;right&gt; [base] [output]</div>
            <div>{{ t('aboutCliHeadless') }}: ClearDiff --report out.html [--kind text|document|folder|table|hex|git] [--quiet --exit-code] &lt;left&gt; &lt;right&gt;</div>
          </template>
          <template v-else>
            <div>{{ t('aboutHarmonyMode') }}</div>
            <div>{{ t('aboutHarmonyOperator') }}</div>
            <div>{{ t('aboutHarmonyContact') }}</div>
          </template>
        </div>

        <div v-if="!isHarmony" class="about-links-row">
          <button v-if="!isMacAppStore" type="button" class="btn sm" @click="handleOpenLink('https://fwpt.cn/cleardiff.html')">
            <Icon name="externalLink" :size="12" /> {{ t('aboutWebsite') }}
          </button>
          <button type="button" class="btn sm" @click="handleOpenLink('https://fwpt.cn/cleardiff-docs.html')">
            <Icon name="externalLink" :size="12" /> {{ t('aboutDocs') }}
          </button>
          <button type="button" class="btn sm" @click="handleOpenLink('https://fwpt.cn/cleardiff-changelog.html')">
            <Icon name="externalLink" :size="12" /> {{ t('aboutChangelog') }}
          </button>
          <button v-if="!isMacAppStore" type="button" class="btn sm" @click="handleOpenLink('https://fwpt.cn/cleardiff.html#support')">
            <Icon name="externalLink" :size="12" /> {{ t('aboutOnlineTicket') }}
          </button>
        </div>

        <div class="harmony-legal-box">
          <div class="harmony-legal-tabs">
            <button
              type="button"
              class="btn sm"
              :class="aboutLegalTab === 'summary' ? 'primary' : ''"
              @click="aboutLegalTab = 'summary'"
            >
              {{ t('aboutComplianceSummaryTab') }}
            </button>
            <button
              type="button"
              class="btn sm"
              :class="aboutLegalTab === 'privacy' ? 'primary' : ''"
              @click="aboutLegalTab = 'privacy'"
            >
              {{ t('aboutPrivacyTab') }}
            </button>
            <button
              type="button"
              class="btn sm"
              :class="aboutLegalTab === 'terms' ? 'primary' : ''"
              @click="aboutLegalTab = 'terms'"
            >
              {{ isHarmony ? t('aboutTermsHarmonyTab') : t('aboutTermsDesktopTab') }}
            </button>
            <button
              type="button"
              class="btn sm"
              :class="aboutLegalTab === 'notices' ? 'primary' : ''"
              @click="aboutLegalTab = 'notices'"
            >
              {{ t('aboutOpenSourceNotices') }}
            </button>
          </div>
          <div class="harmony-legal-scroll">
            <template v-if="aboutLegalTab === 'summary'">
              <template v-if="isHarmony">
                <p style="margin: 0 0 6px 0">
                  <strong>{{ t('aboutSummaryHarmony1Title') }}</strong>{{ t('aboutSummaryHarmony1Body') }}
                </p>
                <p style="margin: 0 0 6px 0">
                  <strong>{{ t('aboutSummaryHarmony2Title') }}</strong>{{ t('aboutSummaryHarmony2Body') }}
                </p>
                <p style="margin: 0">
                  <strong>{{ t('aboutSummaryHarmony3Title') }}</strong>{{ t('aboutSummaryHarmony3Body') }}
                </p>
              </template>
              <template v-else>
                <p style="margin: 0 0 6px 0">
                  <strong>{{ t('aboutSummaryDesktop1Title') }}</strong>{{ t('aboutSummaryDesktop1Body') }}
                </p>
                <p style="margin: 0 0 6px 0">
                  <strong>{{ t('aboutSummaryDesktop2Title') }}</strong>{{ t('aboutSummaryDesktop2Body') }}
                </p>
                <p style="margin: 0">
                  <strong>{{ t('aboutSummaryDesktop3Title') }}</strong>{{ t('aboutSummaryDesktop3Body') }}
                </p>
              </template>
            </template>
            <pre v-else-if="aboutLegalTab === 'privacy'" class="harmony-legal-pre">{{ isHarmony
              ? selectBilingualLegalText(HARMONY_PRIVACY_TEXT, HARMONY_PRIVACY_TEXT_EN)
              : isMacAppStore
                ? selectBilingualLegalText(MAS_PRIVACY_TEXT, MAS_PRIVACY_TEXT_EN)
                : selectBilingualLegalText(DESKTOP_PRIVACY_TEXT, DESKTOP_PRIVACY_TEXT_EN) }}</pre>
            <pre v-else-if="aboutLegalTab === 'terms'" class="harmony-legal-pre">{{ isHarmony
              ? selectBilingualLegalText(HARMONY_TERMS_TEXT, HARMONY_TERMS_TEXT_EN)
              : isMacAppStore
                ? selectBilingualLegalText(MAS_EULA_TEXT, MAS_EULA_TEXT_EN)
                : selectBilingualLegalText(DESKTOP_EULA_TEXT, DESKTOP_EULA_TEXT_EN) }}</pre>
            <pre v-else class="harmony-legal-pre">{{ isHarmony
              ? selectBilingualLegalText(HARMONY_NOTICES_SUMMARY, HARMONY_NOTICES_SUMMARY_EN)
              : selectBilingualLegalText(THIRD_PARTY_NOTICES_SUMMARY, THIRD_PARTY_NOTICES_SUMMARY_EN) }}</pre>
          </div>
        </div>
      </div>
      <div class="modal-footer" style="justify-content: space-between">
        <div v-if="!isHarmony" style="display: flex; gap: 8px; flex-wrap: wrap">
          <button v-if="!isMacAppStore" class="btn" :disabled="checkingUpdates" @click="emit('check-updates')">
            <Icon name="update" :size="13" />
            {{ checkingUpdates ? t('checkingUpdates') : t('checkUpdates') }}
          </button>
          <button class="btn" @click="emit('export-diagnostics')">
            <Icon name="download" :size="13" />
            {{ t('aboutExportDiagnostics') }}
          </button>
        </div>
        <button v-else type="button" class="btn danger" @click="handleRevokeHarmonyPrivacy">
          {{ t('aboutRevokePrivacyBtn') }}
        </button>
        <button class="btn primary" @click="emit('close')">{{ t('close') }}</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.cmd-list {
  display: flex;
  flex-direction: column;
  gap: 3px;
  max-height: 360px;
  overflow-y: auto;
}
.cmd-item {
  display: flex;
  align-items: center;
  gap: 9px;
  padding: 8px 10px;
  border: none;
  background: transparent;
  color: var(--text-primary);
  border-radius: 6px;
  text-align: left;
  cursor: pointer;
  font-size: 12.5px;
}
.cmd-item:hover,
.cmd-item.selected {
  background: var(--accent-soft);
  color: var(--accent);
}
.cmd-kbd {
  margin-left: auto;
  opacity: 0.78;
  flex-shrink: 0;
}
.cmd-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.cmd-title {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.cmd-sub {
  font-size: 11px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.cmd-badge {
  flex-shrink: 0;
  padding: 1px 6px;
  border-radius: 10px;
  font-size: 11px;
  font-weight: 600;
  background: var(--bg-elevated);
  border: 1px solid var(--border);
  color: var(--text-secondary);
}
.cmd-badge.saved {
  color: var(--accent-text);
  border-color: var(--accent);
  background: var(--accent-soft);
}
.cmd-empty {
  padding: 18px 8px;
  text-align: center;
  font-size: 12px;
  color: var(--text-muted);
}
.form-stack {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.form-row {
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 12px;
  font-weight: 600;
}
.pref-grid-2 {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
}
.pref-grid-3 {
  display: grid;
  grid-template-columns: 1fr 1fr 1fr;
  gap: 10px;
}
.pref-font-row {
  display: grid;
  grid-template-columns: 180px 1fr;
  gap: 8px;
}
.pref-checks {
  display: flex;
  flex-direction: column;
  gap: 7px;
  padding-top: 2px;
}
.pref-reset-row {
  display: flex;
  justify-content: flex-start;
  padding-top: 4px;
}
.pref-channel-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding-left: 20px;
  font-size: 12px;
  color: var(--text-secondary);
}
.about-links-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  margin-top: 10px;
}
.form-check {
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: 12.5px;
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
.modal-footer-inline {
  margin: 4px -16px -16px;
}
.modal-prefs {
  width: 640px;
}
.pref-tabs-bar {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 6px 16px 0;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.pref-tab-btn {
  padding: 7px 12px;
  border: none;
  border-bottom: 2px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 12.5px;
  font-weight: 500;
  cursor: pointer;
  border-radius: 6px 6px 0 0;
  transition: color 0.12s ease, background 0.12s ease, border-color 0.12s ease;
}
.pref-tab-btn:hover {
  color: var(--text-primary);
  background: var(--bg-hover);
}
.pref-tab-btn.active {
  color: var(--accent);
  border-bottom-color: var(--accent);
  font-weight: 600;
}
.pref-legal-scroll {
  max-height: 290px;
}
.sc-table {
  width: 100%;
  border-collapse: collapse;
}
.sc-table td {
  padding: 7px 6px;
  border-bottom: 1px solid var(--border-subtle);
}
.sc-table td:first-child {
  white-space: nowrap;
  padding-right: 14px;
}
kbd {
  background: var(--bg-elevated);
  border: 1px solid var(--border);
  border-radius: 4px;
  padding: 2px 6px;
  font-family: var(--font-mono);
  font-size: 11px;
}
.modal-wide {
  width: 740px;
}
.harmony-legal-box {
  margin-top: 12px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.harmony-legal-tabs {
  display: flex;
  gap: 6px;
  flex-wrap: wrap;
}
.harmony-legal-scroll {
  max-height: 210px;
  overflow-y: auto;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  font-size: 12px;
  color: var(--text-secondary);
}
.harmony-legal-pre {
  margin: 0;
  white-space: pre-wrap;
  word-break: break-word;
  font-family: inherit;
  font-size: 12px;
  line-height: 1.65;
}
.dup-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.dup-bar {
  display: flex;
  align-items: center;
  gap: 8px;
}
.dup-err {
  color: var(--diff-red);
  font-size: 12px;
  padding: 6px 10px;
  border-radius: 6px;
  background: var(--diff-red-bg);
}
.dup-summary {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.dup-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 28px 12px;
  color: var(--text-secondary);
}
.dup-groups {
  display: flex;
  flex-direction: column;
  gap: 10px;
  max-height: 430px;
  overflow-y: auto;
}
.dup-group-card {
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-surface);
  overflow: hidden;
}
.dup-group-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 10px;
  background: var(--bg-elevated);
  border-bottom: 1px solid var(--border-subtle);
}
.dup-sha {
  font-size: 11px;
  color: var(--text-muted);
}
.dup-paths {
  display: flex;
  flex-direction: column;
}
.dup-path-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 10px;
  border-bottom: 1px solid var(--border-subtle);
}
.dup-path-row:last-child {
  border-bottom: none;
}
.dup-path-text {
  font-size: 11.5px;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex: 1;
}
.dup-path-actions {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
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
.pref-wizard-list {
  display: flex;
  flex-direction: column;
  border-top: 1px solid var(--border-subtle);
  margin-top: 2px;
}
.pref-wizard-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 0;
  border-bottom: 1px solid var(--border-subtle);
  font-size: 12px;
}
.pref-wizard-row:last-child {
  border-bottom: none;
  padding-bottom: 0;
}
.pref-wizard-tool {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}
.pref-wizard-tool-top {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.pref-wizard-detail {
  font-size: 11px;
  color: var(--text-secondary);
  word-break: break-word;
}
.pref-palette-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(230px, 1fr));
  gap: 8px;
}
.pref-palette-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 8px;
  border-radius: 6px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-panel);
}
.pref-palette-label {
  font-size: 12px;
  color: var(--text-primary);
}
.pref-palette-ctrl {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.pref-color-input {
  width: 28px;
  height: 22px;
  padding: 0;
  border: 1px solid var(--border);
  border-radius: 4px;
  background: transparent;
  cursor: pointer;
}
.pref-palette-hex {
  font-size: 11px;
  color: var(--text-secondary);
  min-width: 58px;
}
.pref-kb-table-wrap,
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
.pref-kb-btn {
  min-width: 128px;
  justify-content: center;
}
.pref-conv-editor {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
}
.pref-conv-preview {
  border: 1px solid var(--border);
  border-radius: 6px;
  background: var(--bg-panel);
  overflow: hidden;
}
.pref-conv-preview-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 8px;
  border-bottom: 1px solid var(--border-subtle);
  background: var(--bg-elevated);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.pref-conv-preview-pre {
  margin: 0;
  padding: 8px 10px;
  max-height: 180px;
  overflow: auto;
  font-size: 11.2px;
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-word;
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
</style>
