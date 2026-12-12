import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import {
  COMMERCIAL_PLANS,
  createLicenseServer,
  generateEd25519Keypair,
  verifyLicenseToken,
} from './license_server.mjs';

async function startTempServer() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cleardiff-lic-srv-'));
  const kp = generateEd25519Keypair();
  const adminToken = 'test-admin-secret-123';
  const webhookSecret = 'test-webhook-secret-456';
  const { server } = createLicenseServer({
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
      fs.rmSync(dir, { recursive: true, force: true });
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
        licenseeName: '精诚研发团队',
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
    assert.equal(verified.payload.licensee, '精诚研发团队');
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
