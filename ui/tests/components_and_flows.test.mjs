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
