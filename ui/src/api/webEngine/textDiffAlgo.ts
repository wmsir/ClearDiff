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
import { compileSafeRegex, isPotentiallyUnsafeRegex } from '../../utils/safeRegex';
import {
  base64ToBytes,
  DEMO_FILES,
  DEMO_MTIMES,
  decUtf8,
  encUtf8,
  ensureDemoSeeded,
  friendlyReadError,
  getHarmonyBridge,
  harmonyReadFileChunk,
  isNativeFsPath,
  MSG_CANNOT_READ_FILE,
  statFileWeb,
} from './bridgeDemo';
import { StreamingSha256 } from './encodingBinary';
import {
  escapeHtmlWeb,
  pickLocaleStrings,
  resolveReportLocaleWeb,
  type ReportLocaleCode,
} from './reportHtmlUtil';

export type DiffAlgorithmKindWeb = TextDiffOptions['algorithm'] | 'histogram';

export interface TextReplacementRule {
  leftPattern: string;
  rightPattern: string;
  isRegex?: boolean;
  caseSensitive?: boolean;
}

export interface DelimitedIgnoreRuleWeb {
  start: string;
  end: string;
  caseInsensitive?: boolean;
  multiline?: boolean;
}

export type TextDiffOptionsWeb = Omit<TextDiffOptions, 'algorithm'> & {
  algorithm: DiffAlgorithmKindWeb;
  replacements?: TextReplacementRule[];
  ignoreColumns?: [number, number][];
  ignoreDelimited?: DelimitedIgnoreRuleWeb[];
  ignoredLeftLines?: number[];
  ignoredRightLines?: number[];
  ignoreStrings?: boolean;
  ignoreKeywords?: boolean;
  ignoreIdentifiers?: boolean;
};

export interface AlignedDiffRowWeb extends AlignedDiffRow {
  manuallyIgnored?: boolean;
}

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

function stripColumnRanges(line: string, ranges?: [number, number][]): string {
  if (!ranges || ranges.length === 0 || line.length === 0) return line;
  const valid: Array<[number, number]> = [];
  for (let i = 0; i < ranges.length; i++) {
    const r = ranges[i];
    if (!Array.isArray(r) || r.length < 2) continue;
    const a = Math.floor(Number(r[0]));
    const b = Math.floor(Number(r[1]));
    if (!Number.isFinite(a) || !Number.isFinite(b) || a < 1 || b < 1) continue;
    valid.push(a <= b ? [a, b] : [b, a]);
  }
  if (valid.length === 0) return line;
  const chars = Array.from(line);
  let out = '';
  for (let idx = 0; idx < chars.length; idx++) {
    const col = idx + 1;
    let skip = false;
    for (let j = 0; j < valid.length; j++) {
      if (col >= valid[j][0] && col <= valid[j][1]) {
        skip = true;
        break;
      }
    }
    if (!skip) out += chars[idx];
  }
  return out;
}

function applyDelimitedIgnoreLines(lines: string[], rules?: DelimitedIgnoreRuleWeb[]): string[] {
  if (!rules || rules.length === 0 || lines.length === 0) return lines;
  const active = rules.filter(
    (r) => r && typeof r.start === 'string' && r.start.length > 0 && typeof r.end === 'string' && r.end.length > 0,
  );
  if (active.length === 0) return lines;

  let cur = lines.slice();
  for (const rule of active) {
    const ci = Boolean(rule.caseInsensitive);
    const ml = Boolean(rule.multiline);
    const startNeedle = ci ? rule.start.toLowerCase() : rule.start;
    const endNeedle = ci ? rule.end.toLowerCase() : rule.end;
    const startLen = rule.start.length;
    const endLen = rule.end.length;
    let inBlock = false;
    const nextLines: string[] = new Array(cur.length);

    for (let li = 0; li < cur.length; li++) {
      const raw = cur[li];
      const hay = ci ? raw.toLowerCase() : raw;
      let pos = 0;
      let out = '';

      while (pos < raw.length) {
        if (inBlock) {
          const endIdx = hay.indexOf(endNeedle, pos);
          if (endIdx < 0) {
            pos = raw.length;
            break;
          }
          pos = endIdx + endLen;
          inBlock = false;
        } else {
          const startIdx = hay.indexOf(startNeedle, pos);
          if (startIdx < 0) {
            out += raw.slice(pos);
            break;
          }
          out += raw.slice(pos, startIdx);
          const afterStart = startIdx + startLen;
          const endIdx = hay.indexOf(endNeedle, afterStart);
          if (endIdx >= 0) {
            pos = endIdx + endLen;
          } else if (ml) {
            inBlock = true;
            pos = raw.length;
            break;
          } else {
            // Single-line mode with unclosed start delimiter: preserve rest of line
            out += raw.slice(startIdx);
            break;
          }
        }
      }
      nextLines[li] = out;
    }
    cur = nextLines;
  }
  return cur;
}

// ---------- Grammar Element Importance Normalizer ----------

const MAX_GRAMMAR_LINE_CHARS = 65_536;

const GRAMMAR_PROG_KEYWORDS = new Set<string>([
  'fn', 'pub', 'let', 'mut', 'const', 'var', 'function', 'class', 'struct', 'enum',
  'impl', 'trait', 'type', 'interface', 'extends', 'implements', 'if', 'else', 'elif',
  'match', 'switch', 'case', 'default', 'for', 'while', 'loop', 'do', 'break',
  'continue', 'return', 'yield', 'import', 'export', 'from', 'as', 'use', 'mod',
  'crate', 'package', 'async', 'await', 'def', 'lambda', 'pass', 'with', 'try',
  'catch', 'except', 'finally', 'throw', 'raise', 'new', 'this', 'self', 'super',
  'static', 'public', 'private', 'protected', 'final', 'abstract', 'virtual',
  'override', 'void', 'in', 'of', 'is', 'typeof', 'instanceof', 'sizeof', 'where',
  'ref', 'move', 'unsafe', 'extern', 'go', 'defer', 'chan', 'func', 'range', 'val',
  'fun', 'object', 'namespace', 'using', 'template', 'typename', 'auto', 'inline',
  'constexpr', 'readonly', 'declare', 'module', 'not', 'and', 'or',
]);

const GRAMMAR_LITERAL_WORDS = new Set<string>([
  'true', 'false', 'null', 'nil', 'None', 'True', 'False', 'undefined', 'NaN', 'Infinity',
]);

const GRAMMAR_SQL_KEYWORDS_UPPER = new Set<string>([
  'SELECT', 'FROM', 'WHERE', 'JOIN', 'INNER', 'LEFT', 'RIGHT', 'OUTER', 'FULL', 'CROSS',
  'ON', 'CREATE', 'TABLE', 'ALTER', 'DROP', 'INDEX', 'VIEW', 'INSERT', 'INTO', 'VALUES',
  'UPDATE', 'SET', 'DELETE', 'ORDER', 'GROUP', 'BY', 'HAVING', 'LIMIT', 'OFFSET',
  'DISTINCT', 'UNION', 'ALL', 'AS', 'AND', 'OR', 'NOT', 'NULL', 'PRIMARY', 'KEY',
  'FOREIGN', 'REFERENCES', 'UNIQUE', 'CHECK', 'DEFAULT', 'CONSTRAINT', 'EXISTS',
  'BEGIN', 'COMMIT', 'ROLLBACK', 'TRANSACTION', 'CASE', 'WHEN', 'THEN', 'END',
]);

function isAsciiIdentStart(ch: string): boolean {
  const c = ch.charCodeAt(0);
  return ch.length === 1 && ((c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c === 95);
}

function isAsciiIdentPart(ch: string): boolean {
  const c = ch.charCodeAt(0);
  return (
    ch.length === 1 &&
    ((c >= 65 && c <= 90) || (c >= 97 && c <= 122) || (c >= 48 && c <= 57) || c === 95)
  );
}

function isAsciiDigit(ch: string): boolean {
  const c = ch.charCodeAt(0);
  return ch.length === 1 && c >= 48 && c <= 57;
}

export type ActiveMultilineStringWeb =
  | { kind: 'tripleDouble' }
  | { kind: 'tripleSingle' }
  | { kind: 'backtick' }
  | { kind: 'rawDouble'; hashes: number };

/**
 * Cross-line lexical state machine for `normalizeGrammarElementsStatefulWeb`, tracking
 * triple-quoted strings (`"""..."""`, `'''...'''`), backtick template literals (`` `...` ``),
 * and raw string literals (`r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`) across lines.
 */
export class GrammarLexerStateWeb {
  activeString: ActiveMultilineStringWeb | null = null;

  isInMultilineString(): boolean {
    return this.activeString !== null;
  }

  reset(): void {
    this.activeString = null;
  }
}

function findClosingQuoteChars(chars: string[], start: number, quote: string): number {
  const n = chars.length;
  let j = start;
  while (j < n) {
    if (chars[j] === '\\' && j + 1 < n) {
      j += 2;
      continue;
    }
    if (chars[j] === quote) return j;
    j++;
  }
  return -1;
}

function findClosingTripleQuoteChars(chars: string[], start: number, quote: string): number {
  const n = chars.length;
  let j = start;
  while (j < n) {
    if (chars[j] === '\\' && j + 1 < n) {
      j += 2;
      continue;
    }
    if (chars[j] === quote && j + 2 < n && chars[j + 1] === quote && chars[j + 2] === quote) {
      return j + 3;
    }
    j++;
  }
  return -1;
}

function matchRawStringStartChars(
  chars: string[],
  start: number,
): { contentStart: number; hashes: number } | null {
  const n = chars.length;
  let prefixEnd = -1;
  if (chars[start] === 'r') {
    prefixEnd = start + 1;
  } else if ((chars[start] === 'b' || chars[start] === 'c') && start + 1 < n && chars[start + 1] === 'r') {
    prefixEnd = start + 2;
  } else {
    return null;
  }
  let j = prefixEnd;
  while (j < n && chars[j] === '#') j++;
  const hashes = j - prefixEnd;
  if (j < n && chars[j] === '"') {
    // Defer Python raw triple-quoted `r"""..."""` to tripleDouble handling.
    if (hashes === 0 && j + 2 < n && chars[j + 1] === '"' && chars[j + 2] === '"') {
      return null;
    }
    return { contentStart: j + 1, hashes };
  }
  return null;
}

function findClosingRawDoubleChars(chars: string[], start: number, hashes: number): number {
  const n = chars.length;
  let j = start;
  while (j < n) {
    if (chars[j] === '"' && j + 1 + hashes <= n) {
      let ok = true;
      for (let k = 0; k < hashes; k++) {
        if (chars[j + 1 + k] !== '#') {
          ok = false;
          break;
        }
      }
      if (ok) return j + 1 + hashes;
    }
    j++;
  }
  return -1;
}

/**
 * Single-pass, Unicode-safe cross-line lexical normalizer for grammar element importance rules:
 * - Tracks cross-line `"""..."""`, `'''...'''`, `` `...` ``, and `r#"..."#` strings via `state`
 * - `ignoreStrings`: replaces single-line strings with `<STR>`, multiline openings with
 *   `<STR_OPEN>`, continuations with `<STR_CONT>`, and closings with `<STR_CLOSE>`
 * - `ignoreKeywords`: strips recognized programming & SQL keywords
 * - `ignoreIdentifiers`: replaces non-keyword identifier tokens with `<ID>`
 */
export function normalizeGrammarElementsStatefulWeb(
  line: string,
  state: GrammarLexerStateWeb,
  ignoreStrings: boolean,
  ignoreKeywords: boolean,
  ignoreIdentifiers: boolean,
): string {
  if (!ignoreStrings && !ignoreKeywords && !ignoreIdentifiers) {
    return line;
  }
  if (!line) {
    return state.activeString !== null && ignoreStrings ? '<STR_CONT>' : '';
  }
  const chars = Array.from(line);
  if (chars.length > MAX_GRAMMAR_LINE_CHARS) {
    return line;
  }

  let out = '';
  let i = 0;
  const n = chars.length;

  // 0. Continue an open multi-line string literal from a preceding line
  if (state.activeString !== null) {
    const active = state.activeString;
    let closeEnd = -1;
    if (active.kind === 'tripleDouble') {
      closeEnd = findClosingTripleQuoteChars(chars, 0, '"');
    } else if (active.kind === 'tripleSingle') {
      closeEnd = findClosingTripleQuoteChars(chars, 0, "'");
    } else if (active.kind === 'backtick') {
      const pos = findClosingQuoteChars(chars, 0, '`');
      closeEnd = pos >= 0 ? pos + 1 : -1;
    } else {
      closeEnd = findClosingRawDoubleChars(chars, 0, active.hashes);
    }
    if (closeEnd >= 0) {
      if (ignoreStrings) {
        out += '<STR_CLOSE>';
      } else {
        for (let k = 0; k < closeEnd; k++) out += chars[k];
      }
      state.activeString = null;
      i = closeEnd;
    } else {
      return ignoreStrings ? '<STR_CONT>' : line;
    }
  }

  while (i < n) {
    const ch = chars[i];

    // 1a. Triple-quoted strings (`"""..."""` or `'''...'''`)
    if ((ch === '"' || ch === "'") && i + 2 < n && chars[i + 1] === ch && chars[i + 2] === ch) {
      const kind: ActiveMultilineStringWeb =
        ch === '"' ? { kind: 'tripleDouble' } : { kind: 'tripleSingle' };
      const closeEnd = findClosingTripleQuoteChars(chars, i + 3, ch);
      if (closeEnd >= 0) {
        if (ignoreStrings) out += '<STR>';
        else for (let k = i; k < closeEnd; k++) out += chars[k];
        i = closeEnd;
      } else {
        if (ignoreStrings) out += '<STR_OPEN>';
        else for (let k = i; k < n; k++) out += chars[k];
        state.activeString = kind;
        return out;
      }
      continue;
    }

    // 1b. Backtick template literals (`` `...` ``)
    if (ch === '`') {
      const closePos = findClosingQuoteChars(chars, i + 1, '`');
      if (closePos >= 0) {
        if (ignoreStrings) out += '<STR>';
        else for (let k = i; k <= closePos; k++) out += chars[k];
        i = closePos + 1;
      } else {
        if (ignoreStrings) out += '<STR_OPEN>';
        else for (let k = i; k < n; k++) out += chars[k];
        state.activeString = { kind: 'backtick' };
        return out;
      }
      continue;
    }

    // 1c. Raw double-quoted strings (`r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`)
    const rawMatch = matchRawStringStartChars(chars, i);
    if (rawMatch) {
      const closeEnd = findClosingRawDoubleChars(chars, rawMatch.contentStart, rawMatch.hashes);
      if (closeEnd >= 0) {
        if (ignoreStrings) out += '<STR>';
        else for (let k = i; k < closeEnd; k++) out += chars[k];
        i = closeEnd;
      } else {
        if (ignoreStrings) out += '<STR_OPEN>';
        else for (let k = i; k < n; k++) out += chars[k];
        state.activeString = { kind: 'rawDouble', hashes: rawMatch.hashes };
        return out;
      }
      continue;
    }

    // 1d. Single-line string literals (`"..."`, `'...'`)
    if (ch === '"' || ch === "'") {
      // Avoid mistaking English contractions like `don't` for a string literal
      if (
        ch === "'" &&
        i > 0 &&
        i + 1 < n &&
        isAsciiIdentPart(chars[i - 1]) &&
        isAsciiIdentStart(chars[i + 1])
      ) {
        out += ch;
        i++;
        continue;
      }
      const closePos = findClosingQuoteChars(chars, i + 1, ch);
      if (closePos < 0) {
        // Unclosed single-line quote: preserve character safely
        out += ch;
        i++;
        continue;
      }
      if (ignoreStrings) {
        out += '<STR>';
      } else {
        for (let k = i; k <= closePos; k++) out += chars[k];
      }
      i = closePos + 1;
      continue;
    }

    // 2. Numeric literals (including hex 0x..., scientific 1e5)
    if (isAsciiDigit(ch)) {
      let j = i + 1;
      while (j < n && (isAsciiIdentPart(chars[j]) || chars[j] === '.')) {
        j++;
      }
      for (let k = i; k < j; k++) out += chars[k];
      i = j;
      continue;
    }

    // 3. Word tokens: keywords vs literals vs identifiers
    if (isAsciiIdentStart(ch)) {
      let j = i + 1;
      while (j < n && isAsciiIdentPart(chars[j])) {
        j++;
      }
      let tok = '';
      for (let k = i; k < j; k++) tok += chars[k];
      const isLiteral = GRAMMAR_LITERAL_WORDS.has(tok);
      const isKw =
        !isLiteral &&
        (GRAMMAR_PROG_KEYWORDS.has(tok) || GRAMMAR_SQL_KEYWORDS_UPPER.has(tok.toUpperCase()));
      if (isLiteral) {
        out += tok;
      } else if (isKw) {
        if (!ignoreKeywords) {
          out += tok;
        } else if (j < n && chars[j] === ' ') {
          j++;
        }
      } else {
        out += ignoreIdentifiers ? '<ID>' : tok;
      }
      i = j;
      continue;
    }

    out += ch;
    i++;
  }

  return out;
}

/**
 * Stateless single-line convenience wrapper around `normalizeGrammarElementsStatefulWeb`.
 */
export function normalizeGrammarElementsWeb(
  line: string,
  ignoreStrings: boolean,
  ignoreKeywords: boolean,
  ignoreIdentifiers: boolean,
): string {
  const state = new GrammarLexerStateWeb();
  return normalizeGrammarElementsStatefulWeb(
    line,
    state,
    ignoreStrings,
    ignoreKeywords,
    ignoreIdentifiers,
  );
}

// ---------- Text Diff Engine (Linear-Space Myers O(ND) + Patience + Histogram + Inline Diff) ----------

function normalizeLine(
  line: string,
  opts: TextDiffOptionsWeb,
  regexes: RegExp[],
  replacements?: CompiledReplacement[],
  grammarState?: GrammarLexerStateWeb,
): string {
  let s = opts.ignoreLineEndings ? line.replace(/\r$/, '') : line;
  if (opts.ignoreColumns && opts.ignoreColumns.length > 0) {
    s = stripColumnRanges(s, opts.ignoreColumns);
  }
  if (replacements && replacements.length > 0) {
    s = applyReplacementRules(s, replacements);
  }
  if (opts.ignoreComments && !(grammarState && grammarState.isInMultilineString())) {
    const t = s.trimStart();
    if (t.startsWith('//') || t.startsWith('#') || t.startsWith('--')) return '';
    s = s.replace(/\/\*[\s\S]*?\*\//g, '');
  }
  if (opts.ignoreStrings || opts.ignoreKeywords || opts.ignoreIdentifiers) {
    const st = grammarState ?? new GrammarLexerStateWeb();
    s = normalizeGrammarElementsStatefulWeb(
      s,
      st,
      Boolean(opts.ignoreStrings),
      Boolean(opts.ignoreKeywords),
      Boolean(opts.ignoreIdentifiers),
    );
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
  const hasIgnoreCols = Boolean(opts.ignoreColumns && opts.ignoreColumns.length > 0);
  const hasIgnoreDelim = Boolean(opts.ignoreDelimited && opts.ignoreDelimited.length > 0);
  const fastExact =
    !opts.ignoreCase &&
    !opts.ignoreComments &&
    !opts.ignoreNumbers &&
    !opts.ignoreStrings &&
    !opts.ignoreKeywords &&
    !opts.ignoreIdentifiers &&
    !opts.ignoreBlankLines &&
    opts.whitespace === 'exact' &&
    regexes.length === 0 &&
    compiledReplacements.length === 0 &&
    !hasIgnoreCols &&
    !hasIgnoreDelim;
  const stripCr = (s: string) => (s.length > 0 && s.charCodeAt(s.length - 1) === 13 ? s.slice(0, -1) : s);
  const leftForNorm = hasIgnoreDelim
    ? applyDelimitedIgnoreLines(
        opts.ignoreLineEndings ? leftRaw.map(stripCr) : leftRaw,
        opts.ignoreDelimited,
      )
    : leftRaw;
  const rightForNorm = hasIgnoreDelim
    ? applyDelimitedIgnoreLines(
        opts.ignoreLineEndings ? rightRaw.map(stripCr) : rightRaw,
        opts.ignoreDelimited,
      )
    : rightRaw;
  const leftGrammarState = new GrammarLexerStateWeb();
  const rightGrammarState = new GrammarLexerStateWeb();
  const lk = fastExact
    ? (opts.ignoreLineEndings ? leftRaw.map(stripCr) : leftRaw)
    : leftForNorm.map((l) => normalizeLine(l, opts, regexes, compiledReplacements, leftGrammarState));
  const rk = fastExact
    ? (opts.ignoreLineEndings ? rightRaw.map(stripCr) : rightRaw)
    : rightForNorm.map((r) => normalizeLine(r, opts, regexes, undefined, rightGrammarState));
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
  // Apply manual session line ignores (B7): downgrade matching rows to 'unimportant' and rebuild hunks
  const ignoredLeftSet =
    opts.ignoredLeftLines && opts.ignoredLeftLines.length > 0 ? new Set(opts.ignoredLeftLines) : null;
  const ignoredRightSet =
    opts.ignoredRightLines && opts.ignoredRightLines.length > 0 ? new Set(opts.ignoredRightLines) : null;
  if (ignoredLeftSet || ignoredRightSet) {
    let downgradedAny = false;
    for (let i = 0; i < rows.length; i++) {
      const row = rows[i] as AlignedDiffRowWeb;
      if (row.kind === 'equal' || row.kind === 'unimportant') continue;
      let shouldIgnore = false;
      if (row.kind === 'leftOnly') {
        shouldIgnore = Boolean(ignoredLeftSet && row.leftLineNo != null && ignoredLeftSet.has(row.leftLineNo));
      } else if (row.kind === 'rightOnly') {
        shouldIgnore = Boolean(ignoredRightSet && row.rightLineNo != null && ignoredRightSet.has(row.rightLineNo));
      } else if (row.kind === 'changed') {
        const lOk = row.leftLineNo == null || Boolean(ignoredLeftSet && ignoredLeftSet.has(row.leftLineNo));
        const rOk = row.rightLineNo == null || Boolean(ignoredRightSet && ignoredRightSet.has(row.rightLineNo));
        shouldIgnore = lOk && rOk;
      }
      if (shouldIgnore) {
        if (row.kind === 'changed') stats.changedLines--;
        else if (row.kind === 'leftOnly') stats.leftOnlyLines--;
        else if (row.kind === 'rightOnly') stats.rightOnlyLines--;
        stats.unimportantLines++;
        row.kind = 'unimportant';
        row.hunkId = null;
        row.leftSpans = null;
        row.rightSpans = null;
        row.manuallyIgnored = true;
        downgradedAny = true;
      }
    }
    if (downgradedAny) {
      hunks.length = 0;
      let i = 0;
      while (i < rows.length) {
        if (rows[i].kind === 'equal' || rows[i].kind === 'unimportant') {
          rows[i].hunkId = null;
          i++;
          continue;
        }
        const startRow = i;
        let leftStart = 0;
        let rightStart = 0;
        let leftCount = 0;
        let rightCount = 0;
        const hunkId = hunks.length;
        while (i < rows.length && rows[i].kind !== 'equal' && rows[i].kind !== 'unimportant') {
          const r = rows[i];
          r.hunkId = hunkId;
          if (r.leftLineNo != null) {
            if (leftStart === 0) leftStart = r.leftLineNo;
            leftCount++;
          }
          if (r.rightLineNo != null) {
            if (rightStart === 0) rightStart = r.rightLineNo;
            rightCount++;
          }
          i++;
        }
        const hunkKind: DiffRowKind =
          leftCount > 0 && rightCount > 0 ? 'changed' : leftCount > 0 ? 'leftOnly' : 'rightOnly';
        hunks.push({
          id: hunkId,
          startRow,
          endRow: i - 1,
          leftStartLine: leftStart || 1,
          leftLineCount: leftCount,
          rightStartLine: rightStart || 1,
          rightLineCount: rightCount,
          kind: hunkKind,
        });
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

/** Alias matching v1.9.0 naming (`diffTextWeb`). */
export function diffTextWeb(
  left: string,
  right: string,
  opts: TextDiffOptionsWeb,
): TextDiffResult {
  return diffTextsWeb(left, right, opts);
}

/** Alias matching Wave 2 naming (`computeTextDiffWeb`) with full Histogram & replacement rule parity. */
export function computeTextDiffWeb(
  left: string,
  right: string,
  opts: TextDiffOptionsWeb,
): TextDiffResult {
  return diffTextsWeb(left, right, opts);
}

// ---------- Line Details Char + UTF-8 Hex Byte Alignment Inspector (B6) ----------

export interface LineDetailChar {
  ch: string | null;
  codepoint: number | null;
  utf8Hex: string;
  changed: boolean;
  invisibleTag: string | null;
}

export interface LineDetailByte {
  byte: number | null;
  hex: string;
  ascii: string;
  changed: boolean;
}

export interface LineDetailAlignment {
  leftChars: LineDetailChar[];
  rightChars: LineDetailChar[];
  leftHexBytes: LineDetailByte[];
  rightHexBytes: LineDetailByte[];
  invisibleWarnings: string[];
}

const HOMOGLYPH_CODEPOINTS = new Set<number>([
  // Cyrillic lookalikes
  0x0410, 0x0412, 0x0415, 0x041a, 0x041c, 0x041d, 0x041e, 0x0420, 0x0421, 0x0422, 0x0425,
  0x0430, 0x0435, 0x043e, 0x0440, 0x0441, 0x0443, 0x0445, 0x0455, 0x0456, 0x0458,
  // Greek lookalikes
  0x0391, 0x0392, 0x0395, 0x0396, 0x0397, 0x0399, 0x039a, 0x039c, 0x039d, 0x039f, 0x03a1,
  0x03a4, 0x03a5, 0x03a7, 0x03b1, 0x03bd, 0x03bf, 0x03c1,
]);

const FULLWIDTH_SMART_CODEPOINTS = new Set<number>([
  0x2018, 0x2019, 0x201c, 0x201d, 0xff01, 0xff02, 0xff07, 0xff08, 0xff09, 0xff0c, 0xff0e, 0xff1a, 0xff1b,
]);

function detectInvisibleTag(ch: string, cp: number): string | null {
  if (cp === 0x200b) return 'ZWSP';
  if (cp === 0x200c) return 'ZWNJ';
  if (cp === 0x200d) return 'ZWJ';
  if (cp === 0xfeff) return 'BOM';
  if (cp === 0x2060) return 'WJ';
  if (cp === 0x00ad) return 'SHY';
  if (cp === 0x00a0) return 'NBSP';
  if (cp === 0x3000) return 'IDSP';
  if (cp === 0x09) return 'TAB';
  if (cp === 0x0d) return 'CR';
  if (cp === 0x0a) return 'LF';
  if (
    cp === 0x200e ||
    cp === 0x200f ||
    (cp >= 0x202a && cp <= 0x202e) ||
    (cp >= 0x2066 && cp <= 0x2069)
  ) {
    return 'BIDI';
  }
  if (cp < 0x20 || (cp >= 0x7f && cp <= 0x9f)) return 'CTRL';
  if (HOMOGLYPH_CODEPOINTS.has(cp)) return 'HOMOGLYPH';
  if (FULLWIDTH_SMART_CODEPOINTS.has(cp) || (ch.length === 1 && cp >= 0xff01 && cp <= 0xff5e)) {
    return 'FULLWIDTH';
  }
  return null;
}

const LINE_DETAIL_ENCODER = new TextEncoder();

function charToUtf8Hex(ch: string): string {
  const bytes = LINE_DETAIL_ENCODER.encode(ch);
  let out = '';
  for (let i = 0; i < bytes.length; i++) {
    if (i > 0) out += ' ';
    out += bytes[i].toString(16).toUpperCase().padStart(2, '0');
  }
  return out;
}

function makeDetailChar(ch: string | null, changed: boolean): LineDetailChar {
  if (ch === null) {
    return { ch: null, codepoint: null, utf8Hex: '', changed, invisibleTag: null };
  }
  const cp = ch.codePointAt(0) ?? 0;
  return {
    ch,
    codepoint: cp,
    utf8Hex: charToUtf8Hex(ch),
    changed,
    invisibleTag: detectInvisibleTag(ch, cp),
  };
}

function makeDetailByte(b: number | null, changed: boolean): LineDetailByte {
  if (b === null) {
    return { byte: null, hex: '', ascii: '', changed };
  }
  return {
    byte: b,
    hex: b.toString(16).toUpperCase().padStart(2, '0'),
    ascii: b >= 0x20 && b <= 0x7e ? String.fromCharCode(b) : '.',
    changed,
  };
}

/**
 * Computes dual-row character alignment + UTF-8 hex byte alignment + invisible/homoglyph warnings
 * for the bottom Line Details inspector panel (B6).
 */
export function computeLineDetailAlignmentWeb(left: string, right: string): LineDetailAlignment {
  const MAX_DETAIL_CHARS = 4096;
  const lCharsRaw = Array.from(left).slice(0, MAX_DETAIL_CHARS);
  const rCharsRaw = Array.from(right).slice(0, MAX_DETAIL_CHARS);

  const leftChars: LineDetailChar[] = [];
  const rightChars: LineDetailChar[] = [];
  const charOps = lcsDiffOps(lCharsRaw, rCharsRaw, 'myers').ops;

  for (const op of charOps) {
    if (op.type === 'equal') {
      for (let k = 0; k < op.a1 - op.a0; k++) {
        leftChars.push(makeDetailChar(lCharsRaw[op.a0 + k], false));
        rightChars.push(makeDetailChar(rCharsRaw[op.b0 + k], false));
      }
    } else {
      const lenA = op.a1 - op.a0;
      const lenB = op.b1 - op.b0;
      const maxLen = Math.max(lenA, lenB);
      for (let k = 0; k < maxLen; k++) {
        leftChars.push(makeDetailChar(k < lenA ? lCharsRaw[op.a0 + k] : null, true));
        rightChars.push(makeDetailChar(k < lenB ? rCharsRaw[op.b0 + k] : null, true));
      }
    }
  }

  const MAX_DETAIL_BYTES = 4096;
  const lBytes = LINE_DETAIL_ENCODER.encode(lCharsRaw.join('')).subarray(0, MAX_DETAIL_BYTES);
  const rBytes = LINE_DETAIL_ENCODER.encode(rCharsRaw.join('')).subarray(0, MAX_DETAIL_BYTES);
  const lByteKeys = Array.from(lBytes, (b) => b.toString(16).padStart(2, '0'));
  const rByteKeys = Array.from(rBytes, (b) => b.toString(16).padStart(2, '0'));

  const leftHexBytes: LineDetailByte[] = [];
  const rightHexBytes: LineDetailByte[] = [];
  const byteOps = lcsDiffOps(lByteKeys, rByteKeys, 'myers').ops;

  for (const op of byteOps) {
    if (op.type === 'equal') {
      for (let k = 0; k < op.a1 - op.a0; k++) {
        leftHexBytes.push(makeDetailByte(lBytes[op.a0 + k], false));
        rightHexBytes.push(makeDetailByte(rBytes[op.b0 + k], false));
      }
    } else {
      const lenA = op.a1 - op.a0;
      const lenB = op.b1 - op.b0;
      const maxLen = Math.max(lenA, lenB);
      for (let k = 0; k < maxLen; k++) {
        leftHexBytes.push(makeDetailByte(k < lenA ? lBytes[op.a0 + k] : null, true));
        rightHexBytes.push(makeDetailByte(k < lenB ? rBytes[op.b0 + k] : null, true));
      }
    }
  }

  const warningSet = new Set<string>();
  const scanTags = (list: LineDetailChar[], sideLabel: string) => {
    for (const c of list) {
      if (!c.invisibleTag || c.codepoint === null) continue;
      if (c.invisibleTag === 'HOMOGLYPH') {
        warningSet.add(
          `${sideLabel}: homoglyph lookalike U+${c.codepoint.toString(16).toUpperCase().padStart(4, '0')}`,
        );
      } else if (
        c.invisibleTag === 'ZWSP' ||
        c.invisibleTag === 'ZWNJ' ||
        c.invisibleTag === 'ZWJ' ||
        c.invisibleTag === 'BOM' ||
        c.invisibleTag === 'WJ' ||
        c.invisibleTag === 'SHY' ||
        c.invisibleTag === 'BIDI'
      ) {
        warningSet.add(
          `${sideLabel}: invisible ${c.invisibleTag} (U+${c.codepoint.toString(16).toUpperCase().padStart(4, '0')})`,
        );
      } else if (c.invisibleTag === 'NBSP' || c.invisibleTag === 'IDSP') {
        warningSet.add(
          `${sideLabel}: non-ASCII space ${c.invisibleTag} (U+${c.codepoint.toString(16).toUpperCase().padStart(4, '0')})`,
        );
      } else if (c.changed && (c.invisibleTag === 'TAB' || c.invisibleTag === 'CR' || c.invisibleTag === 'LF')) {
        warningSet.add(`${sideLabel}: whitespace/EOL ${c.invisibleTag}`);
      } else if (c.changed && c.invisibleTag === 'FULLWIDTH') {
        warningSet.add(
          `${sideLabel}: full-width/smart punctuation (U+${c.codepoint.toString(16).toUpperCase().padStart(4, '0')})`,
        );
      }
    }
  };
  scanTags(leftChars, 'Left');
  scanTags(rightChars, 'Right');

  return {
    leftChars,
    rightChars,
    leftHexBytes,
    rightHexBytes,
    invisibleWarnings: Array.from(warningSet),
  };
}

// ---------- 2-Way Merge Engine (B9) ----------

export type TwoWayMergeHunkKind = 'equal' | 'leftOnly' | 'rightOnly' | 'modified';
export type TwoWayMergeChoice =
  | 'autoEqual'
  | 'unresolved'
  | 'left'
  | 'right'
  | 'bothLeftFirst'
  | 'bothRightFirst'
  | 'neither'
  | 'custom';

export interface TwoWayMergeHunk {
  id: number;
  kind: TwoWayMergeHunkKind;
  choice: TwoWayMergeChoice;
  leftStart: number;
  rightStart: number;
  leftLines: string[];
  rightLines: string[];
  mergedLines: string[];
}

export interface TwoWayMergeResult {
  hunks: TwoWayMergeHunk[];
  mergedText: string;
  equalHunkCount: number;
  diffHunkCount: number;
  unresolvedCount: number;
}

const DEFAULT_TWO_WAY_DIFF_OPTS: TextDiffOptionsWeb = {
  ignoreCase: false,
  whitespace: 'exact',
  ignoreBlankLines: false,
  ignoreLineEndings: true,
  ignoreComments: false,
  unimportantRegexes: [],
  algorithm: 'myers',
  computeInline: false,
};

/**
 * Builds 2-way aligned merge hunks (`equal`, `leftOnly`, `rightOnly`, `modified`)
 * matching `cleardiff_diff::merge_two_way_lines` 100% camelCase DTO parity (B9).
 */
export function mergeTwoWayLinesWeb(
  left: string,
  right: string,
  options?: Partial<TextDiffOptionsWeb>,
): TwoWayMergeResult {
  const diff = diffTextsWeb(left, right, {
    ...DEFAULT_TWO_WAY_DIFF_OPTS,
    ...(options ?? {}),
    computeInline: false,
  });

  const hunks: TwoWayMergeHunk[] = [];
  let diffHunkCount = 0;
  let equalHunkCount = 0;
  let unresolvedCount = 0;
  let i = 0;
  let lastLeftLine = 0;
  let lastRightLine = 0;

  while (i < diff.rows.length) {
    const first = diff.rows[i];
    const isEq = first.kind === 'equal' || first.kind === 'unimportant';
    if (isEq) {
      const leftLines: string[] = [];
      const rightLines: string[] = [];
      let leftStart = 0;
      let rightStart = 0;
      while (i < diff.rows.length && (diff.rows[i].kind === 'equal' || diff.rows[i].kind === 'unimportant')) {
        const r = diff.rows[i];
        if (r.leftLineNo != null) {
          if (leftStart === 0) leftStart = r.leftLineNo;
          lastLeftLine = r.leftLineNo;
          leftLines.push(r.leftText ?? '');
        }
        if (r.rightLineNo != null) {
          if (rightStart === 0) rightStart = r.rightLineNo;
          lastRightLine = r.rightLineNo;
          rightLines.push(r.rightText ?? '');
        }
        i++;
      }
      equalHunkCount++;
      hunks.push({
        id: hunks.length,
        kind: 'equal',
        choice: 'autoEqual',
        leftStart: leftStart || lastLeftLine + 1,
        rightStart: rightStart || lastRightLine + 1,
        leftLines,
        rightLines,
        mergedLines: leftLines.slice(),
      });
    } else {
      const hunkIdRef = first.hunkId;
      const leftLines: string[] = [];
      const rightLines: string[] = [];
      let leftStart = 0;
      let rightStart = 0;
      while (
        i < diff.rows.length &&
        diff.rows[i].kind !== 'equal' &&
        diff.rows[i].kind !== 'unimportant' &&
        diff.rows[i].hunkId === hunkIdRef
      ) {
        const r = diff.rows[i];
        if (r.leftLineNo != null) {
          if (leftStart === 0) leftStart = r.leftLineNo;
          lastLeftLine = r.leftLineNo;
          leftLines.push(r.leftText ?? '');
        }
        if (r.rightLineNo != null) {
          if (rightStart === 0) rightStart = r.rightLineNo;
          lastRightLine = r.rightLineNo;
          rightLines.push(r.rightText ?? '');
        }
        i++;
      }
      const kind: TwoWayMergeHunkKind =
        leftLines.length > 0 && rightLines.length > 0
          ? 'modified'
          : leftLines.length > 0
            ? 'leftOnly'
            : 'rightOnly';
      diffHunkCount++;
      unresolvedCount++;
      hunks.push({
        id: hunks.length,
        kind,
        choice: 'unresolved',
        leftStart: leftStart || lastLeftLine + 1,
        rightStart: rightStart || lastRightLine + 1,
        leftLines,
        rightLines,
        mergedLines: leftLines.length > 0 ? leftLines.slice() : rightLines.slice(),
      });
    }
  }

  return {
    hunks,
    mergedText: hunks.flatMap((h) => h.mergedLines).join('\n'),
    equalHunkCount,
    diffHunkCount,
    unresolvedCount,
  };
}

// ---------- 3-Way Merge Engine (with Manual Alignment Anchors & Word-Level Auto-Merge) ----------

const MAX_WORD_MERGE_LINE_CHARS = 16_384;
const MAX_WORD_MERGE_TOKENS = 4_096;

export interface ThreeWayAlignmentAnchor {
  baseLine?: number | null;
  leftLine?: number | null;
  rightLine?: number | null;
}

export interface MergeRegexRuleWeb {
  pattern: string;
  prefer: 'left' | 'right' | 'base';
  caseInsensitive?: boolean;
}

export interface MergeThreeWayOptionsWeb {
  ignoreCase?: boolean;
  ignoreWhitespace?: boolean;
  manualAnchors?: ThreeWayAlignmentAnchor[];
  autoResolveWordLevel?: boolean;
  regexAutoResolveRules?: MergeRegexRuleWeb[];
}

export interface MergeHunkWeb extends MergeHunk {
  wordAutoMerged: boolean;
  regexAutoResolved: boolean;
}

export interface ThreeWayMergeResultWeb extends ThreeWayMergeResult {
  hunks: MergeHunkWeb[];
}

function isCjkCodePoint(cp: number): boolean {
  return (
    (cp >= 0x3040 && cp <= 0x30ff) ||
    (cp >= 0x3400 && cp <= 0x4dbf) ||
    (cp >= 0x4e00 && cp <= 0x9fff) ||
    (cp >= 0xac00 && cp <= 0xd7af) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0x20000 && cp <= 0x2a6df)
  );
}

function tokenizeMergeLineWeb(line: string): string[] {
  const chars = Array.from(line);
  const tokens: string[] = [];
  const len = chars.length;
  let i = 0;

  while (i < len) {
    const ch = chars[i];
    const cp = ch.codePointAt(0) ?? 0;
    const start = i;
    if (/\s/.test(ch)) {
      i++;
      while (i < len && /\s/.test(chars[i])) i++;
    } else if (cp >= 48 && cp <= 57) {
      i++;
      while (i < len) {
        const c = chars[i].codePointAt(0) ?? 0;
        if (
          (c >= 48 && c <= 57) ||
          (c >= 65 && c <= 90) ||
          (c >= 97 && c <= 122) ||
          c === 95
        ) {
          i++;
        } else {
          break;
        }
      }
    } else if (ch === '_' || (!isCjkCodePoint(cp) && /\p{L}/u.test(ch))) {
      i++;
      while (i < len) {
        const nc = chars[i];
        const ncp = nc.codePointAt(0) ?? 0;
        if (nc === '_' || (!isCjkCodePoint(ncp) && /[\p{L}\p{N}]/u.test(nc))) {
          i++;
        } else {
          break;
        }
      }
    } else {
      i++;
    }
    tokens.push(chars.slice(start, i).join(''));
  }
  return tokens;
}

interface TokenEditWeb {
  baseStart: number;
  baseEnd: number;
  sideStart: number;
  sideEnd: number;
}

function diffOpsToTokenEdits(ops: DiffOp[]): TokenEditWeb[] {
  const edits: TokenEditWeb[] = [];
  for (let i = 0; i < ops.length; i++) {
    const op = ops[i];
    if (op.type === 'equal') continue;
    edits.push({
      baseStart: op.a0,
      baseEnd: op.a1,
      sideStart: op.b0,
      sideEnd: op.b1,
    });
  }
  return edits;
}

function slicesEqualStr(
  a: string[],
  aStart: number,
  aEnd: number,
  b: string[],
  bStart: number,
  bEnd: number,
): boolean {
  if (aEnd - aStart !== bEnd - bStart) return false;
  for (let i = 0; i < aEnd - aStart; i++) {
    if (a[aStart + i] !== b[bStart + i]) return false;
  }
  return true;
}

/**
 * Attempts a lossless token-level 3-way merge of a single line `(base, left, right)`.
 * Combines non-overlapping edits from both sides (or identical edits on the same token span);
 * returns `null` when edits overlap, directly touch with different text, or exceed bounds.
 */
export function tryMergeLineWordLevelWeb(
  base: string,
  left: string,
  right: string,
): string | null {
  if (left === right) return left;
  if (left === base) return right;
  if (right === base) return left;
  if (
    base.length > MAX_WORD_MERGE_LINE_CHARS ||
    left.length > MAX_WORD_MERGE_LINE_CHARS ||
    right.length > MAX_WORD_MERGE_LINE_CHARS
  ) {
    return null;
  }

  const baseToks = tokenizeMergeLineWeb(base);
  const leftToks = tokenizeMergeLineWeb(left);
  const rightToks = tokenizeMergeLineWeb(right);
  if (
    baseToks.length > MAX_WORD_MERGE_TOKENS ||
    leftToks.length > MAX_WORD_MERGE_TOKENS ||
    rightToks.length > MAX_WORD_MERGE_TOKENS
  ) {
    return null;
  }

  const leftDiff = lcsDiffOps(baseToks, leftToks, 'myers');
  const rightDiff = lcsDiffOps(baseToks, rightToks, 'myers');
  if (leftDiff.approximate || rightDiff.approximate) return null;

  const leftEdits = diffOpsToTokenEdits(leftDiff.ops);
  const rightEdits = diffOpsToTokenEdits(rightDiff.ops);

  const out: string[] = [];
  let basePos = 0;
  let li = 0;
  let ri = 0;

  while (li < leftEdits.length || ri < rightEdits.length) {
    const l = li < leftEdits.length ? leftEdits[li] : null;
    const r = ri < rightEdits.length ? rightEdits[ri] : null;

    if (l && !r) {
      for (let k = basePos; k < l.baseStart; k++) out.push(baseToks[k]);
      for (let k = l.sideStart; k < l.sideEnd; k++) out.push(leftToks[k]);
      basePos = l.baseEnd;
      li++;
    } else if (!l && r) {
      for (let k = basePos; k < r.baseStart; k++) out.push(baseToks[k]);
      for (let k = r.sideStart; k < r.sideEnd; k++) out.push(rightToks[k]);
      basePos = r.baseEnd;
      ri++;
    } else if (l && r) {
      if (l.baseEnd < r.baseStart) {
        for (let k = basePos; k < l.baseStart; k++) out.push(baseToks[k]);
        for (let k = l.sideStart; k < l.sideEnd; k++) out.push(leftToks[k]);
        basePos = l.baseEnd;
        li++;
      } else if (r.baseEnd < l.baseStart) {
        for (let k = basePos; k < r.baseStart; k++) out.push(baseToks[k]);
        for (let k = r.sideStart; k < r.sideEnd; k++) out.push(rightToks[k]);
        basePos = r.baseEnd;
        ri++;
      } else if (
        l.baseStart === r.baseStart &&
        l.baseEnd === r.baseEnd &&
        slicesEqualStr(leftToks, l.sideStart, l.sideEnd, rightToks, r.sideStart, r.sideEnd)
      ) {
        for (let k = basePos; k < l.baseStart; k++) out.push(baseToks[k]);
        for (let k = l.sideStart; k < l.sideEnd; k++) out.push(leftToks[k]);
        basePos = l.baseEnd;
        li++;
        ri++;
      } else {
        return null;
      }
    }
  }

  for (let k = basePos; k < baseToks.length; k++) out.push(baseToks[k]);
  return out.join('');
}

function tryMergeHunkLinesWordLevelWeb(
  baseLines: string[],
  leftLines: string[],
  rightLines: string[],
  opts?: MergeThreeWayOptionsWeb,
): string[] | null {
  if (
    baseLines.length === 0 ||
    baseLines.length !== leftLines.length ||
    leftLines.length !== rightLines.length
  ) {
    return null;
  }
  const useNorm = Boolean(opts?.ignoreCase || opts?.ignoreWhitespace);
  const merged: string[] = [];
  for (let i = 0; i < baseLines.length; i++) {
    const b = baseLines[i];
    const l = leftLines[i];
    const r = rightLines[i];
    if (useNorm) {
      const bn = normalizeMergeLineKey(b, opts);
      const ln = normalizeMergeLineKey(l, opts);
      const rn = normalizeMergeLineKey(r, opts);
      if (ln === rn) {
        merged.push(l);
        continue;
      }
      if (ln === bn) {
        merged.push(r);
        continue;
      }
      if (rn === bn) {
        merged.push(l);
        continue;
      }
    }
    const lineMerged = tryMergeLineWordLevelWeb(b, l, r);
    if (lineMerged === null) return null;
    merged.push(lineMerged);
  }
  return merged;
}

function normalizeMergeLineKey(line: string, opts?: MergeThreeWayOptionsWeb): string {
  let s = line;
  if (opts?.ignoreWhitespace) s = s.replace(/\s+/g, ' ').trim();
  if (opts?.ignoreCase) s = s.toLowerCase();
  return s;
}

function mergeThreeWaySliceWeb(
  ll: string[],
  bl: string[],
  rl: string[],
  lOffset: number,
  bOffset: number,
  rOffset: number,
  opts?: MergeThreeWayOptionsWeb,
): { hunks: MergeHunkWeb[]; conflictCount: number; autoMergedCount: number } {
  if (ll.length === 0 && bl.length === 0 && rl.length === 0) {
    return { hunks: [], conflictCount: 0, autoMergedCount: 0 };
  }
  const useNorm = Boolean(opts?.ignoreCase || opts?.ignoreWhitespace);
  const lk = useNorm ? ll.map((x) => normalizeMergeLineKey(x, opts)) : ll;
  const bk = useNorm ? bl.map((x) => normalizeMergeLineKey(x, opts)) : bl;
  const rk = useNorm ? rl.map((x) => normalizeMergeLineKey(x, opts)) : rl;

  const lOps = lcsDiffOps(bk, lk).ops.filter((o) => o.type !== 'equal');
  const rOps = lcsDiffOps(bk, rk).ops.filter((o) => o.type !== 'equal');

  const hunks: MergeHunkWeb[] = [];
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
        baseStart: bOffset + bPos + 1,
        leftStart: lOffset + lPos + 1,
        rightStart: rOffset + rPos + 1,
        baseLines: seg,
        leftLines: ll.slice(lPos, lPos + cnt),
        rightLines: rl.slice(rPos, rPos + cnt),
        mergedLines: seg,
        wordAutoMerged: false,
        regexAutoResolved: false,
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
    const lKeySeg = lk.slice(lPos, lEnd).join('\n');
    const rKeySeg = rk.slice(rPos, rEnd).join('\n');

    if (hasL && !hasR) {
      autoMergedCount++;
      hunks.push({
        id: hunks.length, kind: 'leftChanged', resolution: 'autoMerged',
        baseStart: bOffset + bPos + 1, leftStart: lOffset + lPos + 1, rightStart: rOffset + rPos + 1,
        baseLines: bSeg, leftLines: lSeg, rightLines: rSeg, mergedLines: lSeg,
        wordAutoMerged: false, regexAutoResolved: false,
      });
    } else if (!hasL && hasR) {
      autoMergedCount++;
      hunks.push({
        id: hunks.length, kind: 'rightChanged', resolution: 'autoMerged',
        baseStart: bOffset + bPos + 1, leftStart: lOffset + lPos + 1, rightStart: rOffset + rPos + 1,
        baseLines: bSeg, leftLines: lSeg, rightLines: rSeg, mergedLines: rSeg,
        wordAutoMerged: false, regexAutoResolved: false,
      });
    } else if (lKeySeg === rKeySeg) {
      autoMergedCount++;
      hunks.push({
        id: hunks.length, kind: 'bothSame', resolution: 'autoMerged',
        baseStart: bOffset + bPos + 1, leftStart: lOffset + lPos + 1, rightStart: rOffset + rPos + 1,
        baseLines: bSeg, leftLines: lSeg, rightLines: rSeg, mergedLines: lSeg,
        wordAutoMerged: false, regexAutoResolved: false,
      });
    } else {
      const wordMerged = opts?.autoResolveWordLevel
        ? tryMergeHunkLinesWordLevelWeb(bSeg, lSeg, rSeg, opts)
        : null;
      if (wordMerged !== null) {
        autoMergedCount++;
        hunks.push({
          id: hunks.length, kind: 'bothSame', resolution: 'autoMerged',
          baseStart: bOffset + bPos + 1, leftStart: lOffset + lPos + 1, rightStart: rOffset + rPos + 1,
          baseLines: bSeg, leftLines: lSeg, rightLines: rSeg, mergedLines: wordMerged,
          wordAutoMerged: true, regexAutoResolved: false,
        });
      } else {
        conflictCount++;
        hunks.push({
          id: hunks.length, kind: 'conflict', resolution: 'unresolved',
          baseStart: bOffset + bPos + 1, leftStart: lOffset + lPos + 1, rightStart: rOffset + rPos + 1,
          baseLines: bSeg, leftLines: lSeg, rightLines: rSeg,
          mergedLines: ['<<<<<<< LEFT', ...lSeg, '=======', ...rSeg, '>>>>>>> RIGHT'],
          wordAutoMerged: false, regexAutoResolved: false,
        });
      }
    }

    bPos = bEnd;
    lPos = lEnd;
    rPos = rEnd;
  }

  if (bPos < bl.length) {
    const seg = bl.slice(bPos);
    hunks.push({
      id: hunks.length, kind: 'equal', resolution: 'autoMerged',
      baseStart: bOffset + bPos + 1, leftStart: lOffset + lPos + 1, rightStart: rOffset + rPos + 1,
      baseLines: seg, leftLines: ll.slice(lPos), rightLines: rl.slice(rPos), mergedLines: seg,
      wordAutoMerged: false, regexAutoResolved: false,
    });
  }

  return { hunks, conflictCount, autoMergedCount };
}

const MAX_MERGE_REGEX_RULES_WEB = 32;
const MAX_MERGE_REGEX_LEN_WEB = 512;

interface CompiledMergeRegexRuleWeb {
  regex: RegExp;
  prefer: 'left' | 'right' | 'base';
}

function compileMergeRegexRulesWeb(rules?: MergeRegexRuleWeb[]): CompiledMergeRegexRuleWeb[] {
  if (!rules || rules.length === 0) return [];
  const compiled: CompiledMergeRegexRuleWeb[] = [];
  const limit = Math.min(rules.length, MAX_MERGE_REGEX_RULES_WEB);
  for (let i = 0; i < limit; i++) {
    const rule = rules[i];
    if (!rule || typeof rule.pattern !== 'string' || !rule.pattern) continue;
    if (rule.pattern.length > MAX_MERGE_REGEX_LEN_WEB) continue;
    const prefNorm = String(rule.prefer ?? '').trim().toLowerCase();
    if (prefNorm !== 'left' && prefNorm !== 'right' && prefNorm !== 'base') continue;
    const flags = rule.caseInsensitive ? 'im' : 'm';
    const re = compileSafeRegex(rule.pattern, flags, MAX_MERGE_REGEX_LEN_WEB);
    if (!re) continue;
    compiled.push({ regex: re, prefer: prefNorm });
  }
  return compiled;
}

function finalizeThreeWayMergeResultWeb(
  rawHunks: MergeHunkWeb[],
  rules?: MergeRegexRuleWeb[],
): ThreeWayMergeResultWeb {
  const compiledRules = compileMergeRegexRulesWeb(rules);
  let conflictCount = 0;
  let autoMergedCount = 0;

  for (let idx = 0; idx < rawHunks.length; idx++) {
    const h = rawHunks[idx];
    h.id = idx;
    if (
      compiledRules.length > 0 &&
      h.kind === 'conflict' &&
      h.resolution === 'unresolved'
    ) {
      const joined = [...h.leftLines, ...h.rightLines, ...h.baseLines].join('\n');
      for (const rule of compiledRules) {
        if (rule.regex.test(joined)) {
          if (rule.prefer === 'left') {
            h.resolution = 'takeLeft';
            h.mergedLines = h.leftLines.slice();
          } else if (rule.prefer === 'right') {
            h.resolution = 'takeRight';
            h.mergedLines = h.rightLines.slice();
          } else {
            h.resolution = 'takeBase';
            h.mergedLines = h.baseLines.slice();
          }
          h.regexAutoResolved = true;
          break;
        }
      }
    }

    if (h.kind === 'leftChanged' || h.kind === 'rightChanged' || h.kind === 'bothSame') {
      autoMergedCount++;
    } else if (h.kind === 'conflict') {
      if (h.resolution === 'unresolved') conflictCount++;
      else autoMergedCount++;
    }
  }

  return {
    hunks: rawHunks,
    mergedText: rawHunks.flatMap((h) => h.mergedLines).join('\n'),
    conflictCount,
    autoMergedCount,
  };
}

export function mergeThreeWayWeb(
  left: string,
  base: string,
  right: string,
  options?: MergeThreeWayOptionsWeb,
): ThreeWayMergeResultWeb {
  const ll = left === '' ? [] : left.replace(/\r\n/g, '\n').split('\n');
  const bl = base === '' ? [] : base.replace(/\r\n/g, '\n').split('\n');
  const rl = right === '' ? [] : right.replace(/\r\n/g, '\n').split('\n');

  const rawAnchors = options?.manualAnchors ?? [];
  if (rawAnchors.length === 0) {
    const res = mergeThreeWaySliceWeb(ll, bl, rl, 0, 0, 0, options);
    return finalizeThreeWayMergeResultWeb(res.hunks, options?.regexAutoResolveRules);
  }

  // Normalize & keep strictly monotonic in-bounds anchors (0-based indices)
  interface ResolvedAnchor {
    bIdx: number;
    lIdx: number;
    rIdx: number;
  }
  const candidates: ResolvedAnchor[] = [];
  for (const a of rawAnchors) {
    if (!a) continue;
    const bVal = a.baseLine != null && a.baseLine >= 1 && a.baseLine <= bl.length ? Math.floor(a.baseLine) - 1 : null;
    const lVal = a.leftLine != null && a.leftLine >= 1 && a.leftLine <= ll.length ? Math.floor(a.leftLine) - 1 : null;
    const rVal = a.rightLine != null && a.rightLine >= 1 && a.rightLine <= rl.length ? Math.floor(a.rightLine) - 1 : null;
    const present = (bVal !== null ? 1 : 0) + (lVal !== null ? 1 : 0) + (rVal !== null ? 1 : 0);
    if (present < 2) continue;
    const clampIdx = (val: number, len: number) => Math.max(0, Math.min(Math.max(0, len - 1), val));
    const bIdx = bVal !== null ? bVal : clampIdx(lVal ?? rVal ?? 0, bl.length);
    const lIdx = lVal !== null ? lVal : clampIdx(bVal ?? rVal ?? 0, ll.length);
    const rIdx = rVal !== null ? rVal : clampIdx(bVal ?? lVal ?? 0, rl.length);
    if (bIdx < bl.length && lIdx < ll.length && rIdx < rl.length) {
      candidates.push({ bIdx, lIdx, rIdx });
    }
  }
  candidates.sort((x, y) => x.bIdx - y.bIdx || x.lIdx - y.lIdx || x.rIdx - y.rIdx);

  const anchors: ResolvedAnchor[] = [];
  for (const c of candidates) {
    const prev = anchors[anchors.length - 1];
    if (!prev || (c.bIdx > prev.bIdx && c.lIdx > prev.lIdx && c.rIdx > prev.rIdx)) {
      anchors.push(c);
    }
  }

  if (anchors.length === 0) {
    const res = mergeThreeWaySliceWeb(ll, bl, rl, 0, 0, 0, options);
    return finalizeThreeWayMergeResultWeb(res.hunks, options?.regexAutoResolveRules);
  }

  const allHunks: MergeHunkWeb[] = [];
  let prevB = 0;
  let prevL = 0;
  let prevR = 0;

  const appendPart = (part: { hunks: MergeHunkWeb[]; conflictCount: number; autoMergedCount: number }) => {
    for (const h of part.hunks) {
      allHunks.push({ ...h, id: allHunks.length });
    }
  };

  for (const anc of anchors) {
    appendPart(
      mergeThreeWaySliceWeb(
        ll.slice(prevL, anc.lIdx),
        bl.slice(prevB, anc.bIdx),
        rl.slice(prevR, anc.rIdx),
        prevL,
        prevB,
        prevR,
        options,
      ),
    );
    const bLine = bl[anc.bIdx];
    const lLine = ll[anc.lIdx];
    const rLine = rl[anc.rIdx];
    const bk = normalizeMergeLineKey(bLine, options);
    const lk = normalizeMergeLineKey(lLine, options);
    const rk = normalizeMergeLineKey(rLine, options);
    if (lk === bk && rk === bk) {
      allHunks.push({
        id: allHunks.length, kind: 'equal', resolution: 'autoMerged',
        baseStart: anc.bIdx + 1, leftStart: anc.lIdx + 1, rightStart: anc.rIdx + 1,
        baseLines: [bLine], leftLines: [lLine], rightLines: [rLine], mergedLines: [bLine],
        wordAutoMerged: false, regexAutoResolved: false,
      });
    } else if (lk !== bk && rk === bk) {
      allHunks.push({
        id: allHunks.length, kind: 'leftChanged', resolution: 'autoMerged',
        baseStart: anc.bIdx + 1, leftStart: anc.lIdx + 1, rightStart: anc.rIdx + 1,
        baseLines: [bLine], leftLines: [lLine], rightLines: [rLine], mergedLines: [lLine],
        wordAutoMerged: false, regexAutoResolved: false,
      });
    } else if (lk === bk && rk !== bk) {
      allHunks.push({
        id: allHunks.length, kind: 'rightChanged', resolution: 'autoMerged',
        baseStart: anc.bIdx + 1, leftStart: anc.lIdx + 1, rightStart: anc.rIdx + 1,
        baseLines: [bLine], leftLines: [lLine], rightLines: [rLine], mergedLines: [rLine],
        wordAutoMerged: false, regexAutoResolved: false,
      });
    } else if (lk === rk) {
      allHunks.push({
        id: allHunks.length, kind: 'bothSame', resolution: 'autoMerged',
        baseStart: anc.bIdx + 1, leftStart: anc.lIdx + 1, rightStart: anc.rIdx + 1,
        baseLines: [bLine], leftLines: [lLine], rightLines: [rLine], mergedLines: [lLine],
        wordAutoMerged: false, regexAutoResolved: false,
      });
    } else {
      const wordMerged = options?.autoResolveWordLevel
        ? tryMergeLineWordLevelWeb(bLine, lLine, rLine)
        : null;
      if (wordMerged !== null) {
        allHunks.push({
          id: allHunks.length, kind: 'bothSame', resolution: 'autoMerged',
          baseStart: anc.bIdx + 1, leftStart: anc.lIdx + 1, rightStart: anc.rIdx + 1,
          baseLines: [bLine], leftLines: [lLine], rightLines: [rLine], mergedLines: [wordMerged],
          wordAutoMerged: true, regexAutoResolved: false,
        });
      } else {
        allHunks.push({
          id: allHunks.length, kind: 'conflict', resolution: 'unresolved',
          baseStart: anc.bIdx + 1, leftStart: anc.lIdx + 1, rightStart: anc.rIdx + 1,
          baseLines: [bLine], leftLines: [lLine], rightLines: [rLine],
          mergedLines: ['<<<<<<< LEFT', lLine, '=======', rLine, '>>>>>>> RIGHT'],
          wordAutoMerged: false, regexAutoResolved: false,
        });
      }
    }
    prevB = anc.bIdx + 1;
    prevL = anc.lIdx + 1;
    prevR = anc.rIdx + 1;
  }

  appendPart(
    mergeThreeWaySliceWeb(
      ll.slice(prevL),
      bl.slice(prevB),
      rl.slice(prevR),
      prevL,
      prevB,
      prevR,
      options,
    ),
  );

  return finalizeThreeWayMergeResultWeb(allHunks, options?.regexAutoResolveRules);
}

export function mergeThreeWayWithAnchorsWeb(
  left: string,
  base: string,
  right: string,
  manualAnchors: ThreeWayAlignmentAnchor[],
  options?: Omit<MergeThreeWayOptionsWeb, 'manualAnchors'>,
): ThreeWayMergeResultWeb {
  return mergeThreeWayWeb(left, base, right, { ...options, manualAnchors });
}

// ---------- Tree-Aware Structured 3-Way Semantic Merge (JSON / YAML / XML / TOML) ----------

export type StructuredFormatWeb = 'auto' | 'json' | 'yaml' | 'xml' | 'toml';

export interface StructuredMergeConflictWeb {
  path: string;
  baseValue: string | null;
  leftValue: string | null;
  rightValue: string | null;
  reason: string;
}

export interface StructuredMergeResultWeb {
  format: string;
  mergedText: string;
  autoMergedPaths: number;
  conflictCount: number;
  conflicts: StructuredMergeConflictWeb[];
  usedStructuredEngine: boolean;
}

type StructValue =
  | null
  | boolean
  | number
  | string
  | StructValue[]
  | StructObject
  | StructConflictNode;

interface StructObject {
  [key: string]: StructValue;
}

interface StructConflictNode {
  readonly __cleardiffStructConflict: true;
  readonly path: string;
  readonly left: StructValue | undefined;
  readonly right: StructValue | undefined;
}

const ABSENT = Symbol('ABSENT');
type MaybeStructValue = StructValue | typeof ABSENT;

function isStructConflict(val: unknown): val is StructConflictNode {
  return (
    typeof val === 'object' &&
    val !== null &&
    '__cleardiffStructConflict' in val &&
    (val as StructConflictNode).__cleardiffStructConflict === true
  );
}

function isPlainStructObject(val: unknown): val is StructObject {
  return typeof val === 'object' && val !== null && !Array.isArray(val) && !isStructConflict(val);
}

function deepStructEqual(a: MaybeStructValue, b: MaybeStructValue): boolean {
  if (a === b) return true;
  if (a === ABSENT || b === ABSENT) return false;
  if (a === null || b === null) return false;
  if (typeof a !== typeof b) return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!deepStructEqual(a[i], b[i])) return false;
    }
    return true;
  }
  if (isPlainStructObject(a) && isPlainStructObject(b)) {
    const ka = Object.keys(a);
    const kb = Object.keys(b);
    if (ka.length !== kb.length) return false;
    for (const k of ka) {
      if (!Object.prototype.hasOwnProperty.call(b, k)) return false;
      if (!deepStructEqual(a[k], b[k])) return false;
    }
    return true;
  }
  return false;
}

function formatConflictScalar(v: MaybeStructValue): string | null {
  if (v === ABSENT) return null;
  if (typeof v === 'string') return v;
  try {
    return JSON.stringify(v);
  } catch {
    return String(v);
  }
}

interface StructMergeCtx {
  autoMergedPaths: number;
  conflicts: StructuredMergeConflictWeb[];
}

function mergeStructValues(
  left: MaybeStructValue,
  base: MaybeStructValue,
  right: MaybeStructValue,
  nodePath: string,
  ctx: StructMergeCtx,
): MaybeStructValue {
  const leftEqBase = deepStructEqual(left, base);
  const rightEqBase = deepStructEqual(right, base);

  if (leftEqBase && rightEqBase) return base;
  if (!leftEqBase && rightEqBase) {
    ctx.autoMergedPaths++;
    return left;
  }
  if (leftEqBase && !rightEqBase) {
    ctx.autoMergedPaths++;
    return right;
  }
  if (deepStructEqual(left, right)) {
    ctx.autoMergedPaths++;
    return left;
  }

  // Both sides changed differently — recurse into plain objects (key-order-independent!)
  if (isPlainStructObject(left) && isPlainStructObject(right)) {
    const baseObj: StructObject = isPlainStructObject(base) ? base : {};
    const orderedKeys: string[] = [];
    const seen = new Set<string>();
    for (const src of [baseObj, left, right]) {
      for (const k of Object.keys(src)) {
        if (!seen.has(k)) {
          seen.add(k);
          orderedKeys.push(k);
        }
      }
    }
    const mergedObj: StructObject = {};
    for (const k of orderedKeys) {
      const bVal: MaybeStructValue = Object.prototype.hasOwnProperty.call(baseObj, k) ? baseObj[k] : ABSENT;
      const lVal: MaybeStructValue = Object.prototype.hasOwnProperty.call(left, k) ? left[k] : ABSENT;
      const rVal: MaybeStructValue = Object.prototype.hasOwnProperty.call(right, k) ? right[k] : ABSENT;
      const childPath = nodePath === '$' ? `$.${k}` : `${nodePath}.${k}`;
      const res = mergeStructValues(lVal, bVal, rVal, childPath, ctx);
      if (res !== ABSENT) {
        Object.defineProperty(mergedObj, k, {
          value: res,
          enumerable: true,
          writable: true,
          configurable: true,
        });
      }
    }
    return mergedObj;
  }

  // Both sides changed arrays — handle clean append-only or element-wise same-length merges
  if (Array.isArray(left) && Array.isArray(right) && Array.isArray(base)) {
    if (left.length === base.length && right.length === base.length) {
      const out: StructValue[] = [];
      for (let i = 0; i < base.length; i++) {
        const res = mergeStructValues(left[i], base[i], right[i], `${nodePath}[${i}]`, ctx);
        if (res !== ABSENT) out.push(res);
      }
      return out;
    }
    const leftPrefixMatches =
      left.length >= base.length && base.every((item, idx) => deepStructEqual(left[idx], item));
    const rightPrefixMatches =
      right.length >= base.length && base.every((item, idx) => deepStructEqual(right[idx], item));
    if (leftPrefixMatches && rightPrefixMatches) {
      ctx.autoMergedPaths++;
      const out = [...base, ...left.slice(base.length)];
      for (const rItem of right.slice(base.length)) {
        if (!out.some((existing) => deepStructEqual(existing, rItem))) {
          out.push(rItem);
        }
      }
      return out;
    }
  }

  // True conflict
  const reason =
    left === ABSENT
      ? '左侧删除而右侧修改 / Deleted on left, modified on right'
      : right === ABSENT
        ? '右侧删除而左侧修改 / Deleted on right, modified on left'
        : '两侧对同一字段进行了不同修改 / Divergent concurrent edits on same path';
  ctx.conflicts.push({
    path: nodePath,
    baseValue: formatConflictScalar(base),
    leftValue: formatConflictScalar(left),
    rightValue: formatConflictScalar(right),
    reason,
  });
  return {
    __cleardiffStructConflict: true,
    path: nodePath,
    left: left === ABSENT ? undefined : left,
    right: right === ABSENT ? undefined : right,
  };
}

// --- JSON Serializer (supporting inline conflict blocks) ---

function serializeJsonStruct(val: StructValue, indentLevel = 0): string {
  const pad = '  '.repeat(indentLevel);
  const childPad = '  '.repeat(indentLevel + 1);
  if (isStructConflict(val)) {
    const lStr = val.left === undefined ? '<deleted>' : serializeJsonStruct(val.left, indentLevel);
    const rStr = val.right === undefined ? '<deleted>' : serializeJsonStruct(val.right, indentLevel);
    return `<<<<<<< LEFT\n${pad}${lStr}\n=======\n${pad}${rStr}\n>>>>>>> RIGHT`;
  }
  if (val === null || typeof val !== 'object') {
    return JSON.stringify(val);
  }
  if (Array.isArray(val)) {
    if (val.length === 0) return '[]';
    const items = val.map((item) => `${childPad}${serializeJsonStruct(item, indentLevel + 1)}`);
    return `[\n${items.join(',\n')}\n${pad}]`;
  }
  const keys = Object.keys(val);
  if (keys.length === 0) return '{}';
  const lines: string[] = [];
  for (let i = 0; i < keys.length; i++) {
    const k = keys[i];
    const v = val[k];
    const comma = i + 1 < keys.length ? ',' : '';
    if (isStructConflict(v)) {
      const lPart = v.left === undefined ? '' : `${childPad}${JSON.stringify(k)}: ${serializeJsonStruct(v.left, indentLevel + 1)}${comma}`;
      const rPart = v.right === undefined ? '' : `${childPad}${JSON.stringify(k)}: ${serializeJsonStruct(v.right, indentLevel + 1)}${comma}`;
      const block = [
        '<<<<<<< LEFT',
        ...(lPart ? [lPart] : []),
        '=======',
        ...(rPart ? [rPart] : []),
        '>>>>>>> RIGHT',
      ].join('\n');
      lines.push(block);
    } else {
      lines.push(`${childPad}${JSON.stringify(k)}: ${serializeJsonStruct(v, indentLevel + 1)}${comma}`);
    }
  }
  return `{\n${lines.join('\n')}\n${pad}}`;
}

// --- Pure-TS YAML Parser & Serializer ---

function stripInlineComment(raw: string): string {
  let inSingle = false;
  let inDouble = false;
  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i];
    if (ch === '\\' && inDouble) {
      i++;
      continue;
    }
    if (ch === "'" && !inDouble) inSingle = !inSingle;
    else if (ch === '"' && !inSingle) inDouble = !inDouble;
    else if (ch === '#' && !inSingle && !inDouble && (i === 0 || /\s/.test(raw[i - 1]))) {
      return raw.slice(0, i).trimEnd();
    }
  }
  return raw.trimEnd();
}

function splitTopLevelDelim(raw: string, delim: string): string[] {
  const parts: string[] = [];
  let cur = '';
  let depthSquare = 0;
  let depthCurly = 0;
  let inSingle = false;
  let inDouble = false;
  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i];
    if (ch === '\\' && inDouble) {
      cur += ch + (raw[i + 1] ?? '');
      i++;
      continue;
    }
    if (ch === "'" && !inDouble) inSingle = !inSingle;
    else if (ch === '"' && !inSingle) inDouble = !inDouble;
    else if (!inSingle && !inDouble) {
      if (ch === '[') depthSquare++;
      else if (ch === ']') depthSquare--;
      else if (ch === '{') depthCurly++;
      else if (ch === '}') depthCurly--;
      else if (ch === delim && depthSquare === 0 && depthCurly === 0) {
        parts.push(cur);
        cur = '';
        continue;
      }
    }
    cur += ch;
  }
  if (inSingle || inDouble || depthSquare !== 0 || depthCurly !== 0) {
    throw new Error('Unbalanced quotes or brackets');
  }
  parts.push(cur);
  return parts;
}

function findYamlColonIndex(line: string): number {
  let inSingle = false;
  let inDouble = false;
  let depth = 0;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (ch === '\\' && inDouble) {
      i++;
      continue;
    }
    if (ch === "'" && !inDouble) inSingle = !inSingle;
    else if (ch === '"' && !inSingle) inDouble = !inDouble;
    else if (!inSingle && !inDouble) {
      if (ch === '[' || ch === '{') depth++;
      else if (ch === ']' || ch === '}') depth = Math.max(0, depth - 1);
      else if (ch === ':' && depth === 0 && (i + 1 === line.length || /\s/.test(line[i + 1]))) {
        return i;
      }
    }
  }
  return -1;
}

function parseYamlScalar(raw: string): StructValue {
  const s = stripInlineComment(raw).trim();
  if (!s || s === 'null' || s === '~') return null;
  if (s === 'true') return true;
  if (s === 'false') return false;
  if (s.startsWith('"')) {
    if (!s.endsWith('"') || s.length < 2) throw new Error('Unclosed YAML double quote');
    return JSON.parse(s) as string;
  }
  if (s.startsWith("'")) {
    if (!s.endsWith("'") || s.length < 2) throw new Error('Unclosed YAML single quote');
    return s.slice(1, -1).replace(/''/g, "'");
  }
  if (s.startsWith('[')) {
    if (!s.endsWith(']')) throw new Error('Unclosed YAML flow sequence');
    const inner = s.slice(1, -1).trim();
    if (!inner) return [];
    return splitTopLevelDelim(inner, ',').map((p) => parseYamlScalar(p));
  }
  if (s.startsWith('{')) {
    if (!s.endsWith('}')) throw new Error('Unclosed YAML flow mapping');
    const inner = s.slice(1, -1).trim();
    const obj: StructObject = {};
    if (!inner) return obj;
    for (const part of splitTopLevelDelim(inner, ',')) {
      const ci = findYamlColonIndex(part);
      if (ci < 0) throw new Error('Invalid YAML flow mapping entry');
      const k = String(parseYamlKey(part.slice(0, ci)));
      Object.defineProperty(obj, k, {
        value: parseYamlScalar(part.slice(ci + 1)),
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    return obj;
  }
  if (/^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?$/.test(s)) {
    const n = Number(s);
    if (Number.isFinite(n)) return n;
  }
  return s;
}

function parseYamlKey(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) throw new Error('Empty YAML key');
  if (trimmed.startsWith('"')) {
    if (!trimmed.endsWith('"') || trimmed.length < 2) throw new Error('Unclosed YAML key quote');
    return JSON.parse(trimmed) as string;
  }
  if (trimmed.startsWith("'")) {
    if (!trimmed.endsWith("'") || trimmed.length < 2) throw new Error('Unclosed YAML key quote');
    return trimmed.slice(1, -1).replace(/''/g, "'");
  }
  return trimmed;
}

interface YamlLine {
  indent: number;
  text: string;
}

function parseYamlWeb(input: string): StructValue {
  const rawLines = input.replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n');
  const lines: YamlLine[] = [];
  for (const raw of rawLines) {
    if (!raw.trim() || raw.trim().startsWith('#')) continue;
    if (raw.trim() === '---' || raw.trim() === '...') continue;
    if (/^\t/.test(raw)) throw new Error('YAML indentation must not use tabs');
    let indent = 0;
    while (indent < raw.length && raw[indent] === ' ') indent++;
    const content = stripInlineComment(raw.slice(indent)).trim();
    if (!content) continue;
    lines.push({ indent, text: content });
  }
  if (lines.length === 0) return {};

  const parseBlock = (idxObj: { idx: number }, minIndent: number): StructValue => {
    if (idxObj.idx >= lines.length) return null;
    const first = lines[idxObj.idx];
    if (first.indent < minIndent) return null;
    const blockIndent = first.indent;

    // Sequence block
    if (first.text === '-' || first.text.startsWith('- ')) {
      const arr: StructValue[] = [];
      while (idxObj.idx < lines.length && lines[idxObj.idx].indent === blockIndent) {
        const cur = lines[idxObj.idx];
        if (cur.text !== '-' && !cur.text.startsWith('- ')) break;
        const rest = cur.text === '-' ? '' : cur.text.slice(2).trim();
        idxObj.idx++;
        if (!rest) {
          if (idxObj.idx < lines.length && lines[idxObj.idx].indent > blockIndent) {
            arr.push(parseBlock(idxObj, blockIndent + 1));
          } else {
            arr.push(null);
          }
        } else {
          const ci = findYamlColonIndex(rest);
          if (ci >= 0) {
            // Inline mapping item inside sequence (e.g. `- name: foo`)
            const itemObj: StructObject = {};
            const k = parseYamlKey(rest.slice(0, ci));
            const valPart = rest.slice(ci + 1).trim();
            if (valPart) {
              Object.defineProperty(itemObj, k, {
                value: parseYamlScalar(valPart),
                enumerable: true,
                writable: true,
                configurable: true,
              });
            } else if (idxObj.idx < lines.length && lines[idxObj.idx].indent > blockIndent + 2) {
              Object.defineProperty(itemObj, k, {
                value: parseBlock(idxObj, blockIndent + 3),
                enumerable: true,
                writable: true,
                configurable: true,
              });
            } else {
              Object.defineProperty(itemObj, k, {
                value: null,
                enumerable: true,
                writable: true,
                configurable: true,
              });
            }
            // Subsequent keys indented at >= blockIndent + 2 belong to this same sequence object
            if (idxObj.idx < lines.length && lines[idxObj.idx].indent > blockIndent) {
              const subIndent = lines[idxObj.idx].indent;
              while (idxObj.idx < lines.length && lines[idxObj.idx].indent === subIndent) {
                const subLine = lines[idxObj.idx];
                const subColon = findYamlColonIndex(subLine.text);
                if (subColon < 0) break;
                const sk = parseYamlKey(subLine.text.slice(0, subColon));
                const sv = subLine.text.slice(subColon + 1).trim();
                idxObj.idx++;
                const parsedSubVal = sv
                  ? parseYamlScalar(sv)
                  : idxObj.idx < lines.length && lines[idxObj.idx].indent > subIndent
                    ? parseBlock(idxObj, subIndent + 1)
                    : null;
                Object.defineProperty(itemObj, sk, {
                  value: parsedSubVal,
                  enumerable: true,
                  writable: true,
                  configurable: true,
                });
              }
            }
            arr.push(itemObj);
          } else {
            arr.push(parseYamlScalar(rest));
          }
        }
      }
      return arr;
    }

    // Mapping block
    const obj: StructObject = {};
    while (idxObj.idx < lines.length && lines[idxObj.idx].indent === blockIndent) {
      const cur = lines[idxObj.idx];
      const ci = findYamlColonIndex(cur.text);
      if (ci < 0) {
        throw new Error(`Invalid YAML mapping line: ${cur.text}`);
      }
      const k = parseYamlKey(cur.text.slice(0, ci));
      const valStr = cur.text.slice(ci + 1).trim();
      idxObj.idx++;
      let parsedVal: StructValue;
      if (valStr) {
        parsedVal = parseYamlScalar(valStr);
      } else if (idxObj.idx < lines.length && lines[idxObj.idx].indent > blockIndent) {
        parsedVal = parseBlock(idxObj, blockIndent + 1);
      } else {
        parsedVal = null;
      }
      Object.defineProperty(obj, k, {
        value: parsedVal,
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    return obj;
  };

  const cursor = { idx: 0 };
  const result = parseBlock(cursor, 0);
  if (cursor.idx < lines.length) {
    throw new Error('Unexpected trailing YAML lines');
  }
  return result;
}

function formatYamlKey(k: string): string {
  return /^[A-Za-z0-9_.-]+$/.test(k) ? k : JSON.stringify(k);
}

function formatYamlScalar(v: null | boolean | number | string): string {
  if (v === null) return 'null';
  if (typeof v === 'boolean' || typeof v === 'number') return String(v);
  if (
    v === '' ||
    /^(?:true|false|null|~|-?\d+(?:\.\d+)?)$/i.test(v) ||
    /[:#[\]{},&*?|>!%@`'"\n\r\t]/.test(v) ||
    /^\s|\s$/.test(v)
  ) {
    return JSON.stringify(v);
  }
  return v;
}

function serializeYamlEntry(key: string, val: StructValue, indent: number): string {
  const pad = '  '.repeat(indent);
  const fk = formatYamlKey(key);
  if (isStructConflict(val)) {
    const lBlock = val.left === undefined ? '' : serializeYamlEntry(key, val.left, indent);
    const rBlock = val.right === undefined ? '' : serializeYamlEntry(key, val.right, indent);
    return [
      '<<<<<<< LEFT',
      ...(lBlock ? [lBlock] : []),
      '=======',
      ...(rBlock ? [rBlock] : []),
      '>>>>>>> RIGHT',
    ].join('\n');
  }
  if (val === null || typeof val !== 'object') {
    return `${pad}${fk}: ${formatYamlScalar(val)}`;
  }
  if (Array.isArray(val)) {
    if (val.length === 0) return `${pad}${fk}: []`;
    return `${pad}${fk}:\n${serializeYamlStruct(val, indent + 1)}`;
  }
  const childKeys = Object.keys(val);
  if (childKeys.length === 0) return `${pad}${fk}: {}`;
  return `${pad}${fk}:\n${serializeYamlStruct(val, indent + 1)}`;
}

function serializeYamlStruct(val: StructValue, indent = 0): string {
  const pad = '  '.repeat(indent);
  if (isStructConflict(val)) {
    const lStr = val.left === undefined ? '' : serializeYamlStruct(val.left, indent);
    const rStr = val.right === undefined ? '' : serializeYamlStruct(val.right, indent);
    return ['<<<<<<< LEFT', ...(lStr ? [lStr] : []), '=======', ...(rStr ? [rStr] : []), '>>>>>>> RIGHT'].join('\n');
  }
  if (val === null || typeof val !== 'object') {
    return `${pad}${formatYamlScalar(val)}`;
  }
  if (Array.isArray(val)) {
    if (val.length === 0) return `${pad}[]`;
    return val
      .map((item) => {
        if (isStructConflict(item)) {
          return serializeYamlStruct(item, indent);
        }
        if (item === null || typeof item !== 'object') {
          return `${pad}- ${formatYamlScalar(item)}`;
        }
        const sub = serializeYamlStruct(item, indent + 1);
        return `${pad}-\n${sub}`;
      })
      .join('\n');
  }
  return Object.keys(val)
    .map((k) => serializeYamlEntry(k, val[k], indent))
    .join('\n');
}

// --- Pure-TS TOML Parser & Serializer ---

function parseTomlValue(raw: string): StructValue {
  const s = stripInlineComment(raw).trim();
  if (!s) throw new Error('Empty TOML value');
  if (s === 'true') return true;
  if (s === 'false') return false;
  if (s.startsWith('"')) {
    if (!s.endsWith('"') || s.length < 2) throw new Error('Unclosed TOML string');
    return JSON.parse(s) as string;
  }
  if (s.startsWith("'")) {
    if (!s.endsWith("'") || s.length < 2) throw new Error('Unclosed TOML literal string');
    return s.slice(1, -1);
  }
  if (s.startsWith('[')) {
    if (!s.endsWith(']')) throw new Error('Unclosed TOML array');
    const inner = s.slice(1, -1).trim();
    if (!inner) return [];
    const parts = splitTopLevelDelim(inner, ',').filter((p) => p.trim().length > 0);
    return parts.map((p) => parseTomlValue(p));
  }
  if (s.startsWith('{')) {
    if (!s.endsWith('}')) throw new Error('Unclosed TOML inline table');
    const inner = s.slice(1, -1).trim();
    const obj: StructObject = {};
    if (!inner) return obj;
    for (const part of splitTopLevelDelim(inner, ',')) {
      const trimmed = part.trim();
      if (!trimmed) continue;
      const eq = trimmed.indexOf('=');
      if (eq < 0) throw new Error('Invalid TOML inline table entry');
      const k = parseTomlKeySegments(trimmed.slice(0, eq));
      setNestedObjectPath(obj, k, parseTomlValue(trimmed.slice(eq + 1)));
    }
    return obj;
  }
  const cleanedNum = s.replace(/_/g, '');
  if (/^[+-]?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?$/.test(cleanedNum)) {
    const n = Number(cleanedNum);
    if (Number.isFinite(n)) return n;
  }
  throw new Error(`Invalid TOML value: ${s}`);
}

function parseTomlKeySegments(raw: string): string[] {
  const parts = splitTopLevelDelim(raw.trim(), '.');
  const out: string[] = [];
  for (const p of parts) {
    const t = p.trim();
    if (!t) throw new Error('Empty TOML key segment');
    if (t.startsWith('"')) {
      if (!t.endsWith('"') || t.length < 2) throw new Error('Unclosed quoted TOML key');
      out.push(JSON.parse(t) as string);
    } else if (t.startsWith("'")) {
      if (!t.endsWith("'") || t.length < 2) throw new Error('Unclosed literal TOML key');
      out.push(t.slice(1, -1));
    } else if (/^[A-Za-z0-9_-]+$/.test(t)) {
      out.push(t);
    } else {
      throw new Error(`Invalid bare TOML key: ${t}`);
    }
  }
  return out;
}

function setNestedObjectPath(target: StructObject, segs: string[], value: StructValue): void {
  let cur: StructObject = target;
  for (let i = 0; i < segs.length - 1; i++) {
    const k = segs[i];
    const existing = cur[k];
    if (isPlainStructObject(existing)) {
      cur = existing;
    } else if (Array.isArray(existing) && existing.length > 0 && isPlainStructObject(existing[existing.length - 1])) {
      cur = existing[existing.length - 1] as StructObject;
    } else {
      const next: StructObject = {};
      Object.defineProperty(cur, k, {
        value: next,
        enumerable: true,
        writable: true,
        configurable: true,
      });
      cur = next;
    }
  }
  const leaf = segs[segs.length - 1];
  Object.defineProperty(cur, leaf, {
    value,
    enumerable: true,
    writable: true,
    configurable: true,
  });
}

function parseTomlWeb(input: string): StructObject {
  const root: StructObject = {};
  let current: StructObject = root;
  const rawLines = input.replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n');

  let i = 0;
  while (i < rawLines.length) {
    const line = stripInlineComment(rawLines[i]).trim();
    i++;
    if (!line) continue;

    // [[array_of_tables]]
    if (line.startsWith('[[')) {
      if (!line.endsWith(']]')) throw new Error(`Invalid TOML array table header: ${line}`);
      const segs = parseTomlKeySegments(line.slice(2, -2));
      let parent: StructObject = root;
      for (let s = 0; s < segs.length - 1; s++) {
        const seg = segs[s];
        const existing = parent[seg];
        if (isPlainStructObject(existing)) {
          parent = existing;
        } else if (Array.isArray(existing) && existing.length > 0 && isPlainStructObject(existing[existing.length - 1])) {
          parent = existing[existing.length - 1] as StructObject;
        } else {
          const next: StructObject = {};
          Object.defineProperty(parent, seg, { value: next, enumerable: true, writable: true, configurable: true });
          parent = next;
        }
      }
      const leaf = segs[segs.length - 1];
      let arr = parent[leaf];
      if (!Array.isArray(arr)) {
        arr = [];
        Object.defineProperty(parent, leaf, { value: arr, enumerable: true, writable: true, configurable: true });
      }
      const item: StructObject = {};
      arr.push(item);
      current = item;
      continue;
    }

    // [section]
    if (line.startsWith('[')) {
      if (!line.endsWith(']')) throw new Error(`Invalid TOML table header: ${line}`);
      const segs = parseTomlKeySegments(line.slice(1, -1));
      let cur: StructObject = root;
      for (const seg of segs) {
        const existing = cur[seg];
        if (isPlainStructObject(existing)) {
          cur = existing;
        } else if (Array.isArray(existing) && existing.length > 0 && isPlainStructObject(existing[existing.length - 1])) {
          cur = existing[existing.length - 1] as StructObject;
        } else {
          const next: StructObject = {};
          Object.defineProperty(cur, seg, { value: next, enumerable: true, writable: true, configurable: true });
          cur = next;
        }
      }
      current = cur;
      continue;
    }

    // key = value (with multiline array continuation support)
    const eqIdx = line.indexOf('=');
    if (eqIdx < 0) {
      throw new Error(`Invalid TOML statement (missing '='): ${line}`);
    }
    const keySegs = parseTomlKeySegments(line.slice(0, eqIdx));
    let valPart = line.slice(eqIdx + 1).trim();
    while (valPart.startsWith('[') && !valPart.endsWith(']') && i < rawLines.length) {
      const cont = stripInlineComment(rawLines[i]).trim();
      i++;
      if (cont) valPart += ` ${cont}`;
    }
    setNestedObjectPath(current, keySegs, parseTomlValue(valPart));
  }
  return root;
}

function formatTomlKey(k: string): string {
  return /^[A-Za-z0-9_-]+$/.test(k) ? k : JSON.stringify(k);
}

function formatTomlValue(val: StructValue): string {
  if (val === null) return '""';
  if (typeof val === 'boolean' || typeof val === 'number') return String(val);
  if (typeof val === 'string') return JSON.stringify(val);
  if (Array.isArray(val)) {
    return `[${val.map((v) => formatTomlValue(v)).join(', ')}]`;
  }
  if (isPlainStructObject(val)) {
    const entries = Object.keys(val).map((k) => `${formatTomlKey(k)} = ${formatTomlValue(val[k])}`);
    return `{ ${entries.join(', ')} }`;
  }
  return '""';
}

function serializeTomlTable(obj: StructObject, prefix: string[]): string[] {
  const scalarLines: string[] = [];
  const subSectionBlocks: string[][] = [];

  for (const k of Object.keys(obj)) {
    const v = obj[k];
    const fk = formatTomlKey(k);
    if (isStructConflict(v)) {
      const lLine = v.left === undefined ? '' : `${fk} = ${formatTomlValue(v.left)}`;
      const rLine = v.right === undefined ? '' : `${fk} = ${formatTomlValue(v.right)}`;
      scalarLines.push(
        ['<<<<<<< LEFT', ...(lLine ? [lLine] : []), '=======', ...(rLine ? [rLine] : []), '>>>>>>> RIGHT'].join('\n'),
      );
    } else if (isPlainStructObject(v)) {
      const nextPrefix = [...prefix, fk];
      const header = `[${nextPrefix.join('.')}]`;
      const body = serializeTomlTable(v, nextPrefix);
      subSectionBlocks.push([header, ...body]);
    } else if (Array.isArray(v) && v.length > 0 && v.every((el) => isPlainStructObject(el))) {
      const nextPrefix = [...prefix, fk];
      const header = `[[${nextPrefix.join('.')}]]`;
      for (const el of v) {
        subSectionBlocks.push([header, ...serializeTomlTable(el as StructObject, nextPrefix)]);
      }
    } else {
      scalarLines.push(`${fk} = ${formatTomlValue(v)}`);
    }
  }

  const out: string[] = [...scalarLines];
  for (const blk of subSectionBlocks) {
    if (out.length > 0) out.push('');
    out.push(...blk);
  }
  return out;
}

// --- Pure-TS XML Tree Parser, 3-Way Structural Merger & Serializer ---

interface XmlElementNode {
  tag: string;
  attrs: Record<string, string>;
  text: string;
  children: Array<XmlElementNode | XmlConflictNode>;
}

interface XmlConflictNode {
  readonly __cleardiffXmlConflict: true;
  readonly left: XmlElementNode | null;
  readonly right: XmlElementNode | null;
}

function isXmlConflict(n: XmlElementNode | XmlConflictNode): n is XmlConflictNode {
  return '__cleardiffXmlConflict' in n && n.__cleardiffXmlConflict === true;
}

function unescapeXmlText(s: string): string {
  return s
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&amp;/g, '&');
}

function escapeXmlText(s: string): string {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}

function escapeXmlAttr(s: string): string {
  return escapeXmlText(s).replace(/"/g, '&quot;');
}

function parseXmlWeb(input: string): { prolog: string; root: XmlElementNode } {
  const src = input.trim();
  if (!src.startsWith('<')) throw new Error('XML must start with <');
  let pos = 0;
  let prolog = '';

  const skipWsAndComments = () => {
    while (pos < src.length) {
      while (pos < src.length && /\s/.test(src[pos])) pos++;
      if (src.startsWith('<!--', pos)) {
        const end = src.indexOf('-->', pos + 4);
        if (end < 0) throw new Error('Unclosed XML comment');
        pos = end + 3;
      } else if (src.startsWith('<?', pos)) {
        const end = src.indexOf('?>', pos + 2);
        if (end < 0) throw new Error('Unclosed XML processing instruction');
        if (!prolog && src.slice(pos, end + 2).toLowerCase().startsWith('<?xml')) {
          prolog = src.slice(pos, end + 2);
        }
        pos = end + 2;
      } else {
        break;
      }
    }
  };

  const parseElement = (): XmlElementNode => {
    skipWsAndComments();
    if (src[pos] !== '<' || src[pos + 1] === '/') {
      throw new Error('Expected XML opening tag');
    }
    pos++;
    const tagStart = pos;
    while (pos < src.length && !/[\s/>]/.test(src[pos])) pos++;
    const tag = src.slice(tagStart, pos);
    if (!tag || !/^[A-Za-z_][A-Za-z0-9_.:-]*$/.test(tag)) {
      throw new Error(`Invalid XML tag name: ${tag}`);
    }

    const attrs: Record<string, string> = {};
    while (pos < src.length) {
      while (pos < src.length && /\s/.test(src[pos])) pos++;
      if (src.startsWith('/>', pos)) {
        pos += 2;
        return { tag, attrs, text: '', children: [] };
      }
      if (src[pos] === '>') {
        pos++;
        break;
      }
      const attrStart = pos;
      while (pos < src.length && !/[\s=/>]/.test(src[pos])) pos++;
      const attrName = src.slice(attrStart, pos);
      if (!attrName) throw new Error(`Invalid XML attribute in <${tag}>`);
      while (pos < src.length && /\s/.test(src[pos])) pos++;
      if (src[pos] !== '=') throw new Error(`Missing '=' for XML attribute ${attrName}`);
      pos++;
      while (pos < src.length && /\s/.test(src[pos])) pos++;
      const quote = src[pos];
      if (quote !== '"' && quote !== "'") throw new Error(`Unquoted XML attribute ${attrName}`);
      pos++;
      const valStart = pos;
      const valEnd = src.indexOf(quote, pos);
      if (valEnd < 0) throw new Error(`Unclosed XML attribute ${attrName}`);
      const attrVal = unescapeXmlText(src.slice(valStart, valEnd));
      pos = valEnd + 1;
      Object.defineProperty(attrs, attrName, {
        value: attrVal,
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }

    const children: XmlElementNode[] = [];
    let textAcc = '';
    while (pos < src.length) {
      if (src.startsWith('</', pos)) {
        pos += 2;
        const closeStart = pos;
        while (pos < src.length && src[pos] !== '>') pos++;
        if (pos >= src.length) throw new Error(`Unclosed closing tag for <${tag}>`);
        const closeTag = src.slice(closeStart, pos).trim();
        pos++;
        if (closeTag !== tag) {
          throw new Error(`Mismatched XML closing tag </${closeTag}> for <${tag}>`);
        }
        return { tag, attrs, text: textAcc.trim(), children };
      }
      if (src.startsWith('<!--', pos)) {
        const end = src.indexOf('-->', pos + 4);
        if (end < 0) throw new Error('Unclosed XML comment');
        pos = end + 3;
      } else if (src.startsWith('<![CDATA[', pos)) {
        const end = src.indexOf(']]>', pos + 9);
        if (end < 0) throw new Error('Unclosed XML CDATA');
        textAcc += src.slice(pos + 9, end);
        pos = end + 3;
      } else if (src[pos] === '<') {
        children.push(parseElement());
      } else {
        const nextLt = src.indexOf('<', pos);
        if (nextLt < 0) throw new Error(`Unclosed XML element <${tag}>`);
        textAcc += unescapeXmlText(src.slice(pos, nextLt));
        pos = nextLt;
      }
    }
    throw new Error(`Unclosed XML element <${tag}>`);
  };

  const root = parseElement();
  skipWsAndComments();
  if (pos < src.length) throw new Error('Unexpected trailing XML content');
  return { prolog, root };
}

function xmlNodesEqual(a: XmlElementNode | null, b: XmlElementNode | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  if (a.tag !== b.tag || a.text !== b.text) return false;
  const ka = Object.keys(a.attrs);
  const kb = Object.keys(b.attrs);
  if (ka.length !== kb.length) return false;
  for (const k of ka) {
    if (a.attrs[k] !== b.attrs[k]) return false;
  }
  if (a.children.length !== b.children.length) return false;
  for (let i = 0; i < a.children.length; i++) {
    const ca = a.children[i];
    const cb = b.children[i];
    if (isXmlConflict(ca) || isXmlConflict(cb)) return false;
    if (!xmlNodesEqual(ca, cb)) return false;
  }
  return true;
}

function keyXmlChildren(children: Array<XmlElementNode | XmlConflictNode>): {
  keys: string[];
  map: Map<string, XmlElementNode>;
} {
  const elems = children.filter((c): c is XmlElementNode => !isXmlConflict(c));
  const tagCounts = new Map<string, number>();
  for (const el of elems) {
    tagCounts.set(el.tag, (tagCounts.get(el.tag) ?? 0) + 1);
  }
  const tagSeq = new Map<string, number>();
  const keys: string[] = [];
  const map = new Map<string, XmlElementNode>();
  for (const el of elems) {
    const idVal = el.attrs.id ?? el.attrs.name ?? el.attrs.key;
    let key: string;
    if (idVal !== undefined && idVal !== '') {
      key = `${el.tag}[@${el.attrs.id !== undefined ? 'id' : el.attrs.name !== undefined ? 'name' : 'key'}=${JSON.stringify(idVal)}]`;
    } else if ((tagCounts.get(el.tag) ?? 0) === 1) {
      key = el.tag;
    } else {
      const idx = tagSeq.get(el.tag) ?? 0;
      tagSeq.set(el.tag, idx + 1);
      key = `${el.tag}[${idx}]`;
    }
    if (!map.has(key)) {
      keys.push(key);
      map.set(key, el);
    } else {
      const uniq = `${key}#${keys.length}`;
      keys.push(uniq);
      map.set(uniq, el);
    }
  }
  return { keys, map };
}

function serializeXmlNode(node: XmlElementNode | XmlConflictNode, indent = 0): string {
  const pad = '  '.repeat(indent);
  if (isXmlConflict(node)) {
    const lXml = node.left ? serializeXmlNode(node.left, indent) : '';
    const rXml = node.right ? serializeXmlNode(node.right, indent) : '';
    return ['<<<<<<< LEFT', ...(lXml ? [lXml] : []), '=======', ...(rXml ? [rXml] : []), '>>>>>>> RIGHT'].join('\n');
  }
  const attrStr = Object.keys(node.attrs)
    .map((k) => ` ${k}="${escapeXmlAttr(node.attrs[k])}"`)
    .join('');
  if (node.children.length === 0 && !node.text) {
    return `${pad}<${node.tag}${attrStr}/>`;
  }
  if (node.children.length === 0) {
    return `${pad}<${node.tag}${attrStr}>${escapeXmlText(node.text)}</${node.tag}>`;
  }
  const inner = node.children.map((ch) => serializeXmlNode(ch, indent + 1)).join('\n');
  const textLine = node.text ? `\n${'  '.repeat(indent + 1)}${escapeXmlText(node.text)}` : '';
  return `${pad}<${node.tag}${attrStr}>${textLine}\n${inner}\n${pad}</${node.tag}>`;
}

function mergeXmlElements(
  left: XmlElementNode | null,
  base: XmlElementNode | null,
  right: XmlElementNode | null,
  nodePath: string,
  ctx: StructMergeCtx,
): XmlElementNode | XmlConflictNode | null {
  const lEqB = xmlNodesEqual(left, base);
  const rEqB = xmlNodesEqual(right, base);
  if (lEqB && rEqB) return base;
  if (!lEqB && rEqB) {
    ctx.autoMergedPaths++;
    return left;
  }
  if (lEqB && !rEqB) {
    ctx.autoMergedPaths++;
    return right;
  }
  if (xmlNodesEqual(left, right)) {
    ctx.autoMergedPaths++;
    return left;
  }

  if (left && right && left.tag === right.tag) {
    const baseAttrs = base?.attrs ?? {};
    const attrKeys: string[] = [];
    const seenAttr = new Set<string>();
    for (const src of [baseAttrs, left.attrs, right.attrs]) {
      for (const k of Object.keys(src)) {
        if (!seenAttr.has(k)) {
          seenAttr.add(k);
          attrKeys.push(k);
        }
      }
    }
    const mergedAttrs: Record<string, string> = {};
    let hasAttrConflict = false;
    for (const k of attrKeys) {
      const bv = Object.prototype.hasOwnProperty.call(baseAttrs, k) ? baseAttrs[k] : undefined;
      const lv = Object.prototype.hasOwnProperty.call(left.attrs, k) ? left.attrs[k] : undefined;
      const rv = Object.prototype.hasOwnProperty.call(right.attrs, k) ? right.attrs[k] : undefined;
      if (lv === bv && rv === bv) {
        if (bv !== undefined) mergedAttrs[k] = bv;
      } else if (lv !== bv && rv === bv) {
        ctx.autoMergedPaths++;
        if (lv !== undefined) mergedAttrs[k] = lv;
      } else if (lv === bv && rv !== bv) {
        ctx.autoMergedPaths++;
        if (rv !== undefined) mergedAttrs[k] = rv;
      } else if (lv === rv) {
        ctx.autoMergedPaths++;
        if (lv !== undefined) mergedAttrs[k] = lv;
      } else {
        hasAttrConflict = true;
        ctx.conflicts.push({
          path: `${nodePath}/@${k}`,
          baseValue: bv ?? null,
          leftValue: lv ?? null,
          rightValue: rv ?? null,
          reason: '两侧对同一 XML 属性进行了不同修改 / Divergent edits on same XML attribute',
        });
      }
    }
    if (hasAttrConflict) {
      return { __cleardiffXmlConflict: true, left, right };
    }

    // Merge text content
    const bt = base?.text ?? '';
    let mergedText = bt;
    if (left.text === bt && right.text === bt) {
      mergedText = bt;
    } else if (left.text !== bt && right.text === bt) {
      ctx.autoMergedPaths++;
      mergedText = left.text;
    } else if (left.text === bt && right.text !== bt) {
      ctx.autoMergedPaths++;
      mergedText = right.text;
    } else if (left.text === right.text) {
      ctx.autoMergedPaths++;
      mergedText = left.text;
    } else {
      ctx.conflicts.push({
        path: `${nodePath}/text()`,
        baseValue: bt,
        leftValue: left.text,
        rightValue: right.text,
        reason: '两侧对同一 XML 节点文本进行了不同修改 / Divergent edits on XML element text',
      });
      return { __cleardiffXmlConflict: true, left, right };
    }

    // Merge child elements key-order-independently
    const bk = keyXmlChildren(base?.children ?? []);
    const lk = keyXmlChildren(left.children);
    const rk = keyXmlChildren(right.children);
    const orderedChildKeys: string[] = [];
    const seenKeys = new Set<string>();
    for (const list of [bk.keys, lk.keys, rk.keys]) {
      for (const k of list) {
        if (!seenKeys.has(k)) {
          seenKeys.add(k);
          orderedChildKeys.push(k);
        }
      }
    }
    const mergedChildren: Array<XmlElementNode | XmlConflictNode> = [];
    for (const ck of orderedChildKeys) {
      const res = mergeXmlElements(
        lk.map.get(ck) ?? null,
        bk.map.get(ck) ?? null,
        rk.map.get(ck) ?? null,
        `${nodePath}/${ck}`,
        ctx,
      );
      if (res) mergedChildren.push(res);
    }

    return { tag: left.tag, attrs: mergedAttrs, text: mergedText, children: mergedChildren };
  }

  ctx.conflicts.push({
    path: nodePath,
    baseValue: base ? serializeXmlNode(base) : null,
    leftValue: left ? serializeXmlNode(left) : null,
    rightValue: right ? serializeXmlNode(right) : null,
    reason: '两侧对同一 XML 节点进行了不兼容修改 / Incompatible concurrent edits on XML element',
  });
  return { __cleardiffXmlConflict: true, left, right };
}

function detectStructuredFormatWeb(
  format: StructuredFormatWeb,
  fileHint: string | null | undefined,
  base: string,
  left: string,
  right: string,
): 'json' | 'yaml' | 'xml' | 'toml' | null {
  if (format !== 'auto') return format;
  const hint = (fileHint || '').trim().toLowerCase();
  if (hint.endsWith('.json') || hint.endsWith('.jsonc')) return 'json';
  if (hint.endsWith('.yaml') || hint.endsWith('.yml')) return 'yaml';
  if (
    hint.endsWith('.xml') ||
    hint.endsWith('.svg') ||
    hint.endsWith('.plist') ||
    hint.endsWith('.csproj') ||
    hint.endsWith('.pom') ||
    hint.endsWith('.xhtml')
  ) {
    return 'xml';
  }
  if (hint.endsWith('.toml')) return 'toml';

  const sample = (base.trim() || left.trim() || right.trim());
  if (!sample) return null;
  if (sample.startsWith('{') || sample.startsWith('[')) {
    try {
      JSON.parse(sample);
      return 'json';
    } catch {
      // fall through
    }
  }
  if (sample.startsWith('<')) return 'xml';
  const lines = sample.split(/\r?\n/).map((l) => l.trim()).filter((l) => l && !l.startsWith('#'));
  if (lines.some((l) => /^\[{1,2}[A-Za-z0-9_."'-]+\]{1,2}$/.test(l)) || lines.some((l) => /^[A-Za-z0-9_."'-]+\s*=/.test(l))) {
    return 'toml';
  }
  if (lines.some((l) => /^[A-Za-z0-9_."'-]+\s*:(?:\s|$)/.test(l) || l.startsWith('- '))) {
    return 'yaml';
  }
  return null;
}

function fallbackLineMergeStructured(
  left: string,
  base: string,
  right: string,
  formatLabel: string,
): StructuredMergeResultWeb {
  const lineRes = mergeThreeWayWeb(left, base, right);
  const conflicts: StructuredMergeConflictWeb[] = lineRes.hunks
    .filter((h) => h.kind === 'conflict')
    .map((h) => ({
      path: `line:${h.baseStart}`,
      baseValue: h.baseLines.join('\n'),
      leftValue: h.leftLines.join('\n'),
      rightValue: h.rightLines.join('\n'),
      reason: '行级三路合并冲突 / Line-based 3-way merge conflict',
    }));
  return {
    format: formatLabel,
    mergedText: lineRes.mergedText,
    autoMergedPaths: lineRes.autoMergedCount,
    conflictCount: lineRes.conflictCount,
    conflicts,
    usedStructuredEngine: false,
  };
}

/**
 * Performs tree-aware, key-order-independent 3-way semantic merge for JSON, YAML, XML,
 * and TOML documents, matching `cleardiff_diff::StructuredMergeResult` DTO.
 * Falls back gracefully to line-based 3-way merge on malformed or unsupported inputs.
 */
export function mergeThreeWayStructuredWeb(
  left: string,
  base: string,
  right: string,
  format: StructuredFormatWeb = 'auto',
  fileHint?: string | null,
): StructuredMergeResultWeb {
  const detected = detectStructuredFormatWeb(format, fileHint, base, left, right);
  if (!detected) {
    return fallbackLineMergeStructured(left, base, right, 'text');
  }

  const ctx: StructMergeCtx = { autoMergedPaths: 0, conflicts: [] };

  try {
    if (detected === 'json') {
      const bVal = JSON.parse(base) as StructValue;
      const lVal = JSON.parse(left) as StructValue;
      const rVal = JSON.parse(right) as StructValue;
      const merged = mergeStructValues(lVal, bVal, rVal, '$', ctx);
      const mergedText = merged === ABSENT ? '' : `${serializeJsonStruct(merged, 0)}\n`;
      return {
        format: 'json',
        mergedText,
        autoMergedPaths: ctx.autoMergedPaths,
        conflictCount: ctx.conflicts.length,
        conflicts: ctx.conflicts,
        usedStructuredEngine: true,
      };
    }

    if (detected === 'yaml') {
      const bVal = parseYamlWeb(base);
      const lVal = parseYamlWeb(left);
      const rVal = parseYamlWeb(right);
      const merged = mergeStructValues(lVal, bVal, rVal, '$', ctx);
      const mergedText = merged === ABSENT ? '' : `${serializeYamlStruct(merged, 0)}\n`;
      return {
        format: 'yaml',
        mergedText,
        autoMergedPaths: ctx.autoMergedPaths,
        conflictCount: ctx.conflicts.length,
        conflicts: ctx.conflicts,
        usedStructuredEngine: true,
      };
    }

    if (detected === 'toml') {
      const bVal = parseTomlWeb(base);
      const lVal = parseTomlWeb(left);
      const rVal = parseTomlWeb(right);
      const merged = mergeStructValues(lVal, bVal, rVal, '$', ctx);
      const mergedText =
        merged !== ABSENT && isPlainStructObject(merged)
          ? `${serializeTomlTable(merged, []).join('\n')}\n`
          : '';
      return {
        format: 'toml',
        mergedText,
        autoMergedPaths: ctx.autoMergedPaths,
        conflictCount: ctx.conflicts.length,
        conflicts: ctx.conflicts,
        usedStructuredEngine: true,
      };
    }

    if (detected === 'xml') {
      const bDoc = parseXmlWeb(base);
      const lDoc = parseXmlWeb(left);
      const rDoc = parseXmlWeb(right);
      const merged = mergeXmlElements(lDoc.root, bDoc.root, rDoc.root, `/${bDoc.root.tag}`, ctx);
      const prolog = lDoc.prolog || rDoc.prolog || bDoc.prolog;
      const body = merged ? serializeXmlNode(merged, 0) : '';
      const mergedText = prolog ? `${prolog}\n${body}\n` : `${body}\n`;
      return {
        format: 'xml',
        mergedText,
        autoMergedPaths: ctx.autoMergedPaths,
        conflictCount: ctx.conflicts.length,
        conflicts: ctx.conflicts,
        usedStructuredEngine: true,
      };
    }
  } catch {
    return fallbackLineMergeStructured(left, base, right, detected);
  }

  return fallbackLineMergeStructured(left, base, right, detected);
}

// ---------- Standalone Side-by-Side Patch Visual Preview (B11) ----------

export type PatchVisualFileStatus = 'added' | 'deleted' | 'modified' | 'renamed';

export interface PatchVisualRow {
  kind: DiffRowKind;
  oldLineNo: number | null;
  newLineNo: number | null;
  oldText: string | null;
  newText: string | null;
  oldSpans?: InlineSpan[] | null;
  newSpans?: InlineSpan[] | null;
  oldNoNewline?: boolean;
  newNoNewline?: boolean;
}

export interface PatchVisualHunk {
  index: number;
  header: string;
  section: string;
  oldStart: number;
  oldCount: number;
  newStart: number;
  newCount: number;
  addedLines: number;
  removedLines: number;
  rows: PatchVisualRow[];
}

export interface PatchVisualFile {
  oldPath: string;
  newPath: string;
  status: PatchVisualFileStatus;
  isBinary: boolean;
  addedLines: number;
  removedLines: number;
  header: string[];
  hunks: PatchVisualHunk[];
}

export interface PatchVisualPreview {
  totalFiles: number;
  totalAddedLines: number;
  totalRemovedLines: number;
  files: PatchVisualFile[];
}

function unquotePatchFilePath(raw: string): string {
  const trimmed = raw.split('\t')[0]?.trim() ?? '';
  if (trimmed.length >= 2 && trimmed.startsWith('"') && trimmed.endsWith('"')) {
    const inner = trimmed.slice(1, -1);
    let out = '';
    for (let i = 0; i < inner.length; i++) {
      const ch = inner[i];
      if (ch === '\\' && i + 1 < inner.length) {
        const next = inner[++i];
        if (next === 't') out += '\t';
        else if (next === 'n') out += '\n';
        else if (next === '"') out += '"';
        else if (next === '\\') out += '\\';
        else out += `\\${next}`;
      } else {
        out += ch;
      }
    }
    return out;
  }
  return trimmed;
}

function cleanPatchHeaderPath(rest: string, prefix: 'a/' | 'b/'): [string, boolean] {
  const unq = unquotePatchFilePath(rest);
  if (unq === '/dev/null' || unq === 'dev/null') return ['/dev/null', true];
  return [unq.startsWith(prefix) ? unq.slice(2) : unq, false];
}

function parsePatchRangePair(token: string, expectedSign: '-' | '+'): [number, number] | null {
  if (!token || !token.startsWith(expectedSign)) return null;
  const body = token.slice(1);
  const comma = body.indexOf(',');
  if (comma >= 0) {
    const s = Number.parseInt(body.slice(0, comma), 10);
    const c = Number.parseInt(body.slice(comma + 1), 10);
    return Number.isFinite(s) && Number.isFinite(c) && s >= 0 && c >= 0 ? [s, c] : null;
  }
  const s = Number.parseInt(body, 10);
  return Number.isFinite(s) && s >= 0 ? [s, 1] : null;
}

/**
 * Converts any unified or Git `.patch`/`.diff` directly into a structured side-by-side
 * visual diff preview with intra-line highlights — zero original target files required (B11).
 * 100% camelCase DTO parity with `cleardiff_diff::build_patch_side_by_side_preview`.
 */
export function buildPatchSideBySidePreviewWeb(patchText: string): PatchVisualPreview {
  const rawLines = patchText.split('\n').map((l) => (l.endsWith('\r') ? l.slice(0, -1) : l));

  interface RawParsedHunk {
    header: string;
    section: string;
    oldStart: number;
    oldCount: number;
    newStart: number;
    newCount: number;
    lines: Array<{ kind: 'context' | 'remove' | 'add'; text: string; noNewline: boolean }>;
  }
  interface RawParsedFile {
    oldPath: string;
    newPath: string;
    isNew: boolean;
    isDeleted: boolean;
    isRenamed: boolean;
    isBinary: boolean;
    header: string[];
    hunks: RawParsedHunk[];
  }

  const parsedFiles: RawParsedFile[] = [];
  let cur: RawParsedFile | null = null;
  let i = 0;

  while (i < rawLines.length) {
    const line = rawLines[i];

    if (line.startsWith('diff --git ')) {
      if (cur) parsedFiles.push(cur);
      const rest = line.slice('diff --git '.length).trim();
      const splitPos = rest.indexOf(' b/');
      let oldPath = '';
      let newPath = '';
      if (splitPos >= 0) {
        [oldPath] = cleanPatchHeaderPath(rest.slice(0, splitPos), 'a/');
        [newPath] = cleanPatchHeaderPath(rest.slice(splitPos + 1), 'b/');
      } else {
        const parts = rest.split(/\s+/);
        [oldPath] = cleanPatchHeaderPath(parts[0] ?? '', 'a/');
        [newPath] = cleanPatchHeaderPath(parts[1] ?? '', 'b/');
      }
      cur = {
        oldPath,
        newPath,
        isNew: false,
        isDeleted: false,
        isRenamed: false,
        isBinary: false,
        header: [line],
        hunks: [],
      };
      i++;
      continue;
    }

    if (line.startsWith('--- ') && i + 1 < rawLines.length && rawLines[i + 1].startsWith('+++ ')) {
      const [oldPath, isNew] = cleanPatchHeaderPath(line.slice(4), 'a/');
      const [newPath, isDeleted] = cleanPatchHeaderPath(rawLines[i + 1].slice(4), 'b/');
      if (cur && cur.hunks.length === 0) {
        if (!isNew && oldPath) cur.oldPath = oldPath;
        if (!isDeleted && newPath) cur.newPath = newPath;
        cur.isNew = cur.isNew || isNew;
        cur.isDeleted = cur.isDeleted || isDeleted;
      } else {
        if (cur) parsedFiles.push(cur);
        cur = {
          oldPath,
          newPath,
          isNew,
          isDeleted,
          isRenamed: false,
          isBinary: false,
          header: [],
          hunks: [],
        };
      }
      i += 2;
      continue;
    }

    if (line.startsWith('@@ ')) {
      const afterOpen = line.slice(3);
      const endMarker = afterOpen.indexOf(' @@');
      if (endMarker >= 0) {
        const ranges = afterOpen.slice(0, endMarker).trim().split(/\s+/);
        const section = afterOpen.slice(endMarker + 3).trim();
        const oldPair = parsePatchRangePair(ranges[0] ?? '', '-');
        const newPair = parsePatchRangePair(ranges[1] ?? '', '+');
        if (oldPair && newPair) {
          const [oldStart, oldCount] = oldPair;
          const [newStart, newCount] = newPair;
          if (!cur) {
            cur = {
              oldPath: '',
              newPath: '',
              isNew: oldStart === 0 && oldCount === 0,
              isDeleted: newStart === 0 && newCount === 0,
              isRenamed: false,
              isBinary: false,
              header: [],
              hunks: [],
            };
          }
          const hunk: RawParsedHunk = {
            header: line,
            section,
            oldStart,
            oldCount,
            newStart,
            newCount,
            lines: [],
          };
          let remOld = oldCount;
          let remNew = newCount;
          i++;
          while (i < rawLines.length && (remOld > 0 || remNew > 0)) {
            const hl = rawLines[i];
            if (hl.startsWith('\\ ')) {
              if (hunk.lines.length > 0) hunk.lines[hunk.lines.length - 1].noNewline = true;
              i++;
              continue;
            }
            if (hl.startsWith(' ')) {
              hunk.lines.push({ kind: 'context', text: hl.slice(1), noNewline: false });
              remOld = Math.max(0, remOld - 1);
              remNew = Math.max(0, remNew - 1);
              i++;
            } else if (hl.startsWith('-')) {
              hunk.lines.push({ kind: 'remove', text: hl.slice(1), noNewline: false });
              remOld = Math.max(0, remOld - 1);
              i++;
            } else if (hl.startsWith('+')) {
              hunk.lines.push({ kind: 'add', text: hl.slice(1), noNewline: false });
              remNew = Math.max(0, remNew - 1);
              i++;
            } else if (hl === '' && remOld > 0 && remNew > 0) {
              hunk.lines.push({ kind: 'context', text: '', noNewline: false });
              remOld--;
              remNew--;
              i++;
            } else {
              break;
            }
          }
          if (i < rawLines.length && rawLines[i].startsWith('\\ ')) {
            if (hunk.lines.length > 0) hunk.lines[hunk.lines.length - 1].noNewline = true;
            i++;
          }
          cur.hunks.push(hunk);
          continue;
        }
      }
    }

    if (cur && cur.hunks.length === 0) {
      if (line.startsWith('new file mode ')) {
        cur.isNew = true;
        cur.header.push(line);
      } else if (line.startsWith('deleted file mode ')) {
        cur.isDeleted = true;
        cur.header.push(line);
      } else if (line.startsWith('rename from ')) {
        cur.isRenamed = true;
        cur.oldPath = unquotePatchFilePath(line.slice('rename from '.length));
        cur.header.push(line);
      } else if (line.startsWith('rename to ')) {
        cur.isRenamed = true;
        cur.newPath = unquotePatchFilePath(line.slice('rename to '.length));
        cur.header.push(line);
      } else if (line.startsWith('Binary files ') || line === 'GIT binary patch') {
        cur.isBinary = true;
        cur.header.push(line);
      } else if (
        line.startsWith('index ') ||
        line.startsWith('old mode ') ||
        line.startsWith('new mode ') ||
        line.startsWith('similarity index ') ||
        line.startsWith('dissimilarity index ')
      ) {
        cur.header.push(line);
      }
    }

    i++;
  }
  if (cur) parsedFiles.push(cur);

  let totalAddedLines = 0;
  let totalRemovedLines = 0;
  const files: PatchVisualFile[] = parsedFiles.map((pf) => {
    let addedLines = 0;
    let removedLines = 0;
    const visualHunks: PatchVisualHunk[] = pf.hunks.map((h, hIdx) => {
      const rows: PatchVisualRow[] = [];
      let oldLn = h.oldStart;
      let newLn = h.newStart;
      let hunkAdded = 0;
      let hunkRemoved = 0;
      let li = 0;

      while (li < h.lines.length) {
        const entry = h.lines[li];
        if (entry.kind === 'context') {
          rows.push({
            kind: 'equal',
            oldLineNo: oldLn++,
            newLineNo: newLn++,
            oldText: entry.text,
            newText: entry.text,
            ...(entry.noNewline ? { oldNoNewline: true, newNoNewline: true } : {}),
          });
          li++;
          continue;
        }
        const dels: Array<{ text: string; noNewline: boolean }> = [];
        const adds: Array<{ text: string; noNewline: boolean }> = [];
        while (li < h.lines.length && h.lines[li].kind === 'remove') {
          dels.push({ text: h.lines[li].text, noNewline: h.lines[li].noNewline });
          removedLines++;
          hunkRemoved++;
          li++;
        }
        while (li < h.lines.length && h.lines[li].kind === 'add') {
          adds.push({ text: h.lines[li].text, noNewline: h.lines[li].noNewline });
          addedLines++;
          hunkAdded++;
          li++;
        }
        const pairCount = Math.max(dels.length, adds.length);
        for (let k = 0; k < pairCount; k++) {
          const hasL = k < dels.length;
          const hasR = k < adds.length;
          if (hasL && hasR) {
            const [oldSpans, newSpans] = computeInlineWeb(dels[k].text, adds[k].text, false);
            rows.push({
              kind: 'changed',
              oldLineNo: oldLn++,
              newLineNo: newLn++,
              oldText: dels[k].text,
              newText: adds[k].text,
              oldSpans,
              newSpans,
              ...(dels[k].noNewline ? { oldNoNewline: true } : {}),
              ...(adds[k].noNewline ? { newNoNewline: true } : {}),
            });
          } else if (hasL) {
            rows.push({
              kind: 'leftOnly',
              oldLineNo: oldLn++,
              newLineNo: null,
              oldText: dels[k].text,
              newText: null,
              ...(dels[k].noNewline ? { oldNoNewline: true } : {}),
            });
          } else {
            rows.push({
              kind: 'rightOnly',
              oldLineNo: null,
              newLineNo: newLn++,
              oldText: null,
              newText: adds[k].text,
              ...(adds[k].noNewline ? { newNoNewline: true } : {}),
            });
          }
        }
      }

      return {
        index: hIdx,
        header: h.header,
        section: h.section,
        oldStart: h.oldStart,
        oldCount: h.oldCount,
        newStart: h.newStart,
        newCount: h.newCount,
        addedLines: hunkAdded,
        removedLines: hunkRemoved,
        rows,
      };
    });

    totalAddedLines += addedLines;
    totalRemovedLines += removedLines;
    const status: PatchVisualFileStatus = pf.isRenamed
      ? 'renamed'
      : pf.isNew
        ? 'added'
        : pf.isDeleted
          ? 'deleted'
          : 'modified';
    return {
      oldPath: pf.oldPath,
      newPath: pf.newPath,
      status,
      isBinary: pf.isBinary,
      addedLines,
      removedLines,
      header: pf.header,
      hunks: visualHunks,
    };
  });

  return {
    totalFiles: files.length,
    totalAddedLines,
    totalRemovedLines,
    files,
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
  if (normalizedKind === 'lines-dedupe') {
    return dedupeLinesWeb(text, false, true);
  }
  if (normalizedKind === 'lines-dedupe-ci') {
    return dedupeLinesWeb(text, true, true);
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

// ---------- Line Deduplication Transform & Document Redline HTML Report ----------

/**
 * Removes duplicate lines while preserving original line ending style (`\r\n` vs `\n`)
 * and trailing newline presence.
 */
export function dedupeLinesWeb(
  text: string,
  caseInsensitive = false,
  preserveOrder = true,
): string {
  if (!text) return '';
  const hasCrlf = text.includes('\r\n');
  const eol = hasCrlf ? '\r\n' : '\n';
  const hasTrailingNewline = text.endsWith('\n');
  const normalized = text.replace(/\r\n/g, '\n');
  const body = hasTrailingNewline ? normalized.slice(0, -1) : normalized;
  const lines = body.split('\n');

  const seen = new Set<string>();
  const unique: string[] = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const key = caseInsensitive ? line.toLowerCase() : line;
    if (seen.has(key)) continue;
    seen.add(key);
    unique.push(line);
  }

  if (!preserveOrder) {
    unique.sort((a, b) => {
      if (caseInsensitive) {
        const la = a.toLowerCase();
        const lb = b.toLowerCase();
        if (la !== lb) return la < lb ? -1 : 1;
      }
      return a < b ? -1 : a > b ? 1 : 0;
    });
  }

  return unique.join(eol) + (hasTrailingNewline ? eol : '');
}

interface RedlineReportLabels {
  title: string;
  originalLabel: string;
  revisedLabel: string;
  added: string;
  removed: string;
  modified: string;
  unimportant: string;
  unchanged: string;
  hunks: string;
  legendRemoved: string;
  legendAdded: string;
  legendUnimportant: string;
  noDifferences: string;
}

const REDLINE_LABELS: Partial<Record<ReportLocaleCode, Partial<RedlineReportLabels>>> & {
  en: RedlineReportLabels;
} = {
  en: {
    title: 'ClearDiff Document Redline Report',
    originalLabel: 'Original',
    revisedLabel: 'Revised',
    added: 'Added',
    removed: 'Removed',
    modified: 'Modified',
    unimportant: 'Unimportant',
    unchanged: 'Unchanged',
    hunks: 'Change Blocks',
    legendRemoved: 'Deleted text',
    legendAdded: 'Inserted text',
    legendUnimportant: 'Unimportant change',
    noDifferences: 'Documents are identical.',
  },
  'zh-CN': {
    title: 'ClearDiff 文档修订红线报告',
    originalLabel: '原始版本',
    revisedLabel: '修订版本',
    added: '新增行',
    removed: '删除行',
    modified: '修改行',
    unimportant: '次要差异',
    unchanged: '未变更',
    hunks: '差异块',
    legendRemoved: '删除内容',
    legendAdded: '新增内容',
    legendUnimportant: '次要变更',
    noDifferences: '两份文档内容完全一致。',
  },
  'zh-TW': {
    title: 'ClearDiff 文件修訂紅線報告',
    originalLabel: '原始版本',
    revisedLabel: '修訂版本',
    added: '新增列',
    removed: '刪除列',
    modified: '修改列',
    unimportant: '次要差異',
    unchanged: '未變更',
    hunks: '差異區塊',
    legendRemoved: '刪除內容',
    legendAdded: '新增內容',
    legendUnimportant: '次要變更',
    noDifferences: '兩份文件內容完全一致。',
  },
  ja: {
    title: 'ClearDiff ドキュメント変更履歴レポート',
    originalLabel: '変更前',
    revisedLabel: '変更後',
    added: '追加',
    removed: '削除',
    modified: '変更',
    unimportant: '軽微な差分',
    unchanged: '変更なし',
    hunks: '変更ブロック',
    legendRemoved: '削除されたテキスト',
    legendAdded: '挿入されたテキスト',
    legendUnimportant: '軽微な変更',
    noDifferences: 'ドキュメントに差分はありません。',
  },
  ko: {
    title: 'ClearDiff 문서 변경 추적 보고서',
    originalLabel: '원본',
    revisedLabel: '수정본',
    added: '추가',
    removed: '삭제',
    modified: '수정',
    unimportant: '중요하지 않음',
    unchanged: '동일',
    hunks: '변경 블록',
    legendRemoved: '삭제된 텍스트',
    legendAdded: '추가된 텍스트',
    legendUnimportant: '경미한 변경',
    noDifferences: '두 문서가 동일합니다.',
  },
  de: {
    title: 'ClearDiff Dokument-Redline-Bericht',
    originalLabel: 'Original',
    revisedLabel: 'Überarbeitet',
    added: 'Hinzugefügt',
    removed: 'Entfernt',
    modified: 'Geändert',
    unimportant: 'Unwichtig',
    unchanged: 'Unverändert',
    hunks: 'Änderungsblöcke',
    legendRemoved: 'Gelöschter Text',
    legendAdded: 'Eingefügter Text',
    legendUnimportant: 'Unwichtige Änderung',
    noDifferences: 'Die Dokumente sind identisch.',
  },
  fr: {
    title: 'Rapport de révision de document ClearDiff',
    originalLabel: 'Original',
    revisedLabel: 'Révisé',
    added: 'Ajoutées',
    removed: 'Supprimées',
    modified: 'Modifiées',
    unimportant: 'Mineures',
    unchanged: 'Inchangées',
    hunks: 'Blocs',
    legendRemoved: 'Texte supprimé',
    legendAdded: 'Texte inséré',
    legendUnimportant: 'Modification mineure',
    noDifferences: 'Les documents sont identiques.',
  },
  es: {
    title: 'Informe de revisión de documento ClearDiff',
    originalLabel: 'Original',
    revisedLabel: 'Revisado',
    added: 'Añadidas',
    removed: 'Eliminadas',
    modified: 'Modificadas',
    unimportant: 'Menores',
    unchanged: 'Sin cambios',
    hunks: 'Bloques',
    legendRemoved: 'Texto eliminado',
    legendAdded: 'Texto insertado',
    legendUnimportant: 'Cambio menor',
    noDifferences: 'Los documentos son idénticos.',
  },
  pt: {
    title: 'Relatório de Revisão de Documento ClearDiff',
    originalLabel: 'Original',
    revisedLabel: 'Revisado',
    added: 'Adicionadas',
    removed: 'Removidas',
    modified: 'Modificadas',
    unimportant: 'Secundárias',
    unchanged: 'Inalteradas',
    hunks: 'Blocos',
    legendRemoved: 'Texto removido',
    legendAdded: 'Texto inserido',
    legendUnimportant: 'Alteração secundária',
    noDifferences: 'Os documentos são idênticos.',
  },
  ru: {
    title: 'Отчёт правок документа ClearDiff',
    originalLabel: 'Исходный',
    revisedLabel: 'Изменённый',
    added: 'Добавлено',
    removed: 'Удалено',
    modified: 'Изменено',
    unimportant: 'Незначительные',
    unchanged: 'Без изменений',
    hunks: 'Блоки правок',
    legendRemoved: 'Удалённый текст',
    legendAdded: 'Добавленный текст',
    legendUnimportant: 'Незначительное изменение',
    noDifferences: 'Документы идентичны.',
  },
  it: {
    title: 'Report revisioni documento ClearDiff',
    originalLabel: 'Originale',
    revisedLabel: 'Revisionato',
    added: 'Aggiunte',
    removed: 'Rimosse',
    modified: 'Modificate',
    unimportant: 'Secondarie',
    unchanged: 'Invariate',
    hunks: 'Blocchi',
    legendRemoved: 'Testo eliminato',
    legendAdded: 'Testo inserito',
    legendUnimportant: 'Modifica secondaria',
    noDifferences: 'I documenti sono identici.',
  },
  nl: {
    title: 'ClearDiff Document-revisierapport',
    originalLabel: 'Origineel',
    revisedLabel: 'Herzien',
    added: 'Toegevoegd',
    removed: 'Verwijderd',
    modified: 'Gewijzigd',
    unimportant: 'Onbelangrijk',
    unchanged: 'Ongewijzigd',
    hunks: 'Wijzigingsblokken',
    legendRemoved: 'Verwijderde tekst',
    legendAdded: 'Ingevoegde tekst',
    legendUnimportant: 'Onbelangrijke wijziging',
    noDifferences: 'De documenten zijn identiek.',
  },
  tr: {
    title: 'ClearDiff Belge Değişiklik Raporu',
    originalLabel: 'Orijinal',
    revisedLabel: 'Gözden Geçirilmiş',
    added: 'Eklenen',
    removed: 'Silinen',
    modified: 'Değiştirilen',
    unimportant: 'Önemsiz',
    unchanged: 'Değişmedi',
    hunks: 'Değişiklik Blokları',
    legendRemoved: 'Silinen metin',
    legendAdded: 'Eklenen metin',
    legendUnimportant: 'Önemsiz değişiklik',
    noDifferences: 'Belgeler aynı.',
  },
  id: {
    title: 'Laporan Revisi Dokumen ClearDiff',
    originalLabel: 'Asli',
    revisedLabel: 'Revisi',
    added: 'Ditambahkan',
    removed: 'Dihapus',
    modified: 'Diubah',
    unimportant: 'Tidak Penting',
    unchanged: 'Tidak Berubah',
    hunks: 'Blok Perubahan',
    legendRemoved: 'Teks dihapus',
    legendAdded: 'Teks ditambahkan',
    legendUnimportant: 'Perubahan minor',
    noDifferences: 'Dokumen identik.',
  },
  vi: {
    title: 'Báo cáo rà soát thay đổi tài liệu ClearDiff',
    originalLabel: 'Bản gốc',
    revisedLabel: 'Bản sửa đổi',
    added: 'Đã thêm',
    removed: 'Đã xóa',
    modified: 'Đã sửa',
    unimportant: 'Không quan trọng',
    unchanged: 'Không đổi',
    hunks: 'Khối thay đổi',
    legendRemoved: 'Nội dung bị xóa',
    legendAdded: 'Nội dung được thêm',
    legendUnimportant: 'Thay đổi nhỏ',
    noDifferences: 'Hai tài liệu hoàn toàn giống nhau.',
  },
  ar: {
    title: 'تقرير تتبع تعديلات المستند ClearDiff',
    originalLabel: 'الأصلي',
    revisedLabel: 'المعدّل',
    added: 'مضاف',
    removed: 'محذوف',
    modified: 'معدّل',
    unimportant: 'غير مهم',
    unchanged: 'دون تغيير',
    hunks: 'كتل التغيير',
    legendRemoved: 'نص محذوف',
    legendAdded: 'نص مضاف',
    legendUnimportant: 'تغيير ثانوي',
    noDifferences: 'المستندان متطابقان.',
  },
  hi: {
    title: 'ClearDiff दस्तावेज़ संशोधन रेडलाइन रिपोर्ट',
    originalLabel: 'मूल',
    revisedLabel: 'संशोधित',
    added: 'जोड़ा गया',
    removed: 'हटाया गया',
    modified: 'बदला गया',
    unimportant: 'गौण अंतर',
    unchanged: 'अपरिवर्तित',
    hunks: 'परिवर्तन खंड',
    legendRemoved: 'हटाया गया पाठ',
    legendAdded: 'जोड़ा गया पाठ',
    legendUnimportant: 'गौण परिवर्तन',
    noDifferences: 'दोनों दस्तावेज़ समान हैं।',
  },
  bn: {
    title: 'ClearDiff ডকুমেন্ট সংশোধন রেডলাইন রিপোর্ট',
    originalLabel: 'মূল',
    revisedLabel: 'সংশোধিত',
    added: 'যোগ করা',
    removed: 'মুছে ফেলা',
    modified: 'পরিবর্তিত',
    unimportant: 'গৌণ পার্থক্য',
    unchanged: 'অপরিবর্তিত',
    hunks: 'পরিবর্তন ব্লক',
    legendRemoved: 'মুছে ফেলা পাঠ্য',
    legendAdded: 'যোগ করা পাঠ্য',
    legendUnimportant: 'গৌণ পরিবর্তন',
    noDifferences: 'উভয় ডকুমেন্ট অভিন্ন।',
  },
};

function renderInlineRedlineHtml(leftText: string, rightText: string): string {
  const a = tokenizeInlineWords(leftText);
  const b = tokenizeInlineWords(rightText);
  if (a.length > 1000 || b.length > 1000) {
    return `<del class="rl-del">${escapeHtmlWeb(leftText)}</del><ins class="rl-ins">${escapeHtmlWeb(rightText)}</ins>`;
  }
  const { ops } = lcsDiffOps(a, b, 'myers');
  let html = '';
  for (let i = 0; i < ops.length; i++) {
    const op = ops[i];
    if (op.type === 'equal') {
      html += escapeHtmlWeb(a.slice(op.a0, op.a1).join(''));
    } else {
      if (op.a1 > op.a0) {
        html += `<del class="rl-del">${escapeHtmlWeb(a.slice(op.a0, op.a1).join(''))}</del>`;
      }
      if (op.b1 > op.b0) {
        html += `<ins class="rl-ins">${escapeHtmlWeb(b.slice(op.b0, op.b1).join(''))}</ins>`;
      }
    }
  }
  return html;
}

/**
 * Generates a self-contained, print-friendly, XSS-safe single-column document redline
 * HTML report with inline `<del>` / `<ins>` markup and change margin bars.
 */
export function exportDocumentRedlineHtmlWeb(
  leftTitle: string,
  rightTitle: string,
  diff: TextDiffResult,
  locale?: string,
): string {
  return exportDocumentRedlineHtmlWithCommentsWeb(leftTitle, rightTitle, diff, [], locale);
}

// ---------- Review Comments & Sign-Off HTML Reports (Text Diff & Document Redline) ----------

export interface ReportReviewCommentWeb {
  id: string;
  side: string;
  lineNo: number;
  author: string;
  body: string;
  status: string;
  createdAt: string;
}

interface ReviewCommentLabelsWeb {
  heading: string;
  total: string;
  open: string;
  resolved: string;
  colId: string;
  colLocation: string;
  colStatus: string;
  colAuthor: string;
  colComment: string;
  colCreated: string;
  bothSides: string;
  leftSide: string;
  rightSide: string;
  textHeading: string;
  same: string;
  modified: string;
  leftOnly: string;
  rightOnly: string;
  hunks: string;
}

const REVIEW_COMMENT_LABELS: Partial<Record<ReportLocaleCode, Partial<ReviewCommentLabelsWeb>>> & {
  en: ReviewCommentLabelsWeb;
} = {
  en: {
    heading: 'Review Comments Sign-Off',
    total: 'Total',
    open: 'Open',
    resolved: 'Resolved',
    colId: 'ID',
    colLocation: 'Location',
    colStatus: 'Status',
    colAuthor: 'Author',
    colComment: 'Comment',
    colCreated: 'Created',
    bothSides: 'Both',
    leftSide: 'Left',
    rightSide: 'Right',
    textHeading: 'ClearDiff Text Diff Report',
    same: 'Same',
    modified: 'Modified',
    leftOnly: 'Left Only',
    rightOnly: 'Right Only',
    hunks: 'Hunks',
  },
  'zh-CN': {
    heading: '审阅批注签核汇总',
    total: '批注总数',
    open: '待处理',
    resolved: '已解决',
    colId: '编号',
    colLocation: '位置',
    colStatus: '状态',
    colAuthor: '审阅人',
    colComment: '批注内容',
    colCreated: '时间',
    bothSides: '双侧',
    leftSide: '左侧',
    rightSide: '右侧',
    textHeading: 'ClearDiff 文本差异报告',
    same: '相同',
    modified: '修改',
    leftOnly: '仅左侧',
    rightOnly: '仅右侧',
    hunks: '差异块',
  },
  'zh-TW': {
    heading: '審閱批註簽核彙總',
    total: '批註總數',
    open: '待處理',
    resolved: '已解決',
    colId: '編號',
    colLocation: '位置',
    colStatus: '狀態',
    colAuthor: '審閱人',
    colComment: '批註內容',
    colCreated: '時間',
    bothSides: '雙側',
    leftSide: '左側',
    rightSide: '右側',
    textHeading: 'ClearDiff 文字差異報告',
    same: '相同',
    modified: '修改',
    leftOnly: '僅左側',
    rightOnly: '僅右側',
    hunks: '差異區塊',
  },
  de: {
    heading: 'Prüfkommentare & Freigabe',
    total: 'Gesamt',
    open: 'Offen',
    resolved: 'Erledigt',
    colLocation: 'Position',
    colAuthor: 'Autor',
    colComment: 'Kommentar',
    colCreated: 'Erstellt',
    bothSides: 'Beide',
    leftSide: 'Links',
    rightSide: 'Rechts',
  },
  ja: {
    heading: 'レビューコメント承認サマリー',
    total: '合計',
    open: '未解決',
    resolved: '解決済み',
    colLocation: '位置',
    colStatus: '状態',
    colAuthor: '作成者',
    colComment: 'コメント',
    colCreated: '日時',
    bothSides: '両方',
    leftSide: '左',
    rightSide: '右',
  },
  ko: {
    heading: '검토 의견 승인 요약',
    total: '전체',
    open: '미해결',
    resolved: '해결됨',
    colLocation: '위치',
    colStatus: '상태',
    colAuthor: '작성자',
    colComment: '의견',
    colCreated: '작성 시각',
    bothSides: '양쪽',
    leftSide: '왼쪽',
    rightSide: '오른쪽',
  },
  fr: {
    heading: 'Synthèse des commentaires de révision',
    total: 'Total',
    open: 'Ouvert',
    resolved: 'Résolu',
    colLocation: 'Emplacement',
    colStatus: 'Statut',
    colAuthor: 'Auteur',
    colComment: 'Commentaire',
    colCreated: 'Date',
    bothSides: 'Deux côtés',
    leftSide: 'Gauche',
    rightSide: 'Droite',
  },
  es: {
    heading: 'Resumen de aprobación de comentarios',
    total: 'Total',
    open: 'Abierto',
    resolved: 'Resuelto',
    colLocation: 'Ubicación',
    colStatus: 'Estado',
    colAuthor: 'Autor',
    colComment: 'Comentario',
    colCreated: 'Fecha',
    bothSides: 'Ambos',
    leftSide: 'Izquierda',
    rightSide: 'Derecha',
  },
  pt: {
    heading: 'Resumo de aprovação dos comentários',
    total: 'Total',
    open: 'Aberto',
    resolved: 'Resolvido',
    colLocation: 'Local',
    colAuthor: 'Autor',
    colComment: 'Comentário',
    colCreated: 'Data',
    bothSides: 'Ambos',
    leftSide: 'Esquerda',
    rightSide: 'Direita',
  },
  ru: {
    heading: 'Сводка замечаний проверки',
    total: 'Всего',
    open: 'Открыто',
    resolved: 'Решено',
    colLocation: 'Позиция',
    colStatus: 'Статус',
    colAuthor: 'Автор',
    colComment: 'Комментарий',
    colCreated: 'Дата',
    bothSides: 'Обе стороны',
    leftSide: 'Слева',
    rightSide: 'Справа',
  },
  it: {
    heading: 'Riepilogo commenti di revisione',
    total: 'Totale',
    open: 'Aperto',
    resolved: 'Risolto',
    colLocation: 'Posizione',
    colStatus: 'Stato',
    colAuthor: 'Autore',
    colComment: 'Commento',
    colCreated: 'Data',
    bothSides: 'Entrambi',
    leftSide: 'Sinistra',
    rightSide: 'Destra',
  },
  nl: {
    heading: 'Overzicht beoordelingsopmerkingen',
    total: 'Totaal',
    open: 'Open',
    resolved: 'Opgelost',
    colLocation: 'Locatie',
    colAuthor: 'Auteur',
    colComment: 'Opmerking',
    colCreated: 'Datum',
    bothSides: 'Beide',
    leftSide: 'Links',
    rightSide: 'Rechts',
  },
  tr: {
    heading: 'İnceleme Yorumları Onay Özeti',
    total: 'Toplam',
    open: 'Açık',
    resolved: 'Çözüldü',
    colLocation: 'Konum',
    colStatus: 'Durum',
    colAuthor: 'Yazar',
    colComment: 'Yorum',
    colCreated: 'Tarih',
    bothSides: 'Her ikisi',
    leftSide: 'Sol',
    rightSide: 'Sağ',
  },
  id: {
    heading: 'Ringkasan Persetujuan Komentar Tinjauan',
    total: 'Total',
    open: 'Terbuka',
    resolved: 'Selesai',
    colLocation: 'Lokasi',
    colAuthor: 'Penulis',
    colComment: 'Komentar',
    colCreated: 'Waktu',
    bothSides: 'Keduanya',
    leftSide: 'Kiri',
    rightSide: 'Kanan',
  },
  vi: {
    heading: 'Tổng hợp phê duyệt nhận xét rà soát',
    total: 'Tổng số',
    open: 'Đang mở',
    resolved: 'Đã giải quyết',
    colLocation: 'Vị trí',
    colStatus: 'Trạng thái',
    colAuthor: 'Người nhận xét',
    colComment: 'Nội dung',
    colCreated: 'Thời gian',
    bothSides: 'Hai bên',
    leftSide: 'Trái',
    rightSide: 'Phải',
  },
  ar: {
    heading: 'ملخص اعتماد ملاحظات المراجعة',
    total: 'الإجمالي',
    open: 'مفتوح',
    resolved: 'تم الحل',
    colId: 'المعرّف',
    colLocation: 'الموضع',
    colStatus: 'الحالة',
    colAuthor: 'المراجع',
    colComment: 'الملاحظة',
    colCreated: 'التاريخ',
    bothSides: 'الجانبان',
    leftSide: 'يسار',
    rightSide: 'يمين',
  },
  hi: {
    heading: 'समीक्षा टिप्पणी स्वीकृति सारांश',
    total: 'कुल',
    open: 'खुला',
    resolved: 'सुलझाया गया',
    colId: 'आईडी',
    colLocation: 'स्थान',
    colStatus: 'स्थिति',
    colAuthor: 'लेखक',
    colComment: 'टिप्पणी',
    colCreated: 'समय',
    bothSides: 'दोनों',
    leftSide: 'बायाँ',
    rightSide: 'दायाँ',
  },
  bn: {
    heading: 'পর্যালোচনা মন্তব্য অনুমোদন সারসংক্ষেপ',
    total: 'মোট',
    open: 'খোলা',
    resolved: 'সমাধানকৃত',
    colId: 'আইডি',
    colLocation: 'অবস্থান',
    colStatus: 'অবস্থা',
    colAuthor: 'লেখক',
    colComment: 'মন্তব্য',
    colCreated: 'সময়',
    bothSides: 'উভয়',
    leftSide: 'বাম',
    rightSide: 'ডান',
  },
};

function parseCommentSideWeb(raw: string): 'left' | 'right' | 'both' {
  const low = String(raw ?? '').trim().toLowerCase();
  if (low === 'left' || low === 'l' || low === 'orig' || low === 'original') return 'left';
  if (low === 'right' || low === 'r' || low === 'rev' || low === 'revised') return 'right';
  return 'both';
}

function isCommentResolvedWeb(status: string): boolean {
  const low = String(status ?? '').trim().toLowerCase();
  return low === 'resolved' || low === 'closed' || low === 'approved' || low === 'done';
}

function buildReviewCommentIndex(comments: ReportReviewCommentWeb[]) {
  const left = new Map<number, number[]>();
  const right = new Map<number, number[]>();
  const both = new Map<number, number[]>();
  const push = (m: Map<number, number[]>, lineNo: number, idx: number) => {
    const arr = m.get(lineNo);
    if (arr) arr.push(idx);
    else m.set(lineNo, [idx]);
  };
  for (let i = 0; i < comments.length; i++) {
    const c = comments[i];
    const side = parseCommentSideWeb(c.side);
    if (side === 'left') push(left, c.lineNo, i);
    else if (side === 'right') push(right, c.lineNo, i);
    else push(both, c.lineNo, i);
  }
  return {
    matching(leftLineNo: number | null | undefined, rightLineNo: number | null | undefined): number[] {
      const found: number[] = [];
      if (leftLineNo != null) {
        const a = left.get(leftLineNo);
        if (a) found.push(...a);
        const b = both.get(leftLineNo);
        if (b) found.push(...b);
      }
      if (rightLineNo != null) {
        const a = right.get(rightLineNo);
        if (a) found.push(...a);
        const b = both.get(rightLineNo);
        if (b) found.push(...b);
      }
      if (found.length <= 1) return found;
      found.sort((x, y) => x - y);
      const dedup: number[] = [found[0]];
      for (let k = 1; k < found.length; k++) {
        if (found[k] !== found[k - 1]) dedup.push(found[k]);
      }
      return dedup;
    },
  };
}

function formatCommentLocationWeb(c: ReportReviewCommentWeb, clbl: ReviewCommentLabelsWeb): string {
  const side = parseCommentSideWeb(c.side);
  const sideLabel = side === 'left' ? clbl.leftSide : side === 'right' ? clbl.rightSide : clbl.bothSides;
  return `${escapeHtmlWeb(sideLabel)} #${Number.isFinite(c.lineNo) ? c.lineNo : 0}`;
}

function formatCommentStatusBadgeWeb(
  c: ReportReviewCommentWeb,
  clbl: ReviewCommentLabelsWeb,
): [string, string] {
  const resolved = isCommentResolvedWeb(c.status);
  const cls = resolved ? 'rc-resolved' : 'rc-open';
  const trimmed = String(c.status ?? '').trim();
  const lower = trimmed.toLowerCase();
  const label = resolved
    ? lower === 'resolved' || !lower
      ? escapeHtmlWeb(clbl.resolved)
      : `${escapeHtmlWeb(clbl.resolved)} (${escapeHtmlWeb(trimmed)})`
    : lower === 'open' || !lower
      ? escapeHtmlWeb(clbl.open)
      : `${escapeHtmlWeb(clbl.open)} (${escapeHtmlWeb(trimmed)})`;
  return [cls, label];
}

function renderInlineCommentCardsWeb(
  indices: number[],
  comments: ReportReviewCommentWeb[],
  attached: boolean[],
  clbl: ReviewCommentLabelsWeb,
  cardClass: string,
): string {
  let html = '';
  for (const idx of indices) {
    const c = comments[idx];
    const anchorAttr = !attached[idx] ? ((attached[idx] = true), ` id="rc-inline-${idx}"`) : '';
    const [stCls, stLabel] = formatCommentStatusBadgeWeb(c, clbl);
    const locHtml = formatCommentLocationWeb(c, clbl);
    html += `<div class="${cardClass} ${stCls}"${anchorAttr}><div class="rc-card-head"><span class="rc-badge ${stCls}">${stLabel}</span><span class="rc-loc">${locHtml}</span><strong class="rc-author">${escapeHtmlWeb(c.author)}</strong><span class="rc-id">#${escapeHtmlWeb(c.id)}</span><span class="rc-time">${escapeHtmlWeb(c.createdAt)}</span></div><div class="rc-card-body">${escapeHtmlWeb(c.body)}</div></div>`;
  }
  return html;
}

function renderReviewSummarySectionWeb(
  comments: ReportReviewCommentWeb[],
  attached: boolean[],
  clbl: ReviewCommentLabelsWeb,
  sectionClass: string,
): string {
  if (comments.length === 0) return '';
  let resolvedCount = 0;
  for (const c of comments) if (isCommentResolvedWeb(c.status)) resolvedCount++;
  const openCount = comments.length - resolvedCount;

  const rowsHtml = comments
    .map((c, idx) => {
      const [stCls, stLabel] = formatCommentStatusBadgeWeb(c, clbl);
      const locText = formatCommentLocationWeb(c, clbl);
      const locCell = attached[idx]
        ? `<a class="rc-jump" href="#rc-inline-${idx}">${locText}</a>`
        : locText;
      return `<tr><td class="rc-col-id">${escapeHtmlWeb(c.id)}</td><td class="rc-col-loc">${locCell}</td><td class="rc-col-st"><span class="rc-badge ${stCls}">${stLabel}</span></td><td class="rc-col-author">${escapeHtmlWeb(c.author)}</td><td class="rc-col-body">${escapeHtmlWeb(c.body)}</td><td class="rc-col-time">${escapeHtmlWeb(c.createdAt)}</td></tr>`;
    })
    .join('\n');

  return `<section class="${sectionClass}" aria-label="${escapeHtmlWeb(clbl.heading)}">
  <div class="rc-summary-head">
    <h2>${escapeHtmlWeb(clbl.heading)}</h2>
    <div class="rc-summary-pills">
      <span class="rc-pill rc-pill-total">${escapeHtmlWeb(clbl.total)}: ${comments.length}</span>
      <span class="rc-pill rc-open">${escapeHtmlWeb(clbl.open)}: ${openCount}</span>
      <span class="rc-pill rc-resolved">${escapeHtmlWeb(clbl.resolved)}: ${resolvedCount}</span>
    </div>
  </div>
  <table class="rc-summary-table">
    <thead><tr><th>${escapeHtmlWeb(clbl.colId)}</th><th>${escapeHtmlWeb(clbl.colLocation)}</th><th>${escapeHtmlWeb(clbl.colStatus)}</th><th>${escapeHtmlWeb(clbl.colAuthor)}</th><th>${escapeHtmlWeb(clbl.colComment)}</th><th>${escapeHtmlWeb(clbl.colCreated)}</th></tr></thead>
    <tbody>
${rowsHtml}
    </tbody>
  </table>
</section>`;
}

/**
 * Exports a localized, XSS-safe standalone HTML side-by-side text diff report with inline
 * review comment cards embedded beneath matching lines and a top review sign-off summary table.
 */
export function exportTextDiffHtmlWithCommentsWeb(
  leftTitle: string,
  rightTitle: string,
  diff: TextDiffResult,
  comments: ReportReviewCommentWeb[],
  locale?: string,
): string {
  const resolved = resolveReportLocaleWeb(locale);
  const clbl = pickLocaleStrings(REVIEW_COMMENT_LABELS, resolved.code);
  const list = Array.isArray(comments) ? comments : [];
  const rows = Array.isArray(diff?.rows) ? diff.rows : [];
  const stats = diff?.stats ?? {
    totalRows: rows.length,
    sameLines: 0,
    unimportantLines: 0,
    changedLines: 0,
    leftOnlyLines: 0,
    rightOnlyLines: 0,
    totalHunks: 0,
  };
  const cidx = list.length > 0 ? buildReviewCommentIndex(list) : null;
  const attached = new Array<boolean>(list.length).fill(false);

  const renderSpansHtml = (
    text: string | null | undefined,
    spans: InlineSpan[] | null | undefined,
    hlClass: string,
  ): string => {
    if (spans && spans.length > 0) {
      return spans
        .map((sp) =>
          sp.changed ? `<mark class="${hlClass}">${escapeHtmlWeb(sp.text)}</mark>` : escapeHtmlWeb(sp.text),
        )
        .join('');
    }
    return escapeHtmlWeb(text ?? '');
  };

  const rowsParts: string[] = [];
  for (let i = 0; i < rows.length; i++) {
    const row = rows[i];
    let lCls = 'eq';
    let rCls = 'eq';
    if (row.kind === 'unimportant') {
      lCls = 'unimp';
      rCls = 'unimp';
    } else if (row.kind === 'changed') {
      lCls = row.leftMovedId != null ? 'moved' : 'chg-l';
      rCls = row.rightMovedId != null ? 'moved' : 'chg-r';
    } else if (row.kind === 'leftOnly') {
      lCls = row.leftMovedId != null ? 'moved' : 'del';
      rCls = 'empty';
    } else if (row.kind === 'rightOnly') {
      lCls = 'empty';
      rCls = row.rightMovedId != null ? 'moved' : 'add';
    }
    const lNo = row.leftLineNo != null ? String(row.leftLineNo) : '';
    const rNo = row.rightLineNo != null ? String(row.rightLineNo) : '';
    const lHtml = renderSpansHtml(row.leftText, row.leftSpans, 'hl-l');
    const rHtml = renderSpansHtml(row.rightText, row.rightSpans, 'hl-r');
    rowsParts.push(
      `<tr><td class="ln">${lNo}</td><td class="code ${lCls}"><pre>${lHtml}</pre></td><td class="ln">${rNo}</td><td class="code ${rCls}"><pre>${rHtml}</pre></td></tr>`,
    );

    if (cidx) {
      const matched = cidx.matching(row.leftLineNo, row.rightLineNo);
      if (matched.length > 0) {
        const cards = renderInlineCommentCardsWeb(matched, list, attached, clbl, 'rc-card');
        rowsParts.push(
          `<tr class="review-row"><td colspan="4"><div class="rc-thread">${cards}</div></td></tr>`,
        );
      }
    }
  }

  const reviewSummaryHtml = renderReviewSummarySectionWeb(list, attached, clbl, 'rc-summary');
  let resolvedCount = 0;
  for (const c of list) if (isCommentResolvedWeb(c.status)) resolvedCount++;
  const openCount = list.length - resolvedCount;
  const reviewMetaHtml =
    list.length > 0
      ? `<span>${escapeHtmlWeb(clbl.total)}: ${list.length} (${escapeHtmlWeb(clbl.open)}: ${openCount}, ${escapeHtmlWeb(clbl.resolved)}: ${resolvedCount})</span>`
      : '';
  const title = `${leftTitle} → ${rightTitle}`;

  return `<!DOCTYPE html>
<html lang="${resolved.htmlLang}" dir="${resolved.htmlDir}">
<head>
<meta charset="UTF-8" />
<title>${escapeHtmlWeb(title)}</title>
<style>
  body { margin: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif; background: #1e1f22; color: #dfe1e5; }
  header { padding: 14px 20px; background: #2b2d30; border-bottom: 1px solid #393b40; }
  h1 { margin: 0 0 6px 0; font-size: 16px; font-weight: 600; }
  .meta { font-size: 12px; color: #9da1a8; display: flex; gap: 18px; flex-wrap: wrap; }
  table { width: 100%; border-collapse: collapse; table-layout: fixed; font-family: ui-monospace, Consolas, monospace; font-size: 12px; }
  th { background: #25272b; color: #cfd3da; padding: 6px 10px; text-align: left; border-bottom: 1px solid #393b40; font-weight: 600; }
  td { vertical-align: top; border-bottom: 1px solid #2a2c31; padding: 0; }
  td.ln { width: 52px; text-align: right; padding: 1px 8px; color: #6f737a; background: #232529; user-select: none; border-right: 1px solid #323438; }
  td.code pre { margin: 0; padding: 1px 8px; white-space: pre-wrap; word-break: break-all; line-height: 1.5; direction: ltr; text-align: left; }
  .chg-l, .del { background: rgba(239, 68, 68, 0.14); }
  .chg-r, .add { background: rgba(16, 185, 129, 0.14); }
  .moved { background: rgba(15, 159, 154, 0.16); }
  .unimp { background: rgba(148, 163, 184, 0.08); color: #9da1a8; }
  .empty { background: repeating-linear-gradient(-45deg, #222428, #222428 6px, #1e1f22 6px, #1e1f22 12px); }
  mark.hl-l { background: rgba(239, 68, 68, 0.42); color: #fff; border-radius: 2px; }
  mark.hl-r { background: rgba(16, 185, 129, 0.42); color: #fff; border-radius: 2px; }
  .rc-summary { margin: 14px 20px; padding: 14px 16px; background: #25272b; border: 1px solid #393b40; border-radius: 8px; }
  .rc-summary-head { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 10px; margin-bottom: 10px; }
  .rc-summary h2 { margin: 0; font-size: 14px; font-weight: 600; color: #f1f5f9; }
  .rc-summary-pills { display: flex; flex-wrap: wrap; gap: 8px; font-size: 12px; }
  .rc-pill { padding: 2px 9px; border-radius: 999px; font-weight: 600; }
  .rc-pill-total { background: rgba(148, 163, 184, 0.16); color: #e2e8f0; }
  .rc-pill.rc-open, .rc-badge.rc-open { background: rgba(245, 158, 11, 0.2); color: #fbbf24; }
  .rc-pill.rc-resolved, .rc-badge.rc-resolved { background: rgba(16, 185, 129, 0.2); color: #34d399; }
  .rc-summary-table { width: 100%; border-collapse: collapse; table-layout: auto; font-family: inherit; font-size: 12px; }
  .rc-summary-table th { background: #1e1f22; color: #cbd5e1; padding: 6px 8px; border-bottom: 1px solid #393b40; text-align: left; }
  .rc-summary-table td { padding: 6px 8px; border-bottom: 1px solid #313338; vertical-align: top; }
  .rc-col-id, .rc-col-loc, .rc-col-st, .rc-col-time { white-space: nowrap; }
  .rc-col-body { white-space: pre-wrap; word-break: break-word; }
  .rc-jump { color: #60a5fa; text-decoration: none; }
  .rc-badge { display: inline-block; padding: 1px 7px; border-radius: 999px; font-size: 11px; font-weight: 600; }
  tr.review-row td { background: #1a1c20; padding: 6px 14px; border-bottom: 1px solid #323438; }
  .rc-thread { display: flex; flex-direction: column; gap: 6px; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif; }
  .rc-card { background: #262930; border: 1px solid #3a3d45; border-inline-start: 3px solid #f59e0b; border-radius: 6px; padding: 8px 10px; }
  .rc-card.rc-resolved { border-inline-start-color: #10b981; opacity: 0.9; }
  .rc-card-head { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; font-size: 11.5px; color: #9da1a8; margin-bottom: 4px; }
  .rc-author { color: #f1f5f9; }
  .rc-loc { padding: 1px 6px; border-radius: 4px; background: #1e2026; color: #cbd5e1; font-family: ui-monospace, Consolas, monospace; }
  .rc-id { color: #7e8490; font-family: ui-monospace, Consolas, monospace; }
  .rc-time { margin-inline-start: auto; color: #8c929d; }
  .rc-card-body { font-size: 12.5px; line-height: 1.5; color: #e5e7eb; white-space: pre-wrap; word-break: break-word; }
</style>
</head>
<body>
<header>
  <h1>${escapeHtmlWeb(clbl.textHeading)} — ${escapeHtmlWeb(title)}</h1>
  <div class="meta">
    <span>${escapeHtmlWeb(clbl.same)}: ${stats.sameLines}</span>
    <span>${escapeHtmlWeb(clbl.modified)}: ${stats.changedLines}</span>
    <span>${escapeHtmlWeb(clbl.leftOnly)}: ${stats.leftOnlyLines}</span>
    <span>${escapeHtmlWeb(clbl.rightOnly)}: ${stats.rightOnlyLines}</span>
    <span>${escapeHtmlWeb(clbl.hunks)}: ${stats.totalHunks}</span>
    ${reviewMetaHtml}
  </div>
</header>
${reviewSummaryHtml}
<table>
  <thead>
    <tr><th style="width:52px">#</th><th>${escapeHtmlWeb(leftTitle)}</th><th style="width:52px">#</th><th>${escapeHtmlWeb(rightTitle)}</th></tr>
  </thead>
  <tbody>
${rowsParts.join('\n')}
  </tbody>
</table>
</body>
</html>`;
}

/**
 * Generates a self-contained, print-friendly, XSS-safe single-column document redline HTML
 * report with embedded inline review comment threads and a sign-off summary table.
 */
export function exportDocumentRedlineHtmlWithCommentsWeb(
  leftTitle: string,
  rightTitle: string,
  diff: TextDiffResult,
  comments: ReportReviewCommentWeb[],
  locale?: string,
): string {
  const resolved = resolveReportLocaleWeb(locale);
  const lbl = pickLocaleStrings(REDLINE_LABELS, resolved.code);
  const clbl = pickLocaleStrings(REVIEW_COMMENT_LABELS, resolved.code);
  const list = Array.isArray(comments) ? comments : [];
  const rows = Array.isArray(diff?.rows) ? diff.rows : [];
  const stats = diff?.stats ?? {
    totalRows: rows.length,
    sameLines: 0,
    unimportantLines: 0,
    changedLines: 0,
    leftOnlyLines: 0,
    rightOnlyLines: 0,
    totalHunks: 0,
  };
  const cidx = list.length > 0 ? buildReviewCommentIndex(list) : null;
  const attached = new Array<boolean>(list.length).fill(false);

  const bodyLines: string[] = [];
  for (let i = 0; i < rows.length; i++) {
    const r = rows[i];
    const lnLeft = r.leftLineNo != null ? String(r.leftLineNo) : '';
    const lnRight = r.rightLineNo != null ? String(r.rightLineNo) : '';

    if (r.kind === 'equal') {
      const content = escapeHtmlWeb(r.leftText ?? r.rightText ?? '');
      bodyLines.push(
        `<div class="rl-line rl-eq"><span class="rl-bar"></span><span class="rl-ln">${lnLeft}</span><span class="rl-ln">${lnRight}</span><span class="rl-txt">${content || '&nbsp;'}</span></div>`,
      );
    } else if (r.kind === 'unimportant') {
      const content = escapeHtmlWeb(r.rightText ?? r.leftText ?? '');
      bodyLines.push(
        `<div class="rl-line rl-unimp"><span class="rl-bar"></span><span class="rl-ln">${lnLeft}</span><span class="rl-ln">${lnRight}</span><span class="rl-txt">${content || '&nbsp;'}</span></div>`,
      );
    } else if (r.kind === 'leftOnly') {
      const content = escapeHtmlWeb(r.leftText ?? '');
      bodyLines.push(
        `<div class="rl-line rl-rem"><span class="rl-bar"></span><span class="rl-ln">${lnLeft}</span><span class="rl-ln"></span><span class="rl-txt"><del class="rl-del">${content || '&nbsp;'}</del></span></div>`,
      );
    } else if (r.kind === 'rightOnly') {
      const content = escapeHtmlWeb(r.rightText ?? '');
      bodyLines.push(
        `<div class="rl-line rl-add"><span class="rl-bar"></span><span class="rl-ln"></span><span class="rl-ln">${lnRight}</span><span class="rl-txt"><ins class="rl-ins">${content || '&nbsp;'}</ins></span></div>`,
      );
    } else {
      const lt = r.leftText ?? '';
      const rt = r.rightText ?? '';
      const inlineHtml = renderInlineRedlineHtml(lt, rt);
      bodyLines.push(
        `<div class="rl-line rl-mod"><span class="rl-bar"></span><span class="rl-ln">${lnLeft}</span><span class="rl-ln">${lnRight}</span><span class="rl-txt">${inlineHtml || '&nbsp;'}</span></div>`,
      );
    }

    if (cidx) {
      const matched = cidx.matching(r.leftLineNo, r.rightLineNo);
      if (matched.length > 0) {
        const cards = renderInlineCommentCardsWeb(matched, list, attached, clbl, 'rl-review-card');
        bodyLines.push(
          `<aside class="rl-review-thread" aria-label="${escapeHtmlWeb(clbl.heading)}">${cards}</aside>`,
        );
      }
    }
  }

  const reviewSummaryHtml = renderReviewSummarySectionWeb(list, attached, clbl, 'rl-review-summary');
  const hasChanges =
    stats.changedLines > 0 || stats.leftOnlyLines > 0 || stats.rightOnlyLines > 0;
  const contentHtml =
    bodyLines.length > 0
      ? bodyLines.join('\n')
      : `<p class="rl-empty">${escapeHtmlWeb(lbl.noDifferences)}</p>`;
  const reviewStyles =
    list.length > 0
      ? `
.rl-review-summary{padding:16px 24px;border-bottom:1px solid var(--border);background:var(--bg)}
.rc-summary-head{display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;gap:10px;margin-bottom:10px}
.rl-review-summary h2{margin:0;font-size:15px}
.rc-summary-pills{display:flex;flex-wrap:wrap;gap:8px;font-size:12px}
.rc-pill{padding:2px 9px;border-radius:999px;font-weight:600}
.rc-pill-total{background:var(--border);color:var(--ink)}
.rc-pill.rc-open,.rc-badge.rc-open{background:#fef3c7;color:#92400e}
.rc-pill.rc-resolved,.rc-badge.rc-resolved{background:#d1fae5;color:#065f46}
.rc-summary-table{width:100%;border-collapse:collapse;font-size:12.5px}
.rc-summary-table th,.rc-summary-table td{padding:6px 8px;border-bottom:1px solid var(--border);text-align:left;vertical-align:top}
.rc-col-body{white-space:pre-wrap;word-break:break-word}
.rc-jump{color:#2563eb;text-decoration:none;font-weight:600}
.rc-badge{display:inline-block;padding:1px 7px;border-radius:999px;font-size:11px;font-weight:600}
.rl-review-thread{margin:4px 20px 8px 104px;display:flex;flex-direction:column;gap:6px}
.rl-review-card{background:#fffbeb;border:1px solid #fde68a;border-inline-start:3px solid #d97706;border-radius:6px;padding:8px 12px;break-inside:avoid}
.rl-review-card.rc-resolved{background:#f0fdf4;border-color:#bbf7d0;border-inline-start-color:#059669}
.rc-card-head{display:flex;flex-wrap:wrap;align-items:center;gap:8px;font-size:11.5px;color:var(--muted);margin-bottom:4px}
.rc-author{color:var(--ink)}
.rc-time{margin-inline-start:auto}
.rc-card-body{font-size:13px;line-height:1.5;white-space:pre-wrap;word-break:break-word}`
      : '';

  return `<!DOCTYPE html>
<html lang="${resolved.htmlLang}" dir="${resolved.htmlDir}">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escapeHtmlWeb(lbl.title)}</title>
<style>
:root{--bg:#f8fafc;--card:#ffffff;--ink:#0f172a;--muted:#64748b;--border:#e2e8f0;--del-bg:#fee2e2;--del-ink:#b91c1c;--ins-bg:#dcfce7;--ins-ink:#15803d;--mod-bar:#d97706;--unimp-bg:#f1f5f9;--unimp-ink:#64748b}
@media (prefers-color-scheme:dark){:root{--bg:#111318;--card:#181b22;--ink:#e2e8f0;--muted:#94a3b8;--border:#2b3040;--del-bg:rgba(239,68,68,.2);--del-ink:#fca5a5;--ins-bg:rgba(34,197,94,.2);--ins-ink:#86efac;--mod-bar:#f59e0b;--unimp-bg:#1e222c;--unimp-ink:#94a3b8}}
*{box-sizing:border-box}
body{margin:0;padding:24px;background:var(--bg);color:var(--ink);font-family:-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;line-height:1.6}
.rl-wrap{max-width:1024px;margin:0 auto;background:var(--card);border:1px solid var(--border);border-radius:10px;overflow:hidden}
.rl-head{padding:20px 24px;border-bottom:1px solid var(--border)}
.rl-head h1{margin:0 0 10px 0;font-size:20px}
.rl-meta{display:grid;grid-template-columns:repeat(auto-fit,minmax(240px,1fr));gap:8px 16px;font-size:13px;color:var(--muted);margin-bottom:14px}
.rl-meta strong{color:var(--ink)}
.rl-cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(120px,1fr));gap:10px}
.rl-card{padding:10px 12px;border:1px solid var(--border);border-radius:8px;background:var(--bg)}
.rl-card-val{font-size:18px;font-weight:700}
.rl-card-lbl{font-size:12px;color:var(--muted)}
.rl-card.add .rl-card-val{color:var(--ins-ink)}
.rl-card.rem .rl-card-val{color:var(--del-ink)}
.rl-card.mod .rl-card-val{color:var(--mod-bar)}
.rl-legend{display:flex;flex-wrap:wrap;gap:14px;padding:10px 24px;border-bottom:1px solid var(--border);font-size:12.5px;color:var(--muted)}
.rl-doc{padding:12px 0;font-size:14px}
.rl-line{display:grid;grid-template-columns:4px 44px 44px 1fr;gap:0 10px;padding:2px 20px 2px 0;align-items:baseline;break-inside:avoid}
.rl-bar{align-self:stretch;border-radius:2px}
.rl-rem .rl-bar{background:var(--del-ink)}
.rl-add .rl-bar{background:var(--ins-ink)}
.rl-mod .rl-bar{background:var(--mod-bar)}
.rl-unimp{background:var(--unimp-bg);color:var(--unimp-ink)}
.rl-ln{text-align:right;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:11.5px;color:var(--muted);user-select:none}
.rl-txt{white-space:pre-wrap;word-break:break-word}
del.rl-del{background:var(--del-bg);color:var(--del-ink);text-decoration:line-through;padding:0 2px;border-radius:2px}
ins.rl-ins{background:var(--ins-bg);color:var(--ins-ink);text-decoration:underline;text-underline-offset:2px;padding:0 2px;border-radius:2px}
.rl-empty{padding:24px;text-align:center;color:var(--muted)}${reviewStyles}
@media print{body{background:#fff;color:#000;padding:0}.rl-wrap{border:none;max-width:none}.rl-head,.rl-legend{background:#fff}del.rl-del{background:#fee2e2;color:#991b1b}ins.rl-ins{background:#dcfce7;color:#166534}}
</style>
</head>
<body>
<div class="rl-wrap">
  <header class="rl-head">
    <h1>${escapeHtmlWeb(lbl.title)}</h1>
    <div class="rl-meta">
      <div><strong>${escapeHtmlWeb(lbl.originalLabel)}:</strong> ${escapeHtmlWeb(leftTitle)}</div>
      <div><strong>${escapeHtmlWeb(lbl.revisedLabel)}:</strong> ${escapeHtmlWeb(rightTitle)}</div>
    </div>
    <div class="rl-cards">
      <div class="rl-card add"><div class="rl-card-val">${stats.rightOnlyLines}</div><div class="rl-card-lbl">${escapeHtmlWeb(lbl.added)}</div></div>
      <div class="rl-card rem"><div class="rl-card-val">${stats.leftOnlyLines}</div><div class="rl-card-lbl">${escapeHtmlWeb(lbl.removed)}</div></div>
      <div class="rl-card mod"><div class="rl-card-val">${stats.changedLines}</div><div class="rl-card-lbl">${escapeHtmlWeb(lbl.modified)}</div></div>
      <div class="rl-card"><div class="rl-card-val">${stats.unimportantLines}</div><div class="rl-card-lbl">${escapeHtmlWeb(lbl.unimportant)}</div></div>
      <div class="rl-card"><div class="rl-card-val">${stats.sameLines}</div><div class="rl-card-lbl">${escapeHtmlWeb(lbl.unchanged)}</div></div>
      <div class="rl-card"><div class="rl-card-val">${stats.totalHunks}</div><div class="rl-card-lbl">${escapeHtmlWeb(lbl.hunks)}</div></div>
    </div>
  </header>
  ${reviewSummaryHtml}
  <div class="rl-legend">
    <span><del class="rl-del">${escapeHtmlWeb(lbl.legendRemoved)}</del></span>
    <span><ins class="rl-ins">${escapeHtmlWeb(lbl.legendAdded)}</ins></span>
    <span>${escapeHtmlWeb(lbl.legendUnimportant)}</span>${hasChanges ? '' : `<span>· ${escapeHtmlWeb(lbl.noDifferences)}</span>`}
  </div>
  <main class="rl-doc">
${contentHtml}
  </main>
</div>
</body>
</html>`;
}

// ============================================================================
// Regex Capture-Group Replacement Helper (v1.13.0)
// ============================================================================

const MAX_REPLACE_QUERY_LEN_WEB = 4_096;
const MAX_REPLACE_PREVIEW_SAMPLES_WEB = 20;

export interface RegexReplaceResultWeb {
  text: string;
  replacementCount: number;
  previewSamples: Array<[number, string, string]>;
}

function expandCaptureTemplateWeb(match: RegExpExecArray, template: string): string {
  const len = template.length;
  let out = '';
  let i = 0;

  while (i < len) {
    if (template[i] !== '$') {
      out += template[i++];
      continue;
    }
    if (i + 1 >= len) {
      out += '$';
      break;
    }
    const next = template[i + 1];
    if (next === '$') {
      out += '$';
      i += 2;
    } else if (next === '&' || next === '0') {
      out += match[0] ?? '';
      i += 2;
    } else if (next >= '1' && next <= '9') {
      const d1 = next.charCodeAt(0) - 48;
      if (i + 2 < len && template[i + 2] >= '0' && template[i + 2] <= '9') {
        const d2 = template.charCodeAt(i + 2) - 48;
        const twoDigit = d1 * 10 + d2;
        if (twoDigit < match.length) {
          out += match[twoDigit] ?? '';
          i += 3;
          continue;
        }
      }
      if (d1 < match.length) {
        out += match[d1] ?? '';
      }
      i += 2;
    } else if (next === '{') {
      const close = template.indexOf('}', i + 2);
      if (close > i + 2) {
        const inner = template.slice(i + 2, close);
        if (/^\d+$/.test(inner)) {
          const idx = Number.parseInt(inner, 10);
          if (idx < match.length) out += match[idx] ?? '';
        } else if (match.groups && Object.prototype.hasOwnProperty.call(match.groups, inner)) {
          out += match.groups[inner] ?? '';
        }
        i = close + 1;
        continue;
      }
      out += '$';
      i += 1;
    } else {
      out += '$';
      i += 1;
    }
  }
  return out;
}

function lineStartOffsetWeb(text: string, pos: number): number {
  const idx = text.lastIndexOf('\n', Math.max(0, pos - 1));
  return idx >= 0 ? idx + 1 : 0;
}

function lineEndOffsetWeb(text: string, pos: number): number {
  const nl = text.indexOf('\n', pos);
  const rel = nl >= 0 ? nl : text.length;
  if (rel > pos && text.charCodeAt(rel - 1) === 13) return rel - 1;
  return rel;
}

function countNewlinesInSlice(text: string, start: number, end: number): number {
  let n = 0;
  for (let i = start; i < end; i++) {
    if (text.charCodeAt(i) === 10) n++;
  }
  return n;
}

/**
 * Replaces occurrences of `query` in `text` with `replacement`, supporting `$1..$9`, `$0`/`$&`,
 * `${1}`/`${name}`, and `$$` capture expansion in regex mode, ReDoS protection, whole-word and
 * multiline (CRLF-aware) matching, and up to 20 `[lineNo, before, after]` preview samples.
 */
export function replaceTextWithCapturesWeb(
  text: string,
  query: string,
  replacement: string,
  caseSensitive = true,
  isRegex = false,
  wholeWord = false,
  multiline = false,
): RegexReplaceResultWeb {
  if (!query) {
    throw new Error('Search pattern cannot be empty');
  }
  if (query.length > MAX_REPLACE_QUERY_LEN_WEB) {
    throw new Error(`Search pattern exceeds maximum length (${MAX_REPLACE_QUERY_LEN_WEB} chars)`);
  }

  if (isRegex) {
    const unsafeReason = isPotentiallyUnsafeRegex(query, MAX_REPLACE_QUERY_LEN_WEB);
    if (unsafeReason !== null) {
      throw new Error(`Invalid search pattern: ${unsafeReason}`);
    }
  }

  let basePattern = isRegex ? query : escapeRegexLiteral(query);
  // CRLF-aware multiline `$` handling (so `foo$` matches before `\r\n` as well as `\n`).
  if (isRegex && multiline) {
    let rewritten = '';
    let inClass = false;
    for (let i = 0; i < basePattern.length; i++) {
      const ch = basePattern[i];
      if (ch === '\\' && i + 1 < basePattern.length) {
        rewritten += ch + basePattern[i + 1];
        i++;
        continue;
      }
      if (inClass) {
        if (ch === ']') inClass = false;
        rewritten += ch;
        continue;
      }
      if (ch === '[') {
        inClass = true;
        rewritten += ch;
        continue;
      }
      if (ch === '$') {
        rewritten += '(?=\\r?\\n|$)';
      } else {
        rewritten += ch;
      }
    }
    basePattern = rewritten;
  }

  const finalPattern = wholeWord ? `\\b(?:${basePattern})\\b` : basePattern;
  const flags = `g${caseSensitive ? '' : 'i'}${multiline ? 'm' : ''}`;
  let re: RegExp;
  try {
    re = new RegExp(finalPattern, flags);
  } catch (err) {
    throw new Error(`Invalid search pattern: ${err instanceof Error ? err.message : String(err)}`);
  }

  interface PreviewWindow {
    lineNo: number;
    inStart: number;
    inEnd: number;
    outStart: number;
  }

  let output = '';
  const previewSamples: Array<[number, string, string]> = [];
  let replacementCount = 0;
  let lastEnd = 0;
  let lineCursor = 0;
  let currentLineNo = 1;
  let openWindow: PreviewWindow | null = null;

  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    const start = m.index;
    const end = start + m[0].length;
    replacementCount++;

    if (openWindow && start > openWindow.inEnd) {
      output += text.slice(lastEnd, openWindow.inEnd);
      lastEnd = openWindow.inEnd;
      previewSamples.push([
        openWindow.lineNo,
        text.slice(openWindow.inStart, openWindow.inEnd),
        output.slice(openWindow.outStart),
      ]);
      openWindow = null;
    }

    if (openWindow) {
      const matchLineEnd = lineEndOffsetWeb(text, end);
      if (matchLineEnd > openWindow.inEnd) openWindow.inEnd = matchLineEnd;
    } else if (previewSamples.length < MAX_REPLACE_PREVIEW_SAMPLES_WEB) {
      const ls = Math.max(lastEnd, lineStartOffsetWeb(text, start));
      const le = lineEndOffsetWeb(text, end);
      output += text.slice(lastEnd, ls);
      lastEnd = ls;
      if (ls > lineCursor) {
        currentLineNo += countNewlinesInSlice(text, lineCursor, ls);
        lineCursor = ls;
      }
      openWindow = {
        lineNo: currentLineNo,
        inStart: ls,
        inEnd: le,
        outStart: output.length,
      };
    }

    output += text.slice(lastEnd, start);
    output += isRegex ? expandCaptureTemplateWeb(m, replacement) : replacement;
    lastEnd = end;

    if (m[0].length === 0) {
      re.lastIndex = start + 1;
      if (re.lastIndex > text.length) break;
    }
  }

  if (replacementCount === 0) {
    return { text, replacementCount: 0, previewSamples: [] };
  }

  if (openWindow) {
    output += text.slice(lastEnd, openWindow.inEnd);
    lastEnd = openWindow.inEnd;
    previewSamples.push([
      openWindow.lineNo,
      text.slice(openWindow.inStart, openWindow.inEnd),
      output.slice(openWindow.outStart),
    ]);
  }
  output += text.slice(lastEnd);

  return { text: output, replacementCount, previewSamples };
}

// ============================================================================
// Document Structure Metadata Inspector & Diff (v1.13.0)
// ============================================================================

const DOC_STRUCT_MAX_HEADINGS = 5_000;
const DOC_STRUCT_MAX_LINKS = 5_000;
const DOC_STRUCT_MAX_IMAGES = 4_000;
const DOC_STRUCT_LINES_PER_PAGE = 45;

export interface DocumentHeadingWeb {
  level: number;
  text: string;
}

export interface DocumentStructureInfoWeb {
  path: string;
  format: string;
  wordCount: number;
  charCount: number;
  lineCount: number;
  paragraphCount: number;
  pageCount: number;
  tableCount: number;
  imageCount: number;
  commentCount: number;
  author: string | null;
  title: string | null;
  headings: DocumentHeadingWeb[];
  hyperlinks: string[];
  imageHashes: string[];
}

export interface DocumentMetricDiffWeb {
  key: string;
  leftValue: string;
  rightValue: string;
  changed: boolean;
}

export interface DocumentStructureCompareWeb {
  left: DocumentStructureInfoWeb;
  right: DocumentStructureInfoWeb;
  metrics: DocumentMetricDiffWeb[];
  addedHeadings: DocumentHeadingWeb[];
  removedHeadings: DocumentHeadingWeb[];
  addedLinks: string[];
  removedLinks: string[];
  addedImages: string[];
  removedImages: string[];
}

function detectDocStructureFormatWeb(path: string): string {
  const clean = path.trim();
  const dot = clean.lastIndexOf('.');
  if (dot < 0) return 'txt';
  const ext = clean.slice(dot + 1).toLowerCase();
  if (ext === 'md' || ext === 'markdown' || ext === 'mdx') return 'md';
  if (
    ext === 'docx' ||
    ext === 'doc' ||
    ext === 'pptx' ||
    ext === 'ppt' ||
    ext === 'pdf' ||
    ext === 'ofd' ||
    ext === 'epub' ||
    ext === 'odt' ||
    ext === 'odp' ||
    ext === 'rtf'
  ) {
    return ext;
  }
  return 'txt';
}

function isDocCjkChar(cp: number): boolean {
  return (
    (cp >= 0x3400 && cp <= 0x4dbf) ||
    (cp >= 0x4e00 && cp <= 0x9fff) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0x3040 && cp <= 0x30ff) ||
    (cp >= 0xac00 && cp <= 0xd7af) ||
    (cp >= 0x20000 && cp <= 0x2fa1f)
  );
}

function countWordsCjkAwareWeb(text: string): number {
  let words = 0;
  let inToken = false;
  for (const ch of text) {
    const cp = ch.codePointAt(0) ?? 0;
    if (isDocCjkChar(cp)) {
      if (inToken) {
        words++;
        inToken = false;
      }
      words++;
    } else if (/[\p{L}\p{N}]/u.test(ch) || (inToken && (ch === "'" || ch === '-' || ch === '_'))) {
      inToken = true;
    } else if (inToken) {
      words++;
      inToken = false;
    }
  }
  if (inToken) words++;
  return words;
}

function computeBasicDocTextMetricsWeb(normalized: string): {
  wordCount: number;
  charCount: number;
  lineCount: number;
  paragraphCount: number;
} {
  const wordCount = countWordsCjkAwareWeb(normalized);
  let charCount = 0;
  for (const _ch of normalized) charCount++;
  const lines = normalized.length === 0 ? [] : normalized.split('\n');
  const lineCount =
    lines.length > 0 && lines[lines.length - 1] === '' ? lines.length - 1 : lines.length;
  let paragraphCount = 0;
  let inPara = false;
  for (const line of lines) {
    if (!line.trim()) {
      inPara = false;
    } else if (!inPara) {
      paragraphCount++;
      inPara = true;
    }
  }
  return { wordCount, charCount, lineCount, paragraphCount };
}

function sha256TextSyncWeb(raw: string): string {
  const hasher = new StreamingSha256();
  hasher.update(encUtf8(raw));
  return hasher.digestHex();
}

function pushUniqueDocLinkWeb(links: string[], seen: Set<string>, raw: string): void {
  if (links.length >= DOC_STRUCT_MAX_LINKS) return;
  const cleaned = raw
    .trim()
    .replace(/^[<>"']+|[<>"']+$/g, '')
    .replace(/[.,;)\]}]+$/g, '');
  if (!cleaned || cleaned === '#') return;
  if (!seen.has(cleaned)) {
    seen.add(cleaned);
    links.push(cleaned);
  }
}

function collectPlainDocUrlsWeb(text: string, links: string[], seen: Set<string>): void {
  const re = /(?:https?:\/\/|mailto:)[^\s<>"'()[\]{}]+/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    const val = m[0];
    if (val.length > 8 || (val.startsWith('mailto:') && val.length > 7)) {
      pushUniqueDocLinkWeb(links, seen, val);
    }
  }
}

function pushDocHeadingWeb(headings: DocumentHeadingWeb[], level: number, raw: string): void {
  if (headings.length >= DOC_STRUCT_MAX_HEADINGS) return;
  const text = raw.trim().replace(/\s+/g, ' ');
  if (!text) return;
  headings.push({ level: Math.max(1, Math.min(6, level)), text });
}

function parseMdFrontmatterWeb(text: string): {
  author: string | null;
  title: string | null;
  body: string;
} {
  const rest = text.startsWith('\uFEFF') ? text.slice(1) : text;
  let afterOpen: string | null = null;
  if (rest.startsWith('---\r\n')) afterOpen = rest.slice(5);
  else if (rest.startsWith('---\n')) afterOpen = rest.slice(4);
  if (afterOpen === null) return { author: null, title: null, body: text };

  let author: string | null = null;
  let title: string | null = null;
  let offset = 0;
  const lines = afterOpen.split('\n');
  for (let i = 0; i < lines.length; i++) {
    const rawLine = lines[i];
    offset += rawLine.length + (i < lines.length - 1 ? 1 : 0);
    const trimmed = rawLine.trim();
    if (trimmed === '---' || trimmed === '...') {
      return { author, title, body: afterOpen.slice(offset) };
    }
    const colon = trimmed.indexOf(':');
    if (colon > 0) {
      const key = trimmed.slice(0, colon).trim().toLowerCase();
      const val = trimmed
        .slice(colon + 1)
        .trim()
        .replace(/^["']+|["']+$/g, '')
        .trim();
      if (val) {
        if (key === 'title' && title === null) title = val;
        else if (key === 'author' && author === null) author = val;
      }
    }
  }
  return { author: null, title: null, body: text };
}

function isMdTableSeparatorWeb(line: string): boolean {
  const trimmed = line.trim();
  if (!trimmed.includes('-') || !trimmed.includes('|')) return false;
  const cells = trimmed
    .replace(/^\|+|\|+$/g, '')
    .split('|')
    .map((c) => c.trim());
  return (
    cells.length > 0 &&
    cells.every((cell) => cell.length > 0 && /^[-:\s]+$/.test(cell) && cell.includes('-'))
  );
}

/**
 * Inspects a document's text representation (Markdown, plain text, or extracted document text)
 * and extracts structural metadata matching the desktop engine `DocumentStructureInfo` DTO.
 */
export function inspectDocumentStructureTextWeb(
  path: string,
  text: string,
): DocumentStructureInfoWeb {
  const format = detectDocStructureFormatWeb(path);
  const isMd = format === 'md';
  const fm = isMd ? parseMdFrontmatterWeb(text) : { author: null, title: null, body: text };
  const normalized = fm.body.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
  const lines = normalized.split('\n');

  const headings: DocumentHeadingWeb[] = [];
  const hyperlinks: string[] = [];
  const seenLinks = new Set<string>();
  const imageHashes: string[] = [];
  let tableCount = 0;

  if (isMd) {
    let inFence = false;
    let fenceMarker = '';
    let inTable = false;

    for (let idx = 0; idx < lines.length; idx++) {
      const line = lines[idx];
      const trimmed = line.trim();
      if (trimmed.startsWith('```') || trimmed.startsWith('~~~')) {
        const marker = trimmed.slice(0, 3);
        if (!inFence) {
          inFence = true;
          fenceMarker = marker;
          inTable = false;
          continue;
        }
        if (marker === fenceMarker) {
          inFence = false;
          fenceMarker = '';
          continue;
        }
      }
      if (inFence) continue;

      if (trimmed.startsWith('#')) {
        let hashes = 0;
        while (hashes < trimmed.length && trimmed[hashes] === '#') hashes++;
        if (
          hashes >= 1 &&
          hashes <= 6 &&
          hashes < trimmed.length &&
          (trimmed[hashes] === ' ' || trimmed[hashes] === '\t')
        ) {
          const hText = trimmed.slice(hashes).trim().replace(/#+$/, '').trim();
          pushDocHeadingWeb(headings, hashes, hText);
          inTable = false;
          continue;
        }
      }

      if (
        idx > 0 &&
        trimmed.length >= 3 &&
        (/^=+$/.test(trimmed) || /^-+$/.test(trimmed))
      ) {
        const prev = lines[idx - 1].trim();
        if (prev && !prev.startsWith('#') && !prev.startsWith('|')) {
          pushDocHeadingWeb(headings, trimmed[0] === '=' ? 1 : 2, prev);
          inTable = false;
          continue;
        }
      }

      if (!inTable && trimmed.includes('|') && idx + 1 < lines.length && isMdTableSeparatorWeb(lines[idx + 1])) {
        tableCount++;
        inTable = true;
      } else if (inTable && !trimmed.includes('|')) {
        inTable = false;
      }

      // Extract Markdown links & images
      let i = 0;
      while (i < line.length) {
        const isImg = line[i] === '!' && i + 1 < line.length && line[i + 1] === '[';
        const isLink = line[i] === '[';
        if (isImg || isLink) {
          const bStart = isImg ? i + 1 : i;
          const bClose = line.indexOf(']', bStart + 1);
          if (bClose >= 0 && line[bClose + 1] === '(') {
            const pClose = line.indexOf(')', bClose + 2);
            if (pClose >= 0) {
              const rawTarget = line.slice(bClose + 2, pClose).trim();
              const target = (rawTarget.split(/\s+/)[0] ?? '').replace(/^<|>$/g, '');
              if (target) {
                if (isImg) {
                  if (imageHashes.length < DOC_STRUCT_MAX_IMAGES) {
                    imageHashes.push(sha256TextSyncWeb(target));
                  }
                } else {
                  pushUniqueDocLinkWeb(hyperlinks, seenLinks, target);
                }
              }
              i = pClose + 1;
              continue;
            }
          }
        }
        i++;
      }

      const imgTagRe = /<img\b[^>]*\bsrc\s*=\s*["']([^"']+)["']/gi;
      let imgMatch: RegExpExecArray | null;
      while ((imgMatch = imgTagRe.exec(line)) !== null) {
        const src = imgMatch[1].trim();
        if (src && imageHashes.length < DOC_STRUCT_MAX_IMAGES) {
          imageHashes.push(sha256TextSyncWeb(src));
        }
      }

      collectPlainDocUrlsWeb(line, hyperlinks, seenLinks);
    }
  } else {
    for (const rawLine of lines) {
      const trimmed = rawLine.trim();
      if (!trimmed || trimmed.length > 140) continue;
      if (trimmed.startsWith('#')) {
        let hashes = 0;
        while (hashes < trimmed.length && trimmed[hashes] === '#') hashes++;
        if (hashes >= 1 && hashes <= 6 && trimmed[hashes] === ' ') {
          pushDocHeadingWeb(headings, hashes, trimmed.slice(hashes + 1));
          continue;
        }
      }
      if (trimmed.startsWith('--- ') && trimmed.endsWith(' ---') && trimmed.length > 8) {
        const inner = trimmed.slice(4, -4);
        const low = inner.toLowerCase();
        if (low.startsWith('chapter ') || low.startsWith('slide ')) {
          pushDocHeadingWeb(headings, 2, inner);
        }
      }
    }
    collectPlainDocUrlsWeb(normalized, hyperlinks, seenLinks);
  }

  let commentCount = 0;
  if (isMd) {
    let idx = normalized.indexOf('<!--');
    while (idx >= 0) {
      commentCount++;
      idx = normalized.indexOf('<!--', idx + 4);
    }
  }

  imageHashes.sort();
  const { wordCount, charCount, lineCount, paragraphCount } =
    computeBasicDocTextMetricsWeb(normalized);
  const pageCount =
    lineCount === 0 ? 0 : Math.max(1, Math.ceil(lineCount / DOC_STRUCT_LINES_PER_PAGE));

  return {
    path,
    format,
    wordCount,
    charCount,
    lineCount,
    paragraphCount,
    pageCount,
    tableCount,
    imageCount: imageHashes.length,
    commentCount,
    author: fm.author,
    title: fm.title,
    headings,
    hyperlinks,
    imageHashes,
  };
}

function multisetDiffByKey<T>(
  left: T[],
  right: T[],
  keyFn: (item: T) => string,
): { added: T[]; removed: T[] } {
  const leftCounts = new Map<string, number>();
  for (const item of left) {
    const k = keyFn(item);
    leftCounts.set(k, (leftCounts.get(k) ?? 0) + 1);
  }
  const added: T[] = [];
  for (const item of right) {
    const k = keyFn(item);
    const cnt = leftCounts.get(k) ?? 0;
    if (cnt > 0) leftCounts.set(k, cnt - 1);
    else added.push(item);
  }

  const rightCounts = new Map<string, number>();
  for (const item of right) {
    const k = keyFn(item);
    rightCounts.set(k, (rightCounts.get(k) ?? 0) + 1);
  }
  const removed: T[] = [];
  for (const item of left) {
    const k = keyFn(item);
    const cnt = rightCounts.get(k) ?? 0;
    if (cnt > 0) rightCounts.set(k, cnt - 1);
    else removed.push(item);
  }

  return { added, removed };
}

/**
 * Compares structural metadata of two documents (metrics, added/removed headings, links, and
 * image digests) matching the desktop engine `DocumentStructureCompare` DTO.
 */
export function compareDocumentStructuresWeb(
  leftPath: string,
  leftText: string,
  rightPath: string,
  rightText: string,
): DocumentStructureCompareWeb {
  const left = inspectDocumentStructureTextWeb(leftPath, leftText);
  const right = inspectDocumentStructureTextWeb(rightPath, rightText);

  const makeRow = (key: string, lv: string, rv: string): DocumentMetricDiffWeb => ({
    key,
    leftValue: lv,
    rightValue: rv,
    changed: lv !== rv,
  });

  const metrics: DocumentMetricDiffWeb[] = [
    makeRow('format', left.format, right.format),
    makeRow('title', left.title ?? '', right.title ?? ''),
    makeRow('author', left.author ?? '', right.author ?? ''),
    makeRow('pageCount', String(left.pageCount), String(right.pageCount)),
    makeRow('wordCount', String(left.wordCount), String(right.wordCount)),
    makeRow('charCount', String(left.charCount), String(right.charCount)),
    makeRow('lineCount', String(left.lineCount), String(right.lineCount)),
    makeRow('paragraphCount', String(left.paragraphCount), String(right.paragraphCount)),
    makeRow('headingCount', String(left.headings.length), String(right.headings.length)),
    makeRow('tableCount', String(left.tableCount), String(right.tableCount)),
    makeRow('imageCount', String(left.imageCount), String(right.imageCount)),
    makeRow('hyperlinkCount', String(left.hyperlinks.length), String(right.hyperlinks.length)),
    makeRow('commentCount', String(left.commentCount), String(right.commentCount)),
  ];

  const headingDiff = multisetDiffByKey(
    left.headings,
    right.headings,
    (h) => `${h.level}\u0000${h.text}`,
  );
  const linkDiff = multisetDiffByKey(left.hyperlinks, right.hyperlinks, (s) => s);
  const imgDiff = multisetDiffByKey(left.imageHashes, right.imageHashes, (s) => s);

  return {
    left,
    right,
    metrics,
    addedHeadings: headingDiff.added,
    removedHeadings: headingDiff.removed,
    addedLinks: linkDiff.added,
    removedLinks: linkDiff.removed,
    addedImages: imgDiff.added,
    removedImages: imgDiff.removed,
  };
}

export {
  compareCrossFormatConfigsWeb,
  detectConfigFormatWeb,
  parseConfigValueWeb,
  renderCanonicalJsonWeb,
  type ConfigFormatWeb,
  type ConfigValueWeb,
  type CrossFormatChangeKindWeb,
  type CrossFormatCompareResultWeb,
  type CrossFormatDiffEntryWeb,
} from './crossFormatWeb';


