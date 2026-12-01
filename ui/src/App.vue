<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import Icon from './components/Icon.vue';
import HomeView from './components/HomeView.vue';
import FolderCompareView from './components/FolderCompareView.vue';
import FolderSyncView from './components/FolderSyncView.vue';
import FolderMergeView from './components/FolderMergeView.vue';
import TextCompareView from './components/TextCompareView.vue';
import TextMergeView from './components/TextMergeView.vue';
import PatchApplyView from './components/PatchApplyView.vue';
import TableCompareView from './components/TableCompareView.vue';
import HexCompareView from './components/HexCompareView.vue';
import PictureCompareView from './components/PictureCompareView.vue';
import GitCompareView, { type GitMergeConflictPayload } from './components/GitCompareView.vue';
import DropZoneOverlay, { type DropOverlayMode, type DropSide } from './components/DropZoneOverlay.vue';
import Modals, { type ActiveModal } from './components/Modals.vue';
import AppDialogHost from './components/AppDialogHost.vue';
import { activeLocale, t } from './i18n';
import {
  deleteSession,
  detectSessionKind,
  ensureDemoWorkspace,
  exportUnifiedPatch,
  getAppInfo,
  getCliLaunchArgs,
  getShellIntegrationStatus,
  inspectGitRepo,
  isTauriRuntime,
  loadSessionStore,
  openExternalUrl,
  readClipboardText,
  readTextFile,
  recordRecent,
  registerShellIntegration,
  savePreferences,
  unregisterShellIntegration,
  upsertSession,
  watchActivePaths,
} from './api/ipc';
import { checkForUpdates, GITHUB_RELEASES_PAGE, type UpdateCheckResult } from './api/updater';
import type {
  AppInfoDto,
  AppPreferences,
  CliLaunchArgs,
  RecentComparison,
  SavedSession,
  SessionKind,
  SessionStoreData,
  ShellMenuStatus,
  WorkbenchTab,
} from './api/types';
import { basename } from './utils/format';

const FALLBACK_VERSION = '1.0.4';

const appInfo = ref<AppInfoDto | null>(null);
const store = ref<SessionStoreData>({
  sessions: [],
  recents: [],
  preferences: {
    locale: 'zh-CN',
    theme: 'light',
    fontSize: 13,
    tabSize: 4,
    showLineNumbers: true,
    showWhitespace: false,
    wordWrap: false,
    confirmBeforeDelete: true,
    timestampToleranceSecs: 2,
    editorFontFamily: '',
    checkUpdates: true,
    autoRefresh: true,
    viewDefaults: {},
    skippedUpdateVersion: '',
    permanentDelete: false,
  },
  folderFilterPresets: [],
});

const tabs = ref<WorkbenchTab[]>([
  { id: 'home', title: '', kind: 'home', leftPath: '', rightPath: '' },
]);
const activeTabId = ref('home');
const statusText = ref('');
const activeModal = ref<ActiveModal>(null);
const saveDraft = ref<{ kind: SessionKind; leftPath: string; rightPath: string; basePath?: string }>({
  kind: 'textCompare',
  leftPath: '',
  rightPath: '',
});

const updateBanner = ref<UpdateCheckResult | null>(null);
const checkingUpdates = ref(false);
const shellMenuStatus = ref<ShellMenuStatus | null>(null);
const shellMenuBusy = ref(false);
let startupUpdateTimer: number | null = null;

const toasts = ref<Array<{ id: number; msg: string; level: 'info' | 'success' | 'error' }>>([]);
let toastSeq = 1;

// Split Drag-and-Drop Overlay State (Tauri v2 Native + HTML5 Web/HarmonyOS Fallback)
const isDragHovering = ref(false);
const dragHoverSide = ref<DropSide | null>(null);
const dragPaths = ref<string[]>([]);
const dragItemCount = ref(0);
let unlistenDragDrop: (() => void) | null = null;
let unlistenExternalChange: (() => void) | null = null;
let unlistenOpenCompare: (() => void) | null = null;
let unlistenShellNotice: (() => void) | null = null;
let isUnmounted = false;
let htmlDragDepth = 0;
let lastDropSig = '';
let lastDropAt = 0;

function notify(msg: string, level: 'info' | 'success' | 'error' = 'info') {
  const id = toastSeq++;
  toasts.value.push({ id, msg, level });
  window.setTimeout(() => {
    toasts.value = toasts.value.filter((x) => x.id !== id);
  }, 3600);
}

const activeTab = computed(() => tabs.value.find((tab) => tab.id === activeTabId.value) ?? tabs.value[0]);

const dropOverlayMode = computed<DropOverlayMode>(() => {
  if (dragItemCount.value >= 3) return 'merge';
  if (dragItemCount.value === 2) return 'dual';
  return 'split';
});

const dragItemNames = computed(() => dragPaths.value.map((p) => basename(p) || p));

const activeTabDropLabel = computed(() => {
  const cur = activeTab.value;
  const isEn = activeLocale.value === 'en-US';
  if (!cur || cur.kind === 'home') {
    return isEn ? 'Home · Auto-detect compare mode' : '主页 · 自动识别对比类型';
  }
  return t(cur.kind);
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

function applyPreferencesToDom(prefs: AppPreferences) {
  const root = document.documentElement;
  root.setAttribute('data-theme', prefs.theme || 'light');
  activeLocale.value = prefs.locale === 'en-US' ? 'en-US' : 'zh-CN';
  const customFont = (prefs.editorFontFamily ?? '').trim();
  if (customFont) {
    root.style.setProperty('--font-mono', customFont);
  } else {
    root.style.removeProperty('--font-mono');
  }
  root.style.setProperty('--editor-font-size', `${prefs.fontSize || 13}px`);
  root.style.setProperty('--editor-tab-size', String(prefs.tabSize || 4));
}

function getViewDefaults(kind: SessionKind): Record<string, unknown> {
  const map = store.value.preferences.viewDefaults;
  if (map && typeof map === 'object' && !Array.isArray(map)) {
    const entry = map[kind];
    if (entry && typeof entry === 'object' && !Array.isArray(entry)) {
      return entry;
    }
  }
  return {};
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
  if (kind === 'gitCompare') {
    if (leftName && rightPath) return `${leftName} (${rightPath})`;
    if (leftName) return `Git: ${leftName}`;
    return t(kind);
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
  return t(kind);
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
  },
) {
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
  if (leftPath && rightPath) {
    void recordRecent(kind, leftPath, rightPath, basePath).then((s) => {
      store.value = s;
    });
  }
}

function closeTab(id: string) {
  if (id === 'home') return;
  const idx = tabs.value.findIndex((x) => x.id === id);
  if (idx < 0) return;
  tabs.value.splice(idx, 1);
  if (activeTabId.value === id) {
    activeTabId.value = tabs.value[Math.max(0, idx - 1)]?.id ?? 'home';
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
    if (left && right) {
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
  const isEn = activeLocale.value === 'en-US';
  openTab('textCompare', '', '', t('clipboardCompare'), undefined, undefined, {
    initialLeftText: clipText,
    initialRightText: '',
    initialLeftLabel: isEn ? 'Clipboard (Left)' : '剪贴板内容 (左)',
    initialRightLabel: isEn ? 'Paste Target (Right)' : '粘贴目标文本 (右)',
  });
  notify(
    clipText
      ? isEn
        ? 'Loaded clipboard text into Left pane — paste target text on the Right to compare'
        : '已将剪贴板内容载入左侧，可在右侧粘贴目标文本立即对比'
      : isEn
        ? 'Opened Clipboard Quick Compare scratchpad — paste or type on both sides'
        : '已打开剪贴板快速对比工作区，可直接粘贴或编辑两侧文本',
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
      openTab(
        'folderMerge',
        demo.folderLeft,
        demo.folderRight,
        `${prefix}${t('folderMerge')}`,
        demo.folderLeft,
      );
    } else if (kind === 'textCompare') {
      openTab('textCompare', demo.textLeft, demo.textRight, `${prefix}service.ts`);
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

function openSaveSessionModal(kind: SessionKind, leftPath: string, rightPath: string, basePath?: string) {
  saveDraft.value = { kind, leftPath, rightPath, basePath };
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
    outputPath: null,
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
  await deleteSession(id);
  store.value = await loadSessionStore();
  notify(t('toastSessionDeleted'), 'info');
}

function openSavedSession(s: SavedSession) {
  openTab(s.kind, s.leftPath, s.rightPath, s.name, s.basePath ?? undefined, s.outputPath ?? undefined);
}

function openRecentSession(r: RecentComparison) {
  openTab(r.kind, r.leftPath, r.rightPath, undefined, r.basePath ?? undefined);
}

async function updatePrefs(next: AppPreferences, silent = false) {
  store.value.preferences = await savePreferences(next);
  applyPreferencesToDom(store.value.preferences);
  if (!silent) {
    notify(t('toastPrefsSaved'), 'success');
  }
}

function cycleTheme() {
  const order: Array<AppPreferences['theme']> = ['light', 'dark', 'eyecare'];
  const idx = order.indexOf(store.value.preferences.theme);
  const nextTheme = order[(idx + 1) % order.length];
  void updatePrefs({ ...store.value.preferences, theme: nextTheme });
}

function toggleLocale() {
  const nextLocale = store.value.preferences.locale === 'zh-CN' ? 'en-US' : 'zh-CN';
  void updatePrefs({ ...store.value.preferences, locale: nextLocale });
}

async function runUpdateCheck(manual: boolean) {
  if (checkingUpdates.value) return;
  checkingUpdates.value = true;
  try {
    const currentVer = appInfo.value?.version || FALLBACK_VERSION;
    const res = await checkForUpdates(currentVer);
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
    }
  } finally {
    checkingUpdates.value = false;
  }
}

async function handleOpenReleaseNotes() {
  const url = updateBanner.value?.releaseUrl || GITHUB_RELEASES_PAGE;
  try {
    await openExternalUrl(url);
  } catch (err) {
    notify(String(err), 'error');
  }
}

async function handleSkipUpdateVersion() {
  if (!updateBanner.value) return;
  const ver = updateBanner.value.latestVersion;
  updateBanner.value = null;
  await updatePrefs({ ...store.value.preferences, skippedUpdateVersion: ver }, true);
}

function handleCommand(cmdId: string) {
  if (cmdId.startsWith('new:')) {
    openTab(cmdId.slice(4) as SessionKind);
  } else if (cmdId.startsWith('demo:')) {
    void launchDemo(cmdId.slice(5) as SessionKind);
  } else if (cmdId === 'action:clipboardCompare') {
    void launchClipboardCompare();
  } else if (cmdId === 'action:checkUpdates') {
    void runUpdateCheck(true);
  } else if (cmdId === 'modal:duplicates') {
    activeModal.value = 'duplicates';
  } else if (cmdId === 'modal:preferences') {
    activeModal.value = 'preferences';
  } else if (cmdId === 'modal:shortcuts') {
    activeModal.value = 'shortcuts';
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
  if (tabKind === 'textCompare' || tabKind === 'textMerge' || tabKind === 'patchApply') {
    return (
      detectedKind === 'textCompare' ||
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

  const isEn = activeLocale.value === 'en-US';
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
          isEn
            ? `Switched to existing ${t(targetKind)}: ${basename(leftP)} / ${basename(baseP)} / ${basename(rightP)}`
            : `已切换到已有「${t(targetKind)}」标签: ${basename(leftP)} / ${basename(baseP)} / ${basename(rightP)}`,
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
        isEn
          ? `Opened ${t(targetKind)}: ${basename(leftP)} / ${basename(baseP)} / ${basename(rightP)}`
          : `已开启「${t(targetKind)}」: 左 ${basename(leftP)} / 基准 ${basename(baseP)} / 右 ${basename(rightP)}`,
        'success',
      );
      return;
    }

    // 2 items: instant L ⇄ R compare (reuse blank matching tab or deduplicate identical tab)
    if (cleanPaths.length === 2) {
      const [p0, p1] = cleanPaths;
      const isSecondPatch = /\.(patch|diff)$/i.test(p1) && !/\.(patch|diff)$/i.test(p0);
      const kind: SessionKind = isSecondPatch ? 'patchApply' : await detectSessionKind(p0, p1);
      const existing = tabs.value.find(
        (tab) => tab.kind === kind && tab.leftPath === p0 && tab.rightPath === p1,
      );
      if (existing) {
        activeTabId.value = existing.id;
        notify(
          isEn
            ? `Switched to existing compare tab: ${basename(p0)} ⇄ ${basename(p1)}`
            : `已切换到已有对比标签: ${basename(p0)} ⇄ ${basename(p1)}`,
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
        isEn
          ? `Auto-detected "${t(kind)}" and comparing ${basename(p0)} ⇄ ${basename(p1)}`
          : `已自动识别「${t(kind)}」并开始对比: ${basename(p0)} ⇄ ${basename(p1)}`,
        'success',
      );
      return;
    }

    // 1 item dropped onto chosen Left or Right half
    const single = cleanPaths[0];
    const detectedKind: SessionKind = /\.(patch|diff)$/i.test(single)
      ? 'patchApply'
      : await detectSessionKind(single, single);
    const sideLabelZh = side === 'left' ? '左侧' : '右侧';
    const sideLabelEn = side === 'left' ? 'Left' : 'Right';

    // Active tab is Git Compare and a folder was dropped -> update repo root
    if (cur && cur.kind === 'gitCompare' && detectedKind === 'folderCompare') {
      try {
        const info = await inspectGitRepo(single);
        updateTabPaths(cur, info.repoRoot, cur.rightPath);
        notify(
          isEn
            ? `Switched Git repo: ${basename(info.repoRoot)} (${info.currentBranch})`
            : `已切换 Git 仓库: ${basename(info.repoRoot)} (${info.currentBranch})`,
          'success',
        );
        return;
      } catch {
        // Not a valid Git repo -> fall through to open Folder Compare on chosen side
      }
    }

    // Compatible open compare tab -> populate chosen side immediately without creating duplicate tabs
    if (cur && isItemCompatibleWithTab(cur.kind, detectedKind)) {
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
          ? isEn
            ? `Placed "${basename(single)}" on ${sideLabelEn} — comparing now`
            : `已放入${sideLabelZh}「${basename(single)}」并立即开始对比`
          : isEn
            ? `Placed "${basename(single)}" on ${sideLabelEn} — drop another item on the ${side === 'left' ? 'Right' : 'Left'} to compare`
            : `已放入${sideLabelZh}「${basename(single)}」，请再拖入${side === 'left' ? '右侧' : '左侧'}项目开始对比`,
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
      isEn
        ? `Opened "${t(detectedKind)}" with "${basename(single)}" on ${sideLabelEn}`
        : `已自动识别「${t(detectedKind)}」并放入${sideLabelZh}「${basename(single)}」，再拖入${side === 'left' ? '右侧' : '左侧'}即可对比`,
      'info',
    );
  } catch (err) {
    notify(String(err), 'error');
  }
}

function readBrowserFileAsText(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === 'string' ? reader.result : '');
    reader.onerror = () => reject(reader.error ?? new Error(`Failed to read ${file.name}`));
    reader.readAsText(file);
  });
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

  const isEn = activeLocale.value === 'en-US';
  const cur = activeTab.value;

  try {
    if (files.length >= 2) {
      const [leftFile, rightFile] = files;
      const [leftContent, rightContent] = await Promise.all([
        readBrowserFileAsText(leftFile),
        readBrowserFileAsText(rightFile),
      ]);
      if (cur && cur.kind === 'textCompare' && isTabEmpty(cur)) {
        cur.leftPath = '';
        cur.rightPath = '';
        cur.initialLeftText = leftContent;
        cur.initialRightText = rightContent;
        cur.initialLeftLabel = leftFile.name;
        cur.initialRightLabel = rightFile.name;
        cur.title = `${leftFile.name} ⇄ ${rightFile.name}`;
      } else {
        openTab('textCompare', '', '', `${leftFile.name} ⇄ ${rightFile.name}`, undefined, undefined, {
          initialLeftText: leftContent,
          initialRightText: rightContent,
          initialLeftLabel: leftFile.name,
          initialRightLabel: rightFile.name,
        });
      }
      notify(
        isEn
          ? `Loaded ${leftFile.name} ⇄ ${rightFile.name} for comparison`
          : `已载入 ${leftFile.name} ⇄ ${rightFile.name} 并立即对比`,
        'success',
      );
      return;
    }

    const file = files[0];
    const content = await readBrowserFileAsText(file);
    const sideLabelZh = side === 'left' ? '左侧' : '右侧';
    const sideLabelEn = side === 'left' ? 'Left' : 'Right';

    if (cur && cur.kind === 'textCompare') {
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
          ? isEn
            ? `Loaded "${file.name}" into ${sideLabelEn} — comparing now`
            : `已放入${sideLabelZh}「${file.name}」并立即对比`
          : isEn
            ? `Loaded "${file.name}" into ${sideLabelEn} — drop another file on the ${side === 'left' ? 'Right' : 'Left'}`
            : `已放入${sideLabelZh}「${file.name}」，请再拖入${side === 'left' ? '右侧' : '左侧'}文件`,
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
      isEn
        ? `Opened Text Compare with "${file.name}" on ${sideLabelEn}`
        : `已打开文本比较并将「${file.name}」放入${sideLabelZh}`,
      'info',
    );
  } catch (err) {
    notify(String(err), 'error');
  }
}

function hasDraggedFiles(ev: DragEvent): boolean {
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
  const target = ev.target as HTMLElement | null;
  const inEditable =
    target !== null &&
    (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable);

  if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && ev.key.toLowerCase() === 'v' && !inEditable) {
    ev.preventDefault();
    void launchClipboardCompare();
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'k') {
    ev.preventDefault();
    activeModal.value = activeModal.value === 'palette' ? null : 'palette';
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'w') {
    if (activeTabId.value !== 'home') {
      ev.preventDefault();
      closeTab(activeTabId.value);
    }
  } else if (ev.key === 'F1') {
    ev.preventDefault();
    activeModal.value = 'shortcuts';
  } else if (ev.key === 'Escape' && activeModal.value) {
    activeModal.value = null;
  }
}

const platformLabel = computed(() => {
  if (!appInfo.value) return 'Desktop';
  return `${appInfo.value.platform}/${appInfo.value.arch}`;
});

// Sync active tab's watched local paths with Rust `notify` file watcher
watch(
  () => {
    const cur = activeTab.value;
    const autoRef = store.value.preferences.autoRefresh !== false;
    if (!autoRef || !cur || cur.kind === 'home') {
      return { tabId: '', paths: [] as string[] };
    }
    const raw =
      cur.kind === 'gitCompare'
        ? [cur.leftPath]
        : [cur.leftPath, cur.rightPath, cur.basePath ?? ''];
    const paths = raw.map((p) => p.trim()).filter(Boolean);
    return { tabId: cur.id, paths };
  },
  ({ tabId, paths }) => {
    void watchActivePaths(tabId, paths);
  },
  { deep: true, immediate: true },
);

onMounted(async () => {
  isUnmounted = false;
  applyPreferencesToDom(store.value.preferences);
  window.addEventListener('keydown', handleGlobalKeydown);
  window.addEventListener('dragenter', handleWindowDragEnter);
  window.addEventListener('dragover', handleWindowDragOver);
  window.addEventListener('dragleave', handleWindowDragLeave);
  window.addEventListener('drop', handleWindowDrop);
  window.addEventListener('dragend', resetDragState);
  window.addEventListener('blur', resetDragState);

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
          if (store.value.preferences.autoRefresh === false) return;
          const payload = event.payload;
          if (!payload || payload.tabId !== activeTabId.value) return;
          const tab = tabs.value.find((x) => x.id === payload.tabId);
          if (!tab || tab.kind === 'home') return;
          tab.refreshPaths = Array.isArray(payload.paths) ? payload.paths : [];
          tab.refreshNonce = (tab.refreshNonce ?? 0) + 1;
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
          const isEn = activeLocale.value === 'en-US';
          notify(
            isEn
              ? `Loaded "${basename(cli.leftPath)}" on Left — select or drop a target on the Right`
              : `已载入左侧「${basename(cli.leftPath)}」，请选择或拖入右侧对比目标`,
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
    } catch {
      // Non-fatal if event listener is unavailable
    }
  }

  try {
    appInfo.value = await getAppInfo();
    store.value = await loadSessionStore();
    applyPreferencesToDom(store.value.preferences);
    shellMenuStatus.value = await getShellIntegrationStatus().catch(() => null);
    const cli = await getCliLaunchArgs();
    if (cli) {
      openTab(cli.kind, cli.leftPath, cli.rightPath, undefined, cli.basePath ?? undefined, cli.outputPath ?? undefined);
    }
    if (store.value.preferences.checkUpdates !== false) {
      startupUpdateTimer = window.setTimeout(() => {
        if (!isUnmounted) void runUpdateCheck(false);
      }, 1800);
    }
  } catch (err) {
    notify(String(err), 'error');
  }
});

async function toggleShellMenuIntegration() {
  if (shellMenuBusy.value || !shellMenuStatus.value?.supported) return;
  shellMenuBusy.value = true;
  const isEn = activeLocale.value === 'en-US';
  try {
    if (shellMenuStatus.value.registered) {
      shellMenuStatus.value = await unregisterShellIntegration();
      notify(
        isEn ? 'Removed ClearDiff from OS right-click menu' : '已移除系统右键对比菜单',
        'info',
      );
    } else {
      shellMenuStatus.value = await registerShellIntegration(store.value.preferences.locale || 'zh-CN');
      notify(
        isEn
          ? 'Enabled OS right-click compare — select 2 files or folders and right-click "Compare with ClearDiff"'
          : '已启用系统右键对比菜单：选中 2 个文件或文件夹 → 右键 →「使用 ClearDiff 对比」即可直接对比',
        'success',
      );
    }
  } catch (err) {
    notify(String(err), 'error');
  } finally {
    shellMenuBusy.value = false;
  }
}

onBeforeUnmount(() => {
  isUnmounted = true;
  if (startupUpdateTimer !== null) {
    window.clearTimeout(startupUpdateTimer);
    startupUpdateTimer = null;
  }
  window.removeEventListener('keydown', handleGlobalKeydown);
  window.removeEventListener('dragenter', handleWindowDragEnter);
  window.removeEventListener('dragover', handleWindowDragOver);
  window.removeEventListener('dragleave', handleWindowDragLeave);
  window.removeEventListener('drop', handleWindowDrop);
  window.removeEventListener('dragend', resetDragState);
  window.removeEventListener('blur', resetDragState);
  if (unlistenDragDrop) {
    unlistenDragDrop();
    unlistenDragDrop = null;
  }
  if (unlistenExternalChange) {
    unlistenExternalChange();
    unlistenExternalChange = null;
  }
  if (unlistenOpenCompare) {
    unlistenOpenCompare();
    unlistenOpenCompare = null;
  }
  if (unlistenShellNotice) {
    unlistenShellNotice();
    unlistenShellNotice = null;
  }
  void watchActivePaths('', []);
});
</script>

<template>
  <div class="wb-shell">
    <!-- Top Application Chrome Bar -->
    <header class="wb-topbar">
      <div class="wb-brand" @click="activeTabId = 'home'">
        <img src="/favicon.png" class="wb-brand-logo" alt="ClearDiff" />
        <span>{{ t('appName') }}</span>
      </div>

      <div class="wb-menu-group wb-topbar-nav">
        <button class="btn ghost sm" @click="openTab('folderCompare')">
          <Icon name="folderCompare" :size="13" /> {{ t('folderCompare') }}
        </button>
        <button class="btn ghost sm" @click="openTab('folderMerge')">
          <Icon name="folderMerge" :size="13" /> {{ t('folderMerge') }}
        </button>
        <button class="btn ghost sm" @click="openTab('textCompare')">
          <Icon name="textCompare" :size="13" /> {{ t('textCompare') }}
        </button>
        <button class="btn ghost sm" @click="openTab('textMerge')">
          <Icon name="textMerge" :size="13" /> {{ t('textMerge') }}
        </button>
        <button class="btn ghost sm" @click="openTab('patchApply')">
          <Icon name="patchApply" :size="13" /> {{ t('patchApply') }}
        </button>
        <button class="btn ghost sm" @click="openTab('tableCompare')">
          <Icon name="tableCompare" :size="13" /> {{ t('tableCompare') }}
        </button>
        <button class="btn ghost sm" @click="openTab('hexCompare')">
          <Icon name="hexCompare" :size="13" /> {{ t('hexCompare') }}
        </button>
        <button class="btn ghost sm" @click="openTab('pictureCompare')">
          <Icon name="pictureCompare" :size="13" /> {{ t('pictureCompare') }}
        </button>
        <button class="btn ghost sm" @click="openTab('gitCompare')">
          <Icon name="gitCompare" :size="13" /> Git
        </button>
        <div class="toolbar-sep" />
        <button
          class="btn ghost sm"
          :title="`${t('clipboardCompare')} (Ctrl+Shift+V)`"
          :aria-label="t('clipboardCompare')"
          @click="launchClipboardCompare"
        >
          <Icon name="clipboard" :size="13" />
        </button>
        <button
          class="btn ghost sm"
          :title="t('duplicateFinder')"
          :aria-label="t('duplicateFinder')"
          @click="activeModal = 'duplicates'"
        >
          <Icon name="duplicate" :size="13" />
        </button>
      </div>

      <div class="wb-menu-group wb-topbar-utils">
        <button class="btn sm" :title="t('topbarPaletteTitle')" @click="activeModal = 'palette'">
          <Icon name="search" :size="13" /> Ctrl+K
        </button>
        <button
          class="btn ghost sm"
          :title="t('topbarThemeTitle')"
          :aria-label="t('topbarThemeTitle')"
          @click="cycleTheme"
        >
          <Icon name="sun" :size="14" />
        </button>
        <button
          class="btn ghost sm"
          :title="t('topbarLocaleTitle')"
          @click="toggleLocale"
        >
          <Icon name="globe" :size="14" /> {{ store.preferences.locale === 'zh-CN' ? '中' : 'EN' }}
        </button>
        <button
          class="btn ghost sm"
          :title="t('checkUpdates')"
          :aria-label="t('checkUpdates')"
          :disabled="checkingUpdates"
          @click="runUpdateCheck(true)"
        >
          <Icon name="update" :size="14" />
        </button>
        <button
          class="btn ghost sm"
          :title="t('preferences')"
          :aria-label="t('preferences')"
          @click="activeModal = 'preferences'"
        >
          <Icon name="settings" :size="14" />
        </button>
        <button
          class="btn ghost sm"
          :title="t('topbarAboutTitle')"
          :aria-label="t('about')"
          @click="activeModal = 'about'"
        >
          ?
        </button>
      </div>
    </header>

    <!-- Calm Update Available Banner -->
    <div v-if="updateBanner" class="wb-update-banner" role="status">
      <div class="wb-update-banner-left">
        <Icon name="update" :size="14" style="color: var(--diff-blue)" />
        <span class="wb-update-banner-text">
          <strong>{{ t('updateAvailableTitle') }} v{{ updateBanner.latestVersion }}</strong>
          <span style="color: var(--text-secondary); margin-left: 6px">
            (v{{ updateBanner.currentVersion }} → v{{ updateBanner.latestVersion }})
          </span>
        </span>
      </div>
      <div class="wb-update-banner-actions">
        <button class="btn primary sm" @click="handleOpenReleaseNotes">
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

    <!-- Multi-Session Tab Bar -->
    <nav class="wb-tabs-bar">
      <div
        v-for="tab in tabs"
        :key="tab.id"
        class="wb-tab"
        :class="{ active: tab.id === activeTabId }"
        @click="activeTabId = tab.id"
      >
        <Icon :name="tab.kind" :size="13" />
        <span class="wb-tab-title">{{ tab.id === 'home' ? t('home') : tab.title }}</span>
        <button
          v-if="tab.id !== 'home'"
          class="wb-tab-close"
          :title="t('close')"
          :aria-label="t('close')"
          @click.stop="closeTab(tab.id)"
        >
          <Icon name="close" :size="11" />
        </button>
      </div>
      <button
        class="btn ghost sm"
        style="margin-bottom: 3px"
        :title="t('topbarNewTabTitle')"
        :aria-label="t('topbarNewTabTitle')"
        @click="activeTabId = 'home'"
      >
        <Icon name="plus" :size="13" />
      </button>
    </nav>

    <!-- Active Workspace Stage (keep-alive per tab via v-show so state persists when switching tabs!) -->
    <main class="wb-main">
      <template v-for="tab in tabs" :key="tab.id">
        <div v-show="tab.id === activeTabId" style="height: 100%; display: flex; flex-direction: column; min-height: 0">
          <HomeView
            v-if="tab.kind === 'home'"
            :sessions="store.sessions"
            :recents="store.recents"
            :platform-label="platformLabel"
            :shell-menu-status="shellMenuStatus"
            :shell-menu-busy="shellMenuBusy"
            @new-session="(k) => openTab(k)"
            @launch-demo="launchDemo"
            @open-saved="openSavedSession"
            @toggle-pin-saved="handleTogglePinSaved"
            @delete-saved="handleDeleteSaved"
            @open-recent="openRecentSession"
            @save-recent="handleSaveRecentAsSession"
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
            @status="(s) => (statusText = s)"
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
            @save-session="(l, r) => openSaveSessionModal('folderSync', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('folderSync', opts)"
            @notify="notify"
            @status="(s) => (statusText = s)"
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
            @save-session="(l, r, b) => openSaveSessionModal('folderMerge', l, r, b)"
            @update-default-options="(opts) => handleUpdateViewDefaults('folderMerge', opts)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />

          <TextCompareView
            v-else-if="tab.kind === 'textCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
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
            :default-options="getViewDefaults('textCompare')"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @open-tab="(k, l, r, title) => openTab(k as SessionKind, l, r, title)"
            @save-session="(l, r) => openSaveSessionModal('textCompare', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('textCompare', opts)"
            @notify="notify"
            @status="(s) => (statusText = s)"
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
            @save-session="(l, r, b) => openSaveSessionModal('textMerge', l, r, b)"
            @update-default-options="(opts) => handleUpdateViewDefaults('textMerge', opts)"
            @notify="notify"
            @status="(s) => (statusText = s)"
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
            @save-session="(l, r) => openSaveSessionModal('patchApply', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('patchApply', opts)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />

          <TableCompareView
            v-else-if="tab.kind === 'tableCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('tableCompare')"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @save-session="(l, r) => openSaveSessionModal('tableCompare', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('tableCompare', opts)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />

          <HexCompareView
            v-else-if="tab.kind === 'hexCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('hexCompare')"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @save-session="(l, r) => openSaveSessionModal('hexCompare', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('hexCompare', opts)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />

          <PictureCompareView
            v-else-if="tab.kind === 'pictureCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :refresh-nonce="tab.refreshNonce"
            :refresh-paths="tab.refreshPaths"
            :default-options="getViewDefaults('pictureCompare')"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @save-session="(l, r) => openSaveSessionModal('pictureCompare', l, r)"
            @update-default-options="(opts) => handleUpdateViewDefaults('pictureCompare', opts)"
            @notify="notify"
            @status="(s) => (statusText = s)"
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
            @notify="notify"
            @status="(s) => (statusText = s)"
          />
        </div>
      </template>
    </main>

    <!-- Bottom Precision Status Bar -->
    <footer class="wb-statusbar">
      <div style="display: flex; align-items: center; gap: 10px; overflow: hidden">
        <span>{{ statusText || t('ready') }}</span>
      </div>
      <div style="display: flex; align-items: center; gap: 12px; flex-shrink: 0">
        <span>{{ activeTab.kind === 'home' ? t('home') : t(activeTab.kind) }}</span>
        <span>v{{ appInfo?.version || FALLBACK_VERSION }}</span>
        <span>{{ platformLabel }}</span>
      </div>
    </footer>

    <!-- Modals -->
    <Modals
      :modal="activeModal"
      :preferences="store.preferences"
      :app-info="appInfo"
      :save-draft="saveDraft"
      :checking-updates="checkingUpdates"
      :shell-menu-status="shellMenuStatus"
      :shell-menu-busy="shellMenuBusy"
      @close="activeModal = null"
      @run-command="handleCommand"
      @save-session-confirm="handleSaveSessionConfirm"
      @save-preferences="(p) => updatePrefs(p)"
      @reset-view-defaults="handleResetViewDefaults"
      @check-updates="runUpdateCheck(true)"
      @toggle-shell-menu="toggleShellMenuIntegration"
      @open-compare="handleOpenDuplicateCompare"
      @notify="notify"
    />

    <!-- Branded ClearDiff Confirm / Prompt / Alert Dialog Host -->
    <AppDialogHost />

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
        {{ toast.msg }}
      </div>
    </div>
  </div>
</template>
