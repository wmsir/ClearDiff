import { computed, onBeforeUnmount, ref, shallowRef, type Ref } from 'vue';

/**
 * Lightweight row virtualization for the diff views (TextCompareView / IdeaDiffPane / PatchApplyView).
 *
 * Model: a flat list of `count()` display items laid out vertically inside a scroll container.
 * Every item has a height: either the caller's estimate (fixed-height mode, e.g. no soft wrap) or the
 * real height measured from the DOM (measure mode, e.g. soft wrap). Prefix sums are kept in typed
 * arrays so 100k+ items cost a few hundred microseconds to rebuild and O(log n) to hit-test.
 *
 * Template contract:
 *   <div :style="{ height: `${totalHeight}px` }">            <!-- content box, position: relative -->
 *     <div :style="{ height: `${padTop}px` }" />             <!-- top spacer -->
 *     <div v-for="vi in visibleIndexes" :data-vi="vi"> ... </div>
 *   </div>
 * Every rendered item MUST carry `data-vi="<index>"` so measure mode can read its height.
 */
export interface VirtualListOptions {
  /** The scrolling element (overflow: auto). */
  scrollEl: Ref<HTMLElement | null>;
  /** Number of display items. */
  count: () => number;
  /** Estimated (fixed-height mode: exact) pixel height of the item at `index`. */
  estimate: (index: number) => number;
  /** When true, rendered `[data-vi]` elements are measured after each render (soft-wrap mode). */
  measure: () => boolean;
  /** Extra items rendered above and below the viewport. Default 16. */
  overscan?: number;
  /** Pixels between the scroll container's content top and the first item (e.g. sticky headers). */
  headerOffset?: () => number;
}

export interface VirtualRange {
  start: number;
  end: number;
}

export function useVirtualList(opts: VirtualListOptions) {
  const overscan = opts.overscan ?? 16;
  const range = shallowRef<VirtualRange>({ start: 0, end: 0 });
  const totalHeight = ref(0);
  const padTop = ref(0);
  /** Bumped whenever item geometry changes; ribbons/overlays can watch it. */
  const layoutVersion = ref(0);

  let heights = new Float64Array(0);
  let offsets = new Float64Array(1);
  let measured = new Map<number, number>();
  let rafId: number | null = null;
  let lastWidth = -1;

  function header(): number {
    return opts.headerOffset ? opts.headerOffset() : 0;
  }

  function n(): number {
    return heights.length;
  }

  function recomputeOffsets(fromIdx = 0) {
    const len = heights.length;
    let start = fromIdx;
    if (offsets.length !== len + 1) {
      offsets = new Float64Array(len + 1);
      start = 0;
    }
    if (start < 0) start = 0;
    if (start > len) start = len;
    let acc = start > 0 ? offsets[start] : 0;
    for (let i = start; i < len; i++) {
      offsets[i] = acc;
      acc += heights[i];
    }
    offsets[len] = acc;
    totalHeight.value = acc;
  }

  /**
   * Re-reads `count()`/`estimate()`. Pass `keepMeasured` only when the item list itself is unchanged
   * (e.g. a scroll-triggered remeasure); any structural change (new diff, fold expanded) must drop the
   * measurement cache because indices no longer map to the same items.
   */
  function rebuild(keepMeasured = false) {
    const len = Math.max(0, opts.count());
    if (!keepMeasured) measured = new Map();
    if (heights.length !== len) heights = new Float64Array(len);
    for (let i = 0; i < len; i++) {
      const m = measured.get(i);
      heights[i] = m ?? Math.max(1, opts.estimate(i));
    }
    recomputeOffsets();
    layoutVersion.value++;
    updateRange(true);
  }

  function offsetOf(index: number): number {
    if (index <= 0) return 0;
    if (index >= n()) return offsets[n()] ?? 0;
    return offsets[index];
  }

  function heightOf(index: number): number {
    return index >= 0 && index < n() ? heights[index] : 0;
  }

  /** Index of the item covering content-y `y` (clamped into [0, n-1]); -1 when empty. */
  function indexAt(y: number): number {
    const len = n();
    if (len === 0) return -1;
    if (y <= 0) return 0;
    if (y >= offsets[len]) return len - 1;
    let lo = 0;
    let hi = len - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >>> 1;
      if (offsets[mid] <= y) lo = mid;
      else hi = mid - 1;
    }
    return lo;
  }

  function updateRange(force = false) {
    const el = opts.scrollEl.value;
    const len = n();
    if (!el || len === 0) {
      if (range.value.start !== 0 || range.value.end !== 0 || force) {
        range.value = { start: 0, end: 0 };
      }
      padTop.value = 0;
      return;
    }
    const top = Math.max(0, el.scrollTop - header());
    // clientHeight is 0 while the tab is hidden (v-show): still render a sane first page.
    const viewH = el.clientHeight > 0 ? el.clientHeight : 800;
    const first = indexAt(top);
    const last = indexAt(top + viewH);
    const start = Math.max(0, first - overscan);
    const end = Math.min(len, last + overscan + 1);
    if (force || start !== range.value.start || end !== range.value.end) {
      range.value = { start, end };
    }
    padTop.value = offsetOf(start);
  }

  /** Call from the container's `@scroll` handler. rAF-throttled. */
  function onScroll() {
    if (rafId != null) return;
    rafId = window.requestAnimationFrame(() => {
      rafId = null;
      updateRange();
    });
  }

  /**
   * Measure mode: read real heights of rendered items, fold them into the prefix sums and keep the
   * first visible item anchored so the viewport does not jump. Returns true when geometry changed.
   */
  function measureNow(): boolean {
    const el = opts.scrollEl.value;
    if (!el) return false;
    const width = el.clientWidth;
    // Hidden tabs (v-show="false") report clientWidth === 0; skip without discarding measured heights.
    if (width <= 0) return false;
    let widthChanged = false;
    if (opts.measure() && width !== lastWidth && lastWidth !== -1) {
      // Genuine visible width change -> reset stale wrapped heights to fresh estimates.
      measured = new Map();
      for (let i = 0; i < heights.length; i++) {
        heights[i] = Math.max(1, opts.estimate(i));
      }
      widthChanged = true;
    }
    lastWidth = width;
    if (!opts.measure()) return false;
    const nodes = el.querySelectorAll<HTMLElement>('[data-vi]');
    let changed = widthChanged;
    let minChangedIdx = widthChanged ? 0 : heights.length;
    for (const node of nodes) {
      const idx = Number(node.dataset.vi);
      if (!Number.isInteger(idx) || idx < 0 || idx >= n()) continue;
      const h = node.offsetHeight;
      if (h <= 0) continue;
      measured.set(idx, h);
      if (Math.abs(heights[idx] - h) > 0.5) {
        heights[idx] = h;
        changed = true;
        if (idx < minChangedIdx) minChangedIdx = idx;
      }
    }
    if (!changed) return false;
    const scrollTop = Math.max(0, el.scrollTop - header());
    const anchor = indexAt(scrollTop);
    const anchorDelta = anchor >= 0 ? scrollTop - offsetOf(anchor) : 0;
    recomputeOffsets(minChangedIdx);
    if (anchor >= 0) {
      const nextTop = offsetOf(anchor) + Math.min(anchorDelta, heightOf(anchor)) + header();
      if (Math.abs(nextTop - el.scrollTop) > 0.5) el.scrollTop = nextTop;
    }
    layoutVersion.value++;
    updateRange();
    return true;
  }

  /** Scrolls so `index` is visible. `center` mirrors the old `scrollIntoView({ block: 'center' })`. */
  function scrollToIndex(index: number, align: 'center' | 'start' | 'nearest' = 'center', smooth = true) {
    const el = opts.scrollEl.value;
    if (!el || index < 0 || index >= n()) return;
    const top = offsetOf(index) + header();
    const h = heightOf(index);
    const viewH = el.clientHeight || 800;
    let target = top;
    if (align === 'center') target = top - viewH / 2 + h / 2;
    else if (align === 'nearest') {
      if (top >= el.scrollTop && top + h <= el.scrollTop + viewH) return;
      target = top < el.scrollTop ? top : top + h - viewH;
    }
    target = Math.max(0, Math.min(target, totalHeight.value + header() - viewH));
    // Smooth-scrolling across thousands of virtual rows renders every intermediate page; jump instead.
    const far = Math.abs(target - el.scrollTop) > viewH * 3;
    el.scrollTo({ top: target, behavior: smooth && !far ? 'smooth' : 'auto' });
    updateRange();
  }

  const visibleIndexes = computed<number[]>(() => {
    const { start, end } = range.value;
    const out = new Array<number>(Math.max(0, end - start));
    for (let i = start; i < end; i++) out[i - start] = i;
    return out;
  });

  onBeforeUnmount(() => {
    if (rafId != null) window.cancelAnimationFrame(rafId);
  });

  return {
    range,
    visibleIndexes,
    totalHeight,
    padTop,
    layoutVersion,
    rebuild,
    updateRange,
    onScroll,
    measureNow,
    scrollToIndex,
    offsetOf,
    heightOf,
    indexAt,
  };
}

export type VirtualList = ReturnType<typeof useVirtualList>;
