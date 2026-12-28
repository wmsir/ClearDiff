import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import tls from 'node:tls';

import {
  COMMERCIAL_PLANS,
  CRL_PREFIX,
  FWPT_SUITE_PRODUCT_ID,
  SEAT_LEASE_PREFIX,
  SUPPORTED_CURRENCIES,
  SUPPORTED_PAYMENT_METHODS,
  buildSignedCrl,
  createLicenseServer,
  generateEd25519Keypair,
  isFwptSuiteCode,
  parseFwptExpiryMs,
  verifyLicenseToken,
  verifyRevocationAttestation,
  verifySeatLeaseToken,
  verifySignedCrl,
} from './license_server.mjs';
import {
  dispatchEInvoiceIssuance,
  isEInvoiceConfigured,
  loadEInvoiceConfig,
  signEInvoiceRequest,
  validateEInvoiceEndpointUrl,
  verifyEInvoiceWebhookSignature,
} from './einvoice_adapter.mjs';
import {
  signAlipayRsa2,
  validateGatewayEndpointUrl,
  verifyPaddleWebhookSignature,
  verifyStripeWebhookSignature,
} from './payment_gateways.mjs';
import {
  buildMimeMessage,
  loadMailerConfig,
  sendLicenseDeliveryEmail,
  sendTransactionalEmail,
  signMailWebhookPayload,
  validateMailWebhookUrl,
} from './mailer.mjs';
import { createLedgerStorage, isSqliteAvailable } from './storage.mjs';

async function startTempServer() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cleardiff-lic-srv-'));
  const kp = generateEd25519Keypair();
  const adminToken = 'test-admin-secret-123';
  const webhookSecret = 'test-webhook-secret-456';
  const { server, flushLedger } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    adminToken,
    webhookSecret,
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  const baseUrl = `http://127.0.0.1:${port}`;
  const pubObj = crypto.createPublicKey(kp.publicKeyPem);
  return {
    baseUrl,
    adminToken,
    webhookSecret,
    pubObj,
    close: async () => {
      await new Promise((r) => server.close(r));
      if (typeof flushLedger === 'function') {
        try {
          await flushLedger();
        } catch {
          // ignore cleanup flush errors
        }
      }
      fs.rmSync(dir, { recursive: true, force: true, maxRetries: 6, retryDelay: 50 });
    },
  };
}

test('commercial plans match pricing catalog (¥29/yr, ¥79 lifetime, ¥199/seat team)', async () => {
  assert.equal(COMMERCIAL_PLANS.find((p) => p.planId === 'pro_yearly')?.priceFen, 2900);
  assert.equal(COMMERCIAL_PLANS.find((p) => p.planId === 'pro_lifetime')?.priceFen, 7900);
  assert.equal(COMMERCIAL_PLANS.find((p) => p.planId === 'team_seat')?.priceFen, 19900);
});

test('checkout -> HMAC webhook payment -> auto-minted Ed25519 certificate -> refund revocation', async () => {
  const ctx = await startTempServer();
  try {
    // 1. Create guest checkout order for Team 5 seats
    const createResp = await fetch(`${ctx.baseUrl}/api/v1/orders/create`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        planId: 'team_seat',
        quantity: 5,
        payChannel: 'alipay',
        licenseeName: 'FWPT 研发团队',
        contactEmail: 'team@fwpt.cn',
      }),
    });
    assert.equal(createResp.status, 201);
    const created = await createResp.json();
    assert.equal(created.order.amountFen, 19900 * 5);
    assert.equal(created.order.status, 'pending');

    // 2. Unauthorized poll fails with 403
    const badPoll = await fetch(`${ctx.baseUrl}/api/v1/orders/${created.order.orderId}`);
    assert.equal(badPoll.status, 403);

    // 3. Payment webhook auto-mints signed certificate
    const webhookBody = JSON.stringify({
      event: 'paid',
      orderId: created.order.orderId,
      amountFen: 19900 * 5,
    });
    const hmac = crypto.createHmac('sha256', ctx.webhookSecret).update(webhookBody).digest('hex');
    const whResp = await fetch(`${ctx.baseUrl}/api/v1/webhooks/payment`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        'X-ClearDiff-Signature': hmac,
      },
      body: webhookBody,
    });
    assert.equal(whResp.status, 200);
    const whData = await whResp.json();
    assert.equal(whData.status, 'paid');
    assert.ok(whData.licenseId.startsWith('CD-LIC-'));

    // 4. Guest poll with X-Order-Token receives CLEARDIFF1 certificate immediately
    const pollResp = await fetch(`${ctx.baseUrl}/api/v1/orders/${created.order.orderId}`, {
      headers: { 'X-Order-Token': created.orderToken },
    });
    assert.equal(pollResp.status, 200);
    const polled = await pollResp.json();
    assert.equal(polled.order.status, 'paid');
    assert.ok(polled.order.licenseToken.startsWith('CLEARDIFF1.'));

    // 5. Cryptographic Ed25519 verification passes
    const verified = verifyLicenseToken(polled.order.licenseToken, ctx.pubObj);
    assert.equal(verified.valid, true);
    assert.equal(verified.payload.seats, 5);
    assert.equal(verified.payload.edition, 'team');
    assert.equal(verified.payload.licensee, 'FWPT 研发团队');
    assert.ok(verified.payload.features.includes('cli'));

    // 6. Refund webhook revokes license
    const refundBody = JSON.stringify({ event: 'refunded', orderId: created.order.orderId });
    const refundSig = crypto.createHmac('sha256', ctx.webhookSecret).update(refundBody).digest('hex');
    const rfResp = await fetch(`${ctx.baseUrl}/api/v1/webhooks/payment`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-ClearDiff-Signature': refundSig },
      body: refundBody,
    });
    assert.equal(rfResp.status, 200);

    const verifyOnline = await fetch(`${ctx.baseUrl}/api/v1/license/verify`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ token: polled.order.licenseToken }),
    });
    const vData = await verifyOnline.json();
    assert.equal(vData.revoked, true);
    assert.equal(vData.valid, false);
  } finally {
    await ctx.close();
  }
});

test('3-year Pro Yearly purchase automatically upgrades to Pro Lifetime', async () => {
  const ctx = await startTempServer();
  try {
    const createResp = await fetch(`${ctx.baseUrl}/api/v1/orders/create`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        planId: 'pro_yearly',
        quantity: 3,
        payChannel: 'wechat',
        licenseeName: '老用户',
      }),
    });
    const created = await createResp.json();
    const confirmResp = await fetch(`${ctx.baseUrl}/api/v1/orders/confirm`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${ctx.adminToken}`,
      },
      body: JSON.stringify({ orderId: created.order.orderId }),
    });
    assert.equal(confirmResp.status, 200);
    const confirmed = await confirmResp.json();
    const verified = verifyLicenseToken(confirmed.licenseToken, ctx.pubObj);
    assert.equal(verified.valid, true);
    assert.equal(verified.payload.edition, 'proLifetime');
    assert.equal(verified.payload.expiresAt, 0);
  } finally {
    await ctx.close();
  }
});

test('portal field aliases, certificate envelope, and admin order listing work end-to-end', async () => {
  const ctx = await startTempServer();
  try {
    const createResp = await fetch(`${ctx.baseUrl}/api/v1/orders/create`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        planId: 'pro_lifetime',
        quantity: 1,
        channel: 'wechat',
        licensee: '独立开发者',
        email: 'dev@example.com',
      }),
    });
    assert.equal(createResp.status, 201);
    const created = await createResp.json();
    assert.equal(created.order.amountFen, 7900);
    assert.equal(created.order.payChannel, 'wechat');
    assert.equal(created.order.licenseeName, '独立开发者');

    // Admin list orders requires auth
    const unauth = await fetch(`${ctx.baseUrl}/api/v1/admin/orders`);
    assert.equal(unauth.status, 401);

    const listResp = await fetch(`${ctx.baseUrl}/api/v1/admin/orders?status=pending`, {
      headers: { Authorization: `Bearer ${ctx.adminToken}` },
    });
    assert.equal(listResp.status, 200);
    const listed = await listResp.json();
    assert.equal(listed.count, 1);
    assert.equal(listed.orders[0].orderId, created.order.orderId);

    // Confirm and verify .cdlic certificate envelope
    const conf = await fetch(`${ctx.baseUrl}/api/v1/orders/confirm`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${ctx.adminToken}`,
      },
      body: JSON.stringify({ orderId: created.order.orderId }),
    });
    assert.equal(conf.status, 200);
    const confData = await conf.json();
    assert.equal(confData.certificate.format, 'cleardiff-license-v1');
    assert.equal(confData.certificate.token, confData.licenseToken);
    assert.equal(confData.certificate.licensee, '独立开发者');
  } finally {
    await ctx.close();
  }
});

test('server refuses to start when Ed25519 private key is not configured (fail-closed)', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cleardiff-failclosed-'));
  const prevFile = process.env.CLEARDIFF_LICENSE_KEY_FILE;
  const prevPem = process.env.CLEARDIFF_PRIVATE_KEY_PEM;
  const prevAllow = process.env.CLEARDIFF_ALLOW_EPHEMERAL_KEY;
  delete process.env.CLEARDIFF_LICENSE_KEY_FILE;
  delete process.env.CLEARDIFF_PRIVATE_KEY_PEM;
  delete process.env.CLEARDIFF_ALLOW_EPHEMERAL_KEY;
  try {
    assert.throws(
      () => createLicenseServer({ dataDir: dir }),
      /FATAL: Ed25519 signing private key is not configured/,
    );
    assert.throws(
      () => createLicenseServer({ dataDir: dir, keyFile: path.join(dir, 'nonexistent.json') }),
      /does not exist/,
    );
  } finally {
    if (prevFile !== undefined) process.env.CLEARDIFF_LICENSE_KEY_FILE = prevFile;
    if (prevPem !== undefined) process.env.CLEARDIFF_PRIVATE_KEY_PEM = prevPem;
    if (prevAllow !== undefined) process.env.CLEARDIFF_ALLOW_EPHEMERAL_KEY = prevAllow;
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('payment webhook strictly rejects missing or mismatched amountFen', async () => {
  const ctx = await startTempServer();
  try {
    const created = await (
      await fetch(`${ctx.baseUrl}/api/v1/orders/create`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          planId: 'pro_lifetime',
          quantity: 1,
          payChannel: 'wechat',
          licenseeName: 'Amount Guard User',
        }),
      })
    ).json();

    // Missing amountFen MUST be rejected with 400
    const missingBody = JSON.stringify({ event: 'paid', orderId: created.order.orderId });
    const missingSig = crypto.createHmac('sha256', ctx.webhookSecret).update(missingBody).digest('hex');
    const r1 = await fetch(`${ctx.baseUrl}/api/v1/webhooks/payment`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-ClearDiff-Signature': missingSig },
      body: missingBody,
    });
    assert.equal(r1.status, 400);

    // Mismatched amountFen MUST be rejected with 400
    const wrongBody = JSON.stringify({ event: 'paid', orderId: created.order.orderId, amountFen: 1 });
    const wrongSig = crypto.createHmac('sha256', ctx.webhookSecret).update(wrongBody).digest('hex');
    const r2 = await fetch(`${ctx.baseUrl}/api/v1/webhooks/payment`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-ClearDiff-Signature': wrongSig },
      body: wrongBody,
    });
    assert.equal(r2.status, 400);
  } finally {
    await ctx.close();
  }
});

test('official WeChat Pay APIv3 & Alipay RSA2 checkout, signed webhooks, and Ed25519 revocation attestation', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cleardiff-pay-gw-'));
  const edKp = generateEd25519Keypair();
  const edPub = crypto.createPublicKey(edKp.publicKeyPem);
  const wcMchRsa = crypto.generateKeyPairSync('rsa', { modulusLength: 2048 });
  const wcPlatRsa = crypto.generateKeyPairSync('rsa', { modulusLength: 2048 });
  const aliAppRsa = crypto.generateKeyPairSync('rsa', { modulusLength: 2048 });
  const aliPlatRsa = crypto.generateKeyPairSync('rsa', { modulusLength: 2048 });
  const apiV3Key = '0123456789abcdef0123456789abcdef'; // 32 bytes

  const mockFetch = async (url) => {
    if (String(url).includes('/v3/pay/transactions/native')) {
      return {
        ok: true,
        status: 200,
        json: async () => ({ code_url: 'weixin://wxpay/bizpayurl?pr=mock12345' }),
      };
    }
    return {
      ok: true,
      status: 200,
      json: async () => ({
        alipay_trade_precreate_response: { code: '10000', qr_code: 'https://qr.alipay.com/baxmock999' },
      }),
    };
  };

  const { server } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: edKp.privateKeyPem,
    adminToken: 'gw-admin',
    webhookSecret: 'gw-hmac',
    fetchImpl: mockFetch,
    gateways: {
      wechat: {
        mchId: '1600000001',
        appId: 'wx1234567890abcdef',
        serialNo: 'SERIAL001',
        apiV3Key,
        notifyUrl: 'https://fwpt.cn/cleardiff-api/api/v1/webhooks/wechat',
        privateKeyPem: wcMchRsa.privateKey.export({ type: 'pkcs8', format: 'pem' }),
        platformPublicKeyPem: wcPlatRsa.publicKey.export({ type: 'spki', format: 'pem' }),
      },
      alipay: {
        appId: '2026000000000001',
        notifyUrl: 'https://fwpt.cn/cleardiff-api/api/v1/webhooks/alipay',
        privateKeyPem: aliAppRsa.privateKey.export({ type: 'pkcs8', format: 'pem' }),
        alipayPublicKeyPem: aliPlatRsa.publicKey.export({ type: 'spki', format: 'pem' }),
      },
    },
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const baseUrl = `http://127.0.0.1:${server.address().port}`;

  try {
    const health = await (await fetch(`${baseUrl}/healthz`)).json();
    assert.equal(health.paymentGateways.wechat, 'wechat_v3');
    assert.equal(health.paymentGateways.alipay, 'alipay_rsa2');

    // 1. WeChat Pay v3 Native order creation -> returns official code_url
    const wcOrder = await (
      await fetch(`${baseUrl}/api/v1/orders/create`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          planId: 'pro_lifetime',
          payChannel: 'wechat',
          licenseeName: 'WeChat Real User',
        }),
      })
    ).json();
    assert.equal(wcOrder.payment.mode, 'official_api');
    assert.equal(wcOrder.payment.qrCodeUrl, 'weixin://wxpay/bizpayurl?pr=mock12345');

    // Encrypt & sign WeChat Pay v3 TRANSACTION.SUCCESS callback
    const encryptWc = (obj) => {
      const nonce = 'nonce1234567';
      const aad = 'transaction';
      const cipher = crypto.createCipheriv('aes-256-gcm', Buffer.from(apiV3Key, 'utf8'), Buffer.from(nonce, 'utf8'));
      cipher.setAAD(Buffer.from(aad, 'utf8'));
      const ct = Buffer.concat([cipher.update(JSON.stringify(obj), 'utf8'), cipher.final(), cipher.getAuthTag()]);
      return { algorithm: 'AEAD_AES_256_GCM', nonce, associated_data: aad, ciphertext: ct.toString('base64') };
    };
    const sendWcHook = async (eventType, plainObj) => {
      const raw = JSON.stringify({ event_type: eventType, resource: encryptWc(plainObj) });
      const ts = String(Math.floor(Date.now() / 1000));
      const nonce = 'hdrnonce999';
      const signer = crypto.createSign('RSA-SHA256');
      signer.update(`${ts}\n${nonce}\n${raw}\n`, 'utf8');
      signer.end();
      const sig = signer.sign(wcPlatRsa.privateKey, 'base64');
      return fetch(`${baseUrl}/api/v1/webhooks/wechat`, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'Wechatpay-Timestamp': ts,
          'Wechatpay-Nonce': nonce,
          'Wechatpay-Signature': sig,
        },
        body: raw,
      });
    };

    const wcPayRes = await sendWcHook('TRANSACTION.SUCCESS', {
      appid: 'wx1234567890abcdef',
      mchid: '1600000001',
      out_trade_no: wcOrder.order.orderId,
      transaction_id: '4200009999',
      trade_state: 'SUCCESS',
      amount: { total: 7900 },
    });
    assert.equal(wcPayRes.status, 200);

    const wcPoll = await (
      await fetch(`${baseUrl}/api/v1/orders/${wcOrder.order.orderId}`, {
        headers: { 'X-Order-Token': wcOrder.orderToken },
      })
    ).json();
    assert.equal(wcPoll.order.status, 'paid');
    assert.ok(wcPoll.order.licenseToken.startsWith('CLEARDIFF1.'));

    // Refund via WeChat webhook -> verify signed Ed25519 revocation attestation
    const wcRefRes = await sendWcHook('REFUND.SUCCESS', {
      mchid: '1600000001',
      out_trade_no: wcOrder.order.orderId,
      refund_status: 'SUCCESS',
    });
    assert.equal(wcRefRes.status, 200);

    const verRes = await (
      await fetch(`${baseUrl}/api/v1/license/verify`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: wcPoll.order.licenseToken }),
      })
    ).json();
    assert.equal(verRes.revoked, true);
    assert.equal(verRes.valid, false);
    const att = verifyRevocationAttestation(verRes.attestation, edPub);
    assert.equal(att.valid, true);
    assert.equal(att.payload.licenseId, wcPoll.order.licenseId);
    assert.equal(att.payload.revoked, true);

    // 2. Alipay RSA2 Precreate + Form Webhook
    const aliOrder = await (
      await fetch(`${baseUrl}/api/v1/orders/create`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          planId: 'pro_yearly',
          quantity: 1,
          payChannel: 'alipay',
          licenseeName: 'Alipay Real User',
        }),
      })
    ).json();
    assert.equal(aliOrder.payment.mode, 'official_api');
    assert.equal(aliOrder.payment.qrCodeUrl, 'https://qr.alipay.com/baxmock999');

    const aliParams = {
      app_id: '2026000000000001',
      out_trade_no: aliOrder.order.orderId,
      trade_no: '202612132200149999',
      trade_status: 'TRADE_SUCCESS',
      total_amount: '29.00',
      sign_type: 'RSA2',
    };
    const aliSign = signAlipayRsa2(
      Object.fromEntries(Object.entries(aliParams).filter(([k]) => k !== 'sign_type')),
      aliPlatRsa.privateKey.export({ type: 'pkcs8', format: 'pem' }),
    );
    const aliForm = new URLSearchParams({ ...aliParams, sign: aliSign }).toString();
    const aliHookRes = await fetch(`${baseUrl}/api/v1/webhooks/alipay`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body: aliForm,
    });
    assert.equal(aliHookRes.status, 200);
    assert.equal(await aliHookRes.text(), 'success');

    const aliPoll = await (
      await fetch(`${baseUrl}/api/v1/orders/${aliOrder.order.orderId}`, {
        headers: { 'X-Order-Token': aliOrder.orderToken },
      })
    ).json();
    assert.equal(aliPoll.order.status, 'paid');
    assert.ok(aliPoll.order.licenseToken.startsWith('CLEARDIFF1.'));
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

function makeTempDir() {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'cleardiff-lic-'));
}

test('server refuses to start when signing private key does not match client embedded public key', () => {
  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  try {
    assert.throws(
      () =>
        createLicenseServer({
          dataDir: dir,
          privateKeyPem: kp.privateKeyPem,
          enforceClientPublicKey: true,
        }),
      /does NOT match client embedded public key/,
    );
    // Matching expectedPublicKeyHex succeeds cleanly
    const { server } = createLicenseServer({
      dataDir: dir,
      privateKeyPem: kp.privateKeyPem,
      expectedPublicKeyHex: kp.publicKeyHex,
    });
    server.close();
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('per-IP rate limiting returns 429 with Retry-After on burst checkout & verify traffic', async () => {
  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  const { server } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    rateLimits: { windowMs: 60_000, ordersCreate: 2, licenseVerify: 2, orderPoll: 5, invoiceRequest: 2 },
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const { port } = server.address();
  const baseUrl = `http://127.0.0.1:${port}`;
  try {
    const body = JSON.stringify({ planId: 'pro_lifetime', payChannel: 'wechat', licenseeName: 'RL User' });
    const r1 = await fetch(`${baseUrl}/api/v1/orders/create`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body });
    const r2 = await fetch(`${baseUrl}/api/v1/orders/create`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body });
    const r3 = await fetch(`${baseUrl}/api/v1/orders/create`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body });
    assert.equal(r1.status, 201);
    assert.equal(r2.status, 201);
    assert.equal(r3.status, 429);
    assert.ok(Number(r3.headers.get('retry-after')) >= 1);

    const v1 = await fetch(`${baseUrl}/api/v1/license/verify`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ token: 'bad' }) });
    const v2 = await fetch(`${baseUrl}/api/v1/license/verify`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ token: 'bad' }) });
    const v3 = await fetch(`${baseUrl}/api/v1/license/verify`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ token: 'bad' }) });
    assert.equal(v1.status, 200);
    assert.equal(v2.status, 200);
    assert.equal(v3.status, 429);
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('active admin refund via WeChat/Alipay gateway revokes license, and invoice request -> issue workflow works', async () => {
  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  const rsa = crypto.generateKeyPairSync('rsa', { modulusLength: 2048 });
  const rsaPriv = rsa.privateKey.export({ type: 'pkcs8', format: 'pem' });
  const rsaPub = rsa.publicKey.export({ type: 'spki', format: 'pem' });

  const calledUrls = [];
  const mockFetch = async (url) => {
    calledUrls.push(String(url));
    if (String(url).includes('/v3/pay/transactions/native')) {
      return { ok: true, status: 200, json: async () => ({ code_url: 'weixin://wxpay/bizpayurl?pr=REF1' }) };
    }
    if (String(url).includes('/v3/refund/domestic/refunds')) {
      return { ok: true, status: 200, json: async () => ({ refund_id: '5030090001', status: 'SUCCESS' }) };
    }
    return { ok: false, status: 404, json: async () => ({}) };
  };

  const { server } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    adminToken: 'adm-refund-inv',
    fetchImpl: mockFetch,
    gateways: {
      wechat: {
        mchId: '1600000001',
        appId: 'wx123456',
        serialNo: 'SER01',
        apiV3Key: '0123456789abcdef0123456789abcdef',
        notifyUrl: 'https://fwpt.cn/cleardiff-api/api/v1/webhooks/wechat',
        privateKeyPem: rsaPriv,
        platformPublicKeyPem: rsaPub,
      },
    },
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const { port } = server.address();
  const baseUrl = `http://127.0.0.1:${port}`;
  try {
    // 1. Create & confirm paid order
    const created = await (
      await fetch(`${baseUrl}/api/v1/orders/create`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          planId: 'team_seat',
          quantity: 2,
          payChannel: 'wechat',
          licenseeName: '发票测试科技',
          contactEmail: 'finance@corp.cn',
        }),
      })
    ).json();
    const confirm = await (
      await fetch(`${baseUrl}/api/v1/orders/confirm`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Authorization: 'Bearer adm-refund-inv' },
        body: JSON.stringify({ orderId: created.order.orderId }),
      })
    ).json();
    assert.equal(confirm.ok, true);

    // 2. Customer requests enterprise electronic VAT invoice
    const invReq = await fetch(`${baseUrl}/api/v1/invoices/request`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Order-Token': created.orderToken },
      body: JSON.stringify({
        orderId: created.order.orderId,
        invoiceType: 'enterprise_normal',
        title: '发票测试科技有限公司',
        taxId: '91000000MA00000000',
        receiverEmail: 'finance@corp.cn',
      }),
    });
    assert.equal(invReq.status, 201);
    const invReqBody = await invReq.json();
    assert.equal(invReqBody.invoice.status, 'requested');

    // 3. Admin issues invoice
    const invIssue = await fetch(`${baseUrl}/api/v1/admin/invoices/issue`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: 'Bearer adm-refund-inv' },
      body: JSON.stringify({
        orderId: created.order.orderId,
        invoiceNo: '26152000000123456789',
        downloadUrl: 'https://fwpt.cn/invoices/26152000000123456789.pdf',
      }),
    });
    assert.equal(invIssue.status, 200);
    const invGet = await (
      await fetch(`${baseUrl}/api/v1/invoices/${created.order.orderId}`, {
        headers: { 'X-Order-Token': created.orderToken },
      })
    ).json();
    assert.equal(invGet.invoice.status, 'issued');
    assert.equal(invGet.invoice.invoiceNo, '26152000000123456789');

    // 4. Admin initiates active WeChat APIv3 refund -> auto revokes license
    const refundRes = await fetch(`${baseUrl}/api/v1/admin/orders/refund`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: 'Bearer adm-refund-inv' },
      body: JSON.stringify({ orderId: created.order.orderId, reason: '14日内退款' }),
    });
    assert.equal(refundRes.status, 200);
    const refundBody = await refundRes.json();
    assert.equal(refundBody.status, 'refunded');
    assert.equal(refundBody.refund.mode, 'wechat_v3');
    assert.equal(refundBody.refund.gatewayRefundId, '5030090001');
    assert.ok(calledUrls.some((u) => u.includes('/v3/refund/domestic/refunds')));

    const verifyAfter = await (
      await fetch(`${baseUrl}/api/v1/license/verify`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: confirm.licenseToken }),
      })
    ).json();
    assert.equal(verifyAfter.revoked, true);
    assert.equal(verifyAfter.valid, false);
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('admin licenses, invoices listing, and extended overview metrics require auth and return accurate counts', async () => {
  const ctx = await startTempServer();
  try {
    // Unauthorized calls fail with 401
    assert.equal((await fetch(`${ctx.baseUrl}/api/v1/admin/licenses`)).status, 401);
    assert.equal((await fetch(`${ctx.baseUrl}/api/v1/admin/invoices`)).status, 401);
    assert.equal((await fetch(`${ctx.baseUrl}/api/v1/admin/overview`)).status, 401);

    const authHeaders = { Authorization: `Bearer ${ctx.adminToken}`, 'Content-Type': 'application/json' };

    // Create 1 pending order + 1 paid order + 1 invoice request + 1 manual license
    const ordPending = await (
      await fetch(`${ctx.baseUrl}/api/v1/orders/create`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ planId: 'pro_yearly', payChannel: 'wechat', licenseeName: 'Pending User' }),
      })
    ).json();
    assert.equal(ordPending.order.status, 'pending');

    const ordPaid = await (
      await fetch(`${ctx.baseUrl}/api/v1/orders/create`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ planId: 'pro_lifetime', payChannel: 'alipay', licenseeName: 'Paid User', contactEmail: 'paid@fwpt.cn' }),
      })
    ).json();
    const conf = await (
      await fetch(`${ctx.baseUrl}/api/v1/orders/confirm`, {
        method: 'POST',
        headers: authHeaders,
        body: JSON.stringify({ orderId: ordPaid.order.orderId }),
      })
    ).json();
    assert.equal(conf.ok, true);

    const invReq = await fetch(`${ctx.baseUrl}/api/v1/invoices/request`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Order-Token': ordPaid.orderToken },
      body: JSON.stringify({
        orderId: ordPaid.order.orderId,
        invoiceType: 'enterprise_normal',
        title: 'FWPT 明镜测试公司',
        taxId: '91000000MA00000000',
        receiverEmail: 'paid@fwpt.cn',
      }),
    });
    assert.equal(invReq.status, 201);

    // Issue manual license then revoke it
    const manual = await (
      await fetch(`${ctx.baseUrl}/api/v1/license/issue`, {
        method: 'POST',
        headers: authHeaders,
        body: JSON.stringify({ edition: 'enterprise', licensee: 'Manual Org', email: 'org@fwpt.cn', seats: 20 }),
      })
    ).json();
    assert.equal(manual.ok, true);
    await fetch(`${ctx.baseUrl}/api/v1/license/revoke`, {
      method: 'POST',
      headers: authHeaders,
      body: JSON.stringify({ licenseId: manual.licenseId, reason: 'audit_test' }),
    });

    // Check /api/v1/admin/licenses (all / active / revoked) including full signed token & certificate
    const licAll = await (await fetch(`${ctx.baseUrl}/api/v1/admin/licenses`, { headers: authHeaders })).json();
    assert.equal(licAll.count, 2);
    const licActive = await (await fetch(`${ctx.baseUrl}/api/v1/admin/licenses?status=active`, { headers: authHeaders })).json();
    assert.equal(licActive.count, 1);
    assert.equal(licActive.licenses[0].email, 'paid@fwpt.cn');
    assert.ok(licActive.licenses[0].token.startsWith('CLEARDIFF1.'));
    assert.equal(licActive.licenses[0].certificate.format, 'cleardiff-license-v1');
    const licRevoked = await (await fetch(`${ctx.baseUrl}/api/v1/admin/licenses?status=revoked`, { headers: authHeaders })).json();
    assert.equal(licRevoked.count, 1);
    assert.equal(licRevoked.licenses[0].revokedReason, 'audit_test');

    // Check /api/v1/admin/refunds
    const rfds = await (await fetch(`${ctx.baseUrl}/api/v1/admin/refunds`, { headers: authHeaders })).json();
    assert.equal(rfds.ok, true);
    assert.equal(Array.isArray(rfds.refunds), true);

    // Check /api/v1/admin/invoices
    const invs = await (await fetch(`${ctx.baseUrl}/api/v1/admin/invoices`, { headers: authHeaders })).json();
    assert.equal(invs.count, 1);
    assert.equal(invs.invoices[0].title, 'FWPT 明镜测试公司');

    // Check /api/v1/admin/overview extended metrics
    const ov = await (await fetch(`${ctx.baseUrl}/api/v1/admin/overview`, { headers: authHeaders })).json();
    assert.equal(ov.ok, true);
    assert.equal(ov.totalOrders, 2);
    assert.equal(ov.paidOrders, 1);
    assert.equal(ov.pendingOrders, 1);
    assert.equal(ov.revenueYuan, 79);
    assert.equal(ov.activeLicenses, 1);
    assert.equal(ov.revokedLicenses, 1);
    assert.equal(ov.pendingInvoices, 1);
    assert.equal(ov.totalInvoices, 1);
  } finally {
    await ctx.close();
  }
});

test('FWPT Unified Suite Pass (FWP- / FWPT-) bridges activate, verify, and deactivate with Ed25519 signing', async () => {
  assert.equal(isFwptSuiteCode('FWP-ABCD-1234-EFGH-5678'), true);
  assert.equal(isFwptSuiteCode('FWPT-ABCD-1234-EFGH-5678'), true);
  assert.equal(isFwptSuiteCode('CD-ABCD-1234-EFGH-5678'), false);
  assert.ok(parseFwptExpiryMs('2028-12-31 23:59:59') > Date.now());
  assert.equal(parseFwptExpiryMs(''), 0);

  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  const pubObj = crypto.createPublicKey(kp.publicKeyPem);
  const inquiryCalls = [];
  let suiteRevoked = false;
  let inquiryDown = false;

  const mockFetch = async (url, init) => {
    const u = String(url);
    const body = init?.body ? JSON.parse(String(init.body)) : {};
    inquiryCalls.push({ url: u, body, headers: init?.headers || {} });
    if (inquiryDown) {
      throw new Error('connect ECONNREFUSED 172.17.0.1:8089');
    }
    if (u.endsWith('/api/v1/inquiry/license/activate')) {
      assert.equal(body.appKey, 'cleardiff');
      if (body.licenseCode === 'FWP-FULL-1111-2222-3333') {
        return {
          ok: true,
          status: 200,
          json: async () => ({
            code: '00000',
            message: '激活成功',
            data: {
              activated: true,
              licenseId: 'ULIC-FWP-LIFE01',
              appKey: 'cleardiff',
              edition: 'suite_all_lifetime',
              isSuitePass: true,
              customerName: '全家桶旗舰用户',
              maxDevices: 5,
              activeDevices: 1,
              expiresAt: null,
            },
          }),
        };
      }
      if (body.licenseCode === 'FWPT-YEAR-4444-5555-6666') {
        return {
          ok: true,
          status: 200,
          json: async () => ({
            code: '00000',
            message: '激活成功',
            data: {
              activated: true,
              licenseId: 'ULIC-FWPT-YEAR01',
              appKey: 'cleardiff',
              edition: 'suite_all_year',
              isSuitePass: true,
              customerName: '年付通票用户',
              maxDevices: 3,
              activeDevices: 2,
              expiresAt: '2029-12-31 23:59:59',
            },
          }),
        };
      }
      if (body.licenseCode === 'FWP-LIMIT-9999-8888-7777') {
        return {
          ok: false,
          status: 400,
          json: async () => ({
            code: 'A0400',
            message: '该全家桶通票在当前软件已达到最大绑定设备上限（5 台），请先解绑旧设备',
          }),
        };
      }
      if (body.licenseCode === 'FWP-LIFEONLY-1111-2222') {
        return {
          ok: false,
          status: 400,
          json: async () => ({
            code: 'A0400',
            message: '当前全家桶通票不含该软件，可联系客服补差价升级至「全能旗舰全家桶」',
          }),
        };
      }
      return {
        ok: false,
        status: 400,
        json: async () => ({ code: 'A0400', message: '秘钥不存在或不属于当前软件' }),
      };
    }

    if (u.endsWith('/api/v1/inquiry/license/verify')) {
      assert.equal(body.appKey, 'cleardiff');
      if (suiteRevoked) {
        return {
          ok: true,
          status: 200,
          json: async () => ({
            code: '00000',
            message: 'ok',
            data: {
              valid: false,
              revoked: true,
              reason: 'suite_refund_revoked',
              licenseId: body.licenseId || 'ULIC-FWP-LIFE01',
            },
          }),
        };
      }
      return {
        ok: true,
        status: 200,
        json: async () => ({
          code: '00000',
          message: 'ok',
          data: {
            valid: true,
            revoked: false,
            expired: false,
            deviceBound: Boolean(body.deviceId),
            licenseId: body.licenseId || 'ULIC-FWP-LIFE01',
            maxDevices: 5,
            activeDevices: 1,
          },
        }),
      };
    }

    if (u.endsWith('/api/v1/inquiry/license/deactivate')) {
      assert.equal(body.appKey, 'cleardiff');
      return {
        ok: true,
        status: 200,
        json: async () => ({
          code: '00000',
          message: '解绑成功',
          data: {
            removed: true,
            licenseId: body.licenseId || 'ULIC-FWP-LIFE01',
            activeDevices: 0,
          },
        }),
      };
    }

    return { ok: false, status: 404, json: async () => ({}) };
  };

  const { server } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    fwptInquiryUrl: 'http://127.0.0.1:18089',
    fetchImpl: mockFetch,
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const baseUrl = `http://127.0.0.1:${server.address().port}`;

  try {
    // 1. Activate lifetime FWP- Suite Pass
    const actRes = await fetch(`${baseUrl}/api/v1/license/activate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        code: 'fwp-full-1111-2222-3333',
        machineId: 'cd-dev-0001',
        deviceName: 'Dev-Workstation',
        platform: 'windows',
        appVersion: '1.5.1',
      }),
    });
    assert.equal(actRes.status, 200);
    const act = await actRes.json();
    assert.equal(act.ok, true);
    assert.equal(act.isSuitePass, true);
    assert.equal(act.licenseId, 'ULIC-FWP-LIFE01');
    assert.equal(act.licenseCode, 'FWP-FULL-1111-2222-3333');
    assert.ok(act.token.startsWith('CLEARDIFF1.'));
    assert.equal(act.certificate.format, 'cleardiff-license-v1');

    // Verify forwarded payload to FWPT Inquiry included appVersion & appKey
    assert.equal(inquiryCalls[0].body.appKey, 'cleardiff');
    assert.equal(inquiryCalls[0].body.appVersion, '1.5.1');
    assert.equal(inquiryCalls[0].body.deviceId, 'cd-dev-0001');

    // Cryptographically verify minted Ed25519 CLEARDIFF1 token
    const verified = verifyLicenseToken(act.token, pubObj);
    assert.equal(verified.valid, true);
    assert.equal(verified.payload.productId, FWPT_SUITE_PRODUCT_ID);
    assert.ok(verified.payload.productId.startsWith('cn.fwpt.cleardiff'));
    assert.equal(verified.payload.edition, 'proLifetime');
    assert.equal(verified.payload.expiresAt, 0);
    assert.equal(verified.payload.seats, 5);
    assert.equal(verified.payload.licensee, '全家桶旗舰用户');
    assert.ok(verified.payload.features.includes('fwpt-suite'));

    // 2. Activate yearly FWPT- Suite Pass
    const yrRes = await fetch(`${baseUrl}/api/v1/license/activate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        code: 'FWPT-YEAR-4444-5555-6666',
        machineId: 'cd-dev-0002',
        deviceName: 'MacBook',
        platform: 'macos',
        appVersion: '1.5.1',
      }),
    });
    assert.equal(yrRes.status, 200);
    const yr = await yrRes.json();
    const yrVerified = verifyLicenseToken(yr.token, pubObj);
    assert.equal(yrVerified.valid, true);
    assert.equal(yrVerified.payload.edition, 'proYearly');
    assert.ok(yrVerified.payload.expiresAt > Date.now());
    assert.equal(yrVerified.payload.seats, 3);

    // 3. Error mapping: 409 device limit, 403 app not included, 404 unknown
    const limRes = await fetch(`${baseUrl}/api/v1/license/activate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: 'FWP-LIMIT-9999-8888-7777', machineId: 'cd-dev-0003' }),
    });
    assert.equal(limRes.status, 409);
    assert.equal((await limRes.json()).errorCode, 'DEVICE_LIMIT_REACHED');

    const exclRes = await fetch(`${baseUrl}/api/v1/license/activate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: 'FWP-LIFEONLY-1111-2222', machineId: 'cd-dev-0003' }),
    });
    assert.equal(exclRes.status, 403);
    assert.equal((await exclRes.json()).errorCode, 'SUITE_APP_NOT_INCLUDED');

    const missRes = await fetch(`${baseUrl}/api/v1/license/activate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: 'FWP-NOPE-0000-0000-0000', machineId: 'cd-dev-0003' }),
    });
    assert.equal(missRes.status, 404);

    // 4. Online verify for active suite token -> valid + signed non-revoked attestation
    const vActive = await (
      await fetch(`${baseUrl}/api/v1/license/verify`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: act.token }),
      })
    ).json();
    assert.equal(vActive.ok, true);
    assert.equal(vActive.isSuitePass, true);
    assert.equal(vActive.valid, true);
    assert.equal(vActive.revoked, false);
    const attOk = verifyRevocationAttestation(vActive.attestation, pubObj);
    assert.equal(attOk.valid, true);
    assert.equal(attOk.payload.revoked, false);

    // 5. Online verify when revoked -> revoked=true + signed revocation attestation
    suiteRevoked = true;
    const vRev = await (
      await fetch(`${baseUrl}/api/v1/license/verify`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: act.token }),
      })
    ).json();
    assert.equal(vRev.valid, false);
    assert.equal(vRev.revoked, true);
    assert.equal(vRev.revokedReason, 'suite_refund_revoked');
    const attRev = verifyRevocationAttestation(vRev.attestation, pubObj);
    assert.equal(attRev.valid, true);
    assert.equal(attRev.payload.revoked, true);
    suiteRevoked = false;

    // 6. Deactivate via FWP- code, ULIC-FWP- licenseId, and signed CLEARDIFF1 token
    const d1 = await (
      await fetch(`${baseUrl}/api/v1/license/deactivate`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ code: 'FWP-FULL-1111-2222-3333', machineId: 'cd-dev-0001' }),
      })
    ).json();
    assert.equal(d1.ok, true);
    assert.equal(d1.isSuitePass, true);
    assert.equal(d1.deactivated, true);
    assert.equal(d1.removed, true);

    const d2 = await (
      await fetch(`${baseUrl}/api/v1/license/deactivate`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ licenseId: 'ULIC-FWP-LIFE01', machineId: 'cd-dev-0001' }),
      })
    ).json();
    assert.equal(d2.ok, true);
    assert.equal(d2.isSuitePass, true);

    const d3 = await (
      await fetch(`${baseUrl}/api/v1/license/deactivate`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: act.token, machineId: 'cd-dev-0001' }),
      })
    ).json();
    assert.equal(d3.ok, true);
    assert.equal(d3.isSuitePass, true);

    // 7. Network outage handling: activate -> 503, verify -> graceful offline fallback
    inquiryDown = true;
    const downAct = await fetch(`${baseUrl}/api/v1/license/activate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: 'FWP-FULL-1111-2222-3333', machineId: 'cd-dev-0001' }),
    });
    assert.equal(downAct.status, 503);
    assert.equal((await downAct.json()).errorCode, 'SUITE_SERVICE_UNAVAILABLE');

    const downVer = await (
      await fetch(`${baseUrl}/api/v1/license/verify`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: act.token }),
      })
    ).json();
    assert.equal(downVer.ok, true);
    assert.equal(downVer.networkFallback, true);
    assert.equal(downVer.valid, true);
    assert.equal(downVer.revoked, false);
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('ClearDiff admin order update and delete endpoints work safely', async () => {
  const ctx = await startTempServer();
  const authHeaders = { 'Content-Type': 'application/json', Authorization: `Bearer ${ctx.adminToken}` };
  try {
    const created = await (
      await fetch(`${ctx.baseUrl}/api/v1/orders/create`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ planId: 'pro_lifetime', payChannel: 'wechat', licenseeName: 'Old Name', contactEmail: 'old@fwpt.cn' }),
      })
    ).json();
    const orderId = created.order.orderId;

    const upd = await (
      await fetch(`${ctx.baseUrl}/api/v1/admin/orders/update`, {
        method: 'POST',
        headers: authHeaders,
        body: JSON.stringify({
          orderId,
          planName: 'ClearDiff 个人买断特惠',
          amountYuan: 59,
          payChannel: 'alipay',
          licenseeName: 'New Name',
          contactEmail: 'new@fwpt.cn',
          adminNote: '修改备注',
        }),
      })
    ).json();
    assert.equal(upd.ok, true);
    assert.equal(upd.order.amountFen, 5900);
    assert.equal(upd.order.licenseeName, 'New Name');
    assert.equal(upd.order.adminNote, '修改备注');

    const del = await (
      await fetch(`${ctx.baseUrl}/api/v1/admin/orders/delete`, {
        method: 'POST',
        headers: authHeaders,
        body: JSON.stringify({ orderId }),
      })
    ).json();
    assert.equal(del.ok, true);
    assert.equal(del.deleted, true);
  } finally {
    await ctx.close();
  }
});

test('security headers and admin auth brute-force rate limiting work cleanly', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cleardiff-lic-sec-'));
  const kp = generateEd25519Keypair();
  const adminToken = 'test-admin-secret-sec';
  const { server } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    adminToken,
    webhookSecret: 'test-webhook-secret-sec',
    rateLimits: { windowMs: 60_000, adminAuthFail: 3 },
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  const baseUrl = `http://127.0.0.1:${port}`;
  try {
    const h = await fetch(`${baseUrl}/healthz`);
    assert.equal(h.headers.get('x-content-type-options'), 'nosniff');
    assert.equal(h.headers.get('x-frame-options'), 'DENY');
    assert.equal(h.headers.get('referrer-policy'), 'no-referrer');
    assert.ok((h.headers.get('content-security-policy') || '').includes("default-src 'none'"));

    for (let i = 0; i < 3; i += 1) {
      const bad = await fetch(`${baseUrl}/api/v1/admin/overview`, {
        headers: { Authorization: 'Bearer wrong-token' },
      });
      assert.equal(bad.status, 401);
    }
    const blocked = await fetch(`${baseUrl}/api/v1/admin/overview`, {
      headers: { Authorization: 'Bearer wrong-token' },
    });
    assert.equal(blocked.status, 429);
    assert.ok(Number(blocked.headers.get('retry-after')) >= 1);

    // Locked-out IP stays blocked even when guessing a valid token
    const lockedSameIp = await fetch(`${baseUrl}/api/v1/admin/overview`, {
      headers: { Authorization: `Bearer ${adminToken}` },
    });
    assert.equal(lockedSameIp.status, 429);

    // Legitimate admin from another IP (forwarded by trusted local proxy) still succeeds
    const okResp = await fetch(`${baseUrl}/api/v1/admin/overview`, {
      headers: {
        Authorization: `Bearer ${adminToken}`,
        'X-Forwarded-For': '198.51.100.25',
      },
    });
    assert.equal(okResp.status, 200);
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('Pass 2 security hardening: proto-pollution, XFF right-to-left, licenseId theft/PII, state machine, expired suite pass, NaN validation', async () => {
  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  const adminToken = 'pass2-admin-secret';
  const webhookSecret = 'pass2-webhook-secret';
  const { server } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    adminToken,
    webhookSecret,
    rateLimits: { windowMs: 60_000, ordersCreate: 2, licenseVerify: 30, orderPoll: 30, invoiceRequest: 10 },
    fwptInquiryFetcher: async (apiPath) => {
      if (apiPath === '/api/v1/inquiry/license/activate') {
        return {
          ok: true,
          statusCode: 200,
          data: {
            activated: true,
            licenseId: 'ULIC-FWP-EXP01',
            customerName: 'Expired Suite User',
            maxDevices: 3,
            activeDevices: 1,
            expiresAt: '2020-01-01 00:00:00',
          },
        };
      }
      return { ok: false, statusCode: 404, data: null };
    },
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  const authHeaders = { 'Content-Type': 'application/json', Authorization: `Bearer ${adminToken}` };

  try {
    // 1. Prototype-key lookup returns 404 (not 403/500 via Object.prototype.toString)
    const protoPoll = await fetch(`${baseUrl}/api/v1/orders/toString`);
    assert.equal(protoPoll.status, 404);
    const protoConfirm = await fetch(`${baseUrl}/api/v1/orders/confirm`, {
      method: 'POST',
      headers: authHeaders,
      body: JSON.stringify({ orderId: '__proto__' }),
    });
    assert.equal(protoConfirm.status, 404);

    // 2. NaN quantity & non-object JSON rejected with 400
    const nanQty = await fetch(`${baseUrl}/api/v1/orders/create`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Forwarded-For': '203.0.113.10' },
      body: JSON.stringify({ planId: 'team_seat', quantity: 'NaN', payChannel: 'wechat', licenseeName: 'BadQty' }),
    });
    assert.equal(nanQty.status, 400);
    const badJson = await fetch(`${baseUrl}/api/v1/orders/create`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Forwarded-For': '203.0.113.11' },
      body: 'null',
    });
    assert.equal(badJson.status, 400);

    // 3. X-Forwarded-For spoofing on left cannot bypass rate limit when rightmost real IP is identical
    const mkOrd = (xff) =>
      fetch(`${baseUrl}/api/v1/orders/create`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Forwarded-For': xff },
        body: JSON.stringify({ planId: 'pro_lifetime', payChannel: 'wechat', licenseeName: 'XFF User' }),
      });
    assert.equal((await mkOrd('198.51.100.1, 203.0.113.99')).status, 201);
    assert.equal((await mkOrd('198.51.100.2, 203.0.113.99')).status, 201);
    assert.equal((await mkOrd('198.51.100.3, 203.0.113.99')).status, 429);

    // 4. Issue license -> bare public licenseId CANNOT activate or deactivate, and activate hides other users' devices/IPs
    const issued = await (
      await fetch(`${baseUrl}/api/v1/license/issue`, {
        method: 'POST',
        headers: authHeaders,
        body: JSON.stringify({ edition: 'team', licensee: 'Sec Team', seats: 5 }),
      })
    ).json();
    assert.equal(issued.ok, true);

    const stealAct = await fetch(`${baseUrl}/api/v1/license/activate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: issued.licenseId, machineId: 'attacker-dev-01' }),
    });
    assert.equal(stealAct.status, 404);

    // Valid activation with secret licenseCode succeeds on 2 devices, and device 2 does not see device 1 or any lastIp
    const act1 = await (
      await fetch(`${baseUrl}/api/v1/license/activate`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Forwarded-For': '203.0.113.50' },
        body: JSON.stringify({ code: issued.licenseCode, machineId: 'dev-alice-01', deviceName: 'Alice PC' }),
      })
    ).json();
    assert.equal(act1.ok, true);
    assert.equal(act1.devices.length, 1);
    assert.equal(act1.devices[0].lastIp, undefined);

    const act2 = await (
      await fetch(`${baseUrl}/api/v1/license/activate`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Forwarded-For': '203.0.113.51' },
        body: JSON.stringify({ code: issued.licenseCode, machineId: 'dev-bob-02', deviceName: 'Bob Mac' }),
      })
    ).json();
    assert.equal(act2.ok, true);
    assert.equal(act2.activeDevices, 2);
    assert.equal(act2.devices.length, 1);
    assert.equal(act2.devices[0].machineId, 'dev-bob-02');
    assert.equal(act2.devices[0].lastIp, undefined);

    // Bare public licenseId cannot deactivate a local license
    const stealDeact = await fetch(`${baseUrl}/api/v1/license/deactivate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ licenseId: issued.licenseId, machineId: 'dev-alice-01' }),
    });
    assert.equal(stealDeact.status, 404);

    // 5. Expired FWPT Suite Pass returns 403 LICENSE_EXPIRED (never upgrades to proLifetime)
    const expSuite = await fetch(`${baseUrl}/api/v1/license/activate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: 'FWP-EXPIRED-1111-2222', machineId: 'dev-suite-01' }),
    });
    assert.equal(expSuite.status, 403);
    assert.equal((await expSuite.json()).errorCode, 'LICENSE_EXPIRED');

    // 6. Paid webhook cannot resurrect refunded order; invoice downloadUrl rejects javascript:
    const ordRes = await (
      await fetch(`${baseUrl}/api/v1/orders/create`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Forwarded-For': '203.0.113.70' },
        body: JSON.stringify({ planId: 'pro_lifetime', payChannel: 'wechat', licenseeName: 'State User', contactEmail: 'st@fwpt.cn' }),
      })
    ).json();
    await fetch(`${baseUrl}/api/v1/orders/confirm`, {
      method: 'POST',
      headers: authHeaders,
      body: JSON.stringify({ orderId: ordRes.order.orderId }),
    });
    await fetch(`${baseUrl}/api/v1/invoices/request`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Order-Token': ordRes.orderToken },
      body: JSON.stringify({ orderId: ordRes.order.orderId, invoiceType: 'personal', title: 'State User', receiverEmail: 'st@fwpt.cn' }),
    });
    const badInvUrl = await fetch(`${baseUrl}/api/v1/admin/invoices/issue`, {
      method: 'POST',
      headers: authHeaders,
      body: JSON.stringify({ orderId: ordRes.order.orderId, invoiceNo: 'INV001', downloadUrl: 'javascript:alert(1)' }),
    });
    assert.equal(badInvUrl.status, 400);

    await fetch(`${baseUrl}/api/v1/admin/orders/refund`, {
      method: 'POST',
      headers: authHeaders,
      body: JSON.stringify({ orderId: ordRes.order.orderId, reason: 'test' }),
    });
    const paidBody = JSON.stringify({ event: 'paid', orderId: ordRes.order.orderId, amountFen: 7900 });
    const paidSig = crypto.createHmac('sha256', webhookSecret).update(paidBody).digest('hex');
    const resurrect = await fetch(`${baseUrl}/api/v1/webhooks/payment`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-ClearDiff-Signature': paidSig },
      body: paidBody,
    });
    assert.equal(resurrect.status, 409);
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('floating seat pool: checkout, 409 exhaustion with redacted summary, heartbeat renewal, authenticated release, expiry GC, and admin revoke-device', async () => {
  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  const pubObj = crypto.createPublicKey(kp.publicKeyPem);
  const adminToken = 'seat-admin-secret';
  const { server } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    adminToken,
    floatingLeaseMs: 250,
    disableRateLimit: true,
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  const adminHeaders = { 'Content-Type': 'application/json', Authorization: `Bearer ${adminToken}` };

  try {
    // Issue a 2-seat team license
    const issued = await (
      await fetch(`${baseUrl}/api/v1/license/issue`, {
        method: 'POST',
        headers: adminHeaders,
        body: JSON.stringify({ edition: 'team', licensee: 'Floating Pool Corp', seats: 2 }),
      })
    ).json();
    assert.equal(issued.ok, true);

    // 1. Device A checks out a floating seat via licenseToken
    const coA = await (
      await fetch(`${baseUrl}/api/v1/seats/checkout`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          licenseToken: issued.token,
          deviceId: 'workstation-alice-001',
          deviceName: 'Alice Desktop',
          appVersion: '1.6.3',
          mode: 'floating',
        }),
      })
    ).json();
    assert.equal(coA.ok, true);
    assert.ok(coA.leaseId.startsWith('CD-LEASE-'));
    assert.ok(coA.leaseToken.startsWith(`${SEAT_LEASE_PREFIX}.`));
    assert.equal(coA.seatsTotal, 2);
    assert.equal(coA.seatsUsed, 1);
    assert.ok(coA.expiresAt > Date.now());
    assert.ok(coA.heartbeatIntervalSec >= 1);
    assert.match(coA.signatureHex, /^[0-9a-f]{128}$/);

    // Verify signed seat lease token offline with Ed25519 public key
    const leaseVerified = verifySeatLeaseToken(coA.leaseToken, pubObj);
    assert.equal(leaseVerified.valid, true);
    assert.equal(leaseVerified.payload.licenseId, issued.licenseId);
    assert.equal(leaseVerified.payload.deviceId, 'workstation-alice-001');

    // 2. Device B checks out seat 2 via activationCode in fixed mode
    const coB = await (
      await fetch(`${baseUrl}/api/v1/seats/checkout`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          activationCode: issued.licenseCode,
          deviceId: 'workstation-bob-002',
          deviceName: 'Bob MacBook',
          appVersion: '1.6.3',
          mode: 'fixed',
        }),
      })
    ).json();
    assert.equal(coB.ok, true);
    assert.equal(coB.seatsUsed, 2);
    assert.equal(coB.expiresAt, 0);
    assert.equal(coB.heartbeatIntervalSec, 0);

    // 3. Device C is rejected with HTTP 409 SEATS_EXHAUSTED + redacted activeDevices (no raw deviceId / leaseToken)
    const coCRes = await fetch(`${baseUrl}/api/v1/seats/checkout`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        licenseToken: issued.token,
        deviceId: 'workstation-charlie-003',
        deviceName: 'Charlie Linux',
        appVersion: '1.6.3',
        mode: 'floating',
      }),
    });
    assert.equal(coCRes.status, 409);
    const coC = await coCRes.json();
    assert.equal(coC.error, 'SEATS_EXHAUSTED');
    assert.equal(coC.seatsTotal, 2);
    assert.equal(coC.seatsUsed, 2);
    assert.equal(coC.activeDevices.length, 2);
    for (const dev of coC.activeDevices) {
      assert.equal(dev.deviceId, undefined);
      assert.equal(dev.leaseToken, undefined);
      assert.ok(dev.deviceIdRedacted.includes('***'));
    }

    // 4. Heartbeat extends Device A's sliding expiry
    await new Promise((r) => setTimeout(r, 80));
    const hbA = await (
      await fetch(`${baseUrl}/api/v1/seats/heartbeat`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ leaseToken: coA.leaseToken, deviceId: 'workstation-alice-001' }),
      })
    ).json();
    assert.equal(hbA.ok, true);
    assert.ok(hbA.expiresAt > coA.expiresAt);
    assert.equal(hbA.seatsTotal, 2);
    assert.equal(hbA.seatsUsed, 2);

    // 5. Status endpoint: license token gets redacted summary, admin gets full deviceIds
    const unauthStatus = await fetch(`${baseUrl}/api/v1/seats/status?licenseId=${issued.licenseId}`);
    assert.equal(unauthStatus.status, 401);

    const userStatus = await (
      await fetch(`${baseUrl}/api/v1/seats/status`, {
        headers: { 'X-License-Token': issued.token, 'X-Device-Id': 'workstation-alice-001' },
      })
    ).json();
    assert.equal(userStatus.ok, true);
    assert.equal(userStatus.seatsTotal, 2);
    assert.equal(userStatus.seatsUsed, 2);
    assert.equal(userStatus.seatsAvailable, 0);
    assert.equal(userStatus.activeDevices.every((d) => d.deviceId === undefined), true);
    assert.equal(userStatus.activeDevices.some((d) => d.isSelf === true), true);

    const adminStatus = await (
      await fetch(`${baseUrl}/api/v1/seats/status?licenseId=${issued.licenseId}`, {
        headers: { Authorization: `Bearer ${adminToken}` },
      })
    ).json();
    assert.equal(adminStatus.ok, true);
    assert.equal(adminStatus.activeDevices.some((d) => d.deviceId === 'workstation-bob-002'), true);

    // 6. Unauthorized stranger cannot release Device A's seat (neither without auth nor with Device B's leaseToken)
    const badRel1 = await fetch(`${baseUrl}/api/v1/seats/release`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ licenseId: issued.licenseId, deviceId: 'workstation-alice-001' }),
    });
    assert.equal(badRel1.status, 401);

    const badRel2 = await fetch(`${baseUrl}/api/v1/seats/release`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        licenseId: issued.licenseId,
        deviceId: 'workstation-alice-001',
        leaseToken: coB.leaseToken,
      }),
    });
    assert.equal(badRel2.status, 403);

    // 7. Waiting past Device A's floating TTL automatically garbage-collects Device A while keeping fixed Device B!
    await new Promise((r) => setTimeout(r, 290));
    const coCAfterGc = await (
      await fetch(`${baseUrl}/api/v1/seats/checkout`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          licenseToken: issued.token,
          deviceId: 'workstation-charlie-003',
          deviceName: 'Charlie Linux',
          appVersion: '1.6.3',
          mode: 'floating',
        }),
      })
    ).json();
    assert.equal(coCAfterGc.ok, true);
    assert.equal(coCAfterGc.seatsUsed, 2);

    // Expired Device A heartbeat fails with 404 LEASE_NOT_FOUND
    const staleHbA = await fetch(`${baseUrl}/api/v1/seats/heartbeat`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ leaseToken: hbA.leaseToken }),
    });
    assert.equal(staleHbA.status, 404);

    // 8. Device C releases its own seat with its leaseToken
    const relC = await (
      await fetch(`${baseUrl}/api/v1/seats/release`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          licenseId: issued.licenseId,
          deviceId: 'workstation-charlie-003',
          leaseToken: coCAfterGc.leaseToken,
        }),
      })
    ).json();
    assert.equal(relC.ok, true);
    assert.equal(relC.released, true);
    assert.equal(relC.seatsUsed, 1);

    // 9. Admin force-revokes fixed Device B from seat pool
    const kickB = await (
      await fetch(`${baseUrl}/api/v1/admin/seats/revoke-device`, {
        method: 'POST',
        headers: adminHeaders,
        body: JSON.stringify({ licenseId: issued.licenseId, deviceId: 'workstation-bob-002' }),
      })
    ).json();
    assert.equal(kickB.ok, true);
    assert.equal(kickB.revoked, true);
    assert.equal(kickB.seatsUsed, 0);
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('Ed25519 signed CRL endpoint generates verifiable monotonic revocation lists and clears seat pools on revoke', async () => {
  const ctx = await startTempServer();
  const adminHeaders = { 'Content-Type': 'application/json', Authorization: `Bearer ${ctx.adminToken}` };
  try {
    // 1. Initial empty CRL verifies cleanly
    const health = await (await fetch(`${ctx.baseUrl}/healthz`)).json();
    const crl1 = await (await fetch(`${ctx.baseUrl}/api/v1/license/crl`)).json();
    assert.equal(crl1.ok, true);
    assert.equal(crl1.version, 1);
    assert.deepEqual(crl1.revokedLicenseIds, []);
    assert.match(crl1.signatureHex, /^[0-9a-f]{128}$/);

    const ver1Obj = verifySignedCrl(crl1, ctx.pubObj);
    assert.equal(ver1Obj.valid, true);
    const ver1Hex = verifySignedCrl(JSON.stringify(crl1), health.publicKeyHex);
    assert.equal(ver1Hex.valid, true);

    // 2. Issue two licenses, check out a floating seat on lic1, then revoke both
    const lic1 = await (
      await fetch(`${ctx.baseUrl}/api/v1/license/issue`, {
        method: 'POST',
        headers: adminHeaders,
        body: JSON.stringify({ licenseId: 'CD-LIC-ZZZ01', edition: 'team', licensee: 'Org Z', seats: 3 }),
      })
    ).json();
    const lic2 = await (
      await fetch(`${ctx.baseUrl}/api/v1/license/issue`, {
        method: 'POST',
        headers: adminHeaders,
        body: JSON.stringify({ licenseId: 'CD-LIC-AAA02', edition: 'proLifetime', licensee: 'User A', seats: 1 }),
      })
    ).json();

    const co = await (
      await fetch(`${ctx.baseUrl}/api/v1/seats/checkout`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ licenseToken: lic1.token, deviceId: 'dev-crl-test-1', mode: 'floating' }),
      })
    ).json();
    assert.equal(co.ok, true);

    await fetch(`${ctx.baseUrl}/api/v1/license/revoke`, {
      method: 'POST',
      headers: adminHeaders,
      body: JSON.stringify({ licenseId: lic1.licenseId, reason: 'chargeback' }),
    });
    await fetch(`${ctx.baseUrl}/api/v1/license/revoke`, {
      method: 'POST',
      headers: adminHeaders,
      body: JSON.stringify({ licenseId: lic2.licenseId, reason: 'refund' }),
    });

    // Heartbeat on revoked license fails with 403 LICENSE_REVOKED
    const hbRevoked = await fetch(`${ctx.baseUrl}/api/v1/seats/heartbeat`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ leaseToken: co.leaseToken }),
    });
    assert.equal(hbRevoked.status, 403);
    assert.equal((await hbRevoked.json()).error, 'LICENSE_REVOKED');

    // 3. Updated CRL has version > 1, sorted IDs, and valid Ed25519 signature matching canonical format
    const crl2 = await (await fetch(`${ctx.baseUrl}/api/v1/license/crl`)).json();
    assert.equal(crl2.version, 3);
    assert.deepEqual(crl2.revokedLicenseIds, ['CD-LIC-AAA02', 'CD-LIC-ZZZ01']);
    assert.equal(verifySignedCrl(crl2, health.publicKeyHex).valid, true);

    // Cross-verify exact canonical input byte-for-byte with Rust client expectation
    const canonical = `${CRL_PREFIX}\n${crl2.version}\n${crl2.generatedAt}\n${crl2.revokedLicenseIds.join('\n')}`;
    const rawOk = crypto.verify(
      null,
      Buffer.from(canonical, 'utf8'),
      ctx.pubObj,
      Buffer.from(crl2.signatureHex, 'hex'),
    );
    assert.equal(rawOk, true);

    // 4. Tampering CRL payload fails signature verification
    const tampered = { ...crl2, revokedLicenseIds: ['CD-LIC-AAA02'] };
    assert.equal(verifySignedCrl(tampered, ctx.pubObj).valid, false);
    const tamperedVer = { ...crl2, version: 99 };
    assert.equal(verifySignedCrl(tamperedVer, ctx.pubObj).valid, false);

    // Direct helper smoke check
    const kp2 = generateEd25519Keypair();
    const directCrl = buildSignedCrl(['B', 'A', 'A'], 5, crypto.createPrivateKey(kp2.privateKeyPem), 1_800_000_000_000);
    assert.deepEqual(directCrl.revokedLicenseIds, ['A', 'B']);
    assert.equal(verifySignedCrl(directCrl, kp2.publicKeyHex).valid, true);
  } finally {
    await ctx.close();
  }
});

test('e-invoice adapter: SSRF validation, manual fallback when unconfigured, external HTTP dispatch, and HMAC webhook issuance', async () => {
  // 1. Unit checks for SSRF protection and config loader
  assert.equal(isEInvoiceConfigured(loadEInvoiceConfig({}, {})), false);
  assert.equal(validateEInvoiceEndpointUrl('https://einvoice.provider.example/v1/issue').ok, true);
  assert.equal(validateEInvoiceEndpointUrl('http://127.0.0.1:8080/issue').ok, false);
  assert.equal(validateEInvoiceEndpointUrl('https://169.254.169.254/latest/meta-data').ok, false);
  assert.equal(validateEInvoiceEndpointUrl('https://10.0.0.5/issue').ok, false);
  assert.equal(validateEInvoiceEndpointUrl('https://localhost/issue').ok, false);
  assert.equal(validateEInvoiceEndpointUrl('https://[::1]/issue').ok, false);
  assert.equal(validateEInvoiceEndpointUrl('https://user:pass@einvoice.provider.example/issue').ok, false);
  assert.equal(validateEInvoiceEndpointUrl('http://einvoice.provider.example/issue').ok, false);

  // DNS rebinding to private IP is blocked cleanly without throwing
  const rebindRes = await dispatchEInvoiceIssuance(
    {
      invoiceRequestId: 'CDINV-TEST1',
      orderId: 'CDORD-TEST1',
      invoiceType: 'enterprise_normal',
      title: '测试企业',
      taxId: '91000000MA00000001',
      receiverEmail: 'fin@example.com',
      amountFen: 19900,
    },
    { orderId: 'CDORD-TEST1', amountFen: 19900, planName: 'Team', quantity: 1 },
    {
      apiUrl: 'https://rebind.evil.example/v1/issue',
      apiKey: 'key-1',
      hmacSecret: 'sec-1',
      sellerTaxId: '91310000MA12345678',
      timeoutMs: 2000,
    },
    {
      resolveDns: true,
      dnsLookup: async () => [{ address: '169.254.169.254', family: 4 }],
      fetchImpl: async () => {
        throw new Error('fetch should not be called when DNS resolves to private IP');
      },
    },
  );
  assert.equal(rebindRes.mode, 'pending_manual');
  assert.equal(rebindRes.dispatched, false);
  assert.match(rebindRes.error || '', /SSRF blocked/);

  // 2. Manual fallback when unconfigured on live server
  const ctxManual = await startTempServer();
  try {
    const h = await (await fetch(`${ctxManual.baseUrl}/healthz`)).json();
    assert.equal(h.einvoice, 'pending_manual');
    const ord = await (
      await fetch(`${ctxManual.baseUrl}/api/v1/orders/create`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ planId: 'pro_lifetime', payChannel: 'alipay', licenseeName: 'Manual Inv', contactEmail: 'm@example.com' }),
      })
    ).json();
    await fetch(`${ctxManual.baseUrl}/api/v1/orders/confirm`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${ctxManual.adminToken}` },
      body: JSON.stringify({ orderId: ord.order.orderId }),
    });
    const reqManual = await (
      await fetch(`${ctxManual.baseUrl}/api/v1/invoices/request`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Order-Token': ord.orderToken },
        body: JSON.stringify({ orderId: ord.order.orderId, invoiceType: 'personal', title: 'Manual Inv', receiverEmail: 'm@example.com' }),
      })
    ).json();
    assert.equal(reqManual.ok, true);
    assert.equal(reqManual.invoice.status, 'requested');
    assert.equal(reqManual.invoice.providerMode, 'pending_manual');
    assert.equal(reqManual.einvoice.mode, 'pending_manual');
  } finally {
    await ctxManual.close();
  }

  // 3. Configured external e-invoice provider (mocked HTTP) + HMAC webhook callback
  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  const adminToken = 'einv-admin';
  const einvoiceHmacSecret = 'einv-hmac-secret-xyz';
  const outboundCalls = [];
  let providerMode = 'async';

  const mockFetch = async (url, init) => {
    const rawBody = String(init?.body || '');
    outboundCalls.push({ url: String(url), headers: init?.headers || {}, rawBody });
    if (providerMode === 'error') {
      return { ok: false, status: 502, json: async () => ({ message: 'upstream tax gateway busy' }) };
    }
    const parsed = JSON.parse(rawBody);
    if (providerMode === 'sync') {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          status: 'issued',
          providerTaskId: `TASK-SYNC-${parsed.orderId}`,
          invoiceNo: '26312000000999888777',
          pdfUrl: 'https://cdn.einvoice.example/26312000000999888777.pdf',
          ofdUrl: 'https://cdn.einvoice.example/26312000000999888777.ofd',
        }),
      };
    }
    return {
      ok: true,
      status: 202,
      json: async () => ({
        status: 'processing',
        providerTaskId: `TASK-ASYNC-${parsed.orderId}`,
      }),
    };
  };

  const { server } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    adminToken,
    fetchImpl: mockFetch,
    disableRateLimit: true,
    einvoice: {
      apiUrl: 'https://api.einvoice.example/v1/invoices/issue',
      apiKey: 'einv-key-001',
      hmacSecret: einvoiceHmacSecret,
      sellerTaxId: '91310000MA9999999X',
      timeoutMs: 5000,
    },
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  const adminHeaders = { 'Content-Type': 'application/json', Authorization: `Bearer ${adminToken}` };

  try {
    const health = await (await fetch(`${baseUrl}/healthz`)).json();
    assert.equal(health.einvoice, 'external_api');

    const createPaidOrder = async (name) => {
      const created = await (
        await fetch(`${baseUrl}/api/v1/orders/create`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ planId: 'team_seat', quantity: 2, payChannel: 'alipay', licenseeName: name, contactEmail: 'fin@corp.cn' }),
        })
      ).json();
      await fetch(`${baseUrl}/api/v1/orders/confirm`, {
        method: 'POST',
        headers: adminHeaders,
        body: JSON.stringify({ orderId: created.order.orderId }),
      });
      return created;
    };

    // 3a. Async external dispatch + HMAC webhook callback
    const ordAsync = await createPaidOrder('数电票异步企业');
    const reqAsync = await (
      await fetch(`${baseUrl}/api/v1/invoices/request`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Order-Token': ordAsync.orderToken },
        body: JSON.stringify({
          orderId: ordAsync.order.orderId,
          invoiceType: 'enterprise_special',
          title: '数电票异步科技有限公司',
          taxId: '91110000MA00011122',
          receiverEmail: 'fin@corp.cn',
        }),
      })
    ).json();
    assert.equal(reqAsync.ok, true);
    assert.equal(reqAsync.invoice.status, 'processing');
    assert.equal(reqAsync.invoice.providerMode, 'external_api');
    assert.equal(reqAsync.invoice.providerTaskId, `TASK-ASYNC-${ordAsync.order.orderId}`);

    // Verify outbound HMAC signature headers sent to provider
    assert.equal(outboundCalls.length, 1);
    const outCall = outboundCalls[0];
    assert.equal(outCall.headers['X-Seller-Tax-Id'], '91310000MA9999999X');
    const expectedOutSig = signEInvoiceRequest(
      outCall.rawBody,
      einvoiceHmacSecret,
      outCall.headers['X-EInvoice-Timestamp'],
      outCall.headers['X-EInvoice-Nonce'],
    );
    assert.equal(outCall.headers['X-EInvoice-Signature'], expectedOutSig);

    // Bad webhook signature rejected with 401
    const whPayload = JSON.stringify({
      eventId: 'evt-einv-001',
      status: 'issued',
      providerTaskId: reqAsync.invoice.providerTaskId,
      invoiceNo: '26312000000111222333',
      pdfUrl: 'https://cdn.einvoice.example/26312000000111222333.pdf',
      ofdUrl: 'https://cdn.einvoice.example/26312000000111222333.ofd',
    });
    const badWh = await fetch(`${baseUrl}/api/v1/webhooks/einvoice`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-EInvoice-Signature': 'deadbeef' },
      body: whPayload,
    });
    assert.equal(badWh.status, 401);

    // Valid timestamped HMAC webhook auto-marks invoice issued with pdfUrl & ofdUrl
    const tsNow = String(Math.floor(Date.now() / 1000));
    const whSig = crypto
      .createHmac('sha256', einvoiceHmacSecret)
      .update(`${tsNow}.${whPayload}`, 'utf8')
      .digest('hex');
    assert.equal(
      verifyEInvoiceWebhookSignature(
        { 'x-einvoice-timestamp': tsNow, 'x-einvoice-signature': whSig },
        whPayload,
        { hmacSecret: einvoiceHmacSecret },
      ).ok,
      true,
    );
    const okWh = await fetch(`${baseUrl}/api/v1/webhooks/einvoice`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        'X-EInvoice-Timestamp': tsNow,
        'X-EInvoice-Signature': whSig,
      },
      body: whPayload,
    });
    assert.equal(okWh.status, 200);

    const polledInv = await (
      await fetch(`${baseUrl}/api/v1/invoices/${ordAsync.order.orderId}`, {
        headers: { 'X-Order-Token': ordAsync.orderToken },
      })
    ).json();
    assert.equal(polledInv.invoice.status, 'issued');
    assert.equal(polledInv.invoice.invoiceNo, '26312000000111222333');
    assert.equal(polledInv.invoice.pdfUrl, 'https://cdn.einvoice.example/26312000000111222333.pdf');
    assert.equal(polledInv.invoice.ofdUrl, 'https://cdn.einvoice.example/26312000000111222333.ofd');
    assert.equal(polledInv.invoice.downloadUrl, 'https://cdn.einvoice.example/26312000000111222333.pdf');

    // 3b. Sync provider issuance immediately sets status=issued
    providerMode = 'sync';
    const ordSync = await createPaidOrder('数电票同步企业');
    const reqSync = await (
      await fetch(`${baseUrl}/api/v1/invoices/request`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Order-Token': ordSync.orderToken },
        body: JSON.stringify({
          orderId: ordSync.order.orderId,
          invoiceType: 'enterprise_normal',
          title: '数电票同步企业',
          taxId: '91110000MA00033344',
          receiverEmail: 'fin@corp.cn',
        }),
      })
    ).json();
    assert.equal(reqSync.invoice.status, 'issued');
    assert.equal(reqSync.invoice.invoiceNo, '26312000000999888777');
    assert.equal(reqSync.invoice.ofdUrl, 'https://cdn.einvoice.example/26312000000999888777.ofd');

    // 3c. Upstream error degrades gracefully to pending_manual queue without failing 201
    providerMode = 'error';
    const ordFallback = await createPaidOrder('数电票降级企业');
    const reqFallbackRes = await fetch(`${baseUrl}/api/v1/invoices/request`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Order-Token': ordFallback.orderToken },
      body: JSON.stringify({
        orderId: ordFallback.order.orderId,
        invoiceType: 'enterprise_normal',
        title: '数电票降级企业',
        taxId: '91110000MA00055566',
        receiverEmail: 'fin@corp.cn',
      }),
    });
    assert.equal(reqFallbackRes.status, 201);
    const reqFallback = await reqFallbackRes.json();
    assert.equal(reqFallback.invoice.status, 'requested');
    assert.equal(reqFallback.invoice.providerMode, 'pending_manual');
    assert.equal(reqFallback.invoice.dispatchState, 'dispatch_failed');
    assert.match(reqFallback.invoice.providerError || '', /502/);
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

// ---------------------------------------------------------------------------
// Wave 1 Track 4 Tests: SQLite WAL + Legacy Migration, International Payments
// (Stripe / Paddle / PayPal + USD/EUR), Transactional Mailer, Self-Service API
// ---------------------------------------------------------------------------

function makeSelfSignedTestCert() {
  const asn1Len = (n) => {
    if (n < 128) return Buffer.from([n]);
    const bytes = [];
    let v = n;
    while (v > 0) {
      bytes.unshift(v & 0xff);
      v >>= 8;
    }
    return Buffer.from([0x80 | bytes.length, ...bytes]);
  };
  const tlv = (tag, ...chunks) => {
    const body = Buffer.concat(chunks);
    return Buffer.concat([Buffer.from([tag]), asn1Len(body.length), body]);
  };
  const { publicKey, privateKey } = crypto.generateKeyPairSync('rsa', { modulusLength: 2048 });
  const spki = publicKey.export({ type: 'spki', format: 'der' });
  const sha256RsaOid = Buffer.from('300d06092a864886f70d01010b0500', 'hex');
  const cn = tlv(
    0x30,
    tlv(0x31, tlv(0x30, Buffer.from('0603550403', 'hex'), tlv(0x0c, Buffer.from('localhost')))),
  );
  const validity = tlv(
    0x30,
    tlv(0x17, Buffer.from('240101000000Z')),
    tlv(0x17, Buffer.from('350101000000Z')),
  );
  const tbs = tlv(
    0x30,
    tlv(0xa0, tlv(0x02, Buffer.from([2]))),
    tlv(0x02, Buffer.from([1])),
    sha256RsaOid,
    cn,
    validity,
    cn,
    spki,
  );
  const sig = crypto.sign('sha256', tbs, privateKey);
  const certDer = tlv(0x30, tbs, sha256RsaOid, tlv(0x03, Buffer.concat([Buffer.from([0]), sig])));
  const certPem =
    '-----BEGIN CERTIFICATE-----\n' +
    certDer.toString('base64').match(/.{1,64}/g).join('\n') +
    '\n-----END CERTIFICATE-----\n';
  return { cert: certPem, key: privateKey.export({ type: 'pkcs8', format: 'pem' }) };
}

test('SQLite WAL storage engine: WAL pragmas, normalized tables, zero-data-loss ledger.json migration, restart durability, and JSON fallback', async () => {
  assert.equal(isSqliteAvailable(), true);
  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  const adminToken = 'sqlite-admin-token';
  const adminHeaders = { 'Content-Type': 'application/json', Authorization: `Bearer ${adminToken}` };

  try {
    // 1. Seed a legacy ledger.json before first boot
    const legacyPath = path.join(dir, 'ledger.json');
    const now = Date.now();
    const legacyData = {
      meta: { crlVersion: 7 },
      orders: {
        'CDORD-LEGACY01': {
          orderId: 'CDORD-LEGACY01',
          guestToken: 'legacy-guest-token',
          planId: 'pro_lifetime',
          planName: '个人商业 Pro · 永久买断',
          currency: 'CNY',
          quantity: 1,
          amountFen: 7900,
          amountMinor: 7900,
          payChannel: 'wechat',
          licenseeName: 'Legacy Buyer',
          contactEmail: 'legacy@example.com',
          status: 'paid',
          createdAt: now - 5000,
          expiresAt: now + 60000,
          paidAt: now - 4000,
          licenseId: 'CD-LIC-LEGACY01',
        },
      },
      licenses: {
        'CD-LIC-LEGACY01': {
          licenseId: 'CD-LIC-LEGACY01',
          licenseCode: 'CD-LEGA-CY01-2222-3333',
          orderId: 'CDORD-LEGACY01',
          status: 'active',
          createdAt: now - 4000,
          payload: {
            licenseId: 'CD-LIC-LEGACY01',
            productId: 'cn.fwpt.cleardiff.pro.lifetime',
            edition: 'proLifetime',
            licensee: 'Legacy Buyer',
            email: 'legacy@example.com',
            seats: 3,
            issuedAt: now - 4000,
            expiresAt: 0,
            maintenanceUntil: now + 365 * 86400 * 1000,
            features: ['desktop', 'offline-cert'],
          },
          token: 'CLEARDIFF1.legacy.token',
          certificate: { format: 'cleardiff-license-v1', token: 'CLEARDIFF1.legacy.token' },
          devices: {
            'legacy-dev-01': {
              machineId: 'legacy-dev-01',
              deviceName: 'Legacy PC',
              platform: 'windows',
              appVersion: '1.6.0',
              activatedAt: now - 3000,
              lastSeenAt: now - 1000,
            },
          },
        },
      },
      revoked: {
        'CD-LIC-REV001': { revokedAt: now - 2000, reason: 'legacy_refund' },
      },
      invoices: {
        'CDORD-LEGACY01': {
          invoiceRequestId: 'CDINV-LEG01',
          orderId: 'CDORD-LEGACY01',
          amountFen: 7900,
          invoiceType: 'personal',
          title: 'Legacy Buyer',
          receiverEmail: 'legacy@example.com',
          status: 'issued',
          invoiceNo: '26990000001',
          requestedAt: now - 3000,
          issuedAt: now - 2500,
        },
      },
      refunds: {},
      seatLeases: {
        'CD-LIC-LEGACY01': {
          'legacy-seat-01': {
            leaseId: 'CD-LEASE-LEG1',
            licenseId: 'CD-LIC-LEGACY01',
            deviceId: 'legacy-seat-01',
            deviceName: 'Legacy Seat',
            mode: 'fixed',
            issuedAt: now - 2000,
            lastHeartbeatAt: now - 1500,
            expiresAt: 0,
            heartbeatIntervalSec: 0,
          },
        },
      },
    };
    fs.writeFileSync(legacyPath, JSON.stringify(legacyData), 'utf8');

    // 2. First boot migrates ledger.json transactionally into SQLite WAL DB and archives backup
    const inst1 = createLicenseServer({
      dataDir: dir,
      privateKeyPem: kp.privateKeyPem,
      adminToken,
      disableRateLimit: true,
      mailer: { silent: true },
    });
    await new Promise((r) => inst1.server.listen(0, '127.0.0.1', r));
    const url1 = `http://127.0.0.1:${inst1.server.address().port}`;
    try {
      assert.equal(fs.existsSync(legacyPath), false, 'legacy ledger.json should be archived');
      assert.equal(fs.existsSync(`${legacyPath}.migrated.bak`), true, 'ledger.json.migrated.bak should exist');
      assert.equal(fs.existsSync(path.join(dir, 'cleardiff_licenses.db')), true, 'SQLite DB should exist');

      const health = await (await fetch(`${url1}/healthz`)).json();
      assert.equal(health.storage.backend, 'sqlite');
      assert.equal(health.storage.walMode, true);
      assert.equal(health.ordersCount, 1);
      assert.equal(health.licensesCount, 1);

      // Verify SQLite WAL pragma & normalized tables directly
      const db = inst1.storage._db;
      assert.equal(db.prepare('PRAGMA journal_mode').get().journal_mode, 'wal');
      assert.equal(db.prepare('SELECT COUNT(*) AS c FROM orders').get().c, 1);
      assert.equal(db.prepare('SELECT COUNT(*) AS c FROM licenses').get().c, 1);
      assert.equal(db.prepare('SELECT COUNT(*) AS c FROM devices').get().c, 1);
      assert.equal(db.prepare('SELECT COUNT(*) AS c FROM seat_leases').get().c, 1);
      assert.equal(db.prepare('SELECT COUNT(*) AS c FROM invoices').get().c, 1);
      assert.equal(db.prepare('SELECT COUNT(*) AS c FROM revoked').get().c, 1);

      const crl = await (await fetch(`${url1}/api/v1/license/crl`)).json();
      assert.equal(crl.version, 7);
      assert.deepEqual(crl.revokedLicenseIds, ['CD-LIC-REV001']);

      // Perform new transactional mutations (issue license + activate device + checkout seat)
      const issued = await (
        await fetch(`${url1}/api/v1/license/issue`, {
          method: 'POST',
          headers: adminHeaders,
          body: JSON.stringify({
            edition: 'team',
            licensee: 'SQLite Team',
            email: 'sqlite-team@example.com',
            seats: 4,
          }),
        })
      ).json();
      assert.equal(issued.ok, true);

      const act = await (
        await fetch(`${url1}/api/v1/license/activate`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            code: issued.licenseCode,
            machineId: 'sq-dev-01',
            deviceName: 'SQLite Workstation',
          }),
        })
      ).json();
      assert.equal(act.ok, true);

      const co = await (
        await fetch(`${url1}/api/v1/seats/checkout`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            licenseToken: issued.token,
            deviceId: 'sq-seat-01',
            deviceName: 'Floating Node',
            mode: 'fixed',
          }),
        })
      ).json();
      assert.equal(co.ok, true);

      await inst1.flushLedger();
    } finally {
      await new Promise((r) => inst1.server.close(r));
    }

    // 3. Reboot server on the SAME dataDir -> confirm 100% persistence across restart
    const inst2 = createLicenseServer({
      dataDir: dir,
      privateKeyPem: kp.privateKeyPem,
      adminToken,
      disableRateLimit: true,
      mailer: { silent: true },
    });
    await new Promise((r) => inst2.server.listen(0, '127.0.0.1', r));
    const url2 = `http://127.0.0.1:${inst2.server.address().port}`;
    try {
      const lics = await (await fetch(`${url2}/api/v1/admin/licenses`, { headers: adminHeaders })).json();
      assert.equal(lics.count, 2);
      const sqLic = lics.licenses.find((l) => l.email === 'sqlite-team@example.com');
      assert.ok(sqLic);
      assert.equal(sqLic.activeDevices, 1);
      assert.equal(sqLic.devices[0].machineId, 'sq-dev-01');

      const seats = await (
        await fetch(`${url2}/api/v1/seats/status?licenseId=${sqLic.licenseId}`, { headers: adminHeaders })
      ).json();
      assert.equal(seats.seatsUsed, 1);
      assert.equal(seats.activeDevices[0].deviceId, 'sq-seat-01');

      const invs = await (await fetch(`${url2}/api/v1/admin/invoices`, { headers: adminHeaders })).json();
      assert.equal(invs.count, 1);
      assert.equal(invs.invoices[0].invoiceNo, '26990000001');
    } finally {
      await new Promise((r) => inst2.server.close(r));
    }

    // 4. Verify graceful JSON fallback backend (`CLEARDIFF_STORAGE_BACKEND=json`)
    const jsonDir = makeTempDir();
    try {
      const jsonStore = createLedgerStorage({ dataDir: jsonDir, backend: 'json' });
      assert.equal(jsonStore.backend, 'json');
      assert.equal(jsonStore.walMode, false);
      jsonStore.upsertOrder({ orderId: 'CDORD-JSON1', planId: 'pro_lifetime', status: 'pending', amountFen: 7900 });
      await jsonStore.flush();
      jsonStore.close();

      const jsonStore2 = createLedgerStorage({ dataDir: jsonDir, backend: 'json' });
      const snap = jsonStore2.loadLedgerSnapshot();
      assert.equal(snap.orders['CDORD-JSON1'].amountFen, 7900);
      jsonStore2.close();
    } finally {
      fs.rmSync(jsonDir, { recursive: true, force: true });
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('international multi-currency plans (USD/EUR/CNY) & Stripe Checkout, HMAC-SHA256 webhook, replay/amount/currency guards, and active refund', async () => {
  assert.deepEqual(SUPPORTED_CURRENCIES, ['CNY', 'USD', 'EUR']);
  assert.deepEqual(SUPPORTED_PAYMENT_METHODS, ['wechat', 'alipay', 'stripe', 'paddle', 'paypal']);
  assert.equal(COMMERCIAL_PLANS.find((p) => p.planId === 'pro_yearly_usd')?.priceCents, 499);
  assert.equal(COMMERCIAL_PLANS.find((p) => p.planId === 'pro_lifetime_usd')?.priceCents, 1299);
  assert.equal(COMMERCIAL_PLANS.find((p) => p.planId === 'team_seat_usd')?.priceCents, 2900);

  // Unit tests for Stripe webhook signature verification (valid, rotated multi-v1, tampered, expired)
  const whSecret = 'whsec_test_stripe_secret_999';
  const sampleBody = '{"id":"evt_1","type":"checkout.session.completed"}';
  const nowSec = Math.floor(Date.now() / 1000);
  const validSig = crypto.createHmac('sha256', whSecret).update(`${nowSec}.${sampleBody}`).digest('hex');
  assert.equal(verifyStripeWebhookSignature(sampleBody, `t=${nowSec},v1=${validSig}`, whSecret, nowSec).ok, true);
  assert.equal(
    verifyStripeWebhookSignature(sampleBody, `t=${nowSec},v1=deadbeef,v1=${validSig}`, whSecret, nowSec).ok,
    true,
  );
  assert.equal(verifyStripeWebhookSignature(sampleBody, `t=${nowSec},v1=${'0'.repeat(64)}`, whSecret, nowSec).ok, false);
  const staleTs = nowSec - 305;
  const staleSig = crypto.createHmac('sha256', whSecret).update(`${staleTs}.${sampleBody}`).digest('hex');
  assert.equal(verifyStripeWebhookSignature(sampleBody, `t=${staleTs},v1=${staleSig}`, whSecret, nowSec).ok, false);

  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  const pubObj = crypto.createPublicKey(kp.publicKeyPem);
  const stripeCalls = [];
  const sentEmails = [];

  const mockFetch = async (url, init) => {
    const u = String(url);
    stripeCalls.push({ url: u, method: init?.method, headers: init?.headers || {}, body: String(init?.body || '') });
    if (u.endsWith('/v1/checkout/sessions')) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          id: 'cs_test_a1b2c3',
          url: 'https://checkout.stripe.com/c/pay/cs_test_a1b2c3',
          payment_intent: 'pi_test_999001',
        }),
      };
    }
    if (u.endsWith('/v1/refunds')) {
      return {
        ok: true,
        status: 200,
        json: async () => ({ id: 're_test_888001', status: 'succeeded' }),
      };
    }
    return { ok: false, status: 404, json: async () => ({}) };
  };

  const { server, flushPendingEmails } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    adminToken: 'stripe-admin-token',
    disableRateLimit: true,
    fetchImpl: mockFetch,
    mailSender: async (mail) => {
      sentEmails.push(mail);
      return { ok: true, delivered: true, status: 'sent', messageId: 'mock-msg-1' };
    },
    gateways: {
      stripe: {
        secretKey: 'sk_test_cleardiff_001',
        webhookSecret: whSecret,
      },
    },
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const baseUrl = `http://127.0.0.1:${server.address().port}`;

  try {
    // 1. Plans catalog supports ?currency=USD|EUR|CNY
    const usdPlans = await (await fetch(`${baseUrl}/api/v1/plans?currency=USD`)).json();
    assert.equal(usdPlans.currency, 'USD');
    assert.equal(usdPlans.plans.length, 3);
    assert.equal(usdPlans.plans.every((p) => p.currency === 'USD'), true);

    const eurPlans = await (await fetch(`${baseUrl}/api/v1/plans?currency=EUR`)).json();
    assert.equal(eurPlans.currency, 'EUR');
    assert.equal(eurPlans.plans.length, 3);

    // Channel/currency mismatch rejected with 400
    const badCombo = await fetch(`${baseUrl}/api/v1/checkout`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        planId: 'pro_lifetime_usd',
        paymentMethod: 'wechat',
        licenseeName: 'Global User',
        contactEmail: 'global@example.com',
      }),
    });
    assert.equal(badCombo.status, 400);

    // 2. Create Stripe Checkout session for Pro Lifetime USD ($12.99)
    const coResp = await fetch(`${baseUrl}/api/v1/checkout`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        planId: 'pro_lifetime_usd',
        paymentMethod: 'stripe',
        licenseeName: 'Jane Global',
        contactEmail: 'jane@global.dev',
      }),
    });
    assert.equal(coResp.status, 201);
    const co = await coResp.json();
    assert.equal(co.order.currency, 'USD');
    assert.equal(co.order.amountMinor, 1299);
    assert.equal(co.order.paymentMethod, 'stripe');
    assert.equal(co.payment.mode, 'official_api');
    assert.equal(co.payment.sessionId, 'cs_test_a1b2c3');
    assert.equal(co.payment.checkoutUrl, 'https://checkout.stripe.com/c/pay/cs_test_a1b2c3');
    const stripeForm = new URLSearchParams(stripeCalls[0].body);
    assert.equal(stripeForm.get('line_items[0][price_data][unit_amount]'), '1299');
    assert.equal(stripeForm.get('line_items[0][price_data][currency]'), 'usd');
    assert.equal(stripeForm.get('client_reference_id'), co.order.orderId);

    const signStripe = (payloadObj) => {
      const raw = JSON.stringify(payloadObj);
      const ts = Math.floor(Date.now() / 1000);
      const sig = crypto.createHmac('sha256', whSecret).update(`${ts}.${raw}`).digest('hex');
      return { raw, header: `t=${ts},v1=${sig}` };
    };

    // 3. Bad signature rejected with 401
    const badSigRes = await fetch(`${baseUrl}/api/v1/webhooks/stripe`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'Stripe-Signature': `t=${nowSec},v1=${'a'.repeat(64)}` },
      body: JSON.stringify({ id: 'evt_bad', type: 'checkout.session.completed', data: { object: {} } }),
    });
    assert.equal(badSigRes.status, 401);

    // 4. Currency mismatch (EUR instead of USD) rejected with 400
    const badCurr = signStripe({
      id: 'evt_stripe_bad_curr',
      type: 'checkout.session.completed',
      data: {
        object: {
          id: 'cs_test_a1b2c3',
          client_reference_id: co.order.orderId,
          payment_status: 'paid',
          currency: 'eur',
          amount_total: 1299,
          payment_intent: 'pi_test_999001',
        },
      },
    });
    assert.equal(
      (
        await fetch(`${baseUrl}/api/v1/webhooks/stripe`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', 'Stripe-Signature': badCurr.header },
          body: badCurr.raw,
        })
      ).status,
      400,
    );

    // 5. Amount mismatch (999 instead of 1299) rejected with 400
    const badAmt = signStripe({
      id: 'evt_stripe_bad_amt',
      type: 'checkout.session.completed',
      data: {
        object: {
          id: 'cs_test_a1b2c3',
          client_reference_id: co.order.orderId,
          payment_status: 'paid',
          currency: 'usd',
          amount_total: 999,
          payment_intent: 'pi_test_999001',
        },
      },
    });
    assert.equal(
      (
        await fetch(`${baseUrl}/api/v1/webhooks/stripe`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', 'Stripe-Signature': badAmt.header },
          body: badAmt.raw,
        })
      ).status,
      400,
    );

    // 6. Valid Stripe paid webhook auto-mints Ed25519 certificate & emails ClearDiff-License.cdlic
    const goodHook = signStripe({
      id: 'evt_stripe_paid_001',
      type: 'checkout.session.completed',
      data: {
        object: {
          id: 'cs_test_a1b2c3',
          client_reference_id: co.order.orderId,
          payment_status: 'paid',
          currency: 'usd',
          amount_total: 1299,
          payment_intent: 'pi_test_999001',
        },
      },
    });
    const okHook = await fetch(`${baseUrl}/api/v1/webhooks/stripe`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'Stripe-Signature': goodHook.header },
      body: goodHook.raw,
    });
    assert.equal(okHook.status, 200);
    const okHookData = await okHook.json();
    assert.equal(okHookData.status, 'paid');
    assert.ok(okHookData.licenseId.startsWith('CD-LIC-'));

    // Duplicate event is safely deduplicated
    const dupHook = await (
      await fetch(`${baseUrl}/api/v1/webhooks/stripe`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'Stripe-Signature': goodHook.header },
        body: goodHook.raw,
      })
    ).json();
    assert.equal(dupHook.duplicate, true);

    await flushPendingEmails();
    assert.equal(sentEmails.length, 1);
    assert.equal(sentEmails[0].to, 'jane@global.dev');
    assert.equal(sentEmails[0].attachments[0].filename, 'ClearDiff-License.cdlic');

    const polled = await (
      await fetch(`${baseUrl}/api/v1/orders/${co.order.orderId}`, {
        headers: { 'X-Order-Token': co.orderToken },
      })
    ).json();
    const ver = verifyLicenseToken(polled.order.licenseToken, pubObj);
    assert.equal(ver.valid, true);
    assert.equal(ver.payload.edition, 'proLifetime');
    assert.equal(ver.payload.email, 'jane@global.dev');

    // 7. Active Stripe refund via admin endpoint revokes the minted certificate
    const refRes = await (
      await fetch(`${baseUrl}/api/v1/admin/orders/refund`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Authorization: 'Bearer stripe-admin-token' },
        body: JSON.stringify({ orderId: co.order.orderId, reason: 'requested_by_customer' }),
      })
    ).json();
    assert.equal(refRes.ok, true);
    assert.equal(refRes.status, 'refunded');
    assert.equal(refRes.refund.mode, 'stripe');
    assert.equal(refRes.refund.gatewayRefundId, 're_test_888001');

    const verAfter = await (
      await fetch(`${baseUrl}/api/v1/license/verify`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: polled.order.licenseToken }),
      })
    ).json();
    assert.equal(verAfter.revoked, true);
    assert.equal(verAfter.valid, false);

    // 8. 3-year USD Pro Yearly order also auto-upgrades to Pro Lifetime
    const yr3 = await (
      await fetch(`${baseUrl}/api/v1/checkout`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          planId: 'pro_yearly',
          currency: 'USD',
          quantity: 3,
          paymentMethod: 'stripe',
          licenseeName: '3Yr USD User',
        }),
      })
    ).json();
    assert.equal(yr3.order.planId, 'pro_yearly_usd');
    assert.equal(yr3.order.amountMinor, 499 * 3);
    const confYr3 = await (
      await fetch(`${baseUrl}/api/v1/orders/confirm`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Authorization: 'Bearer stripe-admin-token' },
        body: JSON.stringify({ orderId: yr3.order.orderId }),
      })
    ).json();
    const yr3Ver = verifyLicenseToken(confYr3.licenseToken, pubObj);
    assert.equal(yr3Ver.payload.edition, 'proLifetime');
    assert.equal(yr3Ver.payload.expiresAt, 0);
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('Paddle Billing v2 Checkout, Paddle-Signature HMAC-SHA256 verification, EUR amount/currency checks & refund revocation', async () => {
  const paddleSecret = 'pdl_ntfset_test_secret_777';
  const nowSec = Math.floor(Date.now() / 1000);
  const rawSample = '{"event_id":"evt_pdl_0","event_type":"transaction.completed"}';
  const goodH1 = crypto.createHmac('sha256', paddleSecret).update(`${nowSec}:${rawSample}`).digest('hex');
  assert.equal(verifyPaddleWebhookSignature(rawSample, `ts=${nowSec};h1=${goodH1}`, paddleSecret, nowSec).ok, true);
  assert.equal(verifyPaddleWebhookSignature(rawSample, `ts=${nowSec};h1=${'b'.repeat(64)}`, paddleSecret, nowSec).ok, false);
  assert.equal(
    verifyPaddleWebhookSignature(rawSample, `ts=${nowSec - 400};h1=${goodH1}`, paddleSecret, nowSec).ok,
    false,
  );

  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  const pubObj = crypto.createPublicKey(kp.publicKeyPem);

  const mockFetch = async (url) => {
    if (String(url).endsWith('/transactions')) {
      return {
        ok: true,
        status: 201,
        json: async () => ({
          data: {
            id: 'txn_01paddle999',
            checkout: { url: 'https://pay.paddle.io/checkout?_ptxn=txn_01paddle999' },
          },
        }),
      };
    }
    return { ok: false, status: 404, json: async () => ({}) };
  };

  const { server } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    adminToken: 'paddle-admin',
    disableRateLimit: true,
    fetchImpl: mockFetch,
    mailer: { silent: true },
    gateways: {
      paddle: {
        apiKey: 'pdl_live_apikey_001',
        webhookSecret: paddleSecret,
      },
    },
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const baseUrl = `http://127.0.0.1:${server.address().port}`;

  try {
    const coRes = await fetch(`${baseUrl}/api/v1/checkout`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        planId: 'team_seat_eur',
        quantity: 3,
        paymentMethod: 'paddle',
        licenseeName: 'Euro Team GmbH',
        contactEmail: 'ops@euroteam.de',
      }),
    });
    assert.equal(coRes.status, 201);
    const co = await coRes.json();
    assert.equal(co.order.currency, 'EUR');
    assert.equal(co.order.amountMinor, 2900 * 3);
    assert.equal(co.payment.transactionId, 'txn_01paddle999');

    const signPaddle = (obj) => {
      const raw = JSON.stringify(obj);
      const ts = Math.floor(Date.now() / 1000);
      const h1 = crypto.createHmac('sha256', paddleSecret).update(`${ts}:${raw}`).digest('hex');
      return { raw, header: `ts=${ts};h1=${h1}` };
    };

    // Currency mismatch (USD instead of EUR) -> 400
    const badCurr = signPaddle({
      event_id: 'evt_pdl_curr',
      event_type: 'transaction.completed',
      data: {
        id: 'txn_01paddle999',
        currency_code: 'USD',
        custom_data: { order_id: co.order.orderId },
        details: { totals: { grand_total: String(2900 * 3) } },
      },
    });
    assert.equal(
      (
        await fetch(`${baseUrl}/api/v1/webhooks/paddle`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', 'Paddle-Signature': badCurr.header },
          body: badCurr.raw,
        })
      ).status,
      400,
    );

    // Amount mismatch -> 400
    const badAmt = signPaddle({
      event_id: 'evt_pdl_amt',
      event_type: 'transaction.completed',
      data: {
        id: 'txn_01paddle999',
        currency_code: 'EUR',
        custom_data: { order_id: co.order.orderId },
        details: { totals: { grand_total: '2900' } },
      },
    });
    assert.equal(
      (
        await fetch(`${baseUrl}/api/v1/webhooks/paddle`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', 'Paddle-Signature': badAmt.header },
          body: badAmt.raw,
        })
      ).status,
      400,
    );

    // Valid paid webhook -> auto-mints 3-seat Team Ed25519 certificate
    const goodPaid = signPaddle({
      event_id: 'evt_pdl_paid_1',
      event_type: 'transaction.completed',
      data: {
        id: 'txn_01paddle999',
        currency_code: 'EUR',
        custom_data: { order_id: co.order.orderId },
        details: { totals: { grand_total: String(2900 * 3) } },
      },
    });
    const paidRes = await fetch(`${baseUrl}/api/v1/webhooks/paddle`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'Paddle-Signature': goodPaid.header },
      body: goodPaid.raw,
    });
    assert.equal(paidRes.status, 200);

    const polled = await (
      await fetch(`${baseUrl}/api/v1/orders/${co.order.orderId}`, {
        headers: { 'X-Order-Token': co.orderToken },
      })
    ).json();
    const ver = verifyLicenseToken(polled.order.licenseToken, pubObj);
    assert.equal(ver.valid, true);
    assert.equal(ver.payload.edition, 'team');
    assert.equal(ver.payload.seats, 3);

    // Refund adjustment revokes certificate
    const goodRefund = signPaddle({
      event_id: 'evt_pdl_ref_1',
      event_type: 'adjustment.updated',
      data: {
        id: 'adj_01',
        transaction_id: 'txn_01paddle999',
        action: 'refund',
        status: 'approved',
      },
    });
    assert.equal(
      (
        await fetch(`${baseUrl}/api/v1/webhooks/paddle`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', 'Paddle-Signature': goodRefund.header },
          body: goodRefund.raw,
        })
      ).status,
      200,
    );
    const verAfter = await (
      await fetch(`${baseUrl}/api/v1/license/verify`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: polled.order.licenseToken }),
      })
    ).json();
    assert.equal(verAfter.revoked, true);
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('PayPal REST API v2 OAuth2 checkout, capture, webhook verification, currency/amount enforcement, and gateway SSRF guards', async () => {
  // SSRF guard unit checks on outbound payment gateway URLs
  assert.equal(validateGatewayEndpointUrl('https://api.stripe.com/v1/checkout/sessions').ok, true);
  assert.equal(validateGatewayEndpointUrl('http://127.0.0.1:8080/v1/orders').ok, false);
  assert.equal(validateGatewayEndpointUrl('https://169.254.169.254/latest/meta-data').ok, false);
  assert.equal(validateGatewayEndpointUrl('https://10.0.0.1/v2/checkout/orders').ok, false);
  assert.equal(validateGatewayEndpointUrl('https://localhost/v1/oauth2/token').ok, false);
  assert.equal(validateGatewayEndpointUrl('https://user:pass@api.paypal.com/v1/oauth2/token').ok, false);

  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  const pubObj = crypto.createPublicKey(kp.publicKeyPem);
  let captureAmountOverride = '12.99';
  let captureCurrencyOverride = 'USD';
  let verifyWebhookStatus = 'SUCCESS';
  let orderCounter = 0;

  const mockFetch = async (url, init) => {
    const u = String(url);
    if (u.endsWith('/v1/oauth2/token')) {
      return { ok: true, status: 200, json: async () => ({ access_token: 'pp-access-token-xyz', expires_in: 3600 }) };
    }
    if (u.endsWith('/v2/checkout/orders')) {
      orderCounter += 1;
      const ppId = `PAYPALORD${orderCounter}`;
      return {
        ok: true,
        status: 201,
        json: async () => ({
          id: ppId,
          status: 'CREATED',
          links: [{ rel: 'approve', href: `https://www.paypal.com/checkoutnow?token=${ppId}` }],
        }),
      };
    }
    if (u.includes('/capture')) {
      const m = u.match(/\/orders\/([^/]+)\/capture/);
      return {
        ok: true,
        status: 201,
        json: async () => ({
          id: m?.[1] || 'PAYPALORD1',
          status: 'COMPLETED',
          purchase_units: [
            {
              payments: {
                captures: [
                  {
                    id: 'CAP-PP-001',
                    status: 'COMPLETED',
                    amount: { currency_code: captureCurrencyOverride, value: captureAmountOverride },
                  },
                ],
              },
            },
          ],
        }),
      };
    }
    if (u.endsWith('/v1/notifications/verify-webhook-signature')) {
      const parsed = JSON.parse(String(init?.body || '{}'));
      assert.equal(parsed.webhook_id, 'WH-PP-TEST-01');
      return { ok: true, status: 200, json: async () => ({ verification_status: verifyWebhookStatus }) };
    }
    return { ok: false, status: 404, json: async () => ({}) };
  };

  const { server } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    adminToken: 'pp-admin',
    disableRateLimit: true,
    fetchImpl: mockFetch,
    mailer: { silent: true },
    gateways: {
      paypal: {
        clientId: 'pp-client-id',
        clientSecret: 'pp-client-secret',
        webhookId: 'WH-PP-TEST-01',
      },
    },
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const baseUrl = `http://127.0.0.1:${server.address().port}`;

  try {
    // 1. Create PayPal order & capture with amount/currency enforcement
    const co1 = await (
      await fetch(`${baseUrl}/api/v1/checkout`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          planId: 'pro_lifetime_usd',
          paymentMethod: 'paypal',
          licenseeName: 'PayPal Buyer 1',
          contactEmail: 'pp1@example.com',
        }),
      })
    ).json();
    assert.equal(co1.payment.paypalOrderId, 'PAYPALORD1');
    assert.ok(co1.payment.approveUrl.includes('PAYPALORD1'));

    // Mismatched captured amount rejected with 400
    captureAmountOverride = '1.00';
    const badCap = await fetch(`${baseUrl}/api/v1/checkout/paypal/capture`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Order-Token': co1.orderToken },
      body: JSON.stringify({ orderId: co1.order.orderId, paypalOrderId: 'PAYPALORD1' }),
    });
    assert.equal(badCap.status, 400);

    // Matching capture completes & auto-mints Ed25519 certificate
    captureAmountOverride = '12.99';
    const okCap = await (
      await fetch(`${baseUrl}/api/v1/checkout/paypal/capture`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Order-Token': co1.orderToken },
        body: JSON.stringify({ orderId: co1.order.orderId, paypalOrderId: 'PAYPALORD1' }),
      })
    ).json();
    assert.equal(okCap.ok, true);
    assert.equal(okCap.status, 'paid');
    assert.equal(verifyLicenseToken(okCap.licenseToken, pubObj).valid, true);

    // 2. Second PayPal order fulfilled via verified PayPal webhook + refunded via webhook
    const co2 = await (
      await fetch(`${baseUrl}/api/v1/checkout`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          planId: 'pro_yearly_usd',
          paymentMethod: 'paypal',
          licenseeName: 'PayPal Buyer 2',
          contactEmail: 'pp2@example.com',
        }),
      })
    ).json();

    const ppHeaders = (certUrl = 'https://api.paypal.com/v1/notifications/certs/CERT-123') => ({
      'Content-Type': 'application/json',
      'PayPal-Auth-Algo': 'SHA256withRSA',
      'PayPal-Cert-Url': certUrl,
      'PayPal-Transmission-Id': `tx-${crypto.randomBytes(4).toString('hex')}`,
      'PayPal-Transmission-Sig': 'mock-sig-base64',
      'PayPal-Transmission-Time': new Date().toISOString(),
    });

    // Untrusted cert URL (SSRF) rejected with 401
    const ssrfWh = await fetch(`${baseUrl}/api/v1/webhooks/paypal`, {
      method: 'POST',
      headers: ppHeaders('https://evil.example.com/cert.pem'),
      body: JSON.stringify({ id: 'WH-EVT-SSRF', event_type: 'PAYMENT.CAPTURE.COMPLETED', resource: {} }),
    });
    assert.equal(ssrfWh.status, 401);

    // Failed signature verification rejected with 401
    verifyWebhookStatus = 'FAILURE';
    const failWh = await fetch(`${baseUrl}/api/v1/webhooks/paypal`, {
      method: 'POST',
      headers: ppHeaders(),
      body: JSON.stringify({ id: 'WH-EVT-FAIL', event_type: 'PAYMENT.CAPTURE.COMPLETED', resource: {} }),
    });
    assert.equal(failWh.status, 401);
    verifyWebhookStatus = 'SUCCESS';

    // Valid webhook with wrong amount rejected with 400
    const badAmtWh = await fetch(`${baseUrl}/api/v1/webhooks/paypal`, {
      method: 'POST',
      headers: ppHeaders(),
      body: JSON.stringify({
        id: 'WH-EVT-BADAMT',
        event_type: 'PAYMENT.CAPTURE.COMPLETED',
        resource: {
          id: 'CAP-PP-002',
          custom_id: co2.order.orderId,
          amount: { currency_code: 'USD', value: '3.99' },
        },
      }),
    });
    assert.equal(badAmtWh.status, 400);

    // Valid webhook with exact USD 4.99 mints license
    const okWh = await fetch(`${baseUrl}/api/v1/webhooks/paypal`, {
      method: 'POST',
      headers: ppHeaders(),
      body: JSON.stringify({
        id: 'WH-EVT-OK2',
        event_type: 'PAYMENT.CAPTURE.COMPLETED',
        resource: {
          id: 'CAP-PP-002',
          custom_id: co2.order.orderId,
          amount: { currency_code: 'USD', value: '4.99' },
        },
      }),
    });
    assert.equal(okWh.status, 200);
    const poll2 = await (
      await fetch(`${baseUrl}/api/v1/orders/${co2.order.orderId}`, {
        headers: { 'X-Order-Token': co2.orderToken },
      })
    ).json();
    assert.equal(poll2.order.status, 'paid');
    assert.equal(verifyLicenseToken(poll2.order.licenseToken, pubObj).valid, true);

    // Refund webhook revokes license
    const refWh = await fetch(`${baseUrl}/api/v1/webhooks/paypal`, {
      method: 'POST',
      headers: ppHeaders(),
      body: JSON.stringify({
        id: 'WH-EVT-REF2',
        event_type: 'PAYMENT.CAPTURE.REFUNDED',
        resource: { id: 'CAP-PP-002', custom_id: co2.order.orderId },
      }),
    });
    assert.equal(refWh.status, 200);
    const ver2 = await (
      await fetch(`${baseUrl}/api/v1/license/verify`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: poll2.order.licenseToken }),
      })
    ).json();
    assert.equal(ver2.revoked, true);
  } finally {
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('transactional mailer: MIME .cdlic formatting, CRLF header-injection rejection, SMTP TLS(465) & STARTTLS(587), HTTP webhook HMAC+SSRF, and unconfigured no-op', async () => {
  // 1. CRLF / NUL header injection strictly rejected
  assert.throws(
    () =>
      buildMimeMessage({
        from: 'ClearDiff <no-reply@fwpt.cn>',
        to: 'victim@example.com\r\nBcc: evil@attacker.com',
        subject: 'Hello',
        text: 'Body',
      }),
    /CRLF or NUL/,
  );
  assert.throws(
    () =>
      buildMimeMessage({
        from: 'ClearDiff <no-reply@fwpt.cn>',
        to: 'victim@example.com',
        subject: 'Hello\nX-Injected: yes',
        text: 'Body',
      }),
    /CRLF or NUL/,
  );
  assert.throws(
    () =>
      buildMimeMessage({
        from: 'ClearDiff <no-reply@fwpt.cn>',
        to: 'victim@example.com',
        subject: 'Safe',
        text: 'Body',
        attachments: [{ filename: 'evil.cdlic\r\nX-Bad: 1', contentType: 'application/json', content: '{}' }],
      }),
    /CRLF or NUL/,
  );

  // 2. MIME multipart formatting with UTF-8 subject and ClearDiff-License.cdlic attachment
  const mime = buildMimeMessage({
    from: 'ClearDiff <licensing@fwpt.cn>',
    to: 'user@example.com',
    subject: '明镜比对 ClearDiff 证书',
    text: 'Plain text body',
    html: '<p>HTML body</p>',
    attachments: [
      {
        filename: 'ClearDiff-License.cdlic',
        contentType: 'application/json',
        content: JSON.stringify({ format: 'cleardiff-license-v1', licenseId: 'CD-LIC-MIME1' }),
      },
    ],
  });
  assert.ok(mime.raw.includes('Subject: =?UTF-8?B?'));
  assert.ok(mime.raw.includes('Content-Type: multipart/mixed;'));
  assert.ok(mime.raw.includes('Content-Type: multipart/alternative;'));
  assert.ok(mime.raw.includes('filename="ClearDiff-License.cdlic"'));

  // 3. Unconfigured graceful no-op
  const noopRes = await sendTransactionalEmail(loadMailerConfig({ silent: true }, {}), {
    to: 'user@example.com',
    subject: 'Test',
    text: 'Hello',
  });
  assert.equal(noopRes.ok, true);
  assert.equal(noopRes.delivered, false);
  assert.equal(noopRes.status, 'skipped_unconfigured');

  // 4. Real implicit TLS (465-style) SMTP server with AUTH PLAIN
  const { cert, key } = makeSelfSignedTestCert();
  const tlsCaptured = { commands: [], data: '' };
  const tlsSmtp = tls.createServer({ cert, key }, (sock) => {
    let buf = '';
    let inData = false;
    sock.write('220 mock-tls-smtp.local ESMTP Ready\r\n');
    sock.on('data', (chunk) => {
      buf += chunk.toString('utf8');
      while (true) {
        if (inData) {
          const endIdx = buf.indexOf('\r\n.\r\n');
          if (endIdx === -1) break;
          tlsCaptured.data = buf.slice(0, endIdx);
          buf = buf.slice(endIdx + 5);
          inData = false;
          sock.write('250 2.0.0 Queued OK\r\n');
          continue;
        }
        const nl = buf.indexOf('\r\n');
        if (nl === -1) break;
        const line = buf.slice(0, nl);
        buf = buf.slice(nl + 2);
        tlsCaptured.commands.push(line);
        if (line.startsWith('EHLO')) {
          sock.write('250-mock-tls-smtp.local\r\n250 AUTH PLAIN LOGIN\r\n');
        } else if (line.startsWith('AUTH PLAIN')) {
          sock.write('235 2.7.0 Authentication successful\r\n');
        } else if (line.startsWith('MAIL FROM:') || line.startsWith('RCPT TO:')) {
          sock.write('250 2.1.0 OK\r\n');
        } else if (line === 'DATA') {
          inData = true;
          sock.write('354 End data with <CR><LF>.<CR><LF>\r\n');
        } else if (line === 'QUIT') {
          sock.end('221 Bye\r\n');
        }
      }
    });
  });
  await new Promise((r) => tlsSmtp.listen(0, '127.0.0.1', r));
  try {
    const cfg = loadMailerConfig(
      {
        smtp: {
          host: '127.0.0.1',
          port: tlsSmtp.address().port,
          secure: true,
          user: 'sender@fwpt.cn',
          pass: 'super-secret-pass',
          from: 'ClearDiff <sender@fwpt.cn>',
          rejectUnauthorized: false,
        },
      },
      {},
    );
    const res = await sendLicenseDeliveryEmail(cfg, {
      to: 'buyer@example.com',
      licensee: 'TLS Buyer',
      licenseId: 'CD-LIC-TLS01',
      edition: 'proLifetime',
      orderId: 'CDORD-TLS01',
      certificate: { format: 'cleardiff-license-v1', licenseId: 'CD-LIC-TLS01', token: 'CLEARDIFF1.a.b' },
    });
    assert.equal(res.ok, true);
    assert.equal(res.delivered, true);
    assert.equal(res.mode, 'smtp');
    assert.ok(tlsCaptured.commands.some((c) => c.startsWith('AUTH PLAIN ')));
    assert.ok(tlsCaptured.data.includes('filename="ClearDiff-License.cdlic"'));
  } finally {
    await new Promise((r) => tlsSmtp.close(r));
  }

  // 5. Real STARTTLS (587-style) SMTP server with AUTH LOGIN
  const starttlsCaptured = { upgraded: false, commands: [], data: '' };
  const starttlsSmtp = net.createServer((rawSock) => {
    const attachHandler = (sock, isTls) => {
      let buf = '';
      let inData = false;
      let authStep = 0;
      const onData = (chunk) => {
        buf += chunk.toString('utf8');
        while (true) {
          if (inData) {
            const endIdx = buf.indexOf('\r\n.\r\n');
            if (endIdx === -1) break;
            starttlsCaptured.data = buf.slice(0, endIdx);
            buf = buf.slice(endIdx + 5);
            inData = false;
            sock.write('250 2.0.0 STARTTLS Queued OK\r\n');
            continue;
          }
          const nl = buf.indexOf('\r\n');
          if (nl === -1) break;
          const line = buf.slice(0, nl);
          buf = buf.slice(nl + 2);
          starttlsCaptured.commands.push(line);
          if (authStep === 1) {
            authStep = 2;
            sock.write('334 UGFzc3dvcmQ6\r\n');
            continue;
          }
          if (authStep === 2) {
            authStep = 0;
            sock.write('235 2.7.0 Auth LOGIN OK\r\n');
            continue;
          }
          if (line.startsWith('EHLO')) {
            if (!isTls) {
              sock.write('250-mock-587.local\r\n250 STARTTLS\r\n');
            } else {
              sock.write('250-mock-587.local\r\n250 AUTH LOGIN\r\n');
            }
          } else if (line === 'STARTTLS') {
            sock.removeListener('data', onData);
            sock.write('220 Ready to start TLS\r\n');
            const tlsSock = new tls.TLSSocket(sock, { isServer: true, cert, key });
            starttlsCaptured.upgraded = true;
            attachHandler(tlsSock, true);
            return;
          } else if (line === 'AUTH LOGIN') {
            authStep = 1;
            sock.write('334 VXNlcm5hbWU6\r\n');
          } else if (line.startsWith('MAIL FROM:') || line.startsWith('RCPT TO:')) {
            sock.write('250 OK\r\n');
          } else if (line === 'DATA') {
            inData = true;
            sock.write('354 Send data\r\n');
          } else if (line === 'QUIT') {
            sock.end('221 Bye\r\n');
          }
        }
      };
      sock.on('data', onData);
    };
    rawSock.write('220 mock-587.local ESMTP Ready\r\n');
    attachHandler(rawSock, false);
  });
  await new Promise((r) => starttlsSmtp.listen(0, '127.0.0.1', r));
  try {
    const cfg = loadMailerConfig(
      {
        smtp: {
          host: '127.0.0.1',
          port: starttlsSmtp.address().port,
          secure: false,
          user: 'login-user@fwpt.cn',
          pass: 'login-pass',
          from: 'ClearDiff <login-user@fwpt.cn>',
          rejectUnauthorized: false,
        },
      },
      {},
    );
    const res = await sendTransactionalEmail(cfg, {
      to: 'starttls@example.com',
      subject: 'STARTTLS Test',
      text: 'Encrypted via STARTTLS',
    });
    assert.equal(res.ok, true);
    assert.equal(res.delivered, true);
    assert.equal(starttlsCaptured.upgraded, true);
    assert.ok(starttlsCaptured.commands.includes('STARTTLS'));
    assert.ok(starttlsCaptured.commands.includes('AUTH LOGIN'));
  } finally {
    await new Promise((r) => starttlsSmtp.close(r));
  }

  // 6. HTTP Email Webhook fallback: SSRF guards + HMAC signature verification
  assert.equal(validateMailWebhookUrl('https://169.254.169.254/mail').ok, false);
  assert.equal(validateMailWebhookUrl('http://127.0.0.1:9000/mail').ok, false);
  assert.equal(validateMailWebhookUrl('https://localhost/mail').ok, false);
  assert.equal(validateMailWebhookUrl('https://mailer.provider.example/v1/send').ok, true);

  const whSecret = 'mail-wh-secret-abc';
  const webhookCalls = [];
  const whCfg = loadMailerConfig(
    {
      webhook: {
        url: 'https://mailer.provider.example/v1/send',
        secret: whSecret,
        from: 'ClearDiff <no-reply@fwpt.cn>',
      },
    },
    {},
  );
  // DNS rebinding to RFC1918 blocked cleanly
  await assert.rejects(
    () =>
      sendTransactionalEmail(
        whCfg,
        { to: 'user@example.com', subject: 'Hi', text: 'Test' },
        {
          resolveDns: true,
          dnsLookup: async () => [{ address: '10.0.0.5', family: 4 }],
          fetchImpl: async () => {
            throw new Error('should not be called');
          },
        },
      ),
    /SSRF blocked/,
  );

  const whRes = await sendLicenseDeliveryEmail(
    whCfg,
    {
      to: 'webhook-buyer@example.com',
      licensee: 'Webhook Buyer',
      licenseId: 'CD-LIC-WH01',
      edition: 'proLifetime',
      orderId: 'CDORD-WH01',
      certificate: { format: 'cleardiff-license-v1', licenseId: 'CD-LIC-WH01' },
    },
    {
      resolveDns: false,
      fetchImpl: async (url, init) => {
        webhookCalls.push({ url: String(url), headers: init.headers, body: String(init.body) });
        return { ok: true, status: 200, json: async () => ({ messageId: 'wh-msg-99' }) };
      },
    },
  );
  assert.equal(whRes.ok, true);
  assert.equal(whRes.mode, 'webhook');
  assert.equal(whRes.messageId, 'wh-msg-99');
  assert.equal(webhookCalls.length, 1);
  const tsHdr = webhookCalls[0].headers['X-ClearDiff-Mail-Timestamp'];
  const expectedSig = signMailWebhookPayload(webhookCalls[0].body, whSecret, tsHdr);
  assert.equal(webhookCalls[0].headers['X-ClearDiff-Mail-Signature'], expectedSig);
  const sentJson = JSON.parse(webhookCalls[0].body);
  assert.equal(sentJson.attachments[0].filename, 'ClearDiff-License.cdlic');
});

test('self-service recovery & device unbind: anti-enumeration, SHA-256 OTP hash, 5-attempt lockout, recover + resendEmail, ownership check, fixed+floating unbind, one-time consumption, and IP/email rate limiting', async () => {
  const dir = makeTempDir();
  const kp = generateEd25519Keypair();
  const adminToken = 'self-service-admin';
  const adminHeaders = { 'Content-Type': 'application/json', Authorization: `Bearer ${adminToken}` };
  const outboundEmails = [];

  const { server, storage, flushPendingEmails } = createLicenseServer({
    dataDir: dir,
    privateKeyPem: kp.privateKeyPem,
    adminToken,
    rateLimits: {
      windowMs: 60_000,
      selfServiceRequestIp: 20,
      selfServiceRequestEmail: 3,
      selfServiceVerifyIp: 30,
      selfServiceVerifyEmail: 15,
    },
    mailSender: async (mail) => {
      outboundEmails.push(mail);
      return { ok: true, delivered: true, status: 'sent', messageId: `msg-${outboundEmails.length}` };
    },
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const baseUrl = `http://127.0.0.1:${server.address().port}`;

  try {
    // 1. Issue active team license for Alice & separate license for Bob
    const aliceLic = await (
      await fetch(`${baseUrl}/api/v1/license/issue`, {
        method: 'POST',
        headers: adminHeaders,
        body: JSON.stringify({
          edition: 'team',
          licensee: 'Alice Dev',
          email: 'Alice@Example.com',
          seats: 2,
        }),
      })
    ).json();
    const bobLic = await (
      await fetch(`${baseUrl}/api/v1/license/issue`, {
        method: 'POST',
        headers: adminHeaders,
        body: JSON.stringify({
          edition: 'proLifetime',
          licensee: 'Bob Dev',
          email: 'bob@example.com',
          seats: 1,
        }),
      })
    ).json();

    // Bind 2 devices + 1 floating seat lease on Alice's license
    await fetch(`${baseUrl}/api/v1/license/activate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: aliceLic.licenseCode, machineId: 'alice-old-laptop', deviceName: 'Old ThinkPad' }),
    });
    await fetch(`${baseUrl}/api/v1/license/activate`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: aliceLic.licenseCode, machineId: 'alice-new-mac', deviceName: 'MacBook Pro' }),
    });
    await fetch(`${baseUrl}/api/v1/seats/checkout`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        licenseToken: aliceLic.token,
        deviceId: 'alice-old-laptop',
        deviceName: 'Old ThinkPad',
        mode: 'floating',
      }),
    });

    // 2. Anti-enumeration: unknown email returns identical 200 and sends NO email
    const ghostRes = await fetch(`${baseUrl}/api/v1/self-service/request-code`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email: 'nobody@nonexistent.example' }),
    });
    assert.equal(ghostRes.status, 200);
    const ghostBody = await ghostRes.json();
    assert.equal(ghostBody.ok, true);
    assert.equal(ghostBody.sent, true);
    assert.equal(ghostBody.code, undefined);
    await flushPendingEmails();
    assert.equal(outboundEmails.length, 0);

    // 3. Request code for Alice (case-insensitive email matching)
    const req1Res = await fetch(`${baseUrl}/api/v1/self-service/request-code`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email: 'alice@example.com' }),
    });
    assert.equal(req1Res.status, 200);
    const req1Body = await req1Res.json();
    assert.equal(req1Body.ok, true);
    assert.equal(req1Body.sent, true);
    assert.equal(req1Body.code, undefined);
    assert.equal(req1Body.message, ghostBody.message, 'Responses must be identical to prevent user enumeration');

    await flushPendingEmails();
    assert.equal(outboundEmails.length, 1);
    const code1Match = outboundEmails[0].text.match(/\b(\d{6})\b/);
    assert.ok(code1Match, 'Recovery email must contain a 6-digit code');
    const code1 = code1Match[1];

    // Verify SQLite stores ONLY SHA-256 hash, never plaintext code
    const dbRow = storage._db
      .prepare('SELECT email, code_hash, attempts, max_attempts FROM recovery_codes WHERE email = ? ORDER BY created_at DESC LIMIT 1')
      .get('alice@example.com');
    assert.ok(dbRow);
    assert.notEqual(dbRow.code_hash, code1);
    assert.match(dbRow.code_hash, /^[0-9a-f]{64}$/);
    assert.equal(dbRow.max_attempts, 5);

    // 4. 5 wrong attempts lock out code1 (even real code1 is rejected afterward)
    const wrongCode = code1 === '000000' ? '111111' : '000000';
    for (let i = 1; i <= 5; i += 1) {
      const badTry = await fetch(`${baseUrl}/api/v1/self-service/recover`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ email: 'alice@example.com', code: wrongCode }),
      });
      assert.equal(badTry.status, i === 5 ? 429 : 401);
    }
    const lockedOutReal = await fetch(`${baseUrl}/api/v1/self-service/recover`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email: 'alice@example.com', code: code1 }),
    });
    assert.equal(lockedOutReal.status, 429);
    assert.equal((await lockedOutReal.json()).error, 'CODE_ATTEMPTS_EXCEEDED');

    // 5. Request fresh code2 -> recover returns active licenses, .cdlic, devices & seat leases + resends email
    const req2Res = await fetch(`${baseUrl}/api/v1/self-service/request-code`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email: 'alice@example.com' }),
    });
    assert.equal(req2Res.status, 200);
    await flushPendingEmails();
    assert.equal(outboundEmails.length, 2);
    const code2 = outboundEmails[1].text.match(/\b(\d{6})\b/)[1];

    const recRes = await fetch(`${baseUrl}/api/v1/self-service/recover`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email: 'alice@example.com', code: code2, resendEmail: true }),
    });
    assert.equal(recRes.status, 200);
    const rec = await recRes.json();
    assert.equal(rec.ok, true);
    assert.equal(rec.count, 1);
    assert.equal(rec.emailResent, true);
    assert.equal(rec.licenses[0].licenseId, aliceLic.licenseId);
    assert.equal(rec.licenses[0].certificate.format, 'cleardiff-license-v1');
    assert.equal(rec.licenses[0].devices.length, 2);
    assert.equal(rec.licenses[0].devices[0].lastIp, undefined, 'Never leak IP PII in self-service response');
    assert.equal(rec.licenses[0].seatLeases.length, 1);
    assert.equal(rec.licenses[0].seatLeases[0].deviceId, 'alice-old-laptop');

    await flushPendingEmails();
    assert.equal(outboundEmails.length, 3);
    assert.equal(outboundEmails[2].attachments[0].filename, 'ClearDiff-License.cdlic');

    // 6. Ownership check: Alice CANNOT unbind Bob's license with Alice's valid code
    const crossUnbind = await fetch(`${baseUrl}/api/v1/self-service/unbind-device`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        email: 'alice@example.com',
        code: code2,
        licenseId: bobLic.licenseId,
        deviceId: 'bob-device-01',
      }),
    });
    assert.equal(crossUnbind.status, 403);
    assert.equal((await crossUnbind.json()).error, 'OWNERSHIP_MISMATCH');

    // 7. Alice unbinds her old laptop (clears BOTH fixed device binding & floating seat lease immediately!)
    const unbindRes = await fetch(`${baseUrl}/api/v1/self-service/unbind-device`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        email: 'alice@example.com',
        code: code2,
        licenseId: aliceLic.licenseId,
        deviceId: 'alice-old-laptop',
      }),
    });
    assert.equal(unbindRes.status, 200);
    const unbind = await unbindRes.json();
    assert.equal(unbind.ok, true);
    assert.equal(unbind.unbound, true);
    assert.equal(unbind.removedDevice, true);
    assert.equal(unbind.removedSeatLease, true);
    assert.equal(unbind.activeDevices, 1);
    assert.equal(unbind.seatsUsed, 0);

    // 8. Code2 is now consumed (one-time use) -> replay rejected with 401
    const replayRes = await fetch(`${baseUrl}/api/v1/self-service/unbind-device`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        email: 'alice@example.com',
        code: code2,
        licenseId: aliceLic.licenseId,
        deviceId: 'alice-new-mac',
      }),
    });
    assert.equal(replayRes.status, 401);
    assert.equal((await replayRes.json()).error, 'INVALID_OR_EXPIRED_CODE');

    // 9. Per-email rate limiting (limit=3; Alice already made 2 requests -> 3rd ok, 4th 429)
    const req3 = await fetch(`${baseUrl}/api/v1/self-service/request-code`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Forwarded-For': '198.51.100.41' },
      body: JSON.stringify({ email: 'alice@example.com' }),
    });
    assert.equal(req3.status, 200);
    const req4 = await fetch(`${baseUrl}/api/v1/self-service/request-code`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Forwarded-For': '198.51.100.42' },
      body: JSON.stringify({ email: 'alice@example.com' }),
    });
    assert.equal(req4.status, 429);
    assert.ok(Number(req4.headers.get('retry-after')) >= 1);
  } finally {
    await flushPendingEmails();
    await new Promise((r) => server.close(r));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
