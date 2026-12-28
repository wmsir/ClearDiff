import type {
  AlignedDiffRow,
  DiffHunkSummary,
  DiffRowKind,
  InlineSpan,
  LargeTextFileMeta,
  LargeTextWindowPair,
  MergeHunk,
  TextDiffOptions,
  TextDiffResult,
  ThreeWayMergeResult,
} from '../types';
import { htmlLangTag, tr as trWeb } from '../../i18n';
import { detectLanguage } from '../../utils/format';
import { annotateMovedBlocks } from '../../utils/movedBlocks';
import { compileSafeRegex } from '../../utils/safeRegex';
import {
  base64ToBytes,
  DEMO_FILES,
  DEMO_MTIMES,
  decUtf8,
  ensureDemoSeeded,
  friendlyReadError,
  getHarmonyBridge,
  harmonyReadFileChunk,
  isNativeFsPath,
  MSG_CANNOT_READ_FILE,
  statFileWeb,
} from './bridgeDemo';

export type DiffAlgorithmKindWeb = TextDiffOptions['algorithm'] | 'histogram';

export interface TextReplacementRule {
  leftPattern: string;
  rightPattern: string;
  isRegex?: boolean;
  caseSensitive?: boolean;
}

export type TextDiffOptionsWeb = Omit<TextDiffOptions, 'algorithm'> & {
  algorithm: DiffAlgorithmKindWeb;
  replacements?: TextReplacementRule[];
};

type CompiledReplacement = (line: string) => string;

const MAX_REPLACEMENT_RULES = 32;

function escapeRegexLiteral(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function compileReplacementRules(rules?: TextReplacementRule[]): CompiledReplacement[] {
  if (!rules || rules.length === 0) return [];
  const compiled: CompiledReplacement[] = [];
  const limit = Math.min(rules.length, MAX_REPLACEMENT_RULES);
  for (let i = 0; i < limit; i++) {
    const rule = rules[i];
    if (!rule || typeof rule.leftPattern !== 'string' || rule.leftPattern.length === 0) {
      continue;
    }
    const rightVal = typeof rule.rightPattern === 'string' ? rule.rightPattern : '';
    const caseSensitive = Boolean(rule.caseSensitive);
    if (rule.isRegex) {
      const re = compileSafeRegex(rule.leftPattern, caseSensitive ? 'g' : 'gi');
      if (!re) continue;
      compiled.push((line: string) => line.replace(re, rightVal));
    } else if (caseSensitive) {
      const needle = rule.leftPattern;
      compiled.push((line: string) => (line.includes(needle) ? line.split(needle).join(rightVal) : line));
    } else {
      const escaped = escapeRegexLiteral(rule.leftPattern);
      try {
        const re = new RegExp(escaped, 'gi');
        compiled.push((line: string) => line.replace(re, () => rightVal));
      } catch {
        // skip invalid pattern
      }
    }
  }
  return compiled;
}

function applyReplacementRules(line: string, rules: CompiledReplacement[]): string {
  let out = line;
  for (let i = 0; i < rules.length; i++) {
    out = rules[i](out);
  }
  return out;
}

// ---------- Text Diff Engine (Linear-Space Myers O(ND) + Patience + Histogram + Inline Diff) ----------

function normalizeLine(
  line: string,
  opts: TextDiffOptionsWeb,
  regexes: RegExp[],
  replacements?: CompiledReplacement[],
): string {
  let s = opts.ignoreLineEndings ? line.replace(/\r$/, '') : line;
  if (replacements && replacements.length > 0) {
    s = applyReplacementRules(s, replacements);
  }
  if (opts.ignoreComments) {
    const t = s.trimStart();
    if (t.startsWith('//') || t.startsWith('#') || t.startsWith('--')) return '';
    s = s.replace(/\/\*[\s\S]*?\*\//g, '');
  }
  for (const re of regexes) s = s.replace(re, '');
  if (opts.ignoreNumbers) s = s.replace(/\d+(?:\.\d+)?/g, '');
  if (opts.ignoreBlankLines && s.trim() === '') return '';
  if (opts.whitespace === 'ignoreLeading') s = s.trimStart();
  else if (opts.whitespace === 'ignoreTrailing') s = s.trimEnd();
  else if (opts.whitespace === 'ignoreChanges') s = s.replace(/\s+/g, ' ').trim();
  else if (opts.whitespace === 'ignoreAll') s = s.replace(/\s+/g, '');
  if (opts.ignoreCase) s = s.toLowerCase();
  return s;
}

export interface DiffOp {
  type: 'equal' | 'delete' | 'insert' | 'replace';
  a0: number;
  a1: number;
  b0: number;
  b1: number;
}

const MAX_MYERS_D = 4096;
const MAX_MYERS_STEP_BUDGET = 12_000_000;
const MAX_HISTOGRAM_OCCURRENCES = 64;

interface HistogramAnchorResult {
  found: boolean;
  hasCommon: boolean;
  a0: number;
  a1: number;
  b0: number;
  b1: number;
}

/**
 * Git-style Histogram LCS anchor finder over integer-interned token arrays.
 * Uses reusable O(vocab) scratch arrays cleaned in O(a1 - a0) per call so recursive
 * subproblems perform zero heap allocations. Selects the lowest-occurrence common
 * contiguous region (ties broken by longest matching run).
 */
function findHistogramAnchorInt(
  a: Int32Array,
  b: Int32Array,
  a0: number,
  a1: number,
  b0: number,
  b1: number,
  histCount: Int32Array,
  histHead: Int32Array,
  histNext: Int32Array,
): HistogramAnchorResult {
  // Build singly-linked position lists in ascending order for a[a0..a1)
  for (let i = a1 - 1; i >= a0; i--) {
    const id = a[i];
    histCount[id]++;
    histNext[i] = histHead[id];
    histHead[id] = i;
  }

  let bestOcc = MAX_HISTOGRAM_OCCURRENCES + 1;
  let bestLen = 0;
  let bestA = -1;
  let bestB = -1;
  let hasCommon = false;

  let j = b0;
  while (j < b1) {
    const id = b[j];
    const cnt = histCount[id];
    if (cnt === 0) {
      j++;
      continue;
    }
    hasCommon = true;
    if (cnt > MAX_HISTOGRAM_OCCURRENCES || cnt > bestOcc) {
      j++;
      continue;
    }
    let nextJ = j + 1;
    for (let i = histHead[id]; i !== -1; i = histNext[i]) {
      let loA = i;
      let loB = j;
      while (loA > a0 && loB > b0 && a[loA - 1] === b[loB - 1]) {
        loA--;
        loB--;
      }
      let hiA = i + 1;
      let hiB = j + 1;
      while (hiA < a1 && hiB < b1 && a[hiA] === b[hiB]) {
        hiA++;
        hiB++;
      }
      let minOcc = cnt;
      for (let k = loA; k < hiA; k++) {
        const occ = histCount[a[k]];
        if (occ < minOcc) minOcc = occ;
      }
      const len = hiA - loA;
      if (minOcc < bestOcc || (minOcc === bestOcc && len > bestLen)) {
        bestOcc = minOcc;
        bestLen = len;
        bestA = loA;
        bestB = loB;
      }
      if (hiB > nextJ) nextJ = hiB;
    }
    j = nextJ;
  }

  // Reset only touched entries in O(a1 - a0)
  for (let i = a0; i < a1; i++) {
    const id = a[i];
    histCount[id] = 0;
    histHead[id] = -1;
  }

  return {
    found: bestLen > 0,
    hasCommon,
    a0: bestA,
    a1: bestA + bestLen,
    b0: bestB,
    b1: bestB + bestLen,
  };
}

/** Finds Patience unique-line anchors over integer-interned token arrays in O((N+M) + U log U). */
function findPatienceAnchorsInt(
  a: Int32Array,
  b: Int32Array,
  a0: number,
  a1: number,
  b0: number,
  b1: number,
  vocabSize: number,
): Array<[number, number]> {
  const aPos = new Int32Array(vocabSize).fill(-2);
  for (let i = a0; i < a1; i++) {
    const id = a[i];
    aPos[id] = aPos[id] === -2 ? i : -1;
  }
  const bPos = new Int32Array(vocabSize).fill(-2);
  for (let j = b0; j < b1; j++) {
    const id = b[j];
    if (aPos[id] < 0) continue;
    bPos[id] = bPos[id] === -2 ? j : -1;
  }

  const pairs: Array<[number, number]> = [];
  for (let i = a0; i < a1; i++) {
    const id = a[i];
    if (aPos[id] !== i) continue;
    const j = bPos[id];
    if (j >= 0) {
      pairs.push([i, j]);
    }
  }
  if (pairs.length === 0) return pairs;

  // O(U log U) Longest Increasing Subsequence on b-indices
  const tails: number[] = [];
  const prev = new Int32Array(pairs.length).fill(-1);
  for (let i = 0; i < pairs.length; i++) {
    const bj = pairs[i][1];
    let lo = 0;
    let hi = tails.length;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (pairs[tails[mid]][1] < bj) lo = mid + 1;
      else hi = mid;
    }
    if (lo > 0) prev[i] = tails[lo - 1];
    tails[lo] = i;
  }

  const lis: Array<[number, number]> = [];
  let cur = tails[tails.length - 1];
  while (cur >= 0) {
    lis.push(pairs[cur]);
    cur = prev[cur];
  }
  lis.reverse();
  return lis;
}

interface MyersMiddleSplit {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

function findMyersMiddleSnakeInt(
  a: Int32Array,
  b: Int32Array,
  a0: number,
  a1: number,
  b0: number,
  b1: number,
  vf: Int32Array,
  vb: Int32Array,
  vOffset: number,
  budget: { remaining: number },
): MyersMiddleSplit | null {
  const N = a1 - a0;
  const M = b1 - b0;
  const maxD = Math.ceil((N + M) / 2);
  const dLimit = Math.min(maxD, vOffset - 1);
  const delta = N - M;
  const front = (delta & 1) !== 0;

  vf[vOffset + 1] = 0;
  vb[vOffset + 1] = 0;

  let dReached = 0;
  let result: MyersMiddleSplit | null = null;

  for (let d = 0; d <= dLimit; d++) {
    dReached = d;
    if (budget.remaining <= 0) break;

    // Forward pass (k1 = x1 - y1, clamped to [-M, N])
    let k1Lo = -d;
    if (k1Lo < -M) k1Lo = -M + (((-M ^ d) & 1) !== 0 ? 1 : 0);
    const k1Hi = Math.min(d, N);

    for (let k1 = k1Lo; k1 <= k1Hi; k1 += 2) {
      budget.remaining--;
      const leftVal = k1 > -d ? vf[vOffset + k1 - 1] : -1;
      const rightVal = k1 < d || d === 0 ? vf[vOffset + k1 + 1] : -1;
      if (leftVal === -1 && rightVal === -1) {
        vf[vOffset + k1] = -1;
        continue;
      }
      let x1: number;
      if (leftVal === -1 || (rightVal !== -1 && leftVal < rightVal)) {
        x1 = rightVal;
      } else {
        x1 = leftVal + 1;
      }
      let y1 = x1 - k1;
      if (x1 > N || y1 > M || x1 < 0 || y1 < 0) {
        vf[vOffset + k1] = -1;
        continue;
      }
      const xStart = x1;
      const yStart = y1;
      while (x1 < N && y1 < M && a[a0 + x1] === b[b0 + y1]) {
        x1++;
        y1++;
      }
      vf[vOffset + k1] = x1;

      if (front) {
        const k2 = delta - k1;
        if (k2 >= -(d - 1) && k2 <= d - 1) {
          const x2 = vb[vOffset + k2];
          if (x2 !== -1 && x1 >= N - x2) {
            result = { x0: xStart, y0: yStart, x1, y1 };
            break;
          }
        }
      }
    }
    if (result) break;

    // Backward pass (k2 = x2 - y2 where x2 = N - x, y2 = M - y)
    let k2Lo = -d;
    if (k2Lo < -M) k2Lo = -M + (((-M ^ d) & 1) !== 0 ? 1 : 0);
    const k2Hi = Math.min(d, N);

    for (let k2 = k2Lo; k2 <= k2Hi; k2 += 2) {
      budget.remaining--;
      const leftVal = k2 > -d ? vb[vOffset + k2 - 1] : -1;
      const rightVal = k2 < d || d === 0 ? vb[vOffset + k2 + 1] : -1;
      if (leftVal === -1 && rightVal === -1) {
        vb[vOffset + k2] = -1;
        continue;
      }
      let x2: number;
      if (leftVal === -1 || (rightVal !== -1 && leftVal < rightVal)) {
        x2 = rightVal;
      } else {
        x2 = leftVal + 1;
      }
      let y2 = x2 - k2;
      if (x2 > N || y2 > M || x2 < 0 || y2 < 0) {
        vb[vOffset + k2] = -1;
        continue;
      }
      const x2Start = x2;
      const y2Start = y2;
      while (x2 < N && y2 < M && a[a1 - 1 - x2] === b[b1 - 1 - y2]) {
        x2++;
        y2++;
      }
      vb[vOffset + k2] = x2;

      if (!front) {
        const k1 = delta - k2;
        if (k1 >= -d && k1 <= d) {
          const x1 = vf[vOffset + k1];
          if (x1 !== -1 && x1 >= N - x2) {
            result = {
              x0: N - x2,
              y0: M - y2,
              x1: N - x2Start,
              y1: M - y2Start,
            };
            break;
          }
        }
      }
    }
    if (result) break;
  }

  // Clean only the touched diagonal range back to -1 in O(dReached).
  const resetStart = Math.max(0, vOffset - dReached - 1);
  const resetEnd = Math.min(vf.length, vOffset + dReached + 2);
  vf.fill(-1, resetStart, resetEnd);
  vb.fill(-1, resetStart, resetEnd);
  return result;
}

function pushCoalescedOp(ops: DiffOp[], next: DiffOp): void {
  if (next.a0 === next.a1 && next.b0 === next.b1) return;
  const prev = ops[ops.length - 1];
  if (!prev) {
    ops.push(next);
    return;
  }
  if (prev.type === 'equal' && next.type === 'equal' && prev.a1 === next.a0 && prev.b1 === next.b0) {
    prev.a1 = next.a1;
    prev.b1 = next.b1;
    return;
  }
  if (prev.type !== 'equal' && next.type !== 'equal' && prev.a1 === next.a0 && prev.b1 === next.b0) {
    prev.a1 = next.a1;
    prev.b1 = next.b1;
    const hasA = prev.a1 > prev.a0;
    const hasB = prev.b1 > prev.b0;
    prev.type = hasA && hasB ? 'replace' : hasA ? 'delete' : 'insert';
    return;
  }
  ops.push(next);
}

/**
 * Exact O((N+M)D) linear-space Myers divide-and-conquer diff with optional Patience
 * unique-line anchoring or Git-style Histogram lowest-occurrence anchoring. Trims common
 * prefix/suffix upfront and interns the middle slices into dense Int32Array token IDs.
 */
export function lcsDiffOps(
  a: string[],
  b: string[],
  algorithm: DiffAlgorithmKindWeb = 'myers',
): { ops: DiffOp[]; approximate: boolean } {
  const ops: DiffOp[] = [];
  let approximate = false;
  const lenA = a.length;
  const lenB = b.length;
  if (lenA === 0 && lenB === 0) return { ops, approximate };

  // Fast O(min(N,M)) outer prefix & suffix trim before interning
  let pre = 0;
  const minLen = Math.min(lenA, lenB);
  while (pre < minLen && a[pre] === b[pre]) pre++;
  let endA = lenA;
  let endB = lenB;
  while (endA > pre && endB > pre && a[endA - 1] === b[endB - 1]) {
    endA--;
    endB--;
  }
  if (pre > 0) {
    ops.push({ type: 'equal', a0: 0, a1: pre, b0: 0, b1: pre });
  }
  const midLenA = endA - pre;
  const midLenB = endB - pre;
  if (midLenA === 0 && midLenB === 0) {
    if (endA < lenA) ops.push({ type: 'equal', a0: endA, a1: lenA, b0: endB, b1: lenB });
    return { ops, approximate };
  }
  if (midLenA === 0) {
    ops.push({ type: 'insert', a0: pre, a1: pre, b0: pre, b1: endB });
    if (endA < lenA) ops.push({ type: 'equal', a0: endA, a1: lenA, b0: endB, b1: lenB });
    return { ops, approximate };
  }
  if (midLenB === 0) {
    ops.push({ type: 'delete', a0: pre, a1: endA, b0: pre, b1: pre });
    if (endA < lenA) ops.push({ type: 'equal', a0: endA, a1: lenA, b0: endB, b1: lenB });
    return { ops, approximate };
  }

  // Intern the remaining differing middle slices into compact Int32Arrays
  const vocab = new Map<string, number>();
  let nextId = 0;
  const aIds = new Int32Array(midLenA);
  for (let i = 0; i < midLenA; i++) {
    const s = a[pre + i];
    let id = vocab.get(s);
    if (id === undefined) {
      id = nextId++;
      vocab.set(s, id);
    }
    aIds[i] = id;
  }
  const bIds = new Int32Array(midLenB);
  for (let j = 0; j < midLenB; j++) {
    const s = b[pre + j];
    let id = vocab.get(s);
    if (id === undefined) {
      id = nextId++;
      vocab.set(s, id);
    }
    bIds[j] = id;
  }

  const maxCap = Math.min(Math.ceil((midLenA + midLenB) / 2), MAX_MYERS_D);
  const vOffset = maxCap + 1;
  const vf = new Int32Array(vOffset * 2 + 1).fill(-1);
  const vb = new Int32Array(vOffset * 2 + 1).fill(-1);
  const budget = { remaining: MAX_MYERS_STEP_BUDGET };

  // Scratch buffers for Histogram diff (allocated only when algorithm === 'histogram')
  const histCount = algorithm === 'histogram' ? new Int32Array(nextId) : null;
  const histHead = algorithm === 'histogram' ? new Int32Array(nextId).fill(-1) : null;
  const histNext = algorithm === 'histogram' ? new Int32Array(midLenA) : null;

  // Explicit iterative task stack avoids call-stack overflow on deep diffs.
  type DiffTask =
    | { kind: 'emit'; op: DiffOp }
    | {
        kind: 'diff';
        a0: number;
        a1: number;
        b0: number;
        b1: number;
        strategy: DiffAlgorithmKindWeb;
      };

  const stack: DiffTask[] = [
    { kind: 'diff', a0: 0, a1: midLenA, b0: 0, b1: midLenB, strategy: algorithm },
  ];

  const emitShifted = (op: DiffOp) => {
    pushCoalescedOp(ops, {
      type: op.type,
      a0: op.a0 + pre,
      a1: op.a1 + pre,
      b0: op.b0 + pre,
      b1: op.b1 + pre,
    });
  };

  while (stack.length > 0) {
    const task = stack.pop()!;
    if (task.kind === 'emit') {
      emitShifted(task.op);
      continue;
    }

    let { a0, a1, b0, b1 } = task;
    // Trim common prefix (integer comparisons)
    const origA0 = a0;
    const origB0 = b0;
    while (a0 < a1 && b0 < b1 && aIds[a0] === bIds[b0]) {
      a0++;
      b0++;
    }
    if (a0 > origA0) {
      emitShifted({ type: 'equal', a0: origA0, a1: a0, b0: origB0, b1: b0 });
    }

    // Trim common suffix (integer comparisons)
    const origA1 = a1;
    const origB1 = b1;
    while (a1 > a0 && b1 > b0 && aIds[a1 - 1] === bIds[b1 - 1]) {
      a1--;
      b1--;
    }
    if (origA1 > a1) {
      stack.push({
        kind: 'emit',
        op: { type: 'equal', a0: a1, a1: origA1, b0: b1, b1: origB1 },
      });
    }

    const n = a1 - a0;
    const m = b1 - b0;
    if (n === 0 && m === 0) continue;
    if (n === 0) {
      emitShifted({ type: 'insert', a0, a1: a0, b0, b1 });
      continue;
    }
    if (m === 0) {
      emitShifted({ type: 'delete', a0, a1, b0, b1: b0 });
      continue;
    }

    // Histogram pass: pick lowest-occurrence longest common contiguous anchor recursively
    if (task.strategy === 'histogram' && histCount && histHead && histNext) {
      const hist = findHistogramAnchorInt(
        aIds,
        bIds,
        a0,
        a1,
        b0,
        b1,
        histCount,
        histHead,
        histNext,
      );
      if (hist.found) {
        if (hist.a1 < a1 || hist.b1 < b1) {
          stack.push({
            kind: 'diff',
            a0: hist.a1,
            a1,
            b0: hist.b1,
            b1,
            strategy: 'histogram',
          });
        }
        stack.push({
          kind: 'emit',
          op: { type: 'equal', a0: hist.a0, a1: hist.a1, b0: hist.b0, b1: hist.b1 },
        });
        if (a0 < hist.a0 || b0 < hist.b0) {
          stack.push({
            kind: 'diff',
            a0,
            a1: hist.a0,
            b0,
            b1: hist.b0,
            strategy: 'histogram',
          });
        }
        continue;
      }
      if (!hist.hasCommon) {
        emitShifted({ type: 'replace', a0, a1, b0, b1 });
        continue;
      }
      // Every common line occurred > MAX_HISTOGRAM_OCCURRENCES times: fall through to Myers
    }

    // Optional Patience pass: split large regions at unique-line LIS anchors first.
    if (task.strategy === 'patience' && n + m >= 8) {
      const anchors = findPatienceAnchorsInt(aIds, bIds, a0, a1, b0, b1, nextId);
      if (anchors.length > 0) {
        let prevA = a1;
        let prevB = b1;
        for (let idx = anchors.length - 1; idx >= 0; idx--) {
          const [ai, bi] = anchors[idx];
          if (ai + 1 < prevA || bi + 1 < prevB) {
            stack.push({
              kind: 'diff',
              a0: ai + 1,
              a1: prevA,
              b0: bi + 1,
              b1: prevB,
              strategy: 'patience',
            });
          }
          stack.push({
            kind: 'emit',
            op: { type: 'equal', a0: ai, a1: ai + 1, b0: bi, b1: bi + 1 },
          });
          prevA = ai;
          prevB = bi;
        }
        if (a0 < prevA || b0 < prevB) {
          stack.push({
            kind: 'diff',
            a0,
            a1: prevA,
            b0,
            b1: prevB,
            strategy: 'patience',
          });
        }
        continue;
      }
    }

    const split = findMyersMiddleSnakeInt(aIds, bIds, a0, a1, b0, b1, vf, vb, vOffset, budget);
    if (!split) {
      const fallbackAnchors = findPatienceAnchorsInt(aIds, bIds, a0, a1, b0, b1, nextId);
      if (fallbackAnchors.length > 0) {
        let prevA = a1;
        let prevB = b1;
        for (let idx = fallbackAnchors.length - 1; idx >= 0; idx--) {
          const [ai, bi] = fallbackAnchors[idx];
          if (ai + 1 < prevA || bi + 1 < prevB) {
            stack.push({
              kind: 'diff',
              a0: ai + 1,
              a1: prevA,
              b0: bi + 1,
              b1: prevB,
              strategy: 'myers',
            });
          }
          stack.push({
            kind: 'emit',
            op: { type: 'equal', a0: ai, a1: ai + 1, b0: bi, b1: bi + 1 },
          });
          prevA = ai;
          prevB = bi;
        }
        if (a0 < prevA || b0 < prevB) {
          stack.push({
            kind: 'diff',
            a0,
            a1: prevA,
            b0,
            b1: prevB,
            strategy: 'myers',
          });
        }
        continue;
      }
      approximate = true;
      emitShifted({ type: 'replace', a0, a1, b0, b1 });
      continue;
    }

    const midA0 = a0 + split.x0;
    const midB0 = b0 + split.y0;
    const midA1 = a0 + split.x1;
    const midB1 = b0 + split.y1;

    const leftShrank = (midA0 - a0) + (midB0 - b0) < n + m;
    const rightShrank = (a1 - midA1) + (b1 - midB1) < n + m;
    if (!leftShrank || !rightShrank) {
      approximate = true;
      emitShifted({ type: 'replace', a0, a1, b0, b1 });
      continue;
    }

    if (midA1 < a1 || midB1 < b1) {
      stack.push({
        kind: 'diff',
        a0: midA1,
        a1,
        b0: midB1,
        b1,
        strategy: 'myers',
      });
    }
    if (midA1 > midA0) {
      stack.push({
        kind: 'emit',
        op: { type: 'equal', a0: midA0, a1: midA1, b0: midB0, b1: midB1 },
      });
    }
    if (midA0 > a0 || midB0 > b0) {
      stack.push({
        kind: 'diff',
        a0,
        a1: midA0,
        b0,
        b1: midB0,
        strategy: 'myers',
      });
    }
  }

  if (endA < lenA) {
    pushCoalescedOp(ops, { type: 'equal', a0: endA, a1: lenA, b0: endB, b1: lenB });
  }

  return { ops, approximate };
}

function tokenizeInlineWords(text: string): string[] {
  return text.match(/[A-Za-z0-9_\u4e00-\u9fff]+|\s+|[^\sA-Za-z0-9_\u4e00-\u9fff]/g) ?? [];
}

function computeInlineWeb(
  left: string,
  right: string,
  wordLevel = false,
): [InlineSpan[], InlineSpan[]] {
  if (left.length > 1000 || right.length > 1000) {
    return [[{ text: left, changed: true }], [{ text: right, changed: true }]];
  }
  const a = wordLevel ? tokenizeInlineWords(left) : Array.from(left);
  const b = wordLevel ? tokenizeInlineWords(right) : Array.from(right);
  const { ops } = lcsDiffOps(a, b);
  const ls: InlineSpan[] = [];
  const rs: InlineSpan[] = [];
  const push = (arr: InlineSpan[], text: string, changed: boolean) => {
    if (!text) return;
    const last = arr[arr.length - 1];
    if (last && last.changed === changed) last.text += text;
    else arr.push({ text, changed });
  };
  for (const op of ops) {
    if (op.type === 'equal') {
      const seg = a.slice(op.a0, op.a1).join('');
      push(ls, seg, false);
      push(rs, seg, false);
    } else {
      if (op.a1 > op.a0) push(ls, a.slice(op.a0, op.a1).join(''), true);
      if (op.b1 > op.b0) push(rs, b.slice(op.b0, op.b1).join(''), true);
    }
  }
  return [ls, rs];
}

export function diffTextsWeb(
  left: string,
  right: string,
  opts: TextDiffOptionsWeb,
): TextDiffResult {
  const leftRaw = left === '' ? [] : left.split('\n');
  const rightRaw = right === '' ? [] : right.split('\n');
  const regexes: RegExp[] = [];
  for (const p of opts.unimportantRegexes || []) {
    const re = compileSafeRegex(p, 'g');
    if (re) regexes.push(re);
  }
  const compiledReplacements = compileReplacementRules(opts.replacements);
  const fastExact =
    !opts.ignoreCase &&
    !opts.ignoreComments &&
    !opts.ignoreNumbers &&
    !opts.ignoreBlankLines &&
    opts.whitespace === 'exact' &&
    regexes.length === 0 &&
    compiledReplacements.length === 0;
  const stripCr = (s: string) => (s.length > 0 && s.charCodeAt(s.length - 1) === 13 ? s.slice(0, -1) : s);
  const lk = fastExact
    ? (opts.ignoreLineEndings ? leftRaw.map(stripCr) : leftRaw)
    : leftRaw.map((l) => normalizeLine(l, opts, regexes, compiledReplacements));
  const rk = fastExact
    ? (opts.ignoreLineEndings ? rightRaw.map(stripCr) : rightRaw)
    : rightRaw.map((r) => normalizeLine(r, opts, regexes));
  const algo: DiffAlgorithmKindWeb =
    opts.algorithm === 'histogram'
      ? 'histogram'
      : opts.algorithm === 'patience'
        ? 'patience'
        : 'myers';
  const { ops, approximate } = lcsDiffOps(lk, rk, algo);

  const rows: AlignedDiffRow[] = [];
  const hunks: DiffHunkSummary[] = [];
  const stats = {
    totalRows: 0,
    sameLines: 0,
    unimportantLines: 0,
    changedLines: 0,
    leftOnlyLines: 0,
    rightOnlyLines: 0,
    totalHunks: 0,
  };

  for (const op of ops) {
    if (op.type === 'equal') {
      for (let k = 0; k < op.a1 - op.a0; k++) {
        const li = op.a0 + k;
        const ri = op.b0 + k;
        const lt = leftRaw[li].replace(/\r$/, '');
        const rt = rightRaw[ri].replace(/\r$/, '');
        const kind: DiffRowKind = lt === rt ? 'equal' : 'unimportant';
        if (kind === 'equal') stats.sameLines++;
        else stats.unimportantLines++;
        rows.push({
          rowIndex: rows.length,
          kind,
          hunkId: null,
          leftLineNo: li + 1,
          rightLineNo: ri + 1,
          leftText: lt,
          rightText: rt,
          leftSpans: null,
          rightSpans: null,
        });
      }
    } else {
      let lStart = op.a0;
      let lEnd = op.a1;
      let rStart = op.b0;
      let rEnd = op.b1;

      if (opts.ignoreBlankLines) {
        while (lStart < lEnd && leftRaw[lStart].trim() === '') {
          stats.unimportantLines++;
          rows.push({
            rowIndex: rows.length,
            kind: 'unimportant',
            hunkId: null,
            leftLineNo: lStart + 1,
            rightLineNo: null,
            leftText: leftRaw[lStart].replace(/\r$/, ''),
            rightText: null,
            leftSpans: null,
            rightSpans: null,
          });
          lStart++;
        }
        while (rStart < rEnd && rightRaw[rStart].trim() === '') {
          stats.unimportantLines++;
          rows.push({
            rowIndex: rows.length,
            kind: 'unimportant',
            hunkId: null,
            leftLineNo: null,
            rightLineNo: rStart + 1,
            leftText: null,
            rightText: rightRaw[rStart].replace(/\r$/, ''),
            leftSpans: null,
            rightSpans: null,
          });
          rStart++;
        }
        while (lEnd > lStart && leftRaw[lEnd - 1].trim() === '') {
          lEnd--;
        }
        while (rEnd > rStart && rightRaw[rEnd - 1].trim() === '') {
          rEnd--;
        }
      }

      const lenA = lEnd - lStart;
      const lenB = rEnd - rStart;
      const pair = Math.max(lenA, lenB);

      if (pair > 0) {
        const hunkId = hunks.length;
        const hunkKind: DiffRowKind =
          lenA > 0 && lenB > 0 ? 'changed' : lenA > 0 ? 'leftOnly' : 'rightOnly';
        hunks.push({
          id: hunkId,
          startRow: rows.length,
          endRow: rows.length + pair - 1,
          leftStartLine: lStart + 1,
          leftLineCount: lenA,
          rightStartLine: rStart + 1,
          rightLineCount: lenB,
          kind: hunkKind,
        });
        for (let k = 0; k < pair; k++) {
          const hasL = k < lenA;
          const hasR = k < lenB;
          if (hasL && hasR) {
            const lt = leftRaw[lStart + k].replace(/\r$/, '');
            const rt = rightRaw[rStart + k].replace(/\r$/, '');
            const [ls, rs] = opts.computeInline
              ? computeInlineWeb(lt, rt, Boolean(opts.wordLevelInline))
              : [null, null];
            stats.changedLines++;
            rows.push({
              rowIndex: rows.length,
              kind: 'changed',
              hunkId,
              leftLineNo: lStart + k + 1,
              rightLineNo: rStart + k + 1,
              leftText: lt,
              rightText: rt,
              leftSpans: ls,
              rightSpans: rs,
            });
          } else if (hasL) {
            stats.leftOnlyLines++;
            rows.push({
              rowIndex: rows.length,
              kind: 'leftOnly',
              hunkId,
              leftLineNo: lStart + k + 1,
              rightLineNo: null,
              leftText: leftRaw[lStart + k].replace(/\r$/, ''),
              rightText: null,
              leftSpans: null,
              rightSpans: null,
            });
          } else {
            stats.rightOnlyLines++;
            rows.push({
              rowIndex: rows.length,
              kind: 'rightOnly',
              hunkId,
              leftLineNo: null,
              rightLineNo: rStart + k + 1,
              leftText: null,
              rightText: rightRaw[rStart + k].replace(/\r$/, ''),
              leftSpans: null,
              rightSpans: null,
            });
          }
        }
      }

      if (opts.ignoreBlankLines) {
        for (let li = lEnd; li < op.a1; li++) {
          stats.unimportantLines++;
          rows.push({
            rowIndex: rows.length,
            kind: 'unimportant',
            hunkId: null,
            leftLineNo: li + 1,
            rightLineNo: null,
            leftText: leftRaw[li].replace(/\r$/, ''),
            rightText: null,
            leftSpans: null,
            rightSpans: null,
          });
        }
        for (let ri = rEnd; ri < op.b1; ri++) {
          stats.unimportantLines++;
          rows.push({
            rowIndex: rows.length,
            kind: 'unimportant',
            hunkId: null,
            leftLineNo: null,
            rightLineNo: ri + 1,
            leftText: null,
            rightText: rightRaw[ri].replace(/\r$/, ''),
            leftSpans: null,
            rightSpans: null,
          });
        }
      }
    }
  }
  stats.totalRows = rows.length;
  stats.totalHunks = hunks.length;
  const result: TextDiffResult = approximate ? { rows, hunks, stats, approximate: true } : { rows, hunks, stats };
  if (opts.detectMoved) {
    return annotateMovedBlocks(result, opts as TextDiffOptions);
  }
  return result;
}

/** Alias matching Wave 2 naming (`computeTextDiffWeb`) with full Histogram & replacement rule parity. */
export function computeTextDiffWeb(
  left: string,
  right: string,
  opts: TextDiffOptionsWeb,
): TextDiffResult {
  return diffTextsWeb(left, right, opts);
}

// ---------- 3-Way Merge Engine ----------

export function mergeThreeWayWeb(left: string, base: string, right: string): ThreeWayMergeResult {
  const ll = left === '' ? [] : left.replace(/\r\n/g, '\n').split('\n');
  const bl = base === '' ? [] : base.replace(/\r\n/g, '\n').split('\n');
  const rl = right === '' ? [] : right.replace(/\r\n/g, '\n').split('\n');

  const lOps = lcsDiffOps(bl, ll).ops.filter((o) => o.type !== 'equal');
  const rOps = lcsDiffOps(bl, rl).ops.filter((o) => o.type !== 'equal');

  const hunks: MergeHunk[] = [];
  let conflictCount = 0;
  let autoMergedCount = 0;
  let li = 0;
  let ri = 0;
  let bPos = 0;
  let lPos = 0;
  let rPos = 0;

  while (li < lOps.length || ri < rOps.length) {
    const nl = li < lOps.length ? lOps[li].a0 : Number.MAX_SAFE_INTEGER;
    const nr = ri < rOps.length ? rOps[ri].a0 : Number.MAX_SAFE_INTEGER;
    const start = Math.min(nl, nr);

    if (start > bPos) {
      const cnt = start - bPos;
      const seg = bl.slice(bPos, start);
      hunks.push({
        id: hunks.length,
        kind: 'equal',
        resolution: 'autoMerged',
        baseStart: bPos + 1,
        leftStart: lPos + 1,
        rightStart: rPos + 1,
        baseLines: seg,
        leftLines: ll.slice(lPos, lPos + cnt),
        rightLines: rl.slice(rPos, rPos + cnt),
        mergedLines: seg,
      });
      bPos = start;
      lPos += cnt;
      rPos += cnt;
    }

    let bEnd = start;
    let hasL = false;
    let hasR = false;
    let lEnd = lPos;
    let rEnd = rPos;
    if (nl === start) bEnd = Math.max(bEnd, lOps[li].a1);
    if (nr === start) bEnd = Math.max(bEnd, rOps[ri].a1);

    let extended = true;
    while (extended) {
      extended = false;
      while (li < lOps.length && (lOps[li].a0 < bEnd || (lOps[li].a0 === bEnd && lOps[li].a0 === start))) {
        hasL = true;
        if (lOps[li].a1 > bEnd) {
          bEnd = lOps[li].a1;
          extended = true;
        }
        lEnd = lOps[li].b1;
        li++;
      }
      while (ri < rOps.length && (rOps[ri].a0 < bEnd || (rOps[ri].a0 === bEnd && rOps[ri].a0 === start))) {
        hasR = true;
        if (rOps[ri].a1 > bEnd) {
          bEnd = rOps[ri].a1;
          extended = true;
        }
        rEnd = rOps[ri].b1;
        ri++;
      }
    }

    const delta = bEnd - bPos;
    if (!hasL) lEnd = lPos + delta;
    else if (li > 0 && bEnd > lOps[li - 1].a1) lEnd = lOps[li - 1].b1 + (bEnd - lOps[li - 1].a1);
    if (!hasR) rEnd = rPos + delta;
    else if (ri > 0 && bEnd > rOps[ri - 1].a1) rEnd = rOps[ri - 1].b1 + (bEnd - rOps[ri - 1].a1);

    const bSeg = bl.slice(bPos, bEnd);
    const lSeg = ll.slice(lPos, lEnd);
    const rSeg = rl.slice(rPos, rEnd);

    if (hasL && !hasR) {
      autoMergedCount++;
      hunks.push({
        id: hunks.length, kind: 'leftChanged', resolution: 'autoMerged',
        baseStart: bPos + 1, leftStart: lPos + 1, rightStart: rPos + 1,
        baseLines: bSeg, leftLines: lSeg, rightLines: rSeg, mergedLines: lSeg,
      });
    } else if (!hasL && hasR) {
      autoMergedCount++;
      hunks.push({
        id: hunks.length, kind: 'rightChanged', resolution: 'autoMerged',
        baseStart: bPos + 1, leftStart: lPos + 1, rightStart: rPos + 1,
        baseLines: bSeg, leftLines: lSeg, rightLines: rSeg, mergedLines: rSeg,
      });
    } else if (lSeg.join('\n') === rSeg.join('\n')) {
      autoMergedCount++;
      hunks.push({
        id: hunks.length, kind: 'bothSame', resolution: 'autoMerged',
        baseStart: bPos + 1, leftStart: lPos + 1, rightStart: rPos + 1,
        baseLines: bSeg, leftLines: lSeg, rightLines: rSeg, mergedLines: lSeg,
      });
    } else {
      conflictCount++;
      hunks.push({
        id: hunks.length, kind: 'conflict', resolution: 'unresolved',
        baseStart: bPos + 1, leftStart: lPos + 1, rightStart: rPos + 1,
        baseLines: bSeg, leftLines: lSeg, rightLines: rSeg,
        mergedLines: ['<<<<<<< LEFT', ...lSeg, '=======', ...rSeg, '>>>>>>> RIGHT'],
      });
    }

    bPos = bEnd;
    lPos = lEnd;
    rPos = rEnd;
  }

  if (bPos < bl.length) {
    const seg = bl.slice(bPos);
    hunks.push({
      id: hunks.length, kind: 'equal', resolution: 'autoMerged',
      baseStart: bPos + 1, leftStart: lPos + 1, rightStart: rPos + 1,
      baseLines: seg, leftLines: ll.slice(lPos), rightLines: rl.slice(rPos), mergedLines: seg,
    });
  }

  return {
    hunks,
    mergedText: hunks.flatMap((h) => h.mergedLines).join('\n'),
    conflictCount,
    autoMergedCount,
  };
}


export function exportUnifiedPatchWeb(
  leftLabel: string,
  rightLabel: string,
  left: string,
  right: string,
  contextRadius = 3,
): string {
  const diff = diffTextsWeb(left, right, {
    ignoreCase: false, whitespace: 'exact', ignoreBlankLines: false, ignoreLineEndings: true,
    ignoreComments: false, unimportantRegexes: [], algorithm: 'myers', computeInline: false,
  });
  const rows = diff.rows;
  const ctx = Math.max(0, Math.floor(contextRadius));
  const out = [`--- ${leftLabel}`, `+++ ${rightLabel}`];

  // Merge hunks whose context windows overlap
  const ranges: Array<{ start: number; end: number }> = [];
  for (const h of diff.hunks) {
    const s = Math.max(0, h.startRow - ctx);
    const e = Math.min(rows.length - 1, h.endRow + ctx);
    if (ranges.length > 0 && s <= ranges[ranges.length - 1].end + 1) {
      ranges[ranges.length - 1].end = Math.max(ranges[ranges.length - 1].end, e);
    } else {
      ranges.push({ start: s, end: e });
    }
  }

  for (const rng of ranges) {
    const body: string[] = [];
    let oldStart = 0;
    let newStart = 0;
    let oldCount = 0;
    let newCount = 0;
    let i = rng.start;

    while (i <= rng.end) {
      const r = rows[i];
      if (!r) { i++; continue; }
      if (r.kind === 'equal' || r.kind === 'unimportant') {
        if (oldStart === 0 && r.leftLineNo != null) oldStart = r.leftLineNo;
        if (newStart === 0 && r.rightLineNo != null) newStart = r.rightLineNo;
        body.push(` ${r.leftText ?? ''}`);
        oldCount++;
        newCount++;
        i++;
      } else {
        // Group all deletions before all additions for this contiguous change block
        const dels: string[] = [];
        const adds: string[] = [];
        while (i <= rng.end && rows[i] && rows[i].kind !== 'equal' && rows[i].kind !== 'unimportant') {
          const cur = rows[i];
          if (cur.leftText != null && (cur.kind === 'leftOnly' || cur.kind === 'changed')) {
            if (oldStart === 0 && cur.leftLineNo != null) oldStart = cur.leftLineNo;
            dels.push(`-${cur.leftText}`);
            oldCount++;
          }
          if (cur.rightText != null && (cur.kind === 'rightOnly' || cur.kind === 'changed')) {
            if (newStart === 0 && cur.rightLineNo != null) newStart = cur.rightLineNo;
            adds.push(`+${cur.rightText}`);
            newCount++;
          }
          i++;
        }
        body.push(...dels, ...adds);
      }
    }
    if (oldCount === 0 && oldStart === 0) oldStart = 0;
    if (newCount === 0 && newStart === 0) newStart = 0;
    out.push(`@@ -${oldStart},${oldCount} +${newStart},${newCount} @@`);
    out.push(...body);
  }
  return out.join('\n') + '\n';
}

export function exportTextHtmlWeb(
  title: string,
  leftLabel: string,
  rightLabel: string,
  diff: TextDiffResult,
): string {
  const esc = (s: string) =>
    s
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  const lang = htmlLangTag();
  const renderCell = (text: string | null | undefined, spans: InlineSpan[] | null | undefined): string => {
    if (spans && spans.length > 0) {
      return spans
        .map((sp) => (sp.changed ? `<mark>${esc(sp.text)}</mark>` : esc(sp.text)))
        .join('');
    }
    return esc(text ?? '');
  };
  const s = diff.stats;
  const summaryHtml = trWeb(
    `<div class="summary"><span>总行数：<strong>${s.totalRows}</strong></span><span>相同：<strong>${s.sameLines}</strong></span><span>变更：<strong>${s.changedLines}</strong></span><span>仅左侧：<strong>${s.leftOnlyLines}</strong></span><span>仅右侧：<strong>${s.rightOnlyLines}</strong></span><span>差异块：<strong>${s.totalHunks}</strong></span></div>`,
    `<div class="summary"><span>Total Rows: <strong>${s.totalRows}</strong></span><span>Same: <strong>${s.sameLines}</strong></span><span>Changed: <strong>${s.changedLines}</strong></span><span>Left Only: <strong>${s.leftOnlyLines}</strong></span><span>Right Only: <strong>${s.rightOnlyLines}</strong></span><span>Hunks: <strong>${s.totalHunks}</strong></span></div>`,
  );
  const rowsHtml = diff.rows
    .map((r) => {
      const lc = r.kind === 'changed' || r.kind === 'leftOnly' ? 'del' : r.kind === 'rightOnly' ? 'empty' : '';
      const rc = r.kind === 'changed' || r.kind === 'rightOnly' ? 'add' : r.kind === 'leftOnly' ? 'empty' : '';
      return `<tr><td class="ln">${r.leftLineNo ?? ''}</td><td class="${lc}"><pre>${renderCell(r.leftText, r.leftSpans)}</pre></td><td class="ln">${r.rightLineNo ?? ''}</td><td class="${rc}"><pre>${renderCell(r.rightText, r.rightSpans)}</pre></td></tr>`;
    })
    .join('\n');
  return `<!DOCTYPE html><html lang="${lang}"><head><meta charset="UTF-8"><title>${esc(title)}</title><style>body{margin:0;background:#f7f9fc;color:#1e2430;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif}header{padding:14px 16px;background:#eef2f7;border-bottom:1px solid #dfe4ee}h2{margin:0 0 8px 0;font-size:17px}.summary{display:flex;flex-wrap:wrap;gap:14px;font-size:12.5px;color:#475569}table{width:100%;border-collapse:collapse;background:#fff;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:12px}th{background:#f1f5f9;border-bottom:1px solid #dfe4ee;padding:6px 8px;text-align:left;font-weight:600}td{border-bottom:1px solid #e5e9f0;padding:2px 6px;vertical-align:top}pre{margin:0;white-space:pre-wrap;word-break:break-word}.ln{width:48px;text-align:right;color:#64748b;background:#f8fafc;user-select:none}.del{background:#ffeff1}.add{background:#eafaf1}.empty{background:#f8fafc}mark{background:rgba(245,158,11,.32);color:inherit;border-radius:2px}@media (prefers-color-scheme:dark){body{background:#181a1f;color:#dfe1e5}header{background:#23262e;border-bottom-color:#323642}.summary{color:#94a3b8}table{background:#1e1f22}th{background:#262933;border-bottom-color:#323642;color:#f1f5f9}td{border-bottom-color:#2c2e33}.ln{color:#6f737a;background:#24262b}.del{background:rgba(239,68,68,.18)}.add{background:rgba(16,185,129,.18)}.empty{background:#23252a}mark{background:rgba(250,204,21,.28)}}@media print{body{background:#fff;color:#000}header{background:#fff;border-bottom:1px solid #ccc}table{background:#fff}th{background:#f3f4f6}.ln{background:#f9fafb;color:#555}.del{background:#fee2e2}.add{background:#dcfce7}}</style></head><body><header><h2>${esc(title)}</h2>${summaryHtml}</header><table><thead><tr><th class="ln">#</th><th>${esc(leftLabel)}</th><th class="ln">#</th><th>${esc(rightLabel)}</th></tr></thead><tbody>${rowsHtml}</tbody></table></body></html>`;
}


// ---------- Structured Text Transform & Folder CSV / Duplicate Finder (Web / HarmonyOS) ----------

function sortJsonKeysDeep(val: unknown, depth = 0): unknown {
  if (depth > 128) {
    throw new Error('JSON 嵌套层级过深（上限 128） / JSON nesting too deep (limit 128)');
  }
  if (Array.isArray(val)) return val.map((item) => sortJsonKeysDeep(item, depth + 1));
  if (val && typeof val === 'object') {
    const out: Record<string, unknown> = {};
    for (const k of Object.keys(val as Record<string, unknown>).sort()) {
      Object.defineProperty(out, k, {
        value: sortJsonKeysDeep((val as Record<string, unknown>)[k], depth + 1),
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    return out;
  }
  return val;
}

export function formatStructuredTextWeb(text: string, kind: string, sortKeys = false): string {
  const normalizedKind = kind.trim().toLowerCase();
  if (normalizedKind === 'json' || normalizedKind === 'json-sort') {
    const parsed: unknown = JSON.parse(text);
    const target = sortKeys || normalizedKind === 'json-sort' ? sortJsonKeysDeep(parsed) : parsed;
    return `${JSON.stringify(target, null, 2)}\n`;
  }
  if (normalizedKind === 'xml') {
    const compact = text.replace(/>\s+</g, '><').trim();
    const tokens = compact.replace(/(>)(<)(\/*)/g, '$1\n$2$3').split('\n');
    let indent = 0;
    const formatted: string[] = [];
    for (const raw of tokens) {
      const line = raw.trim();
      if (!line) continue;
      if (/^<\//.test(line)) indent = Math.max(0, indent - 1);
      formatted.push(`${'  '.repeat(indent)}${line}`);
      if (/^<[^!?/][^>]*[^/]>$/.test(line) && !/<\/[^>]+>$/.test(line)) indent++;
    }
    return `${formatted.join('\n')}\n`;
  }
  if (normalizedKind.startsWith('lines-sort')) {
    const ci = normalizedKind.includes('ci');
    const dedup = normalizedKind.includes('unique');
    const lines = text.replace(/\r\n/g, '\n').split('\n');
    lines.sort((a, b) => (ci ? a.toLowerCase().localeCompare(b.toLowerCase()) : a.localeCompare(b)));
    if (!dedup) return lines.join('\n');
    const seen = new Set<string>();
    return lines
      .filter((l) => {
        const key = ci ? l.toLowerCase() : l;
        if (seen.has(key)) return false;
        seen.add(key);
        return true;
      })
      .join('\n');
  }
  if (normalizedKind === 'trim-trailing') {
    return text
      .replace(/\r\n/g, '\n')
      .split('\n')
      .map((l) => l.replace(/[ \t]+$/, ''))
      .join('\n');
  }
  return text;
}

// ---------- Chunked Streaming Large-Text Reader (HarmonyOS PC & Web) ----------

const MIN_LARGE_TEXT_LINES = 200;
const MAX_LARGE_TEXT_LINES = 10_000;
const DEFAULT_LARGE_TEXT_LINES = 2_000;
const MIN_LARGE_TEXT_CHUNK_BYTES = 256 * 1024;
const DEFAULT_LARGE_TEXT_CHUNK_BYTES = 512 * 1024;
const MAX_LARGE_TEXT_CHUNK_BYTES = 2 * 1024 * 1024;
const MAX_LARGE_TEXT_WINDOW_BYTES = 8 * 1024 * 1024;
const LARGE_TEXT_INDEX_CACHE_CAP = 16;

interface LargeTextCachedIndex {
  cacheKey: string;
  meta: LargeTextFileMeta;
  checkpoints: number[];
}

const LARGE_TEXT_INDEX_CACHE = new Map<string, LargeTextCachedIndex>();

function trimIncompleteTrailingUtf8(bytes: Uint8Array): Uint8Array {
  const len = bytes.length;
  if (len === 0) return bytes;
  let back = 0;
  while (back < 3 && back < len && (bytes[len - 1 - back] & 0xc0) === 0x80) {
    back++;
  }
  if (back < len) {
    const leadIdx = len - 1 - back;
    const lead = bytes[leadIdx];
    let expected = 1;
    if ((lead & 0x80) === 0) expected = 1;
    else if ((lead & 0xe0) === 0xc0) expected = 2;
    else if ((lead & 0xf0) === 0xe0) expected = 3;
    else if ((lead & 0xf8) === 0xf0) expected = 4;
    else return bytes.subarray(0, leadIdx);
    const actual = len - leadIdx;
    if (actual < expected) {
      return bytes.subarray(0, leadIdx);
    }
  }
  return bytes;
}

function isBinaryProbeBytes(bytes: Uint8Array): boolean {
  if (bytes.length === 0) return false;
  if (
    bytes.length >= 2 &&
    ((bytes[0] === 0xff && bytes[1] === 0xfe) || (bytes[0] === 0xfe && bytes[1] === 0xff))
  ) {
    return false;
  }
  const sampleLen = Math.min(bytes.length, 8192);
  let ctrl = 0;
  for (let i = 0; i < sampleLen; i++) {
    const b = bytes[i];
    if (b === 0) return true;
    if (b < 0x09 || (b > 0x0d && b < 0x20 && b !== 0x1b)) ctrl++;
  }
  return ctrl * 100 > sampleLen * 30;
}

function decodeWindowBytesWeb(
  bytes: Uint8Array,
  encodingOverride?: string | null,
  isProbeTruncated = false,
): { text: string; encoding: string; hasBom: boolean; lineEnding: string } {
  let hasBom = false;
  let encoding = 'UTF-8';
  let slice = bytes;
  const ov = (encodingOverride || '').trim();
  const upperOv = ov.toUpperCase();

  let decoded: string;
  if (ov && ov.toLowerCase() !== 'auto') {
    let label = ov.toLowerCase();
    if (upperOv.includes('GB18030') || upperOv.includes('GBK') || upperOv.includes('GB2312')) {
      label = 'gb18030';
      encoding = 'GB18030';
    } else if (upperOv.includes('UTF-16LE') || upperOv.includes('UTF-16 LE')) {
      label = 'utf-16le';
      encoding = 'UTF-16 LE';
      if (slice.length >= 2 && slice[0] === 0xff && slice[1] === 0xfe) {
        hasBom = true;
        slice = slice.subarray(2);
      }
    } else if (upperOv.includes('UTF-16BE') || upperOv.includes('UTF-16 BE')) {
      label = 'utf-16be';
      encoding = 'UTF-16 BE';
      if (slice.length >= 2 && slice[0] === 0xfe && slice[1] === 0xff) {
        hasBom = true;
        slice = slice.subarray(2);
      }
    } else if (upperOv.includes('BOM')) {
      label = 'utf-8';
      encoding = 'UTF-8 BOM';
      if (slice.length >= 3 && slice[0] === 0xef && slice[1] === 0xbb && slice[2] === 0xbf) {
        hasBom = true;
        slice = slice.subarray(3);
      }
    } else {
      encoding = ov;
    }
    const target = label === 'utf-8' && isProbeTruncated ? trimIncompleteTrailingUtf8(slice) : slice;
    try {
      decoded = new TextDecoder(label, { fatal: false }).decode(target);
    } catch {
      decoded = decUtf8(target);
      encoding = 'UTF-8';
    }
  } else if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
    hasBom = true;
    encoding = 'UTF-8 BOM';
    const target = isProbeTruncated ? trimIncompleteTrailingUtf8(bytes.subarray(3)) : bytes.subarray(3);
    decoded = new TextDecoder('utf-8', { fatal: false }).decode(target);
  } else if (bytes.length >= 2 && bytes[0] === 0xff && bytes[1] === 0xfe) {
    hasBom = true;
    encoding = 'UTF-16 LE';
    decoded = new TextDecoder('utf-16le', { fatal: false }).decode(bytes.subarray(2));
  } else if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    hasBom = true;
    encoding = 'UTF-16 BE';
    decoded = new TextDecoder('utf-16be', { fatal: false }).decode(bytes.subarray(2));
  } else {
    const utf8Target = isProbeTruncated ? trimIncompleteTrailingUtf8(bytes) : bytes;
    try {
      decoded = new TextDecoder('utf-8', { fatal: true }).decode(utf8Target);
      encoding = 'UTF-8';
    } catch {
      try {
        decoded = new TextDecoder('gb18030', { fatal: false }).decode(bytes);
        encoding = 'GB18030';
      } catch {
        decoded = decUtf8(utf8Target);
        encoding = 'UTF-8';
      }
    }
  }
  const lineEnding = decoded.includes('\r\n') ? 'CRLF' : decoded.includes('\r') ? 'CR' : 'LF';
  return {
    text: decoded.replace(/\r\n/g, '\n').replace(/\r/g, '\n'),
    encoding,
    hasBom,
    lineEnding,
  };
}

interface LargeTextByteReader {
  byteSize: number;
  modifiedMs: number | null;
  readChunk(offset: number, length: number): Promise<Uint8Array>;
}

async function openLargeTextReaderWeb(path: string): Promise<LargeTextByteReader> {
  ensureDemoSeeded();
  if (DEMO_FILES.has(path)) {
    const full = DEMO_FILES.get(path)!;
    const mtime = DEMO_MTIMES.get(path) ?? null;
    return {
      byteSize: full.length,
      modifiedMs: mtime,
      readChunk: async (offset: number, length: number) =>
        full.subarray(offset, Math.min(full.length, offset + length)),
    };
  }
  const harmony = getHarmonyBridge();
  if (
    harmony &&
    isNativeFsPath(path) &&
    (typeof harmony.readFileChunkBase64 === 'function' ||
      (typeof harmony.readFileSliceBase64 === 'function' && typeof harmony.statFileJson === 'function'))
  ) {
    const st = await statFileWeb(path);
    const probeChunk = await harmonyReadFileChunk(path, 0, 1);
    if (probeChunk) {
      const byteSize = probeChunk.fileSize || st?.size || 0;
      const modifiedMs = st && st.modifiedMs > 0 ? st.modifiedMs : null;
      return {
        byteSize,
        modifiedMs,
        readChunk: async (offset: number, length: number) => {
          const want = Math.max(0, Math.min(length, byteSize - offset));
          if (want === 0) return new Uint8Array();
          const res = await harmonyReadFileChunk(path, offset, want);
          return res ? res.bytes : new Uint8Array();
        },
      };
    }
  }
  if (harmony && isNativeFsPath(path) && typeof harmony.readFileBase64 === 'function') {
    let b64: string;
    try {
      b64 = await harmony.readFileBase64(path);
    } catch (err) {
      throw friendlyReadError(err);
    }
    const full = b64 ? base64ToBytes(b64) : new Uint8Array();
    const st = await statFileWeb(path);
    return {
      byteSize: full.length,
      modifiedMs: st && st.modifiedMs > 0 ? st.modifiedMs : null,
      readChunk: async (offset: number, length: number) =>
        full.subarray(offset, Math.min(full.length, offset + length)),
    };
  }
  throw new Error(`${MSG_CANNOT_READ_FILE}: ${path}`);
}

async function readRangeChunkedWeb(
  reader: LargeTextByteReader,
  start: number,
  length: number,
  chunkBytes: number,
): Promise<Uint8Array> {
  const safeLen = Math.max(0, Math.min(length, reader.byteSize - start));
  if (safeLen === 0) return new Uint8Array();
  const out = new Uint8Array(safeLen);
  let filled = 0;
  while (filled < safeLen) {
    const want = Math.min(chunkBytes, safeLen - filled);
    const part = await reader.readChunk(start + filled, want);
    if (part.length === 0) break;
    const take = Math.min(part.length, safeLen - filled);
    out.set(part.subarray(0, take), filled);
    filled += take;
  }
  return filled === safeLen ? out : out.subarray(0, filled);
}

async function buildOrGetLargeTextIndexWeb(
  path: string,
  reader: LargeTextByteReader,
  linesPer: number,
  encodingOverride: string | null | undefined,
  chunkBytes: number,
): Promise<{ meta: LargeTextFileMeta; checkpoints: number[] }> {
  const encKey = (encodingOverride || '').trim().toLowerCase();
  const cacheKey = `${path}\0${reader.byteSize}\0${reader.modifiedMs ?? 0}\0${linesPer}\0${encKey}`;
  const hit = LARGE_TEXT_INDEX_CACHE.get(cacheKey);
  if (hit) {
    LARGE_TEXT_INDEX_CACHE.delete(cacheKey);
    LARGE_TEXT_INDEX_CACHE.set(cacheKey, hit);
    return { meta: hit.meta, checkpoints: hit.checkpoints };
  }

  const probeLen = Math.min(reader.byteSize, 64 * 1024);
  const probe = probeLen > 0 ? await readRangeChunkedWeb(reader, 0, probeLen, chunkBytes) : new Uint8Array();
  const isBinary = isBinaryProbeBytes(probe);
  const probed = decodeWindowBytesWeb(probe, encodingOverride, probe.length < reader.byteSize);

  const checkpoints: number[] = [0];
  let totalLines = 0;
  let linesInWindow = 0;
  let bytesInWindow = 0;
  let offset = 0;
  let lastByte = -1;

  while (offset < reader.byteSize) {
    const want = Math.min(chunkBytes, reader.byteSize - offset);
    const chunk = await reader.readChunk(offset, want);
    if (chunk.length === 0) break;
    for (let i = 0; i < chunk.length; i++) {
      const b = chunk[i];
      bytesInWindow++;
      lastByte = b;
      const absNext = offset + i + 1;
      if (b === 0x0a) {
        totalLines++;
        linesInWindow++;
        if (
          (linesInWindow >= linesPer || bytesInWindow >= MAX_LARGE_TEXT_WINDOW_BYTES) &&
          absNext < reader.byteSize
        ) {
          checkpoints.push(absNext);
          linesInWindow = 0;
          bytesInWindow = 0;
        }
      } else if (bytesInWindow >= MAX_LARGE_TEXT_WINDOW_BYTES && absNext < reader.byteSize) {
        checkpoints.push(absNext);
        linesInWindow = 0;
        bytesInWindow = 0;
      }
    }
    offset += chunk.length;
  }

  if (reader.byteSize > 0) {
    // Final trailing line (consistent with Rust large_text.rs & readTextFileWeb)
    if (lastByte === 0x0a) totalLines++;
    else totalLines++;
  }

  const fileName = path.split(/[\\/]/).pop() || path;
  const meta: LargeTextFileMeta = {
    path,
    fileName,
    byteSize: reader.byteSize,
    totalLines,
    totalWindows: Math.max(1, checkpoints.length),
    linesPerWindow: linesPer,
    encoding: probed.encoding,
    hasBom: probed.hasBom,
    lineEnding: reader.byteSize === 0 ? 'LF' : probed.lineEnding,
    language: detectLanguage(path),
    isBinary,
    modifiedMs: reader.modifiedMs,
  };

  while (LARGE_TEXT_INDEX_CACHE.size >= LARGE_TEXT_INDEX_CACHE_CAP) {
    const oldest = LARGE_TEXT_INDEX_CACHE.keys().next().value;
    if (oldest === undefined) break;
    LARGE_TEXT_INDEX_CACHE.delete(oldest);
  }
  LARGE_TEXT_INDEX_CACHE.set(cacheKey, { cacheKey, meta, checkpoints });
  return { meta, checkpoints };
}

/**
 * Streams a single line-aligned window from both large text files using chunked HarmonyOS
 * `harmonyReadFileChunk` reads (256 KB–2 MB per chunk) so huge files never trigger full-file Base64 OOM.
 */
export async function readLargeTextWindowWeb(
  leftPath: string,
  rightPath: string,
  windowIndex: number,
  linesPerWindow = DEFAULT_LARGE_TEXT_LINES,
  leftEncoding?: string | null,
  rightEncoding?: string | null,
  chunkSizeBytes = DEFAULT_LARGE_TEXT_CHUNK_BYTES,
): Promise<LargeTextWindowPair> {
  const linesPer = Math.max(
    MIN_LARGE_TEXT_LINES,
    Math.min(MAX_LARGE_TEXT_LINES, Math.floor(Number(linesPerWindow) || DEFAULT_LARGE_TEXT_LINES)),
  );
  const chunkBytes = Math.max(
    MIN_LARGE_TEXT_CHUNK_BYTES,
    Math.min(MAX_LARGE_TEXT_CHUNK_BYTES, Math.floor(Number(chunkSizeBytes) || DEFAULT_LARGE_TEXT_CHUNK_BYTES)),
  );

  const [leftReader, rightReader] = await Promise.all([
    openLargeTextReaderWeb(leftPath),
    openLargeTextReaderWeb(rightPath),
  ]);
  const [leftIdx, rightIdx] = await Promise.all([
    buildOrGetLargeTextIndexWeb(leftPath, leftReader, linesPer, leftEncoding, chunkBytes),
    buildOrGetLargeTextIndexWeb(rightPath, rightReader, linesPer, rightEncoding, chunkBytes),
  ]);

  const totalWindows = Math.max(1, leftIdx.meta.totalWindows, rightIdx.meta.totalWindows);
  const clampedIdx = Math.max(0, Math.min(Math.floor(windowIndex) || 0, totalWindows - 1));

  const readWindowBytes = async (
    reader: LargeTextByteReader,
    checkpoints: number[],
    idx: number,
  ): Promise<Uint8Array> => {
    if (idx >= checkpoints.length) return new Uint8Array();
    const start = checkpoints[idx];
    const end = idx + 1 < checkpoints.length ? checkpoints[idx + 1] : reader.byteSize;
    const len = Math.min(Math.max(0, end - start), MAX_LARGE_TEXT_WINDOW_BYTES);
    return readRangeChunkedWeb(reader, start, len, chunkBytes);
  };

  const [leftRaw, rightRaw] = await Promise.all([
    readWindowBytes(leftReader, leftIdx.checkpoints, clampedIdx),
    readWindowBytes(rightReader, rightIdx.checkpoints, clampedIdx),
  ]);

  const leftEnc = leftEncoding?.trim() ? leftEncoding.trim() : leftIdx.meta.encoding;
  const rightEnc = rightEncoding?.trim() ? rightEncoding.trim() : rightIdx.meta.encoding;
  const hasMoreLeft = clampedIdx + 1 < leftIdx.checkpoints.length;
  const hasMoreRight = clampedIdx + 1 < rightIdx.checkpoints.length;

  let leftContent = decodeWindowBytesWeb(leftRaw, leftEnc, hasMoreLeft).text;
  let rightContent = decodeWindowBytesWeb(rightRaw, rightEnc, hasMoreRight).text;

  if (hasMoreLeft && leftContent.endsWith('\n')) {
    leftContent = leftContent.slice(0, -1);
  }
  if (hasMoreRight && rightContent.endsWith('\n')) {
    rightContent = rightContent.slice(0, -1);
  }

  const startLine = clampedIdx * linesPer + 1;
  return {
    leftMeta: leftIdx.meta,
    rightMeta: rightIdx.meta,
    windowIndex: clampedIdx,
    totalWindows,
    linesPerWindow: linesPer,
    leftStartLine: startLine,
    rightStartLine: startLine,
    leftContent,
    rightContent,
    hasMoreLeft,
    hasMoreRight,
  };
}

/**
 * Streams chunked windows forward from `fromWindow + 1` to locate the next differing window
 * without loading either large text file into memory.
 */
export async function findNextLargeTextDiffWindowWeb(
  leftPath: string,
  rightPath: string,
  fromWindow: number,
  linesPerWindow = DEFAULT_LARGE_TEXT_LINES,
  chunkSizeBytes = DEFAULT_LARGE_TEXT_CHUNK_BYTES,
): Promise<number | null> {
  const linesPer = Math.max(
    MIN_LARGE_TEXT_LINES,
    Math.min(MAX_LARGE_TEXT_LINES, Math.floor(Number(linesPerWindow) || DEFAULT_LARGE_TEXT_LINES)),
  );
  const chunkBytes = Math.max(
    MIN_LARGE_TEXT_CHUNK_BYTES,
    Math.min(MAX_LARGE_TEXT_CHUNK_BYTES, Math.floor(Number(chunkSizeBytes) || DEFAULT_LARGE_TEXT_CHUNK_BYTES)),
  );

  const [leftReader, rightReader] = await Promise.all([
    openLargeTextReaderWeb(leftPath),
    openLargeTextReaderWeb(rightPath),
  ]);
  const [leftIdx, rightIdx] = await Promise.all([
    buildOrGetLargeTextIndexWeb(leftPath, leftReader, linesPer, null, chunkBytes),
    buildOrGetLargeTextIndexWeb(rightPath, rightReader, linesPer, null, chunkBytes),
  ]);

  const totalWindows = Math.max(1, leftIdx.meta.totalWindows, rightIdx.meta.totalWindows);
  const startIdx = Math.max(0, Math.floor(fromWindow) + 1);

  for (let idx = startIdx; idx < totalWindows; idx++) {
    const lStart = idx < leftIdx.checkpoints.length ? leftIdx.checkpoints[idx] : leftReader.byteSize;
    const lEnd = idx + 1 < leftIdx.checkpoints.length ? leftIdx.checkpoints[idx + 1] : leftReader.byteSize;
    const rStart = idx < rightIdx.checkpoints.length ? rightIdx.checkpoints[idx] : rightReader.byteSize;
    const rEnd = idx + 1 < rightIdx.checkpoints.length ? rightIdx.checkpoints[idx + 1] : rightReader.byteSize;
    const lLen = Math.min(Math.max(0, lEnd - lStart), MAX_LARGE_TEXT_WINDOW_BYTES);
    const rLen = Math.min(Math.max(0, rEnd - rStart), MAX_LARGE_TEXT_WINDOW_BYTES);
    if (lLen !== rLen) return idx;
    let pos = 0;
    while (pos < lLen) {
      const step = Math.min(chunkBytes, lLen - pos);
      const [lb, rb] = await Promise.all([
        leftReader.readChunk(lStart + pos, step),
        rightReader.readChunk(rStart + pos, step),
      ]);
      if (lb.length !== rb.length) return idx;
      for (let i = 0; i < lb.length; i++) {
        if (lb[i] !== rb[i]) return idx;
      }
      if (lb.length === 0) break;
      pos += lb.length;
    }
  }
  return null;
}

