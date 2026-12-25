import type {
  AlignedDiffRow,
  DiffHunkSummary,
  TextDiffOptions,
  TextDiffResult,
  TextDiffStats,
} from '../api/types';
import { compileSafeRegex } from './safeRegex';

export interface MovedBlock {
  id: number;
  leftStartLine: number;
  rightStartLine: number;
  lineCount: number;
  leftStartRow: number;
  leftEndRow: number;
  rightStartRow: number;
  rightEndRow: number;
}

export type ExtendedDiffOptions = TextDiffOptions & {
  wordLevelInline?: boolean;
  ignoreNumbers?: boolean;
  detectMoved?: boolean;
  movedMinLines?: number;
};

export type ExtendedDiffRow = AlignedDiffRow & {
  leftMovedId?: number | null;
  rightMovedId?: number | null;
};

export type ExtendedDiffHunk = DiffHunkSummary & {
  movedId?: number | null;
};

export type ExtendedDiffStats = TextDiffStats & {
  movedLines?: number;
};

export type ExtendedTextDiffResult = Omit<TextDiffResult, 'rows' | 'hunks' | 'stats'> & {
  rows: ExtendedDiffRow[];
  hunks: ExtendedDiffHunk[];
  stats: ExtendedDiffStats;
  movedBlocks?: MovedBlock[];
  approximate?: boolean;
};

const MAX_BUCKET = 32;

function hasClosingQuote(line: string, start: number, quote: string): boolean {
  let idx = line.indexOf(quote, start);
  while (idx >= 0) {
    // Count preceding consecutive backslashes to check if escaped
    let bs = 0;
    let k = idx - 1;
    while (k >= start && line.charCodeAt(k) === 92) {
      bs++;
      k--;
    }
    if ((bs & 1) === 0) return true;
    idx = line.indexOf(quote, idx + 1);
  }
  return false;
}

function stripCommentsSimple(line: string): string {
  const trimmed = line.trimStart();
  if (trimmed.startsWith('//') || trimmed.startsWith('#') || trimmed.startsWith('--')) {
    return '';
  }
  let out = '';
  let quote: string | null = null;
  let stripped = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (quote) {
      out += ch;
      if (ch === '\\' && i + 1 < line.length) {
        out += line[++i];
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }
    if ((ch === '"' || ch === "'") && hasClosingQuote(line, i + 1, ch)) {
      quote = ch;
      out += ch;
    } else if (ch === '/' && line[i + 1] === '/') {
      stripped = true;
      break;
    } else if (ch === '/' && line[i + 1] === '*') {
      stripped = true;
      const close = line.indexOf('*/', i + 2);
      if (close < 0) break;
      i = close + 1;
    } else if (ch === '#' && (i === 0 || /\s/.test(line[i - 1]))) {
      stripped = true;
      break;
    } else if (
      ch === '-' &&
      line[i + 1] === '-' &&
      (i === 0 || /\s/.test(line[i - 1])) &&
      (i + 2 === line.length || /\s/.test(line[i + 2]))
    ) {
      stripped = true;
      break;
    } else {
      out += ch;
    }
  }
  return stripped ? out.trimEnd() : out;
}

function normalizeLine(line: string, opts: ExtendedDiffOptions, regexes: RegExp[]): string {
  let s = opts.ignoreLineEndings ? line.replace(/\r$/, '') : line;
  if (opts.ignoreComments) s = stripCommentsSimple(s);
  if (opts.ignoreNumbers) s = s.replace(/\d+/g, '#');
  for (const re of regexes) s = s.replace(re, '');
  switch (opts.whitespace) {
    case 'ignoreLeading':
      s = s.trimStart();
      break;
    case 'ignoreTrailing':
      s = s.trimEnd();
      break;
    case 'ignoreChanges':
      s = s.replace(/\s+/g, ' ').trim();
      break;
    case 'ignoreAll':
      s = s.replace(/\s+/g, '');
      break;
    default:
      break;
  }
  if (opts.ignoreCase) s = s.toLowerCase();
  return s;
}

interface CandLine {
  rowIndex: number;
  lineNo: number;
  key: string;
}

function collectSegments(
  rows: ExtendedDiffRow[],
  opts: ExtendedDiffOptions,
  regexes: RegExp[],
  isLeft: boolean,
): CandLine[][] {
  const segments: CandLine[][] = [];
  let current: CandLine[] = [];
  for (const row of rows) {
    const eligible = row.kind === 'changed' || row.kind === 'leftOnly' || row.kind === 'rightOnly';
    const text = isLeft ? row.leftText : row.rightText;
    const lineNo = isLeft ? row.leftLineNo : row.rightLineNo;
    if (eligible && text != null && lineNo != null) {
      current.push({
        rowIndex: row.rowIndex,
        lineNo,
        key: normalizeLine(text, opts, regexes),
      });
    } else if (current.length > 0) {
      segments.push(current);
      current = [];
    }
  }
  if (current.length > 0) segments.push(current);
  return segments;
}

function windowKey(seg: CandLine[], start: number, len: number): string {
  let out = '';
  for (let i = 0; i < len; i++) {
    if (i > 0) out += '\u0000';
    out += seg[start + i].key;
  }
  return out;
}

/**
 * Client-side moved-block detector matching `cleardiff-diff::text::detect_moved_blocks`.
 * Used by web/HarmonyOS fallback (`diffTextsWeb`) and defensively by views when backend
 * output does not yet contain `movedBlocks`.
 */
export function annotateMovedBlocks(
  result: TextDiffResult,
  options: ExtendedDiffOptions,
): ExtendedTextDiffResult {
  const ext = result as ExtendedTextDiffResult;
  if (!options.detectMoved) {
    if (ext.movedBlocks == null) ext.movedBlocks = [];
    if (ext.stats.movedLines == null) ext.stats.movedLines = 0;
    return ext;
  }
  // If Rust already computed movedBlocks, keep as-is.
  if (Array.isArray(ext.movedBlocks)) {
    return ext;
  }

  const minLen = Math.max(1, options.movedMinLines ?? 3);
  const seedLen = Math.min(minLen, 32);
  const regexes: RegExp[] = [];
  for (const pat of options.unimportantRegexes ?? []) {
    const re = compileSafeRegex(pat, 'g');
    if (re) regexes.push(re);
  }

  const rows = ext.rows;
  const hunks = ext.hunks;
  const leftSegs = collectSegments(rows, options, regexes, true);
  const rightSegs = collectSegments(rows, options, regexes, false);

  if (leftSegs.length === 0 || rightSegs.length === 0) {
    ext.movedBlocks = [];
    ext.stats.movedLines = 0;
    return ext;
  }

  const nowFn = () => (typeof performance !== 'undefined' ? performance.now() : Date.now());
  const deadline = nowFn() + 250;
  let timedOut = false;

  const rightIndex = new Map<string, Array<[number, number]> | null>();
  for (let rs = 0; rs < rightSegs.length && !timedOut; rs++) {
    const rseg = rightSegs[rs];
    if (rseg.length < minLen) continue;
    for (let ro = 0; ro <= rseg.length - minLen; ro++) {
      if ((ro & 255) === 0 && nowFn() > deadline) {
        timedOut = true;
        break;
      }
      const k = windowKey(rseg, ro, seedLen);
      const bucket = rightIndex.get(k);
      if (bucket === null) continue;
      if (!bucket) {
        rightIndex.set(k, [[rs, ro]]);
      } else if (bucket.length >= MAX_BUCKET) {
        rightIndex.set(k, null);
      } else {
        bucket.push([rs, ro]);
      }
    }
  }

  interface RawMatch {
    ls: number;
    lo: number;
    rs: number;
    ro: number;
    len: number;
    leftStartRow: number;
    rightStartRow: number;
  }

  const matches: RawMatch[] = [];
  for (let ls = 0; ls < leftSegs.length && !timedOut; ls++) {
    const lseg = leftSegs[ls];
    if (lseg.length < minLen) continue;
    for (let lo = 0; lo <= lseg.length - minLen; lo++) {
      if ((lo & 255) === 0 && nowFn() > deadline) {
        timedOut = true;
        break;
      }
      const k = windowKey(lseg, lo, seedLen);
      const bucket = rightIndex.get(k);
      if (!bucket) continue;
      for (const [rs, ro] of bucket) {
        const rseg = rightSegs[rs];
        if (lo > 0 && ro > 0 && lseg[lo - 1].key === rseg[ro - 1].key) continue;
        let len = seedLen;
        while (
          lo + len < lseg.length &&
          ro + len < rseg.length &&
          lseg[lo + len].key === rseg[ro + len].key
        ) {
          len++;
        }
        if (len < minLen) continue;
        let hasContent = false;
        for (let d = 0; d < len; d++) {
          if (lseg[lo + d].key.trim().length > 0) {
            hasContent = true;
            break;
          }
        }
        if (!hasContent) continue;
        const leftStartRow = lseg[lo].rowIndex;
        const rightStartRow = rseg[ro].rowIndex;
        if (leftStartRow === rightStartRow) continue;
        matches.push({ ls, lo, rs, ro, len, leftStartRow, rightStartRow });
      }
    }
  }

  if (matches.length === 0) {
    ext.movedBlocks = [];
    ext.stats.movedLines = 0;
    return ext;
  }

  matches.sort(
    (a, b) =>
      b.len - a.len || a.leftStartRow - b.leftStartRow || a.rightStartRow - b.rightStartRow,
  );

  const leftUsed = leftSegs.map((s) => new Uint8Array(s.length));
  const rightUsed = rightSegs.map((s) => new Uint8Array(s.length));

  interface Accepted {
    ls: number;
    lo: number;
    rs: number;
    ro: number;
    len: number;
    block: MovedBlock;
  }
  const accepted: Accepted[] = [];

  for (const m of matches) {
    let k = 0;
    while (k < m.len) {
      if (leftUsed[m.ls][m.lo + k] || rightUsed[m.rs][m.ro + k]) {
        k++;
        continue;
      }
      const subStart = k;
      while (k < m.len && !leftUsed[m.ls][m.lo + k] && !rightUsed[m.rs][m.ro + k]) {
        k++;
      }
      const subLen = k - subStart;
      if (subLen < minLen) continue;
      const lOff = m.lo + subStart;
      const rOff = m.ro + subStart;
      const lseg = leftSegs[m.ls];
      const rseg = rightSegs[m.rs];
      let hasContent = false;
      for (let d = 0; d < subLen; d++) {
        if (lseg[lOff + d].key.trim().length > 0) {
          hasContent = true;
          break;
        }
      }
      if (!hasContent) continue;
      for (let d = 0; d < subLen; d++) {
        leftUsed[m.ls][lOff + d] = 1;
        rightUsed[m.rs][rOff + d] = 1;
      }
      accepted.push({
        ls: m.ls,
        lo: lOff,
        rs: m.rs,
        ro: rOff,
        len: subLen,
        block: {
          id: 0,
          leftStartLine: lseg[lOff].lineNo,
          rightStartLine: rseg[rOff].lineNo,
          lineCount: subLen,
          leftStartRow: lseg[lOff].rowIndex,
          leftEndRow: lseg[lOff + subLen - 1].rowIndex,
          rightStartRow: rseg[rOff].rowIndex,
          rightEndRow: rseg[rOff + subLen - 1].rowIndex,
        },
      });
    }
  }

  accepted.sort(
    (a, b) =>
      a.block.leftStartRow - b.block.leftStartRow ||
      a.block.rightStartRow - b.block.rightStartRow,
  );

  const blocks: MovedBlock[] = [];
  let movedLines = 0;
  for (let id = 0; id < accepted.length; id++) {
    const item = accepted[id];
    item.block.id = id;
    const lseg = leftSegs[item.ls];
    const rseg = rightSegs[item.rs];
    for (let d = 0; d < item.len; d++) {
      rows[lseg[item.lo + d].rowIndex].leftMovedId = id;
      rows[rseg[item.ro + d].rowIndex].rightMovedId = id;
    }
    movedLines += item.len;
    blocks.push(item.block);
  }

  for (const hunk of hunks) {
    if (hunk.startRow > hunk.endRow || hunk.endRow >= rows.length) continue;
    if (hunk.kind === 'leftOnly') {
      const firstId = rows[hunk.startRow].leftMovedId;
      if (firstId != null) {
        let allSame = true;
        for (let ri = hunk.startRow; ri <= hunk.endRow; ri++) {
          if (rows[ri].leftMovedId !== firstId) {
            allSame = false;
            break;
          }
        }
        if (allSame) hunk.movedId = firstId;
      }
    } else if (hunk.kind === 'rightOnly') {
      const firstId = rows[hunk.startRow].rightMovedId;
      if (firstId != null) {
        let allSame = true;
        for (let ri = hunk.startRow; ri <= hunk.endRow; ri++) {
          if (rows[ri].rightMovedId !== firstId) {
            allSame = false;
            break;
          }
        }
        if (allSame) hunk.movedId = firstId;
      }
    }
  }

  ext.movedBlocks = blocks;
  ext.stats.movedLines = movedLines;
  return ext;
}
