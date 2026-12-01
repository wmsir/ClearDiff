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
import GitCompareView from './components/GitCompareView.vue';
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
    theme: 'dark',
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
const isDragHovering = ref(false);
let unlistenDragDrop: (() => void) | null = null;

function notify(msg: string, level: 'info' | 'success' | 'error' = 'info') {
  const id = toastSeq++;
  toasts.value.push({ id, msg, level });
  window.setTimeout(() => {
    toasts.value = toasts.value.filter((x) => x.id !== id);
  }, 3600);
}

const activeTab = computed(() => tabs.value.find((tab) => tab.id === activeTabId.value) ?? tabs.value[0]);

function applyThemeAndLocale(prefs: AppPreferences) {
  document.documentElement.setAttribute('data-theme', prefs.theme || 'dark');
  activeLocale.value = prefs.locale === 'en-US' ? 'en-US' : 'zh-CN';
}

function formatTabTitle(kind: SessionKind, leftPath: string, rightPath: string): string {
  if (kind === 'gitCompare') {
    if (leftPath && rightPath) return `${basename(leftPath)} (${rightPath})`;
    if (leftPath) return `Git: ${basename(leftPath)}`;
    return t(kind);
  }
  if (leftPath && rightPath) {
    return `${basename(leftPath)} ⇄ ${basename(rightPath)}`;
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
    initialRightText?: string;
    initialLeftLabel?: string;
    initialRightLabel?: string;
  },
) {
  const id = `tab-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
  const computedTitle = title || formatTabTitle(kind, leftPath, rightPath);
  tabs.value.push({
    id,
    title: computedTitle,
    kind,
    leftPath,
    rightPath,
    basePath,
    outputPath,
    initialLeftText: inlineOpts?.initialLeftText,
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
  if (left && right && tab.kind !== 'home') {
    tab.title = formatTabTitle(tab.kind, left, right);
    void recordRecent(tab.kind, left, right, base).then((s) => {
      store.value = s;
    });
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
  const order: Array<AppPreferences['theme']> = ['dark', 'light', 'eyecare'];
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

async function handleDroppedPaths(paths: string[]) {
  if (!paths || paths.length === 0) return;
  try {
    if (paths.length >= 3) {
      openTab('textMerge', paths[0], paths[1], undefined, paths[2]);
      notify(`已开启三路合并: ${basename(paths[0])} / ${basename(paths[1])}`, 'success');
      return;
    }
    if (paths.length === 2) {
      const kind = await detectSessionKind(paths[0], paths[1]);
      openTab(kind, paths[0], paths[1]);
      notify(`已自动识别并开启「${t(kind)}」`, 'success');
      return;
    }
    // Single item dropped: check if it is a Git repository first.
    const single = paths[0];
    try {
      const info = await inspectGitRepo(single);
      openTab('gitCompare', info.repoRoot, '');
      notify(`已识别 Git 仓库: ${basename(info.repoRoot)} (${info.currentBranch})`, 'success');
      return;
    } catch {
      // Not a Git repository
    }
    const cur = activeTab.value;
    if (cur && cur.kind !== 'home' && cur.kind !== 'gitCompare') {
      if (!cur.leftPath) {
        updateTabPaths(cur, single, cur.rightPath);
        notify(`已填入左侧路径: ${basename(single)}`, 'info');
        return;
      }
      if (!cur.rightPath) {
        updateTabPaths(cur, cur.leftPath, single);
        notify(`已填入右侧路径: ${basename(single)}`, 'info');
        return;
      }
    }
    notify('请一次拖入 2 个文件/目录自动对比，或拖入 1 个 Git 仓库目录', 'info');
  } catch (err) {
    notify(String(err), 'error');
  }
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
  window.addEventListener('keydown', handleGlobalKeydown);
  if (isTauriRuntime()) {
    try {
      const { getCurrentWebview } = await import('@tauri-apps/api/webview');
      unlistenDragDrop = await getCurrentWebview().onDragDropEvent((event) => {
        const payload = event.payload;
        if (payload.type === 'enter' || payload.type === 'over') {
          isDragHovering.value = true;
        } else if (payload.type === 'drop') {
          isDragHovering.value = false;
          void handleDroppedPaths(payload.paths);
        } else {
          isDragHovering.value = false;
        }
      });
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
  window.removeEventListener('keydown', handleGlobalKeydown);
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
        <button class="btn ghost sm" @click="cycleTheme" title="切换主题 (深色 / 浅色 / 护眼绿)">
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
        <span>v{{ appInfo?.version || '1.0.1' }}</span>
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

    <!-- OS File Drag-and-Drop Overlay -->
    <div v-if="isDragHovering" class="drop-overlay">
      <div class="drop-overlay-card">
        <Icon name="folderCompare" :size="40" style="color: var(--accent)" />
        <div class="drop-overlay-title">{{ t('dropOverlayTitle') }}</div>
        <div class="drop-overlay-sub">{{ t('dropOverlaySub') }}</div>
      </div>
    </div>

    <!-- Toast Notifications -->
    <div class="toast-stack">
      <div v-for="toast in toasts" :key="toast.id" class="toast-item" :class="toast.level">
        {{ toast.msg }}
      </div>
    </div>
  </div>
</template>

<style scoped>
.drop-overlay {
  position: fixed;
  inset: 0;
  z-index: 950;
  background: rgba(15, 23, 42, 0.62);
  backdrop-filter: blur(3px);
  display: flex;
  align-items: center;
  justify-content: center;
  pointer-events: none;
}
.drop-overlay-card {
  border: 2px dashed var(--accent);
  background: var(--bg-toolbar);
  border-radius: 14px;
  padding: 32px 44px;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
  text-align: center;
  box-shadow: var(--shadow-modal);
}
.drop-overlay-title {
  font-size: 16px;
  font-weight: 700;
  color: var(--text-primary);
}
.drop-overlay-sub {
  font-size: 12.5px;
  color: var(--text-secondary);
  max-width: 420px;
}
</style>
