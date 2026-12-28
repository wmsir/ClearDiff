import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import path from 'node:path';
import zlib from 'node:zlib';
import { fileURLToPath } from 'node:url';
import esbuild from 'esbuild';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const UI_ROOT = path.resolve(__dirname, '..');

async function loadTsModule(relPath) {
  const entry = path.join(UI_ROOT, relPath);
  const built = esbuild.buildSync({
    entryPoints: [entry],
    bundle: true,
    format: 'esm',
    platform: 'node',
    target: 'es2022',
    define: {
      __APP_VERSION__: '"1.1.0-test"',
    },
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

const web = await loadTsModule('src/api/webEngine.ts');
const zip = await loadTsModule('src/api/zipXlsxWeb.ts');
const ipc = await loadTsModule('src/api/ipc.ts');

const BASE_DIFF_OPTS = {
  ignoreCase: false,
  whitespace: 'exact',
  ignoreBlankLines: false,
  ignoreLineEndings: true,
  ignoreComments: false,
  unimportantRegexes: [],
  algorithm: 'myers',
  computeInline: false,
};

const BASE_FOLDER_OPTS = {
  criteria: 'binary',
  timestampToleranceSecs: 2,
  includeMasks: [],
  excludeMasks: [],
  ignoreEmptyDirs: false,
  followSymlinks: false,
  maxDepth: null,
  textRules: BASE_DIFF_OPTS,
  detectRenames: false,
};

test('Myers O(ND) diff produces exact non-approximate diff on 3,000-line file with distant edits', () => {
  const leftLines = Array.from({ length: 3000 }, (_, i) => `line-${i + 1}: payload-${i * 7}`);
  const rightLines = leftLines.slice();
  rightLines[14] = 'line-15: EDITED_TOP';
  rightLines[2984] = 'line-2985: EDITED_BOTTOM';
  rightLines.splice(1500, 0, 'inserted-at-middle');

  const diff = web.diffTextsWeb(leftLines.join('\n'), rightLines.join('\n'), BASE_DIFF_OPTS);
  assert.equal(Boolean(diff.approximate), false);
  assert.equal(diff.stats.sameLines, 2998);
  assert.equal(diff.stats.changedLines, 2);
  assert.equal(diff.stats.rightOnlyLines, 1);
  assert.equal(diff.stats.leftOnlyLines, 0);
  assert.equal(diff.hunks.length, 3);

  // Verify exact reconstruction from diff rows
  const rebuiltLeft = diff.rows.filter((r) => r.leftText != null).map((r) => r.leftText);
  const rebuiltRight = diff.rows.filter((r) => r.rightText != null).map((r) => r.rightText);
  assert.deepEqual(rebuiltLeft, leftLines);
  assert.deepEqual(rebuiltRight, rightLines);
});

test('Patience diff and randomized Myers stress test preserve exact reconstruction', () => {
  const leftLines = Array.from({ length: 2500 }, (_, i) => `fn item_${i}() { return ${i}; }`);
  const rightLines = leftLines.slice();
  rightLines[5] = 'fn item_5() { return 555; }';
  rightLines.splice(1200, 2);
  rightLines.splice(2400, 0, 'fn added_tail() {}');

  const patienceDiff = web.diffTextsWeb(leftLines.join('\n'), rightLines.join('\n'), {
    ...BASE_DIFF_OPTS,
    algorithm: 'patience',
  });
  assert.equal(Boolean(patienceDiff.approximate), false);
  assert.deepEqual(
    patienceDiff.rows.filter((r) => r.leftText != null).map((r) => r.leftText),
    leftLines,
  );
  assert.deepEqual(
    patienceDiff.rows.filter((r) => r.rightText != null).map((r) => r.rightText),
    rightLines,
  );

  // Deterministic PRNG stress test over 50 random pairs (including edge cases)
  let seed = 0x12345678;
  const rand = () => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return seed / 0x100000000;
  };
  const alphabet = ['a', 'b', 'c', 'd', 'e', 'f', 'g'];
  for (let trial = 0; trial < 50; trial++) {
    const n = Math.floor(rand() * 40);
    const m = Math.floor(rand() * 40);
    const a = Array.from({ length: n }, () => alphabet[Math.floor(rand() * alphabet.length)]);
    const b = Array.from({ length: m }, () => alphabet[Math.floor(rand() * alphabet.length)]);
    const res = web.diffTextsWeb(a.join('\n'), b.join('\n'), BASE_DIFF_OPTS);
    assert.equal(Boolean(res.approximate), false);
    assert.deepEqual(
      res.rows.filter((r) => r.leftText != null).map((r) => r.leftText),
      a,
    );
    assert.deepEqual(
      res.rows.filter((r) => r.rightText != null).map((r) => r.rightText),
      b,
    );
  }
});

test('3-way merge on 3,000-line file auto-merges distant non-overlapping edits cleanly', () => {
  const base = Array.from({ length: 3000 }, (_, i) => `row_${i + 1}`);
  const left = base.slice();
  const right = base.slice();
  left[9] = 'row_10_LEFT';
  right[2989] = 'row_2990_RIGHT';

  const merged = web.mergeThreeWayWeb(left.join('\n'), base.join('\n'), right.join('\n'));
  assert.equal(merged.conflictCount, 0);
  assert.equal(merged.autoMergedCount, 2);
  const lines = merged.mergedText.split('\n');
  assert.equal(lines.length, 3000);
  assert.equal(lines[9], 'row_10_LEFT');
  assert.equal(lines[2989], 'row_2990_RIGHT');
});

test('isProbablyBinary detects NUL and >30% control bytes while allowing UTF-16 BOM and CJK text', async () => {
  assert.equal(web.isProbablyBinary(new Uint8Array()), false);
  assert.equal(web.isProbablyBinary(new TextEncoder().encode('Hello 世界\r\nLine 2\tOK\n')), false);
  // UTF-16 LE BOM with embedded NUL bytes must NOT be treated as binary
  assert.equal(web.isProbablyBinary(new Uint8Array([0xff, 0xfe, 0x41, 0x00, 0x42, 0x00])), false);
  // UTF-16 BE BOM with embedded NUL bytes must NOT be treated as binary
  assert.equal(web.isProbablyBinary(new Uint8Array([0xfe, 0xff, 0x00, 0x41, 0x00, 0x42])), false);
  // Binary PNG header with NUL bytes
  assert.equal(
    web.isProbablyBinary(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00])),
    true,
  );
  // >30% non-printable control characters without NUL
  const ctrlBuf = new Uint8Array(100).fill(0x41);
  for (let i = 0; i < 35; i++) ctrlBuf[i] = 0x07;
  assert.equal(web.isProbablyBinary(ctrlBuf), true);

  // readTextFileWeb returns isBinary: true and empty content for binary demo file
  const binDoc = await web.readTextFileWeb('demo://hex/firmware_v1.bin');
  assert.equal(binDoc.isBinary, true);
  assert.equal(binDoc.content, '');
  assert.equal(binDoc.readOnly, true);
});

test('decodeTextWithEncoding auto-detects GB18030/GBK on non-UTF-8 Chinese bytes', () => {
  const utf8Res = web.decodeTextWithEncoding(new TextEncoder().encode('你好世界'));
  assert.equal(utf8Res.encoding, 'UTF-8');
  assert.equal(utf8Res.text, '你好世界');

  // GB18030 / GBK bytes for "中文测试"
  const gbkBytes = new Uint8Array([0xd6, 0xd0, 0xce, 0xc4, 0xb2, 0xe2, 0xca, 0xd4]);
  const autoRes = web.decodeTextWithEncoding(gbkBytes);
  assert.equal(autoRes.encoding, 'GB18030');
  assert.equal(autoRes.text, '中文测试');

  const explicitAuto = web.decodeTextWithEncoding(gbkBytes, 'auto');
  assert.equal(explicitAuto.encoding, 'GB18030');
  assert.equal(explicitAuto.text, '中文测试');
});

test('saveTextFileWeb and executeFolderMergeWeb block overwriting .docx/.pdf containers', async () => {
  await assert.rejects(
    () => web.saveTextFileWeb('demo://docs/contract.docx', 'plain text', 'UTF-8', 'LF', false),
    /Cannot overwrite|不能把提取出的纯文本覆盖/,
  );
  await assert.rejects(
    () => web.saveTextFileWeb('/tmp/spec.pdf', 'plain text', 'UTF-8', 'LF', false),
    /Cannot overwrite|不能把提取出的纯文本覆盖/,
  );

  const report = await web.executeFolderMergeWeb(
    {
      leftRoot: 'demo://doc-merge-l',
      baseRoot: 'demo://doc-merge-b',
      rightRoot: 'demo://doc-merge-r',
      permanentDelete: false,
      stats: {
        totalFiles: 1,
        unchanged: 0,
        changedLeft: 0,
        changedRight: 0,
        changedBothSame: 0,
        conflicts: 1,
        addedLeft: 0,
        addedRight: 0,
        addedBothSame: 0,
        deletedLeft: 0,
        deletedRight: 0,
        deletedBoth: 0,
        autoMergeableConflicts: 0,
        elapsedMs: 0,
      },
      entries: [
        {
          relPath: 'contract.docx',
          name: 'contract.docx',
          parentRel: '',
          depth: 0,
          isDir: false,
          status: 'conflict',
          action: 'mergeText',
          left: { fullPath: 'demo://doc-merge-l/contract.docx', size: 10, modifiedMs: 1, isDir: false, isArchiveEntry: false },
          base: { fullPath: 'demo://doc-merge-b/contract.docx', size: 10, modifiedMs: 1, isDir: false, isArchiveEntry: false },
          right: { fullPath: 'demo://doc-merge-r/contract.docx', size: 10, modifiedMs: 1, isDir: false, isArchiveEntry: false },
          isText: false,
          autoMergeable: false,
          detail: null,
        },
      ],
    },
    'demo://doc-merge-out',
  );
  assert.equal(report.writtenFiles, 0);
  assert.equal(report.conflicts.length, 1);
  assert.equal(report.conflicts[0].isText, false);
});

test('zipXlsxWeb recognizes .apk and .aar as ZIP archives', () => {
  assert.equal(zip.isZipArchivePath('/builds/app-release.apk'), true);
  assert.equal(zip.isZipArchivePath('libs/sdk-core.aar'), true);
  assert.equal(zip.isZipArchivePath('entry-default.hap'), true);
  assert.equal(zip.isZipArchivePath('archive.apk!/classes.dex'), false);
});

test('compareFoldersWeb detects exact and high-similarity renames when detectRenames is true', async () => {
  const enc = (s) => new TextEncoder().encode(s);
  await web.writeRawBytesWeb('demo://ren-l/old_dir/exact.txt', enc('identical file payload 12345'), false);
  await web.writeRawBytesWeb('demo://ren-r/new_dir/moved_exact.txt', enc('identical file payload 12345'), false);

  const baseDoc = Array.from({ length: 10 }, (_, i) => `export const VAL_${i} = ${i};`).join('\n');
  const editedDoc = baseDoc.replace('VAL_9 = 9', 'VAL_9 = 999');
  await web.writeRawBytesWeb('demo://ren-l/service_old.ts', enc(baseDoc), false);
  await web.writeRawBytesWeb('demo://ren-r/service_new.ts', enc(editedDoc), false);

  const offRes = await web.compareFoldersWeb('demo://ren-l', 'demo://ren-r', {
    ...BASE_FOLDER_OPTS,
    detectRenames: false,
  });
  assert.equal(offRes.stats.renamedFiles, 0);

  const onRes = await web.compareFoldersWeb('demo://ren-l', 'demo://ren-r', {
    ...BASE_FOLDER_OPTS,
    detectRenames: true,
  });
  assert.equal(onRes.stats.renamedFiles, 2);
  const byRel = new Map(onRes.entries.map((e) => [e.relPath, e]));
  assert.equal(byRel.get('old_dir/exact.txt').status, 'renamed');
  assert.equal(byRel.get('old_dir/exact.txt').pairedRelPath, 'new_dir/moved_exact.txt');
  assert.equal(byRel.get('new_dir/moved_exact.txt').status, 'renamed');
  assert.equal(byRel.get('new_dir/moved_exact.txt').pairedRelPath, 'old_dir/exact.txt');
  assert.equal(byRel.get('service_old.ts').status, 'renamed');
  assert.equal(byRel.get('service_old.ts').pairedRelPath, 'service_new.ts');
});

test('StreamingSha256 matches Node crypto and findDuplicateFilesWeb hashes >64 MB files via slices', async () => {
  for (const sample of ['', 'abc', 'a'.repeat(55), 'b'.repeat(64), 'c'.repeat(130)]) {
    const expected = crypto.createHash('sha256').update(sample, 'utf8').digest('hex');
    const hasher = new web.StreamingSha256();
    const bytes = new TextEncoder().encode(sample);
    // Feed in uneven chunks (3 bytes at a time)
    for (let i = 0; i < bytes.length; i += 3) {
      hasher.update(bytes.subarray(i, i + 3));
    }
    assert.equal(hasher.digestHex(), expected);
  }

  // Mock a HarmonyOS bridge with two 70 MB identical files + one 70 MB different file
  // where `readFileBase64` throws (>64 MB cap) so only streaming slice reads succeed!
  const BIG_SIZE = 70 * 1024 * 1024;
  const makeChunk = (offset, length, fillByte) => {
    const buf = Buffer.alloc(length, fillByte);
    if (offset === 0 && length >= 4) buf.writeUInt32BE(fillByte, 0);
    return buf.toString('base64');
  };
  const prevWindow = globalThis.window;
  globalThis.window = {
    __CLEARDIFF_HARMONY__: {
      getPlatform: () => 'harmonyos-pc',
      getAppVersion: () => '1.1.0',
      readStorage: () => '',
      writeStorage: () => true,
      pickFile: async () => '',
      pickFolder: async () => '',
      saveFile: async () => '',
      readFileBase64: async () => {
        throw new Error('File exceeds 64 MB full-read cap');
      },
      statFileJson: async () => JSON.stringify({ size: BIG_SIZE, modifiedMs: 1000, isDir: false }),
      readFileSliceBase64: async (p, offset, length) => {
        const fill = p.endsWith('diff.bin') ? 0x22 : 0x11;
        return makeChunk(offset, Math.min(length, BIG_SIZE - offset), fill);
      },
      writeFileBase64: async () => false,
      listDirectoryJson: async () =>
        JSON.stringify([
          { relPath: 'dupA.bin', fullPath: '/mock/dupA.bin', size: BIG_SIZE, modifiedMs: 1000, isDir: false },
          { relPath: 'dupB.bin', fullPath: '/mock/dupB.bin', size: BIG_SIZE, modifiedMs: 1000, isDir: false },
          { relPath: 'diff.bin', fullPath: '/mock/diff.bin', size: BIG_SIZE, modifiedMs: 1000, isDir: false },
        ]),
      copyFile: async () => false,
      deletePath: async () => false,
      openExternalUrl: async () => false,
      windowAction: async () => {},
    },
  };
  try {
    const groups = await web.findDuplicateFilesWeb('/mock');
    assert.equal(groups.length, 1);
    assert.equal(groups[0].size, BIG_SIZE);
    assert.deepEqual(groups[0].paths, ['/mock/dupA.bin', '/mock/dupB.bin']);
    assert.equal(groups[0].sha256.length, 64);
  } finally {
    if (prevWindow === undefined) delete globalThis.window;
    else globalThis.window = prevWindow;
  }
});

test('exportTableDiffHtmlWeb renders rightOnly ignored cells and HTML exports support light/dark/print', () => {
  const tblHtml = web.exportTableDiffHtmlWeb(
    {
      headers: ['ID', 'IgnoredNote'],
      leftSheets: [],
      rightSheets: [],
      rows: [
        {
          rowIndex: 0,
          leftRowNo: null,
          rightRowNo: 1,
          status: 'rightOnly',
          keyLabel: 'R1',
          cells: [
            { left: null, right: 'R1', equal: false },
            { left: null, right: 'RightIgnoredValue', equal: true },
          ],
        },
      ],
      stats: { totalRows: 1, sameRows: 0, diffRows: 0, leftOnlyRows: 0, rightOnlyRows: 1, diffCells: 1 },
    },
    'L.csv',
    'R.csv',
    false,
  );
  assert.match(tblHtml, /RightIgnoredValue/);

  const diff = web.diffTextsWeb('alpha\nbeta', 'alpha\ngamma', { ...BASE_DIFF_OPTS, computeInline: true });
  const textHtml = web.exportTextHtmlWeb('Text Report', 'a.txt', 'b.txt', diff);
  assert.match(textHtml, /prefers-color-scheme:dark/);
  assert.match(textHtml, /@media print/);
  assert.match(textHtml, /class="summary"/);
  assert.match(textHtml, /<mark>/);

  const gitCmp = web.compareGitRefsWeb('demo://git/cleardiff-demo', 'HEAD~1', 'HEAD');
  const gitHtml = web.exportGitDiffHtmlWeb('demo://git/cleardiff-demo', gitCmp);
  assert.match(gitHtml, /prefers-color-scheme:dark/);
  assert.match(gitHtml, /@media print/);
  assert.match(gitHtml, /class="summary"/);
});

test('ipc maps Harmony cancel error codes cleanly to null and localizes dialog titles', async () => {
  const seenTitles = [];
  const prevWindow = globalThis.window;
  globalThis.window = {
    __CLEARDIFF_HARMONY__: {
      getPlatform: () => 'harmonyos-pc',
      getAppVersion: () => '1.1.0',
      readStorage: () => '',
      writeStorage: () => true,
      pickFile: async (title) => {
        seenTitles.push(title);
        const err = new Error('User cancelled document picker');
        err.code = '13900042';
        throw err;
      },
      pickFolder: async (title) => {
        seenTitles.push(title);
        const err = new Error('Operation cancelled');
        err.code = '14000011';
        throw err;
      },
      saveFile: async () => {
        const err = new Error('User cancel');
        err.code = '13900042';
        throw err;
      },
      readFileBase64: async () => '',
      writeFileBase64: async () => false,
      listDirectoryJson: async () => '[]',
      copyFile: async () => false,
      deletePath: async () => false,
      openExternalUrl: async () => false,
      windowAction: async () => {},
    },
  };
  try {
    assert.equal(await ipc.pickFile(), null);
    assert.equal(await ipc.pickFolder(), null);
    assert.equal(await ipc.saveBinaryDataUrl('diff.png', 'data:image/png;base64,AAAA'), null);
    assert.ok(
      ['Select File', '选择文件', '選擇檔案'].includes(seenTitles[0]),
      `unexpected localized file picker title: ${seenTitles[0]}`,
    );
    assert.ok(
      ['Select Folder', '选择文件夹', '選擇資料夾'].includes(seenTitles[1]),
      `unexpected localized folder picker title: ${seenTitles[1]}`,
    );
  } finally {
    if (prevWindow === undefined) delete globalThis.window;
    else globalThis.window = prevWindow;
  }
});

test('readTextFileWeb populates localized extractionNote for documents and pure browser save triggers Blob download', async () => {
  // Store a valid RTF document in demo storage and read it via readTextFileWeb
  const rtfBytes = new TextEncoder().encode("{\\rtf1\\ansi\\ansicpg936\\uc2\\u20013\\'d6\\'d0}");
  await web.writeRawBytesWeb('demo://docs/sample.rtf', rtfBytes, false);
  const doc = await web.readTextFileWeb('demo://docs/sample.rtf');
  assert.equal(doc.sourceFormat, 'rtf');
  assert.equal(doc.content, '中');
  assert.equal(doc.readOnly, true);
  assert.equal(doc.isBinary, false);
  assert.ok(doc.extractionNote && doc.extractionNote.length > 0);
  assert.match(doc.extractionNote, /RTF/);

  // Pure browser mode (neither Tauri nor Harmony): saveFileDialog + saveTextFileWeb triggers Blob download
  const downloads = [];
  const prevDoc = globalThis.document;
  const prevCreateObj = URL.createObjectURL;
  const prevRevokeObj = URL.revokeObjectURL;
  URL.createObjectURL = (blob) => {
    downloads.push({ size: blob.size, type: blob.type });
    return 'blob:mock-download';
  };
  URL.revokeObjectURL = () => {};
  globalThis.document = {
    body: {
      appendChild() {},
      removeChild() {},
    },
    createElement() {
      return {
        href: '',
        download: '',
        style: {},
        click() {
          downloads[downloads.length - 1].download = this.download;
        },
      };
    },
  };
  try {
    const picked = await ipc.saveFileDialog('Save', 'merged.txt');
    assert.equal(picked, 'merged.txt');
    const stats = await web.saveTextFileWeb(picked, 'hello browser', 'UTF-8', 'LF', false);
    assert.equal(stats.path, 'merged.txt');
    assert.equal(downloads.length, 1);
    assert.equal(downloads[0].download, 'merged.txt');
    assert.equal(downloads[0].size, 13);
  } finally {
    URL.createObjectURL = prevCreateObj;
    URL.revokeObjectURL = prevRevokeObj;
    if (prevDoc === undefined) delete globalThis.document;
    else globalThis.document = prevDoc;
  }
});

test('detectSessionKindWeb routes legacy .doc/.ppt and .pdf pairs to textCompare and save blocks overwrite', async () => {
  assert.equal(web.detectSessionKindWeb('notes.txt', 'contract.doc'), 'textCompare');
  assert.equal(web.detectSessionKindWeb('notes.txt', 'deck.ppt'), 'textCompare');
  assert.equal(web.detectSessionKindWeb('notes.txt', 'contract.pdf'), 'textCompare');
  assert.equal(web.detectSessionKindWeb('contract.doc', 'notes.txt'), 'textCompare');
  assert.equal(web.detectSessionKindWeb('deck.ppt', 'other.ppt'), 'textCompare');

  await assert.rejects(
    () => web.saveTextFileWeb('demo://docs/legacy.doc', 'plain text', 'UTF-8', 'LF', false),
    /Cannot overwrite|不能把提取出的纯文本覆盖/,
  );
  await assert.rejects(
    () => web.saveTextFileWeb('demo://docs/slides.ppt', 'plain text', 'UTF-8', 'LF', false),
    /Cannot overwrite|不能把提取出的纯文本覆盖/,
  );
});

test('compareFoldersWeb rulesBased compares document body text and falls back to binary on extraction failure', async () => {
  const enc = (s) => new TextEncoder().encode(s);

  // 1. Two RTF files with different metadata/raw bytes but identical body text -> 'same'
  const rtfLeft = enc('{\\rtf1\\ansi{\\info{\\author Alice}}Contract Body Line 1\\par Line 2}');
  const rtfRight = enc('{\\rtf1\\ansi{\\fonttbl{\\f0 Arial;}}{\\info{\\author Bob}}Contract Body Line 1\\par Line 2}');
  await web.writeRawBytesWeb('demo://doc-rules-l/same_body.rtf', rtfLeft, false);
  await web.writeRawBytesWeb('demo://doc-rules-r/same_body.rtf', rtfRight, false);

  // 2. Two disguised HTML-as-.doc files with different styles/raw bytes and differing body text -> diff / newer
  const docDiffLeft = enc('<html><head><style>body{color:black}</style></head><body><p>Clause A</p><p>Amount: 100</p></body></html>');
  const docDiffRight = enc('<html><head><style>body{color:blue}</style></head><body><p>Clause A</p><p>Amount: 200</p></body></html>');
  await web.writeRawBytesWeb('demo://doc-rules-l/changed.doc', docDiffLeft, false);
  await web.writeRawBytesWeb('demo://doc-rules-r/changed.doc', docDiffRight, false);

  // 3. Two identical-body HTML-as-.doc files with different <head> metadata -> 'same'
  const docSameLeft = enc('<html><head><title>v1</title></head><body><p>合同一致</p></body></html>');
  const docSameRight = enc('<html><head><title>v2</title><style>p{margin:0}</style></head><body><p>合同一致</p></body></html>');
  await web.writeRawBytesWeb('demo://doc-rules-l/same_doc.doc', docSameLeft, false);
  await web.writeRawBytesWeb('demo://doc-rules-r/same_doc.doc', docSameRight, false);

  // 4. Two corrupt/unextractable PDFs with different raw bytes -> falls back cleanly to binary comparison (not unreadable)
  await web.writeRawBytesWeb('demo://doc-rules-l/scanned.pdf', enc('%PDF-1.4\n%%EOF\nA'), false);
  await web.writeRawBytesWeb('demo://doc-rules-r/scanned.pdf', enc('%PDF-1.4\n%%EOF\nBB'), false);

  // 5. Two byte-identical documents -> fast-path 'same'
  await web.writeRawBytesWeb('demo://doc-rules-l/exact.rtf', rtfLeft, false);
  await web.writeRawBytesWeb('demo://doc-rules-r/exact.rtf', rtfLeft, false);

  const res = await web.compareFoldersWeb('demo://doc-rules-l', 'demo://doc-rules-r', {
    ...BASE_FOLDER_OPTS,
    criteria: 'rulesBased',
  });
  const byRel = new Map(res.entries.map((e) => [e.relPath, e]));

  const sameRtf = byRel.get('same_body.rtf');
  assert.equal(sameRtf.status, 'same');
  assert.match(sameRtf.detail || '', /文档正文按规则一致|Document body matches by rules/);

  const sameDoc = byRel.get('same_doc.doc');
  assert.equal(sameDoc.status, 'same');
  assert.match(sameDoc.detail || '', /文档正文按规则一致|Document body matches by rules/);

  const exactRtf = byRel.get('exact.rtf');
  assert.equal(exactRtf.status, 'same');

  const changedDoc = byRel.get('changed.doc');
  assert.ok(['diff', 'leftNewer', 'rightNewer'].includes(changedDoc.status));
  assert.equal(changedDoc.contentDiff, true);
  assert.match(changedDoc.detail || '', /1 处文档正文差异|1 document body diff/);

  const scannedPdf = byRel.get('scanned.pdf');
  assert.ok(['diff', 'leftNewer', 'rightNewer'].includes(scannedPdf.status));
  assert.equal(scannedPdf.contentDiff, true);
  assert.match(scannedPdf.detail || '', /二进制内容不同|Binary content differs/);
});

test('keyless table comparison aligns rows across mid-table insertions without cascading diffs', () => {
  const leftCsv = 'name,qty\nApple,10\nBanana,20\nCherry,30\nDate,40\n';
  const rightCsv = 'name,qty\nApple,10\nBlueberry,15\nBanana,20\nCherry,30\nDate,40\n';
  const res = web.compareTableTextsWeb(leftCsv, rightCsv, false, {
    delimiter: ',',
    hasHeader: true,
    keyColumns: [],
    ignoredColumns: [],
    alignByHeader: false,
    ignoreCase: false,
    ignoreWhitespace: true,
    numericTolerance: null,
    leftSheet: null,
    rightSheet: null,
  });
  assert.equal(res.stats.sameRows, 4);
  assert.equal(res.stats.rightOnlyRows, 1);
  assert.equal(res.stats.diffRows, 0);
  assert.equal(res.stats.leftOnlyRows, 0);
  assert.equal(res.rows[1].status, 'rightOnly');
  assert.equal(res.rows[1].cells[0].right, 'Blueberry');
});

test('interned Int32 Myers and Patience web text diff accurately handles 4,000-line files quickly', () => {
  const baseLines = Array.from({ length: 4000 }, (_, i) => `const line_${i} = ${i * 3}; // sample payload`);
  const rightLines = [...baseLines];
  rightLines.splice(500, 0, '// inserted block line 1', '// inserted block line 2');
  rightLines[2005] = 'const line_2003 = 999999; // modified';
  rightLines.splice(3500, 1);

  for (const algorithm of ['myers', 'patience']) {
    const t0 = performance.now();
    const diff = web.diffTextsWeb(baseLines.join('\n'), rightLines.join('\n'), {
      ignoreCase: false,
      ignoreLineEndings: true,
      ignoreBlankLines: false,
      ignoreComments: false,
      ignoreNumbers: false,
      whitespace: 'exact',
      unimportantRegexes: [],
      computeInline: true,
      wordLevelInline: false,
      algorithm,
    });
    const elapsedMs = performance.now() - t0;
    assert.equal(diff.stats.rightOnlyLines, 2);
    assert.equal(diff.stats.changedLines, 1);
    assert.equal(diff.stats.leftOnlyLines, 1);
    assert.equal(diff.stats.sameLines, 3998);
    assert.ok(elapsedMs < 1500, `${algorithm} diff took unexpectedly long: ${elapsedMs.toFixed(1)}ms`);
  }
});

// ============================================================================
// Wave 1 Track 7 — Web & HarmonyOS Engine Parity Unit Tests
// ============================================================================

function makeStoredZip(entries, opts = {}) {
  const { zip64 = false } = opts;
  const localParts = [];
  const cdParts = [];
  let offset = 0;

  for (const { name, data } of entries) {
    const nameBuf = Buffer.from(name, 'utf8');
    const bodyBuf = Buffer.isBuffer(data) ? data : Buffer.from(data, 'utf8');
    const crc = web.computeCrc32Web(new Uint8Array(bodyBuf));

    const lfh = Buffer.alloc(30);
    lfh.writeUInt32LE(0x04034b50, 0);
    lfh.writeUInt16LE(zip64 ? 45 : 20, 4);
    lfh.writeUInt16LE(0x0800, 6);
    lfh.writeUInt16LE(0, 8); // stored
    lfh.writeUInt32LE(crc >>> 0, 14);
    lfh.writeUInt32LE(bodyBuf.length, 18);
    lfh.writeUInt32LE(bodyBuf.length, 22);
    lfh.writeUInt16LE(nameBuf.length, 26);
    lfh.writeUInt16LE(0, 28);

    localParts.push(lfh, nameBuf, bodyBuf);

    let extra = Buffer.alloc(0);
    if (zip64) {
      extra = Buffer.alloc(4 + 24);
      extra.writeUInt16LE(0x0001, 0);
      extra.writeUInt16LE(24, 2);
      extra.writeBigUInt64LE(BigInt(bodyBuf.length), 4);
      extra.writeBigUInt64LE(BigInt(bodyBuf.length), 12);
      extra.writeBigUInt64LE(BigInt(offset), 20);
    }

    const cdh = Buffer.alloc(46);
    cdh.writeUInt32LE(0x02014b50, 0);
    cdh.writeUInt16LE(zip64 ? 45 : 20, 4);
    cdh.writeUInt16LE(zip64 ? 45 : 20, 6);
    cdh.writeUInt16LE(0x0800, 8);
    cdh.writeUInt16LE(0, 10);
    cdh.writeUInt32LE(crc >>> 0, 16);
    cdh.writeUInt32LE(zip64 ? 0xffffffff : bodyBuf.length, 20);
    cdh.writeUInt32LE(zip64 ? 0xffffffff : bodyBuf.length, 24);
    cdh.writeUInt16LE(nameBuf.length, 28);
    cdh.writeUInt16LE(extra.length, 30);
    cdh.writeUInt16LE(0, 32);
    cdh.writeUInt32LE(zip64 ? 0xffffffff : offset, 42);

    cdParts.push(cdh, nameBuf, extra);
    offset += lfh.length + nameBuf.length + bodyBuf.length;
  }

  const cdOffset = offset;
  const cdBuf = Buffer.concat(cdParts);
  const tailParts = [];

  if (zip64) {
    const z64EocdOffset = cdOffset + cdBuf.length;
    const z64Eocd = Buffer.alloc(56);
    z64Eocd.writeUInt32LE(0x06064b50, 0);
    z64Eocd.writeBigUInt64LE(44n, 4);
    z64Eocd.writeUInt16LE(45, 12);
    z64Eocd.writeUInt16LE(45, 14);
    z64Eocd.writeBigUInt64LE(BigInt(entries.length), 24);
    z64Eocd.writeBigUInt64LE(BigInt(entries.length), 32);
    z64Eocd.writeBigUInt64LE(BigInt(cdBuf.length), 40);
    z64Eocd.writeBigUInt64LE(BigInt(cdOffset), 48);

    const z64Loc = Buffer.alloc(20);
    z64Loc.writeUInt32LE(0x07064b50, 0);
    z64Loc.writeUInt32LE(0, 4);
    z64Loc.writeBigUInt64LE(BigInt(z64EocdOffset), 8);
    z64Loc.writeUInt32LE(1, 16);

    const eocd = Buffer.alloc(22);
    eocd.writeUInt32LE(0x06054b50, 0);
    eocd.writeUInt16LE(0xffff, 8);
    eocd.writeUInt16LE(0xffff, 10);
    eocd.writeUInt32LE(0xffffffff, 12);
    eocd.writeUInt32LE(0xffffffff, 16);
    tailParts.push(z64Eocd, z64Loc, eocd);
  } else {
    const eocd = Buffer.alloc(22);
    eocd.writeUInt32LE(0x06054b50, 0);
    eocd.writeUInt16LE(entries.length, 8);
    eocd.writeUInt16LE(entries.length, 10);
    eocd.writeUInt32LE(cdBuf.length, 12);
    eocd.writeUInt32LE(cdOffset, 16);
    tailParts.push(eocd);
  }

  return new Uint8Array(Buffer.concat([...localParts, cdBuf, ...tailParts]));
}

function makeTarHeader(name, size, typeflag = '0', mtimeSecs = 1700000000, prefix = '') {
  const hdr = Buffer.alloc(512, 0);
  hdr.write(name.slice(0, 100), 0, 'utf8');
  hdr.write('0000644\0', 100, 'ascii');
  hdr.write('0000000\0', 108, 'ascii');
  hdr.write('0000000\0', 116, 'ascii');
  hdr.write(`${size.toString(8).padStart(11, '0')}\0`, 124, 'ascii');
  hdr.write(`${mtimeSecs.toString(8).padStart(11, '0')}\0`, 136, 'ascii');
  hdr.fill(0x20, 148, 156);
  hdr.write(typeflag, 156, 'ascii');
  hdr.write('ustar\0', 257, 'ascii');
  hdr.write('00', 263, 'ascii');
  if (prefix) hdr.write(prefix.slice(0, 155), 345, 'utf8');
  let sum = 0;
  for (let i = 0; i < 512; i++) sum += hdr[i];
  hdr.write(`${sum.toString(8).padStart(6, '0')}\0 `, 148, 'ascii');
  return hdr;
}

function makeTarBuffer(entries) {
  const chunks = [];
  for (const entry of entries) {
    const body = entry.isDir
      ? Buffer.alloc(0)
      : Buffer.isBuffer(entry.data)
        ? entry.data
        : Buffer.from(entry.data ?? '', 'utf8');
    if (entry.usePaxPath) {
      const recBody = `path=${entry.name}\n`;
      const recLen = Buffer.byteLength(recBody) + String(Buffer.byteLength(recBody) + 3).length + 1;
      const paxPayload = Buffer.from(`${recLen} ${recBody}`, 'utf8');
      chunks.push(makeTarHeader('PaxHeaders/file', paxPayload.length, 'x', entry.mtime ?? 1700000000));
      chunks.push(paxPayload);
      const padPax = (512 - (paxPayload.length % 512)) % 512;
      if (padPax) chunks.push(Buffer.alloc(padPax));
    } else if (entry.useGnuLongName) {
      const longBuf = Buffer.from(`${entry.name}\0`, 'utf8');
      chunks.push(makeTarHeader('././@LongLink', longBuf.length, 'L', entry.mtime ?? 1700000000));
      chunks.push(longBuf);
      const padL = (512 - (longBuf.length % 512)) % 512;
      if (padL) chunks.push(Buffer.alloc(padL));
    }
    const shortName = entry.usePaxPath || entry.useGnuLongName ? 'placeholder.txt' : entry.name;
    chunks.push(
      makeTarHeader(
        shortName,
        body.length,
        entry.isDir ? '5' : '0',
        entry.mtime ?? 1700000000,
        entry.prefix ?? '',
      ),
    );
    if (body.length > 0) {
      chunks.push(body);
      const pad = (512 - (body.length % 512)) % 512;
      if (pad) chunks.push(Buffer.alloc(pad));
    }
  }
  chunks.push(Buffer.alloc(1024, 0));
  return new Uint8Array(Buffer.concat(chunks));
}

function makeSyntheticPeBytes(machine = 0x8664, subsys = 2, sections = 3, timestamp = 0x65001234) {
  const peOff = 0x80;
  const optSz = 0xf0;
  const secOff = peOff + 4 + 20 + optSz;
  const buf = Buffer.alloc(secOff + sections * 40 + 64, 0);
  buf.write('MZ', 0, 'ascii');
  buf.writeUInt32LE(peOff, 0x3c);
  buf.write('PE\0\0', peOff, 'ascii');
  const coff = peOff + 4;
  buf.writeUInt16LE(machine, coff);
  buf.writeUInt16LE(sections, coff + 2);
  buf.writeUInt32LE(timestamp, coff + 4);
  buf.writeUInt16LE(optSz, coff + 16);
  buf.writeUInt16LE(0x0022, coff + 18); // EXE
  const opt = coff + 20;
  buf.writeUInt16LE(0x020b, opt); // PE32+
  buf[opt + 2] = 14;
  buf[opt + 3] = 36;
  buf.writeUInt32LE(0x1000, opt + 16);
  buf.writeUInt16LE(subsys, opt + 68);
  buf.write('.text\0\0\0', secOff, 'ascii');
  buf.writeUInt32LE(0x1000, secOff + 8);
  buf.writeUInt32LE(0x1000, secOff + 12);
  buf.writeUInt32LE(0x200, secOff + 16);
  buf.writeUInt32LE(0x400, secOff + 20);
  return new Uint8Array(buf);
}

test('scanHexDiffWeb and scanHexAlignedWeb stream multi-page >64 KB binaries, report caps & support cancelScanJobWeb', async () => {
  const size = 600 * 1024; // 600 KB (> 64 KB & spans multiple 256 KB pages!)
  const left = new Uint8Array(size);
  for (let i = 0; i < size; i++) left[i] = (i * 31 + 17) & 0xff;
  const right = new Uint8Array(left);
  right[12] ^= 0xff;
  right[300_000] ^= 0xaa; // well past 64 KB!
  right[590_000] ^= 0x55;

  await web.writeRawBytesWeb('demo://hex-multi/left.bin', left, false);
  await web.writeRawBytesWeb('demo://hex-multi/right.bin', right, false);

  // Full 600 KB scan across 256 KB chunks
  const full = await web.scanHexDiffWeb('demo://hex-multi/left.bin', 'demo://hex-multi/right.bin');
  assert.equal(full.truncated, false);
  assert.equal(full.scannedBytes, size);
  assert.equal(full.totalBytes, size);
  assert.equal(full.diffBytes, 3);
  assert.equal(full.regions.length, 3);
  assert.equal(full.regions[1].startOffset, 300_000);
  assert.equal(full.regions[2].startOffset, 590_000);

  // Explicit cap reporting (`truncated: true`)
  const capped = await web.scanHexDiffWeb('demo://hex-multi/left.bin', 'demo://hex-multi/right.bin', {
    pageSize: 256 * 1024,
    maxScanBytes: 512 * 1024,
  });
  assert.equal(capped.truncated, true);
  assert.equal(capped.scannedBytes, 512 * 1024);
  assert.equal(capped.totalBytes, size);
  assert.equal(capped.regions.length, 2);

  // Multi-page aligned resync scan with insertion + deletion across 320 KB
  const baseA = new Uint8Array(320 * 1024);
  let seed = 42;
  for (let i = 0; i < baseA.length; i++) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    baseA[i] = (seed >>> 16) & 0xff;
  }
  const baseB = new Uint8Array(baseA.length + 3 - 5);
  baseB.set(baseA.subarray(0, 1000), 0);
  baseB.set([0xaa, 0xbb, 0xcc], 1000);
  baseB.set(baseA.subarray(1000, 200_000), 1003);
  baseB.set(baseA.subarray(200_005), 200_003);
  await web.writeRawBytesWeb('demo://hex-multi/align_l.bin', baseA, false);
  await web.writeRawBytesWeb('demo://hex-multi/align_r.bin', baseB, false);

  const aligned = await web.scanHexAlignedWeb(
    'demo://hex-multi/align_l.bin',
    'demo://hex-multi/align_r.bin',
    { window: 1024, minMatch: 8 },
  );
  assert.equal(aligned.truncated, false);
  assert.equal(aligned.resyncPoints, 2);
  const nonEq = aligned.segments.filter((s) => s.kind !== 'equal');
  assert.equal(nonEq.length, 2);
  assert.equal(nonEq[0].kind, 'insert');
  assert.equal(nonEq[0].rightLen, 3);
  assert.equal(nonEq[1].kind, 'delete');
  assert.equal(nonEq[1].leftLen, 5);

  // Cooperative cancelScanJobWeb aborts in-flight hex scan cleanly
  await assert.rejects(
    () =>
      web.scanHexDiffWeb('demo://hex-multi/left.bin', 'demo://hex-multi/right.bin', {
        jobId: 'hex-cancel-test',
        pageSize: 64 * 1024,
        onProgress: () => {
          web.cancelScanJobWeb('hex-cancel-test');
        },
      }),
    (err) => err && err.name === 'AbortError',
  );
});

test('compareFileInfoWeb parses PE, ELF, Mach-O, MP3, FLAC, WAV, and MP4/M4A completely offline', async () => {
  // 1. Windows PE
  const peL = makeSyntheticPeBytes(0x8664, 2, 4, 0x65001000);
  const peR = makeSyntheticPeBytes(0xaa64, 3, 5, 0x65002000);
  await web.writeRawBytesWeb('demo://fi/app_x64.exe', peL, false);
  await web.writeRawBytesWeb('demo://fi/app_arm64.exe', peR, false);
  const peCmp = await web.compareFileInfoWeb('demo://fi/app_x64.exe', 'demo://fi/app_arm64.exe');
  assert.equal(peCmp.left.format, 'Windows PE');
  assert.equal(peCmp.left.category, 'executable');
  assert.ok(peCmp.rows.some((r) => r.label === 'Architecture' && r.left === 'x64 (AMD64)' && r.right === 'ARM64' && r.differs));
  assert.ok(peCmp.rows.some((r) => r.label === 'Subsystem' && r.left === 'Windows GUI' && r.right === 'Windows Console (CUI)'));

  // 2. ELF64
  const elf = new Uint8Array(64);
  elf.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 3], 0);
  elf[16] = 3; // ET_DYN
  elf[18] = 0x3e; // x86_64
  elf[60] = 24; // 24 sections
  const elfInfo = web.inspectFileInfoBytesWeb('libapp.so', elf, 64, 'h');
  assert.equal(elfInfo.format, 'ELF Binary');
  assert.ok(elfInfo.fields.some(([k, v]) => k === 'Class' && v === 'ELF64'));
  assert.ok(elfInfo.fields.some(([k, v]) => k === 'Architecture' && v === 'x86_64'));
  assert.ok(elfInfo.fields.some(([k, v]) => k === 'Sections' && v === '24'));

  // 3. Mach-O Thin + Universal Fat
  const macho = Buffer.alloc(32, 0);
  macho.writeUInt32BE(0xcffaedfe, 0); // 64-bit LE
  macho.writeUInt32LE(0x0100000c, 4); // arm64
  macho.writeUInt32LE(2, 12); // MH_EXECUTE
  macho.writeUInt32LE(12, 16);
  const machoInfo = web.inspectFileInfoBytesWeb('tool', new Uint8Array(macho), 32, 'h');
  assert.equal(machoInfo.format, 'Mach-O Binary');
  assert.ok(machoInfo.fields.some(([k, v]) => k === 'Architecture' && v === 'arm64'));

  const fat = Buffer.alloc(8 + 40, 0);
  fat.writeUInt32BE(0xcafebabe, 0);
  fat.writeUInt32BE(2, 4);
  fat.writeUInt32BE(0x01000007, 8);
  fat.writeUInt32BE(0x0100000c, 28);
  const fatInfo = web.inspectFileInfoBytesWeb('universal', new Uint8Array(fat), fat.length, 'h');
  assert.ok(fatInfo.fields.some(([k, v]) => k === 'Architectures' && v === 'x86_64, arm64'));

  // 4. MP3 ID3v2.3 + MPEG header
  const makeMp3 = (title, artist) => {
    const mkFrame = (id, text) => {
      const payload = Buffer.concat([Buffer.from([3]), Buffer.from(text, 'utf8')]);
      const h = Buffer.alloc(10, 0);
      h.write(id, 0, 'ascii');
      h.writeUInt32BE(payload.length, 4);
      return Buffer.concat([h, payload]);
    };
    const body = Buffer.concat([mkFrame('TIT2', title), mkFrame('TPE1', artist), mkFrame('TYER', '2026')]);
    const hdr = Buffer.from([
      0x49, 0x44, 0x33, 3, 0, 0,
      (body.length >> 21) & 0x7f,
      (body.length >> 14) & 0x7f,
      (body.length >> 7) & 0x7f,
      body.length & 0x7f,
    ]);
    return new Uint8Array(Buffer.concat([hdr, body, Buffer.from([0xff, 0xfb, 0x90, 0x00, 0, 0, 0, 0])]));
  };
  await web.writeRawBytesWeb('demo://fi/song1.mp3', makeMp3('Sunrise', 'FWPT Band'), false);
  await web.writeRawBytesWeb('demo://fi/song2.mp3', makeMp3('Sunset', 'FWPT Band'), false);
  const mp3Cmp = await web.compareFileInfoWeb('demo://fi/song1.mp3', 'demo://fi/song2.mp3');
  assert.equal(mp3Cmp.left.format, 'MP3 Audio');
  assert.ok(mp3Cmp.rows.some((r) => r.label === 'Title' && r.left === 'Sunrise' && r.right === 'Sunset' && r.differs));
  assert.ok(mp3Cmp.rows.some((r) => r.label === 'Artist' && r.left === 'FWPT Band' && !r.differs));
  assert.ok(mp3Cmp.rows.some((r) => r.label === 'Bitrate' && r.left === '128 kbps'));

  // 5. FLAC STREAMINFO + VORBIS_COMMENT
  const si = Buffer.alloc(34, 0);
  // sr=44100 (0x0AC44), ch=2 (encoded 1), bps=16 (encoded 15), samples=44100
  si[10] = (44100 >> 12) & 0xff;
  si[11] = (44100 >> 4) & 0xff;
  si[12] = ((44100 & 0x0f) << 4) | (1 << 1) | 0;
  si[13] = (15 << 4) | 0;
  si.writeUInt32BE(44100, 14);
  const vendor = Buffer.from('ClearDiffEnc');
  const tag = Buffer.from('TITLE=HiRes Track');
  const vc = Buffer.alloc(4 + vendor.length + 4 + 4 + tag.length);
  vc.writeUInt32LE(vendor.length, 0);
  vendor.copy(vc, 4);
  vc.writeUInt32LE(1, 4 + vendor.length);
  vc.writeUInt32LE(tag.length, 8 + vendor.length);
  tag.copy(vc, 12 + vendor.length);
  const flacBuf = Buffer.concat([
    Buffer.from('fLaC'),
    Buffer.from([0x00, 0, 0, si.length]),
    si,
    Buffer.from([0x84, 0, 0, vc.length]),
    vc,
  ]);
  const flacInfo = web.inspectFileInfoBytesWeb('a.flac', new Uint8Array(flacBuf), flacBuf.length, 'h');
  assert.equal(flacInfo.format, 'FLAC Audio');
  assert.ok(flacInfo.fields.some(([k, v]) => k === 'Sample Rate' && v === '44100 Hz'));
  assert.ok(flacInfo.fields.some(([k, v]) => k === 'Title' && v === 'HiRes Track'));

  // 6. WAV RIFF/WAVE + LIST/INFO + data
  const infoText = Buffer.from('DemoClip\0');
  const infoSub = Buffer.concat([Buffer.from('INAM'), Buffer.alloc(4), infoText, Buffer.alloc(infoText.length % 2)]);
  infoSub.writeUInt32LE(infoText.length, 4);
  const listBody = Buffer.concat([Buffer.from('INFO'), infoSub]);
  const listHdr = Buffer.alloc(8);
  listHdr.write('LIST', 0);
  listHdr.writeUInt32LE(listBody.length, 4);
  const fmtAndRiff = Buffer.alloc(36, 0);
  fmtAndRiff.write('RIFF', 0);
  fmtAndRiff.writeUInt32LE(36 + 8 + listBody.length + 8, 4);
  fmtAndRiff.write('WAVEfmt ', 8);
  fmtAndRiff.writeUInt32LE(16, 16);
  fmtAndRiff.writeUInt16LE(1, 20);
  fmtAndRiff.writeUInt16LE(2, 22);
  fmtAndRiff.writeUInt32LE(48000, 24);
  fmtAndRiff.writeUInt32LE(192000, 28);
  fmtAndRiff.writeUInt16LE(4, 32);
  fmtAndRiff.writeUInt16LE(16, 34);
  const dataHdr = Buffer.alloc(8);
  dataHdr.write('data', 0);
  dataHdr.writeUInt32LE(192000, 4);
  const wavBuf = Buffer.concat([fmtAndRiff, listHdr, listBody, dataHdr]);
  const wavInfo = web.inspectFileInfoBytesWeb('clip.wav', new Uint8Array(wavBuf), wavBuf.length, 'h');
  assert.equal(wavInfo.format, 'WAV Audio');
  assert.ok(wavInfo.fields.some(([k, v]) => k === 'Sample Rate' && v === '48000 Hz'));
  assert.ok(wavInfo.fields.some(([k, v]) => k === 'Duration' && v === '1.00 s'));
  assert.ok(wavInfo.fields.some(([k, v]) => k === 'Title' && v === 'DemoClip'));

  // 7. MP4/M4A ftyp + moov/udta/meta/ilst
  const mkBox = (fourcc, payload) => {
    const b = Buffer.alloc(8 + payload.length);
    b.writeUInt32BE(b.length, 0);
    if (typeof fourcc === 'string') b.write(fourcc, 4, 'latin1');
    else Buffer.from(fourcc).copy(b, 4);
    payload.copy(b, 8);
    return b;
  };
  const dataBox = mkBox('data', Buffer.concat([Buffer.alloc(8), Buffer.from('Podcast Ep1', 'utf8')]));
  const namBox = mkBox([0xa9, 0x6e, 0x61, 0x6d], dataBox);
  const ilst = mkBox('ilst', namBox);
  const meta = mkBox('meta', Buffer.concat([Buffer.alloc(4), ilst]));
  const udta = mkBox('udta', meta);
  const moov = mkBox('moov', udta);
  const ftyp = mkBox('ftyp', Buffer.from('M4A \0\0\0\0'));
  const m4a = Buffer.concat([ftyp, moov]);
  const mp4Info = web.inspectFileInfoBytesWeb('ep1.m4a', new Uint8Array(m4a), m4a.length, 'h');
  assert.equal(mp4Info.format, 'MP4 / M4A Media');
  assert.ok(mp4Info.fields.some(([k, v]) => k === 'Major Brand' && v === 'M4A'));
  assert.ok(mp4Info.fields.some(([k, v]) => k === 'Title' && v === 'Podcast Ep1'));
});

test('inspectBinaryStructureWeb parses PE, ELF, Mach-O, PNG, ZIP, PDF, and Protobuf wire templates', async () => {
  // PE
  const peReport = web.inspectBinaryStructureBytesWeb(makeSyntheticPeBytes());
  assert.match(peReport.formatName, /PE/);
  assert.ok(peReport.nodes.some((n) => n.name.includes('DOS Header')));
  assert.ok(peReport.nodes.some((n) => n.name.includes('COFF')));
  assert.ok(peReport.nodes.some((n) => n.name.includes('Section Table')));

  // ELF
  const elf = new Uint8Array(64);
  elf.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 3], 0);
  const elfReport = web.inspectBinaryStructureBytesWeb(elf);
  assert.match(elfReport.formatName, /ELF/);
  assert.ok(elfReport.nodes.length >= 2);

  // Mach-O
  const macho = Buffer.alloc(32, 0);
  macho.writeUInt32BE(0xfeedfacf, 0);
  macho.writeUInt32BE(0x0100000c, 4);
  const machoReport = web.inspectBinaryStructureBytesWeb(new Uint8Array(macho));
  assert.match(machoReport.formatName, /Mach-O/);

  // PNG (signature + IHDR + IEND)
  const ihdr = Buffer.alloc(13, 0);
  ihdr.writeUInt32BE(640, 0);
  ihdr.writeUInt32BE(480, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  const png = Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    Buffer.from([0, 0, 0, 13]),
    Buffer.from('IHDR'),
    ihdr,
    Buffer.alloc(4),
    Buffer.from([0, 0, 0, 0]),
    Buffer.from('IEND'),
    Buffer.alloc(4),
  ]);
  const pngReport = web.inspectBinaryStructureBytesWeb(new Uint8Array(png));
  assert.equal(pngReport.formatName, 'PNG Image');
  const ihdrNode = pngReport.nodes.find((n) => n.name === 'Chunk: IHDR');
  assert.ok(ihdrNode);
  assert.ok(ihdrNode.children.some((c) => c.name === 'Width' && c.valueDisplay === '640'));

  // ZIP64
  const zipBytes = makeStoredZip([{ name: 'hello.txt', data: 'world' }], { zip64: true });
  const zipReport = web.inspectBinaryStructureBytesWeb(zipBytes);
  assert.equal(zipReport.formatName, 'ZIP Archive');
  assert.ok(zipReport.nodes.some((n) => n.name.includes('hello.txt')));
  assert.ok(zipReport.nodes.some((n) => n.name.includes('ZIP64 EOCD Locator')));

  // PDF
  const pdfBytes = new TextEncoder().encode('%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\nxref\n0 1\ntrailer\n<< /Size 1 >>\n%%EOF\n');
  const pdfReport = web.inspectBinaryStructureBytesWeb(pdfBytes);
  assert.equal(pdfReport.formatName, 'PDF Document');
  assert.ok(pdfReport.nodes.some((n) => n.name === 'PDF Header' && n.valueDisplay === '%PDF-1.7'));
  assert.ok(pdfReport.nodes.some((n) => n.name === 'EOF Marker'));

  // Protobuf (field 1 varint=150, field 2 string="testing", field 3 fixed32=0x12345678)
  const pbBytes = new Uint8Array([
    0x08, 0x96, 0x01,
    0x12, 0x07, 0x74, 0x65, 0x73, 0x74, 0x69, 0x6e, 0x67,
    0x1d, 0x78, 0x56, 0x34, 0x12,
  ]);
  await web.writeRawBytesWeb('demo://struct/msg.pb', pbBytes, false);
  const pbReport = await web.inspectBinaryStructureWeb('demo://struct/msg.pb');
  assert.equal(pbReport.formatName, 'Protobuf Wire Message');
  assert.equal(pbReport.nodes.length, 3);
  assert.equal(pbReport.nodes[0].valueDisplay, '150');
  assert.match(pbReport.nodes[1].valueDisplay, /testing/);
  assert.equal(pbReport.nodes[2].valueDisplay, '0x12345678');
});

test('parseOdsSheet and compareTableFilesWeb parse .ods with repeated cols/rows and safety caps', async () => {
  const makeOds = (priceCell) => {
    const contentXml = `<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body><office:spreadsheet>
    <table:table table:name="Inventory">
      <table:table-row>
        <table:table-cell><text:p>SKU</text:p></table:table-cell>
        <table:table-cell><text:p>Name</text:p></table:table-cell>
        <table:table-cell><text:p>Price</text:p></table:table-cell>
        <table:table-cell table:number-columns-repeated="16384"/>
      </table:table-row>
      <table:table-row>
        <table:table-cell><text:p>A&amp;1</text:p></table:table-cell>
        <table:table-cell table:number-columns-repeated="2"><text:p>Repeat<text:s text:c="2"/>Val</text:p></table:table-cell>
      </table:table-row>
      <table:table-row table:number-rows-repeated="2">
        <table:table-cell><text:p>B2</text:p></table:table-cell>
        <table:table-cell office:value-type="string" office:string-value="Widget"/>
        <table:table-cell office:value-type="float" office:value="${priceCell}"/>
      </table:table-row>
      <table:table-row table:number-rows-repeated="1048576">
        <table:table-cell table:number-columns-repeated="1024"/>
      </table:table-row>
    </table:table>
    <table:table table:name="CapTest">
      <table:table-row table:number-rows-repeated="25000">
        <table:table-cell><text:p>Capped</text:p></table:table-cell>
      </table:table-row>
    </table:table>
  </office:spreadsheet></office:body>
</office:document-content>`;
    return makeStoredZip([{ name: 'content.xml', data: contentXml }]);
  };

  const odsL = makeOds('99.5');
  const odsR = makeOds('109.5');

  const parsed = await web.parseOdsSheet(odsL);
  assert.deepEqual(parsed.sheetNames, ['Inventory', 'CapTest']);
  assert.equal(parsed.activeSheet, 'Inventory');
  assert.equal(parsed.rows.length, 4); // header + 1 + 2 repeated rows; trailing 1,048,576 empty rows ignored!
  assert.deepEqual(parsed.rows[0], ['SKU', 'Name', 'Price']);
  assert.deepEqual(parsed.rows[1], ['A&1', 'Repeat  Val', 'Repeat  Val']);
  assert.deepEqual(parsed.rows[2], ['B2', 'Widget', '99.5']);
  assert.deepEqual(parsed.rows[3], ['B2', 'Widget', '99.5']);

  // Verify non-empty repeat expansion cap (10,000) prevents OOM
  const cappedSheet = await web.parseOdsSheet(odsL, 'CapTest');
  assert.equal(cappedSheet.activeSheet, 'CapTest');
  assert.equal(cappedSheet.rows.length, 10_000);
  assert.equal(cappedSheet.truncated, true);

  // Full compareTableFilesWeb integration on .ods
  await web.writeRawBytesWeb('demo://ods/q1.ods', odsL, false);
  await web.writeRawBytesWeb('demo://ods/q2.ods', odsR, false);
  const cmp = await web.compareTableFilesWeb('demo://ods/q1.ods', 'demo://ods/q2.ods', {
    hasHeader: true,
    keyColumns: [],
    ignoreCase: false,
    ignoreWhitespace: true,
  });
  assert.deepEqual(cmp.leftSheets, ['Inventory', 'CapTest']);
  assert.equal(cmp.stats.sameRows, 1);
  assert.equal(cmp.stats.diffRows, 2);
  assert.equal(web.detectSessionKindWeb('budget.ods', 'budget2.ods'), 'tableCompare');
});

test('ZIP64, TAR, TAR.GZ/TGZ, and .cdsnap snapshots parse & compare cleanly in compareFoldersWeb', async () => {
  // 1. ZIP64 EOCD Locator + extra-field offset parsing
  const z64 = makeStoredZip(
    [
      { name: 'src/app.ts', data: 'export const v = 1;\n' },
      { name: 'README.md', data: '# ZIP64 OK\n' },
    ],
    { zip64: true },
  );
  const z64Idx = web.parseZip64Index(z64);
  assert.equal(z64Idx.isZip64, true);
  assert.equal(z64Idx.entries.length, 2);
  const extractedZ64 = await web.extractZip64Entry(z64Idx, 'src/app.ts');
  assert.equal(new TextDecoder().decode(extractedZ64), 'export const v = 1;\n');

  // 2. TAR + TAR.GZ with GNU LongName & PAX extended headers
  const tarLeft = makeTarBuffer([
    { name: 'common.txt', data: 'same content' },
    { name: 'nested/deep/very_long_filename_via_pax_header_example.txt', data: 'version 1', usePaxPath: true },
    { name: 'only_left_gnu_long_name_entry.txt', data: 'left only', useGnuLongName: true },
  ]);
  const tarRight = makeTarBuffer([
    { name: 'common.txt', data: 'same content' },
    { name: 'nested/deep/very_long_filename_via_pax_header_example.txt', data: 'version 2', usePaxPath: true },
    { name: 'added.txt', data: 'right only' },
  ]);
  const tgzLeft = new Uint8Array(zlib.gzipSync(tarLeft));
  const tgzRight = new Uint8Array(zlib.gzipSync(tarRight));

  await web.writeRawBytesWeb('demo://archives/v1.tar.gz', tgzLeft, false);
  await web.writeRawBytesWeb('demo://archives/v2.tgz', tgzRight, false);
  assert.equal(web.detectSessionKindWeb('v1.tar.gz', 'v2.tgz'), 'folderCompare');
  assert.equal(web.detectSessionKindWeb('base.cdsnap', '/dir'), 'folderCompare');

  const tarCmp = await web.compareFoldersWeb('demo://archives/v1.tar.gz', 'demo://archives/v2.tgz', BASE_FOLDER_OPTS);
  assert.equal(tarCmp.leftIsArchive, true);
  assert.equal(tarCmp.rightIsArchive, true);
  const byRel = new Map(tarCmp.entries.map((e) => [e.relPath, e]));
  assert.equal(byRel.get('common.txt').status, 'same');
  assert.notEqual(byRel.get('nested/deep/very_long_filename_via_pax_header_example.txt').status, 'same');
  assert.equal(byRel.get('only_left_gnu_long_name_entry.txt').status, 'leftOrphan');
  assert.equal(byRel.get('added.txt').status, 'rightOrphan');

  // 3. .cdsnap snapshot creation & SHA-256 drift detection against live folder
  const enc = (s) => new TextEncoder().encode(s);
  await web.writeRawBytesWeb('demo://snap-live/same.txt', enc('unchanged'), false);
  await web.writeRawBytesWeb('demo://snap-live/edited.txt', enc('same-len-v1'), false);
  await web.writeRawBytesWeb('demo://snap-live/removed.txt', enc('bye'), false);

  const snapObj = await web.createFolderSnapshotWeb('demo://snap-live', true, BASE_FOLDER_OPTS);
  assert.equal(snapObj.format, web.SNAPSHOT_FORMAT_WEB);
  assert.ok(snapObj.entries.some((e) => e.relPath === 'edited.txt' && e.sha256 && e.sha256.length === 64));
  await web.writeRawBytesWeb('demo://snap-base.cdsnap', enc(JSON.stringify(snapObj)), false);

  // Mutate live folder (same byte length edit, delete, add)
  await web.writeRawBytesWeb('demo://snap-live/edited.txt', enc('same-len-v2'), false);
  await web.deletePathWeb('demo://snap-live/removed.txt');
  await web.writeRawBytesWeb('demo://snap-live/added.txt', enc('new'), false);

  const snapCmp = await web.compareFoldersWeb('demo://snap-base.cdsnap', 'demo://snap-live', {
    ...BASE_FOLDER_OPTS,
    criteria: 'sha256',
  });
  assert.equal(snapCmp.leftIsArchive, true);
  assert.equal(snapCmp.rightIsArchive, false);
  const sMap = new Map(snapCmp.entries.map((e) => [e.relPath, e]));
  assert.equal(sMap.get('same.txt').status, 'same');
  assert.notEqual(sMap.get('edited.txt').status, 'same');
  assert.equal(sMap.get('removed.txt').status, 'leftOrphan');
  assert.equal(sMap.get('added.txt').status, 'rightOrphan');
});

test('Histogram diff & replacement equivalence rules (with ReDoS guard) work in computeTextDiffWeb', () => {
  const leftCode = [
    'function alpha() {',
    '  const x = 1;',
    '  return x;',
    '}',
    '',
    'function beta() {',
    '  const y = 2;',
    '  return y;',
    '}',
  ].join('\n');
  const rightCode = [
    'function alpha() {',
    '  const x = 1;',
    '  return x;',
    '}',
    '',
    'function inserted() {',
    '  const z = 99;',
    '  return z;',
    '}',
    '',
    'function beta() {',
    '  const y = 2;',
    '  return y;',
    '}',
  ].join('\n');

  const hist = web.computeTextDiffWeb(leftCode, rightCode, {
    ...BASE_DIFF_OPTS,
    algorithm: 'histogram',
  });
  assert.equal(Boolean(hist.approximate), false);
  assert.deepEqual(
    hist.rows.filter((r) => r.leftText != null).map((r) => r.leftText),
    leftCode.split('\n'),
  );
  assert.deepEqual(
    hist.rows.filter((r) => r.rightText != null).map((r) => r.rightText),
    rightCode.split('\n'),
  );
  assert.equal(hist.stats.rightOnlyLines, 5);
  assert.equal(hist.stats.sameLines, 9);
  assert.equal(hist.stats.changedLines, 0);

  // Replacement equivalence rules (literal, regex capture group, and ReDoS guard)
  const envLeft = [
    'API=https://staging.fwpt.cn/v1',
    'USER=v1_user_42',
    'UNCHANGED=true',
    'REDOS=aaaaaaaaaaaaaaaaaaaaaaaaa!',
  ].join('\n');
  const envRight = [
    'API=https://prod.fwpt.cn/v1',
    'USER=v2_user_42',
    'UNCHANGED=true',
    'REDOS=different',
  ].join('\n');

  const replDiff = web.computeTextDiffWeb(envLeft, envRight, {
    ...BASE_DIFF_OPTS,
    algorithm: 'histogram',
    replacements: [
      { leftPattern: 'STAGING.FWPT.CN', rightPattern: 'prod.fwpt.cn', isRegex: false, caseSensitive: false },
      { leftPattern: 'v1_(user_\\d+)', rightPattern: 'v2_$1', isRegex: true, caseSensitive: true },
      { leftPattern: '(a+)+$', rightPattern: 'different', isRegex: true, caseSensitive: true }, // ReDoS blocked!
    ],
  });
  assert.equal(replDiff.rows[0].kind, 'unimportant');
  assert.equal(replDiff.rows[1].kind, 'unimportant');
  assert.equal(replDiff.rows[2].kind, 'equal');
  assert.equal(replDiff.rows[3].kind, 'changed'); // unsafe ReDoS rule skipped safely!
  assert.equal(replDiff.stats.unimportantLines, 2);
  assert.equal(replDiff.stats.sameLines, 1);
  assert.equal(replDiff.stats.changedLines, 1);
  assert.equal(replDiff.stats.totalHunks, 1);
});

test('HarmonyOS bridge wrappers: clipboard, moveToTrash, chunked read/write, copy/batch-rename, cancel & large text windowing', async () => {
  const fsMap = new Map([
    ['/h/left/a.txt', Buffer.from('alpha')],
    ['/h/left/sub/b.txt', Buffer.from('beta')],
    ['/h/right/old.txt', Buffer.from('obsolete')],
    ['/h/rename/a.txt', Buffer.from('file-a')],
    ['/h/rename/b.txt', Buffer.from('file-b')],
  ]);
  const createdDirs = [];
  const trashed = [];
  const permanentDeleted = [];
  let scanCancelled = false;

  // Build two large multi-window text files (500 lines each, window size = 200 -> 3 windows)
  const largeLeftBuf = Buffer.from(
    Array.from({ length: 500 }, (_, i) => `line-${String(i + 1).padStart(4, '0')}: payload`).join('\n'),
    'utf8',
  );
  const largeRightBuf = Buffer.from(
    Array.from({ length: 500 }, (_, i) =>
      i === 250 ? `line-${String(i + 1).padStart(4, '0')}: EDITED_IN_WIN1` : `line-${String(i + 1).padStart(4, '0')}: payload`,
    ).join('\n'),
    'utf8',
  );
  fsMap.set('/h/big/left.log', largeLeftBuf);
  fsMap.set('/h/big/right.log', largeRightBuf);

  const chunkReadCalls = [];
  const prevWindow = globalThis.window;
  globalThis.window = {
    __CLEARDIFF_HARMONY__: {
      getPlatform: () => 'harmonyos-pc',
      getAppVersion: () => '1.8.0',
      readStorage: () => '',
      writeStorage: () => true,
      pickFile: async () => '',
      pickFolder: async () => '',
      saveFile: async () => '',
      readFileBase64: async () => {
        throw new Error('Full read intentionally blocked to prove chunked streaming!');
      },
      writeFileBase64: async () => false,
      statFileJson: async (p) => {
        const b = fsMap.get(p);
        if (!b) throw new Error('ENOENT');
        return JSON.stringify({ size: b.length, modifiedMs: 1700000000000, isDir: false });
      },
      readFileChunkBase64: async (p, offset, length) => {
        chunkReadCalls.push({ p, offset, length });
        const b = fsMap.get(p);
        if (!b) throw new Error('ENOENT');
        const slice = b.subarray(offset, Math.min(b.length, offset + length));
        return {
          base64: slice.toString('base64'),
          bytesRead: slice.length,
          fileSize: b.length,
          eof: offset + slice.length >= b.length,
        };
      },
      writeFileChunkBase64: async (p, offset, b64, truncate) => {
        const incoming = Buffer.from(b64, 'base64');
        const prev = truncate || !fsMap.has(p) ? Buffer.alloc(0) : fsMap.get(p);
        const nextLen = Math.max(prev.length, offset + incoming.length);
        const next = Buffer.alloc(nextLen);
        prev.copy(next, 0);
        incoming.copy(next, offset);
        fsMap.set(p, next);
        return incoming.length;
      },
      readClipboardText: async () => 'clipboard-from-harmony',
      moveToTrash: async (p) => {
        trashed.push(p);
        fsMap.delete(p);
        return `/sandbox/cleardiff-trash/${p.split('/').pop()}`;
      },
      cancelCurrentScan: () => {
        scanCancelled = true;
        return true;
      },
      isScanCancelled: () => scanCancelled,
      resetScanCancel: () => {
        scanCancelled = false;
      },
      listDirectoryJson: async (dir) => {
        const prefix = dir.endsWith('/') ? dir : `${dir}/`;
        const entries = [];
        for (const [k, v] of fsMap.entries()) {
          if (!k.startsWith(prefix)) continue;
          entries.push({
            relPath: k.slice(prefix.length),
            fullPath: k,
            size: v.length,
            modifiedMs: 1700000000000,
            isDir: false,
          });
        }
        return JSON.stringify({ entries, truncated: false });
      },
      createDir: async (parent, name) => {
        const created = `${parent}/${name}`;
        createdDirs.push(created);
        return created;
      },
      copyFile: async (src, dst) => {
        const b = fsMap.get(src);
        if (!b) return false;
        fsMap.set(dst, Buffer.from(b));
        return true;
      },
      deletePath: async (p) => {
        permanentDeleted.push(p);
        fsMap.delete(p);
        return true;
      },
      renamePath: async (src, newName) => {
        const b = fsMap.get(src);
        if (!b) throw new Error('ENOENT');
        const dst = `${src.slice(0, src.lastIndexOf('/'))}/${newName}`;
        if (fsMap.has(dst)) throw new Error('EEXIST');
        fsMap.delete(src);
        fsMap.set(dst, b);
        return dst;
      },
      openExternalUrl: async () => false,
      windowAction: async () => {},
    },
  };

  try {
    // 1. Clipboard & chunk write/read helpers
    assert.equal(await web.harmonyReadClipboardText(), 'clipboard-from-harmony');
    const written = await web.harmonyWriteFileChunk('/h/chunked.bin', 0, new Uint8Array([1, 2, 3, 4]), true);
    assert.equal(written, 4);
    const readBack = await web.harmonyReadFileChunk('/h/chunked.bin', 1, 2);
    assert.deepEqual(Array.from(readBack.bytes), [2, 3]);
    assert.equal(readBack.fileSize, 4);

    // 2. copyEntriesToFolderWeb (both 4-arg and 3-arg overloads)
    const cpReport = await web.copyEntriesToFolderWeb(
      '/h/left',
      '/h/right',
      ['a.txt', 'sub/b.txt', 'old.txt'],
      '/h/export',
    );
    assert.equal(cpReport.copiedFiles, 3);
    assert.equal(cpReport.errors.length, 0);
    assert.ok(createdDirs.includes('/h/export/sub'));
    assert.equal(fsMap.get('/h/export/sub/b.txt').toString(), 'beta');
    assert.equal(fsMap.get('/h/export/old.txt').toString(), 'obsolete');

    // 3. batchRenameEntriesWeb swap rename (a.txt <-> b.txt) via two-phase temp staging!
    const swapReport = await web.batchRenameEntriesWeb('/h/rename', [
      { relPath: 'a.txt', newName: 'b.txt' },
      { relPath: 'b.txt', newName: 'a.txt' },
    ]);
    assert.equal(swapReport.conflictCount, 0);
    assert.equal(swapReport.renamedCount, 2);
    assert.equal(fsMap.get('/h/rename/a.txt').toString(), 'file-b');
    assert.equal(fsMap.get('/h/rename/b.txt').toString(), 'file-a');

    // Also test 3-arg BatchRenameOptions overload (dryRun + regex + sequential token)
    const previewRename = await web.batchRenameEntriesWeb(
      '/h/rename',
      ['a.txt', 'b.txt'],
      {
        find: '^[a-z]$',
        replace: 'doc',
        useRegex: true,
        caseSensitive: true,
        prefix: 'v2_',
        suffix: '_{n:02}',
        caseMode: 'keep',
        startIndex: 1,
        dryRun: true,
      },
    );
    assert.equal(previewRename.dryRun, true);
    assert.equal(previewRename.conflictCount, 0);
    assert.equal(previewRename.items[0].newName, 'v2_doc_01.txt');
    assert.equal(previewRename.items[1].newName, 'v2_doc_02.txt');

    // 4. executeFolderSyncWeb & executeFolderMergeWeb safe delete -> moveToTrash when useTrash=true
    const trashSync = await web.executeFolderSyncWeb(
      '/h/left',
      '/h/right',
      [{ relPath: 'old.txt', isDir: false, action: 'deleteRight', enabled: true, size: 8, reason: 'mirror' }],
      { useTrash: true },
    );
    assert.equal(trashSync.deletedItems, 1);
    assert.deepEqual(trashed, ['/h/right/old.txt']);
    assert.deepEqual(permanentDeleted, []);

    fsMap.set('/h/merge-out/stale.txt', Buffer.from('stale'));
    const mergeReport = await web.executeFolderMergeWeb(
      {
        leftRoot: '/h/left',
        baseRoot: '/h/base',
        rightRoot: '/h/right',
        permanentDelete: false,
        stats: {
          totalFiles: 1, unchanged: 0, changedLeft: 0, changedRight: 0, changedBothSame: 0,
          conflicts: 0, addedLeft: 0, addedRight: 0, addedBothSame: 0,
          deletedLeft: 1, deletedRight: 0, deletedBoth: 0, autoMergeableConflicts: 0, elapsedMs: 0,
        },
        entries: [{
          relPath: 'stale.txt', name: 'stale.txt', parentRel: '', depth: 0, isDir: false,
          status: 'deletedLeft', action: 'delete', left: null, base: null, right: null,
          isText: true, autoMergeable: null, detail: null,
        }],
      },
      '/h/merge-out',
    );
    assert.equal(mergeReport.deletedItems, 1);
    assert.ok(trashed.includes('/h/merge-out/stale.txt'));

    fsMap.set('/h/right/perm.txt', Buffer.from('bye'));
    const permSync = await web.executeFolderSyncWeb(
      '/h/left',
      '/h/right',
      [{ relPath: 'perm.txt', isDir: false, action: 'deleteRight', enabled: true, size: 3, reason: 'mirror' }],
      { useTrash: false },
    );
    assert.equal(permSync.deletedItems, 1);
    assert.deepEqual(permanentDeleted, ['/h/right/perm.txt']);

    // 5. Cooperative cancelScanJobWeb aborts active compareFoldersWeb & triggers harmonyCancelScan()
    await assert.rejects(
      () =>
        web.compareFoldersWeb('/h/left', '/h/right', BASE_FOLDER_OPTS, {
          jobId: 'folder-cancel-job',
          onScanProgress: () => {
            web.cancelScanJobWeb('folder-cancel-job');
          },
        }),
      (err) => err && err.name === 'AbortError',
    );
    assert.equal(web.harmonyIsScanCancelled(), true);
    web.harmonyResetScanCancel();
    assert.equal(web.harmonyIsScanCancelled(), false);

    // 6. Chunked readLargeTextWindowWeb & findNextLargeTextDiffWindowWeb (zero readFileBase64 calls!)
    const win0 = await web.readLargeTextWindowWeb('/h/big/left.log', '/h/big/right.log', 0, 200);
    assert.equal(win0.totalWindows, 3);
    assert.equal(win0.leftStartLine, 1);
    assert.equal(win0.hasMoreLeft, true);
    assert.equal(win0.leftContent.split('\n').length, 200);
    assert.equal(win0.leftContent, win0.rightContent);
    assert.ok(chunkReadCalls.length > 0);

    const diffWin = await web.findNextLargeTextDiffWindowWeb('/h/big/left.log', '/h/big/right.log', 0, 200);
    assert.equal(diffWin, 1);
    const win1 = await web.readLargeTextWindowWeb('/h/big/left.log', '/h/big/right.log', 1, 200);
    assert.equal(win1.leftStartLine, 201);
    assert.match(win1.rightContent, /EDITED_IN_WIN1/);
  } finally {
    if (prevWindow === undefined) delete globalThis.window;
    else globalThis.window = prevWindow;
  }
});
