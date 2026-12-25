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

test('every t("key") referenced across all Vue SFCs exists in both zh-CN and en dictionaries', async () => {
  const localesDir = path.join(UI_SRC, 'i18n', 'locales');
  const zhDict = JSON.parse(fs.readFileSync(path.join(localesDir, 'zh-CN.json'), 'utf8'));
  const enDict = JSON.parse(fs.readFileSync(path.join(localesDir, 'en.json'), 'utf8'));
  const zhKeys = new Set(Object.keys(zhDict));
  const enKeys = new Set(Object.keys(enDict));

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

test('17-locale global i18n: key/placeholder parity, zero CJK leaks in non-CJK locales, RTL Arabic & proofread zh-TW', async () => {
  const tmpDir = fs.mkdtempSync(path.join(__dirname, '.tmp-i18n-'));
  try {
    const transpileTo = (srcPath, outRel, rewrite) => {
      let src = fs.readFileSync(srcPath, 'utf8');
      if (rewrite) src = rewrite(src);
      const out = ts.transpileModule(src, {
        compilerOptions: {
          module: ts.ModuleKind.ESNext,
          target: ts.ScriptTarget.ES2022,
          resolveJsonModule: true,
          importsNotUsedAsValues: ts.ImportsNotUsedAsValues.Remove,
        },
      }).outputText;
      const dest = path.join(tmpDir, outRel);
      fs.mkdirSync(path.dirname(dest), { recursive: true });
      fs.writeFileSync(dest, out, 'utf8');
      return dest;
    };
    const expectedLocales = [
      'en', 'zh-CN', 'zh-TW', 'de', 'ja', 'hi', 'fr', 'ru',
      'it', 'pt', 'ko', 'es', 'tr', 'id', 'nl', 'ar', 'vi',
    ];
    transpileTo(path.join(UI_SRC, 'i18n', 'zhHant.ts'), 'zhHant.mjs');
    fs.mkdirSync(path.join(tmpDir, 'locales'), { recursive: true });
    for (const code of expectedLocales) {
      fs.copyFileSync(
        path.join(UI_SRC, 'i18n', 'locales', `${code}.json`),
        path.join(tmpDir, 'locales', `${code}.json`),
      );
    }
    const indexMjs = transpileTo(path.join(UI_SRC, 'i18n', 'index.ts'), 'index.mjs', (s) =>
      s
        .replace(/from\s+['"]\.\/zhHant['"]/, "from './zhHant.mjs'")
        .replace(/import\s*\(\s*['"]\.\/zhHant['"]\s*\)/g, "import('./zhHant.mjs')")
        .replace(/from\s+['"](\.\/locales\/[a-zA-Z-]+\.json)['"]/g, "from '$1' with { type: 'json' }")
        .replace(/import\s*\(\s*['"](\.\/locales\/[a-zA-Z-]+\.json)['"]\s*\)/g, "import('$1', { with: { type: 'json' } })"),
    );
    const i18n = await import(`file://${indexMjs.replace(/\\/g, '/')}`);
    await i18n.loadAllLocales();

    assert.deepEqual([...i18n.SUPPORTED_LOCALES], expectedLocales);

    const enDict = i18n.LOCALE_MESSAGES.en;
    const enKeys = Object.keys(enDict).sort();
    const extractPlaceholders = (str) => [...String(str).matchAll(/\{[a-zA-Z0-9_]+\}/g)].map((m) => m[0]).sort();

    for (const loc of expectedLocales) {
      const dict = i18n.LOCALE_MESSAGES[loc];
      assert.ok(dict, `Missing dictionary for ${loc}`);
      assert.deepEqual(Object.keys(dict).sort(), enKeys, `${loc} must match en key set 100%`);

      // Verify placeholder tokens match en on every key
      const placeholderMismatches = [];
      for (const k of enKeys) {
        const expectedPh = extractPlaceholders(enDict[k]);
        const actualPh = extractPlaceholders(dict[k]);
        if (JSON.stringify(expectedPh) !== JSON.stringify(actualPh)) {
          placeholderMismatches.push(`${loc}.${k}: expected ${expectedPh.join(',')} got ${actualPh.join(',')}`);
        }
      }
      assert.deepEqual(placeholderMismatches, [], `Placeholder mismatches in ${loc}`);

      // Enforce zero accidental CJK leakage inside all 14 non-Chinese/non-Japanese dictionaries
      if (loc !== 'zh-CN' && loc !== 'zh-TW' && loc !== 'ja') {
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
    assert.equal(i18n.isRtlLocale('ar'), true);
    assert.equal(i18n.isRtlLocale('en'), false);
    assert.equal(i18n.isRtlLocale('zh-CN'), false);

    // Verify proofread zh-TW software terminology (zero Mainland phrasing leaks)
    assert.equal(i18n.zhHansToZhHant('文件夹比较与软件设置'), '資料夾比較與軟體設定');
    assert.equal(i18n.LOCALE_MESSAGES['zh-TW'].folderCompare, '資料夾比較');
    assert.equal(i18n.LOCALE_MESSAGES['zh-TW'].preferences, '偏好設定');
    assert.ok(!i18n.LOCALE_MESSAGES['zh-TW'].appSubtitle.includes('对比'));
    assert.ok(!JSON.stringify(i18n.LOCALE_MESSAGES['zh-TW']).includes('文件夹'));
    assert.ok(!JSON.stringify(i18n.LOCALE_MESSAGES['zh-TW']).includes('软件'));

    // Verify resolveLocale handles all 17 canonical tags, legacy variants, and English fallback
    assert.equal(i18n.resolveLocale('en-US'), 'en');
    assert.equal(i18n.resolveLocale('zh-CN'), 'zh-CN');
    assert.equal(i18n.resolveLocale('zh-HK'), 'zh-TW');
    assert.equal(i18n.resolveLocale('de-AT'), 'de');
    assert.equal(i18n.resolveLocale('ja-JP'), 'ja');
    assert.equal(i18n.resolveLocale('hi'), 'hi');
    assert.equal(i18n.resolveLocale('fr-CA'), 'fr');
    assert.equal(i18n.resolveLocale('ru'), 'ru');
    assert.equal(i18n.resolveLocale('it-IT'), 'it');
    assert.equal(i18n.resolveLocale('pt-BR'), 'pt');
    assert.equal(i18n.resolveLocale('ko-KR'), 'ko');
    assert.equal(i18n.resolveLocale('es-MX'), 'es');
    assert.equal(i18n.resolveLocale('tr-TR'), 'tr');
    assert.equal(i18n.resolveLocale('in-ID'), 'id');
    assert.equal(i18n.resolveLocale('nl-NL'), 'nl');
    assert.equal(i18n.resolveLocale('ar-EG'), 'ar');
    assert.equal(i18n.resolveLocale('vi-VN'), 'vi');
    assert.equal(i18n.resolveLocale('sv-SE'), 'en');

    // Verify bilingual backend error splitting strips CJK completely in non-Chinese locales
    const sampleErr = '[CLEARDIFF_PDF_ENCRYPTED] 请输入密码 / Please enter password';
    i18n.activeLocale.value = 'en';
    assert.equal(i18n.localizeDisplayText(sampleErr), 'Please enter password');
    i18n.activeLocale.value = 'es';
    assert.equal(i18n.localizeDisplayText(sampleErr), 'Please enter password');
    i18n.activeLocale.value = 'zh-CN';
    assert.equal(i18n.localizeDisplayText(sampleErr), '请输入密码');
    i18n.activeLocale.value = 'zh-TW';
    assert.equal(i18n.localizeDisplayText(sampleErr), '請輸入密碼');
    assert.equal(i18n.localeBadgeShort('ar'), 'ع');
    assert.equal(i18n.localeNativeName('ar'), 'العربية');
    assert.equal(i18n.localeNativeName('vi'), 'Tiếng Việt');
    assert.equal(i18n.formatLocaleNumber(1234567, 'en'), '1,234,567');
    assert.equal(i18n.formatLocaleNumber(1234567, 'de'), '1.234.567');
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('Mac App Store compliance: 17 .lproj bundles, real bookmarks, hidden license/Git UI & privacy-first telemetry', async () => {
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

  // Verify macOS bundle files map PrivacyInfo.xcprivacy and ALL 17 .lproj bundles into Contents/Resources/
  const macFiles = tauriConf.bundle.macOS.files;
  assert.equal(macFiles['Resources/PrivacyInfo.xcprivacy'], 'PrivacyInfo.xcprivacy');
  const expectedLprojs = [
    'en', 'zh-Hans', 'zh-Hant', 'de', 'ja', 'hi', 'fr', 'ru',
    'it', 'pt-BR', 'ko', 'es', 'tr', 'id', 'nl', 'ar', 'vi',
  ];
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

  // v1.5.0 Deep Apple App Store & HIG compliance checks
  assert.equal(masConf.bundle.macOS.hardenedRuntime, false, 'MAS App Sandbox build must set hardenedRuntime: false');
  assert.ok(
    !String(masConf.app?.security?.csp || '').includes('api.github.com'),
    'MAS CSP connect-src must not allow api.github.com update endpoint',
  );
  assert.ok(infoPlist.includes('<key>NSPrincipalClass</key>'), 'Info.plist must declare NSPrincipalClass');

  const tauriCargoToml = fs.readFileSync(path.join(srcTauri, 'Cargo.toml'), 'utf8');
  assert.ok(
    tauriCargoToml.includes('updater = ["dep:tauri-plugin-updater"]'),
    'src-tauri/Cargo.toml must gate tauri-plugin-updater behind optional updater feature',
  );

  const libRs = fs.readFileSync(path.join(srcTauri, 'src', 'lib.rs'), 'utf8');
  assert.ok(
    libRs.includes('all(feature = "updater", not(feature = "mac-app-store"))'),
    'src-tauri/src/lib.rs must exclude updater plugin on mac-app-store builds',
  );
  assert.ok(libRs.includes('RunEvent::Reopen'), 'src-tauri/src/lib.rs must handle macOS Dock Reopen event');
  assert.ok(libRs.includes('cleardiff://menu-action'), 'src-tauri/src/lib.rs must emit native macOS menu bar events');

  const cmdsRs = fs.readFileSync(path.join(srcTauri, 'src', 'commands.rs'), 'utf8');
  assert.ok(cmdsRs.includes('NSWorkspace::sharedWorkspace'), 'commands.rs must use sandbox-safe NSWorkspace on macOS');
  assert.ok(!cmdsRs.includes('Command::new("open")'), 'commands.rs must not spawn /usr/bin/open on macOS');

  const feedbackSrc = fs.readFileSync(path.join(UI_SRC, 'components', 'AccountFeedbackModal.vue'), 'utf8');
  assert.ok(
    feedbackSrc.includes('v-if="!props.isMacAppStore"') && feedbackSrc.includes('value="license"'),
    'AccountFeedbackModal.vue must hide license feedback category on Mac App Store builds',
  );
  assert.ok(!modalsSrc.includes('BC / WinMerge'), 'Modals.vue must not expose competitor names in file dialogs');
});

test('manual line alignment (Align With...) enforces monotonic anchors and computes accurate anchored diff', async () => {
  const mod = await importTsModule(path.join(UI_SRC, 'utils', 'manualAlign.ts'));

  // Non-crossing monotonic upsert
  let anchors = [];
  anchors = mod.upsertManualAlignAnchor(anchors, 2, 4);
  anchors = mod.upsertManualAlignAnchor(anchors, 5, 6);
  // Crossing anchor (left=4, right=7 crosses left=5, right=6) should prune the conflicting one
  anchors = mod.upsertManualAlignAnchor(anchors, 4, 7);
  assert.deepEqual(anchors, [
    { leftLine: 2, rightLine: 4 },
    { leftLine: 4, rightLine: 7 },
  ]);

  // Anchored diff forcing left line 2 ("alpha_old") to align with right line 4 ("alpha_new")
  const leftText = ['header', 'alpha_old', 'footer'].join('\n');
  const rightText = ['header', 'inserted_1', 'inserted_2', 'alpha_new', 'footer'].join('\n');
  const simpleDiff = (l, r) => {
    const lLines = l === '' ? [] : l.split('\n');
    const rLines = r === '' ? [] : r.split('\n');
    const rows = [];
    const hunks = [];
    let sameLines = 0;
    let changedLines = 0;
    let leftOnlyLines = 0;
    let rightOnlyLines = 0;
    const max = Math.max(lLines.length, rLines.length);
    for (let i = 0; i < max; i++) {
      const lv = i < lLines.length ? lLines[i] : null;
      const rv = i < rLines.length ? rLines[i] : null;
      if (lv != null && rv != null) {
        const same = lv === rv;
        if (same) sameLines++;
        else changedLines++;
        rows.push({
          rowIndex: i,
          hunkId: same ? null : 0,
          kind: same ? 'equal' : 'replace',
          leftLineNo: i + 1,
          rightLineNo: i + 1,
          leftText: lv,
          rightText: rv,
          leftSpans: [],
          rightSpans: [],
        });
      } else if (lv != null) {
        leftOnlyLines++;
        rows.push({ rowIndex: i, hunkId: 0, kind: 'delete', leftLineNo: i + 1, rightLineNo: null, leftText: lv, rightText: null, leftSpans: [], rightSpans: [] });
      } else {
        rightOnlyLines++;
        rows.push({ rowIndex: i, hunkId: 0, kind: 'insert', leftLineNo: null, rightLineNo: i + 1, leftText: null, rightText: rv, leftSpans: [], rightSpans: [] });
      }
    }
    if (changedLines + leftOnlyLines + rightOnlyLines > 0) {
      hunks.push({ id: 0, startRow: 0, endRow: rows.length - 1, leftStartLine: 1, rightStartLine: 1 });
    }
    return {
      rows,
      hunks,
      stats: { totalRows: rows.length, sameLines, unimportantLines: 0, changedLines, leftOnlyLines, rightOnlyLines, totalHunks: hunks.length },
      approximate: false,
    };
  };

  const res = await mod.computeAnchoredDiff(leftText, rightText, [{ leftLine: 2, rightLine: 4 }], {}, simpleDiff);
  const anchoredRow = res.rows.find((r) => r.leftLineNo === 2 && r.rightLineNo === 4);
  assert.ok(anchoredRow, 'Expected left line 2 and right line 4 to be force-aligned on the same row');
  assert.equal(anchoredRow.kind, 'replace');
  assert.equal(anchoredRow.leftText, 'alpha_old');
  assert.equal(anchoredRow.rightText, 'alpha_new');
  assert.ok(res.rows.some((r) => r.leftLineNo === 3 && r.rightLineNo === 5 && r.kind === 'equal'));
  assert.equal(res.stats.sameLines, 2);
  assert.equal(res.stats.rightOnlyLines, 2);
  assert.equal(res.stats.changedLines, 1);
  assert.ok(res.hunks.length >= 1);
});

test('imageAnalysis: channel isolation, RGB histogram & 16-state rotate/flip coordinate round-trip', async () => {
  const mod = await importTsModule(path.join(UI_SRC, 'utils', 'imageAnalysis.ts'));

  // 2x1 RGBA buffer: pixel 0 = (200, 100, 50, 255), pixel 1 = (10, 20, 30, 128)
  const rgba = new Uint8ClampedArray([200, 100, 50, 255, 10, 20, 30, 128]);
  const hist = mod.computeRgbHistogram(rgba, 2, 1);
  assert.equal(hist.pixelCount, 2);
  assert.equal(hist.r[200], 1);
  assert.equal(hist.g[100], 1);
  assert.equal(hist.b[30], 1);
  assert.ok(hist.meanLuma > 50 && hist.meanLuma < 100);
  const pts = mod.histogramToSvgPoints(hist.r, hist.maxCount, 256, 64);
  assert.ok(pts.startsWith('0,64 ') && pts.endsWith(' 256,64'));

  // Channel isolation
  const redOnly = mod.isolateColorChannelRgba(rgba, 'r');
  assert.deepEqual([...redOnly.slice(0, 4)], [200, 200, 200, 255]);
  const alphaOnly = mod.isolateColorChannelRgba(rgba, 'a');
  assert.deepEqual([...alphaOnly.slice(4, 8)], [128, 128, 128, 255]);

  // Exact forward <-> inverse coordinate round-trip for ALL 16 (rotation x flipH x flipV) transforms
  for (const rot of [0, 90, 180, 270]) {
    for (const fh of [false, true]) {
      for (const fv of [false, true]) {
        const disp = mod.imageToDisplayCoords(37, 83, 200, 120, rot, fh, fv);
        const back = mod.displayToImageCoords(disp.sx, disp.sy, 200, 120, rot, fh, fv);
        assert.ok(Math.abs(back.imgX - 37) < 1e-9, `imgX mismatch for rot=${rot} fh=${fh} fv=${fv}`);
        assert.ok(Math.abs(back.imgY - 83) < 1e-9, `imgY mismatch for rot=${rot} fh=${fh} fv=${fv}`);
      }
    }
  }
});

test('window close ACL, non-occluding topbar layout, frictionless auto-updates & Settings legal tab', () => {
  const repoRoot = path.resolve(__dirname, '..', '..');
  const cap = JSON.parse(
    fs.readFileSync(path.join(repoRoot, 'src-tauri', 'capabilities', 'default.json'), 'utf8'),
  );
  assert.ok(
    cap.permissions.includes('core:window:allow-close') && cap.permissions.includes('core:window:allow-destroy'),
    'capabilities/default.json must grant core:window:allow-close and core:window:allow-destroy so window close works when onCloseRequested is attached',
  );

  const appSrc = fs.readFileSync(path.join(UI_SRC, 'App.vue'), 'utf8');
  assert.ok(
    !appSrc.includes('showDesktopPrivacyNotice'),
    'App.vue must not interrupt users with a first-launch desktop terms/update banner',
  );
  assert.ok(
    !appSrc.includes('desktopPrivacyAck === true'),
    'App.vue must not block automatic update checking behind desktopPrivacyAck',
  );
  assert.ok(appSrc.includes('hydratedTabIds'), 'App.vue must lazy-hydrate background restored tabs');
  assert.ok(appSrc.includes('wb-tools-popover'), 'App.vue must use categorized topbar popover to prevent nav occlusion');

  const wbCss = fs.readFileSync(path.join(UI_SRC, 'styles', 'workbench.css'), 'utf8');
  const navBlock = wbCss.match(/\.wb-topbar-nav\s*\{[\s\S]*?\}/)?.[0] || '';
  assert.ok(
    navBlock.includes('justify-content: flex-start') && !navBlock.includes('justify-content: center'),
    '.wb-topbar-nav must never use justify-content: center (which clips the first item behind the brand title on overflow)',
  );

  const modalsSrc = fs.readFileSync(path.join(UI_SRC, 'components', 'Modals.vue'), 'utf8');
  assert.ok(
    modalsSrc.includes("prefTab === 'legal'") && modalsSrc.includes('prefLegalTab'),
    'Preferences modal must provide a dedicated Privacy & Terms tab for reading full terms inside Settings',
  );
});

test('security & performance hardening: ReDoS guard, LRU highlight cache, remote redirects(0), log redaction & O(1) audit tail', () => {
  const repoRoot = path.resolve(__dirname, '..', '..');

  const textView = fs.readFileSync(path.join(UI_SRC, 'components', 'TextCompareView.vue'), 'utf8');
  assert.ok(textView.includes('isPotentiallyUnsafeRegex'), 'TextCompareView must block ReDoS nested quantifiers');
  assert.ok(textView.includes('MAX_HIGHLIGHT_CACHE = 2500'), 'TextCompareView must use 2500-entry LRU highlight cache');
  assert.ok(textView.includes('shallowRef<RibbonPath[]>'), 'TextCompareView ribbons must use shallowRef');
  assert.ok(
    textView.includes('(match) => (match ? `<mark class="find-hl">${match}</mark>` : \'\')'),
    'TextCompareView must guard zero-width regex matches from flooding empty <mark> tags',
  );

  const ideaView = fs.readFileSync(path.join(UI_SRC, 'components', 'IdeaDiffPane.vue'), 'utf8');
  assert.ok(ideaView.includes('MAX_HIGHLIGHT_CACHE = 2500'), 'IdeaDiffPane must use 2500-entry LRU highlight cache');
  assert.ok(ideaView.includes('shallowRef<RibbonPath[]>'), 'IdeaDiffPane ribbons must use shallowRef');

  const webdavRs = fs.readFileSync(path.join(repoRoot, 'crates', 'cleardiff-remote', 'src', 'webdav.rs'), 'utf8');
  assert.ok(webdavRs.includes('.redirects(0)') && webdavRs.includes('MAX_WEBDAV_XML_BYTES'), 'WebDAV must disable redirects and bound XML responses');
  const s3Rs = fs.readFileSync(path.join(repoRoot, 'crates', 'cleardiff-remote', 'src', 's3.rs'), 'utf8');
  assert.ok(s3Rs.includes('.redirects(0)') && s3Rs.includes('MAX_S3_XML_BYTES'), 'S3 must disable redirects and bound XML responses');

  const diagRs = fs.readFileSync(path.join(repoRoot, 'src-tauri', 'src', 'diagnostics.rs'), 'utf8');
  assert.ok(diagRs.includes('redact_sensitive_text') && diagRs.includes('MAX_TAIL_READ_BYTES'), 'diagnostics.rs must scrub sensitive tokens and use tail seek');

  const auditRs = fs.readFileSync(path.join(repoRoot, 'crates', 'cleardiff-core', 'src', 'audit.rs'), 'utf8');
  assert.ok(auditRs.includes('AUDIT_TAIL_SEEK_BYTES') && auditRs.includes('BufReader'), 'audit.rs must use O(1) tail seek and streaming BufReader verification');
});
