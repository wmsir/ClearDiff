import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import esbuild from 'esbuild';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const UI_ROOT = path.resolve(__dirname, '..');

async function loadWebEngineBundle() {
  const built = esbuild.buildSync({
    stdin: {
      contents: `
        export * as sqliteMod from './src/api/webEngine/sqliteTableWeb.ts';
        export * as tableMod from './src/api/webEngine/tableExport.ts';
        export * as textMod from './src/api/webEngine/textDiffAlgo.ts';
        export * as mediaMod from './src/api/webEngine/mediaHex.ts';
        export * as folderMod from './src/api/webEngine/folderEngine.ts';
        export * as bridgeMod from './src/api/webEngine/bridgeDemo.ts';
      `,
      resolveDir: UI_ROOT,
      loader: 'ts',
    },
    bundle: true,
    format: 'esm',
    platform: 'node',
    target: 'es2022',
    define: {
      __APP_VERSION__: '"1.11.0-test"',
    },
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

const { sqliteMod, tableMod, textMod, mediaMod, folderMod, bridgeMod } = await loadWebEngineBundle();

// ============================================================================
// Synthetic SQLite 3 Binary Fixture Builder
// ============================================================================

function encodeSqliteVarint(n) {
  let v = BigInt(n);
  if (v < 0n) v = (1n << 64n) + v;
  if (v <= 0x7fn) return [Number(v)];
  // Standard big-endian 7-bit chunks (up to 8 bytes) or 9-byte full 64-bit
  if (v >= (1n << 56n)) {
    const out = new Array(9);
    out[8] = Number(v & 0xffn);
    v >>= 8n;
    for (let i = 7; i >= 0; i--) {
      out[i] = Number(v & 0x7fn) | 0x80;
      v >>= 7n;
    }
    return out;
  }
  const chunks = [];
  while (v > 0n) {
    chunks.push(Number(v & 0x7fn));
    v >>= 7n;
  }
  chunks.reverse();
  for (let i = 0; i < chunks.length - 1; i++) chunks[i] |= 0x80;
  return chunks;
}

/**
 * Encodes an array of typed SQLite record values:
 *   { type: 'null' }
 *   { type: 'int0' } | { type: 'int1' }
 *   { type: 'i8' | 'i16' | 'i24' | 'i32' | 'i48' | 'i64', value: number | bigint }
 *   { type: 'f64', value: number }
 *   { type: 'text', value: string, encoding?: 'utf8' | 'utf16le' }
 *   { type: 'blob', value: Uint8Array }
 */
function encodeSqliteRecord(fields) {
  const serialTypes = [];
  const bodies = [];
  for (const f of fields) {
    if (f.type === 'null') {
      serialTypes.push(0);
    } else if (f.type === 'int0') {
      serialTypes.push(8);
    } else if (f.type === 'int1') {
      serialTypes.push(9);
    } else if (f.type === 'i8') {
      serialTypes.push(1);
      bodies.push(Buffer.from([f.value & 0xff]));
    } else if (f.type === 'i16') {
      serialTypes.push(2);
      const b = Buffer.alloc(2);
      b.writeInt16BE(f.value, 0);
      bodies.push(b);
    } else if (f.type === 'i24') {
      serialTypes.push(3);
      const v = f.value < 0 ? f.value + 0x1000000 : f.value;
      bodies.push(Buffer.from([(v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff]));
    } else if (f.type === 'i32') {
      serialTypes.push(4);
      const b = Buffer.alloc(4);
      b.writeInt32BE(f.value, 0);
      bodies.push(b);
    } else if (f.type === 'i48') {
      serialTypes.push(5);
      let v = BigInt(f.value);
      if (v < 0n) v += 1n << 48n;
      const b = Buffer.alloc(6);
      for (let i = 5; i >= 0; i--) {
        b[i] = Number(v & 0xffn);
        v >>= 8n;
      }
      bodies.push(b);
    } else if (f.type === 'i64') {
      serialTypes.push(6);
      const b = Buffer.alloc(8);
      b.writeBigInt64BE(BigInt(f.value), 0);
      bodies.push(b);
    } else if (f.type === 'f64') {
      serialTypes.push(7);
      const b = Buffer.alloc(8);
      b.writeDoubleBE(f.value, 0);
      bodies.push(b);
    } else if (f.type === 'blob') {
      const raw = Buffer.from(f.value);
      serialTypes.push(12 + raw.length * 2);
      bodies.push(raw);
    } else if (f.type === 'text') {
      const raw =
        f.encoding === 'utf16le'
          ? Buffer.from(f.value, 'utf16le')
          : Buffer.from(f.value, 'utf8');
      serialTypes.push(13 + raw.length * 2);
      bodies.push(raw);
    }
  }
  const stBytes = Buffer.from(serialTypes.flatMap(encodeSqliteVarint));
  let hdrSize = stBytes.length + 1;
  while (encodeSqliteVarint(hdrSize).length + stBytes.length !== hdrSize) {
    hdrSize = encodeSqliteVarint(hdrSize).length + stBytes.length;
  }
  return Buffer.concat([Buffer.from(encodeSqliteVarint(hdrSize)), stBytes, ...bodies]);
}

function buildLeafTablePage(pageSize, isPage1, cells) {
  const page = Buffer.alloc(pageSize, 0);
  const hdrOff = isPage1 ? 100 : 0;
  page[hdrOff] = 0x0d; // Leaf table B-tree
  page.writeUInt16BE(0, hdrOff + 1);
  page.writeUInt16BE(cells.length, hdrOff + 3);
  let cursor = pageSize;
  const ptrs = [];
  for (const c of cells) {
    const sizeVar = Buffer.from(encodeSqliteVarint(c.payloadSize ?? c.payload.length));
    const rowIdVar = Buffer.from(encodeSqliteVarint(c.rowId));
    const ovBuf = c.overflowPage ? (() => { const b = Buffer.alloc(4); b.writeUInt32BE(c.overflowPage, 0); return b; })() : Buffer.alloc(0);
    const cellBuf = Buffer.concat([sizeVar, rowIdVar, c.payload, ovBuf]);
    cursor -= cellBuf.length;
    cellBuf.copy(page, cursor);
    ptrs.push(cursor);
  }
  page.writeUInt16BE(cursor, hdrOff + 5);
  for (let i = 0; i < ptrs.length; i++) {
    page.writeUInt16BE(ptrs[i], hdrOff + 8 + i * 2);
  }
  return page;
}

function buildInteriorTablePage(pageSize, leftChildren, rightMostPage) {
  const page = Buffer.alloc(pageSize, 0);
  page[0] = 0x05; // Interior table B-tree
  page.writeUInt16BE(leftChildren.length, 3);
  page.writeUInt32BE(rightMostPage, 8);
  let cursor = pageSize;
  const ptrs = [];
  for (const { childPage, key } of leftChildren) {
    const leftPtr = Buffer.alloc(4);
    leftPtr.writeUInt32BE(childPage, 0);
    const keyVar = Buffer.from(encodeSqliteVarint(key));
    const cellBuf = Buffer.concat([leftPtr, keyVar]);
    cursor -= cellBuf.length;
    cellBuf.copy(page, cursor);
    ptrs.push(cursor);
  }
  page.writeUInt16BE(cursor, 5);
  for (let i = 0; i < ptrs.length; i++) {
    page.writeUInt16BE(ptrs[i], 12 + i * 2);
  }
  return page;
}

function buildOverflowPage(pageSize, nextPage, dataChunk) {
  const page = Buffer.alloc(pageSize, 0);
  page.writeUInt32BE(nextPage, 0);
  Buffer.from(dataChunk).copy(page, 4);
  return page;
}

function stampSqliteHeader(page1, pageSize, totalPages, textEncodingCode = 1) {
  Buffer.from('SQLite format 3\0', 'ascii').copy(page1, 0);
  page1.writeUInt16BE(pageSize === 65536 ? 1 : pageSize, 16);
  page1[18] = 1;
  page1[19] = 1;
  page1[20] = 0; // reserved bytes per page
  page1[21] = 64;
  page1[22] = 32;
  page1[23] = 32;
  page1.writeUInt32BE(totalPages, 28);
  page1.writeUInt32BE(4, 44); // schema format
  page1.writeUInt32BE(textEncodingCode, 56); // 1=UTF-8, 2=UTF-16LE, 3=UTF-16BE
}

function buildSyntheticSqliteDb() {
  const pageSize = 512;
  // Page 1: sqlite_master with 2 user tables (`users` root=2, `metrics` root=3 interior) + internal `sqlite_sequence`
  const masterCells = [
    {
      rowId: 1,
      payload: encodeSqliteRecord([
        { type: 'text', value: 'table' },
        { type: 'text', value: 'sqlite_sequence' },
        { type: 'text', value: 'sqlite_sequence' },
        { type: 'i8', value: 2 },
        { type: 'text', value: 'CREATE TABLE sqlite_sequence(name,seq)' },
      ]),
    },
    {
      rowId: 2,
      payload: encodeSqliteRecord([
        { type: 'text', value: 'table' },
        { type: 'text', value: 'users' },
        { type: 'text', value: 'users' },
        { type: 'i8', value: 2 },
        {
          type: 'text',
          value:
            'CREATE TABLE "users" ("id" INTEGER PRIMARY KEY, `full_name` TEXT NOT NULL, [balance] DECIMAL(10, 2), active INT, tag BLOB, note TEXT, PRIMARY KEY("id"))',
        },
      ]),
    },
    {
      rowId: 3,
      payload: encodeSqliteRecord([
        { type: 'text', value: 'table' },
        { type: 'text', value: 'metrics' },
        { type: 'text', value: 'metrics' },
        { type: 'i8', value: 3 },
        {
          type: 'text',
          value: 'CREATE TABLE metrics (k TEXT, v8 INT, v16 INT, v24 INT, v32 INT, v48 INT, v64 INT, payload TEXT)',
        },
      ]),
    },
  ];
  const page1 = buildLeafTablePage(pageSize, true, masterCells);

  // Page 2: `users` leaf page (tests INTEGER PRIMARY KEY rowid alias, float64, int0/int1, blob hex, NULL, UTF-8)
  const page2 = buildLeafTablePage(pageSize, false, [
    {
      rowId: 101,
      payload: encodeSqliteRecord([
        { type: 'null' }, // rowid alias -> "101"
        { type: 'text', value: 'Alice 张' },
        { type: 'f64', value: 1234.5 },
        { type: 'int1' }, // serial type 9 -> "1"
        { type: 'blob', value: new Uint8Array([0xde, 0xad, 0xbe, 0xef]) },
        { type: 'null' }, // regular NULL -> ""
      ]),
    },
    {
      rowId: 102,
      payload: encodeSqliteRecord([
        { type: 'null' }, // rowid alias -> "102"
        { type: 'text', value: 'Bob' },
        { type: 'f64', value: -42.25 },
        { type: 'int0' }, // serial type 8 -> "0"
        { type: 'blob', value: new Uint8Array(70).fill(0xab) }, // > 64B preview truncation
        { type: 'text', value: 'VIP' },
      ]),
    },
  ]);

  // Page 3: `metrics` Interior Table B-Tree (0x05) pointing to leaf page 4 (left) & leaf page 5 (rightMost)
  const page3 = buildInteriorTablePage(pageSize, [{ childPage: 4, key: 1 }], 5);

  // Page 4: Leaf page with all signed int serial types (1..6)
  const page4 = buildLeafTablePage(pageSize, false, [
    {
      rowId: 1,
      payload: encodeSqliteRecord([
        { type: 'text', value: 'signed-all' },
        { type: 'i8', value: -12 },
        { type: 'i16', value: -3000 },
        { type: 'i24', value: -500000 },
        { type: 'i32', value: -1000000000 },
        { type: 'i48', value: -90000000000n },
        { type: 'i64', value: 9007199254740993n },
        { type: 'text', value: 'short' },
      ]),
    },
  ]);

  // Page 5: Leaf page with an OVERFLOW payload spanning page 6 -> page 7 (> 512 - 35 = 477 bytes!)
  const longText = 'OVERFLOW_START_' + 'X'.repeat(620) + '_OVERFLOW_END';
  const bigRecord = encodeSqliteRecord([
    { type: 'text', value: 'overflow-row' },
    { type: 'int0' },
    { type: 'int1' },
    { type: 'int0' },
    { type: 'int1' },
    { type: 'int0' },
    { type: 'int1' },
    { type: 'text', value: longText },
  ]);
  // Compute SQLite local payload split for U = 512:
  // X = 477, M = floor(((512 - 12) * 32) / 255) - 23 = 62 - 23 = 39
  // K = 39 + ((P - 39) % 508); localSize = K <= 477 ? K : 39
  const P = bigRecord.length;
  const M = Math.floor(((pageSize - 12) * 32) / 255) - 23;
  const X = pageSize - 35;
  const K = M + ((P - M) % (pageSize - 4));
  const localSize = K <= X ? K : M;
  const localChunk = bigRecord.subarray(0, localSize);
  const rem = bigRecord.subarray(localSize);
  const ovCap = pageSize - 4; // 508 bytes per overflow page
  const ovChunk1 = rem.subarray(0, ovCap);
  const ovChunk2 = rem.subarray(ovCap);
  const hasSecondOv = ovChunk2.length > 0;

  const page5 = buildLeafTablePage(pageSize, false, [
    {
      rowId: 2,
      payloadSize: P,
      payload: localChunk,
      overflowPage: 6,
    },
  ]);
  const page6 = buildOverflowPage(pageSize, hasSecondOv ? 7 : 0, ovChunk1);
  const page7 = buildOverflowPage(pageSize, 0, ovChunk2);

  const totalPages = 7;
  stampSqliteHeader(page1, pageSize, totalPages, 1);
  return {
    bytes: new Uint8Array(Buffer.concat([page1, page2, page3, page4, page5, page6, page7])),
    longText,
  };
}

// ============================================================================
// Track 1 Tests: Pure-TS SQLite 3 + Extra Table Formats + Column Summaries + 3-Way Merge
// ============================================================================

test('Track 1A: Pure-TS SQLite 3 parser reads header, sqlite_master, interior/leaf B-trees, overflow pages, all serial types & UTF-16LE', () => {
  const { bytes, longText } = buildSyntheticSqliteDb();
  assert.equal(sqliteMod.isSqlite3Bytes(bytes), true);
  assert.equal(sqliteMod.isSqlite3Bytes(new TextEncoder().encode('not sqlite data at all')), false);

  const db = sqliteMod.parseSqlite3TablesWeb(bytes);
  assert.equal(db.pageSize, 512);
  assert.equal(db.encoding, 'UTF-8');
  assert.deepEqual(db.tableNames, ['users', 'metrics']); // sqlite_sequence excluded!

  const users = db.tables[0];
  assert.deepEqual(users.headers, ['id', 'full_name', 'balance', 'active', 'tag', 'note']);
  assert.equal(users.rows.length, 2);
  assert.deepEqual(users.rows[0], ['101', 'Alice 张', '1234.5', '1', '0xdeadbeef', '']);
  assert.equal(users.rows[1][0], '102');
  assert.equal(users.rows[1][2], '-42.25');
  assert.equal(users.rows[1][3], '0');
  assert.ok(users.rows[1][4].startsWith('0x' + 'ab'.repeat(64)));
  assert.ok(users.rows[1][4].includes('(70B)'));
  assert.equal(users.rows[1][5], 'VIP');

  // Interior page 3 -> leaf page 4 (signed ints 1..6) + leaf page 5 (overflow chain 6->7)
  const metrics = db.tables[1];
  assert.equal(metrics.rows.length, 2);
  assert.deepEqual(metrics.rows[0], [
    'signed-all',
    '-12',
    '-3000',
    '-500000',
    '-1000000000',
    '-90000000000',
    '9007199254740993',
    'short',
  ]);
  assert.equal(metrics.rows[1][0], 'overflow-row');
  assert.equal(metrics.rows[1][7], longText);

  // Sheet selector helper
  const sheet = sqliteMod.parseSqlite3SheetWeb(bytes, 'metrics');
  assert.equal(sheet.activeSheet, 'metrics');
  assert.deepEqual(sheet.sheetNames, ['users', 'metrics']);
  assert.equal(sheet.rows.length, 2);

  // UTF-16LE encoded SQLite 3 database
  const pageSize16 = 512;
  const p1 = buildLeafTablePage(pageSize16, true, [
    {
      rowId: 1,
      payload: encodeSqliteRecord([
        { type: 'text', value: 'table', encoding: 'utf16le' },
        { type: 'text', value: 'notes', encoding: 'utf16le' },
        { type: 'text', value: 'notes', encoding: 'utf16le' },
        { type: 'i8', value: 2 },
        { type: 'text', value: 'CREATE TABLE notes (title TEXT)', encoding: 'utf16le' },
      ]),
    },
  ]);
  const p2 = buildLeafTablePage(pageSize16, false, [
    {
      rowId: 1,
      payload: encodeSqliteRecord([{ type: 'text', value: 'UTF-16LE 文本', encoding: 'utf16le' }]),
    },
  ]);
  stampSqliteHeader(p1, pageSize16, 2, 2);
  const db16 = sqliteMod.parseSqlite3TablesWeb(new Uint8Array(Buffer.concat([p1, p2])));
  assert.equal(db16.encoding, 'UTF-16LE');
  assert.deepEqual(db16.tables[0].headers, ['title']);
  assert.deepEqual(db16.tables[0].rows, [['UTF-16LE 文本']]);

  // Invalid header rejected cleanly
  assert.throws(() => sqliteMod.parseSqlite3TablesWeb(new Uint8Array(32)));
});

test('Track 1B: Extra Table Formats — JSONL/NDJSON, Markdown Pipe Tables & Fixed-Width Columns', () => {
  // 1. JSONL / NDJSON
  const jsonl = [
    '\uFEFF{"id": 1, "name": "Alpha", "price": 10.5}',
    '',
    '{"id": 2, "name": "Beta", "tags": ["a", "b"], "extra": null}',
  ].join('\n');
  const jl = sqliteMod.parseJsonlTableWeb(jsonl);
  assert.deepEqual(jl.headers, ['id', 'name', 'price', 'tags', 'extra']);
  assert.deepEqual(jl.rows, [
    ['1', 'Alpha', '10.5', '', ''],
    ['2', 'Beta', '', '["a","b"]', ''],
  ]);
  assert.throws(() => sqliteMod.parseJsonlTableWeb('{"bad":'));

  // 2. Markdown Pipe Tables (multi-table + fenced code skip + escaped pipe)
  const md = [
    '# Spec',
    '```md',
    '| Fake | Table |',
    '| --- | --- |',
    '| ignore | me |',
    '```',
    '| Key | Value |',
    '| :--- | ---: |',
    '| A | 100 |',
    '| B\\|C | 200 |',
    '',
    'Second section:',
    '| City | Pop |',
    '| --- | --- |',
    '| Tokyo | 14M |',
  ].join('\n');
  const mdTables = sqliteMod.parseMarkdownTablesWeb(md);
  assert.equal(mdTables.length, 2);
  assert.equal(mdTables[0].name, 'Table 1');
  assert.deepEqual(mdTables[0].headers, ['Key', 'Value']);
  assert.deepEqual(mdTables[0].rows, [
    ['A', '100'],
    ['B|C', '200'],
  ]);
  assert.equal(mdTables[1].name, 'Table 2');
  assert.deepEqual(mdTables[1].headers, ['City', 'Pop']);
  assert.deepEqual(mdTables[1].rows, [['Tokyo', '14M']]);

  // 3. Fixed-Width Columns (Unicode / CJK / emoji safe code-point widths: 4, 8, 6)
  const fw = 'ID  Name    City\n01  张伟😀     北京\n02  Alice   上海\n';
  const fwParsed = sqliteMod.parseFixedWidthTableWeb(fw, [4, 8, 6], true);
  assert.deepEqual(fwParsed.headers, ['ID', 'Name', 'City']);
  assert.deepEqual(fwParsed.rows, [
    ['01', '张伟😀', '北京'],
    ['02', 'Alice', '上海'],
  ]);

  const fwNoHdr = sqliteMod.parseFixedWidthTableWeb('01  A\n02  B', [4, 2], false);
  assert.deepEqual(fwNoHdr.headers, ['Col 1', 'Col 2']);
  assert.deepEqual(fwNoHdr.rows, [
    ['01', 'A'],
    ['02', 'B'],
  ]);

  // Integration through compareTablesWeb
  const cmpMd = tableMod.compareTablesWeb(md, md.replace('14M', '15M'), {
    format: 'markdown',
    leftSheet: 'Table 2',
    rightSheet: 'Table 2',
  });
  assert.equal(cmpMd.activeLeftSheet, 'Table 2');
  assert.equal(cmpMd.stats.diffRows, 1);
  assert.ok(Array.isArray(cmpMd.columnSummaries));
});

test('Track 1C: computeTableColumnSummariesWeb computes numeric stats, currency stripping & sumDelta', () => {
  const leftCsv = 'Item,Amount,Date\nA,"$1,200.50",2026-01-01\nB,-¥200.50,2026-01-02\nC,,\n';
  const rightCsv = 'Item,Amount,Date\nA,"$1,500.00",2026-01-01\nB,€100.00,2026-01-02\nC,50,2026-01-03\n';
  const cmp = tableMod.compareTablesWeb(leftCsv, rightCsv, { keyColumns: [0] });
  const summaries = sqliteMod.computeTableColumnSummariesWeb(cmp.headers, cmp.rows);
  assert.equal(summaries.length, 3);

  // Col 0: text only
  assert.equal(summaries[0].leftNonEmpty, 3);
  assert.equal(summaries[0].rightNonEmpty, 3);
  assert.equal(summaries[0].leftNumericCount, 0);
  assert.equal(summaries[0].leftSum, null);
  assert.equal(summaries[0].sumDelta, null);

  // Col 1: numeric with currency symbols and thousands commas
  const amt = summaries[1];
  assert.equal(amt.leftNonEmpty, 2);
  assert.equal(amt.rightNonEmpty, 3);
  assert.equal(amt.leftNumericCount, 2);
  assert.equal(amt.rightNumericCount, 3);
  assert.equal(amt.leftSum, 1000);
  assert.equal(amt.rightSum, 1650);
  assert.equal(amt.sumDelta, 650);
  assert.equal(amt.leftAvg, 500);
  assert.equal(amt.rightAvg, 550);
  assert.equal(amt.leftMin, -200.5);
  assert.equal(amt.leftMax, 1200.5);
  assert.equal(amt.rightMin, 50);
  assert.equal(amt.rightMax, 1500);

  // Col 2: ISO dates must NOT falsely parse as numeric
  assert.equal(summaries[2].leftNumericCount, 0);
  assert.equal(summaries[2].rightNumericCount, 0);
});

test('Track 1D: mergeTablesThreeWayWeb covers all 9 row statuses, key alignment, non-overlapping edits & conflicts', () => {
  const base = {
    headers: ['id', 'name', 'score'],
    rows: [
      ['1', 'Alice', '10'],   // equal
      ['2', 'Bob', '20'],     // autoLeft (left changes score)
      ['3', 'Carol', '30'],   // autoRight (right changes score)
      ['4', 'Dave', '40'],    // autoBothSame (both change to 45)
      ['5', 'Eve', '50'],     // conflict (left=51, right=52)
      ['6', 'Frank', '60'],   // deletedLeft
      ['7', 'Grace', '70'],   // deletedRight
      ['8', 'Heidi', '80'],   // non-overlapping edits (left changes name, right changes score)
    ],
  };
  const left = {
    headers: ['id', 'name', 'score'],
    rows: [
      ['1', 'Alice', '10'],
      ['2', 'Bob', '25'],
      ['3', 'Carol', '30'],
      ['4', 'Dave', '45'],
      ['5', 'Eve', '51'],
      ['7', 'Grace', '70'],
      ['8', 'Heidi-L', '80'],
      ['9', 'Ivan', '90'],    // addedLeft
    ],
  };
  const right = {
    headers: ['id', 'name', 'score'],
    rows: [
      ['1', 'Alice', '10'],
      ['2', 'Bob', '20'],
      ['3', 'Carol', '35'],
      ['4', 'Dave', '45'],
      ['5', 'Eve', '52'],
      ['6', 'Frank', '60'],
      ['8', 'Heidi', '88'],
      ['10', 'Judy', '100'],  // addedRight
    ],
  };

  const merged = sqliteMod.mergeTablesThreeWayWeb(base, left, right, { keyColumns: [0] });
  const byKey = new Map(merged.rows.map((r) => [r.keyLabel, r]));

  assert.equal(byKey.get('1').kind, 'equal');
  assert.equal(byKey.get('2').kind, 'autoLeft');
  assert.equal(byKey.get('2').cells[2].merged, '25');
  assert.equal(byKey.get('3').kind, 'autoRight');
  assert.equal(byKey.get('3').cells[2].merged, '35');
  assert.equal(byKey.get('4').kind, 'autoBothSame');
  assert.equal(byKey.get('4').cells[2].merged, '45');
  assert.equal(byKey.get('5').kind, 'conflict');
  assert.equal(byKey.get('5').conflict, true);
  assert.equal(byKey.get('5').cells[2].conflict, true);
  assert.equal(byKey.get('6').kind, 'deletedLeft');
  assert.equal(byKey.get('7').kind, 'deletedRight');
  assert.equal(byKey.get('8').kind, 'autoBothSame');
  assert.equal(byKey.get('8').cells[1].merged, 'Heidi-L');
  assert.equal(byKey.get('8').cells[2].merged, '88');
  assert.equal(byKey.get('9').kind, 'addedLeft');
  assert.equal(byKey.get('10').kind, 'addedRight');

  assert.equal(merged.summary.totalRows, 10);
  assert.equal(merged.summary.equalRows, 1);
  assert.equal(merged.summary.conflictRows, 1);
  assert.equal(merged.summary.conflictCells, 1);
  assert.equal(merged.summary.addedLeftRows, 1);
  assert.equal(merged.summary.addedRightRows, 1);
  assert.equal(merged.summary.deletedLeftRows, 1);
  assert.equal(merged.summary.deletedRightRows, 1);
});

// ============================================================================
// Track 2 Tests: Grammar Importance, Dedupe & Document Redline HTML
// ============================================================================

test('Track 2A: Text Grammar Importance (ignoreStrings, ignoreKeywords, ignoreIdentifiers) & Unicode safety', () => {
  const baseOpts = {
    ignoreCase: false,
    whitespace: 'exact',
    ignoreBlankLines: false,
    ignoreLineEndings: true,
    ignoreComments: false,
    unimportantRegexes: [],
    algorithm: 'myers',
    computeInline: false,
  };

  // 1. ignoreStrings (handles escaped quotes and template strings)
  const diffStr = textMod.diffTextsWeb(
    'const msg = "hello \\"world\\"";\nconst t = `foo`;',
    'const msg = "goodbye";\nconst t = \'bar\';',
    { ...baseOpts, ignoreStrings: true },
  );
  assert.equal(diffStr.stats.unimportantLines, 2);
  assert.equal(diffStr.stats.changedLines, 0);

  // 2. ignoreKeywords (programming + SQL keywords, including extra modifier keywords like pub fn vs fn)
  const diffKw = textMod.diffTextsWeb(
    'let total = 42;\nSELECT id FROM orders;\npub fn compute(x: i32) {}',
    'const total = 42;\nDELETE id FROM orders;\nfn compute(x: i32) {}',
    { ...baseOpts, ignoreKeywords: true },
  );
  assert.equal(diffKw.stats.unimportantLines, 3);
  assert.equal(diffKw.stats.changedLines, 0);

  // 3. ignoreIdentifiers (structural/numeric/boolean changes still surface)
  const diffId = textMod.diffTextsWeb(
    'return alpha + beta * 10;\nreturn foo + 1;\nconst flag = true;',
    'return gamma + delta * 10;\nreturn bar + 2;\nconst flag = false;',
    { ...baseOpts, ignoreIdentifiers: true },
  );
  assert.equal(diffId.rows[0].kind, 'unimportant');
  assert.equal(diffId.rows[1].kind, 'changed');
  assert.equal(diffId.rows[2].kind, 'changed');

  // 4. Unicode / CJK / emoji + English apostrophe contraction safety
  const normUnicode = textMod.normalizeGrammarElementsWeb(
    'const 用户 = "你好😀"; // don\'t break',
    true,
    true,
    true,
  );
  assert.ok(!normUnicode.includes('const'));
  assert.ok(normUnicode.includes('<STR>'));
  assert.ok(normUnicode.includes('用户'));
  assert.ok(normUnicode.includes("'"));
});

test('Track 2B: dedupeLinesWeb preserves CRLF/LF, trailing newline, caseInsensitive & preserveOrder', () => {
  assert.equal(textMod.dedupeLinesWeb(''), '');
  assert.equal(
    textMod.dedupeLinesWeb('beta\nalpha\nBETA\nalpha\n', false, true),
    'beta\nalpha\nBETA\n',
  );
  assert.equal(
    textMod.dedupeLinesWeb('beta\r\nalpha\r\nBETA\r\nalpha\r\n', true, true),
    'beta\r\nalpha\r\n',
  );
  assert.equal(
    textMod.dedupeLinesWeb('cherry\napple\nbanana\napple', false, false),
    'apple\nbanana\ncherry',
  );
  assert.equal(
    textMod.formatStructuredTextWeb('A\nb\na\nb', 'lines-dedupe-ci'),
    'A\nb',
  );
});

test('Track 2C: exportDocumentRedlineHtmlWeb renders inline redlines, escapes XSS & supports RTL/locales', () => {
  const diff = textMod.diffTextsWeb(
    'Clause 1: Payment due in 30 days.\nShared clause.\nRemoved <script>alert(1)</script> clause.',
    'Clause 1: Payment due in 15 days.\nShared clause.\n',
    {
      ignoreCase: false,
      whitespace: 'exact',
      ignoreBlankLines: false,
      ignoreLineEndings: true,
      ignoreComments: false,
      unimportantRegexes: [],
      algorithm: 'myers',
      computeInline: true,
    },
  );
  const htmlZh = textMod.exportDocumentRedlineHtmlWeb(
    'Contract <v1>.docx',
    'Contract "v2" & final.docx',
    diff,
    'zh-CN',
  );
  assert.ok(htmlZh.includes('lang="zh-CN"'));
  assert.ok(htmlZh.includes('ClearDiff 文档修订红线报告'));
  assert.ok(htmlZh.includes('<del class="rl-del">30</del>'));
  assert.ok(htmlZh.includes('<ins class="rl-ins">15</ins>'));
  assert.ok(!htmlZh.includes('<script>alert(1)</script>'));
  assert.ok(htmlZh.includes('&lt;script&gt;alert(1)&lt;/script&gt;'));
  assert.ok(htmlZh.includes('Contract &lt;v1&gt;.docx'));
  assert.ok(!/github\.com|tauri|rust\+/i.test(htmlZh));

  const htmlAr = textMod.exportDocumentRedlineHtmlWeb('A', 'B', diff, 'ar');
  assert.ok(htmlAr.includes('dir="rtl"'));
});

// ============================================================================
// Track 3 Tests: Hex Analysis (Checksums, Entropy, Strings, EBCDIC) & Image SSIM/PSNR + HTML
// ============================================================================

test('Track 3A: computeHexChecksumsWeb matches known RFC/NIST vectors for CRC32, MD5, SHA-1, SHA-256 & sub-slices', () => {
  const enc = (s) => new TextEncoder().encode(s);

  // Empty buffer vectors
  const emptyRes = mediaMod.computeHexChecksumsWeb(new Uint8Array(0));
  assert.equal(emptyRes.byteLen, 0);
  assert.equal(emptyRes.crc32, '00000000');
  assert.equal(emptyRes.md5, 'd41d8cd98f00b204e9800998ecf8427e');
  assert.equal(emptyRes.sha1, 'da39a3ee5e6b4b0d3255bfef95601890afd80709');
  assert.equal(emptyRes.sha256, 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855');

  // "123456789" standard CRC32 check vector
  const numRes = mediaMod.computeHexChecksumsWeb(enc('123456789'));
  assert.equal(numRes.crc32, 'cbf43926');

  // "abc" standard FIPS/RFC vectors
  const abcRes = mediaMod.computeHexChecksumsWeb(enc('abc'));
  assert.equal(abcRes.md5, '900150983cd24fb0d6963f7d28e17f72');
  assert.equal(abcRes.sha1, 'a9993e364706816aba3e25717850c26c9cd0d89d');
  assert.equal(abcRes.sha256, 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad');

  // Longer multi-block message + slice offset cross-checked against Node crypto
  const full = enc('PREFIX::The quick brown fox jumps over the lazy dog::SUFFIX');
  const sliceRes = mediaMod.computeHexChecksumsWeb(full, 8, 43);
  const expectedSlice = Buffer.from('The quick brown fox jumps over the lazy dog', 'utf8');
  assert.equal(sliceRes.startOffset, 8);
  assert.equal(sliceRes.byteLen, 43);
  assert.equal(sliceRes.md5, crypto.createHash('md5').update(expectedSlice).digest('hex'));
  assert.equal(sliceRes.sha1, crypto.createHash('sha1').update(expectedSlice).digest('hex'));
  assert.equal(sliceRes.sha256, crypto.createHash('sha256').update(expectedSlice).digest('hex'));
});

test('Track 3B: computeHexEntropyProfileWeb, extractAndCompareStringsWeb (ASCII + UTF-16LE) & decodeHexBytesAsTextWeb (incl. EBCDIC CP037 & GBK)', () => {
  // 1. Entropy: all-zeros (0.0) vs uniform 0..255 (8.0)
  const zeros = new Uint8Array(1024).fill(0x00);
  const uniform = new Uint8Array(1024);
  for (let i = 0; i < 1024; i++) uniform[i] = i & 0xff;
  const profile = mediaMod.computeHexEntropyProfileWeb(zeros, uniform, 16);
  assert.equal(profile.leftOverallEntropy, 0);
  assert.equal(profile.rightOverallEntropy, 8);
  assert.equal(profile.bins.length, 16);
  assert.equal(profile.bins[0].leftEntropy, 0);
  assert.ok(profile.bins[0].rightEntropy > 5.5);

  // 2. Strings extraction & comparison (ASCII + UTF-16LE)
  const u16 = (s) => new Uint8Array(Buffer.from(s, 'utf16le'));
  const leftBuf = new Uint8Array(
    Buffer.concat([
      Buffer.from([0x00, 0x01]),
      Buffer.from('COMMON_ASCII', 'ascii'),
      Buffer.from([0x00, 0x00]),
      Buffer.from('ONLY_LEFT_STR', 'ascii'),
      Buffer.from([0x00, 0x00]),
      Buffer.from(u16('WideShared')),
      Buffer.from([0x00, 0x00]),
      Buffer.from(u16('WideLeftOnly')),
      Buffer.from([0x00, 0x00]),
    ]),
  );
  const rightBuf = new Uint8Array(
    Buffer.concat([
      Buffer.from([0x00, 0x02]),
      Buffer.from('COMMON_ASCII', 'ascii'),
      Buffer.from([0x00, 0x00]),
      Buffer.from('ONLY_RIGHT_STR', 'ascii'),
      Buffer.from([0x00, 0x00]),
      Buffer.from(u16('WideShared')),
      Buffer.from([0x00, 0x00]),
    ]),
  );
  const strRes = mediaMod.extractAndCompareStringsWeb(leftBuf, rightBuf, 4, true, 100);
  const byVal = new Map(strRes.items.map((x) => [x.value, x]));
  assert.equal(byVal.get('COMMON_ASCII')?.status, 'equal');
  assert.equal(byVal.get('ONLY_LEFT_STR')?.status, 'leftOnly');
  assert.equal(byVal.get('ONLY_RIGHT_STR')?.status, 'rightOnly');
  assert.equal(byVal.get('WideShared')?.status, 'equal');
  assert.equal(byVal.get('WideShared')?.encoding, 'utf16le');
  assert.equal(byVal.get('WideLeftOnly')?.status, 'leftOnly');
  assert.equal(strRes.equalCount, 2);
  assert.equal(strRes.leftOnlyCount, 2);
  assert.equal(strRes.rightOnlyCount, 1);

  // 3. Multi-encoding decoder (ASCII, UTF-8, UTF-16LE, GBK, EBCDIC CP037)
  assert.equal(
    mediaMod.decodeHexBytesAsTextWeb(new Uint8Array([0x41, 0x00, 0x7a, 0xff]), 'ascii'),
    'A.z.',
  );
  assert.equal(
    mediaMod.decodeHexBytesAsTextWeb(new TextEncoder().encode('你好UTF8'), 'utf8'),
    '你好UTF8',
  );
  assert.equal(
    mediaMod.decodeHexBytesAsTextWeb(u16('ClearDiff'), 'utf16le'),
    'ClearDiff',
  );
  // GBK bytes for "中文" (0xD6 0xD0 0xCE 0xC4)
  const gbkDecoded = mediaMod.decodeHexBytesAsTextWeb(new Uint8Array([0xd6, 0xd0, 0xce, 0xc4]), 'gbk');
  assert.equal(gbkDecoded, '中文');

  // IBM EBCDIC CP037: "HELLO WORLD 123" + "hello" + "[]{}"
  const ebcdicBytes = new Uint8Array([
    0xc8, 0xc5, 0xd3, 0xd3, 0xd6, 0x40, // HELLO 
    0xe6, 0xd6, 0xd9, 0xd3, 0xc4, 0x40, // WORLD 
    0xf1, 0xf2, 0xf3, 0x40,             // 123 
    0x88, 0x85, 0x93, 0x93, 0x96,       // hello
    0xba, 0xbb, 0xc0, 0xd0,             // []{}
  ]);
  assert.equal(
    mediaMod.decodeHexBytesAsTextWeb(ebcdicBytes, 'ebcdic'),
    'HELLO WORLD 123 hello[]{}',
  );
});

test('Track 3C: computeImageSsimPsnrWeb & exportImageDiffHtmlWeb (XSS safety, data URL guard, localization)', () => {
  const makeSolid = (w, h, r, g, b, a = 255) => {
    const arr = new Uint8ClampedArray(w * h * 4);
    for (let i = 0; i < w * h; i++) {
      arr[i * 4] = r;
      arr[i * 4 + 1] = g;
      arr[i * 4 + 2] = b;
      arr[i * 4 + 3] = a;
    }
    return arr;
  };

  // Identical 16x16 gradient
  const gradA = new Uint8ClampedArray(16 * 16 * 4);
  for (let y = 0; y < 16; y++) {
    for (let x = 0; x < 16; x++) {
      const idx = (y * 16 + x) * 4;
      gradA[idx] = x * 16;
      gradA[idx + 1] = y * 16;
      gradA[idx + 2] = 128;
      gradA[idx + 3] = 255;
    }
  }
  const identical = mediaMod.computeImageSsimPsnrWeb(gradA, new Uint8ClampedArray(gradA), 16, 16);
  assert.equal(identical.ssim, 1.0);
  assert.equal(identical.psnrDb, null);

  // Slight noise (+2 on red channel) -> very high SSIM and finite high PSNR
  const gradSlightlyDiff = new Uint8ClampedArray(gradA);
  for (let i = 0; i < gradSlightlyDiff.length; i += 4) {
    gradSlightlyDiff[i] = Math.min(255, gradSlightlyDiff[i] + 2);
  }
  const slight = mediaMod.computeImageSsimPsnrWeb(gradA, gradSlightlyDiff, 16, 16);
  assert.ok(slight.ssim > 0.99, `Expected SSIM > 0.99, got ${slight.ssim}`);
  assert.ok(slight.psnrDb !== null && slight.psnrDb > 40, `Expected PSNR > 40dB, got ${slight.psnrDb}`);

  // Inverted black vs white -> very low SSIM & 0 dB PSNR
  const black = makeSolid(16, 16, 0, 0, 0);
  const white = makeSolid(16, 16, 255, 255, 255);
  const inv = mediaMod.computeImageSsimPsnrWeb(black, white, 16, 16);
  assert.ok(inv.ssim < 0.05, `Expected low SSIM, got ${inv.ssim}`);
  assert.equal(inv.psnrDb, 0);

  // Small < 8x8 image (3x3)
  const smallDiff = mediaMod.computeImageSsimPsnrWeb(
    makeSolid(3, 3, 100, 100, 100),
    makeSolid(3, 3, 110, 100, 100),
    3,
    3,
  );
  assert.ok(smallDiff.ssim > 0.9 && smallDiff.ssim <= 1.0);
  assert.ok(smallDiff.psnrDb !== null && smallDiff.psnrDb > 25);

  // compareRgbaBuffersWeb automatically exposes ssim & psnrDb
  const bufCmp = mediaMod.compareRgbaBuffersWeb(gradA, 16, 16, gradSlightlyDiff, 16, 16, {
    tolerance: 0,
    ignoreAlpha: false,
  });
  assert.equal(bufCmp.ssim, slight.ssim);
  assert.equal(bufCmp.psnrDb, slight.psnrDb);

  // Image Diff HTML Report (XSS + javascript: URL rejection + metadata table + locale)
  const tinyPngDataUrl = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=';
  const imgHtml = mediaMod.exportImageDiffHtmlWeb(
    {
      left: {
        path: 'left/<img onerror=alert(1)>.png',
        width: 16,
        height: 16,
        format: 'PNG',
        colorType: 'Rgba8',
        fileSize: 1024,
        sha256: 'aaa',
        dataUrl: tinyPngDataUrl,
      },
      right: {
        path: 'right/after.png',
        width: 16,
        height: 16,
        format: 'PNG',
        colorType: 'Rgba8',
        fileSize: 1048,
        sha256: 'bbb',
        dataUrl: 'javascript:alert(1)', // MUST be stripped!
      },
      diffDataUrl: tinyPngDataUrl,
      stats: {
        totalPixels: 256,
        mismatchedPixels: 12,
        mismatchPercent: 4.69,
        maxChannelDelta: 15,
        identical: false,
        sameDimensions: true,
        diffBbox: { x: 1, y: 2, width: 4, height: 3, pixelCount: 12 },
        ignoredReplacedPixels: 2,
        ssim: 0.9942,
        psnrDb: 44.21,
      },
    },
    {
      left: { path: 'a', format: 'PNG', width: 16, height: 16, colorType: 'Rgba8', bitsPerPixel: 32, hasAlpha: true, fileSize: 1024, sha256: 'a', exif: [] },
      right: { path: 'b', format: 'PNG', width: 16, height: 16, colorType: 'Rgba8', bitsPerPixel: 32, hasAlpha: true, fileSize: 1048, sha256: 'b', exif: [] },
      rows: [{ key: 'camera', group: 'exif', label: 'Camera <Model>', left: 'CamA', right: 'CamB', differs: true }],
      differingRows: 1,
    },
    'zh-CN',
  );
  assert.ok(imgHtml.includes('ClearDiff 图片对比报告'));
  assert.ok(imgHtml.includes('99.42% (0.9942)'));
  assert.ok(imgHtml.includes('44.21 dB'));
  assert.ok(imgHtml.includes(tinyPngDataUrl));
  assert.ok(!imgHtml.includes('javascript:alert(1)'));
  assert.ok(!imgHtml.includes('<img onerror=alert(1)>'));
  assert.ok(imgHtml.includes('Camera &lt;Model&gt;'));
  assert.ok(!/github\.com|tauri|rust\+/i.test(imgHtml));
});

// ============================================================================
// Track 4 Tests: Folder DST/TZ Tolerance, Insights, Copy Structure & Sync HTML Report
// ============================================================================

test('Track 4A: Folder DST (±1h) & Timezone Offset timestamp tolerance', async () => {
  const baseMs = 1_767_000_000_000;
  // Exact ±1h DST shift
  assert.equal(
    folderMod.effectiveTimestampDiffMsWeb(baseMs + 3_600_000, baseMs, {
      timestampToleranceSecs: 2,
      ignoreDstOneHour: true,
    }),
    0,
  );
  assert.equal(
    folderMod.effectiveTimestampDiffMsWeb(baseMs - 3_600_000, baseMs, {
      timestampToleranceSecs: 2,
      ignoreDstOneHour: true,
    }),
    0,
  );
  // 2h shift is NOT equal even with DST enabled
  assert.notEqual(
    folderMod.effectiveTimestampDiffMsWeb(baseMs + 7_200_000, baseMs, {
      timestampToleranceSecs: 2,
      ignoreDstOneHour: true,
    }),
    0,
  );
  // Timezone offset (+8h added to left matches right 8h ahead)
  assert.equal(
    folderMod.effectiveTimestampDiffMsWeb(baseMs, baseMs + 8 * 3_600_000, {
      timestampToleranceSecs: 2,
      timezoneOffsetHours: 8,
    }),
    0,
  );

  // End-to-end compareFoldersWeb using demo:// virtual store with ±1h & +8h timestamps
  bridgeMod.ensureDemoSeeded();
  const payload = new TextEncoder().encode('same-content-bytes');
  bridgeMod.DEMO_FILES.set('demo://v111-dst-l/report.txt', payload);
  bridgeMod.DEMO_FILES.set('demo://v111-dst-r/report.txt', payload);
  bridgeMod.DEMO_MTIMES.set('demo://v111-dst-l/report.txt', baseMs + 3_600_000);
  bridgeMod.DEMO_MTIMES.set('demo://v111-dst-r/report.txt', baseMs);

  const cmpOpts = {
    criteria: 'timestampSize',
    timestampToleranceSecs: 2,
    includeMasks: [],
    excludeMasks: [],
    ignoreEmptyDirs: false,
    followSymlinks: false,
    textRules: {
      ignoreCase: false,
      whitespace: 'exact',
      ignoreBlankLines: false,
      ignoreLineEndings: true,
      ignoreComments: false,
      unimportantRegexes: [],
      algorithm: 'myers',
      computeInline: false,
    },
  };

  const withoutDst = await folderMod.compareFoldersWeb('demo://v111-dst-l', 'demo://v111-dst-r', {
    ...cmpOpts,
    ignoreDstOneHour: false,
  });
  assert.equal(withoutDst.entries[0].status, 'leftNewer');

  const withDst = await folderMod.compareFoldersWeb('demo://v111-dst-l', 'demo://v111-dst-r', {
    ...cmpOpts,
    ignoreDstOneHour: true,
  });
  assert.equal(withDst.entries[0].status, 'same');
});

test('Track 4B: analyzeFolderInsightsWeb groups duplicates (sha256 + bytes), largest files, extensions & dirs', () => {
  const dupBytes = new TextEncoder().encode('DUPLICATE_BINARY_PAYLOAD_DATA_1234567890');
  const uniqueBytes = new TextEncoder().encode('UNIQUE_FILE_CONTENT_1234567890_EXTRA_LONG_BYTES');

  const report = folderMod.analyzeFolderInsightsWeb(
    [
      { relPath: 'assets/logo.png', size: dupBytes.length, bytes: dupBytes, modifiedMs: 1000 },
      { relPath: 'assets/copy/logo-bak.png', size: dupBytes.length, bytes: dupBytes, modifiedMs: 2000 },
      { relPath: 'docs/manual.pdf', size: uniqueBytes.length, bytes: uniqueBytes, modifiedMs: 3000 },
      { relPath: 'README', size: 10, content: '0123456789' },
    ],
    [
      { relPath: 'backup/logo.png', size: dupBytes.length, bytes: dupBytes, modifiedMs: 4000 },
      { relPath: 'big/archive.bin', size: 5000, sha256: 'deadbeef' },
    ],
  );

  assert.equal(report.totalFiles, 6);
  assert.equal(report.duplicateGroups.length, 1);
  assert.equal(report.duplicateGroups[0].entries.length, 3);
  assert.equal(report.duplicateGroups[0].wastedBytes, dupBytes.length * 2);
  assert.equal(report.totalDuplicateFiles, 2);
  assert.equal(report.totalWastedBytes, dupBytes.length * 2);

  assert.equal(report.largestFiles[0].relPath, 'big/archive.bin');
  assert.equal(report.largestFiles[0].sizeBytes, 5000);

  const extMap = new Map(report.extensionBreakdown.map((e) => [e.extension, e]));
  assert.equal(extMap.get('.png')?.fileCount, 3);
  assert.equal(extMap.get('(no ext)')?.fileCount, 1);

  assert.ok(report.largestDirs.some((d) => d.side === 'right' && d.relPath === 'big' && d.totalBytes === 5000));
  assert.ok(report.largestDirs.some((d) => d.side === 'left' && d.relPath === 'assets' && d.fileCount === 2));
});

test('Track 4C: copyFolderStructureOnlyWeb & exportSyncPlanHtmlWeb (dry-run, execution, verification, XSS safety)', async () => {
  bridgeMod.ensureDemoSeeded();
  bridgeMod.DEMO_FILES.set('demo://v111-struct-src/a/b/c/file.txt', new TextEncoder().encode('hello'));
  bridgeMod.DEMO_FILES.set('demo://v111-struct-src/x/other.txt', new TextEncoder().encode('world'));

  const res = await folderMod.copyFolderStructureOnlyWeb(
    'demo://v111-struct-src',
    'demo://v111-struct-dst',
    2,
  );
  // maxDepth=2 -> creates 'a', 'a/b', 'x' (NOT 'a/b/c') and zero source files!
  assert.equal(res.createdDirs, 3);
  assert.equal(res.existingDirs, 0);
  assert.equal(bridgeMod.DEMO_FILES.has('demo://v111-struct-dst/a/b/.keep'), true);
  assert.equal(bridgeMod.DEMO_FILES.has('demo://v111-struct-dst/a/b/c/.keep'), false);
  assert.equal(bridgeMod.DEMO_FILES.has('demo://v111-struct-dst/x/other.txt'), false);

  // Re-running reports existing dirs cleanly
  const res2 = await folderMod.copyFolderStructureOnlyWeb(
    'demo://v111-struct-src',
    'demo://v111-struct-dst',
    2,
  );
  assert.equal(res2.createdDirs, 0);
  assert.equal(res2.existingDirs, 3);

  // Target inside source is rejected
  await assert.rejects(() =>
    folderMod.copyFolderStructureOnlyWeb('demo://v111-struct-src', 'demo://v111-struct-src/sub'),
  );

  // Sync Plan HTML report (dry-run + executed with verification + XSS guard)
  const plan = {
    preset: 'mirrorLeftToRight',
    leftRoot: '/data/<b>left</b>',
    rightRoot: '/data/right',
    items: [
      {
        relPath: 'sub/<script>x</script>.txt',
        isDir: false,
        action: 'copyLeftToRight',
        enabled: true,
        size: 2048,
        reason: 'Mirror to right',
      },
      {
        relPath: 'stale.tmp',
        isDir: false,
        action: 'deleteRight',
        enabled: true,
        size: 512,
        reason: 'Mirror: delete right',
      },
    ],
    copyToRightCount: 1,
    copyToLeftCount: 0,
    deleteLeftCount: 0,
    deleteRightCount: 1,
    conflictCount: 0,
    totalTransferBytes: 2048,
  };

  const dryHtml = folderMod.exportSyncPlanHtmlWeb(plan, null, 'en');
  assert.ok(dryHtml.includes('ClearDiff Folder Sync Report'));
  assert.ok(dryHtml.includes('Preview Plan (Dry Run)'));
  assert.ok(!dryHtml.includes('<script>x</script>'));
  assert.ok(dryHtml.includes('&lt;script&gt;x&lt;/script&gt;.txt'));

  const execHtml = folderMod.exportSyncPlanHtmlWeb(
    plan,
    {
      copiedFiles: 1,
      deletedItems: 1,
      skippedItems: 0,
      bytesTransferred: 2048,
      verifiedFiles: 1,
      verificationFailures: 0,
      errors: ['Err <unsafe>'],
    },
    'zh-CN',
  );
  assert.ok(execHtml.includes('ClearDiff 文件夹同步报告'));
  assert.ok(execHtml.includes('同步执行报告'));
  assert.ok(execHtml.includes('校验通过文件'));
  assert.ok(execHtml.includes('Err &lt;unsafe&gt;'));
  assert.ok(!/github\.com|tauri|rust\+/i.test(execHtml));
});
