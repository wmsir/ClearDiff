import { computed, ref, watch, type ComputedRef, type Ref } from 'vue';

export type BookmarkSide = 'left' | 'right';

export interface TextBookmark {
  side: BookmarkSide;
  line: number;
  label?: string;
  createdAt: number;
}

export interface SerializedBookmarks {
  version: 1;
  left: number[];
  right: number[];
  labels?: Record<string, string>;
}

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export interface UseTextBookmarksOptions {
  /** Session or file-pair key used to persist bookmarks in storage. */
  sessionKey?: string | Ref<string>;
  /** Custom storage backend (defaults to window.localStorage when available). */
  storage?: StorageLike | null;
  /** Storage prefix for namespacing persisted bookmark sets. */
  storagePrefix?: string;
}

export const BOOKMARK_STORAGE_PREFIX = 'cleardiff.bookmarks.v1:';
const MAX_BOOKMARKS_PER_SIDE = 2000;

function getDefaultStorage(): StorageLike | null {
  try {
    if (typeof globalThis !== 'undefined' && 'localStorage' in globalThis && globalThis.localStorage) {
      return globalThis.localStorage;
    }
  } catch {
    // Restricted storage environment
  }
  return null;
}

function normalizeLineNumber(line: number): number | null {
  if (typeof line !== 'number' || !Number.isFinite(line)) return null;
  const n = Math.floor(line);
  return n >= 1 ? n : null;
}

function labelKey(side: BookmarkSide, line: number): string {
  return `${side}:${line}`;
}

export function findNextBookmarkLine(
  sortedLines: readonly number[],
  currentLine: number,
  wrap = true,
): number | null {
  if (sortedLines.length === 0) return null;
  for (let i = 0; i < sortedLines.length; i++) {
    if (sortedLines[i] > currentLine) return sortedLines[i];
  }
  return wrap ? sortedLines[0] : null;
}

export function findPrevBookmarkLine(
  sortedLines: readonly number[],
  currentLine: number,
  wrap = true,
): number | null {
  if (sortedLines.length === 0) return null;
  for (let i = sortedLines.length - 1; i >= 0; i--) {
    if (sortedLines[i] < currentLine) return sortedLines[i];
  }
  return wrap ? sortedLines[sortedLines.length - 1] : null;
}

export function serializeBookmarkSet(
  leftLines: readonly number[],
  rightLines: readonly number[],
  labels?: ReadonlyMap<string, string>,
): string {
  const payload: SerializedBookmarks = {
    version: 1,
    left: Array.from(new Set(leftLines.filter((n) => Number.isInteger(n) && n >= 1))).sort((a, b) => a - b),
    right: Array.from(new Set(rightLines.filter((n) => Number.isInteger(n) && n >= 1))).sort((a, b) => a - b),
  };
  if (labels && labels.size > 0) {
    const valid = new Set<string>([
      ...payload.left.map((l) => labelKey('left', l)),
      ...payload.right.map((l) => labelKey('right', l)),
    ]);
    const out: Record<string, string> = {};
    for (const [k, v] of labels.entries()) {
      if (valid.has(k) && v.trim()) {
        out[k] = v.trim();
      }
    }
    if (Object.keys(out).length > 0) {
      payload.labels = out;
    }
  }
  return JSON.stringify(payload);
}

export function deserializeBookmarkSet(
  raw: string | SerializedBookmarks,
): { left: number[]; right: number[]; labels: Map<string, string> } | null {
  let parsed: unknown = raw;
  if (typeof raw === 'string') {
    if (!raw.trim()) return null;
    try {
      parsed = JSON.parse(raw);
    } catch {
      return null;
    }
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
  const obj = parsed as Partial<SerializedBookmarks>;
  const cleanList = (arr: unknown): number[] => {
    if (!Array.isArray(arr)) return [];
    const set = new Set<number>();
    for (const item of arr) {
      const n = normalizeLineNumber(Number(item));
      if (n !== null && set.size < MAX_BOOKMARKS_PER_SIDE) set.add(n);
    }
    return Array.from(set).sort((a, b) => a - b);
  };
  const left = cleanList(obj.left);
  const right = cleanList(obj.right);
  const valid = new Set<string>([
    ...left.map((l) => labelKey('left', l)),
    ...right.map((l) => labelKey('right', l)),
  ]);
  const labels = new Map<string, string>();
  if (obj.labels && typeof obj.labels === 'object' && !Array.isArray(obj.labels)) {
    for (const [k, v] of Object.entries(obj.labels)) {
      if (valid.has(k) && typeof v === 'string' && v.trim()) {
        labels.set(k, v.trim());
      }
    }
  }
  return { left, right, labels };
}

export interface TextBookmarksApi {
  leftBookmarks: ComputedRef<number[]>;
  rightBookmarks: ComputedRef<number[]>;
  bookmarkCount: ComputedRef<number>;
  hasBookmark(side: BookmarkSide, line: number): boolean;
  toggleBookmark(side: BookmarkSide, line: number, label?: string): boolean;
  setBookmark(side: BookmarkSide, line: number, label?: string): boolean;
  removeBookmark(side: BookmarkSide, line: number): boolean;
  nextBookmark(side: BookmarkSide, currentLine: number, wrap?: boolean): number | null;
  prevBookmark(side: BookmarkSide, currentLine: number, wrap?: boolean): number | null;
  listBookmarks(side?: BookmarkSide): TextBookmark[];
  clearBookmarks(side?: BookmarkSide): void;
  serializeBookmarks(): string;
  restoreBookmarks(raw: string | SerializedBookmarks): boolean;
  adjustBookmarksForEdit(side: BookmarkSide, editStartLine: number, lineDelta: number): void;
}

export function useTextBookmarks(options: UseTextBookmarksOptions = {}): TextBookmarksApi {
  const storage = options.storage !== undefined ? options.storage : getDefaultStorage();
  const prefix = options.storagePrefix ?? BOOKMARK_STORAGE_PREFIX;

  const leftSet = ref<Map<number, { label?: string; createdAt: number }>>(new Map());
  const rightSet = ref<Map<number, { label?: string; createdAt: number }>>(new Map());

  const getMap = (side: BookmarkSide) => (side === 'left' ? leftSet.value : rightSet.value);

  const getStorageKey = (): string | null => {
    const raw =
      typeof options.sessionKey === 'string'
        ? options.sessionKey
        : options.sessionKey?.value ?? '';
    const trimmed = raw.trim();
    return trimmed ? `${prefix}${trimmed}` : null;
  };

  const persist = (): void => {
    if (!storage) return;
    const key = getStorageKey();
    if (!key) return;
    try {
      if (leftSet.value.size === 0 && rightSet.value.size === 0) {
        storage.removeItem(key);
      } else {
        storage.setItem(key, serializeBookmarks());
      }
    } catch {
      // Ignore storage quota errors
    }
  };

  const loadFromStorage = (): void => {
    leftSet.value = new Map();
    rightSet.value = new Map();
    if (!storage) return;
    const key = getStorageKey();
    if (!key) return;
    try {
      const raw = storage.getItem(key);
      if (raw) restoreBookmarks(raw, false);
    } catch {
      // Ignore storage read errors
    }
  };

  const leftBookmarks = computed(() =>
    Array.from(leftSet.value.keys()).sort((a, b) => a - b),
  );
  const rightBookmarks = computed(() =>
    Array.from(rightSet.value.keys()).sort((a, b) => a - b),
  );
  const bookmarkCount = computed(() => leftSet.value.size + rightSet.value.size);

  function hasBookmark(side: BookmarkSide, line: number): boolean {
    const n = normalizeLineNumber(line);
    return n !== null && getMap(side).has(n);
  }

  function setBookmark(side: BookmarkSide, line: number, label?: string): boolean {
    const n = normalizeLineNumber(line);
    if (n === null) return false;
    const map = new Map(getMap(side));
    if (!map.has(n) && map.size >= MAX_BOOKMARKS_PER_SIDE) return false;
    const cleanLabel = label?.trim() || undefined;
    map.set(n, { label: cleanLabel, createdAt: Date.now() });
    if (side === 'left') leftSet.value = map;
    else rightSet.value = map;
    persist();
    return true;
  }

  function removeBookmark(side: BookmarkSide, line: number): boolean {
    const n = normalizeLineNumber(line);
    if (n === null) return false;
    const current = getMap(side);
    if (!current.has(n)) return false;
    const map = new Map(current);
    map.delete(n);
    if (side === 'left') leftSet.value = map;
    else rightSet.value = map;
    persist();
    return true;
  }

  function toggleBookmark(side: BookmarkSide, line: number, label?: string): boolean {
    const n = normalizeLineNumber(line);
    if (n === null) return false;
    if (getMap(side).has(n)) {
      removeBookmark(side, n);
      return false;
    }
    setBookmark(side, n, label);
    return true;
  }

  function nextBookmark(side: BookmarkSide, currentLine: number, wrap = true): number | null {
    const sorted = side === 'left' ? leftBookmarks.value : rightBookmarks.value;
    return findNextBookmarkLine(sorted, currentLine, wrap);
  }

  function prevBookmark(side: BookmarkSide, currentLine: number, wrap = true): number | null {
    const sorted = side === 'left' ? leftBookmarks.value : rightBookmarks.value;
    return findPrevBookmarkLine(sorted, currentLine, wrap);
  }

  function listBookmarks(side?: BookmarkSide): TextBookmark[] {
    const out: TextBookmark[] = [];
    const pushSide = (s: BookmarkSide, sorted: number[], map: Map<number, { label?: string; createdAt: number }>) => {
      for (const line of sorted) {
        const meta = map.get(line);
        if (!meta) continue;
        const item: TextBookmark = { side: s, line, createdAt: meta.createdAt };
        if (meta.label) item.label = meta.label;
        out.push(item);
      }
    };
    if (!side || side === 'left') pushSide('left', leftBookmarks.value, leftSet.value);
    if (!side || side === 'right') pushSide('right', rightBookmarks.value, rightSet.value);
    return out;
  }

  function clearBookmarks(side?: BookmarkSide): void {
    if (!side || side === 'left') leftSet.value = new Map();
    if (!side || side === 'right') rightSet.value = new Map();
    persist();
  }

  function serializeBookmarks(): string {
    const labels = new Map<string, string>();
    for (const [line, meta] of leftSet.value.entries()) {
      if (meta.label) labels.set(labelKey('left', line), meta.label);
    }
    for (const [line, meta] of rightSet.value.entries()) {
      if (meta.label) labels.set(labelKey('right', line), meta.label);
    }
    return serializeBookmarkSet(leftBookmarks.value, rightBookmarks.value, labels);
  }

  function restoreBookmarks(raw: string | SerializedBookmarks, shouldPersist = true): boolean {
    const decoded = deserializeBookmarkSet(raw);
    if (!decoded) return false;
    const now = Date.now();
    const nextLeft = new Map<number, { label?: string; createdAt: number }>();
    const nextRight = new Map<number, { label?: string; createdAt: number }>();
    for (const line of decoded.left) {
      nextLeft.set(line, { label: decoded.labels.get(labelKey('left', line)), createdAt: now });
    }
    for (const line of decoded.right) {
      nextRight.set(line, { label: decoded.labels.get(labelKey('right', line)), createdAt: now });
    }
    leftSet.value = nextLeft;
    rightSet.value = nextRight;
    if (shouldPersist) persist();
    return true;
  }

  function adjustBookmarksForEdit(
    side: BookmarkSide,
    editStartLine: number,
    lineDelta: number,
  ): void {
    if (!lineDelta || !Number.isFinite(lineDelta)) return;
    const current = getMap(side);
    if (current.size === 0) return;
    const next = new Map<number, { label?: string; createdAt: number }>();
    for (const [line, meta] of current.entries()) {
      if (line < editStartLine) {
        next.set(line, meta);
      } else if (lineDelta > 0) {
        next.set(line + lineDelta, meta);
      } else {
        const deletedEnd = editStartLine - lineDelta - 1;
        if (line > deletedEnd) {
          next.set(Math.max(1, line + lineDelta), meta);
        }
      }
    }
    if (side === 'left') leftSet.value = next;
    else rightSet.value = next;
    persist();
  }

  loadFromStorage();

  if (options.sessionKey && typeof options.sessionKey !== 'string') {
    watch(options.sessionKey, () => {
      loadFromStorage();
    });
  }

  return {
    leftBookmarks,
    rightBookmarks,
    bookmarkCount,
    hasBookmark,
    toggleBookmark,
    setBookmark,
    removeBookmark,
    nextBookmark,
    prevBookmark,
    listBookmarks,
    clearBookmarks,
    serializeBookmarks,
    restoreBookmarks,
    adjustBookmarksForEdit,
  };
}
