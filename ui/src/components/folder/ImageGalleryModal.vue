<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { localeTag, t, tr } from '../../i18n';
import {
  compareImageFoldersGallery,
  exportImageGalleryHtml,
  saveExportReport,
} from '../../api/ipc';
import type { ImageGalleryItem, ImageGalleryReport } from '../../api/types';
import { basename } from '../../utils/format';

type GalleryStatusFilter = 'all' | 'different' | 'orphans' | 'identical';

const props = defineProps<{
  open: boolean;
  leftPath: string;
  rightPath: string;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'open-image-diff', leftPath: string, rightPath: string, title: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const titleId = useId();
const toleranceInputId = useId();

const tolerance = ref<number>(0);
const ignoreAlpha = ref<boolean>(false);
const statusFilter = ref<GalleryStatusFilter>('all');
const loading = ref<boolean>(false);
const exporting = ref<boolean>(false);
const error = ref<string | null>(null);
const report = shallowRef<ImageGalleryReport | null>(null);

let scanSeq = 0;

function normalizedTolerance(): number {
  const raw = String(tolerance.value ?? '0').trim();
  const parsed = Number(raw);
  if (!Number.isFinite(parsed)) return 0;
  return Math.max(0, Math.min(32, Math.round(parsed)));
}

const orphanCount = computed(() => {
  const rep = report.value;
  if (!rep) return 0;
  return rep.leftOnlyCount + rep.rightOnlyCount;
});

const filteredItems = computed<ImageGalleryItem[]>(() => {
  const items = report.value?.items ?? [];
  switch (statusFilter.value) {
    case 'different':
      return items.filter((it) => it.status === 'different');
    case 'orphans':
      return items.filter((it) => it.status === 'leftOnly' || it.status === 'rightOnly');
    case 'identical':
      return items.filter((it) => it.status === 'identical');
    default:
      return items;
  }
});

function formatSsim(val: number | null | undefined): string {
  if (typeof val !== 'number' || !Number.isFinite(val)) return '—';
  return val.toFixed(4);
}

function formatPsnr(val: number | null | undefined): string {
  if (val === null || val === undefined || Number.isNaN(val)) return '—';
  if (!Number.isFinite(val)) return '∞ dB';
  return `${val.toFixed(1)} dB`;
}

function formatMismatch(val: number | null | undefined): string {
  if (typeof val !== 'number' || !Number.isFinite(val)) return '0.00%';
  return `${val.toFixed(2)}%`;
}

function formatDims(w?: number | null, h?: number | null): string {
  if (typeof w === 'number' && typeof h === 'number' && w > 0 && h > 0) {
    return `${w}×${h}`;
  }
  return '';
}

function statusBadgeLabel(status: ImageGalleryItem['status']): string {
  switch (status) {
    case 'different':
      return tr('存在差异', 'Different');
    case 'identical':
      return tr('完全相同', 'Identical');
    case 'leftOnly':
      return tr('仅左侧', 'Left Only');
    case 'rightOnly':
      return tr('仅右侧', 'Right Only');
    default:
      return tr('读取失败', 'Error');
  }
}

function statusBadgeClass(status: ImageGalleryItem['status']): string {
  switch (status) {
    case 'different':
      return 'red';
    case 'identical':
      return 'green';
    case 'leftOnly':
      return 'purple';
    case 'rightOnly':
      return 'blue';
    default:
      return 'amber';
  }
}

async function runGalleryScan() {
  const left = props.leftPath.trim();
  const right = props.rightPath.trim();
  if (!left || !right) {
    error.value = tr('请先选择左侧和右侧目录', 'Please select both left and right folders first');
    report.value = null;
    return;
  }
  const tol = normalizedTolerance();
  tolerance.value = tol;
  const seq = ++scanSeq;
  loading.value = true;
  error.value = null;
  try {
    const res = await compareImageFoldersGallery(left, right, tol, ignoreAlpha.value);
    if (seq !== scanSeq) return;
    report.value = res;
  } catch (err) {
    if (seq !== scanSeq) return;
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    if (seq === scanSeq) {
      loading.value = false;
    }
  }
}

async function exportGalleryHtml() {
  if (!report.value || exporting.value) return;
  exporting.value = true;
  try {
    const html = await exportImageGalleryHtml(report.value, localeTag());
    const saved = await saveExportReport(
      `image-gallery-report-${Date.now()}.html`,
      html,
      'HTML Report',
      ['html'],
    );
    if (saved) {
      emit(
        'notify',
        tr('已导出视觉回归画廊报告：', 'Exported visual regression gallery HTML report: ') + saved,
        'success',
      );
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    exporting.value = false;
  }
}

function openItemImageDiff(item: ImageGalleryItem) {
  const left = item.leftPath ?? '';
  const right = item.rightPath ?? '';
  if (!left && !right) return;
  emit('open-image-diff', left, right, basename(item.relPath) || item.relPath);
}

function onKeyDown(ev: KeyboardEvent) {
  if (!props.open) return;
  if (ev.key === 'Escape' && !document.querySelector('.app-dialog-card')) {
    ev.stopPropagation();
    emit('close');
  }
}

watch(
  () => props.open,
  (isOpen) => {
    if (isOpen) {
      statusFilter.value = 'all';
      window.addEventListener('keydown', onKeyDown);
      void runGalleryScan();
    } else {
      window.removeEventListener('keydown', onKeyDown);
      scanSeq++;
    }
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeyDown);
  scanSeq++;
});
</script>

<template>
  <div
    v-if="open"
    class="ig-overlay"
    role="dialog"
    aria-modal="true"
    :aria-labelledby="titleId"
    data-testid="image-gallery-modal"
    @click.self="emit('close')"
  >
    <div class="ig-card">
      <div class="ig-head">
        <div class="ig-title-wrap">
          <Icon name="pictureCompare" :size="16" />
          <h2 :id="titleId" class="ig-title">
            {{ tr('视觉回归画廊', 'Batch Visual Image Regression Gallery') }}
          </h2>
          <span v-if="report" class="stat-pill">
            {{ report.totalItems }} {{ tr('张图片', 'images') }}
          </span>
        </div>

        <div class="ig-head-actions">
          <button
            type="button"
            class="btn sm"
            data-testid="btn-gallery-export-html"
            :disabled="!report || loading || exporting"
            :title="tr('导出包含缩略图与指标的独立 HTML 画廊报告', 'Export standalone visual regression HTML gallery report')"
            @click="exportGalleryHtml"
          >
            <Icon name="download" :size="12" />
            {{ tr('导出画廊报告 (HTML)', 'Export Gallery HTML') }}
          </button>
          <button
            type="button"
            class="btn sm ghost"
            data-testid="btn-gallery-close"
            :aria-label="t('close')"
            @click="emit('close')"
          >
            <Icon name="close" :size="13" />
          </button>
        </div>
      </div>

      <!-- Controls Bar -->
      <div class="ig-controls">
        <div class="ig-control-field">
          <label :for="toleranceInputId" class="ig-control-label">
            {{ tr('像素容差', 'Tolerance') }}:
            <strong class="mono">{{ tolerance }}</strong>
          </label>
          <input
            :id="toleranceInputId"
            v-model.number="tolerance"
            type="range"
            min="0"
            max="32"
            step="1"
            class="ig-slider"
            data-testid="range-gallery-tolerance"
            :title="tr('单通道像素容差（0 为严格逐像素一致，最高 32）', 'Per-channel pixel tolerance (0 = exact match, up to 32)')"
            @change="runGalleryScan"
          />
        </div>

        <label
          class="ig-check"
          :title="tr('对比像素差异时忽略 Alpha 透明通道变化', 'Ignore Alpha transparency channel differences')"
        >
          <input
            v-model="ignoreAlpha"
            type="checkbox"
            data-testid="chk-gallery-ignore-alpha"
            @change="runGalleryScan"
          />
          {{ tr('忽略透明通道 (Alpha)', 'Ignore Alpha') }}
        </label>

        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-gallery-refresh"
          :disabled="loading"
          @click="runGalleryScan"
        >
          <Icon name="refresh" :size="12" />
          {{ tr('刷新扫描', 'Refresh') }}
        </button>

        <div class="ig-filter-group" role="group" :aria-label="tr('按状态筛选图片', 'Filter images by status')">
          <button
            type="button"
            class="btn sm"
            data-testid="filter-gallery-all"
            :class="{ active: statusFilter === 'all' }"
            @click="statusFilter = 'all'"
          >
            {{ tr('全部', 'All') }}
            <span v-if="report" class="ig-pill-cnt">{{ report.totalItems }}</span>
          </button>
          <button
            type="button"
            class="btn sm"
            data-testid="filter-gallery-different"
            :class="{ active: statusFilter === 'different' }"
            @click="statusFilter = 'different'"
          >
            {{ tr('差异', 'Different') }}
            <span v-if="report" class="ig-pill-cnt" :class="{ warn: report.differentCount > 0 }">
              {{ report.differentCount }}
            </span>
          </button>
          <button
            type="button"
            class="btn sm"
            data-testid="filter-gallery-orphans"
            :class="{ active: statusFilter === 'orphans' }"
            @click="statusFilter = 'orphans'"
          >
            {{ tr('孤立', 'Orphans') }}
            <span v-if="report" class="ig-pill-cnt">{{ orphanCount }}</span>
          </button>
          <button
            type="button"
            class="btn sm"
            data-testid="filter-gallery-identical"
            :class="{ active: statusFilter === 'identical' }"
            @click="statusFilter = 'identical'"
          >
            {{ tr('相同', 'Identical') }}
            <span v-if="report" class="ig-pill-cnt">{{ report.identicalCount }}</span>
          </button>
        </div>
      </div>

      <div v-if="report?.truncated" class="ig-trunc-banner" role="status">
        <span>
          ⚠ {{ tr('目录中图片数量超过单次画廊上限，仅展示前部分结果', 'Image count exceeded gallery limit; showing truncated results') }}
        </span>
      </div>

      <div class="ig-body">
        <div v-if="loading" class="ig-state" data-testid="gallery-loading" role="status">
          <span class="ig-spinner" aria-hidden="true" />
          <span>{{ tr('正在扫描图片并生成像素差异缩略图与 SSIM 指标...', 'Scanning image pairs and computing pixel diff thumbnails & SSIM...') }}</span>
        </div>

        <div v-else-if="error" class="ig-state ig-error" data-testid="gallery-error" role="alert">
          <span>{{ error }}</span>
          <button type="button" class="btn sm" @click="runGalleryScan">
            {{ tr('重试', 'Retry') }}
          </button>
        </div>

        <template v-else-if="report">
          <!-- Summary Cards -->
          <div class="ig-summary-grid" data-testid="gallery-summary-cards">
            <div class="ig-stat-card" data-testid="gallery-stat-total">
              <div class="ig-stat-label">{{ tr('图片总数', 'Total') }}</div>
              <div class="ig-stat-value mono">{{ report.totalItems }}</div>
            </div>
            <div
              class="ig-stat-card"
              :class="{ 'is-danger': report.differentCount > 0 }"
              data-testid="gallery-stat-different"
            >
              <div class="ig-stat-label">{{ tr('存在差异', 'Different') }}</div>
              <div class="ig-stat-value mono">{{ report.differentCount }}</div>
            </div>
            <div class="ig-stat-card is-success" data-testid="gallery-stat-identical">
              <div class="ig-stat-label">{{ tr('完全相同', 'Identical') }}</div>
              <div class="ig-stat-value mono">{{ report.identicalCount }}</div>
            </div>
            <div class="ig-stat-card" data-testid="gallery-stat-orphans">
              <div class="ig-stat-label">{{ tr('单侧孤立', 'Orphans') }}</div>
              <div class="ig-stat-value mono">
                {{ orphanCount }}
                <span v-if="orphanCount > 0" class="ig-stat-sub">
                  (L {{ report.leftOnlyCount }} / R {{ report.rightOnlyCount }})
                </span>
              </div>
            </div>
            <div class="ig-stat-card" data-testid="gallery-stat-avg-ssim">
              <div class="ig-stat-label">{{ tr('平均 SSIM', 'Avg SSIM') }}</div>
              <div class="ig-stat-value mono">{{ formatSsim(report.avgSsim) }}</div>
            </div>
          </div>

          <div v-if="report.totalItems === 0" class="ig-empty" data-testid="gallery-empty">
            <Icon name="pictureCompare" :size="32" />
            <div class="ig-empty-title">{{ tr('未在两侧目录中发现可对比的图片文件', 'No image files found in the selected folders') }}</div>
            <div class="ig-empty-sub">
              {{ tr('支持 PNG / JPG / WebP / GIF / BMP / TIFF / SVG / ICO 批量视觉回归扫描', 'Supports batch visual regression scanning for PNG, JPG, WebP, GIF, BMP, TIFF, SVG, and ICO') }}
            </div>
          </div>

          <div v-else-if="filteredItems.length === 0" class="ig-empty" data-testid="gallery-filter-empty">
            <Icon name="check" :size="28" style="color: var(--diff-green)" />
            <div class="ig-empty-title">{{ tr('当前筛选条件下没有图片项', 'No images match the active filter') }}</div>
            <button type="button" class="btn sm" @click="statusFilter = 'all'">
              {{ tr('显示全部图片', 'Show All Images') }}
            </button>
          </div>

          <!-- Responsive Thumbnail Grid -->
          <div v-else class="ig-grid" data-testid="gallery-grid">
            <article
              v-for="item in filteredItems"
              :key="item.relPath"
              class="ig-item-card"
              :class="`st-${item.status}`"
              data-testid="gallery-item-card"
            >
              <div class="ig-item-head">
                <span class="ig-item-path mono" :title="item.relPath">{{ item.relPath }}</span>
                <span class="stat-pill" :class="statusBadgeClass(item.status)">
                  {{ statusBadgeLabel(item.status) }}
                </span>
              </div>

              <div class="ig-item-metrics">
                <span
                  v-if="item.status === 'different' || item.status === 'identical'"
                  class="ig-metric-pill mono"
                  :class="item.mismatchPercent > 0 ? 'warn' : 'ok'"
                  data-testid="gallery-pill-mismatch"
                >
                  {{ tr('差异', 'Mismatch') }} {{ formatMismatch(item.mismatchPercent) }}
                </span>
                <span
                  v-if="typeof item.ssim === 'number' && Number.isFinite(item.ssim)"
                  class="ig-metric-pill mono"
                  data-testid="gallery-pill-ssim"
                >
                  SSIM {{ formatSsim(item.ssim) }}
                </span>
                <span
                  v-if="typeof item.psnrDb === 'number' && !Number.isNaN(item.psnrDb)"
                  class="ig-metric-pill mono"
                  data-testid="gallery-pill-psnr"
                >
                  PSNR {{ formatPsnr(item.psnrDb) }}
                </span>
              </div>

              <div class="ig-thumbs-row">
                <!-- Left Thumbnail -->
                <div class="ig-thumb-slot">
                  <div class="ig-thumb-head">
                    <span>{{ t('leftSide') }}</span>
                    <span v-if="formatDims(item.leftWidth, item.leftHeight)" class="mono">
                      {{ formatDims(item.leftWidth, item.leftHeight) }}
                    </span>
                  </div>
                  <div class="ig-thumb-stage">
                    <img
                      v-if="item.leftThumbUrl"
                      :src="item.leftThumbUrl"
                      :alt="`${item.relPath} (${t('leftSide')})`"
                      class="ig-thumb-img"
                      loading="lazy"
                    />
                    <span v-else class="ig-thumb-placeholder">
                      {{ tr('无图像', 'Missing') }}
                    </span>
                  </div>
                </div>

                <!-- Diff Thumbnail -->
                <div class="ig-thumb-slot">
                  <div class="ig-thumb-head">
                    <span>{{ tr('差异热图', 'Diff') }}</span>
                  </div>
                  <div class="ig-thumb-stage">
                    <img
                      v-if="item.diffThumbUrl"
                      :src="item.diffThumbUrl"
                      :alt="`${item.relPath} (${tr('差异热图', 'Diff')})`"
                      class="ig-thumb-img"
                      loading="lazy"
                    />
                    <span v-else-if="item.status === 'identical'" class="ig-thumb-placeholder ok">
                      {{ tr('无差异', 'Identical') }}
                    </span>
                    <span v-else class="ig-thumb-placeholder">
                      {{ item.status === 'error' ? tr('解码失败', 'Error') : tr('单侧孤立', 'Orphan') }}
                    </span>
                  </div>
                </div>

                <!-- Right Thumbnail -->
                <div class="ig-thumb-slot">
                  <div class="ig-thumb-head">
                    <span>{{ t('rightSide') }}</span>
                    <span v-if="formatDims(item.rightWidth, item.rightHeight)" class="mono">
                      {{ formatDims(item.rightWidth, item.rightHeight) }}
                    </span>
                  </div>
                  <div class="ig-thumb-stage">
                    <img
                      v-if="item.rightThumbUrl"
                      :src="item.rightThumbUrl"
                      :alt="`${item.relPath} (${t('rightSide')})`"
                      class="ig-thumb-img"
                      loading="lazy"
                    />
                    <span v-else class="ig-thumb-placeholder">
                      {{ tr('无图像', 'Missing') }}
                    </span>
                  </div>
                </div>
              </div>

              <div v-if="item.error" class="ig-item-err mono">{{ item.error }}</div>

              <div class="ig-item-foot">
                <button
                  type="button"
                  class="btn sm primary"
                  data-testid="btn-gallery-open-diff"
                  :disabled="!item.leftPath && !item.rightPath"
                  @click="openItemImageDiff(item)"
                >
                  <Icon name="pictureCompare" :size="12" />
                  {{ tr('打开详图对比', 'Open Image Diff') }}
                </button>
              </div>
            </article>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.ig-overlay {
  position: fixed;
  inset: 0;
  z-index: 125;
  background: rgba(0, 0, 0, 0.56);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 12px;
  overscroll-behavior: contain;
}
.ig-card {
  width: min(1040px, calc(100vw - 24px));
  max-width: 1040px;
  max-height: min(86vh, calc(100vh - 24px));
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  min-width: 0;
}
.ig-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.ig-title-wrap {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  flex-wrap: wrap;
}
.ig-title {
  margin: 0;
  font-size: 13.5px;
  font-weight: 700;
  color: var(--text-primary);
}
.ig-head-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
}
.ig-controls {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 8px 14px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
  flex-shrink: 0;
}
.ig-control-field {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}
.ig-control-label {
  font-size: 11.8px;
  color: var(--text-secondary);
  white-space: nowrap;
}
.ig-slider {
  width: 112px;
  accent-color: var(--accent);
  cursor: pointer;
}
.ig-check {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 11.8px;
  color: var(--text-secondary);
  cursor: pointer;
  white-space: nowrap;
}
.ig-filter-group {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  margin-left: auto;
  flex-wrap: wrap;
}
.ig-pill-cnt {
  margin-left: 3px;
  padding: 0 5px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 700;
  background: var(--bg-elevated);
  color: var(--text-secondary);
}
.ig-pill-cnt.warn {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.ig-trunc-banner {
  padding: 6px 14px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  border-bottom: 1px solid var(--border);
  font-size: 11.8px;
  flex-shrink: 0;
}
.ig-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  overscroll-behavior: contain;
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.ig-state {
  flex: 1;
  min-height: 240px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 10px;
  flex-wrap: wrap;
  color: var(--text-secondary);
  font-size: 12.5px;
}
.ig-error {
  color: var(--diff-red);
}
.ig-spinner {
  width: 15px;
  height: 15px;
  border-radius: 50%;
  border: 2px solid var(--accent);
  border-top-color: transparent;
  animation: ig-spin 0.8s linear infinite;
}
@keyframes ig-spin {
  to {
    transform: rotate(360deg);
  }
}
.ig-summary-grid {
  display: grid;
  grid-template-columns: repeat(5, minmax(0, 1fr));
  gap: 8px;
}
@media (max-width: 720px) {
  .ig-summary-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
.ig-stat-card {
  padding: 9px 11px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
}
.ig-stat-card.is-danger {
  border-color: var(--diff-red);
  background: var(--diff-red-bg);
}
.ig-stat-card.is-success {
  border-color: var(--border);
}
.ig-stat-label {
  font-size: 11.2px;
  color: var(--text-muted);
  font-weight: 500;
}
.ig-stat-value {
  font-size: 17px;
  font-weight: 700;
  color: var(--text-primary);
  font-variant-numeric: tabular-nums;
}
.ig-stat-card.is-danger .ig-stat-value {
  color: var(--diff-red);
}
.ig-stat-card.is-success .ig-stat-value {
  color: var(--diff-green);
}
.ig-stat-sub {
  font-size: 11px;
  font-weight: 500;
  color: var(--text-muted);
}
.ig-empty {
  flex: 1;
  min-height: 210px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  text-align: center;
  color: var(--text-secondary);
  padding: 24px 12px;
}
.ig-empty-title {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--text-primary);
}
.ig-empty-sub {
  font-size: 11.8px;
  color: var(--text-muted);
}
.ig-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(460px, 100%), 1fr));
  gap: 10px;
}
.ig-item-card {
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-surface);
  padding: 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}
.ig-item-card.st-different {
  border-color: var(--diff-red);
}
.ig-item-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  min-width: 0;
}
.ig-item-path {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  min-width: 0;
}
.ig-item-metrics {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.ig-metric-pill {
  display: inline-flex;
  align-items: center;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
  color: var(--text-secondary);
}
.ig-metric-pill.warn {
  background: var(--diff-red-bg);
  border-color: var(--diff-red);
  color: var(--diff-red);
}
.ig-metric-pill.ok {
  background: var(--diff-green-bg);
  border-color: var(--diff-green);
  color: var(--diff-green);
}
.ig-thumbs-row {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 6px;
}
.ig-thumb-slot {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
}
.ig-thumb-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 4px;
  font-size: 10.8px;
  color: var(--text-muted);
}
.ig-thumb-stage {
  height: 116px;
  border-radius: 6px;
  border: 1px solid var(--border-subtle);
  background:
    repeating-conic-gradient(var(--bg-elevated) 0% 25%, var(--bg-panel) 0% 50%)
    50% / 14px 14px;
  display: flex;
  align-items: center;
  justify-content: center;
  overflow: hidden;
  padding: 4px;
}
.ig-thumb-img {
  max-width: 100%;
  max-height: 100%;
  object-fit: contain;
  display: block;
}
.ig-thumb-placeholder {
  font-size: 11px;
  color: var(--text-muted);
}
.ig-thumb-placeholder.ok {
  color: var(--diff-green);
  font-weight: 600;
}
.ig-item-err {
  font-size: 11px;
  color: var(--diff-red);
  background: var(--diff-red-bg);
  border-radius: 5px;
  padding: 4px 7px;
  word-break: break-word;
}
.ig-item-foot {
  display: flex;
  justify-content: flex-end;
  padding-top: 2px;
}
.mono {
  font-family: var(--font-mono);
}
</style>
