import type {
  TableAlignedRow,
  TableCellDiff,
  TableCellEdit,
  TableColumnInfo,
  TableCompareOptions,
  TableCompareResult,
} from '../types';
import { htmlLangTag, t, tr as trWeb } from '../../i18n';
import { isXlsxPath, parseXlsxSheet } from '../zipXlsxWeb';
import {
  isHtmlTablePathWeb,
  isOdsPath,
  parseHtmlTablesWeb,
  parseOdsSheet,
  patchOdsSheetBytesWeb,
  serializeJsonTableWeb,
} from './archiveXlsx';
import { assertFullReadableWeb } from './bridgeDemo';
import { readRawBytesWeb, readTextFileWeb, saveTextFileWeb, writeRawBytesWeb } from './encodingBinary';
import {
  computeTableColumnSummariesWeb,
  isJsonlPathWeb,
  isMarkdownTablePathWeb,
  isSqlite3Bytes,
  isSqlitePathWeb,
  parseFixedWidthTableWeb,
  parseJsonlTableWeb,
  parseMarkdownTablesWeb,
  parseSqlite3SheetWeb,
  type TableColumnSummaryWeb,
} from './sqliteTableWeb';
import { lcsDiffOps } from './textDiffAlgo';

export {
  computeTableColumnSummariesWeb,
  isJsonlPathWeb,
  isMarkdownTablePathWeb,
  isSqlite3Bytes,
  isSqlitePathWeb,
  mergeTablesThreeWayWeb,
  parseCreateTableColumnsWeb,
  parseFixedWidthTableWeb,
  parseJsonlTableWeb,
  parseMarkdownTablesWeb,
  parseNumericTableCellWeb,
  parseSqlite3SheetWeb,
  parseSqlite3TablesWeb,
  type ParsedMarkdownTableWeb,
  type ParsedPlainTableWeb,
  type ParsedSqliteDatabaseWeb,
  type ParsedTableSheetWeb,
  type SqliteTableDataWeb,
  type SqliteTextEncodingWeb,
  type TableColumnSummaryWeb,
  type TableMergeCellWeb,
  type TableMergeInputWeb,
  type TableMergeOptionsWeb,
  type TableMergeResultWeb,
  type TableMergeRowKindWeb,
  type TableMergeRowWeb,
  type TableMergeSummaryWeb,
} from './sqliteTableWeb';

export interface TableCompareOptionsWeb extends TableCompareOptions {
  sortBeforeCompare?: boolean;
  fixedWidths?: number[];
}

export interface TableCompareResultWeb extends TableCompareResult {
  columnSummaries?: TableColumnSummaryWeb[];
}

// ---------- Table Compare Engine ----------

function parseCsvText(text: string, delimiter?: string | null): string[][] {
  const nlIdx = text.indexOf('\n');
  const firstLine = nlIdx >= 0 ? text.slice(0, nlIdx) : text;
  const delim =
    delimiter === '\\t' || delimiter === 'tab'
      ? '\t'
      : delimiter || (firstLine.includes('\t') ? '\t' : ',');
  const rows: string[][] = [];
  let row: string[] = [];
  let field = '';
  let inQuotes = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (inQuotes) {
      if (ch === '"' && text[i + 1] === '"') { field += '"'; i++; }
      else if (ch === '"') inQuotes = false;
      else field += ch;
    } else if (ch === '"' && field.length === 0) {
      inQuotes = true;
    } else if (ch === delim) {
      row.push(field);
      field = '';
    } else if (ch === '\r') {
      // skip
    } else if (ch === '\n') {
      row.push(field);
      rows.push(row);
      row = [];
      field = '';
    } else {
      field += ch;
    }
  }
  if (field.length > 0 || row.length > 0) {
    row.push(field);
    rows.push(row);
  }
  return rows.filter((r) => !(r.length === 1 && r[0] === ''));
}

interface ParsedTableMatrix {
  headers: string[];
  rows: string[][];
  sheets: string[];
  activeSheet: string | null;
}

function matrixFromGrid(all: string[][], hasHeader: boolean): { headers: string[]; rows: string[][] } {
  if (all.length === 0) return { headers: [], rows: [] };
  if (hasHeader) return { headers: all[0], rows: all.slice(1) };
  let cols = 0;
  for (let i = 0; i < all.length; i++) {
    if (all[i].length > cols) cols = all[i].length;
  }
  return { headers: Array.from({ length: cols }, (_, i) => `Col ${i + 1}`), rows: all };
}

export type TableTextFormatWeb =
  | boolean
  | 'csv'
  | 'tsv'
  | 'json'
  | 'jsonl'
  | 'markdown'
  | 'fixedWidth'
  | 'html';

function parseTableTextToMatrix(
  txt: string,
  format: TableTextFormatWeb,
  opts: TableCompareOptionsWeb,
  requestedSheet?: string | null,
): ParsedTableMatrix {
  if (opts.fixedWidths && opts.fixedWidths.length > 0 && format !== 'json' && format !== 'jsonl' && format !== 'html' && format !== 'markdown') {
    const parsed = parseFixedWidthTableWeb(txt, opts.fixedWidths, opts.hasHeader);
    return { headers: parsed.headers, rows: parsed.rows, sheets: [], activeSheet: null };
  }
  const mode = format === true ? 'json' : format === false ? 'csv' : format;
  if (mode === 'fixedWidth') {
    const parsed = parseFixedWidthTableWeb(txt, opts.fixedWidths ?? [], opts.hasHeader);
    return { headers: parsed.headers, rows: parsed.rows, sheets: [], activeSheet: null };
  }
  if (mode === 'jsonl') {
    const parsed = parseJsonlTableWeb(txt);
    return { headers: parsed.headers, rows: parsed.rows, sheets: [], activeSheet: null };
  }
  if (mode === 'markdown') {
    const tables = parseMarkdownTablesWeb(txt);
    if (tables.length === 0) {
      return { headers: [], rows: [], sheets: [], activeSheet: null };
    }
    const sheetNames = tables.map((tbl) => tbl.name);
    const wanted = (requestedSheet ?? '').trim();
    const chosen =
      (wanted ? tables.find((tbl) => tbl.name === wanted || tbl.name.toLowerCase() === wanted.toLowerCase()) : undefined) ??
      tables[0];
    return {
      headers: chosen.headers,
      rows: chosen.rows,
      sheets: sheetNames,
      activeSheet: chosen.name,
    };
  }
  if (mode === 'html') {
    const parsed = parseHtmlTablesWeb(txt, requestedSheet);
    const { headers, rows } = matrixFromGrid(parsed.rows, opts.hasHeader);
    return {
      headers,
      rows,
      sheets: parsed.sheetNames,
      activeSheet: parsed.activeSheet || null,
    };
  }
  if (mode === 'json') {
    const parsed: unknown = JSON.parse(txt.trim() || '[]');
    if (Array.isArray(parsed) && parsed.length > 0 && Array.isArray(parsed[0])) {
      const grid = (parsed as unknown[]).map((r) =>
        Array.isArray(r) ? r.map((v) => (v == null ? '' : typeof v === 'object' ? JSON.stringify(v) : String(v))) : [],
      );
      const { headers, rows } = matrixFromGrid(grid, opts.hasHeader);
      return { headers, rows, sheets: [], activeSheet: null };
    }
    const arr: Array<Record<string, unknown>> = Array.isArray(parsed)
      ? parsed.filter((x): x is Record<string, unknown> => x !== null && typeof x === 'object' && !Array.isArray(x))
      : parsed !== null && typeof parsed === 'object'
        ? [parsed as Record<string, unknown>]
        : [];
    const headers: string[] = [];
    const seen = new Set<string>();
    for (const obj of arr) {
      for (const k of Object.keys(obj)) {
        if (!seen.has(k)) {
          seen.add(k);
          headers.push(k);
        }
      }
    }
    const rows = arr.map((obj) =>
      headers.map((h) => {
        const val = obj[h];
        if (val == null) return '';
        return typeof val === 'object' ? JSON.stringify(val) : String(val);
      }),
    );
    return { headers, rows, sheets: [], activeSheet: null };
  }
  const delim = mode === 'tsv' ? '\t' : opts.delimiter;
  const all = parseCsvText(txt, delim);
  const { headers, rows } = matrixFromGrid(all, opts.hasHeader);
  return { headers, rows, sheets: [], activeSheet: null };
}

function compareTableMatricesWeb(
  l: ParsedTableMatrix,
  r: ParsedTableMatrix,
  opts: TableCompareOptionsWeb,
): TableCompareResultWeb {

  const ignoredSet = new Set<number>(opts.ignoredColumns ?? []);
  const keySet = new Set<number>(opts.keyColumns ?? []);
  const alignedByHeader = Boolean(opts.alignByHeader && opts.hasHeader);

  let headers: string[] = [];
  let columns: TableColumnInfo[] = [];
  let leftColMap: Array<number | null> = [];
  let rightColMap: Array<number | null> = [];

  if (alignedByHeader) {
    const rMap = new Map<string, number>();
    r.headers.forEach((h, idx) => {
      const k = opts.ignoreCase ? h.trim().toLowerCase() : h.trim();
      if (!rMap.has(k)) rMap.set(k, idx);
    });
    const usedR = new Set<number>();
    l.headers.forEach((h, li) => {
      const k = opts.ignoreCase ? h.trim().toLowerCase() : h.trim();
      const ri = rMap.has(k) && !usedR.has(rMap.get(k)!) ? rMap.get(k)! : null;
      if (ri !== null) usedR.add(ri);
      const colIdx = headers.length;
      headers.push(h || `Col ${colIdx + 1}`);
      leftColMap.push(li);
      rightColMap.push(ri);
      columns.push({
        name: headers[colIdx],
        leftIndex: li,
        rightIndex: ri,
        ignored: ignoredSet.has(colIdx),
        isKey: keySet.has(colIdx),
      });
    });
    r.headers.forEach((h, ri) => {
      if (usedR.has(ri)) return;
      const colIdx = headers.length;
      headers.push(h || `Col ${colIdx + 1}`);
      leftColMap.push(null);
      rightColMap.push(ri);
      columns.push({
        name: headers[colIdx],
        leftIndex: null,
        rightIndex: ri,
        ignored: ignoredSet.has(colIdx),
        isKey: keySet.has(colIdx),
      });
    });
  } else {
    let cols = Math.max(l.headers.length, r.headers.length);
    for (let i = 0; i < l.rows.length; i++) {
      if (l.rows[i].length > cols) cols = l.rows[i].length;
    }
    for (let i = 0; i < r.rows.length; i++) {
      if (r.rows[i].length > cols) cols = r.rows[i].length;
    }
    headers = Array.from({ length: cols }, (_, i) => l.headers[i] || r.headers[i] || `Col ${i + 1}`);
    leftColMap = Array.from({ length: cols }, (_, i) => i);
    rightColMap = Array.from({ length: cols }, (_, i) => i);
    columns = headers.map((name, i) => ({
      name,
      leftIndex: i,
      rightIndex: i,
      ignored: ignoredSet.has(i),
      isKey: keySet.has(i),
    }));
  }

  const cols = headers.length;

  const eq = (a: string, b: string) => {
    let sa = opts.ignoreWhitespace ? a.trim() : a;
    let sb = opts.ignoreWhitespace ? b.trim() : b;
    if (opts.numericTolerance != null) {
      const fa = Number(sa);
      const fb = Number(sb);
      if (!Number.isNaN(fa) && !Number.isNaN(fb) && sa.trim() !== '' && sb.trim() !== '') {
        if (Math.abs(fa - fb) <= opts.numericTolerance) return true;
      }
    }
    if (opts.ignoreCase) { sa = sa.toLowerCase(); sb = sb.toLowerCase(); }
    return sa === sb;
  };

  const getCell = (row: string[], map: Array<number | null>, c: number): string => {
    const srcIdx = map[c];
    return srcIdx == null ? '' : (row[srcIdx] ?? '');
  };

  // Preserve original 1-based row numbers even when sortBeforeCompare reorders rows (B12)
  let lIndexed: Array<[number, string[]]> = l.rows.map((row, idx) => [idx + 1, row]);
  let rIndexed: Array<[number, string[]]> = r.rows.map((row, idx) => [idx + 1, row]);

  if (opts.sortBeforeCompare) {
    const sortCols: number[] =
      opts.keyColumns && opts.keyColumns.length > 0
        ? opts.keyColumns.filter((c) => c >= 0 && c < cols)
        : Array.from({ length: cols }, (_, i) => i).filter((c) => !ignoredSet.has(c));

    const normCell = (row: string[], map: Array<number | null>, c: number): string => {
      const raw = getCell(row, map, c);
      const ws = opts.ignoreWhitespace ? raw.trim() : raw;
      return opts.ignoreCase ? ws.toLowerCase() : ws;
    };

    const makeComparator = (map: Array<number | null>) => (a: [number, string[]], b: [number, string[]]) => {
      for (let i = 0; i < sortCols.length; i++) {
        const c = sortCols[i];
        const va = normCell(a[1], map, c);
        const vb = normCell(b[1], map, c);
        if (va !== vb) return va < vb ? -1 : 1;
      }
      return a[0] - b[0];
    };

    lIndexed = lIndexed.slice().sort(makeComparator(leftColMap));
    rIndexed = rIndexed.slice().sort(makeComparator(rightColMap));
  }

  const aligned: TableAlignedRow[] = [];
  const stats = { totalRows: 0, sameRows: 0, diffRows: 0, leftOnlyRows: 0, rightOnlyRows: 0, diffCells: 0 };

  const pushPair = (li: [number, string[]] | null, ri: [number, string[]] | null, keyLabel: string | null) => {
    const cells: TableCellDiff[] = [];
    if (li && ri) {
      let diffC = 0;
      for (let c = 0; c < cols; c++) {
        const lv = getCell(li[1], leftColMap, c);
        const rv = getCell(ri[1], rightColMap, c);
        const isEq = ignoredSet.has(c) || eq(lv, rv);
        if (!isEq) diffC++;
        cells.push({ left: lv, right: rv, equal: isEq });
      }
      if (diffC === 0) stats.sameRows++;
      else { stats.diffRows++; stats.diffCells += diffC; }
      aligned.push({ rowIndex: aligned.length, leftRowNo: li[0], rightRowNo: ri[0], status: diffC === 0 ? 'same' : 'diff', keyLabel, cells });
    } else if (li) {
      for (let c = 0; c < cols; c++) cells.push({ left: getCell(li[1], leftColMap, c), right: null, equal: ignoredSet.has(c) });
      stats.leftOnlyRows++;
      aligned.push({ rowIndex: aligned.length, leftRowNo: li[0], rightRowNo: null, status: 'leftOnly', keyLabel, cells });
    } else if (ri) {
      for (let c = 0; c < cols; c++) cells.push({ left: null, right: getCell(ri[1], rightColMap, c), equal: ignoredSet.has(c) });
      stats.rightOnlyRows++;
      aligned.push({ rowIndex: aligned.length, leftRowNo: null, rightRowNo: ri[0], status: 'rightOnly', keyLabel, cells });
    }
  };

  if (opts.keyColumns && opts.keyColumns.length > 0) {
    const makeKey = (row: string[], map: Array<number | null>) =>
      opts.keyColumns
        .map((c) => {
          const raw = getCell(row, map, c);
          const v = opts.ignoreWhitespace ? raw.trim() : raw;
          return opts.ignoreCase ? v.toLowerCase() : v;
        })
        .join(' | ');
    const lb = new Map<string, Array<[number, string[]]>>();
    const rb = new Map<string, Array<[number, string[]]>>();
    const order: string[] = [];
    lIndexed.forEach(([rowNo, row]) => {
      const k = makeKey(row, leftColMap);
      if (!lb.has(k)) { lb.set(k, []); order.push(k); }
      lb.get(k)!.push([rowNo, row]);
    });
    rIndexed.forEach(([rowNo, row]) => {
      const k = makeKey(row, rightColMap);
      if (!lb.has(k) && !rb.has(k)) order.push(k);
      if (!rb.has(k)) rb.set(k, []);
      rb.get(k)!.push([rowNo, row]);
    });
    for (const k of order) {
      const la = lb.get(k) ?? [];
      const ra = rb.get(k) ?? [];
      const maxP = Math.max(la.length, ra.length);
      for (let i = 0; i < maxP; i++) pushPair(la[i] ?? null, ra[i] ?? null, k);
    }
  } else if (lIndexed.length + rIndexed.length <= 20_000) {
    // Keyless Myers row alignment so inserting/deleting rows in the middle keeps subsequent rows aligned
    const makeRowSig = (row: string[], map: Array<number | null>) => {
      const parts: string[] = [];
      for (let c = 0; c < cols; c++) {
        if (ignoredSet.has(c)) continue;
        const raw = getCell(row, map, c);
        const v = opts.ignoreWhitespace ? raw.trim() : raw;
        parts.push(opts.ignoreCase ? v.toLowerCase() : v);
      }
      return parts.join('\u001F');
    };
    const lSigs = lIndexed.map(([, row]) => makeRowSig(row, leftColMap));
    const rSigs = rIndexed.map(([, row]) => makeRowSig(row, rightColMap));
    const { ops } = lcsDiffOps(lSigs, rSigs, 'myers');
    for (const op of ops) {
      if (op.type === 'equal') {
        for (let k = 0; k < op.a1 - op.a0; k++) {
          const li = op.a0 + k;
          const ri = op.b0 + k;
          pushPair(lIndexed[li], rIndexed[ri], null);
        }
      } else if (op.type === 'delete') {
        for (let li = op.a0; li < op.a1; li++) {
          pushPair(lIndexed[li], null, null);
        }
      } else if (op.type === 'insert') {
        for (let ri = op.b0; ri < op.b1; ri++) {
          pushPair(null, rIndexed[ri], null);
        }
      } else {
        const lenA = op.a1 - op.a0;
        const lenB = op.b1 - op.b0;
        const paired = Math.min(lenA, lenB);
        for (let k = 0; k < paired; k++) {
          pushPair(lIndexed[op.a0 + k], rIndexed[op.b0 + k], null);
        }
        for (let k = paired; k < lenA; k++) {
          pushPair(lIndexed[op.a0 + k], null, null);
        }
        for (let k = paired; k < lenB; k++) {
          pushPair(null, rIndexed[op.b0 + k], null);
        }
      }
    }
  } else {
    const maxR = Math.max(lIndexed.length, rIndexed.length);
    for (let i = 0; i < maxR; i++) {
      pushPair(lIndexed[i] ?? null, rIndexed[i] ?? null, null);
    }
  }
  stats.totalRows = aligned.length;
  const columnSummaries = computeTableColumnSummariesWeb(columns, aligned);
  return {
    headers,
    leftSheets: l.sheets,
    rightSheets: r.sheets,
    activeLeftSheet: l.activeSheet,
    activeRightSheet: r.activeSheet,
    rows: aligned,
    stats,
    columns,
    alignedByHeader,
    columnSummaries,
  };
}

export function compareTableTextsWeb(
  leftText: string,
  rightText: string,
  isJsonOrFormat: TableTextFormatWeb,
  opts: TableCompareOptionsWeb,
): TableCompareResultWeb {
  const l = parseTableTextToMatrix(leftText, isJsonOrFormat, opts, opts.leftSheet);
  const r = parseTableTextToMatrix(rightText, isJsonOrFormat, opts, opts.rightSheet);
  return compareTableMatricesWeb(l, r, opts);
}

/**
 * Convenience entry point supporting CSV/TSV/JSON/JSONL/Markdown/Fixed-Width/HTML table text comparison with
 * `sortBeforeCompare` and optional sheet selection (B12).
 */
export function compareTablesWeb(
  leftText: string,
  rightText: string,
  opts?: Partial<TableCompareOptionsWeb> & {
    format?: 'csv' | 'tsv' | 'json' | 'jsonl' | 'markdown' | 'fixedWidth' | 'html';
    isJson?: boolean;
  },
): TableCompareResultWeb {
  const format = opts?.format ?? (opts?.isJson ? 'json' : 'csv');
  const fullOpts: TableCompareOptionsWeb = {
    delimiter: opts?.delimiter ?? null,
    hasHeader: opts?.hasHeader ?? true,
    keyColumns: opts?.keyColumns ?? [],
    ignoreCase: opts?.ignoreCase ?? false,
    ignoreWhitespace: opts?.ignoreWhitespace ?? false,
    numericTolerance: opts?.numericTolerance ?? null,
    leftSheet: opts?.leftSheet ?? null,
    rightSheet: opts?.rightSheet ?? null,
    alignByHeader: opts?.alignByHeader,
    ignoredColumns: opts?.ignoredColumns,
    columnRules: opts?.columnRules,
    columnOrder: opts?.columnOrder,
    compareFormulas: opts?.compareFormulas,
    sortBeforeCompare: opts?.sortBeforeCompare,
    fixedWidths: opts?.fixedWidths,
  };
  return compareTableTextsWeb(leftText, rightText, format, fullOpts);
}

export async function compareTableFilesWeb(
  leftPath: string,
  rightPath: string,
  opts: TableCompareOptionsWeb,
): Promise<TableCompareResultWeb> {
  const loadSide = async (path: string, requestedSheet?: string | null): Promise<ParsedTableMatrix> => {
    if (isSqlitePathWeb(path)) {
      await assertFullReadableWeb(path);
      const bytes = await readRawBytesWeb(path);
      const parsed = parseSqlite3SheetWeb(bytes, requestedSheet);
      return {
        headers: parsed.headers,
        rows: parsed.rows,
        sheets: parsed.sheetNames,
        activeSheet: parsed.activeSheet,
      };
    }
    if (isXlsxPath(path)) {
      await assertFullReadableWeb(path);
      const bytes = await readRawBytesWeb(path);
      const parsed = await parseXlsxSheet(bytes, requestedSheet);
      const { headers, rows } = matrixFromGrid(parsed.rows, opts.hasHeader);
      return {
        headers,
        rows,
        sheets: parsed.sheetNames,
        activeSheet: parsed.activeSheet,
      };
    }
    if (isOdsPath(path)) {
      await assertFullReadableWeb(path);
      const bytes = await readRawBytesWeb(path);
      const parsed = await parseOdsSheet(bytes, requestedSheet);
      const { headers, rows } = matrixFromGrid(parsed.rows, opts.hasHeader);
      return {
        headers,
        rows,
        sheets: parsed.sheetNames,
        activeSheet: parsed.activeSheet,
      };
    }
    if (opts.fixedWidths && opts.fixedWidths.length > 0) {
      const doc = await readTextFileWeb(path);
      return parseTableTextToMatrix(doc.content, 'fixedWidth', opts, requestedSheet);
    }
    // Check magic bytes for SQLite files with non-standard extension
    try {
      const raw = await readRawBytesWeb(path);
      if (isSqlite3Bytes(raw)) {
        const parsed = parseSqlite3SheetWeb(raw, requestedSheet);
        return {
          headers: parsed.headers,
          rows: parsed.rows,
          sheets: parsed.sheetNames,
          activeSheet: parsed.activeSheet,
        };
      }
    } catch {
      // fall through to text reader
    }
    const doc = await readTextFileWeb(path);
    const lower = path.toLowerCase();
    const fmt: 'csv' | 'tsv' | 'json' | 'jsonl' | 'markdown' | 'html' = isHtmlTablePathWeb(lower)
      ? 'html'
      : isJsonlPathWeb(lower)
        ? 'jsonl'
        : isMarkdownTablePathWeb(lower)
          ? 'markdown'
          : lower.endsWith('.json')
            ? 'json'
            : lower.endsWith('.tsv')
              ? 'tsv'
              : 'csv';
    return parseTableTextToMatrix(doc.content, fmt, opts, requestedSheet);
  };
  const [l, r] = await Promise.all([
    loadSide(leftPath, opts.leftSheet),
    loadSide(rightPath, opts.rightSheet),
  ]);
  return compareTableMatricesWeb(l, r, opts);
}

export function exportTableDiffHtmlWeb(
  result: TableCompareResult,
  leftLabel: string,
  rightLabel: string,
  onlyDiffs: boolean,
): string {
  const esc = (s: string) =>
    s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&#39;');
  const lang = htmlLangTag();
  const docTitle = t('reportTableTitle');
  const headingPrefix = t('reportTableHeading');
  const statusMap: Record<string, string> = {
    same: trWeb('相同', 'Same'),
    diff: trWeb('差异', 'Diff'),
    leftOnly: trWeb('仅左侧', 'Left Only'),
    rightOnly: trWeb('仅右侧', 'Right Only'),
  };
  const rows = onlyDiffs ? result.rows.filter((r) => r.status !== 'same') : result.rows;
  const baseHeaders = [t('reportColStatus'), t('reportColLeftRow'), t('reportColRightRow')];
  const ths = [...baseHeaders, ...result.headers].map((h) => `<th>${esc(h)}</th>`).join('');
  const s = result.stats;
  const summaryHtml = trWeb(
    `<div class="summary"><span>总行数：<strong>${s.totalRows}</strong></span><span>相同：<strong>${s.sameRows}</strong></span><span>差异行：<strong>${s.diffRows}</strong></span><span>仅左侧：<strong>${s.leftOnlyRows}</strong></span><span>仅右侧：<strong>${s.rightOnlyRows}</strong></span><span>差异单元格：<strong>${s.diffCells}</strong></span></div>`,
    `<div class="summary"><span>Total Rows: <strong>${s.totalRows}</strong></span><span>Same: <strong>${s.sameRows}</strong></span><span>Diff Rows: <strong>${s.diffRows}</strong></span><span>Left Only: <strong>${s.leftOnlyRows}</strong></span><span>Right Only: <strong>${s.rightOnlyRows}</strong></span><span>Diff Cells: <strong>${s.diffCells}</strong></span></div>`,
  );
  const trs = rows
    .map((r) => {
      const tds = r.cells
        .map((c) => {
          const val = c.equal ? (c.left ?? c.right ?? '') : `${c.left ?? ''} ⇒ ${c.right ?? ''}`;
          return `<td class="${c.equal ? '' : 'diff'}">${esc(val)}</td>`;
        })
        .join('');
      const stLabel = statusMap[r.status] ?? r.status;
      return `<tr class="${esc(r.status)}"><td>${esc(stLabel)}</td><td>${r.leftRowNo ?? ''}</td><td>${r.rightRowNo ?? ''}</td>${tds}</tr>`;
    })
    .join('\n');
  return `<!DOCTYPE html><html lang="${lang}"><head><meta charset="UTF-8"><title>${esc(docTitle)}</title><style>body{font-family:sans-serif;background:#f7f9fc;color:#1e2430;margin:0;padding:16px}h2{margin:0 0 10px 0;font-size:18px}.summary{display:flex;flex-wrap:wrap;gap:14px;margin-bottom:12px;padding:8px 12px;background:#eef2f7;border:1px solid #dfe4ee;border-radius:6px;font-size:12.5px}table{width:100%;border-collapse:collapse;background:#fff}th,td{border:1px solid #dfe4ee;padding:5px 8px;font-size:12px;text-align:left}th{background:#eef2f7}td.diff{background:#ffeff1;color:#cf222e}tr.leftOnly td{background:#fff8e6}tr.rightOnly td{background:#eafaf1}@media (prefers-color-scheme:dark){body{background:#181a1f;color:#e2e8f0}.summary{background:#23262e;border-color:#323642}table{background:#1e2028}th,td{border-color:#323642}th{background:#262933;color:#f1f5f9}td.diff{background:rgba(239,68,68,.22);color:#fca5a5}tr.leftOnly td{background:rgba(245,158,11,.14)}tr.rightOnly td{background:rgba(16,185,129,.14)}}</style></head><body><h2>${esc(headingPrefix)}: ${esc(leftLabel)} ⇄ ${esc(rightLabel)}</h2>${summaryHtml}<table><thead><tr>${ths}</tr></thead><tbody>${trs}</tbody></table></body></html>`;
}

export async function saveTableCellEditsWeb(
  path: string,
  delimiter: string | null,
  hasHeader: boolean,
  edits: TableCellEdit[],
  sheetName?: string | null,
): Promise<number> {
  if (!edits || edits.length === 0) return 0;
  const lower = path.toLowerCase();
  if (lower.endsWith('.xlsx') || lower.endsWith('.xls')) {
    throw new Error(
      '离线预览环境暂不支持直接写回 Excel 二进制工作簿，请使用 CSV / TSV / JSON / ODS 或导出新文件 / Direct Excel workbook write-back requires the desktop edition; CSV / TSV / JSON / ODS save is supported',
    );
  }
  if (lower.endsWith('.ods')) {
    const rawBytes = await readRawBytesWeb(path);
    const parsed = await parseOdsSheet(rawBytes, sheetName);
    const rows = parsed.rows.map((r) => r.slice());
    const headerOffset = hasHeader ? 1 : 0;
    let applied = 0;
    for (const edit of edits) {
      const rawIdx = headerOffset + Math.max(0, edit.rowNo - 1);
      if (rawIdx < 0 || rawIdx >= rows.length || edit.column < 0) continue;
      while (rows[rawIdx].length <= edit.column) rows[rawIdx].push('');
      rows[rawIdx][edit.column] = edit.value;
      applied++;
    }
    const nextBytes = await patchOdsSheetBytesWeb(rawBytes, parsed.activeSheet, rows);
    await writeRawBytesWeb(path, nextBytes);
    return applied;
  }
  if (lower.endsWith('.json')) {
    const doc = await readTextFileWeb(path);
    const rawParsed: unknown = JSON.parse(doc.content.trim() || '[]');
    const isArrayOfArrays = Array.isArray(rawParsed) && rawParsed.length > 0 && Array.isArray(rawParsed[0]);
    const mat = parseTableTextToMatrix(doc.content, 'json', {
      delimiter: null,
      hasHeader,
      keyColumns: [],
      ignoreCase: false,
      ignoreWhitespace: false,
    });
    const rows = mat.rows.map((r) => r.slice());
    let applied = 0;
    for (const edit of edits) {
      const idx = Math.max(0, edit.rowNo - 1);
      if (idx < 0 || idx >= rows.length || edit.column < 0) continue;
      while (rows[idx].length <= edit.column) rows[idx].push('');
      rows[idx][edit.column] = edit.value;
      applied++;
    }
    const serialized = serializeJsonTableWeb(
      mat.headers,
      rows,
      isArrayOfArrays ? 'arrays' : 'objects',
    );
    await saveTextFileWeb(path, serialized, doc.encoding || 'UTF-8', doc.lineEnding || 'LF', doc.hasBom);
    return applied;
  }
  const doc = await readTextFileWeb(path);
  const delim = delimiter === '\\t' || delimiter === 'tab'
    ? '\t'
    : delimiter || (doc.content.split('\n')[0]?.includes('\t') ? '\t' : ',');
  const rows = parseCsvText(doc.content, delim);
  const headerOffset = hasHeader ? 1 : 0;
  let applied = 0;
  for (const edit of edits) {
    const rawIdx = headerOffset + Math.max(0, edit.rowNo - 1);
    if (rawIdx < 0 || rawIdx >= rows.length || edit.column < 0) continue;
    while (rows[rawIdx].length <= edit.column) {
      rows[rawIdx].push('');
    }
    rows[rawIdx][edit.column] = edit.value;
    applied++;
  }
  const serializeCell = (cell: string): string => {
    if (cell.includes('"') || cell.includes(delim) || cell.includes('\n') || cell.includes('\r')) {
      return `"${cell.replace(/"/g, '""')}"`;
    }
    return cell;
  };
  const serialized = rows.map((r) => r.map(serializeCell).join(delim)).join('\n');
  await saveTextFileWeb(path, serialized, doc.encoding || 'UTF-8', doc.lineEnding || 'LF', doc.hasBom);
  return applied;
}

