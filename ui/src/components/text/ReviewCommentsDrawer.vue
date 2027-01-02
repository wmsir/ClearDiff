<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import type { DiffReviewComment } from '../../api/types';

type CommentFilter = 'all' | 'open' | 'resolved';

const AUTHOR_STORAGE_KEY = 'cleardiff.reviewAuthor.v1';

const props = defineProps<{
  comments: DiffReviewComment[];
  activeLeftLine?: number | null;
  activeRightLine?: number | null;
  prefillNonce?: number;
  prefillSide?: 'left' | 'right';
  prefillLineNo?: number | null;
}>();

const emit = defineEmits<{
  (
    e: 'add',
    payload: { side: 'left' | 'right'; lineNo: number; author: string; body: string },
  ): void;
  (e: 'toggle-status', id: string): void;
  (e: 'delete', id: string): void;
  (e: 'jump', side: 'left' | 'right', lineNo: number): void;
  (e: 'close'): void;
}>();

function loadStoredAuthor(): string {
  try {
    const saved = window.localStorage.getItem(AUTHOR_STORAGE_KEY);
    if (saved && saved.trim()) return saved.trim();
  } catch {
    // ignore storage errors
  }
  return 'Reviewer';
}

const filter = ref<CommentFilter>('all');
const draftSide = ref<'left' | 'right'>(
  props.prefillSide ?? (props.activeRightLine != null ? 'right' : 'left'),
);
const draftLineNo = ref<string>(
  String(
    props.prefillLineNo ??
      (draftSide.value === 'right'
        ? (props.activeRightLine ?? props.activeLeftLine ?? 1)
        : (props.activeLeftLine ?? props.activeRightLine ?? 1)),
  ),
);
const draftAuthor = ref<string>(loadStoredAuthor());
const draftBody = ref<string>('');
const bodyInputRef = ref<HTMLTextAreaElement | null>(null);

watch(
  () => props.prefillNonce,
  () => {
    if (props.prefillSide) {
      draftSide.value = props.prefillSide;
    }
    if (props.prefillLineNo != null && props.prefillLineNo >= 1) {
      draftLineNo.value = String(props.prefillLineNo);
    }
    bodyInputRef.value?.focus();
  },
);

watch(
  () => [props.activeLeftLine, props.activeRightLine],
  ([l, r]) => {
    if (draftBody.value.trim()) return;
    if (draftSide.value === 'left' && l != null) {
      draftLineNo.value = String(l);
    } else if (draftSide.value === 'right' && r != null) {
      draftLineNo.value = String(r);
    } else if (l != null) {
      draftSide.value = 'left';
      draftLineNo.value = String(l);
    } else if (r != null) {
      draftSide.value = 'right';
      draftLineNo.value = String(r);
    }
  },
);

watch(draftSide, (side) => {
  if (side === 'left' && props.activeLeftLine != null) {
    draftLineNo.value = String(props.activeLeftLine);
  } else if (side === 'right' && props.activeRightLine != null) {
    draftLineNo.value = String(props.activeRightLine);
  }
});

const openCount = computed<number>(
  () => props.comments.filter((c) => c.status !== 'resolved').length,
);

const resolvedCount = computed<number>(
  () => props.comments.filter((c) => c.status === 'resolved').length,
);

const filteredComments = computed<DiffReviewComment[]>(() => {
  if (filter.value === 'open') {
    return props.comments.filter((c) => c.status !== 'resolved');
  }
  if (filter.value === 'resolved') {
    return props.comments.filter((c) => c.status === 'resolved');
  }
  return props.comments;
});

function submitComment() {
  const body = draftBody.value.trim();
  if (!body) return;
  const parsedLine = Number.parseInt(String(draftLineNo.value ?? '').trim(), 10);
  const lineNo = Number.isFinite(parsedLine) && parsedLine >= 1 ? parsedLine : 1;
  const author = draftAuthor.value.trim() || 'Reviewer';
  try {
    window.localStorage.setItem(AUTHOR_STORAGE_KEY, author);
  } catch {
    // ignore storage errors
  }
  emit('add', {
    side: draftSide.value,
    lineNo,
    author,
    body,
  });
  draftBody.value = '';
}

function normalizedSide(raw: string): 'left' | 'right' {
  return raw.toLowerCase() === 'left' ? 'left' : 'right';
}

function formatCommentTime(iso: string): string {
  if (!iso) return '';
  const dt = new Date(iso);
  if (Number.isNaN(dt.getTime())) return iso;
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${dt.getFullYear()}-${pad(dt.getMonth() + 1)}-${pad(dt.getDate())} ${pad(dt.getHours())}:${pad(dt.getMinutes())}`;
}
</script>

<template>
  <aside
    class="rc-drawer"
    data-testid="review-comments-drawer"
    :aria-label="tr('评审批注', 'Review Comments')"
  >
    <div class="rc-head">
      <div class="rc-head-title-row">
        <span class="rc-title">{{ tr('评审批注', 'Review Comments') }}</span>
        <span class="stat-pill amber" data-testid="rc-open-count">
          {{ openCount }} {{ tr('待处理', 'Open') }}
        </span>
        <span v-if="resolvedCount > 0" class="stat-pill green" data-testid="rc-resolved-count">
          {{ resolvedCount }} {{ tr('已解决', 'Resolved') }}
        </span>
      </div>
      <button
        type="button"
        class="btn xs ghost"
        data-testid="btn-rc-close"
        :aria-label="t('close')"
        @click="emit('close')"
      >
        <Icon name="close" :size="12" />
      </button>
    </div>

    <!-- Filter Bar -->
    <div class="rc-filter-bar" role="group" :aria-label="tr('筛选评审批注', 'Filter review comments')">
      <button
        type="button"
        class="rc-filter-btn"
        :class="{ active: filter === 'all' }"
        data-testid="btn-rc-filter-all"
        @click="filter = 'all'"
      >
        {{ tr('全部', 'All') }} ({{ comments.length }})
      </button>
      <button
        type="button"
        class="rc-filter-btn"
        :class="{ active: filter === 'open' }"
        data-testid="btn-rc-filter-open"
        @click="filter = 'open'"
      >
        {{ tr('待处理', 'Open') }} ({{ openCount }})
      </button>
      <button
        type="button"
        class="rc-filter-btn"
        :class="{ active: filter === 'resolved' }"
        data-testid="btn-rc-filter-resolved"
        @click="filter = 'resolved'"
      >
        {{ tr('已解决', 'Resolved') }} ({{ resolvedCount }})
      </button>
    </div>

    <!-- Composer Form -->
    <form class="rc-composer" @submit.prevent="submitComment">
      <div class="rc-composer-meta">
        <select
          v-model="draftSide"
          class="select rc-side-select"
          data-testid="select-rc-side"
          :aria-label="tr('目标侧', 'Target side')"
        >
          <option value="left">{{ t('leftSide') }}</option>
          <option value="right">{{ t('rightSide') }}</option>
        </select>
        <label class="rc-line-wrap">
          <span>#</span>
          <input
            v-model="draftLineNo"
            type="number"
            min="1"
            class="input mono rc-line-input"
            data-testid="input-rc-line"
            :aria-label="tr('行号', 'Line number')"
          />
        </label>
        <input
          v-model="draftAuthor"
          class="input rc-author-input"
          data-testid="input-rc-author"
          :placeholder="tr('评审人', 'Author')"
          :aria-label="tr('评审人', 'Author')"
        />
      </div>
      <textarea
        ref="bodyInputRef"
        v-model="draftBody"
        class="rc-body-textarea"
        rows="2"
        data-testid="input-rc-body"
        :placeholder="tr('输入审阅意见或修订批注 (Ctrl+Enter 提交)...', 'Add a review comment or redline note (Ctrl+Enter to post)...')"
        @keydown.ctrl.enter.prevent="submitComment"
        @keydown.meta.enter.prevent="submitComment"
      />
      <div class="rc-composer-foot">
        <span class="rc-hint">{{ tr('导出 HTML / Word 修订将自动嵌入批注', 'Included in HTML & Word redline exports') }}</span>
        <button
          type="submit"
          class="btn sm primary"
          data-testid="btn-rc-add"
          :disabled="!draftBody.trim()"
        >
          {{ tr('添加批注', 'Add Note') }}
        </button>
      </div>
    </form>

    <!-- Comments List -->
    <div class="rc-list" data-testid="rc-list">
      <div v-if="filteredComments.length === 0" class="rc-empty">
        {{
          comments.length === 0
            ? tr('当前文件对暂无评审批注，选中行后即可添加。', 'No review comments for this file pair yet.')
            : tr('当前筛选条件下没有评审批注。', 'No comments match the active filter.')
        }}
      </div>
      <article
        v-for="comment in filteredComments"
        :key="comment.id"
        class="rc-card"
        :class="{ resolved: comment.status === 'resolved' }"
        :data-testid="`rc-item-${comment.id}`"
      >
        <div class="rc-card-head">
          <button
            type="button"
            class="rc-jump-pill mono"
            :class="normalizedSide(comment.side)"
            :title="tr('跳转到对应代码行', 'Jump to line')"
            @click="emit('jump', normalizedSide(comment.side), comment.lineNo)"
          >
            {{ normalizedSide(comment.side) === 'left' ? 'L' : 'R' }}{{ comment.lineNo }}
          </button>
          <span class="rc-author" :title="comment.author">{{ comment.author }}</span>
          <span
            class="rc-status-pill"
            :class="comment.status === 'resolved' ? 'is-resolved' : 'is-open'"
          >
            {{ comment.status === 'resolved' ? tr('已解决', 'Resolved') : tr('待处理', 'Open') }}
          </span>
        </div>
        <p class="rc-card-body">{{ comment.body }}</p>
        <div class="rc-card-foot">
          <span class="rc-time mono">{{ formatCommentTime(comment.createdAt) }}</span>
          <div class="rc-card-actions">
            <button
              type="button"
              class="btn xs"
              :data-testid="`btn-rc-jump-${comment.id}`"
              @click="emit('jump', normalizedSide(comment.side), comment.lineNo)"
            >
              {{ tr('定位', 'Jump') }}
            </button>
            <button
              type="button"
              class="btn xs"
              :data-testid="`btn-rc-toggle-${comment.id}`"
              @click="emit('toggle-status', comment.id)"
            >
              {{ comment.status === 'resolved' ? tr('重开', 'Reopen') : tr('解决', 'Resolve') }}
            </button>
            <button
              type="button"
              class="btn xs ghost danger"
              :data-testid="`btn-rc-delete-${comment.id}`"
              :aria-label="tr('删除批注', 'Delete comment')"
              @click="emit('delete', comment.id)"
            >
              <Icon name="trash" :size="11" />
            </button>
          </div>
        </div>
      </article>
    </div>
  </aside>
</template>

<style scoped>
@media print {
  .rc-drawer {
    display: none !important;
  }
}

.rc-drawer {
  width: 300px;
  min-width: 248px;
  max-width: 38vw;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  border-inline-start: 1px solid var(--border);
  flex-shrink: 0;
  min-height: 0;
}

.rc-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  padding: 7px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
}

.rc-head-title-row {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.rc-title {
  font-size: 12.2px;
  font-weight: 700;
  color: var(--text-primary);
}

.rc-filter-bar {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 4px;
  padding: 6px 8px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
}

.rc-filter-btn {
  height: 24px;
  padding: 0 6px;
  border-radius: 5px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
  color: var(--text-secondary);
  font-size: 11px;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.rc-filter-btn:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}

.rc-filter-btn.active {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent-text);
  font-weight: 600;
}

.rc-composer {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
}

.rc-composer-meta {
  display: flex;
  align-items: center;
  gap: 5px;
}

.rc-side-select {
  width: 68px;
  height: 25px;
  font-size: 11.5px;
}

.rc-line-wrap {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  color: var(--text-muted);
  font-size: 11.5px;
}

.rc-line-input {
  width: 58px;
  height: 25px;
  font-size: 11.5px;
}

.rc-author-input {
  flex: 1;
  min-width: 0;
  height: 25px;
  font-size: 11.5px;
}

.rc-body-textarea {
  width: 100%;
  min-height: 48px;
  max-height: 120px;
  resize: vertical;
  padding: 6px 8px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-input);
  color: var(--text-primary);
  font-family: var(--font-ui);
  font-size: 12px;
  line-height: 1.45;
  outline: none;
}

.rc-body-textarea:focus {
  border-color: var(--accent);
}

.rc-composer-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}

.rc-hint {
  font-size: 10.5px;
  color: var(--text-muted);
  line-height: 1.3;
}

.rc-list {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 8px;
  display: flex;
  flex-direction: column;
  gap: 7px;
}

.rc-empty {
  font-size: 12px;
  color: var(--text-muted);
  text-align: center;
  padding: 20px 10px;
  line-height: 1.5;
}

.rc-card {
  display: flex;
  flex-direction: column;
  gap: 5px;
  padding: 7px 8px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}

.rc-card.resolved {
  opacity: 0.78;
  border-style: dashed;
}

.rc-card-head {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.rc-jump-pill {
  padding: 1px 6px;
  border-radius: 9px;
  border: 1px solid var(--border-strong);
  background: var(--bg-panel);
  color: var(--text-primary);
  font-size: 11px;
  font-weight: 700;
  cursor: pointer;
  flex-shrink: 0;
}

.rc-jump-pill.left {
  border-color: var(--diff-purple);
  color: var(--diff-purple);
  background: var(--diff-purple-bg);
}

.rc-jump-pill.right {
  border-color: var(--diff-blue);
  color: var(--diff-blue);
  background: var(--diff-blue-bg);
}

.rc-jump-pill:hover {
  filter: brightness(0.95);
}

.rc-author {
  flex: 1;
  min-width: 0;
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rc-status-pill {
  padding: 1px 6px;
  border-radius: 9px;
  font-size: 10.5px;
  font-weight: 600;
  flex-shrink: 0;
}

.rc-status-pill.is-open {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}

.rc-status-pill.is-resolved {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}

.rc-card-body {
  margin: 0;
  font-size: 12px;
  line-height: 1.48;
  color: var(--text-primary);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.rc-card-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  padding-top: 3px;
  border-top: 1px solid var(--border-subtle);
}

.rc-time {
  font-size: 10.5px;
  color: var(--text-muted);
}

.rc-card-actions {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
</style>
