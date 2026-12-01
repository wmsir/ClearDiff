<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { t } from '../i18n';
import { compareTableFiles, pickFile, saveExportReport } from '../api/ipc';
import type { TableCompareOptions, TableCompareResult } from '../api/types';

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
const loading = ref(false);
const result = ref<TableCompareResult | null>(null);
const filterMode = ref<'all' | 'diffs' | 'same'>('all');
const delimiter = ref<string>('');
const hasHeader = ref(true);
const keyCols = ref<number[]>([0]);
const ignoreCase = ref(false);
const ignoreWhitespace = ref(true);
const numericTol = ref<string>('');
const leftSheet = ref<string>('');
const rightSheet = ref<string>('');

watch(
  () => [props.leftPath, props.rightPath],
  ([l, r]) => {
    let changed = false;
    const nextL = (l ?? '').trim();
    const nextR = (r ?? '').trim();
    if (nextL && nextL !== leftPathIn.value.trim()) {
      leftPathIn.value = nextL;
      leftSheet.value = '';
      changed = true;
    }
    if (nextR && nextR !== rightPathIn.value.trim()) {
      rightPathIn.value = nextR;
      rightSheet.value = '';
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
    const tolVal = numericTol.value.trim() === '' ? null : Number(numericTol.value);
    const opts: TableCompareOptions = {
      delimiter: delimiter.value || null,
      hasHeader: hasHeader.value,
      keyColumns: keyCols.value,
      ignoreCase: ignoreCase.value,
      ignoreWhitespace: ignoreWhitespace.value,
      numericTolerance: tolVal != null && !Number.isNaN(tolVal) ? tolVal : null,
      leftSheet: leftSheet.value || null,
      rightSheet: rightSheet.value || null,
    };
    result.value = await compareTableFiles(l, r, opts);
    if (result.value.activeLeftSheet) leftSheet.value = result.value.activeLeftSheet;
    if (result.value.activeRightSheet) rightSheet.value = result.value.activeRightSheet;
    const s = result.value.stats;
    emit(
      'status',
      `表格对比 · 共 ${s.totalRows} 行 · 差异行 ${s.diffRows} (差异单元格 ${s.diffCells}) · 仅左 ${s.leftOnlyRows} · 仅右 ${s.rightOnlyRows}`,
    );
  } catch (err) {
    emit('notify', String(err), 'error');
  } finally {
    loading.value = false;
  }
}

async function browseSide(side: 'left' | 'right') {
  const picked = await pickFile(
    side === 'left' ? '选择左侧表格文件' : '选择右侧表格文件',
    'Table Files',
    ['csv', 'tsv', 'xlsx', 'xls', 'json'],
  );
  if (!picked) return;
  if (side === 'left') {
    leftPathIn.value = picked;
    leftSheet.value = '';
  } else {
    rightPathIn.value = picked;
    rightSheet.value = '';
  }
  emit('update-paths', leftPathIn.value.trim(), rightPathIn.value.trim());
  if (leftPathIn.value.trim() && rightPathIn.value.trim()) void runCompare();
}

function toggleKeyColumn(colIdx: number) {
  if (keyCols.value.includes(colIdx)) {
    keyCols.value = keyCols.value.filter((c) => c !== colIdx);
  } else {
    keyCols.value = [...keyCols.value, colIdx];
  }
  void runCompare();
}

const visibleRows = computed(() => {
  if (!result.value) return [];
  if (filterMode.value === 'all') return result.value.rows;
  if (filterMode.value === 'diffs') return result.value.rows.filter((r) => r.status !== 'same');
  return result.value.rows.filter((r) => r.status === 'same');
});

async function exportDiffCsv() {
  if (!result.value) return;
  const esc = (v: string) => `"${v.replace(/"/g, '""')}"`;
  const headerLine = ['Status', 'LeftRow', 'RightRow', ...result.value.headers.flatMap((h) => [`${h} (L)`, `${h} (R)`])]
    .map(esc)
    .join(',');
  const lines = [headerLine];
  for (const r of visibleRows.value) {
    const vals = [
      r.status,
      String(r.leftRowNo ?? ''),
      String(r.rightRowNo ?? ''),
      ...r.cells.flatMap((c) => [c.left ?? '', c.right ?? '']),
    ];
    lines.push(vals.map(esc).join(','));
  }
  const saved = await saveExportReport(`table-diff-${Date.now()}.csv`, '\uFEFF' + lines.join('\n'), 'CSV File', ['csv']);
  if (saved) emit('notify', `差异 CSV 已导出: ${saved}`, 'success');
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
      <button class="btn sm" :class="{ active: filterMode === 'all' }" @click="filterMode = 'all'">{{ t('filterAll') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'diffs' }" @click="filterMode = 'diffs'">{{ t('filterDiffs') }}</button>
      <button class="btn sm" :class="{ active: filterMode === 'same' }" @click="filterMode = 'same'">{{ t('filterSame') }}</button>

      <div class="toolbar-sep" />
      <select v-model="delimiter" class="select" @change="runCompare">
        <option value="">自动分隔符</option>
        <option value=",">逗号 (,)</option>
        <option value="\t">制表符 (TSV)</option>
        <option value=";">分号 (;)</option>
      </select>
      <label class="tbl-opt"><input v-model="hasHeader" type="checkbox" @change="runCompare" /> 首行表头</label>
      <label class="tbl-opt"><input v-model="ignoreCase" type="checkbox" @change="runCompare" /> {{ t('ignoreCase') }}</label>
      <label class="tbl-opt"><input v-model="ignoreWhitespace" type="checkbox" @change="runCompare" /> 忽略首尾空格</label>
      <label class="tbl-opt">
        {{ t('numericTol') }}:
        <input v-model="numericTol" class="input mono" style="width: 66px" placeholder="0.001" @change="runCompare" />
      </label>

      <div style="flex: 1" />
      <button class="btn sm" :disabled="!result" @click="exportDiffCsv">
        <Icon name="download" :size="13" /> {{ t('exportCsv') }}
      </button>
      <button class="btn sm" :disabled="!leftPathIn || !rightPathIn" @click="emit('save-session', leftPathIn, rightPathIn)">
        <Icon name="save" :size="13" /> {{ t('saveSession') }}
      </button>
    </div>

    <div class="path-bar-grid">
      <div class="path-box">
        <span class="side-pill left">{{ t('leftSide') }}</span>
        <input v-model="leftPathIn" class="input mono" placeholder="左侧 CSV / TSV / XLSX / JSON..." @keydown.enter="runCompare" />
        <select v-if="result && result.leftSheets.length > 0" v-model="leftSheet" class="select" style="width: 110px" @change="runCompare">
          <option v-for="sh in result.leftSheets" :key="sh" :value="sh">{{ sh }}</option>
        </select>
        <button class="btn sm" @click="browseSide('left')">{{ t('browse') }}</button>
      </div>
      <Icon name="tableCompare" :size="15" />
      <div class="path-box">
        <span class="side-pill right">{{ t('rightSide') }}</span>
        <input v-model="rightPathIn" class="input mono" placeholder="右侧 CSV / TSV / XLSX / JSON..." @keydown.enter="runCompare" />
        <select v-if="result && result.rightSheets.length > 0" v-model="rightSheet" class="select" style="width: 110px" @change="runCompare">
          <option v-for="sh in result.rightSheets" :key="sh" :value="sh">{{ sh }}</option>
        </select>
        <button class="btn sm" @click="browseSide('right')">{{ t('browse') }}</button>
      </div>
    </div>

    <!-- Stats & Key Column Hint -->
    <div v-if="result" class="tbl-stats">
      <span class="stat-pill">总行: {{ result.stats.totalRows }}</span>
      <span class="stat-pill green">相同: {{ result.stats.sameRows }}</span>
      <span class="stat-pill red">差异行: {{ result.stats.diffRows }} ({{ result.stats.diffCells }} 格)</span>
      <span class="stat-pill purple">仅左侧: {{ result.stats.leftOnlyRows }}</span>
      <span class="stat-pill blue">仅右侧: {{ result.stats.rightOnlyRows }}</span>
      <span style="margin-left: auto; color: var(--text-muted)">
        提示：点击列头 🔑 可切换主键对齐列（当前主键列：{{ keyCols.length ? keyCols.map(c => result?.headers[c] || `#${c+1}`).join(', ') : '按行号顺序' }}）
      </span>
    </div>

    <div v-if="result" class="tbl-grid-wrap">
      <table class="tbl-grid">
        <thead>
          <tr>
            <th class="col-st">状态</th>
            <th class="col-rn">L#</th>
            <th class="col-rn">R#</th>
            <th
              v-for="(hdr, idx) in result.headers"
              :key="idx"
              class="col-hdr"
              :class="{ 'is-key': keyCols.includes(idx) }"
              @click="toggleKeyColumn(idx)"
              title="点击切换是否作为主键对齐列"
            >
              <span>{{ keyCols.includes(idx) ? '🔑 ' : '' }}{{ hdr }}</span>
            </th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="row in visibleRows" :key="row.rowIndex" :class="`tr-${row.status}`">
            <td class="col-st">
              <span class="st-dot" :class="`tr-${row.status}`">
                {{ row.status === 'same' ? '=' : row.status === 'diff' ? '≠' : row.status === 'leftOnly' ? 'L' : 'R' }}
              </span>
            </td>
            <td class="col-rn">{{ row.leftRowNo ?? '' }}</td>
            <td class="col-rn">{{ row.rightRowNo ?? '' }}</td>
            <td
              v-for="(cell, ci) in row.cells"
              :key="ci"
              class="tbl-cell selectable"
              :class="{ 'cell-diff': !cell.equal && row.status === 'diff' }"
            >
              <template v-if="row.status === 'same'">
                {{ cell.left }}
              </template>
              <template v-else-if="row.status === 'leftOnly'">
                <span class="val-l">{{ cell.left }}</span>
              </template>
              <template v-else-if="row.status === 'rightOnly'">
                <span class="val-r">{{ cell.right }}</span>
              </template>
              <template v-else>
                <template v-if="cell.equal">{{ cell.left }}</template>
                <div v-else class="cell-split">
                  <div class="val-l">{{ cell.left || '∅' }}</div>
                  <div class="val-r">{{ cell.right || '∅' }}</div>
                </div>
              </template>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <div v-else class="empty-state">
      <Icon name="tableCompare" :size="44" />
      <div style="font-size: 14px; font-weight: 600">{{ t('tableCompare') }}</div>
      <div>支持 CSV / TSV / JSON 数组 / Excel (.xlsx / .xls)，点击列头可按主键对齐无序行</div>
    </div>
  </div>
</template>

<style scoped>
.tbl-opt {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
}
.tbl-stats {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.tbl-grid-wrap {
  flex: 1;
  overflow: auto;
}
.tbl-grid {
  width: 100%;
  border-collapse: collapse;
  font-size: 12.2px;
}
.tbl-grid th {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--bg-toolbar);
  padding: 7px 10px;
  text-align: left;
  border-bottom: 1px solid var(--border);
  border-right: 1px solid var(--border-subtle);
  white-space: nowrap;
}
.col-hdr {
  cursor: pointer;
}
.col-hdr:hover {
  background: var(--bg-hover);
}
.col-hdr.is-key {
  color: var(--accent);
  box-shadow: inset 0 -2px 0 var(--accent);
}
.col-st {
  width: 44px;
  text-align: center !important;
}
.col-rn {
  width: 46px;
  text-align: right !important;
  font-family: var(--font-mono);
  color: var(--text-muted);
  font-size: 11px;
}
.tbl-grid td {
  padding: 5px 9px;
  border-bottom: 1px solid var(--border-subtle);
  border-right: 1px solid var(--border-subtle);
  vertical-align: top;
}
.tr-leftOnly {
  background: var(--diff-purple-bg);
}
.tr-rightOnly {
  background: var(--diff-blue-bg);
}
.cell-diff {
  background: var(--diff-red-bg);
}
.cell-split {
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.val-l {
  color: var(--diff-red);
}
.val-r {
  color: var(--diff-green);
  font-weight: 600;
}
.st-dot {
  display: inline-block;
  width: 20px;
  height: 18px;
  line-height: 18px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 700;
}
.st-dot.tr-diff {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.st-dot.tr-leftOnly {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}
.st-dot.tr-rightOnly {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.st-dot.tr-same {
  color: var(--text-muted);
}
</style>
