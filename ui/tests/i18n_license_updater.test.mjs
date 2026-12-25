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
  const built = await esbuild.build({
    entryPoints: [entry],
    bundle: true,
    format: 'esm',
    platform: 'neutral',
    target: 'es2022',
    external: ['@tauri-apps/plugin-updater'],
    plugins: [
      {
        name: 'stub-vue-ref',
        setup(build) {
          build.onResolve({ filter: /^vue$/ }, () => ({ path: 'vue', namespace: 'vue-stub' }));
          build.onLoad({ filter: /.*/, namespace: 'vue-stub' }, () => ({
            contents: 'export function ref(value) { return { value }; }',
            loader: 'js',
          }));
        },
      },
    ],
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

test('i18n dictionaries maintain 100% 17-locale JSON parity and ui/src has zero inline locale ternaries', async () => {
  const srcDir = path.join(UI_ROOT, 'src');
  const i18nPath = path.join(srcDir, 'i18n', 'index.ts');
  const localesDir = path.join(srcDir, 'i18n', 'locales');
  const canonicalLocales = [
    'en', 'zh-CN', 'zh-TW', 'de', 'ja', 'hi', 'fr', 'ru',
    'it', 'pt', 'ko', 'es', 'tr', 'id', 'nl', 'ar', 'vi',
  ];

  const enDict = JSON.parse(fs.readFileSync(path.join(localesDir, 'en.json'), 'utf8'));
  const enKeys = new Set(Object.keys(enDict));
  assert.ok(enKeys.size >= 700, `Expected >= 700 keys in en.json, got ${enKeys.size}`);

  const phRe = /\{\{[a-zA-Z0-9_.]+\}\}|\{[a-zA-Z0-9_.]+\}/g;
  const cjkRe = /[\u4e00-\u9fff]/;
  const cjkAllowed = new Set(['zh-CN', 'zh-TW', 'ja']);
  const extractPh = (val) => (String(val).match(phRe) || []).sort();

  for (const loc of canonicalLocales) {
    const filePath = path.join(localesDir, `${loc}.json`);
    assert.ok(fs.existsSync(filePath), `Missing locale JSON: ${loc}.json`);
    const dict = JSON.parse(fs.readFileSync(filePath, 'utf8'));
    const keys = new Set(Object.keys(dict));
    const missing = [...enKeys].filter((k) => !keys.has(k));
    const extra = [...keys].filter((k) => !enKeys.has(k));
    assert.deepEqual(missing, [], `[${loc}] Missing keys: ${missing.slice(0, 10).join(', ')}`);
    assert.deepEqual(extra, [], `[${loc}] Extra keys: ${extra.slice(0, 10).join(', ')}`);
    for (const k of enKeys) {
      assert.ok(typeof dict[k] === 'string' && dict[k].trim().length > 0, `[${loc}] Empty value at ${k}`);
      assert.deepEqual(extractPh(dict[k]), extractPh(enDict[k]), `[${loc}] Placeholder mismatch at ${k}`);
      if (!cjkAllowed.has(loc)) {
        assert.equal(cjkRe.test(dict[k]), false, `[${loc}] Raw CJK characters leaked at ${k}: ${dict[k]}`);
      }
    }
  }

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

test('updater queries official fwpt.cn manifest and supports custom enterprise endpoints', async () => {
  const updater = await loadTsModule('src/api/updater.ts');
  const origFetch = globalThis.fetch;
  const requestedUrls = [];
  globalThis.fetch = async (url) => {
    const s = String(url);
    requestedUrls.push(s);
    if (s.includes('fwpt.cn/downloads/cleardiff/latest.json')) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          version: '1.5.2',
          releaseUrl: 'https://fwpt.cn/cleardiff.html#download',
          publishedAt: '2026-12-19T00:00:00Z',
        }),
      };
    }
    if (s.includes('intranet.corp.local/cleardiff/latest.json')) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          version: '1.6.0',
          releaseUrl: 'https://fwpt.cn/cleardiff.html#download',
          publishedAt: '2026-12-20T00:00:00Z',
        }),
      };
    }
    throw new Error(`Unexpected URL: ${s}`);
  };
  try {
    const res = await updater.checkForUpdates('1.5.1', 'stable', 3000);
    assert.equal(res.hasUpdate, true);
    assert.equal(res.latestVersion, '1.5.2');
    assert.equal(res.source, 'fwpt');
    assert.equal(res.releaseUrl, 'https://fwpt.cn/cleardiff.html#download');

    const ent = await updater.checkForUpdates(
      '1.5.2',
      'stable',
      3000,
      'https://intranet.corp.local/cleardiff/latest.json',
    );
    assert.equal(ent.hasUpdate, true);
    assert.equal(ent.latestVersion, '1.6.0');
    assert.equal(requestedUrls.some((u) => u.includes('github.com')), false);
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('tr(zh, enFallback) resolves active 17-locale dictionary phrases before English fallback', async () => {
  const i18n = await loadTsModule('src/i18n/index.ts');
  const prev = i18n.activeLocale.value;
  try {
    await i18n.ensureLocaleLoaded('de');
    i18n.activeLocale.value = 'de';
    assert.equal(i18n.tr('外部文件已更改', 'External File Changed'), 'Externe Datei geändert');
    assert.equal(i18n.tr('官网定价', 'Web Pricing'), 'Web-Preise');
    assert.equal(i18n.tr('（回收站）', ' (Trash)'), ' (Papierkorb)');
    assert.equal(i18n.tr('取消', 'Cancel'), 'Abbrechen');
    assert.equal(i18n.tr('未知临时文案', 'Unknown Ad-Hoc Phrase'), 'Unknown Ad-Hoc Phrase');

    await i18n.ensureLocaleLoaded('ja');
    i18n.activeLocale.value = 'ja';
    assert.equal(i18n.tr('外部文件已更改', 'External File Changed'), '外部ファイルが変更されました');
    assert.equal(i18n.tr('立即刷新状态', 'Check Status Now'), '今すぐ状態を確認');

    await i18n.ensureLocaleLoaded('ar');
    i18n.activeLocale.value = 'ar';
    assert.equal(i18n.tr('外部文件已更改', 'External File Changed'), 'تم تغيير الملف خارجياً');

    await i18n.ensureLocaleLoaded('vi');
    i18n.activeLocale.value = 'vi';
    assert.equal(i18n.tr('粘贴', 'Paste'), 'Dán');

    await i18n.ensureLocaleLoaded('zh-TW');
    i18n.activeLocale.value = 'zh-TW';
    assert.equal(i18n.tr('外部文件已更改', 'External File Changed'), '外部檔案已變更');

    await i18n.ensureLocaleLoaded('zh-CN');
    i18n.activeLocale.value = 'zh-CN';
    assert.equal(i18n.tr('外部文件已更改', 'External File Changed'), '外部文件已更改');

    await i18n.ensureLocaleLoaded('en');
    i18n.activeLocale.value = 'en';
    assert.equal(i18n.tr('外部文件已更改', 'External File Changed'), 'External File Changed');
  } finally {
    i18n.activeLocale.value = prev;
  }
});

test('activateLicense accepts CD-, FWP-, and FWPT- Suite Pass codes and sends appVersion', async () => {
  const ipcSrc = fs.readFileSync(path.join(UI_ROOT, 'src', 'api', 'ipc.ts'), 'utf8');
  assert.match(ipcSrc, /\^\(CD\|FWP\|FWPT\)-/);
  assert.match(ipcSrc, /appVersion/);
});

test('Pass 2 frontend hardening: safeRegex ReDoS/glob, updater URL pinning, license strict checks, highlightCodeLine single-pass JSON', async () => {
  const safeMod = await loadTsModule('src/utils/safeRegex.ts');
  assert.notEqual(safeMod.isPotentiallyUnsafeRegex('(a+)+'), null);
  assert.notEqual(safeMod.isPotentiallyUnsafeRegex('((a|b)*){2,}'), null);
  assert.notEqual(safeMod.isPotentiallyUnsafeRegex('(foo|bar)+'), null);
  assert.equal(safeMod.isPotentiallyUnsafeRegex('^\\d{4}-\\d{2}-\\d{2}$'), null);
  assert.equal(safeMod.matchGlobLinear('**/*.ts', 'src/utils/safeRegex.ts'), true);
  assert.equal(safeMod.matchGlobLinear('*.ts', 'src/utils/safeRegex.ts'), false);
  assert.equal(safeMod.matchGlobLinear('*.ts', 'safeRegex.ts'), true);
  assert.equal(safeMod.matchGlobLinear('a*a*a*a*a*a*b', 'a'.repeat(80)), false);

  const updater = await loadTsModule('src/api/updater.ts');
  assert.equal(
    updater.sanitizeReleaseUrl('https://fwpt.cn@evil.com/x', 'https://fwpt.cn/cleardiff.html'),
    'https://fwpt.cn/cleardiff.html',
  );
  assert.equal(
    updater.sanitizeReleaseUrl('https://evil.com/pkg.exe', 'https://fwpt.cn/cleardiff.html', 'https://intranet.corp.local'),
    'https://fwpt.cn/cleardiff.html',
  );
  assert.equal(
    updater.sanitizeReleaseUrl('https://intranet.corp.local/pkg.exe', 'https://fwpt.cn/cleardiff.html', 'https://intranet.corp.local'),
    'https://intranet.corp.local/pkg.exe',
  );

  const fmt = await loadTsModule('src/utils/format.ts');
  const jsonHi = fmt.highlightCodeLine('  "msg": "value true 123 false"', 'json');
  assert.ok(!jsonHi.includes('<span class="tok-str">&quot;value <span'), `Nested span corruption in JSON highlight: ${jsonHi}`);
  const longLine = 'a'.repeat(3000);
  assert.equal(fmt.highlightCodeLine(longLine, 'typescript'), longLine);

  const licMod = await loadTsModule('src/utils/licenseVerify.ts');
  const kp = generateEd25519Keypair();
  const privKey = crypto.createPrivateKey(kp.privateKeyPem);
  const badProdToken = signLicensePayload(
    {
      licenseId: 'CD-LIC-BAD1',
      productId: 'cn.fwpt.cleardiff-evil',
      edition: 'proLifetime',
      licensee: 'Evil',
      seats: 1,
      issuedAt: Date.now(),
      expiresAt: 0,
      maintenanceUntil: 0,
      features: ['desktop'],
    },
    privKey,
  );
  await assert.rejects(
    () => licMod.verifyOfflineLicenseTokenWeb(badProdToken, kp.publicKeyHex),
    /Product ID/i,
  );
  const badYearlyToken = signLicensePayload(
    {
      licenseId: 'CD-LIC-BAD2',
      productId: 'cn.fwpt.cleardiff.pro.yearly',
      edition: 'proYearly',
      licensee: 'NoExpiry',
      seats: 1,
      issuedAt: Date.now(),
      expiresAt: 0,
      maintenanceUntil: 0,
      features: ['desktop'],
    },
    privKey,
  );
  await assert.rejects(
    () => licMod.verifyOfflineLicenseTokenWeb(badYearlyToken, kp.publicKeyHex),
    /expiry/i,
  );
});
