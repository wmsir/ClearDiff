<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { localizeDisplayText, t, tr } from '../../i18n';
import { compareDocumentStructures, writeClipboardText } from '../../api/ipc';
import type { DocumentStructureCompare } from '../../api/types';
import { basename } from '../../utils/format';

const props = defineProps<{
  open: boolean;
  leftPath: string;
  rightPath: string;
  leftLabel?: string;
  rightLabel?: string;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

interface MetricCardItem {
  key: string;
  label: string;
  leftNum: number;
  rightNum: number;
  delta: number;
  changed: boolean;
}

const titleId = useId();
const loading = ref(false);
const error = ref<string | null>(null);
const result = shallowRef<DocumentStructureCompare | null>(null);
const showFullHeadings = ref(false);

let loadSeq = 0;

const leftDisplayName = computed(
  () => basename(props.leftPath.trim()) || (props.leftLabel ?? '').trim() || t('leftSide'),
);
const rightDisplayName = computed(
  () => basename(props.rightPath.trim()) || (props.rightLabel ?? '').trim() || t('rightSide'),
);

async function loadStructureDiff() {
  const seq = ++loadSeq;
  const lp = props.leftPath.trim();
  const rp = props.rightPath.trim();
  if (!lp || !rp) {
    result.value = null;
    error.value = tr(
      '请先加载左右两侧文档文件后再进行结构与元数据对比',
      'Select both Left and Right document files first to compare structural metadata',
    );
    return;
  }
  loading.value = true;
  error.value = null;
  try {
    const res = await compareDocumentStructures(lp, rp);
    if (seq !== loadSeq) return;
    result.value = res;
  } catch (err) {
    if (seq !== loadSeq) return;
    result.value = null;
    error.value = localizeDisplayText(err instanceof Error ? err.message : String(err));
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

watch(
  () => [props.open, props.leftPath, props.rightPath] as const,
  ([isOpen]) => {
    if (isOpen) {
      void loadStructureDiff();
    }
  },
  { immediate: true },
);

const metricCards = computed<MetricCardItem[]>(() => {
  const res = result.value;
  if (!res) return [];
  const l = res.left;
  const r = res.right;
  const build = (key: string, label: string, lv: number, rv: number): MetricCardItem => ({
    key,
    label,
    leftNum: lv,
    rightNum: rv,
    delta: rv - lv,
    changed: lv !== rv,
  });
  return [
    build('wordCount', tr('词数', 'Word Count'), l.wordCount, r.wordCount),
    build('charCount', tr('字符数', 'Char Count'), l.charCount, r.charCount),
    build('pageCount', tr('页数', 'Pages'), l.pageCount, r.pageCount),
    build('paragraphCount', tr('段落数', 'Paragraphs'), l.paragraphCount, r.paragraphCount),
    build('tableCount', tr('表格数', 'Tables'), l.tableCount, r.tableCount),
    build('imageCount', tr('图片数', 'Images'), l.imageCount, r.imageCount),
    build('commentCount', tr('批注数', 'Comments'), l.commentCount, r.commentCount),
  ];
});

function formatDelta(delta: number): string {
  if (delta > 0) return `+${delta}`;
  if (delta < 0) return String(delta);
  return '0';
}

function shortDigest(digest: string): string {
  return digest.length > 36 ? `${digest.slice(0, 18)}…${digest.slice(-12)}` : digest;
}

async function copyValue(value: string) {
  if (!value) return;
  try {
    await writeClipboardText(value);
    emit('notify', tr('已复制到剪贴板', 'Copied to clipboard'), 'success');
  } catch (err) {
    emit('notify', localizeDisplayText(err instanceof Error ? err.message : String(err)), 'error');
  }
}

function onWindowKeydown(e: KeyboardEvent) {
  if (!props.open) return;
  if (e.key === 'Escape') {
    e.preventDefault();
    e.stopPropagation();
    emit('close');
  }
}

onMounted(() => {
  window.addEventListener('keydown', onWindowKeydown);
});

onUnmounted(() => {
  window.removeEventListener('keydown', onWindowKeydown);
});
</script>

<template>
  <div
    v-if="open"
    class="ds-overlay"
    role="dialog"
    aria-modal="true"
    :aria-labelledby="titleId"
    data-testid="doc-structure-modal"
    @mousedown.self="emit('close')"
  >
    <div class="ds-card modal-card">
      <div class="ds-head">
        <Icon name="file" :size="15" />
        <strong :id="titleId" class="ds-title">
          {{ tr('文档结构与元数据对比', 'Document Structural Metadata Diff') }}
        </strong>
        <div style="flex: 1" />
        <button
          type="button"
          class="btn sm"
          :disabled="loading"
          data-testid="btn-doc-struct-refresh"
          @click="loadStructureDiff"
        >
          <Icon name="refresh" :size="12" /> {{ tr('刷新', 'Refresh') }}
        </button>
        <button
          type="button"
          class="btn sm ghost"
          data-testid="btn-doc-struct-close"
          :aria-label="t('close')"
          @click="emit('close')"
        >
          <Icon name="close" :size="13" />
        </button>
      </div>

      <div class="ds-body">
        <div v-if="loading" class="ds-state">
          {{ tr('正在提取文档结构与元数据...', 'Extracting document structure & metadata...') }}
        </div>
        <div v-else-if="error" class="ds-state ds-error" data-testid="doc-struct-error">
          {{ error }}
        </div>
        <template v-else-if="result">
          <!-- Document Header Metadata Pair -->
          <div class="ds-doc-pair">
            <div class="ds-doc-chip">
              <span class="side-pill left">{{ t('leftSide') }}</span>
              <span class="ds-doc-name mono" :title="leftPath">{{ leftDisplayName }}</span>
              <span class="stat-pill blue mono">{{ result.left.format.toUpperCase() }}</span>
              <span v-if="result.left.title" class="ds-meta-tag">{{ tr('标题：', 'Title: ') }}{{ result.left.title }}</span>
              <span v-if="result.left.author" class="ds-meta-tag">{{ tr('作者：', 'Author: ') }}{{ result.left.author }}</span>
            </div>
            <div class="ds-doc-chip">
              <span class="side-pill right">{{ t('rightSide') }}</span>
              <span class="ds-doc-name mono" :title="rightPath">{{ rightDisplayName }}</span>
              <span class="stat-pill green mono">{{ result.right.format.toUpperCase() }}</span>
              <span v-if="result.right.title" class="ds-meta-tag">{{ tr('标题：', 'Title: ') }}{{ result.right.title }}</span>
              <span v-if="result.right.author" class="ds-meta-tag">{{ tr('作者：', 'Author: ') }}{{ result.right.author }}</span>
            </div>
          </div>

          <!-- Metric Diff Cards -->
          <section class="ds-section" data-testid="doc-struct-metrics">
            <div class="ds-sec-head">
              <h2 class="ds-sec-title">{{ tr('核心结构指标对比', 'Core Structural Metrics') }}</h2>
            </div>
            <div class="ds-metrics-grid">
              <div
                v-for="m in metricCards"
                :key="m.key"
                class="ds-metric-card"
                :class="{ changed: m.changed }"
                :data-testid="`doc-metric-${m.key}`"
              >
                <div class="ds-metric-top">
                  <span class="ds-metric-label">{{ m.label }}</span>
                  <span
                    class="stat-pill mono"
                    :class="m.delta > 0 ? 'green' : m.delta < 0 ? 'red' : 'blue'"
                  >
                    {{ formatDelta(m.delta) }}
                  </span>
                </div>
                <div class="ds-metric-vals mono">
                  <span class="ds-val-left">{{ m.leftNum.toLocaleString() }}</span>
                  <span class="ds-val-arrow" aria-hidden="true">→</span>
                  <span class="ds-val-right">{{ m.rightNum.toLocaleString() }}</span>
                </div>
              </div>
            </div>
          </section>

          <!-- Heading Outline Diff -->
          <section class="ds-section" data-testid="doc-struct-headings">
            <div class="ds-sec-head">
              <h2 class="ds-sec-title">{{ tr('标题大纲对比', 'Heading Outline Diff') }}</h2>
              <div class="ds-sec-badges">
                <span class="stat-pill green">+{{ result.addedHeadings.length }}</span>
                <span class="stat-pill red">−{{ result.removedHeadings.length }}</span>
                <span class="ds-sub-count mono">
                  {{ tr('左', 'L') }} {{ result.left.headings.length }} · {{ tr('右', 'R') }} {{ result.right.headings.length }}
                </span>
                <button
                  v-if="result.left.headings.length > 0 || result.right.headings.length > 0"
                  type="button"
                  class="btn sm ghost"
                  data-testid="btn-doc-struct-toggle-outline"
                  @click="showFullHeadings = !showFullHeadings"
                >
                  {{ showFullHeadings ? tr('收起完整大纲', 'Hide Full Outline') : tr('查看完整大纲', 'Show Full Outline') }}
                </button>
              </div>
            </div>
            <div
              v-if="result.addedHeadings.length === 0 && result.removedHeadings.length === 0"
              class="ds-empty-note"
            >
              {{ tr('✓ 两侧文档标题大纲一致', '✓ Heading outline is identical on both sides') }}
            </div>
            <ul v-else class="ds-diff-list" role="list">
              <li
                v-for="(h, idx) in result.removedHeadings"
                :key="`rem-h-${idx}`"
                class="ds-diff-item removed"
                data-testid="doc-heading-removed"
              >
                <span class="ds-sign mono">−</span>
                <span class="ds-h-level mono">H{{ h.level }}</span>
                <span class="ds-item-text">{{ h.text }}</span>
              </li>
              <li
                v-for="(h, idx) in result.addedHeadings"
                :key="`add-h-${idx}`"
                class="ds-diff-item added"
                data-testid="doc-heading-added"
              >
                <span class="ds-sign mono">+</span>
                <span class="ds-h-level mono">H{{ h.level }}</span>
                <span class="ds-item-text">{{ h.text }}</span>
              </li>
            </ul>

            <div v-if="showFullHeadings" class="ds-full-outline-grid">
              <div class="ds-outline-col">
                <div class="ds-outline-head">
                  <span class="side-pill left">{{ t('leftSide') }}</span>
                  <span class="mono">{{ result.left.headings.length }}</span>
                </div>
                <div v-if="result.left.headings.length === 0" class="ds-empty-note">
                  {{ tr('无标题', 'No headings') }}
                </div>
                <ul v-else class="ds-outline-list" role="list">
                  <li
                    v-for="(h, idx) in result.left.headings"
                    :key="`lh-${idx}`"
                    class="ds-outline-row"
                    :style="{ paddingInlineStart: `${Math.min(5, Math.max(0, h.level - 1)) * 12 + 6}px` }"
                  >
                    <span class="ds-h-level mono">H{{ h.level }}</span>
                    <span>{{ h.text }}</span>
                  </li>
                </ul>
              </div>
              <div class="ds-outline-col">
                <div class="ds-outline-head">
                  <span class="side-pill right">{{ t('rightSide') }}</span>
                  <span class="mono">{{ result.right.headings.length }}</span>
                </div>
                <div v-if="result.right.headings.length === 0" class="ds-empty-note">
                  {{ tr('无标题', 'No headings') }}
                </div>
                <ul v-else class="ds-outline-list" role="list">
                  <li
                    v-for="(h, idx) in result.right.headings"
                    :key="`rh-${idx}`"
                    class="ds-outline-row"
                    :style="{ paddingInlineStart: `${Math.min(5, Math.max(0, h.level - 1)) * 12 + 6}px` }"
                  >
                    <span class="ds-h-level mono">H{{ h.level }}</span>
                    <span>{{ h.text }}</span>
                  </li>
                </ul>
              </div>
            </div>
          </section>

          <!-- Hyperlinks Diff -->
          <section class="ds-section" data-testid="doc-struct-links">
            <div class="ds-sec-head">
              <h2 class="ds-sec-title">{{ tr('超链接变化', 'Hyperlinks Diff') }}</h2>
              <div class="ds-sec-badges">
                <span class="stat-pill green">+{{ result.addedLinks.length }}</span>
                <span class="stat-pill red">−{{ result.removedLinks.length }}</span>
                <span class="ds-sub-count mono">
                  {{ tr('左', 'L') }} {{ result.left.hyperlinks.length }} · {{ tr('右', 'R') }} {{ result.right.hyperlinks.length }}
                </span>
              </div>
            </div>
            <div
              v-if="result.addedLinks.length === 0 && result.removedLinks.length === 0"
              class="ds-empty-note"
            >
              {{ tr('✓ 两侧超链接集合无变化', '✓ Hyperlinks are unchanged across both documents') }}
            </div>
            <ul v-else class="ds-diff-list" role="list">
              <li
                v-for="(link, idx) in result.removedLinks"
                :key="`rem-l-${idx}`"
                class="ds-diff-item removed"
                data-testid="doc-link-removed"
              >
                <span class="ds-sign mono">−</span>
                <span class="ds-item-text mono">{{ link }}</span>
                <button
                  type="button"
                  class="btn sm ghost ds-copy-btn"
                  :title="tr('复制链接文本', 'Copy link text')"
                  @click="copyValue(link)"
                >
                  <Icon name="copy" :size="11" />
                </button>
              </li>
              <li
                v-for="(link, idx) in result.addedLinks"
                :key="`add-l-${idx}`"
                class="ds-diff-item added"
                data-testid="doc-link-added"
              >
                <span class="ds-sign mono">+</span>
                <span class="ds-item-text mono">{{ link }}</span>
                <button
                  type="button"
                  class="btn sm ghost ds-copy-btn"
                  :title="tr('复制链接文本', 'Copy link text')"
                  @click="copyValue(link)"
                >
                  <Icon name="copy" :size="11" />
                </button>
              </li>
            </ul>
          </section>

          <!-- Embedded Media Hash Diff -->
          <section class="ds-section" data-testid="doc-struct-media">
            <div class="ds-sec-head">
              <h2 class="ds-sec-title">{{ tr('内嵌媒体哈希变化', 'Media Diff') }}</h2>
              <div class="ds-sec-badges">
                <span class="stat-pill green">+{{ result.addedImages.length }}</span>
                <span class="stat-pill red">−{{ result.removedImages.length }}</span>
                <span class="ds-sub-count mono">
                  {{ tr('左', 'L') }} {{ result.left.imageHashes.length }} · {{ tr('右', 'R') }} {{ result.right.imageHashes.length }}
                </span>
              </div>
            </div>
            <div
              v-if="result.addedImages.length === 0 && result.removedImages.length === 0"
              class="ds-empty-note"
            >
              {{ tr('✓ 两侧内嵌媒体内容哈希完全一致', '✓ Embedded media digests are identical') }}
            </div>
            <ul v-else class="ds-diff-list" role="list">
              <li
                v-for="(hash, idx) in result.removedImages"
                :key="`rem-m-${idx}`"
                class="ds-diff-item removed"
                data-testid="doc-media-removed"
              >
                <span class="ds-sign mono">−</span>
                <span class="ds-item-text mono" :title="hash">{{ shortDigest(hash) }}</span>
                <button
                  type="button"
                  class="btn sm ghost ds-copy-btn"
                  :title="tr('复制完整哈希', 'Copy full digest')"
                  @click="copyValue(hash)"
                >
                  <Icon name="copy" :size="11" />
                </button>
              </li>
              <li
                v-for="(hash, idx) in result.addedImages"
                :key="`add-m-${idx}`"
                class="ds-diff-item added"
                data-testid="doc-media-added"
              >
                <span class="ds-sign mono">+</span>
                <span class="ds-item-text mono" :title="hash">{{ shortDigest(hash) }}</span>
                <button
                  type="button"
                  class="btn sm ghost ds-copy-btn"
                  :title="tr('复制完整哈希', 'Copy full digest')"
                  @click="copyValue(hash)"
                >
                  <Icon name="copy" :size="11" />
                </button>
              </li>
            </ul>
          </section>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.ds-overlay {
  position: fixed;
  inset: 0;
  z-index: 940;
  background: rgba(15, 23, 42, 0.42);
  backdrop-filter: blur(3px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
  overscroll-behavior: contain;
}
:global(:root[data-theme='dark']) .ds-overlay {
  background: rgba(0, 0, 0, 0.62);
}
.ds-card {
  width: min(1020px, 94vw);
  max-width: 94vw;
  max-height: 88vh;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  overscroll-behavior: contain;
}
.ds-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.ds-title {
  font-size: 13.5px;
  font-weight: 700;
  color: var(--text-primary);
}
.ds-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 14px;
  display: flex;
  flex-direction: column;
  gap: 14px;
  background: var(--bg-surface);
}
.ds-state {
  padding: 36px 16px;
  text-align: center;
  font-size: 13px;
  color: var(--text-secondary);
}
.ds-error {
  color: var(--diff-red);
}
.ds-doc-pair {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}
@media (max-width: 760px) {
  .ds-doc-pair {
    grid-template-columns: 1fr;
  }
}
.ds-doc-chip {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--bg-panel);
  border: 1px solid var(--border);
}
.ds-doc-name {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 240px;
}
.ds-meta-tag {
  font-size: 11px;
  color: var(--text-secondary);
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
  border-radius: 4px;
  padding: 1px 6px;
}
.ds-section {
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 10px 12px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.ds-sec-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.ds-sec-title {
  margin: 0;
  font-size: 12.5px;
  font-weight: 700;
  color: var(--text-primary);
}
.ds-sec-badges {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.ds-sub-count {
  font-size: 11px;
  color: var(--text-muted);
}
.ds-metrics-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(175px, 1fr));
  gap: 8px;
}
.ds-metric-card {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px 10px;
  border-radius: 7px;
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
}
.ds-metric-card.changed {
  border-color: var(--accent);
  background: color-mix(in srgb, var(--accent-soft) 45%, var(--bg-surface));
}
.ds-metric-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.ds-metric-label {
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-secondary);
}
.ds-metric-vals {
  display: flex;
  align-items: baseline;
  gap: 6px;
  font-size: 13.5px;
  font-weight: 700;
  color: var(--text-primary);
}
.ds-val-arrow {
  font-size: 11.5px;
  color: var(--text-muted);
  font-weight: 400;
}
.ds-empty-note {
  font-size: 12px;
  color: var(--text-muted);
  padding: 4px 2px;
}
.ds-diff-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 220px;
  overflow-y: auto;
}
.ds-diff-item {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 4px 8px;
  border-radius: 5px;
  font-size: 12px;
  line-height: 1.4;
}
.ds-diff-item.added {
  background: var(--diff-green-bg);
  color: var(--text-primary);
}
.ds-diff-item.removed {
  background: var(--diff-red-bg);
  color: var(--text-primary);
}
.ds-sign {
  font-weight: 700;
  width: 14px;
  text-align: center;
  flex-shrink: 0;
}
.ds-diff-item.added .ds-sign {
  color: var(--diff-green);
}
.ds-diff-item.removed .ds-sign {
  color: var(--diff-red);
}
.ds-h-level {
  font-size: 10.5px;
  font-weight: 700;
  padding: 1px 5px;
  border-radius: 4px;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  color: var(--text-secondary);
  flex-shrink: 0;
}
.ds-item-text {
  flex: 1;
  min-width: 0;
  overflow-wrap: anywhere;
}
.ds-copy-btn {
  flex-shrink: 0;
  height: 20px;
  padding: 0 5px;
}
.ds-full-outline-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
  margin-top: 6px;
  padding-top: 8px;
  border-top: 1px dashed var(--border-subtle);
}
@media (max-width: 720px) {
  .ds-full-outline-grid {
    grid-template-columns: 1fr;
  }
}
.ds-outline-col {
  border: 1px solid var(--border-subtle);
  border-radius: 6px;
  background: var(--bg-surface);
  overflow: hidden;
}
.ds-outline-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 5px 8px;
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.5px;
}
.ds-outline-list {
  list-style: none;
  margin: 0;
  padding: 6px 4px;
  max-height: 200px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.ds-outline-row {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.8px;
  color: var(--text-primary);
}
</style>
