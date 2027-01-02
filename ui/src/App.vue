<script setup lang="ts">
import { computed, defineAsyncComponent, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import Icon from './components/Icon.vue';
import HomeView from './components/HomeView.vue';
import DropZoneOverlay, { type DropOverlayMode, type DropSide } from './components/DropZoneOverlay.vue';
import AppDialogHost from './components/AppDialogHost.vue';
import Modals, { type ActiveModal } from './components/Modals.vue';
import AccountFeedbackModal from './components/AccountFeedbackModal.vue';
import RemoteConnectModal from './components/RemoteConnectModal.vue';
import LicenseCheckoutModal from './components/LicenseCheckoutModal.vue';
import type { GitMergeConflictPayload } from './components/GitCompareView.vue';

const FolderCompareView = defineAsyncComponent(() => import('./components/FolderCompareView.vue'));
const FolderSyncView = defineAsyncComponent(() => import('./components/FolderSyncView.vue'));
const FolderMergeView = defineAsyncComponent(() => import('./components/FolderMergeView.vue'));
const TextCompareView = defineAsyncComponent(() => import('./components/TextCompareView.vue'));
const TextMergeView = defineAsyncComponent(() => import('./components/TextMergeView.vue'));
const PatchApplyView = defineAsyncComponent(() => import('./components/PatchApplyView.vue'));
const TableCompareView = defineAsyncComponent(() => import('./components/TableCompareView.vue'));
const HexCompareView = defineAsyncComponent(() => import('./components/HexCompareView.vue'));
const PictureCompareView = defineAsyncComponent(() => import('./components/PictureCompareView.vue'));
const GitCompareView = defineAsyncComponent(() => import('./components/GitCompareView.vue'));
const RegistryCompareView = defineAsyncComponent(() => import('./components/RegistryCompareView.vue'));
import { getFwptAccount, listMyFeedbacks } from './api/account';
import {
  activeLocale,
  ensureLocaleLoaded,
  htmlLangTag,
  isRtlLocale,
  localeBadgeShort,
  localeNativeName,
  localizeDisplayText,
  matchLocaleTag,
  resolveLocale,
  setHostInitialLocale,
  SUPPORTED_LOCALES,
  t,
  tr,
  type Locale,
} from './i18n';
import {
  activateLicense,
  clearRecents,
  consumeDetachedSession,
  consumeHarmonyPendingOpenPayload,
  deleteRecent,
  deleteSession,
  deleteWorkspace,
  detectSessionKind,
  drainPendingLicenseImports,
  drainPendingOpenCompares,
  ensureDemoWorkspace,
  exitHarmonyApp,
  exportDiagnostics,
  exportUnifiedPatch,
  getAppInfo,
  getCliLaunchArgs,
  getEnterprisePolicy,
  getHarmonySystemDarkMode,
  getHarmonySystemLanguage,
  getInitialLocale,
  getLicenseStatus,
  getSeatLeaseStatus,
  getShellIntegrationStatus,
  heartbeatFloatingSeat,
  inspectGitRepo,
  isAppStoreBuild,
  isHarmonyRuntime,
  isTauriRuntime,
  loadSessionStore,
  loadWebWorkspaces,
  onHarmonyFileChanged,
  openDetachedSessionWindow,
  openExternalUrl,
  pickFile,
  readClipboardText,
  readTextFile,
  recordRecent,
  registerShellIntegration,
  releaseFloatingSeat,
  saveExportReport,
  savePreferences,
  setDistributionChannel,
  setHarmonyUnsavedChanges,
  setHarmonyWindowTitle,
  unregisterShellIntegration,
  upsertSession,
  upsertWorkspace,
  verifyLicenseOnline,
  watchActivePaths,
} from './api/ipc';
import { appConfirm, appPrompt } from './composables/useAppDialog';
import { discardDraftForSession } from './composables/useDraftRecovery';
import {
  checkForUpdates,
  DOMESTIC_DOWNLOAD_PAGE,
  downloadAndInstallSignedUpdate,
  type UpdateCheckResult,
} from './api/updater';
import { setTelemetryOptOut, startPlatformTelemetry } from './api/telemetry';
import type {
  AppInfoDto,
  AppPreferences,
  CliLaunchArgs,
  DiffColorPalette,
  EffectivePolicyDto,
  LicenseImportIntent,
  LicenseStatusDto,
  RecentComparison,
  SavedSession,
  SavedWorkspace,
  SeatLeaseState,
  SessionKind,
  SessionStoreData,
  ShellMenuStatus,
  WorkbenchTab,
} from './api/types';
import { basename } from './utils/format';
import { formatUserError } from './utils/errors';

const BROWSER_DROP_DOC_EXT_RE = /\.(docx?|docm|dotx?|odt|rtf|pptx?|pptm|odp|pdf)$/i;

const FALLBACK_VERSION = __APP_VERSION__;
const THEME_CACHE_KEY = 'cleardiff.theme.v1';
const LOCALE_CACHE_KEY = 'cleardiff.locale.v1';
const HARMONY_THEME_OVERRIDE_KEY = 'cleardiff.harmonyThemeManual';
const HARMONY_LOCALE_OVERRIDE_KEY = 'cleardiff.harmonyLocaleManual';
const isHarmony = computed(() => isHarmonyRuntime());
const storeLoaded = ref(false);

function readCachedTheme(): AppPreferences['theme'] {
  try {
    const v = localStorage.getItem(THEME_CACHE_KEY);
    if (v === 'auto' || v === 'light' || v === 'dark' || v === 'eyecare') return v;
  } catch {
    // ignore storage errors
  }
  return 'light';
}

const appInfo = ref<AppInfoDto | null>(null);
const isMacAppStore = computed(
  () => isAppStoreBuild() || appInfo.value?.distributionChannel === 'macAppStore',
);
const store = ref<SessionStoreData>({
  sessions: [],
  recents: [],
  preferences: {
    locale: 'auto',
    theme: readCachedTheme(),
    fontSize: 13,
    tabSize: 4,
    showLineNumbers: true,
    showWhitespace: false,
    wordWrap: false,
    confirmBeforeDelete: true,
    timestampToleranceSecs: 2,
    editorFontFamily: '',
    checkUpdates: true,
    updateChannel: 'stable',
    desktopPrivacyAck: true,
    autoRefresh: true,
    viewDefaults: {},
    skippedUpdateVersion: '',
    permanentDelete: false,
    enableAuditLog: false,
    maxTextFileMb: 64,
    allowAnonymousTelemetry: false,
    onlineLicenseRevocationCheck: false,
    restoreLastTabs: true,
    reduceMotion: false,
    createBakOnSave: false,
    customKeybindings: {},
    diffPalette: {},
    fileFormatConverters: [],
  },
  folderFilterPresets: [],
});

const licenseStatus = ref<LicenseStatusDto | null>(null);
const enterprisePolicy = ref<EffectivePolicyDto | null>(null);
const floatingSeatLease = ref<SeatLeaseState | null>(null);
const FLOATING_HEARTBEAT_INTERVAL_MS = 180_000;
let floatingHeartbeatTimer: number | null = null;
let floatingHeartbeatBusy = false;
let floatingSeatReleasePromise: Promise<boolean> | null = null;
let dispatchingSyntheticKey = false;

function sessionIconName(kind: WorkbenchTab['kind']): string {
  if (kind === 'textEdit') return 'edit';
  if (kind === 'registryCompare') return 'sliders';
  return kind;
}

function sessionKindLabel(kind: WorkbenchTab['kind']): string {
  if (kind === 'home') return t('home');
  if (kind === 'textEdit') return tr('单文件编辑', 'Text Edit');
  if (kind === 'registryCompare') return tr('注册表对比', 'Registry Compare');
  return t(kind);
}

const DEFAULT_KEYBINDINGS: Record<string, string> = {
  nextDiff: 'F7',
  prevDiff: 'Shift+F7',
  save: 'Ctrl+S',
  find: 'Ctrl+F',
  swapSides: 'Ctrl+Shift+S',
  newTab: 'Ctrl+T',
  closeTab: 'Ctrl+W',
  commandPalette: 'Ctrl+K',
  lineDetails: 'Alt+D',
  preferences: 'Ctrl+,',
};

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

function effectiveKeybinding(actionId: string): string {
  const custom = store.value.preferences.customKeybindings?.[actionId];
  if (custom && custom.trim()) return custom.trim();
  return DEFAULT_KEYBINDINGS[actionId] || '';
}

function matchesKeybinding(ev: KeyboardEvent, actionId: string): boolean {
  const target = effectiveKeybinding(actionId);
  if (!target) return false;
  const combo = normalizeKeyComboFromEvent(ev);
  return Boolean(combo && combo.toLowerCase() === target.toLowerCase());
}

function hasCustomKeybinding(actionId: string): boolean {
  const custom = store.value.preferences.customKeybindings?.[actionId]?.trim();
  if (!custom) return false;
  const def = DEFAULT_KEYBINDINGS[actionId] || '';
  return custom.toLowerCase() !== def.toLowerCase();
}

function dispatchSyntheticDefaultShortcut(actionId: string) {
  window.dispatchEvent(new CustomEvent('cleardiff-keybinding-action', { detail: { action: actionId } }));
  const synthMap: Record<
    string,
    { key: string; ctrlKey?: boolean; shiftKey?: boolean; altKey?: boolean; bubbles?: boolean; cancelable?: boolean }
  > = {
    nextDiff: { key: 'F7', bubbles: true, cancelable: true },
    prevDiff: { key: 'F7', shiftKey: true, bubbles: true, cancelable: true },
    save: { key: 's', ctrlKey: true, bubbles: true, cancelable: true },
    find: { key: 'f', ctrlKey: true, bubbles: true, cancelable: true },
    lineDetails: { key: 'd', altKey: true, bubbles: true, cancelable: true },
  };
  const init = synthMap[actionId];
  if (init) {
    dispatchingSyntheticKey = true;
    try {
      window.dispatchEvent(new KeyboardEvent('keydown', init));
    } finally {
      dispatchingSyntheticKey = false;
    }
  } else if (actionId === 'swapSides') {
    const cur = activeTab.value;
    if (cur && cur.kind !== 'home' && cur.kind !== 'gitCompare' && cur.kind !== 'textEdit') {
      updateTabPaths(cur, cur.rightPath, cur.leftPath, cur.basePath, cur.outputPath);
    }
  }
}

async function runFloatingSeatHeartbeat() {
  if (
    isUnmounted ||
    floatingHeartbeatBusy ||
    !isTauriRuntime() ||
    isHarmony.value ||
    isMacAppStore.value ||
    Boolean(enterprisePolicy.value?.disableUpdateChecks)
  ) {
    return;
  }
  floatingHeartbeatBusy = true;
  try {
    let lease = floatingSeatLease.value;
    if (!lease) {
      lease = await getSeatLeaseStatus().catch(() => null);
      if (!isUnmounted) floatingSeatLease.value = lease;
    }
    if (!lease || !lease.leaseId) return;
    const renewed = await heartbeatFloatingSeat(enterprisePolicy.value?.floatingLicenseUrl || null);
    if (!isUnmounted) {
      floatingSeatLease.value = renewed;
    }
  } catch (err) {
    if (isUnmounted) return;
    const latest = await getSeatLeaseStatus().catch(() => null);
    if (isUnmounted) return;
    if (!latest || (latest.expiresAt > 0 && latest.expiresAt <= Date.now())) {
      floatingSeatLease.value = null;
      notify(
        `${tr('企业浮动席位租约已过期，请重新签出租约', 'Floating seat lease expired; please check out a seat again')} (${formatUserError(err)})`,
        'error',
      );
    } else {
      floatingSeatLease.value = latest;
    }
  } finally {
    floatingHeartbeatBusy = false;
  }
}

function releaseFloatingSeatBounded(timeoutMs = 800): Promise<boolean> {
  if (
    !floatingSeatLease.value ||
    !isTauriRuntime() ||
    isHarmony.value ||
    isMacAppStore.value ||
    Boolean(enterprisePolicy.value?.disableUpdateChecks)
  ) {
    return Promise.resolve(false);
  }
  if (floatingSeatReleasePromise) return floatingSeatReleasePromise;
  const serverUrl = enterprisePolicy.value?.floatingLicenseUrl || null;
  const releaseTask = releaseFloatingSeat(serverUrl)
    .then((ok) => {
      floatingSeatLease.value = null;
      return ok;
    })
    .catch(() => false);
  const timeoutTask = new Promise<boolean>((resolve) => {
    window.setTimeout(() => resolve(false), timeoutMs);
  });
  floatingSeatReleasePromise = Promise.race([releaseTask, timeoutTask]);
  return floatingSeatReleasePromise;
}
const updatingSignedProgress = ref<string>('');
const installingSignedUpdate = ref(false);
const dismissedEnterpriseLicenseBanner = ref(false);

const tabs = ref<WorkbenchTab[]>([
  { id: 'home', title: '', kind: 'home', leftPath: '', rightPath: '' },
]);
const closedTabStack = ref<WorkbenchTab[]>([]);
const tabCtxMenu = ref<{ x: number; y: number; tabId: string } | null>(null);
const activeTabId = ref('home');
const isDetachedWindow = ref(false);
const detachingTabId = ref<string | null>(null);
const splitWorkbenchActive = ref(false);
const splitSecondaryTabId = ref<string | null>(null);
const splitRatio = ref(50);
let splitResizeCleanup: (() => void) | null = null;
const DIALOG_LIGHT_DISMISS_ATTRS: Record<string, string> = { closedby: 'any' };
const compareTwoTabsOpen = ref(false);
const compareTabsDialogRef = ref<HTMLDialogElement | null>(null);
const compareTabASelectRef = ref<HTMLSelectElement | null>(null);
const compareTabAId = ref('');
const compareTabBId = ref('');
const compareTabASide = ref<'primary' | 'right'>('primary');
const compareTabBSide = ref<'primary' | 'right'>('primary');
let compareDialogPressedOutside = false;
const paletteQuery = ref('');
const activeCmdIndex = ref(0);
const paletteInputRef = ref<HTMLInputElement | null>(null);
const cmdListRef = ref<HTMLDivElement | null>(null);
const statusText = ref('');
const activeModal = ref<ActiveModal>(null);
const feedbackOpen = ref(false);
const feedbackUnread = ref(0);
const remoteModalOpen = ref(false);
const checkoutModalOpen = ref(false);
const localeMenuOpen = ref(false);
const toolsMenuOpen = ref(false);
const hydratedTabIds = ref<Set<string>>(new Set(['home']));
const draggingTabId = ref<string | null>(null);
const dragOverTabId = ref<string | null>(null);
const systemPrefersDark = ref<boolean>(
  typeof window !== 'undefined' &&
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(prefers-color-scheme: dark)').matches,
);
const systemPrefersReducedMotion = ref<boolean>(
  typeof window !== 'undefined' &&
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(prefers-reduced-motion: reduce)').matches,
);
const LAST_TABS_STORAGE_KEY = 'cleardiff.lastTabs.v1';
const saveDraft = ref<{ kind: SessionKind; leftPath: string; rightPath: string; basePath?: string; outputPath?: string }>({
  kind: 'textCompare',
  leftPath: '',
  rightPath: '',
});

const updateBanner = ref<UpdateCheckResult | null>(null);
const checkingUpdates = ref(false);
const shellMenuStatus = ref<ShellMenuStatus | null>(null);
const shellMenuBusy = ref(false);
let startupUpdateTimer: number | null = null;
let stopPlatformTelemetry: (() => void) | null = null;

interface ToastAction {
  label: string;
  onClick: () => void;
}
const MAX_TOASTS = 5;
const toasts = ref<Array<{ id: number; msg: string; level: 'info' | 'success' | 'error'; action?: ToastAction }>>([]);
let toastSeq = 1;
const toastTimers = new Map<number, number>();
let mainWindowRevealed = false;

// Split Drag-and-Drop Overlay State (Tauri v2 Native + HTML5 Web/HarmonyOS Fallback)
const isDragHovering = ref(false);
const dragHoverSide = ref<DropSide | null>(null);
const dragPaths = ref<string[]>([]);
const dragItemCount = ref(0);
let unlistenDragDrop: (() => void) | null = null;
let unlistenExternalChange: (() => void) | null = null;
let unlistenHarmonyFileChanged: (() => void) | null = null;
let unlistenOpenCompare: (() => void) | null = null;
let unlistenImportLicense: (() => void) | null = null;
let unlistenShellNotice: (() => void) | null = null;
let unlistenMenuAction: (() => void) | null = null;
let unlistenCloseRequested: (() => void) | null = null;
let licenseImportInFlight = false;
let allowWindowCloseOnce = false;
let closeConfirmInFlight = false;
let persistTabsTimer: number | null = null;
let lastPersistedTabsSig = '';
let lastWatchedKey = '';
let isUnmounted = false;
let htmlDragDepth = 0;
let lastDropSig = '';
let lastDropAt = 0;

function dismissToast(id: number) {
  const timerId = toastTimers.get(id);
  if (timerId !== undefined) {
    window.clearTimeout(timerId);
    toastTimers.delete(id);
  }
  toasts.value = toasts.value.filter((x) => x.id !== id);
}

function notify(msg: string, level: 'info' | 'success' | 'error' = 'info', action?: ToastAction) {
  const id = toastSeq++;
  const localized = localizeDisplayText(msg);
  while (toasts.value.length >= MAX_TOASTS) {
    const oldest = toasts.value[0];
    if (!oldest) break;
    dismissToast(oldest.id);
  }
  toasts.value.push({ id, msg: localized, level, action });
  const timerId = window.setTimeout(() => {
    toastTimers.delete(id);
    toasts.value = toasts.value.filter((x) => x.id !== id);
  }, action ? 6000 : 3600);
  toastTimers.set(id, timerId);
}

async function revealMainWindowOnce() {
  if (mainWindowRevealed || !isTauriRuntime()) return;
  mainWindowRevealed = true;
  await nextTick();
  await new Promise<void>((resolve) => {
    if (typeof requestAnimationFrame === 'function') {
      requestAnimationFrame(() => resolve());
    } else {
      resolve();
    }
  });
  try {
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    const win = getCurrentWindow();
    await win.show();
    await win.setFocus().catch(() => {});
  } catch {
    // Non-fatal if window is already visible
  }
}

const activeTab = computed(() => tabs.value.find((tab) => tab.id === activeTabId.value) ?? tabs.value[0]);
const nonHomeTabs = computed(() => tabs.value.filter((tab) => tab.kind !== 'home'));
const splitSecondaryTab = computed(() => {
  if (!splitWorkbenchActive.value || !splitSecondaryTabId.value) return null;
  const found = tabs.value.find((tab) => tab.id === splitSecondaryTabId.value && tab.kind !== 'home');
  if (!found || found.id === activeTabId.value) return null;
  return found;
});
const isSplitViewRendered = computed(
  () =>
    splitWorkbenchActive.value &&
    activeTabId.value !== 'home' &&
    splitSecondaryTab.value !== null,
);
const splitSecondaryOptions = computed(() =>
  nonHomeTabs.value.filter((tab) => tab.id !== activeTabId.value),
);
const splitGridStyle = computed<Record<string, string> | undefined>(() => {
  if (!isSplitViewRendered.value) return undefined;
  const leftFr = Math.min(72, Math.max(28, splitRatio.value));
  const rightFr = 100 - leftFr;
  return {
    '--wb-split-left': `${leftFr}fr`,
    '--wb-split-right': `${rightFr}fr`,
  };
});
const hasAnyDirtyTab = computed(() => tabs.value.some((tab) => Boolean(tab.dirty)));
const tabsBarRef = ref<HTMLElement | null>(null);

const themeIconName = computed<'sun' | 'moon' | 'leaf'>(() => {
  const th = store.value.preferences.theme;
  const eff = th === 'auto' ? (systemPrefersDark.value ? 'dark' : 'light') : th;
  if (eff === 'dark') return 'moon';
  if (eff === 'eyecare') return 'leaf';
  return 'sun';
});

const themeDisplayName = computed(() => {
  const th = store.value.preferences.theme;
  if (th === 'auto') return t('themeAuto');
  if (th === 'dark') return t('themeDark');
  if (th === 'eyecare') return t('themeEyecare');
  return t('themeLight');
});

const activeStatusText = computed(() => {
  const tab = activeTab.value;
  if (tab && tab.kind !== 'home' && tab.statusText) return tab.statusText;
  return statusText.value || t('ready');
});

function onTabsBarWheel(ev: WheelEvent) {
  const el = tabsBarRef.value;
  if (!el || el.scrollWidth <= el.clientWidth) return;
  if (Math.abs(ev.deltaY) > Math.abs(ev.deltaX)) {
    ev.preventDefault();
    el.scrollLeft += ev.deltaY;
  }
}

watch(
  activeTabId,
  (id) => {
    if (id && !hydratedTabIds.value.has(id)) {
      const next = new Set(hydratedTabIds.value);
      next.add(id);
      hydratedTabIds.value = next;
    }
    void nextTick(() => {
      const activeEl = tabsBarRef.value?.querySelector<HTMLElement>('.wb-tab.active');
      activeEl?.scrollIntoView({ inline: 'nearest', block: 'nearest', behavior: 'smooth' });
    });
  },
  { immediate: true },
);

watch(
  () => (isSplitViewRendered.value ? splitSecondaryTabId.value : null),
  (secId) => {
    if (secId && !hydratedTabIds.value.has(secId)) {
      const next = new Set(hydratedTabIds.value);
      next.add(secId);
      hydratedTabIds.value = next;
    }
  },
  { immediate: true },
);

watch(
  () => [tabs.value.map((tb) => tb.id).join(','), activeTabId.value, splitWorkbenchActive.value] as const,
  () => {
    if (!splitWorkbenchActive.value) return;
    const eligible = nonHomeTabs.value;
    if (eligible.length < 2) {
      splitWorkbenchActive.value = false;
      splitSecondaryTabId.value = null;
      return;
    }
    if (activeTabId.value === 'home') return;
    const currentSecValid =
      splitSecondaryTabId.value !== null &&
      splitSecondaryTabId.value !== activeTabId.value &&
      eligible.some((tb) => tb.id === splitSecondaryTabId.value);
    if (!currentSecValid) {
      splitSecondaryTabId.value = eligible.find((tb) => tb.id !== activeTabId.value)?.id ?? null;
    }
  },
);

watch(
  hasAnyDirtyTab,
  (dirty) => {
    if (isHarmony.value) {
      setHarmonyUnsavedChanges(dirty);
    }
  },
  { immediate: true },
);

watch(
  () => {
    const tab = activeTab.value;
    return [tab?.kind ?? 'home', tab?.title ?? '', Boolean(tab?.dirty), activeLocale.value] as const;
  },
  ([kind, title, dirty]) => {
    const brand = t('appName');
    const fullTitle =
      kind === 'home' || !title
        ? t('appWindowTitle')
        : `${dirty ? '● ' : ''}${title} — ${brand}`;
    if (typeof document !== 'undefined') {
      document.title = fullTitle;
    }
    if (isHarmony.value) {
      setHarmonyWindowTitle(fullTitle);
    } else if (isTauriRuntime()) {
      void import('@tauri-apps/api/window')
        .then(({ getCurrentWindow }) => getCurrentWindow().setTitle(fullTitle))
        .catch(() => {});
    }
  },
  { immediate: true },
);

const dropOverlayMode = computed<DropOverlayMode>(() => {
  if (dragItemCount.value >= 3) return 'merge';
  if (dragItemCount.value === 2) return 'dual';
  return 'split';
});

const dragItemNames = computed(() => dragPaths.value.map((p) => basename(p) || p));

const activeTabDropLabel = computed(() => {
  const cur = activeTab.value;
  if (!cur || cur.kind === 'home') {
    return t('tabHomeDropLabel');
  }
  return sessionKindLabel(cur.kind);
});

const activeLeftDisplayName = computed(() => {
  const cur = activeTab.value;
  if (!cur || cur.kind === 'home') return '';
  if (cur.leftPath) return basename(cur.leftPath) || cur.leftPath;
  return cur.initialLeftLabel || '';
});

const activeRightDisplayName = computed(() => {
  const cur = activeTab.value;
  if (!cur || cur.kind === 'home') return '';
  if (cur.rightPath) return basename(cur.rightPath) || cur.rightPath;
  return cur.initialRightLabel || '';
});

function applyDiffPaletteToDom(root: HTMLElement, palette?: DiffColorPalette | null) {
  const SAFE_COLOR_RE = /^(?:#[0-9a-fA-F]{3,8}|rgba?\(\s*\d{1,3}\s*,\s*\d{1,3}\s*,\s*\d{1,3}(?:\s*,\s*(?:0|1|0?\.\d+))?\s*\))$/;
  const entries: Array<[string | null | undefined, string, string]> = [
    [palette?.addedBg, '--diff-added-bg', '--diff-green-bg'],
    [palette?.removedBg, '--diff-removed-bg', '--diff-red-bg'],
    [palette?.modifiedBg, '--diff-modified-bg', '--diff-blue-bg'],
    [palette?.unimportantBg, '--diff-unimportant-bg', '--diff-unimp-bg'],
    [palette?.conflictBg, '--diff-conflict-bg', '--diff-amber-bg'],
  ];
  for (const [raw, primaryVar, aliasVar] of entries) {
    const val = typeof raw === 'string' ? raw.trim() : '';
    if (val && SAFE_COLOR_RE.test(val)) {
      root.style.setProperty(primaryVar, val);
      root.style.setProperty(aliasVar, val);
    } else {
      root.style.removeProperty(primaryVar);
      root.style.removeProperty(aliasVar);
    }
  }
}

function applyPreferencesToDom(prefs: AppPreferences) {
  const root = document.documentElement;
  const effectiveTheme =
    prefs.theme === 'auto'
      ? systemPrefersDark.value
        ? 'dark'
        : 'light'
      : prefs.theme || 'light';
  root.setAttribute('data-theme', effectiveTheme);
  root.style.colorScheme = effectiveTheme === 'dark' ? 'dark' : 'light';
  root.setAttribute(
    'data-reduce-motion',
    prefs.reduceMotion || systemPrefersReducedMotion.value ? 'true' : 'false',
  );
  const resolvedLocale = resolveLocale(prefs.locale);
  activeLocale.value = resolvedLocale;
  void ensureLocaleLoaded(resolvedLocale);
  root.setAttribute('lang', htmlLangTag());
  root.setAttribute('dir', isRtlLocale(activeLocale.value) ? 'rtl' : 'ltr');
  const customFont = (prefs.editorFontFamily ?? '').trim();
  if (customFont) {
    root.style.setProperty('--font-mono', customFont);
  } else {
    root.style.removeProperty('--font-mono');
  }
  root.style.setProperty('--editor-font-size', `${prefs.fontSize || 13}px`);
  root.style.setProperty('--editor-tab-size', String(prefs.tabSize || 4));
  applyDiffPaletteToDom(root, prefs.diffPalette);
  if (storeLoaded.value) {
    try {
      localStorage.setItem(THEME_CACHE_KEY, prefs.theme || 'light');
      localStorage.setItem(LOCALE_CACHE_KEY, prefs.locale || 'auto');
    } catch {
      // ignore storage quota errors
    }
  }
}

function persistOpenTabs() {
  if (!storeLoaded.value || isDetachedWindow.value) return;
  try {
    if (store.value.preferences.restoreLastTabs === false) {
      localStorage.removeItem(LAST_TABS_STORAGE_KEY);
      return;
    }
    const items = tabs.value
      .filter((tb) => tb.kind !== 'home' && (tb.leftPath || tb.rightPath || tb.basePath))
      .slice(0, 16)
      .map((tb) => ({
        kind: tb.kind as SessionKind,
        title: tb.title,
        leftPath: tb.leftPath,
        rightPath: tb.rightPath,
        basePath: tb.basePath,
        outputPath: tb.outputPath,
      }));
    const activeTabObj = tabs.value.find((tb) => tb.id === activeTabId.value);
    const activeIdx =
      activeTabObj && activeTabObj.kind !== 'home'
        ? items.findIndex(
            (it) =>
              it.kind === activeTabObj.kind &&
              it.leftPath === activeTabObj.leftPath &&
              it.rightPath === activeTabObj.rightPath,
          )
        : -1;
    localStorage.setItem(LAST_TABS_STORAGE_KEY, JSON.stringify({ activeIdx, items }));
  } catch {
    // ignore storage quota errors
  }
}

function restorePersistedTabsIfEnabled() {
  if (store.value.preferences.restoreLastTabs === false) return;
  if (tabs.value.length > 1) return;
  try {
    const raw = localStorage.getItem(LAST_TABS_STORAGE_KEY);
    if (!raw) return;
    const parsed = JSON.parse(raw) as {
      activeIdx?: number;
      items?: Array<{
        kind: SessionKind;
        title?: string;
        leftPath?: string;
        rightPath?: string;
        basePath?: string;
        outputPath?: string;
      }>;
    };
    const items = Array.isArray(parsed?.items) ? parsed.items : [];
    const openedIds: string[] = [];
    for (const item of items.slice(0, 16)) {
      if (!item || typeof item.kind !== 'string') continue;
      if (isMacAppStore.value && item.kind === 'gitCompare') continue;
      const before = tabs.value.length;
      openTab(
        item.kind,
        item.leftPath || '',
        item.rightPath || '',
        item.title,
        item.basePath,
        item.outputPath,
        { skipRecent: true },
      );
      if (tabs.value.length > before) {
        openedIds.push(tabs.value[tabs.value.length - 1].id);
      }
    }
    if (
      typeof parsed?.activeIdx === 'number' &&
      parsed.activeIdx >= 0 &&
      parsed.activeIdx < openedIds.length
    ) {
      activeTabId.value = openedIds[parsed.activeIdx];
    } else if (openedIds.length > 0) {
      activeTabId.value = openedIds[openedIds.length - 1];
    }
  } catch {
    // ignore corrupt localStorage
  }
}

function schedulePersistOpenTabs() {
  if (persistTabsTimer !== null) {
    window.clearTimeout(persistTabsTimer);
  }
  persistTabsTimer = window.setTimeout(() => {
    persistTabsTimer = null;
    persistOpenTabs();
  }, 260);
}

watch(
  () => {
    const restore = store.value.preferences.restoreLastTabs !== false ? '1' : '0';
    const sig = tabs.value
      .map((tb) => `${tb.id}\t${tb.kind}\t${tb.title}\t${tb.leftPath}\t${tb.rightPath}\t${tb.basePath ?? ''}\t${tb.outputPath ?? ''}`)
      .join('\n');
    return `${restore}|${activeTabId.value}|${sig}`;
  },
  (nextSig) => {
    // Prune closed tabs from hydratedTabIds to avoid retaining stale IDs
    const liveIds = new Set(tabs.value.map((tb) => tb.id));
    if (hydratedTabIds.value.size > liveIds.size) {
      const pruned = new Set<string>();
      for (const id of hydratedTabIds.value) {
        if (liveIds.has(id)) pruned.add(id);
      }
      hydratedTabIds.value = pruned;
    }
    if (nextSig === lastPersistedTabsSig) return;
    lastPersistedTabsSig = nextSig;
    schedulePersistOpenTabs();
  },
);

function onTabDragStart(tab: WorkbenchTab, ev: DragEvent) {
  if (tab.id === 'home') {
    ev.preventDefault();
    return;
  }
  draggingTabId.value = tab.id;
  if (ev.dataTransfer) {
    ev.dataTransfer.effectAllowed = 'move';
    ev.dataTransfer.setData('text/plain', tab.id);
  }
}

function onTabDragOver(tab: WorkbenchTab, ev: DragEvent) {
  if (!draggingTabId.value || tab.id === 'home' || tab.id === draggingTabId.value) return;
  ev.preventDefault();
  if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'move';
  dragOverTabId.value = tab.id;
}

function onTabDragLeave(tab: WorkbenchTab) {
  if (dragOverTabId.value === tab.id) dragOverTabId.value = null;
}

function onTabDrop(targetTab: WorkbenchTab, ev: DragEvent) {
  if (!draggingTabId.value || targetTab.id === 'home') return;
  ev.preventDefault();
  const fromIdx = tabs.value.findIndex((tb) => tb.id === draggingTabId.value);
  const toIdx = tabs.value.findIndex((tb) => tb.id === targetTab.id);
  if (fromIdx > 0 && toIdx > 0 && fromIdx !== toIdx) {
    const next = [...tabs.value];
    const [moved] = next.splice(fromIdx, 1);
    next.splice(toIdx, 0, moved);
    tabs.value = next;
  }
  draggingTabId.value = null;
  dragOverTabId.value = null;
}

function onTabDragEnd() {
  draggingTabId.value = null;
  dragOverTabId.value = null;
}

const EMPTY_VIEW_DEFAULTS: Record<string, unknown> = Object.freeze({});

function getViewDefaults(kind: SessionKind): Record<string, unknown> {
  const map = store.value.preferences.viewDefaults;
  if (map && typeof map === 'object' && !Array.isArray(map)) {
    const entry = map[kind];
    if (entry && typeof entry === 'object' && !Array.isArray(entry)) {
      return entry;
    }
  }
  return EMPTY_VIEW_DEFAULTS;
}

async function handleUpdateViewDefaults(kind: SessionKind, opts: Record<string, unknown>) {
  const current = store.value.preferences;
  const prevMap =
    current.viewDefaults && typeof current.viewDefaults === 'object' ? current.viewDefaults : {};
  const mergedKind = { ...(prevMap[kind] ?? {}), ...opts };
  const nextPrefs: AppPreferences = {
    ...current,
    viewDefaults: { ...prevMap, [kind]: mergedKind },
  };
  store.value.preferences = nextPrefs;
  try {
    store.value.preferences = await savePreferences(nextPrefs);
  } catch {
    // Non-fatal background preference persistence
  }
}

async function handleResetViewDefaults() {
  const nextPrefs: AppPreferences = {
    ...store.value.preferences,
    viewDefaults: {},
  };
  try {
    store.value.preferences = await savePreferences(nextPrefs);
    notify(t('toastViewDefaultsReset'), 'success');
  } catch (err) {
    notify(String(err), 'error');
  }
}

function formatTabTitle(
  kind: SessionKind,
  leftPath: string,
  rightPath: string,
  leftFallback = '',
  rightFallback = '',
): string {
  const leftName = leftPath ? basename(leftPath) : leftFallback;
  const rightName = rightPath ? basename(rightPath) : rightFallback;
  if (kind === 'textEdit') {
    return leftName || sessionKindLabel(kind);
  }
  if (kind === 'gitCompare') {
    if (leftName && rightPath) return `${leftName} (${rightPath})`;
    if (leftName) return `Git: ${leftName}`;
    return sessionKindLabel(kind);
  }
  if (leftName && rightName) {
    return `${leftName} ⇄ ${rightName}`;
  }
  if (leftName) {
    return `${leftName} ⇄ …`;
  }
  if (rightName) {
    return `… ⇄ ${rightName}`;
  }
  return sessionKindLabel(kind);
}

function openTab(
  kind: SessionKind,
  leftPath = '',
  rightPath = '',
  title?: string,
  basePath?: string,
  outputPath?: string,
  inlineOpts?: {
    initialLeftText?: string;
    initialBaseText?: string;
    initialRightText?: string;
    initialLeftLabel?: string;
    initialRightLabel?: string;
    skipRecent?: boolean;
  },
) {
  if (kind === 'gitCompare' && isMacAppStore.value) {
    return;
  }
  const id = `tab-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
  const computedTitle =
    title ||
    formatTabTitle(
      kind,
      leftPath,
      rightPath,
      inlineOpts?.initialLeftLabel || '',
      inlineOpts?.initialRightLabel || '',
    );
  tabs.value.push({
    id,
    title: computedTitle,
    kind,
    leftPath,
    rightPath,
    basePath,
    outputPath,
    refreshNonce: 0,
    refreshPaths: [],
    initialLeftText: inlineOpts?.initialLeftText,
    initialBaseText: inlineOpts?.initialBaseText,
    initialRightText: inlineOpts?.initialRightText,
    initialLeftLabel: inlineOpts?.initialLeftLabel,
    initialRightLabel: inlineOpts?.initialRightLabel,
  });
  activeTabId.value = id;
  if (((leftPath && rightPath) || (kind === 'textEdit' && leftPath)) && !inlineOpts?.skipRecent) {
    void recordRecent(kind, leftPath, rightPath, basePath).then((s) => {
      store.value = s;
    });
  }
}

const MAX_CLOSED_TAB_INLINE_CHARS = 256 * 1024;

function pushClosedTabSnapshot(tab: WorkbenchTab) {
  if (tab.kind === 'home') return;
  const trimInline = (text: string | undefined, hasPath: boolean): string | undefined => {
    if (!text || hasPath) return undefined;
    return text.length <= MAX_CLOSED_TAB_INLINE_CHARS ? text : undefined;
  };
  const trimDataPath = (p: string): string =>
    p.startsWith('data:') && p.length > MAX_CLOSED_TAB_INLINE_CHARS ? '' : p;
  closedTabStack.value.unshift({
    ...tab,
    leftPath: trimDataPath(tab.leftPath),
    rightPath: trimDataPath(tab.rightPath),
    basePath: tab.basePath ? trimDataPath(tab.basePath) : tab.basePath,
    dirty: false,
    refreshNonce: 0,
    refreshPaths: [],
    initialLeftText: trimInline(tab.initialLeftText, Boolean(tab.leftPath.trim())),
    initialBaseText: trimInline(tab.initialBaseText, Boolean((tab.basePath ?? '').trim())),
    initialRightText: trimInline(tab.initialRightText, Boolean(tab.rightPath.trim())),
  });
  if (closedTabStack.value.length > 20) {
    closedTabStack.value.length = 20;
  }
}

async function closeTab(id: string, skipConfirm = false): Promise<boolean> {
  if (id === 'home') return false;
  const idx = tabs.value.findIndex((x) => x.id === id);
  if (idx < 0) return false;
  const tab = tabs.value[idx];
  if (!skipConfirm && tab.dirty) {
    const ok = await appConfirm(
      t('msg.app.closeDirtyTab', { title: tab.title }),
      {
        title: t('tabUnsavedTitle'),
        confirmText: t('tabDiscardClose'),
        danger: true,
      },
    );
    if (!ok) return false;
  }
  if (tab.dirty) {
    // User explicitly chose "Discard & Close" — don't resurrect these edits as a recovery draft
    discardDraftForSession(tab.kind, tab.leftPath, tab.rightPath, tab.basePath ?? '', tab.outputPath ?? '');
  }
  const latestIdx = tabs.value.findIndex((x) => x.id === id);
  if (latestIdx < 0) return false;
  const [removed] = tabs.value.splice(latestIdx, 1);
  if (removed) pushClosedTabSnapshot(removed);
  if (activeTabId.value === id) {
    activeTabId.value = tabs.value[Math.max(0, latestIdx - 1)]?.id ?? 'home';
  }
  return true;
}

async function closeTabBatch(targetIds: string[]) {
  const closable = tabs.value.filter((t) => t.id !== 'home' && targetIds.includes(t.id));
  if (closable.length === 0) return;
  const dirtyTabs = closable.filter((t) => t.dirty);
  if (dirtyTabs.length > 0) {
    const names = dirtyTabs.slice(0, 5).map((t) => `• ${t.title}`).join('\n');
    const ok = await appConfirm(
      t('msg.app.closeDirtyTabs', { count: dirtyTabs.length, names }),
      {
        title: t('tabUnsavedTitle'),
        confirmText: t('tabDiscardClose'),
        danger: true,
      },
    );
    if (!ok) return;
  }
  for (const t of closable) {
    await closeTab(t.id, true);
  }
}

function reopenLastClosedTab() {
  const snap = closedTabStack.value.shift();
  if (!snap || snap.kind === 'home') {
    notify(t('tabNoClosedReopen'), 'info');
    return;
  }
  openTab(
    snap.kind,
    snap.leftPath,
    snap.rightPath,
    snap.title,
    snap.basePath,
    snap.outputPath,
    {
      initialLeftText: snap.initialLeftText,
      initialBaseText: snap.initialBaseText,
      initialRightText: snap.initialRightText,
      initialLeftLabel: snap.initialLeftLabel,
      initialRightLabel: snap.initialRightLabel,
    },
  );
}

function duplicateTab(id: string) {
  const src = tabs.value.find((t) => t.id === id);
  if (!src || src.kind === 'home') return;
  openTab(
    src.kind,
    src.leftPath,
    src.rightPath,
    src.title,
    src.basePath,
    src.outputPath,
    {
      initialLeftText: src.initialLeftText,
      initialBaseText: src.initialBaseText,
      initialRightText: src.initialRightText,
      initialLeftLabel: src.initialLeftLabel,
      initialRightLabel: src.initialRightLabel,
    },
  );
}

function openTabContextMenu(tab: WorkbenchTab, ev: MouseEvent) {
  ev.preventDefault();
  const menuW = 210;
  const menuH = 260;
  tabCtxMenu.value = {
    x: Math.max(6, Math.min(ev.clientX, window.innerWidth - menuW)),
    y: Math.max(6, Math.min(ev.clientY, window.innerHeight - menuH)),
    tabId: tab.id,
  };
}

function closeOtherTabs(keepId: string) {
  const ids = tabs.value.filter((t) => t.id !== 'home' && t.id !== keepId).map((t) => t.id);
  void closeTabBatch(ids);
}

function closeTabsToRight(anchorId: string) {
  const idx = tabs.value.findIndex((t) => t.id === anchorId);
  if (idx < 0) return;
  const ids = tabs.value.slice(idx + 1).map((t) => t.id);
  void closeTabBatch(ids);
}

function closeAllTabs() {
  const ids = tabs.value.filter((t) => t.id !== 'home').map((t) => t.id);
  void closeTabBatch(ids);
}

function selectTab(tabId: string) {
  if (splitWorkbenchActive.value && tabId !== 'home' && tabId === splitSecondaryTabId.value) {
    const prevActive = activeTabId.value;
    activeTabId.value = tabId;
    if (prevActive !== 'home' && tabs.value.some((tb) => tb.id === prevActive)) {
      splitSecondaryTabId.value = prevActive;
    }
    return;
  }
  activeTabId.value = tabId;
}

function toggleSplitWorkbench() {
  if (splitWorkbenchActive.value) {
    splitWorkbenchActive.value = false;
    splitSecondaryTabId.value = null;
    return;
  }
  const eligible = nonHomeTabs.value;
  if (eligible.length < 2) {
    notify(
      tr('请至少打开 2 个对比标签页以开启分屏对照', 'Open at least 2 session tabs to enable Split Workbench'),
      'info',
    );
    return;
  }
  if (activeTabId.value === 'home') {
    activeTabId.value = eligible[0].id;
    splitSecondaryTabId.value = eligible[1].id;
  } else {
    splitSecondaryTabId.value = eligible.find((tb) => tb.id !== activeTabId.value)?.id ?? null;
  }
  splitRatio.value = 50;
  splitWorkbenchActive.value = true;
}

function openTabInSplitPane(tabId: string) {
  const target = tabs.value.find((tb) => tb.id === tabId && tb.kind !== 'home');
  if (!target) return;
  const eligible = nonHomeTabs.value;
  if (eligible.length < 2) {
    notify(
      tr('请至少打开 2 个对比标签页以开启分屏对照', 'Open at least 2 session tabs to enable Split Workbench'),
      'info',
    );
    return;
  }
  if (activeTabId.value === 'home' || activeTabId.value === target.id) {
    const primary = eligible.find((tb) => tb.id !== target.id);
    if (!primary) return;
    activeTabId.value = primary.id;
  }
  splitSecondaryTabId.value = target.id;
  splitWorkbenchActive.value = true;
}

function handleSelectSplitSecondary(nextTabId: string) {
  if (!nextTabId || nextTabId === 'home') return;
  if (nextTabId === activeTabId.value) {
    swapSplitPanes();
    return;
  }
  if (tabs.value.some((tb) => tb.id === nextTabId && tb.kind !== 'home')) {
    splitSecondaryTabId.value = nextTabId;
  }
}

function swapSplitPanes() {
  if (!isSplitViewRendered.value || !splitSecondaryTabId.value) return;
  const prevPrimary = activeTabId.value;
  const prevSecondary = splitSecondaryTabId.value;
  activeTabId.value = prevSecondary;
  splitSecondaryTabId.value = prevPrimary;
}

function closeSplitWorkbench() {
  splitWorkbenchActive.value = false;
  splitSecondaryTabId.value = null;
}

const FOLDER_TAB_KINDS = new Set<WorkbenchTab['kind']>([
  'folderCompare',
  'folderSync',
  'folderMerge',
  'gitCompare',
]);

interface ExtractedTabSource {
  tab: WorkbenchTab;
  path: string;
  inlineText?: string;
  label: string;
  isFolder: boolean;
  hasAlternateRight: boolean;
}

function extractTabCompareSource(
  tab: WorkbenchTab | undefined,
  side: 'primary' | 'right' = 'primary',
): ExtractedTabSource | null {
  if (!tab || tab.kind === 'home') return null;
  const left = tab.leftPath.trim();
  const right = tab.rightPath.trim();
  const hasDualPaths = Boolean(left && right && left !== right);
  const hasDualInline =
    !left &&
    !right &&
    tab.initialLeftText !== undefined &&
    tab.initialRightText !== undefined &&
    tab.initialRightText.length > 0;
  const hasAlternateRight = hasDualPaths || hasDualInline;
  const useRight = side === 'right' && hasAlternateRight;
  const chosenPath = useRight && hasDualPaths ? right : left || right;
  const chosenInline = !chosenPath
    ? useRight && hasDualInline
      ? tab.initialRightText
      : (tab.initialLeftText ?? tab.initialRightText)
    : undefined;
  const label = chosenPath
    ? basename(chosenPath) || chosenPath
    : useRight
      ? (tab.initialRightLabel || tab.title || sessionKindLabel(tab.kind))
      : (tab.initialLeftLabel || tab.initialRightLabel || tab.title || sessionKindLabel(tab.kind));
  return {
    tab,
    path: chosenPath,
    inlineText: chosenInline,
    label,
    isFolder: FOLDER_TAB_KINDS.has(tab.kind),
    hasAlternateRight,
  };
}

const compareTabASource = computed(() =>
  extractTabCompareSource(
    nonHomeTabs.value.find((tb) => tb.id === compareTabAId.value),
    compareTabASide.value,
  ),
);

const compareTabBSource = computed(() =>
  extractTabCompareSource(
    nonHomeTabs.value.find((tb) => tb.id === compareTabBId.value),
    compareTabBSide.value,
  ),
);

const compareTwoTabsTargetKind = computed<'folderCompare' | 'textCompare'>(() =>
  compareTabASource.value?.isFolder && compareTabBSource.value?.isFolder
    ? 'folderCompare'
    : 'textCompare',
);

const compareTwoTabsSameSelection = computed(
  () =>
    Boolean(compareTabAId.value && compareTabAId.value === compareTabBId.value) &&
    compareTabASide.value === compareTabBSide.value,
);

watch(compareTabAId, () => {
  compareTabASide.value = 'primary';
});

watch(compareTabBId, () => {
  compareTabBSide.value = 'primary';
});

watch(
  () => nonHomeTabs.value.map((tb) => tb.id).join(','),
  () => {
    if (!compareTwoTabsOpen.value) return;
    const eligible = nonHomeTabs.value;
    if (!eligible.some((tb) => tb.id === compareTabAId.value)) {
      compareTabAId.value = eligible[0]?.id ?? '';
    }
    if (!eligible.some((tb) => tb.id === compareTabBId.value)) {
      compareTabBId.value =
        eligible.find((tb) => tb.id !== compareTabAId.value)?.id ?? eligible[0]?.id ?? '';
    }
  },
);

function openCompareTwoTabsModal(preferredTabAId?: string) {
  tabCtxMenu.value = null;
  toolsMenuOpen.value = false;
  localeMenuOpen.value = false;
  const eligible = nonHomeTabs.value;
  const chosenA =
    (preferredTabAId && eligible.some((tb) => tb.id === preferredTabAId) ? preferredTabAId : '') ||
    (activeTabId.value !== 'home' && eligible.some((tb) => tb.id === activeTabId.value)
      ? activeTabId.value
      : '') ||
    eligible[0]?.id ||
    '';
  const chosenB =
    (splitSecondaryTabId.value &&
    splitSecondaryTabId.value !== chosenA &&
    eligible.some((tb) => tb.id === splitSecondaryTabId.value)
      ? splitSecondaryTabId.value
      : '') ||
    eligible.find((tb) => tb.id !== chosenA)?.id ||
    eligible[0]?.id ||
    '';
  compareTabAId.value = chosenA;
  compareTabBId.value = chosenB;
  compareTabASide.value = 'primary';
  compareTabBSide.value = 'primary';
  compareTwoTabsOpen.value = true;
}

function closeCompareTwoTabsModal() {
  const el = compareTabsDialogRef.value;
  if (el && el.open) {
    try {
      el.close();
    } catch {
      el.removeAttribute('open');
    }
  }
  compareTwoTabsOpen.value = false;
}

function onCompareTabsDialogClose() {
  const el = compareTabsDialogRef.value;
  if (el) el.returnValue = '';
  compareTwoTabsOpen.value = false;
}

function isPointerOutsideDialog(ev: PointerEvent, dialog: HTMLDialogElement): boolean {
  const rect = dialog.getBoundingClientRect();
  return (
    ev.clientX < rect.left ||
    ev.clientX > rect.right ||
    ev.clientY < rect.top ||
    ev.clientY > rect.bottom
  );
}

function onCompareTabsPointerDown(ev: PointerEvent) {
  if (typeof HTMLDialogElement !== 'undefined' && 'closedBy' in HTMLDialogElement.prototype) return;
  const el = compareTabsDialogRef.value;
  if (!el || !el.open) return;
  compareDialogPressedOutside = isPointerOutsideDialog(ev, el);
}

function onCompareTabsPointerUp(ev: PointerEvent) {
  if (typeof HTMLDialogElement !== 'undefined' && 'closedBy' in HTMLDialogElement.prototype) return;
  const el = compareTabsDialogRef.value;
  if (!el || !el.open) return;
  const shouldClose = compareDialogPressedOutside && isPointerOutsideDialog(ev, el);
  compareDialogPressedOutside = false;
  if (shouldClose) {
    closeCompareTwoTabsModal();
  }
}

function swapCompareTwoTabsSelection() {
  const prevA = compareTabAId.value;
  const prevASide = compareTabASide.value;
  const prevB = compareTabBId.value;
  const prevBSide = compareTabBSide.value;
  compareTabAId.value = prevB;
  compareTabBId.value = prevA;
  void nextTick(() => {
    compareTabASide.value = prevBSide;
    compareTabBSide.value = prevASide;
  });
}

function describeTabCompareSource(src: ExtractedTabSource | null): string {
  if (!src) return tr('未选择标签页', 'No tab selected');
  if (src.path) return src.path;
  if (src.inlineText !== undefined) {
    return `${tr('内联草稿文本', 'Inline scratchpad')} (${src.inlineText.length})`;
  }
  return tr('空会话（打开后可继续输入或拖入目标）', 'Empty session (ready to pick or drop target)');
}

function launchCompareTwoTabs() {
  const srcA = compareTabASource.value;
  const srcB = compareTabBSource.value;
  if (!srcA || !srcB || nonHomeTabs.value.length < 2) {
    notify(
      tr('请先打开至少 2 个会话标签页以直接对比', 'Open at least 2 session tabs to compare directly'),
      'info',
    );
    return;
  }
  const targetKind = compareTwoTabsTargetKind.value;
  const title = `${srcA.label} ⇄ ${srcB.label}`;
  closeCompareTwoTabsModal();
  if (targetKind === 'folderCompare') {
    openTab('folderCompare', srcA.path, srcB.path, title);
  } else {
    openTab('textCompare', srcA.path, srcB.path, title, undefined, undefined, {
      initialLeftText: srcA.path ? undefined : srcA.inlineText,
      initialRightText: srcB.path ? undefined : srcB.inlineText,
      initialLeftLabel: srcA.path ? undefined : srcA.label,
      initialRightLabel: srcB.path ? undefined : srcB.label,
    });
  }
  notify(`${tr('已打开标签直接对比', 'Opened direct tab comparison')}: ${title}`, 'success');
}

watch(compareTwoTabsOpen, async (open) => {
  if (!open) return;
  await nextTick();
  const el = compareTabsDialogRef.value;
  if (el && !el.open) {
    if (typeof el.showModal === 'function') {
      try {
        el.showModal();
      } catch {
        el.setAttribute('open', '');
      }
    } else {
      el.setAttribute('open', '');
    }
  }
  compareTabASelectRef.value?.focus();
});

watch(activeModal, async (next) => {
  if (next === 'palette') {
    paletteQuery.value = '';
    activeCmdIndex.value = 0;
    await nextTick();
    paletteInputRef.value?.focus();
  }
});

function startSplitResize(ev: PointerEvent) {
  if (!isSplitViewRendered.value) return;
  const mainEl = (ev.currentTarget as HTMLElement | null)?.parentElement;
  if (!mainEl) return;
  const rect = mainEl.getBoundingClientRect();
  if (rect.width < 960) return;
  ev.preventDefault();
  if (splitResizeCleanup) {
    splitResizeCleanup();
    splitResizeCleanup = null;
  }
  const onMove = (moveEv: PointerEvent) => {
    const pct = ((moveEv.clientX - rect.left) / Math.max(1, rect.width)) * 100;
    splitRatio.value = Math.round(Math.min(72, Math.max(28, pct)) * 10) / 10;
  };
  const cleanup = () => {
    window.removeEventListener('pointermove', onMove);
    window.removeEventListener('pointerup', cleanup);
    window.removeEventListener('pointercancel', cleanup);
    document.body.style.cursor = '';
    splitResizeCleanup = null;
  };
  splitResizeCleanup = cleanup;
  document.body.style.cursor = 'col-resize';
  window.addEventListener('pointermove', onMove);
  window.addEventListener('pointerup', cleanup);
  window.addEventListener('pointercancel', cleanup);
}

const MAX_DETACHED_INLINE_CHARS = 24 * 1024;

interface DetachedSessionSnapshot {
  kind: SessionKind;
  title: string;
  leftPath: string;
  rightPath: string;
  basePath?: string | null;
  outputPath?: string | null;
  initialLeftText?: string;
  initialBaseText?: string;
  initialRightText?: string;
  initialLeftLabel?: string;
  initialRightLabel?: string;
}

async function detachTabToWindow(id: string) {
  if (id === 'home' || isHarmony.value || detachingTabId.value) return;
  const tab = tabs.value.find((x) => x.id === id);
  if (!tab || tab.kind === 'home') return;

  if (tab.dirty) {
    const ok = await appConfirm(
      tr(
        '当前标签页有未保存修改。分离到独立窗口仅传递文件路径，未保存内容不会同步到新窗口，是否继续分离？',
        'This tab has unsaved changes. Detaching passes file paths only and will not transfer unsaved edits. Detach anyway?',
      ),
      {
        title: tr('分离到独立窗口', 'Detach to Window'),
        confirmText: tr('继续分离', 'Detach Anyway'),
        danger: true,
      },
    );
    if (!ok) return;
  }

  const snapshot: DetachedSessionSnapshot = {
    kind: tab.kind,
    title: tab.title,
    leftPath: tab.leftPath,
    rightPath: tab.rightPath,
    basePath: tab.basePath ?? null,
    outputPath: tab.outputPath ?? null,
  };
  if (!tab.leftPath.trim() && !tab.rightPath.trim()) {
    const totalInline =
      (tab.initialLeftText?.length ?? 0) +
      (tab.initialBaseText?.length ?? 0) +
      (tab.initialRightText?.length ?? 0);
    if (totalInline > 0 && totalInline <= MAX_DETACHED_INLINE_CHARS) {
      if (tab.initialLeftText !== undefined) snapshot.initialLeftText = tab.initialLeftText;
      if (tab.initialBaseText !== undefined) snapshot.initialBaseText = tab.initialBaseText;
      if (tab.initialRightText !== undefined) snapshot.initialRightText = tab.initialRightText;
      if (tab.initialLeftLabel) snapshot.initialLeftLabel = tab.initialLeftLabel;
      if (tab.initialRightLabel) snapshot.initialRightLabel = tab.initialRightLabel;
    }
  }

  detachingTabId.value = id;
  try {
    const sessionJson = JSON.stringify(snapshot);
    await openDetachedSessionWindow(sessionJson, tab.title);
    if (isUnmounted) return;

    const latestIdx = tabs.value.findIndex((x) => x.id === id);
    if (latestIdx > 0 && tabs.value.length > 1) {
      const removed = tabs.value[latestIdx];
      if (removed?.dirty) {
        discardDraftForSession(
          removed.kind,
          removed.leftPath,
          removed.rightPath,
          removed.basePath ?? '',
          removed.outputPath ?? '',
        );
      }
      tabs.value.splice(latestIdx, 1);
      if (activeTabId.value === id) {
        const fallback =
          tabs.value[Math.min(latestIdx, tabs.value.length - 1)] ??
          tabs.value[Math.max(0, latestIdx - 1)];
        activeTabId.value = fallback?.id ?? 'home';
      }
      if (splitSecondaryTabId.value === id) {
        const alt = tabs.value.find((x) => x.kind !== 'home' && x.id !== activeTabId.value);
        splitSecondaryTabId.value = alt?.id ?? null;
        if (!alt) splitWorkbenchActive.value = false;
      }
    }
    notify(`${tr('已分离到独立窗口', 'Detached to independent window')}: ${tab.title}`, 'success');
  } catch (err) {
    if (!isUnmounted) notify(formatUserError(err), 'error');
  } finally {
    detachingTabId.value = null;
  }
}

function openDetachedSessionPayload(payloadJson: string): boolean {
  try {
    const parsed = JSON.parse(payloadJson) as Partial<DetachedSessionSnapshot> | null;
    if (!parsed || typeof parsed !== 'object') return false;
    const kind = typeof parsed.kind === 'string' ? (parsed.kind as SessionKind) : null;
    if (!kind || !VALID_IMPORT_SESSION_KINDS.has(kind)) return false;
    if (isMacAppStore.value && kind === 'gitCompare') return false;
    const leftPath = typeof parsed.leftPath === 'string' ? parsed.leftPath : '';
    const rightPath = typeof parsed.rightPath === 'string' ? parsed.rightPath : '';
    const title =
      typeof parsed.title === 'string' && parsed.title.trim() ? parsed.title.trim() : undefined;
    const basePath =
      typeof parsed.basePath === 'string' && parsed.basePath ? parsed.basePath : undefined;
    const outputPath =
      typeof parsed.outputPath === 'string' && parsed.outputPath ? parsed.outputPath : undefined;
    openTab(kind, leftPath, rightPath, title, basePath, outputPath, {
      skipRecent: true,
      initialLeftText: typeof parsed.initialLeftText === 'string' ? parsed.initialLeftText : undefined,
      initialBaseText: typeof parsed.initialBaseText === 'string' ? parsed.initialBaseText : undefined,
      initialRightText: typeof parsed.initialRightText === 'string' ? parsed.initialRightText : undefined,
      initialLeftLabel: typeof parsed.initialLeftLabel === 'string' ? parsed.initialLeftLabel : undefined,
      initialRightLabel: typeof parsed.initialRightLabel === 'string' ? parsed.initialRightLabel : undefined,
    });
    return true;
  } catch {
    return false;
  }
}

function updateTabPaths(tab: WorkbenchTab, left: string, right: string, base?: string, output?: string) {
  tab.leftPath = left;
  tab.rightPath = right;
  if (base !== undefined) tab.basePath = base;
  if (output !== undefined) tab.outputPath = output;
  if (tab.kind !== 'home') {
    const nextTitle = formatTabTitle(
      tab.kind,
      left,
      right,
      tab.initialLeftLabel || '',
      tab.initialRightLabel || '',
    );
    tab.title = nextTitle;
    if ((left && right) || (tab.kind === 'textEdit' && left)) {
      void recordRecent(tab.kind, left, right, base ?? tab.basePath).then((s) => {
        store.value = s;
      });
    }
  }
}

async function launchClipboardCompare() {
  let clipText = '';
  try {
    clipText = await readClipboardText();
  } catch {
    // Clipboard unavailable; open scratchpad ready for manual paste.
  }
  openTab('textCompare', '', '', t('clipboardCompare'), undefined, undefined, {
    initialLeftText: clipText,
    initialRightText: '',
    initialLeftLabel: t('tabClipboardLeft'),
    initialRightLabel: t('tabClipboardRight'),
  });
  notify(
    clipText
      ? tr(
          '已将剪贴板内容载入左侧，可在右侧粘贴目标文本立即对比',
          'Loaded clipboard text into Left pane — paste target text on the Right to compare',
        )
      : isHarmony.value
        ? tr(
            '已打开剪贴板对比工作区，在左右两侧按 Ctrl+V 粘贴文本即可立即对比',
            'Opened Clipboard Quick Compare — press Ctrl+V in Left & Right panes to compare instantly',
          )
        : tr(
            '已打开剪贴板快速对比工作区，可直接粘贴或编辑两侧文本',
            'Opened Clipboard Quick Compare scratchpad — paste or type on both sides',
          ),
    'info',
  );
}

async function launchDemo(kind: SessionKind) {
  try {
    const demo = await ensureDemoWorkspace();
    const prefix = `${t('demoBtn')}: `;
    if (kind === 'folderCompare') {
      openTab('folderCompare', demo.folderLeft, demo.folderRight, `${prefix}${t('folderCompare')}`);
    } else if (kind === 'folderSync') {
      openTab('folderSync', demo.folderLeft, demo.folderRight, `${prefix}${t('folderSync')}`);
    } else if (kind === 'folderMerge') {
      const mergeLeft = isTauriRuntime() ? demo.folderLeft : 'demo://release-v1.0-hotfix';
      const mergeOut = isTauriRuntime() ? undefined : 'demo://release-v1.1-merged';
      openTab(
        'folderMerge',
        mergeLeft,
        demo.folderRight,
        `${prefix}${t('folderMerge')}`,
        demo.folderLeft,
        mergeOut,
      );
    } else if (kind === 'textCompare') {
      openTab('textCompare', demo.textLeft, demo.textRight, `${prefix}service.ts`);
    } else if (kind === 'textEdit') {
      openTab('textEdit', demo.textLeft, '', `${prefix}service.ts`);
    } else if (kind === 'registryCompare') {
      openTab(
        'registryCompare',
        'demo://registry-baseline.reg',
        'demo://registry-current.reg',
        `${prefix}${tr('注册表对比', 'Registry Compare')}`,
      );
    } else if (kind === 'textMerge') {
      openTab('textMerge', demo.mergeLeft, demo.mergeRight, `${prefix}${t('textMerge')}`, demo.mergeBase, demo.mergeOutput);
    } else if (kind === 'patchApply') {
      const [lDoc, rDoc] = await Promise.all([
        readTextFile(demo.textLeft),
        readTextFile(demo.textRight),
      ]);
      const patchText = await exportUnifiedPatch('a/service_v1.ts', 'b/service_v2.ts', lDoc.content, rDoc.content, 3);
      openTab('patchApply', demo.textLeft, '', `${prefix}${t('patchApply')}`, undefined, undefined, {
        initialLeftText: lDoc.content,
        initialRightText: patchText,
      });
    } else if (kind === 'tableCompare') {
      openTab('tableCompare', demo.tableLeft, demo.tableRight, `${prefix}${t('tableCompare')}`);
    } else if (kind === 'hexCompare') {
      openTab('hexCompare', demo.hexLeft, demo.hexRight, `${prefix}${t('hexCompare')}`);
    } else if (kind === 'pictureCompare') {
      openTab('pictureCompare', demo.imageLeft, demo.imageRight, `${prefix}${t('pictureCompare')}`);
    } else if (kind === 'gitCompare') {
      openTab('gitCompare', demo.gitRepo, 'main...feature/v1.0.1', `${prefix}Git`);
    }
  } catch (err) {
    notify(String(err), 'error');
  }
}

function openSaveSessionModal(kind: SessionKind, leftPath: string, rightPath: string, basePath?: string, outputPath?: string) {
  saveDraft.value = { kind, leftPath, rightPath, basePath, outputPath };
  activeModal.value = 'saveSession';
}

function handleSaveRecentAsSession(r: RecentComparison) {
  openSaveSessionModal(r.kind, r.leftPath, r.rightPath, r.basePath ?? undefined);
}

async function handleSaveSessionConfirm(name: string, folder: string, notes: string) {
  const session: SavedSession = {
    id: '',
    name,
    kind: saveDraft.value.kind,
    folder,
    leftPath: saveDraft.value.leftPath,
    rightPath: saveDraft.value.rightPath,
    basePath: saveDraft.value.basePath ?? null,
    outputPath: saveDraft.value.outputPath?.trim() || null,
    pinned: false,
    notes,
    updatedAt: new Date().toISOString(),
    optionsJson: null,
  };
  await upsertSession(session);
  store.value = await loadSessionStore();
  activeModal.value = null;
  notify(`${t('toastSessionSaved')}: ${name}`, 'success');
}

async function handleTogglePinSaved(session: SavedSession) {
  try {
    await upsertSession({ ...session, pinned: !session.pinned });
    store.value = await loadSessionStore();
  } catch (err) {
    notify(String(err), 'error');
  }
}

async function handleDeleteSaved(id: string) {
  const target = store.value.sessions.find((s) => s.id === id);
  const label = target?.name?.trim() || id;
  const ok = await appConfirm(
    t('msg.app.deleteSessionConfirm', { label }),
    {
      title: tr('删除已保存会话', 'Delete Saved Session'),
      confirmText: tr('删除', 'Delete'),
      danger: true,
    },
  );
  if (!ok) return;
  try {
    await deleteSession(id);
    store.value = await loadSessionStore();
    notify(t('toastSessionDeleted'), 'info');
  } catch (err) {
    notify(formatUserError(err), 'error');
  }
}

function openSavedSession(s: SavedSession) {
  openTab(s.kind, s.leftPath, s.rightPath, s.name, s.basePath ?? undefined, s.outputPath ?? undefined);
}

function openRecentSession(r: RecentComparison) {
  openTab(r.kind, r.leftPath, r.rightPath, undefined, r.basePath ?? undefined);
}

async function handleDeleteRecent(id: string) {
  try {
    store.value = await deleteRecent(id);
  } catch (err) {
    notify(String(err), 'error');
  }
}

async function handleClearRecents() {
  if (store.value.recents.length === 0) return;
  const ok = await appConfirm(
    t('msg.app.clearRecentsConfirm', { count: store.value.recents.length }),
    {
      title: t('tabClearRecentsConfirmTitle'),
      confirmText: t('tabClearRecentsConfirmBtn'),
      danger: true,
    },
  );
  if (!ok) return;
  try {
    store.value = await clearRecents();
    notify(t('tabRecentsCleared'), 'info');
  } catch (err) {
    notify(String(err), 'error');
  }
}

async function handleExportSessions() {
  if (store.value.sessions.length === 0) {
    notify(t('tabNoSavedExport'), 'info');
    return;
  }
  try {
    const payload = JSON.stringify(
      {
        app: 'ClearDiff',
        version: appInfo.value?.version || FALLBACK_VERSION,
        exportedAt: new Date().toISOString(),
        sessions: store.value.sessions,
      },
      null,
      2,
    );
    const saved = await saveExportReport(
      `cleardiff-sessions-${Date.now()}.json`,
      payload,
      'ClearDiff Sessions JSON',
      ['json'],
    );
    if (saved) {
      notify(
        t('msg.app.exportedSessions', { count: store.value.sessions.length, path: saved }),
        'success',
      );
    }
  } catch (err) {
    notify(String(err), 'error');
  }
}

const VALID_IMPORT_SESSION_KINDS = new Set<SessionKind>([
  'folderCompare',
  'folderSync',
  'folderMerge',
  'textCompare',
  'textEdit',
  'textMerge',
  'patchApply',
  'tableCompare',
  'hexCompare',
  'pictureCompare',
  'registryCompare',
  'gitCompare',
]);
const MAX_IMPORT_JSON_BYTES = 2 * 1024 * 1024;
const MAX_IMPORT_SESSIONS = 500;

function sanitizeImportText(value: unknown, maxLen: number): string {
  if (typeof value !== 'string') return '';
  return value.replace(/[\u0000-\u001f\u007f]/g, '').trim().slice(0, maxLen);
}

async function handleImportSessions() {
  try {
    let rawJson = '';
    if (isTauriRuntime() || isHarmonyRuntime()) {
      const picked = await pickFile(
        t('cmdImportSessions'),
        'JSON',
        ['json'],
      );
      if (!picked) return;
      const doc = await readTextFile(picked);
      rawJson = doc.content;
    } else {
      rawJson = await new Promise<string>((resolve) => {
        const inp = document.createElement('input');
        inp.type = 'file';
        inp.accept = '.json,application/json';
        let settled = false;
        const finish = (value: string) => {
          if (settled) return;
          settled = true;
          resolve(value);
        };
        inp.oncancel = () => finish('');
        inp.onchange = () => {
          const f = inp.files?.[0];
          if (!f) {
            finish('');
            return;
          }
          if (f.size > MAX_IMPORT_JSON_BYTES) {
            finish('');
            notify(
              t('tabImportTooLarge'),
              'error',
            );
            return;
          }
          const reader = new FileReader();
          reader.onload = () => finish(String(reader.result ?? ''));
          reader.onerror = () => finish('');
          reader.readAsText(f);
        };
        inp.click();
      });
      if (!rawJson) return;
    }
    if (rawJson.length > MAX_IMPORT_JSON_BYTES) {
      throw new Error(t('tabImportTooLarge'));
    }
    const parsed = JSON.parse(rawJson) as { sessions?: unknown[] } | unknown[];
    const items = Array.isArray(parsed)
      ? parsed
      : Array.isArray(parsed?.sessions)
        ? parsed.sessions
        : [];
    let imported = 0;
    for (const raw of items.slice(0, MAX_IMPORT_SESSIONS)) {
      if (!raw || typeof raw !== 'object' || Array.isArray(raw)) continue;
      const s = raw as Record<string, unknown>;
      const rawKind = typeof s.kind === 'string' ? (s.kind as SessionKind) : null;
      const name = sanitizeImportText(s.name, 120);
      if (!name || !rawKind || !VALID_IMPORT_SESSION_KINDS.has(rawKind)) continue;
      const folder = sanitizeImportText(s.folder, 80) || t('sessionFolderDefault');
      const leftPath = sanitizeImportText(s.leftPath, 4096);
      const rightPath = sanitizeImportText(s.rightPath, 4096);
      const basePath = sanitizeImportText(s.basePath, 4096) || null;
      const outputPath = sanitizeImportText(s.outputPath, 4096) || null;
      const notes =
        typeof s.notes === 'string'
          ? s.notes.replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, '').slice(0, 2000)
          : '';
      await upsertSession({
        id: '',
        name,
        kind: rawKind,
        folder,
        leftPath,
        rightPath,
        basePath,
        outputPath,
        pinned: Boolean(s.pinned),
        notes,
        updatedAt: '',
      });
      imported++;
    }
    store.value = await loadSessionStore();
    notify(
      imported > 0
        ? t('msg.app.importedSessions', { count: imported })
        : tr('文件中未找到有效的会话数据', 'No valid sessions found in the JSON file'),
      imported > 0 ? 'success' : 'info',
    );
  } catch (err) {
    notify(
      t('tabImportFailed', { err: String(err) }),
      'error',
    );
  }
}

async function updatePrefs(next: AppPreferences, silent = false) {
  const prevLocale = store.value.preferences.locale;
  const prevTheme = store.value.preferences.theme;
  if (isHarmony.value && next.theme !== prevTheme) {
    try {
      localStorage.setItem(HARMONY_THEME_OVERRIDE_KEY, '1');
    } catch {
      // ignore storage errors
    }
  }
  if (isHarmony.value && next.locale !== prevLocale) {
    try {
      localStorage.setItem(HARMONY_LOCALE_OVERRIDE_KEY, '1');
    } catch {
      // ignore storage errors
    }
  }
  store.value.preferences = await savePreferences(next);
  if (!isHarmony.value && !isMacAppStore.value) {
    setTelemetryOptOut(
      store.value.preferences.allowAnonymousTelemetry !== true ||
        Boolean(enterprisePolicy.value?.disableUpdateChecks),
    );
  }
  await ensureLocaleLoaded(resolveLocale(store.value.preferences.locale));
  applyPreferencesToDom(store.value.preferences);
  if (
    !isMacAppStore.value &&
    prevLocale !== store.value.preferences.locale &&
    shellMenuStatus.value?.supported &&
    shellMenuStatus.value.registered
  ) {
    // Keep OS right-click menu labels aligned with the chosen app language
    void registerShellIntegration(activeLocale.value)
      .then((st) => {
        shellMenuStatus.value = st;
      })
      .catch(() => {});
  }
  if (!silent) {
    notify(t('toastPrefsSaved'), 'success');
  }
}

function cycleTheme() {
  const order: Array<AppPreferences['theme']> = ['auto', 'light', 'dark', 'eyecare'];
  const idx = order.indexOf(store.value.preferences.theme);
  const nextTheme = order[(idx + 1) % order.length];
  void updatePrefs({ ...store.value.preferences, theme: nextTheme });
}

function selectLocale(loc: Locale) {
  localeMenuOpen.value = false;
  void updatePrefs({ ...store.value.preferences, locale: loc });
}

function toggleLocale() {
  const curIdx = SUPPORTED_LOCALES.indexOf(activeLocale.value);
  const nextLocale = SUPPORTED_LOCALES[(curIdx + 1) % SUPPORTED_LOCALES.length];
  selectLocale(nextLocale);
}

function handleDocumentClickForPopovers() {
  if (localeMenuOpen.value) localeMenuOpen.value = false;
  if (toolsMenuOpen.value) toolsMenuOpen.value = false;
}

function toggleToolsMenu() {
  localeMenuOpen.value = false;
  toolsMenuOpen.value = !toolsMenuOpen.value;
}

function toggleLocaleMenu() {
  toolsMenuOpen.value = false;
  localeMenuOpen.value = !localeMenuOpen.value;
}

function launchFromToolsMenu(kind: SessionKind) {
  toolsMenuOpen.value = false;
  openTab(kind);
}

async function runUpdateCheck(manual: boolean, allowRetry = !manual) {
  if (isHarmony.value || isMacAppStore.value) return;
  if (enterprisePolicy.value?.disableUpdateChecks) return;
  if (checkingUpdates.value) return;
  checkingUpdates.value = true;
  try {
    const currentVer = appInfo.value?.version || FALLBACK_VERSION;
    const channel = store.value.preferences.updateChannel === 'beta' ? 'beta' : 'stable';
    const res = await checkForUpdates(
      currentVer,
      channel,
      8000,
      enterprisePolicy.value?.updateEndpointUrl,
    );
    if (res.hasUpdate) {
      const skipped = (store.value.preferences.skippedUpdateVersion ?? '').trim();
      if (manual || res.latestVersion !== skipped) {
        updateBanner.value = res;
      }
    } else if (manual) {
      updateBanner.value = null;
      notify(`${t('updateUpToDate')} (v${res.currentVersion})`, 'success');
    }
  } catch {
    if (manual) {
      notify(t('updateCheckFailed'), 'info');
    } else if (allowRetry && !isUnmounted) {
      if (startupUpdateTimer !== null) {
        window.clearTimeout(startupUpdateTimer);
      }
      startupUpdateTimer = window.setTimeout(() => {
        if (!isUnmounted) void runUpdateCheck(false, false);
      }, 12000);
    }
  } finally {
    checkingUpdates.value = false;
  }
}

async function handleInstallSignedUpdate() {
  if (installingSignedUpdate.value) return;
  if (!isTauriRuntime() || appInfo.value?.portable) {
    notify(t('updateFallbackOpeningPage'), 'info');
    await handleOpenReleaseNotes();
    return;
  }
  installingSignedUpdate.value = true;
  updatingSignedProgress.value = t('updateDownloading', { pct: 0 });
  try {
    const result = await downloadAndInstallSignedUpdate((prog) => {
      if (prog.phase === 'downloading') {
        const pct = prog.contentLength && prog.contentLength > 0
          ? Math.min(100, Math.round((prog.downloadedBytes / prog.contentLength) * 100))
          : 50;
        updatingSignedProgress.value = t('updateDownloading', { pct });
      } else if (prog.phase === 'installing') {
        updatingSignedProgress.value = t('updateInstalling');
      }
    });
    if (result.installed) {
      notify(
        t('updateInstalledToast', { version: result.version || updateBanner.value?.latestVersion || '' }),
        'success',
      );
      updateBanner.value = null;
    } else {
      notify(t('updateFallbackOpeningPage'), 'info');
      await handleOpenReleaseNotes();
    }
  } finally {
    installingSignedUpdate.value = false;
    updatingSignedProgress.value = '';
  }
}

async function handleDownloadUpdateAsset() {
  const url = updateBanner.value?.assetUrl || updateBanner.value?.releaseUrl || DOMESTIC_DOWNLOAD_PAGE;
  try {
    await openExternalUrl(url);
  } catch (err) {
    notify(String(err), 'error');
  }
}

async function handleOpenReleaseNotes() {
  const url = updateBanner.value?.releaseUrl || DOMESTIC_DOWNLOAD_PAGE;
  try {
    await openExternalUrl(url);
  } catch (err) {
    notify(String(err), 'error');
  }
}

async function handleExportDiagnostics() {
  if (!isTauriRuntime()) {
    notify(t('diagDesktopOnly'), 'info');
    return;
  }
  try {
    const saved = await exportDiagnostics();
    if (saved) {
      notify(t('diagSavedToast', { path: saved }), 'success');
    }
  } catch (err) {
    notify(String(err), 'error');
  }
}

const showEnterpriseLicenseNotice = computed(
  () =>
    !isMacAppStore.value &&
    !dismissedEnterpriseLicenseBanner.value &&
    Boolean(enterprisePolicy.value?.requireCommercialLicense) &&
    licenseStatus.value !== null &&
    !licenseStatus.value.commercial,
);

async function handleSkipUpdateVersion() {
  if (!updateBanner.value) return;
  const ver = updateBanner.value.latestVersion;
  updateBanner.value = null;
  await updatePrefs({ ...store.value.preferences, skippedUpdateVersion: ver }, true);
}

interface PaletteCommandDef {
  id: string;
  label: string;
  subtitle?: string;
  icon: string;
  badge?: string;
  kbd?: string;
  keywords?: string;
}

type WorkbenchPaletteEntry =
  | {
      kind: 'command';
      key: string;
      id: string;
      label: string;
      subtitle?: string;
      icon: string;
      badge?: string;
      kbd?: string;
      keywords: string;
    }
  | {
      kind: 'openTab';
      key: string;
      tab: WorkbenchTab;
      label: string;
      subtitle: string;
      icon: string;
      badge: string;
      kbd?: string;
      keywords: string;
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
      keywords: string;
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
      keywords: string;
    };

const paletteCommands = computed<PaletteCommandDef[]>(() => {
  const openCount = nonHomeTabs.value.length;
  const activeSession = activeTab.value && activeTab.value.kind !== 'home' ? activeTab.value : null;
  const list: PaletteCommandDef[] = [
    // High-value v1.11–v1.13 Workbench Power Actions
    {
      id: 'action:compareTwoTabs',
      label: tr('对比两个已打开标签', 'Compare Two Open Tabs'),
      subtitle:
        openCount >= 2
          ? tr('从当前已打开标签中任选两个直接发起文本或文件夹对比', 'Pick any two open tabs to compare directly as text or folders')
          : tr('打开至少 2 个会话标签页后可直接交叉对比', 'Open at least 2 session tabs to compare them directly'),
      icon: 'swap',
      badge: tr('工作台', 'Workbench'),
      keywords: 'compareTwoTabs compare two open tabs cross tab diff 对比 两个 已打开 标签',
    },
    {
      id: 'action:toggleSplitWorkbench',
      label: tr('切换双会话分屏对照', 'Toggle Dual-Session Split Workbench'),
      subtitle: isSplitViewRendered.value
        ? tr('当前处于双窗格分屏对照，点击恢复单窗格', 'Split workbench is active — toggle off to single pane')
        : tr('在同一窗口左右并排对照查看两个独立会话', 'Compare two independent sessions side by side in one window'),
      icon: 'textCompare',
      badge: isSplitViewRendered.value ? tr('已开启', 'ON') : tr('分屏', 'Split'),
      keywords: 'toggleSplitWorkbench split workbench dual session pane 分屏 双会话 对照 并排',
    },
    ...(!isHarmony.value
      ? [
          {
            id: 'action:detachActiveTab',
            label: tr('分离当前标签到独立窗口', 'Detach Current Tab to New Window'),
            subtitle: activeSession
              ? activeSession.title
              : tr('将当前活跃对比标签页拆分为独立窗口查看', 'Tear off the active session tab into its own window'),
            icon: 'externalLink',
            badge: tr('窗口', 'Window'),
            keywords: 'detachActiveTab detach tear off tab new window 分离 当前 标签 独立窗口 新窗口',
          },
        ]
      : []),
    {
      id: 'new:tableCompare',
      label: tr('打开 SQLite / Parquet / 在线数据库表格对比', 'Open SQLite / Parquet / Live Database Table Compare'),
      subtitle: tr(
        '支持 .sqlite / .db / .parquet / Excel / CSV 与 PostgreSQL / MySQL 库结构及表数据对比',
        'Compare .sqlite / .db / .parquet / Excel / CSV sheets and live PostgreSQL / MySQL schemas & tables',
      ),
      icon: 'tableCompare',
      badge: tr('数据表', 'Table / DB'),
      keywords: 'tableCompare sqlite parquet live database db postgres mysql table sql xlsx csv jsonl 表格 在线数据库 库结构',
    },
    {
      id: 'new:pictureCompare',
      label: tr('打开视频 / 音频 / 图片视觉对比', 'Open Video / Audio / Image Visual Compare'),
      subtitle: tr(
        '支持 MP4 / WebM 逐帧差异、WAV 音频波形、像素容差图与色盲视觉模拟',
        'Frame-by-frame MP4 / WebM video diff, WAV audio waveform, pixel tolerance & vision filter',
      ),
      icon: 'pictureCompare',
      badge: tr('音视频/图', 'Media'),
      keywords: 'pictureCompare video audio image visual picture mp4 webm mov wav png svg tiff gif colorblind 视频 音频 图片 视觉 逐帧 波形',
    },
    {
      id: 'new:registryCompare',
      label: tr('打开注册表对比 (.reg / 实时分支)', 'Open Registry Compare (.reg / Live Hive)'),
      subtitle: tr(
        '对比 .reg 导出文件或本地注册表分支，支持键值编辑与双向同步',
        'Compare .reg export files or live registry hives with typed value editing and sync',
      ),
      icon: 'sliders',
      badge: tr('系统', 'Registry'),
      keywords: 'registryCompare registry reg hive key value 注册表 对比 实时分支 键值',
    },
    {
      id: 'new:hexCompare',
      label: tr('打开十六进制 / 三方二进制对比与字节检视', 'Open 3-Way Hex & Binary Inspector Compare'),
      subtitle: tr(
        '分页字节对比、三方二进制合并、通配符搜索、高级数据检视与 IPS/BPS 补丁',
        'Paged byte diff, 3-way hex merge, wildcard search, extended inspector & IPS/BPS patches',
      ),
      icon: 'hexCompare',
      badge: tr('二进制', '3-Way Hex'),
      keywords: 'hexCompare hex 3-way three way binary bytes wildcard inspector ips bps 十六进制 三方 二进制 字节 检视',
    },
    ...(!isMacAppStore.value
      ? [
          {
            id: 'new:gitCompare',
            label: tr('打开 Git 审查工作台（二分排错 / 标签 / 补丁）', 'Open Git Workbench (Bisect / Tags / Patches)'),
            subtitle: tr(
              '分支提交差异树、Git Bisect 二分排错、标签管理、Worktree 与三方冲突消解',
              'Branch/commit diff tree, Git Bisect, Tag manager, Worktrees & 3-way conflict resolution',
            ),
            icon: 'gitCompare',
            badge: 'Git',
            keywords: 'gitCompare git workbench branch commit bisect tag stash blame worktree format-patch 工作台 分支 二分 标签 补丁',
          },
        ]
      : []),
    {
      id: 'new:patchApply',
      label: tr('打开补丁预览与应用 (Unified / 目录补丁)', 'Open Patch Apply & Preview (Unified / Directory)'),
      subtitle: tr(
        '模糊上下文对齐、差异块预览、反向撤销与原子目录补丁应用',
        'Fuzz context matching, hunk preview, reverse mode & atomic directory patch apply',
      ),
      icon: 'patchApply',
      badge: tr('补丁', 'Patch'),
      keywords: 'patchApply patch apply diff unified directory hunk fuzz 补丁 应用 预览',
    },
    ...(!isHarmony.value && isTauriRuntime()
      ? [
          {
            id: 'action:remoteConnect',
            label: tr('打开远程对比连接 (FTP / SFTP / WebDAV / S3)', 'Open Remote Compare (FTP / SFTP / WebDAV / S3)'),
            subtitle: tr('直连远程服务器或网盘进行文件夹比对与断点续传同步', 'Connect directly to remote servers or drives for diff & resumable sync'),
            icon: 'globe',
            badge: tr('远程', 'Remote'),
            keywords: 'remoteConnect remote ftp ftps sftp webdav s3 smb svn 远程 连接 同步',
          },
        ]
      : []),
    // Core Session Launchers
    {
      id: 'new:folderCompare',
      label: `${t('cmdNewPrefix')}${t('folderCompare')}`,
      subtitle: tr('支持 .gitignore 过滤、压缩包内对比、视觉回归画廊与摘要导出', 'Supports .gitignore rules, archives, image regression gallery & summaries'),
      icon: 'folderCompare',
      keywords: 'folderCompare folder dir archive zip gitignore gallery 文件夹 目录 对比',
    },
    {
      id: 'new:folderSync',
      label: `${t('cmdNewPrefix')}${t('folderSync')}`,
      subtitle: tr('单向/镜像/双向同步，支持冲突自动策略与双副本保留', 'Update, mirror, or two-way sync with conflict auto-resolution policies'),
      icon: 'folderSync',
      keywords: 'folderSync sync mirror conflict policy 文件夹 同步 冲突',
    },
    {
      id: 'new:folderMerge',
      label: `${t('cmdNewPrefix')}${t('folderMerge')}`,
      icon: 'folderMerge',
      keywords: 'folderMerge 3-way three way merge 文件夹 三方 合并',
    },
    {
      id: 'new:textCompare',
      label: `${t('cmdNewPrefix')}${t('textCompare')}`,
      subtitle: tr('行/词级高亮、跨格式 JSON/YAML/TOML/INI 配置对比与文档结构对比', 'Line/word diff, cross-format JSON/YAML/TOML/INI compare & document structure diff'),
      icon: 'textCompare',
      keywords: 'textCompare text code json yaml toml ini docx pdf ofd epub cross format 文本 代码 跨格式 文档',
    },
    {
      id: 'new:textEdit',
      label: `${t('cmdNewPrefix')}${tr('单文件编辑', 'Text Edit')}`,
      icon: 'edit',
      keywords: 'textEdit edit standalone editor 单文件 编辑',
    },
    {
      id: 'new:textMerge',
      label: `${t('cmdNewPrefix')}${t('textMerge')}`,
      subtitle: tr('三路代码合并，支持仅看冲突块与正则自动消解规则', '3-way text merge with only-conflicts filter & regex auto-resolve rules'),
      icon: 'textMerge',
      keywords: 'textMerge 3-way three way merge conflict regex 三方 文本 合并 冲突',
    },
    {
      id: 'action:clipboardCompare',
      label: t('clipboardCompare'),
      icon: 'clipboard',
      kbd: 'Ctrl+Shift+V',
      keywords: 'clipboardCompare clipboard paste scratchpad 剪贴板 快速 对比',
    },
    {
      id: 'modal:duplicates',
      label: `${t('cmdToolPrefix')}${t('duplicateFinder')} (SHA-256)`,
      icon: 'duplicate',
      keywords: 'duplicates duplicate finder sha256 重复 文件 扫描',
    },
    // Tab & Workspace Management
    { id: 'tab:home', label: t('cmdGoHome'), icon: 'home', keywords: 'home start 首页' },
    { id: 'tab:reopenClosed', label: t('cmdReopenClosed'), icon: 'refresh', kbd: 'Ctrl+Shift+T', keywords: 'reopen closed tab 恢复 关闭 标签' },
    { id: 'tab:duplicateActive', label: t('cmdDuplicateTab'), icon: 'copy', keywords: 'duplicate tab 复制 标签' },
    { id: 'tab:closeActive', label: t('cmdCloseActive'), icon: 'close', kbd: 'Ctrl+W', keywords: 'close tab 关闭 当前 标签' },
    { id: 'tab:closeOthers', label: t('cmdCloseOthers'), icon: 'close', keywords: 'close others 关闭 其他 标签' },
    { id: 'tab:closeAll', label: t('cmdCloseAll'), icon: 'close', keywords: 'close all 关闭 全部 标签' },
    { id: 'sessions:export', label: t('cmdExportSessions'), icon: 'download', keywords: 'export sessions json 导出 会话' },
    { id: 'sessions:import', label: t('cmdImportSessions'), icon: 'folder', keywords: 'import sessions json 导入 会话' },
    // Built-in Demos
    { id: 'demo:folderCompare', label: `${t('cmdDemoPrefix')}${t('folderCompare')}`, icon: 'sparkle', keywords: 'demo folderCompare 演示 文件夹' },
    { id: 'demo:folderMerge', label: `${t('cmdDemoPrefix')}${t('folderMerge')}`, icon: 'sparkle', keywords: 'demo folderMerge 演示 三方文件夹' },
    { id: 'demo:textCompare', label: `${t('cmdDemoPrefix')}${t('textCompare')}`, icon: 'sparkle', keywords: 'demo textCompare 演示 文本' },
    { id: 'demo:textMerge', label: `${t('cmdDemoPrefix')}${t('textMerge')}`, icon: 'sparkle', keywords: 'demo textMerge 演示 三方文本' },
    { id: 'demo:patchApply', label: `${t('cmdDemoPrefix')}${t('patchApply')}`, icon: 'sparkle', keywords: 'demo patchApply 演示 补丁' },
    { id: 'demo:tableCompare', label: `${t('cmdDemoPrefix')}${t('tableCompare')}`, icon: 'sparkle', keywords: 'demo tableCompare 演示 表格' },
    { id: 'demo:hexCompare', label: `${t('cmdDemoPrefix')}${t('hexCompare')}`, icon: 'sparkle', keywords: 'demo hexCompare 演示 十六进制' },
    { id: 'demo:pictureCompare', label: `${t('cmdDemoPrefix')}${t('pictureCompare')}`, icon: 'sparkle', keywords: 'demo pictureCompare 演示 图片' },
    ...(!isMacAppStore.value
      ? [{ id: 'demo:gitCompare', label: `${t('cmdDemoPrefix')}${t('gitCompare')}`, icon: 'sparkle', keywords: 'demo gitCompare 演示 git' }]
      : []),
    // Appearance & Preferences
    { id: 'theme:auto', label: `${t('cmdThemePrefix')}${t('themeAuto')}`, icon: 'sun', keywords: 'theme auto system 主题 跟随系统' },
    { id: 'theme:light', label: `${t('cmdThemePrefix')}${t('themeLight')}`, icon: 'sun', keywords: 'theme light 主题 浅色' },
    { id: 'theme:dark', label: `${t('cmdThemePrefix')}${t('themeDark')}`, icon: 'moon', keywords: 'theme dark 主题 深色' },
    { id: 'theme:eyecare', label: `${t('cmdThemePrefix')}${t('themeEyecare')}`, icon: 'leaf', keywords: 'theme eyecare green 主题 护眼' },
    { id: 'lang:toggle', label: t('cmdToggleLang'), icon: 'globe', keywords: 'language locale 切换 语言' },
    { id: 'modal:preferences', label: t('cmdOpenPrefs'), icon: 'settings', kbd: 'Ctrl+,', keywords: 'preferences settings 偏好 设置' },
    { id: 'modal:shortcuts', label: t('cmdOpenShortcuts'), icon: 'keyboard', kbd: 'F1', keywords: 'shortcuts keybindings 快捷键' },
    { id: 'modal:about', label: isHarmony.value ? t('privacyAndAbout') : t('about'), icon: 'check', keywords: 'about license privacy 关于 授权 隐私' },
  ];
  if (!isHarmony.value) {
    if (!isMacAppStore.value) {
      list.push({ id: 'action:checkUpdates', label: t('cmdCheckUpdates'), icon: 'update', keywords: 'check updates version 检查 更新' });
    }
    list.push({ id: 'action:exportDiagnostics', label: t('cmdExportDiagnostics'), icon: 'download', keywords: 'export diagnostics logs 导出 诊断' });
  }
  return list;
});

const paletteEntries = computed<WorkbenchPaletteEntry[]>(() => {
  const entries: WorkbenchPaletteEntry[] = paletteCommands.value.map((c) => ({
    kind: 'command',
    key: `cmd:${c.id}`,
    id: c.id,
    label: c.label,
    subtitle: c.subtitle,
    icon: c.icon,
    badge: c.badge,
    kbd: c.kbd,
    keywords: c.keywords ?? '',
  }));

  for (const tb of nonHomeTabs.value) {
    const pair = [tb.leftPath, tb.rightPath].filter(Boolean).join(' ⇄ ');
    entries.push({
      kind: 'openTab',
      key: `open:${tb.id}`,
      tab: tb,
      label: tb.title || sessionKindLabel(tb.kind),
      subtitle: pair || sessionKindLabel(tb.kind),
      icon: sessionIconName(tb.kind),
      badge: tr('已打开', 'Open Tab'),
      keywords: `${tb.kind} ${sessionKindLabel(tb.kind)} ${tb.title} ${tb.leftPath} ${tb.rightPath}`,
    });
  }

  for (const s of store.value.sessions ?? []) {
    if (isMacAppStore.value && s.kind === 'gitCompare') continue;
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
      keywords: `${s.name} ${s.folder} ${s.notes} ${s.kind} ${sessionKindLabel(s.kind)} ${s.leftPath} ${s.rightPath} ${s.basePath ?? ''}`,
    });
  }

  for (const r of store.value.recents ?? []) {
    if (isMacAppStore.value && r.kind === 'gitCompare') continue;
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
      keywords: `${r.kind} ${sessionKindLabel(r.kind)} ${r.leftPath} ${r.rightPath} ${r.basePath ?? ''}`,
    });
  }

  return entries;
});

function fuzzySubsequenceScore(needleLower: string, haystackRaw: string): number {
  if (!needleLower || !haystackRaw || needleLower.length > haystackRaw.length) return 0;
  let ni = 0;
  let score = 0;
  let consecutive = 0;
  let firstIdx = -1;
  let lastIdx = -1;
  for (let hi = 0; hi < haystackRaw.length && ni < needleLower.length; hi++) {
    const hc = haystackRaw[hi];
    if (hc.toLowerCase() === needleLower[ni]) {
      if (firstIdx < 0) firstIdx = hi;
      const prev = hi > 0 ? haystackRaw[hi - 1] : '';
      const isBoundary =
        hi === 0 ||
        prev === ' ' ||
        prev === '/' ||
        prev === '-' ||
        prev === '_' ||
        prev === ':' ||
        prev === '.' ||
        (prev >= 'a' && prev <= 'z' && hc >= 'A' && hc <= 'Z');
      consecutive = lastIdx === hi - 1 ? consecutive + 1 : 1;
      score += 10 + (consecutive > 1 ? consecutive * 8 : 0) + (isBoundary ? 14 : 0);
      lastIdx = hi;
      ni++;
    }
  }
  if (ni < needleLower.length) return 0;
  const span = lastIdx - firstIdx + 1;
  if (needleLower.length >= 2 && span > Math.max(needleLower.length * 4, 24) && score < needleLower.length * 20) {
    return 0;
  }
  return Math.max(1, score - Math.max(0, span - needleLower.length));
}

function scorePaletteToken(tok: string, entry: WorkbenchPaletteEntry): number {
  let best = 0;
  if (entry.kind === 'command') {
    const idLower = entry.id.toLowerCase();
    if (idLower === tok) return 1200;
    if (idLower.includes(tok)) best = Math.max(best, 720);
    else if (tok.length >= 2) {
      const idFuzzy = fuzzySubsequenceScore(tok, entry.id);
      if (idFuzzy > 0) best = Math.max(best, 140 + idFuzzy);
    }
  }
  const labelLower = entry.label.toLowerCase();
  if (labelLower === tok) return Math.max(best, 1000);
  if (labelLower.startsWith(tok)) best = Math.max(best, 600);
  else if (labelLower.includes(tok)) best = Math.max(best, 420);
  else if (tok.length >= 2) {
    const labelFuzzy = fuzzySubsequenceScore(tok, entry.label);
    if (labelFuzzy > 0) best = Math.max(best, 120 + labelFuzzy);
  }
  if (entry.subtitle) {
    const subLower = entry.subtitle.toLowerCase();
    if (subLower.includes(tok)) best = Math.max(best, 260);
  }
  if (entry.keywords) {
    const kwLower = entry.keywords.toLowerCase();
    if (kwLower.includes(tok)) best = Math.max(best, 220);
    else if (tok.length >= 2) {
      for (const word of entry.keywords.split(/\s+/)) {
        const wf = fuzzySubsequenceScore(tok, word);
        if (wf > 0) {
          best = Math.max(best, 80 + wf);
          break;
        }
      }
    }
  }
  return best;
}

const filteredPaletteEntries = computed<WorkbenchPaletteEntry[]>(() => {
  const q = paletteQuery.value.trim().toLowerCase();
  if (!q) {
    const cmds = paletteEntries.value.filter((item) => item.kind === 'command');
    const open = paletteEntries.value.filter((item) => item.kind === 'openTab').slice(0, 4);
    const saved = paletteEntries.value.filter((item) => item.kind === 'saved').slice(0, 6);
    const recents = paletteEntries.value.filter((item) => item.kind === 'recent').slice(0, 6);
    return [...cmds, ...open, ...saved, ...recents];
  }
  const tokens = q.split(/\s+/).filter(Boolean);
  const scored: Array<{ entry: WorkbenchPaletteEntry; score: number; idx: number }> = [];
  paletteEntries.value.forEach((entry, idx) => {
    let total = 0;
    for (const tok of tokens) {
      const s = scorePaletteToken(tok, entry);
      if (s <= 0) return;
      total += s;
    }
    scored.push({ entry, score: total, idx });
  });
  scored.sort((a, b) => b.score - a.score || a.idx - b.idx);
  return scored.map((item) => item.entry);
});

watch(filteredPaletteEntries, (list) => {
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

function executePaletteEntry(entry: WorkbenchPaletteEntry) {
  activeModal.value = null;
  if (entry.kind === 'command') {
    handleCommand(entry.id);
  } else if (entry.kind === 'openTab') {
    selectTab(entry.tab.id);
  } else if (entry.kind === 'saved') {
    openSavedSession(entry.session);
  } else {
    openRecentSession(entry.recent);
  }
}

function handlePaletteKeydown(ev: KeyboardEvent) {
  const len = filteredPaletteEntries.value.length;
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
    const chosen = filteredPaletteEntries.value[activeCmdIndex.value];
    if (chosen) {
      executePaletteEntry(chosen);
    }
  }
}

function handleCommand(cmdId: string) {
  if (cmdId.startsWith('new:')) {
    openTab(cmdId.slice(4) as SessionKind);
  } else if (cmdId.startsWith('demo:')) {
    void launchDemo(cmdId.slice(5) as SessionKind);
  } else if (cmdId === 'action:compareTwoTabs') {
    openCompareTwoTabsModal();
  } else if (cmdId === 'action:toggleSplitWorkbench') {
    toggleSplitWorkbench();
  } else if (cmdId === 'action:detachActiveTab') {
    if (activeTabId.value !== 'home') {
      void detachTabToWindow(activeTabId.value);
    } else {
      notify(
        tr('请先切换到一个对比标签页再分离到独立窗口', 'Switch to a comparison tab first to detach it into a new window'),
        'info',
      );
    }
  } else if (cmdId === 'action:remoteConnect') {
    remoteModalOpen.value = true;
  } else if (cmdId === 'action:clipboardCompare') {
    void launchClipboardCompare();
  } else if (cmdId === 'action:checkUpdates') {
    void runUpdateCheck(true);
  } else if (cmdId === 'action:exportDiagnostics') {
    void handleExportDiagnostics();
  } else if (cmdId === 'tab:home') {
    activeTabId.value = 'home';
  } else if (cmdId === 'tab:reopenClosed') {
    reopenLastClosedTab();
  } else if (cmdId === 'tab:duplicateActive') {
    if (activeTabId.value !== 'home') duplicateTab(activeTabId.value);
  } else if (cmdId === 'tab:closeActive') {
    if (activeTabId.value !== 'home') void closeTab(activeTabId.value);
  } else if (cmdId === 'tab:closeOthers') {
    closeOtherTabs(activeTabId.value);
  } else if (cmdId === 'tab:closeAll') {
    closeAllTabs();
  } else if (cmdId === 'sessions:export') {
    void handleExportSessions();
  } else if (cmdId === 'sessions:import') {
    void handleImportSessions();
  } else if (cmdId === 'modal:duplicates') {
    activeModal.value = 'duplicates';
  } else if (cmdId === 'modal:preferences') {
    activeModal.value = 'preferences';
  } else if (cmdId === 'modal:shortcuts') {
    activeModal.value = 'shortcuts';
  } else if (cmdId === 'modal:about') {
    activeModal.value = 'about';
  } else if (cmdId.startsWith('theme:')) {
    void updatePrefs({ ...store.value.preferences, theme: cmdId.slice(6) as AppPreferences['theme'] });
  } else if (cmdId === 'lang:toggle') {
    toggleLocale();
  }
}

async function handleOpenDuplicateCompare(leftPath: string, rightPath: string) {
  try {
    const kind = await detectSessionKind(leftPath, rightPath);
    openTab(kind, leftPath, rightPath);
  } catch (err) {
    notify(String(err), 'error');
  }
}

function handleOpenMergeConflict(payload: GitMergeConflictPayload) {
  const existing = tabs.value.find(
    (tab) =>
      tab.kind === 'textMerge' &&
      tab.outputPath === payload.workingPath &&
      !tab.leftPath.trim() &&
      !tab.rightPath.trim(),
  );
  if (existing) {
    existing.title = payload.title;
    existing.initialLeftText = payload.oursContent;
    existing.initialBaseText = payload.baseContent;
    existing.initialRightText = payload.theirsContent;
    existing.outputPath = payload.workingPath;
    activeTabId.value = existing.id;
    return;
  }
  openTab('textMerge', '', '', payload.title, '', payload.workingPath, {
    initialLeftText: payload.oursContent,
    initialBaseText: payload.baseContent,
    initialRightText: payload.theirsContent,
  });
}

function resetDragState() {
  isDragHovering.value = false;
  dragHoverSide.value = null;
  dragPaths.value = [];
  dragItemCount.value = 0;
  htmlDragDepth = 0;
}

function resolveDropSideFromPhysicalX(physicalX: number | undefined): DropSide {
  const viewportWidth = Math.max(1, window.innerWidth || document.documentElement.clientWidth || 1);
  if (typeof physicalX !== 'number' || !Number.isFinite(physicalX)) {
    return dragHoverSide.value ?? 'left';
  }
  const dpr = window.devicePixelRatio || 1;
  const logicalX = physicalX / dpr;
  return logicalX < viewportWidth / 2 ? 'left' : 'right';
}

function resolveDropSideFromClientX(clientX: number): DropSide {
  const viewportWidth = Math.max(1, window.innerWidth || document.documentElement.clientWidth || 1);
  return clientX < viewportWidth / 2 ? 'left' : 'right';
}

function isDuplicateDropEvent(signature: string): boolean {
  const now = Date.now();
  if (signature === lastDropSig && now - lastDropAt < 450) {
    return true;
  }
  lastDropSig = signature;
  lastDropAt = now;
  return false;
}

function isTabEmpty(tab: WorkbenchTab): boolean {
  return (
    !tab.leftPath.trim() &&
    !tab.rightPath.trim() &&
    !(tab.basePath ?? '').trim() &&
    !tab.initialLeftText &&
    !tab.initialBaseText &&
    !tab.initialRightText
  );
}

function isItemCompatibleWithTab(tabKind: WorkbenchTab['kind'], detectedKind: SessionKind): boolean {
  if (tabKind === 'home') return false;
  if (tabKind === 'gitCompare') return detectedKind === 'folderCompare';
  if (tabKind === 'folderCompare' || tabKind === 'folderSync' || tabKind === 'folderMerge') {
    return detectedKind === 'folderCompare';
  }
  if (tabKind === 'pictureCompare') return detectedKind === 'pictureCompare';
  if (tabKind === 'tableCompare') return detectedKind === 'tableCompare' || detectedKind === 'textCompare';
  if (tabKind === 'hexCompare') return detectedKind !== 'folderCompare';
  if (tabKind === 'registryCompare') return detectedKind === 'registryCompare';
  if (tabKind === 'textCompare' || tabKind === 'textEdit' || tabKind === 'textMerge' || tabKind === 'patchApply') {
    return (
      detectedKind === 'textCompare' ||
      detectedKind === 'textEdit' ||
      detectedKind === 'tableCompare' ||
      detectedKind === 'patchApply'
    );
  }
  return false;
}

async function handleDroppedPaths(paths: string[], side: DropSide = 'left') {
  const cleanPaths = (paths ?? []).map((p) => p.trim()).filter(Boolean);
  if (cleanPaths.length === 0) return;

  const sig = `${side}::${cleanPaths.join('|')}`;
  if (isDuplicateDropEvent(sig)) return;

  const cur = activeTab.value;

  try {
    // 3+ items: open or reuse ONE 3-Way Merge (FolderMerge if 3 dirs, else TextMerge)
    if (cleanPaths.length >= 3) {
      const [leftP, baseP, rightP] = cleanPaths;
      const mergeKind = await detectSessionKind(leftP, rightP, baseP);
      const targetKind: SessionKind = mergeKind === 'folderMerge' ? 'folderMerge' : 'textMerge';
      const existing = tabs.value.find(
        (tab) =>
          tab.kind === targetKind &&
          tab.leftPath === leftP &&
          tab.basePath === baseP &&
          tab.rightPath === rightP,
      );
      if (existing) {
        activeTabId.value = existing.id;
        notify(
          t('msg.app.switched3WayTab', {
            kind: sessionKindLabel(targetKind),
            left: basename(leftP),
            base: basename(baseP),
            right: basename(rightP),
          }),
          'info',
        );
        return;
      }
      if (cur && cur.kind === targetKind && isTabEmpty(cur)) {
        updateTabPaths(cur, leftP, rightP, baseP);
      } else {
        openTab(targetKind, leftP, rightP, undefined, baseP);
      }
      notify(
        t('msg.app.opened3WayTab', {
          kind: sessionKindLabel(targetKind),
          left: basename(leftP),
          base: basename(baseP),
          right: basename(rightP),
        }),
        'success',
      );
      return;
    }

    // 2 items: instant L ⇄ R compare (reuse blank matching tab or deduplicate identical tab)
    if (cleanPaths.length === 2) {
      let [p0, p1] = cleanPaths;
      const isP0Patch = /\.(patch|diff)$/i.test(p0);
      const isP1Patch = /\.(patch|diff)$/i.test(p1);
      const isPatchPair = isP0Patch !== isP1Patch;
      if (isP0Patch && !isP1Patch) {
        [p0, p1] = [p1, p0];
      }
      const kind: SessionKind = isPatchPair ? 'patchApply' : await detectSessionKind(p0, p1);
      const existing = tabs.value.find(
        (tab) => tab.kind === kind && tab.leftPath === p0 && tab.rightPath === p1,
      );
      if (existing) {
        activeTabId.value = existing.id;
        notify(
          t('msg.app.switchedCompareTab', { left: basename(p0), right: basename(p1) }),
          'info',
        );
        return;
      }
      if (cur && cur.kind === kind && isTabEmpty(cur)) {
        cur.initialLeftText = undefined;
        cur.initialRightText = undefined;
        cur.initialLeftLabel = undefined;
        cur.initialRightLabel = undefined;
        updateTabPaths(cur, p0, p1);
      } else {
        openTab(kind, p0, p1);
      }
      notify(
        t('msg.app.autoDetectedCompare', {
          kind: sessionKindLabel(kind),
          left: basename(p0),
          right: basename(p1),
        }),
        'success',
      );
      return;
    }

    // 1 item dropped onto chosen Left or Right half
    const single = cleanPaths[0];
    const detectedKind: SessionKind = /\.(patch|diff)$/i.test(single)
      ? 'patchApply'
      : await detectSessionKind(single, single);
    const sideLabel = side === 'left' ? t('leftSide') : t('rightSide');
    const otherSideLabel = side === 'left' ? t('rightSide') : t('leftSide');

    // Active tab is Git Compare and a folder was dropped -> update repo root
    if (cur && cur.kind === 'gitCompare' && detectedKind === 'folderCompare') {
      try {
        const info = await inspectGitRepo(single);
        updateTabPaths(cur, info.repoRoot, cur.rightPath);
        notify(
          t('msg.app.switchedGitRepo', { repo: basename(info.repoRoot), branch: info.currentBranch }),
          'success',
        );
        return;
      } catch {
        // Not a valid Git repo -> fall through to open Folder Compare on chosen side
      }
    }

    // Compatible open compare tab -> populate chosen side immediately (guard unsaved edits!)
    if (cur && isItemCompatibleWithTab(cur.kind, detectedKind)) {
      if (cur.dirty) {
        const ok = await appConfirm(
          t('msg.app.dropDirtyNewTab', { title: cur.title }),
          {
            title: t('tabDropUnsavedTitle'),
            confirmText: t('tabOpenInNewTab'),
            cancelText: t('tabCancelDrop'),
          },
        );
        if (!ok) return;
        if (detectedKind === 'patchApply') {
          openTab('patchApply', '', single);
        } else if (side === 'left') {
          openTab(detectedKind, single, '');
        } else {
          openTab(detectedKind, '', single);
        }
        return;
      }
      if (side === 'left') {
        cur.initialLeftText = undefined;
        cur.initialLeftLabel = undefined;
        updateTabPaths(cur, single, cur.rightPath, cur.basePath, cur.outputPath);
      } else {
        cur.initialRightText = undefined;
        cur.initialRightLabel = undefined;
        updateTabPaths(cur, cur.leftPath, single, cur.basePath, cur.outputPath);
      }
      const bothReady = Boolean(cur.leftPath.trim() && cur.rightPath.trim());
      notify(
        bothReady
          ? t('msg.app.placedOnSideComparing', { side: sideLabel, name: basename(single) })
          : t('msg.app.placedOnSideWaitOther', {
              side: sideLabel,
              name: basename(single),
              otherSide: otherSideLabel,
            }),
        bothReady ? 'success' : 'info',
      );
      return;
    }

    // Home tab or incompatible active tab -> auto-detect kind & open ONE clean tab with item on chosen side
    if (detectedKind === 'patchApply') {
      openTab('patchApply', '', single);
    } else if (side === 'left') {
      openTab(detectedKind, single, '');
    } else {
      openTab(detectedKind, '', single);
    }
    notify(
      t('msg.app.autoDetectedSingleItem', {
        kind: sessionKindLabel(detectedKind),
        side: sideLabel,
        name: basename(single),
        otherSide: otherSideLabel,
      }),
      'info',
    );
  } catch (err) {
    notify(String(err), 'error');
  }
}

const MAX_BROWSER_DROP_TEXT_BYTES = 32 * 1024 * 1024;
const BROWSER_IMAGE_EXT_RE = /\.(png|jpe?g|gif|webp|bmp|ico|svg|avif)$/i;
const BROWSER_BINARY_EXT_RE =
  /\.(xlsx|xls|xlsm|xlsb|ods|zip|jar|war|ear|apk|aar|nupkg|vsix|whl|tar|gz|tgz|7z|rar|exe|dll|so|dylib|bin|wasm|class|pyc|o|obj|a|lib|mp3|mp4|mov|avi|mkv|wav|flac|ttf|otf|woff2?)$/i;

function isBrowserImageFile(file: File): boolean {
  return file.type.startsWith('image/') || BROWSER_IMAGE_EXT_RE.test(file.name);
}

function isBrowserPatchFile(file: File): boolean {
  return /\.(patch|diff)$/i.test(file.name);
}

function readBrowserFileAsText(file: File): Promise<string> {
  if (file.size > MAX_BROWSER_DROP_TEXT_BYTES) {
    return Promise.reject(new Error(`File "${file.name}" exceeds the 32 MB browser text drop limit`));
  }
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === 'string' ? reader.result : '');
    reader.onerror = () => reject(reader.error ?? new Error(`Failed to read ${file.name}`));
    reader.readAsText(file);
  });
}

function readBrowserFileAsDataUrl(file: File): Promise<string> {
  if (file.size > MAX_BROWSER_DROP_TEXT_BYTES) {
    return Promise.reject(new Error(`File "${file.name}" exceeds the 32 MB browser drop limit`));
  }
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === 'string' ? reader.result : '');
    reader.onerror = () => reject(reader.error ?? new Error(`Failed to read ${file.name}`));
    reader.readAsDataURL(file);
  });
}

async function hasBinaryNullBytes(file: File): Promise<boolean> {
  const headBuf = await file.slice(0, 8192).arrayBuffer();
  const bytes = new Uint8Array(headBuf);
  if (bytes.length >= 2) {
    // Allow UTF-16 LE / BE BOM text files
    if ((bytes[0] === 0xff && bytes[1] === 0xfe) || (bytes[0] === 0xfe && bytes[1] === 0xff)) {
      return false;
    }
  }
  for (let i = 0; i < bytes.length; i++) {
    if (bytes[i] === 0) return true;
  }
  return false;
}

async function readBrowserDropTextOrDoc(
  file: File,
): Promise<{ text: string; unsupportedBinary: false } | { text: ''; unsupportedBinary: true }> {
  if (file.size > MAX_BROWSER_DROP_TEXT_BYTES) {
    throw new Error(`File "${file.name}" exceeds the 32 MB browser drop limit`);
  }
  if (BROWSER_DROP_DOC_EXT_RE.test(file.name)) {
    const { extractDocumentFromBytes, isDocumentPath } = await import('./utils/documentText');
    if (isDocumentPath(file.name)) {
      const bytes = new Uint8Array(await file.arrayBuffer());
      const extracted = await extractDocumentFromBytes(file.name, bytes);
      if (!extracted) {
        return { text: '', unsupportedBinary: true };
      }
      return { text: extracted.text, unsupportedBinary: false };
    }
  }
  if (BROWSER_BINARY_EXT_RE.test(file.name) || (await hasBinaryNullBytes(file))) {
    return { text: '', unsupportedBinary: true };
  }
  const text = await readBrowserFileAsText(file);
  return { text, unsupportedBinary: false };
}

async function handleDroppedBrowserFiles(files: File[], side: DropSide) {
  if (!files || files.length === 0) return;

  const nativePaths = files
    .map((f) => (f as File & { path?: string }).path?.trim() ?? '')
    .filter(Boolean);
  if (nativePaths.length === files.length) {
    await handleDroppedPaths(nativePaths, side);
    return;
  }

  const sig = `web::${side}::${files.map((f) => `${f.name}:${f.size}:${f.lastModified}`).join('|')}`;
  if (isDuplicateDropEvent(sig)) return;

  const cur = activeTab.value;

  try {
    // 2+ images -> Picture Compare via data URLs
    if (files.length >= 2 && isBrowserImageFile(files[0]) && isBrowserImageFile(files[1])) {
      const [leftImg, rightImg] = await Promise.all([
        readBrowserFileAsDataUrl(files[0]),
        readBrowserFileAsDataUrl(files[1]),
      ]);
      const title = `${files[0].name} ⇄ ${files[1].name}`;
      if (cur && cur.kind === 'pictureCompare' && isTabEmpty(cur)) {
        updateTabPaths(cur, leftImg, rightImg);
        cur.title = title;
      } else {
        openTab('pictureCompare', leftImg, rightImg, title);
      }
      notify(
        t('msg.app.loadedImagesCompare', { title }),
        'success',
      );
      return;
    }

    // 2 files where exactly one is a .patch/.diff -> Apply Patch (regardless of order)
    if (files.length === 2 && isBrowserPatchFile(files[0]) !== isBrowserPatchFile(files[1])) {
      const targetFile = isBrowserPatchFile(files[0]) ? files[1] : files[0];
      const patchFile = isBrowserPatchFile(files[0]) ? files[0] : files[1];
      const [targetRes, patchRes] = await Promise.all([
        readBrowserDropTextOrDoc(targetFile),
        readBrowserDropTextOrDoc(patchFile),
      ]);
      if (targetRes.unsupportedBinary || patchRes.unsupportedBinary) {
        notify(t('browserDropBinaryHint'), 'info');
        return;
      }
      const title = `${targetFile.name} + ${patchFile.name}`;
      openTab('patchApply', '', '', title, undefined, undefined, {
        initialLeftText: targetRes.text,
        initialRightText: patchRes.text,
      });
      notify(
        t('msg.app.loadedTargetAndPatch', { target: targetFile.name, patch: patchFile.name }),
        'success',
      );
      return;
    }

    // 3+ text/doc files -> 3-way Text Merge
    if (files.length >= 3 && !files.slice(0, 3).some((f) => isBrowserImageFile(f))) {
      const [lRes, bRes, rRes] = await Promise.all([
        readBrowserDropTextOrDoc(files[0]),
        readBrowserDropTextOrDoc(files[1]),
        readBrowserDropTextOrDoc(files[2]),
      ]);
      if (lRes.unsupportedBinary || bRes.unsupportedBinary || rRes.unsupportedBinary) {
        notify(t('browserDropBinaryHint'), 'info');
        return;
      }
      const title = `${files[0].name} / ${files[1].name} / ${files[2].name}`;
      openTab('textMerge', '', '', title, undefined, undefined, {
        initialLeftText: lRes.text,
        initialBaseText: bRes.text,
        initialRightText: rRes.text,
      });
      notify(
        t('tabOpenedMerge', { title }),
        'success',
      );
      return;
    }

    if (files.length >= 2) {
      const [leftFile, rightFile] = files;
      const [leftRes, rightRes] = await Promise.all([
        readBrowserDropTextOrDoc(leftFile),
        readBrowserDropTextOrDoc(rightFile),
      ]);
      if (leftRes.unsupportedBinary || rightRes.unsupportedBinary) {
        notify(t('browserDropBinaryHint'), 'info');
        return;
      }
      if (cur && cur.kind === 'textCompare' && isTabEmpty(cur)) {
        cur.leftPath = '';
        cur.rightPath = '';
        cur.initialLeftText = leftRes.text;
        cur.initialRightText = rightRes.text;
        cur.initialLeftLabel = leftFile.name;
        cur.initialRightLabel = rightFile.name;
        cur.title = `${leftFile.name} ⇄ ${rightFile.name}`;
      } else {
        openTab('textCompare', '', '', `${leftFile.name} ⇄ ${rightFile.name}`, undefined, undefined, {
          initialLeftText: leftRes.text,
          initialRightText: rightRes.text,
          initialLeftLabel: leftFile.name,
          initialRightLabel: rightFile.name,
        });
      }
      notify(
        t('msg.app.loadedPairCompare', { left: leftFile.name, right: rightFile.name }),
        'success',
      );
      return;
    }

    const file = files[0];
    const sideLabel = side === 'left' ? t('leftSide') : t('rightSide');
    const otherSideLabel = side === 'left' ? t('rightSide') : t('leftSide');

    // Single image file -> Picture Compare
    if (isBrowserImageFile(file)) {
      const dataUrl = await readBrowserFileAsDataUrl(file);
      if (cur && cur.kind === 'pictureCompare') {
        if (side === 'left') updateTabPaths(cur, dataUrl, cur.rightPath);
        else updateTabPaths(cur, cur.leftPath, dataUrl);
      } else {
        openTab(
          'pictureCompare',
          side === 'left' ? dataUrl : '',
          side === 'right' ? dataUrl : '',
          side === 'left' ? `${file.name} ⇄ …` : `… ⇄ ${file.name}`,
        );
      }
      notify(
        t('msg.app.loadedImageOnSide', { name: file.name, side: sideLabel }),
        'info',
      );
      return;
    }

    // Single .patch/.diff file -> Apply Patch
    if (isBrowserPatchFile(file)) {
      const patchRes = await readBrowserDropTextOrDoc(file);
      if (patchRes.unsupportedBinary) {
        notify(t('browserDropBinaryHint'), 'info');
        return;
      }
      if (cur && cur.kind === 'patchApply' && !cur.dirty) {
        cur.rightPath = '';
        cur.initialRightText = patchRes.text;
      } else {
        openTab('patchApply', '', '', file.name, undefined, undefined, {
          initialRightText: patchRes.text,
        });
      }
      notify(
        t('msg.app.loadedPatchFile', { name: file.name }),
        'info',
      );
      return;
    }

    const res = await readBrowserDropTextOrDoc(file);
    if (res.unsupportedBinary) {
      notify(t('browserDropBinaryHint'), 'info');
      return;
    }
    const content = res.text;

    if (cur && cur.kind === 'textCompare') {
      if (cur.dirty) {
        const ok = await appConfirm(
          t('msg.app.dropFileDirtyNewTab', { title: cur.title, name: file.name }),
          {
            title: t('tabDropUnsavedTitle'),
            confirmText: t('tabOpenInNewTab'),
            cancelText: t('tabCancelDrop'),
          },
        );
        if (!ok) return;
        openTab(
          'textCompare',
          '',
          '',
          side === 'left' ? `${file.name} ⇄ …` : `… ⇄ ${file.name}`,
          undefined,
          undefined,
          side === 'left'
            ? { initialLeftText: content, initialLeftLabel: file.name }
            : { initialRightText: content, initialRightLabel: file.name },
        );
        return;
      }
      if (side === 'left') {
        cur.leftPath = '';
        cur.initialLeftLabel = file.name;
        cur.initialLeftText = content;
      } else {
        cur.rightPath = '';
        cur.initialRightLabel = file.name;
        cur.initialRightText = content;
      }
      cur.title = formatTabTitle(
        'textCompare',
        cur.leftPath,
        cur.rightPath,
        cur.initialLeftLabel || '',
        cur.initialRightLabel || '',
      );
      const bothReady = Boolean(
        (cur.leftPath || cur.initialLeftText !== undefined) &&
          (cur.rightPath || cur.initialRightText !== undefined),
      );
      notify(
        bothReady
          ? t('msg.app.loadedFileIntoSideComparing', { side: sideLabel, name: file.name })
          : t('msg.app.loadedFileIntoSideWaitOther', {
              side: sideLabel,
              name: file.name,
              otherSide: otherSideLabel,
            }),
        bothReady ? 'success' : 'info',
      );
      return;
    }

    openTab(
      'textCompare',
      '',
      '',
      side === 'left' ? `${file.name} ⇄ …` : `… ⇄ ${file.name}`,
      undefined,
      undefined,
      side === 'left'
        ? { initialLeftText: content, initialLeftLabel: file.name }
        : { initialRightText: content, initialRightLabel: file.name },
    );
    notify(
      t('msg.app.openedTextWithFile', { name: file.name, side: sideLabel }),
      'info',
    );
  } catch (err) {
    notify(String(err), 'error');
  }
}

function hasDraggedFiles(ev: DragEvent): boolean {
  if (draggingTabId.value) return false;
  const dt = ev.dataTransfer;
  if (!dt) return false;
  if (dt.types && Array.from(dt.types).includes('Files')) return true;
  return (dt.files?.length ?? 0) > 0;
}

function handleWindowDragEnter(ev: DragEvent) {
  if (!hasDraggedFiles(ev)) return;
  ev.preventDefault();
  if (isTauriRuntime()) return;
  htmlDragDepth += 1;
  const count = ev.dataTransfer?.items?.length || ev.dataTransfer?.files?.length || 1;
  dragPaths.value = [];
  dragItemCount.value = count;
  dragHoverSide.value = resolveDropSideFromClientX(ev.clientX);
  isDragHovering.value = true;
}

function handleWindowDragOver(ev: DragEvent) {
  if (!hasDraggedFiles(ev)) return;
  ev.preventDefault();
  if (isTauriRuntime()) return;
  if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'copy';
  const count = ev.dataTransfer?.items?.length || ev.dataTransfer?.files?.length || dragItemCount.value || 1;
  dragItemCount.value = count;
  dragHoverSide.value = resolveDropSideFromClientX(ev.clientX);
  isDragHovering.value = true;
}

function handleWindowDragLeave(ev: DragEvent) {
  if (isTauriRuntime()) return;
  htmlDragDepth = Math.max(0, htmlDragDepth - 1);
  if (htmlDragDepth === 0 || ev.relatedTarget === null) {
    resetDragState();
  }
}

function handleWindowDrop(ev: DragEvent) {
  if (!hasDraggedFiles(ev)) return;
  ev.preventDefault();
  if (isTauriRuntime()) return;
  const side = resolveDropSideFromClientX(ev.clientX);
  const files = Array.from(ev.dataTransfer?.files ?? []);
  resetDragState();
  void handleDroppedBrowserFiles(files, side);
}

function handleGlobalKeydown(ev: KeyboardEvent) {
  if (dispatchingSyntheticKey) return;
  const hasAppDialog = Boolean(document.querySelector('.app-dialog-card'));
  const anyModalOpen = Boolean(
    hasAppDialog ||
      activeModal.value ||
      compareTwoTabsOpen.value ||
      checkoutModalOpen.value ||
      feedbackOpen.value ||
      remoteModalOpen.value,
  );

  if (ev.key === 'Escape') {
    if (hasAppDialog) return;
    if (toolsMenuOpen.value) toolsMenuOpen.value = false;
    else if (localeMenuOpen.value) localeMenuOpen.value = false;
    else if (tabCtxMenu.value) tabCtxMenu.value = null;
    else if (compareTwoTabsOpen.value) closeCompareTwoTabsModal();
    else if (checkoutModalOpen.value) checkoutModalOpen.value = false;
    else if (feedbackOpen.value) feedbackOpen.value = false;
    else if (remoteModalOpen.value) remoteModalOpen.value = false;
    else if (activeModal.value) activeModal.value = null;
    return;
  }

  if (anyModalOpen) {
    if (!hasAppDialog && activeModal.value === 'palette' && matchesKeybinding(ev, 'commandPalette')) {
      ev.preventDefault();
      activeModal.value = null;
    }
    return;
  }

  const target = ev.target as HTMLElement | null;
  const inEditable =
    target !== null &&
    (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable);

  // User-remapped or custom App-level actions
  if (matchesKeybinding(ev, 'commandPalette')) {
    ev.preventDefault();
    activeModal.value = activeModal.value === 'palette' ? null : 'palette';
    return;
  }
  if (matchesKeybinding(ev, 'preferences')) {
    ev.preventDefault();
    activeModal.value = 'preferences';
    return;
  }
  if (matchesKeybinding(ev, 'newTab') && (!inEditable || hasCustomKeybinding('newTab'))) {
    ev.preventDefault();
    activeTabId.value = 'home';
    return;
  }
  if (matchesKeybinding(ev, 'closeTab')) {
    if (activeTabId.value !== 'home') {
      ev.preventDefault();
      void closeTab(activeTabId.value);
    }
    return;
  }
  // View-level custom keybinding remaps (forward to active view when customized, or swapSides directly)
  for (const viewAction of ['nextDiff', 'prevDiff', 'save', 'find', 'lineDetails', 'swapSides'] as const) {
    if (
      (hasCustomKeybinding(viewAction) || viewAction === 'swapSides') &&
      matchesKeybinding(ev, viewAction)
    ) {
      if (inEditable && !ev.ctrlKey && !ev.metaKey && !ev.altKey) continue;
      ev.preventDefault();
      dispatchSyntheticDefaultShortcut(viewAction);
      return;
    }
  }

  if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && ev.key.toLowerCase() === 'v' && !inEditable) {
    ev.preventDefault();
    void launchClipboardCompare();
  } else if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && ev.key.toLowerCase() === 't') {
    ev.preventDefault();
    reopenLastClosedTab();
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key === 'Tab') {
    if (tabs.value.length > 1) {
      ev.preventDefault();
      const idx = tabs.value.findIndex((x) => x.id === activeTabId.value);
      const step = ev.shiftKey ? -1 : 1;
      const next = tabs.value[(idx + step + tabs.value.length) % tabs.value.length];
      if (next) activeTabId.value = next.id;
    }
  } else if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key >= '1' && ev.key <= '9' && !inEditable) {
    const idx = Number(ev.key) - 1;
    if (tabs.value[idx]) {
      ev.preventDefault();
      activeTabId.value = tabs.value[idx].id;
    }
  } else if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && (ev.key === '=' || ev.key === '+' || ev.key === '-' || ev.key === '_' || ev.key === '0')) {
    ev.preventDefault();
    const cur = store.value.preferences.fontSize || 13;
    const nextSize =
      ev.key === '0'
        ? 13
        : ev.key === '=' || ev.key === '+'
          ? Math.min(24, cur + 1)
          : Math.max(10, cur - 1);
    if (nextSize !== cur || ev.key === '0') {
      void updatePrefs({ ...store.value.preferences, fontSize: nextSize }, true);
      notify(t('zoomFontToast', { size: nextSize }), 'info');
    }
  } else if (ev.key === 'F1') {
    ev.preventDefault();
    activeModal.value = 'shortcuts';
  }
}

const platformLabel = computed(() => {
  if (isHarmony.value) {
    return t('tabLocalOffline');
  }
  const p = (appInfo.value?.platform || '').toLowerCase();
  if (p.includes('win')) return 'Windows';
  if (p.includes('mac') || p.includes('darwin')) return 'macOS';
  if (p.includes('linux')) return 'Linux';
  return t('tabDesktopPlatform');
});

// Sync active tab's watched local paths with Rust `notify` file watcher (deduplicated primitive key)
watch(
  () => {
    const cur = activeTab.value;
    const autoRef = store.value.preferences.autoRefresh !== false;
    if (!autoRef || !cur || cur.kind === 'home') {
      return '';
    }
    const raw =
      cur.kind === 'gitCompare'
        ? [cur.leftPath]
        : [cur.leftPath, cur.rightPath, cur.basePath ?? ''];
    const paths = raw.map((p) => p.trim()).filter(Boolean);
    return paths.length > 0 ? `${cur.id}\0${paths.join('\0')}` : '';
  },
  (watchKey) => {
    if (watchKey === lastWatchedKey) return;
    lastWatchedKey = watchKey;
    if (!watchKey) {
      void watchActivePaths('', []);
      return;
    }
    const [tabId, ...paths] = watchKey.split('\0');
    void watchActivePaths(tabId, paths);
  },
);

let harmonyDrainBusy = false;
let harmonyDrainRerun = false;

/** Drains every queued right-click / share / drop payload (the native side keeps a small FIFO queue). */
async function openHarmonyPendingFileIfAny() {
  if (!isHarmonyRuntime()) return;
  if (harmonyDrainBusy) {
    harmonyDrainRerun = true;
    return;
  }
  harmonyDrainBusy = true;
  try {
    do {
      harmonyDrainRerun = false;
      for (let i = 0; i < 8; i++) {
        const payload = consumeHarmonyPendingOpenPayload();
        if (!payload || payload.items.length === 0) break;
        await processHarmonyOpenPayload(payload);
      }
    } while (harmonyDrainRerun);
  } finally {
    harmonyDrainBusy = false;
  }
}

async function processHarmonyOpenPayload(payload: NonNullable<ReturnType<typeof consumeHarmonyPendingOpenPayload>>) {
  const items = payload.items;

  try {
    // 3+ items: 3-Way Folder Merge (if all dirs) or 3-Way Text Merge
    if (items.length >= 3) {
      const [i0, i1, i2] = items;
      if (i0.isDir && i1.isDir && i2.isDir) {
        openTab('folderMerge', i0.path, i2.path, undefined, i1.path);
        notify(
          t('msg.app.opened3WayFolderMerge', {
            left: basename(i0.path),
            base: basename(i1.path),
            right: basename(i2.path),
          }),
          'success',
        );
        return;
      }
      await handleDroppedPaths([i0.path, i1.path, i2.path], 'left');
      return;
    }

    // 2 items: instant side-by-side compare (Folder Compare for 2 folders or folder+zip, auto-detect for 2 files)
    if (items.length === 2) {
      const [i0, i1] = items;
      const isDirOrArchive = (it: { path: string; isDir: boolean }) =>
        it.isDir || /\.(zip|jar|war|ear|hap|app|nupkg|vsix|whl)$/i.test(it.path.trim());
      if (isDirOrArchive(i0) && isDirOrArchive(i1)) {
        const existing = tabs.value.find(
          (tab) => tab.kind === 'folderCompare' && tab.leftPath === i0.path && tab.rightPath === i1.path,
        );
        if (existing) {
          activeTabId.value = existing.id;
        } else {
          openTab('folderCompare', i0.path, i1.path);
        }
        notify(
          t('msg.app.openedFolderCompare', { left: basename(i0.path), right: basename(i1.path) }),
          'success',
        );
        return;
      }
      await handleDroppedPaths([i0.path, i1.path], 'left');
      return;
    }

    // 1 item: respect explicit "Set as Left Side" (setAsLeftCompare) first!
    const single = items[0];
    const detectedKind: SessionKind = single.isDir
      ? 'folderCompare'
      : /\.(patch|diff)$/i.test(single.path)
        ? 'patchApply'
        : await detectSessionKind(single.path, single.path);
    const cur = activeTab.value;
    if (payload.menuHandler === 'setAsLeftCompare') {
      if (
        cur &&
        cur.kind !== 'home' &&
        !cur.dirty &&
        isItemCompatibleWithTab(cur.kind, detectedKind) &&
        !cur.rightPath.trim()
      ) {
        updateTabPaths(cur, single.path, '', cur.basePath, cur.outputPath);
      } else if (detectedKind === 'patchApply') {
        openTab('patchApply', single.path, '');
      } else {
        openTab(detectedKind, single.path, '');
      }
      notify(
        t('msg.app.setLeftWaitSecond', { name: basename(single.path) }),
        'info',
      );
      return;
    }
    if (
      cur &&
      cur.kind !== 'home' &&
      !cur.dirty &&
      isItemCompatibleWithTab(cur.kind, detectedKind) &&
      cur.leftPath.trim() &&
      !cur.rightPath.trim() &&
      cur.leftPath.trim() !== single.path
    ) {
      const prevLeft = cur.leftPath;
      const targetTab = cur;
      updateTabPaths(cur, cur.leftPath, single.path, cur.basePath, cur.outputPath);
      notify(
        t('msg.app.placedRightComparing', { name: basename(single.path) }),
        'success',
        {
          label: t('tabOpenInNewTabAction'),
          onClick: () => {
            if (
              tabs.value.includes(targetTab) &&
              targetTab.leftPath === prevLeft &&
              targetTab.rightPath === single.path &&
              !targetTab.dirty
            ) {
              updateTabPaths(targetTab, prevLeft, '', targetTab.basePath, targetTab.outputPath);
            }
            if (detectedKind === 'patchApply') {
              openTab('patchApply', '', single.path);
            } else {
              openTab(detectedKind, single.path, '');
            }
          },
        },
      );
      return;
    }

    if (detectedKind === 'patchApply') {
      openTab('patchApply', '', single.path);
    } else {
      openTab(detectedKind, single.path, '');
    }
    notify(
      t('msg.app.loadedLeftWaitSecond', { name: basename(single.path) }),
      'info',
    );
  } catch (err) {
    notify(String(err), 'error');
  }
}

function handleHarmonyOpenFileEvent() {
  void openHarmonyPendingFileIfAny();
}

function applyHarmonySystemThemeIfAuto(isDark: boolean) {
  if (!isHarmony.value) return;
  try {
    if (localStorage.getItem(HARMONY_THEME_OVERRIDE_KEY) === '1') return;
  } catch {
    // ignore storage errors
  }
  const target: AppPreferences['theme'] = isDark ? 'dark' : 'light';
  if (store.value.preferences.theme !== target) {
    store.value.preferences = { ...store.value.preferences, theme: target };
    applyPreferencesToDom(store.value.preferences);
  }
}

function handleHarmonyThemeChangeEvent(ev: Event) {
  const detail = (ev as CustomEvent<{ dark?: boolean }>).detail;
  if (typeof detail?.dark === 'boolean') {
    applyHarmonySystemThemeIfAuto(detail.dark);
  }
}

function handleHarmonyLocaleChangeEvent(ev: Event) {
  if (!isHarmony.value) return;
  try {
    if (localStorage.getItem(HARMONY_LOCALE_OVERRIDE_KEY) === '1') return;
  } catch {
    // ignore storage errors
  }
  const detail = (ev as CustomEvent<{ locale?: string }>).detail;
  const rawLoc = detail?.locale;
  const target: AppPreferences['locale'] | null =
    rawLoc === 'auto' ? 'auto' : matchLocaleTag(rawLoc);
  if (target && store.value.preferences.locale !== target) {
    store.value.preferences = { ...store.value.preferences, locale: target };
    applyPreferencesToDom(store.value.preferences);
  }
}

let harmonyCloseConfirmBusy = false;
async function handleHarmonyWindowCloseRequest() {
  if (harmonyCloseConfirmBusy) return;
  const dirtyTabs = tabs.value.filter((tab) => Boolean(tab.dirty));
  if (dirtyTabs.length === 0) {
    setHarmonyUnsavedChanges(false);
    await exitHarmonyApp();
    return;
  }
  harmonyCloseConfirmBusy = true;
  try {
    const names = dirtyTabs.slice(0, 5).map((tab) => `• ${tab.title || sessionKindLabel(tab.kind)}`).join('\n');
    const ok = await appConfirm(
      t('msg.app.exitDirtyTabs', { count: dirtyTabs.length, names }),
      {
        title: t('tabUnsavedTitle'),
        confirmText: t('tabDiscardExit'),
        danger: true,
      },
    );
    if (ok) {
      const latestDirtyTabs = tabs.value.filter((tab) => Boolean(tab.dirty));
      for (const tab of latestDirtyTabs) {
        discardDraftForSession(tab.kind, tab.leftPath, tab.rightPath, tab.basePath ?? '', tab.outputPath ?? '');
      }
      setHarmonyUnsavedChanges(false);
      await exitHarmonyApp();
    }
  } finally {
    harmonyCloseConfirmBusy = false;
  }
}

function handleBeforeUnload(ev: BeforeUnloadEvent) {
  if (floatingSeatLease.value) {
    void releaseFloatingSeatBounded(800);
  }
  if (allowWindowCloseOnce || isTauriRuntime() || !hasAnyDirtyTab.value) return;
  ev.preventDefault();
  ev.returnValue = '';
}

async function handleLicenseImportIntent(intent: LicenseImportIntent) {
  if (!intent || !intent.path || isMacAppStore.value || isHarmony.value || isUnmounted) return;
  if (licenseImportInFlight) return;
  licenseImportInFlight = true;
  try {
    if (!intent.valid) {
      notify(intent.error || t('licenseInvalidTag'), 'error');
      activeModal.value = 'about';
      return;
    }
    const details = [
      `${t('licenseImportFileBtn')}: ${basename(intent.path)}`,
      intent.licensee ? `${t('licenseeLabel')}: ${intent.licensee}` : '',
      intent.edition ? `${t('licenseEditionLabel')}: ${intent.edition}` : '',
      `${t('licenseSeatsLabel')}: ${intent.seats > 0 ? intent.seats : t('licenseSeatsUnlimited')}`,
    ]
      .filter(Boolean)
      .join('\n');
    const confirmed = await appConfirm(details, {
      title: t('licensePasteTitle'),
      confirmText: t('confirm'),
      cancelText: t('cancel'),
    });
    if (!confirmed || isUnmounted) return;
    const status = await activateLicense(intent.path);
    if (isUnmounted) return;
    licenseStatus.value = status;
    notify(
      t('licenseActivatedToast', {
        licensee: status.licensee || '-',
        edition: status.edition,
      }),
      'success',
    );
    activeModal.value = 'about';
  } catch (err) {
    if (!isUnmounted) notify(formatUserError(err), 'error');
  } finally {
    licenseImportInFlight = false;
  }
}

let darkMediaQuery: MediaQueryList | null = null;
let reducedMotionQuery: MediaQueryList | null = null;
function handleSystemDarkChange(ev: MediaQueryListEvent) {
  systemPrefersDark.value = ev.matches;
  if (store.value.preferences.theme === 'auto') {
    applyPreferencesToDom(store.value.preferences);
  }
}
function handleSystemReducedMotionChange(ev: MediaQueryListEvent) {
  systemPrefersReducedMotion.value = ev.matches;
  applyPreferencesToDom(store.value.preferences);
}

function applyExternalFileChange(payload?: { tabId?: string; paths?: string[] } | null) {
  if (store.value.preferences.autoRefresh === false) return;
  if (!payload || !payload.tabId || payload.tabId !== activeTabId.value) return;
  const tab = tabs.value.find((x) => x.id === payload.tabId);
  if (!tab || tab.kind === 'home') return;
  tab.refreshPaths = Array.isArray(payload.paths) ? payload.paths : [];
  tab.refreshNonce = (tab.refreshNonce ?? 0) + 1;
}

onMounted(async () => {
  isUnmounted = false;
  if (typeof window.matchMedia === 'function') {
    darkMediaQuery = window.matchMedia('(prefers-color-scheme: dark)');
    systemPrefersDark.value = darkMediaQuery.matches;
    darkMediaQuery.addEventListener?.('change', handleSystemDarkChange);
    reducedMotionQuery = window.matchMedia('(prefers-reduced-motion: reduce)');
    systemPrefersReducedMotion.value = reducedMotionQuery.matches;
    reducedMotionQuery.addEventListener?.('change', handleSystemReducedMotionChange);
  }
  document.addEventListener('click', handleDocumentClickForPopovers);
  applyPreferencesToDom(store.value.preferences);
  window.addEventListener('keydown', handleGlobalKeydown);
  window.addEventListener('dragenter', handleWindowDragEnter);
  window.addEventListener('dragover', handleWindowDragOver);
  window.addEventListener('dragleave', handleWindowDragLeave);
  window.addEventListener('drop', handleWindowDrop);
  window.addEventListener('dragend', resetDragState);
  window.addEventListener('blur', resetDragState);
  window.addEventListener('cleardiff-harmony-open-file', handleHarmonyOpenFileEvent);
  window.addEventListener('cleardiff-harmony-theme-change', handleHarmonyThemeChangeEvent);
  window.addEventListener('cleardiff-harmony-locale-change', handleHarmonyLocaleChangeEvent);
  window.addEventListener('cleardiff-harmony-window-close-request', handleHarmonyWindowCloseRequest);
  window.addEventListener('beforeunload', handleBeforeUnload);
  unlistenHarmonyFileChanged = onHarmonyFileChanged((payload) => {
    applyExternalFileChange(payload);
  });

  if (isTauriRuntime()) {
    try {
      const { getCurrentWebview } = await import('@tauri-apps/api/webview');
      const unlisten = await getCurrentWebview().onDragDropEvent((event) => {
        const payload = event.payload;
        if (payload.type === 'enter') {
          const paths = (payload.paths ?? []).filter(Boolean);
          dragPaths.value = paths;
          dragItemCount.value = paths.length || 1;
          dragHoverSide.value = resolveDropSideFromPhysicalX(payload.position?.x);
          isDragHovering.value = true;
        } else if (payload.type === 'over') {
          dragHoverSide.value = resolveDropSideFromPhysicalX(payload.position?.x);
          isDragHovering.value = true;
        } else if (payload.type === 'drop') {
          const side = resolveDropSideFromPhysicalX(payload.position?.x);
          const dropped = (payload.paths && payload.paths.length > 0 ? payload.paths : dragPaths.value).filter(Boolean);
          resetDragState();
          void handleDroppedPaths(dropped, side);
        } else {
          resetDragState();
        }
      });
      if (isUnmounted) {
        unlisten();
      } else {
        unlistenDragDrop = unlisten;
      }
    } catch {
      // Non-fatal if webview drag-drop listener is unavailable
    }

    try {
      const { listen } = await import('@tauri-apps/api/event');
      const unlistenExt = await listen<{ tabId: string; paths: string[] }>(
        'cleardiff://external-change',
        (event) => {
          applyExternalFileChange(event.payload);
        },
      );
      if (isUnmounted) {
        unlistenExt();
      } else {
        unlistenExternalChange = unlistenExt;
      }

      const unlistenOpen = await listen<CliLaunchArgs>('cleardiff://open-compare', (event) => {
        const cli = event.payload;
        if (!cli) return;
        openTab(
          cli.kind,
          cli.leftPath,
          cli.rightPath,
          undefined,
          cli.basePath ?? undefined,
          cli.outputPath ?? undefined,
        );
        if (cli.leftPath && !cli.rightPath) {
          notify(
            t('msg.app.cliLoadedLeftWaitRight', { name: basename(cli.leftPath) }),
            'info',
          );
        }
      });
      if (isUnmounted) {
        unlistenOpen();
      } else {
        unlistenOpenCompare = unlistenOpen;
      }

      const unlistenNotice = await listen<string>('cleardiff://shell-notice', (event) => {
        if (typeof event.payload === 'string' && event.payload.trim()) {
          notify(event.payload, 'info');
        }
      });
      if (isUnmounted) {
        unlistenNotice();
      } else {
        unlistenShellNotice = unlistenNotice;
      }

      const unlistenMenu = await listen<string>('cleardiff://menu-action', (event) => {
        const action = event.payload;
        if (action === 'preferences') activeModal.value = 'preferences';
        else if (action === 'about') activeModal.value = 'about';
        else if (action === 'shortcuts') activeModal.value = 'shortcuts';
        else if (action === 'palette') activeModal.value = activeModal.value === 'palette' ? null : 'palette';
        else if (action === 'new-tab') activeTabId.value = 'home';
        else if (action === 'clipboard-compare') void launchClipboardCompare();
        else if (action === 'close-tab' && activeTabId.value !== 'home') void closeTab(activeTabId.value);
        else if (action === 'zoom-in' || action === 'zoom-out' || action === 'zoom-reset') {
          const cur = store.value.preferences.fontSize || 13;
          const nextSize =
            action === 'zoom-reset'
              ? 13
              : action === 'zoom-in'
                ? Math.min(24, cur + 1)
                : Math.max(10, cur - 1);
          void updatePrefs({ ...store.value.preferences, fontSize: nextSize }, true);
          notify(t('zoomFontToast', { size: nextSize }), 'info');
        }
      });
      if (isUnmounted) {
        unlistenMenu();
      } else {
        unlistenMenuAction = unlistenMenu;
      }

      // Guard desktop window close when any tab has unsaved edits or floating seat needs graceful release
      const { getCurrentWindow } = await import('@tauri-apps/api/window');
      const win = getCurrentWindow();
      const unlistenClose = await win.onCloseRequested(async (event) => {
        if (allowWindowCloseOnce) return;
        const dirtyList = tabs.value.filter((x) => x.dirty);
        if (dirtyList.length === 0) {
          try {
            persistOpenTabs();
          } catch {
            // Never block window close if tab persistence fails
          }
          if (floatingSeatLease.value) {
            event.preventDefault();
            try {
              await releaseFloatingSeatBounded(800);
            } catch {
              // Bounded release must never block close
            }
            allowWindowCloseOnce = true;
            try {
              await win.destroy();
            } catch {
              await win.close();
            }
          }
          return;
        }
        event.preventDefault();
        if (closeConfirmInFlight) return;
        closeConfirmInFlight = true;
        try {
          const names = dirtyList.slice(0, 5).map((x) => `• ${x.title}`).join('\n');
          const ok = await appConfirm(
            t('msg.app.exitDirtyTabs', { count: dirtyList.length, names }),
            {
              title: t('tabExitConfirmTitle'),
              confirmText: t('tabDiscardExit'),
              danger: true,
            },
          );
          if (ok) {
            const latestDirty = tabs.value.filter((x) => Boolean(x.dirty));
            for (const tab of latestDirty) {
              try {
                discardDraftForSession(tab.kind, tab.leftPath, tab.rightPath, tab.basePath ?? '', tab.outputPath ?? '');
              } catch {
                // Non-fatal during shutdown
              }
            }
            try {
              persistOpenTabs();
            } catch {
              // Non-fatal during shutdown
            }
            try {
              await releaseFloatingSeatBounded(800);
            } catch {
              // Bounded release must never block close
            }
            allowWindowCloseOnce = true;
            try {
              await win.destroy();
            } catch {
              await win.close();
            }
          }
        } finally {
          closeConfirmInFlight = false;
        }
      });
      if (isUnmounted) {
        unlistenClose();
      } else {
        unlistenCloseRequested = unlistenClose;
      }
    } catch {
      // Non-fatal if event listener is unavailable
    }
  }

  try {
    const [info, loadedStore, loadedLicense, loadedPolicy, hostLoc] = await Promise.all([
      getAppInfo(),
      loadSessionStore(),
      getLicenseStatus().catch(() => null),
      getEnterprisePolicy().catch(() => null),
      getInitialLocale().catch(() => null),
    ]);
    if (isUnmounted) return;
    appInfo.value = info;
    setDistributionChannel(info.distributionChannel);
    if (hostLoc) setHostInitialLocale(hostLoc);
    store.value = loadedStore;
    licenseStatus.value = loadedLicense;
    enterprisePolicy.value = loadedPolicy;
    storeLoaded.value = true;
    await ensureLocaleLoaded(resolveLocale(store.value.preferences.locale));
    if (isUnmounted) return;
    applyPreferencesToDom(store.value.preferences);
    await revealMainWindowOnce();
    const shellStatus = await getShellIntegrationStatus().catch(() => null);
    if (isUnmounted) return;
    shellMenuStatus.value = shellStatus;
    const rawHash = typeof window !== 'undefined' ? window.location.hash || '' : '';
    if (rawHash.startsWith('#detached=')) {
      isDetachedWindow.value = true;
      const rawToken = rawHash.slice('#detached='.length).split('&')[0] || '';
      let token = rawToken;
      try {
        token = decodeURIComponent(rawToken).trim();
      } catch {
        token = rawToken.trim();
      }
      try {
        const cleanUrl = `${window.location.pathname}${window.location.search}`;
        window.history.replaceState(null, '', cleanUrl);
      } catch {
        window.location.hash = '';
      }
      if (token) {
        try {
          const payloadJson = await consumeDetachedSession(token);
          if (payloadJson && !isUnmounted) {
            openDetachedSessionPayload(payloadJson);
          }
        } catch (err) {
          if (!isUnmounted) notify(formatUserError(err), 'error');
        }
      }
    }
    const cli = await getCliLaunchArgs();
    if (isUnmounted) return;
    if (cli) {
      openTab(cli.kind, cli.leftPath, cli.rightPath, undefined, cli.basePath ?? undefined, cli.outputPath ?? undefined);
    }
    if (isTauriRuntime()) {
      if (!isMacAppStore.value && !isHarmony.value) {
        try {
          const { listen } = await import('@tauri-apps/api/event');
          const unlistenLic = await listen<LicenseImportIntent>('cleardiff://import-license', (event) => {
            if (!event.payload || isMacAppStore.value || isHarmony.value) return;
            void handleLicenseImportIntent(event.payload);
          });
          if (isUnmounted) {
            unlistenLic();
          } else {
            unlistenImportLicense = unlistenLic;
          }
        } catch {
          // Non-fatal if event listener is unavailable
        }
      }
      if (!enterprisePolicy.value?.disableUpdateChecks) {
        void getFwptAccount()
          .then((acc) => (acc.loggedIn ? listMyFeedbacks() : null))
          .then((res) => {
            if (res && !isUnmounted) feedbackUnread.value = res.unread_count || 0;
          })
          .catch(() => {});
      }
      const queued = await drainPendingOpenCompares().catch(() => []);
      if (!isUnmounted) {
        for (const item of queued) {
          openTab(item.kind, item.leftPath, item.rightPath, undefined, item.basePath ?? undefined, item.outputPath ?? undefined);
        }
      }
      if (!isMacAppStore.value && !isHarmony.value) {
        const pendingLicenses = await drainPendingLicenseImports().catch(() => []);
        if (!isUnmounted) {
          for (const intent of pendingLicenses) {
            await handleLicenseImportIntent(intent);
          }
        }
      }
    }
    if (isHarmony.value) {
      const sysDark = getHarmonySystemDarkMode();
      if (sysDark !== null) {
        applyHarmonySystemThemeIfAuto(sysDark);
      }
      const sysLang = getHarmonySystemLanguage();
      if (sysLang) {
        let localeManual = false;
        try {
          localeManual = localStorage.getItem(HARMONY_LOCALE_OVERRIDE_KEY) === '1';
        } catch {
          // ignore
        }
        if (!localeManual && store.value.preferences.locale !== sysLang) {
          store.value.preferences = { ...store.value.preferences, locale: sysLang };
          applyPreferencesToDom(store.value.preferences);
        }
      }
      await openHarmonyPendingFileIfAny();
    } else if (
      !isMacAppStore.value &&
      !enterprisePolicy.value?.disableUpdateChecks &&
      store.value.preferences.checkUpdates !== false &&
      !isUnmounted
    ) {
      startupUpdateTimer = window.setTimeout(() => {
        if (!isUnmounted) void runUpdateCheck(false);
      }, 1800);
    }
    if (!isTauriRuntime() && (!store.value.workspaces || store.value.workspaces.length === 0)) {
      store.value = { ...store.value, workspaces: loadWebWorkspaces() };
    }
    if (!isUnmounted && !isDetachedWindow.value) {
      restorePersistedTabsIfEnabled();
    }
    if (
      !isHarmony.value &&
      !isMacAppStore.value &&
      !isUnmounted &&
      !enterprisePolicy.value?.disableUpdateChecks &&
      store.value.preferences.onlineLicenseRevocationCheck === true &&
      licenseStatus.value?.verifiedBySignature
    ) {
      void verifyLicenseOnline()
        .then((st) => {
          if (!isUnmounted) licenseStatus.value = st;
        })
        .catch(() => {});
    }
    if (isTauriRuntime() && !isHarmony.value && !isMacAppStore.value && !isUnmounted) {
      floatingSeatLease.value = await getSeatLeaseStatus().catch(() => null);
      if (!isUnmounted && floatingHeartbeatTimer === null) {
        floatingHeartbeatTimer = window.setInterval(() => {
          void runFloatingSeatHeartbeat();
        }, FLOATING_HEARTBEAT_INTERVAL_MS);
      }
    }
    if (!isHarmony.value && !isMacAppStore.value && !isUnmounted && !stopPlatformTelemetry) {
      setTelemetryOptOut(
        store.value.preferences.allowAnonymousTelemetry !== true ||
          Boolean(enterprisePolicy.value?.disableUpdateChecks),
      );
      stopPlatformTelemetry = startPlatformTelemetry(
        () => appInfo.value,
        FALLBACK_VERSION,
        () => activeLocale.value,
        () =>
          !isHarmony.value &&
          !isMacAppStore.value &&
          store.value.preferences.allowAnonymousTelemetry === true &&
          !enterprisePolicy.value?.disableUpdateChecks,
      );
    }
  } catch (err) {
    if (!isUnmounted) notify(formatUserError(err), 'error');
  } finally {
    if (!isUnmounted) {
      void revealMainWindowOnce();
    }
  }
});

async function handleSaveCurrentWorkspace() {
  const openTabs = tabs.value.filter((tab) => tab.kind !== 'home');
  if (openTabs.length === 0) {
    notify(t('saveWorkspaceEmpty'), 'info');
    return;
  }
  const name = await appPrompt(t('saveWorkspacePrompt'), {
    title: t('saveWorkspaceTitle'),
    defaultValue: openTabs[0]?.title || 'Workspace',
  });
  if (!name || !name.trim()) return;
  try {
    const list = await upsertWorkspace({
      id: '',
      name: name.trim(),
      tabs: openTabs.map((tab) => ({
        kind: tab.kind as SessionKind,
        title: tab.title,
        leftPath: tab.leftPath,
        rightPath: tab.rightPath,
        basePath: tab.basePath ?? null,
        outputPath: tab.outputPath ?? null,
      })),
      updatedAt: '',
    });
    store.value = { ...store.value, workspaces: list };
    notify(`${t('saveWorkspaceOk')}: ${name.trim()}`, 'success');
  } catch (err) {
    notify(String(err), 'error');
  }
}

function handleOpenWorkspace(ws: SavedWorkspace) {
  let opened = 0;
  for (const item of ws.tabs) {
    if (isMacAppStore.value && item.kind === 'gitCompare') continue;
    openTab(
      item.kind,
      item.leftPath,
      item.rightPath,
      item.title || undefined,
      item.basePath ?? undefined,
      item.outputPath ?? undefined,
      { skipRecent: true },
    );
    opened++;
  }
  if (opened > 0) {
    notify(`${t('openWorkspaceOk')}: ${ws.name} (${opened})`, 'success');
  }
}

async function handleDeleteWorkspace(id: string) {
  try {
    const list = await deleteWorkspace(id);
    store.value = { ...store.value, workspaces: list };
  } catch (err) {
    notify(String(err), 'error');
  }
}

async function toggleShellMenuIntegration() {
  if (shellMenuBusy.value || !shellMenuStatus.value?.supported) return;
  shellMenuBusy.value = true;
  try {
    if (shellMenuStatus.value.registered) {
      shellMenuStatus.value = await unregisterShellIntegration();
      notify(t('tabShellMenuRemoved'), 'info');
    } else {
      shellMenuStatus.value = await registerShellIntegration(activeLocale.value);
      notify(t('tabShellMenuEnabled'), 'success');
    }
  } catch (err) {
    notify(String(err), 'error');
  } finally {
    shellMenuBusy.value = false;
  }
}

onBeforeUnmount(() => {
  isUnmounted = true;
  if (splitResizeCleanup) {
    splitResizeCleanup();
    splitResizeCleanup = null;
  }
  if (floatingHeartbeatTimer !== null) {
    window.clearInterval(floatingHeartbeatTimer);
    floatingHeartbeatTimer = null;
  }
  if (stopPlatformTelemetry) {
    stopPlatformTelemetry();
    stopPlatformTelemetry = null;
  }
  if (startupUpdateTimer !== null) {
    window.clearTimeout(startupUpdateTimer);
    startupUpdateTimer = null;
  }
  if (persistTabsTimer !== null) {
    window.clearTimeout(persistTabsTimer);
    persistTabsTimer = null;
    persistOpenTabs();
  }
  for (const timerId of toastTimers.values()) {
    window.clearTimeout(timerId);
  }
  toastTimers.clear();
  window.removeEventListener('keydown', handleGlobalKeydown);
  document.removeEventListener('click', handleDocumentClickForPopovers);
  darkMediaQuery?.removeEventListener?.('change', handleSystemDarkChange);
  reducedMotionQuery?.removeEventListener?.('change', handleSystemReducedMotionChange);
  window.removeEventListener('dragenter', handleWindowDragEnter);
  window.removeEventListener('dragover', handleWindowDragOver);
  window.removeEventListener('dragleave', handleWindowDragLeave);
  window.removeEventListener('drop', handleWindowDrop);
  window.removeEventListener('dragend', resetDragState);
  window.removeEventListener('blur', resetDragState);
  window.removeEventListener('cleardiff-harmony-open-file', handleHarmonyOpenFileEvent);
  window.removeEventListener('cleardiff-harmony-theme-change', handleHarmonyThemeChangeEvent);
  window.removeEventListener('cleardiff-harmony-locale-change', handleHarmonyLocaleChangeEvent);
  window.removeEventListener('cleardiff-harmony-window-close-request', handleHarmonyWindowCloseRequest);
  window.removeEventListener('beforeunload', handleBeforeUnload);
  if (unlistenDragDrop) {
    unlistenDragDrop();
    unlistenDragDrop = null;
  }
  if (unlistenExternalChange) {
    unlistenExternalChange();
    unlistenExternalChange = null;
  }
  if (unlistenHarmonyFileChanged) {
    unlistenHarmonyFileChanged();
    unlistenHarmonyFileChanged = null;
  }
  if (unlistenOpenCompare) {
    unlistenOpenCompare();
    unlistenOpenCompare = null;
  }
  if (unlistenImportLicense) {
    unlistenImportLicense();
    unlistenImportLicense = null;
  }
  if (unlistenShellNotice) {
    unlistenShellNotice();
    unlistenShellNotice = null;
  }
  if (unlistenMenuAction) {
    unlistenMenuAction();
    unlistenMenuAction = null;
  }
  if (unlistenCloseRequested) {
    unlistenCloseRequested();
    unlistenCloseRequested = null;
  }
  void watchActivePaths('', []);
});
</script>

<template>
  <div class="wb-shell" @click="tabCtxMenu = null">
    <!-- Top Application Chrome Bar (3-Zone Non-Occluding Studio Layout) -->
    <header class="wb-topbar">
      <div class="wb-topbar-left">
        <button
          type="button"
          class="wb-brand"
          :title="t('home')"
          @click="activeTabId = 'home'"
        >
          <img src="/favicon.png" class="wb-brand-logo" alt="ClearDiff" />
          <span class="wb-brand-name">{{ t('appName') }}</span>
        </button>
        <div class="wb-topbar-sep" />
      </div>

      <nav class="wb-menu-group wb-topbar-nav" aria-label="Comparison Modes">
        <button
          type="button"
          class="btn ghost sm wb-nav-btn wb-nav-tier-sm"
          :class="{ 'is-current': activeTab.kind === 'folderCompare' }"
          @click="openTab('folderCompare')"
        >
          <Icon name="folderCompare" :size="13" />
          <span>{{ t('folderCompare') }}</span>
        </button>
        <button
          type="button"
          class="btn ghost sm wb-nav-btn wb-nav-tier-sm"
          :class="{ 'is-current': activeTab.kind === 'textCompare' }"
          @click="openTab('textCompare')"
        >
          <Icon name="textCompare" :size="13" />
          <span>{{ t('textCompare') }}</span>
        </button>
        <button
          type="button"
          class="btn ghost sm wb-nav-btn wb-nav-tier-md"
          :class="{ 'is-current': activeTab.kind === 'tableCompare' }"
          @click="openTab('tableCompare')"
        >
          <Icon name="tableCompare" :size="13" />
          <span>{{ t('tableCompare') }}</span>
        </button>
        <button
          v-if="!isMacAppStore"
          type="button"
          class="btn ghost sm wb-nav-btn wb-nav-tier-lg"
          :class="{ 'is-current': activeTab.kind === 'gitCompare' }"
          @click="openTab('gitCompare')"
        >
          <Icon name="gitCompare" :size="13" />
          <span>Git</span>
        </button>

        <div class="wb-tools-wrap" @click.stop>
          <button
            type="button"
            class="btn sm wb-tools-trigger"
            :class="{ active: toolsMenuOpen }"
            :aria-expanded="toolsMenuOpen"
            aria-haspopup="menu"
            @click="toggleToolsMenu"
          >
            <Icon name="plus" :size="12" />
            <span>{{ t('topbarMoreTools') }}</span>
            <span class="wb-caret" aria-hidden="true">▾</span>
          </button>

          <div v-if="toolsMenuOpen" class="wb-tools-popover" role="menu">
            <div class="wb-tools-col">
              <div class="wb-tools-heading">{{ t('topbarGroupFolders') }}</div>
              <button type="button" role="menuitem" class="wb-tools-item" @click="launchFromToolsMenu('folderCompare')">
                <Icon name="folderCompare" :size="14" />
                <span>{{ t('folderCompare') }}</span>
              </button>
              <button type="button" role="menuitem" class="wb-tools-item" @click="launchFromToolsMenu('folderSync')">
                <Icon name="folderSync" :size="14" />
                <span>{{ t('folderSync') }}</span>
              </button>
              <button type="button" role="menuitem" class="wb-tools-item" @click="launchFromToolsMenu('folderMerge')">
                <Icon name="folderMerge" :size="14" />
                <span>{{ t('folderMerge') }}</span>
              </button>
              <button
                v-if="!isHarmony && isTauriRuntime()"
                type="button"
                role="menuitem"
                class="wb-tools-item"
                @click="toolsMenuOpen = false; remoteModalOpen = true"
              >
                <Icon name="globe" :size="14" />
                <span>{{ t('remoteConnectBtn') }}</span>
              </button>

              <div class="wb-tools-heading" style="margin-top: 8px">{{ t('topbarGroupText') }}</div>
              <button type="button" role="menuitem" class="wb-tools-item" @click="launchFromToolsMenu('textCompare')">
                <Icon name="textCompare" :size="14" />
                <span>{{ t('textCompare') }}</span>
              </button>
              <button type="button" role="menuitem" class="wb-tools-item" @click="launchFromToolsMenu('textEdit')">
                <Icon name="edit" :size="14" />
                <span>{{ tr('单文件编辑', 'Text Edit') }}</span>
              </button>
              <button type="button" role="menuitem" class="wb-tools-item" @click="launchFromToolsMenu('textMerge')">
                <Icon name="textMerge" :size="14" />
                <span>{{ t('textMerge') }}</span>
              </button>
              <button type="button" role="menuitem" class="wb-tools-item" @click="launchFromToolsMenu('patchApply')">
                <Icon name="patchApply" :size="14" />
                <span>{{ t('patchApply') }}</span>
              </button>
            </div>

            <div class="wb-tools-col">
              <div class="wb-tools-heading">{{ t('topbarGroupDataMedia') }}</div>
              <button type="button" role="menuitem" class="wb-tools-item" @click="launchFromToolsMenu('tableCompare')">
                <Icon name="tableCompare" :size="14" />
                <span>{{ t('tableCompare') }}</span>
              </button>
              <button type="button" role="menuitem" class="wb-tools-item" @click="launchFromToolsMenu('hexCompare')">
                <Icon name="hexCompare" :size="14" />
                <span>{{ t('hexCompare') }}</span>
              </button>
              <button type="button" role="menuitem" class="wb-tools-item" @click="launchFromToolsMenu('pictureCompare')">
                <Icon name="pictureCompare" :size="14" />
                <span>{{ t('pictureCompare') }}</span>
              </button>
              <button type="button" role="menuitem" class="wb-tools-item" @click="launchFromToolsMenu('registryCompare')">
                <Icon name="sliders" :size="14" />
                <span>{{ tr('注册表对比', 'Registry Compare') }}</span>
              </button>
              <button
                v-if="!isMacAppStore"
                type="button"
                role="menuitem"
                class="wb-tools-item"
                @click="launchFromToolsMenu('gitCompare')"
              >
                <Icon name="gitCompare" :size="14" />
                <span>{{ t('gitCompare') }}</span>
              </button>

              <div class="wb-tools-heading" style="margin-top: 8px">{{ t('topbarGroupUtilities') }}</div>
              <button
                type="button"
                role="menuitem"
                class="wb-tools-item"
                @click="toolsMenuOpen = false; launchClipboardCompare()"
              >
                <Icon name="clipboard" :size="14" />
                <span>{{ t('clipboardCompare') }}</span>
                <kbd class="wb-tools-kbd">Ctrl+Shift+V</kbd>
              </button>
              <button
                type="button"
                role="menuitem"
                class="wb-tools-item"
                @click="toolsMenuOpen = false; activeModal = 'duplicates'"
              >
                <Icon name="duplicate" :size="14" />
                <span>{{ t('duplicateFinder') }}</span>
              </button>
            </div>
          </div>
        </div>
      </nav>

      <div class="wb-menu-group wb-topbar-utils">
        <button type="button" class="btn sm wb-cmd-pill" :title="t('topbarPaletteTitle')" @click="activeModal = 'palette'">
          <Icon name="search" :size="13" />
          <span class="wb-kbd-label">Ctrl+K</span>
        </button>
        <button
          type="button"
          class="btn ghost sm wb-icon-btn"
          :title="`${t('topbarThemeTitle')} · ${themeDisplayName}`"
          :aria-label="`${t('topbarThemeTitle')} (${themeDisplayName})`"
          @click="cycleTheme"
        >
          <Icon :name="themeIconName" :size="14" />
        </button>
        <div class="wb-locale-wrap" @click.stop>
          <button
            type="button"
            class="btn ghost sm"
            :title="`${t('topbarLocaleTitle')} (${localeNativeName(activeLocale)})`"
            :aria-expanded="localeMenuOpen"
            @click="toggleLocaleMenu"
          >
            <Icon name="globe" :size="14" /> {{ localeBadgeShort(activeLocale) }}
          </button>
          <div v-if="localeMenuOpen" class="wb-locale-menu" role="menu">
            <button
              v-for="loc in SUPPORTED_LOCALES"
              :key="loc"
              type="button"
              role="menuitem"
              class="wb-locale-item"
              :class="{ active: loc === activeLocale }"
              @click="selectLocale(loc)"
            >
              <span>{{ localeNativeName(loc) }}</span>
              <span class="wb-locale-code">{{ localeBadgeShort(loc) }}</span>
            </button>
          </div>
        </div>
        <button
          v-if="!isHarmony && !isMacAppStore"
          type="button"
          class="btn ghost sm wb-icon-btn"
          :title="t('checkUpdates')"
          :aria-label="t('checkUpdates')"
          :disabled="checkingUpdates"
          @click="runUpdateCheck(true)"
        >
          <Icon name="update" :size="14" />
        </button>
        <button
          v-if="!isHarmony"
          type="button"
          class="btn ghost sm"
          :title="t('fbModalTitle')"
          :aria-label="t('fbModalTitle')"
          style="position: relative"
          @click="feedbackOpen = true"
        >
          {{ t('fbTopbarBtn') }}
          <span
            v-if="feedbackUnread > 0"
            class="wb-unread-dot"
          />
        </button>
        <button
          type="button"
          class="btn ghost sm wb-icon-btn"
          :title="t('preferences')"
          :aria-label="t('preferences')"
          @click="activeModal = 'preferences'"
        >
          <Icon name="settings" :size="14" />
        </button>
        <button
          type="button"
          class="btn ghost sm wb-icon-btn"
          :title="isHarmony ? t('privacyAndAbout') : t('topbarAboutTitle')"
          :aria-label="isHarmony ? t('privacyAndAbout') : t('about')"
          @click="activeModal = 'about'"
        >
          {{ isHarmony ? t('privacyShort') : '?' }}
        </button>
      </div>
    </header>

    <!-- Enterprise Policy Compliance Notice (non-blocking) -->
    <div v-if="showEnterpriseLicenseNotice" class="wb-update-banner" role="status">
      <div class="wb-update-banner-left">
        <Icon name="check" :size="14" style="color: var(--diff-amber, #d97706)" />
        <span class="wb-update-banner-text">{{ t('licenseEnterpriseRequiredNotice') }}</span>
      </div>
      <div class="wb-update-banner-actions">
        <button class="btn primary sm" @click="activeModal = 'about'">
          {{ t('licenseImportFileBtn') }}
        </button>
        <button class="btn ghost sm" :aria-label="t('close')" @click="dismissedEnterpriseLicenseBanner = true">
          <Icon name="close" :size="12" />
        </button>
      </div>
    </div>

    <!-- Calm Update Available Banner (supports One-Click Signed Install + Mirror Fallback) -->
    <div v-if="updateBanner" class="wb-update-banner" role="status">
      <div class="wb-update-banner-left">
        <Icon name="update" :size="14" style="color: var(--diff-blue)" />
        <span class="wb-update-banner-text">
          <strong>{{ t('updateAvailableTitle') }} v{{ updateBanner.latestVersion }}</strong>
          <span style="color: var(--text-secondary); margin-left: 6px">
            (v{{ updateBanner.currentVersion }} → v{{ updateBanner.latestVersion }})
          </span>
          <span v-if="updatingSignedProgress" style="margin-left: 8px; color: var(--accent)">
            {{ updatingSignedProgress }}
          </span>
        </span>
      </div>
      <div class="wb-update-banner-actions">
        <button
          v-if="updateBanner.canOneClickInstall && !appInfo?.portable"
          class="btn primary sm"
          :disabled="installingSignedUpdate"
          @click="handleInstallSignedUpdate"
        >
          <Icon name="download" :size="12" /> {{ t('updateOneClickInstall') }}
        </button>
        <button
          v-else-if="updateBanner.assetUrl"
          class="btn primary sm"
          @click="handleDownloadUpdateAsset"
        >
          <Icon name="download" :size="12" /> {{ t('updateDownloadInstaller') }}
        </button>
        <button
          class="btn sm"
          :class="(updateBanner.canOneClickInstall && !appInfo?.portable) || updateBanner.assetUrl ? 'ghost' : 'primary'"
          @click="handleOpenReleaseNotes"
        >
          <Icon name="externalLink" :size="12" /> {{ t('updateViewRelease') }}
        </button>
        <button class="btn ghost sm" @click="handleSkipUpdateVersion">
          {{ t('updateSkipVersion') }}
        </button>
        <button
          class="btn ghost sm"
          :title="t('close')"
          :aria-label="t('close')"
          @click="updateBanner = null"
        >
          <Icon name="close" :size="12" />
        </button>
      </div>
    </div>

    <!-- Multi-Session Tab Bar (supports drag-and-drop reordering, tear-off windows & split workbench) -->
    <nav ref="tabsBarRef" class="wb-tabs-bar" @wheel="onTabsBarWheel">
      <div
        v-for="tab in tabs"
        :key="tab.id"
        class="wb-tab"
        :draggable="tab.id !== 'home'"
        :class="{
          active: tab.id === activeTabId,
          'split-secondary': isSplitViewRendered && tab.id === splitSecondaryTabId,
          dirty: Boolean(tab.dirty),
          dragging: draggingTabId === tab.id,
          'drag-over': dragOverTabId === tab.id,
        }"
        :title="tab.dirty ? `${tab.title} (${t('unsavedChanges')})` : (tab.id === 'home' ? t('home') : tab.title)"
        @click="selectTab(tab.id)"
        @auxclick.middle.prevent="tab.id !== 'home' && closeTab(tab.id)"
        @contextmenu="openTabContextMenu(tab, $event)"
        @dragstart="onTabDragStart(tab, $event)"
        @dragover="onTabDragOver(tab, $event)"
        @dragleave="onTabDragLeave(tab)"
        @drop="onTabDrop(tab, $event)"
        @dragend="onTabDragEnd"
      >
        <Icon :name="sessionIconName(tab.kind)" :size="13" />
        <span class="wb-tab-title">{{ tab.id === 'home' ? t('home') : tab.title }}</span>
        <span
          v-if="isSplitViewRendered && tab.id === splitSecondaryTabId"
          class="wb-tab-split-tag"
          :title="tr('当前在副窗格 B 中对照显示', 'Displayed in Split Pane B')"
        >
          B
        </span>
        <span
          v-if="tab.dirty"
          class="wb-tab-dirty-dot"
          :title="t('unsavedChanges')"
        />
        <button
          v-if="tab.id !== 'home' && !isHarmony"
          type="button"
          class="wb-tab-detach"
          :data-testid="tab.id === activeTabId ? 'btn-detach-tab' : undefined"
          :disabled="detachingTabId === tab.id"
          :title="tr('分离到独立窗口', 'Detach to Window')"
          :aria-label="tr('分离到独立窗口', 'Detach to Window')"
          @click.stop="detachTabToWindow(tab.id)"
        >
          <Icon name="externalLink" :size="11" />
        </button>
        <button
          v-if="tab.id !== 'home'"
          type="button"
          class="wb-tab-close"
          :title="t('close')"
          :aria-label="t('close')"
          @click.stop="closeTab(tab.id)"
        >
          <Icon name="close" :size="11" />
        </button>
      </div>
      <button
        type="button"
        class="btn ghost sm"
        style="margin-bottom: 3px"
        :title="t('topbarNewTabTitle')"
        :aria-label="t('topbarNewTabTitle')"
        @click="activeTabId = 'home'"
      >
        <Icon name="plus" :size="13" />
      </button>
      <button
        v-if="nonHomeTabs.length >= 2"
        type="button"
        class="btn ghost sm wb-compare-tabs-btn"
        data-testid="btn-compare-two-tabs"
        style="margin-bottom: 3px"
        :title="tr('对比两个已打开标签', 'Compare Two Open Tabs')"
        :aria-label="tr('对比两个已打开标签', 'Compare Two Open Tabs')"
        @click="openCompareTwoTabsModal()"
      >
        <Icon name="swap" :size="12" />
        <span>{{ tr('对比两个标签', 'Compare Two Tabs') }}</span>
      </button>
      <button
        v-if="nonHomeTabs.length >= 2 || splitWorkbenchActive"
        type="button"
        class="btn ghost sm wb-split-toggle-btn"
        :class="{ active: isSplitViewRendered }"
        data-testid="btn-toggle-split-workbench"
        :aria-pressed="isSplitViewRendered"
        style="margin-bottom: 3px"
        :title="tr('分屏双会话对照', 'Split Workbench')"
        @click="toggleSplitWorkbench"
      >
        <Icon name="textCompare" :size="12" />
        <span>{{ tr('分屏双会话对照', 'Split Workbench') }}</span>
      </button>
      <button
        v-if="tabs.length > 1"
        type="button"
        class="btn ghost sm"
        style="margin-bottom: 3px"
        :title="t('saveWorkspaceTitle')"
        @click="handleSaveCurrentWorkspace"
      >
        <Icon name="save" :size="12" /> {{ t('saveWorkspaceBtn') }}
      </button>
    </nav>

    <!-- Tab Bar Right-Click Context Menu -->
    <div
      v-if="tabCtxMenu"
      class="wb-tab-ctx-menu"
      :style="{ left: `${tabCtxMenu.x}px`, top: `${tabCtxMenu.y}px` }"
      @click.stop
    >
      <button
        type="button"
        class="wb-tab-ctx-item"
        :disabled="tabCtxMenu.tabId === 'home'"
        @click="duplicateTab(tabCtxMenu.tabId); tabCtxMenu = null"
      >
        <span>{{ t('tabCtxDuplicate') }}</span>
      </button>
      <button
        v-if="!isHarmony"
        type="button"
        class="wb-tab-ctx-item"
        data-testid="ctx-detach-tab"
        :disabled="tabCtxMenu.tabId === 'home' || detachingTabId === tabCtxMenu.tabId"
        @click="detachTabToWindow(tabCtxMenu.tabId); tabCtxMenu = null"
      >
        <span>{{ tr('分离到独立窗口', 'Detach to Window') }}</span>
      </button>
      <button
        v-if="nonHomeTabs.length >= 2"
        type="button"
        class="wb-tab-ctx-item"
        :disabled="tabCtxMenu.tabId === 'home'"
        @click="openCompareTwoTabsModal(tabCtxMenu.tabId); tabCtxMenu = null"
      >
        <span>{{ tr('对比两个已打开标签…', 'Compare Two Open Tabs…') }}</span>
      </button>
      <button
        v-if="nonHomeTabs.length >= 2"
        type="button"
        class="wb-tab-ctx-item"
        :disabled="tabCtxMenu.tabId === 'home'"
        @click="openTabInSplitPane(tabCtxMenu.tabId); tabCtxMenu = null"
      >
        <span>{{ tr('在副窗格分屏对照', 'Open in Split Pane') }}</span>
      </button>
      <button
        type="button"
        class="wb-tab-ctx-item"
        :disabled="closedTabStack.length === 0"
        @click="reopenLastClosedTab(); tabCtxMenu = null"
      >
        <span>{{ t('tabCtxReopen') }}</span>
        <span class="wb-tab-ctx-kbd">Ctrl+Shift+T</span>
      </button>
      <div class="wb-tab-ctx-sep" />
      <button
        type="button"
        class="wb-tab-ctx-item"
        :disabled="tabCtxMenu.tabId === 'home'"
        @click="closeTab(tabCtxMenu.tabId); tabCtxMenu = null"
      >
        <span>{{ t('tabCtxClose') }}</span>
        <span class="wb-tab-ctx-kbd">Ctrl+W</span>
      </button>
      <button
        type="button"
        class="wb-tab-ctx-item"
        :disabled="tabs.filter((x) => x.id !== 'home' && x.id !== tabCtxMenu?.tabId).length === 0"
        @click="closeOtherTabs(tabCtxMenu.tabId); tabCtxMenu = null"
      >
        <span>{{ t('tabCtxCloseOthers') }}</span>
      </button>
      <button
        type="button"
        class="wb-tab-ctx-item"
        :disabled="tabs.findIndex((x) => x.id === tabCtxMenu?.tabId) >= tabs.length - 1"
        @click="closeTabsToRight(tabCtxMenu.tabId); tabCtxMenu = null"
      >
        <span>{{ t('tabCtxCloseRight') }}</span>
      </button>
      <button
        type="button"
        class="wb-tab-ctx-item danger"
        :disabled="tabs.length <= 1"
        @click="closeAllTabs(); tabCtxMenu = null"
      >
        <span>{{ t('tabCtxCloseAll') }}</span>
      </button>
    </div>

    <!-- Dual-Session Split Workbench Control Bar -->
    <div
      v-if="isSplitViewRendered"
      class="wb-split-bar"
      data-testid="split-workbench-bar"
    >
      <div class="wb-split-bar-pane">
        <span class="wb-split-badge primary">{{ tr('主窗格 A', 'Pane A') }}</span>
        <span class="wb-split-tab-name" :title="activeTab.title">{{ activeTab.title }}</span>
      </div>
      <div class="wb-split-bar-controls">
        <span class="wb-split-badge secondary">{{ tr('副窗格 B', 'Pane B') }}</span>
        <select
          class="select wb-split-select"
          data-testid="select-split-secondary-tab"
          :aria-label="tr('选择副窗格会话', 'Select secondary pane session')"
          :value="splitSecondaryTabId ?? ''"
          @change="handleSelectSplitSecondary(($event.target as HTMLSelectElement).value)"
        >
          <option
            v-for="item in splitSecondaryOptions"
            :key="item.id"
            :value="item.id"
          >
            {{ item.title }}
          </option>
        </select>
        <button
          type="button"
          class="btn ghost sm"
          data-testid="btn-split-swap"
          :title="tr('互换左右分屏会话', 'Swap split panes')"
          @click="swapSplitPanes"
        >
          <Icon name="swap" :size="12" />
          <span>{{ tr('互换', 'Swap') }}</span>
        </button>
        <button
          type="button"
          class="btn ghost sm"
          data-testid="btn-split-close"
          :title="tr('关闭分屏对照', 'Close split workbench')"
          :aria-label="tr('关闭分屏对照', 'Close split workbench')"
          @click="closeSplitWorkbench"
        >
          <Icon name="close" :size="12" />
        </button>
      </div>
    </div>

    <!-- Active Workspace Stage (lazy-hydrated per tab + keep-alive via v-show once activated!) -->
    <main
      class="wb-main"
      :class="{ 'is-split-workbench': isSplitViewRendered }"
      :style="splitGridStyle"
    >
      <template v-for="tab in tabs" :key="tab.id">
        <div
          v-if="hydratedTabIds.has(tab.id)"
          v-show="tab.id === activeTabId || (isSplitViewRendered && tab.id === splitSecondaryTabId)"
          class="wb-stage-pane"
          :class="{
            'wb-pane-primary': isSplitViewRendered && tab.id === activeTabId,
            'wb-pane-secondary': isSplitViewRendered && tab.id === splitSecondaryTabId,
          }"
          :data-testid="
            isSplitViewRendered
              ? tab.id === activeTabId
                ? 'split-pane-primary'
                : tab.id === splitSecondaryTabId
                  ? 'split-pane-secondary'
                  : undefined
              : undefined
          "
        >
          <HomeView
            v-if="tab.kind === 'home'"
            :sessions="store.sessions"
            :workspaces="store.workspaces ?? []"
            :recents="store.recents"
            :platform-label="platformLabel"
            :shell-menu-status="shellMenuStatus"
            :shell-menu-busy="shellMenuBusy"
            :is-mac-app-store="isMacAppStore"
            @new-session="(k) => openTab(k)"
            @launch-demo="launchDemo"
            @open-saved="openSavedSession"
            @toggle-pin-saved="handleTogglePinSaved"
            @delete-saved="handleDeleteSaved"
            @open-workspace="handleOpenWorkspace"
            @delete-workspace="handleDeleteWorkspace"
            @save-workspace="handleSaveCurrentWorkspace"
            @open-recent="openRecentSession"
            @save-recent="handleSaveRecentAsSession"
            @delete-recent="handleDeleteRecent"
            @clear-recents="handleClearRecents"
            @export-sessions="handleExportSessions"
            @import-sessions="handleImportSessions"
            @clipboard-compare="launchClipboardCompare"
            @open-duplicates="activeModal = 'duplicates'"
            @toggle-shell-menu="toggleShellMenuIntegration"
          />

          <FolderCompareView
            v-else-if="tab.kind === 'folderCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('folderCompare')"
            :timestamp-tolerance-secs="store.preferences.timestampToleranceSecs"
            :confirm-before-delete="store.preferences.confirmBeforeDelete"
            :permanent-delete="store.preferences.permanentDelete"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @open-tab="(k, l, r, title, b, o) => openTab(k, l, r, title, b, o)"
            @save-session="(l, r) => openSaveSessionModal('folderCompare', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('folderCompare', opts)"
            @notify="notify"
            @status="(s) => (tab.statusText = s)"
          />

          <FolderSyncView
            v-else-if="tab.kind === 'folderSync'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('folderSync')"
            :timestamp-tolerance-secs="store.preferences.timestampToleranceSecs"
            :confirm-before-delete="store.preferences.confirmBeforeDelete"
            :permanent-delete="store.preferences.permanentDelete"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @open-tab="(k, l, r, title) => openTab(k as SessionKind, l, r, title)"
            @save-session="(l, r) => openSaveSessionModal('folderSync', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('folderSync', opts)"
            @notify="notify"
            @status="(s) => (tab.statusText = s)"
          />

          <FolderMergeView
            v-else-if="tab.kind === 'folderMerge'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :base-path="tab.basePath"
            :output-path="tab.outputPath"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('folderMerge')"
            @update-paths="(l, r, b, o) => updateTabPaths(tab, l, r, b, o)"
            @open-tab="(k, l, r, title, b, o) => openTab(k as SessionKind, l, r, title, b, o)"
            @save-session="(l, r, b, o) => openSaveSessionModal('folderMerge', l, r, b, o)"
            @update-default-options="(opts) => handleUpdateViewDefaults('folderMerge', opts)"
            @notify="notify"
            @status="(s) => (tab.statusText = s)"
          />

          <TextCompareView
            v-else-if="tab.kind === 'textCompare' || tab.kind === 'textEdit'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :single-file-edit="tab.kind === 'textEdit'"
            :font-size="store.preferences.fontSize"
            :font-family="store.preferences.editorFontFamily"
            :tab-size="store.preferences.tabSize"
            :word-wrap="store.preferences.wordWrap"
            :show-line-numbers="store.preferences.showLineNumbers"
            :show-whitespace="store.preferences.showWhitespace"
            :initial-left-text="tab.initialLeftText"
            :initial-right-text="tab.initialRightText"
            :initial-left-label="tab.initialLeftLabel"
            :initial-right-label="tab.initialRightLabel"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults(tab.kind)"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @open-tab="(k, l, r, title) => openTab(k as SessionKind, l, r, title)"
            @save-session="(l, r) => openSaveSessionModal(tab.kind as SessionKind, l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults(tab.kind as SessionKind, opts)"
            @dirty-change="(d) => (tab.dirty = d)"
            @notify="notify"
            @status="(s) => (tab.statusText = s)"
          />

          <RegistryCompareView
            v-else-if="tab.kind === 'registryCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @save-session="(l, r) => openSaveSessionModal('registryCompare', l, r)"
            @notify="notify"
            @status="(s) => (tab.statusText = s)"
          />

          <TextMergeView
            v-else-if="tab.kind === 'textMerge'"
            :left-path="tab.leftPath"
            :base-path="tab.basePath || ''"
            :right-path="tab.rightPath"
            :output-path="tab.outputPath"
            :font-size="store.preferences.fontSize"
            :font-family="store.preferences.editorFontFamily"
            :tab-size="store.preferences.tabSize"
            :word-wrap="store.preferences.wordWrap"
            :show-line-numbers="store.preferences.showLineNumbers"
            :initial-left-text="tab.initialLeftText"
            :initial-base-text="tab.initialBaseText"
            :initial-right-text="tab.initialRightText"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('textMerge')"
            @update-paths="(l, r, b, o) => updateTabPaths(tab, l, r, b, o)"
            @open-tab="(k, l, r) => openTab(k as SessionKind, l, r)"
            @save-session="(l, r, b, o) => openSaveSessionModal('textMerge', l, r, b, o)"
            @update-default-options="(opts) => handleUpdateViewDefaults('textMerge', opts)"
            @dirty-change="(d) => (tab.dirty = d)"
            @notify="notify"
            @status="(s) => (tab.statusText = s)"
          />

          <PatchApplyView
            v-else-if="tab.kind === 'patchApply'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :font-size="store.preferences.fontSize"
            :font-family="store.preferences.editorFontFamily"
            :tab-size="store.preferences.tabSize"
            :word-wrap="store.preferences.wordWrap"
            :show-line-numbers="store.preferences.showLineNumbers"
            :initial-target-text="tab.initialLeftText"
            :initial-patch-text="tab.initialRightText"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('patchApply')"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @open-tab="(k, l, r) => openTab(k as SessionKind, l, r)"
            @save-session="(l, r) => openSaveSessionModal('patchApply', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('patchApply', opts)"
            @dirty-change="(d) => (tab.dirty = d)"
            @notify="notify"
            @status="(s) => (tab.statusText = s)"
          />

          <TableCompareView
            v-else-if="tab.kind === 'tableCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('tableCompare')"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @open-tab="(k, l, r) => openTab(k as SessionKind, l, r)"
            @save-session="(l, r) => openSaveSessionModal('tableCompare', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('tableCompare', opts)"
            @dirty-change="(d) => (tab.dirty = d)"
            @notify="notify"
            @status="(s) => (tab.statusText = s)"
          />

          <HexCompareView
            v-else-if="tab.kind === 'hexCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('hexCompare')"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @open-tab="(k, l, r) => openTab(k as SessionKind, l, r)"
            @save-session="(l, r) => openSaveSessionModal('hexCompare', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('hexCompare', opts)"
            @dirty-change="(d) => (tab.dirty = d)"
            @notify="notify"
            @status="(s) => (tab.statusText = s)"
          />

          <PictureCompareView
            v-else-if="tab.kind === 'pictureCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :active="tab.id === activeTabId || (isSplitViewRendered && tab.id === splitSecondaryTabId)"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('pictureCompare')"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @open-tab="(k, l, r) => openTab(k as SessionKind, l, r)"
            @save-session="(l, r) => openSaveSessionModal('pictureCompare', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('pictureCompare', opts)"
            @notify="notify"
            @status="(s) => (tab.statusText = s)"
          />

          <GitCompareView
            v-else-if="tab.kind === 'gitCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('gitCompare')"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @open-tab="(k, l, r, title) => openTab(k, l, r, title)"
            @open-merge-conflict="handleOpenMergeConflict"
            @save-session="(l, r) => openSaveSessionModal('gitCompare', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('gitCompare', opts)"
            @dirty-change="(d) => (tab.dirty = d)"
            @notify="notify"
            @status="(s) => (tab.statusText = s)"
          />
        </div>
      </template>
      <div
        v-if="isSplitViewRendered"
        class="wb-split-resizer"
        role="separator"
        aria-orientation="vertical"
        :aria-label="tr('拖动调整分屏比例', 'Drag to resize split panes')"
        :title="tr('拖动调整分屏比例（双击恢复 50/50）', 'Drag to resize split panes (double-click to reset 50/50)')"
        @pointerdown="startSplitResize"
        @dblclick="splitRatio = 50"
      />
    </main>

    <!-- Bottom Precision Status Bar -->
    <footer class="wb-statusbar">
      <div style="display: flex; align-items: center; gap: 10px; overflow: hidden; min-width: 0">
        <span style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap">{{ activeStatusText }}</span>
      </div>
      <div style="display: flex; align-items: center; gap: 6px; flex-shrink: 0">
        <button
          type="button"
          class="wb-status-pill wb-status-pill-optional"
          :title="`${t('topbarThemeTitle')} · ${themeDisplayName}`"
          @click="cycleTheme"
        >
          <Icon :name="themeIconName" :size="11" /> {{ themeDisplayName }}
        </button>
        <button
          type="button"
          class="wb-status-pill wb-status-pill-optional"
          :title="t('topbarLocaleTitle')"
          @click="toggleLocale"
        >
          {{ localeNativeName(activeLocale) }}
        </button>
        <button
          type="button"
          class="wb-status-pill wb-status-pill-optional"
          :title="t('shortcuts')"
          @click="activeModal = 'shortcuts'"
        >
          {{ t('shortcutsShort') }}
        </button>
        <button
          v-if="!isMacAppStore"
          type="button"
          class="wb-status-pill"
          :title="t('licenseCardTitle')"
          @click="activeModal = 'about'"
        >
          {{
            licenseStatus?.state === 'active'
              ? `${t('licenseStatusBarPro')} · ${licenseStatus.licensee}`
              : licenseStatus?.state === 'revoked'
                ? t('licenseRevokedTag')
                : licenseStatus?.state === 'expired'
                  ? t('licenseStatusBarExpired')
                  : t('licenseStatusBarUnlicensed')
          }}
        </button>
        <button
          type="button"
          class="wb-status-pill"
          @click="activeModal = 'about'"
        >
          {{ isHarmony ? t('privacyAndTerms') : t('helpAndCompliance') }}
        </button>
        <span style="padding: 0 4px">{{ sessionKindLabel(activeTab.kind) }}</span>
        <span style="padding: 0 2px">v{{ appInfo?.version || FALLBACK_VERSION }}</span>
        <span style="padding: 0 2px">{{ platformLabel }}</span>
      </div>
    </footer>

    <!-- Expanded Ctrl+K Command Palette (instant fuzzy filtering across v1.11–v1.13 power workflows, tabs & sessions) -->
    <div
      v-if="activeModal === 'palette'"
      class="modal-backdrop"
      @mousedown.self="activeModal = null"
    >
      <div
        class="modal-card wb-palette-card"
        role="dialog"
        aria-modal="true"
        :aria-label="t('commandPalette')"
        data-testid="command-palette-modal"
      >
        <div class="modal-header">
          <span class="wb-palette-head-title">
            <Icon name="search" :size="15" />
            <span>{{ t('commandPalette') }} (Ctrl+K)</span>
          </span>
          <button
            type="button"
            class="btn ghost sm"
            :title="t('close')"
            :aria-label="t('close')"
            @click="activeModal = null"
          >
            <Icon name="close" :size="14" />
          </button>
        </div>
        <div class="modal-body wb-palette-body">
          <input
            ref="paletteInputRef"
            v-model="paletteQuery"
            class="input wb-palette-input"
            data-testid="input-command-palette"
            :placeholder="tr('模糊搜索命令、工作流、已打开标签或会话路径…', 'Fuzzy search commands, workflows, open tabs, or sessions…')"
            :aria-label="t('commandPalette')"
            @keydown="handlePaletteKeydown"
          />
          <div ref="cmdListRef" class="cmd-list" role="listbox">
            <button
              v-for="(c, idx) in filteredPaletteEntries"
              :key="c.key"
              type="button"
              class="cmd-item"
              :class="{ selected: idx === activeCmdIndex }"
              :data-cmd-id="c.kind === 'command' ? c.id : undefined"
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
            <div v-if="filteredPaletteEntries.length === 0" class="cmd-empty">{{ t('cmdNoMatches') }}</div>
          </div>
        </div>
      </div>
    </div>

    <!-- Compare Two Open Tabs Native Modal Dialog (supports light dismiss & Esc) -->
    <dialog
      v-if="compareTwoTabsOpen"
      ref="compareTabsDialogRef"
      class="modal-card wb-native-dialog wb-compare-tabs-dialog"
      data-testid="compare-two-tabs-modal"
      v-bind="DIALOG_LIGHT_DISMISS_ATTRS"
      aria-labelledby="compare-two-tabs-title"
      @close="onCompareTabsDialogClose"
      @pointerdown="onCompareTabsPointerDown"
      @pointerup="onCompareTabsPointerUp"
    >
      <div class="modal-header">
        <h1 id="compare-two-tabs-title" class="wb-dialog-heading">
          <Icon name="swap" :size="15" />
          <span>{{ tr('对比两个已打开标签', 'Compare Two Open Tabs') }}</span>
        </h1>
        <button
          type="button"
          class="btn ghost sm"
          :title="t('close')"
          :aria-label="t('close')"
          @click="closeCompareTwoTabsModal"
        >
          <Icon name="close" :size="14" />
        </button>
      </div>
      <form class="modal-body wb-ct-body" @submit.prevent="launchCompareTwoTabs">
        <div v-if="nonHomeTabs.length < 2" class="wb-ct-empty-notice">
          <Icon name="textCompare" :size="18" />
          <span>
            {{
              tr(
                '当前打开的会话标签页少于 2 个。请先打开至少两个文件或文件夹标签页，再使用此功能直接交叉对比。',
                'Fewer than 2 session tabs are currently open. Open at least two file or folder tabs to compare them directly.',
              )
            }}
          </span>
        </div>

        <template v-else>
          <p class="wb-ct-hint">
            {{
              tr(
                '从当前已打开的标签页中分别指定左侧与右侧目标，自动提取其主路径或草稿文本并打开全新对比会话。',
                'Choose two currently open tabs to extract their primary paths or inline scratchpad text into a fresh comparison session.',
              )
            }}
          </p>

          <div class="wb-ct-picker-card">
            <div class="wb-ct-label-row">
              <label class="wb-ct-label" for="wb-compare-tab-a">
                <span class="side-pill left">A</span>
                <span>{{ tr('左侧标签', 'Tab A (Left)') }}</span>
              </label>
              <div v-if="compareTabASource?.hasAlternateRight" class="wb-ct-side-switch">
                <button
                  type="button"
                  class="btn ghost sm"
                  :class="{ active: compareTabASide === 'primary' }"
                  @click="compareTabASide = 'primary'"
                >
                  {{ tr('取左侧', 'Left') }}
                </button>
                <button
                  type="button"
                  class="btn ghost sm"
                  :class="{ active: compareTabASide === 'right' }"
                  @click="compareTabASide = 'right'"
                >
                  {{ tr('取右侧', 'Right') }}
                </button>
              </div>
            </div>
            <select
              id="wb-compare-tab-a"
              ref="compareTabASelectRef"
              v-model="compareTabAId"
              class="select wb-ct-select"
              data-testid="select-compare-tab-a"
              autofocus
            >
              <option v-for="tb in nonHomeTabs" :key="tb.id" :value="tb.id">
                [{{ sessionKindLabel(tb.kind) }}] {{ tb.title || sessionKindLabel(tb.kind) }}
              </option>
            </select>
            <div class="wb-ct-preview mono" :title="describeTabCompareSource(compareTabASource)">
              {{ describeTabCompareSource(compareTabASource) }}
            </div>
          </div>

          <div class="wb-ct-mid-bar">
            <button
              type="button"
              class="btn sm"
              data-testid="btn-compare-tabs-swap"
              :title="tr('互换标签 A 与标签 B', 'Swap Tab A and Tab B')"
              @click="swapCompareTwoTabsSelection"
            >
              <Icon name="swap" :size="12" />
              <span>{{ tr('互换左右', 'Swap Sides') }}</span>
            </button>
            <span class="stat-pill blue" data-testid="compare-tabs-target-kind">
              <Icon :name="compareTwoTabsTargetKind" :size="12" />
              <span>
                {{
                  compareTwoTabsTargetKind === 'folderCompare'
                    ? tr('将打开：文件夹对比', 'Mode: Folder Compare')
                    : tr('将打开：文本对比', 'Mode: Text Compare')
                }}
              </span>
            </span>
          </div>

          <div class="wb-ct-picker-card">
            <div class="wb-ct-label-row">
              <label class="wb-ct-label" for="wb-compare-tab-b">
                <span class="side-pill right">B</span>
                <span>{{ tr('右侧标签', 'Tab B (Right)') }}</span>
              </label>
              <div v-if="compareTabBSource?.hasAlternateRight" class="wb-ct-side-switch">
                <button
                  type="button"
                  class="btn ghost sm"
                  :class="{ active: compareTabBSide === 'primary' }"
                  @click="compareTabBSide = 'primary'"
                >
                  {{ tr('取左侧', 'Left') }}
                </button>
                <button
                  type="button"
                  class="btn ghost sm"
                  :class="{ active: compareTabBSide === 'right' }"
                  @click="compareTabBSide = 'right'"
                >
                  {{ tr('取右侧', 'Right') }}
                </button>
              </div>
            </div>
            <select
              id="wb-compare-tab-b"
              v-model="compareTabBId"
              class="select wb-ct-select"
              data-testid="select-compare-tab-b"
            >
              <option v-for="tb in nonHomeTabs" :key="tb.id" :value="tb.id">
                [{{ sessionKindLabel(tb.kind) }}] {{ tb.title || sessionKindLabel(tb.kind) }}
              </option>
            </select>
            <div class="wb-ct-preview mono" :title="describeTabCompareSource(compareTabBSource)">
              {{ describeTabCompareSource(compareTabBSource) }}
            </div>
          </div>

          <div v-if="compareTwoTabsSameSelection" class="wb-ct-warn">
            {{ tr('提示：两侧当前指向同一标签的同一侧目标。', 'Note: Both sides currently point to the same tab source.') }}
          </div>
        </template>

        <div class="modal-footer wb-ct-footer">
          <button type="button" class="btn" @click="closeCompareTwoTabsModal">
            {{ t('cancel') }}
          </button>
          <button
            type="button"
            class="btn primary"
            data-testid="btn-compare-tabs-confirm"
            :disabled="nonHomeTabs.length < 2 || !compareTabASource || !compareTabBSource"
            @click="launchCompareTwoTabs"
          >
            <Icon :name="compareTwoTabsTargetKind" :size="13" />
            <span>{{ tr('立即发起对比', 'Compare Now') }}</span>
          </button>
        </div>
      </form>
    </dialog>

    <!-- Modals (lazy-mounted only when opened to minimize cold-boot memory & parse cost) -->
    <Modals
      v-if="activeModal !== null && activeModal !== 'palette'"
      :modal="activeModal"
      :preferences="store.preferences"
      :app-info="appInfo"
      :save-draft="saveDraft"
      :sessions="store.sessions"
      :recents="store.recents"
      :checking-updates="checkingUpdates"
      :shell-menu-status="shellMenuStatus"
      :shell-menu-busy="shellMenuBusy"
      :license-status="licenseStatus"
      :enterprise-policy="enterprisePolicy"
      :floating-seat-lease="floatingSeatLease"
      @close="activeModal = null"
      @open-about="activeModal = 'about'"
      @run-command="handleCommand"
      @open-saved="openSavedSession"
      @open-recent="openRecentSession"
      @save-session-confirm="handleSaveSessionConfirm"
      @save-preferences="(p) => updatePrefs(p)"
      @reset-view-defaults="handleResetViewDefaults"
      @check-updates="runUpdateCheck(true)"
      @export-diagnostics="handleExportDiagnostics"
      @toggle-shell-menu="toggleShellMenuIntegration"
      @open-compare="handleOpenDuplicateCompare"
      @license-updated="(st) => (licenseStatus = st)"
      @seat-lease-updated="(st) => (floatingSeatLease = st)"
      @open-checkout="activeModal = null; if (isMacAppStore || isHarmony || !enterprisePolicy?.disableUpdateChecks) checkoutModalOpen = true"
      @store-updated="(next) => (store = next)"
      @notify="notify"
    />

    <!-- Branded ClearDiff Confirm / Prompt / Alert Dialog Host -->
    <AppDialogHost />

    <AccountFeedbackModal
      v-if="!isHarmony && feedbackOpen"
      :open="feedbackOpen"
      :app-version="appInfo?.version || FALLBACK_VERSION"
      :platform="platformLabel"
      :is-mac-app-store="isMacAppStore"
      @close="feedbackOpen = false"
      @unread-change="(n) => (feedbackUnread = n)"
      @notify="(msg, lvl) => notify(msg, lvl || 'info')"
    />

    <RemoteConnectModal
      v-if="!isHarmony && remoteModalOpen"
      :open="remoteModalOpen"
      @close="remoteModalOpen = false"
      @open-remote-compare="(l, r) => openTab('folderCompare', l, r)"
      @notify="(msg, lvl) => notify(msg, lvl || 'info')"
    />

    <LicenseCheckoutModal
      v-if="checkoutModalOpen && (isMacAppStore || isHarmony || !enterprisePolicy?.disableUpdateChecks)"
      :open="checkoutModalOpen"
      :distribution-channel="appInfo?.distributionChannel"
      @close="checkoutModalOpen = false"
      @activated="(st) => (licenseStatus = st)"
      @notify="(msg, lvl) => notify(msg, lvl || 'info')"
    />

    <!-- Split Left/Right OS & Web File Drag-and-Drop Overlay -->
    <DropZoneOverlay
      :visible="isDragHovering"
      :mode="dropOverlayMode"
      :hover-side="dragHoverSide"
      :item-names="dragItemNames"
      :item-count="dragItemCount"
      :active-tab-label="activeTabDropLabel"
      :current-left-name="activeLeftDisplayName"
      :current-right-name="activeRightDisplayName"
      :is-git-active="activeTab.kind === 'gitCompare'"
    />

    <!-- Toast Notifications -->
    <div class="toast-stack">
      <div v-for="toast in toasts" :key="toast.id" class="toast-item" :class="toast.level">
        <span>{{ toast.msg }}</span>
        <button
          v-if="toast.action"
          type="button"
          class="toast-action-btn"
          @click="toast.action.onClick(); dismissToast(toast.id)"
        >
          {{ toast.action.label }}
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.wb-tab-detach {
  width: 16px;
  height: 16px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  border-radius: 4px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  padding: 0;
  opacity: 0;
  transition: opacity 0.12s ease, background 0.12s ease, color 0.12s ease;
}
.wb-tab.active .wb-tab-detach,
.wb-tab:hover .wb-tab-detach,
.wb-tab:focus-within .wb-tab-detach {
  opacity: 0.85;
}
.wb-tab-detach:hover:not(:disabled) {
  opacity: 1;
  background: var(--accent-soft);
  color: var(--accent-text);
}
.wb-tab-detach:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
.wb-tab.split-secondary {
  border-color: color-mix(in srgb, var(--diff-green) 48%, var(--border));
  box-shadow: inset 0 2px 0 var(--diff-green);
}
.wb-tab-split-tag {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 15px;
  height: 15px;
  padding: 0 3px;
  border-radius: 4px;
  background: var(--diff-green-bg);
  color: var(--diff-green);
  font-size: 10px;
  font-weight: 700;
  line-height: 1;
  flex-shrink: 0;
}
.wb-split-toggle-btn,
.wb-compare-tabs-btn {
  flex-shrink: 0;
}
.wb-palette-card {
  width: 620px;
}
.wb-palette-head-title {
  display: inline-flex;
  align-items: center;
  gap: 7px;
}
.wb-palette-body {
  padding: 12px;
}
.wb-palette-input {
  width: 100%;
  height: 32px;
  margin-bottom: 10px;
}
.cmd-list {
  display: flex;
  flex-direction: column;
  gap: 3px;
  max-height: 380px;
  overflow-y: auto;
}
.cmd-item {
  display: flex;
  align-items: center;
  gap: 9px;
  padding: 7px 10px;
  border: none;
  background: transparent;
  color: var(--text-primary);
  border-radius: 6px;
  text-align: start;
  cursor: pointer;
  font-family: inherit;
  font-size: 12.5px;
}
.cmd-item:hover,
.cmd-item.selected {
  background: var(--accent-soft);
  color: var(--accent-text);
}
.cmd-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.cmd-title {
  font-weight: 500;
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
  font-size: 10.5px;
  font-weight: 600;
  background: var(--bg-elevated);
  border: 1px solid var(--border);
  color: var(--text-secondary);
  white-space: nowrap;
}
.cmd-badge.saved,
.cmd-badge.openTab {
  color: var(--accent-text);
  border-color: var(--accent);
  background: var(--accent-soft);
}
.cmd-kbd {
  margin-inline-start: auto;
  padding: 2px 6px;
  border-radius: 4px;
  background: var(--bg-elevated);
  border: 1px solid var(--border);
  font-family: var(--font-mono);
  font-size: 11px;
  opacity: 0.82;
  flex-shrink: 0;
}
.cmd-empty {
  padding: 18px 8px;
  text-align: center;
  font-size: 12px;
  color: var(--text-muted);
}
dialog.wb-native-dialog:not([open]) {
  display: none;
}
dialog.wb-native-dialog[open] {
  display: flex;
  padding: 0;
  margin: auto;
  color: var(--text-primary);
}
dialog.wb-native-dialog:modal {
  overscroll-behavior: contain;
}
dialog.wb-native-dialog::backdrop {
  background: rgba(15, 23, 42, 0.36);
  backdrop-filter: blur(3px);
  overflow: hidden;
  overscroll-behavior: contain;
}
:global(:root[data-theme='dark']) dialog.wb-native-dialog::backdrop {
  background: rgba(0, 0, 0, 0.56);
}
.wb-compare-tabs-dialog {
  width: 540px;
}
.wb-dialog-heading {
  margin: 0;
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: 14px;
  font-weight: 600;
  line-height: 1.3;
}
.wb-ct-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.wb-ct-hint {
  margin: 0;
  font-size: 12px;
  color: var(--text-secondary);
  line-height: 1.5;
}
.wb-ct-empty-notice {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 12px;
  border-radius: 8px;
  background: var(--bg-surface);
  border: 1px solid var(--border);
  color: var(--text-secondary);
  font-size: 12.2px;
  line-height: 1.55;
}
.wb-ct-picker-card {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 10px 12px;
  border-radius: 8px;
  background: var(--bg-surface);
  border: 1px solid var(--border);
}
.wb-ct-label-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.wb-ct-label {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
}
.wb-ct-side-switch {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.wb-ct-select {
  width: 100%;
  height: 30px;
  font-size: 12px;
}
.wb-ct-preview {
  font-size: 11px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.wb-ct-mid-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.wb-ct-warn {
  padding: 6px 10px;
  border-radius: 6px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  font-size: 11.5px;
}
.wb-ct-footer {
  margin: 4px -16px -16px;
}
.wb-split-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 4px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
  min-width: 0;
  flex-wrap: wrap;
}
.wb-split-bar-pane,
.wb-split-bar-controls {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.wb-split-bar-pane {
  flex: 1 1 200px;
}
.wb-split-bar-controls {
  flex: 0 1 auto;
  flex-wrap: wrap;
}
.wb-split-badge {
  display: inline-flex;
  align-items: center;
  padding: 1px 6px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
  flex-shrink: 0;
}
.wb-split-badge.primary {
  background: var(--accent-soft);
  color: var(--accent-text);
}
.wb-split-badge.secondary {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.wb-split-tab-name {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.wb-split-select {
  height: 23px;
  max-width: 240px;
  min-width: 120px;
  font-size: 11.5px;
  padding: 0 8px;
}
.wb-stage-pane {
  height: 100%;
  display: flex;
  flex-direction: column;
  min-height: 0;
  min-width: 0;
  flex: 1;
  overflow: hidden;
}
.wb-main.is-split-workbench {
  display: grid;
  grid-template-columns: minmax(320px, var(--wb-split-left, 50fr)) 5px minmax(320px, var(--wb-split-right, 50fr));
  grid-template-rows: minmax(0, 1fr);
  overflow: hidden;
}
.wb-pane-primary {
  grid-column: 1;
  grid-row: 1;
}
.wb-pane-secondary {
  grid-column: 3;
  grid-row: 1;
}
.wb-split-resizer {
  grid-column: 2;
  grid-row: 1;
  cursor: col-resize;
  background: var(--border);
  position: relative;
  transition: background 0.12s ease;
}
.wb-split-resizer:hover {
  background: var(--accent);
}
@media (max-width: 959px) {
  .wb-main.is-split-workbench {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr) 2px minmax(0, 1fr);
  }
  .wb-pane-primary {
    grid-column: 1;
    grid-row: 1;
  }
  .wb-split-resizer {
    grid-column: 1;
    grid-row: 2;
    cursor: default;
    pointer-events: none;
  }
  .wb-pane-secondary {
    grid-column: 1;
    grid-row: 3;
  }
  .wb-split-select {
    max-width: 180px;
  }
}
</style>
