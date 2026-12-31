<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import {
  computeHexChecksums,
  computeHexEntropyProfile,
  extractAndCompareHexStrings,
  writeClipboardText,
} from '../../api/ipc';
import type {
  HexChecksumReport,
  HexEntropyBin,
  HexEntropyProfile,
  HexExtractedString,
  HexStringsCompareResult,
} from '../../api/types';
import { formatBytes } from '../../utils/format';

type AnalysisTab = 'checksums' | 'entropy' | 'strings';
type ChecksumScope = 'full' | 'selection';
type StringStatusFilter = 'all' | 'diffs' | 'leftOnly' | 'rightOnly';

const props = defineProps<{
  leftPath: string;
  rightPath: string;
  selectionOffset: number;
  selectionLength: number;
  selectionSide: 'left' | 'right';
  selectionLeftOffset?: number | null;
  selectionRightOffset?: number | null;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'jump-offset', offset: number, side?: 'left' | 'right', length?: number): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const uid = useId();
const tabChecksumsId = `${uid}-tab-checksums`;
const tabEntropyId = `${uid}-tab-entropy`;
const tabStringsId = `${uid}-tab-strings`;
const minLenInputId = `${uid}-min-len`;
const utf16CheckId = `${uid}-utf16`;
const stringSearchId = `${uid}-str-search`;

const activeTab = ref<AnalysisTab>('checksums');
const expanded = ref(false);

const TAB_ORDER: readonly AnalysisTab[] = ['checksums', 'entropy', 'strings'];

function onTabListKeydown(ev: KeyboardEvent) {
  const idx = TAB_ORDER.indexOf(activeTab.value);
  if (idx < 0) return;
  let nextIdx = -1;
  if (ev.key === 'ArrowRight') nextIdx = (idx + 1) % TAB_ORDER.length;
  else if (ev.key === 'ArrowLeft') nextIdx = (idx - 1 + TAB_ORDER.length) % TAB_ORDER.length;
  else if (ev.key === 'Home') nextIdx = 0;
  else if (ev.key === 'End') nextIdx = TAB_ORDER.length - 1;
  if (nextIdx >= 0) {
    ev.preventDefault();
    const nextTab = TAB_ORDER[nextIdx];
    activeTab.value = nextTab;
    const id = nextTab === 'checksums' ? tabChecksumsId : nextTab === 'entropy' ? tabEntropyId : tabStringsId;
    document.getElementById(id)?.focus();
  }
}

function fmtHexOff(n: number | null | undefined): string {
  if (n == null || n < 0) return '—';
  return `0x${n.toString(16).toUpperCase().padStart(8, '0')}`;
}

async function copyHashOrText(label: string, value: string) {
  if (!value) return;
  try {
    await writeClipboardText(value);
    emit('notify', `${tr('已复制', 'Copied')} ${label}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------------------------------------------------------------------------
// Tab 1: Checksums (CRC32, MD5, SHA-1, SHA-256)
// ---------------------------------------------------------------------------
const checksumScope = ref<ChecksumScope>('full');
const checksumLoading = ref(false);
const checksumError = ref<string | null>(null);
const leftChecksum = shallowRef<HexChecksumReport | null>(null);
const rightChecksum = shallowRef<HexChecksumReport | null>(null);
let checksumSeq = 0;
let selectionDebounce: ReturnType<typeof setTimeout> | null = null;

const effectiveLeftSelOffset = computed(() =>
  props.selectionLeftOffset != null && props.selectionLeftOffset >= 0
    ? props.selectionLeftOffset
    : Math.max(0, props.selectionOffset),
);
const effectiveRightSelOffset = computed(() =>
  props.selectionRightOffset != null && props.selectionRightOffset >= 0
    ? props.selectionRightOffset
    : Math.max(0, props.selectionOffset),
);
const effectiveSelLen = computed(() => Math.max(1, props.selectionLength || 1));

interface ChecksumRowItem {
  key: 'crc32' | 'md5' | 'sha1' | 'sha256';
  label: string;
  leftVal: string;
  rightVal: string;
  matches: boolean;
}

const checksumRows = computed<ChecksumRowItem[]>(() => {
  const l = leftChecksum.value;
  const r = rightChecksum.value;
  if (!l || !r) return [];
  const defs: Array<{ key: ChecksumRowItem['key']; label: string }> = [
    { key: 'crc32', label: 'CRC32' },
    { key: 'md5', label: 'MD5' },
    { key: 'sha1', label: 'SHA-1' },
    { key: 'sha256', label: 'SHA-256' },
  ];
  return defs.map((d) => {
    const lv = (l[d.key] ?? '').toLowerCase();
    const rv = (r[d.key] ?? '').toLowerCase();
    return {
      key: d.key,
      label: d.label,
      leftVal: d.key === 'crc32' ? lv.toUpperCase() : lv,
      rightVal: d.key === 'crc32' ? rv.toUpperCase() : rv,
      matches: lv.length > 0 && lv === rv && l.byteLen === r.byteLen,
    };
  });
});

const allChecksumsMatch = computed(
  () => checksumRows.value.length > 0 && checksumRows.value.every((r) => r.matches),
);

async function runChecksums() {
  const lPath = props.leftPath.trim();
  const rPath = props.rightPath.trim();
  if (!lPath || !rPath) return;
  const seq = ++checksumSeq;
  checksumLoading.value = true;
  checksumError.value = null;
  try {
    const isSel = checksumScope.value === 'selection';
    const lOff = isSel ? effectiveLeftSelOffset.value : 0;
    const rOff = isSel ? effectiveRightSelOffset.value : 0;
    const len = isSel ? effectiveSelLen.value : null;
    const [lRes, rRes] = await Promise.all([
      computeHexChecksums(lPath, lOff, len),
      computeHexChecksums(rPath, rOff, len),
    ]);
    if (seq !== checksumSeq) return;
    leftChecksum.value = lRes;
    rightChecksum.value = rRes;
  } catch (err) {
    if (seq !== checksumSeq) return;
    checksumError.value = String(err);
    leftChecksum.value = null;
    rightChecksum.value = null;
  } finally {
    if (seq === checksumSeq) checksumLoading.value = false;
  }
}

function setChecksumScope(scope: ChecksumScope) {
  if (checksumScope.value === scope) return;
  checksumScope.value = scope;
  void runChecksums();
}

// ---------------------------------------------------------------------------
// Tab 2: Shannon Entropy Profile (64 bins)
// ---------------------------------------------------------------------------
const entropyLoading = ref(false);
const entropyError = ref<string | null>(null);
const entropyProfile = shallowRef<HexEntropyProfile | null>(null);
const hoveredBin = shallowRef<HexEntropyBin | null>(null);
let entropySeq = 0;

const CHART_W = 640;
const CHART_H = 112;
const PAD_T = 6;
const PAD_B = 4;
const PLOT_H = CHART_H - PAD_T - PAD_B;

function entropyToY(ent: number): number {
  const clamped = Math.max(0, Math.min(8, ent));
  return PAD_T + PLOT_H * (1 - clamped / 8);
}

const thresholdY = entropyToY(7.5);
const entropyGuides = [8, 6, 4, 2, 0].map((v) => ({ value: v, y: entropyToY(v) }));

interface EntropyBarGeom {
  bin: HexEntropyBin;
  slotX: number;
  slotW: number;
  leftX: number;
  leftY: number;
  leftH: number;
  rightX: number;
  rightY: number;
  rightH: number;
  barW: number;
  diverged: boolean;
  highEntropy: boolean;
}

const entropyBars = computed<EntropyBarGeom[]>(() => {
  const prof = entropyProfile.value;
  if (!prof || prof.bins.length === 0) return [];
  const count = prof.bins.length;
  const slotW = CHART_W / count;
  const innerGap = count > 48 ? 0.6 : 1.2;
  const barW = Math.max(1.5, (slotW - innerGap * 2) / 2);
  const baseY = PAD_T + PLOT_H;
  return prof.bins.map((bin, idx) => {
    const slotX = idx * slotW;
    const lVal = bin.leftEntropy;
    const rVal = bin.rightEntropy;
    const leftY = lVal != null ? entropyToY(lVal) : baseY;
    const rightY = rVal != null ? entropyToY(rVal) : baseY;
    const leftH = lVal != null ? Math.max(1, baseY - leftY) : 0;
    const rightH = rVal != null ? Math.max(1, baseY - rightY) : 0;
    const diverged =
      (lVal != null && rVal != null && Math.abs(lVal - rVal) >= 0.45) ||
      (lVal == null) !== (rVal == null);
    const highEntropy = (lVal != null && lVal > 7.5) || (rVal != null && rVal > 7.5);
    return {
      bin,
      slotX,
      slotW,
      leftX: slotX + innerGap * 0.5,
      leftY,
      leftH,
      rightX: slotX + innerGap * 0.5 + barW + innerGap,
      rightY,
      rightH,
      barW,
      diverged,
      highEntropy,
    };
  });
});

function entropyClassification(val: number): { label: string; cls: string } {
  if (val > 7.5) {
    return {
      label: tr('疑似压缩/加密', 'Compressed / Encrypted'),
      cls: 'amber',
    };
  }
  if (val >= 6.0) {
    return {
      label: tr('高熵二进制', 'High Entropy'),
      cls: 'blue',
    };
  }
  return {
    label: tr('结构化/明文', 'Structured / Plain'),
    cls: 'green',
  };
}

async function runEntropy() {
  const lPath = props.leftPath.trim();
  const rPath = props.rightPath.trim();
  if (!lPath || !rPath) return;
  const seq = ++entropySeq;
  entropyLoading.value = true;
  entropyError.value = null;
  try {
    const res = await computeHexEntropyProfile(lPath, rPath, 64);
    if (seq !== entropySeq) return;
    entropyProfile.value = res;
    hoveredBin.value = null;
  } catch (err) {
    if (seq !== entropySeq) return;
    entropyError.value = String(err);
    entropyProfile.value = null;
  } finally {
    if (seq === entropySeq) entropyLoading.value = false;
  }
}

function onBinClick(bin: HexEntropyBin) {
  const side: 'left' | 'right' = bin.leftEntropy != null ? 'left' : 'right';
  emit('jump-offset', bin.startOffset, side, Math.min(Math.max(1, bin.length), 64));
}

// ---------------------------------------------------------------------------
// Tab 3: Readable Strings Extractor & Diff
// ---------------------------------------------------------------------------
const stringsMinLen = ref(4);
const stringsIncludeUtf16 = ref(true);
const stringsStatusFilter = ref<StringStatusFilter>('all');
const stringsSearch = ref('');
const stringsLoading = ref(false);
const stringsError = ref<string | null>(null);
const stringsResult = shallowRef<HexStringsCompareResult | null>(null);
const stringsVisibleLimit = ref(200);
let stringsSeq = 0;
let stringsDebounce: ReturnType<typeof setTimeout> | null = null;

function clampMinLen(raw: number): number {
  if (!Number.isFinite(raw)) return 4;
  return Math.max(4, Math.min(32, Math.round(raw)));
}

async function runStrings() {
  const lPath = props.leftPath.trim();
  const rPath = props.rightPath.trim();
  if (!lPath || !rPath) return;
  const minLen = clampMinLen(stringsMinLen.value);
  stringsMinLen.value = minLen;
  const seq = ++stringsSeq;
  stringsLoading.value = true;
  stringsError.value = null;
  try {
    const res = await extractAndCompareHexStrings(
      lPath,
      rPath,
      minLen,
      stringsIncludeUtf16.value,
      2000,
    );
    if (seq !== stringsSeq) return;
    stringsResult.value = res;
    stringsVisibleLimit.value = 200;
  } catch (err) {
    if (seq !== stringsSeq) return;
    stringsError.value = String(err);
    stringsResult.value = null;
  } finally {
    if (seq === stringsSeq) stringsLoading.value = false;
  }
}

const filteredStrings = computed<HexExtractedString[]>(() => {
  const res = stringsResult.value;
  if (!res) return [];
  const f = stringsStatusFilter.value;
  const q = stringsSearch.value.trim().toLowerCase();
  return res.items.filter((item) => {
    if (f === 'diffs' && item.status === 'equal') return false;
    if (f === 'leftOnly' && item.status !== 'leftOnly') return false;
    if (f === 'rightOnly' && item.status !== 'rightOnly') return false;
    if (q && !item.value.toLowerCase().includes(q)) return false;
    return true;
  });
});

const visibleStrings = computed(() => filteredStrings.value.slice(0, stringsVisibleLimit.value));

function statusBadgeLabel(status: HexExtractedString['status']): string {
  if (status === 'leftOnly') return tr('仅左', 'Left');
  if (status === 'rightOnly') return tr('仅右', 'Right');
  return tr('相同', 'Equal');
}

function jumpToStringOffset(item: HexExtractedString, side: 'left' | 'right') {
  const off = side === 'left' ? item.leftOffset : item.rightOffset;
  if (off == null) return;
  const byteLen = item.encoding.toLowerCase().includes('16')
    ? item.value.length * 2
    : item.value.length;
  emit('jump-offset', off, side, Math.min(Math.max(1, byteLen), 64));
}

// ---------------------------------------------------------------------------
// Lifecycle & Reactive Refresh
// ---------------------------------------------------------------------------
function ensureCurrentTabLoaded() {
  if (activeTab.value === 'checksums' && !leftChecksum.value && !checksumLoading.value) {
    void runChecksums();
  } else if (activeTab.value === 'entropy' && !entropyProfile.value && !entropyLoading.value) {
    void runEntropy();
  } else if (activeTab.value === 'strings' && !stringsResult.value && !stringsLoading.value) {
    void runStrings();
  }
}

watch(activeTab, () => {
  ensureCurrentTabLoaded();
});

watch(
  () => [props.leftPath, props.rightPath],
  () => {
    leftChecksum.value = null;
    rightChecksum.value = null;
    entropyProfile.value = null;
    stringsResult.value = null;
    hoveredBin.value = null;
    ensureCurrentTabLoaded();
  },
  { immediate: true },
);

watch(
  () => [
    props.selectionOffset,
    props.selectionLength,
    props.selectionLeftOffset,
    props.selectionRightOffset,
  ],
  () => {
    if (activeTab.value !== 'checksums' || checksumScope.value !== 'selection') return;
    if (selectionDebounce) clearTimeout(selectionDebounce);
    selectionDebounce = setTimeout(() => {
      selectionDebounce = null;
      void runChecksums();
    }, 240);
  },
);

watch([stringsMinLen, stringsIncludeUtf16], () => {
  if (activeTab.value !== 'strings') return;
  if (stringsDebounce) clearTimeout(stringsDebounce);
  stringsDebounce = setTimeout(() => {
    stringsDebounce = null;
    void runStrings();
  }, 240);
});

watch([stringsStatusFilter, stringsSearch], () => {
  stringsVisibleLimit.value = 200;
});

function refreshActiveTab() {
  if (activeTab.value === 'checksums') void runChecksums();
  else if (activeTab.value === 'entropy') void runEntropy();
  else void runStrings();
}

onBeforeUnmount(() => {
  if (selectionDebounce) clearTimeout(selectionDebounce);
  if (stringsDebounce) clearTimeout(stringsDebounce);
});
</script>

<template>
  <section
    class="hex-analysis-drawer"
    :class="{ expanded }"
    data-testid="hex-analysis-drawer"
    :aria-label="tr('二进制分析面板', 'Binary Analysis Panel')"
  >
    <!-- Header Bar + Accessible Tablist -->
    <div class="had-header">
      <div class="had-title">
        <Icon name="sliders" :size="13" />
        <span>{{ tr('二进制分析', 'Binary Analysis') }}</span>
      </div>

      <div
        class="had-tablist"
        role="tablist"
        :aria-label="tr('二进制分析视图', 'Binary analysis views')"
        @keydown="onTabListKeydown"
      >
        <button
          :id="tabChecksumsId"
          type="button"
          role="tab"
          class="had-tab"
          data-testid="had-tab-checksums"
          :aria-selected="activeTab === 'checksums'"
          :tabindex="activeTab === 'checksums' ? 0 : -1"
          @click="activeTab = 'checksums'"
        >
          {{ tr('哈希校验', 'Checksums') }}
        </button>
        <button
          :id="tabEntropyId"
          type="button"
          role="tab"
          class="had-tab"
          data-testid="had-tab-entropy"
          :aria-selected="activeTab === 'entropy'"
          :tabindex="activeTab === 'entropy' ? 0 : -1"
          @click="activeTab = 'entropy'"
        >
          {{ tr('信息熵分布', 'Entropy') }}
        </button>
        <button
          :id="tabStringsId"
          type="button"
          role="tab"
          class="had-tab"
          data-testid="had-tab-strings"
          :aria-selected="activeTab === 'strings'"
          :tabindex="activeTab === 'strings' ? 0 : -1"
          @click="activeTab = 'strings'"
        >
          {{ tr('可读字符串', 'Strings') }}
          <span v-if="stringsResult" class="had-tab-count">{{ stringsResult.items.length }}</span>
        </button>
      </div>

      <div class="had-head-actions">
        <button
          type="button"
          class="btn xs ghost"
          :title="tr('重新分析当前标签页', 'Re-run active analysis')"
          :aria-label="tr('重新分析', 'Refresh analysis')"
          @click="refreshActiveTab"
        >
          <Icon name="refresh" :size="12" />
        </button>
        <button
          type="button"
          class="btn xs ghost"
          :title="expanded ? tr('恢复标准高度', 'Compact height') : tr('展开面板高度', 'Expand height')"
          :aria-label="expanded ? tr('恢复标准高度', 'Compact height') : tr('展开面板高度', 'Expand height')"
          @click="expanded = !expanded"
        >
          <Icon :name="expanded ? 'arrowDown' : 'arrowUp'" :size="12" />
        </button>
        <button
          type="button"
          class="btn xs ghost"
          :aria-label="t('close')"
          @click="emit('close')"
        >
          <Icon name="close" :size="12" />
        </button>
      </div>
    </div>

    <!-- Panel 1: Checksums -->
    <div
      v-show="activeTab === 'checksums'"
      role="tabpanel"
      class="had-panel"
      :aria-labelledby="tabChecksumsId"
      data-testid="had-panel-checksums"
    >
      <div class="had-subbar">
        <div class="had-seg" role="group" :aria-label="tr('校验范围', 'Checksum scope')">
          <button
            type="button"
            class="had-seg-btn"
            data-testid="had-chk-scope-full"
            :class="{ active: checksumScope === 'full' }"
            @click="setChecksumScope('full')"
          >
            {{ tr('整文件', 'Full File') }}
          </button>
          <button
            type="button"
            class="had-seg-btn"
            data-testid="had-chk-scope-selection"
            :class="{ active: checksumScope === 'selection' }"
            @click="setChecksumScope('selection')"
          >
            {{ tr('当前选区', 'Selection') }}
          </button>
        </div>

        <span v-if="checksumScope === 'selection'" class="stat-pill mono">
          L:{{ fmtHexOff(effectiveLeftSelOffset) }}
          <template v-if="effectiveRightSelOffset !== effectiveLeftSelOffset">
            / R:{{ fmtHexOff(effectiveRightSelOffset) }}
          </template>
          · {{ effectiveSelLen }} B
        </span>
        <span v-else-if="leftChecksum && rightChecksum" class="stat-pill mono">
          L:{{ formatBytes(leftChecksum.byteLen) }} · R:{{ formatBytes(rightChecksum.byteLen) }}
        </span>

        <span
          v-if="!checksumLoading && checksumRows.length > 0"
          class="stat-pill"
          :class="allChecksumsMatch ? 'green' : 'red'"
        >
          {{ allChecksumsMatch ? tr('✓ 全部哈希一致', '✓ All Hashes Match') : tr('✕ 存在哈希差异', '✕ Hashes Differ') }}
        </span>
      </div>

      <div class="had-scroll">
        <div v-if="checksumLoading" class="had-empty">
          {{ tr('正在计算 CRC32 / MD5 / SHA-1 / SHA-256…', 'Computing CRC32 / MD5 / SHA-1 / SHA-256…') }}
        </div>
        <div v-else-if="checksumError" class="had-empty had-error">
          {{ checksumError }}
        </div>
        <table v-else-if="checksumRows.length > 0" class="had-table">
          <thead>
            <tr>
              <th scope="col" class="col-algo">{{ tr('算法', 'Algorithm') }}</th>
              <th scope="col" class="col-match">{{ tr('状态', 'Status') }}</th>
              <th scope="col">{{ tr('左侧文件', 'Left') }}</th>
              <th scope="col">{{ tr('右侧文件', 'Right') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="row in checksumRows"
              :key="row.key"
              :class="row.matches ? 'row-match' : 'row-diff'"
            >
              <th scope="row" class="mono col-algo">{{ row.label }}</th>
              <td class="col-match">
                <span class="had-status-pill" :class="row.matches ? 'match' : 'diff'">
                  {{ row.matches ? tr('✓ 一致', '✓ Match') : tr('✕ 差异', '✕ Differ') }}
                </span>
              </td>
              <td>
                <div class="had-cell-flex">
                  <span class="mono hash-val" :title="row.leftVal">{{ row.leftVal }}</span>
                  <button
                    type="button"
                    class="btn xs ghost had-copy-btn"
                    :aria-label="`${tr('复制左侧', 'Copy left')} ${row.label}`"
                    :title="tr('复制哈希值', 'Copy hash')"
                    @click="copyHashOrText(`L ${row.label}`, row.leftVal)"
                  >
                    <Icon name="copy" :size="11" />
                  </button>
                </div>
              </td>
              <td>
                <div class="had-cell-flex">
                  <span class="mono hash-val" :title="row.rightVal">{{ row.rightVal }}</span>
                  <button
                    type="button"
                    class="btn xs ghost had-copy-btn"
                    :aria-label="`${tr('复制右侧', 'Copy right')} ${row.label}`"
                    :title="tr('复制哈希值', 'Copy hash')"
                    @click="copyHashOrText(`R ${row.label}`, row.rightVal)"
                  >
                    <Icon name="copy" :size="11" />
                  </button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Panel 2: Entropy Profile -->
    <div
      v-show="activeTab === 'entropy'"
      role="tabpanel"
      class="had-panel"
      :aria-labelledby="tabEntropyId"
      data-testid="had-panel-entropy"
    >
      <div class="had-subbar">
        <template v-if="entropyProfile">
          <div class="had-ent-metric">
            <span class="ent-dot left" aria-hidden="true" />
            <strong>{{ tr('左侧整体熵', 'Left Overall') }}:</strong>
            <span class="mono">{{ entropyProfile.leftOverallEntropy.toFixed(2) }}</span>
            <span class="had-unit">bits/B</span>
            <span class="stat-pill" :class="entropyClassification(entropyProfile.leftOverallEntropy).cls">
              {{ entropyClassification(entropyProfile.leftOverallEntropy).label }}
            </span>
          </div>
          <div class="had-ent-metric">
            <span class="ent-dot right" aria-hidden="true" />
            <strong>{{ tr('右侧整体熵', 'Right Overall') }}:</strong>
            <span class="mono">{{ entropyProfile.rightOverallEntropy.toFixed(2) }}</span>
            <span class="had-unit">bits/B</span>
            <span class="stat-pill" :class="entropyClassification(entropyProfile.rightOverallEntropy).cls">
              {{ entropyClassification(entropyProfile.rightOverallEntropy).label }}
            </span>
          </div>
          <div class="had-ent-tip">
            <template v-if="hoveredBin">
              <span class="mono">
                #{{ hoveredBin.index + 1 }} · {{ fmtHexOff(hoveredBin.startOffset) }} ({{ formatBytes(hoveredBin.length) }})
                · L:{{ hoveredBin.leftEntropy != null ? hoveredBin.leftEntropy.toFixed(2) : '—' }}
                / R:{{ hoveredBin.rightEntropy != null ? hoveredBin.rightEntropy.toFixed(2) : '—' }}
              </span>
            </template>
            <template v-else>
              {{ tr('点击任意分块跳转到对应偏移（虚线 7.5 为压缩/加密阈值）', 'Click any bin to jump to its offset (dashed 7.5 = compressed/encrypted threshold)') }}
            </template>
          </div>
        </template>
      </div>

      <div class="had-scroll had-entropy-body">
        <div v-if="entropyLoading" class="had-empty">
          {{ tr('正在分析分块信息熵分布…', 'Computing Shannon entropy profile…') }}
        </div>
        <div v-else-if="entropyError" class="had-empty had-error">
          {{ entropyError }}
        </div>
        <div v-else-if="!entropyProfile || entropyBars.length === 0" class="had-empty">
          {{ tr('当前文件为空，无信息熵分布数据', 'Files are empty — no entropy bins available') }}
        </div>
        <div v-else class="had-chart-shell">
          <div class="had-chart-main">
            <div class="had-y-axis mono" aria-hidden="true">
              <span>8</span>
              <span>6</span>
              <span>4</span>
              <span>2</span>
              <span>0</span>
            </div>
            <div class="had-chart-wrap">
              <svg
                class="had-entropy-svg"
                :viewBox="`0 0 ${CHART_W} ${CHART_H}`"
                preserveAspectRatio="none"
                role="img"
                :aria-label="tr('左右文件分块信息熵柱状分布图', 'Left and right file block entropy bar chart')"
              >
                <!-- Horizontal gridlines -->
                <g class="ent-grid">
                  <line
                    v-for="g in entropyGuides"
                    :key="g.value"
                    x1="0"
                    :x2="CHART_W"
                    :y1="g.y"
                    :y2="g.y"
                    class="ent-grid-line"
                  />
                  <!-- 7.5 bits/byte compressed/encrypted threshold -->
                  <line
                    x1="0"
                    :x2="CHART_W"
                    :y1="thresholdY"
                    :y2="thresholdY"
                    class="ent-threshold-line"
                  />
                </g>

                <!-- Interactive Bin Columns -->
                <g
                  v-for="bar in entropyBars"
                  :key="bar.bin.index"
                  class="ent-bin-group"
                  :class="{ hovered: hoveredBin?.index === bar.bin.index, diverged: bar.diverged }"
                  role="button"
                  tabindex="0"
                  :aria-label="`${fmtHexOff(bar.bin.startOffset)} L:${bar.bin.leftEntropy != null ? bar.bin.leftEntropy.toFixed(2) : '-'} R:${bar.bin.rightEntropy != null ? bar.bin.rightEntropy.toFixed(2) : '-'}`"
                  @mouseenter="hoveredBin = bar.bin"
                  @mouseleave="hoveredBin = hoveredBin?.index === bar.bin.index ? null : hoveredBin"
                  @focus="hoveredBin = bar.bin"
                  @click="onBinClick(bar.bin)"
                  @keydown.enter.prevent="onBinClick(bar.bin)"
                  @keydown.space.prevent="onBinClick(bar.bin)"
                >
                  <rect
                    :x="bar.slotX"
                    :y="PAD_T"
                    :width="bar.slotW"
                    :height="PLOT_H"
                    class="ent-hit-bg"
                  />
                  <rect
                    v-if="bar.leftH > 0"
                    :x="bar.leftX"
                    :y="bar.leftY"
                    :width="bar.barW"
                    :height="bar.leftH"
                    rx="1"
                    class="ent-bar-left"
                    :class="{ high: bar.bin.leftEntropy != null && bar.bin.leftEntropy > 7.5 }"
                  />
                  <rect
                    v-if="bar.rightH > 0"
                    :x="bar.rightX"
                    :y="bar.rightY"
                    :width="bar.barW"
                    :height="bar.rightH"
                    rx="1"
                    class="ent-bar-right"
                    :class="{ high: bar.bin.rightEntropy != null && bar.bin.rightEntropy > 7.5 }"
                  />
                </g>
              </svg>
            </div>
          </div>
          <div class="had-x-axis mono" aria-hidden="true">
            <span>{{ fmtHexOff(entropyBars[0].bin.startOffset) }}</span>
            <span v-if="entropyBars.length > 2">
              {{ fmtHexOff(entropyBars[Math.floor(entropyBars.length / 2)].bin.startOffset) }}
            </span>
            <span>
              {{ fmtHexOff(entropyBars[entropyBars.length - 1].bin.startOffset + entropyBars[entropyBars.length - 1].bin.length) }}
            </span>
          </div>
        </div>
      </div>
    </div>

    <!-- Panel 3: Readable Strings -->
    <div
      v-show="activeTab === 'strings'"
      role="tabpanel"
      class="had-panel"
      :aria-labelledby="tabStringsId"
      data-testid="had-panel-strings"
    >
      <div class="had-subbar">
        <label :for="minLenInputId" class="had-ctrl-lbl">
          {{ tr('最小长度', 'Min Len') }}
        </label>
        <input
          :id="minLenInputId"
          v-model.number="stringsMinLen"
          type="number"
          min="4"
          max="32"
          class="input mono had-minlen-input"
          data-testid="had-strings-minlen"
        />

        <label :for="utf16CheckId" class="had-check-lbl">
          <input
            :id="utf16CheckId"
            v-model="stringsIncludeUtf16"
            type="checkbox"
            data-testid="had-strings-utf16"
          />
          <span>UTF-16LE</span>
        </label>

        <div class="had-seg" role="group" :aria-label="tr('字符串状态筛选', 'String status filter')">
          <button
            type="button"
            class="had-seg-btn"
            :class="{ active: stringsStatusFilter === 'all' }"
            @click="stringsStatusFilter = 'all'"
          >
            {{ tr('全部', 'All') }}
            <span v-if="stringsResult" class="had-seg-cnt">{{ stringsResult.items.length }}</span>
          </button>
          <button
            type="button"
            class="had-seg-btn"
            :class="{ active: stringsStatusFilter === 'diffs' }"
            @click="stringsStatusFilter = 'diffs'"
          >
            {{ tr('仅差异', 'Diffs') }}
            <span v-if="stringsResult" class="had-seg-cnt">
              {{ stringsResult.leftOnlyCount + stringsResult.rightOnlyCount }}
            </span>
          </button>
          <button
            type="button"
            class="had-seg-btn"
            :class="{ active: stringsStatusFilter === 'leftOnly' }"
            @click="stringsStatusFilter = 'leftOnly'"
          >
            {{ tr('仅左侧', 'LeftOnly') }}
            <span v-if="stringsResult" class="had-seg-cnt">{{ stringsResult.leftOnlyCount }}</span>
          </button>
          <button
            type="button"
            class="had-seg-btn"
            :class="{ active: stringsStatusFilter === 'rightOnly' }"
            @click="stringsStatusFilter = 'rightOnly'"
          >
            {{ tr('仅右侧', 'RightOnly') }}
            <span v-if="stringsResult" class="had-seg-cnt">{{ stringsResult.rightOnlyCount }}</span>
          </button>
        </div>

        <input
          :id="stringSearchId"
          v-model="stringsSearch"
          type="search"
          class="input mono had-search-input"
          data-testid="had-strings-search"
          :aria-label="tr('过滤可读字符串内容', 'Filter extracted strings')"
          :placeholder="tr('搜索字符串…', 'Filter strings…')"
        />

        <span v-if="stringsResult?.truncated" class="stat-pill amber">
          {{ tr('结果已截断', 'Truncated') }}
        </span>
      </div>

      <div class="had-scroll">
        <div v-if="stringsLoading" class="had-empty">
          {{ tr('正在提取并比对可读字符串…', 'Extracting and comparing readable strings…') }}
        </div>
        <div v-else-if="stringsError" class="had-empty had-error">
          {{ stringsError }}
        </div>
        <div v-else-if="filteredStrings.length === 0" class="had-empty">
          {{ tr('未找到匹配的可读字符串', 'No matching readable strings found') }}
        </div>
        <template v-else>
          <table class="had-table had-strings-table">
            <thead>
              <tr>
                <th scope="col" class="col-st">{{ tr('状态', 'Status') }}</th>
                <th scope="col" class="col-enc">{{ tr('编码', 'Enc') }}</th>
                <th scope="col" class="col-off">{{ tr('左偏移', 'Left Off') }}</th>
                <th scope="col" class="col-off">{{ tr('右偏移', 'Right Off') }}</th>
                <th scope="col" class="col-cnt">{{ tr('次数', 'Cnt') }}</th>
                <th scope="col">{{ tr('字符串内容', 'String') }}</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="(item, idx) in visibleStrings"
                :key="`${item.encoding}:${item.status}:${item.leftOffset ?? 'n'}:${item.rightOffset ?? 'n'}:${idx}`"
                :class="`str-${item.status}`"
              >
                <td class="col-st">
                  <span class="had-str-badge" :class="item.status">
                    {{ statusBadgeLabel(item.status) }}
                  </span>
                </td>
                <td class="col-enc">
                  <span class="had-enc-pill mono">{{ item.encoding }}</span>
                </td>
                <td class="col-off">
                  <button
                    v-if="item.leftOffset != null"
                    type="button"
                    class="had-off-link mono"
                    :title="tr('跳转到左侧该偏移位置', 'Jump to offset on left side')"
                    @click="jumpToStringOffset(item, 'left')"
                  >
                    {{ fmtHexOff(item.leftOffset) }}
                  </button>
                  <span v-else class="had-muted mono">—</span>
                </td>
                <td class="col-off">
                  <button
                    v-if="item.rightOffset != null"
                    type="button"
                    class="had-off-link mono"
                    :title="tr('跳转到右侧该偏移位置', 'Jump to offset on right side')"
                    @click="jumpToStringOffset(item, 'right')"
                  >
                    {{ fmtHexOff(item.rightOffset) }}
                  </button>
                  <span v-else class="had-muted mono">—</span>
                </td>
                <td class="col-cnt mono">{{ item.leftCount }} / {{ item.rightCount }}</td>
                <td>
                  <div class="had-cell-flex">
                    <span class="mono str-val-text" :title="item.value">{{ item.value }}</span>
                    <button
                      type="button"
                      class="btn xs ghost had-copy-btn"
                      :aria-label="tr('复制字符串', 'Copy string')"
                      :title="tr('复制字符串', 'Copy string')"
                      @click="copyHashOrText(tr('字符串', 'String'), item.value)"
                    >
                      <Icon name="copy" :size="11" />
                    </button>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
          <div v-if="filteredStrings.length > stringsVisibleLimit" class="had-load-more">
            <button
              type="button"
              class="btn xs"
              @click="stringsVisibleLimit += 250"
            >
              {{ tr('加载更多', 'Load More') }} ({{ visibleStrings.length }} / {{ filteredStrings.length }})
            </button>
          </div>
        </template>
      </div>
    </div>
  </section>
</template>

<style scoped>
.hex-analysis-drawer {
  display: flex;
  flex-direction: column;
  height: 256px;
  min-height: 170px;
  max-height: 46vh;
  flex-shrink: 0;
  border-top: 2px solid var(--border);
  background: var(--bg-surface);
  overflow: hidden;
}
.hex-analysis-drawer.expanded {
  height: 390px;
  max-height: 58vh;
}

.had-header {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 0 10px;
  height: 32px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.had-title {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
  white-space: nowrap;
}
.had-tablist {
  display: flex;
  align-items: stretch;
  gap: 2px;
  height: 100%;
  overflow-x: auto;
  scrollbar-width: none;
}
.had-tab {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 0 10px;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 11.8px;
  cursor: pointer;
  white-space: nowrap;
  flex-shrink: 0;
}
.had-tab:hover {
  color: var(--text-primary);
  background: var(--bg-hover);
}
.had-tab[aria-selected='true'] {
  color: var(--accent-text);
  background: var(--bg-surface);
}
.had-tab[aria-selected='true']::after {
  content: '';
  position: absolute;
  inset: auto 4px 0 4px;
  border-block-end: 2.5px solid var(--accent);
}
.had-tab-count {
  padding: 0 5px;
  border-radius: 8px;
  font-size: 10.5px;
  background: var(--bg-elevated);
  color: var(--text-secondary);
}
.had-head-actions {
  margin-inline-start: auto;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  flex-shrink: 0;
}

.had-panel {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.had-subbar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  flex-wrap: wrap;
  flex-shrink: 0;
  font-size: 11.5px;
}

.had-seg {
  display: inline-flex;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: 5px;
  padding: 1px;
  gap: 1px;
}
.had-seg-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 20px;
  padding: 0 8px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 11px;
  cursor: pointer;
  white-space: nowrap;
}
.had-seg-btn:hover {
  color: var(--text-primary);
}
.had-seg-btn.active {
  background: var(--accent-soft);
  color: var(--accent-text);
  font-weight: 600;
}
.had-seg-cnt {
  font-size: 10.5px;
  opacity: 0.85;
}

.had-scroll {
  flex: 1;
  min-height: 0;
  overflow: auto;
  background: var(--bg-panel);
}
.had-empty {
  padding: 24px 14px;
  text-align: center;
  color: var(--text-secondary);
  font-size: 12px;
}
.had-error {
  color: var(--diff-red);
}

/* Tables */
.had-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 11.8px;
  table-layout: fixed;
}
.had-table th,
.had-table td {
  padding: 5px 8px;
  border-bottom: 1px solid var(--border-subtle);
  text-align: left;
  vertical-align: middle;
}
.had-table thead th {
  position: sticky;
  top: 0;
  z-index: 1;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  font-weight: 600;
  border-bottom: 1px solid var(--border);
}
.col-algo {
  width: 76px;
  font-weight: 600;
  color: var(--text-primary);
}
.col-match {
  width: 82px;
}
.row-match {
  background: color-mix(in srgb, var(--diff-green-bg) 35%, transparent);
}
.row-diff {
  background: color-mix(in srgb, var(--diff-red-bg) 48%, transparent);
}
.had-status-pill {
  display: inline-flex;
  align-items: center;
  padding: 1px 6px;
  border-radius: 9px;
  font-size: 10.8px;
  font-weight: 600;
  white-space: nowrap;
}
.had-status-pill.match {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.had-status-pill.diff {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.had-cell-flex {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
}
.hash-val,
.str-val-text {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  user-select: text;
  color: var(--text-primary);
}
.had-copy-btn {
  flex-shrink: 0;
  padding: 0 4px;
}

/* Entropy Chart */
.had-ent-metric {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--text-primary);
}
.ent-dot {
  width: 8px;
  height: 8px;
  border-radius: 2px;
  display: inline-block;
}
.ent-dot.left {
  background: var(--diff-blue);
}
.ent-dot.right {
  background: var(--diff-green);
}
.had-unit {
  font-size: 10.8px;
  color: var(--text-muted);
}
.had-ent-tip {
  margin-inline-start: auto;
  color: var(--text-secondary);
  font-size: 11.2px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 100%;
}
.had-entropy-body {
  padding: 8px 12px;
  display: flex;
  flex-direction: column;
  justify-content: center;
}
.had-chart-shell {
  width: 100%;
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.had-chart-main {
  flex: 1;
  min-height: 112px;
  display: flex;
  align-items: stretch;
  gap: 6px;
}
.had-y-axis {
  width: 18px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  align-items: flex-end;
  font-size: 10px;
  color: var(--text-muted);
  padding: 2px 0;
}
.had-x-axis {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding-inline-start: 24px;
  font-size: 10px;
  color: var(--text-muted);
}
.had-chart-wrap {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: stretch;
}
.had-entropy-svg {
  width: 100%;
  height: 100%;
  min-height: 112px;
  max-height: 220px;
  display: block;
}
.ent-grid-line {
  stroke: var(--border-subtle);
  stroke-width: 1;
  vector-effect: non-scaling-stroke;
}
.ent-threshold-line {
  stroke: var(--diff-amber);
  stroke-width: 1.2;
  stroke-dasharray: 4 3;
  vector-effect: non-scaling-stroke;
}
.ent-bin-group {
  cursor: pointer;
  outline: none;
}
.ent-hit-bg {
  fill: transparent;
  transition: fill 0.1s ease;
}
.ent-bin-group.diverged .ent-hit-bg {
  fill: color-mix(in srgb, var(--diff-amber-bg) 45%, transparent);
}
.ent-bin-group.hovered .ent-hit-bg,
.ent-bin-group:focus-visible .ent-hit-bg {
  fill: var(--accent-soft);
}
.ent-bar-left {
  fill: var(--diff-blue);
  opacity: 0.85;
}
.ent-bar-right {
  fill: var(--diff-green);
  opacity: 0.85;
}
.ent-bar-left.high,
.ent-bar-right.high {
  opacity: 1;
}

/* Strings Controls & Table */
.had-ctrl-lbl {
  font-size: 11.5px;
  color: var(--text-secondary);
  white-space: nowrap;
}
.had-minlen-input {
  width: 56px;
  height: 22px;
  padding: 0 5px;
  font-size: 11.5px;
}
.had-check-lbl {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 11.5px;
  color: var(--text-primary);
  cursor: pointer;
  white-space: nowrap;
}
.had-search-input {
  width: 170px;
  min-width: 110px;
  flex: 1 1 130px;
  max-width: 240px;
  height: 22px;
  font-size: 11.5px;
}
.col-st {
  width: 66px;
}
.col-enc {
  width: 72px;
}
.col-off {
  width: 98px;
}
.col-cnt {
  width: 64px;
  color: var(--text-secondary);
}
.had-str-badge {
  display: inline-flex;
  align-items: center;
  padding: 1px 6px;
  border-radius: 8px;
  font-size: 10.5px;
  font-weight: 600;
}
.had-str-badge.equal {
  background: var(--bg-elevated);
  color: var(--text-secondary);
}
.had-str-badge.leftOnly {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.had-str-badge.rightOnly {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.had-enc-pill {
  padding: 0 4px;
  border-radius: 3px;
  background: var(--bg-elevated);
  color: var(--text-secondary);
  font-size: 10.5px;
}
.had-off-link {
  border: none;
  background: transparent;
  color: var(--accent-text);
  font-size: 11.2px;
  padding: 1px 3px;
  border-radius: 3px;
  cursor: pointer;
  text-decoration: underline;
  text-underline-offset: 2px;
}
.had-off-link:hover {
  background: var(--accent-soft);
}
.had-muted {
  color: var(--text-muted);
}
.had-load-more {
  display: flex;
  justify-content: center;
  padding: 8px;
}
.mono {
  font-family: var(--font-mono);
}
</style>
