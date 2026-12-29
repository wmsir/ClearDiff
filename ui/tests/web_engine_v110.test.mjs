import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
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
      __APP_VERSION__: '"1.10.0-test"',
    },
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

const web = await loadTsModule('src/api/webEngine.ts');

// ---------- Synthetic Git Helpers (Loose Objects, Packfile v2 .idx/.pack, .git/index v2/v3) ----------

function sha1Hex(buf) {
  return crypto.createHash('sha1').update(buf).digest('hex');
}

function sha1Raw(buf) {
  return crypto.createHash('sha1').update(buf).digest();
}

function makeGitObject(type, bodyBuf) {
  const payload = Buffer.isBuffer(bodyBuf) ? bodyBuf : Buffer.from(bodyBuf, 'utf8');
  const header = Buffer.from(`${type} ${payload.length}\0`, 'utf8');
  const full = Buffer.concat([header, payload]);
  const sha = sha1Hex(full);
  const compressed = zlib.deflateSync(full);
  return { sha, type, payload, compressed };
}

function makeGitTreeBody(entries) {
  // Sort entries like Git (directories sort with trailing '/')
  const sorted = [...entries].sort((a, b) => {
    const ka = a.mode === '40000' ? `${a.name}/` : a.name;
    const kb = b.mode === '40000' ? `${b.name}/` : b.name;
    return ka < kb ? -1 : ka > kb ? 1 : 0;
  });
  const parts = [];
  for (const e of sorted) {
    parts.push(Buffer.from(`${e.mode} ${e.name}\0`, 'utf8'));
    parts.push(Buffer.from(e.sha, 'hex'));
  }
  return Buffer.concat(parts);
}

function makeGitCommitBody({ treeSha, parentSha = null, author = 'ClearDiff Bot <bot@fwpt.cn> 1767000000 +0800', subject }) {
  const lines = [`tree ${treeSha}`];
  if (parentSha) lines.push(`parent ${parentSha}`);
  lines.push(`author ${author}`);
  lines.push(`committer ${author}`);
  lines.push('');
  lines.push(subject);
  return Buffer.from(lines.join('\n') + '\n', 'utf8');
}

function encodeDeltaVarint(n) {
  const out = [];
  let v = n;
  do {
    let b = v & 0x7f;
    v = Math.floor(v / 128);
    if (v > 0) b |= 0x80;
    out.push(b);
  } while (v > 0);
  return Buffer.from(out);
}

function makeCopyInsertDelta(baseBuf, copyOffset, copyLen, insertBuf) {
  const parts = [encodeDeltaVarint(baseBuf.length), encodeDeltaVarint(copyLen + insertBuf.length)];
  // COPY instruction
  let cmd = 0x80;
  const copyArgs = [];
  if (copyOffset & 0xff) { cmd |= 0x01; copyArgs.push(copyOffset & 0xff); }
  if ((copyOffset >> 8) & 0xff) { cmd |= 0x02; copyArgs.push((copyOffset >> 8) & 0xff); }
  if ((copyOffset >> 16) & 0xff) { cmd |= 0x04; copyArgs.push((copyOffset >> 16) & 0xff); }
  if ((copyOffset >> 24) & 0xff) { cmd |= 0x08; copyArgs.push((copyOffset >> 24) & 0xff); }
  if (copyLen !== 0x10000) {
    if (copyLen & 0xff) { cmd |= 0x10; copyArgs.push(copyLen & 0xff); }
    if ((copyLen >> 8) & 0xff) { cmd |= 0x20; copyArgs.push((copyLen >> 8) & 0xff); }
    if ((copyLen >> 16) & 0xff) { cmd |= 0x40; copyArgs.push((copyLen >> 16) & 0xff); }
  }
  parts.push(Buffer.from([cmd, ...copyArgs]));
  // INSERT instruction(s) (max 127 bytes per insert op)
  for (let off = 0; off < insertBuf.length; off += 127) {
    const chunk = insertBuf.subarray(off, Math.min(insertBuf.length, off + 127));
    parts.push(Buffer.from([chunk.length]), chunk);
  }
  return Buffer.concat(parts);
}

function encodePackObjHeader(typeNum, size) {
  const out = [];
  let first = ((typeNum & 0x07) << 4) | (size & 0x0f);
  let rem = Math.floor(size / 16);
  if (rem > 0) first |= 0x80;
  out.push(first);
  while (rem > 0) {
    let b = rem & 0x7f;
    rem = Math.floor(rem / 128);
    if (rem > 0) b |= 0x80;
    out.push(b);
  }
  return Buffer.from(out);
}

function encodeOfsDeltaNegOffset(distance) {
  const bytes = [distance & 0x7f];
  let rem = Math.floor(distance / 128);
  while (rem > 0) {
    rem -= 1;
    bytes.push(0x80 | (rem & 0x7f));
    rem = Math.floor(rem / 128);
  }
  bytes.reverse();
  return Buffer.from(bytes);
}

/**
 * Builds a spec-compliant Git Packfile v2 (`.pack`) + Pack Index v2 (`.idx`).
 * Each entry: { sha, typeNum (1..4, 6=OFS_DELTA, 7=REF_DELTA), payload (raw object or delta bytes), baseOffset?, baseSha? }
 */
function buildSyntheticPackV2(entries) {
  const packHeader = Buffer.alloc(12);
  packHeader.write('PACK', 0, 'ascii');
  packHeader.writeUInt32BE(2, 4);
  packHeader.writeUInt32BE(entries.length, 8);

  const packChunks = [packHeader];
  let offset = 12;
  const meta = [];

  for (const entry of entries) {
    const entryOffset = offset;
    const hdr = encodePackObjHeader(entry.typeNum, entry.payload.length);
    const extraParts = [];
    if (entry.typeNum === 6) {
      const distance = entryOffset - entry.baseOffset;
      extraParts.push(encodeOfsDeltaNegOffset(distance));
    } else if (entry.typeNum === 7) {
      extraParts.push(Buffer.from(entry.baseSha, 'hex'));
    }
    const deflated = zlib.deflateSync(entry.payload);
    const fullEntry = Buffer.concat([hdr, ...extraParts, deflated]);
    packChunks.push(fullEntry);
    const crc = web.computeCrc32Web(new Uint8Array(fullEntry));
    meta.push({ sha: entry.sha, shaBuf: Buffer.from(entry.sha, 'hex'), offset: entryOffset, crc });
    offset += fullEntry.length;
  }

  const packBody = Buffer.concat(packChunks);
  const packChecksum = sha1Raw(packBody);
  const packBytes = Buffer.concat([packBody, packChecksum]);

  // Build .idx v2 sorted by 20-byte SHA-1
  const sorted = [...meta].sort((a, b) => Buffer.compare(a.shaBuf, b.shaBuf));
  const idxMagic = Buffer.from([0xff, 0x74, 0x4f, 0x63, 0x00, 0x00, 0x00, 0x02]);
  const fanout = Buffer.alloc(256 * 4);
  let countSoFar = 0;
  let si = 0;
  for (let b = 0; b < 256; b++) {
    while (si < sorted.length && sorted[si].shaBuf[0] === b) {
      countSoFar++;
      si++;
    }
    fanout.writeUInt32BE(countSoFar, b * 4);
  }
  const namesBuf = Buffer.concat(sorted.map((m) => m.shaBuf));
  const crcBuf = Buffer.alloc(sorted.length * 4);
  const offBuf = Buffer.alloc(sorted.length * 4);
  for (let i = 0; i < sorted.length; i++) {
    crcBuf.writeUInt32BE(sorted[i].crc >>> 0, i * 4);
    offBuf.writeUInt32BE(sorted[i].offset >>> 0, i * 4);
  }
  const idxBody = Buffer.concat([idxMagic, fanout, namesBuf, crcBuf, offBuf, packChecksum]);
  const idxChecksum = sha1Raw(idxBody);
  const idxBytes = Buffer.concat([idxBody, idxChecksum]);

  return {
    packBytes: new Uint8Array(packBytes),
    idxBytes: new Uint8Array(idxBytes),
    offsetsBySha: new Map(meta.map((m) => [m.sha, m.offset])),
  };
}

function buildGitIndexBuffer(version, entries) {
  const hdr = Buffer.alloc(12);
  hdr.write('DIRC', 0, 'ascii');
  hdr.writeUInt32BE(version, 4);
  hdr.writeUInt32BE(entries.length, 8);
  const chunks = [hdr];

  for (const e of entries) {
    const nameBuf = Buffer.from(e.path, 'utf8');
    const extended = version >= 3 && Boolean(e.extended);
    const fixed = Buffer.alloc(62 + (extended ? 2 : 0), 0);
    fixed.writeUInt32BE(e.mode ?? 0o100644, 24);
    fixed.writeUInt32BE(e.fileSize ?? 0, 36);
    Buffer.from(e.sha1, 'hex').copy(fixed, 40);
    const flags = (((e.stage ?? 0) & 0x3) << 12) | (extended ? 0x4000 : 0) | Math.min(0x0fff, nameBuf.length);
    fixed.writeUInt16BE(flags, 60);
    const unpadded = fixed.length + nameBuf.length;
    const padded = (unpadded + 8) & ~7;
    const padLen = padded - unpadded;
    chunks.push(fixed, nameBuf, Buffer.alloc(padLen, 0));
  }
  const body = Buffer.concat(chunks);
  return new Uint8Array(Buffer.concat([body, sha1Raw(body)]));
}

// ============================================================================
// Track 1: HarmonyOS Native Capabilities (43 -> 47 JSProxy Methods) & CI Parity
// ============================================================================

test('Track 1: HarmonyBridge.ets, Index.ets & release.yml expose all 4 new v1.10.0 methods (47/47 JSProxy parity)', () => {
  const harmonyRoot = path.join(REPO_ROOT, 'harmony-pc', 'entry', 'src', 'main');
  const bridgeSrc = fs.readFileSync(path.join(harmonyRoot, 'ets', 'bridge', 'HarmonyBridge.ets'), 'utf8');
  const indexSrc = fs.readFileSync(path.join(harmonyRoot, 'ets', 'pages', 'Index.ets'), 'utf8');
  const workflowSrc = fs.readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8');

  const newMethods = [
    'runHarmonyOcr',
    'watchLocalPaths',
    'unwatchLocalPaths',
    'harmonyHttpRequest',
  ];

  const mlMatch = indexSrc.match(/methodList\s*:\s*\[([^\]]*)\]/s);
  const amlMatch = indexSrc.match(/asyncMethodList\s*:\s*\[([^\]]*)\]/s);
  assert.ok(mlMatch && amlMatch, 'Index.ets must declare methodList and asyncMethodList');

  const ml = [...mlMatch[1].matchAll(/'([A-Za-z0-9_]+)'/g)].map((m) => m[1]);
  const aml = [...amlMatch[1].matchAll(/'([A-Za-z0-9_]+)'/g)].map((m) => m[1]);
  assert.equal(ml.length, 43, `Expected 43 methods in methodList, got ${ml.length}`);
  assert.equal(aml.length, 4, `Expected 4 methods in asyncMethodList, got ${aml.length}`);
  assert.equal(ml.length + aml.length, 47, 'Total JSProxy methods must be 47');

  for (const fn of newMethods) {
    assert.ok(ml.includes(fn), `Index.ets methodList must expose '${fn}'`);
    assert.ok(!aml.includes(fn), `Index.ets asyncMethodList must NOT duplicate '${fn}'`);
    assert.match(
      bridgeSrc,
      new RegExp(`^\\s{2}(?:async\\s+)?${fn}\\s*\\(`, 'm'),
      `HarmonyBridge.ets must implement public method '${fn}'`,
    );
    assert.ok(workflowSrc.includes(`"${fn}"`), `release.yml Harmony CI must assert '${fn}'`);
  }

  // Verify CoreVisionKit OCR check, createWatcher 8-path + 300ms debounce, and bounded HTTP guards
  assert.ok(bridgeSrc.includes('SystemCapability.AI.OCR.TextRecognition'));
  assert.ok(bridgeSrc.includes('textRecognition.recognizeText'));
  assert.ok(bridgeSrc.includes('MAX_WATCHED_PATHS = 8'));
  assert.ok(bridgeSrc.includes('WATCH_DEBOUNCE_MS = 300'));
  assert.ok(bridgeSrc.includes('fs.createWatcher'));
  assert.ok(bridgeSrc.includes('MAX_HTTP_RESPONSE_BYTES = 32 * 1024 * 1024'));
  assert.ok(bridgeSrc.includes('MAX_HTTP_TIMEOUT_MS = 30000'));
  assert.ok(bridgeSrc.includes("'PROPFIND'") && bridgeSrc.includes("'MKCOL'") && bridgeSrc.includes("'MOVE'"));
  assert.ok(indexSrc.includes('__cleardiffHarmonyFileChanged'));
  assert.ok(indexSrc.includes('this.bridge.unwatchLocalPaths()'));
});

// ============================================================================
// Track 2A: Pure-TS Real Local .git Engine (Loose + Packfile v2 + OFS/REF Delta + Index v2/v3)
// ============================================================================

test('Track 2A: gitEngineWeb parses .git/index v2/v3, loose objects, and Packfile v2 with OFS_DELTA & REF_DELTA', async () => {
  // 1. Build commit 1 (loose objects on branch `main`, tagged `v1.0.0` in packed-refs)
  const readmeV1 = makeGitObject('blob', '# ClearDiff Repo\nVersion 1.0\n');
  const configV1 = makeGitObject('blob', 'port = 8080\nmode = "dev"\n');
  const legacyV1 = makeGitObject('blob', 'old helper\n');
  const tree1 = makeGitObject(
    'tree',
    makeGitTreeBody([
      { mode: '100644', name: 'README.md', sha: readmeV1.sha },
      { mode: '100644', name: 'config.toml', sha: configV1.sha },
      { mode: '100644', name: 'legacy.txt', sha: legacyV1.sha },
    ]),
  );
  const commit1 = makeGitObject(
    'commit',
    makeGitCommitBody({ treeSha: tree1.sha, subject: 'chore: initial commit v1.0' }),
  );

  // 2. Build commit 2 (ALL packed into a real Git Packfile v2 using base blob, OBJ_OFS_DELTA, OBJ_REF_DELTA!)
  const basePayload = Buffer.from('Alpha line 1\nBeta line 2\nGamma line 3\n', 'utf8');
  const baseBlobObj = makeGitObject('blob', basePayload);

  // OFS_DELTA blob: copies first 25 bytes of basePayload + appends new line
  const ofsInsert = Buffer.from('Delta line 4 (via OFS_DELTA)\n', 'utf8');
  const ofsResultPayload = Buffer.concat([basePayload.subarray(0, 25), ofsInsert]);
  const ofsBlobObj = makeGitObject('blob', ofsResultPayload);
  const ofsDeltaBytes = makeCopyInsertDelta(basePayload, 0, 25, ofsInsert);

  // REF_DELTA blob: references baseBlobObj by 20-byte SHA-1, copies offset 13 len 12 + appends
  const refInsert = Buffer.from('REF_DELTA suffix\n', 'utf8');
  const refResultPayload = Buffer.concat([basePayload.subarray(13, 25), refInsert]);
  const refBlobObj = makeGitObject('blob', refResultPayload);
  const refDeltaBytes = makeCopyInsertDelta(basePayload, 13, 12, refInsert);

  const readmeV2 = makeGitObject('blob', '# ClearDiff Repo\nVersion 2.0\nPackfile verified!\n');

  const tree2 = makeGitObject(
    'tree',
    makeGitTreeBody([
      { mode: '100644', name: 'README.md', sha: readmeV2.sha },
      { mode: '100644', name: 'config.toml', sha: configV1.sha },
      { mode: '100644', name: 'base.txt', sha: baseBlobObj.sha },
      { mode: '100644', name: 'ofs.txt', sha: ofsBlobObj.sha },
      { mode: '100644', name: 'ref.txt', sha: refBlobObj.sha },
    ]),
  );
  const commit2 = makeGitObject(
    'commit',
    makeGitCommitBody({
      treeSha: tree2.sha,
      parentSha: commit1.sha,
      author: 'Harmony Engineer <dev@fwpt.cn> 1767086400 +0800',
      subject: 'feat: packfile v2 OFS_DELTA + REF_DELTA support',
    }),
  );

  // Pack commit2, tree2, readmeV2, baseBlobObj, ofsBlobObj (OFS_DELTA), refBlobObj (REF_DELTA)
  // First compute baseBlobObj offset by packing in order: baseBlobObj is at offset 12!
  const packResult = buildSyntheticPackV2([
    { sha: baseBlobObj.sha, typeNum: 3, payload: basePayload },
    { sha: ofsBlobObj.sha, typeNum: 6, payload: ofsDeltaBytes, baseOffset: 12 },
    { sha: refBlobObj.sha, typeNum: 7, payload: refDeltaBytes, baseSha: baseBlobObj.sha },
    { sha: readmeV2.sha, typeNum: 3, payload: readmeV2.payload },
    { sha: tree2.sha, typeNum: 2, payload: tree2.payload },
    { sha: commit2.sha, typeNum: 1, payload: commit2.payload },
  ]);

  // Verify delta reconstruction helper directly
  assert.equal(new TextDecoder().decode(web.applyGitDeltaWeb(basePayload, ofsDeltaBytes)), ofsResultPayload.toString('utf8'));
  assert.equal(new TextDecoder().decode(web.applyGitDeltaWeb(basePayload, refDeltaBytes)), refResultPayload.toString('utf8'));

  // Build .git/index v3 with normal entries + conflict stages (stage 1, 2, 3)
  const indexBuf = buildGitIndexBuffer(3, [
    { path: 'README.md', sha1: readmeV2.sha, fileSize: readmeV2.payload.length, stage: 0, extended: true },
    { path: 'config.toml', sha1: configV1.sha, fileSize: configV1.payload.length, stage: 0 },
    { path: 'conflict.json', sha1: configV1.sha, fileSize: 10, stage: 1 },
    { path: 'conflict.json', sha1: readmeV2.sha, fileSize: 20, stage: 2 },
    { path: 'conflict.json', sha1: ofsBlobObj.sha, fileSize: 30, stage: 3 },
  ]);
  const parsedIdx = web.parseGitIndexWeb(indexBuf);
  assert.equal(parsedIdx.length, 5);
  assert.equal(parsedIdx[0].path, 'README.md');
  assert.equal(parsedIdx[2].stage, 1);

  const repoRoot = '/storage/Users/currentUser/Projects/cleardiff-real';
  const files = new Map();
  const putLoose = (obj) => {
    files.set(
      `${repoRoot}/.git/objects/${obj.sha.slice(0, 2)}/${obj.sha.slice(2)}`,
      new Uint8Array(obj.compressed),
    );
  };
  // Only commit1 + its objects are loose; commit2 + its objects exist ONLY inside the packfile!
  putLoose(readmeV1);
  putLoose(configV1);
  putLoose(legacyV1);
  putLoose(tree1);
  putLoose(commit1);

  files.set(`${repoRoot}/.git/HEAD`, 'ref: refs/heads/feature/pack\n');
  files.set(`${repoRoot}/.git/refs/heads/main`, `${commit1.sha}\n`);
  files.set(`${repoRoot}/.git/refs/heads/feature/pack`, `${commit2.sha}\n`);
  files.set(
    `${repoRoot}/.git/packed-refs`,
    `# pack-refs with: peeled fully-peeled\n${commit1.sha} refs/tags/v1.0.0\n${commit2.sha} refs/remotes/origin/main\n`,
  );
  files.set(`${repoRoot}/.git/objects/pack/pack-test.idx`, packResult.idxBytes);
  files.set(`${repoRoot}/.git/objects/pack/pack-test.pack`, packResult.packBytes);
  files.set(`${repoRoot}/.git/index`, indexBuf);
  // Working tree files (README.md edited in working tree)
  files.set(`${repoRoot}/README.md`, '# ClearDiff Repo\nVersion 2.0\nWorking Tree Dirty Edit!\n');
  files.set(`${repoRoot}/config.toml`, 'port = 8080\nmode = "dev"\n');

  const memFs = web.createMemoryGitFs(files);

  // 3. inspectGitRepoWeb reads branches, packed-refs tags/remotes, commits walking packed->loose, index conflicts & dirty flag
  const info = await web.inspectGitRepoWeb(repoRoot, memFs);
  assert.equal(info.currentBranch, 'feature/pack');
  assert.equal(info.headShortSha, commit2.sha.slice(0, 7));
  assert.deepEqual(info.localBranches, ['feature/pack', 'main']);
  assert.deepEqual(info.remoteBranches, ['origin/main']);
  assert.deepEqual(info.tags, ['v1.0.0']);
  assert.equal(info.commits.length, 2);
  assert.equal(info.commits[0].hash, commit2.sha);
  assert.equal(info.commits[0].subject, 'feat: packfile v2 OFS_DELTA + REF_DELTA support');
  assert.equal(info.commits[1].hash, commit1.sha);
  assert.equal(info.isDirty, true);
  assert.deepEqual(info.conflictFiles, ['conflict.json']);

  // 4. readGitFileContentWeb reads loose blob, OFS_DELTA blob, REF_DELTA blob, INDEX, and WORKING_TREE
  const docLoose = await web.readGitFileContentWeb(repoRoot, 'v1.0.0', 'README.md', memFs);
  assert.equal(docLoose.content, '# ClearDiff Repo\nVersion 1.0\n');
  assert.equal(docLoose.readOnly, true);

  const docOfs = await web.readGitFileContentWeb(repoRoot, 'HEAD', 'ofs.txt', memFs);
  assert.equal(docOfs.content, ofsResultPayload.toString('utf8'));

  const docRef = await web.readGitFileContentWeb(repoRoot, 'feature/pack', 'ref.txt', memFs);
  assert.equal(docRef.content, refResultPayload.toString('utf8'));

  const docParent = await web.readGitFileContentWeb(repoRoot, 'HEAD~1', 'legacy.txt', memFs);
  assert.equal(docParent.content, 'old helper\n');

  const docIndex = await web.readGitFileContentWeb(repoRoot, 'INDEX', 'README.md', memFs);
  assert.equal(docIndex.content, '# ClearDiff Repo\nVersion 2.0\nPackfile verified!\n');

  const docWt = await web.readGitFileContentWeb(repoRoot, 'WORKING_TREE', 'README.md', memFs);
  assert.equal(docWt.content, '# ClearDiff Repo\nVersion 2.0\nWorking Tree Dirty Edit!\n');
  assert.equal(docWt.readOnly, false);

  // 5. compareGitRefsWeb compares main (loose) vs feature/pack (packed + deltas)
  const cmp = await web.compareGitRefsWeb(repoRoot, 'main', 'feature/pack', memFs);
  assert.equal(cmp.stats.added, 3); // base.txt, ofs.txt, ref.txt
  assert.equal(cmp.stats.modified, 1); // README.md
  assert.equal(cmp.stats.deleted, 1); // legacy.txt
  assert.equal(cmp.stats.totalFiles, 5);
  assert.equal(cmp.commits.length, 1);
  assert.equal(cmp.commits[0].hash, commit2.sha);

  // 6. Test HarmonyBridge chunked file read adapter automatically resolving real authorized repo
  const prevWin = globalThis.window;
  globalThis.window = {
    __CLEARDIFF_HARMONY__: {
      getPlatform: () => 'harmonyos-pc',
      getAppVersion: () => '1.10.0',
      readStorage: () => '',
      writeStorage: () => true,
      pickFile: async () => '',
      pickFolder: async () => '',
      saveFile: async () => '',
      readFileBase64: async () => {
        throw new Error('Should use chunked read');
      },
      readFileChunkBase64: async (p, offset, length) => {
        const bytes = await memFs.readFile(p);
        if (!bytes) throw new Error('ENOENT');
        const slice = bytes.subarray(offset, Math.min(bytes.length, offset + length));
        return {
          base64: Buffer.from(slice).toString('base64'),
          bytesRead: slice.length,
          fileSize: bytes.length,
          eof: offset + slice.length >= bytes.length,
        };
      },
      writeFileBase64: async () => false,
      listDirectoryJson: async (dir) => {
        const entries = await memFs.listDir(dir);
        return JSON.stringify({ entries, truncated: false });
      },
      copyFile: async () => false,
      deletePath: async () => false,
      openExternalUrl: async () => false,
      windowAction: async () => {},
    },
  };
  try {
    const bridgeInfo = await web.inspectGitRepoWeb(repoRoot);
    assert.equal(bridgeInfo.currentBranch, 'feature/pack');
    assert.equal(bridgeInfo.commits.length, 2);
    const bridgeDoc = await web.readGitFileContentWeb(repoRoot, 'HEAD', 'ref.txt');
    assert.equal(bridgeDoc.content, refResultPayload.toString('utf8'));
  } finally {
    if (prevWin === undefined) delete globalThis.window;
    else globalThis.window = prevWin;
  }

  // 7. Backward-compatible sync demo fallback still works without await
  const demoSync = web.compareGitRefsWeb('demo://git/cleardiff-demo', 'HEAD~1', 'HEAD');
  assert.ok(demoSync && typeof demoSync === 'object' && !('then' in demoSync));
  assert.ok(demoSync.stats.totalFiles > 0);
});

// ============================================================================
// Track 2B: HarmonyOS Native HTTP Remote Engine (WebDAV + Cloud Drives)
// ============================================================================

test('Track 2B: harmonyRemoteWeb executes WebDAV PROPFIND/GET/PUT/MKCOL/MOVE/DELETE via HarmonyBridge', async () => {
  assert.equal(web.isHarmonyHttpAvailable(), false);

  const davStore = new Map([
    ['/dav/hello.txt', Buffer.from('Hello Harmony WebDAV', 'utf8')],
    ['/dav/sub/nested.txt', Buffer.from('Nested payload', 'utf8')],
  ]);
  const davDirs = new Set(['/dav', '/dav/sub']);
  const seenMethods = [];

  const prevWin = globalThis.window;
  globalThis.window = {
    __CLEARDIFF_HARMONY__: {
      getPlatform: () => 'harmonyos-pc',
      getAppVersion: () => '1.10.0',
      readStorage: () => '',
      writeStorage: () => true,
      pickFile: async () => '',
      pickFolder: async () => '',
      saveFile: async () => '',
      readFileBase64: async () => '',
      writeFileBase64: async () => false,
      listDirectoryJson: async () => '[]',
      copyFile: async () => false,
      deletePath: async () => false,
      openExternalUrl: async () => false,
      windowAction: async () => {},
      harmonyHttpRequest: async (reqJson) => {
        const req = JSON.parse(reqJson);
        seenMethods.push(req.method);
        const u = new URL(req.url);
        const p = decodeURIComponent(u.pathname).replace(/\/+$/, '') || '/';

        if (req.method === 'PROPFIND') {
          const items = [`<d:response><d:href>${p}/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>`];
          for (const d of davDirs) {
            if (d !== p && d.startsWith(`${p}/`) && !d.slice(p.length + 1).includes('/')) {
              items.push(`<d:response><d:href>${d}/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>`);
            }
          }
          for (const [k, v] of davStore.entries()) {
            if (k.startsWith(`${p}/`) && !k.slice(p.length + 1).includes('/')) {
              items.push(`<d:response><d:href>${k}</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>${v.length}</d:getcontentlength><d:getlastmodified>Mon, 28 Dec 2026 12:00:00 GMT</d:getlastmodified></d:prop></d:propstat></d:response>`);
            }
          }
          // Inject malicious traversal entry to verify parser ignores it
          items.push('<d:response><d:href>/dav/..</d:href><d:propstat><d:prop><d:resourcetype/></d:prop></d:propstat></d:response>');
          const xml = `<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:">${items.join('')}</d:multistatus>`;
          return JSON.stringify({
            ok: true,
            status: 207,
            headers: { 'content-type': 'application/xml' },
            bodyBase64: Buffer.from(xml, 'utf8').toString('base64'),
            bodyText: xml,
          });
        }
        if (req.method === 'GET') {
          const v = davStore.get(p);
          if (!v) return JSON.stringify({ ok: false, status: 404, headers: {}, bodyBase64: '', bodyText: '' });
          return JSON.stringify({
            ok: true,
            status: 200,
            headers: {},
            bodyBase64: v.toString('base64'),
            bodyText: v.toString('utf8'),
          });
        }
        if (req.method === 'MKCOL') {
          davDirs.add(p);
          return JSON.stringify({ ok: true, status: 201, headers: {}, bodyBase64: '', bodyText: '' });
        }
        if (req.method === 'PUT') {
          const body = Buffer.from(req.bodyBase64 || '', 'base64');
          davStore.set(p, body);
          return JSON.stringify({ ok: true, status: 201, headers: {}, bodyBase64: '', bodyText: '' });
        }
        if (req.method === 'MOVE') {
          const destUrl = new URL(req.headers.Destination);
          const dst = decodeURIComponent(destUrl.pathname).replace(/\/+$/, '');
          const v = davStore.get(p);
          if (!v) return JSON.stringify({ ok: false, status: 404, headers: {}, bodyBase64: '', bodyText: '' });
          davStore.delete(p);
          davStore.set(dst, v);
          return JSON.stringify({ ok: true, status: 201, headers: {}, bodyBase64: '', bodyText: '' });
        }
        if (req.method === 'DELETE') {
          davStore.delete(p);
          return JSON.stringify({ ok: true, status: 204, headers: {}, bodyBase64: '', bodyText: '' });
        }
        return JSON.stringify({ ok: false, status: 405, headers: {}, bodyBase64: '', bodyText: '' });
      },
    },
  };

  try {
    assert.equal(web.isHarmonyHttpAvailable(), true);
    const profile = {
      id: 'dav-1',
      name: 'NAS WebDAV',
      protocol: 'webdav',
      host: 'https://nas.example.test',
      port: 443,
      username: 'alice',
      basePath: 'dav',
      bucket: '',
      region: '',
      useTls: true,
      pathStyle: true,
      privateKeyPath: '',
      hasSecret: true,
    };
    const secret = { password: 'secret', privateKeyPassphrase: '', sessionToken: '' };

    const testRes = await web.testHarmonyRemoteWeb(profile, secret, '');
    assert.equal(testRes.ok, true);
    assert.equal(testRes.protocol, 'webdav');
    assert.equal(testRes.sampleEntries, 2); // hello.txt + sub/ ('..' filtered!)

    const entries = await web.listHarmonyRemoteDirWeb(profile, secret, '');
    const paths = entries.map((e) => e.relPath).sort();
    assert.deepEqual(paths, ['hello.txt', 'sub', 'sub/nested.txt']);

    const bytes = await web.readHarmonyRemoteBytesWeb(profile, secret, 'hello.txt');
    assert.equal(new TextDecoder().decode(bytes), 'Hello Harmony WebDAV');

    await web.writeHarmonyRemoteBytesWeb(profile, secret, 'newdir/uploaded.txt', new TextEncoder().encode('Uploaded via PUT'));
    const uploaded = await web.readHarmonyRemoteBytesWeb(profile, secret, 'newdir/uploaded.txt');
    assert.equal(new TextDecoder().decode(uploaded), 'Uploaded via PUT');

    await web.moveHarmonyRemotePathWeb(profile, secret, 'newdir/uploaded.txt', 'newdir/moved.txt');
    const moved = await web.readHarmonyRemoteBytesWeb(profile, secret, 'newdir/moved.txt');
    assert.equal(new TextDecoder().decode(moved), 'Uploaded via PUT');

    await web.deleteHarmonyRemotePathWeb(profile, secret, 'newdir/moved.txt', false);
    await assert.rejects(() => web.readHarmonyRemoteBytesWeb(profile, secret, 'newdir/moved.txt'));

    for (const verb of ['PROPFIND', 'GET', 'MKCOL', 'PUT', 'MOVE', 'DELETE']) {
      assert.ok(seenMethods.includes(verb), `Expected WebDAV verb ${verb} to be exercised`);
    }
  } finally {
    if (prevWin === undefined) delete globalThis.window;
    else globalThis.window = prevWin;
  }
});

test('Track 2B: harmonyRemoteWeb supports OneDrive, Dropbox, Google Drive, Aliyun Drive & Baidu Netdisk REST flows', async () => {
  let redirectedAuthLeaked = false;
  const prevWin = globalThis.window;

  globalThis.window = {
    __CLEARDIFF_HARMONY__: {
      getPlatform: () => 'harmonyos-pc',
      getAppVersion: () => '1.10.0',
      readStorage: () => '',
      writeStorage: () => true,
      pickFile: async () => '',
      pickFolder: async () => '',
      saveFile: async () => '',
      readFileBase64: async () => '',
      writeFileBase64: async () => false,
      listDirectoryJson: async () => '[]',
      copyFile: async () => false,
      deletePath: async () => false,
      openExternalUrl: async () => false,
      windowAction: async () => {},
      harmonyHttpRequest: async (reqJson) => {
        const req = JSON.parse(reqJson);
        const jsonResp = (obj, status = 200) => {
          const txt = JSON.stringify(obj);
          return JSON.stringify({
            ok: status >= 200 && status < 300,
            status,
            headers: { 'content-type': 'application/json' },
            bodyBase64: Buffer.from(txt, 'utf8').toString('base64'),
            bodyText: txt,
          });
        };
        const binResp = (str) =>
          JSON.stringify({
            ok: true,
            status: 200,
            headers: {},
            bodyBase64: Buffer.from(str, 'utf8').toString('base64'),
            bodyText: str,
          });

        // OneDrive
        if (req.url.includes('/me/drive/root') && req.url.includes('/children')) {
          return jsonResp({
            value: [{ name: 'report.txt', size: 11, lastModifiedDateTime: '2026-12-28T10:00:00Z' }],
          });
        }
        if (req.url.includes('/me/drive/root') && req.url.endsWith(':/content')) {
          return JSON.stringify({
            ok: false,
            status: 302,
            headers: { location: 'https://cdn.example.test/signed-file' },
            bodyBase64: '',
            bodyText: '',
          });
        }
        if (req.url === 'https://cdn.example.test/signed-file') {
          if (req.headers?.Authorization) redirectedAuthLeaked = true;
          return binResp('ONEDRIVE_OK');
        }

        // Dropbox
        if (req.url.endsWith('/2/files/list_folder')) {
          return jsonResp({
            entries: [{ '.tag': 'file', path_display: '/docs/notes.md', size: 9, server_modified: '2026-12-28T10:00:00Z' }],
            has_more: false,
          });
        }
        if (req.url.endsWith('/2/files/download')) {
          assert.ok(req.headers['Dropbox-API-Arg']);
          return binResp('DROPBOX_OK');
        }

        // Google Drive
        if (req.url.includes('/drive/v3/files') && !req.url.includes('alt=media')) {
          return jsonResp({
            files: [{ id: 'gd-file-1', name: 'spec.json', mimeType: 'application/json', size: '10', modifiedTime: '2026-12-28T10:00:00Z' }],
          });
        }
        if (req.url.includes('/drive/v3/files/gd-file-1?alt=media')) {
          return binResp('GDRIVE_OK');
        }

        // Aliyun Drive
        if (req.url.endsWith('/adrive/v1.0/user/getDriveInfo')) {
          return jsonResp({ default_drive_id: 'drv-88' });
        }
        if (req.url.endsWith('/adrive/v1.0/openFile/list')) {
          return jsonResp({
            items: [{ file_id: 'ali-f1', name: 'build.log', type: 'file', size: 9, updated_at: '2026-12-28T10:00:00Z' }],
          });
        }
        if (req.url.endsWith('/adrive/v1.0/openFile/getDownloadUrl')) {
          return jsonResp({ url: 'https://oss.example.test/ali-dl' });
        }
        if (req.url === 'https://oss.example.test/ali-dl') {
          return binResp('ALIYUN_OK');
        }

        // Baidu Netdisk
        if (req.url.includes('/rest/2.0/xpan/file?')) {
          return jsonResp({
            errno: 0,
            list: [{ fs_id: 9001, server_filename: 'archive.txt', isdir: 0, size: 8, server_mtime: 1767000000 }],
          });
        }
        if (req.url.includes('/rest/2.0/xpan/multimedia?')) {
          return jsonResp({
            errno: 0,
            list: [{ dlink: 'https://d.pcs.baidu.com/dl/9001' }],
          });
        }
        if (req.url.startsWith('https://d.pcs.baidu.com/dl/9001')) {
          return binResp('BAIDU_OK');
        }

        return JSON.stringify({ ok: false, status: 404, headers: {}, bodyBase64: '', bodyText: '' });
      },
    },
  };

  try {
    const baseProfile = {
      id: 'c1',
      name: 'Cloud',
      host: '',
      port: 443,
      username: '',
      basePath: '',
      bucket: '',
      region: '',
      useTls: true,
      pathStyle: true,
      privateKeyPath: '',
      hasSecret: true,
    };
    const secret = { password: '', privateKeyPassphrase: '', sessionToken: '', accessToken: 'tok-xyz' };

    // OneDrive
    const odProfile = { ...baseProfile, protocol: 'oneDrive' };
    assert.equal((await web.listHarmonyRemoteDirWeb(odProfile, secret))[0].relPath, 'report.txt');
    assert.equal(new TextDecoder().decode(await web.readHarmonyRemoteBytesWeb(odProfile, secret, 'report.txt')), 'ONEDRIVE_OK');
    assert.equal(redirectedAuthLeaked, false, 'Bearer token must NOT leak across redirect');

    // Dropbox
    const dbxProfile = { ...baseProfile, protocol: 'dropbox', basePath: 'docs' };
    assert.equal((await web.listHarmonyRemoteDirWeb(dbxProfile, secret))[0].relPath, 'notes.md');
    assert.equal(new TextDecoder().decode(await web.readHarmonyRemoteBytesWeb(dbxProfile, secret, 'notes.md')), 'DROPBOX_OK');

    // Google Drive
    const gdProfile = { ...baseProfile, protocol: 'googleDrive' };
    assert.equal((await web.listHarmonyRemoteDirWeb(gdProfile, secret))[0].relPath, 'spec.json');
    assert.equal(new TextDecoder().decode(await web.readHarmonyRemoteBytesWeb(gdProfile, secret, 'spec.json')), 'GDRIVE_OK');

    // Aliyun Drive
    const aliProfile = { ...baseProfile, protocol: 'aliyunDrive' };
    assert.equal((await web.listHarmonyRemoteDirWeb(aliProfile, secret))[0].relPath, 'build.log');
    assert.equal(new TextDecoder().decode(await web.readHarmonyRemoteBytesWeb(aliProfile, secret, 'build.log')), 'ALIYUN_OK');

    // Baidu Netdisk
    const bdProfile = { ...baseProfile, protocol: 'baiduNetdisk' };
    assert.equal((await web.listHarmonyRemoteDirWeb(bdProfile, secret))[0].relPath, 'archive.txt');
    assert.equal(new TextDecoder().decode(await web.readHarmonyRemoteBytesWeb(bdProfile, secret, 'archive.txt')), 'BAIDU_OK');
  } finally {
    if (prevWin === undefined) delete globalThis.window;
    else globalThis.window = prevWin;
  }
});

// ============================================================================
// Track 2C: Tree-Aware Structured 3-Way Semantic Merge (JSON, YAML, XML, TOML)
// ============================================================================

test('Track 2C: mergeThreeWayStructuredWeb auto-merges reordered JSON/YAML/XML/TOML and reports real conflicts', () => {
  // 1. JSON: Left reorders keys & changes `port`, Right changes `cache.ttl` & adds `tls` -> 0 conflicts!
  const jsonBase = JSON.stringify({ service: 'api', port: 8080, cache: { enabled: true, ttl: 60 } }, null, 2);
  const jsonLeft = JSON.stringify({ cache: { ttl: 60, enabled: true }, port: 9090, service: 'api' }, null, 2);
  const jsonRight = JSON.stringify({ service: 'api', port: 8080, cache: { enabled: true, ttl: 300 }, tls: true }, null, 2);
  const jsonRes = web.mergeThreeWayStructuredWeb(jsonLeft, jsonBase, jsonRight, 'auto', 'config.json');
  assert.equal(jsonRes.format, 'json');
  assert.equal(jsonRes.usedStructuredEngine, true);
  assert.equal(jsonRes.conflictCount, 0);
  assert.equal(jsonRes.conflicts.length, 0);
  assert.ok(jsonRes.autoMergedPaths >= 3);
  const parsedJson = JSON.parse(jsonRes.mergedText);
  assert.equal(parsedJson.port, 9090);
  assert.equal(parsedJson.cache.ttl, 300);
  assert.equal(parsedJson.tls, true);

  // JSON conflict detection on same key
  const jsonConflictRight = JSON.stringify({ service: 'api', port: 7070, cache: { enabled: true, ttl: 60 } }, null, 2);
  const jsonConflict = web.mergeThreeWayStructuredWeb(jsonLeft, jsonBase, jsonConflictRight, 'json');
  assert.equal(jsonConflict.usedStructuredEngine, true);
  assert.equal(jsonConflict.conflictCount, 1);
  assert.equal(jsonConflict.conflicts[0].path, '$.port');
  assert.equal(jsonConflict.conflicts[0].baseValue, '8080');
  assert.equal(jsonConflict.conflicts[0].leftValue, '9090');
  assert.equal(jsonConflict.conflicts[0].rightValue, '7070');
  assert.match(jsonConflict.mergedText, /<<<<<<< LEFT/);

  // 2. YAML: Left reorders top-level keys & edits `workers`, Right edits `db.host` -> 0 conflicts!
  const yamlBase = 'service: gateway\nworkers: 4\ndb:\n  host: 127.0.0.1\n  port: 5432\n';
  const yamlLeft = 'db:\n  port: 5432\n  host: 127.0.0.1\nworkers: 8\nservice: gateway\n';
  const yamlRight = 'service: gateway\nworkers: 4\ndb:\n  host: db.prod.internal\n  port: 5432\n';
  const yamlRes = web.mergeThreeWayStructuredWeb(yamlLeft, yamlBase, yamlRight, 'auto', 'deploy.yaml');
  assert.equal(yamlRes.format, 'yaml');
  assert.equal(yamlRes.usedStructuredEngine, true);
  assert.equal(yamlRes.conflictCount, 0);
  assert.match(yamlRes.mergedText, /workers:\s*8/);
  assert.match(yamlRes.mergedText, /host:\s*db\.prod\.internal/);

  // 3. XML: Left reorders attributes & children and edits `<port>`, Right edits `env` attr & `<cache>` -> 0 conflicts!
  const xmlBase = '<?xml version="1.0"?>\n<config env="dev" region="cn"><port>8080</port><cache enabled="false"/></config>';
  const xmlLeft = '<?xml version="1.0"?>\n<config region="cn" env="dev"><cache enabled="false"/><port>9443</port></config>';
  const xmlRight = '<?xml version="1.0"?>\n<config env="prod" region="cn"><port>8080</port><cache enabled="true"/></config>';
  const xmlRes = web.mergeThreeWayStructuredWeb(xmlLeft, xmlBase, xmlRight, 'auto', 'app.xml');
  assert.equal(xmlRes.format, 'xml');
  assert.equal(xmlRes.usedStructuredEngine, true);
  assert.equal(xmlRes.conflictCount, 0);
  assert.match(xmlRes.mergedText, /env="prod"/);
  assert.match(xmlRes.mergedText, /<port>9443<\/port>/);
  assert.match(xmlRes.mergedText, /enabled="true"/);

  // 4. TOML: Left reorders `[sections]` & edits `server.port`, Right edits `cache.ttl` -> 0 conflicts!
  const tomlBase = '[server]\nhost = "0.0.0.0"\nport = 8080\n\n[cache]\nttl = 60\n';
  const tomlLeft = '[cache]\nttl = 60\n\n[server]\nport = 9090\nhost = "0.0.0.0"\n';
  const tomlRight = '[server]\nhost = "0.0.0.0"\nport = 8080\n\n[cache]\nttl = 180\n';
  const tomlRes = web.mergeThreeWayStructuredWeb(tomlLeft, tomlBase, tomlRight, 'auto', 'settings.toml');
  assert.equal(tomlRes.format, 'toml');
  assert.equal(tomlRes.usedStructuredEngine, true);
  assert.equal(tomlRes.conflictCount, 0);
  assert.match(tomlRes.mergedText, /port = 9090/);
  assert.match(tomlRes.mergedText, /ttl = 180/);

  // 5. Malformed input gracefully falls back to line-based merge with usedStructuredEngine: false
  const badRes = web.mergeThreeWayStructuredWeb('{ bad json', '{ base', '{ other', 'json', 'broken.json');
  assert.equal(badRes.usedStructuredEngine, false);
  assert.equal(badRes.conflictCount, 1);
});

// ============================================================================
// Track 3: Standalone crates/cleardiff-napi Scaffold & Build Script Checks
// ============================================================================

test('Track 3: standalone crates/cleardiff-napi is isolated from root Cargo.toml and declares all 7 entrypoints', () => {
  const rootCargo = fs.readFileSync(path.join(REPO_ROOT, 'Cargo.toml'), 'utf8');
  const napiCargo = fs.readFileSync(path.join(REPO_ROOT, 'crates', 'cleardiff-napi', 'Cargo.toml'), 'utf8');
  const napiLib = fs.readFileSync(path.join(REPO_ROOT, 'crates', 'cleardiff-napi', 'src', 'lib.rs'), 'utf8');
  const buildScript = fs.readFileSync(path.join(REPO_ROOT, 'scripts', 'build_cleardiff_harmony_napi.py'), 'utf8');

  assert.ok(!rootCargo.includes('crates/cleardiff-napi'), 'Root Cargo.toml must NOT list crates/cleardiff-napi');
  assert.match(napiCargo, /^\[workspace\]\s*$/m);
  assert.match(napiCargo, /crate-type\s*=\s*\[[^\]]*"cdylib"/);

  for (const dep of ['cleardiff-core', 'cleardiff-diff', 'cleardiff-fs', 'cleardiff-table', 'cleardiff-hex', 'cleardiff-media']) {
    assert.ok(napiCargo.includes(dep), `cleardiff-napi/Cargo.toml must depend on ${dep}`);
  }
  for (const fn of [
    'napi_diff_texts',
    'napi_merge_three_way_structured',
    'napi_compare_folders',
    'napi_compare_registry',
    'napi_compare_tables',
    'napi_compare_images',
    'napi_apply_archive_batch',
  ]) {
    assert.ok(napiLib.includes(`fn ${fn}(`), `cleardiff-napi/src/lib.rs must define ${fn}`);
    assert.ok(buildScript.includes(`"${fn}"`), `build_cleardiff_harmony_napi.py must verify ${fn}`);
  }
  assert.ok(buildScript.includes('--check'));
  assert.ok(buildScript.includes('aarch64-unknown-linux-ohos'));
  assert.ok(buildScript.includes('OHOS_NDK_HOME'));
});
