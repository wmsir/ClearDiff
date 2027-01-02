<script setup lang="ts">
import { computed, nextTick, onUnmounted, ref, shallowRef, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import { isTauriRuntime, saveBinaryDataUrl } from '../../api/ipc';
import {
  computeSsimPsnr,
  formatPsnrDisplay,
  formatSsimDisplay,
  psnrQualityTone,
  ssimQualityTone,
} from '../../utils/imageAnalysis';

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

interface VideoSideMeta {
  width: number;
  height: number;
  duration: number;
  ready: boolean;
  error: string | null;
  displayName: string;
}

interface VideoFrameDiffReport {
  timestamp: number;
  frameNumber: number;
  width: number;
  height: number;
  leftWidth: number;
  leftHeight: number;
  rightWidth: number;
  rightHeight: number;
  totalPixels: number;
  mismatchedPixels: number;
  mismatchPercent: number;
  maxChannelDelta: number;
  identical: boolean;
  ssim: number;
  psnrDb: number | null;
}

const FRAME_STEP_SECS = 1 / 30;
const PLAYBACK_SPEEDS = [0.25, 0.5, 1, 2] as const;
const MAX_DIFF_CANVAS_DIM = 1920;

const leftVideoEl = ref<HTMLVideoElement | null>(null);
const rightVideoEl = ref<HTMLVideoElement | null>(null);
const diffCanvasEl = ref<HTMLCanvasElement | null>(null);
const leftFileInputEl = ref<HTMLInputElement | null>(null);
const rightFileInputEl = ref<HTMLInputElement | null>(null);

const leftBlobUrl = ref<string | null>(null);
const rightBlobUrl = ref<string | null>(null);
const leftBlobName = ref<string>('');
const rightBlobName = ref<string>('');

const isPlaying = ref(false);
const isMuted = ref(false);
const playbackRate = ref<number>(1);
const currentTime = ref<number>(0);
const diffTolerance = ref<string | number>('8');

const leftMeta = ref<VideoSideMeta>({
  width: 0,
  height: 0,
  duration: 0,
  ready: false,
  error: null,
  displayName: '',
});
const rightMeta = ref<VideoSideMeta>({
  width: 0,
  height: 0,
  duration: 0,
  ready: false,
  error: null,
  displayName: '',
});

const frameDiff = shallowRef<VideoFrameDiffReport | null>(null);
const frameDiffError = ref<string | null>(null);
const capturingFrame = ref(false);

function basenameOf(raw: string): string {
  const s = raw.trim();
  if (!s) return '';
  const parts = s.split(/[\\/]/);
  return parts[parts.length - 1] || s;
}

type DesktopMediaWindow = Window & {
  __TAURI_INTERNALS__?: {
    convertFileSrc?: (filePath: string, protocol?: string) => string;
  };
};

function convertDesktopFileSrc(filePath: string): string {
  if (typeof window === 'undefined') return filePath;
  const internals = (window as DesktopMediaWindow).__TAURI_INTERNALS__;
  if (typeof internals?.convertFileSrc === 'function') {
    return internals.convertFileSrc(filePath, 'asset');
  }
  return filePath;
}

const NON_VIDEO_FILE_EXT_RE =
  /\.(?:png|jpe?g|webp|gif|bmp|tiff?|ico|svg|pdf|wav|mp3|flac|aac|ogg|aiff?|txt|md|json|csv|xlsx?|bin)$/i;

function resolveVideoSrc(pathStr: string, blobUrl: string | null): string {
  if (blobUrl) return blobUrl;
  const raw = pathStr.trim();
  if (!raw) return '';
  if (/^(?:blob:|data:video\/|https?:|asset:)/i.test(raw)) {
    return raw;
  }
  if (/^(?:demo:|web:|remote:|git:|data:)/i.test(raw)) {
    return '';
  }
  if (NON_VIDEO_FILE_EXT_RE.test(raw)) {
    return '';
  }
  if (isTauriRuntime()) {
    if (/^file:/i.test(raw)) return raw;
    try {
      return convertDesktopFileSrc(raw);
    } catch {
      return '';
    }
  }
  return '';
}

const leftSrc = computed<string>(() => resolveVideoSrc(props.leftPath, leftBlobUrl.value));
const rightSrc = computed<string>(() => resolveVideoSrc(props.rightPath, rightBlobUrl.value));

const leftCrossOrigin = computed<string | undefined>(() =>
  /^https?:/i.test(leftSrc.value) ? 'anonymous' : undefined,
);
const rightCrossOrigin = computed<string | undefined>(() =>
  /^https?:/i.test(rightSrc.value) ? 'anonymous' : undefined,
);

const leftDisplayName = computed<string>(
  () => leftBlobName.value || basenameOf(props.leftPath) || tr('未选择视频', 'No video selected'),
);
const rightDisplayName = computed<string>(
  () => rightBlobName.value || basenameOf(props.rightPath) || tr('未选择视频', 'No video selected'),
);

const maxDuration = computed<number>(() => {
  const dL = Number.isFinite(leftMeta.value.duration) ? leftMeta.value.duration : 0;
  const dR = Number.isFinite(rightMeta.value.duration) ? rightMeta.value.duration : 0;
  return Math.max(dL, dR, 0);
});

const currentFrameNumber = computed<number>(() => Math.max(0, Math.round(currentTime.value * 30)));

const hasAnyVideo = computed<boolean>(() => Boolean(leftSrc.value || rightSrc.value));
const hasBothVideos = computed<boolean>(() => Boolean(leftSrc.value && rightSrc.value));

const resolutionDiffers = computed<boolean>(
  () =>
    leftMeta.value.width > 0 &&
    rightMeta.value.width > 0 &&
    (leftMeta.value.width !== rightMeta.value.width || leftMeta.value.height !== rightMeta.value.height),
);

const durationDiffers = computed<boolean>(
  () =>
    leftMeta.value.duration > 0 &&
    rightMeta.value.duration > 0 &&
    Math.abs(leftMeta.value.duration - rightMeta.value.duration) > 0.05,
);

function formatTimecode(secs: number): string {
  if (!Number.isFinite(secs) || secs < 0) return '00:00.000';
  const totalMs = Math.round(secs * 1000);
  const mins = Math.floor(totalMs / 60000);
  const remMs = totalMs - mins * 60000;
  const wholeSecs = Math.floor(remMs / 1000);
  const ms = remMs - wholeSecs * 1000;
  return `${String(mins).padStart(2, '0')}:${String(wholeSecs).padStart(2, '0')}.${String(ms).padStart(3, '0')}`;
}

function formatAspectRatio(w: number, h: number): string {
  if (w <= 0 || h <= 0) return '—';
  const gcd = (a: number, b: number): number => (b === 0 ? a : gcd(b, a % b));
  const g = gcd(w, h);
  const rw = Math.round(w / g);
  const rh = Math.round(h / g);
  if (rw <= 32 && rh <= 32) {
    return `${rw}:${rh} (${(w / h).toFixed(2)})`;
  }
  return (w / h).toFixed(3);
}

function parsedDiffTolerance(): number {
  const s = String(diffTolerance.value ?? '').trim();
  if (!s) return 8;
  const n = Number(s);
  if (!Number.isFinite(n)) return 8;
  return Math.max(0, Math.min(128, Math.round(n)));
}

function revokeBlob(side: 'left' | 'right') {
  if (side === 'left' && leftBlobUrl.value) {
    URL.revokeObjectURL(leftBlobUrl.value);
    leftBlobUrl.value = null;
    leftBlobName.value = '';
  }
  if (side === 'right' && rightBlobUrl.value) {
    URL.revokeObjectURL(rightBlobUrl.value);
    rightBlobUrl.value = null;
    rightBlobName.value = '';
  }
}

function openLocalFilePicker(side: 'left' | 'right') {
  if (side === 'left') leftFileInputEl.value?.click();
  else rightFileInputEl.value?.click();
}

function onLocalFileSelected(side: 'left' | 'right', ev: Event) {
  const input = ev.target as HTMLInputElement | null;
  const file = input?.files?.[0];
  if (!file) return;
  revokeBlob(side);
  const url = URL.createObjectURL(file);
  if (side === 'left') {
    leftBlobUrl.value = url;
    leftBlobName.value = file.name;
    leftMeta.value = { width: 0, height: 0, duration: 0, ready: false, error: null, displayName: file.name };
  } else {
    rightBlobUrl.value = url;
    rightBlobName.value = file.name;
    rightMeta.value = { width: 0, height: 0, duration: 0, ready: false, error: null, displayName: file.name };
  }
  frameDiff.value = null;
  frameDiffError.value = null;
  if (input) input.value = '';
}

function pauseBoth() {
  isPlaying.value = false;
  try {
    leftVideoEl.value?.pause();
  } catch {
    // ignore
  }
  try {
    rightVideoEl.value?.pause();
  } catch {
    // ignore
  }
}

function seekBoth(targetSecs: number) {
  const maxD = maxDuration.value;
  const clamped = Math.max(0, maxD > 0 ? Math.min(maxD, targetSecs) : targetSecs);
  currentTime.value = clamped;
  const vL = leftVideoEl.value;
  const vR = rightVideoEl.value;
  if (vL && leftSrc.value) {
    const durL = Number.isFinite(vL.duration) && vL.duration > 0 ? vL.duration : clamped;
    try {
      vL.currentTime = Math.min(durL, clamped);
    } catch {
      // ignore before metadata ready
    }
  }
  if (vR && rightSrc.value) {
    const durR = Number.isFinite(vR.duration) && vR.duration > 0 ? vR.duration : clamped;
    try {
      vR.currentTime = Math.min(durR, clamped);
    } catch {
      // ignore before metadata ready
    }
  }
}

async function togglePlayBoth() {
  if (!hasAnyVideo.value) return;
  if (isPlaying.value) {
    pauseBoth();
    return;
  }
  const vL = leftVideoEl.value;
  const vR = rightVideoEl.value;
  const maxD = maxDuration.value;
  if (maxD > 0 && currentTime.value >= maxD - 0.02) {
    seekBoth(0);
  } else {
    seekBoth(currentTime.value);
  }
  const playCalls: Array<Promise<unknown>> = [];
  if (vL && leftSrc.value) {
    vL.playbackRate = playbackRate.value;
    vL.muted = isMuted.value;
    try {
      const p = vL.play();
      if (p && typeof p.then === 'function') playCalls.push(p);
    } catch {
      // ignore
    }
  }
  if (vR && rightSrc.value) {
    vR.playbackRate = playbackRate.value;
    vR.muted = isMuted.value;
    try {
      const p = vR.play();
      if (p && typeof p.then === 'function') playCalls.push(p);
    } catch {
      // ignore
    }
  }
  isPlaying.value = true;
  if (playCalls.length > 0) {
    const settled = await Promise.allSettled(playCalls);
    const anySucceeded = settled.some((s) => s.status === 'fulfilled');
    if (!anySucceeded) {
      isPlaying.value = false;
      emit('notify', tr('浏览器阻止了视频自动播放，请点击视频区域重试', 'Video playback could not start; click the video player and retry'), 'info');
    }
  }
}

function stepBySeconds(deltaSecs: number) {
  pauseBoth();
  seekBoth(currentTime.value + deltaSecs);
}

function onScrubInput(ev: Event) {
  const raw = String((ev.target as HTMLInputElement | null)?.value ?? '').trim();
  const next = Number(raw);
  if (!Number.isFinite(next)) return;
  seekBoth(next);
}

function setPlaybackSpeed(speed: number) {
  playbackRate.value = speed;
  if (leftVideoEl.value) leftVideoEl.value.playbackRate = speed;
  if (rightVideoEl.value) rightVideoEl.value.playbackRate = speed;
}

function toggleMute() {
  isMuted.value = !isMuted.value;
  if (leftVideoEl.value) leftVideoEl.value.muted = isMuted.value;
  if (rightVideoEl.value) rightVideoEl.value.muted = isMuted.value;
}

function onVideoLoadedMetadata(side: 'left' | 'right') {
  const el = side === 'left' ? leftVideoEl.value : rightVideoEl.value;
  if (!el) return;
  el.playbackRate = playbackRate.value;
  el.muted = isMuted.value;
  const meta: VideoSideMeta = {
    width: el.videoWidth || 0,
    height: el.videoHeight || 0,
    duration: Number.isFinite(el.duration) ? el.duration : 0,
    ready: true,
    error: null,
    displayName: side === 'left' ? leftDisplayName.value : rightDisplayName.value,
  };
  if (side === 'left') leftMeta.value = meta;
  else rightMeta.value = meta;
  if (leftMeta.value.ready || rightMeta.value.ready) {
    emit(
      'status',
      tr('视频逐帧对比', 'Video Frame Compare') +
        ` · L ${leftMeta.value.width}×${leftMeta.value.height} (${formatTimecode(leftMeta.value.duration)}) / R ${rightMeta.value.width}×${rightMeta.value.height} (${formatTimecode(rightMeta.value.duration)})`,
    );
  }
}

function onVideoError(side: 'left' | 'right') {
  const msg = tr(
    '无法直接解码该视频路径，可点击「本地视频」重新载入或确认格式受系统播放器支持',
    'Could not decode video source directly; use "Local Video" to load a local file or check codec support',
  );
  if (side === 'left') {
    leftMeta.value = { ...leftMeta.value, ready: false, error: msg };
  } else {
    rightMeta.value = { ...rightMeta.value, ready: false, error: msg };
  }
}

function onVideoTimeUpdate(side: 'left' | 'right') {
  const vL = leftVideoEl.value;
  const vR = rightVideoEl.value;
  const driver = side === 'left' ? vL : vR;
  if (!driver) return;
  if (side === 'right' && vL && leftSrc.value && !vL.paused && !vL.ended) {
    return;
  }
  if (Number.isFinite(driver.currentTime)) {
    currentTime.value = driver.currentTime;
  }
  // Gently keep peer video aligned during playback if drift exceeds 120ms
  if (isPlaying.value && vL && vR && leftSrc.value && rightSrc.value) {
    const peer = side === 'left' ? vR : vL;
    if (!peer.ended && Number.isFinite(peer.duration) && driver.currentTime <= peer.duration) {
      if (Math.abs(peer.currentTime - driver.currentTime) > 0.14) {
        try {
          peer.currentTime = driver.currentTime;
        } catch {
          // ignore
        }
      }
    }
  }
}

function onVideoEnded() {
  const vL = leftVideoEl.value;
  const vR = rightVideoEl.value;
  const leftDone = !vL || !leftSrc.value || vL.ended || vL.paused;
  const rightDone = !vR || !rightSrc.value || vR.ended || vR.paused;
  if (leftDone && rightDone) {
    isPlaying.value = false;
  }
}

function computeScaledDims(w: number, h: number): { w: number; h: number } {
  const maxD = Math.max(w, h);
  if (maxD <= MAX_DIFF_CANVAS_DIM) return { w, h };
  const ratio = MAX_DIFF_CANVAS_DIM / maxD;
  return {
    w: Math.max(1, Math.round(w * ratio)),
    h: Math.max(1, Math.round(h * ratio)),
  };
}

function extractVideoFramePixels(
  video: HTMLVideoElement,
  targetW: number,
  targetH: number,
): ImageData {
  const offscreen = document.createElement('canvas');
  offscreen.width = targetW;
  offscreen.height = targetH;
  const ctx = offscreen.getContext('2d', { willReadFrequently: true });
  if (!ctx) {
    throw new Error(tr('无法初始化离屏画布上下文', 'Failed to initialize offscreen canvas context'));
  }
  ctx.drawImage(video, 0, 0, targetW, targetH);
  return ctx.getImageData(0, 0, targetW, targetH);
}

async function compareCurrentFrame() {
  if (capturingFrame.value) return;
  const vL = leftVideoEl.value;
  const vR = rightVideoEl.value;
  if (!vL || !vR || !leftSrc.value || !rightSrc.value) {
    frameDiffError.value = tr('请先载入左右两侧视频后再抓取当前帧差异', 'Load both Left and Right videos before comparing the current frame');
    emit('notify', frameDiffError.value, 'info');
    return;
  }
  pauseBoth();
  const lwRaw = vL.videoWidth || leftMeta.value.width;
  const lhRaw = vL.videoHeight || leftMeta.value.height;
  const rwRaw = vR.videoWidth || rightMeta.value.width;
  const rhRaw = vR.videoHeight || rightMeta.value.height;
  if (lwRaw <= 0 || lhRaw <= 0 || rwRaw <= 0 || rhRaw <= 0) {
    frameDiffError.value = tr('视频帧尚未解码就绪，请等待元数据加载完成', 'Video frames are not decoded yet; wait for video metadata to load');
    emit('notify', frameDiffError.value, 'info');
    return;
  }

  capturingFrame.value = true;
  frameDiffError.value = null;
  try {
    const lDim = computeScaledDims(lwRaw, lhRaw);
    const rDim = computeScaledDims(rwRaw, rhRaw);
    const leftData = extractVideoFramePixels(vL, lDim.w, lDim.h);
    const rightData = extractVideoFramePixels(vR, rDim.w, rDim.h);

    const outW = Math.max(lDim.w, rDim.w);
    const outH = Math.max(lDim.h, rDim.h);
    const tol = parsedDiffTolerance();

    const diffRgba = new Uint8ClampedArray(outW * outH * 4);
    let mismatched = 0;
    let maxDelta = 0;

    for (let y = 0; y < outH; y++) {
      for (let x = 0; x < outW; x++) {
        const outOff = (y * outW + x) * 4;
        const inL = x < lDim.w && y < lDim.h;
        const inR = x < rDim.w && y < rDim.h;
        if (inL && inR) {
          const li = (y * lDim.w + x) * 4;
          const ri = (y * rDim.w + x) * 4;
          const lr = leftData.data[li];
          const lg = leftData.data[li + 1];
          const lb = leftData.data[li + 2];
          const rr = rightData.data[ri];
          const rg = rightData.data[ri + 1];
          const rb = rightData.data[ri + 2];
          const dr = Math.abs(lr - rr);
          const dg = Math.abs(lg - rg);
          const db = Math.abs(lb - rb);
          const delta = Math.max(dr, dg, db);
          if (delta > maxDelta) maxDelta = delta;
          if (delta > tol) {
            mismatched++;
            const intensity = Math.min(255, 165 + Math.round((delta / 255) * 90));
            diffRgba[outOff] = intensity;
            diffRgba[outOff + 1] = 28;
            diffRgba[outOff + 2] = 36;
            diffRgba[outOff + 3] = 255;
          } else {
            const luma = Math.round((0.299 * lr + 0.587 * lg + 0.114 * lb) * 0.42);
            diffRgba[outOff] = luma;
            diffRgba[outOff + 1] = luma;
            diffRgba[outOff + 2] = luma;
            diffRgba[outOff + 3] = 255;
          }
        } else {
          mismatched++;
          maxDelta = 255;
          diffRgba[outOff] = 239;
          diffRgba[outOff + 1] = 68;
          diffRgba[outOff + 2] = 68;
          diffRgba[outOff + 3] = 255;
        }
      }
    }

    const quality = computeSsimPsnr(
      leftData.data,
      lDim.w,
      lDim.h,
      rightData.data,
      rDim.w,
      rDim.h,
    );
    const totalPixels = outW * outH;
    const mismatchPercent = totalPixels > 0 ? (mismatched / totalPixels) * 100 : 0;

    frameDiff.value = {
      timestamp: currentTime.value,
      frameNumber: currentFrameNumber.value,
      width: outW,
      height: outH,
      leftWidth: lwRaw,
      leftHeight: lhRaw,
      rightWidth: rwRaw,
      rightHeight: rhRaw,
      totalPixels,
      mismatchedPixels: mismatched,
      mismatchPercent,
      maxChannelDelta: maxDelta,
      identical: mismatched === 0 && lwRaw === rwRaw && lhRaw === rhRaw,
      ssim: quality.ssim,
      psnrDb: quality.psnrDb,
    };

    await nextTick();
    const canvas = diffCanvasEl.value;
    if (canvas) {
      canvas.width = outW;
      canvas.height = outH;
      const ctx = canvas.getContext('2d');
      if (ctx) {
        const imgData = ctx.createImageData(outW, outH);
        imgData.data.set(diffRgba);
        ctx.putImageData(imgData, 0, 0);
      }
    }

    emit(
      'status',
      tr('视频帧差异', 'Video Frame Diff') +
        ` @ ${formatTimecode(currentTime.value)} (#${currentFrameNumber.value}) · ${mismatchPercent.toFixed(2)}% · SSIM ${quality.ssim.toFixed(4)} · PSNR ${formatPsnrDisplay(quality.psnrDb, mismatched === 0)}`,
    );
  } catch (err) {
    const msg =
      err instanceof DOMException && err.name === 'SecurityError'
        ? tr(
            '跨源安全策略阻止读取视频像素，请点击「本地视频」重新载入本地视频文件',
            'Cross-origin restriction blocked pixel readback; use "Local Video" to load local video files directly',
          )
        : String(err);
    frameDiffError.value = msg;
    emit('notify', msg, 'error');
  } finally {
    capturingFrame.value = false;
  }
}

async function exportFrameDiffPng() {
  const canvas = diffCanvasEl.value;
  if (!canvas || !frameDiff.value) return;
  try {
    const dataUrl = canvas.toDataURL('image/png');
    const saved = await saveBinaryDataUrl(
      `cleardiff-video-frame-${frameDiff.value.frameNumber}.png`,
      dataUrl,
    );
    if (saved) {
      emit('notify', tr('已导出视频帧差异图：', 'Exported video frame diff PNG: ') + saved, 'success');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

watch(
  () => props.leftPath,
  () => {
    revokeBlob('left');
    pauseBoth();
    currentTime.value = 0;
    leftMeta.value = {
      width: 0,
      height: 0,
      duration: 0,
      ready: false,
      error: null,
      displayName: leftDisplayName.value,
    };
    frameDiff.value = null;
    frameDiffError.value = null;
  },
);

watch(
  () => props.rightPath,
  () => {
    revokeBlob('right');
    pauseBoth();
    currentTime.value = 0;
    rightMeta.value = {
      width: 0,
      height: 0,
      duration: 0,
      ready: false,
      error: null,
      displayName: rightDisplayName.value,
    };
    frameDiff.value = null;
    frameDiffError.value = null;
  },
);

watch(
  () => props.refreshNonce,
  (n, o) => {
    if (!n || n === o) return;
    pauseBoth();
    leftVideoEl.value?.load();
    rightVideoEl.value?.load();
    frameDiff.value = null;
    frameDiffError.value = null;
  },
);

onUnmounted(() => {
  pauseBoth();
  revokeBlob('left');
  revokeBlob('right');
});
</script>

<template>
  <div class="vcp-root" data-testid="video-compare-pane">
    <!-- Synchronized Playback & Frame Controls Toolbar -->
    <div class="vcp-controls-bar">
      <button
        type="button"
        class="btn sm primary"
        data-testid="btn-video-play-toggle"
        :disabled="!hasAnyVideo"
        @click="togglePlayBoth"
      >
        <Icon name="play" :size="12" />
        {{ isPlaying ? tr('暂停双路', 'Pause Both') : tr('同步播放', 'Play Both') }}
      </button>

      <div class="vcp-step-group">
        <button
          type="button"
          class="btn xs"
          data-testid="btn-video-step-prev-sec"
          :disabled="!hasAnyVideo"
          :title="tr('后退 1 秒', 'Step -1 second')"
          @click="stepBySeconds(-1)"
        >
          -1s
        </button>
        <button
          type="button"
          class="btn xs"
          data-testid="btn-video-step-prev"
          :disabled="!hasAnyVideo"
          :title="tr('上一帧 (-1/30s)', 'Previous frame (-1/30s)')"
          @click="stepBySeconds(-FRAME_STEP_SECS)"
        >
          -1F
        </button>
        <button
          type="button"
          class="btn xs"
          data-testid="btn-video-step-next"
          :disabled="!hasAnyVideo"
          :title="tr('下一帧 (+1/30s)', 'Next frame (+1/30s)')"
          @click="stepBySeconds(FRAME_STEP_SECS)"
        >
          +1F
        </button>
        <button
          type="button"
          class="btn xs"
          data-testid="btn-video-step-next-sec"
          :disabled="!hasAnyVideo"
          :title="tr('前进 1 秒', 'Step +1 second')"
          @click="stepBySeconds(1)"
        >
          +1s
        </button>
      </div>

      <div class="vcp-speed-group" role="group" :aria-label="tr('播放倍速', 'Playback Speed')">
        <button
          v-for="spd in PLAYBACK_SPEEDS"
          :key="`spd-${spd}`"
          type="button"
          class="btn xs"
          :class="{ active: playbackRate === spd }"
          :data-testid="`btn-video-speed-${spd}`"
          @click="setPlaybackSpeed(spd)"
        >
          {{ spd }}x
        </button>
      </div>

      <button
        type="button"
        class="btn xs"
        :class="{ active: isMuted }"
        data-testid="btn-video-mute"
        @click="toggleMute"
      >
        {{ isMuted ? tr('已静音', 'Muted') : tr('静音', 'Mute') }}
      </button>

      <label class="vcp-tol-ctrl">
        <span>{{ tr('帧容差', 'Tolerance') }}:</span>
        <input
          v-model="diffTolerance"
          type="number"
          min="0"
          max="128"
          class="input mono vcp-tol-in"
          data-testid="input-video-diff-tol"
        />
      </label>

      <div style="flex: 1" />

      <button
        type="button"
        class="btn sm primary"
        data-testid="btn-video-diff-frame"
        :disabled="!hasBothVideos || capturingFrame"
        @click="compareCurrentFrame"
      >
        {{ capturingFrame ? tr('计算帧差异…', 'Comparing Frame…') : tr('抓取当前帧差异', 'Compare Current Frame') }}
      </button>
    </div>

    <!-- Synchronized Timeline Scrubber -->
    <div class="vcp-scrubber-bar">
      <span class="vcp-time mono" data-testid="video-current-timecode">
        {{ formatTimecode(currentTime) }}
      </span>
      <span class="stat-pill blue mono" data-testid="video-current-frame">
        #{{ currentFrameNumber }}
      </span>
      <input
        type="range"
        class="vcp-scrubber"
        data-testid="input-video-scrubber"
        min="0"
        :max="maxDuration || 0"
        step="0.01"
        :value="currentTime"
        :disabled="maxDuration <= 0"
        :aria-label="tr('双路视频同步时间轴', 'Synchronized video timeline scrubber')"
        @input="onScrubInput"
        @change="onScrubInput"
      />
      <span class="vcp-time mono">
        {{ formatTimecode(maxDuration) }}
      </span>
    </div>

    <!-- Hidden Local File Fallback Inputs (for Web / Blob loading) -->
    <input
      ref="leftFileInputEl"
      type="file"
      accept="video/*,.mp4,.webm,.mov,.mkv,.m4v,.ogv"
      class="vcp-hidden-input"
      @change="onLocalFileSelected('left', $event)"
    />
    <input
      ref="rightFileInputEl"
      type="file"
      accept="video/*,.mp4,.webm,.mov,.mkv,.m4v,.ogv"
      class="vcp-hidden-input"
      @change="onLocalFileSelected('right', $event)"
    />

    <!-- Dual Synchronized Video Players -->
    <div class="vcp-players-grid">
      <div class="vcp-player-card">
        <div class="vcp-card-head">
          <span class="side-pill left">{{ t('leftSide') }}</span>
          <span class="vcp-file-name mono" :title="leftPath || leftBlobName">{{ leftDisplayName }}</span>
          <span v-if="leftMeta.width > 0" class="stat-pill mono">
            {{ leftMeta.width }}×{{ leftMeta.height }}
          </span>
          <button
            type="button"
            class="btn xs ghost"
            style="margin-inline-start: auto"
            data-testid="btn-video-local-left"
            @click="openLocalFilePicker('left')"
          >
            {{ tr('本地视频', 'Local Video') }}
          </button>
        </div>
        <div class="vcp-video-stage">
          <video
            v-if="leftSrc"
            ref="leftVideoEl"
            class="vcp-video"
            data-testid="video-player-left"
            :src="leftSrc"
            :crossorigin="leftCrossOrigin"
            playsinline
            preload="metadata"
            @loadedmetadata="onVideoLoadedMetadata('left')"
            @timeupdate="onVideoTimeUpdate('left')"
            @ended="onVideoEnded"
            @error="onVideoError('left')"
          />
          <div v-else class="vcp-video-empty">
            <div>{{ tr('请选择左侧视频文件（MP4 / WebM / MOV / MKV / M4V / OGV）', 'Choose Left video file (MP4 / WebM / MOV / MKV / M4V / OGV)') }}</div>
            <button type="button" class="btn sm" @click="openLocalFilePicker('left')">
              {{ tr('从本地载入视频', 'Load Local Video') }}
            </button>
          </div>
        </div>
        <div v-if="leftMeta.error" class="vcp-err-note">{{ leftMeta.error }}</div>
      </div>

      <div class="vcp-player-card">
        <div class="vcp-card-head">
          <span class="side-pill right">{{ t('rightSide') }}</span>
          <span class="vcp-file-name mono" :title="rightPath || rightBlobName">{{ rightDisplayName }}</span>
          <span v-if="rightMeta.width > 0" class="stat-pill mono">
            {{ rightMeta.width }}×{{ rightMeta.height }}
          </span>
          <button
            type="button"
            class="btn xs ghost"
            style="margin-inline-start: auto"
            data-testid="btn-video-local-right"
            @click="openLocalFilePicker('right')"
          >
            {{ tr('本地视频', 'Local Video') }}
          </button>
        </div>
        <div class="vcp-video-stage">
          <video
            v-if="rightSrc"
            ref="rightVideoEl"
            class="vcp-video"
            data-testid="video-player-right"
            :src="rightSrc"
            :crossorigin="rightCrossOrigin"
            playsinline
            preload="metadata"
            @loadedmetadata="onVideoLoadedMetadata('right')"
            @timeupdate="onVideoTimeUpdate('right')"
            @ended="onVideoEnded"
            @error="onVideoError('right')"
          />
          <div v-else class="vcp-video-empty">
            <div>{{ tr('请选择右侧视频文件（MP4 / WebM / MOV / MKV / M4V / OGV）', 'Choose Right video file (MP4 / WebM / MOV / MKV / M4V / OGV)') }}</div>
            <button type="button" class="btn sm" @click="openLocalFilePicker('right')">
              {{ tr('从本地载入视频', 'Load Local Video') }}
            </button>
          </div>
        </div>
        <div v-if="rightMeta.error" class="vcp-err-note">{{ rightMeta.error }}</div>
      </div>
    </div>

    <!-- Frame Diff Result Overlay Canvas + Live Metrics -->
    <div v-if="frameDiffError" class="vcp-diff-error" data-testid="video-diff-error">
      ⚠ {{ frameDiffError }}
    </div>
    <div v-if="frameDiff" class="vcp-diff-card" data-testid="video-frame-diff-panel">
      <div class="vcp-diff-head">
        <strong>{{ tr('当前帧像素级差异叠加图', 'Current Frame Pixel Diff Overlay') }}</strong>
        <span class="stat-pill mono">
          @ {{ formatTimecode(frameDiff.timestamp) }} (#{{ frameDiff.frameNumber }})
        </span>
        <span
          class="stat-pill mono"
          :class="frameDiff.identical ? 'green' : 'red'"
          data-testid="video-diff-mismatch-badge"
        >
          {{
            frameDiff.identical
              ? tr('帧画面完全一致 (0.00%)', 'Identical Frame (0.00%)')
              : tr('差异像素', 'Mismatch') + `: ${frameDiff.mismatchPercent.toFixed(2)}% (${frameDiff.mismatchedPixels.toLocaleString()})`
          }}
        </span>
        <span
          class="stat-pill mono"
          :class="ssimQualityTone(frameDiff.ssim)"
          data-testid="video-diff-ssim-badge"
        >
          SSIM: {{ formatSsimDisplay(frameDiff.ssim) }}
        </span>
        <span
          class="stat-pill mono"
          :class="psnrQualityTone(frameDiff.psnrDb, frameDiff.identical)"
          data-testid="video-diff-psnr-badge"
        >
          PSNR: {{ formatPsnrDisplay(frameDiff.psnrDb, frameDiff.identical) }}
        </span>
        <span class="stat-pill amber mono">
          Δmax: {{ frameDiff.maxChannelDelta }}
        </span>
        <button
          type="button"
          class="btn xs"
          style="margin-inline-start: auto"
          data-testid="btn-video-export-frame-diff"
          @click="exportFrameDiffPng"
        >
          <Icon name="export" :size="11" /> {{ tr('导出差异帧 PNG', 'Export Frame Diff PNG') }}
        </button>
      </div>
      <div class="vcp-diff-canvas-wrap">
        <canvas
          ref="diffCanvasEl"
          class="vcp-diff-canvas"
          data-testid="video-diff-canvas"
        />
      </div>
    </div>

    <!-- Resolution & Duration Metadata Comparison Table -->
    <div class="vcp-meta-card">
      <div class="vcp-meta-head">
        <strong>{{ tr('视频分辨率与时长元数据对比', 'Video Resolution & Duration Metadata') }}</strong>
        <span v-if="resolutionDiffers" class="stat-pill amber">{{ tr('分辨率不一致', 'Resolution Differs') }}</span>
        <span v-if="durationDiffers" class="stat-pill amber">{{ tr('时长不一致', 'Duration Differs') }}</span>
      </div>
      <table class="vcp-meta-table" data-testid="video-meta-table">
        <thead>
          <tr>
            <th>{{ tr('属性', 'Property') }}</th>
            <th>{{ t('leftSide') }}</th>
            <th>{{ t('rightSide') }}</th>
          </tr>
        </thead>
        <tbody>
          <tr>
            <td>{{ tr('视频文件', 'Video File') }}</td>
            <td class="mono">{{ leftDisplayName }}</td>
            <td class="mono">{{ rightDisplayName }}</td>
          </tr>
          <tr :class="{ 'vcp-row-diff': resolutionDiffers }">
            <td>{{ tr('分辨率', 'Resolution') }}</td>
            <td class="mono">{{ leftMeta.width > 0 ? `${leftMeta.width} × ${leftMeta.height}` : '—' }}</td>
            <td class="mono">{{ rightMeta.width > 0 ? `${rightMeta.width} × ${rightMeta.height}` : '—' }}</td>
          </tr>
          <tr :class="{ 'vcp-row-diff': resolutionDiffers }">
            <td>{{ tr('宽高比', 'Aspect Ratio') }}</td>
            <td class="mono">{{ formatAspectRatio(leftMeta.width, leftMeta.height) }}</td>
            <td class="mono">{{ formatAspectRatio(rightMeta.width, rightMeta.height) }}</td>
          </tr>
          <tr :class="{ 'vcp-row-diff': durationDiffers }">
            <td>{{ tr('总时长', 'Duration') }}</td>
            <td class="mono">{{ leftMeta.duration > 0 ? formatTimecode(leftMeta.duration) : '—' }}</td>
            <td class="mono">{{ rightMeta.duration > 0 ? formatTimecode(rightMeta.duration) : '—' }}</td>
          </tr>
          <tr :class="{ 'vcp-row-diff': durationDiffers }">
            <td>{{ tr('估算帧数 (30fps)', 'Est. Frames (30fps)') }}</td>
            <td class="mono">{{ leftMeta.duration > 0 ? Math.round(leftMeta.duration * 30).toLocaleString() : '—' }}</td>
            <td class="mono">{{ rightMeta.duration > 0 ? Math.round(rightMeta.duration * 30).toLocaleString() : '—' }}</td>
          </tr>
        </tbody>
      </table>
    </div>
  </div>
</template>

<style scoped>
.vcp-root {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: auto;
  background: var(--bg-panel);
  gap: 8px;
  padding-bottom: 12px;
}
.vcp-hidden-input {
  display: none;
}
.vcp-controls-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.vcp-step-group,
.vcp-speed-group {
  display: inline-flex;
  align-items: center;
  gap: 3px;
}
.vcp-tol-ctrl {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 11.5px;
  color: var(--text-secondary);
}
.vcp-tol-in {
  width: 52px;
  height: 22px;
  font-size: 11px;
  padding: 0 5px;
}
.vcp-scrubber-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
}
.vcp-time {
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-primary);
  min-width: 72px;
  text-align: center;
}
.vcp-scrubber {
  flex: 1;
  cursor: pointer;
}
.vcp-players-grid {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
  padding: 0 12px;
}
@media (max-width: 780px) {
  .vcp-players-grid {
    grid-template-columns: 1fr;
  }
}
.vcp-player-card {
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  min-width: 0;
}
.vcp-card-head {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.5px;
}
.vcp-file-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 240px;
  color: var(--text-primary);
  font-weight: 600;
}
.vcp-video-stage {
  background: #0f172a;
  min-height: 220px;
  max-height: 360px;
  display: flex;
  align-items: center;
  justify-content: center;
  overflow: hidden;
}
.vcp-video {
  width: 100%;
  height: 100%;
  max-height: 360px;
  object-fit: contain;
  display: block;
}
.vcp-video-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 24px;
  text-align: center;
  color: #94a3b8;
  font-size: 12px;
}
.vcp-err-note {
  padding: 6px 10px;
  font-size: 11px;
  background: var(--diff-red-bg);
  color: var(--diff-red);
  border-top: 1px solid var(--border-subtle);
}
.vcp-diff-error {
  margin: 0 12px;
  padding: 8px 12px;
  border-radius: 7px;
  background: var(--diff-red-bg);
  color: var(--diff-red);
  font-size: 12px;
}
.vcp-diff-card {
  margin: 0 12px;
  border: 1px solid var(--accent);
  border-radius: 8px;
  background: var(--bg-surface);
  overflow: hidden;
  display: flex;
  flex-direction: column;
}
.vcp-diff-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  flex-wrap: wrap;
}
.vcp-diff-canvas-wrap {
  background: #0f172a;
  padding: 10px;
  display: flex;
  align-items: center;
  justify-content: center;
  max-height: 340px;
  overflow: auto;
}
.vcp-diff-canvas {
  max-width: 100%;
  max-height: 320px;
  width: auto;
  height: auto;
  border: 1px solid rgba(255, 255, 255, 0.14);
  border-radius: 4px;
  display: block;
}
.vcp-meta-card {
  margin: 0 12px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-surface);
  overflow: hidden;
}
.vcp-meta-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 12px;
}
.vcp-meta-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 11.5px;
}
.vcp-meta-table th {
  text-align: left;
  padding: 5px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  color: var(--text-secondary);
  font-weight: 600;
}
.vcp-meta-table td {
  padding: 5px 10px;
  border-bottom: 1px solid var(--border-subtle);
  color: var(--text-primary);
}
.vcp-meta-table tr.vcp-row-diff {
  background: var(--diff-amber-bg);
}
.vcp-meta-table tr.vcp-row-diff td {
  color: var(--diff-amber);
  font-weight: 600;
}
</style>
