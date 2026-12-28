import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import esbuild from 'esbuild';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const UI_ROOT = path.resolve(__dirname, '..');
const REPO_ROOT = path.resolve(UI_ROOT, '..');

async function loadTsModule(relPath) {
  const entry = path.join(UI_ROOT, relPath);
  const built = esbuild.buildSync({
    entryPoints: [entry],
    bundle: true,
    format: 'esm',
    platform: 'node',
    target: 'es2022',
    define: {
      __APP_VERSION__: '"1.9.0-test"',
    },
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

const web = await loadTsModule('src/api/webEngine.ts');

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

// ============================================================================
// Track 1: HarmonyOS ArkWeb JSProxy HuaweiIapBridge + .reg UTD Parity (A7)
// ============================================================================

test('A7: HarmonyBridge imports/instantiates HuaweiIapBridge and Index.ets exposes all 4 IAP methods', () => {
  const harmonyRoot = path.join(REPO_ROOT, 'harmony-pc', 'entry', 'src', 'main');
  const iapSrc = fs.readFileSync(path.join(harmonyRoot, 'ets', 'bridge', 'HuaweiIapBridge.ets'), 'utf8');
  const bridgeSrc = fs.readFileSync(path.join(harmonyRoot, 'ets', 'bridge', 'HarmonyBridge.ets'), 'utf8');
  const indexSrc = fs.readFileSync(path.join(harmonyRoot, 'ets', 'pages', 'Index.ets'), 'utf8');
  const modSrc = fs.readFileSync(path.join(harmonyRoot, 'module.json5'), 'utf8');
  const utdSrc = fs.readFileSync(
    path.join(harmonyRoot, 'resources', 'rawfile', 'arkdata', 'utd', 'utd.json5'),
    'utf8',
  );

  // Store compliance: commercial IAP stays disabled by default in the free offline build
  assert.match(iapSrc, /export\s+const\s+ENABLE_HUAWEI_IAP:\s*boolean\s*=\s*false;/);

  // HarmonyBridge imports & instantiates HuaweiIapBridge
  assert.match(
    bridgeSrc,
    /import\s*\{[^}]*\bHuaweiIapBridge\b[^}]*\}\s*from\s*['"]\.\/HuaweiIapBridge['"]/,
  );
  assert.match(bridgeSrc, /new\s+HuaweiIapBridge\s*\(\s*\)/);

  const iapMethods = [
    'getHuaweiIapStatus',
    'listHuaweiIapProducts',
    'purchaseHuaweiIapProduct',
    'restoreHuaweiIapPurchases',
  ];
  const mlMatch = indexSrc.match(/methodList\s*:\s*\[([^\]]*)\]/s);
  const amlMatch = indexSrc.match(/asyncMethodList\s*:\s*\[([^\]]*)\]/s);
  assert.ok(mlMatch && amlMatch, 'Index.ets must declare methodList and asyncMethodList');

  for (const fn of iapMethods) {
    assert.ok(
      mlMatch[1].includes(`'${fn}'`),
      `Index.ets methodList must expose '${fn}'`,
    );
    assert.ok(
      !amlMatch[1].includes(`'${fn}'`),
      `Index.ets asyncMethodList must NOT contain return-value method '${fn}'`,
    );
    assert.match(
      bridgeSrc,
      new RegExp(`^\\s{2}(?:async\\s+)?${fn}\\s*\\(`, 'm'),
      `HarmonyBridge.ets must implement public method '${fn}'`,
    );
  }

  // .reg file UTD / MIME association in module.json5 and utd.json5
  assert.ok(modSrc.includes('"cn.fwpt.cleardiff.registry"'));
  assert.ok(modSrc.includes('"text/x-registry"'));
  assert.ok(utdSrc.includes('"cn.fwpt.cleardiff.registry"'));
  assert.ok(utdSrc.includes('".reg"'));
  assert.ok(utdSrc.includes('"text/x-registry"'));
});

// ============================================================================
// Track 2 — B16: Registry Compare Engine (registryEngine.ts)
// ============================================================================

test('B16: registryEngine parses UTF-16LE/UTF-8 .reg types, compares camelCase DTO, and applies edits', () => {
  const leftReg = [
    'Windows Registry Editor Version 5.00',
    '',
    '[HKEY_CURRENT_USER\\Software\\ClearDiff]',
    '@="DefaultVal"',
    '"Theme"="dark"',
    '"Port"=dword:00001f90',
    '"BigStamp"=hex(b):01,00,00,00,00,00,00,00',
    '"InstallDir"=hex(2):25,00,50,00,41,00,54,00,48,00,25,00,00,00',
    '"Paths"=hex(7):41,00,00,00,42,00,00,00,00,00',
    '"RawBlob"=hex:de,ad,\\',
    '  be,ef',
    '"RemovedVal"=-',
    '',
    '[-HKEY_CURRENT_USER\\Software\\LegacyApp]',
    '',
  ].join('\r\n');

  const rightReg = [
    'Windows Registry Editor Version 5.00',
    '',
    '[HKEY_CURRENT_USER\\SOFTWARE\\cleardiff]',
    '@="DefaultVal"',
    '"Theme"="light"',
    '"Port"=dword:00001f90',
    '"BigStamp"=hex(b):02,00,00,00,00,00,00,00',
    '"InstallDir"=hex(2):25,00,50,00,41,00,54,00,48,00,25,00,00,00',
    '"Paths"=hex(7):41,00,00,00,43,00,00,00,00,00',
    '"AddedOnly"="hello"',
    '',
  ].join('\r\n');

  const doc = web.parseRegTextWeb(leftReg);
  const key = doc.keys['HKEY_CURRENT_USER\\Software\\ClearDiff'];
  assert.ok(key);
  assert.equal(key.values['@'].dataDisplay, 'DefaultVal');
  assert.equal(key.values.Port.valueType, 'dword');
  assert.equal(key.values.Port.dataDisplay, '0x00001f90 (8080)');
  assert.equal(key.values.BigStamp.valueType, 'qword');
  assert.equal(key.values.BigStamp.dataDisplay, '0x0000000000000001 (1)');
  assert.equal(key.values.InstallDir.valueType, 'expandString');
  assert.equal(key.values.InstallDir.dataDisplay, '%PATH%');
  assert.equal(key.values.Paths.valueType, 'multiString');
  assert.equal(key.values.Paths.dataDisplay, 'A\nB');
  assert.equal(key.values.RawBlob.valueType, 'binary');
  assert.equal(key.values.RawBlob.dataDisplay, 'DE AD BE EF');
  assert.equal(key.values.RemovedVal.valueType, 'deleteMarker');
  assert.equal(doc.keys['HKEY_CURRENT_USER\\Software\\LegacyApp'].deleted, true);

  // UTF-16LE BOM serialization + byte round-trip
  const utf16Bytes = web.serializeRegUtf16LeWeb(doc);
  assert.equal(utf16Bytes[0], 0xff);
  assert.equal(utf16Bytes[1], 0xfe);
  const roundTripped = web.parseRegBytesWeb(utf16Bytes);
  assert.equal(
    roundTripped.keys['HKEY_CURRENT_USER\\Software\\ClearDiff'].values.RawBlob.dataDisplay,
    'DE AD BE EF',
  );
  assert.equal(
    roundTripped.keys['HKEY_CURRENT_USER\\Software\\ClearDiff'].values.InstallDir.dataDisplay,
    '%PATH%',
  );

  // Compare exact camelCase DTO shape (case-insensitive key matching!)
  const cmp = web.compareRegistryTextWeb(leftReg, rightReg, 'left.reg', 'right.reg');
  assert.equal(cmp.leftSource, 'left.reg');
  assert.equal(cmp.rightSource, 'right.reg');
  assert.equal(cmp.leftIsLive, false);
  assert.equal(cmp.rightIsLive, false);
  assert.equal(cmp.totalKeys, 2);
  assert.equal(cmp.diffKeys, 2);
  assert.equal(cmp.equalValues, 3); // @, Port, InstallDir
  assert.equal(cmp.modifiedValues, 3); // Theme, BigStamp, Paths
  assert.equal(cmp.leftOnlyValues, 3); // RawBlob, RemovedVal, LegacyApp deleted key
  assert.equal(cmp.rightOnlyValues, 1); // AddedOnly
  assert.ok(Array.isArray(cmp.keyPaths) && cmp.keyPaths.length === 2);

  // Apply structured edits and verify round-trip
  const editRes = web.applyRegEditsWeb(leftReg, [
    { keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiff', valueName: 'Theme', valueType: 'string', dataDisplay: 'eyecare' },
    { keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiff', valueName: 'Port', valueType: 'dword', dataDisplay: '9090' },
    { keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiff', valueName: 'RawBlob', deleteValue: true },
    { keyPath: 'HKEY_CURRENT_USER\\Software\\LegacyApp', deleteKey: true },
  ]);
  assert.equal(editRes.appliedCount, 4);
  const afterEdit = web.parseRegBytesWeb(editRes.bytesUtf16Le);
  const editedKey = afterEdit.keys['HKEY_CURRENT_USER\\Software\\ClearDiff'];
  assert.equal(editedKey.values.Theme.dataDisplay, 'eyecare');
  assert.equal(editedKey.values.Port.dataDisplay, '0x00002382 (9090)');
  assert.equal(editedKey.values.RawBlob, undefined);
  assert.equal(afterEdit.keys['HKEY_CURRENT_USER\\Software\\LegacyApp'], undefined);
});

// ============================================================================
// Track 2 — B6, B7, B8, B9, B11: Text Diff, Line Details, Merge & Patch Preview
// ============================================================================

test('B7 & B8: ignoreColumns, ignoreDelimited (single & multiline), and manual line ignores work in diffTextWeb', () => {
  // 1. ignoreColumns: fixed-width timestamps in cols 1..20
  const logL = '2026-01-01 10:00:01 INFO Server started\n2026-01-01 10:00:02 WARN Slow query';
  const logR = '2026-12-28 23:59:59 INFO Server started\n2026-12-28 23:59:59 WARN Slow query';
  const colDiff = web.diffTextWeb(logL, logR, {
    ...BASE_DIFF_OPTS,
    ignoreColumns: [[1, 20]],
  });
  assert.equal(colDiff.stats.totalHunks, 0);
  assert.equal(colDiff.stats.unimportantLines, 2);
  assert.equal(colDiff.rows[0].leftText, '2026-01-01 10:00:01 INFO Server started');

  // 2. ignoreDelimited: multiline page banner + case-insensitive inline token
  const docL = 'Header\n/*BEGIN\nGenerated 2025\nEND*/\nValue = 42\n<<meta:alpha>>End';
  const docR = 'Header\n/*BEGIN\nGenerated 2026\nEND*/\nValue = 42\n<<META:beta>>End';
  const delimDiff = web.diffTextWeb(docL, docR, {
    ...BASE_DIFF_OPTS,
    ignoreDelimited: [
      { start: '/*BEGIN', end: 'END*/', multiline: true },
      { start: '<<meta:', end: '>>', caseInsensitive: true, multiline: false },
    ],
  });
  assert.equal(delimDiff.stats.totalHunks, 0);

  // 3. Manual session ignoredLeftLines / ignoredRightLines
  const manualDiff = web.diffTextWeb('a\nold_b\nc\nold_d', 'a\nnew_b\nc\nnew_d', {
    ...BASE_DIFF_OPTS,
    ignoredLeftLines: [2],
    ignoredRightLines: [2],
  });
  assert.equal(manualDiff.stats.totalHunks, 1);
  assert.equal(manualDiff.stats.changedLines, 1);
  assert.equal(manualDiff.stats.unimportantLines, 1);
  assert.equal(manualDiff.rows[1].kind, 'unimportant');
  assert.equal(manualDiff.rows[1].manuallyIgnored, true);
  assert.equal(manualDiff.rows[3].kind, 'changed');
});

test('B6: computeLineDetailAlignmentWeb aligns chars & UTF-8 hex bytes and flags invisible/homoglyph chars', () => {
  // Left has Latin 'a' + normal space; Right has Cyrillic 'а' (U+0430) + ZWSP + NBSP
  const detail = web.computeLineDetailAlignmentWeb('cat ok', 'c\u0430t\u200B\u00A0ok');
  assert.equal(detail.leftChars.length, detail.rightChars.length);
  assert.equal(detail.leftHexBytes.length, detail.rightHexBytes.length);

  const homoglyphSlot = detail.rightChars.find((c) => c.codepoint === 0x0430);
  assert.ok(homoglyphSlot);
  assert.equal(homoglyphSlot.invisibleTag, 'HOMOGLYPH');
  assert.equal(homoglyphSlot.utf8Hex, 'D0 B0');
  assert.equal(homoglyphSlot.changed, true);

  const zwspSlot = detail.rightChars.find((c) => c.codepoint === 0x200b);
  assert.ok(zwspSlot);
  assert.equal(zwspSlot.invisibleTag, 'ZWSP');

  const nbspSlot = detail.rightChars.find((c) => c.codepoint === 0x00a0);
  assert.ok(nbspSlot);
  assert.equal(nbspSlot.invisibleTag, 'NBSP');

  assert.ok(detail.invisibleWarnings.some((w) => /homoglyph/i.test(w)));
  assert.ok(detail.invisibleWarnings.some((w) => /ZWSP/.test(w)));
  assert.ok(detail.invisibleWarnings.some((w) => /NBSP/.test(w)));
});

test('B9: mergeTwoWayLinesWeb and mergeThreeWayWeb with manualAnchors align cleanly', () => {
  const twoWay = web.mergeTwoWayLinesWeb('a\nb_left\nc\nonly_left', 'a\nb_right\nc\nonly_right_1\nonly_right_2');
  assert.equal(twoWay.equalHunkCount, 2);
  assert.equal(twoWay.diffHunkCount, 2);
  assert.equal(twoWay.unresolvedCount, 2);
  assert.equal(twoWay.hunks[0].kind, 'equal');
  assert.equal(twoWay.hunks[0].choice, 'autoEqual');
  assert.equal(twoWay.hunks[1].kind, 'modified');
  assert.equal(twoWay.hunks[1].choice, 'unresolved');

  const base = ['hdr', 'x1', 'ANCHOR', 'y1'].join('\n');
  const left = ['hdr_L', 'x1', 'ANCHOR', 'y1'].join('\n');
  const right = ['hdr', 'x1', 'ANCHOR', 'y1_R'].join('\n');
  const merged = web.mergeThreeWayWeb(left, base, right, {
    manualAnchors: [{ baseLine: 3, leftLine: 3, rightLine: 3 }],
  });
  assert.equal(merged.conflictCount, 0);
  assert.equal(merged.mergedText, ['hdr_L', 'x1', 'ANCHOR', 'y1_R'].join('\n'));
  assert.ok(merged.hunks.some((h) => h.baseStart === 3 && h.baseLines[0] === 'ANCHOR' && h.kind === 'equal'));
});

test('B11: buildPatchSideBySidePreviewWeb renders multi-file side-by-side hunks with inline highlights', () => {
  const patch = [
    'diff --git a/src/app.ts b/src/app.ts',
    '--- a/src/app.ts',
    '+++ b/src/app.ts',
    '@@ -1,4 +1,5 @@ export function run()',
    ' const mode = "prod";',
    '-const port = 8080;',
    '+const port = 9090;',
    '+const tls = true;',
    ' export { mode, port };',
    'diff --git a/old_name.txt b/new_name.txt',
    'similarity index 100%',
    'rename from old_name.txt',
    'rename to new_name.txt',
    'diff --git a/logo.png b/logo.png',
    'Binary files a/logo.png and b/logo.png differ',
  ].join('\n');

  const preview = web.buildPatchSideBySidePreviewWeb(patch);
  assert.equal(preview.totalFiles, 3);
  assert.equal(preview.totalAddedLines, 2);
  assert.equal(preview.totalRemovedLines, 1);

  const f0 = preview.files[0];
  assert.equal(f0.status, 'modified');
  assert.equal(f0.hunks.length, 1);
  assert.equal(f0.hunks[0].section, 'export function run()');
  assert.equal(f0.hunks[0].addedLines, 2);
  assert.equal(f0.hunks[0].removedLines, 1);
  const changedRow = f0.hunks[0].rows.find((r) => r.kind === 'changed');
  assert.ok(changedRow);
  assert.equal(changedRow.oldLineNo, 2);
  assert.equal(changedRow.newLineNo, 2);
  assert.ok(changedRow.oldSpans?.some((s) => s.changed && s.text.includes('8')));
  assert.ok(changedRow.newSpans?.some((s) => s.changed && s.text.includes('9')));

  assert.equal(preview.files[1].status, 'renamed');
  assert.equal(preview.files[1].oldPath, 'old_name.txt');
  assert.equal(preview.files[1].newPath, 'new_name.txt');
  assert.equal(preview.files[2].isBinary, true);
});

// ============================================================================
// Track 2 — B1, B2, B3, B5, B17: Folder Alignment, Flatten, Keywords, Mode & Move
// ============================================================================

test('B1, B2, B3, B5, B17: folderEngine supports overrides, manualAlign, Unicode NFC, flatten, keywords, archiveCompareMode, ignoredRelPaths & movePathWeb', async () => {
  const enc = (s) => new TextEncoder().encode(s);

  // 1. Unicode NFC vs NFD + Alignment Overrides + Manual Alignments + Ignored Rel Paths
  await web.writeRawBytesWeb('demo://v19-align-l/cafe\u0301.txt', enc('espresso'), false);
  await web.writeRawBytesWeb('demo://v19-align-r/caf\u00e9.txt', enc('espresso'), false);
  await web.writeRawBytesWeb('demo://v19-align-l/banner.gif', enc('same-img'), false);
  await web.writeRawBytesWeb('demo://v19-align-r/banner.png', enc('same-img'), false);
  await web.writeRawBytesWeb('demo://v19-align-l/manual_a.txt', enc('hello'), false);
  await web.writeRawBytesWeb('demo://v19-align-r/manual_b.txt', enc('world'), false);
  await web.writeRawBytesWeb('demo://v19-align-l/skip_me.txt', enc('left-v1'), false);
  await web.writeRawBytesWeb('demo://v19-align-r/skip_me.txt', enc('right-v2'), false);

  const alignRes = await web.compareFoldersWeb('demo://v19-align-l', 'demo://v19-align-r', {
    ...BASE_FOLDER_OPTS,
    normalizeUnicodeFilenames: true,
    alignmentOverrides: [{ leftPattern: '*.gif', rightPattern: '*.png', enabled: true }],
    manualAlignments: [{ leftRel: 'manual_a.txt', rightRel: 'manual_b.txt' }],
    ignoredRelPaths: ['skip_me.txt'],
  });
  const byRel = new Map(alignRes.entries.map((e) => [e.relPath, e]));

  assert.equal(byRel.get('caf\u00e9.txt')?.status, 'same');
  assert.equal(byRel.get('banner.gif')?.status, 'same');
  assert.equal(byRel.get('banner.gif')?.alignedRightRelPath, 'banner.png');
  assert.equal(byRel.get('manual_a.txt')?.manuallyAligned, true);
  assert.equal(byRel.get('manual_a.txt')?.alignedRightRelPath, 'manual_b.txt');
  assert.ok(['diff', 'leftNewer', 'rightNewer'].includes(byRel.get('manual_a.txt').status));
  assert.equal(byRel.get('skip_me.txt')?.manuallyIgnored, true);
  assert.equal(byRel.get('skip_me.txt')?.status, 'same');

  // 2. ignoreFolderStructure with unique & duplicate basenames
  await web.writeRawBytesWeb('demo://v19-flat-l/dirA/unique.txt', enc('u'), false);
  await web.writeRawBytesWeb('demo://v19-flat-r/dirZ/unique.txt', enc('u'), false);
  await web.writeRawBytesWeb('demo://v19-flat-l/modA/index.ts', enc('a'), false);
  await web.writeRawBytesWeb('demo://v19-flat-l/modB/index.ts', enc('b'), false);
  await web.writeRawBytesWeb('demo://v19-flat-r/modA/index.ts', enc('a'), false);
  const flatRes = await web.compareFoldersWeb('demo://v19-flat-l', 'demo://v19-flat-r', {
    ...BASE_FOLDER_OPTS,
    ignoreFolderStructure: true,
  });
  assert.ok(flatRes.entries.every((e) => !e.isDir && e.depth === 0));
  const flatUnique = flatRes.entries.find((e) => e.name === 'unique.txt');
  assert.equal(flatUnique?.status, 'same');
  const dupEntries = flatRes.entries.filter((e) => e.duplicateNameGroup === 'index.ts');
  assert.equal(dupEntries.length, 2);
  assert.ok(dupEntries.some((e) => e.name.includes('[modA]') && e.status === 'same'));
  assert.ok(dupEntries.some((e) => e.name.includes('[modB]') && e.status === 'leftOrphan'));

  // 3. contentIncludeKeyword & contentExcludeKeyword
  await web.writeRawBytesWeb('demo://v19-kw-l/match.txt', enc('Order TODO: ship'), false);
  await web.writeRawBytesWeb('demo://v19-kw-r/match.txt', enc('Order TODO: ship'), false);
  await web.writeRawBytesWeb('demo://v19-kw-l/excluded.txt', enc('Order TODO: SECRET'), false);
  await web.writeRawBytesWeb('demo://v19-kw-r/excluded.txt', enc('Order TODO: SECRET'), false);
  await web.writeRawBytesWeb('demo://v19-kw-l/other.txt', enc('Nothing here'), false);
  const kwRes = await web.compareFoldersWeb('demo://v19-kw-l', 'demo://v19-kw-r', {
    ...BASE_FOLDER_OPTS,
    contentIncludeKeyword: 'todo',
    contentExcludeKeyword: 'secret',
    contentKeywordCaseSensitive: false,
  });
  const kwFiles = kwRes.entries.filter((e) => !e.isDir).map((e) => e.relPath);
  assert.deepEqual(kwFiles, ['match.txt']);

  // 4. archiveCompareMode ('expand' vs 'binary' vs 'documentText')
  const rtfL = enc('{\\rtf1\\ansi{\\info{\\author A}}Shared Contract}');
  const rtfR = enc('{\\rtf1\\ansi{\\info{\\author B}}Shared Contract}');
  await web.writeRawBytesWeb('demo://v19-arch-l/contract.rtf', rtfL, false);
  await web.writeRawBytesWeb('demo://v19-arch-r/contract.rtf', rtfR, false);
  await web.writeRawBytesWeb('demo://v19-arch-l/pkg.zip', enc('PK\x03\x04dummy'), false);
  await web.writeRawBytesWeb('demo://v19-arch-r/pkg.zip', enc('PK\x03\x04dummy'), false);

  const binMode = await web.compareFoldersWeb('demo://v19-arch-l', 'demo://v19-arch-r', {
    ...BASE_FOLDER_OPTS,
    criteria: 'rulesBased',
    archiveCompareMode: 'binary',
  });
  const binByRel = new Map(binMode.entries.map((e) => [e.relPath, e]));
  assert.equal(binByRel.get('pkg.zip')?.isArchive, false);
  assert.notEqual(binByRel.get('contract.rtf')?.status, 'same');

  const docMode = await web.compareFoldersWeb('demo://v19-arch-l', 'demo://v19-arch-r', {
    ...BASE_FOLDER_OPTS,
    criteria: 'binary',
    archiveCompareMode: 'documentText',
  });
  const docByRel = new Map(docMode.entries.map((e) => [e.relPath, e]));
  assert.equal(docByRel.get('contract.rtf')?.status, 'same');

  // 5. movePathWeb cross-directory file & folder move + safety rejection
  await web.writeRawBytesWeb('demo://v19-mv/src/a.txt', enc('move-me'), false);
  const movedTo = await web.movePathWeb('demo://v19-mv/src/a.txt', 'demo://v19-mv/dst/b.txt');
  assert.equal(movedTo, 'demo://v19-mv/dst/b.txt');
  const movedDoc = await web.readTextFileWeb('demo://v19-mv/dst/b.txt');
  assert.equal(movedDoc.content, 'move-me');
  await assert.rejects(() => web.readRawBytesWeb('demo://v19-mv/src/a.txt'));
  await assert.rejects(
    () => web.movePathWeb('demo://v19-mv/dst', 'demo://v19-mv/dst/nested'),
    /子目录|inside it/,
  );
  await assert.rejects(
    () => web.movePathWeb('demo://v19-mv/../escape', 'demo://v19-mv/out'),
    /遍历|traversal/,
  );
});

// ============================================================================
// Track 2 — B12 & B15: HTML <table>, sortBeforeCompare, JSON & ODS Serialization
// ============================================================================

test('B12 & B15: parseHtmlTablesWeb, sortBeforeCompare, and JSON/ODS serialization round-trip', async () => {
  const htmlLeft = `
    <html>
      <head><script>const fake = "<table><tr><td>ignore</td></tr></table>";</script></head>
      <body>
        <table id="prices">
          <caption>Q1 Pricing</caption>
          <thead><tr><th>SKU</th><th>Price &amp; Tax</th></tr></thead>
          <tbody>
            <tr><td>B-2</td><td>200</td></tr>
            <tr><td>A-1</td><td>100</td></tr>
          </tbody>
        </table>
        <table aria-label="Summary">
          <tr><th colspan="2">Total</th></tr>
          <tr><td>Count</td><td>2&#x20;items</td></tr>
        </table>
      </body>
    </html>
  `;
  const htmlRight = `
    <html>
      <body>
        <table id="prices">
          <caption>Q1 Pricing</caption>
          <thead><tr><th>SKU</th><th>Price &amp; Tax</th></tr></thead>
          <tbody>
            <tr><td>A-1</td><td>100</td></tr>
            <tr><td>B-2</td><td>200</td></tr>
          </tbody>
        </table>
      </body>
    </html>
  `;

  const parsedHtml = web.parseHtmlTablesWeb(htmlLeft);
  assert.deepEqual(parsedHtml.sheetNames, ['Q1 Pricing', 'Summary']);
  assert.equal(parsedHtml.tables[0].rows[0][1], 'Price & Tax');
  assert.equal(parsedHtml.tables[1].rows[0].length, 2); // colspan expanded!
  assert.equal(parsedHtml.tables[1].rows[1][1], '2 items');

  // sortBeforeCompare aligns reordered HTML tables as 100% identical while preserving source row numbers
  const sortedCmp = web.compareTablesWeb(htmlLeft, htmlRight, {
    format: 'html',
    hasHeader: true,
    sortBeforeCompare: true,
  });
  assert.equal(sortedCmp.stats.sameRows, 2);
  assert.equal(sortedCmp.stats.diffRows, 0);
  assert.equal(sortedCmp.rows[0].leftRowNo, 2); // A-1 was row 2 on left
  assert.equal(sortedCmp.rows[0].rightRowNo, 1); // A-1 was row 1 on right

  // JSON serialization helper (objects & arrays)
  const jsonObjs = web.serializeJsonTableWeb(['id', 'name'], [['1', 'Alice'], ['2', 'Bob']], 'objects');
  assert.deepEqual(JSON.parse(jsonObjs), [
    { id: '1', name: 'Alice' },
    { id: '2', name: 'Bob' },
  ]);
  const jsonArrs = web.serializeJsonTableWeb(['id', 'name'], [['1', 'Alice']], 'arrays');
  assert.deepEqual(JSON.parse(jsonArrs), [['id', 'name'], ['1', 'Alice']]);

  // ODS binary serialization + parseOdsSheet + saveTableCellEditsWeb round-trip
  const odsBytes = web.serializeOdsBytesWeb([
    { name: 'Budget', rows: [['Item', 'Cost'], ['Laptop', '999']] },
    { name: 'Notes', rows: [['Owner'], ['Team']] },
  ]);
  const parsedOds = await web.parseOdsSheet(odsBytes, 'Budget');
  assert.deepEqual(parsedOds.sheetNames, ['Budget', 'Notes']);
  assert.deepEqual(parsedOds.rows, [['Item', 'Cost'], ['Laptop', '999']]);

  await web.writeRawBytesWeb('demo://v19-table/budget.ods', odsBytes, false);
  const editedCount = await web.saveTableCellEditsWeb(
    'demo://v19-table/budget.ods',
    null,
    true,
    [{ rowNo: 1, column: 1, value: '1299' }],
    'Budget',
  );
  assert.equal(editedCount, 1);
  const reloadedOds = await web.parseOdsSheet(await web.readRawBytesWeb('demo://v19-table/budget.ods'), 'Budget');
  assert.deepEqual(reloadedOds.rows, [['Item', 'Cost'], ['Laptop', '1299']]);
  const preservedSheet = await web.parseOdsSheet(await web.readRawBytesWeb('demo://v19-table/budget.ods'), 'Notes');
  assert.deepEqual(preservedSheet.rows, [['Owner'], ['Team']]);

  // JSON file cell edit write-back
  await web.saveTextFileWeb('demo://v19-table/items.json', jsonObjs, 'UTF-8', 'LF', false);
  const jsonEdits = await web.saveTableCellEditsWeb('demo://v19-table/items.json', null, true, [
    { rowNo: 2, column: 1, value: 'Bobby' },
  ]);
  assert.equal(jsonEdits, 1);
  const reloadedJson = JSON.parse((await web.readTextFileWeb('demo://v19-table/items.json')).content);
  assert.equal(reloadedJson[1].name, 'Bobby');
});

// ============================================================================
// Track 2 — B13 & B14: Hex Find/Replace, Diff-Only Fold Page & Picture Replaced Colors
// ============================================================================

test('B13: findAndReplaceHexWeb handles same-length, unequal-length & single-match replacements', async () => {
  const sample = new Uint8Array([0x4d, 0x5a, 0x90, 0x00, 0x4d, 0x5a, 0x90, 0xff]);
  await web.writeRawBytesWeb('demo://v19-hex/edit.bin', sample, false);

  // Same-length hex replacement (replaceAll: false -> only first match)
  const firstOnly = await web.findAndReplaceHexWeb('demo://v19-hex/edit.bin', '4D 5A', 'AA BB', {
    mode: 'hex',
    replaceAll: false,
  });
  assert.equal(firstOnly.replacedCount, 1);
  assert.equal(firstOnly.firstOffset, 0);
  assert.equal(firstOnly.oldSize, 8);
  assert.equal(firstOnly.newSize, 8);
  assert.equal(firstOnly.sha256.length, 64);
  const afterFirst = await web.readRawBytesWeb('demo://v19-hex/edit.bin');
  assert.deepEqual(Array.from(afterFirst), [0xaa, 0xbb, 0x90, 0x00, 0x4d, 0x5a, 0x90, 0xff]);

  // Unequal-length ASCII replacement
  await web.writeRawBytesWeb('demo://v19-hex/text.bin', new TextEncoder().encode('foo-bar-foo'), false);
  const growRes = await web.findAndReplaceHexWeb('demo://v19-hex/text.bin', 'foo', 'QUUX', {
    mode: 'ascii',
    replaceAll: true,
  });
  assert.equal(growRes.replacedCount, 2);
  assert.equal(growRes.oldSize, 11);
  assert.equal(growRes.newSize, 13);
  assert.equal(new TextDecoder().decode(await web.readRawBytesWeb('demo://v19-hex/text.bin')), 'QUUX-bar-QUUX');

  assert.throws(() => web.parseHexPatternWeb('ZZ 12', 'hex'), /Invalid hex|无效/);
});

test('B13: readHexDiffOnlyPageWeb collapses equal rows and reports gap metadata cleanly', async () => {
  const left = new Uint8Array(20 * 16).fill(0x20);
  const right = new Uint8Array(20 * 16).fill(0x20);
  // Row 3 (offset 48) and Row 15 (offset 240) differ
  right[3 * 16 + 2] = 0xff;
  right[15 * 16 + 7] = 0xaa;
  await web.writeRawBytesWeb('demo://v19-hex/fold_l.bin', left, false);
  await web.writeRawBytesWeb('demo://v19-hex/fold_r.bin', right, false);

  const page = await web.readHexDiffOnlyPageWeb(
    'demo://v19-hex/fold_l.bin',
    'demo://v19-hex/fold_r.bin',
    16,
    1, // contextRows = 1 -> windows [2..4] and [14..16]
    0,
    50,
  );
  assert.equal(page.totalDiffRows, 2);
  assert.equal(page.totalVisibleRows, 6);
  assert.equal(page.rows.length, 6);
  assert.equal(page.trailingSkippedEqualRows, 3); // rows 17, 18, 19
  assert.equal(page.trailingGapStartOffset, 17 * 16);
  // Row 2 has 2 skipped equal rows before it (rows 0, 1)
  assert.equal(page.rows[0].offset, 2 * 16);
  assert.equal(page.rows[0].skippedEqualRows, 2);
  assert.equal(page.rows[0].gapStartOffset, 0);
  assert.equal(page.rows[1].offset, 3 * 16);
  assert.equal(page.rows[1].hasDiff, true);
  // Row 14 has 9 skipped equal rows before it (rows 5..13)
  assert.equal(page.rows[3].offset, 14 * 16);
  assert.equal(page.rows[3].skippedEqualRows, 9);
  assert.equal(page.rows[3].gapStartOffset, 5 * 16);
  assert.equal(page.rows[4].offset, 15 * 16);
  assert.equal(page.rows[4].hasDiff, true);
});

test('B14: compareRgbaBuffersWeb ignores replacedColors pairs within tolerance and counts ignoredReplacedPixels', () => {
  // 2x1 RGBA image: pixel 0 changes #FF0000 -> #0000FF (brand recolor), pixel 1 stays #102030
  const left = new Uint8ClampedArray([
    255, 0, 0, 255,
    16, 32, 48, 255,
  ]);
  const right = new Uint8ClampedArray([
    2, 1, 253, 255, // within tolerance=4 of #0000FF
    16, 32, 48, 255,
  ]);

  const withoutRule = web.compareRgbaBuffersWeb(left, 2, 1, right, 2, 1, {
    tolerance: 0,
    ignoreAlpha: true,
  });
  assert.equal(withoutRule.mismatchedPixels, 1);
  assert.equal(withoutRule.ignoredReplacedPixels, 0);
  assert.equal(withoutRule.identical, false);

  const withRule = web.compareRgbaBuffersWeb(left, 2, 1, right, 2, 1, {
    tolerance: 0,
    ignoreAlpha: true,
    replacedColors: [{ leftHex: '#FF0000', rightHex: '#0000FF', tolerance: 4 }],
  });
  assert.equal(withRule.mismatchedPixels, 0);
  assert.equal(withRule.ignoredReplacedPixels, 1);
  assert.equal(withRule.identical, true);
  assert.equal(withRule.diffBbox, null);
});
