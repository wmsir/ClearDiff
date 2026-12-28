import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import zlib from 'node:zlib';
import esbuild from 'esbuild';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const UI_ROOT = path.resolve(__dirname, '..');

async function loadTsModule(relPath) {
  const entry = path.join(UI_ROOT, relPath);
  const built = esbuild.buildSync({
    entryPoints: [entry],
    bundle: true,
    format: 'esm',
    platform: 'neutral',
    target: 'es2022',
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

const docs = await loadTsModule('src/utils/documentText.ts');
const pdfVisual = await loadTsModule('src/utils/pdfVisual.ts');

const WORD_XML = `<?xml version="1.0"?>
<w:document>
  <w:body>
    <w:p><w:r><w:t>Hello &amp; Co</w:t></w:r></w:p>
    <w:p><w:r><w:t>Keep</w:t></w:r><w:del><w:r><w:delText>Gone</w:delText></w:r></w:del><w:ins><w:r><w:t>New</w:t></w:r></w:ins></w:p>
    <w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
  </w:body>
</w:document>`;

test('document kind routes office files to text extraction and returns localized notes', () => {
  assert.equal(docs.documentKindFromPath('C:/contracts/A.DOCX'), 'docx');
  assert.equal(docs.documentKindFromPath('C:/contracts/legacy.DOC'), 'doc');
  assert.equal(docs.documentKindFromPath('template.dot'), 'doc');
  assert.equal(docs.documentKindFromPath('slides/deck.PPT'), 'ppt');
  assert.equal(docs.documentKindFromPath('show.pps'), 'ppt');
  assert.equal(docs.documentKindFromPath('theme.pot'), 'ppt');
  assert.equal(docs.documentKindFromPath('/tmp/scan.pdf'), 'pdf');
  assert.equal(docs.documentKindFromPath('notes.txt'), null);
  assert.equal(docs.isDocumentPath('deck.pptx'), true);
  assert.equal(docs.isDocumentPath('legacy.doc'), true);
  assert.equal(docs.isDocumentPath('legacy.ppt'), true);
  assert.equal(docs.plainExportName('Contract.docx'), 'Contract.txt');
  assert.equal(docs.plainExportName('Legacy.doc'), 'Legacy.txt');
  assert.equal(docs.plainExportName('Slides.ppt'), 'Slides.txt');

  const zhDocx = docs.documentExtractionNote('docx', false);
  const enDocx = docs.documentExtractionNote('docx', true);
  assert.match(zhDocx, /Word/);
  assert.match(zhDocx, /只读/);
  assert.match(enDocx, /read-only/i);

  const zhDoc = docs.documentExtractionNote('doc', false);
  const enDoc = docs.documentExtractionNote('doc', true);
  assert.match(zhDoc, /\.doc/);
  assert.match(enDoc, /Legacy Word/i);

  const zhPpt = docs.documentExtractionNote('ppt', false);
  const enPpt = docs.documentExtractionNote('ppt', true);
  assert.match(zhPpt, /\.ppt/);
  assert.match(enPpt, /Legacy PowerPoint/i);

  const enPdf = docs.documentExtractionNote('pdf', true);
  assert.match(enPdf, /PDF text layer/i);
});

test('word xml keeps insertions, drops deletions, aligns cells, and skips <mc:Fallback>', () => {
  const text = docs.normalizeExtracted(docs.extractWordprocessingXml(WORD_XML));
  assert.match(text, /Hello & Co/);
  assert.match(text, /KeepNew/);
  assert.doesNotMatch(text, /Gone/);
  assert.match(text, /A1\tB1/);

  const withAltContent = `<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">
  <w:body>
    <w:p><w:r><w:t>Before</w:t></w:r></w:p>
    <mc:AlternateContent>
      <mc:Choice Requires="wps">
        <w:p><w:r><w:t>SmartArt Unique Title</w:t></w:r></w:p>
      </mc:Choice>
      <mc:Fallback>
        <w:p><w:r><w:t>SmartArt Unique Title</w:t></w:r></w:p>
      </mc:Fallback>
    </mc:AlternateContent>
    <w:p><w:r><w:t>After</w:t></w:r></w:p>
  </w:body>
</w:document>`;
  const altText = docs.normalizeExtracted(docs.extractWordprocessingXml(withAltContent));
  assert.equal(altText.split('SmartArt Unique Title').length - 1, 1);
  assert.match(altText, /Before/);
  assert.match(altText, /After/);
});

test('odf preserves CDATA content and skips tracked deletions', () => {
  const odt = docs.normalizeExtracted(
    docs.extractOdfXml(
      '<office:body><text:p>Hello &amp; Co <![CDATA[x < y & z]]></text:p><text:p><text:deletion><![CDATA[Removed]]></text:deletion>Kept</text:p><text:h>Title</text:h></office:body>',
    ),
  );
  assert.match(odt, /Hello & Co x < y & z/);
  assert.match(odt, /Kept/);
  assert.doesNotMatch(odt, /Removed/);
  assert.match(odt, /Title/);
});

test('rtf handles Chinese \\uc2\\uN\\\'xx fallback, surrogate pairs, and preserves \\fldrslt inside \\field', () => {
  const basic = new TextEncoder().encode('{\\rtf1\\ansi\\ansicpg1252\\uc1 Hello \\u20320? world\\par Next \\{ok\\}}');
  const basicText = docs.normalizeExtracted(docs.extractRtf(basic));
  assert.match(basicText, /Hello/);
  assert.match(basicText, /你/);
  assert.match(basicText, /world/);
  assert.match(basicText, /Next/);
  assert.match(basicText, /\{ok\}/);

  // Chinese RTF with \uc2 and two \'xx hex bytes per character: \u20013 = 中, \u25991 = 文
  const cnRtf = new TextEncoder().encode(
    "{\\rtf1\\ansi\\ansicpg936\\uc2\\u20013\\'d6\\'d0\\u25991\\'ce\\'c4}",
  );
  const cnText = docs.normalizeExtracted(docs.extractRtf(cnRtf));
  assert.equal(cnText, '中文');

  // UTF-16 surrogate pair: U+1F600 😀 = 0xD83D (-10179) + 0xDE00 (-8704)
  const emojiRtf = new TextEncoder().encode(
    '{\\rtf1\\ansi\\uc1 Hi \\u-10179?\\u-8704? !}',
  );
  const emojiText = docs.normalizeExtracted(docs.extractRtf(emojiRtf));
  assert.equal(emojiText, 'Hi 😀 !');

  // Escaped symbol & control word fallback skipping + stop at '}'
  const fallbackRtf = new TextEncoder().encode(
    '{\\rtf1\\ansi\\uc1{\\u20013\\~}{\\u25991\\emdash }{\\u27979}}',
  );
  const fallbackText = docs.normalizeExtracted(docs.extractRtf(fallbackRtf));
  assert.equal(fallbackText, '中文测');

  // \field preserves visible \fldrslt while skipping \fldinst (both \* and plain)
  const fieldRtf = new TextEncoder().encode(
    '{\\rtf1\\ansi Before {\\field{\\*\\fldinst HYPERLINK "https://fwpt.cn"}{\\fldrslt Visible}} and {\\field{\\fldinst PAGE}{\\fldrslt 42}} After}',
  );
  const fieldText = docs.normalizeExtracted(docs.extractRtf(fieldRtf));
  assert.equal(fieldText, 'Before Visible and 42 After');
});

test('uncompressed pdf literal text and balanced TJ arrays with brackets/escaped parens', async () => {
  const pdf = new TextEncoder().encode(
    '%PDF-1.4\nBT (Hello PDF) Tj T* [(Bracket ] and \\(paren\\)) -250 (End)] TJ ET\n%%EOF\n',
  );
  const text = await docs.extractPdfText(pdf);
  assert.match(text, /Hello PDF/);
  assert.match(text, /Bracket \] and \(paren\) End/);
});

test('pdf extracts Chinese via /ToUnicode CMap across mixed uncompressed and FlateDecode streams', async () => {
  const cmapBody = `/CIDInit /ProcSet findresource begin
12 dict begin
begincmap
1 begincodespacerange
<0000> <FFFF>
endcodespacerange
2 beginbfchar
<0003> <4E2D>
<0004> <6587>
endbfchar
2 beginbfrange
<0010> <0012> <4E00>
<0020> <0021> [<6D4B> <8BD5>]
endbfrange
endcmap
end end`;
  const contentBody = 'BT /F1 12 Tf <00030004> Tj T* [<0020> -10 <0021> <00100011>] TJ ET';

  const cmapZlib = zlib.deflateSync(Buffer.from(cmapBody, 'latin1'));
  const contentZlib = zlib.deflateSync(Buffer.from(contentBody, 'latin1'));

  // Pad dictionary over 300 bytes before `stream` to test wide lookback & array filter syntax
  const widePad = '% ' + 'x'.repeat(320) + '\n';
  const parts = [
    Buffer.from('%PDF-1.7\nBT (Cover) Tj ET\n', 'latin1'),
    Buffer.from('1 0 obj << /Type /Page /Resources << /Font << /F1 2 0 R >> >> /Contents 4 0 R >> endobj\n', 'latin1'),
    Buffer.from('2 0 obj << /Type /Font /Subtype /Type0 /ToUnicode 3 0 R >> endobj\n', 'latin1'),
    Buffer.from(`3 0 obj << /Filter [/FlateDecode] /Length ${cmapZlib.length} >>\n${widePad}stream\r\n`, 'latin1'),
    cmapZlib,
    Buffer.from('\r\nendstream\nendobj\n', 'latin1'),
    Buffer.from(`4 0 obj << /Filter /FlateDecode /Length ${contentZlib.length} >>\nstream\n`, 'latin1'),
    contentZlib,
    Buffer.from('\r\nendstream\nendobj\n%%EOF\n', 'latin1'),
  ];
  const pdfBytes = new Uint8Array(Buffer.concat(parts));
  const text = docs.normalizeExtracted(await docs.extractPdfText(pdfBytes));

  // Must include BOTH uncompressed outside text AND FlateDecode Chinese text (no premature early return)
  assert.match(text, /Cover/);
  assert.match(text, /中文/);
  assert.match(text, /测试一丁/);
});

test('pdf rejects decompression bomb stream exceeding 16 MB limit', async () => {
  // 17 MB of zeros compresses to ~17 KB with zlib deflate
  const bombPayload = zlib.deflateSync(Buffer.alloc(17 * 1024 * 1024, 0x41));
  const pdf = new Uint8Array(
    Buffer.concat([
      Buffer.from(`%PDF-1.7\n1 0 obj << /Filter /FlateDecode /Length ${bombPayload.length} >>\nstream\n`, 'latin1'),
      bombPayload,
      Buffer.from('\nendstream\nendobj\n%%EOF\n', 'latin1'),
    ]),
  );
  await assert.rejects(() => docs.extractPdfText(pdf), /safety limit|安全上限/i);
});

// ---------- Legacy Office (.doc / .ppt) CFBF Test Helpers & Tests ----------

function writeU16LE(buf, off, val) {
  buf[off] = val & 0xff;
  buf[off + 1] = (val >>> 8) & 0xff;
}

function writeU32LE(buf, off, val) {
  buf[off] = val & 0xff;
  buf[off + 1] = (val >>> 8) & 0xff;
  buf[off + 2] = (val >>> 16) & 0xff;
  buf[off + 3] = (val >>> 24) & 0xff;
}

function buildTestCfbf(streams) {
  const SECTOR_SIZE = 512;
  const MINI_SECTOR_SIZE = 64;
  const MINI_CUTOFF = 4096;
  const ENDOFCHAIN = 0xfffffffe;
  const FREESECT = 0xffffffff;
  const FATSECT = 0xfffffffd;
  const NOSTREAM = 0xffffffff;

  const sectors = [];
  const fat = [];
  const allocChain = (data) => {
    if (data.length === 0) return ENDOFCHAIN;
    const count = Math.ceil(data.length / SECTOR_SIZE);
    const first = sectors.length;
    for (let i = 0; i < count; i++) {
      const sec = new Uint8Array(SECTOR_SIZE);
      const start = i * SECTOR_SIZE;
      sec.set(data.subarray(start, Math.min(data.length, start + SECTOR_SIZE)), 0);
      sectors.push(sec);
      fat.push(i + 1 < count ? first + i + 1 : ENDOFCHAIN);
    }
    return first;
  };

  // Separate small (<4096) streams into MiniStream/MiniFAT and >=4096 streams into regular FAT
  const miniChunks = [];
  const miniFat = [];
  let miniSectorCursor = 0;
  const streamMeta = [];

  for (const s of streams) {
    const data = s.data instanceof Uint8Array ? s.data : new Uint8Array(s.data);
    if (data.length > 0 && data.length < MINI_CUTOFF) {
      const count = Math.ceil(data.length / MINI_SECTOR_SIZE);
      const startMini = miniSectorCursor;
      const padded = new Uint8Array(count * MINI_SECTOR_SIZE);
      padded.set(data, 0);
      miniChunks.push(padded);
      for (let i = 0; i < count; i++) {
        miniFat.push(i + 1 < count ? startMini + i + 1 : ENDOFCHAIN);
      }
      miniSectorCursor += count;
      streamMeta.push({ name: s.name, startSector: startMini, size: data.length });
    } else {
      const startSect = allocChain(data);
      streamMeta.push({ name: s.name, startSector: startSect, size: data.length });
    }
  }

  let miniStreamStart = ENDOFCHAIN;
  let miniStreamSize = 0;
  let firstMiniFatSector = ENDOFCHAIN;
  let numMiniFatSectors = 0;

  if (miniChunks.length > 0) {
    miniStreamSize = miniChunks.reduce((sum, c) => sum + c.length, 0);
    const miniStreamBuf = new Uint8Array(miniStreamSize);
    let pos = 0;
    for (const c of miniChunks) {
      miniStreamBuf.set(c, pos);
      pos += c.length;
    }
    miniStreamStart = allocChain(miniStreamBuf);

    const miniFatSects = Math.ceil((miniFat.length * 4) / SECTOR_SIZE);
    const miniFatBuf = new Uint8Array(miniFatSects * SECTOR_SIZE);
    miniFatBuf.fill(0xff);
    for (let i = 0; i < miniFat.length; i++) {
      writeU32LE(miniFatBuf, i * 4, miniFat[i]);
    }
    firstMiniFatSector = allocChain(miniFatBuf);
    numMiniFatSectors = miniFatSects;
  }

  // Build Directory Stream (Root Entry + stream entries)
  const dirEntryCount = 1 + streamMeta.length;
  const dirSectors = Math.ceil((dirEntryCount * 128) / SECTOR_SIZE);
  const dirBuf = new Uint8Array(dirSectors * SECTOR_SIZE);
  const writeDirEntry = (idx, name, objectType, leftSib, rightSib, childId, startSector, size) => {
    const base = idx * 128;
    for (let i = 0; i < name.length; i++) {
      writeU16LE(dirBuf, base + i * 2, name.charCodeAt(i));
    }
    writeU16LE(dirBuf, base + name.length * 2, 0);
    writeU16LE(dirBuf, base + 0x40, (name.length + 1) * 2);
    dirBuf[base + 0x42] = objectType;
    dirBuf[base + 0x43] = 1; // black node
    writeU32LE(dirBuf, base + 0x44, leftSib);
    writeU32LE(dirBuf, base + 0x48, rightSib);
    writeU32LE(dirBuf, base + 0x4c, childId);
    writeU32LE(dirBuf, base + 0x74, startSector);
    writeU32LE(dirBuf, base + 0x78, size);
  };

  writeDirEntry(
    0,
    'Root Entry',
    5,
    NOSTREAM,
    NOSTREAM,
    streamMeta.length > 0 ? 1 : NOSTREAM,
    miniStreamStart,
    miniStreamSize,
  );
  for (let i = 0; i < streamMeta.length; i++) {
    const m = streamMeta[i];
    writeDirEntry(
      i + 1,
      m.name,
      2,
      NOSTREAM,
      i + 1 < streamMeta.length ? i + 2 : NOSTREAM,
      NOSTREAM,
      m.startSector,
      m.size,
    );
  }
  const firstDirSector = allocChain(dirBuf);

  // Allocate FAT sectors
  const entriesPerFat = SECTOR_SIZE / 4;
  let numFatSectors = Math.max(1, Math.ceil(sectors.length / entriesPerFat));
  while (Math.ceil((sectors.length + numFatSectors) / entriesPerFat) > numFatSectors) {
    numFatSectors += 1;
  }
  const fatSectorIds = [];
  for (let i = 0; i < numFatSectors; i++) {
    const sid = sectors.length;
    fatSectorIds.push(sid);
    sectors.push(new Uint8Array(SECTOR_SIZE));
    fat.push(FATSECT);
  }
  for (let f = 0; f < numFatSectors; f++) {
    const sec = sectors[fatSectorIds[f]];
    sec.fill(0xff);
    const base = f * entriesPerFat;
    for (let j = 0; j < entriesPerFat; j++) {
      const val = base + j < fat.length ? fat[base + j] : FREESECT;
      writeU32LE(sec, j * 4, val);
    }
  }

  // Build 512-byte CFBF Header
  const header = new Uint8Array(SECTOR_SIZE);
  header.set([0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1], 0);
  writeU16LE(header, 0x18, 0x003e);
  writeU16LE(header, 0x1a, 0x0003); // v3
  writeU16LE(header, 0x1c, 0xfffe); // little-endian
  writeU16LE(header, 0x1e, 9); // 512-byte sectors
  writeU16LE(header, 0x20, 6); // 64-byte mini-sectors
  writeU32LE(header, 0x2c, numFatSectors);
  writeU32LE(header, 0x30, firstDirSector);
  writeU32LE(header, 0x38, MINI_CUTOFF);
  writeU32LE(header, 0x3c, firstMiniFatSector);
  writeU32LE(header, 0x40, numMiniFatSectors);
  writeU32LE(header, 0x44, ENDOFCHAIN);
  writeU32LE(header, 0x48, 0);
  for (let i = 0; i < 109; i++) {
    writeU32LE(header, 0x4c + i * 4, i < fatSectorIds.length ? fatSectorIds[i] : FREESECT);
  }

  const out = new Uint8Array(SECTOR_SIZE * (1 + sectors.length));
  out.set(header, 0);
  for (let i = 0; i < sectors.length; i++) {
    out.set(sectors[i], SECTOR_SIZE * (i + 1));
  }
  return out;
}

function encodeUtf16LE(str) {
  const buf = new Uint8Array(str.length * 2);
  for (let i = 0; i < str.length; i++) {
    writeU16LE(buf, i * 2, str.charCodeAt(i));
  }
  return buf;
}

function encodeAsciiBytes(str) {
  const buf = new Uint8Array(str.length);
  for (let i = 0; i < str.length; i++) {
    buf[i] = str.charCodeAt(i) & 0xff;
  }
  return buf;
}

function buildTestWordDoc({ pieces, encrypted = false, use1Table = true, headerFooterText = '' }) {
  const fibSize = 0x0200;
  const bodyChunks = [];
  const pcdRecords = [];
  const cps = [0];
  let cpCursor = 0;
  let byteCursor = fibSize;

  for (const piece of pieces) {
    const rawBytes = piece.compressed ? encodeAsciiBytes(piece.text) : encodeUtf16LE(piece.text);
    const fcRaw = piece.compressed ? ((byteCursor * 2) | 0x40000000) >>> 0 : byteCursor >>> 0;
    bodyChunks.push(rawBytes);
    pcdRecords.push(fcRaw);
    cpCursor += piece.text.length;
    cps.push(cpCursor);
    byteCursor += rawBytes.length;
  }
  const ccpText = cpCursor;
  if (headerFooterText) {
    const rawBytes = encodeAsciiBytes(headerFooterText);
    const fcRaw = ((byteCursor * 2) | 0x40000000) >>> 0;
    bodyChunks.push(rawBytes);
    pcdRecords.push(fcRaw);
    cpCursor += headerFooterText.length;
    cps.push(cpCursor);
    byteCursor += rawBytes.length;
  }

  // Build Clx with a Prc record (0x01) followed by Pcdt (0x02) + PlcPcd
  const plcLen = cps.length * 4 + pcdRecords.length * 8;
  const prcLen = 1 + 2 + 2; // clxt=0x01, cbGrpprl=2, 2 dummy bytes
  const clx = new Uint8Array(prcLen + 1 + 4 + plcLen);
  clx[0] = 0x01;
  writeU16LE(clx, 1, 2);
  clx[3] = 0xaa;
  clx[4] = 0xbb;
  clx[prcLen] = 0x02;
  writeU32LE(clx, prcLen + 1, plcLen);
  let p = prcLen + 5;
  for (const cp of cps) {
    writeU32LE(clx, p, cp);
    p += 4;
  }
  for (const fcRaw of pcdRecords) {
    writeU16LE(clx, p, 0); // AB
    writeU32LE(clx, p + 2, fcRaw);
    writeU16LE(clx, p + 6, 0); // prm
    p += 8;
  }

  const wordStream = new Uint8Array(byteCursor);
  writeU16LE(wordStream, 0x0000, 0xa5ec); // wIdent
  writeU16LE(wordStream, 0x0002, 0x00c1); // nFib
  const flags = (encrypted ? 0x0100 : 0) | (use1Table ? 0x0200 : 0);
  writeU16LE(wordStream, 0x000a, flags);
  writeU16LE(wordStream, 0x0020, 14); // csw
  writeU16LE(wordStream, 0x003e, 22); // cslw
  writeU32LE(wordStream, 0x004c, ccpText);
  writeU32LE(wordStream, 0x01a2, 0); // fcClx
  writeU32LE(wordStream, 0x01a6, clx.length); // lcbClx

  let wPos = fibSize;
  for (const ch of bodyChunks) {
    wordStream.set(ch, wPos);
    wPos += ch.length;
  }

  return buildTestCfbf([
    { name: 'WordDocument', data: wordStream },
    { name: use1Table ? '1Table' : '0Table', data: clx },
  ]);
}

function buildPptRecord(recVer, recInst, recType, payload) {
  const out = new Uint8Array(8 + payload.length);
  writeU16LE(out, 0, ((recInst & 0x0fff) << 4) | (recVer & 0x0f));
  writeU16LE(out, 2, recType);
  writeU32LE(out, 4, payload.length);
  out.set(payload, 8);
  return out;
}

function concatBytes(arrs) {
  const total = arrs.reduce((s, a) => s + a.length, 0);
  const out = new Uint8Array(total);
  let pos = 0;
  for (const a of arrs) {
    out.set(a, pos);
    pos += a.length;
  }
  return out;
}

test('legacy .doc extracts Chinese UTF-16LE, compressed ANSI, visible field results, and table markers', async () => {
  const docBytes = buildTestWordDoc({
    pieces: [
      { text: '合同正文：第一条\r', compressed: false },
      {
        text: 'See \x13 HYPERLINK "https://fwpt.cn" \x14Visible Link\x15 now!\rA1\x07B1\x07\x07Line2\x0BSoftBreak',
        compressed: true,
      },
    ],
    headerFooterText: 'SECRET HEADER TEXT SHOULD BE EXCLUDED',
  });
  const res = await docs.extractDocumentFromBytes('contract.doc', docBytes);
  assert.equal(res.format, 'doc');
  assert.match(res.text, /合同正文：第一条/);
  assert.match(res.text, /See Visible Link now!/);
  assert.doesNotMatch(res.text, /HYPERLINK/);
  assert.doesNotMatch(res.text, /fwpt\.cn/);
  assert.match(res.text, /A1\tB1/);
  assert.match(res.text, /Line2\nSoftBreak/);
  assert.doesNotMatch(res.text, /SECRET HEADER/);
});

test('encrypted legacy .doc throws descriptive bilingual error', async () => {
  const encDoc = buildTestWordDoc({
    pieces: [{ text: 'Secret', compressed: true }],
    encrypted: true,
  });
  await assert.rejects(
    () => docs.extractDocumentFromBytes('locked.doc', encDoc),
    /Encrypted Word \(\.doc\)|加密 Word \(\.doc\)/,
  );
});

test('disguised RTF-as-.doc and HTML-as-.doc extract body text cleanly', async () => {
  const rtfAsDoc = new TextEncoder().encode(
    "{\\rtf1\\ansi\\ansicpg936\\uc2\\u20013\\'d6\\'d0\\u25991\\'ce\\'c4 \\par Disguised RTF}",
  );
  const rtfRes = await docs.extractDocumentFromBytes('exported.doc', rtfAsDoc);
  assert.equal(rtfRes.format, 'doc');
  assert.match(rtfRes.text, /中文/);
  assert.match(rtfRes.text, /Disguised RTF/);

  const htmlAsDoc = new TextEncoder().encode(
    '<!DOCTYPE html><html><head><title>Hidden</title><style>p{color:red}</style><script>alert("x")</script></head>' +
      '<body><h1>年度报告</h1><p>甲方 &amp; 乙方&nbsp;签字</p><table><tr><td>项目</td><td>金额</td></tr></table></body></html>',
  );
  const htmlRes = await docs.extractDocumentFromBytes('report.doc', htmlAsDoc);
  assert.equal(htmlRes.format, 'doc');
  assert.match(htmlRes.text, /年度报告/);
  assert.match(htmlRes.text, /甲方 & 乙方 签字/);
  assert.match(htmlRes.text, /项目\t金额/);
  assert.doesNotMatch(htmlRes.text, /Hidden|color:red|alert/);
});

test('legacy .ppt extracts 2 slides with Chinese TextCharsAtom and ANSI TextBytesAtom', async () => {
  const masterPlaceholder = buildPptRecord(
    0x0f,
    0,
    0x03f8,
    buildPptRecord(0x00, 0, 0x0fa8, encodeAsciiBytes('Click to edit Master title style')),
  );
  const slide1 = buildPptRecord(
    0x0f,
    0,
    0x03ee,
    // Wrap inside real-world PPDrawing (recVer=0x0, recType=0x040C) -> OfficeArtDgContainer (0xF002) -> ClientTextbox (0xF00D)
    buildPptRecord(
      0x00,
      0,
      0x040c,
      buildPptRecord(
        0x0f,
        0,
        0xf002,
        buildPptRecord(
          0x0f,
          0,
          0xf00d,
          concatBytes([
            buildPptRecord(0x00, 0, 0x0fa0, encodeUtf16LE('第一页：项目概述')),
            buildPptRecord(0x00, 0, 0x0fa8, encodeAsciiBytes('Agenda Item 1\rAgenda Item 2')),
          ]),
        ),
      ),
    ),
  );
  const slide2 = buildPptRecord(
    0x0f,
    0,
    0x03ee,
    buildPptRecord(
      0x0f,
      0,
      0xf00d,
      concatBytes([
        buildPptRecord(0x00, 0, 0x0fa0, encodeUtf16LE('第二页：结论总结')),
        buildPptRecord(0x00, 0, 0x0fa8, encodeAsciiBytes('Thank you!')),
      ]),
    ),
  );
  const pptStream = concatBytes([masterPlaceholder, slide1, slide2]);
  const pptBytes = buildTestCfbf([{ name: 'PowerPoint Document', data: pptStream }]);

  const res = await docs.extractDocumentFromBytes('deck.ppt', pptBytes);
  assert.equal(res.format, 'ppt');
  assert.match(res.text, /--- Slide 1 ---/);
  assert.match(res.text, /第一页：项目概述/);
  assert.match(res.text, /Agenda Item 1\nAgenda Item 2/);
  assert.match(res.text, /--- Slide 2 ---/);
  assert.match(res.text, /第二页：结论总结/);
  assert.match(res.text, /Thank you!/);
  assert.doesNotMatch(res.text, /Master title style/);
});

test('CFBF reader detects FAT chain cycles safely', () => {
  // Build a regular 5120-byte stream (> 4096 mini-stream cutoff) and corrupt its FAT chain into a loop
  const big = new Uint8Array(5120).fill(0x41);
  const cfbf = buildTestCfbf([{ name: 'WordDocument', data: big }]);
  // First FAT sector ID is stored at header offset 0x4C
  const fatSid =
    (cfbf[0x4c] | (cfbf[0x4d] << 8) | (cfbf[0x4e] << 16) | (cfbf[0x4f] << 24)) >>> 0;
  const fatOff = (fatSid + 1) * 512;
  // Sector 0 normally points to 1; point sector 1 back to 0 to create a 0 -> 1 -> 0 cycle
  writeU32LE(cfbf, fatOff + 1 * 4, 0);
  const reader = docs.parseCfbf(cfbf);
  assert.throws(() => reader.getStream('WordDocument'), /Cycle|循环/);
});

test('shared cross-engine golden fixtures match expected.json identically to Rust engine', async () => {
  const fixturesDir = path.resolve(UI_ROOT, '..', 'tests', 'fixtures', 'documents');
  const expected = JSON.parse(fs.readFileSync(path.join(fixturesDir, 'expected.json'), 'utf8'));
  const names = Object.keys(expected);
  assert.ok(names.length >= 5);

  for (const fileName of names) {
    const spec = expected[fileName];
    const bytes = new Uint8Array(fs.readFileSync(path.join(fixturesDir, fileName)));
    const res = await docs.extractDocumentFromBytes(fileName, bytes);
    assert.ok(res, `JS engine did not recognize fixture ${fileName}`);
    if (typeof spec.exactNormalized === 'string') {
      assert.equal(res.text, spec.exactNormalized, `JS exactNormalized mismatch on ${fileName}`);
    }
    for (const needle of spec.mustContain || []) {
      assert.ok(
        res.text.includes(needle),
        `JS output for ${fileName} missing "${needle}"; got:\n${res.text}`,
      );
    }
    for (const forbidden of spec.mustNotContain || []) {
      assert.ok(
        !res.text.includes(forbidden),
        `JS output for ${fileName} unexpectedly contained "${forbidden}"`,
      );
    }
  }
});

test('sha256Hex matches Node crypto SHA-256 across empty, ASCII, and CJK payloads', () => {
  for (const sample of ['', 'ClearDiff', '明镜比对 rich diff 2026', 'x'.repeat(200)]) {
    const bytes = new TextEncoder().encode(sample);
    const expected = crypto.createHash('sha256').update(bytes).digest('hex');
    assert.equal(docs.sha256Hex(bytes), expected);
  }
});

test('rich OOXML formatting, merged cells, and embedded media match rich_expected.json identically across engines', async () => {
  const fixturesDir = path.resolve(UI_ROOT, '..', 'tests', 'fixtures', 'documents');
  const expected = JSON.parse(fs.readFileSync(path.join(fixturesDir, 'rich_expected.json'), 'utf8'));

  for (const [fileName, spec] of Object.entries(expected)) {
    const bytes = new Uint8Array(fs.readFileSync(path.join(fixturesDir, fileName)));
    if (spec.expectError) {
      await assert.rejects(() => docs.extractDocumentFromBytes(fileName, bytes));
      continue;
    }

    if (typeof spec.plainExact === 'string') {
      const plain = await docs.extractDocumentFromBytes(fileName, bytes);
      assert.ok(plain, `plain extraction returned null for ${fileName}`);
      assert.equal(plain.text, spec.plainExact, `plainExact mismatch on ${fileName}`);
    }

    if (typeof spec.richExact === 'string') {
      const rich = await docs.extractDocumentFromBytes(fileName, bytes, {
        includeFormatting: true,
        includeMediaManifest: true,
      });
      assert.ok(rich, `rich extraction returned null for ${fileName}`);
      assert.equal(rich.text, spec.richExact, `richExact mismatch on ${fileName}`);
      for (const forbidden of spec.mustNotContain || []) {
        assert.ok(
          !rich.text.includes(forbidden),
          `rich output for ${fileName} unexpectedly contained "${forbidden}"`,
        );
      }
    }
  }
});

test('rich OOXML formatting handles half-point sizes, inline style resets, and independent toggles', async () => {
  const richXml = `<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:pPr><w:pStyle w:val="Heading2"/><w:jc w:val="right"/><w:rPr><w:b/></w:rPr></w:pPr>
      <w:r><w:rPr><w:b/><w:sz w:val="21"/></w:rPr><w:t>Section</w:t></w:r>
      <w:r><w:t> Plain</w:t></w:r>
    </w:p>
  </w:body>
</w:document>`;
  const plainOut = docs.normalizeExtracted(docs.extractWordprocessingXml(richXml));
  assert.equal(plainOut, 'Section Plain');

  const richOut = docs.normalizeExtracted(
    docs.extractWordprocessingXml(richXml, { includeFormatting: true }),
  );
  assert.equal(richOut, '[H2] [Align: right] [Style: bold, size=10.5pt] Section [/Style] Plain');

  // Ensure media-only toggle on rich_contract.docx omits formatting annotations while keeping media lines
  const fixturesDir = path.resolve(UI_ROOT, '..', 'tests', 'fixtures', 'documents');
  const docxBytes = new Uint8Array(fs.readFileSync(path.join(fixturesDir, 'rich_contract.docx')));
  const mediaOnly = await docs.extractDocumentFromBytes('rich_contract.docx', docxBytes, {
    includeFormatting: false,
    includeMediaManifest: true,
  });
  assert.ok(mediaOnly);
  assert.doesNotMatch(mediaOnly.text, /\[H1\]|\[Style:/);
  assert.match(mediaOnly.text, /--- Embedded Media ---/);
  assert.match(mediaOnly.text, /\[Media\] word\/media\/logo\.png \(\d+B, sha256=[0-9a-f]{16}\)/);
  assert.match(mediaOnly.text, /\[Media\] word\/media\/seal\.png \(\d+B, sha256=[0-9a-f]{16}\)/);
});

test('pdfVisual computes RGBA pixel diffs, changed regions, and blend modes accurately', () => {
  const makeSolid = (w, h, r, g, b) => {
    const data = new Uint8ClampedArray(w * h * 4);
    for (let i = 0; i < w * h; i++) {
      data[i * 4] = r;
      data[i * 4 + 1] = g;
      data[i * 4 + 2] = b;
      data[i * 4 + 3] = 255;
    }
    return { width: w, height: h, data };
  };

  const a = makeSolid(40, 40, 255, 255, 255);
  const b = makeSolid(40, 40, 255, 255, 255);
  const same = pdfVisual.computeRgbaVisualDiff(a, b);
  assert.equal(same.changedPixels, 0);
  assert.equal(same.changedPercent, 0);
  assert.equal(same.regions.length, 0);

  // Paint a 10x10 dark ink block on right buffer (100 / 1600 = 6.25%)
  for (let y = 5; y < 15; y++) {
    for (let x = 5; x < 15; x++) {
      const off = (y * 40 + x) * 4;
      b.data[off] = 10;
      b.data[off + 1] = 10;
      b.data[off + 2] = 10;
    }
  }
  const diffRes = pdfVisual.computeRgbaVisualDiff(a, b, { mode: 'diff', threshold: 18 });
  assert.equal(diffRes.changedPixels, 100);
  assert.equal(diffRes.changedPercent, 6.25);
  assert.equal(diffRes.regions.length, 1);
  assert.equal(diffRes.regions[0].changedPixels, 100);
  // Changed pixel at (5,5) is highlighted crimson red (220, 38, 38)
  const changedOff = (5 * 40 + 5) * 4;
  assert.equal(diffRes.rgba[changedOff], 220);
  assert.equal(diffRes.rgba[changedOff + 1], 38);
  assert.equal(diffRes.rgba[changedOff + 2], 38);

  const overlay = pdfVisual.computeRgbaVisualDiff(a, b, { mode: 'overlay' });
  assert.equal(overlay.changedPixels, 100);

  const onion = pdfVisual.computeRgbaVisualDiff(a, b, { mode: 'onion', onionAlpha: 0.5 });
  assert.equal(onion.width, 40);
  assert.equal(onion.rgba[changedOff], Math.round(255 * 0.5 + 10 * 0.5));

  const sbs = pdfVisual.computeRgbaVisualDiff(a, b, { mode: 'side-by-side' });
  assert.equal(sbs.width, 82); // 40 + 2px separator + 40
  assert.equal(sbs.height, 40);
});

test('pdfVisual inspects PDF pages, renders fallback SVG previews, and flags encrypted/malformed PDFs', async () => {
  const fixturesDir = path.resolve(UI_ROOT, '..', 'tests', 'fixtures', 'documents');
  const samplePdf = new Uint8Array(fs.readFileSync(path.join(fixturesDir, 'sample_text.pdf')));
  const encPdf = new Uint8Array(fs.readFileSync(path.join(fixturesDir, 'encrypted_sample.pdf')));
  const badPdf = new Uint8Array(fs.readFileSync(path.join(fixturesDir, 'malformed_sample.pdf')));

  const info = pdfVisual.inspectPdfPagesLite(samplePdf);
  assert.equal(info.pageCount, 1);
  assert.equal(info.isEncrypted, false);

  const preview = await pdfVisual.renderPdfPageFallbackSvg(samplePdf, 0, 144);
  assert.equal(preview.pageNumber, 1);
  assert.equal(preview.hasTextLayer, true);
  assert.match(preview.dataUrl, /^data:image\/svg\+xml;base64,/);
  assert.match(preview.svgMarkup, /ClearDiff Golden Fixture/);

  const cmpSame = await pdfVisual.comparePdfPagesFallbackVisual(samplePdf, samplePdf, 0, 144);
  assert.equal(cmpSame.visualIdentical, true);
  assert.equal(cmpSame.dimensionsMatch, true);

  const encInfo = pdfVisual.inspectPdfPagesLite(encPdf);
  assert.equal(encInfo.isEncrypted, true);
  await assert.rejects(
    () => pdfVisual.renderPdfPageFallbackSvg(encPdf, 0),
    /CLEARDIFF_PDF_ENCRYPTED/,
  );

  assert.throws(() => pdfVisual.inspectPdfPagesLite(badPdf), /Malformed|损坏/);
});
