import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import esbuild from 'esbuild';

import {
  buildCdlicEnvelope,
  generateEd25519Keypair,
  signLicensePayload,
} from '../../server/license_server.mjs';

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
    external: ['vue', '@tauri-apps/plugin-updater'],
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

test('i18n dictionaries maintain 100% key parity and ui/src has zero inline locale ternaries', async () => {
  const srcDir = path.join(UI_ROOT, 'src');
  const i18nPath = path.join(srcDir, 'i18n', 'index.ts');
  const i18nSource = fs.readFileSync(i18nPath, 'utf8');

  // Verify ZH and EN blocks have matching key sets
  const zhBlock = i18nSource.match(/const ZH: Record<string, string> = \{([\s\S]*?)\n\};/);
  const enBlock = i18nSource.match(/const EN: Record<string, string> = \{([\s\S]*?)\n\};/);
  assert.ok(zhBlock && enBlock, 'ZH and EN dictionaries must exist');
  const extractKeys = (block) =>
    [...block.matchAll(/^\s{2}([A-Za-z0-9_]+):/gm)].map((m) => m[1]);
  const zhKeys = new Set(extractKeys(zhBlock[1]));
  const enKeys = new Set(extractKeys(enBlock[1]));
  const missingInEn = [...zhKeys].filter((k) => !enKeys.has(k));
  const missingInZh = [...enKeys].filter((k) => !zhKeys.has(k));
  assert.deepEqual(missingInEn, [], `Keys missing in EN: ${missingInEn.join(', ')}`);
  assert.deepEqual(missingInZh, [], `Keys missing in ZH: ${missingInZh.join(', ')}`);

  // Guard against inline `isEn ?` or `activeLocale === 'en-US' ?` creeping back into components
  const offenders = [];
  const walk = (dir) => {
    for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, ent.name);
      if (ent.isDirectory()) {
        walk(full);
      } else if (/\.(vue|ts)$/.test(ent.name) && full !== i18nPath) {
        const text = fs.readFileSync(full, 'utf8');
        const lines = text.split(/\r?\n/);
        lines.forEach((line, idx) => {
          if (/\bisEn\s*\?|activeLocale(?:\.value)?\s*===\s*'en-US'\s*\?/.test(line)) {
            offenders.push(`${path.relative(UI_ROOT, full)}:${idx + 1}: ${line.trim()}`);
          }
        });
      }
    }
  };
  walk(srcDir);
  assert.deepEqual(offenders, [], `Found forbidden inline locale ternaries:\n${offenders.join('\n')}`);
});

test('WebCrypto offline Ed25519 license verifier matches license_server.mjs signatures byte-for-byte', async () => {
  const licMod = await loadTsModule('src/utils/licenseVerify.ts');
  const kp = generateEd25519Keypair();
  const privKey = crypto.createPrivateKey(kp.privateKeyPem);
  const now = Date.now();
  const payload = {
    licenseId: 'CD-LIC-TEST01',
    productId: 'cn.fwpt.cleardiff.pro.lifetime',
    edition: 'proLifetime',
    licensee: '测试用户',
    email: 'user@fwpt.cn',
    seats: 1,
    issuedAt: now - 1000,
    expiresAt: 0,
    maintenanceUntil: now + 365 * 86_400_000,
    features: ['desktop', 'offline-cert'],
  };
  const token = signLicensePayload(payload, privKey);
  const cdlicJson = JSON.stringify(buildCdlicEnvelope(token, payload));

  const verified = await licMod.verifyOfflineLicenseTokenWeb(cdlicJson, kp.publicKeyHex, now);
  assert.equal(verified.state, 'active');
  assert.equal(verified.commercial, true);
  assert.equal(verified.verifiedBySignature, true);
  assert.equal(verified.licensee, '测试用户');
  assert.equal(verified.edition, 'proLifetime');

  // Tampering fails verification
  const tampered = token.slice(0, -4) + 'AAAA';
  await assert.rejects(
    () => licMod.verifyOfflineLicenseTokenWeb(tampered, kp.publicKeyHex, now),
    /signature|校验/i,
  );
});

test('updater cross-checks GitHub when domestic mirror manifest is stale', async () => {
  const updater = await loadTsModule('src/api/updater.ts');
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (url) => {
    const s = String(url);
    if (s.includes('fwpt.cn/downloads/cleardiff/latest.json')) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          version: '1.1.0',
          releaseUrl: 'https://fwpt.cn/cleardiff.html#download',
          publishedAt: '2026-12-07T00:00:00Z',
        }),
      };
    }
    if (s.includes('api.github.com')) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          tag_name: 'v1.3.0',
          name: 'ClearDiff v1.3.0',
          html_url: 'https://github.com/wmsir/ClearDiff/releases/tag/v1.3.0',
          published_at: '2026-12-12T00:00:00Z',
        }),
      };
    }
    throw new Error(`Unexpected URL: ${s}`);
  };
  try {
    const res = await updater.checkForUpdates('1.1.0', 'stable', 3000);
    assert.equal(res.hasUpdate, true);
    assert.equal(res.latestVersion, '1.3.0');
    assert.equal(res.source, 'github');
  } finally {
    globalThis.fetch = origFetch;
  }
});
