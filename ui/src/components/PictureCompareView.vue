<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, shallowRef, useId, watch } from 'vue';
import Icon from './Icon.vue';
import SessionContextMenu, { type SessionCtxMenuState } from './SessionContextMenu.vue';
import AudioWaveformPane from './media/AudioWaveformPane.vue';
import VideoComparePane from './media/VideoComparePane.vue';
import { activeLocale, localeTag, t, tr } from '../i18n';
import {
  autoAlignImages,
  compareImageMetadata,
  compareImagesEx,
  composeThreeWayImageMerge,
  exportImageDiffHtml,
  pickFile,
  saveBinaryDataUrl,
  saveExportReport,
  saveFileDialog,
} from '../api/ipc';
import type {
  ColorReplacementPair,
  DiffBoundingBox,
  ExifTagDto,
  ImageCompareResult,
  ImageCompositeRegion,
  ImageDiffMode,
  ImageMetaDto,
  ImageMetadataCompare,
  ImageMetadataDto,
  ImageRoiRect,
  MetadataRow,
} from '../api/types';
import { formatBytes } from '../utils/format';
import { clampPopoverToViewport } from '../utils/popoverPosition';
import {
  computeRgbHistogram,
  computeSsimPsnr,
  displayToImageCoords,
  formatPsnrDisplay,
  formatSsimDisplay,
  histogramToSvgPoints,
  imageToDisplayCoords,
  isolateColorChannelRgba,
  psnrQualityTone,
  ssimQualityTone,
  type ChannelHistogram,
  type ColorChannelMode,
  type ImageQualityMetrics,
  type RotationDeg,
} from '../utils/imageAnalysis';

export type { DiffBoundingBox, ExifTagDto, ImageMetadataCompare, ImageMetadataDto, MetadataRow };

type ImageCompareResultExt = ImageCompareResult;

type ViewMode = 'diff' | 'sideBySide' | 'swipe' | 'blend' | 'blink';
type ColorBlindMode = 'none' | 'protanopia' | 'deuteranopia' | 'tritanopia' | 'achromatopsia';
type PaneKind = 'base' | 'left' | 'right' | 'diff' | 'swipe' | 'blend';
type ThreeWayPair = 'baseLeft' | 'baseRight' | 'leftRight';

interface CachedPairCompare {
  key: string;
  cmp: ImageCompareResultExt;
  meta: ImageMetadataCompare | null;
  metaSource: 'backend' | 'fallback';
}

interface PixelBuffer {
  width: number;
  height: number;
  data: Uint8ClampedArray;
}

interface PixelRgba {
  r: number;
  g: number;
  b: number;
  a: number;
  hex: string;
  hexAlpha: string;
  css: string;
}

interface InspectedPixel {
  x: number;
  y: number;
  pane: PaneKind;
  left: PixelRgba | null;
  right: PixelRgba | null;
  diff: PixelRgba | null;
  dr: number | null;
  dg: number | null;
  db: number | null;
  da: number | null;
  maxDelta: number | null;
  status: 'equal' | 'diff' | 'overhang' | 'empty';
}

// ---------- Props & Emits (includes Platform Contract #54/#57) ----------

const props = defineProps<{
  leftPath: string;
  rightPath: string;
  active?: boolean;
  refreshNonce?: number;
  refreshPaths?: string[];
  defaultOptions?: Record<string, unknown>;
}>();

const emit = defineEmits<{
  (e: 'update-paths', left: string, right: string): void;
  (e: 'save-session', left: string, right: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
  (e: 'update-default-options', opts: Record<string, unknown>): void;
  (e: 'open-tab', kind: 'hexCompare' | 'textCompare', leftPath: string, rightPath: string): void;
}>();

// ---------- View state (initialized from defaultOptions) ----------

const VALID_MODES: ViewMode[] = ['diff', 'sideBySide', 'swipe', 'blend', 'blink'];
const VALID_COLORBLIND_MODES: ColorBlindMode[] = [
  'none',
  'protanopia',
  'deuteranopia',
  'tritanopia',
  'achromatopsia',
];

function readOptMode(opts?: Record<string, unknown>): ViewMode {
  const m = opts?.viewMode;
  return typeof m === 'string' && VALID_MODES.includes(m as ViewMode) ? (m as ViewMode) : 'diff';
}

function readOptColorBlind(opts?: Record<string, unknown>): ColorBlindMode {
  const m = opts?.colorBlindMode;
  return typeof m === 'string' && VALID_COLORBLIND_MODES.includes(m as ColorBlindMode)
    ? (m as ColorBlindMode)
    : 'none';
}

function readOptNum(opts: Record<string, unknown> | undefined, key: string, fallback: number, min: number, max: number): number {
  const v = opts?.[key];
  return typeof v === 'number' && Number.isFinite(v) ? Math.min(max, Math.max(min, Math.round(v))) : fallback;
}

function readOptBool(opts: Record<string, unknown> | undefined, key: string, fallback: boolean): boolean {
  const v = opts?.[key];
  return typeof v === 'boolean' ? v : fallback;
}

const basePathIn = ref('');
const leftPathIn = ref(props.leftPath);
const rightPathIn = ref(props.rightPath);
const threeWayMode = ref(false);
const threeWayPair = ref<ThreeWayPair>('leftRight');
const threeWayShowDiffOverlay = ref(true);
const threeWayDiffOpacity = ref(65);
const threeWayShowDiffCard = ref(false);
const threeWayPairCache = shallowRef<Partial<Record<ThreeWayPair, CachedPairCompare>>>({});
const exportingHtml = ref(false);
const sessionCtxMenu = ref<SessionCtxMenuState | null>(null);

const IMAGE_FILE_EXTENSIONS = [
  'png',
  'jpg',
  'jpeg',
  'webp',
  'gif',
  'bmp',
  'ico',
  'tif',
  'tiff',
  'svg',
  'psd',
  'heic',
  'heif',
  'avif',
];
const AUDIO_FILE_EXTENSIONS = ['wav', 'aiff', 'aif', 'mp3', 'flac', 'm4a', 'ogg', 'aac', 'opus'];
const VIDEO_FILE_EXTENSIONS = ['mp4', 'webm', 'mov', 'mkv', 'm4v', 'ogv'];

function isAudioPath(p: string): boolean {
  return /\.(?:wav|aiff|aif|mp3|flac|m4a|ogg|aac|opus)$/i.test((p || '').trim());
}

function isVideoPath(p: string): boolean {
  return /\.(?:mp4|webm|mov|mkv|m4v|ogv)$/i.test((p || '').trim());
}

const videoCompareMode = ref<boolean>(isVideoPath(props.leftPath) || isVideoPath(props.rightPath));
const videoRefreshNonce = ref(0);
const audioWaveformMode = ref<boolean>(
  !videoCompareMode.value && (isAudioPath(props.leftPath) || isAudioPath(props.rightPath)),
);
const audioRefreshNonce = ref(0);

// ROI Crop Compare state
const roiModeOpen = ref(false);
const roiDragSelect = ref(false);
const useRightRoi = ref(false);
const roiDraft = ref<{ x: number; y: number; width: number; height: number }>({ x: 0, y: 0, width: 0, height: 0 });
const rightRoiDraft = ref<{ x: number; y: number; width: number; height: number }>({ x: 0, y: 0, width: 0, height: 0 });
const appliedRoi = ref<ImageRoiRect | null>(null);
const appliedRightRoi = ref<ImageRoiRect | null>(null);
const roiDragState = ref<{
  pane: PaneKind;
  pointerId: number;
  startX: number;
  startY: number;
  curX: number;
  curY: number;
} | null>(null);

// Pixel Measurement Ruler state
const rulerEnabled = ref(false);
const rulerStart = ref<{ x: number; y: number } | null>(null);
const rulerEnd = ref<{ x: number; y: number } | null>(null);

// 3-Way Composite Export Modal state
const composeModalTitleId = useId();
const showComposeModal = ref(false);
const composeDefaultSource = ref<'base' | 'left' | 'right'>('base');
const composeRegions = ref<ImageCompositeRegion[]>([]);
const composeNewRegion = ref<{ x: number; y: number; width: number; height: number; source: 'base' | 'left' | 'right' }>({
  x: 0,
  y: 0,
  width: 64,
  height: 64,
  source: 'left',
});
const composeExporting = ref(false);

const replacePopoverRef = ref<HTMLElement | null>(null);

function pairPathsFor(pair: ThreeWayPair): [string, string] {
  const b = basePathIn.value.trim();
  const l = leftPathIn.value.trim();
  const r = rightPathIn.value.trim();
  if (pair === 'baseLeft') return [b, l];
  if (pair === 'baseRight') return [b, r];
  return [l, r];
}

const activeComparePaths = computed<[string, string]>(() => {
  if (!threeWayMode.value) return [leftPathIn.value.trim(), rightPathIn.value.trim()];
  return pairPathsFor(threeWayPair.value);
});

const canRunCompare = computed(() => {
  const [a, b] = activeComparePaths.value;
  return Boolean(a && b);
});

function pairCacheOptionsSig(): string {
  return JSON.stringify([
    tolerance.value,
    ignoreAlpha.value,
    offsetX.value,
    offsetY.value,
    perceptualDiff.value,
    diffMode.value,
    activeFrameIndex.value,
    replacedColors.value,
    appliedRoi.value,
    appliedRightRoi.value,
  ]);
}

function makePairCacheKey(pair: ThreeWayPair): string {
  const [a, b] = pairPathsFor(pair);
  return `${a}\0${b}\0${pairCacheOptionsSig()}`;
}

function getValidCachedPair(pair: ThreeWayPair): CachedPairCompare | null {
  const entry = threeWayPairCache.value[pair];
  if (!entry) return null;
  return entry.key === makePairCacheKey(pair) ? entry : null;
}

const threeWayBaseImg = computed<ImageMetaDto | null>(() => {
  if (!basePathIn.value.trim()) return null;
  const bl = threeWayPairCache.value.baseLeft;
  if (bl && bl.cmp.left.dataUrl) return bl.cmp.left;
  const br = threeWayPairCache.value.baseRight;
  if (br && br.cmp.left.dataUrl) return br.cmp.left;
  if (
    result.value &&
    (threeWayPair.value === 'baseLeft' || threeWayPair.value === 'baseRight') &&
    result.value.left.dataUrl
  ) {
    return result.value.left;
  }
  return null;
});

const threeWayLeftImg = computed<ImageMetaDto | null>(() => {
  if (!leftPathIn.value.trim()) return null;
  const lr = threeWayPairCache.value.leftRight;
  if (lr && lr.cmp.left.dataUrl) return lr.cmp.left;
  const bl = threeWayPairCache.value.baseLeft;
  if (bl && bl.cmp.right.dataUrl) return bl.cmp.right;
  if (result.value) {
    if (threeWayPair.value === 'leftRight' && result.value.left.dataUrl) return result.value.left;
    if (threeWayPair.value === 'baseLeft' && result.value.right.dataUrl) return result.value.right;
  }
  return null;
});

const threeWayRightImg = computed<ImageMetaDto | null>(() => {
  if (!rightPathIn.value.trim()) return null;
  const lr = threeWayPairCache.value.leftRight;
  if (lr && lr.cmp.right.dataUrl) return lr.cmp.right;
  const br = threeWayPairCache.value.baseRight;
  if (br && br.cmp.right.dataUrl) return br.cmp.right;
  if (result.value) {
    if (threeWayPair.value === 'leftRight' && result.value.right.dataUrl) return result.value.right;
    if (threeWayPair.value === 'baseRight' && result.value.right.dataUrl) return result.value.right;
  }
  return null;
});

const activePairLabel = computed<string>(() => {
  if (!threeWayMode.value) return `${t('leftSide')} ↔ ${t('rightSide')}`;
  if (threeWayPair.value === 'baseLeft') return tr('基准 ↔ 左', 'Base ↔ Left');
  if (threeWayPair.value === 'baseRight') return tr('基准 ↔ 右', 'Base ↔ Right');
  return tr('左 ↔ 右', 'Left ↔ Right');
});

const activePairSideALabel = computed<string>(() => {
  if (!threeWayMode.value) return t('leftSide');
  if (threeWayPair.value === 'leftRight') return t('leftSide');
  return tr('基准', 'Base');
});

const activePairSideBLabel = computed<string>(() => {
  if (!threeWayMode.value) return t('rightSide');
  if (threeWayPair.value === 'baseLeft') return t('leftSide');
  return t('rightSide');
});

function swapSides() {
  [leftPathIn.value, rightPathIn.value] = [rightPathIn.value, leftPathIn.value];
  threeWayPairCache.value = {};
  emit('update-paths', leftPathIn.value.trim(), rightPathIn.value.trim());
  if (canRunCompare.value) void runCompare();
}

function onPicContextMenu(ev: MouseEvent) {
  const tag = (ev.target as HTMLElement | null)?.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;
  if (window.getSelection()?.toString().trim()) return;
  if (!leftPathIn.value.trim() && !rightPathIn.value.trim()) return;
  ev.preventDefault();
  sessionCtxMenu.value = { x: ev.clientX, y: ev.clientY };
}

async function exportDiffImage() {
  const diffUrl = result.value?.diffDataUrl;
  if (!diffUrl) return;
  try {
    const saved = await saveBinaryDataUrl('cleardiff-image-diff.png', diffUrl);
    if (saved) {
      emit('notify', `${t('exportDiffPngOk')}${saved}`, 'success');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function exportDiffHtmlReport() {
  const res = result.value;
  if (!res || exportingHtml.value) return;
  exportingHtml.value = true;
  try {
    const enriched: ImageCompareResultExt = {
      ...res,
      stats: {
        ...res.stats,
        ssim: effectiveSsim.value,
        psnrDb: effectivePsnrDb.value,
      },
    };
    const html = await exportImageDiffHtml(enriched, metaCompare.value, localeTag());
    const saved = await saveExportReport(
      `cleardiff-image-diff-${Date.now()}.html`,
      html,
      'HTML Report',
      ['html'],
    );
    if (saved) {
      emit(
        'notify',
        tr('已导出 HTML 图片对比报告：', 'Exported HTML image diff report: ') + saved,
        'success',
      );
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    exportingHtml.value = false;
  }
}
const result = shallowRef<ImageCompareResultExt | null>(null);
const metaCompare = shallowRef<ImageMetadataCompare | null>(null);
const metaSource = ref<'backend' | 'fallback'>('fallback');
const loading = ref(false);
const activeFrameIndex = ref(0);

const leftFrameCount = computed(() => Math.max(1, result.value?.leftFrameCount ?? 1));
const rightFrameCount = computed(() => Math.max(1, result.value?.rightFrameCount ?? 1));
const maxFrames = computed(() => Math.max(leftFrameCount.value, rightFrameCount.value));
const hasMultipleFrames = computed(() => leftFrameCount.value > 1 || rightFrameCount.value > 1);

const leftExifOrientation = computed(
  () => result.value?.left.exifOrientation ?? metaCompare.value?.left.exifOrientation ?? 1,
);
const rightExifOrientation = computed(
  () => result.value?.right.exifOrientation ?? metaCompare.value?.right.exifOrientation ?? 1,
);
const hasExifRotation = computed(
  () => (leftExifOrientation.value ?? 1) > 1 || (rightExifOrientation.value ?? 1) > 1,
);

function setFrameIndex(nextIdx: number) {
  const clamped = Math.max(0, Math.min(maxFrames.value - 1, Math.round(nextIdx)));
  if (clamped === activeFrameIndex.value) return;
  activeFrameIndex.value = clamped;
  threeWayPairCache.value = {};
  void runCompare();
}

const viewMode = ref<ViewMode>(readOptMode(props.defaultOptions));
const tolerance = ref(readOptNum(props.defaultOptions, 'tolerance', 5, 0, 128));
const ignoreAlpha = ref(readOptBool(props.defaultOptions, 'ignoreAlpha', false));
const diffMode = ref<ImageDiffMode>('highlight');
const perceptualDiff = ref(false);
const offsetX = ref(0);
const offsetY = ref(0);
const aligning = ref(false);
const showPixelGrid = ref(false);
const showReplacedColors = ref(false);
const replacedColors = ref<ColorReplacementPair[]>([]);
const newReplaceLeftHex = ref('#ffffff');
const newReplaceRightHex = ref('#f5f5f5');
const newReplaceTol = ref(12);

watch(showReplacedColors, (open) => {
  if (!open) return;
  void nextTick(() => clampPopoverToViewport(replacePopoverRef.value));
});

// ICC Profile & Bit-Depth metadata helpers
const bitDepthBadgeInfo = computed<{ label: string; differs: boolean } | null>(() => {
  const res = result.value;
  if (!res) return null;
  const lb = res.left.bitDepth ?? null;
  const rb = res.right.bitDepth ?? null;
  if (lb == null && rb == null) return null;
  if (lb != null && rb != null && lb !== rb) {
    return { label: `L:${lb}-bit / R:${rb}-bit`, differs: true };
  }
  const v = lb ?? rb;
  return { label: `${v}-bit`, differs: false };
});

const iccProfileBadgeInfo = computed<{ label: string; title: string; differs: boolean } | null>(() => {
  const res = result.value;
  if (!res) return null;
  const li = (res.left.iccProfile ?? '').trim();
  const ri = (res.right.iccProfile ?? '').trim();
  if (!li && !ri) return null;
  if (li && ri && li === ri) {
    return { label: `ICC: ${li}`, title: li, differs: false };
  }
  const label = `ICC: L:${li || '—'} / R:${ri || '—'}`;
  return { label, title: label, differs: true };
});

// ROI Crop Compare helpers
const hasActiveRoi = computed<boolean>(() => Boolean(appliedRoi.value || appliedRightRoi.value));

function normalizeRoiRect(r: { x: number; y: number; width: number; height: number }): ImageRoiRect | null {
  const x = Math.max(0, Math.round(Number(r.x) || 0));
  const y = Math.max(0, Math.round(Number(r.y) || 0));
  const width = Math.round(Number(r.width) || 0);
  const height = Math.round(Number(r.height) || 0);
  if (width <= 0 || height <= 0) return null;
  return { x, y, width, height };
}

const activeRoiDraftRect = computed<ImageRoiRect | null>(() => {
  if (roiDragState.value) {
    const d = roiDragState.value;
    const x = Math.max(0, Math.floor(Math.min(d.startX, d.curX)));
    const y = Math.max(0, Math.floor(Math.min(d.startY, d.curY)));
    const x2 = Math.min(stageW.value, Math.ceil(Math.max(d.startX, d.curX)));
    const y2 = Math.min(stageH.value, Math.ceil(Math.max(d.startY, d.curY)));
    if (x2 > x && y2 > y) {
      return { x, y, width: x2 - x, height: y2 - y };
    }
    return null;
  }
  if (!roiModeOpen.value || appliedRoi.value) return null;
  return normalizeRoiRect(roiDraft.value);
});

const activeRightRoiDraftRect = computed<ImageRoiRect | null>(() => {
  if (roiDragState.value && useRightRoi.value && roiDragState.value.pane === 'right') {
    return activeRoiDraftRect.value;
  }
  if (!roiModeOpen.value || !useRightRoi.value || appliedRightRoi.value) return null;
  return normalizeRoiRect(rightRoiDraft.value);
});

function toggleRoiMode() {
  const next = !roiModeOpen.value;
  roiModeOpen.value = next;
  if (next) {
    roiDragSelect.value = true;
    rulerEnabled.value = false;
    if (result.value && roiDraft.value.width <= 0 && roiDraft.value.height <= 0) {
      const defW = Math.max(1, Math.round(result.value.left.width / 2));
      const defH = Math.max(1, Math.round(result.value.left.height / 2));
      roiDraft.value = {
        x: Math.max(0, Math.round((result.value.left.width - defW) / 2)),
        y: Math.max(0, Math.round((result.value.left.height - defH) / 2)),
        width: defW,
        height: defH,
      };
    }
  } else {
    roiDragSelect.value = false;
    roiDragState.value = null;
  }
}

function toggleRoiDragSelect() {
  roiDragSelect.value = !roiDragSelect.value;
  if (roiDragSelect.value) {
    rulerEnabled.value = false;
  } else {
    roiDragState.value = null;
  }
}

function applyRoiCompare() {
  const main = normalizeRoiRect(roiDraft.value);
  if (!main) {
    emit('notify', tr('请输入有效的 ROI 宽高（必须大于 0）', 'Please enter a valid ROI width and height (> 0)'), 'info');
    return;
  }
  appliedRoi.value = main;
  appliedRightRoi.value = useRightRoi.value ? normalizeRoiRect(rightRoiDraft.value) : null;
  roiDragState.value = null;
  threeWayPairCache.value = {};
  if (canRunCompare.value) {
    void runCompare();
  }
}

function resetRoiCompare() {
  const hadApplied = Boolean(appliedRoi.value || appliedRightRoi.value);
  appliedRoi.value = null;
  appliedRightRoi.value = null;
  roiDraft.value = { x: 0, y: 0, width: 0, height: 0 };
  rightRoiDraft.value = { x: 0, y: 0, width: 0, height: 0 };
  roiDragState.value = null;
  threeWayPairCache.value = {};
  if (hadApplied && canRunCompare.value) {
    void runCompare();
  }
}

// Pixel Measurement Ruler helpers
function toggleRuler() {
  rulerEnabled.value = !rulerEnabled.value;
  if (rulerEnabled.value) {
    roiDragSelect.value = false;
    roiDragState.value = null;
  }
}

function clearRuler() {
  rulerStart.value = null;
  rulerEnd.value = null;
}

const activeRulerEnd = computed<{ x: number; y: number } | null>(() => {
  if (rulerEnd.value) return rulerEnd.value;
  if (rulerEnabled.value && rulerStart.value && hoverPixel.value) {
    return { x: hoverPixel.value.x, y: hoverPixel.value.y };
  }
  return null;
});

const rulerMetrics = computed<{
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  dx: number;
  dy: number;
  absDx: number;
  absDy: number;
  distance: number;
  angleDeg: number;
  midX: number;
  midY: number;
} | null>(() => {
  const s = rulerStart.value;
  const e = activeRulerEnd.value;
  if (!s || !e) return null;
  const dx = e.x - s.x;
  const dy = e.y - s.y;
  return {
    x1: s.x,
    y1: s.y,
    x2: e.x,
    y2: e.y,
    dx,
    dy,
    absDx: Math.abs(dx),
    absDy: Math.abs(dy),
    distance: Math.hypot(dx, dy),
    angleDeg: (Math.atan2(dy, dx) * 180) / Math.PI,
    midX: (s.x + e.x) / 2,
    midY: (s.y + e.y) / 2,
  };
});

// 3-Way Composite Export helpers
function openComposeModal() {
  if (!basePathIn.value.trim() || !leftPathIn.value.trim() || !rightPathIn.value.trim()) {
    emit(
      'notify',
      tr('请先选择基准、左侧与右侧三张图片再执行三路合成导出', 'Please select Base, Left, and Right images before exporting a 3-way composite'),
      'info',
    );
    return;
  }
  if (effectiveBbox.value && composeRegions.value.length === 0) {
    composeNewRegion.value = {
      x: effectiveBbox.value.x,
      y: effectiveBbox.value.y,
      width: effectiveBbox.value.width,
      height: effectiveBbox.value.height,
      source: 'right',
    };
  }
  showComposeModal.value = true;
}

function addComposeRegion() {
  const rect = normalizeRoiRect(composeNewRegion.value);
  if (!rect) {
    emit('notify', tr('覆盖区域的宽和高必须大于 0', 'Override region width and height must be > 0'), 'info');
    return;
  }
  composeRegions.value = [
    ...composeRegions.value,
    { ...rect, source: composeNewRegion.value.source },
  ];
}

function addComposeRegionFromBbox(source: 'left' | 'right') {
  const box = effectiveBbox.value;
  if (!box) return;
  composeRegions.value = [
    ...composeRegions.value,
    { x: box.x, y: box.y, width: box.width, height: box.height, source },
  ];
}

function addComposeRegionFromRoi(source: 'left' | 'right') {
  const roi = appliedRoi.value ?? normalizeRoiRect(roiDraft.value);
  if (!roi) return;
  composeRegions.value = [...composeRegions.value, { ...roi, source }];
}

function removeComposeRegion(idx: number) {
  composeRegions.value = composeRegions.value.filter((_, i) => i !== idx);
}

async function submitThreeWayCompositeExport() {
  if (composeExporting.value) return;
  const b = basePathIn.value.trim();
  const l = leftPathIn.value.trim();
  const r = rightPathIn.value.trim();
  if (!b || !l || !r) return;
  composeExporting.value = true;
  try {
    const outPath = await saveFileDialog(
      tr('导出三路合成图像', 'Export 3-Way Composite Image'),
      `cleardiff-3way-composite-${Date.now()}.png`,
      'PNG Image',
      ['png'],
    );
    if (!outPath) return;
    const meta = await composeThreeWayImageMerge(
      b,
      l,
      r,
      composeDefaultSource.value,
      composeRegions.value.map((reg) => ({
        x: reg.x,
        y: reg.y,
        width: reg.width,
        height: reg.height,
        source: reg.source,
      })),
      outPath,
    );
    showComposeModal.value = false;
    emit(
      'notify',
      tr('已导出三路合成图像：', 'Exported 3-way composite image: ') +
        `${meta.path || outPath} (${meta.width}×${meta.height})`,
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    composeExporting.value = false;
  }
}

function toggleAudioWaveformMode() {
  audioWaveformMode.value = !audioWaveformMode.value;
  if (audioWaveformMode.value) {
    videoCompareMode.value = false;
  } else if (!videoCompareMode.value && canRunCompare.value && !result.value) {
    void runCompare();
  }
}

function toggleVideoCompareMode() {
  videoCompareMode.value = !videoCompareMode.value;
  if (videoCompareMode.value) {
    audioWaveformMode.value = false;
  } else if (!audioWaveformMode.value && canRunCompare.value && !result.value) {
    void runCompare();
  }
}

const loupeEnabled = ref(false);
const loupeZoom = ref<8 | 16>(8);
const loupeCursor = ref<{ clientX: number; clientY: number } | null>(null);
const loupeLeftCanvasRef = ref<HTMLCanvasElement | null>(null);
const loupeRightCanvasRef = ref<HTMLCanvasElement | null>(null);

function normalizeHexColor(raw: string): string {
  const cleaned = raw.trim().replace(/^#/, '');
  if (/^[0-9a-fA-F]{6}$/.test(cleaned)) {
    return `#${cleaned.toUpperCase()}`;
  }
  if (/^[0-9a-fA-F]{3}$/.test(cleaned)) {
    const exp = cleaned
      .split('')
      .map((c) => c + c)
      .join('');
    return `#${exp.toUpperCase()}`;
  }
  return '#FFFFFF';
}

function addReplacedColorPair() {
  const leftHex = normalizeHexColor(newReplaceLeftHex.value);
  const rightHex = normalizeHexColor(newReplaceRightHex.value);
  const tol = Math.max(0, Math.min(128, Math.round(Number(newReplaceTol.value) || 0)));
  replacedColors.value = [
    ...replacedColors.value,
    { leftHex, rightHex, tolerance: tol },
  ];
  threeWayPairCache.value = {};
  if (canRunCompare.value) {
    void runCompare();
  }
}

function removeReplacedColorPair(idx: number) {
  replacedColors.value = replacedColors.value.filter((_, i) => i !== idx);
  threeWayPairCache.value = {};
  if (canRunCompare.value) {
    void runCompare();
  }
}

function clearReplacedColors() {
  if (replacedColors.value.length === 0) return;
  replacedColors.value = [];
  threeWayPairCache.value = {};
  if (canRunCompare.value) {
    void runCompare();
  }
}

function pickReplacedPairFromActivePixel() {
  const px = activePixel.value;
  if (!px?.left || !px?.right) return;
  newReplaceLeftHex.value = px.left.hex;
  newReplaceRightHex.value = px.right.hex;
}

function toggleLoupe() {
  loupeEnabled.value = !loupeEnabled.value;
  if (loupeEnabled.value) {
    ensureBuffersDecoded();
  } else {
    loupeCursor.value = null;
  }
}

function toggleLoupeZoom() {
  loupeZoom.value = loupeZoom.value === 8 ? 16 : 8;
}

const loupeStyle = computed(() => {
  const cur = loupeCursor.value;
  if (!cur) return { display: 'none' };
  const boxW = 328;
  const boxH = 248;
  const vw = typeof window !== 'undefined' ? window.innerWidth : 1280;
  const vh = typeof window !== 'undefined' ? window.innerHeight : 800;
  const left = cur.clientX + 20 + boxW > vw ? Math.max(8, cur.clientX - boxW - 20) : cur.clientX + 20;
  const top = cur.clientY + 20 + boxH > vh ? Math.max(8, cur.clientY - boxH - 20) : cur.clientY + 20;
  return { left: `${left}px`, top: `${top}px` };
});

function renderLoupeCanvas(
  canvas: HTMLCanvasElement | null,
  buf: PixelBuffer | null,
  cx: number,
  cy: number,
  zoom: 8 | 16,
  isDiffCenter: boolean,
) {
  if (!canvas) return;
  const cells = zoom === 16 ? 9 : 17;
  const size = cells * zoom;
  if (canvas.width !== size) canvas.width = size;
  if (canvas.height !== size) canvas.height = size;
  const ctx = canvas.getContext('2d');
  if (!ctx) return;

  const half = Math.floor(cells / 2);
  ctx.clearRect(0, 0, size, size);

  for (let gy = 0; gy < cells; gy++) {
    const sy = cy + (gy - half);
    for (let gx = 0; gx < cells; gx++) {
      const sx = cx + (gx - half);
      const pxX = gx * zoom;
      const pxY = gy * zoom;
      // Subtle checkerboard background for transparency / out-of-bounds
      ctx.fillStyle = (gx + gy) % 2 === 0 ? '#d4d4d8' : '#a1a1aa';
      ctx.fillRect(pxX, pxY, zoom, zoom);

      if (buf && sx >= 0 && sy >= 0 && sx < buf.width && sy < buf.height) {
        const idx = (sy * buf.width + sx) * 4;
        const r = buf.data[idx];
        const g = buf.data[idx + 1];
        const b = buf.data[idx + 2];
        const a = buf.data[idx + 3] / 255;
        ctx.fillStyle = `rgba(${r},${g},${b},${a.toFixed(3)})`;
        ctx.fillRect(pxX, pxY, zoom, zoom);
      }
    }
  }

  // Pixel grid lines
  ctx.strokeStyle = 'rgba(15, 23, 42, 0.22)';
  ctx.lineWidth = 1;
  ctx.beginPath();
  for (let i = 1; i < cells; i++) {
    const p = i * zoom + 0.5;
    ctx.moveTo(p, 0);
    ctx.lineTo(p, size);
    ctx.moveTo(0, p);
    ctx.lineTo(size, p);
  }
  ctx.stroke();

  // Center pixel reticle
  const centerPos = half * zoom;
  ctx.strokeStyle = '#ffffff';
  ctx.lineWidth = 2;
  ctx.strokeRect(centerPos + 0.5, centerPos + 0.5, zoom - 1, zoom - 1);
  ctx.strokeStyle = isDiffCenter ? '#ef4444' : '#3b82f6';
  ctx.lineWidth = 1.5;
  ctx.strokeRect(centerPos + 1.5, centerPos + 1.5, zoom - 3, zoom - 3);
}
const blinkIntervalMs = ref(500);
const blinkPlaying = ref(true);
const blinkSide = ref<'left' | 'right'>('left');
let blinkTimer: number | null = null;
const showBbox = ref(readOptBool(props.defaultOptions, 'showBbox', true));
const showMetadata = ref(readOptBool(props.defaultOptions, 'showMetadata', false));
const onlyDiffMeta = ref(readOptBool(props.defaultOptions, 'onlyDiffMeta', false));
const showHistogram = ref(readOptBool(props.defaultOptions, 'showHistogram', false));
const channelMode = ref<ColorChannelMode>('rgb');
const colorBlindMode = ref<ColorBlindMode>(readOptColorBlind(props.defaultOptions));
const previewColorBlindFilter = computed<string | undefined>(() => {
  if (colorBlindMode.value === 'none') return undefined;
  return `url(#cd-cb-${colorBlindMode.value})`;
});
const colorBlindBadgeLabel = computed<string>(() => {
  switch (colorBlindMode.value) {
    case 'protanopia':
      return tr('红色盲模拟', 'Protanopia');
    case 'deuteranopia':
      return tr('绿色盲模拟', 'Deuteranopia');
    case 'tritanopia':
      return tr('蓝色盲模拟', 'Tritanopia');
    case 'achromatopsia':
      return tr('全色盲模拟', 'Achromatopsia');
    default:
      return '';
  }
});
const rotationDeg = ref<RotationDeg>(0);
const flipH = ref(false);
const flipV = ref(false);
const swipePercent = ref(50);
const blendOpacity = ref(50);

const gridUid = `cd-px-${Math.random().toString(36).slice(2, 8)}`;
const gridPatternId = `${gridUid}-blend`;
const gridBlinkPatternId = `${gridUid}-blink`;

const hasTransform = computed(() => rotationDeg.value !== 0 || flipH.value || flipV.value);
const showGridOverlay = computed(() => showPixelGrid.value && scale.value >= 6);

// Clip SVG pixel grid strictly to visible viewport bounds in image coordinates so 16x zoom on
// 12MP images rasterizes ~150x100 visible cells instead of 12 million cells.
const visibleGridBounds = computed(() => {
  if (!showGridOverlay.value || !result.value) return null;
  const s = Math.max(1, scale.value);
  const vpEl = vpOverlayRef.value ?? vpLeftRef.value;
  const vpW = vpEl?.clientWidth || 1200;
  const vpH = vpEl?.clientHeight || 800;
  const halfW = (vpW / 2) / s + 4;
  const halfH = (vpH / 2) / s + 4;
  const x0 = Math.max(0, Math.floor(viewCenterX.value - halfW));
  const y0 = Math.max(0, Math.floor(viewCenterY.value - halfH));
  const x1 = Math.min(stageW.value, Math.ceil(viewCenterX.value + halfW));
  const y1 = Math.min(stageH.value, Math.ceil(viewCenterY.value + halfH));
  return { x: x0, y: y0, width: Math.max(1, x1 - x0), height: Math.max(1, y1 - y0) };
});

function stopBlinkTimer() {
  if (blinkTimer !== null) {
    window.clearInterval(blinkTimer);
    blinkTimer = null;
  }
}

function restartBlinkTimer() {
  stopBlinkTimer();
  const isTabActive = props.active !== false;
  if (!isTabActive || document.hidden || viewMode.value !== 'blink' || !blinkPlaying.value) return;
  blinkTimer = window.setInterval(() => {
    if (document.hidden || props.active === false) return;
    blinkSide.value = blinkSide.value === 'left' ? 'right' : 'left';
  }, Math.max(120, Math.min(2000, blinkIntervalMs.value)));
}

watch([viewMode, blinkPlaying, blinkIntervalMs, () => props.active], () => {
  restartBlinkTimer();
});

function nudgeOffset(dx: number, dy: number) {
  offsetX.value = Math.max(-2048, Math.min(2048, offsetX.value + dx));
  offsetY.value = Math.max(-2048, Math.min(2048, offsetY.value + dy));
  threeWayPairCache.value = {};
  void runCompare();
}

function resetOffset() {
  if (offsetX.value === 0 && offsetY.value === 0) return;
  offsetX.value = 0;
  offsetY.value = 0;
  threeWayPairCache.value = {};
  void runCompare();
}

async function runAutoAlign() {
  const [l, r] = activeComparePaths.value;
  if (!l || !r || aligning.value) return;
  aligning.value = true;
  try {
    const res = await autoAlignImages(l, r, 24);
    offsetX.value = res.offsetX;
    offsetY.value = res.offsetY;
    threeWayPairCache.value = {};
    await runCompare();
    emit(
      'notify',
      `${t('picAutoAligned')}: X=${res.offsetX}px, Y=${res.offsetY}px`,
      'success',
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    aligning.value = false;
  }
}

function emitDefaultOptions() {
  emit('update-default-options', {
    viewMode: viewMode.value,
    tolerance: tolerance.value,
    ignoreAlpha: ignoreAlpha.value,
    showBbox: showBbox.value,
    showMetadata: showMetadata.value,
    onlyDiffMeta: onlyDiffMeta.value,
    showHistogram: showHistogram.value,
    colorBlindMode: colorBlindMode.value,
  });
}

function toggleHistogram() {
  showHistogram.value = !showHistogram.value;
  emitDefaultOptions();
}

function rotate90Cw() {
  rotationDeg.value = (((rotationDeg.value + 90) % 360) as RotationDeg);
  if (result.value) fitToView(Math.max(1, scale.value));
}

function resetTransform() {
  rotationDeg.value = 0;
  flipH.value = false;
  flipV.value = false;
  if (result.value) fitToView(1);
}

function setViewMode(mode: ViewMode) {
  if (viewMode.value === mode) return;
  viewMode.value = mode;
  emitDefaultOptions();
}

function toggleBbox() {
  showBbox.value = !showBbox.value;
  emitDefaultOptions();
}

function toggleMetadata() {
  showMetadata.value = !showMetadata.value;
  emitDefaultOptions();
}

function toggleOnlyDiffMeta() {
  onlyDiffMeta.value = !onlyDiffMeta.value;
  emitDefaultOptions();
}

// ---------- Synchronized Pan & Zoom ----------

const MIN_SCALE = 0.02;
const MAX_SCALE = 16;

const scale = ref(1);
const viewCenterX = ref(0);
const viewCenterY = ref(0);
const isPanning = ref(false);
const isDraggingSwipe = ref(false);

const vpBaseRef = ref<HTMLElement | null>(null);
const vpLeftRef = ref<HTMLElement | null>(null);
const vpDiffRef = ref<HTMLElement | null>(null);
const vpRightRef = ref<HTMLElement | null>(null);
const vpOverlayRef = ref<HTMLElement | null>(null);

const stageW = computed(() => {
  if (threeWayMode.value) {
    return Math.max(
      threeWayBaseImg.value?.width ?? 0,
      threeWayLeftImg.value?.width ?? 0,
      threeWayRightImg.value?.width ?? 0,
      result.value?.left.width ?? 0,
      result.value?.right.width ?? 0,
      1,
    );
  }
  return result.value ? Math.max(result.value.left.width, result.value.right.width, 1) : 1;
});
const stageH = computed(() => {
  if (threeWayMode.value) {
    return Math.max(
      threeWayBaseImg.value?.height ?? 0,
      threeWayLeftImg.value?.height ?? 0,
      threeWayRightImg.value?.height ?? 0,
      result.value?.left.height ?? 0,
      result.value?.right.height ?? 0,
      1,
    );
  }
  return result.value ? Math.max(result.value.left.height, result.value.right.height, 1) : 1;
});
const zoomPercent = computed(() => Math.round(scale.value * 100));
const isPixelated = computed(() => scale.value >= 2);

const stageTransformStyle = computed(() => {
  const tx = (-viewCenterX.value * scale.value).toFixed(2);
  const ty = (-viewCenterY.value * scale.value).toFixed(2);
  if (!hasTransform.value) {
    return {
      width: `${stageW.value}px`,
      height: `${stageH.value}px`,
      transform: `translate3d(${tx}px, ${ty}px, 0) scale(${scale.value})`,
    };
  }
  const cx = stageW.value / 2;
  const cy = stageH.value / 2;
  const fx = flipH.value ? -1 : 1;
  const fy = flipV.value ? -1 : 1;
  return {
    width: `${stageW.value}px`,
    height: `${stageH.value}px`,
    transform: `translate3d(${tx}px, ${ty}px, 0) scale(${scale.value}) translate(${cx}px, ${cy}px) rotate(${rotationDeg.value}deg) scale(${fx}, ${fy}) translate(${-cx}px, ${-cy}px)`,
  };
});

function clampScale(s: number): number {
  return Math.min(MAX_SCALE, Math.max(MIN_SCALE, s));
}

function clampCenterX(v: number): number {
  const half = (rotationDeg.value % 180 === 0 ? stageW.value : stageH.value) / 2;
  const cx = stageW.value / 2;
  return Math.min(cx + half, Math.max(cx - half, v));
}

function clampCenterY(v: number): number {
  const half = (rotationDeg.value % 180 === 0 ? stageH.value : stageW.value) / 2;
  const cy = stageH.value / 2;
  return Math.min(cy + half, Math.max(cy - half, v));
}

function getActiveViewportDims(): { width: number; height: number } {
  const candidates: (HTMLElement | null)[] =
    threeWayMode.value && (viewMode.value === 'diff' || viewMode.value === 'sideBySide')
      ? [vpBaseRef.value, vpLeftRef.value, vpRightRef.value]
      : viewMode.value === 'diff'
        ? [vpLeftRef.value, vpDiffRef.value, vpRightRef.value]
        : viewMode.value === 'sideBySide'
          ? [vpLeftRef.value, vpRightRef.value]
          : [vpOverlayRef.value];
  const measured = candidates
    .filter((el): el is HTMLElement => el !== null && el.clientWidth > 0 && el.clientHeight > 0);
  if (measured.length === 0) return { width: 480, height: 360 };
  const width = Math.min(...measured.map((el) => el.clientWidth));
  const height = Math.min(...measured.map((el) => el.clientHeight));
  return { width, height };
}

function fitToView(maxAutoScale = MAX_SCALE) {
  if (!result.value) return;
  const { width, height } = getActiveViewportDims();
  const pad = 28;
  const availW = Math.max(32, width - pad);
  const availH = Math.max(32, height - pad);
  const effW = rotationDeg.value % 180 === 0 ? stageW.value : stageH.value;
  const effH = rotationDeg.value % 180 === 0 ? stageH.value : stageW.value;
  const fit = Math.min(availW / effW, availH / effH, maxAutoScale);
  scale.value = clampScale(fit);
  viewCenterX.value = stageW.value / 2;
  viewCenterY.value = stageH.value / 2;
}

function resetZoomOneToOne() {
  if (!result.value) return;
  scale.value = 1;
  viewCenterX.value = stageW.value / 2;
  viewCenterY.value = stageH.value / 2;
}

function stepZoom(factor: number) {
  if (!result.value) return;
  scale.value = clampScale(scale.value * factor);
}

function zoomToBbox() {
  const box = effectiveBbox.value;
  if (!box || !result.value) return;
  const { width, height } = getActiveViewportDims();
  const availW = Math.max(48, width - 48);
  const availH = Math.max(48, height - 48);
  const effBW = rotationDeg.value % 180 === 0 ? box.width : box.height;
  const effBH = rotationDeg.value % 180 === 0 ? box.height : box.width;
  const fit = Math.min(availW / Math.max(effBW, 8), availH / Math.max(effBH, 8));
  scale.value = clampScale(fit);
  const disp = imageToDisplayCoords(
    box.x + box.width / 2,
    box.y + box.height / 2,
    stageW.value,
    stageH.value,
    rotationDeg.value,
    flipH.value,
    flipV.value,
  );
  viewCenterX.value = clampCenterX(disp.sx);
  viewCenterY.value = clampCenterY(disp.sy);
}

function clientToImageCoords(
  el: HTMLElement,
  clientX: number,
  clientY: number,
): { imgX: number; imgY: number; px: number; py: number } {
  const rect = el.getBoundingClientRect();
  const mx = clientX - rect.left - rect.width / 2;
  const my = clientY - rect.top - rect.height / 2;
  const sx = viewCenterX.value + mx / scale.value;
  const sy = viewCenterY.value + my / scale.value;
  const { imgX, imgY } = displayToImageCoords(
    sx,
    sy,
    stageW.value,
    stageH.value,
    rotationDeg.value,
    flipH.value,
    flipV.value,
  );
  return {
    imgX,
    imgY,
    px: Math.floor(imgX),
    py: Math.floor(imgY),
  };
}

function onViewportWheel(e: WheelEvent, pane: PaneKind) {
  if (!result.value) return;
  e.preventDefault();
  const el = e.currentTarget as HTMLElement | null;
  if (!el) return;

  const rect = el.getBoundingClientRect();
  const mx = e.clientX - rect.left - rect.width / 2;
  const my = e.clientY - rect.top - rect.height / 2;
  const oldScale = scale.value;
  const sx = viewCenterX.value + mx / oldScale;
  const sy = viewCenterY.value + my / oldScale;

  // Exponential factor feels consistent across mouse wheels and precision trackpads
  const factor = Math.min(1.4, Math.max(0.7, Math.exp(-e.deltaY * 0.0015)));
  const nextScale = clampScale(oldScale * factor);
  scale.value = nextScale;
  viewCenterX.value = clampCenterX(sx - mx / nextScale);
  viewCenterY.value = clampCenterY(sy - my / nextScale);

  updateHoverAtClient(el, e.clientX, e.clientY, pane);
}

let panPointerId: number | null = null;
let panStartClientX = 0;
let panStartClientY = 0;
let panStartCenterX = 0;
let panStartCenterY = 0;
let panMoved = false;

function onViewportPointerDown(e: PointerEvent, pane: PaneKind) {
  if (!result.value) return;
  if (e.button !== 0 && e.button !== 1) return;
  const el = e.currentTarget as HTMLElement | null;
  if (!el) return;
  e.preventDefault();
  if (roiModeOpen.value && roiDragSelect.value && e.button === 0) {
    const { imgX, imgY } = clientToImageCoords(el, e.clientX, e.clientY);
    const cx = Math.max(0, Math.min(stageW.value, imgX));
    const cy = Math.max(0, Math.min(stageH.value, imgY));
    roiDragState.value = {
      pane,
      pointerId: e.pointerId,
      startX: cx,
      startY: cy,
      curX: cx,
      curY: cy,
    };
    try {
      el.setPointerCapture(e.pointerId);
    } catch {
      // ignore synthetic events
    }
    return;
  }
  panPointerId = e.pointerId;
  panStartClientX = e.clientX;
  panStartClientY = e.clientY;
  panStartCenterX = viewCenterX.value;
  panStartCenterY = viewCenterY.value;
  panMoved = false;
  isPanning.value = true;
  try {
    el.setPointerCapture(e.pointerId);
  } catch {
    // synthetic pointer events may not support capture
  }
}

let moveRafId: number | null = null;
let pendingMove: { el: HTMLElement; clientX: number; clientY: number; pane: PaneKind; pointerId: number } | null = null;

function flushPendingPointerMove() {
  moveRafId = null;
  const mv = pendingMove;
  pendingMove = null;
  if (!mv || !result.value) return;
  if (roiDragState.value && roiDragState.value.pointerId === mv.pointerId) {
    const { imgX, imgY } = clientToImageCoords(mv.el, mv.clientX, mv.clientY);
    roiDragState.value = {
      ...roiDragState.value,
      curX: Math.max(0, Math.min(stageW.value, imgX)),
      curY: Math.max(0, Math.min(stageH.value, imgY)),
    };
    updateHoverAtClient(mv.el, mv.clientX, mv.clientY, mv.pane);
    return;
  }
  if (isPanning.value && panPointerId === mv.pointerId) {
    const dx = mv.clientX - panStartClientX;
    const dy = mv.clientY - panStartClientY;
    if (Math.abs(dx) > 3 || Math.abs(dy) > 3) {
      panMoved = true;
    }
    viewCenterX.value = clampCenterX(panStartCenterX - dx / scale.value);
    viewCenterY.value = clampCenterY(panStartCenterY - dy / scale.value);
  }
  ensureBuffersDecoded();
  if (loupeEnabled.value) {
    loupeCursor.value = { clientX: mv.clientX, clientY: mv.clientY };
  }
  updateHoverAtClient(mv.el, mv.clientX, mv.clientY, mv.pane);
}

function onViewportPointerMove(e: PointerEvent, pane: PaneKind) {
  const el = e.currentTarget as HTMLElement | null;
  if (!el || !result.value) return;
  pendingMove = { el, clientX: e.clientX, clientY: e.clientY, pane, pointerId: e.pointerId };
  if (moveRafId === null) {
    moveRafId = requestAnimationFrame(flushPendingPointerMove);
  }
}

function onViewportPointerUp(e: PointerEvent, pane: PaneKind) {
  const el = e.currentTarget as HTMLElement | null;
  if (roiDragState.value && roiDragState.value.pointerId === e.pointerId) {
    const d = roiDragState.value;
    if (el) {
      try {
        if (el.hasPointerCapture(e.pointerId)) el.releasePointerCapture(e.pointerId);
      } catch {
        // ignore
      }
      const { imgX, imgY } = clientToImageCoords(el, e.clientX, e.clientY);
      const cx = Math.max(0, Math.min(stageW.value, imgX));
      const cy = Math.max(0, Math.min(stageH.value, imgY));
      const x = Math.max(0, Math.floor(Math.min(d.startX, cx)));
      const y = Math.max(0, Math.floor(Math.min(d.startY, cy)));
      const w = Math.min(stageW.value - x, Math.ceil(Math.max(d.startX, cx)) - x);
      const h = Math.min(stageH.value - y, Math.ceil(Math.max(d.startY, cy)) - y);
      if (w >= 2 && h >= 2) {
        if (useRightRoi.value && d.pane === 'right') {
          rightRoiDraft.value = { x, y, width: w, height: h };
        } else {
          roiDraft.value = { x, y, width: w, height: h };
        }
      }
    }
    roiDragState.value = null;
    return;
  }
  if (panPointerId !== e.pointerId) return;
  const wasClick = !panMoved && e.button === 0;
  isPanning.value = false;
  panPointerId = null;
  if (el) {
    try {
      if (el.hasPointerCapture(e.pointerId)) el.releasePointerCapture(e.pointerId);
    } catch {
      // ignore
    }
    if (wasClick) {
      const { px, py } = clientToImageCoords(el, e.clientX, e.clientY);
      if (px >= 0 && px < stageW.value && py >= 0 && py < stageH.value) {
        if (rulerEnabled.value) {
          if (!rulerStart.value || rulerEnd.value) {
            rulerStart.value = { x: px, y: py };
            rulerEnd.value = null;
          } else {
            rulerEnd.value = { x: px, y: py };
          }
          return;
        }
        if (pinnedPixel.value && pinnedPixel.value.x === px && pinnedPixel.value.y === py) {
          pinnedPixel.value = null;
        } else {
          pinnedPixel.value = samplePixelAt(px, py, pane);
        }
      }
    }
  }
}

function onViewportPointerCancel() {
  isPanning.value = false;
  panPointerId = null;
  roiDragState.value = null;
}

function onViewportPointerLeave() {
  if (!isPanning.value) {
    hoverPixel.value = null;
    loupeCursor.value = null;
  }
}

// Swipe divider direct drag in viewport
let swipePointerId: number | null = null;

function onSwipeHandlePointerDown(e: PointerEvent) {
  if (!result.value || e.button !== 0) return;
  const target = e.currentTarget as HTMLElement | null;
  if (!target) return;
  e.preventDefault();
  e.stopPropagation();
  swipePointerId = e.pointerId;
  isDraggingSwipe.value = true;
  try {
    target.setPointerCapture(e.pointerId);
  } catch {
    // ignore
  }
}

function onSwipeHandlePointerMove(e: PointerEvent) {
  if (!isDraggingSwipe.value || swipePointerId !== e.pointerId || !vpOverlayRef.value) return;
  e.stopPropagation();
  const { imgX } = clientToImageCoords(vpOverlayRef.value, e.clientX, e.clientY);
  const pct = Math.round((imgX / stageW.value) * 100);
  swipePercent.value = Math.min(100, Math.max(0, pct));
}

function onSwipeHandlePointerUp(e: PointerEvent) {
  if (swipePointerId !== e.pointerId) return;
  e.stopPropagation();
  isDraggingSwipe.value = false;
  swipePointerId = null;
  const target = e.currentTarget as HTMLElement | null;
  if (target) {
    try {
      if (target.hasPointerCapture(e.pointerId)) target.releasePointerCapture(e.pointerId);
    } catch {
      // ignore
    }
  }
}

// ---------- Client-side Canvas Pixel Buffer & Pixel Inspector (Lazy + ShallowRef + Async Blob) ----------

const leftBuffer = shallowRef<PixelBuffer | null>(null);
const rightBuffer = shallowRef<PixelBuffer | null>(null);
const diffBuffer = shallowRef<PixelBuffer | null>(null);
const clientFallbackBbox = ref<DiffBoundingBox | null>(null);
const clientFallbackQuality = ref<ImageQualityMetrics | null>(null);
const isolatedLeftBlobUrl = ref<string | null>(null);
const isolatedRightBlobUrl = ref<string | null>(null);
let isolatedSeq = 0;

function revokeIsolatedUrls() {
  if (isolatedLeftBlobUrl.value) {
    URL.revokeObjectURL(isolatedLeftBlobUrl.value);
    isolatedLeftBlobUrl.value = null;
  }
  if (isolatedRightBlobUrl.value) {
    URL.revokeObjectURL(isolatedRightBlobUrl.value);
    isolatedRightBlobUrl.value = null;
  }
}

function renderIsolatedChannelBlobUrl(buf: PixelBuffer | null, mode: ColorChannelMode): Promise<string | null> {
  if (!buf || mode === 'rgb') return Promise.resolve(null);
  const canvas = document.createElement('canvas');
  canvas.width = buf.width;
  canvas.height = buf.height;
  const ctx = canvas.getContext('2d');
  if (!ctx) return Promise.resolve(null);
  const isolated = isolateColorChannelRgba(buf.data, mode);
  const imgData = ctx.createImageData(buf.width, buf.height);
  imgData.data.set(isolated);
  ctx.putImageData(imgData, 0, 0);
  return new Promise((resolve) => {
    if (typeof canvas.toBlob === 'function') {
      canvas.toBlob((blob) => {
        resolve(blob ? URL.createObjectURL(blob) : null);
      }, 'image/png');
    } else {
      resolve(canvas.toDataURL('image/png'));
    }
  });
}

watch([channelMode, leftBuffer, rightBuffer], () => {
  const mode = channelMode.value;
  const seq = ++isolatedSeq;
  if (mode === 'rgb') {
    revokeIsolatedUrls();
    return;
  }
  ensureBuffersDecoded();
  const lb = leftBuffer.value;
  const rb = rightBuffer.value;
  if (!lb && !rb) return;
  void Promise.all([
    renderIsolatedChannelBlobUrl(lb, mode),
    renderIsolatedChannelBlobUrl(rb, mode),
  ]).then(([lUrl, rUrl]) => {
    if (seq !== isolatedSeq) {
      if (lUrl && lUrl.startsWith('blob:')) URL.revokeObjectURL(lUrl);
      if (rUrl && rUrl.startsWith('blob:')) URL.revokeObjectURL(rUrl);
      return;
    }
    revokeIsolatedUrls();
    isolatedLeftBlobUrl.value = lUrl;
    isolatedRightBlobUrl.value = rUrl;
  });
});

watch(showHistogram, (open) => {
  if (open) ensureBuffersDecoded();
});

const displayLeftUrl = computed<string>(() => {
  if (!result.value) return '';
  if (channelMode.value === 'rgb') return result.value.left.dataUrl;
  return isolatedLeftBlobUrl.value ?? result.value.left.dataUrl;
});

const displayRightUrl = computed<string>(() => {
  if (!result.value) return '';
  if (channelMode.value === 'rgb') return result.value.right.dataUrl;
  return isolatedRightBlobUrl.value ?? result.value.right.dataUrl;
});

const leftHistogram = computed<ChannelHistogram | null>(() => {
  if (!showHistogram.value || !leftBuffer.value) return null;
  return computeRgbHistogram(leftBuffer.value.data, leftBuffer.value.width, leftBuffer.value.height);
});

const rightHistogram = computed<ChannelHistogram | null>(() => {
  if (!showHistogram.value || !rightBuffer.value) return null;
  return computeRgbHistogram(rightBuffer.value.data, rightBuffer.value.width, rightBuffer.value.height);
});

const leftHistogramSvg = computed(() => {
  const h = leftHistogram.value;
  if (!h) return null;
  return {
    luma: histogramToSvgPoints(h.luma, h.maxCount, 256, 64),
    r: histogramToSvgPoints(h.r, h.maxCount, 256, 64),
    g: histogramToSvgPoints(h.g, h.maxCount, 256, 64),
    b: histogramToSvgPoints(h.b, h.maxCount, 256, 64),
  };
});

const rightHistogramSvg = computed(() => {
  const h = rightHistogram.value;
  if (!h) return null;
  return {
    luma: histogramToSvgPoints(h.luma, h.maxCount, 256, 64),
    r: histogramToSvgPoints(h.r, h.maxCount, 256, 64),
    g: histogramToSvgPoints(h.g, h.maxCount, 256, 64),
    b: histogramToSvgPoints(h.b, h.maxCount, 256, 64),
  };
});

const hoverPixel = ref<InspectedPixel | null>(null);
const pinnedPixel = ref<InspectedPixel | null>(null);
const activePixel = computed<InspectedPixel | null>(() => pinnedPixel.value ?? hoverPixel.value);

watch(
  [loupeEnabled, loupeZoom, hoverPixel, leftBuffer, rightBuffer],
  () => {
    if (!loupeEnabled.value || !hoverPixel.value) return;
    const { x, y, status } = hoverPixel.value;
    const isDiffCenter = status === 'diff' || status === 'overhang';
    renderLoupeCanvas(loupeLeftCanvasRef.value, leftBuffer.value, x, y, loupeZoom.value, isDiffCenter);
    renderLoupeCanvas(loupeRightCanvasRef.value, rightBuffer.value, x, y, loupeZoom.value, isDiffCenter);
  },
  { flush: 'post' },
);

const effectiveBbox = computed<DiffBoundingBox | null>(() => {
  if (!result.value) return null;
  if (result.value.stats.diffBbox !== undefined) {
    return result.value.stats.diffBbox;
  }
  return clientFallbackBbox.value;
});

const effectiveSsim = computed<number | null>(() => {
  const res = result.value;
  if (!res) return null;
  if (typeof res.stats.ssim === 'number' && Number.isFinite(res.stats.ssim)) {
    return res.stats.ssim;
  }
  if (res.stats.identical) return 1.0;
  return clientFallbackQuality.value?.ssim ?? null;
});

const effectivePsnrDb = computed<number | null>(() => {
  const res = result.value;
  if (!res) return null;
  if (typeof res.stats.psnrDb === 'number' && Number.isFinite(res.stats.psnrDb)) {
    return res.stats.psnrDb;
  }
  if (res.stats.identical) return null;
  return clientFallbackQuality.value?.psnrDb ?? null;
});

function toHex2(n: number): string {
  return n.toString(16).padStart(2, '0').toUpperCase();
}

function readPixelFromBuffer(buf: PixelBuffer | null, x: number, y: number): PixelRgba | null {
  if (!buf || x < 0 || y < 0 || x >= buf.width || y >= buf.height) return null;
  const idx = (y * buf.width + x) * 4;
  const r = buf.data[idx];
  const g = buf.data[idx + 1];
  const b = buf.data[idx + 2];
  const a = buf.data[idx + 3];
  const hex = `#${toHex2(r)}${toHex2(g)}${toHex2(b)}`;
  const hexAlpha = `${hex}${toHex2(a)}`;
  const css = `rgba(${r}, ${g}, ${b}, ${(a / 255).toFixed(3)})`;
  return { r, g, b, a, hex, hexAlpha, css };
}

function samplePixelAt(x: number, y: number, pane: PaneKind): InspectedPixel {
  const left = readPixelFromBuffer(leftBuffer.value, x, y);
  const right = readPixelFromBuffer(rightBuffer.value, x, y);
  const diff = readPixelFromBuffer(diffBuffer.value, x, y);

  if (left && right) {
    const dr = Math.abs(left.r - right.r);
    const dg = Math.abs(left.g - right.g);
    const db = Math.abs(left.b - right.b);
    const da = ignoreAlpha.value ? 0 : Math.abs(left.a - right.a);
    const maxDelta = Math.max(dr, dg, db, da);
    return {
      x,
      y,
      pane,
      left,
      right,
      diff,
      dr,
      dg,
      db,
      da,
      maxDelta,
      status: maxDelta > tolerance.value ? 'diff' : 'equal',
    };
  }
  if (left || right) {
    return {
      x,
      y,
      pane,
      left,
      right,
      diff,
      dr: null,
      dg: null,
      db: null,
      da: null,
      maxDelta: 255,
      status: 'overhang',
    };
  }
  return {
    x,
    y,
    pane,
    left: null,
    right: null,
    diff,
    dr: null,
    dg: null,
    db: null,
    da: null,
    maxDelta: null,
    status: 'empty',
  };
}

function updateHoverAtClient(el: HTMLElement, clientX: number, clientY: number, pane: PaneKind) {
  const { px, py } = clientToImageCoords(el, clientX, clientY);
  if (px >= 0 && px < stageW.value && py >= 0 && py < stageH.value) {
    hoverPixel.value = samplePixelAt(px, py, pane);
  } else {
    hoverPixel.value = null;
  }
}

function decodeDataUrlPixels(url: string): Promise<PixelBuffer | null> {
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = () => {
      const w = img.naturalWidth;
      const h = img.naturalHeight;
      if (w <= 0 || h <= 0) {
        resolve(null);
        return;
      }
      const canvas = document.createElement('canvas');
      canvas.width = w;
      canvas.height = h;
      const ctx = canvas.getContext('2d');
      if (!ctx) {
        resolve(null);
        return;
      }
      ctx.drawImage(img, 0, 0);
      try {
        const imgData = ctx.getImageData(0, 0, w, h);
        resolve({ width: w, height: h, data: imgData.data });
      } catch {
        resolve(null);
      }
    };
    img.onerror = () => resolve(null);
    img.src = url;
  });
}

function computeClientBbox(
  lBuf: PixelBuffer | null,
  rBuf: PixelBuffer | null,
  tol: number,
  ignAlpha: boolean,
): DiffBoundingBox | null {
  if (!lBuf || !rBuf) return null;
  const lw = lBuf.width;
  const lh = lBuf.height;
  const rw = rBuf.width;
  const rh = rBuf.height;
  const outW = Math.max(lw, rw);
  const outH = Math.max(lh, rh);
  let minX = outW;
  let minY = outH;
  let maxX = -1;
  let maxY = -1;
  let count = 0;

  for (let y = 0; y < outH; y++) {
    for (let x = 0; x < outW; x++) {
      const inL = x < lw && y < lh;
      const inR = x < rw && y < rh;
      let isDiff = false;
      if (inL && inR) {
        const li = (y * lw + x) * 4;
        const ri = (y * rw + x) * 4;
        const dr = Math.abs(lBuf.data[li] - rBuf.data[ri]);
        const dg = Math.abs(lBuf.data[li + 1] - rBuf.data[ri + 1]);
        const db = Math.abs(lBuf.data[li + 2] - rBuf.data[ri + 2]);
        const da = ignAlpha ? 0 : Math.abs(lBuf.data[li + 3] - rBuf.data[ri + 3]);
        isDiff = Math.max(dr, dg, db, da) > tol;
      } else if (inL !== inR) {
        isDiff = true;
      }
      if (isDiff) {
        if (x < minX) minX = x;
        if (x > maxX) maxX = x;
        if (y < minY) minY = y;
        if (y > maxY) maxY = y;
        count++;
      }
    }
  }
  if (count === 0) return null;
  return {
    x: minX,
    y: minY,
    width: maxX - minX + 1,
    height: maxY - minY + 1,
    pixelCount: count,
  };
}

let pixelDecodeSeq = 0;
let buffersDecodedForSeq = -1;
let pendingDecodeArgs: { res: ImageCompareResultExt; tol: number; ignAlpha: boolean } | null = null;

function ensureBuffersDecoded() {
  if (!pendingDecodeArgs) return;
  if (buffersDecodedForSeq === compareSeq) return;
  buffersDecodedForSeq = compareSeq;
  const { res, tol, ignAlpha } = pendingDecodeArgs;
  void decodeResultBuffers(res, tol, ignAlpha);
}

async function decodeResultBuffers(res: ImageCompareResultExt, tol: number, ignAlpha: boolean) {
  const seq = ++pixelDecodeSeq;
  const [lBuf, rBuf, dBuf] = await Promise.all([
    decodeDataUrlPixels(res.left.dataUrl),
    decodeDataUrlPixels(res.right.dataUrl),
    decodeDataUrlPixels(res.diffDataUrl),
  ]);
  if (seq !== pixelDecodeSeq) return;
  leftBuffer.value = lBuf;
  rightBuffer.value = rBuf;
  diffBuffer.value = dBuf;
  if (res.stats.diffBbox === undefined) {
    clientFallbackBbox.value = computeClientBbox(lBuf, rBuf, tol, ignAlpha);
  } else {
    clientFallbackBbox.value = null;
  }
  if (res.stats.ssim == null || (res.stats.psnrDb == null && !res.stats.identical)) {
    clientFallbackQuality.value =
      lBuf && rBuf
        ? computeSsimPsnr(lBuf.data, lBuf.width, lBuf.height, rBuf.data, rBuf.width, rBuf.height)
        : null;
  } else {
    clientFallbackQuality.value = null;
  }
  if (pinnedPixel.value) {
    const { x, y, pane } = pinnedPixel.value;
    if (x < stageW.value && y < stageH.value) {
      pinnedPixel.value = samplePixelAt(x, y, pane);
    } else {
      pinnedPixel.value = null;
    }
  }
}

// ---------- Metadata / EXIF IPC Wrapper + Web/HarmonyOS Graceful Fallback ----------

function inferBitsPerPixel(colorType: string): number {
  switch (colorType) {
    case 'L8':
      return 8;
    case 'La8':
    case 'L16':
      return 16;
    case 'Rgb8':
      return 24;
    case 'Rgba8':
    case 'La16':
      return 32;
    case 'Rgb16':
      return 48;
    case 'Rgba16':
      return 64;
    case 'Rgb32F':
      return 96;
    case 'Rgba32F':
      return 128;
    default:
      return 32;
  }
}

function inferHasAlpha(colorType: string): boolean {
  return colorType.includes('a') || colorType.includes('A');
}

function metaFromBasic(m: ImageMetaDto): ImageMetadataDto {
  return {
    path: m.path,
    format: m.format,
    width: m.width,
    height: m.height,
    colorType: m.colorType,
    bitsPerPixel: inferBitsPerPixel(m.colorType),
    hasAlpha: inferHasAlpha(m.colorType),
    fileSize: m.fileSize,
    sha256: m.sha256,
    exif: [],
  };
}

function buildFallbackMetadataCompare(res: ImageCompareResultExt): ImageMetadataCompare {
  const left = metaFromBasic(res.left);
  const right = metaFromBasic(res.right);
  const makeRow = (key: string, label: string, lVal: string, rVal: string): MetadataRow => ({
    key,
    group: 'basic',
    label,
    left: lVal,
    right: rVal,
    differs: lVal !== rVal,
  });
  const rows: MetadataRow[] = [
    makeRow('dimensions', 'Dimensions', `${left.width} × ${left.height}`, `${right.width} × ${right.height}`),
    makeRow('format', 'Format', left.format, right.format),
    makeRow('colorType', 'Color type', left.colorType, right.colorType),
    makeRow('bitsPerPixel', 'Bits per pixel', String(left.bitsPerPixel), String(right.bitsPerPixel)),
    makeRow('hasAlpha', 'Alpha channel', String(left.hasAlpha), String(right.hasAlpha)),
    makeRow('fileSize', 'File size', String(left.fileSize), String(right.fileSize)),
    makeRow('sha256', 'SHA-256', left.sha256, right.sha256),
  ];
  if (res.left.bitDepth != null || res.right.bitDepth != null) {
    rows.push(
      makeRow(
        'bitDepth',
        'Bit depth',
        res.left.bitDepth != null ? `${res.left.bitDepth}-bit` : '—',
        res.right.bitDepth != null ? `${res.right.bitDepth}-bit` : '—',
      ),
    );
  }
  if (res.left.iccProfile || res.right.iccProfile) {
    rows.push(
      makeRow(
        'iccProfile',
        'ICC Profile',
        res.left.iccProfile || '—',
        res.right.iccProfile || '—',
      ),
    );
  }
  return {
    left,
    right,
    rows,
    differingRows: rows.filter((r) => r.differs).length,
  };
}

async function tryBackendMetadataCompare(
  leftPath: string,
  rightPath: string,
): Promise<ImageMetadataCompare | null> {
  try {
    return await compareImageMetadata(leftPath, rightPath);
  } catch {
    return null;
  }
}

const BASIC_LABEL_MAP: Record<string, string> = {
  dimensions: 'metaDimensions',
  format: 'metaFormat',
  colorType: 'metaColorType',
  bitsPerPixel: 'metaBitsPerPixel',
  hasAlpha: 'metaHasAlpha',
  fileSize: 'metaFileSize',
  sha256: 'metaSha256',
};

function formatMetaRowLabel(row: MetadataRow): string {
  if (row.group === 'basic' && BASIC_LABEL_MAP[row.key]) {
    return t(BASIC_LABEL_MAP[row.key]);
  }
  return row.label;
}

function formatMetaCellValue(row: MetadataRow, val: string | null): string {
  if (val === null || val === undefined) return '—';
  if (row.group === 'basic') {
    if (row.key === 'fileSize') {
      const n = Number(val);
      return Number.isFinite(n) ? formatBytes(n) : val;
    }
    if (row.key === 'hasAlpha') {
      return val === 'true' ? t('yes') : t('no');
    }
    if (row.key === 'sha256' && val.length > 20) {
      return `${val.slice(0, 16)}…`;
    }
  }
  return val;
}

const displayedMetaRows = computed<MetadataRow[]>(() => {
  if (!metaCompare.value) return [];
  return onlyDiffMeta.value
    ? metaCompare.value.rows.filter((r) => r.differs)
    : metaCompare.value.rows;
});

// ---------- Compare Execution (with compareSeq race guard) ----------

let compareSeq = 0;
let lastLoadedKey = '';
let lastLoadedFrameIndex = 0;
let lastLoadedRoiSig = '';

function clearVisualState() {
  result.value = null;
  metaCompare.value = null;
  leftBuffer.value = null;
  rightBuffer.value = null;
  diffBuffer.value = null;
  clientFallbackBbox.value = null;
  clientFallbackQuality.value = null;
  hoverPixel.value = null;
  pinnedPixel.value = null;
  activeFrameIndex.value = 0;
  lastLoadedFrameIndex = 0;
  pixelDecodeSeq++;
}

function emitStatusSummary(res: ImageCompareResultExt) {
  const s = res.stats;
  const ssimVal =
    typeof s.ssim === 'number' && Number.isFinite(s.ssim)
      ? s.ssim
      : s.identical
        ? 1.0
        : clientFallbackQuality.value?.ssim ?? null;
  const psnrVal =
    typeof s.psnrDb === 'number' && Number.isFinite(s.psnrDb)
      ? s.psnrDb
      : s.identical
        ? null
        : clientFallbackQuality.value?.psnrDb ?? null;
  const qualitySuffix =
    ssimVal !== null
      ? ` · SSIM ${ssimVal.toFixed(4)} · PSNR ${formatPsnrDisplay(psnrVal, s.identical)}`
      : '';
  emit(
    'status',
    `${t('statusPrefix')} · ${t('diffPixels')} ${s.mismatchedPixels.toLocaleString()} (${s.mismatchPercent.toFixed(2)}%) · ${t('maxDelta')} ${s.maxChannelDelta}${qualitySuffix}`,
  );
}

function buildCompareRequestOptions(includeSources: boolean, frameIndex: number) {
  return {
    tolerance: tolerance.value,
    ignoreAlpha: ignoreAlpha.value,
    offsetX: offsetX.value,
    offsetY: offsetY.value,
    perceptual: perceptualDiff.value,
    diffMode: diffMode.value,
    includeSources,
    frameIndex,
    replacedColors:
      replacedColors.value.length > 0
        ? replacedColors.value.map((p) => ({
            leftHex: p.leftHex,
            rightHex: p.rightHex,
            tolerance: p.tolerance ?? 0,
          }))
        : undefined,
    ...(appliedRoi.value ? { roi: appliedRoi.value } : {}),
    ...(appliedRightRoi.value ? { rightRoi: appliedRightRoi.value } : {}),
  };
}

function applyPairCompareResult(
  cmpRes: ImageCompareResultExt,
  meta: ImageMetadataCompare,
  source: 'backend' | 'fallback',
  pairKey: string,
  tol: number,
  ignAlpha: boolean,
  resolvedFrame: number,
) {
  result.value = cmpRes;
  metaCompare.value = meta;
  metaSource.value = source;
  lastLoadedKey = pairKey;
  lastLoadedFrameIndex = resolvedFrame;
  activeFrameIndex.value = resolvedFrame;
  clientFallbackQuality.value = null;

  emitStatusSummary(cmpRes);
  pendingDecodeArgs = { res: cmpRes, tol, ignAlpha };
  buffersDecodedForSeq = -1;
  if (
    showHistogram.value ||
    loupeEnabled.value ||
    channelMode.value !== 'rgb' ||
    pinnedPixel.value !== null ||
    cmpRes.stats.diffBbox === undefined ||
    (cmpRes.stats.ssim == null && !cmpRes.stats.identical)
  ) {
    ensureBuffersDecoded();
  } else {
    leftBuffer.value = null;
    rightBuffer.value = null;
    diffBuffer.value = null;
  }
}

async function warmOtherThreeWayPairs(seq: number, activePair: ThreeWayPair, frameIndex: number) {
  if (!threeWayMode.value) return;
  const allPairs: ThreeWayPair[] = ['baseLeft', 'baseRight', 'leftRight'];
  const others = allPairs.filter((p) => {
    if (p === activePair) return false;
    const [a, b] = pairPathsFor(p);
    return Boolean(a && b) && !getValidCachedPair(p);
  });
  if (others.length === 0) return;
  await Promise.all(
    others.map(async (pair) => {
      const [pA, pB] = pairPathsFor(pair);
      if (!pA || !pB) return;
      try {
        const [cmpRes, backendMeta] = await Promise.all([
          compareImagesEx(pA, pB, buildCompareRequestOptions(true, frameIndex)) as Promise<ImageCompareResultExt>,
          tryBackendMetadataCompare(pA, pB),
        ]);
        if (seq !== compareSeq || !threeWayMode.value) return;
        const meta = backendMeta ?? buildFallbackMetadataCompare(cmpRes);
        const source: 'backend' | 'fallback' = backendMeta ? 'backend' : 'fallback';
        threeWayPairCache.value = {
          ...threeWayPairCache.value,
          [pair]: {
            key: makePairCacheKey(pair),
            cmp: cmpRes,
            meta,
            metaSource: source,
          },
        };
      } catch {
        // Non-blocking background pair warm; active pair remains unaffected
      }
    }),
  );
}

async function selectThreeWayPair(pair: ThreeWayPair) {
  const [pA, pB] = pairPathsFor(pair);
  if (!pA || !pB) return;
  if (threeWayPair.value === pair && result.value) return;
  threeWayPair.value = pair;
  const cached = getValidCachedPair(pair);
  if (cached) {
    compareSeq++;
    const pairKey = `${pA}\0${pB}`;
    const resolvedFrame = cached.cmp.activeFrameIndex ?? activeFrameIndex.value;
    applyPairCompareResult(
      cached.cmp,
      cached.meta ?? buildFallbackMetadataCompare(cached.cmp),
      cached.metaSource,
      pairKey,
      tolerance.value,
      ignoreAlpha.value,
      resolvedFrame,
    );
    return;
  }
  await runCompare();
}

function toggleThreeWayMode() {
  const next = !threeWayMode.value;
  threeWayMode.value = next;
  if (next) {
    const l = leftPathIn.value.trim();
    const r = rightPathIn.value.trim();
    if (l && r && result.value) {
      threeWayPair.value = 'leftRight';
      threeWayPairCache.value = {
        ...threeWayPairCache.value,
        leftRight: {
          key: makePairCacheKey('leftRight'),
          cmp: result.value,
          meta: metaCompare.value,
          metaSource: metaSource.value,
        },
      };
      if (basePathIn.value.trim()) {
        void warmOtherThreeWayPairs(compareSeq, 'leftRight', activeFrameIndex.value);
      }
    } else if (basePathIn.value.trim() && l) {
      threeWayPair.value = 'baseLeft';
      void runCompare();
    } else if (basePathIn.value.trim() && r) {
      threeWayPair.value = 'baseRight';
      void runCompare();
    }
    void nextTick(() => {
      if (result.value) fitToView(1);
    });
  } else {
    const lrCached = getValidCachedPair('leftRight');
    if (threeWayPair.value !== 'leftRight') {
      threeWayPair.value = 'leftRight';
      if (lrCached) {
        const [l, r] = [leftPathIn.value.trim(), rightPathIn.value.trim()];
        applyPairCompareResult(
          lrCached.cmp,
          lrCached.meta ?? buildFallbackMetadataCompare(lrCached.cmp),
          lrCached.metaSource,
          `${l}\0${r}`,
          tolerance.value,
          ignoreAlpha.value,
          lrCached.cmp.activeFrameIndex ?? activeFrameIndex.value,
        );
      } else if (leftPathIn.value.trim() && rightPathIn.value.trim()) {
        void runCompare();
      }
    }
    void nextTick(() => {
      if (result.value) fitToView(1);
    });
  }
}

async function runCompare(opts?: { silentReloadNotify?: boolean }) {
  if (videoCompareMode.value) {
    videoRefreshNonce.value++;
    return;
  }
  if (audioWaveformMode.value) {
    audioRefreshNonce.value++;
    return;
  }
  if (!threeWayMode.value && (isVideoPath(leftPathIn.value) || isVideoPath(rightPathIn.value))) {
    videoCompareMode.value = true;
    audioWaveformMode.value = false;
    videoRefreshNonce.value++;
    return;
  }
  if (!threeWayMode.value && (isAudioPath(leftPathIn.value) || isAudioPath(rightPathIn.value))) {
    audioWaveformMode.value = true;
    videoCompareMode.value = false;
    audioRefreshNonce.value++;
    return;
  }
  const [l, r] = activeComparePaths.value;
  if (!l || !r) return;

  const seq = ++compareSeq;
  const tol = tolerance.value;
  const ignAlpha = ignoreAlpha.value;
  const pairKey = `${l}\0${r}`;
  const isNewPair = pairKey !== lastLoadedKey;
  if (isNewPair) {
    activeFrameIndex.value = 0;
  }
  const requestedFrame = activeFrameIndex.value;
  const isNewFrame = requestedFrame !== lastLoadedFrameIndex;
  const roiSig = JSON.stringify([appliedRoi.value, appliedRightRoi.value]);
  const isNewRoi = roiSig !== lastLoadedRoiSig;

  if (!threeWayMode.value || threeWayPair.value === 'leftRight') {
    emit('update-paths', leftPathIn.value.trim(), rightPathIn.value.trim());
  }
  loading.value = true;
  try {
    const canReuseSources =
      !isNewPair &&
      !isNewFrame &&
      !isNewRoi &&
      Boolean(result.value?.left.dataUrl) &&
      Boolean(result.value?.right.dataUrl) &&
      !opts?.silentReloadNotify;
    const prevLeftUrl = canReuseSources ? result.value!.left.dataUrl : '';
    const prevRightUrl = canReuseSources ? result.value!.right.dataUrl : '';

    const [cmpRes, backendMeta] = await Promise.all([
      compareImagesEx(l, r, buildCompareRequestOptions(!canReuseSources, requestedFrame)) as Promise<ImageCompareResultExt>,
      isNewPair || opts?.silentReloadNotify || !metaCompare.value
        ? tryBackendMetadataCompare(l, r)
        : Promise.resolve(null),
    ]);
    if (seq !== compareSeq) return;

    if (canReuseSources) {
      if (!cmpRes.left.dataUrl) cmpRes.left.dataUrl = prevLeftUrl;
      if (!cmpRes.right.dataUrl) cmpRes.right.dataUrl = prevRightUrl;
    }

    const resolvedFrame = cmpRes.activeFrameIndex ?? requestedFrame;
    const finalMeta =
      backendMeta ??
      (!isNewPair && metaCompare.value ? metaCompare.value : buildFallbackMetadataCompare(cmpRes));
    const finalMetaSource: 'backend' | 'fallback' = backendMeta
      ? 'backend'
      : !isNewPair && metaCompare.value
        ? metaSource.value
        : 'fallback';

    if (threeWayMode.value) {
      threeWayPairCache.value = {
        ...threeWayPairCache.value,
        [threeWayPair.value]: {
          key: makePairCacheKey(threeWayPair.value),
          cmp: cmpRes,
          meta: finalMeta,
          metaSource: finalMetaSource,
        },
      };
    }

    applyPairCompareResult(cmpRes, finalMeta, finalMetaSource, pairKey, tol, ignAlpha, resolvedFrame);
    lastLoadedRoiSig = roiSig;

    if (isNewPair || isNewRoi) {
      await nextTick();
      if (seq !== compareSeq) return;
      fitToView(1);
    }

    if (threeWayMode.value) {
      void warmOtherThreeWayPairs(seq, threeWayPair.value, resolvedFrame);
    }

    if (opts?.silentReloadNotify) {
      emit('notify', t('externalReloaded'), 'info');
    }
  } catch (err) {
    if (seq !== compareSeq) return;
    clearVisualState();
    lastLoadedKey = '';
    emit('notify', String(err), 'error');
  } finally {
    if (seq === compareSeq) {
      loading.value = false;
    }
  }
}

function onToleranceOrAlphaChange() {
  threeWayPairCache.value = {};
  emitDefaultOptions();
  void runCompare();
}

async function browseSide(side: 'base' | 'left' | 'right') {
  try {
    const title =
      side === 'base'
        ? tr('选择基准图片', 'Choose base image')
        : side === 'left'
          ? t('pickLeftImage')
          : t('pickRightImage');
    const picked = await pickFile(
      title,
      videoCompareMode.value
        ? 'Video Files'
        : audioWaveformMode.value
          ? 'Audio Files'
          : 'Images, Audio & Video',
      videoCompareMode.value
        ? VIDEO_FILE_EXTENSIONS
        : audioWaveformMode.value
          ? AUDIO_FILE_EXTENSIONS
          : [...IMAGE_FILE_EXTENSIONS, ...AUDIO_FILE_EXTENSIONS, ...VIDEO_FILE_EXTENSIONS],
    );
    if (!picked) return;
    if (side === 'base') {
      basePathIn.value = picked;
      threeWayPairCache.value = { leftRight: threeWayPairCache.value.leftRight };
      if (threeWayMode.value) {
        if (!rightPathIn.value.trim() && leftPathIn.value.trim()) {
          threeWayPair.value = 'baseLeft';
        } else if (!leftPathIn.value.trim() && rightPathIn.value.trim()) {
          threeWayPair.value = 'baseRight';
        }
      }
    } else if (side === 'left') {
      leftPathIn.value = picked;
      threeWayPairCache.value = { baseRight: threeWayPairCache.value.baseRight };
    } else {
      rightPathIn.value = picked;
      threeWayPairCache.value = { baseLeft: threeWayPairCache.value.baseLeft };
    }
    if (side !== 'base') {
      emit('update-paths', leftPathIn.value.trim(), rightPathIn.value.trim());
    }
    if (isVideoPath(leftPathIn.value) || isVideoPath(rightPathIn.value)) {
      videoCompareMode.value = true;
      audioWaveformMode.value = false;
      return;
    }
    if (isAudioPath(leftPathIn.value) || isAudioPath(rightPathIn.value)) {
      audioWaveformMode.value = true;
      videoCompareMode.value = false;
      return;
    }
    if ((audioWaveformMode.value || videoCompareMode.value) && leftPathIn.value.trim() && rightPathIn.value.trim()) {
      audioWaveformMode.value = false;
      videoCompareMode.value = false;
    }
    if (canRunCompare.value) {
      void runCompare();
    } else if (threeWayMode.value) {
      if (basePathIn.value.trim() && leftPathIn.value.trim()) {
        threeWayPair.value = 'baseLeft';
        void runCompare();
      } else if (basePathIn.value.trim() && rightPathIn.value.trim()) {
        threeWayPair.value = 'baseRight';
        void runCompare();
      }
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function onBasePathEnter() {
  threeWayPairCache.value = { leftRight: threeWayPairCache.value.leftRight };
  if (!canRunCompare.value && threeWayMode.value && basePathIn.value.trim()) {
    if (leftPathIn.value.trim()) {
      threeWayPair.value = 'baseLeft';
    } else if (rightPathIn.value.trim()) {
      threeWayPair.value = 'baseRight';
    }
  }
  if (canRunCompare.value) {
    void runCompare();
  }
}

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
    if (r === '') {
      if (rightPathIn.value.trim()) {
        rightPathIn.value = '';
        threeWayPairCache.value = {};
        clearVisualState();
        lastLoadedKey = '';
      }
    } else if (nextR && nextR !== rightPathIn.value.trim()) {
      rightPathIn.value = nextR;
      changed = true;
    }
    if (changed) {
      threeWayPairCache.value = {};
      if (isVideoPath(leftPathIn.value) || isVideoPath(rightPathIn.value)) {
        videoCompareMode.value = true;
        audioWaveformMode.value = false;
      } else if (isAudioPath(leftPathIn.value) || isAudioPath(rightPathIn.value)) {
        audioWaveformMode.value = true;
        videoCompareMode.value = false;
      } else {
        if ((audioWaveformMode.value || videoCompareMode.value) && leftPathIn.value.trim() && rightPathIn.value.trim()) {
          audioWaveformMode.value = false;
          videoCompareMode.value = false;
        }
        if (canRunCompare.value) {
          void runCompare();
        }
      }
    }
  },
);

watch(
  () => props.refreshNonce,
  (n, o) => {
    if (!n || n === o) return;
    threeWayPairCache.value = {};
    if (canRunCompare.value) {
      void runCompare({ silentReloadNotify: true });
    }
  },
);

watch(activeLocale, () => {
  if (result.value) {
    emitStatusSummary(result.value);
  }
});

function onDocVisibilityChange() {
  restartBlinkTimer();
}

function onPicKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape' && showComposeModal.value) {
    e.preventDefault();
    showComposeModal.value = false;
  }
}

onMounted(() => {
  document.addEventListener('visibilitychange', onDocVisibilityChange);
  window.addEventListener('keydown', onPicKeydown);
  if (!audioWaveformMode.value && !videoCompareMode.value && leftPathIn.value.trim() && rightPathIn.value.trim()) {
    void runCompare();
  }
});

onUnmounted(() => {
  document.removeEventListener('visibilitychange', onDocVisibilityChange);
  window.removeEventListener('keydown', onPicKeydown);
  stopBlinkTimer();
  if (moveRafId !== null) {
    cancelAnimationFrame(moveRafId);
    moveRafId = null;
  }
  revokeIsolatedUrls();
  compareSeq++;
  pixelDecodeSeq++;
});
</script>

<template>
  <div class="session-view" @click="showReplacedColors = false" @contextmenu="onPicContextMenu">
    <!-- Hidden SVG Color-Blindness Vision Filter Definitions (Viénot/Brettel sRGB matrices) -->
    <svg width="0" height="0" aria-hidden="true" class="pic-cb-svg-defs">
      <defs>
        <filter id="cd-cb-protanopia" color-interpolation-filters="sRGB">
          <feColorMatrix
            type="matrix"
            values="0.567 0.433 0 0 0  0.558 0.442 0 0 0  0 0.242 0.758 0 0  0 0 0 1 0"
          />
        </filter>
        <filter id="cd-cb-deuteranopia" color-interpolation-filters="sRGB">
          <feColorMatrix
            type="matrix"
            values="0.625 0.375 0 0 0  0.7 0.3 0 0 0  0 0.3 0.7 0 0  0 0 0 1 0"
          />
        </filter>
        <filter id="cd-cb-tritanopia" color-interpolation-filters="sRGB">
          <feColorMatrix
            type="matrix"
            values="0.95 0.05 0 0 0  0 0.433 0.567 0 0  0 0.475 0.525 0 0  0 0 0 1 0"
          />
        </filter>
        <filter id="cd-cb-achromatopsia" color-interpolation-filters="sRGB">
          <feColorMatrix
            type="matrix"
            values="0.299 0.587 0.114 0 0  0.299 0.587 0.114 0 0  0.299 0.587 0.114 0 0  0 0 0 1 0"
          />
        </filter>
      </defs>
    </svg>
    <div class="session-toolbar">
      <button class="btn primary sm" :disabled="loading || !canRunCompare" @click="runCompare()">
        <Icon name="refresh" :size="13" /> {{ t('compare') }}
      </button>
      <div class="toolbar-sep" />

      <button class="btn sm" :class="{ active: viewMode === 'diff' }" @click="setViewMode('diff')">
        {{ t('modeDiff') }}
      </button>
      <button class="btn sm" :class="{ active: viewMode === 'sideBySide' }" @click="setViewMode('sideBySide')">
        {{ t('modeSideBySide') }}
      </button>
      <button class="btn sm" :class="{ active: viewMode === 'swipe' }" @click="setViewMode('swipe')">
        {{ t('modeSwipe') }}
      </button>
      <button class="btn sm" :class="{ active: viewMode === 'blend' }" @click="setViewMode('blend')">
        {{ t('modeBlend') }}
      </button>
      <button class="btn sm" :class="{ active: viewMode === 'blink' }" @click="setViewMode('blink')">
        {{ t('modeBlink') }}
      </button>
      <button
        type="button"
        class="btn sm"
        :class="{ active: threeWayMode }"
        :aria-pressed="threeWayMode"
        data-testid="btn-pic-three-way"
        :title="tr('开启基准/左侧/右侧三路图片同步对比与差异对切换', 'Toggle Base / Left / Right 3-way synchronized image comparison')"
        @click="toggleThreeWayMode"
      >
        {{ tr('三路图片对比', '3-Way Compare') }}
      </button>
      <button
        type="button"
        class="btn sm"
        :class="{ active: audioWaveformMode }"
        :aria-pressed="audioWaveformMode"
        data-testid="btn-pic-audio-wave"
        :title="tr('切换到音频波形与响度差异可视化面板', 'Toggle audio waveform and loudness visual diff pane')"
        @click="toggleAudioWaveformMode"
      >
        〰 {{ tr('音频波形对比', 'Audio Waveform') }}
      </button>
      <button
        type="button"
        class="btn sm"
        :class="{ active: videoCompareMode }"
        :aria-pressed="videoCompareMode"
        data-testid="btn-pic-video-compare"
        :title="tr('切换到视频同步播放与逐帧像素差异对比工作台', 'Toggle synchronized video playback and frame-by-frame pixel diff workbench')"
        @click="toggleVideoCompareMode"
      >
        🎬 {{ tr('视频逐帧对比', 'Video Compare') }}
      </button>

      <div class="toolbar-sep" />

      <label class="pic-ctrl">
        {{ t('tolerance') }}: <strong>{{ tolerance }}</strong>
        <input v-model.number="tolerance" type="range" min="0" max="128" @change="onToleranceOrAlphaChange" />
      </label>
      <label class="pic-ctrl">
        <input v-model="ignoreAlpha" type="checkbox" @change="onToleranceOrAlphaChange" />
        {{ t('ignoreAlpha') }}
      </label>
      <label class="pic-ctrl" :title="t('picPerceptualTitle')">
        <input v-model="perceptualDiff" type="checkbox" @change="onToleranceOrAlphaChange" />
        {{ t('picPerceptual') }}
      </label>
      <select
        v-model="diffMode"
        class="select pic-channel-select"
        :disabled="!result"
        :title="t('picDiffStyleTitle')"
        @change="onToleranceOrAlphaChange"
      >
        <option value="highlight">{{ t('picStyleHighlight') }}</option>
        <option value="heatmap">{{ t('picStyleHeatmap') }}</option>
        <option value="grayscale">{{ t('picStyleGrayscale') }}</option>
      </select>
      <button
        class="btn sm"
        :class="{ active: showPixelGrid }"
        :disabled="!result"
        :title="t('picPixelGridTitle')"
        @click="showPixelGrid = !showPixelGrid"
      >
        {{ t('picPixelGrid') }}
      </button>

      <!-- Ignore Replaced Colors Popover (B14) -->
      <div class="pic-replace-group" @click.stop>
        <button
          type="button"
          class="btn sm"
          data-testid="btn-pic-replaced-colors"
          :class="{ active: showReplacedColors || replacedColors.length > 0 }"
          :disabled="!result"
          :title="tr('将指定的左图→右图颜色替换对视为无差异', 'Ignore specified Left → Right color replacement pairs during diff')"
          @click="showReplacedColors = !showReplacedColors"
        >
          {{ tr('忽略替换颜色', 'Ignore Replaced Colors') }}
          <span v-if="replacedColors.length > 0" class="meta-count-badge">{{ replacedColors.length }}</span>
        </button>
        <div
          v-if="showReplacedColors"
          ref="replacePopoverRef"
          class="pic-replace-popover"
          data-testid="pic-replaced-colors-popover"
          @click.stop
        >
          <div class="pic-rp-head">
            <strong>{{ tr('忽略替换颜色', 'Ignore Replaced Colors') }}</strong>
            <button
              v-if="activePixel?.left && activePixel?.right"
              type="button"
              class="btn xs ghost"
              @click="pickReplacedPairFromActivePixel"
            >
              {{ tr('从当前像素吸取', 'Pick Active Pixel') }}
            </button>
          </div>
          <div class="pic-rp-form">
            <label class="pic-rp-color">
              <span>L</span>
              <input v-model="newReplaceLeftHex" type="color" data-testid="input-pic-replace-left-color" />
              <input v-model="newReplaceLeftHex" type="text" class="input mono pic-rp-hex" />
            </label>
            <span>→</span>
            <label class="pic-rp-color">
              <span>R</span>
              <input v-model="newReplaceRightHex" type="color" data-testid="input-pic-replace-right-color" />
              <input v-model="newReplaceRightHex" type="text" class="input mono pic-rp-hex" />
            </label>
            <label class="pic-rp-tol" :title="tr('颜色容差 (0-128)', 'Color tolerance (0-128)')">
              ±
              <input
                v-model.number="newReplaceTol"
                type="number"
                min="0"
                max="128"
                class="input mono pic-rp-tol-in"
                data-testid="input-pic-replace-tol"
              />
            </label>
            <button
              type="button"
              class="btn xs primary"
              data-testid="btn-pic-add-replaced-color"
              @click="addReplacedColorPair"
            >
              +
            </button>
          </div>
          <div v-if="replacedColors.length === 0" class="pic-rp-empty">
            {{ tr('尚未添加颜色替换规则（适合主题换肤或品牌色迁移对比）', 'No replaced color pairs yet (great for theme or brand color migrations)') }}
          </div>
          <div v-else class="pic-rp-list">
            <div v-for="(pair, idx) in replacedColors" :key="`rc-${idx}`" class="pic-rp-item">
              <span class="insp-swatch"><span :style="{ background: pair.leftHex }" /></span>
              <span class="mono">{{ pair.leftHex }}</span>
              <span>→</span>
              <span class="insp-swatch"><span :style="{ background: pair.rightHex }" /></span>
              <span class="mono">{{ pair.rightHex }}</span>
              <span class="mono pic-rp-item-tol">±{{ pair.tolerance ?? 0 }}</span>
              <button
                type="button"
                class="btn xs ghost"
                style="margin-left: auto"
                :aria-label="tr('移除规则', 'Remove pair')"
                @click="removeReplacedColorPair(idx)"
              >
                ×
              </button>
            </div>
            <div class="pic-rp-foot">
              <button type="button" class="btn xs ghost" @click="clearReplacedColors">
                {{ tr('清空规则', 'Clear All') }}
              </button>
            </div>
          </div>
        </div>
      </div>

      <!-- Real-Time 8x / 16x Cursor Pixel Loupe Toggle (B14) -->
      <div class="pic-zoom-group">
        <button
          type="button"
          class="btn sm"
          data-testid="btn-pic-loupe"
          :class="{ active: loupeEnabled }"
          :disabled="!result"
          :title="tr('鼠标悬停画布时弹出实时双侧同步像素放大镜', 'Show floating synchronized dual-side pixel loupe near cursor')"
          @click="toggleLoupe"
        >
          <Icon name="search" :size="12" /> {{ tr('像素放大镜', 'Pixel Loupe') }}
        </button>
        <button
          v-if="loupeEnabled"
          type="button"
          class="btn sm active"
          data-testid="btn-pic-loupe-zoom"
          :title="tr('切换放大镜倍率 (8x / 16x)', 'Switch pixel loupe magnification (8x / 16x)')"
          @click="toggleLoupeZoom"
        >
          {{ loupeZoom }}x
        </button>
      </div>

      <div class="toolbar-sep" />

      <div class="pic-zoom-group">
        <button
          class="btn sm"
          :disabled="!result"
          :title="t('zoomOut')"
          :aria-label="t('zoomOut')"
          @click="stepZoom(0.8)"
        >
          −
        </button>
        <span class="pic-zoom-indicator mono" :title="`${zoomPercent}%`">{{ zoomPercent }}%</span>
        <button
          class="btn sm"
          :disabled="!result"
          :title="t('zoomIn')"
          :aria-label="t('zoomIn')"
          @click="stepZoom(1.25)"
        >
          +
        </button>
        <button class="btn sm" :disabled="!result" :title="t('zoomFitTitle')" @click="fitToView()">
          {{ t('zoomFit') }}
        </button>
        <button class="btn sm" :disabled="!result" :title="t('zoomOneToOneTitle')" @click="resetZoomOneToOne()">
          1:1
        </button>
      </div>

      <div class="toolbar-sep" />

      <button
        class="btn sm"
        :class="{ active: showBbox && !!effectiveBbox }"
        :disabled="!result || !effectiveBbox"
        :title="t('diffBboxTitle')"
        @click="toggleBbox"
      >
        {{ t('diffBbox') }}
      </button>
      <button
        class="btn sm"
        :class="{ active: showMetadata }"
        :disabled="!result"
        :title="t('metadataTitle')"
        @click="toggleMetadata"
      >
        {{ t('metadataBtn') }}
        <span
          v-if="metaCompare && metaCompare.differingRows > 0"
          class="meta-count-badge"
        >
          {{ metaCompare.differingRows }}
        </span>
      </button>

      <div class="toolbar-sep" />

      <select
        v-model="channelMode"
        class="select pic-channel-select"
        :disabled="!result"
        :title="t('channelLabel')"
        :aria-label="t('channelLabel')"
      >
        <option value="rgb">{{ t('channelRgb') }}</option>
        <option value="r">{{ t('channelR') }}</option>
        <option value="g">{{ t('channelG') }}</option>
        <option value="b">{{ t('channelB') }}</option>
        <option value="a">{{ t('channelA') }}</option>
        <option value="luma">{{ t('channelLuma') }}</option>
      </select>

      <select
        v-model="colorBlindMode"
        class="select pic-channel-select pic-cb-select"
        :class="{ active: colorBlindMode !== 'none' }"
        :disabled="audioWaveformMode || videoCompareMode"
        data-testid="select-pic-colorblind"
        :title="tr('色盲视觉模拟（仅作用于左右预览图，不影响原始像素差异）', 'Color-blindness vision simulation (applies only to Left/Right previews without mutating raw pixel diffs)')"
        :aria-label="tr('色盲视觉模拟', 'Vision Filter')"
        @change="emitDefaultOptions"
      >
        <option value="none">{{ tr('色盲模拟：正常视觉', 'Vision: Normal') }}</option>
        <option value="protanopia">{{ tr('红色盲 (Protanopia)', 'Protanopia') }}</option>
        <option value="deuteranopia">{{ tr('绿色盲 (Deuteranopia)', 'Deuteranopia') }}</option>
        <option value="tritanopia">{{ tr('蓝色盲 (Tritanopia)', 'Tritanopia') }}</option>
        <option value="achromatopsia">{{ tr('全色盲 (Achromatopsia)', 'Achromatopsia') }}</option>
      </select>

      <div class="pic-zoom-group">
        <button
          class="btn sm"
          :class="{ active: rotationDeg !== 0 }"
          :disabled="!result"
          :title="t('rotateTitle')"
          @click="rotate90Cw"
        >
          ↻{{ rotationDeg > 0 ? ` ${rotationDeg}°` : '' }}
        </button>
        <button
          class="btn sm"
          :class="{ active: flipH }"
          :disabled="!result"
          :title="t('flipHTitle')"
          @click="flipH = !flipH"
        >
          ⇆
        </button>
        <button
          class="btn sm"
          :class="{ active: flipV }"
          :disabled="!result"
          :title="t('flipVTitle')"
          @click="flipV = !flipV"
        >
          ⇅
        </button>
        <button
          v-if="hasTransform"
          class="btn sm ghost"
          :title="t('resetTransformTitle')"
          @click="resetTransform"
        >
          ×
        </button>
      </div>

      <button
        class="btn sm"
        :class="{ active: showHistogram }"
        :disabled="!result"
        :title="t('histogramTitle')"
        @click="toggleHistogram"
      >
        {{ t('histogramBtn') }}
      </button>
      <button
        type="button"
        class="btn sm"
        :class="{ active: roiModeOpen || hasActiveRoi }"
        :aria-pressed="roiModeOpen || hasActiveRoi"
        :disabled="!result || audioWaveformMode || videoCompareMode"
        data-testid="btn-pic-roi-mode"
        :title="tr('划定矩形 ROI 区域局部对比（支持左右独立 ROI）', 'Crop & compare rectangular Region of Interest (supports independent Right ROI)')"
        @click="toggleRoiMode"
      >
        ⬚ {{ tr('ROI 局部对比', 'ROI Crop') }}<span v-if="hasActiveRoi" class="meta-count-badge">✓</span>
      </button>
      <button
        type="button"
        class="btn sm"
        :class="{ active: rulerEnabled }"
        :aria-pressed="rulerEnabled"
        :disabled="!result || audioWaveformMode || videoCompareMode"
        data-testid="btn-pic-ruler"
        :title="tr('点击图像两点测量 ΔX、ΔY、欧氏距离与角度', 'Click two points on the image to measure ΔX, ΔY, distance, and angle')"
        @click="toggleRuler"
      >
        📏 {{ tr('像素测距标尺', 'Pixel Ruler') }}
      </button>

      <div style="flex: 1" />
      <button
        class="btn sm"
        :disabled="!result?.diffDataUrl"
        :title="t('exportDiffPngTitle')"
        @click="exportDiffImage"
      >
        <Icon name="export" :size="13" /> {{ t('exportDiffPng') }}
      </button>
      <button
        type="button"
        class="btn sm"
        data-testid="btn-pic-export-html"
        :disabled="!result || exportingHtml"
        :title="tr('导出包含指标、差异图与元数据的独立 HTML 对比报告', 'Export self-contained HTML image diff report with metrics and previews')"
        @click="exportDiffHtmlReport"
      >
        <Icon name="export" :size="13" /> {{ tr('导出 HTML 报告', 'Export HTML Report') }}
      </button>
      <button class="btn sm" :disabled="!leftPathIn || !rightPathIn" @click="emit('save-session', leftPathIn, rightPathIn)">
        <Icon name="save" :size="13" /> {{ t('saveSession') }}
      </button>
    </div>

    <div v-if="!threeWayMode" class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input v-model="leftPathIn" class="input mono" :placeholder="t('leftPlaceholder')" @keydown.enter="runCompare()" />
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <button
        type="button"
        class="btn ghost sm"
        :disabled="!leftPathIn && !rightPathIn"
        :title="t('swapSidesTitle')"
        :aria-label="t('swapSidesTitle')"
        @click="swapSides"
      >
        ⇄
      </button>
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input v-model="rightPathIn" class="input mono" :placeholder="t('rightPlaceholder')" @keydown.enter="runCompare()" />
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
    </div>

    <!-- 3-Way Image Path Pickers (Base / Left / Right) -->
    <div v-else class="path-bar-grid three-col pic-three-way-paths">
      <div class="path-box">
        <span class="side-pill base">{{ tr('基准图片', 'Base') }}</span>
        <input
          v-model="basePathIn"
          class="input mono"
          data-testid="input-pic-base-path"
          :placeholder="tr('基准图片路径 (PNG / JPG / WebP / GIF / SVG...)', 'Base image path (PNG / JPG / WebP / GIF / SVG...)')"
          @keydown.enter="onBasePathEnter"
        />
        <button type="button" class="btn sm" data-testid="btn-pic-browse-base" @click="browseSide('base')">{{ t('browse') }}</button>
      </div>
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input v-model="leftPathIn" class="input mono" :placeholder="t('leftPlaceholder')" @keydown.enter="runCompare()" />
        <button type="button" class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input v-model="rightPathIn" class="input mono" :placeholder="t('rightPlaceholder')" @keydown.enter="runCompare()" />
        <button type="button" class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
    </div>

    <!-- 3-Way Diff-Pair Switcher & Overlay Controls -->
    <div v-if="threeWayMode" class="pic-three-way-bar" data-testid="pic-three-way-pair-bar">
      <span class="pic-3w-label">{{ tr('差异检视对', 'Diff Pair') }}:</span>
      <div class="pic-3w-pair-group" role="tablist" :aria-label="tr('三路图片差异对切换', '3-Way Image Diff Pair Switcher')">
        <button
          type="button"
          role="tab"
          class="btn xs"
          :class="{ active: threeWayPair === 'baseLeft' }"
          :aria-selected="threeWayPair === 'baseLeft'"
          :disabled="!basePathIn.trim() || !leftPathIn.trim()"
          data-testid="btn-pic-pair-base-left"
          @click="selectThreeWayPair('baseLeft')"
        >
          {{ tr('基准↔左', 'Base↔Left') }}
        </button>
        <button
          type="button"
          role="tab"
          class="btn xs"
          :class="{ active: threeWayPair === 'baseRight' }"
          :aria-selected="threeWayPair === 'baseRight'"
          :disabled="!basePathIn.trim() || !rightPathIn.trim()"
          data-testid="btn-pic-pair-base-right"
          @click="selectThreeWayPair('baseRight')"
        >
          {{ tr('基准↔右', 'Base↔Right') }}
        </button>
        <button
          type="button"
          role="tab"
          class="btn xs"
          :class="{ active: threeWayPair === 'leftRight' }"
          :aria-selected="threeWayPair === 'leftRight'"
          :disabled="!leftPathIn.trim() || !rightPathIn.trim()"
          data-testid="btn-pic-pair-left-right"
          @click="selectThreeWayPair('leftRight')"
        >
          {{ tr('左↔右', 'Left↔Right') }}
        </button>
      </div>
      <span class="stat-pill blue" data-testid="pic-3way-active-pair">{{ activePairLabel }}</span>
      <template v-if="viewMode === 'diff' || viewMode === 'sideBySide'">
        <label class="pic-ctrl pic-3w-overlay-ctrl">
          <input v-model="threeWayShowDiffOverlay" type="checkbox" data-testid="chk-pic-3way-overlay" />
          {{ tr('差异叠加层', 'Diff Overlay') }}
        </label>
        <input
          v-if="threeWayShowDiffOverlay"
          v-model.number="threeWayDiffOpacity"
          type="range"
          min="15"
          max="100"
          class="pic-3w-opacity-slider"
          :title="tr('差异叠加透明度', 'Diff overlay opacity')"
          :aria-label="tr('差异叠加透明度', 'Diff overlay opacity')"
        />
        <button
          type="button"
          class="btn xs"
          :class="{ active: threeWayShowDiffCard }"
          :disabled="!result"
          data-testid="btn-pic-3way-diff-pane"
          @click="threeWayShowDiffCard = !threeWayShowDiffCard"
        >
          {{ tr('独立差异图', 'Diff Map Pane') }}
        </button>
      </template>
      <button
        type="button"
        class="btn xs primary"
        data-testid="btn-pic-3way-compose"
        :disabled="!basePathIn.trim() || !leftPathIn.trim() || !rightPathIn.trim()"
        :title="tr('按默认底层与可选区域覆盖合成导出三路合并图像', 'Compose and export a 3-way merged image using default base and optional override regions')"
        @click="openComposeModal"
      >
        <Icon name="export" :size="11" /> {{ tr('合成导出', 'Export Composite') }}
      </button>
    </div>

    <!-- Audio Waveform & Loudness Visual Diff Mode -->
    <AudioWaveformPane
      v-if="audioWaveformMode"
      :left-path="leftPathIn"
      :right-path="rightPathIn"
      :refresh-nonce="audioRefreshNonce"
      @notify="(m, lv) => emit('notify', m, lv)"
      @status="(s) => emit('status', s)"
    />

    <!-- Video Frame-by-Frame Compare Workbench -->
    <VideoComparePane
      v-else-if="videoCompareMode"
      :left-path="leftPathIn"
      :right-path="rightPathIn"
      :refresh-nonce="videoRefreshNonce"
      @notify="(m, lv) => emit('notify', m, lv)"
      @status="(s) => emit('status', s)"
    />

    <template v-else>
    <!-- Metadata & Pixel Stats Bar -->
    <div v-if="result" class="pic-stats">
      <span class="stat-pill" :class="result.stats.identical ? 'green' : 'red'">
        {{
          result.stats.identical
            ? t('identicalPixels')
            : `${t('diffPixels')}: ${result.stats.mismatchedPixels.toLocaleString()} (${result.stats.mismatchPercent.toFixed(2)}%)`
        }}
      </span>
      <span
        v-if="effectiveSsim !== null || result.stats.identical"
        class="stat-pill mono"
        :class="ssimQualityTone(effectiveSsim)"
        data-testid="pic-ssim-badge"
        :title="tr('结构相似度指标 (SSIM)，越接近 1.0000 表示越相似', 'Structural Similarity Index (SSIM), closer to 1.0000 means higher similarity')"
      >
        SSIM: {{ formatSsimDisplay(effectiveSsim) }}
      </span>
      <span
        v-if="effectivePsnrDb !== null || result.stats.identical"
        class="stat-pill mono"
        :class="psnrQualityTone(effectivePsnrDb, result.stats.identical)"
        data-testid="pic-psnr-badge"
        :title="tr('峰值信噪比 (PSNR)，数值越高失真越小', 'Peak Signal-to-Noise Ratio (PSNR), higher dB indicates less distortion')"
      >
        PSNR: {{ formatPsnrDisplay(effectivePsnrDb, result.stats.identical) }}
      </span>
      <span class="stat-pill">
        {{ activePairSideALabel }}: {{ result.left.width }}×{{ result.left.height }} {{ result.left.format }} ({{ formatBytes(result.left.fileSize) }})
      </span>
      <span class="stat-pill">
        {{ activePairSideBLabel }}: {{ result.right.width }}×{{ result.right.height }} {{ result.right.format }} ({{ formatBytes(result.right.fileSize) }})
      </span>
      <span class="stat-pill amber">{{ t('maxDelta') }}: {{ result.stats.maxChannelDelta }}</span>
      <span
        v-if="(result.stats.ignoredReplacedPixels ?? 0) > 0"
        class="stat-pill purple"
        data-testid="pic-ignored-replaced-pixels"
      >
        {{ tr('已忽略替换像素', 'Ignored Replaced Pixels') }}: {{ result.stats.ignoredReplacedPixels!.toLocaleString() }}
      </span>

      <span
        v-if="bitDepthBadgeInfo"
        class="stat-pill mono"
        :class="bitDepthBadgeInfo.differs ? 'amber' : 'blue'"
        data-testid="pic-bitdepth-badge"
        :title="tr('图像通道位深度', 'Image color bit depth')"
      >
        {{ bitDepthBadgeInfo.label }}
      </span>
      <span
        v-if="iccProfileBadgeInfo"
        class="stat-pill mono"
        :class="iccProfileBadgeInfo.differs ? 'amber' : 'purple'"
        data-testid="pic-icc-badge"
        :title="iccProfileBadgeInfo.title"
      >
        {{ iccProfileBadgeInfo.label }}
      </span>

      <span
        v-if="hasExifRotation"
        class="stat-pill blue"
        data-testid="exif-rotated-badge"
        :title="`L:${leftExifOrientation} / R:${rightExifOrientation}`"
      >
        ↻ {{ t('picture.adv.exifRotated') }}
      </span>
      <button
        v-if="colorBlindMode !== 'none'"
        type="button"
        class="stat-pill purple pic-cb-pill"
        data-testid="pic-colorblind-badge"
        :title="tr('点击恢复正常视觉', 'Click to reset to Normal vision')"
        @click="colorBlindMode = 'none'; emitDefaultOptions()"
      >
        👁 {{ colorBlindBadgeLabel }} ×
      </button>

      <div
        v-if="hasMultipleFrames"
        class="pic-frame-controls"
        data-testid="picture-frame-controls"
      >
        <button
          type="button"
          class="btn xs"
          data-testid="btn-picture-prev-frame"
          :disabled="loading || activeFrameIndex <= 0"
          :aria-label="t('prevDiff')"
          @click="setFrameIndex(activeFrameIndex - 1)"
        >
          ‹
        </button>
        <span class="pic-frame-label mono" data-testid="picture-frame-label">
          {{ t('picture.adv.frameLabel', { current: activeFrameIndex + 1, total: maxFrames }) }}
        </span>
        <input
          type="range"
          class="pic-frame-slider"
          data-testid="picture-frame-slider"
          :min="0"
          :max="maxFrames - 1"
          :value="activeFrameIndex"
          :disabled="loading"
          :aria-label="t('picture.adv.frameLabel', { current: activeFrameIndex + 1, total: maxFrames })"
          @change="setFrameIndex(Number(($event.target as HTMLInputElement).value))"
        />
        <button
          type="button"
          class="btn xs"
          data-testid="btn-picture-next-frame"
          :disabled="loading || activeFrameIndex + 1 >= maxFrames"
          :aria-label="t('nextDiff')"
          @click="setFrameIndex(activeFrameIndex + 1)"
        >
          ›
        </button>
      </div>

      <button
        v-if="effectiveBbox"
        class="stat-pill blue pic-bbox-pill"
        :title="t('jumpToBboxTitle')"
        @click="zoomToBbox"
      >
        {{ t('bboxLabel') }}: ({{ effectiveBbox.x }}, {{ effectiveBbox.y }}) {{ effectiveBbox.width }}×{{ effectiveBbox.height }}
      </button>

      <label v-if="viewMode === 'swipe'" class="pic-ctrl" style="margin-left: auto">
        {{ t('swipePos') }}: <strong>{{ swipePercent }}%</strong>
        <input v-model.number="swipePercent" type="range" min="0" max="100" />
      </label>
      <label v-if="viewMode === 'blend'" class="pic-ctrl" style="margin-left: auto">
        {{ t('blendOpacity') }}: <strong>{{ blendOpacity }}%</strong>
        <input v-model.number="blendOpacity" type="range" min="0" max="100" />
      </label>
      <div v-if="viewMode === 'blink'" class="pic-ctrl" style="margin-left: auto">
        <button class="btn xs" @click="blinkPlaying = !blinkPlaying">
          {{ blinkPlaying ? t('picBlinkPause') : t('picBlinkPlay') }}
        </button>
        <button class="btn xs" @click="blinkSide = blinkSide === 'left' ? 'right' : 'left'">
          {{ blinkSide === 'left' ? 'A (L)' : 'B (R)' }} ⇄
        </button>
        <span>{{ blinkIntervalMs }} ms</span>
        <input v-model.number="blinkIntervalMs" type="range" min="150" max="1500" step="50" style="width: 84px" />
      </div>
      <div class="pic-offset-group">
        <span class="pic-offset-label">{{ t('picOffset') }}</span>
        <button class="btn xs" :title="'X -1'" @click="nudgeOffset(-1, 0)">←</button>
        <input v-model.number="offsetX" type="number" class="input mono pic-off-num" @change="runCompare()" />
        <button class="btn xs" :title="'X +1'" @click="nudgeOffset(1, 0)">→</button>
        <button class="btn xs" :title="'Y -1'" @click="nudgeOffset(0, -1)">↑</button>
        <input v-model.number="offsetY" type="number" class="input mono pic-off-num" @change="runCompare()" />
        <button class="btn xs" :title="'Y +1'" @click="nudgeOffset(0, 1)">↓</button>
        <button class="btn xs" :disabled="aligning" :title="t('picAutoAlignTitle')" @click="runAutoAlign">
          {{ aligning ? '…' : t('picAutoAlign') }}
        </button>
        <button v-if="offsetX !== 0 || offsetY !== 0" class="btn xs ghost" @click="resetOffset">0,0</button>
      </div>
    </div>

    <!-- ROI Crop Compare Bar -->
    <div v-if="result && roiModeOpen" class="pic-roi-bar" data-testid="pic-roi-bar">
      <strong class="pic-roi-title">⬚ {{ tr('ROI 局部裁剪对比', 'ROI Crop Compare') }}</strong>
      <button
        type="button"
        class="btn xs"
        :class="{ active: roiDragSelect }"
        :aria-pressed="roiDragSelect"
        data-testid="btn-pic-roi-drag"
        @click="toggleRoiDragSelect"
      >
        {{ tr('画布框选', 'Drag Select') }}
      </button>
      <div class="pic-roi-fields mono">
        <span class="pic-roi-side-lbl">{{ useRightRoi ? tr('左 ROI', 'Left ROI') : 'ROI' }}:</span>
        <label class="pic-roi-kv">X <input v-model.number="roiDraft.x" type="number" min="0" class="input mono pic-roi-num" data-testid="input-pic-roi-x" @keydown.enter="applyRoiCompare" /></label>
        <label class="pic-roi-kv">Y <input v-model.number="roiDraft.y" type="number" min="0" class="input mono pic-roi-num" data-testid="input-pic-roi-y" @keydown.enter="applyRoiCompare" /></label>
        <label class="pic-roi-kv">W <input v-model.number="roiDraft.width" type="number" min="1" class="input mono pic-roi-num" data-testid="input-pic-roi-w" @keydown.enter="applyRoiCompare" /></label>
        <label class="pic-roi-kv">H <input v-model.number="roiDraft.height" type="number" min="1" class="input mono pic-roi-num" data-testid="input-pic-roi-h" @keydown.enter="applyRoiCompare" /></label>
      </div>
      <label class="pic-ctrl">
        <input v-model="useRightRoi" type="checkbox" data-testid="chk-pic-right-roi" />
        {{ tr('独立右侧 ROI', 'Independent Right ROI') }}
      </label>
      <div v-if="useRightRoi" class="pic-roi-fields mono">
        <span class="pic-roi-side-lbl">{{ tr('右 ROI', 'Right ROI') }}:</span>
        <label class="pic-roi-kv">X <input v-model.number="rightRoiDraft.x" type="number" min="0" class="input mono pic-roi-num" data-testid="input-pic-right-roi-x" @keydown.enter="applyRoiCompare" /></label>
        <label class="pic-roi-kv">Y <input v-model.number="rightRoiDraft.y" type="number" min="0" class="input mono pic-roi-num" data-testid="input-pic-right-roi-y" @keydown.enter="applyRoiCompare" /></label>
        <label class="pic-roi-kv">W <input v-model.number="rightRoiDraft.width" type="number" min="1" class="input mono pic-roi-num" data-testid="input-pic-right-roi-w" @keydown.enter="applyRoiCompare" /></label>
        <label class="pic-roi-kv">H <input v-model.number="rightRoiDraft.height" type="number" min="1" class="input mono pic-roi-num" data-testid="input-pic-right-roi-h" @keydown.enter="applyRoiCompare" /></label>
      </div>
      <button type="button" class="btn xs primary" data-testid="btn-pic-roi-apply" @click="applyRoiCompare">
        {{ tr('应用 ROI', 'Apply ROI') }}
      </button>
      <button type="button" class="btn xs" data-testid="btn-pic-roi-reset" @click="resetRoiCompare">
        {{ tr('重置 ROI', 'Reset ROI') }}
      </button>
      <span v-if="appliedRoi" class="stat-pill blue mono" data-testid="pic-roi-active-pill">
        {{ tr('已生效', 'Active') }}: ({{ appliedRoi.x }}, {{ appliedRoi.y }}) {{ appliedRoi.width }}×{{ appliedRoi.height }}
        <template v-if="appliedRightRoi">
          | R: ({{ appliedRightRoi.x }}, {{ appliedRightRoi.y }}) {{ appliedRightRoi.width }}×{{ appliedRightRoi.height }}
        </template>
      </span>
    </div>

    <!-- Pixel Measurement Ruler Readout Bar -->
    <div v-if="result && (rulerEnabled || rulerMetrics)" class="pic-ruler-bar" data-testid="pic-ruler-readout">
      <strong class="pic-ruler-title">📏 {{ tr('像素测距标尺', 'Pixel Ruler') }}</strong>
      <template v-if="rulerMetrics">
        <span class="stat-pill mono">
          ({{ rulerMetrics.x1 }}, {{ rulerMetrics.y1 }}) → ({{ rulerMetrics.x2 }}, {{ rulerMetrics.y2 }})
        </span>
        <span class="stat-pill blue mono" data-testid="pic-ruler-dx">
          ΔX: {{ rulerMetrics.absDx }} px ({{ rulerMetrics.dx >= 0 ? '+' : '' }}{{ rulerMetrics.dx }})
        </span>
        <span class="stat-pill blue mono" data-testid="pic-ruler-dy">
          ΔY: {{ rulerMetrics.absDy }} px ({{ rulerMetrics.dy >= 0 ? '+' : '' }}{{ rulerMetrics.dy }})
        </span>
        <span class="stat-pill green mono" data-testid="pic-ruler-dist">
          {{ tr('距离', 'Dist') }}: {{ rulerMetrics.distance.toFixed(2) }} px
        </span>
        <span class="stat-pill purple mono" data-testid="pic-ruler-angle">
          {{ tr('角度', 'Angle') }}: {{ rulerMetrics.angleDeg.toFixed(1) }}°
        </span>
        <button type="button" class="btn xs ghost" data-testid="btn-pic-ruler-clear" @click="clearRuler">
          {{ tr('清除标尺', 'Clear') }}
        </button>
      </template>
      <span v-else class="insp-hint">
        {{
          rulerStart
            ? tr('已选起点，请点击第二个点完成测距', 'Start point set — click a second point to complete measurement')
            : tr('在画布上依次点击两点，测量 ΔX、ΔY、欧氏距离与角度', 'Click two points on the image to measure ΔX, ΔY, distance, and angle')
        }}
      </span>
    </div>

    <!-- Dual-Side Pixel Inspector Bar -->
    <div v-if="result" class="pic-inspector">
      <template v-if="activePixel">
        <span class="insp-coord mono">
          {{ t('inspectorCoord') }} ({{ activePixel.x }}, {{ activePixel.y }})
        </span>

        <span class="insp-side">
          <span class="insp-tag left">{{ threeWayMode ? activePairSideALabel : t('inspectorLeft') }}</span>
          <template v-if="activePixel.left">
            <span class="insp-swatch"><span :style="{ background: activePixel.left.css }" /></span>
            <span class="mono">{{ activePixel.left.a < 255 ? activePixel.left.hexAlpha : activePixel.left.hex }}</span>
            <span class="insp-rgba mono">
              rgba({{ activePixel.left.r }}, {{ activePixel.left.g }}, {{ activePixel.left.b }}, {{ activePixel.left.a }})
            </span>
          </template>
          <span v-else class="insp-muted">{{ t('inspectorOutOfBounds') }}</span>
        </span>

        <span class="insp-side">
          <span class="insp-tag right">{{ threeWayMode ? activePairSideBLabel : t('inspectorRight') }}</span>
          <template v-if="activePixel.right">
            <span class="insp-swatch"><span :style="{ background: activePixel.right.css }" /></span>
            <span class="mono">{{ activePixel.right.a < 255 ? activePixel.right.hexAlpha : activePixel.right.hex }}</span>
            <span class="insp-rgba mono">
              rgba({{ activePixel.right.r }}, {{ activePixel.right.g }}, {{ activePixel.right.b }}, {{ activePixel.right.a }})
            </span>
          </template>
          <span v-else class="insp-muted">{{ t('inspectorOutOfBounds') }}</span>
        </span>

        <span
          v-if="activePixel.diff"
          class="insp-side"
          :title="`rgba(${activePixel.diff.r}, ${activePixel.diff.g}, ${activePixel.diff.b}, ${activePixel.diff.a})`"
        >
          <span class="insp-tag diff">{{ t('inspectorDiff') }}</span>
          <span class="insp-swatch"><span :style="{ background: activePixel.diff.css }" /></span>
          <span class="mono">{{ activePixel.diff.a < 255 ? activePixel.diff.hexAlpha : activePixel.diff.hex }}</span>
          <span v-if="activePixel.pane === 'diff'" class="insp-rgba mono">
            rgba({{ activePixel.diff.r }}, {{ activePixel.diff.g }}, {{ activePixel.diff.b }}, {{ activePixel.diff.a }})
          </span>
        </span>

        <span
          class="stat-pill"
          :class="
            activePixel.status === 'equal'
              ? 'green'
              : activePixel.status === 'diff'
                ? 'red'
                : activePixel.status === 'overhang'
                  ? 'blue'
                  : ''
          "
        >
          <template v-if="activePixel.status === 'equal' || activePixel.status === 'diff'">
            {{ activePixel.status === 'diff' ? t('inspectorDiffTag') : t('inspectorEqual') }} · Δ{{ activePixel.maxDelta }}
            <span class="mono" style="opacity: 0.85">({{ activePixel.dr }},{{ activePixel.dg }},{{ activePixel.db }},{{ activePixel.da }})</span>
          </template>
          <template v-else-if="activePixel.status === 'overhang'">
            {{ t('inspectorOverhang') }}
          </template>
          <template v-else>
            {{ t('inspectorEmpty') }}
          </template>
        </span>

        <button
          v-if="pinnedPixel"
          class="btn sm ghost insp-pin-btn"
          :title="t('inspectorUnpin')"
          :aria-label="t('inspectorUnpin')"
          @click="pinnedPixel = null"
        >
          <Icon name="pin" :size="12" /> {{ t('inspectorPinned') }} ×
        </button>
      </template>
      <span v-else class="insp-hint">{{ t('inspectorHint') }}</span>
    </div>

    <!-- Collapsible Dual RGB / Luminance Histogram Overlay -->
    <div v-if="result && showHistogram" class="pic-hist-panel">
      <div class="pic-hist-card">
        <div class="pic-hist-head">
          <span class="side-pill left">{{ t('inspectorLeft') }}</span>
          <span v-if="leftHistogram" class="mono pic-hist-meta">
            {{ t('histogramMean') }} {{ leftHistogram.meanLuma.toFixed(1) }} · {{ t('histogramStd') }} {{ leftHistogram.stdLuma.toFixed(1) }}
          </span>
        </div>
        <svg v-if="leftHistogramSvg" class="pic-hist-svg" viewBox="0 0 256 64" preserveAspectRatio="none">
          <polygon :points="leftHistogramSvg.luma" class="hist-luma" />
          <polygon :points="leftHistogramSvg.r" class="hist-r" />
          <polygon :points="leftHistogramSvg.g" class="hist-g" />
          <polygon :points="leftHistogramSvg.b" class="hist-b" />
        </svg>
      </div>
      <div class="pic-hist-card">
        <div class="pic-hist-head">
          <span class="side-pill right">{{ t('inspectorRight') }}</span>
          <span v-if="rightHistogram" class="mono pic-hist-meta">
            {{ t('histogramMean') }} {{ rightHistogram.meanLuma.toFixed(1) }} · {{ t('histogramStd') }} {{ rightHistogram.stdLuma.toFixed(1) }}
          </span>
        </div>
        <svg v-if="rightHistogramSvg" class="pic-hist-svg" viewBox="0 0 256 64" preserveAspectRatio="none">
          <polygon :points="rightHistogramSvg.luma" class="hist-luma" />
          <polygon :points="rightHistogramSvg.r" class="hist-r" />
          <polygon :points="rightHistogramSvg.g" class="hist-g" />
          <polygon :points="rightHistogramSvg.b" class="hist-b" />
        </svg>
      </div>
    </div>

    <!-- Main Visual Canvas Stage -->
    <div v-if="result" class="pic-stage">
      <!-- 3-Way Synchronized Pan/Zoom Grid (Base | Left | Right) + Optional Diff Overlay / Diff Map Pane -->
      <div
        v-if="threeWayMode && (viewMode === 'diff' || viewMode === 'sideBySide')"
        class="pic-three-way-stage"
        :class="{ 'with-diff-row': threeWayShowDiffCard }"
      >
        <div class="pic-three-way-grid" data-testid="pic-three-way-grid">
          <!-- Column 1: Base -->
          <div
            class="pic-card"
            :class="{ focus: threeWayPair === 'baseLeft' || threeWayPair === 'baseRight' }"
          >
            <div class="pic-card-title">
              <span class="side-pill base pic-3w-pill">{{ tr('基准', 'Base') }}</span>
              <span v-if="threeWayBaseImg">{{ threeWayBaseImg.width }}×{{ threeWayBaseImg.height }} {{ threeWayBaseImg.format }}</span>
              <span v-else>{{ tr('未加载基准图片', 'Base image not selected') }}</span>
            </div>
            <div
              v-if="threeWayBaseImg"
              ref="vpBaseRef"
              class="pic-viewport"
              :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
              @wheel="onViewportWheel($event, 'base')"
              @pointerdown="onViewportPointerDown($event, 'base')"
              @pointermove="onViewportPointerMove($event, 'base')"
              @pointerup="onViewportPointerUp($event, 'base')"
              @pointercancel="onViewportPointerCancel"
              @pointerleave="onViewportPointerLeave"
            >
              <div class="pic-transform-stage" :style="stageTransformStyle">
                <img
                  :src="threeWayPair === 'baseLeft' || threeWayPair === 'baseRight' ? displayLeftUrl : threeWayBaseImg.dataUrl"
                  class="stage-img"
                  :class="{ pixelated: isPixelated }"
                  :style="{ width: `${threeWayBaseImg.width}px`, height: `${threeWayBaseImg.height}px`, filter: previewColorBlindFilter }"
                  draggable="false"
                  alt="Base"
                />
                <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                  <rect
                    v-if="showBbox && effectiveBbox && (threeWayPair === 'baseLeft' || threeWayPair === 'baseRight')"
                    class="bbox-rect"
                    :x="effectiveBbox.x"
                    :y="effectiveBbox.y"
                    :width="effectiveBbox.width"
                    :height="effectiveBbox.height"
                    vector-effect="non-scaling-stroke"
                  />
                  <rect
                    v-if="activeRoiDraftRect"
                    class="roi-draft-rect"
                    :x="activeRoiDraftRect.x"
                    :y="activeRoiDraftRect.y"
                    :width="activeRoiDraftRect.width"
                    :height="activeRoiDraftRect.height"
                    vector-effect="non-scaling-stroke"
                  />
                  <g v-if="rulerMetrics" class="ruler-overlay">
                    <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                    <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                    <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                    <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                    <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                    <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  </g>
                  <g v-if="activePixel" class="pixel-cursor">
                    <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                    <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                    <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                  </g>
                </svg>
              </div>
            </div>
            <div v-else class="pic-3w-empty-card">
              <div class="pic-3w-empty-hint">{{ tr('选择基准图片以启用基准↔左与基准↔右对比', 'Pick a Base image to enable Base↔Left & Base↔Right comparison') }}</div>
              <button type="button" class="btn sm primary" @click="browseSide('base')">
                {{ tr('选择基准图片', 'Choose Base Image') }}
              </button>
            </div>
          </div>

          <!-- Column 2: Left -->
          <div
            class="pic-card"
            :class="{ focus: threeWayPair === 'baseLeft' || threeWayPair === 'leftRight' }"
          >
            <div class="pic-card-title">
              <span class="side-pill left pic-3w-pill">{{ t('leftSide') }}</span>
              <span v-if="threeWayLeftImg">{{ threeWayLeftImg.width }}×{{ threeWayLeftImg.height }} {{ threeWayLeftImg.format }}</span>
              <span v-if="threeWayShowDiffOverlay && threeWayPair === 'baseLeft'" class="pic-3w-ov-tag">
                {{ tr('叠加 基准↔左 差异', 'Overlay: Base↔Left') }}
              </span>
            </div>
            <div
              v-if="threeWayLeftImg"
              ref="vpLeftRef"
              class="pic-viewport"
              :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
              @wheel="onViewportWheel($event, 'left')"
              @pointerdown="onViewportPointerDown($event, 'left')"
              @pointermove="onViewportPointerMove($event, 'left')"
              @pointerup="onViewportPointerUp($event, 'left')"
              @pointercancel="onViewportPointerCancel"
              @pointerleave="onViewportPointerLeave"
            >
              <div class="pic-transform-stage" :style="stageTransformStyle">
                <img
                  :src="threeWayPair === 'leftRight' ? displayLeftUrl : threeWayPair === 'baseLeft' ? displayRightUrl : threeWayLeftImg.dataUrl"
                  class="stage-img"
                  :class="{ pixelated: isPixelated }"
                  :style="{ width: `${threeWayLeftImg.width}px`, height: `${threeWayLeftImg.height}px`, filter: previewColorBlindFilter }"
                  draggable="false"
                  alt="Left"
                />
                <img
                  v-if="threeWayShowDiffOverlay && threeWayPair === 'baseLeft' && result.diffDataUrl"
                  :src="result.diffDataUrl"
                  class="stage-img pic-3w-diff-overlay"
                  :class="{ pixelated: isPixelated }"
                  :style="{
                    width: `${stageW}px`,
                    height: `${stageH}px`,
                    opacity: threeWayDiffOpacity / 100,
                  }"
                  draggable="false"
                  alt="Base-Left Diff Overlay"
                />
                <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                  <rect
                    v-if="showBbox && effectiveBbox && (threeWayPair === 'baseLeft' || threeWayPair === 'leftRight')"
                    class="bbox-rect"
                    :x="effectiveBbox.x"
                    :y="effectiveBbox.y"
                    :width="effectiveBbox.width"
                    :height="effectiveBbox.height"
                    vector-effect="non-scaling-stroke"
                  />
                  <rect
                    v-if="activeRoiDraftRect"
                    class="roi-draft-rect"
                    :x="activeRoiDraftRect.x"
                    :y="activeRoiDraftRect.y"
                    :width="activeRoiDraftRect.width"
                    :height="activeRoiDraftRect.height"
                    vector-effect="non-scaling-stroke"
                  />
                  <g v-if="rulerMetrics" class="ruler-overlay">
                    <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                    <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                    <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                    <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                    <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                    <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  </g>
                  <g v-if="activePixel" class="pixel-cursor">
                    <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                    <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                    <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                  </g>
                </svg>
              </div>
            </div>
            <div v-else class="pic-3w-empty-card">
              <button type="button" class="btn sm" @click="browseSide('left')">{{ t('pickLeftImage') }}</button>
            </div>
          </div>

          <!-- Column 3: Right -->
          <div
            class="pic-card"
            :class="{ focus: threeWayPair === 'baseRight' || threeWayPair === 'leftRight' }"
          >
            <div class="pic-card-title">
              <span class="side-pill right pic-3w-pill">{{ t('rightSide') }}</span>
              <span v-if="threeWayRightImg">{{ threeWayRightImg.width }}×{{ threeWayRightImg.height }} {{ threeWayRightImg.format }}</span>
              <span v-if="threeWayShowDiffOverlay && (threeWayPair === 'baseRight' || threeWayPair === 'leftRight')" class="pic-3w-ov-tag">
                {{ threeWayPair === 'baseRight' ? tr('叠加 基准↔右 差异', 'Overlay: Base↔Right') : tr('叠加 左↔右 差异', 'Overlay: Left↔Right') }}
              </span>
            </div>
            <div
              v-if="threeWayRightImg"
              ref="vpRightRef"
              class="pic-viewport"
              :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
              @wheel="onViewportWheel($event, 'right')"
              @pointerdown="onViewportPointerDown($event, 'right')"
              @pointermove="onViewportPointerMove($event, 'right')"
              @pointerup="onViewportPointerUp($event, 'right')"
              @pointercancel="onViewportPointerCancel"
              @pointerleave="onViewportPointerLeave"
            >
              <div class="pic-transform-stage" :style="stageTransformStyle">
                <img
                  :src="threeWayPair === 'leftRight' || threeWayPair === 'baseRight' ? displayRightUrl : threeWayRightImg.dataUrl"
                  class="stage-img"
                  :class="{ pixelated: isPixelated }"
                  :style="{ width: `${threeWayRightImg.width}px`, height: `${threeWayRightImg.height}px`, filter: previewColorBlindFilter }"
                  draggable="false"
                  alt="Right"
                />
                <img
                  v-if="threeWayShowDiffOverlay && (threeWayPair === 'baseRight' || threeWayPair === 'leftRight') && result.diffDataUrl"
                  :src="result.diffDataUrl"
                  class="stage-img pic-3w-diff-overlay"
                  :class="{ pixelated: isPixelated }"
                  :style="{
                    width: `${stageW}px`,
                    height: `${stageH}px`,
                    opacity: threeWayDiffOpacity / 100,
                  }"
                  draggable="false"
                  alt="Diff Overlay"
                />
                <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                  <rect
                    v-if="showBbox && effectiveBbox && (threeWayPair === 'baseRight' || threeWayPair === 'leftRight')"
                    class="bbox-rect"
                    :x="effectiveBbox.x"
                    :y="effectiveBbox.y"
                    :width="effectiveBbox.width"
                    :height="effectiveBbox.height"
                    vector-effect="non-scaling-stroke"
                  />
                  <rect
                    v-if="useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect"
                    class="roi-draft-rect"
                    :x="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.x"
                    :y="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.y"
                    :width="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.width"
                    :height="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.height"
                    vector-effect="non-scaling-stroke"
                  />
                  <g v-if="rulerMetrics" class="ruler-overlay">
                    <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                    <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                    <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                    <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                    <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                    <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  </g>
                  <g v-if="activePixel" class="pixel-cursor">
                    <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                    <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                    <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                  </g>
                </svg>
              </div>
            </div>
            <div v-else class="pic-3w-empty-card">
              <button type="button" class="btn sm" @click="browseSide('right')">{{ t('pickRightImage') }}</button>
            </div>
          </div>
        </div>

        <!-- Optional Dedicated Synchronized Diff Map Card for Active 3-Way Pair -->
        <div v-if="threeWayShowDiffCard" class="pic-card focus pic-three-way-diff-row">
          <div class="pic-card-title">
            {{ t('diffMapTitle') }} · {{ activePairLabel }}
          </div>
          <div
            ref="vpDiffRef"
            class="pic-viewport"
            :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
            @wheel="onViewportWheel($event, 'diff')"
            @pointerdown="onViewportPointerDown($event, 'diff')"
            @pointermove="onViewportPointerMove($event, 'diff')"
            @pointerup="onViewportPointerUp($event, 'diff')"
            @pointercancel="onViewportPointerCancel"
            @pointerleave="onViewportPointerLeave"
          >
            <div class="pic-transform-stage" :style="stageTransformStyle">
              <img
                :src="result.diffDataUrl"
                class="stage-img"
                :class="{ pixelated: isPixelated }"
                :style="{ width: `${stageW}px`, height: `${stageH}px` }"
                draggable="false"
                alt="Diff"
              />
              <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                <rect
                  v-if="showBbox && effectiveBbox"
                  class="bbox-rect"
                  :x="effectiveBbox.x"
                  :y="effectiveBbox.y"
                  :width="effectiveBbox.width"
                  :height="effectiveBbox.height"
                  vector-effect="non-scaling-stroke"
                />
                <rect
                  v-if="activeRoiDraftRect"
                  class="roi-draft-rect"
                  :x="activeRoiDraftRect.x"
                  :y="activeRoiDraftRect.y"
                  :width="activeRoiDraftRect.width"
                  :height="activeRoiDraftRect.height"
                  vector-effect="non-scaling-stroke"
                />
                <g v-if="rulerMetrics" class="ruler-overlay">
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                </g>
                <g v-if="activePixel" class="pixel-cursor">
                  <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                </g>
              </svg>
            </div>
          </div>
        </div>
      </div>

      <!-- Mode 1: Tolerance Pixel Diff + Side Previews -->
      <div v-else-if="viewMode === 'diff'" class="pic-triple">
        <div class="pic-card">
          <div class="pic-card-title">{{ t('leftOriginal') }} ({{ result.left.width }}×{{ result.left.height }})</div>
          <div
            ref="vpLeftRef"
            class="pic-viewport"
            :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
            @wheel="onViewportWheel($event, 'left')"
            @pointerdown="onViewportPointerDown($event, 'left')"
            @pointermove="onViewportPointerMove($event, 'left')"
            @pointerup="onViewportPointerUp($event, 'left')"
            @pointercancel="onViewportPointerCancel"
            @pointerleave="onViewportPointerLeave"
          >
            <div class="pic-transform-stage" :style="stageTransformStyle">
              <img
                :src="displayLeftUrl"
                class="stage-img"
                :class="{ pixelated: isPixelated }"
                :style="{ width: `${result.left.width}px`, height: `${result.left.height}px`, filter: previewColorBlindFilter }"
                draggable="false"
                alt="Left"
              />
              <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                <rect
                  v-if="showBbox && effectiveBbox"
                  class="bbox-rect"
                  :x="effectiveBbox.x"
                  :y="effectiveBbox.y"
                  :width="effectiveBbox.width"
                  :height="effectiveBbox.height"
                  vector-effect="non-scaling-stroke"
                />
                <rect
                  v-if="activeRoiDraftRect"
                  class="roi-draft-rect"
                  :x="activeRoiDraftRect.x"
                  :y="activeRoiDraftRect.y"
                  :width="activeRoiDraftRect.width"
                  :height="activeRoiDraftRect.height"
                  vector-effect="non-scaling-stroke"
                />
                <g v-if="rulerMetrics" class="ruler-overlay">
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                </g>
                <g v-if="activePixel" class="pixel-cursor">
                  <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                </g>
              </svg>
            </div>
          </div>
        </div>

        <div class="pic-card focus">
          <div class="pic-card-title">{{ t('diffMapTitle') }}</div>
          <div
            ref="vpDiffRef"
            class="pic-viewport"
            :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
            @wheel="onViewportWheel($event, 'diff')"
            @pointerdown="onViewportPointerDown($event, 'diff')"
            @pointermove="onViewportPointerMove($event, 'diff')"
            @pointerup="onViewportPointerUp($event, 'diff')"
            @pointercancel="onViewportPointerCancel"
            @pointerleave="onViewportPointerLeave"
          >
            <div class="pic-transform-stage" :style="stageTransformStyle">
              <img
                :src="result.diffDataUrl"
                class="stage-img"
                :class="{ pixelated: isPixelated }"
                :style="{ width: `${stageW}px`, height: `${stageH}px` }"
                draggable="false"
                alt="Diff"
              />
              <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                <rect
                  v-if="showBbox && effectiveBbox"
                  class="bbox-rect"
                  :x="effectiveBbox.x"
                  :y="effectiveBbox.y"
                  :width="effectiveBbox.width"
                  :height="effectiveBbox.height"
                  vector-effect="non-scaling-stroke"
                />
                <rect
                  v-if="activeRoiDraftRect"
                  class="roi-draft-rect"
                  :x="activeRoiDraftRect.x"
                  :y="activeRoiDraftRect.y"
                  :width="activeRoiDraftRect.width"
                  :height="activeRoiDraftRect.height"
                  vector-effect="non-scaling-stroke"
                />
                <g v-if="rulerMetrics" class="ruler-overlay">
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                </g>
                <g v-if="activePixel" class="pixel-cursor">
                  <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                </g>
              </svg>
            </div>
          </div>
        </div>

        <div class="pic-card">
          <div class="pic-card-title">{{ t('rightOriginal') }} ({{ result.right.width }}×{{ result.right.height }})</div>
          <div
            ref="vpRightRef"
            class="pic-viewport"
            :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
            @wheel="onViewportWheel($event, 'right')"
            @pointerdown="onViewportPointerDown($event, 'right')"
            @pointermove="onViewportPointerMove($event, 'right')"
            @pointerup="onViewportPointerUp($event, 'right')"
            @pointercancel="onViewportPointerCancel"
            @pointerleave="onViewportPointerLeave"
          >
            <div class="pic-transform-stage" :style="stageTransformStyle">
              <img
                :src="displayRightUrl"
                class="stage-img"
                :class="{ pixelated: isPixelated }"
                :style="{ width: `${result.right.width}px`, height: `${result.right.height}px`, filter: previewColorBlindFilter }"
                draggable="false"
                alt="Right"
              />
              <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                <rect
                  v-if="showBbox && effectiveBbox"
                  class="bbox-rect"
                  :x="effectiveBbox.x"
                  :y="effectiveBbox.y"
                  :width="effectiveBbox.width"
                  :height="effectiveBbox.height"
                  vector-effect="non-scaling-stroke"
                />
                <rect
                  v-if="useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect"
                  class="roi-draft-rect"
                  :x="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.x"
                  :y="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.y"
                  :width="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.width"
                  :height="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.height"
                  vector-effect="non-scaling-stroke"
                />
                <g v-if="rulerMetrics" class="ruler-overlay">
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                </g>
                <g v-if="activePixel" class="pixel-cursor">
                  <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                </g>
              </svg>
            </div>
          </div>
        </div>
      </div>

      <!-- Mode 2: Side-by-Side -->
      <div v-else-if="viewMode === 'sideBySide'" class="pic-dual">
        <div class="pic-card">
          <div class="pic-card-title">{{ t('leftSide') }} ({{ result.left.width }}×{{ result.left.height }})</div>
          <div
            ref="vpLeftRef"
            class="pic-viewport"
            :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
            @wheel="onViewportWheel($event, 'left')"
            @pointerdown="onViewportPointerDown($event, 'left')"
            @pointermove="onViewportPointerMove($event, 'left')"
            @pointerup="onViewportPointerUp($event, 'left')"
            @pointercancel="onViewportPointerCancel"
            @pointerleave="onViewportPointerLeave"
          >
            <div class="pic-transform-stage" :style="stageTransformStyle">
              <img
                :src="displayLeftUrl"
                class="stage-img"
                :class="{ pixelated: isPixelated }"
                :style="{ width: `${result.left.width}px`, height: `${result.left.height}px`, filter: previewColorBlindFilter }"
                draggable="false"
                alt="Left"
              />
              <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                <rect
                  v-if="showBbox && effectiveBbox"
                  class="bbox-rect"
                  :x="effectiveBbox.x"
                  :y="effectiveBbox.y"
                  :width="effectiveBbox.width"
                  :height="effectiveBbox.height"
                  vector-effect="non-scaling-stroke"
                />
                <rect
                  v-if="activeRoiDraftRect"
                  class="roi-draft-rect"
                  :x="activeRoiDraftRect.x"
                  :y="activeRoiDraftRect.y"
                  :width="activeRoiDraftRect.width"
                  :height="activeRoiDraftRect.height"
                  vector-effect="non-scaling-stroke"
                />
                <g v-if="rulerMetrics" class="ruler-overlay">
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                </g>
                <g v-if="activePixel" class="pixel-cursor">
                  <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                </g>
              </svg>
            </div>
          </div>
        </div>

        <div class="pic-card">
          <div class="pic-card-title">{{ t('rightSide') }} ({{ result.right.width }}×{{ result.right.height }})</div>
          <div
            ref="vpRightRef"
            class="pic-viewport"
            :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
            @wheel="onViewportWheel($event, 'right')"
            @pointerdown="onViewportPointerDown($event, 'right')"
            @pointermove="onViewportPointerMove($event, 'right')"
            @pointerup="onViewportPointerUp($event, 'right')"
            @pointercancel="onViewportPointerCancel"
            @pointerleave="onViewportPointerLeave"
          >
            <div class="pic-transform-stage" :style="stageTransformStyle">
              <img
                :src="displayRightUrl"
                class="stage-img"
                :class="{ pixelated: isPixelated }"
                :style="{ width: `${result.right.width}px`, height: `${result.right.height}px`, filter: previewColorBlindFilter }"
                draggable="false"
                alt="Right"
              />
              <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                <rect
                  v-if="showBbox && effectiveBbox"
                  class="bbox-rect"
                  :x="effectiveBbox.x"
                  :y="effectiveBbox.y"
                  :width="effectiveBbox.width"
                  :height="effectiveBbox.height"
                  vector-effect="non-scaling-stroke"
                />
                <rect
                  v-if="useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect"
                  class="roi-draft-rect"
                  :x="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.x"
                  :y="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.y"
                  :width="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.width"
                  :height="(useRightRoi ? activeRightRoiDraftRect : activeRoiDraftRect)!.height"
                  vector-effect="non-scaling-stroke"
                />
                <g v-if="rulerMetrics" class="ruler-overlay">
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                </g>
                <g v-if="activePixel" class="pixel-cursor">
                  <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                </g>
              </svg>
            </div>
          </div>
        </div>
      </div>

      <!-- Mode 3: Swipe Curtain (strict top-left 1:1 natural pixel alignment) -->
      <div v-else-if="viewMode === 'swipe'" class="pic-single">
        <div class="pic-card">
          <div class="pic-card-title">{{ t('swipeTitle') }}</div>
          <div
            ref="vpOverlayRef"
            class="pic-viewport"
            :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
            @wheel="onViewportWheel($event, 'swipe')"
            @pointerdown="onViewportPointerDown($event, 'swipe')"
            @pointermove="onViewportPointerMove($event, 'swipe')"
            @pointerup="onViewportPointerUp($event, 'swipe')"
            @pointercancel="onViewportPointerCancel"
            @pointerleave="onViewportPointerLeave"
          >
            <div class="pic-transform-stage" :style="stageTransformStyle">
              <div class="swipe-clip-layer" :style="{ clipPath: `inset(0 0 0 ${swipePercent}%)` }">
                <img
                  :src="displayRightUrl"
                  class="stage-img"
                  :class="{ pixelated: isPixelated }"
                  :style="{ width: `${result.right.width}px`, height: `${result.right.height}px`, filter: previewColorBlindFilter }"
                  draggable="false"
                  alt="Right"
                />
              </div>
              <div class="swipe-clip-layer" :style="{ clipPath: `inset(0 ${100 - swipePercent}% 0 0)` }">
                <img
                  :src="displayLeftUrl"
                  class="stage-img"
                  :class="{ pixelated: isPixelated }"
                  :style="{ width: `${result.left.width}px`, height: `${result.left.height}px`, filter: previewColorBlindFilter }"
                  draggable="false"
                  alt="Left"
                />
              </div>
              <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                <rect
                  v-if="showBbox && effectiveBbox"
                  class="bbox-rect"
                  :x="effectiveBbox.x"
                  :y="effectiveBbox.y"
                  :width="effectiveBbox.width"
                  :height="effectiveBbox.height"
                  vector-effect="non-scaling-stroke"
                />
                <rect
                  v-if="activeRoiDraftRect"
                  class="roi-draft-rect"
                  :x="activeRoiDraftRect.x"
                  :y="activeRoiDraftRect.y"
                  :width="activeRoiDraftRect.width"
                  :height="activeRoiDraftRect.height"
                  vector-effect="non-scaling-stroke"
                />
                <g v-if="rulerMetrics" class="ruler-overlay">
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                </g>
                <line
                  :x1="(stageW * swipePercent) / 100"
                  y1="0"
                  :x2="(stageW * swipePercent) / 100"
                  :y2="stageH"
                  class="swipe-svg-line"
                  vector-effect="non-scaling-stroke"
                />
                <g v-if="activePixel" class="pixel-cursor">
                  <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                </g>
              </svg>
              <div
                class="swipe-hit-handle"
                :style="{ left: `${swipePercent}%`, width: `${Math.max(12 / scale, 2)}px` }"
                @pointerdown="onSwipeHandlePointerDown"
                @pointermove="onSwipeHandlePointerMove"
                @pointerup="onSwipeHandlePointerUp"
                @pointercancel="onSwipeHandlePointerUp"
              />
            </div>
          </div>
        </div>
      </div>

      <!-- Mode 4: Onion Skin Blend (strict top-left 1:1 natural pixel alignment) -->
      <div v-else-if="viewMode === 'blend'" class="pic-single">
        <div class="pic-card">
          <div class="pic-card-title">{{ t('blendTitle') }}</div>
          <div
            ref="vpOverlayRef"
            class="pic-viewport"
            :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
            @wheel="onViewportWheel($event, 'blend')"
            @pointerdown="onViewportPointerDown($event, 'blend')"
            @pointermove="onViewportPointerMove($event, 'blend')"
            @pointerup="onViewportPointerUp($event, 'blend')"
            @pointercancel="onViewportPointerCancel"
            @pointerleave="onViewportPointerLeave"
          >
            <div class="pic-transform-stage" :style="stageTransformStyle">
              <img
                :src="displayLeftUrl"
                class="stage-img"
                :class="{ pixelated: isPixelated }"
                :style="{ width: `${result.left.width}px`, height: `${result.left.height}px`, filter: previewColorBlindFilter }"
                draggable="false"
                alt="Left"
              />
              <img
                :src="displayRightUrl"
                class="stage-img"
                :class="{ pixelated: isPixelated }"
                :style="{
                  width: `${result.right.width}px`,
                  height: `${result.right.height}px`,
                  opacity: blendOpacity / 100,
                  transform: offsetX || offsetY ? `translate(${offsetX}px, ${offsetY}px)` : undefined,
                  filter: previewColorBlindFilter,
                }"
                draggable="false"
                alt="Right"
              />
              <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                <defs v-if="showGridOverlay && visibleGridBounds">
                  <pattern :id="gridPatternId" width="1" height="1" patternUnits="userSpaceOnUse">
                    <path d="M 1 0 L 0 0 0 1" fill="none" stroke="rgba(128,128,128,0.45)" stroke-width="0.06" />
                  </pattern>
                </defs>
                <rect
                  v-if="showGridOverlay && visibleGridBounds"
                  :x="visibleGridBounds.x"
                  :y="visibleGridBounds.y"
                  :width="visibleGridBounds.width"
                  :height="visibleGridBounds.height"
                  :fill="`url(#${gridPatternId})`"
                />
                <rect
                  v-if="showBbox && effectiveBbox"
                  class="bbox-rect"
                  :x="effectiveBbox.x"
                  :y="effectiveBbox.y"
                  :width="effectiveBbox.width"
                  :height="effectiveBbox.height"
                  vector-effect="non-scaling-stroke"
                />
                <rect
                  v-if="activeRoiDraftRect"
                  class="roi-draft-rect"
                  :x="activeRoiDraftRect.x"
                  :y="activeRoiDraftRect.y"
                  :width="activeRoiDraftRect.width"
                  :height="activeRoiDraftRect.height"
                  vector-effect="non-scaling-stroke"
                />
                <g v-if="rulerMetrics" class="ruler-overlay">
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                </g>
                <g v-if="activePixel" class="pixel-cursor">
                  <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                </g>
              </svg>
            </div>
          </div>
        </div>
      </div>

      <!-- Mode 5: Flicker / Blink A↔B Toggle -->
      <div v-else class="pic-single">
        <div class="pic-card focus">
          <div class="pic-card-title">
            {{ t('modeBlink') }} ·
            <strong :style="{ color: blinkSide === 'left' ? 'var(--diff-blue)' : 'var(--diff-green)' }">
              {{ blinkSide === 'left' ? t('leftSide') : t('rightSide') }}
            </strong>
            ({{ blinkIntervalMs }} ms)
          </div>
          <div
            ref="vpOverlayRef"
            class="pic-viewport"
            :class="{ panning: isPanning, crosshair: rulerEnabled || (roiModeOpen && roiDragSelect) }"
            @wheel="onViewportWheel($event, 'blend')"
            @pointerdown="onViewportPointerDown($event, 'blend')"
            @pointermove="onViewportPointerMove($event, 'blend')"
            @pointerup="onViewportPointerUp($event, 'blend')"
            @pointercancel="onViewportPointerCancel"
            @pointerleave="onViewportPointerLeave"
          >
            <div class="pic-transform-stage" :style="stageTransformStyle">
              <img
                v-show="blinkSide === 'left'"
                :src="displayLeftUrl"
                class="stage-img"
                :class="{ pixelated: isPixelated }"
                :style="{ width: `${result.left.width}px`, height: `${result.left.height}px`, filter: previewColorBlindFilter }"
                draggable="false"
                alt="Left"
              />
              <img
                v-show="blinkSide === 'right'"
                :src="displayRightUrl"
                class="stage-img"
                :class="{ pixelated: isPixelated }"
                :style="{
                  width: `${result.right.width}px`,
                  height: `${result.right.height}px`,
                  transform: offsetX || offsetY ? `translate(${offsetX}px, ${offsetY}px)` : undefined,
                  filter: previewColorBlindFilter,
                }"
                draggable="false"
                alt="Right"
              />
              <svg class="stage-overlay-svg" :viewBox="`0 0 ${stageW} ${stageH}`" :width="stageW" :height="stageH">
                <defs v-if="showGridOverlay && visibleGridBounds">
                  <pattern :id="gridBlinkPatternId" width="1" height="1" patternUnits="userSpaceOnUse">
                    <path d="M 1 0 L 0 0 0 1" fill="none" stroke="rgba(128,128,128,0.45)" stroke-width="0.06" />
                  </pattern>
                </defs>
                <rect
                  v-if="showGridOverlay && visibleGridBounds"
                  :x="visibleGridBounds.x"
                  :y="visibleGridBounds.y"
                  :width="visibleGridBounds.width"
                  :height="visibleGridBounds.height"
                  :fill="`url(#${gridBlinkPatternId})`"
                />
                <rect
                  v-if="showBbox && effectiveBbox"
                  class="bbox-rect"
                  :x="effectiveBbox.x"
                  :y="effectiveBbox.y"
                  :width="effectiveBbox.width"
                  :height="effectiveBbox.height"
                  vector-effect="non-scaling-stroke"
                />
                <rect
                  v-if="activeRoiDraftRect"
                  class="roi-draft-rect"
                  :x="activeRoiDraftRect.x"
                  :y="activeRoiDraftRect.y"
                  :width="activeRoiDraftRect.width"
                  :height="activeRoiDraftRect.height"
                  vector-effect="non-scaling-stroke"
                />
                <g v-if="rulerMetrics" class="ruler-overlay">
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y1 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x2 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-leg" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line-halo" vector-effect="non-scaling-stroke" />
                  <line :x1="rulerMetrics.x1 + 0.5" :y1="rulerMetrics.y1 + 0.5" :x2="rulerMetrics.x2 + 0.5" :y2="rulerMetrics.y2 + 0.5" class="ruler-line" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x1 + 0.5" :cy="rulerMetrics.y1 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                  <circle :cx="rulerMetrics.x2 + 0.5" :cy="rulerMetrics.y2 + 0.5" :r="Math.max(1.5, 4 / scale)" class="ruler-pt" vector-effect="non-scaling-stroke" />
                </g>
                <g v-if="activePixel" class="pixel-cursor">
                  <line :x1="activePixel.x + 0.5" y1="0" :x2="activePixel.x + 0.5" :y2="stageH" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <line x1="0" :y1="activePixel.y + 0.5" :x2="stageW" :y2="activePixel.y + 0.5" class="cursor-axis" vector-effect="non-scaling-stroke" />
                  <rect :x="activePixel.x" :y="activePixel.y" width="1" height="1" class="cursor-cell" vector-effect="non-scaling-stroke" />
                </g>
              </svg>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- Collapsible Metadata & EXIF Summary Compare Panel -->
    <div v-if="result && showMetadata" class="pic-meta-drawer">
      <div class="pic-meta-header">
        <strong>{{ t('metadataTitle') }}</strong>
        <span
          v-if="metaCompare"
          class="stat-pill"
          :class="metaCompare.differingRows > 0 ? 'amber' : 'green'"
        >
          {{ metaCompare.differingRows }} {{ t('metadataDiffSummary') }} / {{ t('metadataTotal') }} {{ metaCompare.rows.length }} {{ t('metadataRowsUnit') }}
        </span>
        <span v-if="metaSource === 'fallback'" class="pic-meta-note">
          {{ t('metadataFallbackNote') }}
        </span>
        <div style="flex: 1" />
        <label class="pic-ctrl">
          <input :checked="onlyDiffMeta" type="checkbox" @change="toggleOnlyDiffMeta" />
          {{ t('metadataOnlyDiff') }}
        </label>
        <button
          class="btn sm ghost"
          :title="t('closePanel')"
          :aria-label="t('closePanel')"
          @click="toggleMetadata"
        >
          <Icon name="close" :size="13" />
        </button>
      </div>

      <div class="pic-meta-table-wrap">
        <table v-if="metaCompare && displayedMetaRows.length > 0" class="pic-meta-table">
          <thead>
            <tr>
              <th style="width: 24%">{{ t('metadataProp') }}</th>
              <th style="width: 10%">{{ t('metadataGroup') }}</th>
              <th style="width: 33%">{{ t('leftSide') }}</th>
              <th style="width: 33%">{{ t('rightSide') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="row in displayedMetaRows"
              :key="row.key"
              :class="{ 'meta-row-diff': row.differs }"
            >
              <td class="meta-key" :title="row.key">{{ formatMetaRowLabel(row) }}</td>
              <td>
                <span class="meta-group-pill" :class="row.group === 'exif' ? 'exif' : 'basic'">
                  {{ row.group === 'exif' ? t('metadataExif') : t('metadataBasic') }}
                </span>
              </td>
              <td class="mono meta-val" :class="{ missing: row.left === null }" :title="row.left ?? ''">
                {{ formatMetaCellValue(row, row.left) }}
              </td>
              <td class="mono meta-val" :class="{ missing: row.right === null }" :title="row.right ?? ''">
                {{ formatMetaCellValue(row, row.right) }}
              </td>
            </tr>
          </tbody>
        </table>
        <div v-else class="pic-meta-empty">
          {{ metaCompare ? t('metadataAllEqual') : t('metadataNone') }}
        </div>
      </div>
    </div>

    <div v-else-if="!result" class="empty-state">
      <Icon name="pictureCompare" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('pictureCompare') }}</div>
      <div>{{ t('emptyHint') }}</div>
    </div>
    <!-- Floating Synchronized Dual-Side 8x/16x Cursor Pixel Loupe (B14) -->
    <div
      v-if="result && loupeEnabled && hoverPixel && loupeCursor"
      class="pic-loupe-floating"
      data-testid="pic-pixel-loupe"
      :style="loupeStyle"
    >
      <div class="pic-loupe-head">
        <span class="mono">({{ hoverPixel.x }}, {{ hoverPixel.y }})</span>
        <span class="stat-pill blue">{{ loupeZoom }}x</span>
        <span
          v-if="hoverPixel.maxDelta != null"
          class="stat-pill"
          :class="hoverPixel.status === 'diff' ? 'red' : 'green'"
          style="margin-left: auto"
        >
          Δ{{ hoverPixel.maxDelta }}
          <template v-if="hoverPixel.dr != null">
            ({{ hoverPixel.dr }},{{ hoverPixel.dg }},{{ hoverPixel.db }},{{ hoverPixel.da }})
          </template>
        </span>
      </div>
      <div class="pic-loupe-canvases">
        <div class="pic-loupe-pane">
          <div class="pic-loupe-pane-title">{{ t('leftSide') }}</div>
          <canvas ref="loupeLeftCanvasRef" class="pic-loupe-canvas" />
          <div class="pic-loupe-meta mono">
            <template v-if="hoverPixel.left">
              <span class="insp-swatch"><span :style="{ background: hoverPixel.left.css }" /></span>
              <span>{{ hoverPixel.left.hex }}</span>
              <span class="pic-loupe-rgba">{{ hoverPixel.left.r }},{{ hoverPixel.left.g }},{{ hoverPixel.left.b }},{{ hoverPixel.left.a }}</span>
            </template>
            <span v-else>—</span>
          </div>
        </div>
        <div class="pic-loupe-pane">
          <div class="pic-loupe-pane-title">{{ t('rightSide') }}</div>
          <canvas ref="loupeRightCanvasRef" class="pic-loupe-canvas" />
          <div class="pic-loupe-meta mono">
            <template v-if="hoverPixel.right">
              <span class="insp-swatch"><span :style="{ background: hoverPixel.right.css }" /></span>
              <span>{{ hoverPixel.right.hex }}</span>
              <span class="pic-loupe-rgba">{{ hoverPixel.right.r }},{{ hoverPixel.right.g }},{{ hoverPixel.right.b }},{{ hoverPixel.right.a }}</span>
            </template>
            <span v-else>—</span>
          </div>
        </div>
      </div>
    </div>
    </template>

    <!-- 3-Way Composite Export Modal -->
    <div
      v-if="showComposeModal"
      class="pic-compose-overlay"
      role="dialog"
      aria-modal="true"
      :aria-labelledby="composeModalTitleId"
      data-testid="pic-3way-compose-modal"
      @click.self="showComposeModal = false"
    >
      <div class="pic-compose-card modal-card">
        <div class="pic-compose-head">
          <Icon name="export" :size="14" />
          <strong :id="composeModalTitleId">{{ tr('三路图像合成导出', '3-Way Composite Image Export') }}</strong>
          <div style="flex: 1" />
          <button type="button" class="btn xs ghost" :aria-label="t('close')" @click="showComposeModal = false">×</button>
        </div>
        <div class="pic-compose-body">
          <div class="pic-compose-row">
            <label class="pic-compose-lbl" :for="`${composeModalTitleId}-def`">
              {{ tr('默认底层来源', 'Default Base Source') }}:
            </label>
            <select
              :id="`${composeModalTitleId}-def`"
              v-model="composeDefaultSource"
              class="select"
              data-testid="select-pic-compose-default"
            >
              <option value="base">{{ tr('基准图片 (Base)', 'Base') }}</option>
              <option value="left">{{ tr('左侧图片 (Left)', 'Left') }}</option>
              <option value="right">{{ tr('右侧图片 (Right)', 'Right') }}</option>
            </select>
          </div>

          <div class="pic-compose-section-head">
            <strong>{{ tr('可选区域覆盖规则', 'Optional Override Regions') }}</strong>
            <div class="pic-compose-quick">
              <button
                v-if="effectiveBbox"
                type="button"
                class="btn xs"
                @click="addComposeRegionFromBbox('left')"
              >
                + {{ tr('差异框(左)', 'Diff BBox (L)') }}
              </button>
              <button
                v-if="effectiveBbox"
                type="button"
                class="btn xs"
                @click="addComposeRegionFromBbox('right')"
              >
                + {{ tr('差异框(右)', 'Diff BBox (R)') }}
              </button>
              <button
                v-if="appliedRoi || (roiDraft.width > 0 && roiDraft.height > 0)"
                type="button"
                class="btn xs"
                @click="addComposeRegionFromRoi('right')"
              >
                + {{ tr('当前 ROI', 'Current ROI') }}
              </button>
            </div>
          </div>

          <div class="pic-compose-add-form mono">
            <label class="pic-roi-kv">X <input v-model.number="composeNewRegion.x" type="number" min="0" class="input mono pic-roi-num" /></label>
            <label class="pic-roi-kv">Y <input v-model.number="composeNewRegion.y" type="number" min="0" class="input mono pic-roi-num" /></label>
            <label class="pic-roi-kv">W <input v-model.number="composeNewRegion.width" type="number" min="1" class="input mono pic-roi-num" /></label>
            <label class="pic-roi-kv">H <input v-model.number="composeNewRegion.height" type="number" min="1" class="input mono pic-roi-num" /></label>
            <select v-model="composeNewRegion.source" class="select sm-select">
              <option value="base">base</option>
              <option value="left">left</option>
              <option value="right">right</option>
            </select>
            <button
              type="button"
              class="btn xs primary"
              data-testid="btn-pic-compose-add-region"
              @click="addComposeRegion"
            >
              + {{ tr('添加区域', 'Add Region') }}
            </button>
          </div>

          <div v-if="composeRegions.length === 0" class="pic-compose-empty">
            {{ tr('未添加覆盖区域，将按所选默认底层整图导出', 'No override regions — full image will export from the default source') }}
          </div>
          <div v-else class="pic-compose-list">
            <div v-for="(reg, idx) in composeRegions" :key="`creg-${idx}`" class="pic-compose-item mono">
              <span class="stat-pill blue">#{{ idx + 1 }}</span>
              <span>({{ reg.x }}, {{ reg.y }}) {{ reg.width }}×{{ reg.height }}</span>
              <span class="stat-pill purple">{{ reg.source }}</span>
              <button
                type="button"
                class="btn xs ghost"
                style="margin-inline-start: auto"
                :aria-label="tr('移除区域', 'Remove region')"
                @click="removeComposeRegion(idx)"
              >
                ×
              </button>
            </div>
          </div>
        </div>
        <div class="pic-compose-foot">
          <button type="button" class="btn sm" @click="showComposeModal = false">
            {{ tr('取消', 'Cancel') }}
          </button>
          <button
            type="button"
            class="btn sm primary"
            data-testid="btn-pic-compose-submit"
            :disabled="composeExporting"
            @click="submitThreeWayCompositeExport"
          >
            <Icon name="export" :size="12" />
            {{ composeExporting ? tr('导出中…', 'Exporting…') : tr('选择路径并合成导出', 'Export Composite PNG') }}
          </button>
        </div>
      </div>
    </div>

    <SessionContextMenu
      :menu="sessionCtxMenu"
      :left-path="leftPathIn"
      :right-path="rightPathIn"
      :can-swap="true"
      :can-open-hex="true"
      @close="sessionCtxMenu = null"
      @swap="swapSides"
      @open-tab="(kind, l, r) => emit('open-tab', kind as 'hexCompare', l, r)"
      @notify="(m, lv) => emit('notify', m, lv)"
    />
  </div>
</template>

<style scoped>
.pic-ctrl {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--text-primary);
}

.pic-zoom-group {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}

.pic-offset-group {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 11.5px;
  color: var(--text-secondary);
}

.pic-offset-label {
  font-weight: 600;
}

.pic-off-num {
  width: 48px;
  height: 22px;
  padding: 0 4px;
  font-size: 11px;
  text-align: center;
}

.pic-zoom-indicator {
  min-width: 44px;
  text-align: center;
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-primary);
  padding: 0 4px;
}

.meta-count-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 16px;
  height: 15px;
  padding: 0 4px;
  margin-left: 3px;
  border-radius: 8px;
  font-size: 11px;
  font-weight: 700;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}

.pic-stats {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}

.pic-bbox-pill {
  border: none;
  cursor: pointer;
  font-family: var(--font-mono);
}

.pic-bbox-pill:hover {
  filter: brightness(0.95);
}

.pic-frame-controls {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 6px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
}

.pic-frame-label {
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-primary);
  white-space: nowrap;
}

.pic-frame-slider {
  width: 84px;
}

.pic-inspector {
  display: flex;
  align-items: center;
  gap: 12px;
  min-height: 28px;
  padding: 3px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  color: var(--text-primary);
  flex-wrap: wrap;
}

.insp-hint {
  color: var(--text-muted);
}

.insp-coord {
  font-weight: 600;
  color: var(--accent);
}

.insp-side {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}

.insp-tag {
  display: inline-block;
  padding: 0 5px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 700;
  background: var(--bg-elevated);
  color: var(--text-secondary);
}

.insp-tag.left {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}

.insp-tag.right {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}

.insp-tag.diff {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}

.insp-swatch {
  position: relative;
  display: inline-block;
  width: 14px;
  height: 14px;
  border-radius: 3px;
  border: 1px solid var(--border-strong);
  overflow: hidden;
  background-image:
    linear-gradient(45deg, rgba(128, 128, 128, 0.25) 25%, transparent 25%),
    linear-gradient(-45deg, rgba(128, 128, 128, 0.25) 25%, transparent 25%),
    linear-gradient(45deg, transparent 75%, rgba(128, 128, 128, 0.25) 75%),
    linear-gradient(-45deg, transparent 75%, rgba(128, 128, 128, 0.25) 75%);
  background-size: 8px 8px;
  background-position: 0 0, 0 4px, 4px -4px, -4px 0;
}

.insp-swatch > span {
  position: absolute;
  inset: 0;
}

.insp-rgba {
  color: var(--text-secondary);
}

.insp-muted {
  color: var(--text-muted);
  font-style: italic;
}

.insp-pin-btn {
  margin-left: auto;
  color: var(--accent);
}

.pic-stage {
  flex: 1;
  min-height: 0;
  overflow: hidden;
  padding: 10px;
  background: var(--bg-panel);
  display: flex;
  flex-direction: column;
}

.pic-triple {
  display: grid;
  grid-template-columns: 1fr 1.25fr 1fr;
  gap: 10px;
  flex: 1;
  min-height: 0;
}

.pic-dual {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
  flex: 1;
  min-height: 0;
}

.pic-single {
  display: flex;
  flex: 1;
  min-height: 0;
}

.pic-single > .pic-card {
  flex: 1;
}

.pic-card {
  border: 1px solid var(--border);
  border-radius: 7px;
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  min-height: 180px;
  min-width: 0;
}

.pic-card.focus {
  border-color: var(--accent);
}

.pic-card-title {
  padding: 5px 10px;
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-primary);
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.pic-viewport {
  position: relative;
  flex: 1;
  min-height: 0;
  overflow: hidden;
  user-select: none;
  touch-action: none;
  cursor: grab;
  background-color: var(--bg-panel);
  background-image:
    linear-gradient(45deg, rgba(128, 128, 128, 0.12) 25%, transparent 25%),
    linear-gradient(-45deg, rgba(128, 128, 128, 0.12) 25%, transparent 25%),
    linear-gradient(45deg, transparent 75%, rgba(128, 128, 128, 0.12) 75%),
    linear-gradient(-45deg, transparent 75%, rgba(128, 128, 128, 0.12) 75%);
  background-size: 16px 16px;
  background-position: 0 0, 0 8px, 8px -8px, -8px 0;
}

.pic-viewport.panning {
  cursor: grabbing;
}

.pic-transform-stage {
  position: absolute;
  left: 50%;
  top: 50%;
  transform-origin: 0 0;
  will-change: transform;
  outline: 1px solid var(--border-strong);
  box-shadow: 0 4px 18px rgba(15, 23, 42, 0.22);
}

.stage-img {
  position: absolute;
  left: 0;
  top: 0;
  display: block;
  max-width: none;
  max-height: none;
  pointer-events: none;
  image-rendering: auto;
}

.stage-img.pixelated {
  image-rendering: pixelated;
}

.swipe-clip-layer {
  position: absolute;
  inset: 0;
  pointer-events: none;
}

.stage-overlay-svg {
  position: absolute;
  left: 0;
  top: 0;
  pointer-events: none;
  overflow: visible;
}

.bbox-rect {
  fill: rgba(239, 68, 68, 0.08);
  stroke: var(--diff-red);
  stroke-width: 2;
  stroke-dasharray: 6 3;
}

.swipe-svg-line {
  stroke: var(--accent);
  stroke-width: 2;
}

.swipe-hit-handle {
  position: absolute;
  top: 0;
  bottom: 0;
  transform: translateX(-50%);
  cursor: ew-resize;
  z-index: 3;
}

.cursor-axis {
  stroke: var(--accent);
  stroke-width: 1;
  stroke-opacity: 0.45;
  stroke-dasharray: 3 3;
}

.cursor-cell {
  fill: none;
  stroke: var(--accent);
  stroke-width: 1.5;
}

/* Metadata & EXIF Drawer */
.pic-meta-drawer {
  display: flex;
  flex-direction: column;
  height: 220px;
  min-height: 120px;
  max-height: 42%;
  border-top: 1px solid var(--border-strong);
  background: var(--bg-surface);
}

.pic-meta-header {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  color: var(--text-primary);
}

.pic-meta-note {
  font-size: 11px;
  color: var(--text-muted);
}

.pic-meta-table-wrap {
  flex: 1;
  min-height: 0;
  overflow: auto;
  background: var(--bg-panel);
}

.pic-meta-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
  table-layout: fixed;
}

.pic-meta-table th {
  position: sticky;
  top: 0;
  z-index: 1;
  text-align: left;
  padding: 5px 10px;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
}

.pic-meta-table td {
  padding: 4px 10px;
  border-bottom: 1px solid var(--border-subtle);
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.pic-meta-table tr.meta-row-diff {
  background: var(--diff-amber-bg);
}

.pic-meta-table tr.meta-row-diff td:first-child {
  color: var(--diff-amber);
  font-weight: 600;
}

.pic-meta-table tr.meta-row-diff td.meta-val {
  color: var(--diff-amber);
  font-weight: 600;
}

.pic-meta-table td.meta-val.missing {
  color: var(--text-muted);
  font-weight: 400;
}

.meta-group-pill {
  display: inline-block;
  padding: 0 6px;
  border-radius: 9px;
  font-size: 11px;
  font-weight: 600;
  background: var(--bg-elevated);
  color: var(--text-secondary);
}

.meta-group-pill.exif {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}

.pic-meta-empty {
  padding: 20px;
  text-align: center;
  font-size: 12px;
  color: var(--text-muted);
}

.pic-channel-select {
  height: 26px;
  font-size: 11.5px;
  padding: 0 6px;
}

.pic-cb-svg-defs {
  position: absolute;
  width: 0;
  height: 0;
  pointer-events: none;
  overflow: hidden;
}

.pic-cb-select.active {
  border-color: var(--diff-purple);
  color: var(--diff-purple);
  font-weight: 600;
}

.pic-cb-pill {
  border: none;
  cursor: pointer;
}

.pic-cb-pill:hover {
  filter: brightness(0.95);
}

.pic-hist-panel {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
}

.pic-hist-card {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 6px 8px;
  border: 1px solid var(--border);
  border-radius: 6px;
  background: var(--bg-panel);
}

.pic-hist-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 11px;
}

.pic-hist-meta {
  color: var(--text-secondary);
  font-size: 11px;
}

.pic-hist-svg {
  width: 100%;
  height: 58px;
  display: block;
  background: rgba(15, 23, 42, 0.04);
  border-radius: 4px;
}

.hist-luma {
  fill: rgba(148, 163, 184, 0.25);
}

.hist-r {
  fill: rgba(239, 68, 68, 0.38);
}

.hist-g {
  fill: rgba(34, 197, 94, 0.35);
}

.hist-b {
  fill: rgba(59, 130, 246, 0.38);
}

.pic-replace-group {
  position: relative;
  display: inline-flex;
  align-items: center;
}

.pic-replace-popover {
  position: absolute;
  top: calc(100% + 5px);
  left: 0;
  z-index: 900;
  width: min(360px, calc(100vw - 24px));
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.pic-rp-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 12px;
}

.pic-rp-form {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
}

.pic-rp-color {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  font-size: 11px;
  font-weight: 600;
}

.pic-rp-color input[type='color'] {
  width: 24px;
  height: 22px;
  padding: 0;
  border: 1px solid var(--border);
  border-radius: 4px;
  background: transparent;
  cursor: pointer;
}

.pic-rp-hex {
  width: 68px;
  height: 22px;
  font-size: 11px;
  padding: 0 4px;
}

.pic-rp-tol {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  font-size: 11px;
}

.pic-rp-tol-in {
  width: 44px;
  height: 22px;
  font-size: 11px;
  padding: 0 4px;
}

.pic-rp-empty {
  font-size: 11.5px;
  color: var(--text-muted);
  padding: 6px 2px;
}

.pic-rp-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 180px;
  overflow: auto;
}

.pic-rp-item {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 4px 6px;
  border-radius: 5px;
  background: var(--bg-surface);
  border: 1px solid var(--border-subtle);
  font-size: 11.5px;
}

.pic-rp-item-tol {
  color: var(--text-muted);
  font-size: 11px;
}

.pic-rp-foot {
  display: flex;
  justify-content: flex-end;
  padding-top: 2px;
}

.pic-loupe-floating {
  position: fixed;
  z-index: 980;
  pointer-events: none;
  width: 328px;
  background: var(--bg-toolbar);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  box-shadow: var(--shadow-modal);
  padding: 8px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.pic-loupe-head {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  font-weight: 600;
}

.pic-loupe-canvases {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 8px;
}

.pic-loupe-pane {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 4px;
  min-width: 0;
}

.pic-loupe-pane-title {
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
}

.pic-loupe-canvas {
  width: 144px;
  height: 144px;
  border: 1px solid var(--border-strong);
  border-radius: 4px;
  image-rendering: pixelated;
  display: block;
}

.pic-loupe-meta {
  display: flex;
  align-items: center;
  gap: 4px;
  font-size: 10.5px;
  color: var(--text-primary);
  flex-wrap: wrap;
  justify-content: center;
}

.pic-loupe-rgba {
  color: var(--text-secondary);
}

/* 3-Way Picture Compare Mode */
.pic-three-way-paths {
  gap: 6px;
}
@media (max-width: 980px) {
  .pic-three-way-paths.three-col {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
}
.pic-three-way-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.pic-3w-label {
  font-weight: 600;
  color: var(--text-secondary);
}
.pic-3w-pair-group {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.pic-3w-overlay-ctrl {
  margin-inline-start: auto;
  font-size: 11.5px;
}
.pic-3w-opacity-slider {
  width: 72px;
}
.pic-three-way-stage {
  display: flex;
  flex-direction: column;
  gap: 8px;
  flex: 1;
  min-height: 0;
}
.pic-three-way-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 10px;
  flex: 1;
  min-height: 0;
}
.pic-three-way-stage.with-diff-row .pic-three-way-grid {
  flex: 1.35;
}
.pic-three-way-diff-row {
  flex: 1;
  min-height: 140px;
}
.pic-3w-pill {
  margin-inline-end: 6px;
  font-size: 10px;
  padding: 1px 5px;
}
.pic-3w-ov-tag {
  margin-inline-start: 8px;
  font-size: 10.5px;
  font-weight: 600;
  color: var(--diff-red);
}
.pic-3w-diff-overlay {
  pointer-events: none;
}
.pic-3w-empty-card {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 16px;
  text-align: center;
  background: var(--bg-panel);
  color: var(--text-muted);
}
.pic-3w-empty-hint {
  font-size: 12px;
  max-width: 240px;
  line-height: 1.45;
}

/* ROI Crop Compare Bar & Overlay */
.pic-roi-bar,
.pic-ruler-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.pic-roi-title,
.pic-ruler-title {
  font-size: 11.5px;
  color: var(--text-primary);
  white-space: nowrap;
}
.pic-roi-fields {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.pic-roi-side-lbl {
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
}
.pic-roi-kv {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  font-size: 11px;
  color: var(--text-secondary);
}
.pic-roi-num {
  width: 56px;
  height: 22px;
  font-size: 11px;
  padding: 0 5px;
}
.pic-viewport.crosshair {
  cursor: crosshair;
}
.roi-draft-rect {
  fill: rgba(14, 165, 233, 0.14);
  stroke: #0284c7;
  stroke-width: 2;
  stroke-dasharray: 5 3;
}

/* Pixel Measurement Ruler Overlay */
.ruler-leg {
  stroke: rgba(245, 158, 11, 0.72);
  stroke-width: 1.2;
  stroke-dasharray: 3 3;
}
.ruler-line-halo {
  stroke: rgba(15, 23, 42, 0.75);
  stroke-width: 3.5;
}
.ruler-line {
  stroke: #f59e0b;
  stroke-width: 2;
}
.ruler-pt {
  fill: #ffffff;
  stroke: #d97706;
  stroke-width: 2;
}

/* 3-Way Composite Export Modal */
.pic-compose-overlay {
  position: fixed;
  inset: 0;
  z-index: 1200;
  background: rgba(15, 23, 42, 0.56);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
  overscroll-behavior: contain;
}
.pic-compose-card {
  width: min(560px, 94vw);
  max-height: 82vh;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  overscroll-behavior: contain;
}
.pic-compose-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
}
.pic-compose-body {
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 10px;
  overflow: auto;
}
.pic-compose-row {
  display: flex;
  align-items: center;
  gap: 8px;
}
.pic-compose-lbl {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-secondary);
}
.pic-compose-section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 12px;
}
.pic-compose-quick {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
}
.pic-compose-add-form {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  padding: 8px;
  border-radius: 6px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-surface);
}
.pic-compose-empty {
  padding: 10px;
  text-align: center;
  font-size: 11.5px;
  color: var(--text-muted);
  border: 1px dashed var(--border);
  border-radius: 6px;
}
.pic-compose-list {
  display: flex;
  flex-direction: column;
  gap: 5px;
  max-height: 180px;
  overflow: auto;
}
.pic-compose-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 8px;
  border-radius: 6px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-surface);
  font-size: 11.5px;
}
.pic-compose-foot {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-top: 1px solid var(--border);
}
</style>
