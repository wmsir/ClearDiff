<script setup lang="ts">
import { computed, ref } from 'vue';
import Icon from './Icon.vue';
import { t } from '../i18n';
import {
  filterSemanticEntries,
  type SemanticChangeKind,
  type SemanticDiffEntry,
  type SemanticDiffResult,
  type SemanticSymbolKind,
} from '../utils/semanticDiff';

const props = defineProps<{
  result: SemanticDiffResult | null;
  hideCosmetic: boolean;
  activeEntryId?: string | null;
  loading?: boolean;
}>();

const emit = defineEmits<{
  (e: 'toggle-hide-cosmetic'): void;
  (e: 'jump', entry: SemanticDiffEntry): void;
  (e: 'close'): void;
}>();

type SummaryFilterKey = 'moved' | 'renamed' | 'modified' | 'added' | 'deleted' | 'cosmeticOnly' | null;

const selectedFilter = ref<SummaryFilterKey>(null);

function toggleFilter(key: Exclude<SummaryFilterKey, null>) {
  selectedFilter.value = selectedFilter.value === key ? null : key;
}

const summaryCounts = computed(() => {
  const s = props.result?.summary;
  return {
    moved: (s?.moved ?? 0) + (s?.movedAndModified ?? 0),
    renamed: s?.renamed ?? 0,
    modified: s?.modified ?? 0,
    added: s?.added ?? 0,
    deleted: s?.deleted ?? 0,
    cosmeticOnly: s?.cosmeticOnly ?? 0,
    unchanged: s?.unchanged ?? 0,
  };
});

interface SummaryPill {
  key: Exclude<SummaryFilterKey, null>;
  labelKey: string;
  count: number;
  tone: string;
}

const summaryPills = computed<SummaryPill[]>(() => [
  { key: 'moved', labelKey: 'text.semantic.moved', count: summaryCounts.value.moved, tone: 'moved' },
  { key: 'renamed', labelKey: 'text.semantic.renamed', count: summaryCounts.value.renamed, tone: 'renamed' },
  { key: 'modified', labelKey: 'text.semantic.modified', count: summaryCounts.value.modified, tone: 'modified' },
  { key: 'added', labelKey: 'text.semantic.added', count: summaryCounts.value.added, tone: 'added' },
  { key: 'deleted', labelKey: 'text.semantic.deleted', count: summaryCounts.value.deleted, tone: 'deleted' },
  { key: 'cosmeticOnly', labelKey: 'text.semantic.cosmetic', count: summaryCounts.value.cosmeticOnly, tone: 'cosmetic' },
]);

function flattenTree(entries: readonly SemanticDiffEntry[], out: SemanticDiffEntry[]): void {
  for (const entry of entries) {
    out.push(entry);
    if (entry.children && entry.children.length > 0) {
      flattenTree(entry.children, out);
    }
  }
}

function matchesFilter(change: SemanticChangeKind, filter: SummaryFilterKey): boolean {
  if (!filter) return true;
  if (filter === 'moved') return change === 'moved' || change === 'movedAndModified';
  return change === filter;
}

const visibleEntries = computed<SemanticDiffEntry[]>(() => {
  if (!props.result || props.result.entries.length === 0) return [];
  const filteredTree = filterSemanticEntries(props.result.entries, {
    hideCosmeticOnly: props.hideCosmetic,
  });
  const flat: SemanticDiffEntry[] = [];
  flattenTree(filteredTree, flat);
  if (!selectedFilter.value) return flat;
  return flat.filter((entry) => matchesFilter(entry.change, selectedFilter.value));
});

function symbolGlyph(kind: SemanticSymbolKind): string {
  switch (kind) {
    case 'function':
      return 'ƒ';
    case 'method':
      return 'm';
    case 'class':
      return 'C';
    case 'struct':
      return 'S';
    case 'interface':
      return 'I';
    case 'trait':
      return 'T';
    case 'impl':
      return '⚙';
    case 'enum':
      return 'E';
    case 'rule':
      return '§';
    case 'section':
      return '#';
    case 'statement':
      return '·';
  }
}

function changeLabel(change: SemanticChangeKind): string {
  switch (change) {
    case 'moved':
      return t('text.semantic.moved');
    case 'movedAndModified':
      return `${t('text.semantic.moved')} · ${t('text.semantic.modified')}`;
    case 'renamed':
      return t('text.semantic.renamed');
    case 'modified':
      return t('text.semantic.modified');
    case 'cosmeticOnly':
      return t('text.semantic.cosmetic');
    case 'added':
      return t('text.semantic.added');
    case 'deleted':
      return t('text.semantic.deleted');
    case 'unchanged':
      return t('text.semantic.unchanged');
  }
}

function changeTone(change: SemanticChangeKind): string {
  switch (change) {
    case 'moved':
    case 'movedAndModified':
      return 'moved';
    case 'renamed':
      return 'renamed';
    case 'modified':
      return 'modified';
    case 'cosmeticOnly':
      return 'cosmetic';
    case 'added':
      return 'added';
    case 'deleted':
      return 'deleted';
    case 'unchanged':
      return 'unchanged';
  }
}

function displayName(entry: SemanticDiffEntry): string {
  if (
    entry.change === 'renamed' &&
    entry.leftName &&
    entry.rightName &&
    entry.leftName !== entry.rightName
  ) {
    return `${entry.leftName} → ${entry.rightName}`;
  }
  return entry.name;
}

function lineRangeLabel(entry: SemanticDiffEntry): string {
  const parts: string[] = [];
  if (entry.leftRange) parts.push(`L${entry.leftRange.startLine}`);
  if (entry.rightRange) parts.push(`R${entry.rightRange.startLine}`);
  return parts.join(' / ');
}
</script>

<template>
  <aside
    class="so-drawer"
    data-testid="semantic-outline-drawer"
    :aria-label="t('text.semantic.title')"
  >
    <header class="so-header">
      <div class="so-header-title">
        <h2 class="so-heading">{{ t('text.semantic.title') }}</h2>
        <span v-if="result && result.language !== 'generic'" class="so-lang-badge">
          {{ result.language }}
        </span>
      </div>
      <button
        type="button"
        class="btn ghost sm so-close-btn"
        data-testid="semantic-drawer-close"
        :title="t('close')"
        :aria-label="t('close')"
        @click="emit('close')"
      >
        <Icon name="close" :size="13" />
      </button>
    </header>

    <div class="so-controls">
      <div class="so-summary-grid" role="group" :aria-label="t('text.semantic.title')">
        <button
          v-for="pill in summaryPills"
          :key="pill.key"
          type="button"
          class="so-pill"
          :class="[`tone-${pill.tone}`, { active: selectedFilter === pill.key, zero: pill.count === 0 }]"
          :data-testid="`semantic-filter-${pill.key}`"
          :aria-pressed="selectedFilter === pill.key"
          @click="toggleFilter(pill.key)"
        >
          <span class="so-pill-label">{{ t(pill.labelKey) }}</span>
          <span class="so-pill-count">{{ pill.count }}</span>
        </button>
      </div>

      <label class="so-cosmetic-toggle">
        <input
          type="checkbox"
          data-testid="semantic-hide-cosmetic"
          :checked="hideCosmetic"
          @change="emit('toggle-hide-cosmetic')"
        />
        <span>{{ t('text.semantic.hideCosmetic') }}</span>
      </label>
    </div>

    <div class="so-body">
      <div v-if="loading" class="so-empty" role="status">
        {{ t('gitLoading') }}
      </div>
      <div v-else-if="visibleEntries.length === 0" class="so-empty" data-testid="semantic-empty-state">
        {{ t('text.semantic.empty') }}
      </div>
      <ul v-else class="so-list" role="list">
        <li v-for="entry in visibleEntries" :key="entry.id" class="so-list-item">
          <button
            type="button"
            class="so-item"
            :class="[`tone-${changeTone(entry.change)}`, { active: activeEntryId === entry.id }]"
            :style="{ paddingInlineStart: `${10 + Math.min(entry.depth, 5) * 12}px` }"
            :data-testid="`semantic-entry-${entry.id}`"
            :title="entry.signature || entry.qualifiedName"
            @click="emit('jump', entry)"
          >
            <span class="so-kind-glyph" aria-hidden="true">{{ symbolGlyph(entry.kind) }}</span>
            <span class="so-entry-main">
              <span class="so-entry-name">{{ displayName(entry) }}</span>
              <span class="so-entry-meta">
                <span class="so-entry-lines">{{ lineRangeLabel(entry) }}</span>
                <span class="so-change-badge" :class="`tone-${changeTone(entry.change)}`">
                  {{ changeLabel(entry.change) }}
                </span>
              </span>
            </span>
          </button>
        </li>
      </ul>
    </div>
  </aside>
</template>

<style scoped>
.so-drawer {
  width: clamp(236px, 26%, 308px);
  min-width: 224px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  min-height: 0;
  background: var(--bg-surface);
  border-inline-end: 1px solid var(--border);
  color: var(--text-primary);
}

.so-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 7px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}

.so-header-title {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.so-heading {
  margin: 0;
  font-size: 12.5px;
  font-weight: 700;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.so-lang-badge {
  font-family: var(--font-mono);
  font-size: 11px;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--accent-soft);
  color: var(--accent-text);
  text-transform: lowercase;
  flex-shrink: 0;
}

.so-close-btn {
  min-width: 24px;
  min-height: 24px;
  padding: 0 5px;
  justify-content: center;
}

.so-controls {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 8px 10px;
  border-bottom: 1px solid var(--border);
  background: var(--bg-panel);
  flex-shrink: 0;
}

.so-summary-grid {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
}

.so-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-height: 24px;
  padding: 2px 7px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  color: var(--text-primary);
  font-family: inherit;
  font-size: 11.2px;
  font-weight: 500;
  cursor: pointer;
  transition: background 0.12s ease, border-color 0.12s ease, color 0.12s ease;
}

.so-pill:hover {
  background: var(--bg-hover);
  border-color: var(--border-strong);
}

.so-pill:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 2px;
}

.so-pill.zero {
  opacity: 0.62;
}

.so-pill.active {
  border-color: var(--accent);
  background: var(--accent-soft);
  color: var(--accent-text);
  font-weight: 600;
  opacity: 1;
}

.so-pill-count {
  font-family: var(--font-mono);
  font-size: 11px;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
}

.so-pill.tone-moved:not(.zero) .so-pill-count {
  color: var(--diff-moved);
}
.so-pill.tone-renamed:not(.zero) .so-pill-count {
  color: var(--diff-purple);
}
.so-pill.tone-modified:not(.zero) .so-pill-count {
  color: var(--diff-blue);
}
.so-pill.tone-added:not(.zero) .so-pill-count {
  color: var(--diff-green);
}
.so-pill.tone-deleted:not(.zero) .so-pill-count {
  color: var(--diff-red);
}
.so-pill.tone-cosmetic:not(.zero) .so-pill-count {
  color: var(--diff-amber);
}

.so-cosmetic-toggle {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  color: var(--text-secondary);
  cursor: pointer;
  user-select: none;
}

.so-cosmetic-toggle input {
  margin: 0;
  accent-color: var(--accent);
}

.so-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 6px;
}

.so-empty {
  padding: 24px 12px;
  text-align: center;
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.5;
}

.so-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.so-list-item {
  margin: 0;
  padding: 0;
}

.so-item {
  display: flex;
  align-items: flex-start;
  gap: 7px;
  width: 100%;
  min-height: 30px;
  padding: 5px 8px;
  border: 1px solid transparent;
  border-radius: 6px;
  background: transparent;
  color: var(--text-primary);
  font-family: inherit;
  font-size: 12px;
  text-align: start;
  cursor: pointer;
  transition: background 0.12s ease, border-color 0.12s ease;
}

.so-item:hover {
  background: var(--bg-hover);
}

.so-item:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}

.so-item.active {
  background: var(--accent-soft);
  border-color: var(--accent);
}

.so-item.tone-unchanged {
  opacity: 0.78;
}

.so-kind-glyph {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  border-radius: 4px;
  background: var(--bg-elevated);
  color: var(--text-secondary);
  font-family: var(--font-mono);
  font-size: 11px;
  font-weight: 700;
  flex-shrink: 0;
  margin-top: 1px;
}

.so-entry-main {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}

.so-entry-name {
  font-family: var(--font-mono);
  font-size: 11.8px;
  font-weight: 600;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.so-entry-meta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}

.so-entry-lines {
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}

.so-change-badge {
  font-size: 11px;
  font-weight: 600;
  padding: 0 6px;
  border-radius: 999px;
  white-space: nowrap;
  flex-shrink: 0;
}

.so-change-badge.tone-moved {
  background: var(--diff-moved-bg);
  color: var(--diff-moved);
}
.so-change-badge.tone-renamed {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.so-change-badge.tone-modified {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.so-change-badge.tone-added {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.so-change-badge.tone-deleted {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.so-change-badge.tone-cosmetic {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.so-change-badge.tone-unchanged {
  background: var(--bg-elevated);
  color: var(--text-secondary);
}
</style>
