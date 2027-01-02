import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import zlib from 'node:zlib';
import { fileURLToPath } from 'node:url';
import esbuild from 'esbuild';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const UI_ROOT = path.resolve(__dirname, '..');

async function loadBundle() {
  const built = esbuild.buildSync({
    stdin: {
      contents: `
        export * as crossMod from './src/api/webEngine/crossFormatWeb.ts';
        export * as textMod from './src/api/webEngine/textDiffAlgo.ts';
        export * as folderMod from './src/api/webEngine/folderEngine.ts';
        export * as parquetMod from './src/api/webEngine/parquetWeb.ts';
        export * as tableMod from './src/api/webEngine/tableExport.ts';
        export * as hexProMod from './src/api/webEngine/hexProWeb.ts';
        export * as mediaMod from './src/api/webEngine/mediaHex.ts';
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
      __APP_VERSION__: '"1.13.0-test"',
    },
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

const { crossMod, textMod, folderMod, parquetMod, tableMod, hexProMod, mediaMod, bridgeMod } =
  await loadBundle();

// ============================================================================
// Synthetic Apache Parquet Binary Builder (Thrift TCompactProtocol)
// ============================================================================

class CompactWriter {
  constructor() {
    this.buf = [];
  }
  writeU8(b) {
    this.buf.push(b & 0xff);
  }
  writeBytes(arr) {
    for (let i = 0; i < arr.length; i++) this.buf.push(arr[i] & 0xff);
  }
  writeVarint(valBig) {
    let v = BigInt(valBig);
    while (v >= 0x80n) {
      this.buf.push(Number((v & 0x7fn) | 0x80n));
      v >>= 7n;
    }
    this.buf.push(Number(v & 0x7fn));
  }
  writeZigzag32(n) {
    const v = BigInt(n);
    const zz = (v << 1n) ^ (v >> 31n);
    this.writeVarint(zz & 0xffffffffn);
  }
  writeZigzag64(n) {
    const v = BigInt(n);
    const zz = (v << 1n) ^ (v >> 63n);
    this.writeVarint(zz & 0xffffffffffffffffn);
  }
  writeFieldHeader(state, fieldId, typeId) {
    const delta = fieldId - state.last;
    if (delta > 0 && delta <= 15) {
      this.writeU8((delta << 4) | (typeId & 0x0f));
    } else {
      this.writeU8(typeId & 0x0f);
      this.writeZigzag32(fieldId);
    }
    state.last = fieldId;
  }
  writeI32Field(state, fieldId, val) {
    this.writeFieldHeader(state, fieldId, 5);
    this.writeZigzag32(val);
  }
  writeI64Field(state, fieldId, val) {
    this.writeFieldHeader(state, fieldId, 6);
    this.writeZigzag64(val);
  }
  writeString(str) {
    const bytes = Buffer.from(str, 'utf8');
    this.writeVarint(bytes.length);
    this.writeBytes(bytes);
  }
  writeStringField(state, fieldId, str) {
    this.writeFieldHeader(state, fieldId, 8);
    this.writeString(str);
  }
  writeBoolField(state, fieldId, val) {
    this.writeFieldHeader(state, fieldId, val ? 1 : 2);
  }
  writeListHeader(elemType, len) {
    if (len < 15) {
      this.writeU8((len << 4) | (elemType & 0x0f));
    } else {
      this.writeU8(0xf0 | (elemType & 0x0f));
      this.writeVarint(len);
    }
  }
  writeStructEnd() {
    this.writeU8(0);
  }
  toUint8Array() {
    return new Uint8Array(this.buf);
  }
}

function encodeRleSingleValues(bitWidth, values) {
  // Encode each value as a 1-element RLE run (simple & spec-compliant)
  const out = [];
  const byteWidth = Math.ceil(bitWidth / 8);
  let i = 0;
  while (i < values.length) {
    let j = i + 1;
    while (j < values.length && values[j] === values[i]) j++;
    const runLen = j - i;
    // RLE header: (runLen << 1) | 0
    let hdr = runLen << 1;
    while (hdr >= 0x80) {
      out.push((hdr & 0x7f) | 0x80);
      hdr >>>= 7;
    }
    out.push(hdr & 0x7f);
    for (let b = 0; b < byteWidth; b++) {
      out.push((values[i] >>> (b * 8)) & 0xff);
    }
    i = j;
  }
  return new Uint8Array(out);
}

function encodeV1DefLevels(defLevels) {
  const rle = encodeRleSingleValues(1, defLevels);
  const out = new Uint8Array(4 + rle.length);
  new DataView(out.buffer).setUint32(0, rle.length, true);
  out.set(rle, 4);
  return out;
}

function encodePlainByteArray(strings) {
  const parts = [];
  for (const s of strings) {
    const b = Buffer.from(s, 'utf8');
    const lenBuf = Buffer.alloc(4);
    lenBuf.writeUInt32LE(b.length, 0);
    parts.push(lenBuf, b);
  }
  return new Uint8Array(Buffer.concat(parts));
}

function encodeSnappyRawUncompressed(raw) {
  // Valid Snappy block using pure literal chunks
  const out = [];
  let len = raw.length;
  while (len >= 0x80) {
    out.push((len & 0x7f) | 0x80);
    len >>>= 7;
  }
  out.push(len & 0x7f);
  if (raw.length > 0) {
    const n = raw.length;
    if (n <= 60) {
      out.push((n - 1) << 2);
    } else if (n <= 256) {
      out.push(60 << 2, (n - 1) & 0xff);
    } else {
      out.push(61 << 2, (n - 1) & 0xff, ((n - 1) >>> 8) & 0xff);
    }
    for (let i = 0; i < raw.length; i++) out.push(raw[i]);
  }
  return new Uint8Array(out);
}

function compressParquetPage(raw, codecId) {
  if (codecId === 0) return raw; // UNCOMPRESSED
  if (codecId === 2) return new Uint8Array(zlib.gzipSync(Buffer.from(raw))); // GZIP
  if (codecId === 1) return encodeSnappyRawUncompressed(raw); // SNAPPY
  throw new Error(`Unexpected test codec ${codecId}`);
}

function buildSyntheticParquet({ columns, numRows, createdBy = 'cleardiff-test', version = 2 }) {
  const chunks = [Buffer.from('PAR1', 'ascii')];
  let offset = 4;
  const chunkMetaList = [];

  for (const col of columns) {
    const codecId = col.codec ?? 0; // 0=UNCOMPRESSED, 1=SNAPPY, 2=GZIP
    let dictOffset = null;
    let totalCompressed = 0;

    if (col.dictionaryRaw) {
      dictOffset = offset;
      const compDict = compressParquetPage(col.dictionaryRaw, codecId);
      const pw = new CompactWriter();
      const ps = { last: 0 };
      pw.writeI32Field(ps, 1, 2); // DICTIONARY_PAGE
      pw.writeI32Field(ps, 2, col.dictionaryRaw.length);
      pw.writeI32Field(ps, 3, compDict.length);
      pw.writeFieldHeader(ps, 7, 12); // dictionary_page_header
      {
        const ds = { last: 0 };
        pw.writeI32Field(ds, 1, col.dictionaryCount);
        pw.writeI32Field(ds, 2, 0); // PLAIN
        pw.writeStructEnd();
      }
      pw.writeStructEnd();
      const hdrBytes = pw.toUint8Array();
      chunks.push(Buffer.from(hdrBytes), Buffer.from(compDict));
      offset += hdrBytes.length + compDict.length;
      totalCompressed += hdrBytes.length + compDict.length;
    }

    const dataOffset = offset;
    if (col.isV2) {
      const defBytes = col.defBytes ?? new Uint8Array(0);
      const compValues = compressParquetPage(col.valuesRaw, codecId);
      const payload = new Uint8Array(defBytes.length + compValues.length);
      payload.set(defBytes, 0);
      payload.set(compValues, defBytes.length);
      const uncompSize = defBytes.length + col.valuesRaw.length;
      const pw = new CompactWriter();
      const ps = { last: 0 };
      pw.writeI32Field(ps, 1, 3); // DATA_PAGE_V2
      pw.writeI32Field(ps, 2, uncompSize);
      pw.writeI32Field(ps, 3, payload.length);
      pw.writeFieldHeader(ps, 8, 12); // data_page_header_v2
      {
        const ds = { last: 0 };
        pw.writeI32Field(ds, 1, numRows);
        pw.writeI32Field(ds, 4, col.encoding ?? 0);
        pw.writeI32Field(ds, 5, defBytes.length);
        pw.writeI32Field(ds, 6, 0);
        pw.writeBoolField(ds, 7, codecId !== 0);
        pw.writeStructEnd();
      }
      pw.writeStructEnd();
      const hdrBytes = pw.toUint8Array();
      chunks.push(Buffer.from(hdrBytes), Buffer.from(payload));
      offset += hdrBytes.length + payload.length;
      totalCompressed += hdrBytes.length + payload.length;
    } else {
      const compPage = compressParquetPage(col.pageRaw, codecId);
      const pw = new CompactWriter();
      const ps = { last: 0 };
      pw.writeI32Field(ps, 1, 0); // DATA_PAGE
      pw.writeI32Field(ps, 2, col.pageRaw.length);
      pw.writeI32Field(ps, 3, compPage.length);
      pw.writeFieldHeader(ps, 5, 12); // data_page_header
      {
        const ds = { last: 0 };
        pw.writeI32Field(ds, 1, numRows);
        pw.writeI32Field(ds, 2, col.encoding ?? 0);
        pw.writeI32Field(ds, 3, 3); // RLE def levels
        pw.writeI32Field(ds, 4, 3); // RLE rep levels
        pw.writeStructEnd();
      }
      pw.writeStructEnd();
      const hdrBytes = pw.toUint8Array();
      chunks.push(Buffer.from(hdrBytes), Buffer.from(compPage));
      offset += hdrBytes.length + compPage.length;
      totalCompressed += hdrBytes.length + compPage.length;
    }

    chunkMetaList.push({
      col,
      codecId,
      dataOffset,
      dictOffset,
      totalCompressed,
    });
  }

  // Write FileMetaData footer
  const fw = new CompactWriter();
  const fs = { last: 0 };
  fw.writeI32Field(fs, 1, version);
  // field 2: schema list (root + leaf columns)
  fw.writeFieldHeader(fs, 2, 9);
  fw.writeListHeader(12, 1 + columns.length);
  {
    // Root schema element
    const rs = { last: 0 };
    fw.writeStringField(rs, 4, 'schema');
    fw.writeI32Field(rs, 5, columns.length);
    fw.writeStructEnd();
    for (const col of columns) {
      const cs = { last: 0 };
      fw.writeI32Field(cs, 1, col.physicalType);
      if (col.typeLength != null) fw.writeI32Field(cs, 2, col.typeLength);
      fw.writeI32Field(cs, 3, col.nullable ? 1 : 0); // 0=REQUIRED, 1=OPTIONAL
      fw.writeStringField(cs, 4, col.name);
      if (col.convertedType != null) fw.writeI32Field(cs, 6, col.convertedType);
      if (col.scale != null) fw.writeI32Field(cs, 7, col.scale);
      if (col.precision != null) fw.writeI32Field(cs, 8, col.precision);
      fw.writeStructEnd();
    }
  }
  fw.writeI64Field(fs, 3, numRows);
  // field 4: row_groups list (1 row group)
  fw.writeFieldHeader(fs, 4, 9);
  fw.writeListHeader(12, 1);
  {
    const rgs = { last: 0 };
    fw.writeFieldHeader(rgs, 1, 9);
    fw.writeListHeader(12, chunkMetaList.length);
    for (const cm of chunkMetaList) {
      const ccs = { last: 0 };
      fw.writeFieldHeader(ccs, 3, 12); // meta_data
      {
        const ms = { last: 0 };
        fw.writeI32Field(ms, 1, cm.col.physicalType);
        fw.writeFieldHeader(ms, 3, 9); // path_in_schema
        fw.writeListHeader(8, 1);
        fw.writeString(cm.col.name);
        fw.writeI32Field(ms, 4, cm.codecId);
        fw.writeI64Field(ms, 5, numRows);
        fw.writeI64Field(ms, 7, cm.totalCompressed);
        fw.writeI64Field(ms, 9, cm.dataOffset);
        if (cm.dictOffset !== null) fw.writeI64Field(ms, 11, cm.dictOffset);
        fw.writeStructEnd();
      }
      fw.writeStructEnd();
    }
    fw.writeI64Field(rgs, 3, numRows);
    fw.writeStructEnd();
  }
  if (createdBy) fw.writeStringField(fs, 6, createdBy);
  fw.writeStructEnd();

  const footerBytes = fw.toUint8Array();
  const footerLenBuf = Buffer.alloc(4);
  footerLenBuf.writeUInt32LE(footerBytes.length, 0);
  chunks.push(Buffer.from(footerBytes), footerLenBuf, Buffer.from('PAR1', 'ascii'));
  return new Uint8Array(Buffer.concat(chunks));
}

// ============================================================================
// 1. Cross-Format Structured Config Compare (JSON / YAML / TOML / INI)
// ============================================================================

test('1A. Cross-format YAML <-> JSON compare is key-order invariant and canonicalized', () => {
  const yaml = `
# Service configuration
server:
  port: 8080
  host: "localhost"
  tags: [prod, eu-west]
features:
  - name: auth
    enabled: true
  - name: metrics
    enabled: false
meta: { owner: ops, tier: 1 }
optional: null
`;
  const json = `{
  // JSONC comment allowed
  "optional": null,
  "meta": { "tier": 1, "owner": "ops", },
  "features": [
    { "enabled": true, "name": "auth" },
    { "enabled": false, "name": "metrics" }
  ],
  "server": {
    "host": "localhost",
    "tags": ["prod", "eu-west"],
    "port": 8080
  }
}`;

  const res = crossMod.compareCrossFormatConfigsWeb(
    yaml,
    json,
    null,
    null,
    'service.yaml',
    'service.json',
  );
  assert.equal(res.leftFormat, 'yaml');
  assert.equal(res.rightFormat, 'json');
  assert.equal(res.canonicalLeft, res.canonicalRight);
  assert.equal(res.addedCount, 0);
  assert.equal(res.removedCount, 0);
  assert.equal(res.modifiedCount, 0);
  assert.equal(res.typeChangedCount, 0);
  assert.ok(res.equalCount > 0);
  assert.equal(res.textDiff.stats.changedLines, 0);

  // Also verify re-export from textDiffAlgo.ts
  const res2 = textMod.compareCrossFormatConfigsWeb(yaml, json);
  assert.equal(res2.canonicalLeft, res.canonicalLeft);
});

test('1B. Cross-format TOML <-> INI detects added, removed, modified, and typeChanged paths', () => {
  const toml = `
[database]
host = "db.internal"
port = 5432
pool_size = 16
ssl = true
tags = ["primary", "ro"]

[[workers]]
name = "alpha"
threads = 4
`;
  const ini = `
; Production INI override
[database]
host = db.internal
port = "5432"
pool_size = 32 ; doubled
ssl = true
timeout = 30
color = #ff0000
`;
  const res = crossMod.compareCrossFormatConfigsWeb(
    toml,
    ini,
    'auto',
    'auto',
    'app.toml',
    'app.ini',
  );
  assert.equal(res.leftFormat, 'toml');
  assert.equal(res.rightFormat, 'ini');

  const byPath = new Map(res.entries.map((e) => [e.path, e]));
  assert.equal(byPath.get('database.host')?.kind, 'equal');
  assert.equal(byPath.get('database.port')?.kind, 'typeChanged');
  assert.equal(byPath.get('database.port')?.leftType, 'number');
  assert.equal(byPath.get('database.port')?.rightType, 'string');
  assert.equal(byPath.get('database.pool_size')?.kind, 'modified');
  assert.equal(byPath.get('database.timeout')?.kind, 'added');
  assert.equal(byPath.get('database.color')?.rightValue, '"#ff0000"');
  assert.equal(byPath.get('database.tags')?.kind, 'removed');
  assert.equal(byPath.get('workers')?.kind, 'removed');
  assert.equal(res.typeChangedCount, 1);
  assert.equal(res.modifiedCount, 1);
  assert.equal(res.addedCount, 2);
  assert.equal(res.removedCount, 2);
});

// ============================================================================
// 2. 3-Way Text Merge Regex Auto-Resolve Rules
// ============================================================================

test('1C. mergeThreeWayWeb applies regexAutoResolveRules to conflicts with priority & flags', () => {
  const base = [
    'version = "1.0.0"',
    'updated_at = "2026-01-01"',
    'secret = "base-secret"',
    'note = "unchanged"',
  ].join('\n');
  const left = [
    'version = "1.1.0"',
    'updated_at = "2026-02-01"',
    'secret = "left-secret"',
    'note = "unchanged"',
  ].join('\n');
  const right = [
    'version = "1.2.0"',
    'updated_at = "2026-03-01"',
    'secret = "right-secret"',
    'note = "unchanged"',
  ].join('\n');

  // Separate conflicts by equal lines so each rule matches its own hunk cleanly
  const sepBase = ['version = "1.0.0"', 'sep1', 'UPDATED_AT = "2026-01-01"', 'sep2', 'secret = "base"', 'sep3', 'real = "base"'].join('\n');
  const sepLeft = ['version = "1.1.0"', 'sep1', 'UPDATED_AT = "2026-02-01"', 'sep2', 'secret = "left"', 'sep3', 'real = "left"'].join('\n');
  const sepRight = ['version = "1.2.0"', 'sep1', 'UPDATED_AT = "2026-03-01"', 'sep2', 'secret = "right"', 'sep3', 'real = "right"'].join('\n');

  const merged = textMod.mergeThreeWayWeb(sepLeft, sepBase, sepRight, {
    regexAutoResolveRules: [
      { pattern: '[invalid(', prefer: 'left' }, // gracefully skipped
      { pattern: '^version\\s*=', prefer: 'right' },
      { pattern: 'updated_at', prefer: 'left', caseInsensitive: true },
      { pattern: '^secret\\s*=', prefer: 'base' },
    ],
  });

  assert.equal(merged.conflictCount, 1);
  assert.equal(merged.autoMergedCount, 3);

  const regexResolved = merged.hunks.filter((h) => h.regexAutoResolved);
  assert.equal(regexResolved.length, 3);
  assert.equal(regexResolved[0].resolution, 'takeRight');
  assert.deepEqual(regexResolved[0].mergedLines, ['version = "1.2.0"']);
  assert.equal(regexResolved[1].resolution, 'takeLeft');
  assert.deepEqual(regexResolved[1].mergedLines, ['UPDATED_AT = "2026-02-01"']);
  assert.equal(regexResolved[2].resolution, 'takeBase');
  assert.deepEqual(regexResolved[2].mergedLines, ['secret = "base"']);

  // Also test with manualAnchors enabled
  const anchored = textMod.mergeThreeWayWeb(left, base, right, {
    manualAnchors: [{ baseLine: 4, leftLine: 4, rightLine: 4 }],
    regexAutoResolveRules: [{ pattern: 'version', prefer: 'left' }],
  });
  assert.equal(anchored.conflictCount, 0);
  assert.ok(anchored.hunks.some((h) => h.regexAutoResolved && h.resolution === 'takeLeft'));
});

// ============================================================================
// 3. Regex Capture-Group Replacement Helper
// ============================================================================

test('1D. replaceTextWithCapturesWeb expands $1/$2/$&/$$/${name}, literal mode, wholeWord & CRLF multiline', () => {
  const input = 'user: alice=100\r\nuser: bob=200\r\ncount: 300';
  const res = textMod.replaceTextWithCapturesWeb(
    input,
    '(?<who>[a-z]+)=(\\d+)',
    '$2:${who} (orig=$&, $$)',
    true,
    true,
    false,
    true,
  );
  assert.equal(res.replacementCount, 2);
  assert.equal(
    res.text,
    'user: 100:alice (orig=alice=100, $)\r\nuser: 200:bob (orig=bob=200, $)\r\ncount: 300',
  );
  assert.equal(res.previewSamples.length, 2);
  assert.equal(res.previewSamples[0][0], 1);
  assert.equal(res.previewSamples[0][1], 'user: alice=100');
  assert.equal(res.previewSamples[0][2], 'user: 100:alice (orig=alice=100, $)');
  assert.equal(res.previewSamples[1][0], 2);

  // Literal mode must NOT interpret $1 / $$
  const lit = textMod.replaceTextWithCapturesWeb('foo foo', 'foo', '$1$$bar', true, false, true, false);
  assert.equal(lit.replacementCount, 2);
  assert.equal(lit.text, '$1$$bar $1$$bar');

  // Whole word prevents partial match
  const ww = textMod.replaceTextWithCapturesWeb('cat scatter cat', 'cat', 'dog', true, false, true, false);
  assert.equal(ww.replacementCount, 2);
  assert.equal(ww.text, 'dog scatter dog');

  // CRLF multiline `$` anchor
  const crlf = textMod.replaceTextWithCapturesWeb('alpha\r\nbeta\r\n', 'alpha$', 'ALPHA', true, true, false, true);
  assert.equal(crlf.replacementCount, 1);
  assert.equal(crlf.text, 'ALPHA\r\nbeta\r\n');

  // Unsafe nested quantifier regex rejected cleanly
  assert.throws(
    () => textMod.replaceTextWithCapturesWeb('aaaaaaaaaaaa!', '(a+)+$', 'x', true, true, false, false),
    /Invalid search pattern/,
  );
});

// ============================================================================
// 4. .gitignore Matcher, Sync Conflict Policies & Folder Markdown/JSON Summary
// ============================================================================

test('2A. .gitignore matcher supports comments, escapes, negation, trailing /, anchored /, and ** globs', () => {
  const matcher = folderMod.createGitIgnoreMatcherWeb(`
# Comment line
*.log
!important.log
\\#notes.txt
\\!literal.txt
spaced\\ 
build/
/root_only.txt
docs/**/*.tmp
cache/[0-9]?.dat
`);
  folderMod.addGitIgnoreRulesWeb(matcher, 'packages/ui', '!debug.log\n*.snap');

  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'app.log', false), true);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'sub/app.log', false), true);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'important.log', false), false);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, '#notes.txt', false), true);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, '!literal.txt', false), true);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'spaced ', false), true);

  // Trailing slash: dir-only + ignores descendants
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'build', false), false);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'build', true), true);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'build/output.js', false), true);

  // Anchored rule
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'root_only.txt', false), true);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'nested/root_only.txt', false), false);

  // Double-star & char class
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'docs/a.tmp', false), true);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'docs/a/b/c.tmp', false), true);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'cache/4a.dat', false), true);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'cache/aa.dat', false), false);

  // Nested scope override
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'packages/ui/debug.log', false), false);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'packages/ui/view.snap', false), true);
  assert.equal(folderMod.isPathIgnoredByGitIgnoreWeb(matcher, 'other/view.snap', false), false);
});

test('2B. compareFoldersWeb honors respectGitignore on demo folders', async () => {
  const leftRoot = 'demo://v113_gi_left';
  const rightRoot = 'demo://v113_gi_right';
  const enc = (s) => new TextEncoder().encode(s);
  const files = [
    [`${leftRoot}/.gitignore`, '*.log\ndist/\n'],
    [`${leftRoot}/src/main.ts`, 'console.log(1);\n'],
    [`${leftRoot}/error.log`, 'ignored log\n'],
    [`${leftRoot}/dist/bundle.js`, 'compiled\n'],
    [`${rightRoot}/.gitignore`, '*.log\ndist/\n'],
    [`${rightRoot}/src/main.ts`, 'console.log(2);\n'],
    [`${rightRoot}/error.log`, 'different ignored log\n'],
    [`${rightRoot}/dist/bundle.js`, 'different compiled\n'],
  ];
  for (const [k, v] of files) {
    bridgeMod.DEMO_FILES.set(k, enc(v));
    bridgeMod.DEMO_MTIMES.set(k, 1_700_000_000_000);
  }
  try {
    const cmp = await folderMod.compareFoldersWeb(leftRoot, rightRoot, {
      criteria: 'binary',
      includeMasks: [],
      excludeMasks: [],
      ignoreEmptyDirs: false,
      timestampToleranceSecs: 2,
      respectGitignore: true,
    });
    const rels = cmp.entries.map((e) => e.relPath);
    assert.ok(rels.includes('src/main.ts'));
    assert.ok(!rels.includes('error.log'));
    assert.ok(!rels.includes('dist/bundle.js'));
    assert.ok(!rels.includes('dist'));
  } finally {
    for (const [k] of files) {
      bridgeMod.DEMO_FILES.delete(k);
      bridgeMod.DEMO_MTIMES.delete(k);
    }
  }
});

test('2C. buildConflictCopyNameWeb & executeFolderSyncWeb support renameBoth, keepNewer, keepLarger', async () => {
  assert.equal(folderMod.buildConflictCopyNameWeb('docs/spec.md', 'left'), 'docs/spec (conflict-left).md');
  assert.equal(folderMod.buildConflictCopyNameWeb('docs/spec.md', 'right'), 'docs/spec (conflict-right).md');
  assert.equal(folderMod.buildConflictCopyNameWeb('docs/spec.md', 'left', 2), 'docs/spec (conflict-left-2).md');
  assert.equal(folderMod.buildConflictCopyNameWeb('README', 'left'), 'README (conflict-left)');
  assert.equal(folderMod.buildConflictCopyNameWeb('.env', 'right'), '.env (conflict-right)');

  const enc = (s) => new TextEncoder().encode(s);
  const dec = (u) => new TextDecoder().decode(u);
  const L = 'demo://v113_sync_L';
  const R = 'demo://v113_sync_R';

  // 1) renameBoth with pre-existing conflict copy collision fallback
  bridgeMod.DEMO_FILES.set(`${L}/docs/spec.md`, enc('LEFT_V1'));
  bridgeMod.DEMO_MTIMES.set(`${L}/docs/spec.md`, 1_700_000_010_000);
  bridgeMod.DEMO_FILES.set(`${R}/docs/spec.md`, enc('RIGHT_V2_LONGER'));
  bridgeMod.DEMO_MTIMES.set(`${R}/docs/spec.md`, 1_700_000_020_000);
  bridgeMod.DEMO_FILES.set(`${R}/docs/spec (conflict-left).md`, enc('EXISTING_ARCHIVE'));
  bridgeMod.DEMO_MTIMES.set(`${R}/docs/spec (conflict-left).md`, 1_700_000_000_000);

  try {
    const conflictItem = {
      relPath: 'docs/spec.md',
      isDir: false,
      action: 'conflict',
      enabled: false,
      size: 15,
      reason: 'Both changed',
    };
    const rep = await folderMod.executeFolderSyncWeb(L, R, [conflictItem], {
      conflictPolicy: 'renameBoth',
    });
    assert.deepEqual(rep.errors, []);
    assert.equal(rep.copiedFiles, 2);
    assert.equal(rep.conflictCopiesCreated, 2);
    assert.equal(dec(bridgeMod.DEMO_FILES.get(`${R}/docs/spec (conflict-left).md`)), 'EXISTING_ARCHIVE');
    assert.equal(dec(bridgeMod.DEMO_FILES.get(`${R}/docs/spec (conflict-left-2).md`)), 'LEFT_V1');
    assert.equal(dec(bridgeMod.DEMO_FILES.get(`${L}/docs/spec (conflict-right).md`)), 'RIGHT_V2_LONGER');

    // 2) keepNewer (Right is newer -> copies Right to Left)
    const repNewer = await folderMod.executeFolderSyncWeb(L, R, [conflictItem], {
      conflictPolicy: 'keepNewer',
    });
    assert.equal(repNewer.copiedFiles, 1);
    assert.equal(dec(bridgeMod.DEMO_FILES.get(`${L}/docs/spec.md`)), 'RIGHT_V2_LONGER');

    // 3) keepLarger (make Left larger -> copies Left to Right)
    bridgeMod.DEMO_FILES.set(`${L}/docs/spec.md`, enc('LEFT_IS_MUCH_LARGER_CONTENT'));
    const repLarger = await folderMod.executeFolderSyncWeb(L, R, [conflictItem], {
      conflictPolicy: 'keepLarger',
    });
    assert.equal(repLarger.copiedFiles, 1);
    assert.equal(dec(bridgeMod.DEMO_FILES.get(`${R}/docs/spec.md`)), 'LEFT_IS_MUCH_LARGER_CONTENT');
  } finally {
    for (const k of Array.from(bridgeMod.DEMO_FILES.keys())) {
      if (k.startsWith(L) || k.startsWith(R)) {
        bridgeMod.DEMO_FILES.delete(k);
        bridgeMod.DEMO_MTIMES.delete(k);
      }
    }
  }
});

test('2D. exportFolderDiffMarkdownWeb & exportFolderDiffJsonSummaryWeb escape pipes, enforce cap & filter changed', () => {
  const compare = {
    leftRoot: '/workspace/left',
    rightRoot: '/workspace/right',
    leftIsArchive: false,
    rightIsArchive: false,
    entries: [
      {
        relPath: 'sub',
        name: 'sub',
        parentRel: '',
        depth: 0,
        isDir: true,
        isArchive: false,
        status: 'diff',
        left: { fullPath: '/left/sub', size: 0, modifiedMs: 0, isDir: true, isArchiveEntry: false },
        right: { fullPath: '/right/sub', size: 0, modifiedMs: 0, isDir: true, isArchiveEntry: false },
        detail: null,
        pairedRelPath: null,
        contentDiff: true,
        diffChildCount: 1,
      },
      {
        relPath: 'same.txt',
        name: 'same.txt',
        parentRel: '',
        depth: 0,
        isDir: false,
        isArchive: false,
        status: 'same',
        left: { fullPath: '/left/same.txt', size: 10, modifiedMs: 1000, isDir: false, isArchiveEntry: false },
        right: { fullPath: '/right/same.txt', size: 10, modifiedMs: 1000, isDir: false, isArchiveEntry: false },
        detail: null,
        pairedRelPath: null,
        contentDiff: false,
        diffChildCount: 0,
      },
      {
        relPath: 'sub/a|b.txt',
        name: 'a|b.txt',
        parentRel: 'sub',
        depth: 1,
        isDir: false,
        isArchive: false,
        status: 'diff',
        left: { fullPath: '/left/sub/a|b.txt', size: 120, modifiedMs: 1000, isDir: false, isArchiveEntry: false },
        right: { fullPath: '/right/sub/a|b.txt', size: 140, modifiedMs: 2000, isDir: false, isArchiveEntry: false },
        detail: 'line1 | line2\nnext',
        pairedRelPath: null,
        contentDiff: true,
        diffChildCount: 0,
      },
      {
        relPath: 'left_only.txt',
        name: 'left_only.txt',
        parentRel: '',
        depth: 0,
        isDir: false,
        isArchive: false,
        status: 'leftOrphan',
        left: { fullPath: '/left/left_only.txt', size: 64, modifiedMs: 1000, isDir: false, isArchiveEntry: false },
        right: null,
        detail: null,
        pairedRelPath: null,
        contentDiff: false,
        diffChildCount: 0,
      },
    ],
    stats: {
      totalItems: 3,
      sameFiles: 1,
      diffFiles: 1,
      contentDiffFiles: 1,
      leftNewerFiles: 0,
      rightNewerFiles: 0,
      leftOrphanFiles: 1,
      rightOrphanFiles: 0,
      renamedFiles: 0,
      totalLeftBytes: 194,
      totalRightBytes: 150,
      elapsedMs: 12,
    },
  };

  const md = folderMod.exportFolderDiffMarkdownWeb(compare, 0);
  assert.ok(md.includes('# Folder Diff Summary'));
  assert.ok(md.includes('| sub/a\\|b.txt | file | Diff | 120 B | 140 B | line1 \\| line2 next |'));
  assert.ok(md.includes('| left_only.txt | file | Left Only | 64 B | - |  |'));
  assert.ok(!md.includes('omitted'));

  const mdCapped = folderMod.exportFolderDiffMarkdownWeb(compare, 2);
  assert.ok(mdCapped.includes('Showing 2 of 4 entries (2 omitted; cap: 2)'));
  assert.ok(!mdCapped.includes('left_only.txt'));

  const jsonStr = folderMod.exportFolderDiffJsonSummaryWeb(compare);
  const parsed = JSON.parse(jsonStr);
  assert.equal(parsed.counts.changedFiles, 2);
  assert.deepEqual(
    parsed.changedEntries.map((e) => e.relPath),
    ['sub/a|b.txt', 'left_only.txt'],
  );
  assert.equal(parsed.changedEntries[0].leftSize, 120);
  assert.equal(parsed.changedEntries[0].rightSize, 140);
});

// ============================================================================
// 5. Pure-TS Apache Parquet Reader (UNCOMPRESSED / GZIP / SNAPPY / DICT / NULL / V2)
// ============================================================================

test('3A. Pure-TS Parquet reader decodes UNCOMPRESSED, GZIP, SNAPPY, PLAIN, RLE_DICTIONARY, NULLs & all core types', async () => {
  // 3 rows across 6 columns:
  // 1. flag: BOOLEAN (PLAIN, UNCOMPRESSED, required): [true, false, true]
  // 2. id: INT32 (PLAIN, UNCOMPRESSED, nullable): [10, NULL, 30]
  // 3. ts: INT64 (PLAIN, GZIP, required, TIMESTAMP_MILLIS): [0, 86400000, 1704067200000]
  // 4. score_f: FLOAT (PLAIN, SNAPPY, required): [1.5, -2.25, 0]
  // 5. ratio_d: DOUBLE (PLAIN, UNCOMPRESSED, required): [3.125, 42, -0.5]
  // 6. city: BYTE_ARRAY (RLE_DICTIONARY, GZIP, DATA_PAGE_V2, nullable, UTF8): ['Shanghai', NULL, 'Shenzhen']

  const boolRaw = new Uint8Array([0b00000101]); // true, false, true

  const int32Defs = encodeV1DefLevels([1, 0, 1]);
  const int32Vals = Buffer.alloc(8);
  int32Vals.writeInt32LE(10, 0);
  int32Vals.writeInt32LE(30, 4);
  const int32Page = new Uint8Array(Buffer.concat([Buffer.from(int32Defs), int32Vals]));

  const int64Vals = Buffer.alloc(24);
  int64Vals.writeBigInt64LE(0n, 0);
  int64Vals.writeBigInt64LE(86_400_000n, 8);
  int64Vals.writeBigInt64LE(1_704_067_200_000n, 16);

  const floatVals = Buffer.alloc(12);
  floatVals.writeFloatLE(1.5, 0);
  floatVals.writeFloatLE(-2.25, 4);
  floatVals.writeFloatLE(0, 8);

  const doubleVals = Buffer.alloc(24);
  doubleVals.writeDoubleLE(3.125, 0);
  doubleVals.writeDoubleLE(42, 8);
  doubleVals.writeDoubleLE(-0.5, 16);

  const cityDictRaw = encodePlainByteArray(['Shanghai', 'Shenzhen']);
  const cityDefBytes = encodeRleSingleValues(1, [1, 0, 1]);
  const cityIdxRle = encodeRleSingleValues(1, [0, 1]);
  const cityValBytes = new Uint8Array(1 + cityIdxRle.length);
  cityValBytes[0] = 1; // bit_width = 1
  cityValBytes.set(cityIdxRle, 1);

  const parquetBytes = buildSyntheticParquet({
    numRows: 3,
    columns: [
      { name: 'flag', physicalType: 0, nullable: false, codec: 0, encoding: 0, pageRaw: boolRaw },
      { name: 'id', physicalType: 1, nullable: true, codec: 0, encoding: 0, pageRaw: int32Page },
      {
        name: 'ts',
        physicalType: 2,
        nullable: false,
        codec: 2, // GZIP
        encoding: 0,
        convertedType: 9, // TIMESTAMP_MILLIS
        pageRaw: new Uint8Array(int64Vals),
      },
      {
        name: 'score_f',
        physicalType: 4,
        nullable: false,
        codec: 1, // SNAPPY
        encoding: 0,
        pageRaw: new Uint8Array(floatVals),
      },
      {
        name: 'ratio_d',
        physicalType: 5,
        nullable: false,
        codec: 0,
        encoding: 0,
        pageRaw: new Uint8Array(doubleVals),
      },
      {
        name: 'city',
        physicalType: 6,
        nullable: true,
        codec: 2, // GZIP
        encoding: 8, // RLE_DICTIONARY
        convertedType: 0, // UTF8
        isV2: true,
        dictionaryRaw: cityDictRaw,
        dictionaryCount: 2,
        defBytes: cityDefBytes,
        valuesRaw: cityValBytes,
      },
    ],
  });

  assert.equal(parquetMod.isParquetBytesWeb(parquetBytes), true);
  assert.equal(tableMod.isParquetBytesWeb(parquetBytes), true);
  assert.equal(parquetMod.isParquetBytesWeb(new Uint8Array([1, 2, 3, 4])), false);

  const meta = parquetMod.inspectParquetMetadataWeb(parquetBytes);
  assert.equal(meta.numRows, 3);
  assert.equal(meta.numRowGroups, 1);
  assert.equal(meta.createdBy, 'cleardiff-test');
  assert.equal(meta.columns.length, 6);
  assert.equal(meta.columns[2].logicalType, 'TIMESTAMP_MILLIS');
  assert.equal(meta.columns[5].nullable, true);

  const loaded = await tableMod.loadParquetTableFromBytesWeb(parquetBytes);
  assert.deepEqual(loaded.headers, ['flag', 'id', 'ts', 'score_f', 'ratio_d', 'city']);
  assert.equal(loaded.rows.length, 3);
  assert.deepEqual(loaded.rows[0], ['true', '10', '1970-01-01 00:00:00', '1.5', '3.125', 'Shanghai']);
  assert.deepEqual(loaded.rows[1], ['false', '', '1970-01-02 00:00:00', '-2.25', '42', '']);
  assert.deepEqual(loaded.rows[2], ['true', '30', '2024-01-01 00:00:00', '0', '-0.5', 'Shenzhen']);

  // Also verify integration inside compareTableFilesWeb!
  const pL = 'demo://v113_tbl_left.parquet';
  const pR = 'demo://v113_tbl_right.parquet';
  bridgeMod.DEMO_FILES.set(pL, parquetBytes);
  bridgeMod.DEMO_FILES.set(pR, parquetBytes);
  try {
    const cmp = await tableMod.compareTableFilesWeb(pL, pR, {
      delimiter: null,
      hasHeader: true,
      keyColumns: [],
      ignoreCase: false,
      ignoreWhitespace: false,
    });
    assert.deepEqual(cmp.headers, ['flag', 'id', 'ts', 'score_f', 'ratio_d', 'city']);
    assert.equal(cmp.stats.sameRows, 3);
    assert.equal(cmp.stats.diffRows, 0);
  } finally {
    bridgeMod.DEMO_FILES.delete(pL);
    bridgeMod.DEMO_FILES.delete(pR);
  }
});

// ============================================================================
// 6. Hex Wildcard Search, Thompson NFA Regex, Extended Data Inspector & Snippets
// ============================================================================

test('4A. Wildcard hex pattern parser & matcher supports ??, 4?, ?F, AB and 0x prefixes', () => {
  const parsed = hexProMod.parseWildcardHexPatternWeb('0x48, 8B ?? 4? ?F');
  assert.deepEqual(parsed, [
    [0x48, 0xff],
    [0x8b, 0xff],
    [0x00, 0x00],
    [0x40, 0xf0],
    [0x0f, 0x0f],
  ]);

  const hay = new Uint8Array([
    0x00, 0x48, 0x8b, 0xaa, 0x4c, 0x2f, 0x99, 0x48, 0x8b, 0x11, 0x40, 0xff, 0x48, 0x8b, 0x22, 0x50,
    0x0f,
  ]);
  const res = mediaMod.findHexWildcardPatternWeb(hay, '48 8B ?? 4? ?F', 0, 10);
  assert.equal(res.totalMatches, 2);
  assert.equal(res.truncated, false);
  assert.equal(res.matches[0].offset, 1);
  assert.equal(res.matches[0].matchedHex, '48 8B AA 4C 2F');
  assert.equal(res.matches[1].offset, 7);
  assert.equal(res.matches[1].matchedHex, '48 8B 11 40 FF');

  // Verify maxMatches truncation
  const capped = hexProMod.findHexWildcardPatternWeb(hay, '48 8B ?? 4? ?F', 0, 1);
  assert.equal(capped.totalMatches, 1);
  assert.equal(capped.truncated, true);

  assert.throws(() => hexProMod.parseWildcardHexPatternWeb('4G'), /Invalid wildcard/);
  assert.throws(() => hexProMod.parseWildcardHexPatternWeb('4'), /Invalid wildcard/);
});

test('4B. Thompson NFA ASCII regex search supports anchors, classes, \\xHH & resists ReDoS', () => {
  const payload = Buffer.from('\x00HEADER_v12\x00token=abc-99\x00TOKEN=XYZ-01\nEND\x00', 'binary');
  const res = mediaMod.findHexRegexAsciiWeb(payload, 'token=[a-z]+-\\d{2}', false, 0, 10);
  assert.equal(res.totalMatches, 2);
  assert.equal(res.matches[0].previewAscii, 'token=abc-99');
  assert.equal(res.matches[1].previewAscii, 'TOKEN=XYZ-01');

  const hexEsc = hexProMod.findHexRegexAsciiWeb(payload, '\\x00HEADER_v\\d+', true, 0, 10);
  assert.equal(hexEsc.totalMatches, 1);
  assert.equal(hexEsc.matches[0].offset, 0);
  assert.equal(hexEsc.matches[0].previewAscii, '.HEADER_v12');

  // Classic catastrophic backtracking input completes in linear time (< 50ms)
  const evil = Buffer.from(`${'a'.repeat(80)}!`, 'ascii');
  const t0 = performance.now();
  const redos = hexProMod.findHexRegexAsciiWeb(evil, '(a+)+b', true, 0, 10);
  const elapsed = performance.now() - t0;
  assert.equal(redos.totalMatches, 0);
  assert.ok(elapsed < 250, `Expected linear-time Thompson NFA, took ${elapsed.toFixed(1)}ms`);
});

test('4C. Extended Data Inspector decodes f16, Unix UTC, FILETIME UTC, RGB565/RGBA8888, IPv4/IPv6, GUID/UUID, LEB128 & bitfield', () => {
  // 1. Float16: 0x3C00 = 1.0, 0x3E00 = 1.5, subnormal 0x0001 = 2^-24, +Inf = 0x7C00, NaN = 0x7E00
  const f16One = mediaMod.inspectHexExtendedTypesWeb(new Uint8Array([0x00, 0x3c]), true);
  assert.equal(f16One.float16, 1.0);
  assert.deepEqual(f16One.bitfield, [false, false, false, false, false, false, false, false]);

  const f16Sub = hexProMod.inspectHexExtendedTypesWeb(new Uint8Array([0x00, 0x01]), false);
  assert.equal(f16Sub.float16, Math.fround(2 ** -24));

  const f16Inf = hexProMod.inspectHexExtendedTypesWeb(new Uint8Array([0x00, 0x7c]), true);
  assert.equal(f16Inf.float16, Infinity);

  const f16Nan = hexProMod.inspectHexExtendedTypesWeb(new Uint8Array([0x00, 0x7e]), true);
  assert.ok(Number.isNaN(f16Nan.float16));

  // 2. Bitfield MSB-first + RGB565 pure red (0xF800 -> #FF0000)
  const red = hexProMod.inspectHexExtendedTypesWeb(new Uint8Array([0xf8, 0x00]), false);
  assert.deepEqual(red.bitfield, [true, true, true, true, true, false, false, false]);
  assert.equal(red.rgb565Hex, '#FF0000');

  // 3. Unix 32-bit & 64-bit UTC (2024-01-01 00:00:00 UTC = 1704067200 = 0x65920080)
  const tsBuf = new Uint8Array(8);
  new DataView(tsBuf.buffer).setBigInt64(0, 1_704_067_200n, true);
  const tsInsp = hexProMod.inspectHexExtendedTypesWeb(tsBuf, true);
  assert.equal(tsInsp.unixTs32Utc, '2024-01-01 00:00:00 UTC');
  assert.equal(tsInsp.unixTs64Utc, '2024-01-01 00:00:00 UTC');

  // 4. Windows FILETIME for 2024-01-01 00:00:00 UTC: (11644473600 + 1704067200) * 10_000_000 = 133485408000000000n
  const ftBuf = new Uint8Array(8);
  new DataView(ftBuf.buffer).setBigUint64(0, 133_485_408_000_000_000n, true);
  const ftInsp = hexProMod.inspectHexExtendedTypesWeb(ftBuf, true);
  assert.equal(ftInsp.winFiletimeUtc, '2024-01-01 00:00:00 UTC');

  // 5. IPv4, IPv6 (2001:db8::1), RGBA8888 & GUID (LE mixed-endian vs BE RFC 4122)
  const net16 = new Uint8Array([
    0x20, 0x01, 0x0d, 0xb8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
  ]);
  const beNet = hexProMod.inspectHexExtendedTypesWeb(net16, false);
  assert.equal(beNet.ipv4, '32.1.13.184');
  assert.equal(beNet.rgba8888Hex, '#20010DB8');
  assert.equal(beNet.ipv6, '2001:db8::1');
  assert.equal(beNet.guidUuid, '20010db8-0000-0000-0000-000000000001');

  const guidBytes = new Uint8Array([
    0x78, 0x56, 0x34, 0x12, 0xbc, 0x9a, 0xf0, 0xde, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88,
  ]);
  const leGuid = hexProMod.inspectHexExtendedTypesWeb(guidBytes, true);
  assert.equal(leGuid.guidUuid, '12345678-9abc-def0-1122-334455667788');

  // 6. ULEB128 (624485 = [0xE5, 0x8E, 0x26]) & SLEB128 (-123456 = [0xC0, 0xBB, 0x78])
  const uleb = hexProMod.inspectHexExtendedTypesWeb(new Uint8Array([0xe5, 0x8e, 0x26]), true);
  assert.equal(uleb.uleb128, '624485');
  const sleb = hexProMod.inspectHexExtendedTypesWeb(new Uint8Array([0xc0, 0xbb, 0x78]), true);
  assert.equal(sleb.sleb128, '-123456');
});

test('4D. exportHexSliceAsCodeWeb produces all 5 formats & sanitizes identifiers safely', () => {
  const sample = new Uint8Array([0x48, 0x65, 0x6c, 0x6c, 0x6f, 0x00]); // "Hello\0"

  const cOut = mediaMod.exportHexSliceAsCodeWeb(sample, 'c_array', '99-bad name!');
  assert.ok(cOut.startsWith('const unsigned char _99_bad_name_[6] = {'));
  assert.ok(cOut.includes('0x48, 0x65, 0x6C, 0x6C, 0x6F, 0x00'));

  const rsOut = hexProMod.exportHexSliceAsCodeWeb(sample, 'rust_slice', 'payload');
  assert.ok(rsOut.startsWith('let payload: &[u8] = &['));
  assert.ok(rsOut.includes('0x48, 0x65, 0x6C, 0x6C, 0x6F, 0x00,'));

  const pyOut = hexProMod.exportHexSliceAsCodeWeb(sample, 'python_bytes', 'buf');
  assert.equal(pyOut, 'buf = b"\\x48\\x65\\x6c\\x6c\\x6f\\x00"');

  const b64Out = hexProMod.exportHexSliceAsCodeWeb(sample, 'base64');
  assert.equal(b64Out, Buffer.from(sample).toString('base64'));

  const dumpOut = hexProMod.exportHexSliceAsCodeWeb(sample, 'hexdump');
  assert.ok(dumpOut.startsWith('00000000  48 65 6C 6C 6F 00'));
  assert.ok(dumpOut.endsWith('|Hello.|'));

  assert.throws(
    () => hexProMod.exportHexSliceAsCodeWeb(new Uint8Array(256 * 1024 + 1), 'base64'),
    /256 KiB/,
  );
});

// ============================================================================
// 7. Document Structure Metadata Diff & Image Gallery HTML Report
// ============================================================================

test('5A. inspectDocumentStructureTextWeb & compareDocumentStructuresWeb diff Markdown structure accurately', () => {
  const leftMd = `---
title: "Release Spec"
author: Alice
---

# Overview

Hello 世界! Visit [Portal](https://fwpt.cn/docs).

| Col A | Col B |
| --- | --- |
| 1 | 2 |

![Logo](assets/logo.png)

\`\`\`md
# Not A Heading Inside Code Fence
\`\`\`

<!-- old comment -->
`;

  const rightMd = `---
title: "Release Spec v2"
author: Bob
---

# Overview

## New Architecture

Hello 世界 updated! Visit [Portal](https://fwpt.cn/docs) and [Guide](https://fwpt.cn/guide).

| Col A | Col B |
| --- | --- |
| 1 | 2 |

| Metric | Value |
| --- | --- |
| TPS | 1000 |

![Logo](assets/logo.png)
![Arch](assets/arch.png)
`;

  const cmp = textMod.compareDocumentStructuresWeb('spec_v1.md', leftMd, 'spec_v2.md', rightMd);
  assert.equal(cmp.left.format, 'md');
  assert.equal(cmp.left.title, 'Release Spec');
  assert.equal(cmp.right.title, 'Release Spec v2');
  assert.equal(cmp.left.author, 'Alice');
  assert.equal(cmp.right.author, 'Bob');
  assert.equal(cmp.left.tableCount, 1);
  assert.equal(cmp.right.tableCount, 2);
  assert.equal(cmp.left.commentCount, 1);
  assert.equal(cmp.right.commentCount, 0);
  // Code-fenced `# Not A Heading Inside Code Fence` must be ignored
  assert.deepEqual(cmp.left.headings, [{ level: 1, text: 'Overview' }]);
  assert.deepEqual(cmp.addedHeadings, [{ level: 2, text: 'New Architecture' }]);
  assert.deepEqual(cmp.removedHeadings, []);
  assert.deepEqual(cmp.addedLinks, ['https://fwpt.cn/guide']);
  assert.deepEqual(cmp.removedLinks, []);
  assert.equal(cmp.addedImages.length, 1);
  assert.equal(cmp.removedImages.length, 0);

  const metricByKey = new Map(cmp.metrics.map((m) => [m.key, m]));
  assert.equal(metricByKey.get('title')?.changed, true);
  assert.equal(metricByKey.get('tableCount')?.leftValue, '1');
  assert.equal(metricByKey.get('tableCount')?.rightValue, '2');

  // Also verify re-export from mediaHex.ts
  const info = mediaMod.inspectDocumentStructureTextWeb('notes.txt', '--- Slide 1 ---\nPlain text https://fwpt.cn');
  assert.equal(info.format, 'txt');
  assert.deepEqual(info.headings, [{ level: 2, text: 'Slide 1' }]);
  assert.deepEqual(info.hyperlinks, ['https://fwpt.cn']);
});

test('5B. exportImageGalleryHtmlWeb is XSS-safe, validates data:image URLs & supports 18 locales + RTL ar', () => {
  const safePng = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=';
  const report = {
    leftDir: '/shots/<script>alert(1)</script>',
    rightDir: '/shots/right" onload="evil()',
    totalItems: 3,
    identicalCount: 1,
    differentCount: 1,
    leftOnlyCount: 1,
    rightOnlyCount: 0,
    errorCount: 0,
    truncated: true,
    avgSsim: 0.9456,
    items: [
      {
        relPath: 'hero/<b>banner.png</b>',
        status: 'different',
        leftWidth: 100,
        leftHeight: 50,
        rightWidth: 100,
        rightHeight: 50,
        mismatchPercent: 12.34,
        ssim: 0.8912,
        psnrDb: 28.5,
        leftThumbUrl: safePng,
        rightThumbUrl: 'javascript:alert(1)',
        diffThumbUrl: 'data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==',
      },
      {
        relPath: 'icons/ok.png',
        status: 'identical',
        leftWidth: 32,
        leftHeight: 32,
        rightWidth: 32,
        rightHeight: 32,
        mismatchPercent: 0,
        ssim: 1.0,
        psnrDb: null,
        leftThumbUrl: safePng,
        rightThumbUrl: safePng,
        diffThumbUrl: safePng,
      },
      {
        relPath: 'icons/left_only.png',
        status: 'leftOnly',
        leftWidth: 16,
        leftHeight: 16,
        mismatchPercent: 0,
        leftThumbUrl: safePng,
      },
    ],
  };

  const enHtml = mediaMod.exportImageGalleryHtmlWeb(report, 'en-US');
  assert.ok(enHtml.includes('<html lang="en" dir="ltr">'));
  assert.ok(!enHtml.includes('<script>'));
  assert.ok(!enHtml.includes('javascript:alert'));
  assert.ok(!enHtml.includes('data:text/html'));
  assert.ok(enHtml.includes('&lt;script&gt;alert(1)&lt;/script&gt;'));
  assert.ok(enHtml.includes('&lt;b&gt;banner.png&lt;/b&gt;'));
  assert.ok(enHtml.includes(`src="${safePng}"`));

  // Verify RTL Arabic + all 18 supported locales
  const arHtml = mediaMod.exportImageGalleryHtmlWeb(report, 'ar-SA');
  assert.ok(arHtml.includes('<html lang="ar" dir="rtl">'));
  assert.ok(arHtml.includes('تقرير معرض الانحدار البصري'));

  const locales = [
    'en', 'zh-CN', 'zh-TW', 'de', 'ja', 'hi', 'fr', 'ru', 'it',
    'pt', 'ko', 'es', 'tr', 'id', 'nl', 'ar', 'vi', 'bn',
  ];
  for (const loc of locales) {
    const out = mediaMod.exportImageGalleryHtmlWeb(report, loc);
    assert.ok(out.startsWith('<!DOCTYPE html>'), `Locale ${loc} failed`);
    assert.ok(!out.includes('<script>'), `Locale ${loc} leaked script tag`);
  }
});
