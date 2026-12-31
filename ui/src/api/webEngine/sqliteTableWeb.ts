/**
 * Pure-TypeScript SQLite 3 binary parser, extra tabular format loaders
 * (JSONL/NDJSON, Markdown pipe tables, Fixed-Width columns), numeric column
 * summary statistics, and 3-way cell-level table merge engine for ClearDiff.
 */

import type { TableAlignedRow, TableColumnInfo } from '../types';

// ============================================================================
// 1. Pure-TS SQLite 3 Binary File Parser
// ============================================================================

const SQLITE_MAGIC = [
  0x53, 0x51, 0x4c, 0x69, 0x74, 0x65, 0x20, 0x66,
  0x6f, 0x72, 0x6d, 0x61, 0x74, 0x20, 0x33, 0x00,
] as const;

const MAX_SQLITE_PAGES_VISITED = 100_000;
const MAX_SQLITE_ROWS_PER_TABLE = 200_000;
const MAX_SQLITE_OVERFLOW_HOPS = 1_024;
const MAX_SQLITE_BLOB_PREVIEW_BYTES = 64;

export type SqliteTextEncodingWeb = 'UTF-8' | 'UTF-16LE' | 'UTF-16BE';

export interface SqliteTableDataWeb {
  name: string;
  rootPage: number;
  sql: string;
  headers: string[];
  rows: string[][];
}

export interface ParsedSqliteDatabaseWeb {
  pageSize: number;
  encoding: SqliteTextEncodingWeb;
  tableNames: string[];
  tables: SqliteTableDataWeb[];
}

export interface ParsedTableSheetWeb {
  headers: string[];
  rows: string[][];
  sheetNames: string[];
  activeSheet: string | null;
}

export function isSqlitePathWeb(path: string): boolean {
  return /\.(?:db|sqlite|sqlite3|db3|s3db)$/i.test((path || '').trim());
}

export function isJsonlPathWeb(path: string): boolean {
  return /\.(?:jsonl|ndjson)$/i.test((path || '').trim());
}

export function isMarkdownTablePathWeb(path: string): boolean {
  return /\.(?:md|markdown)$/i.test((path || '').trim());
}

/**
 * Checks whether a byte buffer begins with the standard 16-byte SQLite 3 header magic
 * (`"SQLite format 3\0"`).
 */
export function isSqlite3Bytes(bytes: Uint8Array): boolean {
  if (!bytes || bytes.length < SQLITE_MAGIC.length) return false;
  for (let i = 0; i < SQLITE_MAGIC.length; i++) {
    if (bytes[i] !== SQLITE_MAGIC[i]) return false;
  }
  return true;
}

function readU16BE(bytes: Uint8Array, off: number): number {
  return ((bytes[off] << 8) | bytes[off + 1]) >>> 0;
}

function readU32BE(bytes: Uint8Array, off: number): number {
  return (
    ((bytes[off] << 24) |
      (bytes[off + 1] << 16) |
      (bytes[off + 2] << 8) |
      bytes[off + 3]) >>> 0
  );
}

/**
 * Decodes a 1..9 byte big-endian SQLite Huffman-free varint using BigInt to preserve
 * full 64-bit precision (including negative rowids and 9th-byte all-8-bit values).
 */
function readSqliteVarint(
  bytes: Uint8Array,
  offset: number,
  limit = bytes.length,
): { value: bigint; nextOffset: number } | null {
  if (offset < 0 || offset >= limit) return null;
  let result = 0n;
  for (let i = 0; i < 8; i++) {
    if (offset + i >= limit) return null;
    const b = bytes[offset + i];
    result = (result << 7n) | BigInt(b & 0x7f);
    if ((b & 0x80) === 0) {
      return { value: result, nextOffset: offset + i + 1 };
    }
  }
  if (offset + 8 >= limit) return null;
  const b8 = bytes[offset + 8];
  result = (result << 8n) | BigInt(b8);
  return { value: result, nextOffset: offset + 9 };
}

function decodeSqliteText(bytes: Uint8Array, encoding: SqliteTextEncodingWeb): string {
  if (bytes.length === 0) return '';
  if (encoding === 'UTF-16LE') {
    const even = bytes.length & ~1;
    try {
      return new TextDecoder('utf-16le', { fatal: false }).decode(bytes.subarray(0, even));
    } catch {
      let out = '';
      for (let i = 0; i + 1 < even; i += 2) {
        out += String.fromCharCode(bytes[i] | (bytes[i + 1] << 8));
      }
      return out;
    }
  }
  if (encoding === 'UTF-16BE') {
    const even = bytes.length & ~1;
    try {
      return new TextDecoder('utf-16be', { fatal: false }).decode(bytes.subarray(0, even));
    } catch {
      let out = '';
      for (let i = 0; i + 1 < even; i += 2) {
        out += String.fromCharCode((bytes[i] << 8) | bytes[i + 1]);
      }
      return out;
    }
  }
  return new TextDecoder('utf-8', { fatal: false }).decode(bytes);
}

function formatSqliteBlobHex(bytes: Uint8Array): string {
  const previewLen = Math.min(bytes.length, MAX_SQLITE_BLOB_PREVIEW_BYTES);
  let hex = '0x';
  for (let i = 0; i < previewLen; i++) {
    hex += bytes[i].toString(16).padStart(2, '0');
  }
  if (bytes.length > MAX_SQLITE_BLOB_PREVIEW_BYTES) {
    hex += `…(${bytes.length}B)`;
  }
  return hex;
}

function readSignedBEInt(bytes: Uint8Array, off: number, len: number): string {
  if (len === 1) {
    const v = bytes[off];
    return String(v >= 0x80 ? v - 0x100 : v);
  }
  if (len === 2) {
    const v = (bytes[off] << 8) | bytes[off + 1];
    return String(v >= 0x8000 ? v - 0x10000 : v);
  }
  if (len === 3) {
    const v = (bytes[off] << 16) | (bytes[off + 1] << 8) | bytes[off + 2];
    return String(v >= 0x800000 ? v - 0x1000000 : v);
  }
  if (len === 4) {
    const view = new DataView(bytes.buffer, bytes.byteOffset + off, 4);
    return String(view.getInt32(0, false));
  }
  if (len === 6) {
    let acc = 0n;
    for (let i = 0; i < 6; i++) {
      acc = (acc << 8n) | BigInt(bytes[off + i]);
    }
    if ((bytes[off] & 0x80) !== 0) {
      acc -= 1n << 48n;
    }
    return acc.toString();
  }
  if (len === 8) {
    const view = new DataView(bytes.buffer, bytes.byteOffset + off, 8);
    return view.getBigInt64(0, false).toString();
  }
  return '';
}

function decodeSqliteRecord(
  payload: Uint8Array,
  encoding: SqliteTextEncodingWeb,
  rowId: bigint,
  rowidAliasCol: number,
): string[] {
  const hdrRes = readSqliteVarint(payload, 0, payload.length);
  if (!hdrRes) return [];
  const headerSize = Number(hdrRes.value);
  if (!Number.isFinite(headerSize) || headerSize < 1 || headerSize > payload.length) {
    return [];
  }

  const serialTypes: number[] = [];
  let hdrPos = hdrRes.nextOffset;
  while (hdrPos < headerSize) {
    const stRes = readSqliteVarint(payload, hdrPos, headerSize);
    if (!stRes) break;
    serialTypes.push(Number(stRes.value));
    hdrPos = stRes.nextOffset;
  }

  const values: string[] = [];
  let bodyPos = headerSize;

  for (let col = 0; col < serialTypes.length; col++) {
    const st = serialTypes[col];
    if (st === 0) {
      values.push(col === rowidAliasCol ? rowId.toString() : '');
    } else if (st === 1) {
      if (bodyPos + 1 > payload.length) break;
      values.push(readSignedBEInt(payload, bodyPos, 1));
      bodyPos += 1;
    } else if (st === 2) {
      if (bodyPos + 2 > payload.length) break;
      values.push(readSignedBEInt(payload, bodyPos, 2));
      bodyPos += 2;
    } else if (st === 3) {
      if (bodyPos + 3 > payload.length) break;
      values.push(readSignedBEInt(payload, bodyPos, 3));
      bodyPos += 3;
    } else if (st === 4) {
      if (bodyPos + 4 > payload.length) break;
      values.push(readSignedBEInt(payload, bodyPos, 4));
      bodyPos += 4;
    } else if (st === 5) {
      if (bodyPos + 6 > payload.length) break;
      values.push(readSignedBEInt(payload, bodyPos, 6));
      bodyPos += 6;
    } else if (st === 6) {
      if (bodyPos + 8 > payload.length) break;
      values.push(readSignedBEInt(payload, bodyPos, 8));
      bodyPos += 8;
    } else if (st === 7) {
      if (bodyPos + 8 > payload.length) break;
      const view = new DataView(payload.buffer, payload.byteOffset + bodyPos, 8);
      const f = view.getFloat64(0, false);
      values.push(Number.isFinite(f) ? String(f) : '');
      bodyPos += 8;
    } else if (st === 8) {
      values.push('0');
    } else if (st === 9) {
      values.push('1');
    } else if (st === 10 || st === 11) {
      values.push('');
    } else if (st >= 12 && st % 2 === 0) {
      const len = (st - 12) / 2;
      if (bodyPos + len > payload.length) break;
      values.push(formatSqliteBlobHex(payload.subarray(bodyPos, bodyPos + len)));
      bodyPos += len;
    } else if (st >= 13 && st % 2 === 1) {
      const len = (st - 13) / 2;
      if (bodyPos + len > payload.length) break;
      values.push(decodeSqliteText(payload.subarray(bodyPos, bodyPos + len), encoding));
      bodyPos += len;
    }
  }

  return values;
}

const SQL_TABLE_CONSTRAINT_KEYWORDS = new Set([
  'PRIMARY',
  'UNIQUE',
  'CHECK',
  'FOREIGN',
  'CONSTRAINT',
]);

/**
 * Parses column names (and detects single-column `INTEGER PRIMARY KEY` rowid alias)
 * from a SQLite `CREATE TABLE ... (...)` DDL statement.
 */
export function parseCreateTableColumnsWeb(sql: string): {
  columns: string[];
  rowidAliasCol: number;
} {
  if (!sql) return { columns: [], rowidAliasCol: -1 };
  const withoutRowid = /\bWITHOUT\s+ROWID\b/i.test(sql);

  // Strip SQL comments while preserving quoted identifiers/strings
  let cleaned = '';
  let i = 0;
  let quoteChar = '';
  let inBracket = false;
  while (i < sql.length) {
    const ch = sql[i];
    if (quoteChar) {
      cleaned += ch;
      if (ch === quoteChar) {
        if (sql[i + 1] === quoteChar) {
          cleaned += sql[i + 1];
          i += 2;
          continue;
        }
        quoteChar = '';
      }
      i++;
      continue;
    }
    if (inBracket) {
      cleaned += ch;
      if (ch === ']') inBracket = false;
      i++;
      continue;
    }
    if (ch === '-' && sql[i + 1] === '-') {
      i += 2;
      while (i < sql.length && sql[i] !== '\n') i++;
      continue;
    }
    if (ch === '/' && sql[i + 1] === '*') {
      i += 2;
      while (i + 1 < sql.length && !(sql[i] === '*' && sql[i + 1] === '/')) i++;
      i += 2;
      cleaned += ' ';
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') {
      quoteChar = ch;
      cleaned += ch;
      i++;
      continue;
    }
    if (ch === '[') {
      inBracket = true;
      cleaned += ch;
      i++;
      continue;
    }
    cleaned += ch;
    i++;
  }

  // Locate outermost (...) column list
  let openIdx = -1;
  let closeIdx = -1;
  let depth = 0;
  quoteChar = '';
  inBracket = false;
  for (let k = 0; k < cleaned.length; k++) {
    const ch = cleaned[k];
    if (quoteChar) {
      if (ch === quoteChar) {
        if (cleaned[k + 1] === quoteChar) {
          k++;
          continue;
        }
        quoteChar = '';
      }
      continue;
    }
    if (inBracket) {
      if (ch === ']') inBracket = false;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') {
      quoteChar = ch;
      continue;
    }
    if (ch === '[') {
      inBracket = true;
      continue;
    }
    if (ch === '(') {
      if (depth === 0) openIdx = k;
      depth++;
    } else if (ch === ')') {
      depth--;
      if (depth === 0 && openIdx >= 0) {
        closeIdx = k;
        break;
      }
    }
  }

  if (openIdx < 0 || closeIdx <= openIdx) {
    return { columns: [], rowidAliasCol: -1 };
  }

  const inner = cleaned.slice(openIdx + 1, closeIdx);
  const parts: string[] = [];
  let cur = '';
  depth = 0;
  quoteChar = '';
  inBracket = false;

  for (let k = 0; k < inner.length; k++) {
    const ch = inner[k];
    if (quoteChar) {
      cur += ch;
      if (ch === quoteChar) {
        if (inner[k + 1] === quoteChar) {
          cur += inner[k + 1];
          k++;
          continue;
        }
        quoteChar = '';
      }
      continue;
    }
    if (inBracket) {
      cur += ch;
      if (ch === ']') inBracket = false;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') {
      quoteChar = ch;
      cur += ch;
      continue;
    }
    if (ch === '[') {
      inBracket = true;
      cur += ch;
      continue;
    }
    if (ch === '(') {
      depth++;
      cur += ch;
    } else if (ch === ')') {
      depth = Math.max(0, depth - 1);
      cur += ch;
    } else if (ch === ',' && depth === 0) {
      parts.push(cur.trim());
      cur = '';
    } else {
      cur += ch;
    }
  }
  if (cur.trim()) parts.push(cur.trim());

  const columns: string[] = [];
  let rowidAliasCol = -1;

  for (const def of parts) {
    if (!def) continue;
    let colName = '';
    let rest = '';
    const first = def[0];
    if (first === '"' || first === '`') {
      let pos = 1;
      while (pos < def.length) {
        if (def[pos] === first) {
          if (def[pos + 1] === first) {
            colName += first;
            pos += 2;
            continue;
          }
          pos++;
          break;
        }
        colName += def[pos++];
      }
      rest = def.slice(pos).trim();
    } else if (first === '[') {
      const endB = def.indexOf(']', 1);
      if (endB > 1) {
        colName = def.slice(1, endB);
        rest = def.slice(endB + 1).trim();
      }
    } else {
      const m = /^([A-Za-z_][A-Za-z0-9_$]*)(.*)$/s.exec(def);
      if (!m) continue;
      const word = m[1];
      if (SQL_TABLE_CONSTRAINT_KEYWORDS.has(word.toUpperCase())) {
        continue;
      }
      colName = word;
      rest = m[2].trim();
    }
    if (!colName) continue;
    const colIdx = columns.length;
    columns.push(colName);
    if (
      !withoutRowid &&
      rowidAliasCol < 0 &&
      /^INTEGER\b/i.test(rest) &&
      /\bPRIMARY\s+KEY\b/i.test(rest) &&
      !/\bPRIMARY\s+KEY\s+DESC\b/i.test(rest)
    ) {
      rowidAliasCol = colIdx;
    }
  }

  return { columns, rowidAliasCol };
}

/**
 * Pure-TypeScript SQLite 3 database parser.
 * Reads the 100-byte header, `sqlite_master` user tables & column names from
 * `CREATE TABLE` SQL, interior (`0x05`) and leaf (`0x0D`) table B-Tree pages,
 * overflow chains, varints, all record serial types (`0..9`, BLOB hex, UTF-8/UTF-16).
 */
export function parseSqlite3TablesWeb(bytes: Uint8Array): ParsedSqliteDatabaseWeb {
  if (!isSqlite3Bytes(bytes) || bytes.length < 100) {
    throw new Error('无效的 SQLite 3 数据库文件头 / Invalid SQLite 3 database header');
  }

  const rawPageSize = readU16BE(bytes, 16);
  const pageSize = rawPageSize === 1 ? 65536 : rawPageSize;
  if (pageSize < 512 || pageSize > 65536 || (pageSize & (pageSize - 1)) !== 0) {
    throw new Error(`无效的 SQLite 页大小 / Invalid SQLite page size: ${pageSize}`);
  }
  const reserved = bytes[20];
  const usableSize = pageSize - reserved;
  if (usableSize < 480) {
    throw new Error(`无效的 SQLite 可用页大小 / Invalid SQLite usable page size: ${usableSize}`);
  }

  const encCode = readU32BE(bytes, 56);
  const encoding: SqliteTextEncodingWeb =
    encCode === 2 ? 'UTF-16LE' : encCode === 3 ? 'UTF-16BE' : 'UTF-8';

  const totalPages = Math.floor(bytes.length / pageSize);
  const maxLocal = usableSize - 35;
  const minLocal = Math.floor(((usableSize - 12) * 32) / 255) - 23;

  const readCellPayload = (
    payloadStart: number,
    pageEnd: number,
    payloadSize: number,
  ): Uint8Array | null => {
    if (payloadSize < 0 || payloadStart < 0 || payloadStart > pageEnd) return null;
    if (payloadSize <= maxLocal) {
      if (payloadStart + payloadSize > pageEnd) return null;
      return bytes.subarray(payloadStart, payloadStart + payloadSize);
    }
    const k = minLocal + ((payloadSize - minLocal) % (usableSize - 4));
    const localSize = k <= maxLocal ? k : minLocal;
    if (payloadStart + localSize + 4 > pageEnd) return null;

    const full = new Uint8Array(payloadSize);
    full.set(bytes.subarray(payloadStart, payloadStart + localSize), 0);
    let written = localSize;
    let ovPage = readU32BE(bytes, payloadStart + localSize);
    const visitedOv = new Set<number>();

    while (written < payloadSize && ovPage >= 1 && ovPage <= totalPages) {
      if (visitedOv.has(ovPage) || visitedOv.size >= MAX_SQLITE_OVERFLOW_HOPS) break;
      visitedOv.add(ovPage);
      const ovOff = (ovPage - 1) * pageSize;
      if (ovOff + usableSize > bytes.length) break;
      const nextOv = readU32BE(bytes, ovOff);
      const chunkCap = usableSize - 4;
      const take = Math.min(chunkCap, payloadSize - written);
      full.set(bytes.subarray(ovOff + 4, ovOff + 4 + take), written);
      written += take;
      ovPage = nextOv;
    }

    return written === payloadSize ? full : full.subarray(0, written);
  };

  const readTableBTree = (rootPage: number, rowidAliasCol: number): string[][] => {
    const rows: string[][] = [];
    const visited = new Set<number>();

    const walk = (pageNo: number) => {
      if (pageNo < 1 || pageNo > totalPages) return;
      if (visited.has(pageNo) || visited.size >= MAX_SQLITE_PAGES_VISITED) return;
      if (rows.length >= MAX_SQLITE_ROWS_PER_TABLE) return;
      visited.add(pageNo);

      const pageStart = (pageNo - 1) * pageSize;
      const pageEnd = pageStart + usableSize;
      if (pageEnd > bytes.length) return;
      const hdrOff = pageNo === 1 ? pageStart + 100 : pageStart;
      if (hdrOff + 8 > pageEnd) return;

      const pageType = bytes[hdrOff];
      const cellCount = readU16BE(bytes, hdrOff + 3);

      if (pageType === 0x05) {
        // Interior table B-tree page
        if (hdrOff + 12 > pageEnd) return;
        const rightMost = readU32BE(bytes, hdrOff + 8);
        const ptrArrayOff = hdrOff + 12;
        for (let c = 0; c < cellCount; c++) {
          if (rows.length >= MAX_SQLITE_ROWS_PER_TABLE) return;
          if (ptrArrayOff + (c + 1) * 2 > pageEnd) break;
          const cellRel = readU16BE(bytes, ptrArrayOff + c * 2);
          const cellAbs = pageStart + cellRel;
          if (cellAbs + 4 > pageEnd) continue;
          const leftChild = readU32BE(bytes, cellAbs);
          walk(leftChild);
        }
        if (rightMost >= 1) walk(rightMost);
      } else if (pageType === 0x0d) {
        // Leaf table B-tree page
        const ptrArrayOff = hdrOff + 8;
        for (let c = 0; c < cellCount; c++) {
          if (rows.length >= MAX_SQLITE_ROWS_PER_TABLE) return;
          if (ptrArrayOff + (c + 1) * 2 > pageEnd) break;
          const cellRel = readU16BE(bytes, ptrArrayOff + c * 2);
          const cellAbs = pageStart + cellRel;
          if (cellAbs >= pageEnd) continue;

          const sizeRes = readSqliteVarint(bytes, cellAbs, pageEnd);
          if (!sizeRes) continue;
          const rowIdRes = readSqliteVarint(bytes, sizeRes.nextOffset, pageEnd);
          if (!rowIdRes) continue;

          const payloadSize = Number(sizeRes.value);
          const payload = readCellPayload(rowIdRes.nextOffset, pageEnd, payloadSize);
          if (!payload) continue;

          const record = decodeSqliteRecord(payload, encoding, rowIdRes.value, rowidAliasCol);
          rows.push(record);
        }
      }
    };

    walk(rootPage);
    return rows;
  };

  // Read sqlite_master on page 1: (type, name, tbl_name, rootpage, sql)
  const masterRows = readTableBTree(1, -1);
  const tables: SqliteTableDataWeb[] = [];
  const seenTableNames = new Set<string>();

  for (const mRow of masterRows) {
    const objType = (mRow[0] ?? '').toLowerCase();
    const tblName = mRow[1] ?? '';
    const rootPage = Number.parseInt(mRow[3] ?? '', 10);
    const createSql = mRow[4] ?? '';

    if (objType !== 'table') continue;
    if (!tblName || tblName.toLowerCase().startsWith('sqlite_')) continue;
    if (!Number.isFinite(rootPage) || rootPage < 1 || rootPage > totalPages) continue;
    if (seenTableNames.has(tblName)) continue;
    seenTableNames.add(tblName);

    const parsedCols = parseCreateTableColumnsWeb(createSql);
    const rawRows = readTableBTree(rootPage, parsedCols.rowidAliasCol);

    let width = parsedCols.columns.length;
    for (let r = 0; r < rawRows.length; r++) {
      if (rawRows[r].length > width) width = rawRows[r].length;
    }

    const headers: string[] = [];
    for (let c = 0; c < width; c++) {
      headers.push(parsedCols.columns[c] || `col_${c + 1}`);
    }
    const normalizedRows = rawRows.map((row) => {
      if (row.length === width) return row;
      const padded = row.slice(0, width);
      while (padded.length < width) padded.push('');
      return padded;
    });

    tables.push({
      name: tblName,
      rootPage,
      sql: createSql,
      headers,
      rows: normalizedRows,
    });
  }

  return {
    pageSize,
    encoding,
    tableNames: tables.map((t) => t.name),
    tables,
  };
}

export function parseSqlite3SheetWeb(
  bytes: Uint8Array,
  requestedTable?: string | null,
): ParsedTableSheetWeb {
  const db = parseSqlite3TablesWeb(bytes);
  if (db.tables.length === 0) {
    return { headers: [], rows: [], sheetNames: [], activeSheet: null };
  }
  const wanted = (requestedTable ?? '').trim();
  const chosen =
    (wanted ? db.tables.find((t) => t.name === wanted) : undefined) ??
    (wanted
      ? db.tables.find((t) => t.name.toLowerCase() === wanted.toLowerCase())
      : undefined) ??
    db.tables[0];
  return {
    headers: chosen.headers,
    rows: chosen.rows,
    sheetNames: db.tableNames,
    activeSheet: chosen.name,
  };
}

// ============================================================================
// 2. Extra Table Formats: JSONL/NDJSON, Markdown Pipe Tables & Fixed-Width
// ============================================================================

export interface ParsedPlainTableWeb {
  headers: string[];
  rows: string[][];
}

export interface ParsedMarkdownTableWeb {
  name: string;
  headers: string[];
  rows: string[][];
}

function stringifyJsonCell(val: unknown): string {
  if (val === null || val === undefined) return '';
  if (typeof val === 'object') return JSON.stringify(val);
  return String(val);
}

/**
 * Parses JSON Lines / NDJSON text into `{ headers, rows }` preserving key insertion order.
 */
export function parseJsonlTableWeb(text: string): ParsedPlainTableWeb {
  const clean = (text || '').replace(/^\uFEFF/, '');
  const rawLines = clean.split(/\r?\n/);
  const parsedItems: unknown[] = [];

  for (let i = 0; i < rawLines.length; i++) {
    const trimmed = rawLines[i].trim();
    if (!trimmed) continue;
    try {
      parsedItems.push(JSON.parse(trimmed));
    } catch (err) {
      throw new Error(
        `JSONL 第 ${i + 1} 行解析失败 / Invalid JSONL at line ${i + 1}: ${
          err instanceof Error ? err.message : String(err)
        }`,
      );
    }
  }

  if (parsedItems.length === 0) {
    return { headers: [], rows: [] };
  }

  const hasObject = parsedItems.some(
    (item) => item !== null && typeof item === 'object' && !Array.isArray(item),
  );
  if (hasObject) {
    const headers: string[] = [];
    const seen = new Set<string>();
    for (const item of parsedItems) {
      if (item !== null && typeof item === 'object' && !Array.isArray(item)) {
        for (const key of Object.keys(item as Record<string, unknown>)) {
          if (!seen.has(key)) {
            seen.add(key);
            headers.push(key);
          }
        }
      }
    }
    const rows = parsedItems.map((item) => {
      if (item !== null && typeof item === 'object' && !Array.isArray(item)) {
        const obj = item as Record<string, unknown>;
        return headers.map((h) => stringifyJsonCell(obj[h]));
      }
      const row = new Array<string>(headers.length).fill('');
      if (headers.length > 0) row[0] = stringifyJsonCell(item);
      return row;
    });
    return { headers, rows };
  }

  const hasArray = parsedItems.some((item) => Array.isArray(item));
  if (hasArray) {
    let maxCols = 0;
    const rawRows = parsedItems.map((item) => {
      const cells = Array.isArray(item)
        ? item.map(stringifyJsonCell)
        : [stringifyJsonCell(item)];
      if (cells.length > maxCols) maxCols = cells.length;
      return cells;
    });
    const headers = Array.from({ length: maxCols }, (_, idx) => `Col ${idx + 1}`);
    const rows = rawRows.map((r) => {
      while (r.length < maxCols) r.push('');
      return r;
    });
    return { headers, rows };
  }

  return {
    headers: ['value'],
    rows: parsedItems.map((v) => [stringifyJsonCell(v)]),
  };
}

function splitMarkdownPipeRow(line: string): string[] {
  let s = line.trim();
  if (s.startsWith('|')) s = s.slice(1);
  if (s.endsWith('|') && !s.endsWith('\\|')) s = s.slice(0, -1);

  const cells: string[] = [];
  let cur = '';
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (ch === '\\' && i + 1 < s.length && s[i + 1] === '|') {
      cur += '|';
      i++;
    } else if (ch === '|') {
      cells.push(cur.trim());
      cur = '';
    } else {
      cur += ch;
    }
  }
  cells.push(cur.trim());
  return cells;
}

function isMarkdownSeparatorLine(line: string): boolean {
  if (!line.includes('|') && !line.includes('-')) return false;
  const trimmed = line.trim();
  if (!trimmed || !trimmed.includes('-')) return false;
  const cells = splitMarkdownPipeRow(trimmed);
  if (cells.length === 0) return false;
  // Require either a pipe character or multiple columns so `---` thematic breaks are not mistaken
  if (!trimmed.includes('|')) return false;
  return cells.every((cell) => /^:?-{1,}:?$/.test(cell.replace(/\s+/g, '')));
}

/**
 * Extracts all GitHub-Flavored Markdown pipe tables from a Markdown document.
 * Skips fenced code blocks and assigns sheet labels `Table 1`, `Table 2`, etc.
 */
export function parseMarkdownTablesWeb(text: string): ParsedMarkdownTableWeb[] {
  const clean = (text || '').replace(/^\uFEFF/, '');
  const lines = clean.split(/\r?\n/);
  const tables: ParsedMarkdownTableWeb[] = [];
  let inFence = false;
  let fenceChar = '';
  let i = 0;

  while (i < lines.length) {
    const trimmed = lines[i].trim();
    const fenceMatch = /^(```+|~~~+)/.exec(trimmed);
    if (fenceMatch) {
      if (!inFence) {
        inFence = true;
        fenceChar = fenceMatch[1][0];
      } else if (trimmed.startsWith(fenceChar.repeat(3))) {
        inFence = false;
        fenceChar = '';
      }
      i++;
      continue;
    }
    if (inFence) {
      i++;
      continue;
    }

    if (
      i + 1 < lines.length &&
      lines[i].includes('|') &&
      isMarkdownSeparatorLine(lines[i + 1])
    ) {
      const headerCells = splitMarkdownPipeRow(lines[i]);
      const sepCells = splitMarkdownPipeRow(lines[i + 1]);
      if (headerCells.length > 0 && sepCells.length > 0) {
        const rawBody: string[][] = [];
        let j = i + 2;
        while (j < lines.length) {
          const rowLine = lines[j].trim();
          if (!rowLine || !rowLine.includes('|') || /^(```+|~~~+|#{1,6}\s)/.test(rowLine)) {
            break;
          }
          if (isMarkdownSeparatorLine(rowLine)) break;
          rawBody.push(splitMarkdownPipeRow(lines[j]));
          j++;
        }

        let width = headerCells.length;
        for (const r of rawBody) {
          if (r.length > width) width = r.length;
        }
        const headers = headerCells.slice();
        while (headers.length < width) headers.push(`Col ${headers.length + 1}`);
        const rows = rawBody.map((r) => {
          const copy = r.slice(0, width);
          while (copy.length < width) copy.push('');
          return copy;
        });

        tables.push({
          name: `Table ${tables.length + 1}`,
          headers,
          rows,
        });
        i = j;
        continue;
      }
    }
    i++;
  }

  return tables;
}

/**
 * Parses fixed-width columnar text safely across Unicode code-point boundaries.
 */
export function parseFixedWidthTableWeb(
  text: string,
  widths: number[],
  hasHeader = true,
): ParsedPlainTableWeb {
  const clean = (text || '').replace(/^\uFEFF/, '');
  const rawLines = clean.split(/\r?\n/).filter((l) => l.length > 0);
  if (rawLines.length === 0) return { headers: [], rows: [] };

  const validWidths = (widths || [])
    .map((w) => Math.floor(Number(w)))
    .filter((w) => Number.isFinite(w) && w > 0);

  const grid: string[][] = rawLines.map((line) => {
    if (validWidths.length === 0) return [line.trim()];
    const chars = Array.from(line);
    const cells: string[] = [];
    let pos = 0;
    for (let idx = 0; idx < validWidths.length; idx++) {
      const w = validWidths[idx];
      const slice = pos < chars.length ? chars.slice(pos, pos + w).join('') : '';
      cells.push(slice.trim());
      pos += w;
    }
    return cells;
  });

  if (hasHeader) {
    const headers = grid[0].map((h, idx) => h || `Col ${idx + 1}`);
    return { headers, rows: grid.slice(1) };
  }
  const colCount = validWidths.length > 0 ? validWidths.length : 1;
  return {
    headers: Array.from({ length: colCount }, (_, idx) => `Col ${idx + 1}`),
    rows: grid,
  };
}

// ============================================================================
// 3. Per-Column Numeric Summary Statistics
// ============================================================================

export interface TableColumnSummaryWeb {
  colIndex: number;
  name: string;
  leftNonEmpty: number;
  rightNonEmpty: number;
  leftNumericCount: number;
  rightNumericCount: number;
  leftSum: number | null;
  rightSum: number | null;
  sumDelta: number | null;
  leftAvg: number | null;
  rightAvg: number | null;
  leftMin: number | null;
  rightMin: number | null;
  leftMax: number | null;
  rightMax: number | null;
}

const CURRENCY_PREFIX_RE = /^[¥$€£₹₩₽]\s*/;
const STRICT_NUMBER_RE = /^[+-]?(?:\d+(?:\.\d+)?|\.\d+)(?:[eE][+-]?\d+)?$/;

export function parseNumericTableCellWeb(raw: string | null | undefined): number | null {
  if (raw == null) return null;
  let s = raw.trim();
  if (!s) return null;

  // Allow optional sign before or after currency prefix (e.g. "-$1,234.50" or "$-1,234.50")
  let signPrefix = '';
  if (s[0] === '+' || s[0] === '-') {
    signPrefix = s[0];
    s = s.slice(1).trim();
  }
  if (CURRENCY_PREFIX_RE.test(s)) {
    s = s.replace(CURRENCY_PREFIX_RE, '').trim();
    if (!signPrefix && (s[0] === '+' || s[0] === '-')) {
      signPrefix = s[0];
      s = s.slice(1).trim();
    }
  }

  // Strip valid thousands commas (e.g. "1,234,567.89") without accepting arbitrary comma lists
  if (s.includes(',')) {
    if (!/^\d{1,3}(?:,\d{3})+(?:\.\d+)?$/.test(s)) return null;
    s = s.replace(/,/g, '');
  }

  const candidate = signPrefix + s;
  if (!STRICT_NUMBER_RE.test(candidate)) return null;
  const val = Number(candidate);
  return Number.isFinite(val) ? val : null;
}

/**
 * Computes per-column non-empty counts and numeric aggregates (count, sum, delta,
 * avg, min, max) across aligned table comparison rows.
 */
export function computeTableColumnSummariesWeb(
  columns: Array<string | TableColumnInfo>,
  rows: TableAlignedRow[],
): TableColumnSummaryWeb[] {
  const summaries: TableColumnSummaryWeb[] = [];

  for (let c = 0; c < columns.length; c++) {
    const colDef = columns[c];
    const name = typeof colDef === 'string' ? colDef : colDef.name;

    let leftNonEmpty = 0;
    let rightNonEmpty = 0;
    let leftNumericCount = 0;
    let rightNumericCount = 0;
    let leftSumAcc = 0;
    let rightSumAcc = 0;
    let leftMinVal = Infinity;
    let leftMaxVal = -Infinity;
    let rightMinVal = Infinity;
    let rightMaxVal = -Infinity;

    for (let r = 0; r < rows.length; r++) {
      const cell = rows[r].cells[c];
      if (!cell) continue;

      if (cell.left != null && cell.left.trim() !== '') {
        leftNonEmpty++;
        const n = parseNumericTableCellWeb(cell.left);
        if (n !== null) {
          leftNumericCount++;
          leftSumAcc += n;
          if (n < leftMinVal) leftMinVal = n;
          if (n > leftMaxVal) leftMaxVal = n;
        }
      }
      if (cell.right != null && cell.right.trim() !== '') {
        rightNonEmpty++;
        const n = parseNumericTableCellWeb(cell.right);
        if (n !== null) {
          rightNumericCount++;
          rightSumAcc += n;
          if (n < rightMinVal) rightMinVal = n;
          if (n > rightMaxVal) rightMaxVal = n;
        }
      }
    }

    const leftSum = leftNumericCount > 0 ? leftSumAcc : null;
    const rightSum = rightNumericCount > 0 ? rightSumAcc : null;
    const sumDelta = leftSum !== null && rightSum !== null ? rightSum - leftSum : null;

    summaries.push({
      colIndex: c,
      name,
      leftNonEmpty,
      rightNonEmpty,
      leftNumericCount,
      rightNumericCount,
      leftSum,
      rightSum,
      sumDelta,
      leftAvg: leftNumericCount > 0 ? leftSumAcc / leftNumericCount : null,
      rightAvg: rightNumericCount > 0 ? rightSumAcc / rightNumericCount : null,
      leftMin: leftNumericCount > 0 ? leftMinVal : null,
      rightMin: rightNumericCount > 0 ? rightMinVal : null,
      leftMax: leftNumericCount > 0 ? leftMaxVal : null,
      rightMax: rightNumericCount > 0 ? rightMaxVal : null,
    });
  }

  return summaries;
}

// ============================================================================
// 4. 3-Way Cell-Level Table Merge Engine
// ============================================================================

export type TableMergeRowKindWeb =
  | 'equal'
  | 'autoLeft'
  | 'autoRight'
  | 'autoBothSame'
  | 'conflict'
  | 'addedLeft'
  | 'addedRight'
  | 'deletedLeft'
  | 'deletedRight';

export interface TableMergeCellWeb {
  base: string | null;
  left: string | null;
  right: string | null;
  merged: string | null;
  status: TableMergeRowKindWeb;
  conflict: boolean;
}

export interface TableMergeRowWeb {
  rowIndex: number;
  baseRowNo: number | null;
  leftRowNo: number | null;
  rightRowNo: number | null;
  keyLabel: string | null;
  kind: TableMergeRowKindWeb;
  conflict: boolean;
  cells: TableMergeCellWeb[];
}

export interface TableMergeSummaryWeb {
  totalRows: number;
  equalRows: number;
  autoMergedRows: number;
  autoLeftRows: number;
  autoRightRows: number;
  autoBothSameRows: number;
  addedLeftRows: number;
  addedRightRows: number;
  deletedLeftRows: number;
  deletedRightRows: number;
  conflictRows: number;
  conflictCells: number;
}

export interface TableMergeResultWeb {
  headers: string[];
  rows: TableMergeRowWeb[];
  summary: TableMergeSummaryWeb;
}

export interface TableMergeInputWeb {
  headers: string[];
  rows: string[][];
}

export interface TableMergeOptionsWeb {
  keyColumns?: number[];
  ignoreCase?: boolean;
  ignoreWhitespace?: boolean;
  numericTolerance?: number | null;
  ignoredColumns?: number[];
  alignByHeader?: boolean;
}

function normalizeMergeInput(
  input: TableMergeInputWeb | string[][],
): TableMergeInputWeb {
  if (Array.isArray(input)) {
    if (input.length === 0) return { headers: [], rows: [] };
    return { headers: input[0], rows: input.slice(1) };
  }
  return {
    headers: Array.isArray(input?.headers) ? input.headers : [],
    rows: Array.isArray(input?.rows) ? input.rows : [],
  };
}

/**
 * Performs cell-level 3-way table merge (`base`, `left`, `right`) with optional key-column
 * alignment, numeric tolerance, and case/whitespace rules. Auto-merges non-overlapping
 * changes and flags true cell & row conflicts.
 */
export function mergeTablesThreeWayWeb(
  baseTableInput: TableMergeInputWeb | string[][],
  leftTableInput: TableMergeInputWeb | string[][],
  rightTableInput: TableMergeInputWeb | string[][],
  options?: TableMergeOptionsWeb,
): TableMergeResultWeb {
  const baseTable = normalizeMergeInput(baseTableInput);
  const leftTable = normalizeMergeInput(leftTableInput);
  const rightTable = normalizeMergeInput(rightTableInput);

  const opts = options ?? {};
  const ignoreCase = Boolean(opts.ignoreCase);
  const ignoreWhitespace = Boolean(opts.ignoreWhitespace);
  const numericTolerance = opts.numericTolerance ?? null;
  const ignoredSet = new Set<number>(opts.ignoredColumns ?? []);
  const keyCols = (opts.keyColumns ?? []).filter((c) => Number.isInteger(c) && c >= 0);

  // Build unified column mapping
  let headers: string[] = [];
  let baseMap: Array<number | null> = [];
  let leftMap: Array<number | null> = [];
  let rightMap: Array<number | null> = [];

  if (opts.alignByHeader) {
    const normH = (h: string) => (ignoreCase ? h.trim().toLowerCase() : h.trim());
    const colByKey = new Map<string, number>();

    const ensureCol = (rawName: string): number => {
      const key = normH(rawName);
      const existing = colByKey.get(key);
      if (existing !== undefined) return existing;
      const idx = headers.length;
      headers.push(rawName || `Col ${idx + 1}`);
      baseMap.push(null);
      leftMap.push(null);
      rightMap.push(null);
      colByKey.set(key, idx);
      return idx;
    };

    baseTable.headers.forEach((h, bi) => {
      const idx = ensureCol(h);
      if (baseMap[idx] === null) baseMap[idx] = bi;
    });
    leftTable.headers.forEach((h, li) => {
      const idx = ensureCol(h);
      if (leftMap[idx] === null) leftMap[idx] = li;
    });
    rightTable.headers.forEach((h, ri) => {
      const idx = ensureCol(h);
      if (rightMap[idx] === null) rightMap[idx] = ri;
    });
  } else {
    let maxCols = Math.max(
      baseTable.headers.length,
      leftTable.headers.length,
      rightTable.headers.length,
    );
    for (const r of baseTable.rows) if (r.length > maxCols) maxCols = r.length;
    for (const r of leftTable.rows) if (r.length > maxCols) maxCols = r.length;
    for (const r of rightTable.rows) if (r.length > maxCols) maxCols = r.length;

    headers = Array.from(
      { length: maxCols },
      (_, i) =>
        baseTable.headers[i] || leftTable.headers[i] || rightTable.headers[i] || `Col ${i + 1}`,
    );
    baseMap = Array.from({ length: maxCols }, (_, i) => i);
    leftMap = Array.from({ length: maxCols }, (_, i) => i);
    rightMap = Array.from({ length: maxCols }, (_, i) => i);
  }

  const colCount = headers.length;

  const readCell = (row: string[] | null, map: Array<number | null>, c: number): string | null => {
    if (!row) return null;
    const srcIdx = map[c];
    if (srcIdx === null) return '';
    return row[srcIdx] ?? '';
  };

  const cellsEqual = (a: string, b: string, c: number): boolean => {
    if (ignoredSet.has(c)) return true;
    let sa = ignoreWhitespace ? a.trim() : a;
    let sb = ignoreWhitespace ? b.trim() : b;
    if (numericTolerance != null) {
      const fa = parseNumericTableCellWeb(sa);
      const fb = parseNumericTableCellWeb(sb);
      if (fa !== null && fb !== null && Math.abs(fa - fb) <= numericTolerance) {
        return true;
      }
    }
    if (ignoreCase) {
      sa = sa.toLowerCase();
      sb = sb.toLowerCase();
    }
    return sa === sb;
  };

  const rowValuesEqual = (
    a: string[],
    aMap: Array<number | null>,
    b: string[],
    bMap: Array<number | null>,
  ): boolean => {
    for (let c = 0; c < colCount; c++) {
      const va = readCell(a, aMap, c) ?? '';
      const vb = readCell(b, bMap, c) ?? '';
      if (!cellsEqual(va, vb, c)) return false;
    }
    return true;
  };

  interface AlignedTriple {
    baseRowNo: number | null;
    leftRowNo: number | null;
    rightRowNo: number | null;
    base: string[] | null;
    left: string[] | null;
    right: string[] | null;
    keyLabel: string | null;
  }

  const triples: AlignedTriple[] = [];

  if (keyCols.length > 0) {
    const makeKey = (row: string[], map: Array<number | null>): string =>
      keyCols
        .map((c) => {
          const raw = readCell(row, map, c) ?? '';
          const v = ignoreWhitespace ? raw.trim() : raw;
          return ignoreCase ? v.toLowerCase() : v;
        })
        .join(' | ');

    const baseBuckets = new Map<string, Array<[number, string[]]>>();
    const leftBuckets = new Map<string, Array<[number, string[]]>>();
    const rightBuckets = new Map<string, Array<[number, string[]]>>();
    const keyOrder: string[] = [];
    const seenKeys = new Set<string>();

    const record = (
      buckets: Map<string, Array<[number, string[]]>>,
      rows: string[][],
      map: Array<number | null>,
    ) => {
      rows.forEach((row, idx) => {
        const k = makeKey(row, map);
        if (!seenKeys.has(k)) {
          seenKeys.add(k);
          keyOrder.push(k);
        }
        let arr = buckets.get(k);
        if (!arr) {
          arr = [];
          buckets.set(k, arr);
        }
        arr.push([idx + 1, row]);
      });
    };

    record(baseBuckets, baseTable.rows, baseMap);
    record(leftBuckets, leftTable.rows, leftMap);
    record(rightBuckets, rightTable.rows, rightMap);

    for (const k of keyOrder) {
      const ba = baseBuckets.get(k) ?? [];
      const la = leftBuckets.get(k) ?? [];
      const ra = rightBuckets.get(k) ?? [];
      const count = Math.max(ba.length, la.length, ra.length);
      for (let i = 0; i < count; i++) {
        triples.push({
          baseRowNo: ba[i]?.[0] ?? null,
          leftRowNo: la[i]?.[0] ?? null,
          rightRowNo: ra[i]?.[0] ?? null,
          base: ba[i]?.[1] ?? null,
          left: la[i]?.[1] ?? null,
          right: ra[i]?.[1] ?? null,
          keyLabel: k,
        });
      }
    }
  } else {
    const count = Math.max(baseTable.rows.length, leftTable.rows.length, rightTable.rows.length);
    for (let i = 0; i < count; i++) {
      triples.push({
        baseRowNo: i < baseTable.rows.length ? i + 1 : null,
        leftRowNo: i < leftTable.rows.length ? i + 1 : null,
        rightRowNo: i < rightTable.rows.length ? i + 1 : null,
        base: baseTable.rows[i] ?? null,
        left: leftTable.rows[i] ?? null,
        right: rightTable.rows[i] ?? null,
        keyLabel: null,
      });
    }
  }

  const summary: TableMergeSummaryWeb = {
    totalRows: 0,
    equalRows: 0,
    autoMergedRows: 0,
    autoLeftRows: 0,
    autoRightRows: 0,
    autoBothSameRows: 0,
    addedLeftRows: 0,
    addedRightRows: 0,
    deletedLeftRows: 0,
    deletedRightRows: 0,
    conflictRows: 0,
    conflictCells: 0,
  };

  const mergedRows: TableMergeRowWeb[] = [];

  for (const t of triples) {
    const cells: TableMergeCellWeb[] = [];
    let rowKind: TableMergeRowKindWeb = 'equal';
    let rowConflict = false;

    if (t.base && t.left && t.right) {
      let hasLeftChange = false;
      let hasRightChange = false;
      let hasBothSame = false;

      for (let c = 0; c < colCount; c++) {
        const bv = readCell(t.base, baseMap, c) ?? '';
        const lv = readCell(t.left, leftMap, c) ?? '';
        const rv = readCell(t.right, rightMap, c) ?? '';
        const lEqB = cellsEqual(lv, bv, c);
        const rEqB = cellsEqual(rv, bv, c);

        if (lEqB && rEqB) {
          cells.push({ base: bv, left: lv, right: rv, merged: bv, status: 'equal', conflict: false });
        } else if (!lEqB && rEqB) {
          hasLeftChange = true;
          cells.push({ base: bv, left: lv, right: rv, merged: lv, status: 'autoLeft', conflict: false });
        } else if (lEqB && !rEqB) {
          hasRightChange = true;
          cells.push({ base: bv, left: lv, right: rv, merged: rv, status: 'autoRight', conflict: false });
        } else if (cellsEqual(lv, rv, c)) {
          hasBothSame = true;
          cells.push({ base: bv, left: lv, right: rv, merged: lv, status: 'autoBothSame', conflict: false });
        } else {
          rowConflict = true;
          summary.conflictCells++;
          cells.push({ base: bv, left: lv, right: rv, merged: lv, status: 'conflict', conflict: true });
        }
      }

      if (rowConflict) rowKind = 'conflict';
      else if (hasBothSame || (hasLeftChange && hasRightChange)) rowKind = 'autoBothSame';
      else if (hasLeftChange) rowKind = 'autoLeft';
      else if (hasRightChange) rowKind = 'autoRight';
      else rowKind = 'equal';
    } else if (!t.base && t.left && !t.right) {
      rowKind = 'addedLeft';
      for (let c = 0; c < colCount; c++) {
        const lv = readCell(t.left, leftMap, c) ?? '';
        cells.push({ base: null, left: lv, right: null, merged: lv, status: 'addedLeft', conflict: false });
      }
    } else if (!t.base && !t.left && t.right) {
      rowKind = 'addedRight';
      for (let c = 0; c < colCount; c++) {
        const rv = readCell(t.right, rightMap, c) ?? '';
        cells.push({ base: null, left: null, right: rv, merged: rv, status: 'addedRight', conflict: false });
      }
    } else if (!t.base && t.left && t.right) {
      for (let c = 0; c < colCount; c++) {
        const lv = readCell(t.left, leftMap, c) ?? '';
        const rv = readCell(t.right, rightMap, c) ?? '';
        if (cellsEqual(lv, rv, c)) {
          cells.push({ base: null, left: lv, right: rv, merged: lv, status: 'autoBothSame', conflict: false });
        } else {
          rowConflict = true;
          summary.conflictCells++;
          cells.push({ base: null, left: lv, right: rv, merged: lv, status: 'conflict', conflict: true });
        }
      }
      rowKind = rowConflict ? 'conflict' : 'autoBothSame';
    } else if (t.base && !t.left && t.right) {
      const rightUnchanged = rowValuesEqual(t.base, baseMap, t.right, rightMap);
      if (rightUnchanged) {
        rowKind = 'deletedLeft';
        for (let c = 0; c < colCount; c++) {
          const bv = readCell(t.base, baseMap, c) ?? '';
          const rv = readCell(t.right, rightMap, c) ?? '';
          cells.push({ base: bv, left: null, right: rv, merged: null, status: 'deletedLeft', conflict: false });
        }
      } else {
        rowKind = 'conflict';
        rowConflict = true;
        for (let c = 0; c < colCount; c++) {
          const bv = readCell(t.base, baseMap, c) ?? '';
          const rv = readCell(t.right, rightMap, c) ?? '';
          const cellDiff = !cellsEqual(bv, rv, c);
          if (cellDiff) summary.conflictCells++;
          cells.push({
            base: bv,
            left: null,
            right: rv,
            merged: rv,
            status: cellDiff ? 'conflict' : 'deletedLeft',
            conflict: cellDiff,
          });
        }
      }
    } else if (t.base && t.left && !t.right) {
      const leftUnchanged = rowValuesEqual(t.base, baseMap, t.left, leftMap);
      if (leftUnchanged) {
        rowKind = 'deletedRight';
        for (let c = 0; c < colCount; c++) {
          const bv = readCell(t.base, baseMap, c) ?? '';
          const lv = readCell(t.left, leftMap, c) ?? '';
          cells.push({ base: bv, left: lv, right: null, merged: null, status: 'deletedRight', conflict: false });
        }
      } else {
        rowKind = 'conflict';
        rowConflict = true;
        for (let c = 0; c < colCount; c++) {
          const bv = readCell(t.base, baseMap, c) ?? '';
          const lv = readCell(t.left, leftMap, c) ?? '';
          const cellDiff = !cellsEqual(bv, lv, c);
          if (cellDiff) summary.conflictCells++;
          cells.push({
            base: bv,
            left: lv,
            right: null,
            merged: lv,
            status: cellDiff ? 'conflict' : 'deletedRight',
            conflict: cellDiff,
          });
        }
      }
    } else if (t.base && !t.left && !t.right) {
      rowKind = 'deletedLeft';
      for (let c = 0; c < colCount; c++) {
        const bv = readCell(t.base, baseMap, c) ?? '';
        cells.push({ base: bv, left: null, right: null, merged: null, status: 'deletedLeft', conflict: false });
      }
    }

    summary.totalRows++;
    if (rowKind === 'equal') summary.equalRows++;
    else if (rowKind === 'conflict') summary.conflictRows++;
    else {
      summary.autoMergedRows++;
      if (rowKind === 'autoLeft') summary.autoLeftRows++;
      else if (rowKind === 'autoRight') summary.autoRightRows++;
      else if (rowKind === 'autoBothSame') summary.autoBothSameRows++;
      else if (rowKind === 'addedLeft') summary.addedLeftRows++;
      else if (rowKind === 'addedRight') summary.addedRightRows++;
      else if (rowKind === 'deletedLeft') summary.deletedLeftRows++;
      else if (rowKind === 'deletedRight') summary.deletedRightRows++;
    }

    mergedRows.push({
      rowIndex: mergedRows.length,
      baseRowNo: t.baseRowNo,
      leftRowNo: t.leftRowNo,
      rightRowNo: t.rightRowNo,
      keyLabel: t.keyLabel,
      kind: rowKind,
      conflict: rowConflict,
      cells,
    });
  }

  return {
    headers,
    rows: mergedRows,
    summary,
  };
}
