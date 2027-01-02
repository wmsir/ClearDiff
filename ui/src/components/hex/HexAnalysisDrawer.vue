<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import {
  computeHexChecksums,
  computeHexEntropyProfile,
  disassembleHexSlice,
  exportHexSliceAsCodeSync,
  extractAndCompareHexStrings,
  inspectHexExtendedTypesSync,
  parseBinaryCustomTemplate,
  readHexPage,
  writeClipboardText,
} from '../../api/ipc';
import type {
  BinaryFieldNode,
  BinaryStructureReport,
  DisasmArch,
  DisasmInstruction,
  HexChecksumReport,
  HexCodeSnippetFormat,
  HexEntropyBin,
  HexEntropyProfile,
  HexExtendedInspector,
  HexExtractedString,
  HexStringsCompareResult,
} from '../../api/types';
import { formatBytes } from '../../utils/format';

type AnalysisTab =
  | 'checksums'
  | 'entropy'
  | 'strings'
  | 'customTemplate'
  | 'disasm'
  | 'extInspector';
type ChecksumScope = 'full' | 'selection';
type StringStatusFilter = 'all' | 'diffs' | 'leftOnly' | 'rightOnly';

interface FlatCustomFieldRow {
  key: string;
  node: BinaryFieldNode;
  depth: number;
  hasChildren: boolean;
  isExpanded: boolean;
}

const SAMPLE_CUSTOM_TEMPLATE_JSON = JSON.stringify(
  {
    name: 'Sample Header Spec',
    endian: 'le',
    fields: [
      { name: 'magic', type: 'ascii', length: 4 },
      { name: 'version', type: 'u16' },
      { name: 'flags', type: 'u32' },
      { name: 'payload', type: 'bytes', length: 16 },
    ],
  },
  null,
  2,
);

const props = defineProps<{
  leftPath: string;
  rightPath: string;
  selectionOffset: number;
  selectionLength: number;
  selectionSide: 'left' | 'right';
  selectionLeftOffset?: number | null;
  selectionRightOffset?: number | null;
  activeBytes?: number[];
  selectionBytes?: number[];
  littleEndian?: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'jump-offset', offset: number, side?: 'left' | 'right', length?: number): void;
  (e: 'patch-byte', side: 'left' | 'right', offset: number, value: number): void;
  (e: 'update:little-endian', value: boolean): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const uid = useId();
const tabChecksumsId = `${uid}-tab-checksums`;
const tabEntropyId = `${uid}-tab-entropy`;
const tabStringsId = `${uid}-tab-strings`;
const tabCustomTemplateId = `${uid}-tab-custom-template`;
const tabDisasmId = `${uid}-tab-disasm`;
const tabExtInspectorId = `${uid}-tab-ext-inspector`;
const minLenInputId = `${uid}-min-len`;
const utf16CheckId = `${uid}-utf16`;
const stringSearchId = `${uid}-str-search`;
const disasmArchSelectId = `${uid}-disasm-arch`;
const codeFmtSelectId = `${uid}-code-fmt`;
const codeVarInputId = `${uid}-code-var`;

const activeTab = ref<AnalysisTab>('checksums');
const expanded = ref(false);

const TAB_ORDER: readonly AnalysisTab[] = [
  'checksums',
  'entropy',
  'strings',
  'customTemplate',
  'disasm',
  'extInspector',
];

function tabElementId(tab: AnalysisTab): string {
  switch (tab) {
    case 'checksums':
      return tabChecksumsId;
    case 'entropy':
      return tabEntropyId;
    case 'strings':
      return tabStringsId;
    case 'customTemplate':
      return tabCustomTemplateId;
    case 'disasm':
      return tabDisasmId;
    case 'extInspector':
      return tabExtInspectorId;
  }
}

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
    document.getElementById(tabElementId(nextTab))?.focus();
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
// Tab 4: Custom Struct Template Parser
// ---------------------------------------------------------------------------
const templateSide = ref<'left' | 'right'>('left');
const templateJsonInput = ref(SAMPLE_CUSTOM_TEMPLATE_JSON);
const templateLoading = ref(false);
const templateError = ref<string | null>(null);
const templateReport = shallowRef<BinaryStructureReport | null>(null);
const collapsedTemplateKeys = shallowRef<Set<string>>(new Set());
let templateSeq = 0;

const flatTemplateRows = computed<FlatCustomFieldRow[]>(() => {
  const report = templateReport.value;
  if (!report || !report.nodes.length) return [];
  const collapsed = collapsedTemplateKeys.value;
  const out: FlatCustomFieldRow[] = [];
  const walk = (nodes: BinaryFieldNode[], depth: number, prefix: string) => {
    for (let i = 0; i < nodes.length; i++) {
      const node = nodes[i];
      const key = `${prefix}/${i}:${node.name}:${node.offset}`;
      const hasChildren = Array.isArray(node.children) && node.children.length > 0;
      const isExpanded = hasChildren && !collapsed.has(key);
      out.push({ key, node, depth, hasChildren, isExpanded });
      if (isExpanded) {
        walk(node.children, depth + 1, key);
      }
    }
  };
  walk(report.nodes, 0, '');
  return out;
});

function toggleTemplateNode(key: string) {
  const next = new Set(collapsedTemplateKeys.value);
  if (next.has(key)) next.delete(key);
  else next.add(key);
  collapsedTemplateKeys.value = next;
}

function resetSampleTemplate() {
  templateJsonInput.value = SAMPLE_CUSTOM_TEMPLATE_JSON;
  templateError.value = null;
}

async function runCustomTemplateParse() {
  const sidePath = templateSide.value === 'left' ? props.leftPath.trim() : props.rightPath.trim();
  if (!sidePath) {
    templateError.value = tr('当前侧尚未加载二进制文件', 'No binary file loaded on selected side');
    return;
  }
  const rawJson = templateJsonInput.value.trim();
  if (!rawJson) {
    templateError.value = tr('请输入 JSON 结构模板定义', 'Please enter a JSON struct template');
    return;
  }
  const seq = ++templateSeq;
  templateLoading.value = true;
  templateError.value = null;
  try {
    const res = await parseBinaryCustomTemplate(sidePath, rawJson);
    if (seq !== templateSeq) return;
    templateReport.value = res;
    collapsedTemplateKeys.value = new Set();
  } catch (err) {
    if (seq !== templateSeq) return;
    templateError.value = String(err);
    templateReport.value = null;
  } finally {
    if (seq === templateSeq) templateLoading.value = false;
  }
}

function setTemplateSide(side: 'left' | 'right') {
  if (templateSide.value === side) return;
  templateSide.value = side;
  if (templateReport.value) {
    void runCustomTemplateParse();
  }
}

function jumpToTemplateField(node: BinaryFieldNode) {
  emit('jump-offset', node.offset, templateSide.value, Math.min(Math.max(1, node.length), 64));
}

// ---------------------------------------------------------------------------
// Tab 5: Multi-Architecture Disassembly View
// ---------------------------------------------------------------------------
const disasmArch = ref<DisasmArch>('x86_64');
const disasmSide = ref<'left' | 'right'>(props.selectionSide || 'left');
const disasmLoading = ref(false);
const disasmError = ref<string | null>(null);
const disasmInstructions = shallowRef<DisasmInstruction[]>([]);
const disasmWindowBase = ref(0);
const disasmWindowByteLen = ref(0);
let disasmSeq = 0;
let disasmDebounce: ReturnType<typeof setTimeout> | null = null;

async function runDisassembly() {
  const sidePath = disasmSide.value === 'left' ? props.leftPath.trim() : props.rightPath.trim();
  if (!sidePath) {
    disasmError.value = tr('当前侧尚未加载二进制文件', 'No binary file loaded on selected side');
    disasmInstructions.value = [];
    return;
  }
  const startOff = disasmSide.value === 'left' ? effectiveLeftSelOffset.value : effectiveRightSelOffset.value;
  const reqLen = props.selectionLength > 1 ? Math.min(props.selectionLength, 2048) : 256;
  const seq = ++disasmSeq;
  disasmLoading.value = true;
  disasmError.value = null;
  try {
    const slice = await readHexPage(sidePath, sidePath, startOff, Math.max(16, reqLen));
    if (seq !== disasmSeq) return;
    const rawBytes = slice.leftBytes.slice(0, reqLen);
    disasmWindowBase.value = startOff;
    disasmWindowByteLen.value = rawBytes.length;
    if (rawBytes.length === 0) {
      disasmInstructions.value = [];
      return;
    }
    const insns = await disassembleHexSlice(rawBytes, disasmArch.value, startOff, 256);
    if (seq !== disasmSeq) return;
    disasmInstructions.value = insns;
  } catch (err) {
    if (seq !== disasmSeq) return;
    disasmError.value = String(err);
    disasmInstructions.value = [];
  } finally {
    if (seq === disasmSeq) disasmLoading.value = false;
  }
}

function setDisasmSide(side: 'left' | 'right') {
  if (disasmSide.value === side) return;
  disasmSide.value = side;
  void runDisassembly();
}

function jumpToDisasmInsn(insn: DisasmInstruction) {
  const parts = insn.bytesHex.trim().split(/\s+/).filter(Boolean);
  emit('jump-offset', insn.offset, disasmSide.value, Math.max(1, parts.length));
}

async function copyDisasmListing() {
  if (disasmInstructions.value.length === 0) return;
  const text = disasmInstructions.value
    .map(
      (i) =>
        `${fmtHexOff(i.offset)}  ${i.bytesHex.padEnd(24, ' ')}  ${i.mnemonic.padEnd(12, ' ')} ${i.operands}`.trimEnd(),
    )
    .join('\n');
  await copyHashOrText(tr('反汇编列表', 'Disassembly'), text);
}

// ---------------------------------------------------------------------------
// Tab 6: Extended Data Inspector (Bit-Flip + Multi-Type) & Code Snippet Export
// ---------------------------------------------------------------------------
const extLittleEndian = ref<boolean>(props.littleEndian ?? true);
const fallbackExtBytes = shallowRef<number[]>([]);
const fallbackSelBytes = shallowRef<number[]>([]);
const extLoadingFallback = ref(false);
let extFallbackSeq = 0;

watch(
  () => props.littleEndian,
  (val) => {
    if (typeof val === 'boolean') extLittleEndian.value = val;
  },
);

function toggleExtEndian() {
  extLittleEndian.value = !extLittleEndian.value;
  emit('update:little-endian', extLittleEndian.value);
}

const activeExtFileOffset = computed(() =>
  props.selectionSide === 'right'
    ? effectiveRightSelOffset.value
    : effectiveLeftSelOffset.value,
);

async function loadFallbackExtBytes() {
  if (props.activeBytes !== undefined) return;
  const sidePath =
    props.selectionSide === 'right' ? props.rightPath.trim() : props.leftPath.trim();
  if (!sidePath) {
    fallbackExtBytes.value = [];
    fallbackSelBytes.value = [];
    return;
  }
  const seq = ++extFallbackSeq;
  extLoadingFallback.value = true;
  try {
    const startOff = activeExtFileOffset.value;
    const reqLen = Math.max(16, Math.min(effectiveSelLen.value, 4096));
    const res = await readHexPage(sidePath, sidePath, startOff, reqLen);
    if (seq !== extFallbackSeq) return;
    fallbackExtBytes.value = res.leftBytes.slice(0, 16);
    fallbackSelBytes.value = res.leftBytes.slice(0, Math.min(effectiveSelLen.value, res.leftBytes.length));
  } catch {
    if (seq !== extFallbackSeq) return;
    fallbackExtBytes.value = [];
    fallbackSelBytes.value = [];
  } finally {
    if (seq === extFallbackSeq) extLoadingFallback.value = false;
  }
}

const effectiveExtBytes = computed<number[]>(() =>
  props.activeBytes !== undefined ? props.activeBytes : fallbackExtBytes.value,
);

const effectiveSnippetBytes = computed<number[]>(() => {
  if (props.selectionBytes !== undefined) {
    return props.selectionBytes;
  }
  if (fallbackSelBytes.value.length > 0) return fallbackSelBytes.value;
  return effectiveExtBytes.value;
});

const extInspector = computed<HexExtendedInspector>(() =>
  inspectHexExtendedTypesSync(effectiveExtBytes.value, extLittleEndian.value),
);

const activeLeadByte = computed<number | null>(() =>
  effectiveExtBytes.value.length > 0 ? effectiveExtBytes.value[0] & 0xff : null,
);

const activeLeadByteHex = computed(() =>
  activeLeadByte.value != null
    ? `0x${activeLeadByte.value.toString(16).toUpperCase().padStart(2, '0')}`
    : '—',
);

const activeLeadByteBin = computed(() =>
  activeLeadByte.value != null
    ? `0b${activeLeadByte.value.toString(2).padStart(8, '0')}`
    : '—',
);

function formatFloat16Display(val: number | null): string {
  if (val === null) return '—';
  if (Number.isNaN(val)) return 'NaN';
  if (!Number.isFinite(val)) return val < 0 ? '-Infinity' : '+Infinity';
  if (Object.is(val, -0)) return '-0';
  return Number(val.toPrecision(6)).toString();
}

function flipLeadByteBit(bitIdxFromMsb: number) {
  const cur = activeLeadByte.value;
  if (cur === null) return;
  const bitPos = 7 - bitIdxFromMsb;
  const nextByte = (cur ^ (1 << bitPos)) & 0xff;
  if (props.activeBytes === undefined && fallbackExtBytes.value.length > 0) {
    const nextExt = [...fallbackExtBytes.value];
    nextExt[0] = nextByte;
    fallbackExtBytes.value = nextExt;
    if (fallbackSelBytes.value.length > 0) {
      const nextSel = [...fallbackSelBytes.value];
      nextSel[0] = nextByte;
      fallbackSelBytes.value = nextSel;
    }
  }
  emit('patch-byte', props.selectionSide, activeExtFileOffset.value, nextByte);
}

const codeSnippetFormat = ref<HexCodeSnippetFormat>('c_array');
const codeSnippetVarName = ref('data');
const expandSingleByteWindow = ref(false);

const snippetExportTargetBytes = computed<number[]>(() => {
  if (
    expandSingleByteWindow.value &&
    effectiveSnippetBytes.value.length <= 1 &&
    effectiveExtBytes.value.length > 1
  ) {
    return effectiveExtBytes.value;
  }
  return effectiveSnippetBytes.value;
});

const codeSnippetPreview = computed<string>(() => {
  const bytes = snippetExportTargetBytes.value;
  if (bytes.length === 0) return '';
  try {
    const varName = String(codeSnippetVarName.value ?? '').trim() || 'data';
    return exportHexSliceAsCodeSync(bytes, codeSnippetFormat.value, varName);
  } catch (err) {
    return String(err);
  }
});

interface ExtInspectorFieldItem {
  key: string;
  label: string;
  value: string | null;
  swatchColor?: string | null;
  hasAlphaSwatch?: boolean;
}

const extInspectorFields = computed<ExtInspectorFieldItem[]>(() => {
  const d = extInspector.value;
  return [
    { key: 'float16', label: 'Float16 (f16)', value: d.float16 !== null ? formatFloat16Display(d.float16) : null },
    { key: 'unix32', label: 'Unix Timestamp (32-bit UTC)', value: d.unixTs32Utc },
    { key: 'unix64', label: 'Unix Timestamp (64-bit UTC)', value: d.unixTs64Utc },
    { key: 'filetime', label: 'Windows FILETIME (UTC)', value: d.winFiletimeUtc },
    { key: 'rgb565', label: 'RGB565', value: d.rgb565Hex, swatchColor: d.rgb565Hex },
    {
      key: 'rgba8888',
      label: 'RGBA8888',
      value: d.rgba8888Hex,
      swatchColor: d.rgba8888Hex,
      hasAlphaSwatch: true,
    },
    { key: 'ipv4', label: 'IPv4', value: d.ipv4 },
    { key: 'ipv6', label: 'IPv6', value: d.ipv6 },
    { key: 'guid', label: 'GUID / UUID', value: d.guidUuid },
    { key: 'uleb128', label: 'ULEB128', value: d.uleb128 },
    { key: 'sleb128', label: 'SLEB128', value: d.sleb128 },
  ];
});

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
  } else if (activeTab.value === 'customTemplate' && !templateReport.value && !templateLoading.value && !templateError.value) {
    void runCustomTemplateParse();
  } else if (activeTab.value === 'disasm' && disasmInstructions.value.length === 0 && !disasmLoading.value) {
    void runDisassembly();
  } else if (activeTab.value === 'extInspector' && props.activeBytes === undefined && fallbackExtBytes.value.length === 0 && !extLoadingFallback.value) {
    void loadFallbackExtBytes();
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
    templateReport.value = null;
    templateError.value = null;
    disasmInstructions.value = [];
    disasmError.value = null;
    fallbackExtBytes.value = [];
    fallbackSelBytes.value = [];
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
    props.selectionSide,
  ],
  () => {
    if (activeTab.value === 'checksums' && checksumScope.value === 'selection') {
      if (selectionDebounce) clearTimeout(selectionDebounce);
      selectionDebounce = setTimeout(() => {
        selectionDebounce = null;
        void runChecksums();
      }, 240);
    } else if (activeTab.value === 'disasm') {
      if (disasmDebounce) clearTimeout(disasmDebounce);
      disasmDebounce = setTimeout(() => {
        disasmDebounce = null;
        void runDisassembly();
      }, 220);
    } else if (activeTab.value === 'extInspector' && props.activeBytes === undefined) {
      void loadFallbackExtBytes();
    }
  },
);

watch(disasmArch, () => {
  if (activeTab.value === 'disasm') {
    void runDisassembly();
  }
});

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
  else if (activeTab.value === 'strings') void runStrings();
  else if (activeTab.value === 'customTemplate') void runCustomTemplateParse();
  else if (activeTab.value === 'disasm') void runDisassembly();
  else if (props.activeBytes === undefined) void loadFallbackExtBytes();
}

onBeforeUnmount(() => {
  if (selectionDebounce) clearTimeout(selectionDebounce);
  if (stringsDebounce) clearTimeout(stringsDebounce);
  if (disasmDebounce) clearTimeout(disasmDebounce);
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
        <button
          :id="tabCustomTemplateId"
          type="button"
          role="tab"
          class="had-tab"
          data-testid="tab-hex-custom-template"
          :aria-selected="activeTab === 'customTemplate'"
          :tabindex="activeTab === 'customTemplate' ? 0 : -1"
          @click="activeTab = 'customTemplate'"
        >
          {{ tr('自定义结构模板', 'Custom Template') }}
          <span v-if="templateReport" class="had-tab-count">{{ templateReport.nodes.length }}</span>
        </button>
        <button
          :id="tabDisasmId"
          type="button"
          role="tab"
          class="had-tab"
          data-testid="tab-hex-disasm"
          :aria-selected="activeTab === 'disasm'"
          :tabindex="activeTab === 'disasm' ? 0 : -1"
          @click="activeTab = 'disasm'"
        >
          {{ tr('反汇编视图', 'Disassembly') }}
          <span v-if="disasmInstructions.length" class="had-tab-count">{{ disasmInstructions.length }}</span>
        </button>
        <button
          :id="tabExtInspectorId"
          type="button"
          role="tab"
          class="had-tab"
          data-testid="tab-hex-ext-inspector"
          :aria-selected="activeTab === 'extInspector'"
          :tabindex="activeTab === 'extInspector' ? 0 : -1"
          @click="activeTab = 'extInspector'"
        >
          {{ tr('高级检视与代码导出', 'Inspector & Export') }}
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

    <!-- Panel 4: Custom Struct Template -->
    <div
      v-show="activeTab === 'customTemplate'"
      role="tabpanel"
      class="had-panel"
      :aria-labelledby="tabCustomTemplateId"
      data-testid="had-panel-custom-template"
    >
      <div class="had-subbar">
        <div class="had-seg" role="group" :aria-label="tr('解析目标侧', 'Template target side')">
          <button
            type="button"
            class="had-seg-btn"
            data-testid="had-tpl-side-left"
            :class="{ active: templateSide === 'left' }"
            @click="setTemplateSide('left')"
          >
            {{ tr('左侧文件', 'Left') }}
          </button>
          <button
            type="button"
            class="had-seg-btn"
            data-testid="had-tpl-side-right"
            :class="{ active: templateSide === 'right' }"
            @click="setTemplateSide('right')"
          >
            {{ tr('右侧文件', 'Right') }}
          </button>
        </div>

        <button
          type="button"
          class="btn xs primary"
          data-testid="btn-hex-parse-template"
          :disabled="templateLoading"
          @click="runCustomTemplateParse"
        >
          <Icon name="play" :size="10" />
          {{ templateLoading ? tr('解析中…', 'Parsing…') : tr('解析结构', 'Parse Struct') }}
        </button>
        <button
          type="button"
          class="btn xs"
          :title="tr('恢复默认示例结构模板', 'Restore default sample header template')"
          @click="resetSampleTemplate"
        >
          {{ tr('示例模板', 'Sample') }}
        </button>

        <span v-if="templateReport" class="stat-pill blue mono">
          {{ templateReport.formatName }} · {{ templateReport.nodes.length }} {{ tr('字段', 'fields') }}
        </span>
        <span class="had-hint-inline">
          {{ tr('支持 u8/u16/u32/u64/i8..i64/f32/f64/ascii/utf8/bytes，点击字段可跳转偏移', 'Types: u8..u64, i8..i64, f32/f64, ascii, utf8, bytes · Click field to jump') }}
        </span>
      </div>

      <div class="had-tpl-split">
        <div class="had-tpl-editor-pane">
          <textarea
            v-model="templateJsonInput"
            class="had-tpl-textarea mono"
            data-testid="hex-custom-template-editor"
            spellcheck="false"
            :aria-label="tr('自定义 JSON 结构模板编辑器', 'Custom JSON struct template editor')"
            @keydown.ctrl.enter.prevent="runCustomTemplateParse"
            @keydown.meta.enter.prevent="runCustomTemplateParse"
          />
        </div>
        <div class="had-tpl-result-pane" data-testid="hex-custom-template-tree">
          <div v-if="templateLoading" class="had-empty">
            {{ tr('正在按模板解析二进制结构…', 'Parsing binary structure with custom template…') }}
          </div>
          <div v-else-if="templateError" class="had-empty had-error">
            {{ templateError }}
          </div>
          <div v-else-if="flatTemplateRows.length === 0" class="had-empty">
            {{ tr('点击「解析结构」运行自定义 JSON 模板并展示字段树', 'Click Parse Struct to decode fields from the JSON template') }}
          </div>
          <div v-else class="had-tpl-tree" role="tree">
            <div
              v-for="row in flatTemplateRows"
              :key="row.key"
              class="had-tpl-row"
              role="treeitem"
              tabindex="0"
              :aria-expanded="row.hasChildren ? row.isExpanded : undefined"
              :style="{ paddingInlineStart: `${8 + row.depth * 14}px` }"
              :title="`${row.node.name} (${row.node.fieldType}) @ ${fmtHexOff(row.node.offset)} [${row.node.length} B]`"
              @click="jumpToTemplateField(row.node)"
              @keydown.enter.prevent="jumpToTemplateField(row.node)"
            >
              <button
                v-if="row.hasChildren"
                type="button"
                class="had-tpl-toggle"
                :aria-label="row.node.name"
                @click.stop="toggleTemplateNode(row.key)"
              >
                {{ row.isExpanded ? '▾' : '▸' }}
              </button>
              <span v-else class="had-tpl-leaf" aria-hidden="true" />
              <span class="had-tpl-name">{{ row.node.name }}</span>
              <span class="had-enc-pill mono">{{ row.node.fieldType }}</span>
              <span class="had-off-link mono">{{ fmtHexOff(row.node.offset) }}</span>
              <span class="had-muted mono had-tpl-len">{{ row.node.length }}B</span>
              <span class="had-tpl-val mono" :title="row.node.valueDisplay">{{ row.node.valueDisplay }}</span>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- Panel 5: Disassembly View -->
    <div
      v-show="activeTab === 'disasm'"
      role="tabpanel"
      class="had-panel"
      :aria-labelledby="tabDisasmId"
      data-testid="had-panel-disasm"
    >
      <div class="had-subbar">
        <label :for="disasmArchSelectId" class="had-ctrl-lbl">
          {{ tr('指令集架构', 'Arch') }}
        </label>
        <select
          :id="disasmArchSelectId"
          v-model="disasmArch"
          class="select had-arch-select mono"
          data-testid="select-hex-disasm-arch"
        >
          <option value="x86_64">x86_64</option>
          <option value="wasm">WASM</option>
          <option value="arm64">ARM64</option>
        </select>

        <div class="had-seg" role="group" :aria-label="tr('反汇编目标侧', 'Disassembly target side')">
          <button
            type="button"
            class="had-seg-btn"
            data-testid="had-disasm-side-left"
            :class="{ active: disasmSide === 'left' }"
            @click="setDisasmSide('left')"
          >
            {{ tr('左侧', 'Left') }}
          </button>
          <button
            type="button"
            class="had-seg-btn"
            data-testid="had-disasm-side-right"
            :class="{ active: disasmSide === 'right' }"
            @click="setDisasmSide('right')"
          >
            {{ tr('右侧', 'Right') }}
          </button>
        </div>

        <span class="stat-pill mono">
          {{ fmtHexOff(disasmWindowBase) }} · {{ disasmWindowByteLen }} B
        </span>

        <button
          type="button"
          class="btn xs primary"
          data-testid="btn-hex-run-disasm"
          :disabled="disasmLoading"
          @click="runDisassembly"
        >
          <Icon name="play" :size="10" />
          {{ disasmLoading ? tr('反汇编中…', 'Decoding…') : tr('反汇编窗口', 'Disassemble') }}
        </button>

        <button
          type="button"
          class="btn xs"
          :disabled="disasmInstructions.length === 0"
          :title="tr('复制反汇编指令清单', 'Copy disassembly listing')"
          @click="copyDisasmListing"
        >
          <Icon name="copy" :size="11" />
          {{ tr('复制', 'Copy') }}
        </button>
      </div>

      <div class="had-scroll">
        <div v-if="disasmLoading" class="had-empty">
          {{ tr('正在反汇编当前字节窗口…', 'Disassembling active byte window…') }}
        </div>
        <div v-else-if="disasmError" class="had-empty had-error">
          {{ disasmError }}
        </div>
        <div v-else-if="disasmInstructions.length === 0" class="had-empty">
          {{ tr('当前偏移窗口无指令数据', 'No instructions decoded in the active byte window') }}
        </div>
        <table v-else class="had-table had-disasm-table mono" data-testid="hex-disasm-table">
          <thead>
            <tr>
              <th scope="col" class="col-dis-off">{{ tr('偏移', 'Offset') }}</th>
              <th scope="col" class="col-dis-bytes">{{ tr('机器码字节', 'Bytes') }}</th>
              <th scope="col" class="col-dis-mnem">{{ tr('助记符', 'Mnemonic') }}</th>
              <th scope="col">{{ tr('操作数', 'Operands') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="(insn, idx) in disasmInstructions"
              :key="`${insn.offset}-${idx}`"
              class="had-disasm-row"
              tabindex="0"
              :title="tr('点击跳转到该指令对应字节偏移', 'Click to jump to instruction byte offset')"
              @click="jumpToDisasmInsn(insn)"
              @keydown.enter.prevent="jumpToDisasmInsn(insn)"
            >
              <td class="col-dis-off">
                <span class="had-off-link">{{ fmtHexOff(insn.offset) }}</span>
              </td>
              <td class="col-dis-bytes had-dis-bytes">{{ insn.bytesHex }}</td>
              <td class="col-dis-mnem had-dis-mnem">{{ insn.mnemonic }}</td>
              <td class="had-dis-ops">{{ insn.operands || '—' }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Panel 6: Extended Data Inspector & Export Code Snippet -->
    <div
      v-show="activeTab === 'extInspector'"
      role="tabpanel"
      class="had-panel"
      :aria-labelledby="tabExtInspectorId"
      data-testid="had-panel-ext-inspector"
    >
      <div class="had-subbar">
        <span class="stat-pill blue mono">
          {{ selectionSide === 'right' ? 'R' : 'L' }}:{{ fmtHexOff(activeExtFileOffset) }}
          · {{ extInspector.byteCount }} B
        </span>
        <button
          type="button"
          class="btn xs"
          data-testid="btn-hex-ext-endian"
          :title="tr('切换大端/小端字节序解析', 'Toggle Little-Endian / Big-Endian decoding')"
          @click="toggleExtEndian"
        >
          {{ extLittleEndian ? tr('小端 (LE)', 'Little-Endian (LE)') : tr('大端 (BE)', 'Big-Endian (BE)') }}
        </button>
        <span v-if="activeLeadByte !== null" class="stat-pill mono">
          {{ activeLeadByteHex }} · {{ activeLeadByte }} · {{ activeLeadByteBin }}
        </span>
        <span class="had-hint-inline">
          {{ tr('点击 b7..b0 位开关可实时翻转当前字节位并暂存修改', 'Click b7..b0 bit switches to toggle bits on the active byte live') }}
        </span>
      </div>

      <div v-if="extLoadingFallback && effectiveExtBytes.length === 0" class="had-empty">
        {{ tr('正在读取当前偏移字节…', 'Reading bytes at active offset…') }}
      </div>
      <div v-else-if="effectiveExtBytes.length === 0" class="had-empty">
        {{ tr('当前偏移没有可检视的字节数据', 'No bytes available at the active offset') }}
      </div>
      <div v-else class="had-ext-split">
        <!-- Left: 8-bit Bitfield Flip + Extended Types -->
        <div class="had-ext-left">
          <div class="had-bitfield-box" data-testid="hex-ext-bitfield">
            <div class="had-bitfield-head">
              <strong>{{ tr('8-Bit 位翻转开关', '8-Bit Toggle Switches') }}</strong>
              <span class="mono had-muted">{{ activeLeadByteHex }} ({{ activeLeadByteBin }})</span>
            </div>
            <div class="had-bitfield-grid">
              <button
                v-for="(bitVal, idx) in extInspector.bitfield"
                :key="idx"
                type="button"
                role="switch"
                class="had-bit-btn mono"
                :class="{ on: bitVal }"
                :aria-checked="bitVal"
                :aria-label="`b${7 - idx}`"
                :data-testid="`btn-hex-bit-${7 - idx}`"
                :title="`${tr('点击翻转位', 'Click to flip bit')} b${7 - idx}`"
                @click="flipLeadByteBit(idx)"
              >
                <span class="had-bit-lbl">b{{ 7 - idx }}</span>
                <span class="had-bit-val">{{ bitVal ? '1' : '0' }}</span>
              </button>
            </div>
          </div>

          <div class="had-ext-grid" data-testid="hex-ext-types-grid">
            <div
              v-for="field in extInspectorFields"
              :key="field.key"
              class="had-ext-row"
              :data-testid="`hex-ext-field-${field.key}`"
            >
              <span class="had-ext-key">{{ field.label }}</span>
              <div class="had-ext-val-wrap">
                <span
                  v-if="field.swatchColor"
                  class="had-color-swatch"
                  :class="{ alpha: field.hasAlphaSwatch }"
                  :title="field.swatchColor"
                >
                  <span
                    class="had-color-swatch-fill"
                    :style="{ backgroundColor: field.swatchColor }"
                  />
                </span>
                <span class="had-ext-val mono" :class="{ muted: !field.value }" :title="field.value ?? ''">
                  {{ field.value ?? '—' }}
                </span>
                <button
                  v-if="field.value"
                  type="button"
                  class="btn xs ghost had-copy-btn"
                  :aria-label="`${tr('复制', 'Copy')} ${field.label}`"
                  :title="tr('复制解析值', 'Copy decoded value')"
                  @click="copyHashOrText(field.label, field.value)"
                >
                  <Icon name="copy" :size="11" />
                </button>
              </div>
            </div>
          </div>
        </div>

        <!-- Right: Export Selection as Code Snippet -->
        <div class="had-ext-right">
          <div class="had-code-bar">
            <label :for="codeFmtSelectId" class="had-ctrl-lbl">
              {{ tr('导出代码格式', 'Export Format') }}
            </label>
            <select
              :id="codeFmtSelectId"
              v-model="codeSnippetFormat"
              class="select had-arch-select"
              data-testid="select-hex-code-format"
            >
              <option value="c_array">{{ tr('C 数组', 'C Array') }}</option>
              <option value="rust_slice">{{ tr('字节切片 (u8)', 'Byte Slice (u8)') }}</option>
              <option value="python_bytes">{{ tr('Python 字节串', 'Python Bytes') }}</option>
              <option value="base64">Base64</option>
              <option value="hexdump">{{ tr('十六进制转储', 'Hex Dump') }}</option>
            </select>

            <label :for="codeVarInputId" class="had-ctrl-lbl">
              {{ tr('变量名', 'Var') }}
            </label>
            <input
              :id="codeVarInputId"
              v-model="codeSnippetVarName"
              class="input mono had-var-input"
              data-testid="input-hex-code-varname"
              placeholder="data"
              :disabled="codeSnippetFormat === 'base64' || codeSnippetFormat === 'hexdump'"
            />

            <label
              v-if="effectiveSnippetBytes.length <= 1 && effectiveExtBytes.length > 1"
              class="had-check-lbl"
            >
              <input v-model="expandSingleByteWindow" type="checkbox" />
              <span>{{ tr('16B 窗口', '16B Window') }}</span>
            </label>

            <span class="stat-pill mono">{{ snippetExportTargetBytes.length }} B</span>

            <button
              type="button"
              class="btn xs primary"
              style="margin-inline-start: auto"
              data-testid="btn-hex-copy-code-snippet"
              :disabled="!codeSnippetPreview"
              @click="copyHashOrText(tr('选区代码片段', 'Code Snippet'), codeSnippetPreview)"
            >
              <Icon name="copy" :size="11" />
              {{ tr('一键复制', 'Copy') }}
            </button>
          </div>
          <pre
            class="had-code-preview mono"
            data-testid="hex-code-snippet-preview"
          >{{ codeSnippetPreview }}</pre>
        </div>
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

/* Custom Struct Template Split */
.had-hint-inline {
  margin-inline-start: auto;
  font-size: 11px;
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.had-tpl-split {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: minmax(240px, 44%) minmax(280px, 1fr);
  overflow: hidden;
  background: var(--bg-panel);
}
.had-tpl-editor-pane {
  display: flex;
  flex-direction: column;
  min-height: 0;
  border-inline-end: 1px solid var(--border);
  background: var(--bg-input);
}
.had-tpl-textarea {
  flex: 1;
  min-height: 0;
  width: 100%;
  resize: none;
  border: none;
  outline: none;
  padding: 8px 10px;
  background: transparent;
  color: var(--text-primary);
  font-size: 11.5px;
  line-height: 1.45;
}
.had-tpl-result-pane {
  flex: 1;
  min-height: 0;
  overflow: auto;
}
.had-tpl-tree {
  display: flex;
  flex-direction: column;
}
.had-tpl-row {
  display: flex;
  align-items: center;
  gap: 6px;
  padding-top: 4px;
  padding-bottom: 4px;
  padding-inline-end: 10px;
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.6px;
  cursor: pointer;
}
.had-tpl-row:hover {
  background: var(--bg-hover);
}
.had-tpl-toggle {
  width: 16px;
  height: 16px;
  padding: 0;
  border: none;
  border-radius: 3px;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  flex-shrink: 0;
}
.had-tpl-leaf {
  width: 16px;
  flex-shrink: 0;
}
.had-tpl-name {
  font-weight: 600;
  color: var(--text-primary);
  white-space: nowrap;
}
.had-tpl-len {
  font-size: 10.8px;
  flex-shrink: 0;
}
.had-tpl-val {
  margin-inline-start: auto;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 48%;
}

/* Disassembly Table */
.had-arch-select {
  height: 22px;
  padding: 0 6px;
  font-size: 11.5px;
}
.had-disasm-table {
  font-size: 11.6px;
}
.col-dis-off {
  width: 104px;
}
.col-dis-bytes {
  width: 196px;
}
.col-dis-mnem {
  width: 120px;
}
.had-disasm-row {
  cursor: pointer;
}
.had-disasm-row:hover {
  background: var(--bg-hover);
}
.had-dis-bytes {
  color: var(--text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.had-dis-mnem {
  color: var(--accent-text);
  font-weight: 600;
}
.had-dis-ops {
  color: var(--text-primary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

/* Tab 6: Extended Data Inspector & Export Code Snippet */
.had-ext-split {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: minmax(290px, 50%) minmax(260px, 1fr);
  overflow: hidden;
  background: var(--bg-panel);
}
.had-ext-left {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-height: 0;
  overflow: auto;
  padding: 8px 10px;
  border-inline-end: 1px solid var(--border);
}
.had-bitfield-box {
  display: flex;
  flex-direction: column;
  gap: 5px;
  padding: 7px 8px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  flex-shrink: 0;
}
.had-bitfield-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 11.4px;
}
.had-bitfield-grid {
  display: grid;
  grid-template-columns: repeat(8, minmax(0, 1fr));
  gap: 4px;
}
.had-bit-btn {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 1px;
  padding: 4px 2px;
  border-radius: 5px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
  color: var(--text-secondary);
  cursor: pointer;
  transition: background 0.12s ease, border-color 0.12s ease, color 0.12s ease;
}
.had-bit-btn:hover {
  border-color: var(--accent);
  color: var(--text-primary);
}
.had-bit-btn.on {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent-text);
  font-weight: 700;
}
.had-bit-lbl {
  font-size: 9.5px;
  opacity: 0.78;
}
.had-bit-val {
  font-size: 12px;
  line-height: 1.1;
}
.had-ext-grid {
  display: flex;
  flex-direction: column;
  border: 1px solid var(--border-subtle);
  border-radius: 6px;
  overflow: hidden;
  background: var(--bg-surface);
}
.had-ext-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 4px 8px;
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.4px;
}
.had-ext-row:last-child {
  border-bottom: none;
}
.had-ext-key {
  color: var(--text-secondary);
  white-space: nowrap;
  flex-shrink: 0;
}
.had-ext-val-wrap {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  max-width: 68%;
}
.had-ext-val {
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  user-select: text;
}
.had-ext-val.muted {
  color: var(--text-muted);
}
.had-color-swatch {
  position: relative;
  display: inline-block;
  width: 15px;
  height: 15px;
  border-radius: 3px;
  border: 1px solid var(--border);
  overflow: hidden;
  flex-shrink: 0;
}
.had-color-swatch.alpha {
  background-image:
    linear-gradient(45deg, #888 25%, transparent 25%),
    linear-gradient(-45deg, #888 25%, transparent 25%),
    linear-gradient(45deg, transparent 75%, #888 75%),
    linear-gradient(-45deg, transparent 75%, #888 75%);
  background-size: 8px 8px;
  background-position: 0 0, 0 4px, 4px -4px, -4px 0;
}
.had-color-swatch-fill {
  display: block;
  width: 100%;
  height: 100%;
}
.had-ext-right {
  display: flex;
  flex-direction: column;
  min-height: 0;
  overflow: hidden;
}
.had-code-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-subtle);
  flex-wrap: wrap;
  flex-shrink: 0;
}
.had-var-input {
  width: 96px;
  height: 22px;
  padding: 0 6px;
  font-size: 11.4px;
}
.had-code-preview {
  flex: 1;
  min-height: 0;
  margin: 0;
  padding: 8px 10px;
  overflow: auto;
  background: var(--bg-input);
  color: var(--text-primary);
  font-size: 11.4px;
  line-height: 1.5;
  white-space: pre;
  user-select: text;
}
.mono {
  font-family: var(--font-mono);
}
</style>
