import { computed, ref, type ComputedRef, type Ref } from 'vue';

export interface CursorRange {
  start: number;
  end: number;
}

export interface LineColPosition {
  /** 1-based line number */
  line: number;
  /** 1-based column number */
  col: number;
}

export interface MultiCursorTransaction {
  beforeText: string;
  afterText: string;
  beforeRanges: CursorRange[];
  afterRanges: CursorRange[];
}

export interface MultiCursorEditResult {
  text: string;
  ranges: CursorRange[];
  transaction: MultiCursorTransaction;
}

export interface SelectOccurrenceOptions {
  caseSensitive?: boolean;
  wholeWord?: boolean;
  wrap?: boolean;
}

const MAX_UNDO_HISTORY = 100;

function isWordCharacter(ch: string): boolean {
  return Boolean(ch) && (ch === '_' || ch === '$' || /[\p{L}\p{N}]/u.test(ch));
}

function clampOffset(offset: number, textLength: number): number {
  if (!Number.isFinite(offset)) return 0;
  return Math.max(0, Math.min(textLength, Math.floor(offset)));
}

/**
 * Normalizes, deterministically sorts (ascending by offset), deduplicates,
 * and merges overlapping cursor ranges.
 */
export function normalizeRanges(
  ranges: readonly CursorRange[],
  textLength: number,
): CursorRange[] {
  if (ranges.length === 0) return [];
  const cleaned = ranges
    .map((r) => {
      const a = clampOffset(r.start, textLength);
      const b = clampOffset(r.end, textLength);
      return a <= b ? { start: a, end: b } : { start: b, end: a };
    })
    .sort((a, b) => a.start - b.start || a.end - b.end);

  const merged: CursorRange[] = [cleaned[0]];
  for (let i = 1; i < cleaned.length; i++) {
    const cur = cleaned[i];
    const last = merged[merged.length - 1];
    // Merge overlapping ranges or identical zero-width carets; keep distinct adjacent selections separate
    const overlaps =
      (cur.start === last.start && cur.end === last.end) ||
      cur.start < last.end ||
      (last.start < last.end && cur.start === last.end && cur.start === cur.end);
    if (overlaps) {
      last.end = Math.max(last.end, cur.end);
    } else {
      merged.push(cur);
    }
  }
  return merged;
}

/**
 * Converts 1-based (line, col) coordinates into a 0-based character offset.
 */
export function lineColToOffset(text: string, line: number, col: number): number {
  const targetLine = Math.max(1, Math.floor(line));
  const targetCol = Math.max(1, Math.floor(col));
  let curLine = 1;
  let lineStart = 0;

  for (let i = 0; i < text.length && curLine < targetLine; i++) {
    if (text.charCodeAt(i) === 10) {
      curLine++;
      lineStart = i + 1;
    }
  }

  let lineEnd = text.indexOf('\n', lineStart);
  if (lineEnd < 0) lineEnd = text.length;
  if (lineEnd > lineStart && text.charCodeAt(lineEnd - 1) === 13) {
    lineEnd--;
  }
  const lineLen = Math.max(0, lineEnd - lineStart);
  return lineStart + Math.min(lineLen, targetCol - 1);
}

/**
 * Converts a 0-based character offset into 1-based (line, col) coordinates.
 */
export function offsetToLineCol(text: string, offset: number): LineColPosition {
  const clamped = clampOffset(offset, text.length);
  let line = 1;
  let lineStart = 0;
  for (let i = 0; i < clamped; i++) {
    if (text.charCodeAt(i) === 10) {
      line++;
      lineStart = i + 1;
    }
  }
  return { line, col: clamped - lineStart + 1 };
}

/**
 * Expands a collapsed caret inside an identifier into the full word range.
 */
export function expandWordAtOffset(text: string, offset: number): CursorRange {
  const pos = clampOffset(offset, text.length);
  let start = pos;
  let end = pos;
  while (start > 0 && isWordCharacter(text[start - 1])) start--;
  while (end < text.length && isWordCharacter(text[end])) end++;
  return { start, end };
}

function isWholeWordMatch(text: string, start: number, end: number): boolean {
  const beforeOk = start === 0 || !isWordCharacter(text[start - 1]);
  const afterOk = end >= text.length || !isWordCharacter(text[end]);
  return beforeOk && afterOk;
}

function overlapsAny(candidate: CursorRange, existing: readonly CursorRange[]): boolean {
  for (const r of existing) {
    if (candidate.start < r.end && candidate.end > r.start) return true;
    if (candidate.start === r.start && candidate.end === r.end) return true;
  }
  return false;
}

/**
 * Ctrl+D multi-occurrence selection:
 * - If given a single collapsed caret, selects the word under the caret first.
 * - Otherwise locates the next unmatched occurrence of the active selection
 *   (wrapping from the top of the file when `wrap` is enabled) and appends it.
 */
export function selectNextOccurrence(
  text: string,
  selection: CursorRange | readonly CursorRange[],
  options: SelectOccurrenceOptions = {},
): CursorRange[] {
  const caseSensitive = options.caseSensitive ?? true;
  const wholeWord = options.wholeWord ?? false;
  const wrap = options.wrap ?? true;

  const initialList = Array.isArray(selection)
    ? selection
    : [selection as CursorRange];
  const current = normalizeRanges(initialList, text.length);
  if (current.length === 0) return [];

  if (current.length === 1 && current[0].start === current[0].end) {
    const expanded = expandWordAtOffset(text, current[0].start);
    return [expanded];
  }

  const anchor = current[current.length - 1];
  const rawNeedle = text.slice(anchor.start, anchor.end);
  if (!rawNeedle) return current;

  const haystack = caseSensitive ? text : text.toLowerCase();
  const needle = caseSensitive ? rawNeedle : rawNeedle.toLowerCase();

  const findNextFrom = (fromPos: number, limitPos: number): CursorRange | null => {
    let idx = haystack.indexOf(needle, fromPos);
    while (idx >= 0 && idx < limitPos) {
      const candidate: CursorRange = { start: idx, end: idx + needle.length };
      if ((!wholeWord || isWholeWordMatch(text, candidate.start, candidate.end)) && !overlapsAny(candidate, current)) {
        return candidate;
      }
      idx = haystack.indexOf(needle, idx + 1);
    }
    return null;
  };

  let next = findNextFrom(anchor.end, text.length);
  if (!next && wrap) {
    next = findNextFrom(0, anchor.start);
  }
  if (!next) return current;

  return normalizeRanges([...current, next], text.length);
}

/**
 * Ctrl+Shift+L helper: selects every occurrence of the active selection/word.
 */
export function selectAllOccurrences(
  text: string,
  selection: CursorRange,
  options: Omit<SelectOccurrenceOptions, 'wrap'> = {},
): CursorRange[] {
  const caseSensitive = options.caseSensitive ?? true;
  const wholeWord = options.wholeWord ?? false;

  const norm = normalizeRanges([selection], text.length);
  if (norm.length === 0) return [];
  const base = norm[0].start === norm[0].end ? expandWordAtOffset(text, norm[0].start) : norm[0];
  const rawNeedle = text.slice(base.start, base.end);
  if (!rawNeedle) return [base];

  const haystack = caseSensitive ? text : text.toLowerCase();
  const needle = caseSensitive ? rawNeedle : rawNeedle.toLowerCase();
  const found: CursorRange[] = [];

  let idx = haystack.indexOf(needle, 0);
  while (idx >= 0) {
    const candidate: CursorRange = { start: idx, end: idx + needle.length };
    if (!wholeWord || isWholeWordMatch(text, candidate.start, candidate.end)) {
      found.push(candidate);
      idx = haystack.indexOf(needle, candidate.end);
    } else {
      idx = haystack.indexOf(needle, idx + 1);
    }
  }
  return found.length > 0 ? normalizeRanges(found, text.length) : [base];
}

/**
 * Alt+Click cursor placement: adds a caret at 1-based `(line, col)` in sorted order
 * (or toggles off an already-existing caret when multiple carets are active).
 */
export function addCursorAt(
  text: string,
  existingRanges: readonly CursorRange[],
  line: number,
  col: number,
): CursorRange[] {
  const offset = lineColToOffset(text, line, col);
  const current = normalizeRanges(existingRanges, text.length);
  const dupIdx = current.findIndex((r) => r.start === offset && r.end === offset);
  if (dupIdx >= 0 && current.length > 1) {
    return current.filter((_, idx) => idx !== dupIdx);
  }
  return normalizeRanges([...current, { start: offset, end: offset }], text.length);
}

/**
 * Applies a multi-cursor edit across all sorted/merged ranges in a single
 * deterministic pass and returns an undo-safe single-transaction snapshot.
 */
export function applyMultiCursorEdit(
  text: string,
  ranges: readonly CursorRange[],
  replacement: string | ((selected: string, index: number) => string),
): MultiCursorEditResult {
  const sorted = normalizeRanges(ranges, text.length);
  if (sorted.length === 0) {
    return {
      text,
      ranges: [],
      transaction: {
        beforeText: text,
        afterText: text,
        beforeRanges: [],
        afterRanges: [],
      },
    };
  }

  let out = '';
  let cursor = 0;
  const nextRanges: CursorRange[] = [];

  for (let i = 0; i < sorted.length; i++) {
    const range = sorted[i];
    out += text.slice(cursor, range.start);
    const selected = text.slice(range.start, range.end);
    const inserted =
      typeof replacement === 'function' ? replacement(selected, i) : replacement;
    const newStart = out.length;
    out += inserted;
    const newEnd = out.length;
    nextRanges.push({ start: newStart, end: newEnd });
    cursor = range.end;
  }
  out += text.slice(cursor);

  return {
    text: out,
    ranges: nextRanges,
    transaction: {
      beforeText: text,
      afterText: out,
      beforeRanges: sorted.map((r) => ({ ...r })),
      afterRanges: nextRanges.map((r) => ({ ...r })),
    },
  };
}

/**
 * Inserts text at every cursor (replacing any active selections) and collapses
 * each cursor deterministically to the end of its inserted text in one undo-safe transaction.
 */
export function applyMultiCursorInsert(
  text: string,
  ranges: readonly CursorRange[],
  insertion: string,
): MultiCursorEditResult {
  const edited = applyMultiCursorEdit(text, ranges, insertion);
  const collapsed = edited.ranges.map((r) => ({ start: r.end, end: r.end }));
  return {
    text: edited.text,
    ranges: collapsed,
    transaction: {
      beforeText: edited.transaction.beforeText,
      afterText: edited.text,
      beforeRanges: edited.transaction.beforeRanges,
      afterRanges: collapsed.map((r) => ({ ...r })),
    },
  };
}

export interface MultiCursorApi {
  text: Ref<string>;
  ranges: Ref<CursorRange[]>;
  isMultiCursor: ComputedRef<boolean>;
  cursorCount: ComputedRef<number>;
  canUndo: ComputedRef<boolean>;
  canRedo: ComputedRef<boolean>;
  setPrimarySelection(start: number, end?: number): void;
  selectNextOccurrence(textOverride?: string, options?: SelectOccurrenceOptions): CursorRange[];
  selectAllOccurrences(
    textOverride?: string,
    options?: Omit<SelectOccurrenceOptions, 'wrap'>,
  ): CursorRange[];
  addCursorAt(line: number, col: number, textOverride?: string): CursorRange[];
  applyEdit(
    replacement: string | ((selected: string, index: number) => string),
    textOverride?: string,
  ): MultiCursorEditResult;
  applyInsert(insertion: string, textOverride?: string): MultiCursorEditResult;
  clearExtraCursors(): void;
  undo(): MultiCursorTransaction | null;
  redo(): MultiCursorTransaction | null;
}

export function useMultiCursor(initialText?: Ref<string> | string): MultiCursorApi {
  const textRef: Ref<string> =
    typeof initialText === 'string'
      ? ref(initialText)
      : initialText ?? ref('');
  const ranges = ref<CursorRange[]>([{ start: 0, end: 0 }]);
  const undoStack = ref<MultiCursorTransaction[]>([]);
  const redoStack = ref<MultiCursorTransaction[]>([]);

  const cursorCount = computed(() => ranges.value.length);
  const isMultiCursor = computed(() => ranges.value.length > 1);
  const canUndo = computed(() => undoStack.value.length > 0);
  const canRedo = computed(() => redoStack.value.length > 0);

  function setPrimarySelection(start: number, end = start): void {
    ranges.value = normalizeRanges([{ start, end }], textRef.value.length);
  }

  function selectNext(
    textOverride?: string,
    options?: SelectOccurrenceOptions,
  ): CursorRange[] {
    const src = textOverride !== undefined ? textOverride : textRef.value;
    const next = selectNextOccurrence(src, ranges.value, options);
    ranges.value = next;
    return next;
  }

  function selectAll(
    textOverride?: string,
    options?: Omit<SelectOccurrenceOptions, 'wrap'>,
  ): CursorRange[] {
    const src = textOverride !== undefined ? textOverride : textRef.value;
    const primary = ranges.value[0] ?? { start: 0, end: 0 };
    const next = selectAllOccurrences(src, primary, options);
    ranges.value = next;
    return next;
  }

  function addCursor(line: number, col: number, textOverride?: string): CursorRange[] {
    const src = textOverride !== undefined ? textOverride : textRef.value;
    const next = addCursorAt(src, ranges.value, line, col);
    ranges.value = next;
    return next;
  }

  function recordTransaction(tx: MultiCursorTransaction): void {
    const nextUndo = [...undoStack.value, tx];
    if (nextUndo.length > MAX_UNDO_HISTORY) {
      nextUndo.splice(0, nextUndo.length - MAX_UNDO_HISTORY);
    }
    undoStack.value = nextUndo;
    redoStack.value = [];
  }

  function applyEdit(
    replacement: string | ((selected: string, index: number) => string),
    textOverride?: string,
  ): MultiCursorEditResult {
    const src = textOverride !== undefined ? textOverride : textRef.value;
    const res = applyMultiCursorEdit(src, ranges.value, replacement);
    textRef.value = res.text;
    ranges.value = res.ranges;
    if (res.transaction.beforeText !== res.transaction.afterText) {
      recordTransaction(res.transaction);
    }
    return res;
  }

  function applyInsert(insertion: string, textOverride?: string): MultiCursorEditResult {
    const src = textOverride !== undefined ? textOverride : textRef.value;
    const res = applyMultiCursorInsert(src, ranges.value, insertion);
    textRef.value = res.text;
    ranges.value = res.ranges;
    if (res.transaction.beforeText !== res.transaction.afterText) {
      recordTransaction(res.transaction);
    }
    return res;
  }

  function clearExtraCursors(): void {
    if (ranges.value.length <= 1) return;
    ranges.value = [ranges.value[0]];
  }

  function undo(): MultiCursorTransaction | null {
    if (undoStack.value.length === 0) return null;
    const stack = [...undoStack.value];
    const tx = stack.pop()!;
    undoStack.value = stack;
    redoStack.value = [...redoStack.value, tx];
    textRef.value = tx.beforeText;
    ranges.value = tx.beforeRanges.map((r) => ({ ...r }));
    return tx;
  }

  function redo(): MultiCursorTransaction | null {
    if (redoStack.value.length === 0) return null;
    const stack = [...redoStack.value];
    const tx = stack.pop()!;
    redoStack.value = stack;
    undoStack.value = [...undoStack.value, tx];
    textRef.value = tx.afterText;
    ranges.value = tx.afterRanges.map((r) => ({ ...r }));
    return tx;
  }

  return {
    text: textRef,
    ranges,
    isMultiCursor,
    cursorCount,
    canUndo,
    canRedo,
    setPrimarySelection,
    selectNextOccurrence: selectNext,
    selectAllOccurrences: selectAll,
    addCursorAt: addCursor,
    applyEdit,
    applyInsert,
    clearExtraCursors,
    undo,
    redo,
  };
}
