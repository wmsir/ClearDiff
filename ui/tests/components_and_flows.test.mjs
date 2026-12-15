import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parse as parseSfc, compileTemplate } from '@vue/compiler-sfc';
import ts from 'typescript';

import { createLicenseServer, generateEd25519Keypair } from '../../server/license_server.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const UI_SRC = path.resolve(__dirname, '..', 'src');

function walkVueFiles(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walkVueFiles(full, out);
    else if (entry.isFile() && entry.name.endsWith('.vue')) out.push(full);
  }
  return out;
}

async function importTsModule(tsPath) {
  const src = fs.readFileSync(tsPath, 'utf8');
  const transpiled = ts.transpileModule(src, {
    compilerOptions: {
      module: ts.ModuleKind.ESNext,
      target: ts.ScriptTarget.ES2022,
      importsNotUsedAsValues: ts.ImportsNotUsedAsValues.Remove,
    },
  }).outputText;
  const tmpFile = path.join(
    os.tmpdir(),
    `cleardiff-flow-${path.basename(tsPath, '.ts')}-${Date.now()}-${Math.random().toString(36).slice(2)}.mjs`,
  );
  fs.writeFileSync(tmpFile, transpiled, 'utf8');
  try {
    return await import(`file://${tmpFile.replace(/\\/g, '/')}`);
  } finally {
    try {
      fs.unlinkSync(tmpFile);
    } catch {
      // ignore cleanup
    }
  }
}

test('all Vue SFC components compile cleanly with zero template errors and zero inline locale branches', () => {
  const vueFiles = walkVueFiles(UI_SRC);
  assert.ok(vueFiles.length >= 14, `expected >= 14 Vue SFCs, found ${vueFiles.length}`);

  const localeBranchViolations = [];
  for (const file of vueFiles) {
    const rel = path.relative(UI_SRC, file);
    const source = fs.readFileSync(file, 'utf8');
    const parsed = parseSfc(source, { filename: rel });
    assert.equal(
      parsed.errors.length,
      0,
      `SFC parse errors in ${rel}: ${parsed.errors.map((e) => e.message).join('; ')}`,
    );
    if (parsed.descriptor.template) {
      const compiled = compileTemplate({
        source: parsed.descriptor.template.content,
        filename: rel,
        id: rel.replace(/[^a-zA-Z0-9]/g, '_'),
      });
      assert.equal(
        compiled.errors.length,
        0,
        `Template compile errors in ${rel}: ${compiled.errors.map((e) => (typeof e === 'string' ? e : e.message)).join('; ')}`,
      );
      if (/v-if\s*=\s*"[^"]*activeLocale\s*===\s*'en-US'/.test(parsed.descriptor.template.content)) {
        localeBranchViolations.push(rel);
      }
    }
  }
  assert.deepEqual(localeBranchViolations, [], 'Vue templates must use i18n keys instead of v-if="activeLocale === \'en-US\'"');
});

test('every t("key") referenced across all Vue SFCs exists in both zh-CN and en-US dictionaries', async () => {
  const i18nSrc = fs.readFileSync(path.join(UI_SRC, 'i18n', 'index.ts'), 'utf8').replace(/\r\n/g, '\n');
  const zhMatch = i18nSrc.match(/const ZH:\s*Record<string,\s*string>\s*=\s*\{([\s\S]*?)\n\};/);
  const enMatch = i18nSrc.match(/const EN:\s*Record<string,\s*string>\s*=\s*\{([\s\S]*?)\n\};/);
  assert.ok(zhMatch && enMatch, 'Could not locate ZH and EN dictionaries');

  const extractKeys = (block) => {
    const keys = new Set();
    for (const m of block.matchAll(/^\s{2}([a-zA-Z0-9_]+)\s*:/gm)) keys.add(m[1]);
    return keys;
  };
  const zhKeys = extractKeys(zhMatch[1]);
  const enKeys = extractKeys(enMatch[1]);

  const missing = [];
  for (const file of walkVueFiles(UI_SRC)) {
    const rel = path.relative(UI_SRC, file);
    const source = fs.readFileSync(file, 'utf8');
    for (const m of source.matchAll(/\bt\(\s*'([a-zA-Z0-9_]+)'/g)) {
      const key = m[1];
      if (!zhKeys.has(key) || !enKeys.has(key)) {
        missing.push(`${rel}: missing i18n key '${key}'`);
      }
    }
  }
  assert.deepEqual(missing, []);
});

test('Modals.vue guards external website/buy/update triggers with !isHarmony for zero-network compliance', () => {
  const modalsSrc = fs.readFileSync(path.join(UI_SRC, 'components', 'Modals.vue'), 'utf8');
  // Every handleOpenLink call in template must live inside a !isHarmony container or element
  assert.ok(modalsSrc.includes("v-if=\"!isHarmony\""), 'Expected !isHarmony guards in Modals.vue');
  assert.ok(
    modalsSrc.includes('https://fwpt.cn/cleardiff-docs.html') &&
      modalsSrc.includes('https://fwpt.cn/cleardiff-changelog.html') &&
      modalsSrc.includes('https://fwpt.cn/cleardiff-notices.html') &&
      modalsSrc.includes('https://fwpt.cn/cleardiff.html#support') &&
      modalsSrc.includes('https://fwpt.cn/cleardiff.html#pricing'),
    'Modals.vue must point desktop help/changelog/notices/support/pricing links to self-hosted fwpt.cn',
  );
  assert.ok(!modalsSrc.includes('https://github.com/wmsir/ClearDiff/blob/'), 'Modals.vue must not depend on slow GitHub doc links');
});

test('end-to-end checkout -> webhook paid -> .cdlic envelope -> offline client Ed25519 verification', async () => {
  const verifier = await importTsModule(path.join(UI_SRC, 'utils', 'licenseVerify.ts'));
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cleardiff-e2e-lic-'));
  const kp = generateEd25519Keypair();
  const webhookSecret = 'e2e-whk-secret';
  const { server } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    adminToken: 'e2e-admin',
    webhookSecret,
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const { port } = server.address();
  const baseUrl = `http://127.0.0.1:${port}`;

  try {
    const createRes = await fetch(`${baseUrl}/api/v1/orders/create`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        planId: 'team_seat',
        quantity: 3,
        payChannel: 'wechat',
        licenseeName: '明镜测试研发部',
        contactEmail: 'qa@fwpt.cn',
      }),
    });
    assert.equal(createRes.status, 201);
    const created = await createRes.json();

    const whBody = JSON.stringify({ event: 'paid', orderId: created.order.orderId, amountFen: 19900 * 3 });
    const sig = crypto.createHmac('sha256', webhookSecret).update(whBody).digest('hex');
    const whRes = await fetch(`${baseUrl}/api/v1/webhooks/payment`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-ClearDiff-Signature': sig },
      body: whBody,
    });
    assert.equal(whRes.status, 200);

    const pollRes = await fetch(`${baseUrl}/api/v1/orders/${created.order.orderId}`, {
      headers: { 'X-Order-Token': created.orderToken },
    });
    assert.equal(pollRes.status, 200);
    const polled = await pollRes.json();
    assert.equal(polled.order.status, 'paid');

    // Feed the exact downloadable .cdlic JSON content into the offline WebCrypto client verifier
    const cdlicJson = JSON.stringify(polled.order.certificate, null, 2);
    const status = await verifier.verifyOfflineLicenseTokenWeb(cdlicJson, kp.publicKeyHex);
    assert.equal(status.state, 'active');
    assert.equal(status.commercial, true);
    assert.equal(status.verifiedBySignature, true);
    assert.equal(status.edition, 'team');
    assert.equal(status.licensee, '明镜测试研发部');
    assert.equal(status.seats, 3);
    assert.ok(status.features.includes('cli'));
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('3-locale i18n (en-US, zh-CN, zh-TW): key parity, zero CJK leaks in English, bilingual splitter & zh-TW conversion', async () => {
  const tmpDir = fs.mkdtempSync(path.join(__dirname, '.tmp-i18n-'));
  try {
    const transpileTo = (srcPath, outName, rewrite) => {
      let src = fs.readFileSync(srcPath, 'utf8');
      if (rewrite) src = rewrite(src);
      const out = ts.transpileModule(src, {
        compilerOptions: {
          module: ts.ModuleKind.ESNext,
          target: ts.ScriptTarget.ES2022,
          importsNotUsedAsValues: ts.ImportsNotUsedAsValues.Remove,
        },
      }).outputText;
      const dest = path.join(tmpDir, outName);
      fs.writeFileSync(dest, out, 'utf8');
      return dest;
    };
    transpileTo(path.join(UI_SRC, 'i18n', 'zhHant.ts'), 'zhHant.mjs');
    const indexMjs = transpileTo(path.join(UI_SRC, 'i18n', 'index.ts'), 'index.mjs', (s) =>
      s.replace(/from\s+['"]\.\/zhHant['"]/, "from './zhHant.mjs'"),
    );
    const i18n = await import(`file://${indexMjs.replace(/\\/g, '/')}`);

    assert.deepEqual([...i18n.SUPPORTED_LOCALES], ['en-US', 'zh-CN', 'zh-TW']);

    const enKeys = Object.keys(i18n.LOCALE_MESSAGES['en-US']).sort();
    const zhCnKeys = Object.keys(i18n.LOCALE_MESSAGES['zh-CN']).sort();
    const zhTwKeys = Object.keys(i18n.LOCALE_MESSAGES['zh-TW']).sort();
    assert.deepEqual(enKeys, zhCnKeys, 'en-US and zh-CN must have identical key sets');
    assert.deepEqual(zhTwKeys, zhCnKeys, 'zh-TW and zh-CN must have identical key sets');

    // Enforce zero accidental CJK leakage inside en-US dictionary entries
    // (only the statutory PRC MIIT ICP filing identifier is permitted in operator notices)
    const cjkInEn = [];
    for (const [k, v] of Object.entries(i18n.LOCALE_MESSAGES['en-US'])) {
      const withoutIcp = String(v).replace(/陕ICP备2026025219号-1/g, '');
      if (/[\u4e00-\u9fff]/.test(withoutIcp)) {
        cjkInEn.push(`${k}: ${v}`);
      }
    }
    assert.deepEqual(cjkInEn, [], 'EN dictionary must not contain CJK characters');

    // Verify zh-TW software terminology conversion
    assert.equal(i18n.zhHansToZhHant('文件夹比较与软件设置'), '資料夾比較與軟體設定');
    assert.equal(i18n.LOCALE_MESSAGES['zh-TW'].folderCompare, '資料夾比較');
    assert.equal(i18n.LOCALE_MESSAGES['zh-TW'].preferences, '偏好設定');

    // Verify resolveLocale handles auto, BCP-47 variants, and fallback
    assert.equal(i18n.resolveLocale('en-US'), 'en-US');
    assert.equal(i18n.resolveLocale('en'), 'en-US');
    assert.equal(i18n.resolveLocale('zh-CN'), 'zh-CN');
    assert.equal(i18n.resolveLocale('zh-Hans'), 'zh-CN');
    assert.equal(i18n.resolveLocale('zh-TW'), 'zh-TW');
    assert.equal(i18n.resolveLocale('zh-HK'), 'zh-TW');
    assert.equal(i18n.resolveLocale('zh-Hant'), 'zh-TW');

    // Verify bilingual backend error splitting strips CJK completely in en-US
    const sampleErr = '[CLEARDIFF_PDF_ENCRYPTED] 请输入密码 / Please enter password';
    i18n.activeLocale.value = 'en-US';
    assert.equal(i18n.localizeDisplayText(sampleErr), 'Please enter password');
    assert.equal(/[\u4e00-\u9fff]/.test(i18n.localizeDisplayText(sampleErr)), false);
    assert.equal(i18n.localeBadgeShort(), 'EN');
    assert.equal(i18n.localeNativeName(), 'English');

    i18n.activeLocale.value = 'zh-CN';
    assert.equal(i18n.localizeDisplayText(sampleErr), '请输入密码');
    assert.equal(i18n.localeBadgeShort(), '简');

    i18n.activeLocale.value = 'zh-TW';
    assert.equal(i18n.localizeDisplayText(sampleErr), '請輸入密碼');
    assert.equal(i18n.localeBadgeShort(), '繁');
    assert.equal(i18n.localeNativeName(), '繁體中文');
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('Mac App Store compliance: neutral tauri.conf title, PrivacyInfo, Sandbox Entitlements, Info.plist, .lproj & UI guards', () => {
  const repoRoot = path.resolve(__dirname, '..', '..');
  const srcTauri = path.join(repoRoot, 'src-tauri');

  const tauriConf = JSON.parse(fs.readFileSync(path.join(srcTauri, 'tauri.conf.json'), 'utf8'));
  const masConf = JSON.parse(fs.readFileSync(path.join(srcTauri, 'tauri.mas.conf.json'), 'utf8'));

  // Window title & copyright in tauri.conf.json must be English/neutral (localized via .lproj & runtime setTitle)
  assert.equal(/[\u4e00-\u9fff]/.test(tauriConf.app.windows[0].title), false, 'tauri.conf.json window title must not hardcode CJK');
  assert.equal(/[\u4e00-\u9fff]/.test(tauriConf.bundle.copyright), false, 'tauri.conf.json copyright must be English (localized in .lproj)');

  // MAS overlay must disable self-updater artifacts & endpoints and enable App Sandbox entitlements
  assert.equal(masConf.bundle.createUpdaterArtifacts, false);
  assert.equal(masConf.bundle.macOS.entitlements, 'Entitlements.mas.plist');
  assert.deepEqual(masConf.plugins.updater.endpoints, []);

  // Verify macOS bundle files map PrivacyInfo.xcprivacy and 3 .lproj bundles into Contents/Resources/
  const macFiles = tauriConf.bundle.macOS.files;
  assert.equal(macFiles['Resources/PrivacyInfo.xcprivacy'], 'PrivacyInfo.xcprivacy');
  assert.equal(macFiles['Resources/en.lproj/InfoPlist.strings'], 'resources/macos/en.lproj/InfoPlist.strings');
  assert.equal(macFiles['Resources/zh-Hans.lproj/InfoPlist.strings'], 'resources/macos/zh-Hans.lproj/InfoPlist.strings');
  assert.equal(macFiles['Resources/zh-Hant.lproj/InfoPlist.strings'], 'resources/macos/zh-Hant.lproj/InfoPlist.strings');

  for (const relPath of Object.values(macFiles)) {
    const abs = path.join(srcTauri, relPath);
    assert.ok(fs.existsSync(abs), `Missing macOS bundle file: ${relPath}`);
  }

  // Verify App Sandbox Entitlements
  const masEnt = fs.readFileSync(path.join(srcTauri, 'Entitlements.mas.plist'), 'utf8');
  assert.ok(masEnt.includes('<key>com.apple.security.app-sandbox</key>'));
  assert.ok(masEnt.includes('<key>com.apple.security.files.user-selected.read-write</key>'));
  assert.ok(masEnt.includes('<key>com.apple.security.files.bookmarks.app-scope</key>'));
  assert.ok(masEnt.includes('<key>com.apple.security.network.client</key>'));
  assert.ok(!masEnt.includes('com.apple.security.network.server'), 'MAS sandbox must not claim network.server');

  // Verify Apple Privacy Manifest (PrivacyInfo.xcprivacy)
  const privacyPlist = fs.readFileSync(path.join(srcTauri, 'PrivacyInfo.xcprivacy'), 'utf8');
  assert.ok(privacyPlist.includes('<key>NSPrivacyTracking</key>'));
  assert.ok(privacyPlist.includes('<false/>'));
  for (const apiCat of [
    'NSPrivacyAccessedAPICategoryFileTimestamp',
    'NSPrivacyAccessedAPICategorySystemBootTime',
    'NSPrivacyAccessedAPICategoryDiskSpace',
    'NSPrivacyAccessedAPICategoryUserDefaults',
  ]) {
    assert.ok(privacyPlist.includes(apiCat), `PrivacyInfo.xcprivacy missing ${apiCat}`);
  }

  // Verify Info.plist Apple Store keys
  const infoPlist = fs.readFileSync(path.join(srcTauri, 'Info.plist'), 'utf8');
  assert.ok(infoPlist.includes('<key>ITSAppUsesNonExemptEncryption</key>'));
  assert.ok(infoPlist.includes('<key>CFBundleLocalizations</key>'));
  assert.ok(infoPlist.includes('<string>en</string>'));
  assert.ok(infoPlist.includes('<string>zh-Hans</string>'));
  assert.ok(infoPlist.includes('<string>zh-Hant</string>'));
  assert.ok(infoPlist.includes('public.app-category.developer-tools'));

  // Verify UI MAS runtime guards (no updater, no external checkout steering, no telemetry)
  const modalsSrc = fs.readFileSync(path.join(UI_SRC, 'components', 'Modals.vue'), 'utf8');
  const appSrc = fs.readFileSync(path.join(UI_SRC, 'App.vue'), 'utf8');
  assert.ok(modalsSrc.includes('!isHarmony && !isMacAppStore'), 'Modals.vue must guard updater/buy/telemetry for Mac App Store');
  assert.ok(modalsSrc.includes('value="auto"') && modalsSrc.includes('value="zh-TW"'), 'Modals.vue Preferences must expose auto & zh-TW locale choices');
  assert.ok(appSrc.includes('!isHarmony && !isMacAppStore'), 'App.vue must hide updater chrome on Mac App Store builds');
});
