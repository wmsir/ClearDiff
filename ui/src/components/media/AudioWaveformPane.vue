<script setup lang="ts">
import { computed, ref, shallowRef, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import { compareAudioWaveforms } from '../../api/ipc';
import type { AudioDiffRegion, AudioWaveformBin, AudioWaveformCompareResult } from '../../api/types';

const props = withDefaults(
  defineProps<{
    leftPath: string;
    rightPath: string;
    refreshNonce?: number;
  }>(),
  { refreshNonce: 0 },
);

const emit = defineEmits<{
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
}>();

const loading = ref(false);
const error = ref<string | null>(null);
const result = shallowRef<AudioWaveformCompareResult | null>(null);
const selectedRegionIdx = ref<number>(-1);
const hoveredBin = ref<AudioWaveformBin | null>(null);

let loadSeq = 0;

const SVG_W = 960;
const SVG_H = 264;
const LANE_TOP_Y = 14;
const LANE_H = 104;
const LANE_GAP = 16;
const LANE_BOT_Y = LANE_TOP_Y + LANE_H + LANE_GAP;
const RULER_Y = LANE_BOT_Y + LANE_H + 8;

async function runAudioCompare() {
  const l = props.leftPath.trim();
  const r = props.rightPath.trim();
  if (!l || !r) {
    result.value = null;
    error.value = null;
    return;
  }
  const seq = ++loadSeq;
  loading.value = true;
  error.value = null;
  try {
    const res = await compareAudioWaveforms(l, r, 160);
    if (seq !== loadSeq) return;
    result.value = res;
    selectedRegionIdx.value = res.diffRegions.length > 0 ? 0 : -1;
    hoveredBin.value = null;
    const corrPct = (res.correlation * 100).toFixed(2);
    const rmsDelta = formatSignedDb(res.rmsDeltaDb);
    emit(
      'status',
      tr('音频波形对比', 'Audio Waveform Diff') +
        ` · ${tr('相关性', 'Correlation')} ${corrPct}% · ΔRMS ${rmsDelta} · ${tr('差异时段', 'Diff Regions')}: ${res.diffRegions.length}`,
    );
  } catch (err) {
    if (seq !== loadSeq) return;
    result.value = null;
    error.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

watch(
  () => [props.leftPath, props.rightPath, props.refreshNonce] as const,
  () => {
    void runAudioCompare();
  },
  { immediate: true },
);

const maxDurationSecs = computed<number>(() => {
  const res = result.value;
  if (!res) return 1;
  return Math.max(res.left.durationSecs, res.right.durationSecs, 0.001);
});

const correlationPercent = computed<string>(() => {
  const res = result.value;
  if (!res || !Number.isFinite(res.correlation)) return '—';
  return `${(res.correlation * 100).toFixed(2)}%`;
});

const correlationTone = computed<string>(() => {
  const c = result.value?.correlation ?? 0;
  if (c >= 0.995) return 'green';
  if (c >= 0.85) return 'amber';
  return 'red';
});

function formatDuration(secs: number): string {
  if (!Number.isFinite(secs) || secs < 0) return '0.00s';
  const mins = Math.floor(secs / 60);
  const rem = secs - mins * 60;
  if (mins > 0) {
    return `${String(mins).padStart(2, '0')}:${rem.toFixed(3).padStart(6, '0')}`;
  }
  return `${rem.toFixed(3)}s`;
}

function formatDbfs(val: number): string {
  if (!Number.isFinite(val) || val <= -119.5) return '-∞ dBFS';
  return `${val.toFixed(2)} dBFS`;
}

function formatSignedDb(val: number): string {
  if (!Number.isFinite(val)) return '—';
  if (Math.abs(val) < 0.005) return '0.00 dB';
  return `${val > 0 ? '+' : ''}${val.toFixed(2)} dB`;
}

function formatSampleRate(sr: number): string {
  if (!Number.isFinite(sr) || sr <= 0) return '—';
  return `${sr.toLocaleString()} Hz`;
}

function formatChannels(ch: number): string {
  if (ch === 1) return tr('1 声道 (单声道)', '1 ch (Mono)');
  if (ch === 2) return tr('2 声道 (立体声)', '2 ch (Stereo)');
  return `${ch} ch`;
}

function clampAmp(v: number): number {
  if (!Number.isFinite(v)) return 0;
  return Math.max(0, Math.min(1, v));
}

function buildEnvelopePolygon(
  bins: AudioWaveformBin[],
  pickVal: (b: AudioWaveformBin) => number,
  laneY: number,
  laneH: number,
): string {
  if (bins.length === 0) return '';
  const midY = laneY + laneH / 2;
  const maxHalf = laneH / 2 - 4;
  const stepX = SVG_W / Math.max(1, bins.length);
  const upper: string[] = [];
  const lower: string[] = [];
  for (let i = 0; i < bins.length; i++) {
    const x = (i + 0.5) * stepX;
    const h = Math.max(0.8, clampAmp(pickVal(bins[i])) * maxHalf);
    upper.push(`${x.toFixed(1)},${(midY - h).toFixed(1)}`);
    lower.push(`${x.toFixed(1)},${(midY + h).toFixed(1)}`);
  }
  lower.reverse();
  return `${upper.join(' ')} ${lower.join(' ')}`;
}

const leftPeakPolygon = computed(() =>
  result.value ? buildEnvelopePolygon(result.value.bins, (b) => b.leftPeak, LANE_TOP_Y, LANE_H) : '',
);
const leftRmsPolygon = computed(() =>
  result.value ? buildEnvelopePolygon(result.value.bins, (b) => b.leftRms, LANE_TOP_Y, LANE_H) : '',
);
const rightPeakPolygon = computed(() =>
  result.value ? buildEnvelopePolygon(result.value.bins, (b) => b.rightPeak, LANE_BOT_Y, LANE_H) : '',
);
const rightRmsPolygon = computed(() =>
  result.value ? buildEnvelopePolygon(result.value.bins, (b) => b.rightRms, LANE_BOT_Y, LANE_H) : '',
);

function secToSvgX(sec: number): number {
  const ratio = Math.max(0, Math.min(1, sec / maxDurationSecs.value));
  return ratio * SVG_W;
}

const regionRects = computed(() => {
  const list = result.value?.diffRegions ?? [];
  return list.map((reg, idx) => {
    const x1 = secToSvgX(reg.startSec);
    const x2 = secToSvgX(reg.endSec);
    const w = Math.max(4, x2 - x1);
    return { idx, reg, x: x1, width: Math.min(SVG_W - x1, w) };
  });
});

const rulerTicks = computed(() => {
  const dur = maxDurationSecs.value;
  const stops = [0, 0.25, 0.5, 0.75, 1];
  return stops.map((p) => ({
    x: p * SVG_W,
    label: formatDuration(dur * p),
    anchor: p === 0 ? 'start' : p === 1 ? 'end' : 'middle',
  }));
});

const selectedRegion = computed<AudioDiffRegion | null>(() => {
  const list = result.value?.diffRegions ?? [];
  if (selectedRegionIdx.value < 0 || selectedRegionIdx.value >= list.length) return null;
  return list[selectedRegionIdx.value];
});

function onSvgPointerMove(ev: MouseEvent) {
  const res = result.value;
  if (!res || res.bins.length === 0) return;
  const svg = ev.currentTarget as SVGSVGElement | null;
  if (!svg) return;
  const rect = svg.getBoundingClientRect();
  if (rect.width <= 0) return;
  const norm = Math.max(0, Math.min(0.9999, (ev.clientX - rect.left) / rect.width));
  const idx = Math.min(res.bins.length - 1, Math.floor(norm * res.bins.length));
  hoveredBin.value = res.bins[idx] ?? null;
}

function onSvgPointerLeave() {
  hoveredBin.value = null;
}

function selectRegion(idx: number) {
  selectedRegionIdx.value = selectedRegionIdx.value === idx ? -1 : idx;
}

const sampleRateDiffers = computed(
  () => Boolean(result.value && result.value.left.sampleRate !== result.value.right.sampleRate),
);
const channelsDiffer = computed(
  () => Boolean(result.value && result.value.left.channels !== result.value.right.channels),
);
const durationDiffers = computed(
  () => Boolean(result.value && Math.abs(result.value.left.durationSecs - result.value.right.durationSecs) > 0.01),
);
</script>

<template>
  <div class="awp-root" data-testid="audio-waveform-pane">
    <div v-if="loading" class="awp-empty">
      <Icon name="refresh" :size="20" />
      <span>{{ tr('正在分析左右音频波形与响度特征...', 'Analyzing audio waveforms and loudness profiles...') }}</span>
    </div>

    <div v-else-if="error" class="awp-empty awp-error" data-testid="audio-waveform-error">
      <div>{{ error }}</div>
      <button type="button" class="btn sm" @click="runAudioCompare">
        <Icon name="refresh" :size="12" /> {{ tr('重试', 'Retry') }}
      </button>
    </div>

    <div v-else-if="!result" class="awp-empty">
      <Icon name="pictureCompare" :size="36" />
      <div>{{ tr('请选择左右两侧音频文件（WAV / AIFF / MP3 / FLAC / M4A / OGG / AAC / OPUS）开始波形与响度对比', 'Choose Left and Right audio files (WAV / AIFF / MP3 / FLAC / M4A / OGG / AAC / OPUS) to compare waveforms and loudness') }}</div>
    </div>

    <template v-else>
      <!-- Summary Metrics Strip -->
      <div class="awp-stats" data-testid="audio-waveform-stats">
        <span class="stat-pill" :class="result.identical ? 'green' : 'red'">
          {{ result.identical ? tr('波形完全一致', 'Identical Waveforms') : tr('检测到波形差异', 'Waveform Differences') }}
        </span>
        <span class="stat-pill mono" :class="correlationTone" data-testid="audio-correlation-badge">
          {{ tr('相关性', 'Correlation') }}: {{ correlationPercent }}
        </span>
        <span
          class="stat-pill mono"
          :class="Math.abs(result.rmsDeltaDb) < 0.2 ? 'green' : 'amber'"
          data-testid="audio-rms-delta-badge"
        >
          Δ RMS: {{ formatSignedDb(result.rmsDeltaDb) }}
        </span>
        <span class="stat-pill" :class="result.diffRegions.length > 0 ? 'red' : 'green'">
          {{ tr('差异时段', 'Diff Regions') }}: {{ result.diffRegions.length }}
        </span>
        <span class="stat-pill" :class="sampleRateDiffers ? 'amber' : ''">
          {{ tr('采样率', 'Sample Rate') }}: {{ formatSampleRate(result.left.sampleRate) }}
          <template v-if="sampleRateDiffers"> / {{ formatSampleRate(result.right.sampleRate) }}</template>
        </span>
        <span class="stat-pill" :class="channelsDiffer ? 'amber' : ''">
          {{ tr('声道', 'Channels') }}: {{ formatChannels(result.left.channels) }}
          <template v-if="channelsDiffer"> / {{ formatChannels(result.right.channels) }}</template>
        </span>
        <span class="stat-pill" :class="durationDiffers ? 'amber' : ''">
          {{ tr('时长', 'Duration') }}: {{ formatDuration(result.left.durationSecs) }}
          <template v-if="durationDiffers"> / {{ formatDuration(result.right.durationSecs) }}</template>
        </span>
        <button
          type="button"
          class="btn xs"
          style="margin-inline-start: auto"
          :title="tr('重新分析波形', 'Re-analyze audio waveforms')"
          @click="runAudioCompare"
        >
          <Icon name="refresh" :size="12" /> {{ tr('重新分析', 'Re-analyze') }}
        </button>
      </div>

      <!-- Dual-Side Audio Metadata Comparison Cards -->
      <div class="awp-meta-grid">
        <div class="awp-meta-card">
          <div class="awp-meta-head">
            <span class="side-pill left">{{ t('leftSide') }}</span>
            <span class="mono awp-fmt">{{ result.left.format }}</span>
            <span v-if="result.left.bitsPerSample > 0" class="stat-pill mono">{{ result.left.bitsPerSample }}-bit</span>
          </div>
          <div class="awp-meta-metrics mono">
            <span><strong>{{ tr('采样率', 'Rate') }}:</strong> {{ formatSampleRate(result.left.sampleRate) }}</span>
            <span><strong>{{ tr('声道', 'Ch') }}:</strong> {{ result.left.channels }}</span>
            <span><strong>{{ tr('时长', 'Duration') }}:</strong> {{ formatDuration(result.left.durationSecs) }}</span>
            <span><strong>{{ tr('峰值', 'Peak') }}:</strong> {{ formatDbfs(result.left.peakDbfs) }}</span>
            <span><strong>RMS:</strong> {{ formatDbfs(result.left.rmsDbfs) }}</span>
          </div>
        </div>

        <div class="awp-meta-card">
          <div class="awp-meta-head">
            <span class="side-pill right">{{ t('rightSide') }}</span>
            <span class="mono awp-fmt">{{ result.right.format }}</span>
            <span v-if="result.right.bitsPerSample > 0" class="stat-pill mono">{{ result.right.bitsPerSample }}-bit</span>
          </div>
          <div class="awp-meta-metrics mono">
            <span><strong>{{ tr('采样率', 'Rate') }}:</strong> {{ formatSampleRate(result.right.sampleRate) }}</span>
            <span><strong>{{ tr('声道', 'Ch') }}:</strong> {{ result.right.channels }}</span>
            <span><strong>{{ tr('时长', 'Duration') }}:</strong> {{ formatDuration(result.right.durationSecs) }}</span>
            <span><strong>{{ tr('峰值', 'Peak') }}:</strong> {{ formatDbfs(result.right.peakDbfs) }}</span>
            <span><strong>RMS:</strong> {{ formatDbfs(result.right.rmsDbfs) }}</span>
          </div>
        </div>
      </div>

      <!-- Dual-Side Peak / RMS SVG Waveform Stage -->
      <div class="awp-canvas-card">
        <div class="awp-canvas-head">
          <span class="awp-legend-item"><span class="awp-swatch left-peak" /> {{ tr('左侧峰值 / RMS', 'Left Peak / RMS') }}</span>
          <span class="awp-legend-item"><span class="awp-swatch right-peak" /> {{ tr('右侧峰值 / RMS', 'Right Peak / RMS') }}</span>
          <span class="awp-legend-item"><span class="awp-swatch diff-band" /> {{ tr('差异时段高亮', 'Differing Region') }}</span>
          <span v-if="hoveredBin" class="awp-hover-readout mono">
            {{ formatDuration(hoveredBin.startSec) }}–{{ formatDuration(hoveredBin.endSec) }} ·
            L {{ (hoveredBin.leftPeak * 100).toFixed(0) }}% / R {{ (hoveredBin.rightPeak * 100).toFixed(0) }}% ·
            Δ {{ (hoveredBin.diffScore * 100).toFixed(1) }}%
          </span>
          <span v-else-if="selectedRegion" class="awp-hover-readout mono">
            {{ tr('已选差异时段', 'Selected Diff') }}: {{ formatDuration(selectedRegion.startSec) }} – {{ formatDuration(selectedRegion.endSec) }}
            (Δ {{ (selectedRegion.peakDelta * 100).toFixed(1) }}%)
          </span>
        </div>

        <svg
          class="awp-svg"
          :viewBox="`0 0 ${SVG_W} ${SVG_H}`"
          preserveAspectRatio="none"
          data-testid="audio-waveform-svg"
          role="img"
          :aria-label="tr('双侧音频峰值与均方根波形对比图', 'Dual-side audio peak and RMS waveform comparison')"
          @mousemove="onSvgPointerMove"
          @mouseleave="onSvgPointerLeave"
        >
          <!-- Lane Backgrounds -->
          <rect x="0" :y="LANE_TOP_Y" :width="SVG_W" :height="LANE_H" rx="4" class="awp-lane-bg" />
          <rect x="0" :y="LANE_BOT_Y" :width="SVG_W" :height="LANE_H" rx="4" class="awp-lane-bg" />

          <!-- Centerlines -->
          <line x1="0" :y1="LANE_TOP_Y + LANE_H / 2" :x2="SVG_W" :y2="LANE_TOP_Y + LANE_H / 2" class="awp-centerline" />
          <line x1="0" :y1="LANE_BOT_Y + LANE_H / 2" :x2="SVG_W" :y2="LANE_BOT_Y + LANE_H / 2" class="awp-centerline" />

          <!-- Differing Time Region Highlights -->
          <g v-for="r in regionRects" :key="`reg-${r.idx}`">
            <rect
              :x="r.x"
              :y="LANE_TOP_Y"
              :width="r.width"
              :height="LANE_H * 2 + LANE_GAP"
              class="awp-diff-region"
              :class="{ active: selectedRegionIdx === r.idx }"
              @click="selectRegion(r.idx)"
            />
          </g>

          <!-- Left Peak & RMS Envelopes -->
          <polygon v-if="leftPeakPolygon" :points="leftPeakPolygon" class="awp-poly-left-peak" />
          <polygon v-if="leftRmsPolygon" :points="leftRmsPolygon" class="awp-poly-left-rms" />

          <!-- Right Peak & RMS Envelopes -->
          <polygon v-if="rightPeakPolygon" :points="rightPeakPolygon" class="awp-poly-right-peak" />
          <polygon v-if="rightRmsPolygon" :points="rightRmsPolygon" class="awp-poly-right-rms" />

          <!-- Lane Labels -->
          <text x="8" :y="LANE_TOP_Y + 14" class="awp-lane-lbl">L</text>
          <text x="8" :y="LANE_BOT_Y + 14" class="awp-lane-lbl">R</text>

          <!-- Hover Cursor Line -->
          <line
            v-if="hoveredBin"
            :x1="secToSvgX((hoveredBin.startSec + hoveredBin.endSec) / 2)"
            :y1="LANE_TOP_Y"
            :x2="secToSvgX((hoveredBin.startSec + hoveredBin.endSec) / 2)"
            :y2="LANE_BOT_Y + LANE_H"
            class="awp-cursor-line"
          />

          <!-- Time Ruler -->
          <g v-for="tk in rulerTicks" :key="`tk-${tk.x}`">
            <line :x1="tk.x" :y1="LANE_BOT_Y + LANE_H" :x2="tk.x" :y2="RULER_Y" class="awp-tick-line" />
            <text :x="tk.x" :y="RULER_Y + 13" :text-anchor="tk.anchor" class="awp-tick-text">
              {{ tk.label }}
            </text>
          </g>
        </svg>
      </div>

      <!-- Clickable Differing Time Ranges List -->
      <div class="awp-regions-card" data-testid="audio-diff-regions-list">
        <div class="awp-regions-head">
          <strong>{{ tr('差异时间区间列表', 'Differing Time Ranges') }}</strong>
          <span class="stat-pill" :class="result.diffRegions.length > 0 ? 'red' : 'green'">
            {{ result.diffRegions.length }}
          </span>
        </div>
        <div v-if="result.diffRegions.length === 0" class="awp-regions-empty">
          {{ tr('未检测到显著波形差异时间区间', 'No differing audio time regions detected') }}
        </div>
        <div v-else class="awp-regions-chips">
          <button
            v-for="(reg, idx) in result.diffRegions"
            :key="`rbtn-${idx}`"
            type="button"
            class="awp-region-btn mono"
            :class="{ active: selectedRegionIdx === idx }"
            :data-testid="`audio-diff-region-${idx}`"
            @click="selectRegion(idx)"
          >
            <span class="awp-reg-idx">#{{ idx + 1 }}</span>
            <span>{{ formatDuration(reg.startSec) }} – {{ formatDuration(reg.endSec) }}</span>
            <span class="awp-reg-dur">({{ formatDuration(Math.max(0, reg.endSec - reg.startSec)) }})</span>
            <span class="awp-reg-delta">Δ {{ (reg.peakDelta * 100).toFixed(1) }}%</span>
          </button>
        </div>
      </div>
    </template>
  </div>
</template>

<style scoped>
.awp-root {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: auto;
  background: var(--bg-panel);
}
.awp-empty {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 28px;
  text-align: center;
  color: var(--text-secondary);
  font-size: 12.5px;
}
.awp-error {
  color: var(--diff-red);
}
.awp-stats {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.awp-meta-grid {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
  padding: 10px 12px 6px;
}
@media (max-width: 720px) {
  .awp-meta-grid {
    grid-template-columns: 1fr;
  }
}
.awp-meta-card {
  border: 1px solid var(--border);
  border-radius: 7px;
  background: var(--bg-surface);
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.awp-meta-head {
  display: flex;
  align-items: center;
  gap: 6px;
}
.awp-fmt {
  font-weight: 700;
  font-size: 12px;
  color: var(--text-primary);
}
.awp-meta-metrics {
  display: flex;
  flex-wrap: wrap;
  gap: 6px 14px;
  font-size: 11.5px;
  color: var(--text-secondary);
}
.awp-meta-metrics strong {
  color: var(--text-primary);
}
.awp-canvas-card {
  margin: 4px 12px 8px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-surface);
  overflow: hidden;
  display: flex;
  flex-direction: column;
}
.awp-canvas-head {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 6px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.awp-legend-item {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--text-secondary);
}
.awp-swatch {
  display: inline-block;
  width: 11px;
  height: 11px;
  border-radius: 3px;
}
.awp-swatch.left-peak {
  background: #3b82f6;
}
.awp-swatch.right-peak {
  background: #10b981;
}
.awp-swatch.diff-band {
  background: rgba(239, 68, 68, 0.35);
  border: 1px solid var(--diff-red);
}
.awp-hover-readout {
  margin-inline-start: auto;
  font-size: 11px;
  font-weight: 600;
  color: var(--accent-text);
}
.awp-svg {
  width: 100%;
  height: 248px;
  display: block;
  cursor: crosshair;
  background: var(--bg-panel);
}
.awp-lane-bg {
  fill: var(--bg-surface);
  stroke: var(--border-subtle);
  stroke-width: 1;
}
.awp-centerline {
  stroke: var(--border-strong);
  stroke-width: 0.8;
  stroke-dasharray: 4 3;
}
.awp-diff-region {
  fill: rgba(239, 68, 68, 0.2);
  stroke: rgba(239, 68, 68, 0.55);
  stroke-width: 1;
  cursor: pointer;
}
.awp-diff-region.active {
  fill: rgba(239, 68, 68, 0.34);
  stroke: var(--diff-red);
  stroke-width: 2;
}
.awp-poly-left-peak {
  fill: rgba(59, 130, 246, 0.36);
  stroke: #3b82f6;
  stroke-width: 1;
  pointer-events: none;
}
.awp-poly-left-rms {
  fill: rgba(37, 99, 235, 0.65);
  pointer-events: none;
}
.awp-poly-right-peak {
  fill: rgba(16, 185, 129, 0.36);
  stroke: #10b981;
  stroke-width: 1;
  pointer-events: none;
}
.awp-poly-right-rms {
  fill: rgba(5, 150, 105, 0.65);
  pointer-events: none;
}
.awp-lane-lbl {
  font-size: 11px;
  font-weight: 700;
  fill: var(--text-muted);
  pointer-events: none;
}
.awp-cursor-line {
  stroke: var(--accent);
  stroke-width: 1.4;
  stroke-dasharray: 3 2;
  pointer-events: none;
}
.awp-tick-line {
  stroke: var(--border-strong);
  stroke-width: 1;
}
.awp-tick-text {
  font-size: 10.5px;
  fill: var(--text-muted);
  font-family: var(--font-mono);
}
.awp-regions-card {
  margin: 0 12px 12px;
  border: 1px solid var(--border);
  border-radius: 7px;
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.awp-regions-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 12px;
}
.awp-regions-empty {
  padding: 14px;
  text-align: center;
  font-size: 12px;
  color: var(--text-muted);
}
.awp-regions-chips {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  padding: 8px 10px;
  max-height: 140px;
  overflow: auto;
}
.awp-region-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 8px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
  color: var(--text-primary);
  font-size: 11.5px;
  cursor: pointer;
}
.awp-region-btn:hover {
  border-color: var(--diff-red);
}
.awp-region-btn.active {
  border-color: var(--diff-red);
  background: var(--diff-red-bg);
  color: var(--diff-red);
  font-weight: 700;
}
.awp-reg-idx {
  font-weight: 700;
  color: var(--diff-red);
}
.awp-reg-dur {
  color: var(--text-muted);
  font-size: 10.5px;
}
.awp-reg-delta {
  padding: 0 5px;
  border-radius: 8px;
  background: var(--diff-red-bg);
  color: var(--diff-red);
  font-weight: 700;
  font-size: 10.5px;
}
</style>
