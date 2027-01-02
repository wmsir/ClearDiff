<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { localizeDisplayText, t, tr } from '../../i18n';
import { compareOfficePagesVisual } from '../../api/ipc';
import type { OfficeVisualPageCompare } from '../../api/types';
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
}>();

const titleId = useId();
const pageIndex = ref(0);
const showOverlay = ref(false);
const loading = ref(false);
const error = ref<string | null>(null);
const result = shallowRef<OfficeVisualPageCompare | null>(null);
let loadSeq = 0;

const totalPages = computed<number>(() => {
  const r = result.value;
  if (!r) return 1;
  return Math.max(1, r.leftTotalPages, r.rightTotalPages);
});

const leftDisplayName = computed(
  () => basename(props.leftPath.trim()) || (props.leftLabel ?? '').trim() || t('leftSide'),
);
const rightDisplayName = computed(
  () => basename(props.rightPath.trim()) || (props.rightLabel ?? '').trim() || t('rightSide'),
);

const rendererBadge = computed<{ label: string; tone: 'green' | 'blue' | 'neutral'; title: string } | null>(() => {
  const raw = (result.value?.renderer ?? '').trim();
  if (!raw) return null;
  const low = raw.toLowerCase();
  if (low.includes('libreoffice')) {
    return {
      label: 'LibreOffice PDF',
      tone: 'green',
      title: tr(
        '使用 LibreOffice 高保真 PDF 排版引擎逐页渲染',
        'High-fidelity page rendering powered by LibreOffice PDF',
      ),
    };
  }
  if (low.includes('builtin')) {
    return {
      label: tr('内置版式卡片', 'Built-in Visual Card'),
      tone: 'blue',
      title: tr(
        '使用内置离线版式卡片渲染（安装 LibreOffice 可自动升级为高保真 PDF 渲染）',
        'Rendered using the built-in offline visual card (install LibreOffice for PDF fidelity)',
      ),
    };
  }
  return {
    label: raw,
    tone: 'neutral',
    title: raw,
  };
});

async function loadPage(targetIndex = pageIndex.value) {
  const seq = ++loadSeq;
  const lp = props.leftPath.trim();
  const rp = props.rightPath.trim();
  if (!lp && !rp) {
    result.value = null;
    error.value = tr('请先选择待对比的文档文件', 'Select document files to preview');
    return;
  }
  const safePage = Math.max(0, targetIndex);
  pageIndex.value = safePage;
  loading.value = true;
  error.value = null;
  try {
    const res = await compareOfficePagesVisual(lp || rp, rp || lp, safePage);
    if (seq !== loadSeq) return;
    result.value = res;
    pageIndex.value = res.pageIndex;
  } catch (err) {
    if (seq !== loadSeq) return;
    result.value = null;
    error.value = localizeDisplayText(err instanceof Error ? err.message : String(err));
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

function stepPage(delta: -1 | 1) {
  const next = Math.max(0, Math.min(totalPages.value - 1, pageIndex.value + delta));
  if (next !== pageIndex.value) {
    void loadPage(next);
  }
}

watch(
  () => [props.open, props.leftPath, props.rightPath] as const,
  ([isOpen]) => {
    if (isOpen) {
      showOverlay.value = false;
      void loadPage(0);
    }
  },
  { immediate: true },
);

function onWindowKeydown(e: KeyboardEvent) {
  if (!props.open) return;
  if (e.key === 'Escape') {
    e.preventDefault();
    e.stopPropagation();
    emit('close');
  } else if (e.key === 'ArrowLeft' || e.key === 'PageUp') {
    if (!loading.value && pageIndex.value > 0) {
      e.preventDefault();
      stepPage(-1);
    }
  } else if (e.key === 'ArrowRight' || e.key === 'PageDown') {
    if (!loading.value && pageIndex.value + 1 < totalPages.value) {
      e.preventDefault();
      stepPage(1);
    }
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
    class="ov-overlay"
    role="dialog"
    aria-modal="true"
    :aria-labelledby="titleId"
    data-testid="office-visual-pane"
    @mousedown.self="emit('close')"
  >
    <div class="ov-modal modal-card">
      <div class="ov-toolbar">
        <span :id="titleId" class="ov-title">{{ tr('文档版式视觉对比', 'Visual Page Diff') }}</span>
        <div class="ov-nav">
          <button
            type="button"
            class="btn sm"
            data-testid="btn-office-visual-prev"
            :disabled="loading || pageIndex <= 0"
            @click="stepPage(-1)"
          >
            {{ tr('上一页', 'Prev Page') }}
          </button>
          <span class="mono ov-page-label" data-testid="office-visual-page-label">
            {{ pageIndex + 1 }} / {{ totalPages }}
          </span>
          <button
            type="button"
            class="btn sm"
            data-testid="btn-office-visual-next"
            :disabled="loading || pageIndex + 1 >= totalPages"
            @click="stepPage(1)"
          >
            {{ tr('下一页', 'Next Page') }}
          </button>
        </div>
        <button
          type="button"
          class="btn sm"
          :class="{ active: showOverlay }"
          :aria-pressed="showOverlay"
          data-testid="btn-office-visual-overlay"
          :disabled="!result?.diffOverlayDataUrl"
          @click="showOverlay = !showOverlay"
        >
          {{ tr('差异叠加层', 'Diff Overlay') }}
        </button>
        <span
          v-if="result"
          class="stat-pill"
          :class="result.visualIdentical ? 'green' : result.mismatchPercent > 5 ? 'red' : 'amber'"
          data-testid="office-visual-mismatch-pill"
        >
          {{
            result.visualIdentical
              ? tr('0.00% 视觉一致', '0.00% Identical')
              : `${result.mismatchPercent.toFixed(2)}% ${tr('差异', 'Diff')}`
          }}
        </span>
        <span
          v-if="rendererBadge"
          class="ov-renderer-tag"
          :class="`tone-${rendererBadge.tone}`"
          :title="rendererBadge.title"
          data-testid="office-visual-renderer-badge"
        >
          {{ rendererBadge.label }}
        </span>
        <div style="flex: 1" />
        <button
          type="button"
          class="btn sm"
          :disabled="loading"
          data-testid="btn-office-visual-refresh"
          @click="loadPage(pageIndex)"
        >
          <Icon name="refresh" :size="12" /> {{ tr('刷新', 'Refresh') }}
        </button>
        <button
          type="button"
          class="btn sm ghost"
          data-testid="btn-office-visual-close"
          :aria-label="t('close')"
          @click="emit('close')"
        >
          <Icon name="close" :size="13" />
        </button>
      </div>

      <div v-if="loading" class="ov-state">
        {{ tr('正在渲染文档页面对比...', 'Rendering visual document pages...') }}
      </div>
      <div v-else-if="error" class="ov-state ov-error">
        {{ error }}
      </div>
      <div v-else-if="result" class="ov-canvas">
        <div v-if="showOverlay && result.diffOverlayDataUrl" class="ov-overlay-wrap">
          <div class="ov-card-head">
            <span class="side-pill out">{{ tr('差异叠加图', 'Diff Overlay') }}</span>
            <span class="mono ov-dim">{{ result.width }} × {{ result.height }}</span>
          </div>
          <img
            :src="result.diffOverlayDataUrl"
            class="ov-page-img"
            :alt="tr('文档差异叠加预览图', 'Visual page diff overlay')"
          />
        </div>
        <div v-else class="ov-side-grid">
          <div class="ov-page-card">
            <div class="ov-card-head">
              <span class="side-pill left">{{ t('leftSide') }}</span>
              <span class="ov-card-name mono">{{ leftDisplayName }}</span>
              <span v-if="result.left" class="mono ov-dim">
                {{ result.left.width }} × {{ result.left.height }}
              </span>
            </div>
            <img
              v-if="result.left?.dataUrl"
              :src="result.left.dataUrl"
              class="ov-page-img"
              :alt="tr('左侧文档页面预览', 'Left document page preview')"
            />
            <div v-else class="ov-missing">
              {{ tr('左侧文档无此页', 'No page on Left document') }}
            </div>
          </div>
          <div class="ov-page-card">
            <div class="ov-card-head">
              <span class="side-pill right">{{ t('rightSide') }}</span>
              <span class="ov-card-name mono">{{ rightDisplayName }}</span>
              <span v-if="result.right" class="mono ov-dim">
                {{ result.right.width }} × {{ result.right.height }}
              </span>
            </div>
            <img
              v-if="result.right?.dataUrl"
              :src="result.right.dataUrl"
              class="ov-page-img"
              :alt="tr('右侧文档页面预览', 'Right document page preview')"
            />
            <div v-else class="ov-missing">
              {{ tr('右侧文档无此页', 'No page on Right document') }}
            </div>
          </div>
        </div>
        <div v-if="result.summary" class="ov-summary">
          {{ result.summary }}
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.ov-overlay {
  position: fixed;
  inset: 0;
  z-index: 940;
  background: rgba(15, 23, 42, 0.45);
  backdrop-filter: blur(3px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
  overscroll-behavior: contain;
}
:global(:root[data-theme='dark']) .ov-overlay {
  background: rgba(0, 0, 0, 0.65);
}
.ov-modal {
  width: min(1180px, 95vw);
  height: min(88vh, 920px);
  max-width: 95vw;
  max-height: 92vh;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  overflow: hidden;
  overscroll-behavior: contain;
}
.ov-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
  flex-shrink: 0;
}
.ov-title {
  font-size: 13px;
  font-weight: 700;
  color: var(--text-primary);
}
.ov-nav {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.ov-page-label {
  font-size: 11.5px;
  color: var(--text-secondary);
  min-width: 48px;
  text-align: center;
}
.ov-renderer-tag {
  display: inline-flex;
  align-items: center;
  font-size: 11px;
  font-weight: 600;
  padding: 2px 8px;
  border-radius: 10px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-surface);
  color: var(--text-secondary);
}
.ov-renderer-tag.tone-green {
  background: var(--diff-green-bg);
  border-color: color-mix(in srgb, var(--diff-green) 45%, transparent);
  color: var(--diff-green);
}
.ov-renderer-tag.tone-blue {
  background: var(--diff-blue-bg);
  border-color: color-mix(in srgb, var(--diff-blue) 45%, transparent);
  color: var(--diff-blue);
}
.ov-state {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  color: var(--text-secondary);
  font-size: 13px;
}
.ov-error {
  color: var(--diff-red);
}
.ov-canvas {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 12px;
  display: flex;
  flex-direction: column;
  gap: 10px;
  background: var(--bg-surface);
}
.ov-side-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
  align-items: start;
}
@media (max-width: 780px) {
  .ov-side-grid {
    grid-template-columns: 1fr;
  }
}
.ov-page-card,
.ov-overlay-wrap {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
}
.ov-overlay-wrap {
  max-width: 960px;
  width: 100%;
  margin: 0 auto;
}
.ov-card-head {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.ov-card-name {
  flex: 1;
  min-width: 0;
  font-size: 11.5px;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ov-dim {
  font-size: 11px;
  color: var(--text-muted);
  flex-shrink: 0;
}
.ov-page-img {
  display: block;
  max-width: 100%;
  height: auto;
  margin: 0 auto;
  border-radius: 4px;
  border: 1px solid var(--border-subtle);
  background: #ffffff;
}
.ov-missing {
  padding: 40px 16px;
  text-align: center;
  font-size: 12px;
  color: var(--text-muted);
}
.ov-summary {
  padding: 7px 10px;
  border-radius: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
  font-size: 12px;
  color: var(--text-secondary);
}
</style>
