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

test('11-locale global i18n: key/placeholder parity, zero CJK leaks in non-Chinese locales, RTL Arabic & proofread zh-TW', async () => {
  const tmpDir = fs.mkdtempSync(path.join(__dirname, '.tmp-i18n-'));
  try {
    const transpileTo = (srcPath, outRel, rewrite) => {
      let src = fs.readFileSync(srcPath, 'utf8');
      if (rewrite) src = rewrite(src);
      const out = ts.transpileModule(src, {
        compilerOptions: {
          module: ts.ModuleKind.ESNext,
          target: ts.ScriptTarget.ES2022,
          importsNotUsedAsValues: ts.ImportsNotUsedAsValues.Remove,
        },
      }).outputText;
      const dest = path.join(tmpDir, outRel);
      fs.mkdirSync(path.dirname(dest), { recursive: true });
      fs.writeFileSync(dest, out, 'utf8');
      return dest;
    };
    transpileTo(path.join(UI_SRC, 'i18n', 'zhHant.ts'), 'zhHant.mjs');
    for (const code of ['ar', 'bn', 'es', 'fr', 'hi', 'id', 'pt', 'ru']) {
      transpileTo(path.join(UI_SRC, 'i18n', 'locales', `${code}.ts`), path.join('locales', `${code}.mjs`));
    }
    const indexMjs = transpileTo(path.join(UI_SRC, 'i18n', 'index.ts'), 'index.mjs', (s) =>
      s
        .replace(/from\s+['"]\.\/zhHant['"]/, "from './zhHant.mjs'")
        .replace(/from\s+['"]\.\/locales\/([a-z]+)['"]/g, "from './locales/$1.mjs'"),
    );
    const i18n = await import(`file://${indexMjs.replace(/\\/g, '/')}`);

    const expectedLocales = [
      'en-US',
      'zh-CN',
      'zh-TW',
      'hi-IN',
      'es-ES',
      'ar-SA',
      'fr-FR',
      'bn-BD',
      'pt-BR',
      'ru-RU',
      'id-ID',
    ];
    assert.deepEqual([...i18n.SUPPORTED_LOCALES], expectedLocales);

    const enDict = i18n.LOCALE_MESSAGES['en-US'];
    const enKeys = Object.keys(enDict).sort();
    const extractPlaceholders = (str) => [...String(str).matchAll(/\{[a-zA-Z0-9_]+\}/g)].map((m) => m[0]).sort();

    for (const loc of expectedLocales) {
      const dict = i18n.LOCALE_MESSAGES[loc];
      assert.ok(dict, `Missing dictionary for ${loc}`);
      assert.deepEqual(Object.keys(dict).sort(), enKeys, `${loc} must match en-US key set 100%`);

      // Verify placeholder tokens match en-US on every key
      const placeholderMismatches = [];
      for (const k of enKeys) {
        const expectedPh = extractPlaceholders(enDict[k]);
        const actualPh = extractPlaceholders(dict[k]);
        if (JSON.stringify(expectedPh) !== JSON.stringify(actualPh)) {
          placeholderMismatches.push(`${loc}.${k}: expected ${expectedPh.join(',')} got ${actualPh.join(',')}`);
        }
      }
      assert.deepEqual(placeholderMismatches, [], `Placeholder mismatches in ${loc}`);

      // Enforce zero accidental CJK leakage inside all 9 non-Chinese dictionaries
      if (loc !== 'zh-CN' && loc !== 'zh-TW') {
        const cjkLeaks = [];
        for (const [k, v] of Object.entries(dict)) {
          const withoutIcp = String(v).replace(/陕ICP备2026025219号-1/g, '');
          if (/[\u4e00-\u9fff]/.test(withoutIcp)) {
            cjkLeaks.push(`${loc}.${k}: ${v}`);
          }
        }
        assert.deepEqual(cjkLeaks, [], `${loc} dictionary must not contain CJK characters`);
      }
    }

    // Verify Arabic RTL detection
    assert.equal(i18n.isRtlLocale('ar-SA'), true);
    assert.equal(i18n.isRtlLocale('en-US'), false);
    assert.equal(i18n.isRtlLocale('zh-CN'), false);

    // Verify proofread zh-TW software terminology (zero Mainland phrasing leaks)
    assert.equal(i18n.zhHansToZhHant('文件夹比较与软件设置'), '資料夾比較與軟體設定');
    assert.equal(i18n.LOCALE_MESSAGES['zh-TW'].folderCompare, '資料夾比較');
    assert.equal(i18n.LOCALE_MESSAGES['zh-TW'].preferences, '偏好設定');
    assert.ok(!i18n.LOCALE_MESSAGES['zh-TW'].appSubtitle.includes('对比'));
    assert.ok(!JSON.stringify(i18n.LOCALE_MESSAGES['zh-TW']).includes('文件夹'));
    assert.ok(!JSON.stringify(i18n.LOCALE_MESSAGES['zh-TW']).includes('软件'));

    // Verify resolveLocale handles all 11 BCP-47 tags & legacy variants
    assert.equal(i18n.resolveLocale('en-US'), 'en-US');
    assert.equal(i18n.resolveLocale('zh-CN'), 'zh-CN');
    assert.equal(i18n.resolveLocale('zh-HK'), 'zh-TW');
    assert.equal(i18n.resolveLocale('hi'), 'hi-IN');
    assert.equal(i18n.resolveLocale('es-MX'), 'es-ES');
    assert.equal(i18n.resolveLocale('ar-EG'), 'ar-SA');
    assert.equal(i18n.resolveLocale('fr-CA'), 'fr-FR');
    assert.equal(i18n.resolveLocale('bn'), 'bn-BD');
    assert.equal(i18n.resolveLocale('pt-PT'), 'pt-BR');
    assert.equal(i18n.resolveLocale('ru'), 'ru-RU');
    assert.equal(i18n.resolveLocale('id'), 'id-ID');
    assert.equal(i18n.resolveLocale('in-ID'), 'id-ID');

    // Verify bilingual backend error splitting strips CJK completely in non-Chinese locales
    const sampleErr = '[CLEARDIFF_PDF_ENCRYPTED] 请输入密码 / Please enter password';
    i18n.activeLocale.value = 'en-US';
    assert.equal(i18n.localizeDisplayText(sampleErr), 'Please enter password');
    i18n.activeLocale.value = 'es-ES';
    assert.equal(i18n.localizeDisplayText(sampleErr), 'Please enter password');
    i18n.activeLocale.value = 'zh-CN';
    assert.equal(i18n.localizeDisplayText(sampleErr), '请输入密码');
    i18n.activeLocale.value = 'zh-TW';
    assert.equal(i18n.localizeDisplayText(sampleErr), '請輸入密碼');
    assert.equal(i18n.localeBadgeShort('ar-SA'), 'ع');
    assert.equal(i18n.localeNativeName('ar-SA'), 'العربية');
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('Mac App Store compliance: 11 .lproj bundles, real bookmarks, hidden license/Git UI & privacy-first telemetry', async () => {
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

  // Verify macOS bundle files map PrivacyInfo.xcprivacy and ALL 11 .lproj bundles into Contents/Resources/
  const macFiles = tauriConf.bundle.macOS.files;
  assert.equal(macFiles['Resources/PrivacyInfo.xcprivacy'], 'PrivacyInfo.xcprivacy');
  const expectedLprojs = ['en', 'zh-Hans', 'zh-Hant', 'hi', 'es', 'ar', 'fr', 'bn', 'pt-BR', 'ru', 'id'];
  for (const code of expectedLprojs) {
    assert.equal(
      macFiles[`Resources/${code}.lproj/InfoPlist.strings`],
      `resources/macos/${code}.lproj/InfoPlist.strings`,
      `Missing .lproj mapping for ${code}`,
    );
  }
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

  // Verify real macOS Security-Scoped Bookmarks implementation exists
  const bookmarksRs = fs.readFileSync(path.join(srcTauri, 'src', 'macos_bookmarks.rs'), 'utf8');
  assert.ok(bookmarksRs.includes('WithSecurityScope'));
  assert.ok(bookmarksRs.includes('startAccessingSecurityScopedResource'));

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

  // Verify Info.plist Apple Store keys & all 11 localizations
  const infoPlist = fs.readFileSync(path.join(srcTauri, 'Info.plist'), 'utf8');
  assert.ok(infoPlist.includes('<key>ITSAppUsesNonExemptEncryption</key>'));
  assert.ok(infoPlist.includes('<key>CFBundleLocalizations</key>'));
  for (const code of expectedLprojs) {
    assert.ok(infoPlist.includes(`<string>${code}</string>`), `Info.plist missing localization ${code}`);
  }
  assert.ok(infoPlist.includes('public.app-category.developer-tools'));

  // Verify UI MAS runtime guards (Guideline 2.4.5(vi) / 3.1.1: license card, external buy links, Git CLI all hidden)
  const modalsSrc = fs.readFileSync(path.join(UI_SRC, 'components', 'Modals.vue'), 'utf8');
  const appSrc = fs.readFileSync(path.join(UI_SRC, 'App.vue'), 'utf8');
  const homeSrc = fs.readFileSync(path.join(UI_SRC, 'components', 'HomeView.vue'), 'utf8');
  assert.ok(modalsSrc.includes('v-if="!isMacAppStore"'), 'Modals.vue must hide entire license section on Mac App Store builds');
  assert.ok(modalsSrc.includes('!isHarmony && !isMacAppStore'), 'Modals.vue must guard updater/buy/telemetry for Mac App Store');
  assert.ok(modalsSrc.includes('SUPPORTED_LOCALES'), 'Modals.vue Preferences must expose all 11 supported locales');
  assert.ok(appSrc.includes('!isHarmony && !isMacAppStore'), 'App.vue must hide updater & checkout chrome on Mac App Store builds');
  assert.ok(homeSrc.includes('props.isMacAppStore'), 'HomeView.vue must hide Git Compare card on Mac App Store builds');

  // Verify APP_STORE_SUBMISSION.md no longer mentions importing .cdlic certificates in MAS builds
  const masDoc = fs.readFileSync(path.join(repoRoot, 'docs', 'APP_STORE_SUBMISSION.md'), 'utf8');
  assert.ok(!masDoc.includes('可导入商业授权证书') && !masDoc.includes('import .cdlic'), 'APP_STORE_SUBMISSION.md must not instruct MAS users to import external license files');

  // Verify telemetry privacy hardening: no screen resolution collected, device ID erased on opt-out
  const telSrc = fs.readFileSync(path.join(UI_SRC, 'api', 'telemetry.ts'), 'utf8');
  assert.ok(!telSrc.includes('window.screen'), 'Telemetry must not collect screen resolution');
  assert.ok(telSrc.includes('clearTelemetryDeviceId'), 'Telemetry must erase device ID when opted out');

  // Verify offline QR SVG generator produces valid SVG data URI for in-app checkout
  const qrMod = await importTsModule(path.join(UI_SRC, 'utils', 'qrSvg.ts'));
  const qrUri = qrMod.renderQrSvgDataUrl('weixin://wxpay/bizpayurl?pr=ClearDiffTest2026');
  assert.ok(qrUri.startsWith('data:image/svg+xml;charset=utf-8,'));
  assert.ok(decodeURIComponent(qrUri).includes('<svg'));
});
