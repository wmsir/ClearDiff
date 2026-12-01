<script setup lang="ts">
import { computed, ref } from 'vue';
import Icon from './Icon.vue';
import { t } from '../i18n';
import type { RecentComparison, SavedSession, SessionKind } from '../api/types';
import { basename } from '../utils/format';

const props = defineProps<{
  sessions: SavedSession[];
  recents: RecentComparison[];
  platformLabel: string;
}>();

const emit = defineEmits<{
  (e: 'new-session', kind: SessionKind): void;
  (e: 'launch-demo', kind: SessionKind): void;
  (e: 'open-saved', session: SavedSession): void;
  (e: 'delete-saved', id: string): void;
  (e: 'open-recent', recent: RecentComparison): void;
  (e: 'clipboard-compare'): void;
  (e: 'open-duplicates'): void;
}>();

const searchQuery = ref('');

interface SessionCardDef {
  kind: SessionKind;
  titleKey: string;
  descKey: string;
  accent: string;
}

const SESSION_CARDS: SessionCardDef[] = [
  { kind: 'folderCompare', titleKey: 'folderCompare', descKey: 'folderCompareDesc', accent: '#3b82f6' },
  { kind: 'folderSync', titleKey: 'folderSync', descKey: 'folderSyncDesc', accent: '#10b981' },
  { kind: 'textCompare', titleKey: 'textCompare', descKey: 'textCompareDesc', accent: '#ef4444' },
  { kind: 'textMerge', titleKey: 'textMerge', descKey: 'textMergeDesc', accent: '#f59e0b' },
  { kind: 'tableCompare', titleKey: 'tableCompare', descKey: 'tableCompareDesc', accent: '#14b8a6' },
  { kind: 'hexCompare', titleKey: 'hexCompare', descKey: 'hexCompareDesc', accent: '#8b5cf6' },
  { kind: 'pictureCompare', titleKey: 'pictureCompare', descKey: 'pictureCompareDesc', accent: '#ec4899' },
  { kind: 'gitCompare', titleKey: 'gitCompare', descKey: 'gitCompareDesc', accent: '#f97316' },
];

const filteredSessions = computed(() => {
  const q = searchQuery.value.trim().toLowerCase();
  if (!q) return props.sessions;
  return props.sessions.filter(
    (s) =>
      s.name.toLowerCase().includes(q) ||
      s.leftPath.toLowerCase().includes(q) ||
      s.rightPath.toLowerCase().includes(q),
  );
});

const filteredRecents = computed(() => {
  const q = searchQuery.value.trim().toLowerCase();
  if (!q) return props.recents;
  return props.recents.filter(
    (r) => r.leftPath.toLowerCase().includes(q) || r.rightPath.toLowerCase().includes(q),
  );
});
</script>

<template>
  <div class="home-layout">
    <!-- Left Saved Sessions & History Sidebar (Classic Beyond Compare Home) -->
    <aside class="home-sidebar">
      <div class="hs-search">
        <Icon name="search" :size="14" style="color: var(--text-muted)" />
        <input v-model="searchQuery" class="hs-search-input" :placeholder="t('searchPlaceholder')" />
      </div>

      <div class="hs-section">
        <div class="hs-title">
          <span>{{ t('savedSessions') }}</span>
          <span class="stat-pill">{{ filteredSessions.length }}</span>
        </div>
        <div v-if="filteredSessions.length === 0" class="hs-empty">
          暂无保存的会话，在任意对比页点击「保存会话」可一键收藏
        </div>
        <div
          v-for="s in filteredSessions"
          :key="s.id"
          class="hs-item"
          @click="emit('open-saved', s)"
        >
          <Icon :name="s.kind" :size="14" />
          <div class="hs-item-body">
            <div class="hs-item-name">{{ s.name }}</div>
            <div class="hs-item-sub">{{ basename(s.leftPath) }} ⇄ {{ basename(s.rightPath) }}</div>
          </div>
          <button
            class="hs-del"
            title="删除会话"
            @click.stop="emit('delete-saved', s.id)"
          >
            <Icon name="trash" :size="12" />
          </button>
        </div>
      </div>

      <div class="hs-section">
        <div class="hs-title">
          <span>{{ t('recentSessions') }}</span>
          <span class="stat-pill">{{ filteredRecents.length }}</span>
        </div>
        <div v-if="filteredRecents.length === 0" class="hs-empty">尚无历史对比记录</div>
        <div
          v-for="r in filteredRecents"
          :key="r.id"
          class="hs-item"
          @click="emit('open-recent', r)"
        >
          <Icon :name="r.kind" :size="14" />
          <div class="hs-item-body">
            <div class="hs-item-name">{{ basename(r.leftPath) || r.leftPath }} ⇄ {{ basename(r.rightPath) || r.rightPath }}</div>
            <div class="hs-item-sub">{{ t(r.kind) }}</div>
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
            {{ t('appSubtitle') }} · 支持 macOS / Windows / 鸿蒙 PC / Linux ({{ platformLabel }})
          </p>
        </div>
        <div class="hero-badges">
          <span class="stat-pill blue">Rust 原生多核引擎</span>
          <span class="stat-pill green">8 大专业对比会话</span>
          <span class="stat-pill purple">离线零依赖</span>
        </div>
      </div>

      <div class="cards-section-title">{{ t('newSession') }}</div>
      <div class="session-grid">
        <div
          v-for="card in SESSION_CARDS"
          :key="card.kind"
          class="session-card"
          @click="emit('new-session', card.kind)"
        >
          <div class="sc-top">
            <div class="sc-icon-box" :style="{ color: card.accent, background: `${card.accent}1e` }">
              <Icon :name="card.kind" :size="22" />
            </div>
            <button
              class="btn sm ghost sc-demo-btn"
              title="一键加载真实示例数据体验"
              @click.stop="emit('launch-demo', card.kind)"
            >
              <Icon name="sparkle" :size="12" /> 示例
            </button>
          </div>
          <div class="sc-title">{{ t(card.titleKey) }}</div>
          <div class="sc-desc">{{ t(card.descKey) }}</div>
        </div>
      </div>

      <div class="cards-section-title">{{ t('quickTools') }}</div>
      <div class="quick-tools-grid">
        <div class="session-card quick-card" @click="emit('clipboard-compare')">
          <div class="sc-top">
            <div class="sc-icon-box" style="color: #06b6d4; background: rgba(6, 182, 212, 0.14)">
              <Icon name="clipboard" :size="20" />
            </div>
            <span class="stat-pill mono">Ctrl+Shift+V</span>
          </div>
          <div class="sc-title">{{ t('clipboardCompare') }}</div>
          <div class="sc-desc">{{ t('clipboardCompareDesc') }}</div>
        </div>

        <div class="session-card quick-card" @click="emit('open-duplicates')">
          <div class="sc-top">
            <div class="sc-icon-box" style="color: #a855f7; background: rgba(168, 85, 247, 0.14)">
              <Icon name="duplicate" :size="20" />
            </div>
            <span class="stat-pill purple">SHA-256</span>
          </div>
          <div class="sc-title">{{ t('duplicateFinder') }}</div>
          <div class="sc-desc">{{ t('duplicateFinderDesc') }}</div>
        </div>
      </div>
    </main>
  </div>
</template>

<style scoped>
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
  border: none;
  outline: none;
  background: transparent;
  color: var(--text-primary);
  font-size: 12px;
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
  font-size: 11.5px;
  color: var(--text-muted);
  padding: 8px 6px;
  line-height: 1.5;
}
.hs-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 7px 8px;
  border-radius: 6px;
  cursor: pointer;
  transition: background 0.12s ease;
}
.hs-item:hover {
  background: var(--bg-hover);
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
.hs-item-sub {
  font-size: 11px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.hs-del {
  border: none;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  padding: 4px;
  border-radius: 4px;
  opacity: 0;
}
.hs-item:hover .hs-del {
  opacity: 1;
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
  grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
  gap: 12px;
}
.quick-tools-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(320px, 1fr));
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
  transition: transform 0.14s ease, border-color 0.14s ease, background 0.14s ease;
}
.session-card:hover {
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
  color: var(--accent);
}
.sc-title {
  font-weight: 700;
  font-size: 14px;
}
.sc-desc {
  font-size: 12px;
  color: var(--text-secondary);
  line-height: 1.5;
}
</style>
