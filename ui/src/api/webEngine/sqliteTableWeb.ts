/**
 * Pure-TypeScript SQLite 3 binary parser, extra tabular format loaders
 * (JSONL/NDJSON, Markdown pipe tables, Fixed-Width columns), numeric column
 * summary statistics, and 3-way cell-level table merge engine for ClearDiff.
 */

import type { TableAlignedRow, TableColumnInfo, TableCompareResult } from '../types';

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

export interface SqliteSchemaObjectWeb {
  objType: string;
  name: string;
  tblName: string;
  sql: string;
}

export type SqliteSchemaDiffKindWeb = 'equal' | 'modified' | 'leftOnly' | 'rightOnly';

export interface SqliteSchemaDiffItemWeb {
  objType: string;
  name: string;
  tblName: string;
  status: SqliteSchemaDiffKindWeb;
  leftSql: string | null;
  rightSql: string | null;
  addedColumns: string[];
  removedColumns: string[];
}

export interface SqliteSchemaDiffResultWeb {
  leftPath: string;
  rightPath: string;
  equalCount: number;
  modifiedCount: number;
  leftOnlyCount: number;
  rightOnlyCount: number;
  items: SqliteSchemaDiffItemWeb[];
  migrationSqlLr: string;
  migrationSqlRl: string;
}

export interface ParsedSqliteDatabaseWeb {
  pageSize: number;
  encoding: SqliteTextEncodingWeb;
  tableNames: string[];
  tables: SqliteTableDataWeb[];
  schemaObjects: SqliteSchemaObjectWeb[];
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
  const schemaObjects: SqliteSchemaObjectWeb[] = [];
  const seenTableNames = new Set<string>();

  for (const mRow of masterRows) {
    const objType = (mRow[0] ?? '').toLowerCase();
    const objName = mRow[1] ?? '';
    const tblRefName = mRow[2] ?? '';
    const rootPage = Number.parseInt(mRow[3] ?? '', 10);
    const createSql = mRow[4] ?? '';

    const isUserObj =
      (objType === 'table' || objType === 'view' || objType === 'index' || objType === 'trigger') &&
      objName !== '' &&
      !objName.toLowerCase().startsWith('sqlite_') &&
      !tblRefName.toLowerCase().startsWith('sqlite_');
    if (isUserObj && (objType === 'table' || createSql.trim() !== '')) {
      schemaObjects.push({
        objType,
        name: objName,
        tblName: tblRefName,
        sql: createSql,
      });
    }

    if (objType !== 'table') continue;
    if (!objName || objName.toLowerCase().startsWith('sqlite_')) continue;
    if (!Number.isFinite(rootPage) || rootPage < 1 || rootPage > totalPages) continue;
    if (seenTableNames.has(objName)) continue;
    seenTableNames.add(objName);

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
      name: objName,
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
    schemaObjects,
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
    if (ch === '\\' && i + 1 < s.length && (s[i + 1] === '|' || s[i + 1] === '\\')) {
      cur += s[i + 1];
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

// ============================================================================
// 5. SQLite Schema DDL Diff & Bidirectional Migration SQL Generator
// ============================================================================

function schemaObjTypeOrderWeb(objType: string): number {
  if (objType === 'table') return 0;
  if (objType === 'view') return 1;
  if (objType === 'index') return 2;
  if (objType === 'trigger') return 3;
  return 4;
}

function normalizeDdlForCompareWeb(sql: string): string {
  const trimmed = sql.trim().replace(/;+$/, '').trim();
  const len = trimmed.length;
  let i = 0;
  let out = '';
  let pendingSpace = false;

  const pushSpace = () => {
    if (pendingSpace && out.length > 0 && !out.endsWith('(')) out += ' ';
    pendingSpace = false;
  };

  while (i < len) {
    const ch = trimmed[i];
    if (ch === ' ' || ch === '\t' || ch === '\r' || ch === '\n') {
      pendingSpace = true;
      i++;
      continue;
    }
    if (ch === '-' && trimmed[i + 1] === '-') {
      pendingSpace = true;
      i += 2;
      while (i < len && trimmed[i] !== '\n') i++;
      continue;
    }
    if (ch === '/' && trimmed[i + 1] === '*') {
      pendingSpace = true;
      i += 2;
      while (i + 1 < len && !(trimmed[i] === '*' && trimmed[i + 1] === '/')) i++;
      i = Math.min(len, i + 2);
      continue;
    }
    if (ch === "'" || ch === '"' || ch === '`') {
      pushSpace();
      const q = ch;
      out += q;
      i++;
      while (i < len) {
        if (trimmed[i] === q) {
          out += q;
          if (trimmed[i + 1] === q) {
            out += q;
            i += 2;
            continue;
          }
          i++;
          break;
        }
        out += trimmed[i++];
      }
      continue;
    }
    if (ch === '[') {
      pushSpace();
      out += '[';
      i++;
      while (i < len) {
        const c = trimmed[i++];
        out += c;
        if (c === ']') break;
      }
      continue;
    }
    if (ch === '(' || ch === ')') {
      pendingSpace = false;
      out += ch;
      i++;
    } else if (ch === ',') {
      out += ',';
      pendingSpace = true;
      i++;
    } else {
      pushSpace();
      out += ch;
      i++;
    }
  }
  return out.trimEnd();
}

function parseCreateTableColumnDefsWeb(sql: string): Array<[string, string]> {
  const len = sql.length;
  let i = 0;
  let openIdx = -1;
  while (i < len) {
    const ch = sql[i];
    if (ch === '-' && sql[i + 1] === '-') {
      i += 2;
      while (i < len && sql[i] !== '\n') i++;
      continue;
    }
    if (ch === '/' && sql[i + 1] === '*') {
      i += 2;
      while (i + 1 < len && !(sql[i] === '*' && sql[i + 1] === '/')) i++;
      i = Math.min(len, i + 2);
      continue;
    }
    if (ch === "'" || ch === '"' || ch === '`') {
      const q = ch;
      i++;
      while (i < len) {
        if (sql[i] === q) {
          if (sql[i + 1] === q) { i += 2; continue; }
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (ch === '[') {
      i++;
      while (i < len && sql[i] !== ']') i++;
      i = Math.min(len, i + 1);
      continue;
    }
    if (ch === '(') {
      openIdx = i;
      break;
    }
    i++;
  }
  if (openIdx < 0) return [];

  let depth = 0;
  let curStart = openIdx + 1;
  const rawItems: string[] = [];
  let j = openIdx;
  while (j < len) {
    const ch = sql[j];
    if (ch === '-' && sql[j + 1] === '-') {
      j += 2;
      while (j < len && sql[j] !== '\n') j++;
      continue;
    }
    if (ch === '/' && sql[j + 1] === '*') {
      j += 2;
      while (j + 1 < len && !(sql[j] === '*' && sql[j + 1] === '/')) j++;
      j = Math.min(len, j + 2);
      continue;
    }
    if (ch === "'" || ch === '"' || ch === '`') {
      const q = ch;
      j++;
      while (j < len) {
        if (sql[j] === q) {
          if (sql[j + 1] === q) { j += 2; continue; }
          j++;
          break;
        }
        j++;
      }
      continue;
    }
    if (ch === '[') {
      j++;
      while (j < len && sql[j] !== ']') j++;
      j = Math.min(len, j + 1);
      continue;
    }
    if (ch === '(') { depth++; j++; continue; }
    if (ch === ')') {
      depth = Math.max(0, depth - 1);
      if (depth === 0) {
        rawItems.push(sql.slice(curStart, j));
        break;
      }
      j++;
      continue;
    }
    if (ch === ',' && depth === 1) {
      rawItems.push(sql.slice(curStart, j));
      curStart = j + 1;
      j++;
      continue;
    }
    j++;
  }

  const defs: Array<[string, string]> = [];
  for (const raw of rawItems) {
    const trimmed = raw.trim();
    if (!trimmed) continue;
    let colName = '';
    const first = trimmed[0];
    if (first === '"' || first === '`') {
      let p = 1;
      while (p < trimmed.length) {
        if (trimmed[p] === first) {
          if (trimmed[p + 1] === first) { colName += first; p += 2; continue; }
          break;
        }
        colName += trimmed[p++];
      }
    } else if (first === '[') {
      const endB = trimmed.indexOf(']', 1);
      if (endB > 1) colName = trimmed.slice(1, endB);
    } else {
      const m = /^([A-Za-z_][A-Za-z0-9_$]*)/.exec(trimmed);
      if (!m) continue;
      if (SQL_TABLE_CONSTRAINT_KEYWORDS.has(m[1].toUpperCase())) continue;
      colName = m[1];
    }
    if (colName) defs.push([colName, trimmed]);
  }
  return defs;
}

const SQL_RESERVED_IDENTS = new Set([
  'TABLE', 'INDEX', 'VIEW', 'TRIGGER', 'SELECT', 'FROM', 'WHERE',
  'ORDER', 'GROUP', 'VALUES', 'CREATE', 'DROP', 'ALTER', 'PRIMARY', 'KEY',
]);

function quoteSqlIdentWeb(name: string): string {
  if (/^[A-Za-z_][A-Za-z0-9_]*$/.test(name) && !SQL_RESERVED_IDENTS.has(name.toUpperCase())) {
    return name;
  }
  return `"${name.replace(/"/g, '""')}"`;
}

function ensureTrailingSemicolonWeb(sql: string): string {
  const trimmed = sql.trim();
  return trimmed.endsWith(';') ? trimmed : `${trimmed};`;
}

function generateSqliteMigrationSqlWeb(
  items: SqliteSchemaDiffItemWeb[],
  leftToRight: boolean,
): string {
  const directionLabel = leftToRight ? 'Left -> Right' : 'Right -> Left';
  const addedKind: SqliteSchemaDiffKindWeb = leftToRight ? 'rightOnly' : 'leftOnly';
  const removedKind: SqliteSchemaDiffKindWeb = leftToRight ? 'leftOnly' : 'rightOnly';
  const getSrcDst = (item: SqliteSchemaDiffItemWeb): [string | null, string | null] =>
    leftToRight ? [item.leftSql, item.rightSql] : [item.rightSql, item.leftSql];

  const lines: string[] = [];
  let hasChanges = false;

  // 1. Newly added tables
  for (const item of items) {
    if (item.objType !== 'table' || item.status !== addedKind) continue;
    const [, dstSql] = getSrcDst(item);
    if (dstSql && dstSql.trim()) {
      hasChanges = true;
      lines.push(ensureTrailingSemicolonWeb(dstSql));
    }
  }

  // 2. Modified tables
  for (const item of items) {
    if (item.objType !== 'table' || item.status !== 'modified') continue;
    const [srcSql, dstSql] = getSrcDst(item);
    const srcDefs = srcSql ? parseCreateTableColumnDefsWeb(srcSql) : [];
    const dstDefs = dstSql ? parseCreateTableColumnDefsWeb(dstSql) : [];
    const srcNames = new Set(srcDefs.map(([n]) => n.toLowerCase()));
    const dstNames = new Set(dstDefs.map(([n]) => n.toLowerCase()));
    const tblIdent = quoteSqlIdentWeb(item.name);
    let emitted = false;

    for (const [colName, colDef] of dstDefs) {
      if (!srcNames.has(colName.toLowerCase())) {
        hasChanges = true;
        emitted = true;
        lines.push(`ALTER TABLE ${tblIdent} ADD COLUMN ${colDef};`);
      }
    }
    for (const [colName] of srcDefs) {
      if (!dstNames.has(colName.toLowerCase())) {
        hasChanges = true;
        emitted = true;
        lines.push(
          `-- ALTER TABLE ${tblIdent} DROP COLUMN ${quoteSqlIdentWeb(colName)}; -- Commented for safety; review before executing`,
        );
      }
    }
    if (!emitted) {
      hasChanges = true;
      lines.push(
        `-- Table ${tblIdent} DDL modified (column type/constraint change); review manual rebuild:`,
      );
      if (dstSql && dstSql.trim()) {
        lines.push(`-- ${ensureTrailingSemicolonWeb(dstSql)}`);
      }
    }
  }

  // 3. Added & modified views, indexes, triggers
  for (const objType of ['view', 'index', 'trigger'] as const) {
    const kw = objType.toUpperCase();
    for (const item of items) {
      if (item.objType !== objType) continue;
      const [, dstSql] = getSrcDst(item);
      if (item.status === addedKind && dstSql && dstSql.trim()) {
        hasChanges = true;
        lines.push(ensureTrailingSemicolonWeb(dstSql));
      } else if (item.status === 'modified' && dstSql && dstSql.trim()) {
        hasChanges = true;
        lines.push(
          `-- DROP ${kw} IF EXISTS ${quoteSqlIdentWeb(item.name)}; -- Commented for safety; uncomment to replace existing ${objType}`,
        );
        lines.push(ensureTrailingSemicolonWeb(dstSql));
      }
    }
  }

  // 4. Commented DROP statements for removed objects (reverse dependency order)
  for (const objType of ['trigger', 'index', 'view', 'table'] as const) {
    const kw = objType.toUpperCase();
    for (const item of items) {
      if (item.objType !== objType || item.status !== removedKind) continue;
      hasChanges = true;
      lines.push(
        `-- DROP ${kw} IF EXISTS ${quoteSqlIdentWeb(item.name)}; -- Commented for safety; review before executing`,
      );
    }
  }

  let out = `-- SQLite Schema Migration (${directionLabel})\n`;
  if (!hasChanges) {
    out += '-- No schema changes required.\n';
  } else {
    out += `${lines.join('\n')}\n`;
  }
  return out;
}

/**
 * Compares all user schema objects (`table`, `view`, `index`, `trigger`) across two SQLite 3
 * database byte buffers and generates structured DDL diffs plus bidirectional migration SQL.
 */
export function compareSqliteSchemasWeb(
  leftBytes: Uint8Array,
  rightBytes: Uint8Array,
  leftPath = 'left.sqlite',
  rightPath = 'right.sqlite',
): SqliteSchemaDiffResultWeb {
  const leftDb = parseSqlite3TablesWeb(leftBytes);
  const rightDb = parseSqlite3TablesWeb(rightBytes);

  const makeKey = (obj: SqliteSchemaObjectWeb): string =>
    `${schemaObjTypeOrderWeb(obj.objType)}\u0000${obj.objType}\u0000${obj.name.toLowerCase()}`;

  const leftMap = new Map<string, SqliteSchemaObjectWeb>();
  for (const obj of leftDb.schemaObjects) leftMap.set(makeKey(obj), obj);
  const rightMap = new Map<string, SqliteSchemaObjectWeb>();
  for (const obj of rightDb.schemaObjects) rightMap.set(makeKey(obj), obj);

  const allKeys = Array.from(new Set([...leftMap.keys(), ...rightMap.keys()])).sort((a, b) =>
    a < b ? -1 : a > b ? 1 : 0,
  );

  const items: SqliteSchemaDiffItemWeb[] = [];
  let equalCount = 0;
  let modifiedCount = 0;
  let leftOnlyCount = 0;
  let rightOnlyCount = 0;

  for (const key of allKeys) {
    const l = leftMap.get(key) ?? null;
    const r = rightMap.get(key) ?? null;
    if (l && r) {
      const lNorm = normalizeDdlForCompareWeb(l.sql);
      const rNorm = normalizeDdlForCompareWeb(r.sql);
      if (lNorm === rNorm) {
        equalCount++;
        items.push({
          objType: l.objType,
          name: l.name,
          tblName: l.tblName,
          status: 'equal',
          leftSql: l.sql,
          rightSql: r.sql,
          addedColumns: [],
          removedColumns: [],
        });
      } else {
        modifiedCount++;
        let addedColumns: string[] = [];
        let removedColumns: string[] = [];
        if (l.objType === 'table') {
          const lCols = parseCreateTableColumnsWeb(l.sql).columns;
          const rCols = parseCreateTableColumnsWeb(r.sql).columns;
          const lSet = new Set(lCols.map((c) => c.toLowerCase()));
          const rSet = new Set(rCols.map((c) => c.toLowerCase()));
          addedColumns = rCols.filter((c) => !lSet.has(c.toLowerCase()));
          removedColumns = lCols.filter((c) => !rSet.has(c.toLowerCase()));
        }
        items.push({
          objType: l.objType,
          name: l.name,
          tblName: l.tblName,
          status: 'modified',
          leftSql: l.sql,
          rightSql: r.sql,
          addedColumns,
          removedColumns,
        });
      }
    } else if (l) {
      leftOnlyCount++;
      items.push({
        objType: l.objType,
        name: l.name,
        tblName: l.tblName,
        status: 'leftOnly',
        leftSql: l.sql,
        rightSql: null,
        addedColumns: [],
        removedColumns: [],
      });
    } else if (r) {
      rightOnlyCount++;
      items.push({
        objType: r.objType,
        name: r.name,
        tblName: r.tblName,
        status: 'rightOnly',
        leftSql: null,
        rightSql: r.sql,
        addedColumns: [],
        removedColumns: [],
      });
    }
  }

  return {
    leftPath,
    rightPath,
    equalCount,
    modifiedCount,
    leftOnlyCount,
    rightOnlyCount,
    items,
    migrationSqlLr: generateSqliteMigrationSqlWeb(items, true),
    migrationSqlRl: generateSqliteMigrationSqlWeb(items, false),
  };
}

// ============================================================================
// 6. SQL Dump Loader (`CREATE TABLE` + `INSERT INTO ... VALUES (...)`)
// ============================================================================

export interface ParsedSqlTableWeb {
  name: string;
  headers: string[];
  rows: string[][];
}

export function isSqlDumpPathWeb(path: string): boolean {
  return /\.sql$/i.test((path || '').trim());
}

const MAX_SQL_DUMP_TABLES_WEB = 1_024;
const MAX_SQL_DUMP_COLS_WEB = 4_096;
const MAX_SQL_DUMP_CELLS_WEB = 5_000_000;

type SqlDumpTokWeb =
  | { kind: 'ident'; text: string; quoted: boolean }
  | { kind: 'str'; text: string }
  | { kind: 'hex'; text: string }
  | { kind: 'other'; text: string }
  | { kind: 'lparen' }
  | { kind: 'rparen' }
  | { kind: 'comma' }
  | { kind: 'dot' }
  | { kind: 'semi' };

function tokenizeSqlDumpWeb(text: string): SqlDumpTokWeb[] {
  const src = (text || '').replace(/^\uFEFF/, '');
  const len = src.length;
  const tokens: SqlDumpTokWeb[] = [];
  let i = 0;

  while (i < len) {
    const ch = src[i];
    if (ch === ' ' || ch === '\t' || ch === '\r' || ch === '\n') {
      i++;
      continue;
    }
    // Line comment `--` or `#`
    if ((ch === '-' && src[i + 1] === '-') || ch === '#') {
      i += ch === '#' ? 1 : 2;
      while (i < len && src[i] !== '\n') i++;
      continue;
    }
    // Block comment `/* ... */`
    if (ch === '/' && src[i + 1] === '*') {
      i += 2;
      while (i + 1 < len && !(src[i] === '*' && src[i + 1] === '/')) i++;
      i = Math.min(len, i + 2);
      continue;
    }
    // Hex blob literal `X'...'` / `x'...'`
    if ((ch === 'X' || ch === 'x') && src[i + 1] === "'") {
      i += 2;
      let buf = '';
      while (i < len && src[i] !== "'") {
        buf += src[i++];
      }
      if (i < len) i++;
      if (/^[0-9a-fA-F]*$/.test(buf)) tokens.push({ kind: 'hex', text: `0x${buf}` });
      else tokens.push({ kind: 'str', text: buf });
      continue;
    }
    // Single-quoted string literal
    if (ch === "'") {
      i++;
      let buf = '';
      while (i < len) {
        const c = src[i];
        if (c === "'") {
          if (src[i + 1] === "'") {
            buf += "'";
            i += 2;
            continue;
          }
          i++;
          break;
        }
        if (c === '\\' && i + 1 < len) {
          const next = src[i + 1];
          if (next === "'") {
            const after = src[i + 2];
            const looksClosing =
              after === undefined ||
              after === ',' ||
              after === ')' ||
              after === ';' ||
              after === ' ' ||
              after === '\t' ||
              after === '\r' ||
              after === '\n';
            if (!looksClosing) {
              buf += "'";
              i += 2;
              continue;
            }
          } else if (next === '\\') {
            buf += '\\';
            i += 2;
            continue;
          }
        }
        buf += src[i++];
      }
      tokens.push({ kind: 'str', text: buf });
      continue;
    }
    // Quoted identifier `"..."` or `` `...` ``
    if (ch === '"' || ch === '`') {
      const q = ch;
      i++;
      let buf = '';
      while (i < len) {
        if (src[i] === q) {
          if (src[i + 1] === q) {
            buf += q;
            i += 2;
            continue;
          }
          i++;
          break;
        }
        buf += src[i++];
      }
      tokens.push({ kind: 'ident', text: buf, quoted: true });
      continue;
    }
    // Bracket-quoted identifier `[...]`
    if (ch === '[') {
      i++;
      const start = i;
      while (i < len && src[i] !== ']') i++;
      tokens.push({ kind: 'ident', text: src.slice(start, i), quoted: true });
      if (i < len) i++;
      continue;
    }
    if (ch === '(') { tokens.push({ kind: 'lparen' }); i++; continue; }
    if (ch === ')') { tokens.push({ kind: 'rparen' }); i++; continue; }
    if (ch === ',') { tokens.push({ kind: 'comma' }); i++; continue; }
    if (ch === '.') { tokens.push({ kind: 'dot' }); i++; continue; }
    if (ch === ';') { tokens.push({ kind: 'semi' }); i++; continue; }

    // Signed number or bare numeric token
    if (
      ((ch === '+' || ch === '-') && i + 1 < len && /[0-9.]/.test(src[i + 1])) ||
      /[0-9]/.test(ch)
    ) {
      const start = i;
      if (ch === '+' || ch === '-') i++;
      while (
        i < len &&
        (/[A-Za-z0-9.]/.test(src[i]) ||
          ((src[i] === '+' || src[i] === '-') && i > start && (src[i - 1] === 'e' || src[i - 1] === 'E')))
      ) {
        i++;
      }
      tokens.push({ kind: 'other', text: src.slice(start, i) });
      continue;
    }

    // Bare identifier / keyword
    if (/[A-Za-z_\p{L}]/u.test(ch)) {
      const start = i;
      i++;
      while (i < len && /[A-Za-z0-9_$\p{L}\p{N}]/u.test(src[i])) i++;
      tokens.push({ kind: 'ident', text: src.slice(start, i), quoted: false });
      continue;
    }

    tokens.push({ kind: 'other', text: ch });
    i++;
  }
  return tokens;
}

function sqlTokIsKw(tok: SqlDumpTokWeb | undefined, kw: string): boolean {
  return Boolean(tok && tok.kind === 'ident' && !tok.quoted && tok.text.toUpperCase() === kw);
}

function parseSqlQualifiedTableName(
  stmt: SqlDumpTokWeb[],
  state: { p: number },
): string | null {
  const first = stmt[state.p];
  if (!first || first.kind !== 'ident') return null;
  let name = first.text;
  state.p++;
  while (stmt[state.p]?.kind === 'dot') {
    state.p++;
    const next = stmt[state.p];
    if (next && next.kind === 'ident') {
      name = next.text;
      state.p++;
    } else {
      break;
    }
  }
  return name;
}

const SQL_DUMP_CONSTRAINT_KWS = new Set([
  'CONSTRAINT', 'PRIMARY', 'UNIQUE', 'CHECK', 'FOREIGN', 'KEY', 'INDEX', 'FULLTEXT', 'SPATIAL',
]);

function extractSqlDumpCreateCols(stmt: SqlDumpTokWeb[], openParen: number): string[] {
  let depth = 0;
  let closeParen = -1;
  for (let idx = openParen; idx < stmt.length; idx++) {
    if (stmt[idx].kind === 'lparen') depth++;
    else if (stmt[idx].kind === 'rparen') {
      depth--;
      if (depth === 0) {
        closeParen = idx;
        break;
      }
    }
  }
  if (closeParen < 0) return [];
  const inner = stmt.slice(openParen + 1, closeParen);
  const cols: string[] = [];
  let itemStart = 0;
  let d = 0;
  const pickCol = (slice: SqlDumpTokWeb[]) => {
    const first = slice[0];
    if (!first || first.kind !== 'ident') return;
    if (!first.quoted && SQL_DUMP_CONSTRAINT_KWS.has(first.text.toUpperCase())) return;
    cols.push(first.text);
  };
  for (let idx = 0; idx < inner.length; idx++) {
    if (inner[idx].kind === 'lparen') d++;
    else if (inner[idx].kind === 'rparen') d = Math.max(0, d - 1);
    else if (inner[idx].kind === 'comma' && d === 0) {
      pickCol(inner.slice(itemStart, idx));
      itemStart = idx + 1;
    }
  }
  if (itemStart < inner.length) pickCol(inner.slice(itemStart));
  return cols;
}

function formatSqlDumpValueTokens(slice: SqlDumpTokWeb[]): string {
  if (slice.length === 0) return '';
  if (slice.length === 1) {
    const t = slice[0];
    if (t.kind === 'str') return t.text;
    if (t.kind === 'hex') return t.text;
    if (t.kind === 'ident' && !t.quoted) {
      const up = t.text.toUpperCase();
      if (up === 'NULL') return '';
      if (up === 'TRUE') return 'true';
      if (up === 'FALSE') return 'false';
      return t.text;
    }
    if (t.kind === 'ident' || t.kind === 'other') return t.text;
    if (t.kind === 'lparen') return '(';
    if (t.kind === 'rparen') return ')';
    if (t.kind === 'comma') return ',';
    if (t.kind === 'dot') return '.';
    return ';';
  }
  if (
    slice.length === 2 &&
    slice[0].kind === 'other' &&
    (slice[0].text === '-' || slice[0].text === '+') &&
    slice[1].kind === 'other' &&
    /^[0-9]/.test(slice[1].text)
  ) {
    return `${slice[0].text}${slice[1].text}`;
  }
  let out = '';
  for (let i = 0; i < slice.length; i++) {
    const t = slice[i];
    const s =
      t.kind === 'str'
        ? `'${t.text.replace(/'/g, "''")}'`
        : t.kind === 'hex' || t.kind === 'ident' || t.kind === 'other'
          ? t.text
          : t.kind === 'lparen'
            ? '('
            : t.kind === 'rparen'
              ? ')'
              : t.kind === 'comma'
                ? ','
                : t.kind === 'dot'
                  ? '.'
                  : ';';
    if (
      i > 0 &&
      t.kind !== 'lparen' &&
      t.kind !== 'rparen' &&
      t.kind !== 'comma' &&
      t.kind !== 'dot' &&
      slice[i - 1].kind !== 'lparen' &&
      slice[i - 1].kind !== 'dot'
    ) {
      out += ' ';
    }
    out += s;
  }
  return out.trim();
}

/**
 * Parses a standard SQL dump (`.sql`), extracting `CREATE TABLE` column lists and all
 * `INSERT INTO ... VALUES (...), (...);` rows into multi-table sheets.
 */
export function parseSqlDumpTablesWeb(text: string): ParsedSqlTableWeb[] {
  const tokens = tokenizeSqlDumpWeb(text);
  const tables: ParsedSqlTableWeb[] = [];
  const tableIdxCi = new Map<string, number>();
  let totalCells = 0;

  const getOrCreate = (name: string): number => {
    const key = name.toLowerCase();
    const existing = tableIdxCi.get(key);
    if (existing !== undefined) return existing;
    if (tables.length >= MAX_SQL_DUMP_TABLES_WEB) {
      throw new Error(`SQL 转储数据表数量超过上限 ${MAX_SQL_DUMP_TABLES_WEB}`);
    }
    const idx = tables.length;
    tables.push({ name, headers: [], rows: [] });
    tableIdxCi.set(key, idx);
    return idx;
  };

  let stmtStart = 0;
  while (stmtStart < tokens.length) {
    let stmtEnd = stmtStart;
    while (stmtEnd < tokens.length && tokens[stmtEnd].kind !== 'semi') stmtEnd++;
    const stmt = tokens.slice(stmtStart, stmtEnd);
    stmtStart = stmtEnd + 1;
    if (stmt.length === 0) continue;

    // 1. CREATE [TEMP|TEMPORARY] TABLE [IF NOT EXISTS] [schema.]tbl (...)
    if (sqlTokIsKw(stmt[0], 'CREATE')) {
      const st = { p: 1 };
      if (sqlTokIsKw(stmt[st.p], 'TEMP') || sqlTokIsKw(stmt[st.p], 'TEMPORARY')) st.p++;
      if (sqlTokIsKw(stmt[st.p], 'TABLE')) {
        st.p++;
        if (
          sqlTokIsKw(stmt[st.p], 'IF') &&
          sqlTokIsKw(stmt[st.p + 1], 'NOT') &&
          sqlTokIsKw(stmt[st.p + 2], 'EXISTS')
        ) {
          st.p += 3;
        }
        const tblName = parseSqlQualifiedTableName(stmt, st);
        if (tblName) {
          const openIdx = stmt.findIndex((t, idx) => idx >= st.p && t.kind === 'lparen');
          if (openIdx >= 0) {
            const cols = extractSqlDumpCreateCols(stmt, openIdx);
            if (cols.length > MAX_SQL_DUMP_COLS_WEB) {
              throw new Error(`SQL 表 ${tblName} 列数超过上限 ${MAX_SQL_DUMP_COLS_WEB}`);
            }
            const tidx = getOrCreate(tblName);
            if (tables[tidx].headers.length === 0 && cols.length > 0) {
              tables[tidx].headers = cols;
            }
          }
        }
      }
      continue;
    }

    // 2. INSERT / REPLACE INTO [schema.]tbl [(cols)] VALUES (...), (...)
    const isInsert = sqlTokIsKw(stmt[0], 'INSERT');
    const isReplace = sqlTokIsKw(stmt[0], 'REPLACE');
    if (!isInsert && !isReplace) continue;

    const st = { p: 1 };
    if (isInsert) {
      if (sqlTokIsKw(stmt[st.p], 'OR')) st.p += 2;
      else if (sqlTokIsKw(stmt[st.p], 'IGNORE')) st.p += 1;
    }
    if (sqlTokIsKw(stmt[st.p], 'INTO')) st.p++;
    const tblName = parseSqlQualifiedTableName(stmt, st);
    if (!tblName) continue;

    let explicitCols: string[] | null = null;
    if (stmt[st.p]?.kind === 'lparen') {
      st.p++;
      const cols: string[] = [];
      while (st.p < stmt.length && stmt[st.p].kind !== 'rparen') {
        const cur = stmt[st.p];
        if (cur.kind === 'ident') cols.push(cur.text);
        st.p++;
      }
      if (stmt[st.p]?.kind === 'rparen') st.p++;
      if (cols.length > MAX_SQL_DUMP_COLS_WEB) {
        throw new Error(`SQL 表 ${tblName} 列数超过上限 ${MAX_SQL_DUMP_COLS_WEB}`);
      }
      explicitCols = cols;
    }

    if (!sqlTokIsKw(stmt[st.p], 'VALUES') && !sqlTokIsKw(stmt[st.p], 'VALUE')) continue;
    st.p++;

    const tidx = getOrCreate(tblName);
    const tbl = tables[tidx];

    let colMap: number[] | null = null;
    if (explicitCols) {
      colMap = [];
      for (const c of explicitCols) {
        const existingPos = tbl.headers.findIndex((h) => h.toLowerCase() === c.toLowerCase());
        if (existingPos >= 0) {
          colMap.push(existingPos);
        } else {
          if (tbl.headers.length >= MAX_SQL_DUMP_COLS_WEB) {
            throw new Error(`SQL 表 ${tblName} 列数超过上限 ${MAX_SQL_DUMP_COLS_WEB}`);
          }
          colMap.push(tbl.headers.length);
          tbl.headers.push(c);
        }
      }
    }

    while (st.p < stmt.length) {
      if (stmt[st.p].kind !== 'lparen') break;
      st.p++;
      const values: string[] = [];
      let valStart = st.p;
      let depth = 1;
      while (st.p < stmt.length && depth > 0) {
        const k = stmt[st.p].kind;
        if (k === 'lparen') {
          depth++;
          st.p++;
        } else if (k === 'rparen') {
          depth--;
          if (depth === 0) {
            values.push(formatSqlDumpValueTokens(stmt.slice(valStart, st.p)));
            st.p++;
            break;
          }
          st.p++;
        } else if (k === 'comma' && depth === 1) {
          values.push(formatSqlDumpValueTokens(stmt.slice(valStart, st.p)));
          st.p++;
          valStart = st.p;
        } else {
          st.p++;
        }
      }

      if (tbl.rows.length >= MAX_SQLITE_ROWS_PER_TABLE) {
        throw new Error(`SQL 表 ${tbl.name} 行数超过上限 ${MAX_SQLITE_ROWS_PER_TABLE}`);
      }

      let row: string[];
      if (colMap) {
        row = new Array<string>(tbl.headers.length).fill('');
        for (let vi = 0; vi < values.length; vi++) {
          const ci = colMap[vi];
          if (ci !== undefined && ci < row.length) row[ci] = values[vi];
        }
      } else {
        if (values.length > MAX_SQL_DUMP_COLS_WEB) {
          throw new Error(`SQL 表 ${tbl.name} 列数超过上限 ${MAX_SQL_DUMP_COLS_WEB}`);
        }
        while (tbl.headers.length < values.length) {
          tbl.headers.push(`Col ${tbl.headers.length + 1}`);
        }
        row = values.slice();
        while (row.length < tbl.headers.length) row.push('');
      }

      totalCells += Math.max(1, row.length);
      if (totalCells > MAX_SQL_DUMP_CELLS_WEB) {
        throw new Error(`SQL 转储单元格总数超过上限 ${MAX_SQL_DUMP_CELLS_WEB}`);
      }
      tbl.rows.push(row);

      if (stmt[st.p]?.kind === 'comma') st.p++;
      else break;
    }
  }

  for (const tbl of tables) {
    const w = tbl.headers.length;
    for (const r of tbl.rows) {
      while (r.length < w) r.push('');
    }
  }

  return tables;
}

export function parseSqlDumpSheetWeb(
  text: string,
  requestedTable?: string | null,
): ParsedTableSheetWeb {
  const tables = parseSqlDumpTablesWeb(text);
  if (tables.length === 0) {
    return { headers: [], rows: [], sheetNames: [], activeSheet: null };
  }
  const wanted = (requestedTable ?? '').trim();
  const chosen =
    (wanted ? tables.find((t) => t.name === wanted) : undefined) ??
    (wanted ? tables.find((t) => t.name.toLowerCase() === wanted.toLowerCase()) : undefined) ??
    tables[0];
  return {
    headers: chosen.headers,
    rows: chosen.rows,
    sheetNames: tables.map((t) => t.name),
    activeSheet: chosen.name,
  };
}

// ============================================================================
// 7. Flexible Numeric & Date Normalization Helpers
// ============================================================================

const CURRENCY_CHAR_RE = /^[¥￥$€£₹₩₽]/;
const TRAILING_CURRENCY_RE = /[¥￥$€£₹₩₽]$/;

/**
 * Parses numeric values ignoring optional leading/trailing currency symbols (`$`/`¥`/`￥`/`€`/`£`/`₹`),
 * trailing `%`, signs before/after currency, and valid thousands commas (`1,234,567.89`).
 */
export function parseFlexibleNumberWeb(raw: string | null | undefined): number | null {
  if (raw == null) return null;
  let s = raw.trim();
  if (!s) return null;
  if (STRICT_NUMBER_RE.test(s)) {
    const v = Number(s);
    if (Number.isFinite(v)) return Object.is(v, -0) ? 0 : v;
  }

  let neg = false;
  if (s.startsWith('-')) {
    neg = true;
    s = s.slice(1).trimStart();
  } else if (s.startsWith('+')) {
    s = s.slice(1).trimStart();
  }

  if (CURRENCY_CHAR_RE.test(s)) {
    s = s.slice(1).trimStart();
    if (!neg && s.startsWith('-')) {
      neg = true;
      s = s.slice(1).trimStart();
    } else if (s.startsWith('+')) {
      s = s.slice(1).trimStart();
    }
  }

  s = s.trimEnd();
  if (s.endsWith('%')) {
    s = s.slice(0, -1).trimEnd();
  } else if (TRAILING_CURRENCY_RE.test(s)) {
    s = s.slice(0, -1).trimEnd();
  }

  if (!s || s.length > 64) return null;
  if (s.includes(',')) {
    const intPart = s.split(/[.eE]/)[0];
    if (s.slice(intPart.length).includes(',')) return null;
    if (!/^\d{1,3}(?:,\d{3})+$/.test(intPart)) return null;
    s = s.replace(/,/g, '');
  }
  s = s.replace(/_/g, '');
  if (!STRICT_NUMBER_RE.test(s)) return null;
  const parsed = Number(s);
  if (!Number.isFinite(parsed)) return null;
  const val = neg ? -parsed : parsed;
  return Object.is(val, -0) ? 0 : val;
}

function parseDatePartsWeb(datePart: string): [number, number, number] | null {
  if (datePart.length < 8 || !/^\d/.test(datePart)) return null;
  const sep = datePart.includes('-')
    ? '-'
    : datePart.includes('/')
      ? '/'
      : datePart.includes('.')
        ? '.'
        : null;
  if (!sep) return null;
  const segs = datePart.split(sep);
  if (segs.length !== 3) return null;
  if (!segs.every((s) => s.length > 0 && /^\d+$/.test(s))) return null;
  const p0 = Number.parseInt(segs[0], 10);
  const p1 = Number.parseInt(segs[1], 10);
  const p2 = Number.parseInt(segs[2], 10);
  if (segs[0].length === 4 && p1 >= 1 && p1 <= 12 && p2 >= 1 && p2 <= 31) {
    return [p0, p1, p2];
  }
  if (segs[2].length === 4 && p0 >= 1 && p0 <= 12 && p1 >= 1 && p1 <= 31) {
    return [p2, p0, p1];
  }
  return null;
}

export function parseCanonicalDateWeb(s: string): [number, number, number] | null {
  const t = (s || '').trim();
  if (t.length < 8 || !/^\d/.test(t)) return null;
  const splitIdx = t.search(/[T ]/);
  const datePart = splitIdx >= 0 ? t.slice(0, splitIdx) : t;
  return parseDatePartsWeb(datePart);
}

/**
 * Canonicalizes common date strings (`2026/1/2`, `2026-01-02`, `2026.01.02`, `01/02/2026`)
 * to `YYYY-MM-DD` (preserving optional time suffix after `T` or space).
 */
export function canonicalizeDateStringWeb(s: string): string | null {
  const t = (s || '').trim();
  if (t.length < 8 || !/^\d/.test(t)) return null;
  const splitIdx = t.search(/[T ]/);
  const datePart = splitIdx >= 0 ? t.slice(0, splitIdx) : t;
  const timePart = splitIdx >= 0 ? t.slice(splitIdx + 1).trim() : '';
  const parts = parseDatePartsWeb(datePart);
  if (!parts) return null;
  const [y, m, d] = parts;
  const ymd = `${String(y).padStart(4, '0')}-${String(m).padStart(2, '0')}-${String(d).padStart(2, '0')}`;
  return timePart ? `${ymd} ${timePart}` : ymd;
}

// ============================================================================
// 8. Safe Zero-Eval Table Filter Expression Evaluator & Group-By Pivot
// ============================================================================

const MAX_FILTER_EXPR_CHARS = 16 * 1024;
const MAX_FILTER_EXPR_DEPTH = 64;
export const MAX_GROUP_BY_GROUPS_WEB = 10_000;

type FilterTokenWeb =
  | { kind: 'and' | 'or' | 'not' | 'lparen' | 'rparen' | 'eq' | 'ne' | 'gt' | 'ge' | 'lt' | 'le' | 'contains' | 'startswith' | 'endswith' }
  | { kind: 'colIndex'; index: number }
  | { kind: 'ident'; name: string }
  | { kind: 'singleQuoted'; value: string }
  | { kind: 'doubleQuoted'; value: string }
  | { kind: 'number'; value: number; raw: string };

type FilterCmpOpWeb = 'eq' | 'ne' | 'gt' | 'ge' | 'lt' | 'le' | 'contains' | 'startswith' | 'endswith';

type FilterOperandWeb =
  | { kind: 'colIndex'; index: number }
  | { kind: 'ident'; name: string }
  | { kind: 'singleQuoted'; value: string }
  | { kind: 'doubleQuoted'; value: string }
  | { kind: 'number'; value: number; raw: string };

type FilterAstNodeWeb =
  | { kind: 'or'; lhs: FilterAstNodeWeb; rhs: FilterAstNodeWeb }
  | { kind: 'and'; lhs: FilterAstNodeWeb; rhs: FilterAstNodeWeb }
  | { kind: 'not'; inner: FilterAstNodeWeb }
  | { kind: 'compare'; lhs: FilterOperandWeb; op: FilterCmpOpWeb; rhs: FilterOperandWeb }
  | { kind: 'boolLit'; value: boolean };

function lexFilterNumberWeb(expr: string, start: number): { value: number; raw: string; next: number } {
  const len = expr.length;
  let i = start;
  if (i < len && (expr[i] === '+' || expr[i] === '-')) i++;
  let sawDigit = false;
  while (i < len && expr[i] >= '0' && expr[i] <= '9') {
    sawDigit = true;
    i++;
  }
  if (i < len && expr[i] === '.') {
    i++;
    while (i < len && expr[i] >= '0' && expr[i] <= '9') {
      sawDigit = true;
      i++;
    }
  }
  if (!sawDigit) throw new Error(`Invalid numeric literal at position ${start}`);
  if (i < len && (expr[i] === 'e' || expr[i] === 'E')) {
    i++;
    if (i < len && (expr[i] === '+' || expr[i] === '-')) i++;
    const expStart = i;
    while (i < len && expr[i] >= '0' && expr[i] <= '9') i++;
    if (i === expStart) throw new Error(`Invalid exponent in numeric literal at position ${start}`);
  }
  if (i < len && (/[A-Za-z_.\p{L}]/u.test(expr[i]))) {
    throw new Error(`Invalid numeric literal '${expr.slice(start, i + 1)}' at position ${start}`);
  }
  const raw = expr.slice(start, i);
  const value = Number(raw);
  if (!Number.isFinite(value)) throw new Error(`Invalid numeric literal '${raw}' at position ${start}`);
  return { value, raw, next: i };
}

function tokenizeFilterExprWeb(expr: string): FilterTokenWeb[] {
  if (expr.length > MAX_FILTER_EXPR_CHARS) {
    throw new Error(`Filter expression exceeds maximum length of ${MAX_FILTER_EXPR_CHARS} chars`);
  }
  const tokens: FilterTokenWeb[] = [];
  const len = expr.length;
  let i = 0;

  while (i < len) {
    const ch = expr[i];
    if (ch === ' ' || ch === '\t' || ch === '\r' || ch === '\n') {
      i++;
      continue;
    }
    if (ch === '(') { tokens.push({ kind: 'lparen' }); i++; continue; }
    if (ch === ')') { tokens.push({ kind: 'rparen' }); i++; continue; }
    if (ch === '&') {
      if (expr[i + 1] === '&') { tokens.push({ kind: 'and' }); i += 2; continue; }
      throw new Error(`Unexpected '&' at position ${i} (use '&&' or 'AND')`);
    }
    if (ch === '|') {
      if (expr[i + 1] === '|') { tokens.push({ kind: 'or' }); i += 2; continue; }
      throw new Error(`Unexpected '|' at position ${i} (use '||' or 'OR')`);
    }
    if (ch === '=') {
      if (expr[i + 1] === '=') {
        if (expr[i + 2] === '=') throw new Error(`Unsupported operator '===' at position ${i} (use '==')`);
        tokens.push({ kind: 'eq' });
        i += 2;
        continue;
      }
      throw new Error(`Unexpected '=' at position ${i} (use '==' for equality)`);
    }
    if (ch === '!') {
      if (expr[i + 1] === '=') {
        if (expr[i + 2] === '=') throw new Error(`Unsupported operator '!==' at position ${i} (use '!=')`);
        tokens.push({ kind: 'ne' });
        i += 2;
        continue;
      }
      tokens.push({ kind: 'not' });
      i++;
      continue;
    }
    if (ch === '>') {
      if (expr[i + 1] === '=') { tokens.push({ kind: 'ge' }); i += 2; }
      else { tokens.push({ kind: 'gt' }); i++; }
      continue;
    }
    if (ch === '<') {
      if (expr[i + 1] === '=') { tokens.push({ kind: 'le' }); i += 2; }
      else { tokens.push({ kind: 'lt' }); i++; }
      continue;
    }
    if (ch === "'" || ch === '"') {
      const q = ch;
      const start = i++;
      let buf = '';
      let closed = false;
      while (i < len) {
        const cur = expr[i];
        if (cur === '\\' && i + 1 < len) {
          const next = expr[i + 1];
          if (next === 'n') buf += '\n';
          else if (next === 'r') buf += '\r';
          else if (next === 't') buf += '\t';
          else if (next === '\\') buf += '\\';
          else if (next === "'") buf += "'";
          else if (next === '"') buf += '"';
          else buf += `\\${next}`;
          i += 2;
          continue;
        }
        if (cur === q) {
          if (q === "'" && expr[i + 1] === "'") {
            buf += "'";
            i += 2;
            continue;
          }
          i++;
          closed = true;
          break;
        }
        buf += expr[i++];
      }
      if (!closed) throw new Error(`Unterminated string literal starting at position ${start}`);
      tokens.push(q === "'" ? { kind: 'singleQuoted', value: buf } : { kind: 'doubleQuoted', value: buf });
      continue;
    }
    if (ch === '$') {
      const start = i++;
      const dStart = i;
      while (i < len && expr[i] >= '0' && expr[i] <= '9') i++;
      if (i === dStart) throw new Error(`Expected 1-based column index after '$' at position ${start}`);
      const idx = Number.parseInt(expr.slice(dStart, i), 10);
      if (!Number.isSafeInteger(idx) || idx <= 0) {
        throw new Error(`Column index '$${idx}' at position ${start} is invalid (columns are 1-based)`);
      }
      tokens.push({ kind: 'colIndex', index: idx });
      continue;
    }
    if (
      (ch >= '0' && ch <= '9') ||
      ((ch === '+' || ch === '-') &&
        i + 1 < len &&
        ((expr[i + 1] >= '0' && expr[i + 1] <= '9') ||
          (expr[i + 1] === '.' && i + 2 < len && expr[i + 2] >= '0' && expr[i + 2] <= '9'))) ||
      (ch === '.' && i + 1 < len && expr[i + 1] >= '0' && expr[i + 1] <= '9')
    ) {
      const num = lexFilterNumberWeb(expr, i);
      tokens.push({ kind: 'number', value: num.value, raw: num.raw });
      i = num.next;
      continue;
    }
    if (ch === '_' || /\p{L}/u.test(ch)) {
      const start = i++;
      while (i < len && (expr[i] === '_' || /[\p{L}\p{N}]/u.test(expr[i]))) i++;
      const word = expr.slice(start, i);
      const low = word.toLowerCase();
      if (low === 'and') tokens.push({ kind: 'and' });
      else if (low === 'or') tokens.push({ kind: 'or' });
      else if (low === 'not') tokens.push({ kind: 'not' });
      else if (low === 'contains') tokens.push({ kind: 'contains' });
      else if (low === 'startswith') tokens.push({ kind: 'startswith' });
      else if (low === 'endswith') tokens.push({ kind: 'endswith' });
      else tokens.push({ kind: 'ident', name: word });
      continue;
    }
    throw new Error(`Unexpected character '${ch}' at position ${i}`);
  }
  return tokens;
}

function findHeaderIndexWeb(headers: string[], name: string): number {
  const exact = headers.indexOf(name);
  if (exact >= 0) return exact;
  const low = name.toLowerCase();
  for (let i = 0; i < headers.length; i++) {
    if (headers[i].toLowerCase() === low) return i;
  }
  return -1;
}

function resolveFilterOperand(
  op: FilterOperandWeb,
  headers: string[],
  row: string[],
  isRhs: boolean,
): { text: string; num: number | null } {
  if (op.kind === 'colIndex') {
    const val = row[op.index - 1] ?? '';
    return { text: val, num: parseFlexibleNumberWeb(val) };
  }
  if (op.kind === 'singleQuoted') {
    return { text: op.value, num: parseFlexibleNumberWeb(op.value) };
  }
  if (op.kind === 'number') {
    return { text: op.raw, num: op.value };
  }
  if (op.kind === 'doubleQuoted') {
    const colIdx = findHeaderIndexWeb(headers, op.value);
    const val = colIdx >= 0 ? (row[colIdx] ?? '') : op.value;
    return { text: val, num: parseFlexibleNumberWeb(val) };
  }
  const colIdx = findHeaderIndexWeb(headers, op.name);
  if (colIdx >= 0) {
    const val = row[colIdx] ?? '';
    return { text: val, num: parseFlexibleNumberWeb(val) };
  }
  const low = op.name.toLowerCase();
  if (isRhs && (low === 'true' || low === 'false')) {
    return { text: low, num: null };
  }
  throw new Error(`Unknown column '${op.name}' in filter expression`);
}

function evalFilterAstWeb(node: FilterAstNodeWeb, headers: string[], row: string[]): boolean {
  if (node.kind === 'boolLit') return node.value;
  if (node.kind === 'not') return !evalFilterAstWeb(node.inner, headers, row);
  if (node.kind === 'and') {
    return evalFilterAstWeb(node.lhs, headers, row) && evalFilterAstWeb(node.rhs, headers, row);
  }
  if (node.kind === 'or') {
    return evalFilterAstWeb(node.lhs, headers, row) || evalFilterAstWeb(node.rhs, headers, row);
  }
  const lv = resolveFilterOperand(node.lhs, headers, row, false);
  const rv = resolveFilterOperand(node.rhs, headers, row, true);
  if (node.op === 'contains') return lv.text.toLowerCase().includes(rv.text.toLowerCase());
  if (node.op === 'startswith') return lv.text.toLowerCase().startsWith(rv.text.toLowerCase());
  if (node.op === 'endswith') return lv.text.toLowerCase().endsWith(rv.text.toLowerCase());

  let cmp: number;
  if (lv.num !== null && rv.num !== null) {
    const a = Object.is(lv.num, -0) ? 0 : lv.num;
    const b = Object.is(rv.num, -0) ? 0 : rv.num;
    cmp = a < b ? -1 : a > b ? 1 : 0;
  } else {
    const a = lv.text.toLowerCase();
    const b = rv.text.toLowerCase();
    cmp = a < b ? -1 : a > b ? 1 : 0;
  }
  if (node.op === 'eq') return cmp === 0;
  if (node.op === 'ne') return cmp !== 0;
  if (node.op === 'gt') return cmp > 0;
  if (node.op === 'ge') return cmp >= 0;
  if (node.op === 'lt') return cmp < 0;
  return cmp <= 0;
}

export interface CompiledTableFilterWeb {
  evaluate(headers: string[], row: string[]): boolean;
}

/**
 * Compiles a safe zero-eval table filter expression into a reusable AST evaluator.
 */
export function compileTableFilterExprWeb(expr: string): CompiledTableFilterWeb {
  if (!expr || !expr.trim()) throw new Error('Filter expression is empty');
  const tokens = tokenizeFilterExprWeb(expr);
  if (tokens.length === 0) throw new Error('Filter expression is empty');
  let pos = 0;

  const peek = (): FilterTokenWeb | undefined => tokens[pos];
  const next = (): FilterTokenWeb | undefined => (pos < tokens.length ? tokens[pos++] : undefined);

  const parseOperand = (): FilterOperandWeb => {
    const tok = next();
    if (!tok) throw new Error('Unexpected end of filter expression');
    if (
      tok.kind === 'colIndex' ||
      tok.kind === 'ident' ||
      tok.kind === 'singleQuoted' ||
      tok.kind === 'doubleQuoted' ||
      tok.kind === 'number'
    ) {
      return tok;
    }
    throw new Error(`Expected column reference or literal, found '${tok.kind}'`);
  };

  const tryCmpOp = (): FilterCmpOpWeb | null => {
    const tok = peek();
    if (!tok) return null;
    if (
      tok.kind === 'eq' ||
      tok.kind === 'ne' ||
      tok.kind === 'gt' ||
      tok.kind === 'ge' ||
      tok.kind === 'lt' ||
      tok.kind === 'le' ||
      tok.kind === 'contains' ||
      tok.kind === 'startswith' ||
      tok.kind === 'endswith'
    ) {
      next();
      return tok.kind;
    }
    return null;
  };

  const parsePrimary = (depth: number): FilterAstNodeWeb => {
    if (depth > MAX_FILTER_EXPR_DEPTH) throw new Error('Filter expression exceeds maximum nesting depth');
    if (peek()?.kind === 'lparen') {
      next();
      if (peek()?.kind === 'rparen') throw new Error("Empty parentheses '()' in filter expression");
      const inner = parseOr(depth + 1);
      if (next()?.kind !== 'rparen') throw new Error("Missing closing ')' in filter expression");
      return inner;
    }
    const lhs = parseOperand();
    const op = tryCmpOp();
    if (op) {
      const rhs = parseOperand();
      return { kind: 'compare', lhs, op, rhs };
    }
    if (lhs.kind === 'ident') {
      const low = lhs.name.toLowerCase();
      if (low === 'true') return { kind: 'boolLit', value: true };
      if (low === 'false') return { kind: 'boolLit', value: false };
    }
    throw new Error(
      'Expected comparison operator (==, !=, >, >=, <, <=, contains, startswith, endswith)',
    );
  };

  const parseNot = (depth: number): FilterAstNodeWeb => {
    if (depth > MAX_FILTER_EXPR_DEPTH) throw new Error('Filter expression exceeds maximum nesting depth');
    if (peek()?.kind === 'not') {
      next();
      return { kind: 'not', inner: parseNot(depth + 1) };
    }
    return parsePrimary(depth + 1);
  };

  const parseAnd = (depth: number): FilterAstNodeWeb => {
    if (depth > MAX_FILTER_EXPR_DEPTH) throw new Error('Filter expression exceeds maximum nesting depth');
    let lhs = parseNot(depth + 1);
    while (peek()?.kind === 'and') {
      next();
      lhs = { kind: 'and', lhs, rhs: parseNot(depth + 1) };
    }
    return lhs;
  };

  const parseOr = (depth: number): FilterAstNodeWeb => {
    if (depth > MAX_FILTER_EXPR_DEPTH) throw new Error('Filter expression exceeds maximum nesting depth');
    let lhs = parseAnd(depth + 1);
    while (peek()?.kind === 'or') {
      next();
      lhs = { kind: 'or', lhs, rhs: parseAnd(depth + 1) };
    }
    return lhs;
  };

  const root = parseOr(0);
  if (pos < tokens.length) {
    throw new Error(`Unexpected trailing token '${tokens[pos].kind}'`);
  }
  return {
    evaluate(headers: string[], row: string[]): boolean {
      return evalFilterAstWeb(root, headers, row);
    },
  };
}

/**
 * Evaluates a safe zero-eval filter expression against one table row.
 */
export function evaluateTableFilterExprWeb(
  expr: string,
  headers: string[],
  row: string[],
): boolean {
  return compileTableFilterExprWeb(expr).evaluate(headers, row);
}

export interface TableGroupByEntryWeb {
  key: string;
  leftCount: number;
  rightCount: number;
  countDelta: number;
  leftSum: number | null;
  rightSum: number | null;
  sumDelta: number | null;
  leftAvg: number | null;
  rightAvg: number | null;
}

export interface TableGroupByResultWeb {
  groupCol: number;
  groupColName: string;
  valueCol: number | null;
  valueColName: string | null;
  totalGroups: number;
  truncated: boolean;
  groups: TableGroupByEntryWeb[];
}

/**
 * Computes a Group-By pivot summary across left and right sides of a `TableCompareResult`,
 * sorted by group key and capped at `MAX_GROUP_BY_GROUPS_WEB` (10,000) distinct groups.
 */
export function computeTableGroupByWeb(
  result: TableCompareResult,
  groupCol: number,
  valueCol?: number | null,
): TableGroupByResultWeb {
  const colCount = result.headers.length;
  if (!Number.isInteger(groupCol) || groupCol < 0 || groupCol >= colCount) {
    throw new Error(
      `分组列索引 ${groupCol} 超出表格列数 ${colCount} / Group column index ${groupCol} out of range (columns: ${colCount})`,
    );
  }
  const vc = valueCol != null ? valueCol : null;
  if (vc !== null && (!Number.isInteger(vc) || vc < 0 || vc >= colCount)) {
    throw new Error(
      `数值列索引 ${vc} 超出表格列数 ${colCount} / Value column index ${vc} out of range (columns: ${colCount})`,
    );
  }

  interface GroupAccum {
    leftCount: number;
    rightCount: number;
    leftNumCount: number;
    rightNumCount: number;
    leftSum: number;
    rightSum: number;
  }

  const map = new Map<string, GroupAccum>();
  let truncated = false;

  const getAccum = (key: string): GroupAccum | null => {
    const existing = map.get(key);
    if (existing) return existing;
    if (map.size >= MAX_GROUP_BY_GROUPS_WEB) {
      truncated = true;
      return null;
    }
    const created: GroupAccum = {
      leftCount: 0,
      rightCount: 0,
      leftNumCount: 0,
      rightNumCount: 0,
      leftSum: 0,
      rightSum: 0,
    };
    map.set(key, created);
    return created;
  };

  for (const row of result.rows) {
    if (row.leftRowNo != null) {
      const key = (row.cells[groupCol]?.left ?? '').trim();
      const acc = getAccum(key);
      if (acc) {
        acc.leftCount++;
        if (vc !== null) {
          const num = parseFlexibleNumberWeb(row.cells[vc]?.left);
          if (num !== null) {
            acc.leftSum += num;
            acc.leftNumCount++;
          }
        }
      }
    }
    if (row.rightRowNo != null) {
      const key = (row.cells[groupCol]?.right ?? '').trim();
      const acc = getAccum(key);
      if (acc) {
        acc.rightCount++;
        if (vc !== null) {
          const num = parseFlexibleNumberWeb(row.cells[vc]?.right);
          if (num !== null) {
            acc.rightSum += num;
            acc.rightNumCount++;
          }
        }
      }
    }
  }

  const sortedKeys = Array.from(map.keys()).sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const groups: TableGroupByEntryWeb[] = sortedKeys.map((key) => {
    const acc = map.get(key)!;
    const leftSum = acc.leftNumCount > 0 && Number.isFinite(acc.leftSum) ? acc.leftSum : null;
    const rightSum = acc.rightNumCount > 0 && Number.isFinite(acc.rightSum) ? acc.rightSum : null;
    const sumDelta =
      leftSum !== null && rightSum !== null && Number.isFinite(rightSum - leftSum)
        ? Object.is(rightSum - leftSum, -0)
          ? 0
          : rightSum - leftSum
        : null;
    return {
      key,
      leftCount: acc.leftCount,
      rightCount: acc.rightCount,
      countDelta: acc.rightCount - acc.leftCount,
      leftSum,
      rightSum,
      sumDelta,
      leftAvg: leftSum !== null ? leftSum / acc.leftNumCount : null,
      rightAvg: rightSum !== null ? rightSum / acc.rightNumCount : null,
    };
  });

  return {
    groupCol,
    groupColName: result.headers[groupCol] ?? '',
    valueCol: vc,
    valueColName: vc !== null ? (result.headers[vc] ?? '') : null,
    totalGroups: groups.length,
    truncated,
    groups,
  };
}

// ============================================================================
// 9. Editable JSONL & In-Place Markdown Pipe Table Serialization
// ============================================================================

function isPlainJsonlNumberWeb(s: string): boolean {
  if (!s || s.length > 32) return false;
  if (!/^-?(?:0|[1-9]\d*)(?:\.\d+)?$/.test(s)) return false;
  const n = Number(s);
  return Number.isFinite(n) && String(n) === s;
}

/**
 * Serializes `(headers, rows)` as newline-delimited JSON objects preserving exact column order.
 * Leading-zero codes (e.g. `"007"`) remain strings so `parseJsonlTableWeb` round-trips losslessly.
 */
export function serializeJsonlTableWeb(headers: string[], rows: string[][]): string {
  if (!rows || rows.length === 0) return '';
  const safeHeaders = headers.map((h, idx) => (h && h.trim() ? h : `Col ${idx + 1}`));
  const lines: string[] = [];

  for (let r = 0; r < rows.length; r++) {
    const row = rows[r];
    let line = '{';
    for (let c = 0; c < safeHeaders.length; c++) {
      if (c > 0) line += ',';
      const raw = row[c] ?? '';
      let valJson: string;
      if (raw === 'true' || raw === 'false') {
        valJson = raw;
      } else if (isPlainJsonlNumberWeb(raw)) {
        valJson = raw;
      } else {
        valJson = JSON.stringify(raw);
      }
      line += `${JSON.stringify(safeHeaders[c])}:${valJson}`;
    }
    line += '}';
    lines.push(line);
  }

  return `${lines.join('\n')}\n`;
}

function escapeMarkdownPipeCellWeb(s: string): string {
  const singleLine = (s ?? '').replace(/\r\n/g, '<br>').replace(/[\r\n]/g, '<br>');
  return singleLine.replace(/\\/g, '\\\\').replace(/\|/g, '\\|');
}

interface LocatedMarkdownTableWeb {
  startLine: number;
  endLineExcl: number;
  indent: string;
  alignments: string[];
}

function locateMarkdownTablesWeb(lines: string[]): LocatedMarkdownTableWeb[] {
  const tables: LocatedMarkdownTableWeb[] = [];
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
        const indentMatch = /^([ \t]*)/.exec(lines[i]);
        const indent = indentMatch ? indentMatch[1] : '';
        let j = i + 2;
        while (j < lines.length) {
          const rowLine = lines[j].trim();
          if (!rowLine || !rowLine.includes('|') || /^(```+|~~~+|#{1,6}\s)/.test(rowLine)) {
            break;
          }
          if (isMarkdownSeparatorLine(rowLine)) break;
          j++;
        }
        tables.push({
          startLine: i,
          endLineExcl: j,
          indent,
          alignments: sepCells.map((c) => c.replace(/\s+/g, '')),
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
 * Replaces the `tableIndex`-th (0-based) GFM pipe table inside `origText` in place with
 * updated `(headers, rows)`, preserving surrounding prose, code fences, other tables,
 * indentation, column alignment markers, line ending style, and trailing newline.
 */
export function spliceMarkdownTableWeb(
  origText: string,
  tableIndex: number,
  headers: string[],
  rows: string[][],
): string {
  const hasCrlf = origText.includes('\r\n');
  const eol = hasCrlf ? '\r\n' : '\n';
  const hasTrailingNewline = origText.endsWith('\n');
  const body = origText.endsWith('\r\n')
    ? origText.slice(0, -2)
    : origText.endsWith('\n')
      ? origText.slice(0, -1)
      : origText;
  const lines = body === '' ? [] : body.split('\n').map((l) => (l.endsWith('\r') ? l.slice(0, -1) : l));

  const located = locateMarkdownTablesWeb(lines);
  if (!Number.isInteger(tableIndex) || tableIndex < 0 || tableIndex >= located.length) {
    throw new Error(
      `Markdown 表格索引 ${tableIndex} 超出范围（共找到 ${located.length} 个表格）/ Markdown table index ${tableIndex} out of range (found ${located.length})`,
    );
  }
  const target = located[tableIndex];

  let colCount = headers.length;
  for (const r of rows) if (r.length > colCount) colCount = r.length;

  const rendered: string[] = [];
  if (colCount > 0) {
    const formatRow = (cells: string[]): string => {
      let line = `${target.indent}|`;
      for (let c = 0; c < colCount; c++) {
        line += ` ${escapeMarkdownPipeCellWeb(cells[c] ?? '')} |`;
      }
      return line;
    };
    const hdrRow = Array.from({ length: colCount }, (_, c) => headers[c] ?? `Col ${c + 1}`);
    rendered.push(formatRow(hdrRow));

    let sepLine = `${target.indent}|`;
    for (let c = 0; c < colCount; c++) {
      const align = target.alignments[c];
      const tok = align && /^:?-{1,}:?$/.test(align) ? align : '---';
      sepLine += ` ${tok} |`;
    }
    rendered.push(sepLine);

    for (const r of rows) {
      rendered.push(formatRow(r));
    }
  }

  const rebuilt = [
    ...lines.slice(0, target.startLine),
    ...rendered,
    ...lines.slice(target.endLineExcl),
  ];
  const joined = rebuilt.join(eol);
  return hasTrailingNewline && joined.length > 0 ? `${joined}${eol}` : joined;
}
