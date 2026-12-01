<script setup lang="ts">
import { onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { t } from '../i18n';
import { compareImages, pickFile } from '../api/ipc';
import type { ImageCompareResult } from '../api/types';
import { formatBytes } from '../utils/format';

const props = defineProps<{
  leftPath: string;
  rightPath: string;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
}>();

const leftPathIn = ref(props.leftPath);
const rightPathIn = ref(props.rightPath);
const result = ref<ImageCompareResult | null>(null);
const viewMode = ref<'diff' | 'sideBySide' | 'swipe' | 'blend'>('diff');
const tolerance = ref(5);
const ignoreAlpha = ref(false);
const zoom = ref(100);
const swipePercent = ref(50);
const blendOpacity = ref(50);
const loading = ref(false);

watch(
  () => [props.leftPath, props.rightPath],
  ([l, r]) => {
    let changed = false;
    const nextL = (l ?? '').trim();
    const nextR = (r ?? '').trim();
    if (nextL && nextL !== leftPathIn.value.trim()) {
      leftPathIn.value = nextL;
      changed = true;
    }
    if (nextR && nextR !== rightPathIn.value.trim()) {
      rightPathIn.value = nextR;
      changed = true;
    }
    if (changed && leftPathIn.value.trim() && rightPathIn.value.trim()) {
      void runCompare();
    }
  },
);

async function runCompare() {
  const l = leftPathIn.value.trim();
  const r = rightPathIn.value.trim();
  if (!l || !r) return;
  emit('update-paths', l, r);
  loading.value = true;
  try {
    result.value = await compareImages(l, r, tolerance.value, ignoreAlpha.value);
    const s = result.value.stats;
    emit(
      'status',
      `图片对比 · 差异像素 ${s.mismatchedPixels.toLocaleString()} (${s.mismatchPercent.toFixed(2)}%) · 最大通道差 ${s.maxChannelDelta}`,
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    loading.value = false;
  }
}

async function browseSide(side: 'left' | 'right') {
  const picked = await pickFile(
    side === 'left' ? '选择左侧图片' : '选择右侧图片',
    'Images',
    ['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'ico'],
  );
  if (!picked) return;
  if (side === 'left') leftPathIn.value = picked;
  else rightPathIn.value = picked;
  emit('update-paths', leftPathIn.value.trim(), rightPathIn.value.trim());
  if (leftPathIn.value.trim() && rightPathIn.value.trim()) void runCompare();
}

onMounted(() => {
  if (leftPathIn.value && rightPathIn.value) void runCompare();
});
</script>

<template>
  <div class="session-view">
    <div class="session-toolbar">
      <button class="btn primary sm" :disabled="loading || !leftPathIn || !rightPathIn" @click="runCompare">
        <Icon name="refresh" :size="13" /> {{ t('compare') }}
      </button>
      <div class="toolbar-sep" />

      <button class="btn sm" :class="{ active: viewMode === 'diff' }" @click="viewMode = 'diff'">{{ t('modeDiff') }}</button>
      <button class="btn sm" :class="{ active: viewMode === 'sideBySide' }" @click="viewMode = 'sideBySide'">{{ t('modeSideBySide') }}</button>
      <button class="btn sm" :class="{ active: viewMode === 'swipe' }" @click="viewMode = 'swipe'">{{ t('modeSwipe') }}</button>
      <button class="btn sm" :class="{ active: viewMode === 'blend' }" @click="viewMode = 'blend'">{{ t('modeBlend') }}</button>

      <div class="toolbar-sep" />

      <label class="pic-ctrl">
        {{ t('tolerance') }}: <strong>{{ tolerance }}</strong>
        <input v-model.number="tolerance" type="range" min="0" max="128" @change="runCompare" />
      </label>
      <label class="pic-ctrl">
        <input v-model="ignoreAlpha" type="checkbox" @change="runCompare" />
        {{ t('ignoreAlpha') }}
      </label>

      <div class="toolbar-sep" />
      <label class="pic-ctrl">
        缩放: <strong>{{ zoom }}%</strong>
        <input v-model.number="zoom" type="range" min="25" max="400" step="25" />
      </label>
      <button class="btn sm" @click="zoom = 100">1:1</button>

      <div style="flex: 1" />
      <button class="btn sm" :disabled="!leftPathIn || !rightPathIn" @click="emit('save-session', leftPathIn, rightPathIn)">
        <Icon name="save" :size="13" /> {{ t('saveSession') }}
      </button>
    </div>

    <div class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input v-model="leftPathIn" class="input mono" placeholder="左侧图片路径..." @keydown.enter="runCompare" />
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <Icon name="pictureCompare" :size="15" />
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input v-model="rightPathIn" class="input mono" placeholder="右侧图片路径..." @keydown.enter="runCompare" />
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
    </div>

    <!-- Metadata & Pixel Stats Bar -->
    <div v-if="result" class="pic-stats">
      <span class="stat-pill" :class="result.stats.identical ? 'green' : 'red'">
        {{ result.stats.identical ? '✓ 像素完全一致' : `差异像素: ${result.stats.mismatchedPixels.toLocaleString()} (${result.stats.mismatchPercent.toFixed(2)}%)` }}
      </span>
      <span class="stat-pill">左: {{ result.left.width }}×{{ result.left.height }} {{ result.left.format }} ({{ formatBytes(result.left.fileSize) }})</span>
      <span class="stat-pill">右: {{ result.right.width }}×{{ result.right.height }} {{ result.right.format }} ({{ formatBytes(result.right.fileSize) }})</span>
      <span class="stat-pill amber">最大通道差: {{ result.stats.maxChannelDelta }}</span>

      <label v-if="viewMode === 'swipe'" class="pic-ctrl" style="margin-left: auto">
        卷帘位置: {{ swipePercent }}%
        <input v-model.number="swipePercent" type="range" min="0" max="100" />
      </label>
      <label v-if="viewMode === 'blend'" class="pic-ctrl" style="margin-left: auto">
        右侧透明度: {{ blendOpacity }}%
        <input v-model.number="blendOpacity" type="range" min="0" max="100" />
      </label>
    </div>

    <!-- Main Visual Canvas Stage -->
    <div v-if="result" class="pic-stage">
      <!-- Mode 1: Tolerance Pixel Diff + Side Previews -->
      <div v-if="viewMode === 'diff'" class="pic-triple">
        <div class="pic-card">
          <div class="pic-card-title">左侧原图</div>
          <div class="pic-viewport">
            <img :src="result.left.dataUrl" :style="{ width: `${result.left.width * zoom / 100}px` }" alt="Left" />
          </div>
        </div>
        <div class="pic-card focus">
          <div class="pic-card-title">像素容差差异图 (红=像素变化 / 蓝=尺寸超出)</div>
          <div class="pic-viewport">
            <img :src="result.diffDataUrl" :style="{ width: `${Math.max(result.left.width, result.right.width) * zoom / 100}px` }" alt="Diff" />
          </div>
        </div>
        <div class="pic-card">
          <div class="pic-card-title">右侧原图</div>
          <div class="pic-viewport">
            <img :src="result.right.dataUrl" :style="{ width: `${result.right.width * zoom / 100}px` }" alt="Right" />
          </div>
        </div>
      </div>

      <!-- Mode 2: Side-by-Side -->
      <div v-else-if="viewMode === 'sideBySide'" class="pic-dual">
        <div class="pic-card">
          <div class="pic-card-title">左侧 ({{ result.left.width }}×{{ result.left.height }})</div>
          <div class="pic-viewport">
            <img :src="result.left.dataUrl" :style="{ width: `${result.left.width * zoom / 100}px` }" alt="Left" />
          </div>
        </div>
        <div class="pic-card">
          <div class="pic-card-title">右侧 ({{ result.right.width }}×{{ result.right.height }})</div>
          <div class="pic-viewport">
            <img :src="result.right.dataUrl" :style="{ width: `${result.right.width * zoom / 100}px` }" alt="Right" />
          </div>
        </div>
      </div>

      <!-- Mode 3: Swipe Curtain -->
      <div v-else-if="viewMode === 'swipe'" class="pic-overlay-wrap">
        <div
          class="pic-overlay-box"
          :style="{
            width: `${Math.max(result.left.width, result.right.width) * zoom / 100}px`,
            height: `${Math.max(result.left.height, result.right.height) * zoom / 100}px`,
          }"
        >
          <img :src="result.right.dataUrl" class="ov-img" alt="Right" />
          <img
            :src="result.left.dataUrl"
            class="ov-img"
            :style="{ clipPath: `inset(0 ${100 - swipePercent}% 0 0)` }"
            alt="Left"
          />
          <div class="swipe-line" :style="{ left: `${swipePercent}%` }" />
        </div>
      </div>

      <!-- Mode 4: Onion Skin Blend -->
      <div v-else class="pic-overlay-wrap">
        <div
          class="pic-overlay-box"
          :style="{
            width: `${Math.max(result.left.width, result.right.width) * zoom / 100}px`,
            height: `${Math.max(result.left.height, result.right.height) * zoom / 100}px`,
          }"
        >
          <img :src="result.left.dataUrl" class="ov-img" alt="Left" />
          <img
            :src="result.right.dataUrl"
            class="ov-img"
            :style="{ opacity: blendOpacity / 100 }"
            alt="Right"
          />
        </div>
      </div>
    </div>

    <div v-else class="empty-state">
      <Icon name="pictureCompare" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('pictureCompare') }}</div>
      <div>支持 PNG / JPEG / WebP / GIF / BMP / ICO，提供容差差异图、卷帘与透明叠加对比</div>
    </div>
  </div>
</template>

<style scoped>
.pic-ctrl {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
}
.pic-stats {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.pic-stage {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 12px;
  background: var(--bg-panel);
}
.pic-triple {
  display: grid;
  grid-template-columns: 1fr 1.25fr 1fr;
  gap: 10px;
  height: 100%;
}
.pic-dual {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
  height: 100%;
}
.pic-card {
  border: 1px solid var(--border);
  border-radius: 7px;
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  min-height: 260px;
}
.pic-card.focus {
  border-color: var(--accent);
}
.pic-card-title {
  padding: 6px 10px;
  font-size: 11.5px;
  font-weight: 600;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
}
.pic-viewport {
  flex: 1;
  overflow: auto;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 12px;
  background-image:
    linear-gradient(45deg, rgba(128, 128, 128, 0.1) 25%, transparent 25%),
    linear-gradient(-45deg, rgba(128, 128, 128, 0.1) 25%, transparent 25%),
    linear-gradient(45deg, transparent 75%, rgba(128, 128, 128, 0.1) 75%),
    linear-gradient(-45deg, transparent 75%, rgba(128, 128, 128, 0.1) 75%);
  background-size: 16px 16px;
  background-position: 0 0, 0 8px, 8px -8px, -8px 0;
}
.pic-viewport img {
  image-rendering: auto;
  box-shadow: 0 4px 18px rgba(0, 0, 0, 0.35);
}
.pic-overlay-wrap {
  width: 100%;
  height: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  overflow: auto;
}
.pic-overlay-box {
  position: relative;
  border: 1px solid var(--border);
  box-shadow: 0 8px 28px rgba(0, 0, 0, 0.35);
  overflow: hidden;
}
.ov-img {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  object-fit: contain;
}
.swipe-line {
  position: absolute;
  top: 0;
  bottom: 0;
  width: 2px;
  background: var(--accent);
  box-shadow: 0 0 8px var(--accent);
  pointer-events: none;
}
</style>
