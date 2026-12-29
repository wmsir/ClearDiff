<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, watch } from 'vue';
import Icon from '../Icon.vue';
import { tr } from '../../i18n';
import { computeLineDetailAlignment } from '../../api/ipc';
import type { LineDetailAlignment, LineDetailChar } from '../../api/types';
import type { ExtendedDiffRow } from '../../utils/movedBlocks';

const LINE_DETAIL_RENDER_CAP = 512;

const props = defineProps<{
  activeRow: ExtendedDiffRow;
  showWhitespace?: boolean;
  computing?: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'copy-line', row: ExtendedDiffRow, direction: 'lr' | 'rl'): void;
  (e: 'jump-moved'): void;
}>();

const lineDetailMode = ref<'char' | 'hex'>('char');
const lineDetailAlign = shallowRef<LineDetailAlignment | null>(null);
const lineDetailShowFull = ref(false);

let lineDetailTimer: number | null = null;
let lineDetailSeq = 0;

function scheduleLineDetailAlignment() {
  if (lineDetailTimer != null) {
    window.clearTimeout(lineDetailTimer);
    lineDetailTimer = null;
  }
  const leftStr = props.activeRow.leftText ?? '';
  const rightStr = props.activeRow.rightText ?? '';
  const seq = ++lineDetailSeq;
  lineDetailTimer = window.setTimeout(() => {
    lineDetailTimer = null;
    void computeLineDetailAlignment(leftStr, rightStr)
      .then((res) => {
        if (seq !== lineDetailSeq) return;
        lineDetailAlign.value = res;
      })
      .catch(() => {
        if (seq !== lineDetailSeq) return;
        lineDetailAlign.value = null;
      });
  }, 40);
}

watch(
  () => [props.activeRow.rowIndex, props.activeRow.leftText, props.activeRow.rightText],
  () => {
    lineDetailShowFull.value = false;
    scheduleLineDetailAlignment();
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  if (lineDetailTimer != null) {
    window.clearTimeout(lineDetailTimer);
    lineDetailTimer = null;
  }
});

const lineDetailCharTotal = computed(() => {
  const al = lineDetailAlign.value;
  if (!al) return 0;
  return Math.max(al.leftChars.length, al.rightChars.length);
});

const lineDetailCharPairs = computed(() => {
  const al = lineDetailAlign.value;
  if (!al) return [];
  const total = Math.max(al.leftChars.length, al.rightChars.length);
  const limit = lineDetailShowFull.value ? total : Math.min(total, LINE_DETAIL_RENDER_CAP);
  const out: Array<{ idx: number; left: LineDetailChar | null; right: LineDetailChar | null }> = [];
  for (let i = 0; i < limit; i++) {
    out.push({
      idx: i,
      left: al.leftChars[i] ?? null,
      right: al.rightChars[i] ?? null,
    });
  }
  return out;
});

const lineDetailByteTotal = computed(() => {
  const al = lineDetailAlign.value;
  if (!al) return 0;
  return Math.max(al.leftHexBytes.length, al.rightHexBytes.length);
});

const lineDetailBytePairs = computed(() => {
  const al = lineDetailAlign.value;
  if (!al) return [];
  const total = Math.max(al.leftHexBytes.length, al.rightHexBytes.length);
  const limit = lineDetailShowFull.value ? total : Math.min(total, LINE_DETAIL_RENDER_CAP);
  const out: Array<{
    idx: number;
    left: LineDetailAlignment['leftHexBytes'][number] | null;
    right: LineDetailAlignment['rightHexBytes'][number] | null;
  }> = [];
  for (let i = 0; i < limit; i++) {
    out.push({
      idx: i,
      left: al.leftHexBytes[i] ?? null,
      right: al.rightHexBytes[i] ?? null,
    });
  }
  return out;
});

function formatDetailCharTitle(cell: LineDetailChar | null): string {
  if (!cell || cell.ch === null) return tr('对齐占位空位', 'Aligned gap');
  const cp = cell.codepoint != null ? `U+${cell.codepoint.toString(16).toUpperCase().padStart(4, '0')}` : '';
  const tag = cell.invisibleTag ? ` [${cell.invisibleTag}]` : '';
  return `${cp}${tag} · ${cell.utf8Hex}`.trim();
}

function displayDetailChar(cell: LineDetailChar | null): string {
  if (!cell || cell.ch === null) return '';
  if (cell.invisibleTag) return cell.invisibleTag;
  if (cell.ch === ' ') return props.showWhitespace ? '·' : ' ';
  return cell.ch;
}
</script>

<template>
  <div class="line-detail-panel" data-testid="line-detail-panel">
    <div class="ld-header">
      <div class="ld-header-left">
        <span>{{ tr('行详情标尺', 'Line Details') }}</span>
        <div class="view-segmented ld-mode-seg" role="group">
          <button
            type="button"
            class="seg-btn"
            data-testid="btn-ld-mode-char"
            :class="{ active: lineDetailMode === 'char' }"
            @click="lineDetailMode = 'char'"
          >
            {{ tr('字符对齐', 'Char') }}
          </button>
          <button
            type="button"
            class="seg-btn"
            data-testid="btn-ld-mode-hex"
            :class="{ active: lineDetailMode === 'hex' }"
            @click="lineDetailMode = 'hex'"
          >
            {{ tr('十六进制字节', 'Hex') }}
          </button>
        </div>
        <span class="ld-hint">{{ tr('（双击正文行可实时编辑）', '(Double-click any code line to edit)') }}</span>
        <button
          v-if="activeRow.leftMovedId != null || activeRow.rightMovedId != null"
          type="button"
          class="btn sm moved-btn"
          @click="emit('jump-moved')"
        >
          ⇄ {{ tr('跳转到移动位置', 'Go to moved block') }}
        </button>
      </div>
      <div class="ld-header-actions">
        <button
          type="button"
          class="btn sm"
          :disabled="activeRow.kind === 'equal' || computing"
          :title="tr('仅将当前选中行从左侧复制到右侧', 'Copy only active line Left → Right')"
          @click="emit('copy-line', activeRow, 'lr')"
        >
          {{ tr('复制当前行 L→R', 'Copy Line L→R') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :disabled="activeRow.kind === 'equal' || computing"
          :title="tr('仅将当前选中行从右侧复制到左侧', 'Copy only active line Right → Left')"
          @click="emit('copy-line', activeRow, 'rl')"
        >
          {{ tr('复制当前行 R→L', 'Copy Line R→L') }}
        </button>
        <span style="color: var(--text-muted)">
          {{ tr('左行', 'L') }} {{ activeRow.leftLineNo ?? '-' }} · {{ tr('右行', 'R') }} {{ activeRow.rightLineNo ?? '-' }}
        </span>
        <button
          type="button"
          class="btn xs ghost"
          :title="`${tr('收起行详情标尺', 'Hide Line Details')} (Alt+D)`"
          :aria-label="tr('收起行详情标尺', 'Hide Line Details')"
          @click="emit('close')"
        >
          <Icon name="close" :size="12" />
        </button>
      </div>
    </div>

    <!-- Invisible / Homoglyph / Full-width Warning Strip -->
    <div
      v-if="lineDetailAlign && lineDetailAlign.invisibleWarnings.length > 0"
      class="ld-warn-strip"
      data-testid="ld-invisible-warnings"
    >
      <span
        v-for="(w, wi) in lineDetailAlign.invisibleWarnings"
        :key="wi"
        class="ld-warn-pill"
      >
        ⚠ {{ w }}
      </span>
    </div>

    <!-- Char Alignment Ruler Mode -->
    <div v-if="lineDetailMode === 'char'" class="ld-ruler-wrap" data-testid="ld-char-ruler">
      <div class="ld-gutter-stack">
        <span class="ld-tag left">L</span>
        <span class="ld-tag right">R</span>
      </div>
      <div class="ld-ruler-scroll selectable">
        <div
          v-for="pair in lineDetailCharPairs"
          :key="pair.idx"
          class="ld-col-pair"
        >
          <span
            class="ld-cell left"
            :class="{
              changed: pair.left?.changed,
              gap: !pair.left || pair.left.ch === null,
              inv: Boolean(pair.left?.invisibleTag),
            }"
            :title="formatDetailCharTitle(pair.left)"
          >
            <span v-if="pair.left?.invisibleTag" class="ld-inv-tag">{{ pair.left.invisibleTag }}</span>
            <template v-else>{{ displayDetailChar(pair.left) || '\u00A0' }}</template>
          </span>
          <span
            class="ld-cell right"
            :class="{
              changed: pair.right?.changed,
              gap: !pair.right || pair.right.ch === null,
              inv: Boolean(pair.right?.invisibleTag),
            }"
            :title="formatDetailCharTitle(pair.right)"
          >
            <span v-if="pair.right?.invisibleTag" class="ld-inv-tag">{{ pair.right.invisibleTag }}</span>
            <template v-else>{{ displayDetailChar(pair.right) || '\u00A0' }}</template>
          </span>
        </div>
        <button
          v-if="!lineDetailShowFull && lineDetailCharTotal > LINE_DETAIL_RENDER_CAP"
          type="button"
          class="btn xs ld-more-btn"
          @click="lineDetailShowFull = true"
        >
          +{{ lineDetailCharTotal - LINE_DETAIL_RENDER_CAP }} {{ tr('展开全部', 'Show all') }}
        </button>
      </div>
    </div>

    <!-- Hex Byte Inspector Ruler Mode -->
    <div v-else class="ld-ruler-wrap" data-testid="ld-hex-ruler">
      <div class="ld-gutter-stack hex">
        <span class="ld-tag left">L</span>
        <span class="ld-tag right">R</span>
      </div>
      <div class="ld-ruler-scroll selectable">
        <div
          v-for="bp in lineDetailBytePairs"
          :key="bp.idx"
          class="ld-hex-pair"
          :class="{ 'hex-group-sep': bp.idx > 0 && bp.idx % 8 === 0 }"
        >
          <span
            class="ld-hex-cell left"
            :class="{ changed: bp.left?.changed, gap: !bp.left || bp.left.byte === null }"
            :title="bp.left && bp.left.byte !== null ? `0x${bp.left.hex} (${bp.left.ascii})` : ''"
          >
            <span class="ld-hex-byte">{{ bp.left?.hex || '--' }}</span>
            <span class="ld-hex-asc">{{ bp.left?.ascii || ' ' }}</span>
          </span>
          <span
            class="ld-hex-cell right"
            :class="{ changed: bp.right?.changed, gap: !bp.right || bp.right.byte === null }"
            :title="bp.right && bp.right.byte !== null ? `0x${bp.right.hex} (${bp.right.ascii})` : ''"
          >
            <span class="ld-hex-byte">{{ bp.right?.hex || '--' }}</span>
            <span class="ld-hex-asc">{{ bp.right?.ascii || ' ' }}</span>
          </span>
        </div>
        <button
          v-if="!lineDetailShowFull && lineDetailByteTotal > LINE_DETAIL_RENDER_CAP"
          type="button"
          class="btn xs ld-more-btn"
          @click="lineDetailShowFull = true"
        >
          +{{ lineDetailByteTotal - LINE_DETAIL_RENDER_CAP }} {{ tr('展开全部', 'Show all') }}
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
@media print {
  .line-detail-panel {
    display: none !important;
  }
}

.view-segmented {
  display: inline-flex;
  align-items: center;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: 5px;
  padding: 1px;
  gap: 1px;
}

.seg-btn {
  height: 20px;
  padding: 0 7px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 11.2px;
  cursor: pointer;
  white-space: nowrap;
  transition: background 0.12s ease, color 0.12s ease;
}

.seg-btn:hover {
  color: var(--text-primary);
}

.seg-btn.active {
  background: var(--accent-soft);
  color: var(--accent);
  font-weight: 600;
}

.moved-btn {
  border-color: var(--diff-moved, #0f9f9a);
  color: var(--diff-moved, #0f9f9a);
}

.line-detail-panel {
  border-top: 1px solid var(--border);
  background: var(--bg-surface);
  flex-shrink: 0;
}

.ld-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 3px 10px;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
}

.ld-header-left {
  display: flex;
  align-items: center;
  gap: 6px;
}

.ld-hint {
  font-weight: 400;
  color: var(--text-muted);
}

.ld-header-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}

.ld-tag {
  font-size: 11px;
  font-weight: 700;
  padding: 0 5px;
  border-radius: 3px;
  flex-shrink: 0;
}

.ld-tag.left {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}

.ld-tag.right {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}

.ld-mode-seg {
  margin-left: 4px;
}

.ld-warn-strip {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 5px;
  padding: 3px 10px;
  background: var(--diff-amber-bg);
  border-bottom: 1px solid var(--border-subtle);
}

.ld-warn-pill {
  font-size: 11px;
  font-weight: 600;
  color: var(--diff-amber);
  padding: 0 6px;
  border-radius: 8px;
  background: var(--bg-panel);
  border: 1px solid color-mix(in srgb, var(--diff-amber) 50%, var(--border));
}

.ld-ruler-wrap {
  display: flex;
  align-items: stretch;
  min-height: 44px;
  background: var(--bg-panel);
}

.ld-gutter-stack {
  display: flex;
  flex-direction: column;
  justify-content: space-around;
  align-items: center;
  width: 28px;
  padding: 2px 4px;
  background: var(--bg-gutter);
  border-right: 1px solid var(--border);
  flex-shrink: 0;
}

.ld-ruler-scroll {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: stretch;
  overflow-x: auto;
  overflow-y: hidden;
  padding: 2px 6px;
  font-family: var(--font-mono);
  font-size: 12px;
  line-height: 1.4;
}

.ld-col-pair {
  display: inline-flex;
  flex-direction: column;
  flex-shrink: 0;
}

.ld-cell {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 1ch;
  min-height: 19px;
  padding: 0 1px;
  white-space: pre;
  border-bottom: 1px solid var(--border-subtle);
}

.ld-cell.right {
  border-bottom: none;
}

.ld-cell.left.changed {
  background: var(--diff-red-inline);
  color: var(--text-primary);
  font-weight: 600;
}

.ld-cell.right.changed {
  background: var(--diff-green-inline);
  color: var(--text-primary);
  font-weight: 600;
}

.ld-cell.gap {
  background: var(--hatch-bg);
  opacity: 0.55;
}

.ld-inv-tag {
  display: inline-block;
  padding: 0 4px;
  margin: 0 1px;
  border-radius: 3px;
  font-size: 9.5px;
  font-weight: 700;
  line-height: 15px;
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
  border: 1px solid color-mix(in srgb, var(--diff-amber) 55%, var(--border));
}

.ld-hex-pair {
  display: inline-flex;
  flex-direction: column;
  flex-shrink: 0;
  margin-right: 3px;
}

.ld-hex-pair.hex-group-sep {
  padding-left: 6px;
  border-left: 1px dashed var(--border);
}

.ld-hex-cell {
  display: inline-flex;
  align-items: baseline;
  gap: 2px;
  padding: 1px 3px;
  border-radius: 2px;
  font-size: 11px;
  border-bottom: 1px solid var(--border-subtle);
}

.ld-hex-cell.right {
  border-bottom: none;
}

.ld-hex-cell.left.changed {
  background: var(--diff-red-inline);
  font-weight: 700;
}

.ld-hex-cell.right.changed {
  background: var(--diff-green-inline);
  font-weight: 700;
}

.ld-hex-cell.gap {
  opacity: 0.45;
}

.ld-hex-asc {
  font-size: 10px;
  color: var(--text-muted);
}

.ld-more-btn {
  align-self: center;
  margin-left: 8px;
  flex-shrink: 0;
}
</style>
