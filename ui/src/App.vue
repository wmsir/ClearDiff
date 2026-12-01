<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';
import Icon from './components/Icon.vue';
import HomeView from './components/HomeView.vue';
import FolderCompareView from './components/FolderCompareView.vue';
import FolderSyncView from './components/FolderSyncView.vue';
import TextCompareView from './components/TextCompareView.vue';
import TextMergeView from './components/TextMergeView.vue';
import TableCompareView from './components/TableCompareView.vue';
import HexCompareView from './components/HexCompareView.vue';
import PictureCompareView from './components/PictureCompareView.vue';
import GitCompareView, { type GitMergeConflictPayload } from './components/GitCompareView.vue';
import DropZoneOverlay, { type DropOverlayMode, type DropSide } from './components/DropZoneOverlay.vue';
import Modals, { type ActiveModal } from './components/Modals.vue';
import { activeLocale, t } from './i18n';
import {
  deleteSession,
  detectSessionKind,
  ensureDemoWorkspace,
  getAppInfo,
  getCliLaunchArgs,
  inspectGitRepo,
  isTauriRuntime,
  loadSessionStore,
  recordRecent,
  savePreferences,
  upsertSession,
} from './api/ipc';
import type {
  AppInfoDto,
  AppPreferences,
  RecentComparison,
  SavedSession,
  SessionKind,
  SessionStoreData,
  WorkbenchTab,
} from './api/types';
import { basename } from './utils/format';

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
  },
});

const tabs = ref<WorkbenchTab[]>([
  { id: 'home', title: '主页', kind: 'home', leftPath: '', rightPath: '' },
]);
const activeTabId = ref('home');
const statusText = ref(t('ready'));
const activeModal = ref<ActiveModal>(null);
const saveDraft = ref<{ kind: SessionKind; leftPath: string; rightPath: string; basePath?: string }>({
  kind: 'textCompare',
  leftPath: '',
  rightPath: '',
});

const toasts = ref<Array<{ id: number; msg: string; level: 'info' | 'success' | 'error' }>>([]);
let toastSeq = 1;

// Split Drag-and-Drop Overlay State (Tauri v2 Native + HTML5 Web/HarmonyOS Fallback)
const isDragHovering = ref(false);
const dragHoverSide = ref<DropSide | null>(null);
const dragPaths = ref<string[]>([]);
const dragItemCount = ref(0);
let unlistenDragDrop: (() => void) | null = null;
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

function applyThemeAndLocale(prefs: AppPreferences) {
  document.documentElement.setAttribute('data-theme', prefs.theme || 'light');
  activeLocale.value = prefs.locale === 'en-US' ? 'en-US' : 'zh-CN';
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
    if (navigator.clipboard?.readText) {
      clipText = await navigator.clipboard.readText();
    }
  } catch {
    // Clipboard permission denied or unavailable; open scratchpad ready for manual paste.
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
    if (kind === 'folderCompare') {
      openTab('folderCompare', demo.folderLeft, demo.folderRight, '示例: 文件夹对比');
    } else if (kind === 'folderSync') {
      openTab('folderSync', demo.folderLeft, demo.folderRight, '示例: 文件夹同步');
    } else if (kind === 'textCompare') {
      openTab('textCompare', demo.textLeft, demo.textRight, '示例: service.ts 对比');
    } else if (kind === 'textMerge') {
      openTab('textMerge', demo.mergeLeft, demo.mergeRight, '示例: 三路合并', demo.mergeBase, demo.mergeOutput);
    } else if (kind === 'tableCompare') {
      openTab('tableCompare', demo.tableLeft, demo.tableRight, '示例: 价格表 CSV 对比');
    } else if (kind === 'hexCompare') {
      openTab('hexCompare', demo.hexLeft, demo.hexRight, '示例: 固件十六进制对比');
    } else if (kind === 'pictureCompare') {
      openTab('pictureCompare', demo.imageLeft, demo.imageRight, '示例: UI 图片对比');
    } else if (kind === 'gitCompare') {
      openTab('gitCompare', demo.gitRepo, 'main..feature/v1.0.1', '示例: Git 分支对比');
    }
  } catch (err) {
    notify(String(err), 'error');
  }
}

function openSaveSessionModal(kind: SessionKind, leftPath: string, rightPath: string, basePath?: string) {
  saveDraft.value = { kind, leftPath, rightPath, basePath };
  activeModal.value = 'saveSession';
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
  notify(`已保存会话「${name}」`, 'success');
}

async function handleDeleteSaved(id: string) {
  await deleteSession(id);
  store.value = await loadSessionStore();
  notify('已删除会话', 'info');
}

function openSavedSession(s: SavedSession) {
  openTab(s.kind, s.leftPath, s.rightPath, s.name, s.basePath ?? undefined, s.outputPath ?? undefined);
}

function openRecentSession(r: RecentComparison) {
  openTab(r.kind, r.leftPath, r.rightPath, undefined, r.basePath ?? undefined);
}

async function updatePrefs(next: AppPreferences) {
  store.value.preferences = await savePreferences(next);
  applyThemeAndLocale(store.value.preferences);
  notify('设置已保存', 'success');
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

function handleCommand(cmdId: string) {
  if (cmdId.startsWith('new:')) {
    openTab(cmdId.slice(4) as SessionKind);
  } else if (cmdId.startsWith('demo:')) {
    void launchDemo(cmdId.slice(5) as SessionKind);
  } else if (cmdId === 'action:clipboardCompare') {
    void launchClipboardCompare();
  } else if (cmdId === 'modal:duplicates') {
    activeModal.value = 'duplicates';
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
  if (tabKind === 'folderCompare' || tabKind === 'folderSync') return detectedKind === 'folderCompare';
  if (tabKind === 'pictureCompare') return detectedKind === 'pictureCompare';
  if (tabKind === 'tableCompare') return detectedKind === 'tableCompare' || detectedKind === 'textCompare';
  if (tabKind === 'hexCompare') return detectedKind !== 'folderCompare';
  if (tabKind === 'textCompare' || tabKind === 'textMerge') {
    return detectedKind === 'textCompare' || detectedKind === 'tableCompare';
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
    // 3+ items: open or reuse ONE 3-Way Merge tab with Left / Base / Right
    if (cleanPaths.length >= 3) {
      const [leftP, baseP, rightP] = cleanPaths;
      const existing = tabs.value.find(
        (tab) =>
          tab.kind === 'textMerge' &&
          tab.leftPath === leftP &&
          tab.basePath === baseP &&
          tab.rightPath === rightP,
      );
      if (existing) {
        activeTabId.value = existing.id;
        notify(
          isEn
            ? `Switched to existing 3-Way Merge: ${basename(leftP)} / ${basename(baseP)} / ${basename(rightP)}`
            : `已切换到已有三路合并标签: ${basename(leftP)} / ${basename(baseP)} / ${basename(rightP)}`,
          'info',
        );
        return;
      }
      if (cur && cur.kind === 'textMerge' && isTabEmpty(cur)) {
        updateTabPaths(cur, leftP, rightP, baseP);
      } else {
        openTab('textMerge', leftP, rightP, undefined, baseP);
      }
      notify(
        isEn
          ? `Opened 3-Way Merge: ${basename(leftP)} / ${basename(baseP)} / ${basename(rightP)}`
          : `已开启三路合并: 左 ${basename(leftP)} / 基准 ${basename(baseP)} / 右 ${basename(rightP)}`,
        'success',
      );
      return;
    }

    // 2 items: instant L ⇄ R compare (reuse blank matching tab or deduplicate identical tab)
    if (cleanPaths.length === 2) {
      const [p0, p1] = cleanPaths;
      const kind = await detectSessionKind(p0, p1);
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
    const detectedKind = await detectSessionKind(single, single);
    const sideLabelZh = side === 'left' ? '左侧' : '右侧';
    const sideLabelEn = side === 'left' ? 'Left' : 'Right';

    // Active tab is Git Compare and a folder was dropped -> update repo root
    if (cur && cur.kind === 'gitCompare' && detectedKind === 'folderCompare') {
      let targetRepo = single;
      try {
        const info = await inspectGitRepo(single);
        targetRepo = info.repoRoot;
        updateTabPaths(cur, targetRepo, cur.rightPath);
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
    if (side === 'left') {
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

  // If the runtime exposes native OS paths on File objects, reuse the full native path pipeline.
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

onMounted(async () => {
  isUnmounted = false;
  applyThemeAndLocale(store.value.preferences);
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
  }
  try {
    appInfo.value = await getAppInfo();
    store.value = await loadSessionStore();
    applyThemeAndLocale(store.value.preferences);
    const cli = await getCliLaunchArgs();
    if (cli) {
      openTab(cli.kind, cli.leftPath, cli.rightPath, undefined, cli.basePath ?? undefined, cli.outputPath ?? undefined);
    }
  } catch (err) {
    notify(String(err), 'error');
  }
});

onBeforeUnmount(() => {
  isUnmounted = true;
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

      <div class="wb-menu-group">
        <button class="btn ghost sm" @click="openTab('folderCompare')">
          <Icon name="folderCompare" :size="13" /> {{ t('folderCompare') }}
        </button>
        <button class="btn ghost sm" @click="openTab('textCompare')">
          <Icon name="textCompare" :size="13" /> {{ t('textCompare') }}
        </button>
        <button class="btn ghost sm" @click="openTab('textMerge')">
          <Icon name="textMerge" :size="13" /> {{ t('textMerge') }}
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
        <button class="btn ghost sm" @click="launchClipboardCompare" :title="`${t('clipboardCompare')} (Ctrl+Shift+V)`">
          <Icon name="clipboard" :size="13" />
        </button>
        <button class="btn ghost sm" @click="activeModal = 'duplicates'" :title="t('duplicateFinder')">
          <Icon name="duplicate" :size="13" />
        </button>
      </div>

      <div class="wb-menu-group">
        <button class="btn sm" @click="activeModal = 'palette'" title="命令面板 (Ctrl+K)">
          <Icon name="search" :size="13" /> Ctrl+K
        </button>
        <button class="btn ghost sm" @click="cycleTheme" title="切换主题 (浅色 / 深色 / 护眼绿)">
          <Icon name="sun" :size="14" />
        </button>
        <button class="btn ghost sm" @click="toggleLocale" title="中文 / English">
          <Icon name="globe" :size="14" /> {{ store.preferences.locale === 'zh-CN' ? '中' : 'EN' }}
        </button>
        <button class="btn ghost sm" @click="activeModal = 'preferences'" :title="t('preferences')">
          <Icon name="settings" :size="14" />
        </button>
        <button class="btn ghost sm" @click="activeModal = 'about'">?</button>
      </div>
    </header>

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
          @click.stop="closeTab(tab.id)"
        >
          <Icon name="close" :size="11" />
        </button>
      </div>
      <button class="btn ghost sm" style="margin-bottom: 3px" title="新建会话 (主页)" @click="activeTabId = 'home'">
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
            @new-session="(k) => openTab(k)"
            @launch-demo="launchDemo"
            @open-saved="openSavedSession"
            @delete-saved="handleDeleteSaved"
            @open-recent="openRecentSession"
            @clipboard-compare="launchClipboardCompare"
            @open-duplicates="activeModal = 'duplicates'"
          />

          <FolderCompareView
            v-else-if="tab.kind === 'folderCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @open-tab="(k, l, r, title) => openTab(k, l, r, title)"
            @save-session="(l, r) => openSaveSessionModal('folderCompare', l, r)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />

          <FolderSyncView
            v-else-if="tab.kind === 'folderSync'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @save-session="(l, r) => openSaveSessionModal('folderSync', l, r)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />

          <TextCompareView
            v-else-if="tab.kind === 'textCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            :font-size="store.preferences.fontSize"
            :show-whitespace="store.preferences.showWhitespace"
            :initial-left-text="tab.initialLeftText"
            :initial-right-text="tab.initialRightText"
            :initial-left-label="tab.initialLeftLabel"
            :initial-right-label="tab.initialRightLabel"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @save-session="(l, r) => openSaveSessionModal('textCompare', l, r)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />

          <TextMergeView
            v-else-if="tab.kind === 'textMerge'"
            :left-path="tab.leftPath"
            :base-path="tab.basePath || ''"
            :right-path="tab.rightPath"
            :output-path="tab.outputPath"
            :initial-left-text="tab.initialLeftText"
            :initial-base-text="tab.initialBaseText"
            :initial-right-text="tab.initialRightText"
            @update-paths="(l, r, b, o) => updateTabPaths(tab, l, r, b, o)"
            @save-session="(l, r, b) => openSaveSessionModal('textMerge', l, r, b)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />

          <TableCompareView
            v-else-if="tab.kind === 'tableCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @save-session="(l, r) => openSaveSessionModal('tableCompare', l, r)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />

          <HexCompareView
            v-else-if="tab.kind === 'hexCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @save-session="(l, r) => openSaveSessionModal('hexCompare', l, r)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />

          <PictureCompareView
            v-else-if="tab.kind === 'pictureCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @save-session="(l, r) => openSaveSessionModal('pictureCompare', l, r)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />

          <GitCompareView
            v-else-if="tab.kind === 'gitCompare'"
            :left-path="tab.leftPath"
            :right-path="tab.rightPath"
            @update-paths="(l, r) => updateTabPaths(tab, l, r)"
            @open-tab="(k, l, r, title) => openTab(k, l, r, title)"
            @open-merge-conflict="handleOpenMergeConflict"
            @save-session="(l, r) => openSaveSessionModal('gitCompare', l, r)"
            @notify="notify"
            @status="(s) => (statusText = s)"
          />
        </div>
      </template>
    </main>

    <!-- Bottom Precision Status Bar -->
    <footer class="wb-statusbar">
      <div style="display: flex; align-items: center; gap: 10px; overflow: hidden">
        <span>{{ statusText }}</span>
      </div>
      <div style="display: flex; align-items: center; gap: 12px; flex-shrink: 0">
        <span>{{ activeTab.kind === 'home' ? t('home') : t(activeTab.kind) }}</span>
        <span>v{{ appInfo?.version || '1.0.2' }}</span>
        <span>{{ platformLabel }}</span>
      </div>
    </footer>

    <!-- Modals -->
    <Modals
      :modal="activeModal"
      :preferences="store.preferences"
      :app-info="appInfo"
      :save-draft="saveDraft"
      @close="activeModal = null"
      @run-command="handleCommand"
      @save-session-confirm="handleSaveSessionConfirm"
      @save-preferences="updatePrefs"
      @open-compare="handleOpenDuplicateCompare"
      @notify="notify"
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
        {{ toast.msg }}
      </div>
    </div>
  </div>
</template>
