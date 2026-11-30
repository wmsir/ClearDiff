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
import Modals, { type ActiveModal } from './components/Modals.vue';
import { activeLocale, t } from './i18n';
import {
  deleteSession,
  ensureDemoWorkspace,
  getAppInfo,
  getCliLaunchArgs,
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

function openTab(
  kind: SessionKind,
  leftPath = '',
  rightPath = '',
  title?: string,
  basePath?: string,
  outputPath?: string,
) {
  const id = `tab-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
  const computedTitle =
    title ||
    (leftPath && rightPath
      ? `${basename(leftPath)} ⇄ ${basename(rightPath)}`
      : t(kind));
  tabs.value.push({
    id,
    title: computedTitle,
    kind,
    leftPath,
    rightPath,
    basePath,
    outputPath,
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
  if (left && right) {
    tab.title = `${basename(left)} ⇄ ${basename(right)}`;
    if (tab.kind !== 'home') {
      void recordRecent(tab.kind, left, right, base).then((s) => {
        store.value = s;
      });
    }
  }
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
  } else if (cmdId.startsWith('theme:')) {
    void updatePrefs({ ...store.value.preferences, theme: cmdId.slice(6) as AppPreferences['theme'] });
  } else if (cmdId === 'lang:toggle') {
    toggleLocale();
  }
}

function handleGlobalKeydown(ev: KeyboardEvent) {
  if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'k') {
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
        <span>v{{ appInfo?.version || '1.0.0' }}</span>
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
    />

    <!-- Toast Notifications -->
    <div class="toast-stack">
      <div v-for="toast in toasts" :key="toast.id" class="toast-item" :class="toast.level">
        {{ toast.msg }}
      </div>
    </div>
  </div>
</template>
