<script setup lang="ts">
import { computed, ref, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import type { GitCommitInfo } from '../../api/types';

const props = defineProps<{
  commits: GitCommitInfo[];
  selectedBase?: string;
  selectedTarget?: string;
  activeCommitHash?: string;
  expanded?: boolean;
}>();

const emit = defineEmits<{
  (e: 'select-commit', commit: GitCommitInfo): void;
  (e: 'compare-pair', baseHash: string, targetHash: string): void;
  (e: 'toggle-expand'): void;
  (e: 'close'): void;
}>();

// ---------------------------------------------------------------------------
// Constants & Palette (8 distinct high-contrast branch colors)
// ---------------------------------------------------------------------------
const ROW_H = 34;
const CENTER_Y = ROW_H / 2;
const LANE_STEP = 16;
const LANE_PAD = 12;

const LANE_COLORS: readonly string[] = [
  '#2563eb', // Cobalt Blue
  '#059669', // Emerald
  '#d97706', // Amber
  '#9333ea', // Violet
  '#dc2626', // Crimson
  '#0891b2', // Cyan
  '#db2777', // Rose
  '#65a30d', // Lime
];

function laneX(lane: number): number {
  return LANE_PAD + lane * LANE_STEP;
}

// ---------------------------------------------------------------------------
// Filters (Search / Author / Ref)
// ---------------------------------------------------------------------------
const uid = useId();
const searchInputId = `${uid}-graph-search`;
const authorSelectId = `${uid}-graph-author`;
const refSelectId = `${uid}-graph-ref`;

const searchQuery = ref('');
const authorFilter = ref('');
const refFilter = ref('');

const uniqueAuthors = computed<string[]>(() => {
  const set = new Set<string>();
  for (const c of props.commits) {
    if (c.author && c.author.trim()) set.add(c.author.trim());
  }
  return Array.from(set).sort((a, b) => a.localeCompare(b));
});

const uniqueRefs = computed<string[]>(() => {
  const set = new Set<string>();
  for (const c of props.commits) {
    for (const r of c.refs ?? []) {
      const clean = r.trim();
      if (clean) set.add(clean);
    }
  }
  return Array.from(set);
});

const hasActiveFilters = computed(
  () => Boolean(searchQuery.value.trim() || authorFilter.value || refFilter.value),
);

function clearFilters() {
  searchQuery.value = '';
  authorFilter.value = '';
  refFilter.value = '';
}

const filteredCommits = computed<GitCommitInfo[]>(() => {
  const q = searchQuery.value.trim().toLowerCase();
  const auth = authorFilter.value;
  const rf = refFilter.value;
  if (!q && !auth && !rf) return props.commits;
  return props.commits.filter((c) => {
    if (auth && c.author.trim() !== auth) return false;
    if (rf === '__refs_only__') {
      if (!c.refs || c.refs.length === 0) return false;
    } else if (rf === '__merges_only__') {
      if (!c.parents || c.parents.length < 2) return false;
    } else if (rf) {
      if (!(c.refs ?? []).some((r) => r.trim() === rf)) return false;
    }
    if (q) {
      const hay = `${c.hash} ${c.shortHash} ${c.subject} ${c.author} ${(c.refs ?? []).join(' ')}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });
});

// ---------------------------------------------------------------------------
// Ref Pills & Relative Date Formatting
// ---------------------------------------------------------------------------
interface RefPill {
  raw: string;
  label: string;
  kind: 'head' | 'tag' | 'remote' | 'branch';
}

function parseRefPills(refs?: string[]): RefPill[] {
  if (!refs || refs.length === 0) return [];
  const out: RefPill[] = [];
  for (const item of refs) {
    const clean = item.trim();
    if (!clean) continue;
    if (clean === 'HEAD' || clean.startsWith('HEAD -> ')) {
      out.push({ raw: clean, label: clean, kind: 'head' });
    } else if (clean.startsWith('tag: ')) {
      out.push({ raw: clean, label: clean, kind: 'tag' });
    } else if (clean.includes('/')) {
      out.push({ raw: clean, label: clean, kind: 'remote' });
    } else {
      out.push({ raw: clean, label: clean, kind: 'branch' });
    }
  }
  return out;
}

function formatRelativeDate(raw: string): string {
  const clean = (raw || '').trim();
  if (!clean) return '';
  const isoCandidate = /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}/.test(clean)
    ? clean.replace(' ', 'T')
    : clean;
  const ts = Date.parse(isoCandidate);
  if (Number.isNaN(ts)) return clean;
  const diffSec = Math.floor((Date.now() - ts) / 1000);
  if (diffSec < -60) return clean;
  if (diffSec < 60) return tr('刚刚', 'just now');
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)}${tr('分钟前', 'm ago')}`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)}${tr('小时前', 'h ago')}`;
  if (diffSec < 86400 * 7) return `${Math.floor(diffSec / 86400)}${tr('天前', 'd ago')}`;
  if (diffSec < 86400 * 30) return `${Math.floor(diffSec / (86400 * 7))}${tr('周前', 'w ago')}`;
  if (diffSec < 86400 * 365) return `${Math.floor(diffSec / (86400 * 30))}${tr('个月前', 'mo ago')}`;
  return `${Math.floor(diffSec / (86400 * 365))}${tr('年前', 'y ago')}`;
}

// ---------------------------------------------------------------------------
// Deterministic Multi-Lane DAG Layout
// ---------------------------------------------------------------------------
interface GraphEdgePath {
  d: string;
  color: string;
  dashed?: boolean;
}

interface GraphLayoutRow {
  commit: GitCommitInfo;
  lane: number;
  cx: number;
  color: string;
  isMerge: boolean;
  pills: RefPill[];
  relativeDate: string;
  paths: GraphEdgePath[];
}

interface ActiveLaneSlot {
  hash: string;
  colorIdx: number;
}

const graphLayout = computed<{
  rows: GraphLayoutRow[];
  rawWidth: number;
  graphWidth: number;
  maxLanes: number;
}>(() => {
  const list = filteredCommits.value;
  if (list.length === 0) {
    return { rows: [], rawWidth: 40, graphWidth: 40, maxLanes: 1 };
  }

  const hasExplicitParents = list.some((c) => Array.isArray(c.parents));
  const presentHashes = new Set<string>(list.map((c) => c.hash));

  const slots: Array<ActiveLaneSlot | null> = [];
  let nextColor = 0;
  let maxLaneSeen = 0;

  const allocFreeLane = (): number => {
    const idx = slots.findIndex((s) => s === null);
    if (idx >= 0) return idx;
    slots.push(null);
    return slots.length - 1;
  };

  const rows: GraphLayoutRow[] = [];

  for (let i = 0; i < list.length; i++) {
    const commit = list[i];
    const parents: string[] = hasExplicitParents
      ? (commit.parents ?? [])
      : i + 1 < list.length
        ? [list[i + 1].hash]
        : [];

    const matching: number[] = [];
    for (let l = 0; l < slots.length; l++) {
      if (slots[l]?.hash === commit.hash) matching.push(l);
    }

    const paths: GraphEdgePath[] = [];
    let lane: number;
    let colorIdx: number;

    if (matching.length > 0) {
      lane = matching[0];
      colorIdx = slots[lane]!.colorIdx;
      const x = laneX(lane);
      paths.push({
        d: `M ${x},0 L ${x},${CENTER_Y}`,
        color: LANE_COLORS[colorIdx],
      });
      for (let m = 1; m < matching.length; m++) {
        const other = matching[m];
        const otherSlot = slots[other]!;
        const ox = laneX(other);
        paths.push({
          d: `M ${ox},0 C ${ox},${CENTER_Y * 0.7} ${x},${CENTER_Y * 0.3} ${x},${CENTER_Y}`,
          color: LANE_COLORS[otherSlot.colorIdx],
        });
        slots[other] = null;
      }
    } else {
      lane = allocFreeLane();
      colorIdx = nextColor % LANE_COLORS.length;
      nextColor++;
    }

    // Pass-through vertical lines for every other active lane
    for (let l = 0; l < slots.length; l++) {
      if (l === lane || slots[l] === null) continue;
      const lx = laneX(l);
      paths.push({
        d: `M ${lx},0 L ${lx},${ROW_H}`,
        color: LANE_COLORS[slots[l]!.colorIdx],
      });
      if (l > maxLaneSeen) maxLaneSeen = l;
    }

    // Free current commit's slot before assigning outgoing parent edges
    slots[lane] = null;
    const cx = laneX(lane);
    const nodeColor = LANE_COLORS[colorIdx];
    if (lane > maxLaneSeen) maxLaneSeen = lane;

    // Outgoing edges to parents
    if (parents.length > 0) {
      const p0 = parents[0];
      if (!presentHashes.has(p0)) {
        paths.push({
          d: `M ${cx},${CENTER_Y} L ${cx},${ROW_H - 3}`,
          color: nodeColor,
          dashed: true,
        });
      } else {
        const existingP0 = slots.findIndex((s) => s?.hash === p0);
        if (existingP0 >= 0) {
          const ex = laneX(existingP0);
          paths.push({
            d: `M ${cx},${CENTER_Y} C ${cx},${CENTER_Y + (ROW_H - CENTER_Y) * 0.7} ${ex},${CENTER_Y + (ROW_H - CENTER_Y) * 0.3} ${ex},${ROW_H}`,
            color: nodeColor,
          });
          if (existingP0 > maxLaneSeen) maxLaneSeen = existingP0;
        } else {
          slots[lane] = { hash: p0, colorIdx };
          paths.push({
            d: `M ${cx},${CENTER_Y} L ${cx},${ROW_H}`,
            color: nodeColor,
          });
        }
      }

      // Secondary / merge parents
      for (let pi = 1; pi < parents.length; pi++) {
        const pm = parents[pi];
        if (!presentHashes.has(pm)) {
          const stubX = cx + 10;
          paths.push({
            d: `M ${cx},${CENTER_Y} Q ${stubX},${CENTER_Y + 4} ${stubX},${ROW_H - 3}`,
            color: LANE_COLORS[(colorIdx + pi) % LANE_COLORS.length],
            dashed: true,
          });
          continue;
        }
        const existingPm = slots.findIndex((s) => s?.hash === pm);
        if (existingPm >= 0) {
          const ex = laneX(existingPm);
          paths.push({
            d: `M ${cx},${CENTER_Y} C ${cx},${CENTER_Y + (ROW_H - CENTER_Y) * 0.7} ${ex},${CENTER_Y + (ROW_H - CENTER_Y) * 0.3} ${ex},${ROW_H}`,
            color: LANE_COLORS[slots[existingPm]!.colorIdx],
          });
          if (existingPm > maxLaneSeen) maxLaneSeen = existingPm;
        } else {
          const mLane = allocFreeLane();
          const mColor = nextColor % LANE_COLORS.length;
          nextColor++;
          slots[mLane] = { hash: pm, colorIdx: mColor };
          const mx = laneX(mLane);
          paths.push({
            d: `M ${cx},${CENTER_Y} C ${cx},${CENTER_Y + (ROW_H - CENTER_Y) * 0.7} ${mx},${CENTER_Y + (ROW_H - CENTER_Y) * 0.3} ${mx},${ROW_H}`,
            color: LANE_COLORS[mColor],
          });
          if (mLane > maxLaneSeen) maxLaneSeen = mLane;
        }
      }
    }

    while (slots.length > 0 && slots[slots.length - 1] === null) {
      slots.pop();
    }

    rows.push({
      commit,
      lane,
      cx,
      color: nodeColor,
      isMerge: parents.length >= 2,
      pills: parseRefPills(commit.refs),
      relativeDate: formatRelativeDate(commit.date),
      paths,
    });
  }

  const maxLanes = maxLaneSeen + 1;
  const rawWidth = Math.max(40, LANE_PAD * 2 + maxLaneSeen * LANE_STEP + 6);
  const graphWidth = Math.min(220, rawWidth);
  return { rows, rawWidth, graphWidth, maxLanes };
});

// ---------------------------------------------------------------------------
// 2-Click Pair Comparison (Click + Shift-Click OR Base & Target Buttons)
// ---------------------------------------------------------------------------
const pickedBase = ref<string | null>(null);
const pickedTarget = ref<string | null>(null);
const anchorHash = ref<string | null>(null);

watch(
  () => [props.selectedBase, props.selectedTarget],
  () => {
    pickedBase.value = null;
    pickedTarget.value = null;
  },
);

function matchesRef(commit: GitCommitInfo, refStr?: string | null): boolean {
  const clean = (refStr || '').trim();
  if (!clean) return false;
  if (commit.hash === clean || commit.shortHash === clean) return true;
  if (clean.length >= 6 && commit.hash.startsWith(clean)) return true;
  if (commit.refs && commit.refs.length > 0) {
    for (const raw of commit.refs) {
      const r = raw.trim();
      if (r === clean) return true;
      if (clean === 'HEAD' && (r === 'HEAD' || r.startsWith('HEAD -> '))) return true;
      if (r === `HEAD -> ${clean}` || r === `tag: ${clean}`) return true;
    }
  }
  return false;
}

function findCommitHashMatching(refStr?: string | null): string | null {
  const clean = (refStr || '').trim();
  if (!clean) return null;
  const found = props.commits.find((c) => matchesRef(c, clean));
  return found ? found.hash : null;
}

const effectiveBaseHash = computed<string | null>(
  () => pickedBase.value ?? findCommitHashMatching(props.selectedBase),
);
const effectiveTargetHash = computed<string | null>(
  () => pickedTarget.value ?? findCommitHashMatching(props.selectedTarget),
);

function shortOfHash(hash: string | null): string {
  if (!hash) return '';
  const hit = props.commits.find((c) => c.hash === hash);
  return hit ? hit.shortHash : hash.slice(0, 7);
}

function isBaseRow(commit: GitCommitInfo): boolean {
  return effectiveBaseHash.value !== null && commit.hash === effectiveBaseHash.value;
}

function isTargetRow(commit: GitCommitInfo): boolean {
  return effectiveTargetHash.value !== null && commit.hash === effectiveTargetHash.value;
}

function isActiveRow(commit: GitCommitInfo): boolean {
  return Boolean(props.activeCommitHash && matchesRef(commit, props.activeCommitHash));
}

function onCommitRowClick(commit: GitCommitInfo, ev: MouseEvent) {
  if (ev.shiftKey) {
    const baseCandidate = anchorHash.value || effectiveBaseHash.value;
    if (baseCandidate && baseCandidate !== commit.hash) {
      pickedBase.value = baseCandidate;
      pickedTarget.value = commit.hash;
      emit('compare-pair', baseCandidate, commit.hash);
    } else {
      anchorHash.value = commit.hash;
      pickedBase.value = commit.hash;
    }
    return;
  }
  anchorHash.value = commit.hash;
  emit('select-commit', commit);
}

function setCommitAsBase(commit: GitCommitInfo) {
  pickedBase.value = commit.hash;
  anchorHash.value = commit.hash;
  const target = pickedTarget.value ?? findCommitHashMatching(props.selectedTarget);
  if (target && target !== commit.hash) {
    emit('compare-pair', commit.hash, target);
  }
}

function setCommitAsTarget(commit: GitCommitInfo) {
  pickedTarget.value = commit.hash;
  const base = pickedBase.value ?? anchorHash.value ?? findCommitHashMatching(props.selectedBase);
  if (base && base !== commit.hash) {
    pickedBase.value = base;
    emit('compare-pair', base, commit.hash);
  }
}

function comparePickedPair() {
  if (
    effectiveBaseHash.value &&
    effectiveTargetHash.value &&
    effectiveBaseHash.value !== effectiveTargetHash.value
  ) {
    emit('compare-pair', effectiveBaseHash.value, effectiveTargetHash.value);
  }
}

function swapPickedPair() {
  if (
    effectiveBaseHash.value &&
    effectiveTargetHash.value &&
    effectiveBaseHash.value !== effectiveTargetHash.value
  ) {
    const nextBase = effectiveTargetHash.value;
    const nextTarget = effectiveBaseHash.value;
    pickedBase.value = nextBase;
    pickedTarget.value = nextTarget;
    emit('compare-pair', nextBase, nextTarget);
  }
}
</script>

<template>
  <section
    class="git-commit-graph"
    :class="{ expanded }"
    data-testid="git-commit-graph"
    :aria-label="tr('Git 提交拓扑图', 'Git Commit Topology Graph')"
  >
    <!-- Header Bar -->
    <div class="gcg-header">
      <div class="gcg-title-group">
        <Icon name="gitBranch" :size="13" />
        <strong>{{ tr('提交拓扑图', 'Commit Graph') }}</strong>
        <span class="stat-pill">
          {{ filteredCommits.length }}<template v-if="hasActiveFilters"> / {{ commits.length }}</template>
        </span>
      </div>

      <!-- Active Pair Comparison Status -->
      <div class="gcg-pair-bar">
        <span class="gcg-pair-chip base" :class="{ empty: !effectiveBaseHash }">
          {{ tr('左', 'Base') }}:
          <strong class="mono">{{ effectiveBaseHash ? shortOfHash(effectiveBaseHash) : '—' }}</strong>
        </span>
        <button
          type="button"
          class="btn xs ghost"
          :disabled="!effectiveBaseHash || !effectiveTargetHash || effectiveBaseHash === effectiveTargetHash"
          :title="tr('交换对比基准与目标提交', 'Swap Base and Target commits')"
          :aria-label="tr('交换对比基准与目标提交', 'Swap Base and Target commits')"
          @click="swapPickedPair"
        >
          ⇄
        </button>
        <span class="gcg-pair-chip target" :class="{ empty: !effectiveTargetHash }">
          {{ tr('右', 'Target') }}:
          <strong class="mono">{{ effectiveTargetHash ? shortOfHash(effectiveTargetHash) : '—' }}</strong>
        </span>
        <button
          v-if="effectiveBaseHash && effectiveTargetHash && effectiveBaseHash !== effectiveTargetHash"
          type="button"
          class="btn xs primary"
          data-testid="btn-gcg-compare-pair"
          @click="comparePickedPair"
        >
          {{ tr('对比两点', 'Compare Pair') }}
        </button>
      </div>

      <div class="gcg-head-actions">
        <button
          type="button"
          class="btn xs ghost"
          :title="expanded ? tr('恢复分屏显示', 'Restore split view') : tr('全屏展开拓扑图', 'Expand commit graph')"
          :aria-label="expanded ? tr('恢复分屏显示', 'Restore split view') : tr('全屏展开拓扑图', 'Expand commit graph')"
          @click="emit('toggle-expand')"
        >
          <Icon :name="expanded ? 'arrowUp' : 'arrowDown'" :size="12" />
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

    <!-- Filter & Hint Bar -->
    <div class="gcg-filter-bar">
      <div class="gcg-search-wrap">
        <Icon name="search" :size="12" class="gcg-search-ico" />
        <input
          :id="searchInputId"
          v-model="searchQuery"
          type="search"
          class="input mono gcg-search-input"
          data-testid="input-gcg-search"
          :aria-label="tr('搜索提交哈希、主题、作者或引用', 'Search commits by hash, subject, author, or ref')"
          :placeholder="tr('筛选哈希 / 提交说明 / 引用…', 'Filter hash / message / ref…')"
        />
      </div>

      <select
        :id="authorSelectId"
        v-model="authorFilter"
        class="select gcg-select"
        data-testid="select-gcg-author"
        :aria-label="tr('按作者筛选', 'Filter by author')"
      >
        <option value="">{{ tr('全部作者', 'All Authors') }}</option>
        <option v-for="author in uniqueAuthors" :key="author" :value="author">
          {{ author }}
        </option>
      </select>

      <select
        :id="refSelectId"
        v-model="refFilter"
        class="select gcg-select"
        data-testid="select-gcg-ref"
        :aria-label="tr('按分支或标签筛选', 'Filter by branch or tag')"
      >
        <option value="">{{ tr('全部引用', 'All Refs') }}</option>
        <option value="__refs_only__">{{ tr('仅分支/标签节点', 'Refs & Tags Only') }}</option>
        <option value="__merges_only__">{{ tr('仅合并提交', 'Merge Commits Only') }}</option>
        <option v-for="rf in uniqueRefs" :key="rf" :value="rf">
          {{ rf }}
        </option>
      </select>

      <button
        v-if="hasActiveFilters"
        type="button"
        class="btn xs ghost"
        @click="clearFilters"
      >
        {{ tr('重置筛选', 'Reset') }}
      </button>

      <span class="gcg-hint">
        {{ tr('单击查看提交 · Shift+单击对比两点', 'Click to inspect · Shift+Click to diff pair') }}
      </span>
    </div>

    <!-- Commit Topology Rows -->
    <div class="gcg-scroll" role="listbox" :aria-label="tr('提交拓扑列表', 'Commit topology list')">
      <div v-if="graphLayout.rows.length === 0" class="gcg-empty">
        {{ commits.length === 0 ? tr('当前仓库暂无提交记录', 'No commits available in this repository') : tr('没有符合筛选条件的提交', 'No commits match the current filters') }}
      </div>

      <div
        v-for="row in graphLayout.rows"
        :key="row.commit.hash"
        class="gcg-row"
        role="option"
        tabindex="0"
        data-testid="gcg-commit-row"
        :aria-selected="isActiveRow(row.commit) || isBaseRow(row.commit) || isTargetRow(row.commit)"
        :class="{
          active: isActiveRow(row.commit),
          'is-base': isBaseRow(row.commit),
          'is-target': isTargetRow(row.commit),
          'is-anchor': anchorHash === row.commit.hash && !isBaseRow(row.commit) && !isTargetRow(row.commit),
        }"
        @click="onCommitRowClick(row.commit, $event)"
        @keydown.enter.prevent="emit('select-commit', row.commit)"
        @keydown.space.prevent="emit('select-commit', row.commit)"
      >
        <!-- Multi-Lane Topology SVG Rail & Commit Node -->
        <svg
          class="gcg-svg"
          :width="graphLayout.graphWidth"
          :height="ROW_H"
          :viewBox="`0 0 ${graphLayout.rawWidth} ${ROW_H}`"
          aria-hidden="true"
        >
          <path
            v-for="(edge, eIdx) in row.paths"
            :key="eIdx"
            :d="edge.d"
            fill="none"
            :stroke="edge.color"
            stroke-width="2"
            stroke-linecap="round"
            :stroke-dasharray="edge.dashed ? '2.5 2.5' : undefined"
            :opacity="edge.dashed ? 0.65 : 0.92"
          />

          <!-- Base / Target Selection Halo -->
          <circle
            v-if="isBaseRow(row.commit) || isTargetRow(row.commit)"
            :cx="row.cx"
            :cy="CENTER_Y"
            r="8.2"
            fill="none"
            :stroke="isBaseRow(row.commit) ? 'var(--diff-blue)' : 'var(--diff-green)'"
            stroke-width="1.6"
            opacity="0.85"
          />

          <!-- Merge Commit Ring vs Standard Commit Dot -->
          <template v-if="row.isMerge">
            <circle
              :cx="row.cx"
              :cy="CENTER_Y"
              r="5.6"
              fill="var(--bg-panel)"
              :stroke="row.color"
              stroke-width="2.1"
            />
            <circle :cx="row.cx" :cy="CENTER_Y" r="2.2" :fill="row.color" />
          </template>
          <circle
            v-else
            :cx="row.cx"
            :cy="CENTER_Y"
            r="4.3"
            :fill="row.color"
            stroke="var(--bg-panel)"
            stroke-width="1.5"
          />
        </svg>

        <!-- Commit Metadata & Ref Pills -->
        <div class="gcg-meta">
          <span class="gcg-sha mono">{{ row.commit.shortHash }}</span>

          <span v-if="isBaseRow(row.commit)" class="gcg-role-tag base">L</span>
          <span v-if="isTargetRow(row.commit)" class="gcg-role-tag target">R</span>

          <span
            v-for="pill in row.pills"
            :key="pill.raw"
            class="gcg-ref-pill"
            :class="`ref-${pill.kind}`"
            :title="pill.raw"
          >
            {{ pill.label }}
          </span>

          <span v-if="row.isMerge" class="gcg-merge-badge" :title="tr('合并提交', 'Merge commit')">
            {{ tr('合并', 'Merge') }}
          </span>

          <span class="gcg-subject" :title="row.commit.subject">
            {{ row.commit.subject }}
          </span>
        </div>

        <span class="gcg-author" :title="row.commit.author">{{ row.commit.author }}</span>
        <span class="gcg-date mono" :title="row.commit.date">{{ row.relativeDate }}</span>

        <!-- Quick Base / Target Pair Buttons -->
        <div class="gcg-row-actions" @click.stop>
          <button
            type="button"
            class="gcg-act-btn"
            data-testid="btn-gcg-set-base"
            :class="{ active: isBaseRow(row.commit) }"
            :title="tr('设为左侧基准提交', 'Set as Left / Base commit')"
            @click="setCommitAsBase(row.commit)"
          >
            {{ tr('设为左', 'Base') }}
          </button>
          <button
            type="button"
            class="gcg-act-btn"
            data-testid="btn-gcg-set-target"
            :class="{ active: isTargetRow(row.commit) }"
            :title="tr('设为右侧目标提交', 'Set as Right / Target commit')"
            @click="setCommitAsTarget(row.commit)"
          >
            {{ tr('设为右', 'Target') }}
          </button>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.git-commit-graph {
  display: flex;
  flex-direction: column;
  height: 248px;
  min-height: 168px;
  max-height: 48vh;
  flex-shrink: 0;
  background: var(--bg-panel);
  border-bottom: 2px solid var(--border);
  overflow: hidden;
}
.git-commit-graph.expanded {
  flex: 1;
  height: auto;
  max-height: none;
  border-bottom: none;
}

.gcg-header {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.gcg-title-group {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--text-primary);
  white-space: nowrap;
}
.gcg-pair-bar {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
  font-size: 11.2px;
}
.gcg-pair-chip {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 1px 7px;
  border-radius: 10px;
  font-size: 11px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  color: var(--text-primary);
}
.gcg-pair-chip.base:not(.empty) {
  background: var(--diff-blue-bg);
  border-color: var(--diff-blue);
  color: var(--diff-blue);
}
.gcg-pair-chip.target:not(.empty) {
  background: var(--diff-green-bg);
  border-color: var(--diff-green);
  color: var(--diff-green);
}
.gcg-pair-chip.empty {
  color: var(--text-muted);
}
.gcg-head-actions {
  margin-inline-start: auto;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  flex-shrink: 0;
}

.gcg-filter-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 4px 10px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.gcg-search-wrap {
  position: relative;
  display: inline-flex;
  align-items: center;
  flex: 1 1 160px;
  min-width: 120px;
  max-width: 260px;
}
.gcg-search-ico {
  position: absolute;
  left: 7px;
  color: var(--text-muted);
  pointer-events: none;
}
.gcg-search-input {
  width: 100%;
  height: 22px;
  padding-left: 23px;
  font-size: 11.4px;
}
.gcg-select {
  height: 22px;
  font-size: 11.4px;
  max-width: 165px;
  padding: 0 6px;
}
.gcg-hint {
  margin-inline-start: auto;
  font-size: 11px;
  color: var(--text-muted);
  white-space: nowrap;
}

.gcg-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  background: var(--bg-panel);
}
.gcg-empty {
  padding: 28px 16px;
  text-align: center;
  color: var(--text-muted);
  font-size: 12px;
}

.gcg-row {
  display: flex;
  align-items: center;
  gap: 8px;
  height: 34px;
  padding-right: 10px;
  border-bottom: 1px solid var(--border-subtle);
  border-left: 2px solid transparent;
  cursor: pointer;
  min-width: 0;
  transition: background 0.1s ease;
}
.gcg-row:hover {
  background: var(--bg-hover);
}
.gcg-row.active {
  background: var(--bg-active);
  border-left-color: var(--accent);
}
.gcg-row.is-base {
  background: color-mix(in srgb, var(--diff-blue-bg) 75%, var(--bg-panel));
  border-left-color: var(--diff-blue);
}
.gcg-row.is-target {
  background: color-mix(in srgb, var(--diff-green-bg) 75%, var(--bg-panel));
  border-left-color: var(--diff-green);
}
.gcg-row.is-anchor {
  border-left-color: var(--accent);
}
.gcg-row:focus-visible {
  outline: 1.5px solid var(--accent);
  outline-offset: -1.5px;
}

.gcg-svg {
  display: block;
  flex-shrink: 0;
}

.gcg-meta {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 5px;
  overflow: hidden;
}
.gcg-sha {
  font-size: 11.2px;
  font-weight: 700;
  color: var(--diff-blue);
  background: var(--diff-blue-bg);
  padding: 0 5px;
  border-radius: 3px;
  flex-shrink: 0;
}
.gcg-role-tag {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 16px;
  height: 16px;
  border-radius: 3px;
  font-family: var(--font-mono);
  font-size: 10px;
  font-weight: 700;
  flex-shrink: 0;
}
.gcg-role-tag.base {
  background: var(--diff-blue);
  color: #ffffff;
}
.gcg-role-tag.target {
  background: var(--diff-green);
  color: #ffffff;
}

.gcg-ref-pill {
  display: inline-flex;
  align-items: center;
  padding: 0 6px;
  height: 18px;
  border-radius: 9px;
  font-family: var(--font-mono);
  font-size: 10.5px;
  font-weight: 600;
  max-width: 160px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex-shrink: 0;
  border: 1px solid transparent;
}
.gcg-ref-pill.ref-head {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent-text);
}
.gcg-ref-pill.ref-branch {
  background: var(--diff-green-bg);
  border-color: color-mix(in srgb, var(--diff-green) 45%, transparent);
  color: var(--diff-green);
}
.gcg-ref-pill.ref-remote {
  background: var(--diff-purple-bg);
  border-color: color-mix(in srgb, var(--diff-purple) 45%, transparent);
  color: var(--diff-purple);
}
.gcg-ref-pill.ref-tag {
  background: var(--diff-amber-bg);
  border-color: color-mix(in srgb, var(--diff-amber) 50%, transparent);
  color: var(--diff-amber);
}
.gcg-merge-badge {
  padding: 0 5px;
  height: 16px;
  border-radius: 3px;
  font-size: 10px;
  font-weight: 600;
  background: var(--bg-elevated);
  color: var(--text-secondary);
  flex-shrink: 0;
  display: inline-flex;
  align-items: center;
}

.gcg-subject {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
  color: var(--text-primary);
}
.gcg-author {
  width: 96px;
  font-size: 11.2px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex-shrink: 0;
  text-align: right;
}
.gcg-date {
  width: 68px;
  font-size: 10.8px;
  color: var(--text-muted);
  white-space: nowrap;
  flex-shrink: 0;
  text-align: right;
}
.gcg-row-actions {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  flex-shrink: 0;
}
.gcg-act-btn {
  height: 20px;
  padding: 0 6px;
  border-radius: 4px;
  border: 1px solid var(--border);
  background: var(--bg-elevated);
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 10.8px;
  cursor: pointer;
  white-space: nowrap;
}
.gcg-act-btn:hover {
  border-color: var(--accent);
  color: var(--text-primary);
}
.gcg-act-btn.active {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent-text);
  font-weight: 600;
}

@media (max-width: 980px) {
  .gcg-author {
    display: none;
  }
  .gcg-hint {
    display: none;
  }
}

.mono {
  font-family: var(--font-mono);
}
</style>
