<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { t } from '../i18n';
import { findHexPattern, patchHexFile, pickFile, readHexPage, scanHexDiff } from '../api/ipc';
import type { HexBytePatch, HexPageResult, HexScanSummary } from '../api/types';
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

const PAGE_SIZE = 2048; // 128 rows x 16 bytes per page for crisp 60fps
const leftPathIn = ref(props.leftPath);
const rightPathIn = ref(props.rightPath);
const summary = ref<HexScanSummary | null>(null);
const page = ref<HexPageResult | null>(null);
const currentOffset = ref(0);
const selectedAbsOffset = ref<number>(0);
const activeRangeIdx = ref(-1);
const gotoHexInput = ref('0x00000000');
const findHexInput = ref('');
const pendingLeftPatches = ref<Map<number, number>>(new Map());
const pendingRightPatches = ref<Map<number, number>>(new Map());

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
      void loadAll();
    }
  },
);

async function loadAll() {
  const l = leftPathIn.value.trim();
  const r = rightPathIn.value.trim();
  if (!l || !r) {
    if (l || r) {
      emit('update-paths', l, r);
      emit('status', '十六进制对比 · 请继续选择或拖入另一侧二进制文件');
    }
    return;
  }
  emit('update-paths', l, r);
  try {
    summary.value = await scanHexDiff(l, r);
    currentOffset.value = 0;
    pendingLeftPatches.value.clear();
    pendingRightPatches.value.clear();
    await loadPage(0);
    emit(
      'status',
      `十六进制对比 · 左 ${formatBytes(summary.value.leftSize)} / 右 ${formatBytes(summary.value.rightSize)} · 差异字节 ${summary.value.diffBytes} (${summary.value.diffRanges.length} 段)`,
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function loadPage(offset: number) {
  const aligned = Math.max(0, Math.floor(offset / 16) * 16);
  currentOffset.value = aligned;
  page.value = await readHexPage(leftPathIn.value.trim(), rightPathIn.value.trim(), aligned, PAGE_SIZE);
}

async function browseSide(side: 'left' | 'right') {
  const picked = await pickFile(side === 'left' ? '选择左侧二进制文件' : '选择右侧二进制文件');
  if (!picked) return;
  if (side === 'left') leftPathIn.value = picked;
  else rightPathIn.value = picked;
  emit('update-paths', leftPathIn.value.trim(), rightPathIn.value.trim());
  if (leftPathIn.value.trim() && rightPathIn.value.trim()) {
    await loadAll();
  }
}

function getEffectiveByte(side: 'left' | 'right', absOffset: number): number | null {
  if (!page.value) return null;
  const rel = absOffset - page.value.offset;
  if (rel < 0 || rel >= page.value.pageSize) return null;
  const patchMap = side === 'left' ? pendingLeftPatches.value : pendingRightPatches.value;
  if (patchMap.has(absOffset)) return patchMap.get(absOffset)!;
  const arr = side === 'left' ? page.value.leftBytes : page.value.rightBytes;
  return rel < arr.length ? arr[rel] : null;
}

const rows = computed(() => {
  if (!page.value) return [];
  const maxPageLen = Math.max(page.value.leftBytes.length, page.value.rightBytes.length);
  const rowCount = Math.ceil(maxPageLen / 16);
  const out: Array<{
    offset: number;
    leftCells: Array<number | null>;
    rightCells: Array<number | null>;
    diffs: boolean[];
  }> = [];
  for (let r = 0; r < rowCount; r++) {
    const rowOff = page.value.offset + r * 16;
    const leftCells: Array<number | null> = [];
    const rightCells: Array<number | null> = [];
    const diffs: boolean[] = [];
    for (let c = 0; c < 16; c++) {
      const abs = rowOff + c;
      const lb = getEffectiveByte('left', abs);
      const rb = getEffectiveByte('right', abs);
      leftCells.push(lb);
      rightCells.push(rb);
      diffs.push(lb !== rb);
    }
    out.push({ offset: rowOff, leftCells, rightCells, diffs });
  }
  return out;
});

function toHex(b: number | null): string {
  if (b == null) return '  ';
  return b.toString(16).toUpperCase().padStart(2, '0');
}

function toAscii(b: number | null): string {
  if (b == null) return ' ';
  return b >= 0x20 && b <= 0x7e ? String.fromCharCode(b) : '.';
}

function toOffsetHex(n: number): string {
  return n.toString(16).toUpperCase().padStart(8, '0');
}

async function jumpDiffRange(step: 1 | -1) {
  const ranges = summary.value?.diffRanges ?? [];
  if (ranges.length === 0) return;
  let next = activeRangeIdx.value + step;
  if (next >= ranges.length) next = 0;
  if (next < 0) next = ranges.length - 1;
  activeRangeIdx.value = next;
  const off = ranges[next].startOffset;
  selectedAbsOffset.value = off;
  await loadPage(Math.floor(off / PAGE_SIZE) * PAGE_SIZE);
}

async function doGotoOffset() {
  const clean = gotoHexInput.value.trim().replace(/^0x/i, '');
  const val = parseInt(clean, 16);
  if (Number.isNaN(val) || val < 0) return;
  selectedAbsOffset.value = val;
  await loadPage(Math.floor(val / PAGE_SIZE) * PAGE_SIZE);
}

async function doFindHex() {
  const raw = findHexInput.value.trim();
  if (!raw || !leftPathIn.value) return;
  // Support space-separated hex bytes like "DE AD BE EF" OR ASCII string
  let pattern: number[];
  if (/^([0-9a-fA-F]{2}\s*)+$/.test(raw)) {
    pattern = raw.split(/\s+/).filter(Boolean).map((h) => parseInt(h, 16));
  } else {
    pattern = Array.from(new TextEncoder().encode(raw));
  }
  const hit = await findHexPattern(leftPathIn.value, pattern, selectedAbsOffset.value + 1);
  if (hit != null) {
    selectedAbsOffset.value = hit;
    await loadPage(Math.floor(hit / PAGE_SIZE) * PAGE_SIZE);
    emit('notify', `在偏移 0x${toOffsetHex(hit)} 找到匹配`, 'success');
  } else {
    emit('notify', '未找到匹配字节序列', 'info');
  }
}

function editByte(side: 'left' | 'right', absOffset: number) {
  const cur = getEffectiveByte(side, absOffset);
  const input = window.prompt(
    `修改${side === 'left' ? '左侧' : '右侧'} 偏移 0x${toOffsetHex(absOffset)} 的字节值 (00-FF):`,
    cur != null ? toHex(cur) : '00',
  );
  if (input == null) return;
  const parsed = parseInt(input.trim(), 16);
  if (Number.isNaN(parsed) || parsed < 0 || parsed > 255) {
    emit('notify', '请输入合法的十六进制字节 (00–FF)', 'error');
    return;
  }
  if (side === 'left') {
    const next = new Map(pendingLeftPatches.value);
    next.set(absOffset, parsed);
    pendingLeftPatches.value = next;
  } else {
    const next = new Map(pendingRightPatches.value);
    next.set(absOffset, parsed);
    pendingRightPatches.value = next;
  }
}

function copySelectedByte(direction: 'lr' | 'rl') {
  const off = selectedAbsOffset.value;
  if (direction === 'lr') {
    const val = getEffectiveByte('left', off);
    if (val == null) return;
    const next = new Map(pendingRightPatches.value);
    next.set(off, val);
    pendingRightPatches.value = next;
  } else {
    const val = getEffectiveByte('right', off);
    if (val == null) return;
    const next = new Map(pendingLeftPatches.value);
    next.set(off, val);
    pendingLeftPatches.value = next;
  }
}

async function savePatches(side: 'left' | 'right') {
  const map = side === 'left' ? pendingLeftPatches.value : pendingRightPatches.value;
  const path = (side === 'left' ? leftPathIn.value : rightPathIn.value).trim();
  if (map.size === 0 || !path) return;
  const patches: HexBytePatch[] = Array.from(map.entries()).map(([offset, value]) => ({ offset, value }));
  try {
    await patchHexFile(path, patches);
    emit('notify', `已写入 ${patches.length} 处字节修改`, 'success');
    await loadAll();
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// Live Multi-Type Data Inspector for selected byte offset
const inspector = computed(() => {
  const readBytes = (side: 'left' | 'right'): Uint8Array => {
    const buf = new Uint8Array(8);
    let len = 0;
    for (let i = 0; i < 8; i++) {
      const b = getEffectiveByte(side, selectedAbsOffset.value + i);
      if (b == null) break;
      buf[i] = b;
      len++;
    }
    return buf.subarray(0, len);
  };
  const decode = (bytes: Uint8Array) => {
    if (bytes.length === 0) return null;
    const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    return {
      u8: bytes[0],
      i8: dv.getInt8(0),
      bin: bytes[0].toString(2).padStart(8, '0'),
      u16le: bytes.length >= 2 ? dv.getUint16(0, true) : null,
      u32le: bytes.length >= 4 ? dv.getUint32(0, true) : null,
      f32le: bytes.length >= 4 ? dv.getFloat32(0, true).toPrecision(6) : null,
    };
  };
  return {
    offsetHex: `0x${toOffsetHex(selectedAbsOffset.value)}`,
    left: decode(readBytes('left')),
    right: decode(readBytes('right')),
  };
});

const totalPages = computed(() => Math.max(1, Math.ceil((summary.value?.maxSize ?? 0) / PAGE_SIZE)));
const currentPageNum = computed(() => Math.floor(currentOffset.value / PAGE_SIZE) + 1);

onMounted(() => {
  if (leftPathIn.value.trim() && rightPathIn.value.trim()) void loadAll();
});
</script>

<template>
  <div class="session-view">
    <div class="session-toolbar">
      <button class="btn primary sm" @click="loadAll">
        <Icon name="refresh" :size="13" /> {{ t('compare') }}
      </button>
      <div class="toolbar-sep" />
      <button class="btn sm" :disabled="!summary || summary.diffRanges.length === 0" @click="jumpDiffRange(-1)">
        <Icon name="arrowUp" :size="13" /> {{ t('prevDiff') }}
      </button>
      <button class="btn sm" :disabled="!summary || summary.diffRanges.length === 0" @click="jumpDiffRange(1)">
        <Icon name="arrowDown" :size="13" /> {{ t('nextDiff') }}
      </button>
      <div class="toolbar-sep" />
      <input v-model="gotoHexInput" class="input mono" style="width: 112px" placeholder="0x00000000" @keydown.enter="doGotoOffset" />
      <button class="btn sm" @click="doGotoOffset">跳转偏移</button>
      <input v-model="findHexInput" class="input mono" style="width: 150px" placeholder="查找 Hex/ASCII..." @keydown.enter="doFindHex" />
      <button class="btn sm" @click="doFindHex">{{ t('find') }}</button>
      <div class="toolbar-sep" />
      <button class="btn sm" @click="copySelectedByte('lr')">复制字节 →</button>
      <button class="btn sm" @click="copySelectedByte('rl')">← 复制字节</button>
      <button class="btn sm" :disabled="pendingLeftPatches.size === 0" @click="savePatches('left')">
        保存左侧 ({{ pendingLeftPatches.size }})
      </button>
      <button class="btn sm" :disabled="pendingRightPatches.size === 0" @click="savePatches('right')">
        保存右侧 ({{ pendingRightPatches.size }})
      </button>

      <div style="flex: 1" />
      <button class="btn sm" :disabled="currentOffset === 0" @click="loadPage(currentOffset - PAGE_SIZE)">上一页</button>
      <span style="font-size: 11.5px; color: var(--text-secondary)">
        页 {{ currentPageNum }} / {{ totalPages }}
      </span>
      <button
        class="btn sm"
        :disabled="!summary || currentOffset + PAGE_SIZE >= summary.maxSize"
        @click="loadPage(currentOffset + PAGE_SIZE)"
      >下一页</button>
    </div>

    <div class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input v-model="leftPathIn" class="input mono" placeholder="左侧二进制文件路径..." @keydown.enter="loadAll" />
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <Icon name="hexCompare" :size="15" />
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input v-model="rightPathIn" class="input mono" placeholder="右侧二进制文件路径..." @keydown.enter="loadAll" />
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
    </div>

    <!-- Dual Hex + ASCII Grid -->
    <div v-if="page" class="hex-scroll">
      <div class="hex-row header">
        <div class="hx-off">Offset</div>
        <div class="hx-bytes">00 01 02 03 04 05 06 07  08 09 0A 0B 0C 0D 0E 0F</div>
        <div class="hx-ascii">ASCII (Left)</div>
        <div class="hx-div" />
        <div class="hx-bytes">00 01 02 03 04 05 06 07  08 09 0A 0B 0C 0D 0E 0F</div>
        <div class="hx-ascii">ASCII (Right)</div>
      </div>

      <div v-for="row in rows" :key="row.offset" class="hex-row">
        <div class="hx-off">{{ toOffsetHex(row.offset) }}</div>

        <!-- Left Hex Bytes -->
        <div class="hx-bytes">
          <span
            v-for="(b, idx) in row.leftCells"
            :key="idx"
            class="hx-b"
            :class="{
              diff: row.diffs[idx],
              sel: selectedAbsOffset === row.offset + idx,
              gap: idx === 8,
              dirty: pendingLeftPatches.has(row.offset + idx),
            }"
            @click="selectedAbsOffset = row.offset + idx"
            @dblclick="editByte('left', row.offset + idx)"
            title="双击修改字节"
          >{{ toHex(b) }}</span>
        </div>

        <!-- Left ASCII -->
        <div class="hx-ascii">
          <span
            v-for="(b, idx) in row.leftCells"
            :key="idx"
            :class="{ diff: row.diffs[idx], sel: selectedAbsOffset === row.offset + idx }"
            @click="selectedAbsOffset = row.offset + idx"
          >{{ toAscii(b) }}</span>
        </div>

        <div class="hx-div" />

        <!-- Right Hex Bytes -->
        <div class="hx-bytes">
          <span
            v-for="(b, idx) in row.rightCells"
            :key="idx"
            class="hx-b"
            :class="{
              diff: row.diffs[idx],
              sel: selectedAbsOffset === row.offset + idx,
              gap: idx === 8,
              dirty: pendingRightPatches.has(row.offset + idx),
            }"
            @click="selectedAbsOffset = row.offset + idx"
            @dblclick="editByte('right', row.offset + idx)"
            title="双击修改字节"
          >{{ toHex(b) }}</span>
        </div>

        <!-- Right ASCII -->
        <div class="hx-ascii">
          <span
            v-for="(b, idx) in row.rightCells"
            :key="idx"
            :class="{ diff: row.diffs[idx], sel: selectedAbsOffset === row.offset + idx }"
            @click="selectedAbsOffset = row.offset + idx"
          >{{ toAscii(b) }}</span>
        </div>
      </div>
    </div>

    <div v-else class="empty-state">
      <Icon name="hexCompare" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('hexCompare') }}</div>
      <div>选择任意二进制文件进行分页字节对比（双击任意字节即可原地编辑并保存）</div>
    </div>

    <!-- Bottom Multi-Type Data Inspector -->
    <div v-if="page" class="hex-inspector">
      <span class="stat-pill blue">{{ t('dataInspector') }} @ {{ inspector.offsetHex }}</span>
      <span v-if="inspector.left" class="insp-group">
        <strong>L:</strong>
        UInt8={{ inspector.left.u8 }} · Int8={{ inspector.left.i8 }} · Bin={{ inspector.left.bin }}
        <template v-if="inspector.left.u16le != null"> · UInt16={{ inspector.left.u16le }}</template>
        <template v-if="inspector.left.u32le != null"> · UInt32={{ inspector.left.u32le }}</template>
        <template v-if="inspector.left.f32le != null"> · Float32={{ inspector.left.f32le }}</template>
      </span>
      <span v-if="inspector.right" class="insp-group">
        <strong>R:</strong>
        UInt8={{ inspector.right.u8 }} · Int8={{ inspector.right.i8 }} · Bin={{ inspector.right.bin }}
        <template v-if="inspector.right.u16le != null"> · UInt16={{ inspector.right.u16le }}</template>
        <template v-if="inspector.right.u32le != null"> · UInt32={{ inspector.right.u32le }}</template>
      </span>
    </div>
  </div>
</template>

<style scoped>
.hex-scroll {
  flex: 1;
  overflow: auto;
  font-family: var(--font-mono);
  font-size: 12.2px;
  background: var(--bg-panel);
}
.hex-row {
  display: grid;
  grid-template-columns: 82px auto 136px 8px auto 136px;
  align-items: center;
  padding: 2px 10px;
  border-bottom: 1px solid var(--border-subtle);
  white-space: pre;
}
.hex-row.header {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  font-weight: 600;
  padding: 5px 10px;
  border-bottom: 1px solid var(--border);
}
.hx-off {
  color: var(--text-muted);
}
.hx-bytes {
  display: flex;
  gap: 4px;
}
.hx-b {
  display: inline-block;
  width: 20px;
  text-align: center;
  border-radius: 3px;
  cursor: pointer;
}
.hx-b.gap {
  margin-left: 8px;
}
.hx-b.diff,
.hx-ascii .diff {
  background: var(--diff-red-bg);
  color: var(--diff-red);
  font-weight: 700;
}
.hx-b.sel,
.hx-ascii .sel {
  outline: 1px solid var(--accent);
  background: var(--accent-soft);
}
.hx-b.dirty {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.hx-ascii {
  padding-left: 10px;
  letter-spacing: 0.5px;
  color: var(--text-secondary);
}
.hx-div {
  height: 100%;
  border-left: 1px solid var(--border);
}
.hex-inspector {
  display: flex;
  align-items: center;
  gap: 14px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-top: 1px solid var(--border);
  font-family: var(--font-mono);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.insp-group {
  color: var(--text-secondary);
}
</style>
