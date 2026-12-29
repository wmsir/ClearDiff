<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { localizeDisplayText, t, tr } from '../i18n';
import {
  comparePdfVisualPage,
  detectOcrEngine,
  inspectPdfDocument,
  runOcrOnFile,
} from '../api/ipc';
import type { PdfPageVisualDiff } from '../api/types';
import { documentKindFromPath } from '../utils/documentKinds';
import { computeCanvasVisualDiff } from '../utils/pdfVisual';

type PdfViewMode = 'side' | 'diff' | 'overlay';

const props = defineProps<{
  leftPath: string;
  rightPath: string;
  leftPassword?: string;
  rightPassword?: string;
  ocrDisabled?: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (
    e: 'ocr-text',
    payload: { side: 'left' | 'right'; text: string; pages: number; elapsedMs: number },
  ): void;
}>();

const viewMode = ref<PdfViewMode>('side');
const pageIndex = ref(0);
const totalPages = ref(1);
const leftPageCount = ref(0);
const rightPageCount = ref(0);
const zoomPct = ref(100);
const loading = ref(false);
const errorMessage = ref<string | null>(null);
const pageDiff = ref<PdfPageVisualDiff | null>(null);
const diffImageUrl = ref<string | null>(null);
const changedPercent = ref<number | null>(null);
const ocrBusySide = ref<'left' | 'right' | null>(null);
const ocrNotice = ref<string | null>(null);

let loadSeq = 0;
let diffSeq = 0;

const leftIsPdf = computed(() => documentKindFromPath(props.leftPath.trim()) === 'pdf');
const rightIsPdf = computed(() => documentKindFromPath(props.rightPath.trim()) === 'pdf');

const formattedRatio = computed(() => {
  if (changedPercent.value === null || !Number.isFinite(changedPercent.value)) return '0.00';
  return changedPercent.value.toFixed(2);
});

const rendererInfo = computed<{ label: string; isFallback: boolean; raw: string } | null>(() => {
  const cur = pageDiff.value;
  if (!cur) return null;
  const raw = (
    cur.renderer ||
    cur.left?.renderer ||
    cur.right?.renderer ||
    cur.left?.backend ||
    cur.right?.backend ||
    ''
  ).trim();
  if (!raw) return null;
  const lower = raw.toLowerCase();
  if (lower === 'builtin-vector-fallback' || lower === 'builtinvectorfallback') {
    return {
      label: tr('内置矢量光栅引擎', 'Built-in Vector Rasterizer'),
      isFallback: true,
      raw,
    };
  }
  if (lower === 'macos-quicklook' || lower === 'macosquicklook') {
    return {
      label: tr('系统快速预览引擎', 'System QuickLook Renderer'),
      isFallback: false,
      raw,
    };
  }
  if (lower === 'custom') {
    return {
      label: tr('自定义高清渲染器', 'Custom High-DPI Renderer'),
      isFallback: false,
      raw,
    };
  }
  if (lower === 'gs' || lower === 'ghostscript') {
    return {
      label: 'Ghostscript',
      isFallback: false,
      raw,
    };
  }
  return {
    label: raw,
    isFallback: false,
    raw,
  };
});

const rendererBadgeTitle = computed<string>(() => {
  const info = rendererInfo.value;
  if (!info) return '';
  if (info.isFallback) {
    return tr(
      '当前页面由内置矢量光栅引擎渲染；可在偏好设置中指定系统高清渲染器以提升复杂版式还原度',
      'Rendered with Built-in Vector Rasterizer; configure an external high-DPI renderer in Preferences for complex layouts',
    );
  }
  return `${tr('当前页面渲染引擎', 'Active page renderer')}: ${info.label}`;
});

const pageImgStyle = computed<Record<string, string>>(() => ({
  width: `${zoomPct.value}%`,
}));

function adjustZoom(delta: number) {
  zoomPct.value = Math.max(50, Math.min(250, zoomPct.value + delta));
}

function resetZoom() {
  zoomPct.value = 100;
}

async function recomputeVisualOverlay() {
  const seq = ++diffSeq;
  const cur = pageDiff.value;
  if (!cur) {
    diffImageUrl.value = null;
    changedPercent.value = null;
    return;
  }

  const leftUrl = cur.left?.dataUrl ?? '';
  const rightUrl = cur.right?.dataUrl ?? '';
  if (!leftUrl || !rightUrl) {
    diffImageUrl.value = leftUrl || rightUrl || null;
    changedPercent.value = leftUrl || rightUrl ? 100 : 0;
    return;
  }

  try {
    const mode = viewMode.value === 'overlay' ? 'overlay' : 'diff';
    const computedDiff = await computeCanvasVisualDiff(leftUrl, rightUrl, { mode });
    if (seq !== diffSeq) return;
    diffImageUrl.value = computedDiff.diffDataUrl;
    changedPercent.value = computedDiff.changedPercent;
  } catch {
    if (seq !== diffSeq) return;
    diffImageUrl.value = null;
    changedPercent.value = Number(((cur.textChangeRatio ?? 0) * 100).toFixed(2));
  }
}

async function loadCurrentPage() {
  const seq = ++loadSeq;
  const lp = props.leftPath.trim();
  const rp = props.rightPath.trim();
  if (!leftIsPdf.value && !rightIsPdf.value) {
    pageDiff.value = null;
    diffImageUrl.value = null;
    changedPercent.value = null;
    return;
  }

  loading.value = true;
  errorMessage.value = null;
  try {
    let result: PdfPageVisualDiff;
    if (leftIsPdf.value && rightIsPdf.value) {
      result = await comparePdfVisualPage(
        lp,
        rp,
        pageIndex.value,
        144,
        props.leftPassword || null,
        props.rightPassword || null,
      );
    } else if (leftIsPdf.value) {
      const single = await comparePdfVisualPage(
        lp,
        lp,
        pageIndex.value,
        144,
        props.leftPassword || null,
        props.leftPassword || null,
      );
      result = {
        ...single,
        rightPageCount: 0,
        right: null,
        visualIdentical: false,
        textIdentical: false,
        textChangeRatio: 1,
      };
    } else {
      const single = await comparePdfVisualPage(
        rp,
        rp,
        pageIndex.value,
        144,
        props.rightPassword || null,
        props.rightPassword || null,
      );
      result = {
        ...single,
        leftPageCount: 0,
        left: null,
        visualIdentical: false,
        textIdentical: false,
        textChangeRatio: 1,
      };
    }
    if (seq !== loadSeq) return;
    leftPageCount.value = result.leftPageCount;
    rightPageCount.value = result.rightPageCount;
    totalPages.value = Math.max(1, result.leftPageCount, result.rightPageCount, totalPages.value);
    pageDiff.value = result;
    await recomputeVisualOverlay();
  } catch (err) {
    if (seq !== loadSeq) return;
    pageDiff.value = null;
    diffImageUrl.value = null;
    changedPercent.value = null;
    errorMessage.value = localizeDisplayText(err instanceof Error ? err.message : String(err));
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

async function inspectAndLoad() {
  pageIndex.value = 0;
  leftPageCount.value = 0;
  rightPageCount.value = 0;
  totalPages.value = 1;
  ocrNotice.value = null;

  const lp = props.leftPath.trim();
  const rp = props.rightPath.trim();
  const tasks: Array<Promise<{ side: 'left' | 'right'; pages: number }>> = [];
  if (leftIsPdf.value && lp) {
    tasks.push(
      inspectPdfDocument(lp, props.leftPassword || null).then((info) => ({
        side: 'left' as const,
        pages: info.pageCount,
      })),
    );
  }
  if (rightIsPdf.value && rp) {
    tasks.push(
      inspectPdfDocument(rp, props.rightPassword || null).then((info) => ({
        side: 'right' as const,
        pages: info.pageCount,
      })),
    );
  }

  if (tasks.length > 0) {
    const settled = await Promise.allSettled(tasks);
    for (const item of settled) {
      if (item.status === 'fulfilled') {
        if (item.value.side === 'left') leftPageCount.value = item.value.pages;
        else rightPageCount.value = item.value.pages;
      }
    }
    totalPages.value = Math.max(1, leftPageCount.value, rightPageCount.value);
  }

  await loadCurrentPage();
}

function stepPage(delta: number) {
  const next = Math.max(0, Math.min(totalPages.value - 1, pageIndex.value + delta));
  if (next === pageIndex.value) return;
  pageIndex.value = next;
  void loadCurrentPage();
}

async function runPaneOcr(side: 'left' | 'right') {
  if (props.ocrDisabled || ocrBusySide.value !== null) return;
  const targetPath = (side === 'left' ? props.leftPath : props.rightPath).trim();
  if (!targetPath) return;

  ocrBusySide.value = side;
  ocrNotice.value = null;
  try {
    const engine = await detectOcrEngine();
    if (!engine.available) {
      ocrNotice.value = t('text.docAdv.ocrUnavailable');
      return;
    }
    const pwd = side === 'left' ? props.leftPassword || null : props.rightPassword || null;
    const res = await runOcrOnFile(targetPath, null, null, null, pwd);
    emit('ocr-text', {
      side,
      text: res.text,
      pages: res.totalPages || res.pages.length || 1,
      elapsedMs: res.elapsedMs,
    });
  } catch (err) {
    const raw = err instanceof Error ? err.message : String(err);
    ocrNotice.value =
      /unavailable|desktop|未检测到|桌面客户端/i.test(raw)
        ? t('text.docAdv.ocrUnavailable')
        : localizeDisplayText(raw);
  } finally {
    ocrBusySide.value = null;
  }
}

watch(
  () => [props.leftPath, props.rightPath, props.leftPassword, props.rightPassword],
  () => {
    void inspectAndLoad();
  },
);

watch(viewMode, () => {
  void recomputeVisualOverlay();
});

onMounted(() => {
  void inspectAndLoad();
});
</script>

<template>
  <section
    class="pdfv-pane"
    data-testid="pdf-visual-pane"
    :aria-label="t('text.docAdv.pdfVisual')"
  >
    <header class="pdfv-toolbar">
      <div class="pdfv-group">
        <span class="pdfv-title">{{ t('text.docAdv.pdfVisual') }}</span>
        <div class="pdfv-segmented" role="group" :aria-label="t('text.docAdv.pdfVisual')">
          <button
            type="button"
            class="pdfv-seg-btn"
            :class="{ active: viewMode === 'side' }"
            :aria-pressed="viewMode === 'side'"
            data-testid="pdf-mode-side"
            @click="viewMode = 'side'"
          >
            {{ t('text.docAdv.pdfModeSide') }}
          </button>
          <button
            type="button"
            class="pdfv-seg-btn"
            :class="{ active: viewMode === 'diff' }"
            :aria-pressed="viewMode === 'diff'"
            data-testid="pdf-mode-diff"
            @click="viewMode = 'diff'"
          >
            {{ t('text.docAdv.pdfModeDiff') }}
          </button>
          <button
            type="button"
            class="pdfv-seg-btn"
            :class="{ active: viewMode === 'overlay' }"
            :aria-pressed="viewMode === 'overlay'"
            data-testid="pdf-mode-overlay"
            @click="viewMode = 'overlay'"
          >
            {{ t('text.docAdv.pdfModeOverlay') }}
          </button>
        </div>
      </div>

      <div class="pdfv-group">
        <button
          type="button"
          class="btn sm"
          data-testid="pdf-prev-page"
          :disabled="loading || pageIndex <= 0"
          @click="stepPage(-1)"
        >
          {{ t('trPrev') }}
        </button>
        <span class="pdfv-page-label" data-testid="pdf-page-indicator" aria-live="polite">
          {{ t('text.docAdv.pdfPage', { page: pageIndex + 1, total: totalPages }) }}
        </span>
        <button
          type="button"
          class="btn sm"
          data-testid="pdf-next-page"
          :disabled="loading || pageIndex + 1 >= totalPages"
          @click="stepPage(1)"
        >
          {{ t('trNext') }}
        </button>
      </div>

      <div class="pdfv-group">
        <span
          class="stat-pill"
          :class="changedPercent !== null && changedPercent > 0 ? 'amber' : 'green'"
          data-testid="pdf-changed-ratio"
          aria-live="polite"
        >
          {{ t('text.docAdv.pdfChangedRatio', { ratio: formattedRatio }) }}
        </span>
        <span
          v-if="rendererInfo"
          class="pdfv-renderer-badge"
          :class="rendererInfo.isFallback ? 'is-fallback' : 'is-native'"
          data-testid="pdf-renderer-badge"
          :title="rendererBadgeTitle"
        >
          <span class="pdfv-renderer-dot" aria-hidden="true" />
          {{ rendererInfo.label }}
        </span>
      </div>

      <div class="pdfv-group pdfv-right-actions">
        <button
          type="button"
          class="btn sm ghost"
          :title="t('zoomOut')"
          :aria-label="t('zoomOut')"
          @click="adjustZoom(-25)"
        >
          −
        </button>
        <button
          type="button"
          class="btn sm ghost pdfv-zoom-pct"
          :title="t('zoomFit')"
          @click="resetZoom"
        >
          {{ zoomPct }}%
        </button>
        <button
          type="button"
          class="btn sm ghost"
          :title="t('zoomIn')"
          :aria-label="t('zoomIn')"
          @click="adjustZoom(25)"
        >
          +
        </button>

        <template v-if="!ocrDisabled">
          <button
            v-if="leftIsPdf"
            type="button"
            class="btn sm"
            data-testid="pdf-ocr-left"
            :disabled="ocrBusySide !== null"
            @click="runPaneOcr('left')"
          >
            {{
              ocrBusySide === 'left'
                ? t('text.docAdv.ocrRunning')
                : `${t('text.docAdv.ocrRun')} (${t('leftSide')})`
            }}
          </button>
          <button
            v-if="rightIsPdf"
            type="button"
            class="btn sm"
            data-testid="pdf-ocr-right"
            :disabled="ocrBusySide !== null"
            @click="runPaneOcr('right')"
          >
            {{
              ocrBusySide === 'right'
                ? t('text.docAdv.ocrRunning')
                : `${t('text.docAdv.ocrRun')} (${t('rightSide')})`
            }}
          </button>
        </template>

        <button
          type="button"
          class="btn sm ghost"
          :title="t('refresh')"
          :aria-label="t('refresh')"
          :disabled="loading"
          @click="loadCurrentPage"
        >
          <Icon name="refresh" :size="13" />
        </button>
        <button
          type="button"
          class="btn sm ghost"
          data-testid="pdf-visual-close"
          :title="t('close')"
          :aria-label="t('close')"
          @click="emit('close')"
        >
          <Icon name="close" :size="13" />
        </button>
      </div>
    </header>

    <div v-if="ocrNotice" class="pdfv-notice" role="status">
      <span>{{ ocrNotice }}</span>
      <button
        type="button"
        class="btn ghost sm"
        :aria-label="t('close')"
        @click="ocrNotice = null"
      >
        <Icon name="close" :size="12" />
      </button>
    </div>

    <div class="pdfv-stage">
      <div v-if="loading" class="pdfv-state" role="status">
        {{ t('gitLoading') }}
      </div>
      <div v-else-if="errorMessage" class="pdfv-state pdfv-error" role="alert">
        <span>{{ errorMessage }}</span>
        <button type="button" class="btn sm primary" @click="loadCurrentPage">
          {{ t('gitRetry') }}
        </button>
      </div>

      <!-- Side-by-side mode -->
      <div v-else-if="viewMode === 'side'" class="pdfv-side-grid" data-testid="pdf-view-side">
        <div class="pdfv-card">
          <div class="pdfv-card-head">
            <span class="side-pill left">{{ t('leftSide') }}</span>
            <span v-if="pageDiff?.left" class="pdfv-dims">
              {{ pageDiff.left.widthPx }} × {{ pageDiff.left.heightPx }}
            </span>
          </div>
          <div class="pdfv-canvas-wrap">
            <img
              v-if="pageDiff?.left?.dataUrl"
              :src="pageDiff.left.dataUrl"
              :alt="`${t('leftSide')} · ${t('text.docAdv.pdfPage', { page: pageIndex + 1, total: totalPages })}`"
              class="pdfv-page-img"
              :style="pageImgStyle"
            />
            <div v-else class="pdfv-missing">—</div>
          </div>
        </div>

        <div class="pdfv-card">
          <div class="pdfv-card-head">
            <span class="side-pill right">{{ t('rightSide') }}</span>
            <span v-if="pageDiff?.right" class="pdfv-dims">
              {{ pageDiff.right.widthPx }} × {{ pageDiff.right.heightPx }}
            </span>
          </div>
          <div class="pdfv-canvas-wrap">
            <img
              v-if="pageDiff?.right?.dataUrl"
              :src="pageDiff.right.dataUrl"
              :alt="`${t('rightSide')} · ${t('text.docAdv.pdfPage', { page: pageIndex + 1, total: totalPages })}`"
              class="pdfv-page-img"
              :style="pageImgStyle"
            />
            <div v-else class="pdfv-missing">—</div>
          </div>
        </div>
      </div>

      <!-- Diff highlight or Overlay mode -->
      <div v-else class="pdfv-single-wrap" :data-testid="`pdf-view-${viewMode}`">
        <div class="pdfv-card pdfv-card-single">
          <div class="pdfv-canvas-wrap">
            <img
              v-if="diffImageUrl"
              :src="diffImageUrl"
              :alt="`${viewMode === 'overlay' ? t('text.docAdv.pdfModeOverlay') : t('text.docAdv.pdfModeDiff')} · ${t('text.docAdv.pdfPage', { page: pageIndex + 1, total: totalPages })}`"
              class="pdfv-page-img"
              :style="pageImgStyle"
            />
            <div
              v-else-if="pageDiff?.left?.dataUrl && pageDiff?.right?.dataUrl"
              class="pdfv-css-overlay"
              :style="pageImgStyle"
            >
              <img
                :src="pageDiff.left.dataUrl"
                :alt="t('leftSide')"
                class="pdfv-page-img"
              />
              <img
                :src="pageDiff.right.dataUrl"
                :alt="t('rightSide')"
                class="pdfv-page-img pdfv-overlay-top"
              />
            </div>
            <div v-else class="pdfv-missing">—</div>
          </div>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.pdfv-pane {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  color: var(--text-primary);
  overflow: hidden;
}

.pdfv-toolbar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}

.pdfv-group {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

.pdfv-right-actions {
  margin-inline-start: auto;
  flex-wrap: wrap;
}

.pdfv-title {
  font-size: 12px;
  font-weight: 700;
  color: var(--text-primary);
}

.pdfv-segmented {
  display: inline-flex;
  align-items: center;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 1px;
  gap: 2px;
}

.pdfv-seg-btn {
  min-height: 22px;
  padding: 0 8px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 11.5px;
  cursor: pointer;
  white-space: nowrap;
  transition: background 0.12s ease, color 0.12s ease;
}

.pdfv-seg-btn:hover {
  color: var(--text-primary);
}

.pdfv-seg-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.pdfv-seg-btn.active {
  background: var(--accent-soft);
  color: var(--accent-text);
  font-weight: 600;
}

.pdfv-page-label {
  font-size: 11.8px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  color: var(--text-primary);
  padding: 0 4px;
  white-space: nowrap;
}

.pdfv-zoom-pct {
  font-family: var(--font-mono);
  font-variant-numeric: tabular-nums;
  min-width: 44px;
  justify-content: center;
}

.pdfv-renderer-badge {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 22px;
  padding: 0 8px;
  border-radius: 999px;
  border: 1px solid var(--border);
  background: var(--bg-input);
  color: var(--text-secondary);
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
}

.pdfv-renderer-badge.is-native {
  background: var(--accent-soft);
  border-color: color-mix(in srgb, var(--accent) 45%, var(--border));
  color: var(--accent-text);
}

.pdfv-renderer-badge.is-fallback {
  background: var(--diff-amber-bg);
  border-color: color-mix(in srgb, var(--diff-amber) 45%, var(--border));
  color: var(--text-primary);
}

.pdfv-renderer-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--accent);
}

.pdfv-renderer-badge.is-fallback .pdfv-renderer-dot {
  background: var(--diff-amber);
}

.pdfv-notice {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 12px;
  background: var(--diff-amber-bg);
  border-bottom: 1px solid var(--border);
  color: var(--text-primary);
  font-size: 12px;
  flex-shrink: 0;
}

.pdfv-stage {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 12px;
  background: var(--bg-surface);
}

.pdfv-state {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  min-height: 220px;
  color: var(--text-secondary);
  font-size: 12.5px;
  text-align: center;
}

.pdfv-error {
  color: var(--diff-red);
}

.pdfv-side-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
  align-items: start;
}

@media (max-width: 720px) {
  .pdfv-side-grid {
    grid-template-columns: 1fr;
  }
}

.pdfv-single-wrap {
  display: flex;
  justify-content: center;
}

.pdfv-card {
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 8px;
  overflow: hidden;
  min-width: 0;
}

.pdfv-card-single {
  width: 100%;
  max-width: 980px;
}

.pdfv-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
}

.pdfv-dims {
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}

.pdfv-canvas-wrap {
  overflow: auto;
  padding: 10px;
  display: flex;
  justify-content: center;
  align-items: flex-start;
  background: var(--bg-gutter);
}

.pdfv-page-img {
  display: block;
  max-width: none;
  height: auto;
  background: #ffffff;
  border: 1px solid var(--border);
  border-radius: 4px;
  box-shadow: var(--shadow-soft);
}

.pdfv-css-overlay {
  position: relative;
  display: inline-block;
}

.pdfv-css-overlay .pdfv-page-img {
  width: 100%;
}

.pdfv-overlay-top {
  position: absolute;
  inset: 0;
  opacity: 0.5;
  mix-blend-mode: multiply;
}

.pdfv-missing {
  padding: 48px 16px;
  color: var(--text-secondary);
  font-size: 13px;
}
</style>
