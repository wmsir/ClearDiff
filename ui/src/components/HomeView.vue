<script setup lang="ts">
import { computed, ref } from 'vue';
import Icon from './Icon.vue';
import { t, tr } from '../i18n';
import type { RecentComparison, SavedSession, SavedWorkspace, SessionKind, ShellMenuStatus } from '../api/types';
import { isTauriRuntime } from '../api/ipc';
import { basename } from '../utils/format';

const props = defineProps<{
  sessions: SavedSession[];
  workspaces?: SavedWorkspace[];
  recents: RecentComparison[];
  platformLabel: string;
  shellMenuStatus?: ShellMenuStatus | null;
  shellMenuBusy?: boolean;
  isMacAppStore?: boolean;
}>();

const emit = defineEmits<{
  (e: 'new-session', kind: SessionKind): void;
  (e: 'launch-demo', kind: SessionKind): void;
  (e: 'open-saved', session: SavedSession): void;
  (e: 'toggle-pin-saved', session: SavedSession): void;
  (e: 'delete-saved', id: string): void;
  (e: 'open-workspace', workspace: SavedWorkspace): void;
  (e: 'delete-workspace', id: string): void;
  (e: 'save-workspace'): void;
  (e: 'open-recent', recent: RecentComparison): void;
  (e: 'save-recent', recent: RecentComparison): void;
  (e: 'delete-recent', id: string): void;
  (e: 'clear-recents'): void;
  (e: 'export-sessions'): void;
  (e: 'import-sessions'): void;
  (e: 'clipboard-compare'): void;
  (e: 'open-duplicates'): void;
  (e: 'toggle-shell-menu'): void;
}>();

const searchQuery = ref('');
const groupByFolder = ref(false);
const collapsedSessionFolders = ref<Set<string>>(new Set());

function toggleSessionFolder(folder: string) {
  const next = new Set(collapsedSessionFolders.value);
  if (next.has(folder)) next.delete(folder);
  else next.add(folder);
  collapsedSessionFolders.value = next;
}

const groupedSessions = computed(() => {
  const map = new Map<string, SavedSession[]>();
  for (const s of filteredSessions.value) {
    const f = (s.folder || '').trim() || t('defaultFolder');
    const list = map.get(f) ?? [];
    list.push(s);
    map.set(f, list);
  }
  return Array.from(map.entries()).map(([folder, items]) => ({ folder, items }));
});

const filteredWorkspaces = computed(() => {
  const q = searchQuery.value.trim().toLowerCase();
  const list = props.workspaces ?? [];
  if (!q) return list;
  return list.filter(
    (w) =>
      w.name.toLowerCase().includes(q) ||
      w.tabs.some((tab) => tab.title.toLowerCase().includes(q) || tab.leftPath.toLowerCase().includes(q)),
  );
});
const isDesktopNative = isTauriRuntime();
const QUICK_START_KEY = 'cleardiff.quickStartDismissed.v1';
const quickStartDismissed = ref<boolean>(
  (() => {
    try {
      return localStorage.getItem(QUICK_START_KEY) === '1';
    } catch {
      return false;
    }
  })(),
);

function dismissQuickStart() {
  quickStartDismissed.value = true;
  try {
    localStorage.setItem(QUICK_START_KEY, '1');
  } catch {
    // ignore storage errors
  }
}

interface SessionCardDef {
  kind: SessionKind;
  titleKey?: string;
  descKey?: string;
  accent: string;
  formatHints?: string[];
}

const SESSION_CARDS: SessionCardDef[] = [
  { kind: 'folderCompare', titleKey: 'folderCompare', descKey: 'folderCompareDesc', accent: '#3b82f6' },
  { kind: 'folderSync', titleKey: 'folderSync', descKey: 'folderSyncDesc', accent: '#10b981' },
  { kind: 'folderMerge', titleKey: 'folderMerge', descKey: 'folderMergeDesc', accent: '#0d9488' },
  {
    kind: 'textCompare',
    titleKey: 'textCompare',
    descKey: 'textCompareDesc',
    accent: '#ef4444',
    formatHints: ['.docx', '.pdf', '.ofd', '.epub'],
  },
  { kind: 'textEdit', accent: '#0ea5e9' },
  { kind: 'textMerge', titleKey: 'textMerge', descKey: 'textMergeDesc', accent: '#f59e0b' },
  { kind: 'patchApply', titleKey: 'patchApply', descKey: 'patchApplyDesc', accent: '#6366f1' },
  {
    kind: 'tableCompare',
    titleKey: 'tableCompare',
    descKey: 'tableCompareDesc',
    accent: '#14b8a6',
    formatHints: ['.xlsx', '.csv', '.jsonl', '.parquet', '.db', '.sqlite', '.sql'],
  },
  { kind: 'hexCompare', titleKey: 'hexCompare', descKey: 'hexCompareDesc', accent: '#8b5cf6' },
  {
    kind: 'pictureCompare',
    titleKey: 'pictureCompare',
    descKey: 'pictureCompareDesc',
    accent: '#ec4899',
    formatHints: ['PNG / SVG', 'TIFF / GIF', '.wav', '.mp4 / .webm'],
  },
  { kind: 'registryCompare', accent: '#d97706' },
  { kind: 'gitCompare', titleKey: 'gitCompare', descKey: 'gitCompareDesc', accent: '#f97316' },
];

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

function sessionCardDesc(card: SessionCardDef): string {
  if (card.kind === 'textEdit') {
    return tr(
      '独立单文件代码与文本编辑器，支持语法高亮、查找替换、书签、宏与编码/换行符转换',
      'Standalone code & text editor with syntax highlighting, find & replace, bookmarks, macros, and encoding/EOL conversion',
    );
  }
  if (card.kind === 'registryCompare') {
    return tr(
      '对比 .reg 注册表导出文件或 Windows 实时注册表分支，支持键值编辑与双向同步',
      'Compare .reg export files or live Windows registry hives with typed value editing and sync',
    );
  }
  return card.descKey ? t(card.descKey) : '';
}

const visibleSessionCards = computed(() =>
  props.isMacAppStore
    ? SESSION_CARDS.filter((c) => c.kind !== 'gitCompare')
    : SESSION_CARDS,
);

const filteredSessions = computed(() => {
  const q = searchQuery.value.trim().toLowerCase();
  const eligible = props.isMacAppStore
    ? props.sessions.filter((s) => s.kind !== 'gitCompare')
    : props.sessions;
  const base = !q
    ? [...eligible]
    : eligible.filter(
        (s) =>
          s.name.toLowerCase().includes(q) ||
          s.folder.toLowerCase().includes(q) ||
          s.leftPath.toLowerCase().includes(q) ||
          s.rightPath.toLowerCase().includes(q) ||
          (s.basePath ?? '').toLowerCase().includes(q),
      );
  return base.sort((a, b) => Number(Boolean(b.pinned)) - Number(Boolean(a.pinned)));
});

const filteredRecents = computed(() => {
  const q = searchQuery.value.trim().toLowerCase();
  const eligible = props.isMacAppStore
    ? props.recents.filter((r) => r.kind !== 'gitCompare')
    : props.recents;
  if (!q) return eligible;
  return eligible.filter(
    (r) =>
      r.leftPath.toLowerCase().includes(q) ||
      r.rightPath.toLowerCase().includes(q) ||
      (r.basePath ?? '').toLowerCase().includes(q) ||
      sessionKindLabel(r.kind).toLowerCase().includes(q),
  );
});

function formatRecentSummary(r: RecentComparison): string {
  const l = basename(r.leftPath) || r.leftPath;
  const rr = basename(r.rightPath) || r.rightPath;
  if (r.kind === 'textEdit') {
    return l || sessionKindLabel(r.kind);
  }
  if (r.kind === 'gitCompare') {
    return rr ? `${l} (${rr})` : l;
  }
  if (r.basePath) {
    const b = basename(r.basePath) || r.basePath;
    return `${l} / ${b} / ${rr}`;
  }
  return `${l} ⇄ ${rr}`;
}

function formatRecentTooltip(r: RecentComparison): string {
  const lines = [`[${sessionKindLabel(r.kind)}]`, `L: ${r.leftPath || '-'}`];
  if (r.basePath) lines.push(`B: ${r.basePath}`);
  if (r.kind !== 'textEdit') lines.push(`R: ${r.rightPath || '-'}`);
  return lines.join('\n');
}

function formatSessionTooltip(s: SavedSession): string {
  const lines = [`${s.name} (${sessionKindLabel(s.kind)})`, `L: ${s.leftPath || '-'}`];
  if (s.basePath) lines.push(`B: ${s.basePath}`);
  if (s.kind !== 'textEdit') lines.push(`R: ${s.rightPath || '-'}`);
  if (s.notes) lines.push(s.notes);
  return lines.join('\n');
}

function formatRelativeTime(iso: string): string {
  if (!iso) return '';
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return t('timeJustNow');
  if (diffSec < 3600) {
    return t('timeMinsAgo', { n: Math.floor(diffSec / 60) });
  }
  if (diffSec < 86400) {
    return t('timeHoursAgo', { n: Math.floor(diffSec / 3600) });
  }
  const d = Math.floor(diffSec / 86400);
  if (d < 30) return t('timeDaysAgo', { n: d });
  const dt = new Date(ts);
  return `${dt.getMonth() + 1}/${dt.getDate()}`;
}
</script>

<template>
  <div class="home-layout">
    <!-- Left Saved Sessions & History Sidebar (Classic Beyond Compare Home) -->
    <aside class="home-sidebar">
      <div class="hs-search">
        <Icon name="search" :size="14" style="color: var(--text-muted)" />
        <input
          v-model="searchQuery"
          class="hs-search-input"
          :placeholder="t('searchPlaceholder')"
          :aria-label="t('searchPlaceholder')"
        />
        <button
          v-if="searchQuery"
          class="hs-clear-btn"
          type="button"
          :title="t('close')"
          :aria-label="t('close')"
          @click="searchQuery = ''"
        >
          <Icon name="close" :size="11" />
        </button>
      </div>

      <div class="hs-section">
        <div class="hs-title">
          <span>{{ t('savedWorkspaces') }}</span>
          <div class="hs-title-right">
            <button
              class="hs-mini-btn"
              type="button"
              :title="t('saveWorkspaceTitle')"
              @click="emit('save-workspace')"
            >
              {{ t('saveWorkspaceBtn') }}
            </button>
            <span class="stat-pill">{{ filteredWorkspaces.length }}</span>
          </div>
        </div>
        <div v-if="filteredWorkspaces.length === 0" class="hs-empty">
          {{ t('savedWorkspacesEmpty') }}
        </div>
        <div
          v-for="ws in filteredWorkspaces"
          :key="ws.id"
          class="hs-item"
          tabindex="0"
          role="button"
          @click="emit('open-workspace', ws)"
          @keydown.enter="emit('open-workspace', ws)"
          @keydown.space.prevent="emit('open-workspace', ws)"
        >
          <Icon name="folderCompare" :size="14" />
          <div class="hs-item-body">
            <div class="hs-item-name">{{ ws.name }}</div>
            <div class="hs-item-sub">{{ ws.tabs.length }} {{ t('workspaceTabsUnit') }}</div>
          </div>
          <div class="hs-item-actions">
            <button
              class="hs-del"
              type="button"
              :title="t('deleteWorkspaceTitle')"
              :aria-label="t('deleteWorkspaceTitle')"
              @click.stop="emit('delete-workspace', ws.id)"
            >
              <Icon name="trash" :size="12" />
            </button>
          </div>
        </div>
      </div>

      <div class="hs-section">
        <div class="hs-title">
          <span>{{ t('savedSessions') }}</span>
          <div class="hs-title-right">
            <button
              v-if="sessions.length > 0"
              class="hs-mini-btn"
              :class="{ active: groupByFolder }"
              type="button"
              :title="t('sessionGroupByFolderTitle')"
              @click="groupByFolder = !groupByFolder"
            >
              {{ t('sessionGroupBtn') }}
            </button>
            <button
              class="hs-mini-btn"
              type="button"
              :title="t('homeImportTitle')"
              @click="emit('import-sessions')"
            >
              {{ t('homeImportBtn') }}
            </button>
            <button
              v-if="sessions.length > 0"
              class="hs-mini-btn"
              type="button"
              :title="t('homeExportTitle')"
              @click="emit('export-sessions')"
            >
              {{ t('homeExportBtn') }}
            </button>
            <span class="stat-pill">{{ filteredSessions.length }}</span>
          </div>
        </div>
        <div v-if="filteredSessions.length === 0" class="hs-empty">
          {{ t('savedSessionsEmpty') }}
        </div>
        <template v-else-if="groupByFolder">
          <div v-for="grp in groupedSessions" :key="grp.folder" class="hs-folder-group">
            <button type="button" class="hs-folder-head" @click="toggleSessionFolder(grp.folder)">
              <span>{{ collapsedSessionFolders.has(grp.folder) ? '▸' : '▾' }} {{ grp.folder }}</span>
              <span class="stat-pill">{{ grp.items.length }}</span>
            </button>
            <template v-if="!collapsedSessionFolders.has(grp.folder)">
              <div
                v-for="s in grp.items"
                :key="s.id"
                class="hs-item"
                :class="{ pinned: s.pinned }"
                :title="formatSessionTooltip(s)"
                tabindex="0"
                role="button"
                @click="emit('open-saved', s)"
                @keydown.enter="emit('open-saved', s)"
                @keydown.space.prevent="emit('open-saved', s)"
              >
                <Icon :name="sessionIconName(s.kind)" :size="14" />
                <div class="hs-item-body">
                  <div class="hs-item-name">
                    <span v-if="s.pinned" class="hs-pin-dot" :title="t('pinSession')">★</span>
                    {{ s.name }}
                  </div>
                  <div class="hs-item-sub">
                    {{ basename(s.leftPath) || s.leftPath }} ⇄ {{ basename(s.rightPath) || s.rightPath }}
                  </div>
                </div>
                <div class="hs-item-actions">
                  <button
                    class="hs-act"
                    :class="{ active: s.pinned }"
                    type="button"
                    :title="s.pinned ? t('unpinSession') : t('pinSession')"
                    :aria-label="s.pinned ? t('unpinSession') : t('pinSession')"
                    @click.stop="emit('toggle-pin-saved', s)"
                  >
                    <Icon name="pin" :size="12" />
                  </button>
                  <button
                    class="hs-del"
                    type="button"
                    :title="t('deleteSessionTitle')"
                    :aria-label="t('deleteSessionTitle')"
                    @click.stop="emit('delete-saved', s.id)"
                  >
                    <Icon name="trash" :size="12" />
                  </button>
                </div>
              </div>
            </template>
          </div>
        </template>
        <div
          v-else
          v-for="s in filteredSessions"
          :key="s.id"
          class="hs-item"
          :class="{ pinned: s.pinned }"
          :title="formatSessionTooltip(s)"
          tabindex="0"
          role="button"
          @click="emit('open-saved', s)"
          @keydown.enter="emit('open-saved', s)"
          @keydown.space.prevent="emit('open-saved', s)"
        >
          <Icon :name="sessionIconName(s.kind)" :size="14" />
          <div class="hs-item-body">
            <div class="hs-item-name">
              <span v-if="s.pinned" class="hs-pin-dot" :title="t('pinSession')">★</span>
              {{ s.name }}
            </div>
            <div class="hs-item-sub">
              {{ basename(s.leftPath) || s.leftPath }} ⇄ {{ basename(s.rightPath) || s.rightPath }}
            </div>
          </div>
          <div class="hs-item-actions">
            <button
              class="hs-act"
              :class="{ active: s.pinned }"
              type="button"
              :title="s.pinned ? t('unpinSession') : t('pinSession')"
              :aria-label="s.pinned ? t('unpinSession') : t('pinSession')"
              @click.stop="emit('toggle-pin-saved', s)"
            >
              <Icon name="pin" :size="12" />
            </button>
            <button
              class="hs-del"
              type="button"
              :title="t('deleteSessionTitle')"
              :aria-label="t('deleteSessionTitle')"
              @click.stop="emit('delete-saved', s.id)"
            >
              <Icon name="trash" :size="12" />
            </button>
          </div>
        </div>
      </div>

      <div class="hs-section">
        <div class="hs-title">
          <span>{{ t('recentSessions') }}</span>
          <div class="hs-title-right">
            <button
              v-if="recents.length > 0"
              class="hs-mini-btn danger"
              type="button"
              :title="t('homeClearRecentsTitle')"
              @click="emit('clear-recents')"
            >
              {{ t('homeClearBtn') }}
            </button>
            <span class="stat-pill">{{ filteredRecents.length }}</span>
          </div>
        </div>
        <div v-if="filteredRecents.length === 0" class="hs-empty">{{ t('recentSessionsEmpty') }}</div>
        <div
          v-for="r in filteredRecents"
          :key="r.id"
          class="hs-item"
          :title="formatRecentTooltip(r)"
          tabindex="0"
          role="button"
          @click="emit('open-recent', r)"
          @keydown.enter="emit('open-recent', r)"
          @keydown.space.prevent="emit('open-recent', r)"
        >
          <Icon :name="sessionIconName(r.kind)" :size="14" />
          <div class="hs-item-body">
            <div class="hs-item-name">{{ formatRecentSummary(r) }}</div>
            <div class="hs-item-sub hs-recent-meta">
              <span>{{ sessionKindLabel(r.kind) }}</span>
              <span v-if="r.openedAt" class="hs-time">{{ formatRelativeTime(r.openedAt) }}</span>
            </div>
          </div>
          <div class="hs-item-actions">
            <button
              class="hs-act"
              type="button"
              :title="t('saveRecentAsSession')"
              :aria-label="t('saveRecentAsSession')"
              @click.stop="emit('save-recent', r)"
            >
              <Icon name="save" :size="12" />
            </button>
            <button
              class="hs-del"
              type="button"
              :title="t('homeRemoveRecentTitle')"
              :aria-label="t('homeRemoveRecentTitle')"
              @click.stop="emit('delete-recent', r.id)"
            >
              <Icon name="close" :size="11" />
            </button>
          </div>
        </div>
      </div>
    </aside>

    <!-- Right Session Launcher Grid -->
    <main class="home-main">
      <div class="hero-banner">
        <div>
          <h1 class="hero-title">{{ t('appName') }}</h1>
          <p class="hero-sub">
            {{ t('homeHeroSub') }}
          </p>
        </div>
        <div class="hero-badges">
          <span class="stat-pill blue">{{ t('heroBadgeRust') }}</span>
          <span class="stat-pill green">{{ t('heroBadgeModes') }}</span>
          <span class="stat-pill purple">{{ t('heroBadgeOffline') }}</span>
        </div>
      </div>

      <!-- Dismissible Quick Start Onboarding Card -->
      <section v-if="!quickStartDismissed" class="quick-start-card" aria-label="Quick Start">
        <div class="qs-head">
          <div>
            <div class="qs-title">
              <Icon name="sparkle" :size="14" style="color: var(--accent)" />
              <span>{{ t('quickStartTitle') }}</span>
            </div>
            <div class="qs-sub">{{ t('quickStartSubtitle') }}</div>
          </div>
          <button
            class="btn ghost sm"
            type="button"
            :aria-label="t('quickStartDismiss')"
            @click="dismissQuickStart"
          >
            {{ t('quickStartDismiss') }} <Icon name="close" :size="11" />
          </button>
        </div>
        <div class="qs-steps">
          <div class="qs-step">
            <div class="qs-step-title">{{ t('quickStartStep1Title') }}</div>
            <div class="qs-step-desc">{{ t('quickStartStep1Desc') }}</div>
          </div>
          <div class="qs-step">
            <div class="qs-step-title">{{ t('quickStartStep2Title') }}</div>
            <div class="qs-step-desc">{{ t('quickStartStep2Desc') }}</div>
          </div>
          <div class="qs-step">
            <div class="qs-step-title">{{ t('quickStartStep3Title') }}</div>
            <div class="qs-step-desc">{{ t('quickStartStep3Desc') }}</div>
          </div>
        </div>
      </section>

      <div class="cards-section-title">{{ t('newSession') }}</div>
      <div class="session-grid">
        <div
          v-for="card in visibleSessionCards"
          :key="card.kind"
          class="session-card"
          tabindex="0"
          role="button"
          @click="emit('new-session', card.kind)"
          @keydown.enter="emit('new-session', card.kind)"
          @keydown.space.prevent="emit('new-session', card.kind)"
        >
          <div class="sc-top">
            <div class="sc-icon-box" :style="{ color: card.accent, background: `${card.accent}1e` }">
              <Icon :name="sessionIconName(card.kind)" :size="22" />
            </div>
            <button
              class="btn sm ghost sc-demo-btn"
              type="button"
              :title="t('demoBtnTitle')"
              @click.stop="emit('launch-demo', card.kind)"
            >
              <Icon name="sparkle" :size="12" /> {{ t('demoBtn') }}
            </button>
          </div>
          <div class="sc-title">
            {{ sessionKindLabel(card.kind) }}
            <span v-if="card.kind === 'gitCompare' && !isDesktopNative" class="sc-sample-pill">
              {{ t('homeSamplePill') }}
            </span>
          </div>
          <div class="sc-desc">{{ sessionCardDesc(card) }}</div>
          <div
            v-if="card.formatHints && card.formatHints.length > 0"
            class="sc-format-hints"
            :data-testid="`card-formats-${card.kind}`"
          >
            <span v-for="hint in card.formatHints" :key="hint" class="sc-format-chip mono">
              {{ hint }}
            </span>
          </div>
        </div>
      </div>

      <div class="cards-section-title">{{ t('quickTools') }}</div>
      <div class="quick-tools-grid">
        <div
          class="session-card quick-card"
          tabindex="0"
          role="button"
          @click="emit('clipboard-compare')"
          @keydown.enter="emit('clipboard-compare')"
          @keydown.space.prevent="emit('clipboard-compare')"
        >
          <div class="sc-top">
            <div class="sc-icon-box" style="color: #06b6d4; background: rgba(6, 182, 212, 0.14)">
              <Icon name="clipboard" :size="20" />
            </div>
            <span class="stat-pill mono">Ctrl+Shift+V</span>
          </div>
          <div class="sc-title">{{ t('clipboardCompare') }}</div>
          <div class="sc-desc">{{ t('clipboardCompareDesc') }}</div>
        </div>

        <div
          class="session-card quick-card"
          tabindex="0"
          role="button"
          @click="emit('open-duplicates')"
          @keydown.enter="emit('open-duplicates')"
          @keydown.space.prevent="emit('open-duplicates')"
        >
          <div class="sc-top">
            <div class="sc-icon-box" style="color: #a855f7; background: rgba(168, 85, 247, 0.14)">
              <Icon name="duplicate" :size="20" />
            </div>
            <span class="stat-pill purple">SHA-256</span>
          </div>
          <div class="sc-title">{{ t('duplicateFinder') }}</div>
          <div class="sc-desc">{{ t('duplicateFinderDesc') }}</div>
        </div>

        <div
          v-if="shellMenuStatus?.supported"
          class="session-card quick-card"
          tabindex="0"
          role="button"
          @click="!shellMenuBusy && emit('toggle-shell-menu')"
          @keydown.enter="!shellMenuBusy && emit('toggle-shell-menu')"
          @keydown.space.prevent="!shellMenuBusy && emit('toggle-shell-menu')"
        >
          <div class="sc-top">
            <div class="sc-icon-box" style="color: #2563eb; background: rgba(37, 99, 235, 0.14)">
              <Icon name="folderCompare" :size="20" />
            </div>
            <span class="stat-pill" :class="shellMenuStatus.registered ? 'green' : 'blue'">
              {{ shellMenuBusy
                ? t('osContextMenuBusy')
                : shellMenuStatus.registered
                  ? t('osContextMenuEnabled')
                  : t('homeClickToEnable') }}
            </span>
          </div>
          <div class="sc-title">
            {{ t('homeRightClickTitle') }}
          </div>
          <div class="sc-desc">
            {{ t('homeRightClickDesc') }}
          </div>
        </div>
      </div>
    </main>
  </div>
</template>

<style scoped>
.hs-folder-group {
  display: flex;
  flex-direction: column;
  gap: 2px;
  margin-bottom: 4px;
}
.hs-folder-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 4px 8px;
  border: none;
  border-radius: 5px;
  background: var(--bg-surface);
  color: var(--text-secondary);
  font-size: 11.5px;
  font-weight: 600;
  cursor: pointer;
}
.hs-folder-head:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.home-layout {
  display: grid;
  grid-template-columns: 300px 1fr;
  height: 100%;
  min-height: 0;
  overflow: hidden;
}
.home-sidebar {
  background: var(--bg-surface);
  border-right: 1px solid var(--border);
  display: flex;
  flex-direction: column;
  overflow-y: auto;
  padding: 10px;
  gap: 14px;
}
.hs-search {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 0 8px;
  height: 30px;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: 6px;
}
.hs-search-input {
  flex: 1;
  min-width: 0;
  border: none;
  outline: none;
  background: transparent;
  color: var(--text-primary);
  font-size: 12px;
}
.hs-clear-btn {
  border: none;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  padding: 2px;
  border-radius: 4px;
  display: inline-flex;
  align-items: center;
}
.hs-clear-btn:hover {
  color: var(--text-primary);
  background: var(--bg-hover);
}
.hs-section {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.hs-title {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 11.5px;
  font-weight: 700;
  color: var(--text-secondary);
  text-transform: uppercase;
  padding: 2px 4px;
}
.hs-empty {
  font-size: 12px;
  color: var(--text-muted);
  padding: 8px 6px;
  line-height: 1.55;
}
.hs-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 7px 8px;
  border-radius: 6px;
  cursor: pointer;
  transition: background 0.12s ease;
  outline: none;
}
.hs-item:hover,
.hs-item:focus-visible {
  background: var(--bg-hover);
}
.hs-item.pinned {
  background: var(--accent-soft);
}
.hs-item-body {
  flex: 1;
  min-width: 0;
}
.hs-item-name {
  font-weight: 600;
  font-size: 12.2px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.hs-pin-dot {
  color: var(--diff-amber);
  margin-right: 3px;
  font-size: 11px;
}
.hs-item-sub {
  font-size: 11px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.hs-recent-meta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.hs-time {
  flex-shrink: 0;
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  opacity: 0.9;
}
.hs-item-actions {
  display: flex;
  align-items: center;
  gap: 2px;
  flex-shrink: 0;
}
.hs-act,
.hs-del {
  border: none;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  padding: 4px;
  border-radius: 4px;
  opacity: 0;
  transition: opacity 0.12s ease, background 0.12s ease, color 0.12s ease;
}
.hs-item:hover .hs-act,
.hs-item:hover .hs-del,
.hs-item:focus-within .hs-act,
.hs-item:focus-within .hs-del,
.hs-act.active {
  opacity: 1;
}
.hs-act:hover {
  background: var(--accent-soft);
  color: var(--accent);
}
.hs-act.active {
  color: var(--diff-amber);
}
.hs-del:hover {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}

.home-main {
  overflow-y: auto;
  padding: 22px 28px;
  display: flex;
  flex-direction: column;
  gap: 18px;
}
.hero-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
  padding: 18px 22px;
  border-radius: 10px;
  background: var(--bg-surface);
  border: 1px solid var(--border);
}
.hero-title {
  margin: 0 0 4px 0;
  font-size: 20px;
  font-weight: 700;
  letter-spacing: -0.02em;
}
.hero-sub {
  margin: 0;
  color: var(--text-secondary);
  font-size: 12.5px;
}
.hero-badges {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}
.cards-section-title {
  font-size: 12px;
  font-weight: 700;
  color: var(--text-secondary);
  text-transform: uppercase;
  letter-spacing: 0.04em;
}
.session-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(250px, 1fr));
  gap: 12px;
}
.quick-tools-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(300px, 1fr));
  gap: 12px;
}
.quick-card {
  border-style: dashed;
}
.session-card {
  background: var(--bg-surface);
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 15px 16px;
  cursor: pointer;
  display: flex;
  flex-direction: column;
  gap: 9px;
  outline: none;
  transition: transform 0.14s ease, border-color 0.14s ease, background 0.14s ease;
}
.session-card:hover,
.session-card:focus-visible {
  transform: translateY(-2px);
  border-color: var(--accent);
  background: var(--bg-elevated);
}
.sc-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.sc-icon-box {
  width: 40px;
  height: 40px;
  border-radius: 9px;
  display: flex;
  align-items: center;
  justify-content: center;
}
.sc-demo-btn {
  color: var(--accent-text);
}
.sc-title {
  font-weight: 700;
  font-size: 14px;
  display: flex;
  align-items: center;
  gap: 6px;
}
.sc-sample-pill {
  font-size: 11px;
  font-weight: 600;
  padding: 2px 7px;
  border-radius: 999px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  border: 1px solid var(--diff-amber);
}
.sc-desc {
  font-size: 12px;
  color: var(--text-secondary);
  line-height: 1.5;
}
.sc-format-hints {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  margin-top: auto;
  padding-top: 2px;
}
.sc-format-chip {
  font-size: 10.5px;
  line-height: 1.35;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--bg-elevated);
  border: 1px solid var(--border-subtle);
  color: var(--text-muted);
  white-space: nowrap;
}
.hs-title-right {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
.hs-mini-btn {
  border: 1px solid var(--border);
  background: var(--bg-panel);
  color: var(--text-secondary);
  border-radius: 5px;
  padding: 2px 7px;
  font-size: 11px;
  cursor: pointer;
  line-height: 1.45;
}
.hs-mini-btn:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
  border-color: var(--border-strong);
}
.hs-mini-btn.danger:hover {
  background: var(--diff-red-bg);
  color: var(--diff-red);
  border-color: var(--diff-red);
}
.quick-start-card {
  background: color-mix(in srgb, var(--accent-soft) 24%, var(--bg-surface));
  border: 1px solid color-mix(in srgb, var(--accent) 26%, var(--border));
  border-radius: 10px;
  padding: 14px 18px;
  margin-bottom: 18px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.qs-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 10px;
}
.qs-title {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 13.5px;
  font-weight: 700;
  color: var(--text-primary);
}
.qs-sub {
  font-size: 12px;
  color: var(--text-secondary);
  margin-top: 3px;
}
.qs-steps {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(210px, 1fr));
  gap: 14px 20px;
  padding-top: 10px;
  border-top: 1px solid color-mix(in srgb, var(--accent) 16%, var(--border));
}
.qs-step {
  padding: 2px 4px;
}
.qs-step-title {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text-primary);
  margin-bottom: 4px;
}
.qs-step-desc {
  font-size: 12px;
  color: var(--text-secondary);
  line-height: 1.55;
}
</style>
