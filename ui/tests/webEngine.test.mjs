import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import path from 'node:path';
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
