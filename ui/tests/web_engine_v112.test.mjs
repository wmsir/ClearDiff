import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import esbuild from 'esbuild';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const UI_ROOT = path.resolve(__dirname, '..');

async function loadBundle() {
  const built = esbuild.buildSync({
    stdin: {
      contents: `
        export * as docMod from './src/utils/documentText.ts';
        export * as textMod from './src/api/webEngine/textDiffAlgo.ts';
        export * as sqliteMod from './src/api/webEngine/sqliteTableWeb.ts';
        export * as tableMod from './src/api/webEngine/tableExport.ts';
        export * as hexProMod from './src/api/webEngine/hexProWeb.ts';
        export * as mediaMod from './src/api/webEngine/mediaHex.ts';
        export * as folderMod from './src/api/webEngine/folderEngine.ts';
        export * as archiveMod from './src/api/webEngine/archiveXlsx.ts';
      `,
      resolveDir: UI_ROOT,
      loader: 'ts',
    },
    bundle: true,
    format: 'esm',
    platform: 'node',
    target: 'es2022',
    define: {
      __APP_VERSION__: '"1.12.0-test"',
    },
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

const { docMod, textMod, sqliteMod, tableMod, hexProMod, mediaMod, folderMod, archiveMod } =
  await loadBundle();

// ============================================================================
// Helpers: Synthetic Stored ZIP, SQLite 3, WAV, and AIFF Fixture Builders
// ============================================================================

function buildStoredZip(files) {
  const localParts = [];
  const centralParts = [];
  let offset = 0;

  for (const [rawName, rawContent] of Object.entries(files)) {
    const nameBuf = Buffer.from(rawName, 'utf8');
    const dataBuf =
      typeof rawContent === 'string' ? Buffer.from(rawContent, 'utf8') : Buffer.from(rawContent);
    const crc = archiveMod.computeCrc32Web(new Uint8Array(dataBuf)) >>> 0;

    const lh = Buffer.alloc(30);
    lh.writeUInt32LE(0x04034b50, 0);
    lh.writeUInt16LE(20, 4);
    lh.writeUInt16LE(0x0800, 6);
    lh.writeUInt16LE(0, 8); // stored
    lh.writeUInt16LE(0, 10);
    lh.writeUInt16LE(0, 12);
    lh.writeUInt32LE(crc, 14);
    lh.writeUInt32LE(dataBuf.length, 18);
    lh.writeUInt32LE(dataBuf.length, 22);
    lh.writeUInt16LE(nameBuf.length, 26);
    lh.writeUInt16LE(0, 28);
    localParts.push(lh, nameBuf, dataBuf);

    const cd = Buffer.alloc(46);
    cd.writeUInt32LE(0x02014b50, 0);
    cd.writeUInt16LE(20, 4);
    cd.writeUInt16LE(20, 6);
    cd.writeUInt16LE(0x0800, 8);
    cd.writeUInt16LE(0, 10);
    cd.writeUInt16LE(0, 12);
    cd.writeUInt16LE(0, 14);
    cd.writeUInt32LE(crc, 16);
    cd.writeUInt32LE(dataBuf.length, 20);
    cd.writeUInt32LE(dataBuf.length, 24);
    cd.writeUInt16LE(nameBuf.length, 28);
    cd.writeUInt16LE(0, 30);
    cd.writeUInt16LE(0, 32);
    cd.writeUInt16LE(0, 34);
    cd.writeUInt16LE(0, 36);
    cd.writeUInt32LE(0, 38);
    cd.writeUInt32LE(offset, 42);
    centralParts.push(cd, nameBuf);

    offset += 30 + nameBuf.length + dataBuf.length;
  }

  const cdBuf = Buffer.concat(centralParts);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(Object.keys(files).length, 8);
  eocd.writeUInt16LE(Object.keys(files).length, 10);
  eocd.writeUInt32LE(cdBuf.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);

  return new Uint8Array(Buffer.concat([...localParts, cdBuf, eocd]));
}

function encodeSqliteVarint(n) {
  let v = BigInt(n);
  if (v <= 0x7fn) return [Number(v)];
  const chunks = [];
  while (v > 0n) {
    chunks.push(Number(v & 0x7fn));
    v >>= 7n;
  }
  chunks.reverse();
  for (let i = 0; i < chunks.length - 1; i++) chunks[i] |= 0x80;
  return chunks;
}

function encodeSqliteRecord(fields) {
  const serialTypes = [];
  const bodies = [];
  for (const f of fields) {
    if (f.type === 'null') serialTypes.push(0);
    else if (f.type === 'i8') {
      serialTypes.push(1);
      bodies.push(Buffer.from([f.value & 0xff]));
    } else if (f.type === 'int0') serialTypes.push(8);
    else if (f.type === 'int1') serialTypes.push(9);
    else if (f.type === 'text') {
      const raw = Buffer.from(f.value, 'utf8');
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
  page[hdrOff] = 0x0d;
  page.writeUInt16BE(0, hdrOff + 1);
  page.writeUInt16BE(cells.length, hdrOff + 3);
  let cursor = pageSize;
  const ptrs = [];
  for (const c of cells) {
    const sizeVar = Buffer.from(encodeSqliteVarint(c.payload.length));
    const rowIdVar = Buffer.from(encodeSqliteVarint(c.rowId));
    const cellBuf = Buffer.concat([sizeVar, rowIdVar, c.payload]);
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

function buildSqliteSchemaFixture(schemaRows) {
  const pageSize = 4096;
  const masterCells = [];
  const extraPages = [];
  let nextPage = 2;

  for (let i = 0; i < schemaRows.length; i++) {
    const obj = schemaRows[i];
    const rootPage = obj.type === 'table' ? nextPage++ : 0;
    if (obj.type === 'table') {
      extraPages.push(buildLeafTablePage(pageSize, false, []));
    }
    const payload = encodeSqliteRecord([
      { type: 'text', value: obj.type },
      { type: 'text', value: obj.name },
      { type: 'text', value: obj.tblName ?? obj.name },
      rootPage === 0 ? { type: 'int0' } : { type: 'i8', value: rootPage },
      { type: 'text', value: obj.sql },
    ]);
    masterCells.push({ rowId: i + 1, payload });
  }

  const page1 = buildLeafTablePage(pageSize, true, masterCells);
  Buffer.from('SQLite format 3\0', 'ascii').copy(page1, 0);
  page1.writeUInt16BE(pageSize, 16);
  page1[18] = 1;
  page1[19] = 1;
  page1[20] = 0;
  page1[21] = 64;
  page1[22] = 32;
  page1[23] = 32;
  page1.writeUInt32BE(1 + extraPages.length, 28);
  page1.writeUInt32BE(1, 56); // UTF-8

  return new Uint8Array(Buffer.concat([page1, ...extraPages]));
}

function buildWavBytes({ sampleRate = 8000, channels = 1, bitsPerSample = 16, formatTag = 1, samples }) {
  const bytesPerSample = bitsPerSample / 8;
  const blockAlign = channels * bytesPerSample;
  const dataLen = samples.length * bytesPerSample;
  const buf = Buffer.alloc(44 + dataLen);
  buf.write('RIFF', 0, 'ascii');
  buf.writeUInt32LE(36 + dataLen, 4);
  buf.write('WAVE', 8, 'ascii');
  buf.write('fmt ', 12, 'ascii');
  buf.writeUInt32LE(16, 16);
  buf.writeUInt16LE(formatTag, 20);
  buf.writeUInt16LE(channels, 22);
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(sampleRate * blockAlign, 28);
  buf.writeUInt16LE(blockAlign, 32);
  buf.writeUInt16LE(bitsPerSample, 34);
  buf.write('data', 36, 'ascii');
  buf.writeUInt32LE(dataLen, 40);

  let off = 44;
  for (let i = 0; i < samples.length; i++) {
    const s = Math.max(-1, Math.min(1, samples[i]));
    if (formatTag === 1 && bitsPerSample === 8) {
      buf[off] = Math.max(0, Math.min(255, Math.round(s * 128 + 128)));
    } else if (formatTag === 1 && bitsPerSample === 16) {
      buf.writeInt16LE(Math.max(-32768, Math.min(32767, Math.round(s * 32767))), off);
    } else if (formatTag === 1 && bitsPerSample === 24) {
      const v = Math.max(-8388608, Math.min(8388607, Math.round(s * 8388607)));
      buf[off] = v & 0xff;
      buf[off + 1] = (v >> 8) & 0xff;
      buf[off + 2] = (v >> 16) & 0xff;
    } else if (formatTag === 1 && bitsPerSample === 32) {
      buf.writeInt32LE(Math.max(-2147483648, Math.min(2147483647, Math.round(s * 2147483647))), off);
    } else if (formatTag === 3 && bitsPerSample === 32) {
      buf.writeFloatLE(s, off);
    }
    off += bytesPerSample;
  }
  return new Uint8Array(buf);
}

function encodeIeeeExtended80(sampleRate) {
  const out = Buffer.alloc(10, 0);
  if (sampleRate <= 0) return out;
  let sr = BigInt(sampleRate);
  let highest = 0;
  let tmp = sr;
  while (tmp > 1n) {
    tmp >>= 1n;
    highest++;
  }
  const exp = 16383 + highest;
  const mantissa = sr << BigInt(63 - highest);
  out.writeUInt16BE(exp, 0);
  out.writeBigUInt64BE(mantissa, 2);
  return out;
}

function buildAiff16Bytes(sampleRate, samples) {
  const pcmLen = samples.length * 2;
  const commChunk = Buffer.alloc(26);
  commChunk.write('COMM', 0, 'ascii');
  commChunk.writeUInt32BE(18, 4);
  commChunk.writeUInt16BE(1, 8); // mono
  commChunk.writeUInt32BE(samples.length, 10);
  commChunk.writeUInt16BE(16, 14);
  encodeIeeeExtended80(sampleRate).copy(commChunk, 16);

  const ssndChunk = Buffer.alloc(16 + pcmLen);
  ssndChunk.write('SSND', 0, 'ascii');
  ssndChunk.writeUInt32BE(8 + pcmLen, 4);
  ssndChunk.writeUInt32BE(0, 8);
  ssndChunk.writeUInt32BE(0, 12);
  for (let i = 0; i < samples.length; i++) {
    const v = Math.max(-32768, Math.min(32767, Math.round(samples[i] * 32767)));
    ssndChunk.writeInt16BE(v, 16 + i * 2);
  }

  const formHdr = Buffer.alloc(12);
  formHdr.write('FORM', 0, 'ascii');
  formHdr.writeUInt32BE(4 + commChunk.length + ssndChunk.length, 4);
  formHdr.write('AIFF', 8, 'ascii');
  return new Uint8Array(Buffer.concat([formHdr, commChunk, ssndChunk]));
}

function makeSine(sampleRate, durationSecs, freqHz, amp = 0.8) {
  const n = Math.floor(sampleRate * durationSecs);
  const out = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    out[i] = amp * Math.sin((2 * Math.PI * freqHz * i) / sampleRate);
  }
  return out;
}

// ============================================================================
// 1. OFD & EPUB Pure-TS Document Parsers
// ============================================================================

test('1a. OFD pure-TS parser extracts multi-page TextCode content & rejects path traversal', async () => {
  assert.equal(docMod.documentKindFromPath('/invoices/receipt.ofd'), 'ofd');
  assert.equal(docMod.isDocumentPath('contract.OFD'), true);
  assert.equal(docMod.plainExportName('invoice.ofd'), 'invoice.txt');
  assert.match(docMod.documentExtractionNote('ofd', true), /OFD/);

  const ofdBytes = buildStoredZip({
    'OFD.xml': `<?xml version="1.0" encoding="UTF-8"?>
      <ofd:OFD xmlns:ofd="http://www.ofdspec.org/2016">
        <ofd:DocBody><ofd:DocRoot>Doc_0/Document.xml</ofd:DocRoot></ofd:DocBody>
      </ofd:OFD>`,
    'Doc_0/Document.xml': `<?xml version="1.0" encoding="UTF-8"?>
      <ofd:Document xmlns:ofd="http://www.ofdspec.org/2016">
        <ofd:Pages>
          <ofd:Page ID="1" BaseLoc="Pages/Page_0/Content.xml"/>
          <ofd:Page ID="2" BaseLoc="Pages/Page_1/Content.xml"/>
        </ofd:Pages>
      </ofd:Document>`,
    'Doc_0/Pages/Page_0/Content.xml': `<?xml version="1.0" encoding="UTF-8"?>
      <ofd:Page xmlns:ofd="http://www.ofdspec.org/2016">
        <ofd:Content><ofd:Layer>
          <ofd:TextObject ID="10">
            <ofd:TextCode X="10" Y="12.0">电子发票 &amp; 合同首页</ofd:TextCode>
            <ofd:TextCode X="10" Y="20.5">金额: 1,280.00 元</ofd:TextCode>
          </ofd:TextObject>
        </ofd:Layer></ofd:Content>
      </ofd:Page>`,
    'Doc_0/Pages/Page_1/Content.xml': `<?xml version="1.0" encoding="UTF-8"?>
      <ofd:Page xmlns:ofd="http://www.ofdspec.org/2016">
        <ofd:Content><ofd:Layer>
          <ofd:TextObject ID="20">
            <ofd:TextCode X="10" Y="15.0"><![CDATA[第二页条款 <有效>]]></ofd:TextCode>
          </ofd:TextObject>
        </ofd:Layer></ofd:Content>
      </ofd:Page>`,
  });

  const extracted = await docMod.extractDocumentFromBytes('receipt.ofd', ofdBytes);
  assert.ok(extracted);
  assert.equal(extracted.format, 'ofd');
  assert.ok(extracted.text.includes('--- Page 1 ---'));
  assert.ok(extracted.text.includes('电子发票 & 合同首页\n金额: 1,280.00 元'));
  assert.ok(extracted.text.includes('--- Page 2 ---'));
  assert.ok(extracted.text.includes('第二页条款 <有效>'));

  // Traversal attack in OFD.xml DocRoot must be rejected
  const maliciousOfd = buildStoredZip({
    'OFD.xml': '<ofd:OFD><ofd:DocBody><ofd:DocRoot>../../etc/passwd</ofd:DocRoot></ofd:DocBody></ofd:OFD>',
  });
  await assert.rejects(() => docMod.extractDocumentFromBytes('bad.ofd', maliciousOfd), /escapes archive root|越界/);
});

test('1b. EPUB pure-TS parser follows container.xml -> .opf spine order & strips script/style cleanly', async () => {
  assert.equal(docMod.documentKindFromPath('/books/manual.epub'), 'epub');
  assert.equal(docMod.isDocumentPath('guide.EPUB'), true);
  assert.equal(docMod.plainExportName('guide.epub'), 'guide.txt');
  assert.match(docMod.documentExtractionNote('epub', false), /EPUB/);

  const epubBytes = buildStoredZip({
    'META-INF/container.xml': `<?xml version="1.0" encoding="UTF-8"?>
      <container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
        <rootfiles>
          <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
        </rootfiles>
      </container>`,
    'OEBPS/content.opf': `<?xml version="1.0" encoding="UTF-8"?>
      <package xmlns="http://www.idpf.org/2007/opf">
        <manifest>
          <item id="ch2" href="text/ch2.xhtml" media-type="application/xhtml+xml"/>
          <item id="ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
          <item id="css" href="styles/main.css" media-type="text/css"/>
        </manifest>
        <spine>
          <itemref idref="ch1"/>
          <itemref idref="ch2"/>
        </spine>
      </package>`,
    'OEBPS/text/ch1.xhtml': `<html><head><title>Hidden Title</title><style>p{color:red}</style></head>
      <body><h1>Chapter One</h1><p>Hello&nbsp;World &mdash; First paragraph.</p>
      <script>alert("xss")</script><ul><li>Alpha</li><li>Beta</li></ul></body></html>`,
    'OEBPS/text/ch2.xhtml': `<html><body><h2>Chapter Two</h2><p>Second chapter &copy; 2026.</p></body></html>`,
  });

  const extracted = await docMod.extractDocumentFromBytes('manual.epub', epubBytes);
  assert.ok(extracted);
  assert.equal(extracted.format, 'epub');
  assert.ok(extracted.text.includes('--- Chapter 1 ---'));
  assert.ok(extracted.text.includes('--- Chapter 2 ---'));
  assert.ok(extracted.text.indexOf('Chapter One') < extracted.text.indexOf('Chapter Two'));
  assert.ok(extracted.text.includes('Hello World — First paragraph.'));
  assert.ok(extracted.text.includes('- Alpha'));
  assert.ok(extracted.text.includes('Second chapter © 2026.'));
  assert.equal(extracted.text.includes('Hidden Title'), false);
  assert.equal(extracted.text.includes('alert("xss")'), false);
  assert.equal(extracted.text.includes('color:red'), false);

  // Path traversal in spine href must be rejected
  const badEpub = buildStoredZip({
    'META-INF/container.xml': '<container><rootfiles><rootfile full-path="OEBPS/c.opf"/></rootfiles></container>',
    'OEBPS/c.opf': '<package><manifest><item id="x" href="../../secret.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="x"/></spine></package>',
  });
  await assert.rejects(() => docMod.extractDocumentFromBytes('bad.epub', badEpub), /escapes archive root|越界/);
});

// ============================================================================
// 2. Word-Level 3-Way Auto-Merge, Multi-Line Grammar & Review Comments HTML
// ============================================================================

test('2a. Word-level 3-way auto-merge resolves non-overlapping intra-line edits & preserves true conflicts', () => {
  const merged = textMod.tryMergeLineWordLevelWeb(
    'const timeout = 30; const retries = 3;',
    'const requestTimeout = 30; const retries = 3;',
    'const timeout = 30; const retries = 5;',
  );
  assert.equal(merged, 'const requestTimeout = 30; const retries = 5;');

  // Overlapping edits on same token must return null
  const conflict = textMod.tryMergeLineWordLevelWeb(
    'const timeout = 30;',
    'const timeout = 45;',
    'const timeout = 60;',
  );
  assert.equal(conflict, null);

  // Identical edit on same token resolves cleanly
  assert.equal(
    textMod.tryMergeLineWordLevelWeb('let x = 1;', 'let x = 2;', 'let x = 2;'),
    'let x = 2;',
  );

  // Wired into mergeThreeWayWeb
  const base = 'header\nconst a = 1; const b = 2;\nfooter';
  const left = 'header\nconst alpha = 1; const b = 2;\nfooter';
  const right = 'header\nconst a = 1; const b = 99;\nfooter';

  const withoutWord = textMod.mergeThreeWayWeb(left, base, right, { autoResolveWordLevel: false });
  assert.equal(withoutWord.conflictCount, 1);

  const withWord = textMod.mergeThreeWayWeb(left, base, right, { autoResolveWordLevel: true });
  assert.equal(withWord.conflictCount, 0);
  assert.equal(withWord.mergedText, 'header\nconst alpha = 1; const b = 99;\nfooter');
  const wordHunk = withWord.hunks.find((h) => h.wordAutoMerged === true);
  assert.ok(wordHunk);
  assert.equal(wordHunk.resolution, 'autoMerged');
});

test('2b. Cross-line GrammarLexerStateWeb tracks triple-quotes, backticks & raw strings in diffTextsWeb', () => {
  const opts = {
    ignoreCase: false,
    whitespace: 'exact',
    ignoreBlankLines: false,
    ignoreLineEndings: true,
    ignoreComments: false,
    unimportantRegexes: [],
    algorithm: 'myers',
    computeInline: false,
    ignoreStrings: true,
  };

  // Python triple-quoted docstring
  const leftPy = 'def f():\n    doc = """\n    old line 1\n    old line 2\n    """\n    return 1';
  const rightPy = 'def f():\n    doc = """\n    new line A\n    new line B\n    """\n    return 1';
  const pyDiff = textMod.diffTextsWeb(leftPy, rightPy, opts);
  assert.equal(pyDiff.stats.changedLines, 0);
  assert.equal(pyDiff.stats.totalHunks, 0);

  // Code change AFTER closing triple-quote is still flagged as real change!
  const rightPyCode = 'def f():\n    doc = """\n    new line A\n    new line B\n    """\n    return 2';
  const pyCodeDiff = textMod.diffTextsWeb(leftPy, rightPyCode, opts);
  assert.equal(pyCodeDiff.stats.changedLines, 1);

  // Backtick template literal + raw r##"..."## with embedded "# inside
  const leftRaw = 'const tpl = `\nhello old\n`;\nlet raw = r##"\nkeep "# old\n"##;\nlet k = 1;';
  const rightRaw = 'const tpl = `\nhello new\n`;\nlet raw = r##"\nkeep "# new\n"##;\nlet k = 1;';
  const rawDiff = textMod.diffTextsWeb(leftRaw, rightRaw, opts);
  assert.equal(rawDiff.stats.changedLines, 0);

  // Direct stateful lexer API verification
  const st = new textMod.GrammarLexerStateWeb();
  assert.equal(st.isInMultilineString(), false);
  const l1 = textMod.normalizeGrammarElementsStatefulWeb("s = '''start", st, true, false, false);
  assert.equal(l1, 's = <STR_OPEN>');
  assert.equal(st.isInMultilineString(), true);
  const l2 = textMod.normalizeGrammarElementsStatefulWeb('middle text', st, true, false, false);
  assert.equal(l2, '<STR_CONT>');
  const l3 = textMod.normalizeGrammarElementsStatefulWeb("end''' + x", st, true, false, false);
  assert.equal(l3, '<STR_CLOSE> + x');
  assert.equal(st.isInMultilineString(), false);
});

test('2c. Review Comments HTML (side-by-side & document redline) renders sign-off table & blocks XSS', () => {
  const diff = textMod.diffTextsWeb('line1\nold <script>1</script>\nline3', 'line1\nnew value\nline3', {
    ignoreCase: false,
    whitespace: 'exact',
    ignoreBlankLines: false,
    ignoreLineEndings: true,
    ignoreComments: false,
    unimportantRegexes: [],
    algorithm: 'myers',
    computeInline: true,
  });

  const comments = [
    {
      id: 'C-1',
      side: 'right',
      lineNo: 2,
      author: 'Alice <img src=x onerror=alert(1)>',
      body: 'Please verify <script>evil()</script> clause',
      status: 'open',
      createdAt: '2026-06-01 10:00',
    },
    {
      id: 'C-2',
      side: 'left',
      lineNo: 1,
      author: 'Bob',
      body: 'Approved header',
      status: 'resolved',
      createdAt: '2026-06-01 10:05',
    },
  ];

  const htmlSide = textMod.exportTextDiffHtmlWithCommentsWeb(
    'left<script>.txt',
    'right.txt',
    diff,
    comments,
    'zh-CN',
  );
  assert.ok(htmlSide.includes('审阅批注签核汇总'));
  assert.ok(htmlSide.includes('rc-summary-table'));
  assert.ok(htmlSide.includes('id="rc-inline-0"'));
  assert.ok(htmlSide.includes('href="#rc-inline-0"'));
  assert.ok(htmlSide.includes('批注总数: 2'));
  assert.ok(htmlSide.includes('待处理: 1'));
  assert.ok(htmlSide.includes('已解决: 1'));
  // Zero unescaped XSS
  assert.equal(htmlSide.includes('<script>evil()</script>'), false);
  assert.equal(htmlSide.includes('<img src=x'), false);
  assert.ok(htmlSide.includes('&lt;script&gt;evil()&lt;/script&gt;'));
  assert.ok(htmlSide.includes('&lt;img src=x onerror=alert(1)&gt;'));

  const htmlRedline = textMod.exportDocumentRedlineHtmlWithCommentsWeb(
    'contract_v1.docx',
    'contract_v2.docx',
    diff,
    comments,
    'ar',
  );
  assert.ok(htmlRedline.includes('dir="rtl"'));
  assert.ok(htmlRedline.includes('rl-review-summary'));
  assert.ok(htmlRedline.includes('rl-review-thread'));
  assert.equal(htmlRedline.includes('<script>evil()</script>'), false);
  assert.equal(htmlRedline.includes('<img src=x'), false);
});

// ============================================================================
// 3. SQLite Schema Diff, SQL Dump, Date/Currency/SortSpecs, Filter, Group-By, JSONL/MD
// ============================================================================

test('3a. SQLite Schema DDL diff compares tables/views/indexes/triggers & generates migration SQL', () => {
  const leftDb = buildSqliteSchemaFixture([
    { type: 'table', name: 'users', sql: 'CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, legacy TEXT)' },
    { type: 'table', name: 'unchanged', sql: 'CREATE TABLE unchanged (k TEXT, v INT)' },
    { type: 'table', name: 'old_logs', sql: 'CREATE TABLE old_logs (id INT)' },
    { type: 'index', name: 'idx_users_name', tblName: 'users', sql: 'CREATE INDEX idx_users_name ON users(name)' },
    { type: 'view', name: 'v_active', tblName: 'v_active', sql: 'CREATE VIEW v_active AS SELECT id FROM users' },
  ]);

  const rightDb = buildSqliteSchemaFixture([
    { type: 'table', name: 'users', sql: 'CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, email TEXT NOT NULL DEFAULT "")' },
    { type: 'table', name: 'unchanged', sql: 'CREATE   TABLE  unchanged (\n  k TEXT, -- formatting only\n  v INT\n);' },
    { type: 'table', name: 'orders', sql: 'CREATE TABLE orders (id INTEGER PRIMARY KEY, total REAL)' },
    { type: 'index', name: 'idx_users_name', tblName: 'users', sql: 'CREATE INDEX idx_users_name ON users(name)' },
    { type: 'view', name: 'v_active', tblName: 'v_active', sql: 'CREATE VIEW v_active AS SELECT id, email FROM users' },
    { type: 'trigger', name: 'trg_orders', tblName: 'orders', sql: 'CREATE TRIGGER trg_orders AFTER INSERT ON orders BEGIN SELECT 1; END' },
  ]);

  const res = sqliteMod.compareSqliteSchemasWeb(leftDb, rightDb, 'left.db', 'right.db');
  assert.equal(res.leftPath, 'left.db');
  assert.equal(res.rightPath, 'right.db');
  assert.equal(res.equalCount, 2); // unchanged + idx_users_name
  assert.equal(res.modifiedCount, 2); // users + v_active
  assert.equal(res.leftOnlyCount, 1); // old_logs
  assert.equal(res.rightOnlyCount, 2); // orders + trg_orders

  const usersItem = res.items.find((it) => it.name === 'users');
  assert.ok(usersItem);
  assert.equal(usersItem.status, 'modified');
  assert.deepEqual(usersItem.addedColumns, ['email']);
  assert.deepEqual(usersItem.removedColumns, ['legacy']);

  assert.ok(res.migrationSqlLr.includes('CREATE TABLE orders'));
  assert.ok(res.migrationSqlLr.includes('ALTER TABLE users ADD COLUMN email TEXT NOT NULL DEFAULT "";'));
  assert.ok(res.migrationSqlLr.includes('-- ALTER TABLE users DROP COLUMN legacy;'));
  assert.ok(res.migrationSqlLr.includes('-- DROP TABLE IF EXISTS old_logs;'));
  assert.ok(res.migrationSqlLr.includes('CREATE TRIGGER trg_orders'));
  assert.ok(res.migrationSqlRl.includes('CREATE TABLE old_logs'));
  assert.ok(res.migrationSqlRl.includes('-- DROP TABLE IF EXISTS orders;'));
});

test('3b. SQL dump loader parses CREATE TABLE + multi-row INSERTs across multiple tables', () => {
  const dump = `
    -- Header comment
    CREATE TABLE IF NOT EXISTS "users" (
      id INTEGER PRIMARY KEY,
      name TEXT NOT NULL,
      active BOOLEAN,
      CONSTRAINT pk_u PRIMARY KEY (id)
    );
    INSERT INTO users VALUES (1, 'O''Brien', TRUE), (2, NULL, FALSE);
    INSERT INTO public.orders (order_id, amount, payload) VALUES (100, -45.5, X'DEADBEEF');
  `;
  const tables = sqliteMod.parseSqlDumpTablesWeb(dump);
  assert.equal(tables.length, 2);
  assert.equal(tables[0].name, 'users');
  assert.deepEqual(tables[0].headers, ['id', 'name', 'active']);
  assert.deepEqual(tables[0].rows, [
    ['1', "O'Brien", 'true'],
    ['2', '', 'false'],
  ]);
  assert.equal(tables[1].name, 'orders');
  assert.deepEqual(tables[1].headers, ['order_id', 'amount', 'payload']);
  assert.deepEqual(tables[1].rows, [['100', '-45.5', '0xDEADBEEF']]);

  // Works via compareTablesWeb({ format: 'sql' })
  const cmp = tableMod.compareTablesWeb(dump, dump.replace("O''Brien", 'Alice'), {
    format: 'sql',
    leftSheet: 'users',
    rightSheet: 'users',
  });
  assert.deepEqual(cmp.leftSheets, ['users', 'orders']);
  assert.equal(cmp.stats.diffRows, 1);
  assert.equal(cmp.stats.sameRows, 1);
});

test('3c. tableExport normalizeDates, normalizeCurrency & multi-column sortSpecs', () => {
  const leftCsv = [
    'Dept,Date,Amount',
    'Sales,2026/1/2,"$1,250.50"',
    'Eng,01/15/2026,"¥3,000.00"',
    'Eng,2026.01.10,2000',
  ].join('\n');
  const rightCsv = [
    'Dept,Date,Amount',
    'Eng,2026-01-10,"¥2,000"',
    'Sales,2026-01-02,1250.5',
    'Eng,2026-01-15,3000',
  ].join('\n');

  const cmp = tableMod.compareTablesWeb(leftCsv, rightCsv, {
    normalizeDates: true,
    normalizeCurrency: true,
    sortSpecs: [
      { colIndex: 0, descending: false },
      { colIndex: 2, descending: true },
    ],
  });
  assert.equal(cmp.stats.diffRows, 0);
  assert.equal(cmp.stats.sameRows, 3);
  // First row after sorting by Dept ASC, Amount DESC should be Eng / 3000
  assert.equal(cmp.rows[0].cells[0].left, 'Eng');
  assert.equal(cmp.rows[0].cells[2].right, '3000');
  assert.equal(cmp.rows[2].cells[0].left, 'Sales');
});

test('3d. Safe zero-eval filter expression evaluator & Group-By pivot summary', () => {
  const headers = ['ID', 'Dept', 'Unit Price', 'Email'];
  const row1 = ['101', 'Engineering', '$1,250.00', 'alice@fwpt.cn'];
  const row2 = ['102', 'Sales', '$400.00', 'bob@example.org'];

  assert.equal(
    tableMod.evaluateTableFilterExprWeb(
      'Dept == "Engineering" && ("Unit Price" >= 1000 || $1 == 999) AND Email endswith ".cn"',
      headers,
      row1,
    ),
    true,
  );
  assert.equal(
    tableMod.evaluateTableFilterExprWeb('NOT (Dept == "Sales") && $4 contains "fwpt"', headers, row1),
    true,
  );
  assert.equal(
    tableMod.evaluateTableFilterExprWeb('Dept startswith "sal" && "Unit Price" < 500', headers, row2),
    true,
  );
  assert.equal(
    tableMod.evaluateTableFilterExprWeb('$3 > 1000', headers, row2),
    false,
  );

  // Invalid / unsafe expressions rejected cleanly
  assert.throws(() => tableMod.evaluateTableFilterExprWeb('$0 == 1', headers, row1));
  assert.throws(() => tableMod.evaluateTableFilterExprWeb('UnknownCol == 1', headers, row1));
  assert.throws(() => tableMod.evaluateTableFilterExprWeb('process.exit(1)', headers, row1));
  assert.throws(() => tableMod.evaluateTableFilterExprWeb('', headers, row1));

  // Group-By pivot
  const cmp = tableMod.compareTablesWeb(
    'Dept,Revenue\nEng,"$1,000"\nEng,"$2,000"\nSales,$500',
    'Dept,Revenue\nEng,"$1,500"\nSales,$500\nSales,$700\nOps,$300',
    {},
  );
  const pivot = tableMod.computeTableGroupByWeb(cmp, 0, 1);
  assert.equal(pivot.groupCol, 0);
  assert.equal(pivot.groupColName, 'Dept');
  assert.equal(pivot.valueCol, 1);
  assert.equal(pivot.valueColName, 'Revenue');
  assert.equal(pivot.totalGroups, 3);
  assert.equal(pivot.truncated, false);
  assert.deepEqual(
    pivot.groups.map((g) => g.key),
    ['Eng', 'Ops', 'Sales'],
  );
  assert.equal(pivot.groups[0].leftCount, 2);
  assert.equal(pivot.groups[0].rightCount, 1);
  assert.equal(pivot.groups[0].countDelta, -1);
  assert.equal(pivot.groups[0].leftSum, 3000);
  assert.equal(pivot.groups[0].rightSum, 1500);
  assert.equal(pivot.groups[0].sumDelta, -1500);
  assert.equal(pivot.groups[0].leftAvg, 1500);
  assert.equal(pivot.groups[2].leftSum, 500);
  assert.equal(pivot.groups[2].rightSum, 1200);
  assert.equal(pivot.groups[2].sumDelta, 700);
});

test('3e. Editable JSONL & in-place Markdown table splice round-trip', () => {
  const headers = ['code', 'count', 'active', 'label'];
  const rows = [
    ['007', '42', 'true', 'Bond'],
    ['008', '-3.5', 'false', 'Agent'],
  ];
  const jsonl = tableMod.serializeJsonlTableWeb(headers, rows);
  assert.ok(jsonl.includes('"code":"007"'));
  assert.ok(jsonl.includes('"count":42'));
  assert.ok(jsonl.includes('"active":true'));
  const reparsed = tableMod.parseJsonlTableWeb(jsonl);
  assert.deepEqual(reparsed.headers, headers);
  assert.deepEqual(reparsed.rows, rows);

  const origMd = [
    '# Report Title',
    '',
    '| Keep | Table1 |',
    '| --- | ---: |',
    '| A | 1 |',
    '',
    '```md',
    '| Not | A | Table |',
    '| --- | --- | --- |',
    '```',
    '',
    '  | Name | Note |',
    '  | :--- | ---: |',
    '  | Old | Plain |',
    '',
    'Footer paragraph.',
    '',
  ].join('\r\n');

  const spliced = tableMod.spliceMarkdownTableWeb(
    origMd,
    1,
    ['Name', 'Note'],
    [['Updated', 'Has | pipe & \\ slash\nline2']],
  );
  assert.ok(spliced.includes('\r\n'));
  assert.ok(spliced.includes('# Report Title'));
  assert.ok(spliced.includes('| Keep | Table1 |'));
  assert.ok(spliced.includes('| Not | A | Table |'));
  assert.ok(spliced.includes('  | :--- | ---: |'));
  assert.ok(spliced.includes('Footer paragraph.'));

  const parsedMd = tableMod.parseMarkdownTablesWeb(spliced);
  assert.equal(parsedMd.length, 2);
  assert.deepEqual(parsedMd[0].rows, [['A', '1']]);
  assert.deepEqual(parsedMd[1].rows, [['Updated', 'Has | pipe & \\ slash<br>line2']]);
});

// ============================================================================
// 4. 3-Way Hex, IPS/BPS1 Patches, Custom JSON Template, Disasm, Audio Waveform
// ============================================================================

test('4a. 3-Way Hex compare & merge classify all 5 statuses, apply policies & manual overrides', () => {
  const base = new Uint8Array([0x01, 0x02, 0x03, 0x04, 0x05, 0x06]);
  const left = new Uint8Array([0x01, 0xa2, 0x03, 0xa4, 0xee]);
  const right = new Uint8Array([0x01, 0x02, 0xb3, 0xb4, 0xee, 0x06]);

  const page = hexProMod.compareHexThreeWayWeb(base, left, right, 0, 64);
  assert.deepEqual(page.statuses, [
    'equal',
    'autoLeft',
    'autoRight',
    'conflict',
    'autoBothSame',
    'autoLeft',
  ]);
  assert.deepEqual(page.conflictOffsets, [3]);
  assert.deepEqual(page.mergedBytes, [0x01, 0xa2, 0xb3, 0xa4, 0xee]);

  // Non-zero offset page reports absolute conflict offsets
  const subPage = mediaMod.compareHexThreeWayWeb(base, left, right, 2, 16);
  assert.deepEqual(subPage.conflictOffsets, [3]);

  const mergedRight = hexProMod.mergeHexThreeWayBytesWeb(base, left, right, 'right');
  assert.deepEqual(Array.from(mergedRight.mergedBytes), [0x01, 0xa2, 0xb3, 0xb4, 0xee]);
  assert.equal(mergedRight.equalBytes, 2);
  assert.equal(mergedRight.autoLeftBytes, 2);
  assert.equal(mergedRight.autoRightBytes, 1);
  assert.equal(mergedRight.conflictBytes, 1);
  assert.equal(
    mergedRight.sha256,
    crypto.createHash('sha256').update(mergedRight.mergedBytes).digest('hex'),
  );

  const mergedOverride = hexProMod.mergeHexThreeWayBytesWeb(base, left, right, 'base', [
    { offset: 3, value: 0x77 },
    { offset: 3, value: 0x88 },
  ]);
  assert.deepEqual(Array.from(mergedOverride.mergedBytes), [0x01, 0xa2, 0xb3, 0x88, 0xee]);
  assert.throws(() => hexProMod.mergeHexThreeWayBytesWeb(base, left, right, 'badPolicy'));
});

test('4b. IPS & BPS1 binary patch export/apply round-trip & strict BPS CRC32 verification', () => {
  const src = new Uint8Array(256);
  for (let i = 0; i < src.length; i++) src[i] = (i * 7 + 13) & 0xff;

  // Target with modified region, 32-byte RLE run, and shifted source copy
  const dst = new Uint8Array(300);
  dst.set(src.subarray(0, 64), 0);
  dst.fill(0x5a, 64, 96); // 32-byte RLE run
  dst.set(src.subarray(40, 180), 96); // shifted source copy
  dst.set([0xde, 0xad, 0xbe, 0xef], 236);
  dst.set(src.subarray(196, 256), 240);

  // IPS round-trip (expansion + RLE)
  const ipsExp = hexProMod.exportBinaryPatchWeb(src, dst, 'ips');
  assert.equal(ipsExp.format, 'ips');
  assert.equal(Buffer.from(ipsExp.patchBytes.subarray(0, 5)).toString('ascii'), 'PATCH');
  const ipsApp = hexProMod.applyBinaryPatchWeb(src, ipsExp.patchBytes);
  assert.equal(ipsApp.format, 'ips');
  assert.equal(ipsApp.crcVerified, false);
  assert.deepEqual(ipsApp.outputBytes, dst);

  // IPS truncation round-trip (target < source)
  const shortDst = src.subarray(0, 100);
  const ipsTrunc = hexProMod.exportBinaryPatchWeb(src, shortDst, 'ips');
  const ipsTruncApp = hexProMod.applyBinaryPatchWeb(src, ipsTrunc.patchBytes);
  assert.deepEqual(ipsTruncApp.outputBytes, shortDst);

  // BPS1 round-trip with SourceCopy + 3x CRC32 verification
  const bpsExp = hexProMod.exportBinaryPatchWeb(src, dst, 'bps');
  assert.equal(bpsExp.format, 'bps');
  assert.equal(Buffer.from(bpsExp.patchBytes.subarray(0, 4)).toString('ascii'), 'BPS1');
  const bpsApp = hexProMod.applyBinaryPatchWeb(src, bpsExp.patchBytes);
  assert.equal(bpsApp.format, 'bps');
  assert.equal(bpsApp.crcVerified, true);
  assert.deepEqual(bpsApp.outputBytes, dst);
  assert.equal(bpsApp.outputCrc32, bpsExp.targetCrc32);

  // Corrupting 1 bit in BPS patch must fail patch CRC32 verification
  const corruptedPatch = new Uint8Array(bpsExp.patchBytes);
  corruptedPatch[10] ^= 0x01;
  assert.throws(() => hexProMod.applyBinaryPatchWeb(src, corruptedPatch), /CRC32/);

  // Wrong source bytes must fail source CRC32 verification
  const wrongSrc = new Uint8Array(src);
  wrongSrc[0] ^= 0xff;
  assert.throws(() => hexProMod.applyBinaryPatchWeb(wrongSrc, bpsExp.patchBytes), /CRC32/);
});

test('4c. Declarative custom JSON binary struct template parser decodes all scalar/string/byte fields', () => {
  const buf = Buffer.alloc(44);
  buf.write('HDR1', 0, 'ascii'); // offset 0, len 4
  buf.writeUInt16BE(0x1234, 4); // offset 4, be
  buf.writeInt32LE(-42, 6); // offset 6, le
  buf.writeFloatLE(2.5, 10); // offset 10, le
  buf.writeBigUInt64LE(0x0102030405060708n, 14); // offset 14
  Buffer.from('你好\0\0', 'utf8').copy(buf, 22); // offset 22, len 8
  Buffer.from([0xaa, 0xbb, 0xcc, 0xdd]).copy(buf, 36); // offset 36, len 4

  const tpl = JSON.stringify({
    name: 'Telemetry Packet',
    endian: 'le',
    fields: [
      { name: 'Magic', type: 'ascii', length: 4 },
      { name: 'Version', type: 'u16', endian: 'be' },
      { name: 'Delta', type: 'i32' },
      { name: 'Gain', type: 'f32' },
      { name: 'Timestamp', type: 'u64' },
      { name: 'Label', type: 'utf8', length: 8 },
      { name: 'Checksum', type: 'bytes', offset: 36, length: 4 },
    ],
  });

  const rep = hexProMod.parseBinaryCustomTemplateWeb(new Uint8Array(buf), tpl);
  assert.equal(rep.formatName, 'Telemetry Packet');
  assert.equal(rep.fileSize, 44);
  assert.equal(rep.nodes.length, 7);
  assert.equal(rep.nodes[0].valueDisplay, '"HDR1"');
  assert.equal(rep.nodes[1].valueDisplay, '4660 (0x1234)');
  assert.equal(rep.nodes[2].valueDisplay, '-42');
  assert.equal(rep.nodes[3].valueDisplay, '2.5');
  assert.equal(rep.nodes[4].valueDisplay, '72623859790382856 (0x0102030405060708)');
  assert.equal(rep.nodes[5].valueDisplay, '"你好"');
  assert.equal(rep.nodes[6].offset, 36);
  assert.equal(rep.nodes[6].valueDisplay, 'AA BB CC DD');

  // Out-of-bounds field rejected
  assert.throws(() =>
    hexProMod.parseBinaryCustomTemplateWeb(
      new Uint8Array(4),
      JSON.stringify({ fields: [{ name: 'Big', type: 'u64' }] }),
    ),
  );
});

test('4d. Multi-arch disassembler decodes WASM, x86_64, and ARM64 cleanly with fallbacks', () => {
  // WASM
  const wasmCode = new Uint8Array([
    0x02, 0x7f, // block (result i32)
    0x20, 0x00, // local.get 0
    0x41, 0x7f, // i32.const -1
    0x6a, // i32.add
    0x28, 0x02, 0x04, // i32.load offset=4 align=2
    0x10, 0x01, // call 1
    0x0b, // end
    0x0f, // return
  ]);
  const w = hexProMod.disassembleHexSliceWeb(wasmCode, 'wasm', 0x100, 32);
  assert.equal(w.length, 8);
  assert.equal(w[0].offset, 0x100);
  assert.equal(w[0].mnemonic, 'block');
  assert.equal(w[0].operands, '(result i32)');
  assert.equal(w[2].mnemonic, 'i32.const');
  assert.equal(w[2].operands, '-1');
  assert.equal(w[4].mnemonic, 'i32.load');
  assert.equal(w[4].operands, 'offset=4 align=2');

  // x86_64
  const x64Code = new Uint8Array([
    0xf3, 0x0f, 0x1e, 0xfa, // endbr64
    0x55, // push rbp
    0x48, 0x89, 0xe5, // mov rbp, rsp
    0x48, 0x83, 0xec, 0x20, // sub rsp, 0x20
    0x48, 0x8d, 0x05, 0x10, 0x00, 0x00, 0x00, // lea rax, [rip + 0x10]
    0x31, 0xc0, // xor eax, eax
    0x0f, 0x05, // syscall
    0xc3, // ret
    0xfe, // unknown -> .byte
  ]);
  const x = hexProMod.disassembleHexSliceWeb(x64Code, 'x86_64', 0x1000, 32);
  assert.equal(x[0].mnemonic, 'endbr64');
  assert.equal(x[1].mnemonic, 'push');
  assert.equal(x[1].operands, 'rbp');
  assert.equal(x[2].mnemonic, 'mov');
  assert.equal(x[2].operands, 'rbp, rsp');
  assert.equal(x[3].mnemonic, 'sub');
  assert.equal(x[3].operands, 'rsp, 0x20');
  assert.equal(x[4].mnemonic, 'lea');
  assert.equal(x[4].operands, 'rax, [rip + 0x10]');
  assert.equal(x[6].mnemonic, 'syscall');
  assert.equal(x[7].mnemonic, 'ret');
  assert.equal(x[8].mnemonic, '.byte');

  // ARM64
  const words = [
    0xa9bf7bfd, // stp x29, x30, [sp, #-0x10]!
    0xd10083ff, // sub sp, sp, #0x20
    0xd2824681, // movz x1, #0x1234
    0xf9000be1, // str x1, [sp, #0x10]
    0xf9400be0, // ldr x0, [sp, #0x10]
    0xd503201f, // nop
    0xd65f03c0, // ret
    0x00000000, // .word
  ];
  const armBuf = Buffer.alloc(words.length * 4 + 1);
  words.forEach((word, idx) => armBuf.writeUInt32LE(word, idx * 4));
  armBuf[words.length * 4] = 0xab;
  const a = hexProMod.disassembleHexSliceWeb(new Uint8Array(armBuf), 'arm64', 0x4000, 32);
  assert.equal(a.length, 9);
  assert.equal(a[0].mnemonic, 'stp');
  assert.equal(a[0].operands, 'x29, x30, [sp, #-0x10]!');
  assert.equal(a[1].mnemonic, 'sub');
  assert.equal(a[1].operands, 'sp, sp, #0x20');
  assert.equal(a[2].mnemonic, 'movz');
  assert.equal(a[2].operands, 'x1, #0x1234');
  assert.equal(a[5].mnemonic, 'nop');
  assert.equal(a[6].mnemonic, 'ret');
  assert.equal(a[7].mnemonic, '.word');
  assert.equal(a[8].mnemonic, '.byte');
});

test('4e. WAV (8/16/24/32/f32) & AIFF waveform diff computes peak/RMS/correlation/diffRegions', () => {
  const sr = 8000;
  const sine1 = makeSine(sr, 0.5, 440, 0.8);
  const wav16A = buildWavBytes({ sampleRate: sr, bitsPerSample: 16, samples: sine1 });
  const wav16B = buildWavBytes({ sampleRate: sr, bitsPerSample: 16, samples: sine1 });

  const eqRes = hexProMod.compareAudioWaveformsWeb(wav16A, wav16B, 'a.wav', 'b.wav', 64);
  assert.equal(eqRes.identical, true);
  assert.equal(eqRes.bins.length, 64);
  assert.equal(eqRes.diffRegions.length, 0);
  assert.ok(eqRes.correlation >= 0.999);
  assert.equal(eqRes.rmsDeltaDb, 0);

  // Half amplitude on right => ~-6.02 dB RMS delta and diffRegions spanning waveform
  const sineHalf = makeSine(sr, 0.5, 440, 0.4);
  const wavF32 = buildWavBytes({ sampleRate: sr, bitsPerSample: 32, formatTag: 3, samples: sineHalf });
  const ampRes = hexProMod.compareAudioWaveformsWeb(wav16A, wavF32, 'loud.wav', 'quiet.wav', 64);
  assert.equal(ampRes.identical, false);
  assert.ok(ampRes.rmsDeltaDb < -5.5 && ampRes.rmsDeltaDb > -6.5);
  assert.ok(ampRes.diffRegions.length >= 1);

  // 8-bit, 24-bit, 32-bit PCM + AIFF big-endian all decode cleanly
  const wav8 = buildWavBytes({ sampleRate: sr, bitsPerSample: 8, samples: sine1 });
  const wav24 = buildWavBytes({ sampleRate: sr, bitsPerSample: 24, samples: sine1 });
  const wav32 = buildWavBytes({ sampleRate: sr, bitsPerSample: 32, samples: sine1 });
  const aiff16 = buildAiff16Bytes(sr, sine1);
  assert.equal(hexProMod.decodeWavBytesWeb(wav8).bitsPerSample, 8);
  assert.equal(hexProMod.decodeWavBytesWeb(wav24).bitsPerSample, 24);
  assert.equal(hexProMod.decodeWavBytesWeb(wav32).bitsPerSample, 32);

  const crossFmt = hexProMod.compareAudioWaveformsWeb(wav16A, aiff16, 'a.wav', 'a.aiff', 48);
  assert.equal(crossFmt.right.format, 'AIFF');
  assert.equal(crossFmt.right.sampleRate, sr);
  assert.equal(crossFmt.identical, true);
});

// ============================================================================
// 5. Stateful 2-Way Sync Planner & Checksum Manifest Generator/Verifier
// ============================================================================

test('5a. Stateful 2-way sync propagates deletions & flags delete-vs-modify and dual-modify conflicts', () => {
  const t0 = 1_700_000_000_000;
  const baselineCompare = {
    leftRoot: '/sync/L',
    rightRoot: '/sync/R',
    leftIsArchive: false,
    rightIsArchive: false,
    entries: [
      {
        relPath: 'deleted_on_right.txt',
        name: 'deleted_on_right.txt',
        parentRel: '',
        depth: 0,
        isDir: false,
        isArchive: false,
        status: 'same',
        left: { fullPath: '/sync/L/deleted_on_right.txt', size: 100, modifiedMs: t0, isDir: false, isArchiveEntry: false },
        right: { fullPath: '/sync/R/deleted_on_right.txt', size: 100, modifiedMs: t0, isDir: false, isArchiveEntry: false },
      },
      {
        relPath: 'del_vs_mod.txt',
        name: 'del_vs_mod.txt',
        parentRel: '',
        depth: 0,
        isDir: false,
        isArchive: false,
        status: 'same',
        left: { fullPath: '/sync/L/del_vs_mod.txt', size: 200, modifiedMs: t0, isDir: false, isArchiveEntry: false },
        right: { fullPath: '/sync/R/del_vs_mod.txt', size: 200, modifiedMs: t0, isDir: false, isArchiveEntry: false },
      },
      {
        relPath: 'dual_mod.txt',
        name: 'dual_mod.txt',
        parentRel: '',
        depth: 0,
        isDir: false,
        isArchive: false,
        status: 'same',
        left: { fullPath: '/sync/L/dual_mod.txt', size: 50, modifiedMs: t0, isDir: false, isArchiveEntry: false },
        right: { fullPath: '/sync/R/dual_mod.txt', size: 50, modifiedMs: t0, isDir: false, isArchiveEntry: false },
      },
      {
        relPath: 'left_only_mod.txt',
        name: 'left_only_mod.txt',
        parentRel: '',
        depth: 0,
        isDir: false,
        isArchive: false,
        status: 'same',
        left: { fullPath: '/sync/L/left_only_mod.txt', size: 60, modifiedMs: t0, isDir: false, isArchiveEntry: false },
        right: { fullPath: '/sync/R/left_only_mod.txt', size: 60, modifiedMs: t0, isDir: false, isArchiveEntry: false },
      },
    ],
    stats: {
      totalItems: 4,
      sameFiles: 4,
      diffFiles: 0,
      leftNewerFiles: 0,
      rightNewerFiles: 0,
      leftOrphanFiles: 0,
      rightOrphanFiles: 0,
      totalLeftBytes: 410,
      totalRightBytes: 410,
      elapsedMs: 1,
    },
  };

  const db = folderMod.buildSyncStateDbFromCompareWeb(baselineCompare);
  assert.equal(db.version, 1);
  assert.equal(Object.keys(db.entries).length, 4);

  const nextCompare = {
    ...baselineCompare,
    entries: [
      // Deleted on right while left stayed unchanged -> deleteLeft!
      {
        relPath: 'deleted_on_right.txt',
        name: 'deleted_on_right.txt',
        parentRel: '',
        depth: 0,
        isDir: false,
        isArchive: false,
        status: 'leftOrphan',
        left: { fullPath: '/sync/L/deleted_on_right.txt', size: 100, modifiedMs: t0 + 500, isDir: false, isArchiveEntry: false },
        right: null,
      },
      // Deleted on left while right was modified -> conflict!
      {
        relPath: 'del_vs_mod.txt',
        name: 'del_vs_mod.txt',
        parentRel: '',
        depth: 0,
        isDir: false,
        isArchive: false,
        status: 'rightOrphan',
        left: null,
        right: { fullPath: '/sync/R/del_vs_mod.txt', size: 240, modifiedMs: t0 + 10_000, isDir: false, isArchiveEntry: false },
      },
      // Both sides modified since baseline -> conflict even though leftNewer!
      {
        relPath: 'dual_mod.txt',
        name: 'dual_mod.txt',
        parentRel: '',
        depth: 0,
        isDir: false,
        isArchive: false,
        status: 'leftNewer',
        left: { fullPath: '/sync/L/dual_mod.txt', size: 70, modifiedMs: t0 + 20_000, isDir: false, isArchiveEntry: false },
        right: { fullPath: '/sync/R/dual_mod.txt', size: 65, modifiedMs: t0 + 10_000, isDir: false, isArchiveEntry: false },
      },
      // Only left modified since baseline -> copyLeftToRight
      {
        relPath: 'left_only_mod.txt',
        name: 'left_only_mod.txt',
        parentRel: '',
        depth: 0,
        isDir: false,
        isArchive: false,
        status: 'leftNewer',
        left: { fullPath: '/sync/L/left_only_mod.txt', size: 90, modifiedMs: t0 + 15_000, isDir: false, isArchiveEntry: false },
        right: { fullPath: '/sync/R/left_only_mod.txt', size: 60, modifiedMs: t0, isDir: false, isArchiveEntry: false },
      },
      // Brand new file created on right -> copyRightToLeft
      {
        relPath: 'brand_new.txt',
        name: 'brand_new.txt',
        parentRel: '',
        depth: 0,
        isDir: false,
        isArchive: false,
        status: 'rightOrphan',
        left: null,
        right: { fullPath: '/sync/R/brand_new.txt', size: 33, modifiedMs: t0 + 15_000, isDir: false, isArchiveEntry: false },
      },
    ],
  };

  const plan = folderMod.planStatefulTwoWaySyncWeb(nextCompare, db);
  const byPath = new Map(plan.items.map((it) => [it.relPath, it]));
  assert.equal(byPath.get('deleted_on_right.txt')?.action, 'deleteLeft');
  assert.equal(byPath.get('del_vs_mod.txt')?.action, 'conflict');
  assert.equal(byPath.get('dual_mod.txt')?.action, 'conflict');
  assert.equal(byPath.get('left_only_mod.txt')?.action, 'copyLeftToRight');
  assert.equal(byPath.get('brand_new.txt')?.action, 'copyRightToLeft');
  assert.equal(plan.deleteLeftCount, 1);
  assert.equal(plan.conflictCount, 2);
  assert.equal(plan.copyToRightCount, 1);
  assert.equal(plan.copyToLeftCount, 1);
});

test('5b. Checksum manifest generator & verifier support SHA-256/MD5/CRC32 & reject traversal', () => {
  const entries = [
    { relPath: 'sub/b.bin', bytes: new Uint8Array([0x00, 0x01, 0x02, 0xff]) },
    { relPath: 'a.txt', bytes: 'hello world' },
  ];

  // SHA-256
  const shaGen = folderMod.generateChecksumManifestWeb(entries, 'sha256');
  assert.equal(shaGen.algorithm, 'sha256');
  assert.equal(shaGen.fileCount, 2);
  assert.ok(
    shaGen.manifestText.includes(
      'b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9  a.txt\n',
    ),
  );
  const shaVerify = folderMod.verifyChecksumManifestWeb(entries, shaGen.manifestText);
  assert.equal(shaVerify.okCount, 2);
  assert.equal(shaVerify.mismatchCount, 0);
  assert.equal(shaVerify.missingCount, 0);
  assert.equal(shaVerify.errorCount, 0);

  // MD5 matches RFC 1321
  const md5Gen = folderMod.generateChecksumManifestWeb(entries, 'MD5');
  assert.ok(md5Gen.manifestText.includes('5eb63bbbe01eeed093cb22bb8f5acdc3  a.txt\n'));
  assert.equal(folderMod.verifyChecksumManifestWeb(entries, md5Gen.manifestText).okCount, 2);

  // CRC32 matches IEEE 802.3
  const crcGen = folderMod.generateChecksumManifestWeb(entries, 'crc-32');
  assert.ok(crcGen.manifestText.includes('0d4a1185  a.txt\n'));
  assert.equal(folderMod.verifyChecksumManifestWeb(entries, crcGen.manifestText).okCount, 2);

  // Mixed verification: ok, mismatch, missing, BSD format, and traversal rejection
  const modifiedEntries = [
    { relPath: 'good.txt', bytes: 'abc' },
    { relPath: 'a.txt', bytes: 'tampered!' },
  ];
  const mixedManifest = [
    '# Checksum manifest',
    '900150983cd24fb0d6963f7d28e17f72  ./good.txt',
    'SHA256 (a.txt) = b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9',
    '0d4a1185 *sub/b.bin',
    'b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9  ../secret.txt',
    'b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9  /etc/passwd',
  ].join('\n');

  const rep = folderMod.verifyChecksumManifestWeb(modifiedEntries, mixedManifest);
  assert.equal(rep.total, 5);
  assert.equal(rep.okCount, 1);
  assert.equal(rep.mismatchCount, 1);
  assert.equal(rep.missingCount, 1);
  assert.equal(rep.errorCount, 2);
  assert.equal(rep.items[0].status, 'ok');
  assert.equal(rep.items[1].status, 'mismatch');
  assert.equal(rep.items[2].status, 'missing');
  assert.equal(rep.items[3].status, 'error');
  assert.equal(rep.items[3].actual, null);
  assert.equal(rep.items[4].status, 'error');
  assert.equal(rep.items[4].actual, null);

  assert.throws(() => folderMod.generateChecksumManifestWeb(entries, 'sha1'));
});
