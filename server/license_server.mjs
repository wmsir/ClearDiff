#!/usr/bin/env node
/**
 * 明镜比对 ClearDiff — Commercial Checkout & Offline Ed25519 License Server
 * Zero external dependencies (Node.js >= 20).
 *
 * Cryptographically matches `crates/cleardiff-core/src/license.rs` byte-for-byte:
 *   Token format:  CLEARDIFF1.<base64url(payload_json)>.<base64url(64_byte_ed25519_sig)>
 *   Signing input: UTF-8 bytes of "CLEARDIFF1." + base64url(payload_json)
 *
 * Endpoints:
 *   GET  /healthz                       - Service health, public key hex, gateways, storage, mailer & counts
 *   GET  /api/v1/plans                  - Multi-currency pricing catalog (CNY / USD / EUR)
 *   POST /api/v1/checkout               - Unified checkout (wechat | alipay | stripe | paddle | paypal)
 *   POST /api/v1/checkout/paypal/capture - Capture approved PayPal order & mint certificate
 *   POST /api/v1/orders/create          - Create checkout order (returns guest orderToken)
 *   GET  /api/v1/orders/:orderId        - Poll order status & retrieve signed CLEARDIFF1 certificate once paid
 *   POST /api/v1/orders/confirm         - (Admin Bearer) Idempotently mark order paid & auto-mint certificate
 *   POST /api/v1/webhooks/payment       - (HMAC X-ClearDiff-Signature or Admin) Auto-mint on paid / revoke on refund
 *   POST /api/v1/webhooks/wechat        - Official WeChat Pay APIv3 webhook
 *   POST /api/v1/webhooks/alipay        - Official Alipay OpenAPI RSA2 notification
 *   POST /api/v1/webhooks/stripe        - Official Stripe webhook (Stripe-Signature HMAC-SHA256)
 *   POST /api/v1/webhooks/paddle        - Official Paddle Billing v2 webhook (Paddle-Signature HMAC-SHA256)
 *   POST /api/v1/webhooks/paypal        - Official PayPal webhook (REST v1 verify-webhook-signature)
 *   POST /api/v1/webhooks/einvoice      - (HMAC X-EInvoice-Signature) External e-invoice provider issuance callback
 *   POST /api/v1/self-service/request-code  - Send 6-digit recovery OTP to email (anti-enumeration, rate-limited)
 *   POST /api/v1/self-service/recover       - Verify OTP & return active licenses, .cdlic envelopes & bound devices
 *   POST /api/v1/self-service/unbind-device - Verify OTP & ownership, immediately unbind device / floating seat
 *   POST /api/v1/license/issue          - (Admin Bearer) Mint custom Pro / Team / Enterprise Site offline certificate
 *   POST /api/v1/license/verify         - Verify Ed25519 token + expiry + revocation status
 *   POST /api/v1/license/revoke         - (Admin Bearer) Revoke a license ID (e.g. refund)
 *   GET  /api/v1/license/crl            - Ed25519-signed Certificate Revocation List for offline verification
 *   POST /api/v1/seats/checkout         - Checkout fixed/floating seat lease enforcing team/enterprise seats cap
 *   POST /api/v1/seats/heartbeat        - Renew sliding TTL on an active floating/fixed seat lease
 *   POST /api/v1/seats/release          - Authenticated immediate seat release for a device
 *   GET  /api/v1/seats/status           - (License token or Admin Bearer) Seat pool utilization & active devices
 *   POST /api/v1/admin/seats/revoke-device - (Admin Bearer) Force-release a device from a seat pool
 *   GET  /api/v1/admin/overview         - (Admin Bearer) Orders, revenue & issued certificates summary
 *
 * CLI utility:
 *   node server/license_server.mjs --keygen
 *   node server/license_server.mjs --issue --key-file <keys.json> --edition proLifetime --licensee "张三" --out cert.cdlic
 */

import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  capturePayPalOrder,
  createAlipayPrecreateOrder,
  createAlipayRefund,
  createPaddleTransaction,
  createPayPalOrder,
  createStripeCheckoutSession,
  createWechatNativeOrder,
  createWechatRefund,
  decryptWechatV3Resource,
  isAlipayConfigured,
  isPaddleConfigured,
  isPayPalConfigured,
  isStripeConfigured,
  isWechatConfigured,
  loadGatewayConfig,
  refundPayPalCapture,
  refundStripePayment,
  verifyAlipayRsa2Notify,
  verifyPaddleWebhookSignature,
  verifyPayPalWebhookSignature,
  verifyStripeWebhookSignature,
  verifyWechatWebhookSignature,
} from './payment_gateways.mjs';
import {
  dispatchEInvoiceIssuance,
  isEInvoiceConfigured,
  loadEInvoiceConfig,
  validateEInvoiceEndpointUrl,
  verifyEInvoiceWebhookSignature,
} from './einvoice_adapter.mjs';
import {
  getMailerMode,
  isValidEmailAddress,
  loadMailerConfig,
  sendLicenseDeliveryEmail,
  sendRecoveryCodeEmail,
} from './mailer.mjs';
import { createLedgerStorage } from './storage.mjs';

export const SERVER_VERSION = '1.13.0';
export const CLIENT_EMBEDDED_PUBLIC_KEY_HEX =
  'c7bb10b015278b14ba70ba71a2d18a3e23f49862a28e6f23f6452d729f202b2d';
export const LICENSE_PREFIX = 'CLEARDIFF1';
export const REVOCATION_PREFIX = 'CLEARDIFF_REV1';
export const SEAT_LEASE_PREFIX = 'CLEARDIFF_LEASE1';
export const CRL_PREFIX = 'CLEARDIFF_CRL1';
export const DEFAULT_FLOATING_LEASE_SEC = 900;
export const LICENSE_FORMAT_ID = 'cleardiff-license-v1';
export const FWPT_SUITE_PRODUCT_ID = 'cn.fwpt.cleardiff.fwpt_suite';
export const MS_PER_DAY = 24 * 60 * 60 * 1000;
export const YEAR_MS = 365 * MS_PER_DAY;
export const ORDER_TTL_MS = 30 * 60 * 1000;
export const MAX_BODY_BYTES = 128 * 1024;
export const AUTO_UPGRADE_LIFETIME_YEARS = 3;
export const RECOVERY_CODE_TTL_MS = 10 * 60 * 1000;
export const RECOVERY_CODE_MAX_ATTEMPTS = 5;
export const SUPPORTED_CURRENCIES = Object.freeze(['CNY', 'USD', 'EUR']);
export const SUPPORTED_PAYMENT_METHODS = Object.freeze([
  'wechat',
  'alipay',
  'stripe',
  'paddle',
  'paypal',
]);

export function isFwptSuiteCode(code) {
  return /^(FWP|FWPT)-[A-Z0-9-]{8,}$/i.test(String(code || '').trim());
}

export function isFwptSuitePayload(payload) {
  if (!payload || typeof payload !== 'object') return false;
  const pid = String(payload.productId || '').trim();
  const lid = String(payload.licenseId || '').trim();
  return pid.includes('fwpt_suite') || lid.startsWith('ULIC-FWP-') || lid.startsWith('ULIC-FWPT-');
}

export function parseFwptExpiryMs(expiresAtStr) {
  const raw = String(expiresAtStr || '').trim();
  if (!raw) return 0;
  const iso = /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/.test(raw)
    ? `${raw.replace(' ', 'T')}+08:00`
    : raw;
  const ms = Date.parse(iso);
  return Number.isFinite(ms) && ms > 0 ? ms : 0;
}

export const COMMERCIAL_PLANS = Object.freeze([
  Object.freeze({
    planId: 'pro_yearly',
    name: '个人商业 Pro · 按年订阅',
    edition: 'proYearly',
    productId: 'cn.fwpt.cleardiff.pro.yearly',
    currency: 'CNY',
    priceFen: 2900,
    priceMinor: 2900,
    priceYuan: 29,
    priceLabel: '¥29 / 年',
    unitLabel: '年',
    minQty: 1,
    maxQty: 3,
    defaultSeats: 1,
    durationDays: 365,
    features: ['desktop', 'offline-cert'],
    description: '按用户授权（个人最多 3 台电脑），含 1 年升级维护；累计满 3 年自动升级为永久买断版',
  }),
  Object.freeze({
    planId: 'pro_lifetime',
    name: '个人商业 Pro · 永久买断',
    edition: 'proLifetime',
    productId: 'cn.fwpt.cleardiff.pro.lifetime',
    currency: 'CNY',
    priceFen: 7900,
    priceMinor: 7900,
    priceYuan: 79,
    priceLabel: '¥79',
    unitLabel: '一次买断',
    badge: '推荐 · 最划算',
    minQty: 1,
    maxQty: 1,
    defaultSeats: 1,
    durationDays: 0,
    features: ['desktop', 'offline-cert'],
    description: '一次买断永久使用（个人最多 3 台电脑），比连买 3 年立省 ¥8，含 v1.x 全系列更新与 1 年跨大版本维护',
  }),
  Object.freeze({
    planId: 'team_seat',
    name: '团队商业版（含无头 CLI）',
    edition: 'team',
    productId: 'cn.fwpt.cleardiff.team.seat',
    currency: 'CNY',
    priceFen: 19900,
    priceMinor: 19900,
    priceYuan: 199,
    priceLabel: '¥199 / 席位',
    unitLabel: '席位（永久）',
    minQty: 1,
    maxQty: 200,
    defaultSeats: 1,
    durationDays: 0,
    features: ['desktop', 'cli', 'offline-cert', 'enterprise-policy', 'audit-log'],
    description: '永久席位授权，含 CI/CD 无头 CLI 商业许可、企业策略管控与审计套件、离线证书文件及对公开票支持',
  }),
  Object.freeze({
    planId: 'pro_yearly_usd',
    name: 'Personal Pro · Yearly (USD)',
    edition: 'proYearly',
    productId: 'cn.fwpt.cleardiff.pro.yearly',
    currency: 'USD',
    priceFen: 499,
    priceCents: 499,
    priceMinor: 499,
    priceUsd: 4.99,
    priceLabel: '$4.99 / yr',
    unitLabel: 'year',
    minQty: 1,
    maxQty: 3,
    defaultSeats: 1,
    durationDays: 365,
    features: ['desktop', 'offline-cert'],
    description: 'Per-user license (up to 3 personal machines) with 1-year updates; 3 years auto-upgrades to Lifetime',
  }),
  Object.freeze({
    planId: 'pro_lifetime_usd',
    name: 'Personal Pro · Lifetime (USD)',
    edition: 'proLifetime',
    productId: 'cn.fwpt.cleardiff.pro.lifetime',
    currency: 'USD',
    priceFen: 1299,
    priceCents: 1299,
    priceMinor: 1299,
    priceUsd: 12.99,
    priceLabel: '$12.99',
    unitLabel: 'one-time',
    badge: 'Best Value',
    minQty: 1,
    maxQty: 1,
    defaultSeats: 1,
    durationDays: 0,
    features: ['desktop', 'offline-cert'],
    description: 'One-time perpetual license (up to 3 personal machines) with all v1.x updates and offline certificate',
  }),
  Object.freeze({
    planId: 'team_seat_usd',
    name: 'Team Commercial · Perpetual Seat (USD)',
    edition: 'team',
    productId: 'cn.fwpt.cleardiff.team.seat',
    currency: 'USD',
    priceFen: 2900,
    priceCents: 2900,
    priceMinor: 2900,
    priceUsd: 29,
    priceLabel: '$29.00 / seat',
    unitLabel: 'seat (perpetual)',
    minQty: 1,
    maxQty: 200,
    defaultSeats: 1,
    durationDays: 0,
    features: ['desktop', 'cli', 'offline-cert', 'enterprise-policy', 'audit-log'],
    description: 'Perpetual team seat including headless CI/CD CLI license, enterprise policies, audit logs & offline cert',
  }),
  Object.freeze({
    planId: 'pro_yearly_eur',
    name: 'Personal Pro · Yearly (EUR)',
    edition: 'proYearly',
    productId: 'cn.fwpt.cleardiff.pro.yearly',
    currency: 'EUR',
    priceFen: 499,
    priceCents: 499,
    priceMinor: 499,
    priceEur: 4.99,
    priceLabel: '€4.99 / yr',
    unitLabel: 'year',
    minQty: 1,
    maxQty: 3,
    defaultSeats: 1,
    durationDays: 365,
    features: ['desktop', 'offline-cert'],
    description: 'Per-user license (up to 3 personal machines) with 1-year updates; 3 years auto-upgrades to Lifetime',
  }),
  Object.freeze({
    planId: 'pro_lifetime_eur',
    name: 'Personal Pro · Lifetime (EUR)',
    edition: 'proLifetime',
    productId: 'cn.fwpt.cleardiff.pro.lifetime',
    currency: 'EUR',
    priceFen: 1299,
    priceCents: 1299,
    priceMinor: 1299,
    priceEur: 12.99,
    priceLabel: '€12.99',
    unitLabel: 'one-time',
    badge: 'Best Value',
    minQty: 1,
    maxQty: 1,
    defaultSeats: 1,
    durationDays: 0,
    features: ['desktop', 'offline-cert'],
    description: 'One-time perpetual license (up to 3 personal machines) with all v1.x updates and offline certificate',
  }),
  Object.freeze({
    planId: 'team_seat_eur',
    name: 'Team Commercial · Perpetual Seat (EUR)',
    edition: 'team',
    productId: 'cn.fwpt.cleardiff.team.seat',
    currency: 'EUR',
    priceFen: 2900,
    priceCents: 2900,
    priceMinor: 2900,
    priceEur: 29,
    priceLabel: '€29.00 / seat',
    unitLabel: 'seat (perpetual)',
    minQty: 1,
    maxQty: 200,
    defaultSeats: 1,
    durationDays: 0,
    features: ['desktop', 'cli', 'offline-cert', 'enterprise-policy', 'audit-log'],
    description: 'Perpetual team seat including headless CI/CD CLI license, enterprise policies, audit logs & offline cert',
  }),
]);

export const PLANS_BY_ID = new Map(COMMERCIAL_PLANS.map((p) => [p.planId, p]));

function resolvePlanWithCurrency(rawPlanId, rawCurrency) {
  const id = String(rawPlanId || 'pro_lifetime').trim();
  const curr = rawCurrency ? String(rawCurrency).trim().toUpperCase() : '';
  if (curr && !SUPPORTED_CURRENCIES.includes(curr)) {
    return { error: `不支持的结算币种 '${curr}' / Supported currencies: ${SUPPORTED_CURRENCIES.join(', ')}` };
  }
  let plan = PLANS_BY_ID.get(id);
  if (plan && curr && plan.currency !== curr) {
    const baseId = id.replace(/_(usd|eur|cny)$/i, '');
    const mappedId = curr === 'CNY' ? baseId : `${baseId}_${curr.toLowerCase()}`;
    const mapped = PLANS_BY_ID.get(mappedId);
    if (mapped && mapped.currency === curr && baseId === id) {
      plan = mapped;
    } else {
      return {
        error: `方案 '${id}' 的币种为 ${plan.currency}，与请求的 ${curr} 不匹配 / Currency mismatch for plan`,
      };
    }
  }
  if (!plan) {
    return { error: '无效的授权方案 / Invalid planId' };
  }
  return { plan };
}

export function generateEd25519Keypair() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519');
  const pubDer = publicKey.export({ type: 'spki', format: 'der' });
  const rawPub = pubDer.subarray(pubDer.length - 32);
  return {
    createdAt: new Date().toISOString(),
    product: 'ClearDiff',
    algorithm: 'Ed25519',
    publicKeyHex: rawPub.toString('hex'),
    publicKeyBase64Url: rawPub.toString('base64url'),
    publicKeyPem: publicKey.export({ type: 'spki', format: 'pem' }),
    privateKeyPem: privateKey.export({ type: 'pkcs8', format: 'pem' }),
  };
}

export function extractRawPubkeyBytes(keyObj) {
  const pubDer = keyObj.export({ type: 'spki', format: 'der' });
  return pubDer.subarray(pubDer.length - 32);
}

export function signLicensePayload(payload, privateKeyObj) {
  const clean = {
    licenseId: String(payload.licenseId || '').trim(),
    productId: String(payload.productId || '').trim(),
    edition: String(payload.edition || '').trim(),
    licensee: String(payload.licensee || '').trim(),
    ...(payload.email ? { email: String(payload.email).trim() } : {}),
    seats: Number.isInteger(payload.seats) && payload.seats >= 0 ? payload.seats : 1,
    issuedAt: Math.trunc(Number(payload.issuedAt || Date.now())),
    expiresAt: Math.trunc(Number(payload.expiresAt || 0)),
    maintenanceUntil: Math.trunc(Number(payload.maintenanceUntil || 0)),
    features: Array.isArray(payload.features) ? payload.features.map(String) : ['desktop'],
    ...(payload.orderId ? { orderId: String(payload.orderId).trim() } : {}),
    ...(payload.notes ? { notes: String(payload.notes).trim() } : {}),
  };
  const payloadB64 = Buffer.from(JSON.stringify(clean), 'utf8').toString('base64url');
  const signingInput = `${LICENSE_PREFIX}.${payloadB64}`;
  const sig = crypto.sign(null, Buffer.from(signingInput, 'utf8'), privateKeyObj);
  return `${signingInput}.${sig.toString('base64url')}`;
}

export function buildCdlicEnvelope(token, payload) {
  return {
    format: LICENSE_FORMAT_ID,
    product: 'ClearDiff',
    token,
    licensee: payload.licensee,
    edition: payload.edition,
    licenseId: payload.licenseId,
  };
}

export function signRevocationAttestation(payload, privateKeyObj) {
  const clean = {
    licenseId: String(payload.licenseId || '').trim(),
    revoked: Boolean(payload.revoked),
    ...(payload.reason ? { reason: String(payload.reason).trim() } : {}),
    checkedAt: Math.trunc(Number(payload.checkedAt || Date.now())),
  };
  const payloadB64 = Buffer.from(JSON.stringify(clean), 'utf8').toString('base64url');
  const signingInput = `${REVOCATION_PREFIX}.${payloadB64}`;
  const sig = crypto.sign(null, Buffer.from(signingInput, 'utf8'), privateKeyObj);
  return `${signingInput}.${sig.toString('base64url')}`;
}

export function verifyRevocationAttestation(token, publicKeyObj) {
  const parts = String(token || '').trim().split('.');
  if (parts.length !== 3 || parts[0] !== REVOCATION_PREFIX) {
    return { valid: false, error: 'Malformed CLEARDIFF_REV1 attestation' };
  }
  const [, payloadB64, sigB64] = parts;
  let sigBytes;
  try {
    sigBytes = Buffer.from(sigB64, 'base64url');
  } catch {
    return { valid: false, error: 'Invalid attestation signature encoding' };
  }
  if (sigBytes.length !== 64) {
    return { valid: false, error: 'Invalid attestation signature length' };
  }
  const signingInput = `${REVOCATION_PREFIX}.${payloadB64}`;
  if (!crypto.verify(null, Buffer.from(signingInput, 'utf8'), publicKeyObj, sigBytes)) {
    return { valid: false, error: 'Attestation signature verification failed' };
  }
  try {
    const payload = JSON.parse(Buffer.from(payloadB64, 'base64url').toString('utf8'));
    return { valid: true, payload };
  } catch {
    return { valid: false, error: 'Corrupted attestation payload' };
  }
}

export function verifyLicenseToken(token, publicKeyObj, nowMs = Date.now()) {
  const trimmed = String(token || '').trim();
  const parts = trimmed.split('.');
  if (parts.length !== 3 || parts[0] !== LICENSE_PREFIX) {
    return { valid: false, error: 'Malformed CLEARDIFF1 token' };
  }
  const [, payloadB64, sigB64] = parts;
  let sigBytes;
  try {
    sigBytes = Buffer.from(sigB64, 'base64url');
  } catch {
    return { valid: false, error: 'Invalid signature encoding' };
  }
  if (sigBytes.length !== 64) {
    return { valid: false, error: 'Invalid Ed25519 signature length' };
  }
  const signingInput = `${LICENSE_PREFIX}.${payloadB64}`;
  const ok = crypto.verify(null, Buffer.from(signingInput, 'utf8'), publicKeyObj, sigBytes);
  if (!ok) {
    return { valid: false, error: 'Signature verification failed' };
  }
  let payload;
  try {
    payload = JSON.parse(Buffer.from(payloadB64, 'base64url').toString('utf8'));
  } catch {
    return { valid: false, error: 'Corrupted JSON payload' };
  }
  const expired = Number(payload.expiresAt || 0) > 0 && nowMs > Number(payload.expiresAt);
  return { valid: !expired, expired, payload };
}

export function signSeatLeasePayload(payload, privateKeyObj) {
  const issuedAt = Math.trunc(Number(payload.issuedAt || Date.now()));
  const clean = {
    leaseId: String(payload.leaseId || '').trim(),
    licenseId: String(payload.licenseId || '').trim(),
    deviceId: String(payload.deviceId || '').trim(),
    deviceName: String(payload.deviceName || '').trim().slice(0, 80),
    mode: payload.mode === 'fixed' ? 'fixed' : 'floating',
    issuedAt,
    lastHeartbeatAt: Math.trunc(Number(payload.lastHeartbeatAt || issuedAt)),
    expiresAt: Math.trunc(Number(payload.expiresAt || 0)),
    heartbeatIntervalSec: Math.max(0, Math.trunc(Number(payload.heartbeatIntervalSec || 0))),
    seatsTotal: Math.max(0, Math.trunc(Number(payload.seatsTotal || 0))),
    seatsUsed: Math.max(0, Math.trunc(Number(payload.seatsUsed || 0))),
  };
  const payloadB64 = Buffer.from(JSON.stringify(clean), 'utf8').toString('base64url');
  const signingInput = `${SEAT_LEASE_PREFIX}.${payloadB64}`;
  const sig = crypto.sign(null, Buffer.from(signingInput, 'utf8'), privateKeyObj);
  return {
    leaseToken: `${signingInput}.${sig.toString('base64url')}`,
    signatureHex: sig.toString('hex'),
    payload: clean,
  };
}

export function verifySeatLeaseToken(token, publicKeyObj, nowMs = Date.now()) {
  const trimmed = String(token || '').trim();
  const parts = trimmed.split('.');
  if (parts.length !== 3 || parts[0] !== SEAT_LEASE_PREFIX) {
    return { valid: false, error: 'Malformed CLEARDIFF_LEASE1 token' };
  }
  const [, payloadB64, sigB64] = parts;
  let sigBytes;
  try {
    sigBytes = Buffer.from(sigB64, 'base64url');
  } catch {
    return { valid: false, error: 'Invalid lease signature encoding' };
  }
  if (sigBytes.length !== 64) {
    return { valid: false, error: 'Invalid Ed25519 lease signature length' };
  }
  const signingInput = `${SEAT_LEASE_PREFIX}.${payloadB64}`;
  if (!crypto.verify(null, Buffer.from(signingInput, 'utf8'), publicKeyObj, sigBytes)) {
    return { valid: false, error: 'Lease signature verification failed' };
  }
  let payload;
  try {
    payload = JSON.parse(Buffer.from(payloadB64, 'base64url').toString('utf8'));
  } catch {
    return { valid: false, error: 'Corrupted lease payload' };
  }
  const expired = Number(payload.expiresAt || 0) > 0 && nowMs >= Number(payload.expiresAt);
  return { valid: !expired, expired, payload };
}

function publicKeyFromHexOrObj(publicKeyObjOrHex) {
  if (typeof publicKeyObjOrHex === 'string') {
    const cleanHex = publicKeyObjOrHex.trim().toLowerCase();
    if (!/^[0-9a-f]{64}$/.test(cleanHex)) {
      throw new Error('Invalid Ed25519 public key hex');
    }
    const spkiPrefix = Buffer.from('302a300506032b6570032100', 'hex');
    const spkiDer = Buffer.concat([spkiPrefix, Buffer.from(cleanHex, 'hex')]);
    return crypto.createPublicKey({ key: spkiDer, format: 'der', type: 'spki' });
  }
  return publicKeyObjOrHex;
}

export function buildSignedCrl(revokedLicenseIds, version, privateKeyObj, generatedAt = Date.now()) {
  const uniqueIds = new Set();
  for (const raw of Array.isArray(revokedLicenseIds) ? revokedLicenseIds : []) {
    const id = String(raw || '').trim();
    if (id && !/[\r\n]/.test(id)) {
      uniqueIds.add(id);
    }
  }
  const sortedIds = Array.from(uniqueIds).sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const cleanVersion = Math.max(1, Math.trunc(Number(version || 1)));
  const cleanGeneratedAt = Math.trunc(Number(generatedAt || Date.now()));
  const signingInput = `${CRL_PREFIX}\n${cleanVersion}\n${cleanGeneratedAt}\n${sortedIds.join('\n')}`;
  const sig = crypto.sign(null, Buffer.from(signingInput, 'utf8'), privateKeyObj);
  return {
    version: cleanVersion,
    generatedAt: cleanGeneratedAt,
    revokedLicenseIds: sortedIds,
    signatureHex: sig.toString('hex'),
  };
}

export function verifySignedCrl(crlOrJson, publicKeyObjOrHex) {
  let crl = crlOrJson;
  if (typeof crlOrJson === 'string') {
    try {
      crl = JSON.parse(crlOrJson);
    } catch {
      return { valid: false, error: 'Malformed CRL JSON' };
    }
  }
  if (!crl || typeof crl !== 'object' || Array.isArray(crl)) {
    return { valid: false, error: 'CRL payload must be an object' };
  }
  const version = Number(crl.version);
  const generatedAt = Number(crl.generatedAt);
  if (!Number.isSafeInteger(version) || version < 1) {
    return { valid: false, error: 'Invalid CRL version' };
  }
  if (!Number.isSafeInteger(generatedAt) || generatedAt < 0) {
    return { valid: false, error: 'Invalid CRL generatedAt' };
  }
  if (!Array.isArray(crl.revokedLicenseIds)) {
    return { valid: false, error: 'revokedLicenseIds must be an array' };
  }
  const ids = [];
  for (const item of crl.revokedLicenseIds) {
    if (typeof item !== 'string' || /[\r\n]/.test(item)) {
      return { valid: false, error: 'Invalid licenseId entry in CRL' };
    }
    ids.push(item);
  }
  const sigHex = String(crl.signatureHex || '').trim().toLowerCase();
  if (!/^[0-9a-f]{128}$/.test(sigHex)) {
    return { valid: false, error: 'Invalid CRL signatureHex length or format' };
  }
  let pubObj;
  try {
    pubObj = publicKeyFromHexOrObj(publicKeyObjOrHex);
  } catch (err) {
    return { valid: false, error: err?.message || 'Invalid public key' };
  }
  const signingInput = `${CRL_PREFIX}\n${version}\n${generatedAt}\n${ids.join('\n')}`;
  const sigBuf = Buffer.from(sigHex, 'hex');
  if (!crypto.verify(null, Buffer.from(signingInput, 'utf8'), pubObj, sigBuf)) {
    return { valid: false, error: 'CRL Ed25519 signature verification failed' };
  }
  return {
    valid: true,
    crl: {
      version,
      generatedAt,
      revokedLicenseIds: ids,
      signatureHex: sigHex,
    },
  };
}

const PLANS_RESPONSE_JSON = JSON.stringify({
  ok: true,
  currency: 'CNY',
  supportedCurrencies: SUPPORTED_CURRENCIES,
  plans: COMMERCIAL_PLANS,
});

const PLANS_BY_CURRENCY_JSON = Object.fromEntries(
  SUPPORTED_CURRENCIES.map((curr) => [
    curr,
    JSON.stringify({
      ok: true,
      currency: curr,
      supportedCurrencies: SUPPORTED_CURRENCIES,
      plans: COMMERCIAL_PLANS.filter((p) => p.currency === curr),
    }),
  ]),
);

function isUnsafeKey(key) {
  return key === '__proto__' || key === 'constructor' || key === 'prototype';
}

function toNullProto(obj) {
  const out = Object.create(null);
  if (obj && typeof obj === 'object' && !Array.isArray(obj)) {
    for (const [k, v] of Object.entries(obj)) {
      if (!isUnsafeKey(k)) {
        out[k] = v;
      }
    }
  }
  return out;
}

function safeGet(dict, key) {
  if (!dict || typeof key !== 'string' || !key || isUnsafeKey(key)) return undefined;
  return Object.prototype.hasOwnProperty.call(dict, key) ? dict[key] : undefined;
}

function safeSet(dict, key, value) {
  if (!dict || typeof key !== 'string' || !key || isUnsafeKey(key)) return false;
  dict[key] = value;
  return true;
}

function safeDel(dict, key) {
  if (!dict || typeof key !== 'string' || !key || isUnsafeKey(key)) return false;
  if (!Object.prototype.hasOwnProperty.call(dict, key)) return false;
  delete dict[key];
  return true;
}

function isValidMachineId(machineId) {
  return (
    typeof machineId === 'string' &&
    !isUnsafeKey(machineId) &&
    /^[A-Za-z0-9._:@-]{4,128}$/.test(machineId)
  );
}

function parseJsonObject(raw) {
  if (!raw || !raw.trim()) return {};
  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw Object.assign(new Error('Invalid JSON request body'), { statusCode: 400 });
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw Object.assign(new Error('Request body must be a JSON object'), { statusCode: 400 });
  }
  return parsed;
}

function parseStrictFenFromYuanStr(raw) {
  const s = String(raw ?? '').trim();
  if (!/^\d+(?:\.\d{1,2})?$/.test(s)) return null;
  const [whole, frac = ''] = s.split('.');
  if (whole.length > 10) return null;
  const fen = Number(whole) * 100 + Number(frac.padEnd(2, '0'));
  return Number.isSafeInteger(fen) ? fen : null;
}

function parseAlipayNotifyTimeMs(raw) {
  const s = String(raw || '').trim();
  if (!/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/.test(s)) return null;
  const ms = Date.parse(`${s.replace(' ', 'T')}+08:00`);
  return Number.isFinite(ms) ? ms : null;
}

function isValidHttpUrl(raw) {
  try {
    const u = new URL(String(raw || '').trim());
    if (u.protocol !== 'https:' && u.protocol !== 'http:') return false;
    if (u.username || u.password) return false;
    return true;
  } catch {
    return false;
  }
}

function randomId(prefix, bytes = 6) {
  return `${prefix}-${crypto.randomBytes(bytes).toString('hex').toUpperCase()}`;
}

function timingSafeStrEqual(a, b) {
  const sa = String(a || '');
  const sb = String(b || '');
  if (sa.length === 0 || sb.length === 0) return false;
  const ha = crypto.createHash('sha256').update(sa, 'utf8').digest();
  const hb = crypto.createHash('sha256').update(sb, 'utf8').digest();
  return crypto.timingSafeEqual(ha, hb);
}

export function createLicenseServer(options = {}) {
  const dataDir = options.dataDir || process.env.CLEARDIFF_DATA_DIR || path.resolve(process.cwd(), 'data');
  const adminToken = String(options.adminToken ?? process.env.CLEARDIFF_ADMIN_TOKEN ?? '').trim();
  const webhookSecret = String(options.webhookSecret ?? process.env.CLEARDIFF_WEBHOOK_SECRET ?? '').trim();
  const allowEphemeralKey =
    options.allowEphemeralKey === true || process.env.CLEARDIFF_ALLOW_EPHEMERAL_KEY === '1';
  const gateways = loadGatewayConfig(options.gateways || {}, process.env);
  const mailerConfig = loadMailerConfig(options.mailer || {}, process.env);
  const fetchImpl = options.fetchImpl || fetch;
  const mailSenderOptions = {
    fetchImpl,
    customSender: typeof options.mailSender === 'function' ? options.mailSender : undefined,
    dnsLookup: options.mailDnsLookup,
    resolveDns: options.mailResolveDns,
  };
  const fwptInquiryUrl = String(
    options.fwptInquiryUrl ??
      process.env.CLEARDIFF_FWPT_INQUIRY_URL ??
      process.env.FWPT_INQUIRY_URL ??
      'http://172.17.0.1:8089',
  )
    .trim()
    .replace(/\/+$/, '');
  const fwptInquiryFetcher =
    typeof options.fwptInquiryFetcher === 'function' ? options.fwptInquiryFetcher : null;

  async function callFwptInquiry(apiPath, payload, clientIp = '') {
    if (fwptInquiryFetcher) {
      return fwptInquiryFetcher(apiPath, payload);
    }
    if (!fwptInquiryUrl) {
      return {
        ok: false,
        networkError: true,
        statusCode: 503,
        message: '未配置 FWPT 全家桶授权中心地址',
        data: null,
      };
    }
    const ctrl = new AbortController();
    const timer = setTimeout(() => ctrl.abort(), 8000);
    try {
      const headers = { 'Content-Type': 'application/json' };
      if (clientIp && clientIp !== 'unknown') {
        headers['X-Forwarded-For'] = clientIp;
      }
      const resp = await fetchImpl(`${fwptInquiryUrl}${apiPath}`, {
        method: 'POST',
        headers,
        body: JSON.stringify(payload),
        signal: ctrl.signal,
      });
      const json = await resp.json().catch(() => ({}));
      return {
        ok: resp.ok && json.code === '00000',
        networkError: false,
        statusCode: resp.status,
        code: String(json.code || ''),
        message: String(json.message || ''),
        data: json.data || null,
      };
    } catch (err) {
      return {
        ok: false,
        networkError: true,
        statusCode: 503,
        message: err?.message || '全家桶授权中心连接超时',
        data: null,
      };
    } finally {
      clearTimeout(timer);
    }
  }

  let privateKeyObj;
  let publicKeyObj;
  const keyFileEnv = options.keyFile ?? process.env.CLEARDIFF_LICENSE_KEY_FILE;
  const keyPemEnv = process.env.CLEARDIFF_PRIVATE_KEY_PEM;

  if (options.privateKeyPem) {
    privateKeyObj = crypto.createPrivateKey(options.privateKeyPem);
    publicKeyObj = crypto.createPublicKey(privateKeyObj);
  } else if (keyFileEnv) {
    if (!fs.existsSync(keyFileEnv)) {
      throw new Error(
        `FATAL: CLEARDIFF_LICENSE_KEY_FILE '${keyFileEnv}' does not exist. Refusing to start with an unconfigured signing key.`,
      );
    }
    const raw = JSON.parse(fs.readFileSync(keyFileEnv, 'utf8'));
    if (!raw || typeof raw.privateKeyPem !== 'string' || !raw.privateKeyPem.includes('PRIVATE KEY')) {
      throw new Error(`FATAL: '${keyFileEnv}' does not contain a valid privateKeyPem.`);
    }
    privateKeyObj = crypto.createPrivateKey(raw.privateKeyPem);
    publicKeyObj = crypto.createPublicKey(privateKeyObj);
  } else if (keyPemEnv && keyPemEnv.trim()) {
    privateKeyObj = crypto.createPrivateKey(keyPemEnv.replace(/\\n/g, '\n'));
    publicKeyObj = crypto.createPublicKey(privateKeyObj);
  } else if (allowEphemeralKey) {
    console.warn(
      '[cleardiff-license-server] WARNING: CLEARDIFF_ALLOW_EPHEMERAL_KEY=1 enabled; generating temporary Ed25519 key (DO NOT USE IN PRODUCTION).',
    );
    const kp = generateEd25519Keypair();
    privateKeyObj = crypto.createPrivateKey(kp.privateKeyPem);
    publicKeyObj = crypto.createPublicKey(kp.publicKeyPem);
  } else {
    throw new Error(
      'FATAL: Ed25519 signing private key is not configured. Set CLEARDIFF_LICENSE_KEY_FILE or CLEARDIFF_PRIVATE_KEY_PEM (refusing to start with an ephemeral key).',
    );
  }

  const pubKeyHex = extractRawPubkeyBytes(publicKeyObj).toString('hex');
  const expectedPubHex = String(
    options.expectedPublicKeyHex ??
      (options.enforceClientPublicKey ? process.env.CLEARDIFF_EXPECTED_PUBLIC_KEY_HEX || CLIENT_EMBEDDED_PUBLIC_KEY_HEX : process.env.CLEARDIFF_EXPECTED_PUBLIC_KEY_HEX || ''),
  )
    .trim()
    .toLowerCase();
  const allowKeyMismatch =
    options.allowKeyMismatch === true || process.env.CLEARDIFF_ALLOW_KEY_MISMATCH === '1';
  if (expectedPubHex && !allowKeyMismatch && pubKeyHex.toLowerCase() !== expectedPubHex) {
    throw new Error(
      `FATAL: Loaded Ed25519 private key derives public key '${pubKeyHex}', which does NOT match client embedded public key '${expectedPubHex}'. Refusing to start to prevent minting unverifiable certificates.`,
    );
  }

  const wechatReady = isWechatConfigured(gateways.wechat);
  const alipayReady = isAlipayConfigured(gateways.alipay);
  const stripeReady = isStripeConfigured(gateways.stripe);
  const paddleReady = isPaddleConfigured(gateways.paddle);
  const paypalReady = isPayPalConfigured(gateways.paypal);
  const einvoiceConfig = loadEInvoiceConfig(options.einvoice || {}, process.env);
  const einvoiceReady = isEInvoiceConfigured(einvoiceConfig);

  const rawLeaseMsOpt = Number(options.floatingLeaseMs);
  const rawLeaseSecCfg = Number(
    options.floatingLeaseSec ?? process.env.CLEARDIFF_FLOATING_LEASE_SEC ?? DEFAULT_FLOATING_LEASE_SEC,
  );
  const floatingLeaseMs =
    Number.isFinite(rawLeaseMsOpt) && rawLeaseMsOpt >= 50
      ? Math.trunc(rawLeaseMsOpt)
      : Number.isFinite(rawLeaseSecCfg) && rawLeaseSecCfg > 0
        ? Math.max(100, Math.round(rawLeaseSecCfg * 1000))
        : DEFAULT_FLOATING_LEASE_SEC * 1000;
  const floatingLeaseSec = Math.max(1, Math.round(floatingLeaseMs / 1000));
  const floatingHeartbeatIntervalSec = Math.max(1, Math.min(300, Math.floor(floatingLeaseSec / 3)));

  // Sliding-window per-IP & per-email rate limiter to protect checkout, polling, verification, self-service & invoice endpoints
  const rateLimitConfig = {
    windowMs: Math.max(1000, Number(options.rateLimits?.windowMs ?? 60_000)),
    ordersCreate: Math.max(1, Number(options.rateLimits?.ordersCreate ?? 15)),
    licenseVerify: Math.max(1, Number(options.rateLimits?.licenseVerify ?? 60)),
    orderPoll: Math.max(1, Number(options.rateLimits?.orderPoll ?? 120)),
    invoiceRequest: Math.max(1, Number(options.rateLimits?.invoiceRequest ?? 15)),
    adminAuthFail: Math.max(1, Number(options.rateLimits?.adminAuthFail ?? 20)),
    webhooks: Math.max(1, Number(options.rateLimits?.webhooks ?? 120)),
    seats: Math.max(1, Number(options.rateLimits?.seats ?? 120)),
    crl: Math.max(1, Number(options.rateLimits?.crl ?? 120)),
    selfServiceRequestIp: Math.max(1, Number(options.rateLimits?.selfServiceRequestIp ?? 10)),
    selfServiceRequestEmail: Math.max(1, Number(options.rateLimits?.selfServiceRequestEmail ?? 5)),
    selfServiceVerifyIp: Math.max(1, Number(options.rateLimits?.selfServiceVerifyIp ?? 20)),
    selfServiceVerifyEmail: Math.max(1, Number(options.rateLimits?.selfServiceVerifyEmail ?? 10)),
  };
  const MAX_RATE_BUCKETS = 20_000;
  const MAX_ENTERPRISE_DEVICES = 2_000;
  const MAX_UNPAID_ORDERS = 5_000;
  const WEBHOOK_REPLAY_TTL_MS = 24 * 60 * 60 * 1000;
  const LAST_SEEN_PERSIST_INTERVAL_MS = 15 * 60 * 1000;
  const EXPIRED_ORDER_RETENTION_MS = 2 * 60 * 60 * 1000;
  const rateBuckets = new Map();
  const refundInFlight = new Set();
  const pendingEmails = new Set();

  function dispatchEmailAsync(promiseFactory) {
    const p = Promise.resolve()
      .then(promiseFactory)
      .catch((err) => {
        console.error('[cleardiff-license-server] Async email delivery failed:', err?.message || err);
        return { ok: false, delivered: false, status: 'failed', error: String(err?.message || err) };
      })
      .finally(() => {
        pendingEmails.delete(p);
      });
    pendingEmails.add(p);
    return p;
  }

  async function flushPendingEmails() {
    while (pendingEmails.size > 0) {
      await Promise.allSettled(Array.from(pendingEmails));
    }
  }

  const storage = createLedgerStorage(
    {
      dataDir,
      backend: options.storageBackend ?? process.env.CLEARDIFF_STORAGE_BACKEND,
      dbFileName: options.dbFileName,
      jsonFileName: options.jsonFileName,
      legacyJsonNames: options.legacyJsonNames,
      forceJsonFallback: options.forceJsonFallback === true,
    },
    process.env,
  );
  const ledger = storage.loadLedgerSnapshot();

  function markWebhookEventSeen(eventKey, provider = '') {
    if (!eventKey) return false;
    return storage.markWebhookEventSeen(eventKey, provider, WEBHOOK_REPLAY_TTL_MS, Date.now());
  }

  function isTrustedProxySocket(remoteAddr) {
    const raw = String(remoteAddr || '').trim();
    if (!raw) return false;
    const addr = raw.startsWith('::ffff:') ? raw.slice(7) : raw;
    return (
      addr === '127.0.0.1' ||
      addr === '::1' ||
      addr.startsWith('10.') ||
      addr.startsWith('192.168.') ||
      /^172\.(1[6-9]|2\d|3[01])\./.test(addr)
    );
  }

  function normalizeIpCandidate(raw) {
    const trimmed = String(raw || '').trim();
    if (!trimmed) return '';
    const stripped = trimmed.startsWith('::ffff:') ? trimmed.slice(7) : trimmed;
    return net.isIP(stripped) !== 0 ? stripped : '';
  }

  function getClientIp(req) {
    const remote = String(req.socket?.remoteAddress || 'unknown');
    if (isTrustedProxySocket(remote)) {
      const xReal = normalizeIpCandidate(req.headers['x-real-ip']);
      if (xReal && !isTrustedProxySocket(xReal)) return xReal;
      const xffRaw = String(req.headers['x-forwarded-for'] || '');
      if (xffRaw) {
        const parts = xffRaw.split(',');
        let fallbackIp = '';
        for (let i = parts.length - 1; i >= 0; i -= 1) {
          const cand = normalizeIpCandidate(parts[i]);
          if (!cand) continue;
          if (!fallbackIp) fallbackIp = cand;
          if (!isTrustedProxySocket(cand)) return cand;
        }
        if (fallbackIp) return fallbackIp;
      }
      if (xReal) return xReal;
    }
    return normalizeIpCandidate(remote) || remote;
  }

  function isRateLimitSaturated(bucketName, req, limit) {
    if (options.disableRateLimit === true) return { saturated: false, retryAfterSecs: 0 };
    const ip = getClientIp(req);
    const key = `${bucketName}:${ip}`;
    const existing = rateBuckets.get(key);
    if (!existing || existing.length < limit) return { saturated: false, retryAfterSecs: 0 };
    const now = Date.now();
    const cutoff = now - rateLimitConfig.windowMs;
    const arr = existing.filter((ts) => ts > cutoff);
    if (arr.length >= limit) {
      const oldest = arr[0] || now;
      const retryAfterSecs = Math.max(1, Math.ceil((oldest + rateLimitConfig.windowMs - now) / 1000));
      rateBuckets.delete(key);
      rateBuckets.set(key, arr);
      return { saturated: true, retryAfterSecs };
    }
    if (arr.length > 0) {
      rateBuckets.set(key, arr);
    } else {
      rateBuckets.delete(key);
    }
    return { saturated: false, retryAfterSecs: 0 };
  }

  function checkRateLimitByKey(bucketName, identityKey, limit) {
    if (options.disableRateLimit === true) return { allowed: true, retryAfterSecs: 0 };
    const key = `${bucketName}:${String(identityKey || 'unknown')}`;
    const now = Date.now();
    const cutoff = now - rateLimitConfig.windowMs;
    const existing = rateBuckets.get(key);
    const arr = existing ? existing.filter((ts) => ts > cutoff) : [];
    if (arr.length >= limit) {
      const oldest = arr[0] || now;
      const retryAfterSecs = Math.max(1, Math.ceil((oldest + rateLimitConfig.windowMs - now) / 1000));
      rateBuckets.delete(key);
      rateBuckets.set(key, arr);
      return { allowed: false, retryAfterSecs };
    }
    arr.push(now);
    rateBuckets.delete(key);
    rateBuckets.set(key, arr);
    // O(1) LRU eviction prevents O(N) per-request full-map scan DoS and bounds memory strictly.
    while (rateBuckets.size > MAX_RATE_BUCKETS) {
      const oldestKey = rateBuckets.keys().next().value;
      if (oldestKey === undefined) break;
      rateBuckets.delete(oldestKey);
    }
    return { allowed: true, retryAfterSecs: 0 };
  }

  function checkRateLimit(bucketName, req, limit) {
    return checkRateLimitByKey(bucketName, getClientIp(req), limit);
  }

  // O(1) secondary lookup indices for licenses & counts (avoids O(L) scans).
  const licenseByCode = new Map();
  const licenseByIdUpper = new Map();
  const licenseByToken = new Map();
  const unpaidOrderIds = new Set();
  let ordersCount = Object.keys(ledger.orders).length;
  let licensesCount = Object.keys(ledger.licenses).length;

  function setOrder(orderId, order) {
    const existed = safeGet(ledger.orders, orderId) !== undefined;
    if (safeSet(ledger.orders, orderId, order)) {
      if (!existed) ordersCount += 1;
      if (order.status === 'pending' || order.status === 'expired') {
        unpaidOrderIds.add(orderId);
      } else {
        unpaidOrderIds.delete(orderId);
      }
      storage.upsertOrder(order);
    }
  }

  function saveOrder(order) {
    if (!order || !order.orderId) return;
    if (order.status === 'pending' || order.status === 'expired') {
      unpaidOrderIds.add(order.orderId);
    } else {
      unpaidOrderIds.delete(order.orderId);
    }
    storage.upsertOrder(order);
  }

  function deleteOrder(orderId) {
    if (safeDel(ledger.orders, orderId)) {
      ordersCount = Math.max(0, ordersCount - 1);
      unpaidOrderIds.delete(orderId);
      storage.deleteOrder(orderId);
      return true;
    }
    return false;
  }

  function setLicense(licenseId, lic) {
    const existed = safeGet(ledger.licenses, licenseId) !== undefined;
    if (safeSet(ledger.licenses, licenseId, lic)) {
      if (!existed) licensesCount += 1;
      indexLicense(lic);
      storage.upsertLicenseWithDevices(lic);
    }
  }

  function saveLicense(lic) {
    if (!lic || !lic.licenseId) return;
    indexLicense(lic);
    storage.upsertLicense(lic);
  }

  function saveDevice(lic, machineId, devRec) {
    if (!lic || !lic.licenseId || !machineId || !devRec) return;
    if (!lic.devices || typeof lic.devices !== 'object' || Array.isArray(lic.devices)) {
      lic.devices = Object.create(null);
    }
    if (safeSet(lic.devices, machineId, devRec)) {
      storage.upsertDevice(lic.licenseId, machineId, devRec);
    }
  }

  function removeDevice(lic, machineId) {
    if (!lic || !lic.licenseId || !machineId) return false;
    const existed = Boolean(lic.devices && safeDel(lic.devices, machineId));
    if (existed) {
      storage.deleteDevice(lic.licenseId, machineId);
    }
    return existed;
  }

  function clearLicenseDevices(lic) {
    if (!lic || !lic.licenseId) return;
    lic.devices = Object.create(null);
    storage.clearDevices(lic.licenseId);
  }

  function saveSeatLease(licenseId, deviceId, leaseRec) {
    const pool = getOrCreateSeatPool(licenseId);
    if (safeSet(pool, deviceId, leaseRec)) {
      storage.upsertSeatLease(licenseId, deviceId, leaseRec);
    }
  }

  function removeSeatLease(licenseId, deviceId) {
    const pool = safeGet(ledger.seatLeases, licenseId);
    const existed = Boolean(pool && safeDel(pool, deviceId));
    if (existed) {
      storage.deleteSeatLease(licenseId, deviceId);
      if (Object.keys(pool).length === 0) {
        safeDel(ledger.seatLeases, licenseId);
      }
    }
    return existed;
  }

  function removeSeatPool(licenseId) {
    const existed = safeDel(ledger.seatLeases, licenseId);
    if (existed) {
      storage.deleteSeatPool(licenseId);
    }
    return existed;
  }

  function saveInvoice(orderId, invRec) {
    if (safeSet(ledger.invoices, orderId, invRec)) {
      storage.upsertInvoice(orderId, invRec);
    }
  }

  function removeInvoice(orderId) {
    if (safeDel(ledger.invoices, orderId)) {
      storage.deleteInvoice(orderId);
      return true;
    }
    return false;
  }

  function saveRefund(orderId, refundRec) {
    if (safeSet(ledger.refunds, orderId, refundRec)) {
      storage.upsertRefund(orderId, refundRec);
    }
  }

  function indexLicense(lic) {
    if (!lic || !lic.licenseId) return;
    if (lic.devices && typeof lic.devices === 'object' && !Array.isArray(lic.devices)) {
      lic.devices = toNullProto(lic.devices);
    }
    licenseByIdUpper.set(String(lic.licenseId).toUpperCase(), lic);
    if (lic.licenseCode) {
      licenseByCode.set(String(lic.licenseCode).toUpperCase(), lic);
    }
    if (lic.token) {
      licenseByToken.set(String(lic.token), lic);
    }
  }
  function findLicenseBySecretInput(rawInput, normCode) {
    return (
      licenseByCode.get(normCode) ||
      licenseByToken.get(rawInput) ||
      null
    );
  }
  for (const [oid, o] of Object.entries(ledger.orders)) {
    if (o && (o.status === 'pending' || o.status === 'expired')) {
      unpaidOrderIds.add(oid);
    }
  }
  for (const lic of Object.values(ledger.licenses)) {
    indexLicense(lic);
  }

  function pruneExpiredUnpaidOrders(now = Date.now(), aggressive = false) {
    let pruned = false;
    for (const oid of Array.from(unpaidOrderIds)) {
      const o = safeGet(ledger.orders, oid);
      if (!o || (o.status !== 'pending' && o.status !== 'expired')) {
        unpaidOrderIds.delete(oid);
        continue;
      }
      const isExpired = o.status === 'expired' || now > Number(o.expiresAt || 0);
      if (isExpired && (aggressive || now - Number(o.createdAt || 0) > EXPIRED_ORDER_RETENTION_MS)) {
        deleteOrder(oid);
        pruned = true;
      }
    }
    return pruned;
  }

  function pruneEnterpriseDevices(licRec) {
    const seats = Number(licRec.payload?.seats ?? 1);
    if (seats > 0 || !licRec.devices) return;
    const keys = Object.keys(licRec.devices);
    if (keys.length <= MAX_ENTERPRISE_DEVICES) return;
    keys.sort((a, b) => Number(licRec.devices[a]?.lastSeenAt || 0) - Number(licRec.devices[b]?.lastSeenAt || 0));
    const excess = keys.length - MAX_ENTERPRISE_DEVICES;
    storage.runTransaction(() => {
      for (let i = 0; i < excess; i++) {
        if (safeDel(licRec.devices, keys[i])) {
          storage.deleteDevice(licRec.licenseId, keys[i]);
        }
      }
    });
  }

  function bumpCrlVersion() {
    if (!ledger.meta || typeof ledger.meta !== 'object') {
      ledger.meta = { crlVersion: 1 };
    }
    const cur = Number(ledger.meta.crlVersion || 1);
    ledger.meta.crlVersion = Number.isSafeInteger(cur) && cur >= 1 ? cur + 1 : 2;
    storage.setMeta('crlVersion', ledger.meta.crlVersion);
  }

  function revokeLicenseInLedger(licenseId, reason, now = Date.now()) {
    if (!licenseId || isUnsafeKey(licenseId)) return;
    storage.runTransaction(() => {
      const revRec = {
        revokedAt: now,
        reason: String(reason || 'revoked'),
      };
      safeSet(ledger.revoked, licenseId, revRec);
      storage.upsertRevocation(licenseId, revRec);
      const lic = safeGet(ledger.licenses, licenseId);
      if (lic) {
        lic.status = 'revoked';
        storage.upsertLicense(lic);
      }
      removeSeatPool(licenseId);
      bumpCrlVersion();
    });
  }

  function unrevokeLicenseInLedger(licenseId) {
    if (!licenseId || isUnsafeKey(licenseId)) return;
    storage.runTransaction(() => {
      const hadRev = safeDel(ledger.revoked, licenseId);
      if (hadRev) {
        storage.deleteRevocation(licenseId);
      }
      const lic = safeGet(ledger.licenses, licenseId);
      if (lic) {
        lic.status = 'active';
        storage.upsertLicense(lic);
      }
      if (hadRev) {
        bumpCrlVersion();
      }
    });
  }

  function maskIdentifier(raw) {
    const s = String(raw || '').trim();
    if (s.length <= 4) return '****';
    return `${s.slice(0, 3)}***${s.slice(-2)}`;
  }

  function redactSeatLeaseSummary(lease) {
    return {
      deviceIdRedacted: maskIdentifier(lease.deviceId),
      deviceName: String(lease.deviceName || 'Device').slice(0, 32),
      mode: lease.mode === 'fixed' ? 'fixed' : 'floating',
      appVersion: String(lease.appVersion || '').slice(0, 32),
      issuedAt: Number(lease.issuedAt || 0),
      lastHeartbeatAt: Number(lease.lastHeartbeatAt || 0),
      expiresAt: Number(lease.expiresAt || 0),
    };
  }

  function formatAdminSeatLease(lease) {
    return {
      leaseId: lease.leaseId,
      deviceId: lease.deviceId,
      deviceIdRedacted: maskIdentifier(lease.deviceId),
      deviceName: String(lease.deviceName || 'Device').slice(0, 80),
      mode: lease.mode === 'fixed' ? 'fixed' : 'floating',
      appVersion: String(lease.appVersion || '').slice(0, 32),
      issuedAt: Number(lease.issuedAt || 0),
      lastHeartbeatAt: Number(lease.lastHeartbeatAt || 0),
      expiresAt: Number(lease.expiresAt || 0),
      heartbeatIntervalSec: Number(lease.heartbeatIntervalSec || 0),
    };
  }

  function getOrCreateSeatPool(licenseId) {
    let pool = safeGet(ledger.seatLeases, licenseId);
    if (!pool || typeof pool !== 'object' || Array.isArray(pool)) {
      pool = Object.create(null);
      safeSet(ledger.seatLeases, licenseId, pool);
    }
    return pool;
  }

  function sweepStaleSeatLeases(now = Date.now(), onlyLicenseId = null) {
    let changed = false;
    const targetIds = onlyLicenseId ? [onlyLicenseId] : Object.keys(ledger.seatLeases);
    for (const lid of targetIds) {
      const pool = safeGet(ledger.seatLeases, lid);
      if (!pool || typeof pool !== 'object') continue;
      if (safeGet(ledger.revoked, lid)) {
        removeSeatPool(lid);
        changed = true;
        continue;
      }
      for (const [devId, lease] of Object.entries(pool)) {
        const exp = Number(lease?.expiresAt || 0);
        if (!lease || (lease.mode === 'floating' && exp > 0 && now >= exp)) {
          if (safeDel(pool, devId)) {
            storage.deleteSeatLease(lid, devId);
            changed = true;
          }
        }
      }
      if (Object.keys(pool).length === 0) {
        safeDel(ledger.seatLeases, lid);
        changed = true;
      }
    }
    return changed;
  }

  function pruneEnterpriseSeatPool(licenseId, pool, seatsTotal) {
    if (seatsTotal > 0 || !pool) return;
    const keys = Object.keys(pool);
    if (keys.length <= MAX_ENTERPRISE_DEVICES) return;
    keys.sort(
      (a, b) =>
        Number(pool[a]?.lastHeartbeatAt || pool[a]?.issuedAt || 0) -
        Number(pool[b]?.lastHeartbeatAt || pool[b]?.issuedAt || 0),
    );
    const excess = keys.length - MAX_ENTERPRISE_DEVICES;
    storage.runTransaction(() => {
      for (let i = 0; i < excess; i += 1) {
        if (safeDel(pool, keys[i])) {
          storage.deleteSeatLease(licenseId, keys[i]);
        }
      }
    });
  }

  function resolveLicenseFromSeatInput(rawToken, rawCode, now = Date.now()) {
    const tok = String(rawToken || '').trim();
    const code = String(rawCode || '').trim();
    if (!tok && !code) {
      return { ok: false, statusCode: 400, error: 'LICENSE_REQUIRED', message: '请提供 licenseToken 或 activationCode' };
    }
    if (tok) {
      const chk = verifyLicenseToken(tok, publicKeyObj, now);
      if (!chk.payload) {
        return { ok: false, statusCode: 401, error: 'INVALID_LICENSE', message: chk.error || '授权令牌签名无效' };
      }
      const licenseId = String(chk.payload.licenseId || '').trim();
      if (!licenseId || isUnsafeKey(licenseId)) {
        return { ok: false, statusCode: 400, error: 'INVALID_LICENSE', message: '授权缺少有效 licenseId' };
      }
      const lic = safeGet(ledger.licenses, licenseId) || null;
      const revRec = safeGet(ledger.revoked, licenseId) || null;
      if (revRec || lic?.status === 'revoked') {
        return {
          ok: false,
          statusCode: 403,
          error: 'LICENSE_REVOKED',
          message: revRec?.reason || '该授权已被吊销',
        };
      }
      const effectivePayload = lic?.payload || chk.payload;
      const exp = Number(effectivePayload.expiresAt || 0);
      if (chk.expired || (exp > 0 && now > exp)) {
        return { ok: false, statusCode: 403, error: 'LICENSE_EXPIRED', message: '该授权已过期' };
      }
      return { ok: true, licenseId, payload: effectivePayload, lic };
    }

    const normCode = code.toUpperCase().replace(/[^A-Z0-9-]/g, '');
    const lic = findLicenseBySecretInput(code, normCode);
    if (!lic) {
      return { ok: false, statusCode: 404, error: 'LICENSE_NOT_FOUND', message: '激活码不存在' };
    }
    const revRec = safeGet(ledger.revoked, lic.licenseId) || null;
    if (revRec || lic.status === 'revoked') {
      return {
        ok: false,
        statusCode: 403,
        error: 'LICENSE_REVOKED',
        message: revRec?.reason || '该激活码已被吊销',
      };
    }
    const exp = Number(lic.payload?.expiresAt || 0);
    if (exp > 0 && now > exp) {
      return { ok: false, statusCode: 403, error: 'LICENSE_EXPIRED', message: '该授权已过期' };
    }
    return { ok: true, licenseId: lic.licenseId, payload: lic.payload, lic };
  }

  function extractLicenseTokenHeader(req) {
    const direct = String(req.headers['x-license-token'] || req.headers['x-cleardiff-license'] || '').trim();
    if (direct) return direct;
    const auth = String(req.headers.authorization || '').trim();
    if (auth.startsWith('License ')) return auth.slice(8).trim();
    if (auth.startsWith('Bearer ')) {
      const candidate = auth.slice(7).trim();
      if (candidate.startsWith(`${LICENSE_PREFIX}.`)) return candidate;
    }
    return '';
  }

  let serverClosed = false;

  async function flushLedger() {
    await flushPendingEmails();
    await storage.flush();
  }

  function cleanupResourcesSync() {
    if (serverClosed) return;
    serverClosed = true;
    clearInterval(maintenanceTimer);
    storage.close();
  }

  // Periodic background maintenance: sweep expired rate buckets, replay cache, recovery codes & expired unpaid orders.
  const maintenanceTimer = setInterval(() => {
    const now = Date.now();
    const cutoff = now - rateLimitConfig.windowMs;
    for (const [k, v] of rateBuckets.entries()) {
      if (!v.length || v[v.length - 1] <= cutoff) {
        rateBuckets.delete(k);
      }
    }
    storage.pruneExpiredWebhookEvents(now);
    storage.pruneExpiredRecoveryCodes(now);
    pruneExpiredUnpaidOrders(now, false);
    sweepStaleSeatLeases(now);
  }, 30_000);
  if (typeof maintenanceTimer.unref === 'function') {
    maintenanceTimer.unref();
  }

  function isAdminAuthorized(req) {
    if (!adminToken) return false;
    const auth = String(req.headers.authorization || '').trim();
    if (!auth.startsWith('Bearer ')) return false;
    return timingSafeStrEqual(auth.slice(7).trim(), adminToken);
  }

  function hashRecoveryCode(emailNorm, code) {
    return crypto.createHash('sha256').update(`${emailNorm}:${code}`, 'utf8').digest('hex');
  }

  function verifyRecoveryCodeForEmail(emailNorm, rawCode, now = Date.now()) {
    const code = String(rawCode || '').trim();
    if (!/^\d{6}$/.test(code)) {
      return { ok: false, statusCode: 400, error: 'INVALID_CODE_FORMAT', message: '请输入 6 位数字验证码' };
    }
    const rec = storage.getLatestRecoveryCode(emailNorm);
    if (!rec || rec.consumedAt > 0) {
      return {
        ok: false,
        statusCode: 401,
        error: 'INVALID_OR_EXPIRED_CODE',
        message: '验证码无效或已使用，请重新获取 / Invalid or already used recovery code',
      };
    }
    if (now > rec.expiresAt) {
      return {
        ok: false,
        statusCode: 401,
        error: 'CODE_EXPIRED',
        message: '验证码已过期，请重新获取 / Recovery code has expired',
      };
    }
    if (rec.attempts >= rec.maxAttempts) {
      return {
        ok: false,
        statusCode: 429,
        error: 'CODE_ATTEMPTS_EXCEEDED',
        message: '验证码尝试次数已达上限，请重新获取 / Maximum verification attempts exceeded',
      };
    }
    const candidateHash = hashRecoveryCode(emailNorm, code);
    if (!timingSafeStrEqual(candidateHash, rec.codeHash)) {
      storage.incrementRecoveryCodeAttempts(rec.codeId);
      const nextAttempts = rec.attempts + 1;
      const remainingAttempts = Math.max(0, rec.maxAttempts - nextAttempts);
      return {
        ok: false,
        statusCode: remainingAttempts === 0 ? 429 : 401,
        error: remainingAttempts === 0 ? 'CODE_ATTEMPTS_EXCEEDED' : 'INVALID_CODE',
        message:
          remainingAttempts === 0
            ? '验证码错误次数已达上限，请重新获取'
            : '验证码不正确，请核对后重试',
        remainingAttempts,
      };
    }
    return { ok: true, record: rec };
  }

  function findOwnedLicensesForEmail(emailNorm) {
    const seenIds = new Set();
    const result = [];
    for (const rowLic of storage.findLicensesByEmail(emailNorm)) {
      const live = safeGet(ledger.licenses, rowLic.licenseId) || rowLic;
      if (live && !seenIds.has(live.licenseId)) {
        seenIds.add(live.licenseId);
        result.push(live);
      }
    }
    for (const lic of Object.values(ledger.licenses)) {
      if (!lic || seenIds.has(lic.licenseId)) continue;
      const licEmail = String(lic.payload?.email || lic.email || '').trim().toLowerCase();
      const ord = lic.orderId ? safeGet(ledger.orders, lic.orderId) : null;
      const ordEmail = String(ord?.contactEmail || '').trim().toLowerCase();
      if (licEmail === emailNorm || ordEmail === emailNorm) {
        seenIds.add(lic.licenseId);
        result.push(lic);
      }
    }
    return result.sort((a, b) => Number(b.createdAt || 0) - Number(a.createdAt || 0));
  }

  function isLicenseOwnedByEmail(lic, emailNorm) {
    if (!lic || !emailNorm) return false;
    const licEmail = String(lic.payload?.email || lic.email || '').trim().toLowerCase();
    if (licEmail === emailNorm) return true;
    const ord = lic.orderId ? safeGet(ledger.orders, lic.orderId) : null;
    return String(ord?.contactEmail || '').trim().toLowerCase() === emailNorm;
  }

  function findOrderByGatewayReference(orderIdHint, sessionIdHint, tradeNoHint) {
    if (orderIdHint) {
      const direct = safeGet(ledger.orders, String(orderIdHint).trim());
      if (direct) return direct;
    }
    if (sessionIdHint) {
      const fromStorage = storage.findOrderByGatewaySessionId(String(sessionIdHint).trim());
      if (fromStorage?.orderId) {
        return safeGet(ledger.orders, fromStorage.orderId) || fromStorage;
      }
    }
    if (tradeNoHint) {
      const fromStorage = storage.findOrderByGatewayTradeNo(String(tradeNoHint).trim());
      if (fromStorage?.orderId) {
        return safeGet(ledger.orders, fromStorage.orderId) || fromStorage;
      }
    }
    return null;
  }

  function mintCertificateForOrder(order, nowMs = Date.now()) {
    const existingLic = order.licenseId ? safeGet(ledger.licenses, order.licenseId) : null;
    if (existingLic) {
      return existingLic;
    }
    const plan = PLANS_BY_ID.get(order.planId);
    if (!plan) throw new Error(`Unknown plan ${order.planId}`);

    let edition = plan.edition;
    let productId = plan.productId;
    let expiresAt = 0;
    let seats = plan.defaultSeats;
    let autoUpgradedToLifetime = false;

    if (plan.edition === 'proYearly') {
      const qtyYears = Math.max(1, Math.min(3, Number(order.quantity || 1)));
      if (qtyYears >= AUTO_UPGRADE_LIFETIME_YEARS) {
        edition = 'proLifetime';
        productId = 'cn.fwpt.cleardiff.pro.lifetime';
        expiresAt = 0;
        autoUpgradedToLifetime = true;
      } else {
        expiresAt = nowMs + qtyYears * YEAR_MS;
      }
    } else if (plan.edition === 'team') {
      seats = Math.max(1, Math.min(200, Number(order.quantity || 1)));
    }

    const licenseId = randomId('CD-LIC', 5);
    const payload = {
      licenseId,
      productId,
      edition,
      licensee: order.licenseeName || order.contactEmail || 'ClearDiff Commercial User',
      email: order.contactEmail || undefined,
      seats,
      issuedAt: nowMs,
      expiresAt,
      maintenanceUntil: nowMs + YEAR_MS,
      features: [...plan.features],
      orderId: order.orderId,
      notes: autoUpgradedToLifetime ? 'Auto-upgraded to Lifetime (3+ years)' : undefined,
    };
    const token = signLicensePayload(payload, privateKeyObj);
    const certificate = buildCdlicEnvelope(token, payload);
    const rec = {
      licenseId,
      orderId: order.orderId,
      devices: Object.create(null),
      status: 'active',
      payload,
      token,
      certificate,
      createdAt: nowMs,
    };

    storage.runTransaction(() => {
      setLicense(licenseId, rec);
      order.status = 'paid';
      order.paidAt = nowMs;
      order.licenseId = licenseId;
      order.licenseToken = token;
      order.certificate = certificate;
      saveOrder(order);
    });

    // Asynchronously email the .cdlic certificate to the customer without blocking webhook response
    if (order.contactEmail && isValidEmailAddress(order.contactEmail)) {
      dispatchEmailAsync(async () => {
        const res = await sendLicenseDeliveryEmail(
          mailerConfig,
          {
            to: order.contactEmail,
            licensee: payload.licensee,
            licenseId,
            licenseCode: rec.licenseCode || '',
            edition: payload.edition,
            orderId: order.orderId,
            certificate,
          },
          mailSenderOptions,
        );
        order.emailDeliveryStatus = res?.status || 'sent';
        if (!serverClosed) {
          saveOrder(order);
        }
        return res;
      });
    }

    return rec;
  }

  function readBody(req) {
    return new Promise((resolve, reject) => {
      const chunks = [];
      let total = 0;
      let settled = false;
      const done = (fn, val) => {
        if (settled) return;
        settled = true;
        fn(val);
      };
      req.on('data', (c) => {
        if (settled) return;
        total += c.length;
        if (total > MAX_BODY_BYTES) {
          req.pause();
          done(reject, Object.assign(new Error('Request body too large'), { statusCode: 413 }));
          return;
        }
        chunks.push(c);
      });
      req.on('end', () => done(resolve, Buffer.concat(chunks).toString('utf8')));
      req.on('aborted', () => done(reject, Object.assign(new Error('Request aborted'), { statusCode: 400 })));
      req.on('error', (err) => done(reject, err));
    });
  }

  function sendJson(res, status, data, extraHeaders = {}) {
    const body = typeof data === 'string' ? data : JSON.stringify(data);
    res.writeHead(status, {
      'Content-Type': 'application/json; charset=utf-8',
      'Cache-Control': 'no-store',
      'X-Content-Type-Options': 'nosniff',
      'X-Frame-Options': 'DENY',
      'Referrer-Policy': 'no-referrer',
      'Content-Security-Policy': "default-src 'none'; frame-ancestors 'none'",
      'Cross-Origin-Resource-Policy': 'same-origin',
      ...extraHeaders,
    });
    res.end(body);
  }

  const ADMIN_ONLY_PATHS = new Set([
    '/api/v1/orders/confirm',
    '/api/v1/license/issue',
    '/api/v1/license/revoke',
  ]);

  function isAdminOnlyRoute(pathname) {
    return pathname.startsWith('/api/v1/admin/') || ADMIN_ONLY_PATHS.has(pathname);
  }

  const server = http.createServer(async (req, res) => {
    try {
      const url = new URL(req.url || '/', 'http://localhost');
      const pathname = url.pathname;
      const method = (req.method || 'GET').toUpperCase();

      if (method === 'OPTIONS') {
        res.writeHead(204);
        res.end();
        return;
      }

      if (isAdminOnlyRoute(pathname)) {
        const sat = isRateLimitSaturated('admin_auth_fail', req, rateLimitConfig.adminAuthFail);
        if (sat.saturated) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many failed admin authentication attempts' },
            { 'Retry-After': String(sat.retryAfterSecs) },
          );
        }
        if (!isAdminAuthorized(req)) {
          const rl = checkRateLimit('admin_auth_fail', req, rateLimitConfig.adminAuthFail);
          if (!rl.allowed) {
            return sendJson(
              res,
              429,
              { ok: false, error: 'Too many failed admin authentication attempts' },
              { 'Retry-After': String(rl.retryAfterSecs) },
            );
          }
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
      }

      if (method === 'GET' && pathname === '/healthz') {
        const storageInfo = storage.getInfo();
        return sendJson(res, 200, {
          ok: true,
          service: 'cleardiff-license-server',
          version: SERVER_VERSION,
          publicKeyHex: pubKeyHex,
          paymentGateways: {
            wechat: wechatReady ? 'wechat_v3' : 'manual',
            alipay: alipayReady ? 'alipay_rsa2' : 'manual',
            stripe: stripeReady ? 'stripe_checkout' : 'manual',
            paddle: paddleReady ? 'paddle_v2' : 'manual',
            paypal: paypalReady ? 'paypal_v2' : 'manual',
          },
          storage: {
            backend: storageInfo.backend,
            walMode: storageInfo.walMode,
          },
          mailer: getMailerMode(mailerConfig),
          supportedCurrencies: SUPPORTED_CURRENCIES,
          einvoice: einvoiceReady ? 'external_api' : 'pending_manual',
          floatingLeaseSec,
          ordersCount,
          licensesCount,
        });
      }

      if (method === 'GET' && pathname === '/api/v1/plans') {
        const currParam = String(url.searchParams.get('currency') || '').trim().toUpperCase();
        if (currParam && currParam !== 'ALL') {
          if (!PLANS_BY_CURRENCY_JSON[currParam]) {
            return sendJson(res, 400, {
              ok: false,
              error: `Unsupported currency '${currParam}'. Supported: ${SUPPORTED_CURRENCIES.join(', ')}`,
            });
          }
          return sendJson(res, 200, PLANS_BY_CURRENCY_JSON[currParam], {
            'Cache-Control': 'public, max-age=300',
          });
        }
        return sendJson(res, 200, PLANS_RESPONSE_JSON, {
          'Cache-Control': 'public, max-age=300',
        });
      }

      if (method === 'POST' && (pathname === '/api/v1/orders/create' || pathname === '/api/v1/checkout')) {
        const rl = checkRateLimit('orders_create', req, rateLimitConfig.ordersCreate);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            {
              ok: false,
              error: '请求过于频繁，请稍后重试 / Too many order requests; please retry shortly',
              retryAfterSecs: rl.retryAfterSecs,
            },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const nowCheck = Date.now();
        if (unpaidOrderIds.size >= MAX_UNPAID_ORDERS) {
          pruneExpiredUnpaidOrders(nowCheck, true);
          if (unpaidOrderIds.size >= MAX_UNPAID_ORDERS) {
            return sendJson(res, 503, {
              ok: false,
              error: '当前待支付订单过多，请稍后重试 / Checkout queue busy; please retry shortly',
            });
          }
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const resolvedPlan = resolvePlanWithCurrency(body.planId, body.currency);
        if (resolvedPlan.error) {
          return sendJson(res, 400, { ok: false, error: resolvedPlan.error });
        }
        const plan = resolvedPlan.plan;
        const rawQty = body.quantity === undefined || body.quantity === null || body.quantity === '' ? 1 : Number(body.quantity);
        if (!Number.isFinite(rawQty) || !Number.isInteger(rawQty) || rawQty < plan.minQty || rawQty > plan.maxQty) {
          return sendJson(res, 400, {
            ok: false,
            error: `购买数量必须为 ${plan.minQty}~${plan.maxQty} 之间的整数 / Invalid quantity`,
          });
        }
        const qty = rawQty;
        const defaultMethod = plan.currency === 'CNY' ? 'wechat' : 'stripe';
        const payChannel = String(
          body.paymentMethod || body.payChannel || body.channel || defaultMethod,
        )
          .trim()
          .toLowerCase();
        if (!SUPPORTED_PAYMENT_METHODS.includes(payChannel)) {
          return sendJson(res, 400, {
            ok: false,
            error: `不支持的支付渠道 '${payChannel}' / Supported payment methods: ${SUPPORTED_PAYMENT_METHODS.join(', ')}`,
          });
        }
        if ((payChannel === 'wechat' || payChannel === 'alipay') && plan.currency !== 'CNY') {
          return sendJson(res, 400, {
            ok: false,
            error: '微信/支付宝仅支持人民币 (CNY) 方案 / WeChat & Alipay support CNY plans only',
          });
        }
        if ((payChannel === 'paddle' || payChannel === 'paypal') && plan.currency === 'CNY') {
          return sendJson(res, 400, {
            ok: false,
            error: `${payChannel} 仅支持 USD/EUR 国际方案 / ${payChannel} supports USD/EUR plans only`,
          });
        }
        const licenseeName = String(body.licenseeName || body.licensee || '').trim().slice(0, 120);
        const contactEmail = String(body.contactEmail || body.email || '').trim().slice(0, 120);
        if (!licenseeName && !contactEmail) {
          return sendJson(res, 400, { ok: false, error: '请填写授权持有人姓名/企业名称或接收邮箱' });
        }
        if (contactEmail && !isValidEmailAddress(contactEmail)) {
          return sendJson(res, 400, { ok: false, error: '联系邮箱格式无效 / Invalid contactEmail format' });
        }
        const now = Date.now();
        const orderId = randomId('CDORD', 5);
        const guestToken = crypto.randomBytes(24).toString('base64url');
        const amountMinor = Number(plan.priceMinor ?? plan.priceFen) * qty;
        const order = {
          orderId,
          guestToken,
          planId: plan.planId,
          planName: plan.name,
          currency: plan.currency,
          quantity: qty,
          amountFen: amountMinor,
          amountMinor,
          payChannel,
          paymentMethod: payChannel,
          licenseeName: licenseeName || contactEmail,
          contactEmail,
          status: 'pending',
          createdAt: now,
          expiresAt: now + ORDER_TTL_MS,
          paidAt: 0,
          gatewaySessionId: null,
          gatewayTradeNo: '',
          checkoutUrl: null,
          licenseId: null,
          licenseToken: null,
          certificate: null,
        };
        let paymentInfo = {
          mode: payChannel === 'wechat' || payChannel === 'alipay' ? 'manual_qr' : 'manual_checkout',
          channel: payChannel,
          provider: payChannel,
          currency: plan.currency,
          amountMinor,
          qrCodeUrl: null,
          checkoutUrl: null,
        };
        if (payChannel === 'wechat' && wechatReady) {
          const wcRes = await createWechatNativeOrder(order, gateways.wechat, fetchImpl);
          paymentInfo = { mode: 'official_api', channel: 'wechat', provider: 'wechat', currency: 'CNY', amountMinor, qrCodeUrl: wcRes.codeUrl };
        } else if (payChannel === 'alipay' && alipayReady) {
          const aliRes = await createAlipayPrecreateOrder(order, gateways.alipay, fetchImpl);
          paymentInfo = { mode: 'official_api', channel: 'alipay', provider: 'alipay', currency: 'CNY', amountMinor, qrCodeUrl: aliRes.qrCode };
        } else if (payChannel === 'stripe' && gateways.stripe.secretKey) {
          const stRes = await createStripeCheckoutSession(order, gateways.stripe, fetchImpl);
          order.gatewaySessionId = stRes.sessionId;
          order.checkoutUrl = stRes.checkoutUrl;
          paymentInfo = {
            mode: 'official_api',
            channel: 'stripe',
            provider: 'stripe',
            currency: plan.currency,
            amountMinor,
            sessionId: stRes.sessionId,
            checkoutUrl: stRes.checkoutUrl,
          };
        } else if (payChannel === 'paddle' && gateways.paddle.apiKey) {
          const pdRes = await createPaddleTransaction(order, gateways.paddle, fetchImpl);
          order.gatewaySessionId = pdRes.transactionId;
          order.checkoutUrl = pdRes.checkoutUrl;
          paymentInfo = {
            mode: 'official_api',
            channel: 'paddle',
            provider: 'paddle',
            currency: plan.currency,
            amountMinor,
            transactionId: pdRes.transactionId,
            checkoutUrl: pdRes.checkoutUrl,
          };
        } else if (payChannel === 'paypal' && paypalReady) {
          const ppRes = await createPayPalOrder(order, gateways.paypal, fetchImpl);
          order.gatewaySessionId = ppRes.paypalOrderId;
          order.checkoutUrl = ppRes.approveUrl;
          paymentInfo = {
            mode: 'official_api',
            channel: 'paypal',
            provider: 'paypal',
            currency: plan.currency,
            amountMinor,
            paypalOrderId: ppRes.paypalOrderId,
            approveUrl: ppRes.approveUrl,
            checkoutUrl: ppRes.approveUrl,
          };
        }
        order.paymentMode = paymentInfo.mode;
        order.qrCodeUrl = paymentInfo.qrCodeUrl || null;
        setOrder(orderId, order);
        return sendJson(res, 201, {
          ok: true,
          order: {
            orderId: order.orderId,
            planId: order.planId,
            planName: order.planName,
            currency: order.currency,
            quantity: order.quantity,
            amountFen: order.amountFen,
            amountMinor: order.amountMinor,
            payChannel: order.payChannel,
            paymentMethod: order.paymentMethod,
            licenseeName: order.licenseeName,
            contactEmail: order.contactEmail,
            status: order.status,
            gatewaySessionId: order.gatewaySessionId,
            checkoutUrl: order.checkoutUrl,
            createdAt: order.createdAt,
            expiresAt: order.expiresAt,
          },
          payment: paymentInfo,
          orderToken: guestToken,
        });
      }

      // PayPal Return Capture Endpoint (authenticated via X-Order-Token or Admin Bearer)
      if (method === 'POST' && pathname === '/api/v1/checkout/paypal/capture') {
        const rl = checkRateLimit('orders_create', req, rateLimitConfig.ordersCreate);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many capture requests', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        if (!paypalReady) {
          return sendJson(res, 503, { ok: false, error: 'PayPal gateway is not configured' });
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const orderId = String(body.orderId || '').trim();
        const order = safeGet(ledger.orders, orderId);
        if (!order) {
          return sendJson(res, 404, { ok: false, error: 'Order not found' });
        }
        const headerToken = String(req.headers['x-order-token'] || body.orderToken || '').trim();
        if (!isAdminAuthorized(req) && !timingSafeStrEqual(headerToken, order.guestToken)) {
          return sendJson(res, 403, { ok: false, error: 'Unauthorized order token' });
        }
        if (order.payChannel !== 'paypal') {
          return sendJson(res, 400, { ok: false, error: 'Order payment method is not PayPal' });
        }
        if (order.status === 'refunded' || order.status === 'cancelled') {
          return sendJson(res, 409, { ok: false, error: `Cannot capture ${order.status} order` });
        }
        const paypalOrderId = String(body.paypalOrderId || order.gatewaySessionId || '').trim();
        if (!paypalOrderId) {
          return sendJson(res, 400, { ok: false, error: 'paypalOrderId is required' });
        }
        if (order.gatewaySessionId && paypalOrderId !== order.gatewaySessionId) {
          return sendJson(res, 400, { ok: false, error: 'paypalOrderId does not match order session' });
        }
        const cap = await capturePayPalOrder(paypalOrderId, gateways.paypal, fetchImpl);
        if (cap.status !== 'COMPLETED') {
          return sendJson(res, 409, { ok: false, error: `PayPal capture status is ${cap.status || 'UNKNOWN'}` });
        }
        const expectedCurrency = String(order.currency || 'USD').toUpperCase();
        const expectedMinor = Number(order.amountMinor ?? order.amountFen);
        if (cap.currency !== expectedCurrency || cap.amountMinor !== expectedMinor) {
          return sendJson(res, 400, {
            ok: false,
            error: `PayPal captured currency/amount mismatch (expected ${expectedCurrency} ${expectedMinor}, got ${cap.currency} ${cap.amountMinor})`,
          });
        }
        if (cap.customId && cap.customId !== order.orderId) {
          return sendJson(res, 400, { ok: false, error: 'PayPal capture custom_id mismatch' });
        }
        order.gatewayTradeNo = cap.captureId || cap.paypalOrderId;
        const rec = mintCertificateForOrder(order);
        return sendJson(res, 200, {
          ok: true,
          orderId: order.orderId,
          status: 'paid',
          currency: expectedCurrency,
          amountMinor: expectedMinor,
          licenseId: rec.licenseId,
          licenseToken: rec.token,
          certificate: rec.certificate,
          capture: {
            paypalOrderId: cap.paypalOrderId,
            captureId: cap.captureId,
            status: cap.status,
          },
        });
      }

      const orderMatch = pathname.match(/^\/api\/v1\/orders\/([A-Za-z0-9_-]+)$/);
      if (method === 'GET' && orderMatch) {
        const rl = checkRateLimit('order_poll', req, rateLimitConfig.orderPoll);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many poll requests', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const orderId = orderMatch[1];
        const order = safeGet(ledger.orders, orderId);
        if (!order) {
          return sendJson(res, 404, { ok: false, error: '订单不存在' });
        }
        const headerToken = String(req.headers['x-order-token'] || '').trim();
        if (!isAdminAuthorized(req) && !timingSafeStrEqual(headerToken, order.guestToken)) {
          return sendJson(res, 403, { ok: false, error: '无权查看此订单' });
        }
        if (order.status === 'pending' && Date.now() > order.expiresAt) {
          order.status = 'expired';
          saveOrder(order);
        }
        return sendJson(res, 200, {
          ok: true,
          order: {
            orderId: order.orderId,
            planId: order.planId,
            planName: order.planName,
            currency: order.currency || 'CNY',
            quantity: order.quantity,
            amountFen: order.amountFen,
            amountMinor: order.amountMinor ?? order.amountFen,
            payChannel: order.payChannel,
            paymentMethod: order.paymentMethod || order.payChannel,
            licenseeName: order.licenseeName,
            contactEmail: order.contactEmail,
            status: order.status,
            createdAt: order.createdAt,
            expiresAt: order.expiresAt,
            paidAt: order.paidAt,
            licenseId: order.licenseId,
            licenseToken: order.status === 'paid' ? order.licenseToken : null,
            certificate: order.status === 'paid' ? order.certificate : null,
          },
        });
      }

      if (method === 'POST' && pathname === '/api/v1/orders/confirm') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const order = safeGet(ledger.orders, String(body.orderId || '').trim());
        if (!order) {
          return sendJson(res, 404, { ok: false, error: 'Order not found' });
        }
        if (order.status === 'refunded' || order.status === 'cancelled') {
          return sendJson(res, 409, { ok: false, error: `Cannot confirm ${order.status} order` });
        }
        const rec = mintCertificateForOrder(order);
        return sendJson(res, 200, {
          ok: true,
          orderId: order.orderId,
          status: order.status,
          licenseId: rec.licenseId,
          licenseToken: rec.token,
          certificate: rec.certificate,
        });
      }

      if (method === 'POST' && pathname === '/api/v1/webhooks/payment') {
        const rl = checkRateLimit('webhook_payment', req, rateLimitConfig.webhooks);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many webhook requests' },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const raw = await readBody(req);
        const sigHeader = String(req.headers['x-cleardiff-signature'] || '').trim();
        const sigValid =
          webhookSecret &&
          sigHeader &&
          timingSafeStrEqual(
            sigHeader,
            crypto.createHmac('sha256', webhookSecret).update(raw, 'utf8').digest('hex'),
          );
        let adminValid = false;
        if (!sigValid && req.headers.authorization) {
          const sat = isRateLimitSaturated('admin_auth_fail', req, rateLimitConfig.adminAuthFail);
          if (sat.saturated) {
            return sendJson(
              res,
              429,
              { ok: false, error: 'Too many failed admin authentication attempts' },
              { 'Retry-After': String(sat.retryAfterSecs) },
            );
          }
          adminValid = isAdminAuthorized(req);
          if (!adminValid) {
            checkRateLimit('admin_auth_fail', req, rateLimitConfig.adminAuthFail);
          }
        }
        if (!sigValid && !adminValid) {
          return sendJson(res, 401, { ok: false, error: 'Invalid webhook signature' });
        }
        const tsHeader = String(req.headers['x-cleardiff-timestamp'] || '').trim();
        if (tsHeader) {
          const tsSecs = Number(tsHeader);
          const nowSecs = Math.floor(Date.now() / 1000);
          if (!Number.isFinite(tsSecs) || Math.abs(nowSecs - tsSecs) > 300) {
            return sendJson(res, 401, { ok: false, error: 'Webhook timestamp expired or invalid' });
          }
        }
        const body = parseJsonObject(raw);
        const event = String(body.event || '').trim().toLowerCase();
        const order = safeGet(ledger.orders, String(body.orderId || '').trim());
        if (!order) {
          return sendJson(res, 404, { ok: false, error: 'Order not found' });
        }
        if (event === 'paid' || event === 'payment.succeeded') {
          if (order.status === 'refunded' || order.status === 'cancelled') {
            return sendJson(res, 409, { ok: false, error: `Order is already ${order.status}` });
          }
          if (
            body.amountFen === undefined ||
            body.amountFen === null ||
            !Number.isInteger(Number(body.amountFen)) ||
            Number(body.amountFen) <= 0 ||
            Number(body.amountFen) !== order.amountFen
          ) {
            return sendJson(res, 400, {
              ok: false,
              error: 'Payment amountFen is required and must strictly match order.amountFen',
            });
          }
          if (body.currency !== undefined && String(body.currency).trim() !== '') {
            const expectedCurrency = String(order.currency || 'CNY').toUpperCase();
            if (String(body.currency).trim().toUpperCase() !== expectedCurrency) {
              return sendJson(res, 400, {
                ok: false,
                error: 'Payment currency mismatch',
              });
            }
          }
          const rec = mintCertificateForOrder(order);
          return sendJson(res, 200, {
            ok: true,
            orderId: order.orderId,
            status: 'paid',
            licenseId: rec.licenseId,
          });
        }
        if (event === 'refunded' || event === 'payment.refunded') {
          storage.runTransaction(() => {
            order.status = 'refunded';
            saveOrder(order);
            if (order.licenseId) {
              revokeLicenseInLedger(order.licenseId, String(body.reason || 'refund'));
            }
          });
          return sendJson(res, 200, { ok: true, orderId: order.orderId, status: 'refunded' });
        }
        return sendJson(res, 400, { ok: false, error: `Unsupported event '${event}'` });
      }

      // Official WeChat Pay APIv3 Webhook (RSA-SHA256 + AEAD_AES_256_GCM)
      if (method === 'POST' && pathname === '/api/v1/webhooks/wechat') {
        const rl = checkRateLimit('webhook_wechat', req, rateLimitConfig.webhooks);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { code: 'FAIL', message: 'Too many webhook requests' },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        if (!wechatReady) {
          return sendJson(res, 503, { code: 'FAIL', message: 'WeChat Pay APIv3 gateway not configured' });
        }
        const raw = await readBody(req);
        const sigCheck = verifyWechatWebhookSignature(req.headers, raw, gateways.wechat);
        if (!sigCheck.ok) {
          return sendJson(res, 401, { code: 'FAIL', message: sigCheck.error });
        }
        const body = parseJsonObject(raw);
        const eventId = String(body.id || '').trim();
        if (eventId && markWebhookEventSeen(`wechat:${eventId}`, 'wechat')) {
          return sendJson(res, 200, { code: 'SUCCESS', message: 'duplicate_ignored' });
        }
        const eventType = String(body.event_type || '').trim();
        let plain;
        try {
          plain = decryptWechatV3Resource(body.resource, gateways.wechat.apiV3Key);
        } catch {
          return sendJson(res, 400, { code: 'FAIL', message: 'Failed to decrypt WeChat payment resource' });
        }
        if (!plain || typeof plain !== 'object' || String(plain.mchid || '').trim() !== gateways.wechat.mchId) {
          return sendJson(res, 400, { code: 'FAIL', message: 'Merchant ID mismatch' });
        }
        const orderId = String(plain.out_trade_no || '').trim();
        const order = safeGet(ledger.orders, orderId);
        if (!order) {
          return sendJson(res, 404, { code: 'FAIL', message: 'Order not found' });
        }
        if (order.payChannel !== 'wechat') {
          return sendJson(res, 400, { code: 'FAIL', message: 'Order payment channel mismatch' });
        }
        if (eventType === 'TRANSACTION.SUCCESS' && plain.trade_state === 'SUCCESS') {
          if (String(plain.appid || '').trim() !== gateways.wechat.appId) {
            return sendJson(res, 400, { code: 'FAIL', message: 'WeChat AppID mismatch' });
          }
          if (order.status === 'refunded' || order.status === 'cancelled') {
            return sendJson(res, 409, { code: 'FAIL', message: `Order is already ${order.status}` });
          }
          const paidFen = Number(plain.amount?.total);
          if (!Number.isInteger(paidFen) || paidFen !== order.amountFen) {
            return sendJson(res, 400, { code: 'FAIL', message: 'WeChat payment amount mismatch' });
          }
          order.gatewayTradeNo = String(plain.transaction_id || '');
          mintCertificateForOrder(order);
          return sendJson(res, 200, { code: 'SUCCESS', message: '成功' });
        }
        if (eventType === 'REFUND.SUCCESS' && plain.refund_status === 'SUCCESS') {
          storage.runTransaction(() => {
            order.status = 'refunded';
            saveOrder(order);
            if (order.licenseId) {
              revokeLicenseInLedger(order.licenseId, 'wechat_refund');
            }
          });
          return sendJson(res, 200, { code: 'SUCCESS', message: '成功' });
        }
        return sendJson(res, 200, { code: 'SUCCESS', message: 'ignored' });
      }

      // Official Alipay OpenAPI RSA2 Async Notification (application/x-www-form-urlencoded)
      if (method === 'POST' && pathname === '/api/v1/webhooks/alipay') {
        const rl = checkRateLimit('webhook_alipay', req, rateLimitConfig.webhooks);
        if (!rl.allowed) {
          res.writeHead(429, {
            'Content-Type': 'text/plain; charset=utf-8',
            'Retry-After': String(rl.retryAfterSecs),
          });
          res.end('fail');
          return;
        }
        if (!alipayReady) {
          res.writeHead(503, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        const raw = await readBody(req);
        const paramsObj = Object.create(null);
        for (const [k, v] of new URLSearchParams(raw).entries()) {
          if (!isUnsafeKey(k)) paramsObj[k] = v;
        }
        if (String(paramsObj.sign_type || '').trim() !== 'RSA2') {
          res.writeHead(400, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        const sigCheck = verifyAlipayRsa2Notify(
          paramsObj,
          gateways.alipay.alipayPublicKeyObj || gateways.alipay.alipayPublicKeyPem,
        );
        if (!sigCheck.ok) {
          res.writeHead(401, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        if (paramsObj.app_id !== gateways.alipay.appId) {
          res.writeHead(400, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        if (gateways.alipay.sellerId && String(paramsObj.seller_id || '').trim() !== gateways.alipay.sellerId) {
          res.writeHead(400, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        if (paramsObj.notify_time) {
          const notifyMs = parseAlipayNotifyTimeMs(paramsObj.notify_time);
          if (notifyMs === null || Math.abs(Date.now() - notifyMs) > 15 * 60 * 1000) {
            res.writeHead(400, { 'Content-Type': 'text/plain; charset=utf-8' });
            res.end('fail');
            return;
          }
        }
        const notifyId = String(paramsObj.notify_id || '').trim();
        if (notifyId && markWebhookEventSeen(`alipay:${notifyId}`, 'alipay')) {
          res.writeHead(200, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('success');
          return;
        }
        const order = safeGet(ledger.orders, String(paramsObj.out_trade_no || '').trim());
        if (!order) {
          res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        if (order.payChannel !== 'alipay') {
          res.writeHead(400, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        const status = String(paramsObj.trade_status || '').trim();
        const paidFen = parseStrictFenFromYuanStr(paramsObj.total_amount);
        if (paidFen === null || paidFen <= 0 || paidFen !== order.amountFen) {
          res.writeHead(400, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        if (status === 'TRADE_SUCCESS' || status === 'TRADE_FINISHED') {
          if (order.status === 'refunded' || order.status === 'cancelled') {
            res.writeHead(409, { 'Content-Type': 'text/plain; charset=utf-8' });
            res.end('fail');
            return;
          }
          order.gatewayTradeNo = String(paramsObj.trade_no || '');
          mintCertificateForOrder(order);
        } else if (status === 'TRADE_CLOSED' && Number(paramsObj.refund_fee || 0) > 0) {
          storage.runTransaction(() => {
            order.status = 'refunded';
            saveOrder(order);
            if (order.licenseId) {
              revokeLicenseInLedger(order.licenseId, 'alipay_refund');
            }
          });
        }
        res.writeHead(200, { 'Content-Type': 'text/plain; charset=utf-8' });
        res.end('success');
        return;
      }

      // Official Stripe Webhook (Stripe-Signature HMAC-SHA256 + ±300s Replay Guard + Strict Amount/Currency Check)
      if (method === 'POST' && pathname === '/api/v1/webhooks/stripe') {
        const rl = checkRateLimit('webhook_stripe', req, rateLimitConfig.webhooks);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many Stripe webhook requests' },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        if (!gateways.stripe.webhookSecret) {
          return sendJson(res, 503, { ok: false, error: 'Stripe webhook secret is not configured' });
        }
        const raw = await readBody(req);
        const sigCheck = verifyStripeWebhookSignature(
          raw,
          req.headers['stripe-signature'],
          gateways.stripe.webhookSecret,
        );
        if (!sigCheck.ok) {
          return sendJson(res, 401, { ok: false, error: sigCheck.error });
        }
        const body = parseJsonObject(raw);
        const eventId = String(body.id || '').trim();
        if (eventId && markWebhookEventSeen(`stripe:${eventId}`, 'stripe')) {
          return sendJson(res, 200, { ok: true, received: true, duplicate: true });
        }
        const eventType = String(body.type || '').trim();
        const obj = body.data?.object && typeof body.data.object === 'object' ? body.data.object : {};

        if (eventType === 'checkout.session.completed' || eventType === 'checkout.session.async_payment_succeeded') {
          if (String(obj.payment_status || '').toLowerCase() !== 'paid') {
            return sendJson(res, 200, { ok: true, received: true, ignored: 'payment_not_paid' });
          }
          const order = findOrderByGatewayReference(
            obj.client_reference_id || obj.metadata?.order_id,
            obj.id,
            obj.payment_intent,
          );
          if (!order) {
            return sendJson(res, 404, { ok: false, error: 'Order not found' });
          }
          if (order.payChannel !== 'stripe') {
            return sendJson(res, 400, { ok: false, error: 'Order payment method mismatch' });
          }
          if (order.status === 'refunded' || order.status === 'cancelled') {
            return sendJson(res, 409, { ok: false, error: `Order is already ${order.status}` });
          }
          const paidCurrency = String(obj.currency || '').trim().toUpperCase();
          const expectedCurrency = String(order.currency || 'USD').trim().toUpperCase();
          if (!paidCurrency || paidCurrency !== expectedCurrency) {
            return sendJson(res, 400, {
              ok: false,
              error: `Stripe currency mismatch (expected ${expectedCurrency}, got ${paidCurrency || 'missing'})`,
            });
          }
          const paidAmount = Number(obj.amount_total);
          const expectedMinor = Number(order.amountMinor ?? order.amountFen);
          if (!Number.isInteger(paidAmount) || paidAmount <= 0 || paidAmount !== expectedMinor) {
            return sendJson(res, 400, {
              ok: false,
              error: `Stripe amount_total mismatch (expected ${expectedMinor}, got ${obj.amount_total})`,
            });
          }
          order.gatewaySessionId = String(obj.id || order.gatewaySessionId || '');
          order.gatewayTradeNo = String(obj.payment_intent || obj.id || '');
          order.gatewayPaymentIntentId = obj.payment_intent ? String(obj.payment_intent) : order.gatewayPaymentIntentId;
          const rec = mintCertificateForOrder(order);
          return sendJson(res, 200, {
            ok: true,
            received: true,
            orderId: order.orderId,
            status: 'paid',
            licenseId: rec.licenseId,
          });
        }

        if (eventType === 'charge.refunded') {
          const order = findOrderByGatewayReference(
            obj.metadata?.order_id,
            null,
            obj.payment_intent || obj.id,
          );
          if (!order) {
            return sendJson(res, 404, { ok: false, error: 'Order not found' });
          }
          storage.runTransaction(() => {
            order.status = 'refunded';
            order.refundedAt = Date.now();
            saveOrder(order);
            if (order.licenseId) {
              revokeLicenseInLedger(order.licenseId, 'stripe_refund', order.refundedAt);
            }
          });
          return sendJson(res, 200, { ok: true, received: true, orderId: order.orderId, status: 'refunded' });
        }

        return sendJson(res, 200, { ok: true, received: true, ignored: eventType || 'unknown' });
      }

      // Official Paddle Billing v2 Webhook (Paddle-Signature HMAC-SHA256 + Strict Amount/Currency Check)
      if (method === 'POST' && pathname === '/api/v1/webhooks/paddle') {
        const rl = checkRateLimit('webhook_paddle', req, rateLimitConfig.webhooks);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many Paddle webhook requests' },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        if (!gateways.paddle.webhookSecret) {
          return sendJson(res, 503, { ok: false, error: 'Paddle webhook secret is not configured' });
        }
        const raw = await readBody(req);
        const sigCheck = verifyPaddleWebhookSignature(
          raw,
          req.headers['paddle-signature'],
          gateways.paddle.webhookSecret,
        );
        if (!sigCheck.ok) {
          return sendJson(res, 401, { ok: false, error: sigCheck.error });
        }
        const body = parseJsonObject(raw);
        const eventId = String(body.event_id || body.notification_id || '').trim();
        if (eventId && markWebhookEventSeen(`paddle:${eventId}`, 'paddle')) {
          return sendJson(res, 200, { ok: true, received: true, duplicate: true });
        }
        const eventType = String(body.event_type || '').trim();
        const data = body.data && typeof body.data === 'object' ? body.data : {};

        if (eventType === 'transaction.completed' || eventType === 'transaction.paid') {
          const order = findOrderByGatewayReference(
            data.custom_data?.order_id,
            data.id,
            data.id,
          );
          if (!order) {
            return sendJson(res, 404, { ok: false, error: 'Order not found' });
          }
          if (order.payChannel !== 'paddle') {
            return sendJson(res, 400, { ok: false, error: 'Order payment method mismatch' });
          }
          if (order.status === 'refunded' || order.status === 'cancelled') {
            return sendJson(res, 409, { ok: false, error: `Order is already ${order.status}` });
          }
          const paidCurrency = String(
            data.currency_code || data.details?.totals?.currency_code || '',
          )
            .trim()
            .toUpperCase();
          const expectedCurrency = String(order.currency || 'USD').trim().toUpperCase();
          if (!paidCurrency || paidCurrency !== expectedCurrency) {
            return sendJson(res, 400, {
              ok: false,
              error: `Paddle currency mismatch (expected ${expectedCurrency}, got ${paidCurrency || 'missing'})`,
            });
          }
          const rawTotal = data.details?.totals?.grand_total ?? data.details?.totals?.total ?? data.details?.totals?.subtotal;
          const totalStr = String(rawTotal ?? '').trim();
          const paidMinor = /^\d+$/.test(totalStr) ? Number(totalStr) : null;
          const expectedMinor = Number(order.amountMinor ?? order.amountFen);
          if (paidMinor === null || !Number.isSafeInteger(paidMinor) || paidMinor <= 0 || paidMinor !== expectedMinor) {
            return sendJson(res, 400, {
              ok: false,
              error: `Paddle amount mismatch (expected ${expectedMinor}, got ${rawTotal})`,
            });
          }
          order.gatewaySessionId = String(data.id || order.gatewaySessionId || '');
          order.gatewayTradeNo = String(data.id || '');
          const rec = mintCertificateForOrder(order);
          return sendJson(res, 200, {
            ok: true,
            received: true,
            orderId: order.orderId,
            status: 'paid',
            licenseId: rec.licenseId,
          });
        }

        const isPaddleRefund =
          eventType === 'transaction.refunded' ||
          ((eventType === 'adjustment.created' || eventType === 'adjustment.updated') &&
            String(data.action || '').toLowerCase() === 'refund' &&
            String(data.status || '').toLowerCase() === 'approved');
        if (isPaddleRefund) {
          const order = findOrderByGatewayReference(
            data.custom_data?.order_id,
            data.transaction_id || data.id,
            data.transaction_id || data.id,
          );
          if (!order) {
            return sendJson(res, 404, { ok: false, error: 'Order not found' });
          }
          storage.runTransaction(() => {
            order.status = 'refunded';
            order.refundedAt = Date.now();
            saveOrder(order);
            if (order.licenseId) {
              revokeLicenseInLedger(order.licenseId, 'paddle_refund', order.refundedAt);
            }
          });
          return sendJson(res, 200, { ok: true, received: true, orderId: order.orderId, status: 'refunded' });
        }

        return sendJson(res, 200, { ok: true, received: true, ignored: eventType || 'unknown' });
      }

      // Official PayPal REST API v2 Webhook (verify-webhook-signature + Strict Amount/Currency Check)
      if (method === 'POST' && pathname === '/api/v1/webhooks/paypal') {
        const rl = checkRateLimit('webhook_paypal', req, rateLimitConfig.webhooks);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many PayPal webhook requests' },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        if (!paypalReady || !gateways.paypal.webhookId) {
          return sendJson(res, 503, { ok: false, error: 'PayPal webhook gateway is not configured' });
        }
        const raw = await readBody(req);
        const sigCheck = await verifyPayPalWebhookSignature(req.headers, raw, gateways.paypal, fetchImpl);
        if (!sigCheck.ok) {
          return sendJson(res, 401, { ok: false, error: sigCheck.error });
        }
        const body = parseJsonObject(raw);
        const eventId = String(body.id || '').trim();
        if (eventId && markWebhookEventSeen(`paypal:${eventId}`, 'paypal')) {
          return sendJson(res, 200, { ok: true, received: true, duplicate: true });
        }
        const eventType = String(body.event_type || '').trim().toUpperCase();
        const resource = body.resource && typeof body.resource === 'object' ? body.resource : {};

        if (eventType === 'PAYMENT.CAPTURE.COMPLETED' || eventType === 'CHECKOUT.ORDER.COMPLETED') {
          const pu = Array.isArray(resource.purchase_units) ? resource.purchase_units[0] : null;
          const capObj = Array.isArray(pu?.payments?.captures) ? pu.payments.captures[0] : null;
          const orderHint =
            resource.custom_id ||
            resource.invoice_id ||
            capObj?.custom_id ||
            pu?.custom_id ||
            pu?.reference_id ||
            '';
          const sessionHint = resource.supplementary_data?.related_ids?.order_id || resource.id || '';
          const order = findOrderByGatewayReference(orderHint, sessionHint, resource.id);
          if (!order) {
            return sendJson(res, 404, { ok: false, error: 'Order not found' });
          }
          if (order.payChannel !== 'paypal') {
            return sendJson(res, 400, { ok: false, error: 'Order payment method mismatch' });
          }
          if (order.status === 'refunded' || order.status === 'cancelled') {
            return sendJson(res, 409, { ok: false, error: `Order is already ${order.status}` });
          }
          const amtObj = resource.amount || capObj?.amount || pu?.amount || {};
          const paidCurrency = String(amtObj.currency_code || '').trim().toUpperCase();
          const expectedCurrency = String(order.currency || 'USD').trim().toUpperCase();
          if (!paidCurrency || paidCurrency !== expectedCurrency) {
            return sendJson(res, 400, {
              ok: false,
              error: `PayPal currency mismatch (expected ${expectedCurrency}, got ${paidCurrency || 'missing'})`,
            });
          }
          const paidMinor = parseStrictFenFromYuanStr(amtObj.value);
          const expectedMinor = Number(order.amountMinor ?? order.amountFen);
          if (paidMinor === null || paidMinor <= 0 || paidMinor !== expectedMinor) {
            return sendJson(res, 400, {
              ok: false,
              error: `PayPal amount mismatch (expected ${expectedMinor}, got ${amtObj.value})`,
            });
          }
          order.gatewayTradeNo = String(capObj?.id || resource.id || '');
          const rec = mintCertificateForOrder(order);
          return sendJson(res, 200, {
            ok: true,
            received: true,
            orderId: order.orderId,
            status: 'paid',
            licenseId: rec.licenseId,
          });
        }

        if (eventType === 'PAYMENT.CAPTURE.REFUNDED' || eventType === 'PAYMENT.CAPTURE.REVERSED') {
          const order = findOrderByGatewayReference(
            resource.custom_id || resource.invoice_id,
            resource.supplementary_data?.related_ids?.order_id,
            resource.id,
          );
          if (!order) {
            return sendJson(res, 404, { ok: false, error: 'Order not found' });
          }
          storage.runTransaction(() => {
            order.status = 'refunded';
            order.refundedAt = Date.now();
            saveOrder(order);
            if (order.licenseId) {
              revokeLicenseInLedger(order.licenseId, 'paypal_refund', order.refundedAt);
            }
          });
          return sendJson(res, 200, { ok: true, received: true, orderId: order.orderId, status: 'refunded' });
        }

        return sendJson(res, 200, { ok: true, received: true, ignored: eventType || 'unknown' });
      }

      // Self-Service License Recovery & Device Unbind: Step 1 — Request 6-Digit Email OTP
      if (method === 'POST' && pathname === '/api/v1/self-service/request-code') {
        const ipRl = checkRateLimit('self_service_req_ip', req, rateLimitConfig.selfServiceRequestIp);
        if (!ipRl.allowed) {
          return sendJson(
            res,
            429,
            {
              ok: false,
              error: '请求过于频繁，请稍后重试 / Too many recovery code requests',
              retryAfterSecs: ipRl.retryAfterSecs,
            },
            { 'Retry-After': String(ipRl.retryAfterSecs) },
          );
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const rawEmail = String(body.email || '').trim().slice(0, 120);
        if (!rawEmail || !isValidEmailAddress(rawEmail)) {
          return sendJson(res, 400, { ok: false, error: '请提供有效的邮箱地址 / Valid email address is required' });
        }
        const emailNorm = rawEmail.toLowerCase();
        const emailRl = checkRateLimitByKey(
          'self_service_req_email',
          emailNorm,
          rateLimitConfig.selfServiceRequestEmail,
        );
        if (!emailRl.allowed) {
          return sendJson(
            res,
            429,
            {
              ok: false,
              error: '该邮箱验证码发送过于频繁，请稍后重试 / Too many recovery requests for this email',
              retryAfterSecs: emailRl.retryAfterSecs,
            },
            { 'Retry-After': String(emailRl.retryAfterSecs) },
          );
        }

        // Anti-enumeration: only generate & email code when licenses exist, but ALWAYS return identical 200 response
        const owned = findOwnedLicensesForEmail(emailNorm);
        if (owned.length > 0) {
          const now = Date.now();
          const code = String(crypto.randomInt(0, 1_000_000)).padStart(6, '0');
          storage.createRecoveryCode({
            codeId: randomId('CDRC', 6),
            email: emailNorm,
            codeHash: hashRecoveryCode(emailNorm, code),
            attempts: 0,
            maxAttempts: RECOVERY_CODE_MAX_ATTEMPTS,
            createdAt: now,
            expiresAt: now + RECOVERY_CODE_TTL_MS,
            consumedAt: 0,
            ipAddress: getClientIp(req),
          });
          dispatchEmailAsync(() =>
            sendRecoveryCodeEmail(
              mailerConfig,
              {
                to: emailNorm,
                code,
                ttlMinutes: Math.round(RECOVERY_CODE_TTL_MS / 60_000),
              },
              mailSenderOptions,
            ),
          );
        }
        return sendJson(res, 200, {
          ok: true,
          sent: true,
          expiresInSec: Math.round(RECOVERY_CODE_TTL_MS / 1000),
          message:
            '如果该邮箱存在授权记录，我们已发送 6 位一次性验证码（10 分钟内有效） / If licenses exist for this email, a 6-digit verification code has been sent (valid for 10 minutes).',
        });
      }

      // Self-Service License Recovery & Device Unbind: Step 2 — Verify OTP & Return Active Licenses + Bound Devices
      if (method === 'POST' && pathname === '/api/v1/self-service/recover') {
        const ipRl = checkRateLimit('self_service_ver_ip', req, rateLimitConfig.selfServiceVerifyIp);
        if (!ipRl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: '验证请求过于频繁，请稍后重试 / Too many verification attempts', retryAfterSecs: ipRl.retryAfterSecs },
            { 'Retry-After': String(ipRl.retryAfterSecs) },
          );
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const rawEmail = String(body.email || '').trim().slice(0, 120);
        if (!rawEmail || !isValidEmailAddress(rawEmail)) {
          return sendJson(res, 400, { ok: false, error: '请提供有效的邮箱地址 / Valid email address is required' });
        }
        const emailNorm = rawEmail.toLowerCase();
        const emailRl = checkRateLimitByKey(
          'self_service_ver_email',
          emailNorm,
          rateLimitConfig.selfServiceVerifyEmail,
        );
        if (!emailRl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: '该邮箱验证过于频繁，请稍后重试 / Too many verification attempts for this email', retryAfterSecs: emailRl.retryAfterSecs },
            { 'Retry-After': String(emailRl.retryAfterSecs) },
          );
        }
        const now = Date.now();
        const ver = verifyRecoveryCodeForEmail(emailNorm, body.code, now);
        if (!ver.ok) {
          return sendJson(res, ver.statusCode, {
            ok: false,
            error: ver.error,
            message: ver.message,
            ...(ver.remainingAttempts !== undefined ? { remainingAttempts: ver.remainingAttempts } : {}),
          });
        }

        const owned = findOwnedLicensesForEmail(emailNorm);
        const activeLicenses = [];
        for (const lic of owned) {
          const revRec = safeGet(ledger.revoked, lic.licenseId);
          if (revRec || lic.status === 'revoked') continue;
          const p = lic.payload || {};
          const exp = Number(p.expiresAt || 0);
          if (exp > 0 && now > exp) continue;

          sweepStaleSeatLeases(now, lic.licenseId);
          const devices = Object.values(lic.devices || {}).map((d) => ({
            deviceId: d.machineId,
            machineId: d.machineId,
            deviceName: String(d.deviceName || 'Device').slice(0, 80),
            platform: String(d.platform || 'unknown').slice(0, 40),
            appVersion: String(d.appVersion || '').slice(0, 32),
            activatedAt: Number(d.activatedAt || 0),
            lastSeenAt: Number(d.lastSeenAt || 0),
            bindingType: 'device',
          }));
          const pool = safeGet(ledger.seatLeases, lic.licenseId) || {};
          const seatLeases = Object.values(pool).map((lease) => ({
            leaseId: lease.leaseId,
            deviceId: lease.deviceId,
            deviceName: String(lease.deviceName || 'Device').slice(0, 80),
            mode: lease.mode === 'fixed' ? 'fixed' : 'floating',
            appVersion: String(lease.appVersion || '').slice(0, 32),
            issuedAt: Number(lease.issuedAt || 0),
            lastHeartbeatAt: Number(lease.lastHeartbeatAt || 0),
            expiresAt: Number(lease.expiresAt || 0),
            bindingType: 'seat_lease',
          }));
          const seenDevIds = new Set();
          const boundDevices = [];
          for (const d of devices) {
            seenDevIds.add(d.deviceId);
            boundDevices.push(d);
          }
          for (const s of seatLeases) {
            if (!seenDevIds.has(s.deviceId)) {
              seenDevIds.add(s.deviceId);
              boundDevices.push(s);
            }
          }
          activeLicenses.push({
            licenseId: lic.licenseId,
            licenseCode: lic.licenseCode || '',
            orderId: lic.orderId || p.orderId || null,
            edition: p.edition || '',
            licensee: p.licensee || '',
            email: p.email || emailNorm,
            seats: Number(p.seats ?? 1),
            issuedAt: Number(p.issuedAt || lic.createdAt || 0),
            expiresAt: exp,
            maintenanceUntil: Number(p.maintenanceUntil || 0),
            token: lic.token,
            certificate: lic.certificate,
            devices,
            seatLeases,
            boundDevices,
          });
        }

        let emailResent = false;
        if (body.resendEmail === true && activeLicenses.length > 0) {
          emailResent = true;
          for (const item of activeLicenses.slice(0, 10)) {
            dispatchEmailAsync(() =>
              sendLicenseDeliveryEmail(
                mailerConfig,
                {
                  to: emailNorm,
                  licensee: item.licensee,
                  licenseId: item.licenseId,
                  licenseCode: item.licenseCode,
                  edition: item.edition,
                  orderId: item.orderId || '',
                  certificate: item.certificate,
                },
                mailSenderOptions,
              ),
            );
          }
        }

        return sendJson(res, 200, {
          ok: true,
          email: emailNorm,
          count: activeLicenses.length,
          licenses: activeLicenses,
          emailResent,
        });
      }

      // Self-Service License Recovery & Device Unbind: Step 3 — Verify OTP + Ownership & Unbind Device/Seat
      if (method === 'POST' && pathname === '/api/v1/self-service/unbind-device') {
        const ipRl = checkRateLimit('self_service_ver_ip', req, rateLimitConfig.selfServiceVerifyIp);
        if (!ipRl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: '请求过于频繁，请稍后重试 / Too many unbind requests', retryAfterSecs: ipRl.retryAfterSecs },
            { 'Retry-After': String(ipRl.retryAfterSecs) },
          );
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const rawEmail = String(body.email || '').trim().slice(0, 120);
        if (!rawEmail || !isValidEmailAddress(rawEmail)) {
          return sendJson(res, 400, { ok: false, error: '请提供有效的邮箱地址 / Valid email address is required' });
        }
        const emailNorm = rawEmail.toLowerCase();
        const emailRl = checkRateLimitByKey(
          'self_service_ver_email',
          emailNorm,
          rateLimitConfig.selfServiceVerifyEmail,
        );
        if (!emailRl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: '该邮箱解绑请求过于频繁，请稍后重试 / Too many requests for this email', retryAfterSecs: emailRl.retryAfterSecs },
            { 'Retry-After': String(emailRl.retryAfterSecs) },
          );
        }
        const licenseId = String(body.licenseId || '').trim();
        const deviceId = String(body.deviceId || body.machineId || '').trim();
        if (!licenseId || isUnsafeKey(licenseId)) {
          return sendJson(res, 400, { ok: false, error: '缺少有效 licenseId / licenseId is required' });
        }
        if (!isValidMachineId(deviceId)) {
          return sendJson(res, 400, { ok: false, error: '缺少有效 deviceId / Valid deviceId is required' });
        }

        const now = Date.now();
        const ver = verifyRecoveryCodeForEmail(emailNorm, body.code, now);
        if (!ver.ok) {
          return sendJson(res, ver.statusCode, {
            ok: false,
            error: ver.error,
            message: ver.message,
            ...(ver.remainingAttempts !== undefined ? { remainingAttempts: ver.remainingAttempts } : {}),
          });
        }

        const lic = safeGet(ledger.licenses, licenseId);
        if (!lic) {
          return sendJson(res, 404, { ok: false, error: 'LICENSE_NOT_FOUND', message: '未找到对应授权记录' });
        }
        if (!isLicenseOwnedByEmail(lic, emailNorm)) {
          return sendJson(res, 403, {
            ok: false,
            error: 'OWNERSHIP_MISMATCH',
            message: '该授权不属于当前验证邮箱，禁止解绑 / License does not belong to this email',
          });
        }
        if (safeGet(ledger.revoked, licenseId) || lic.status === 'revoked') {
          return sendJson(res, 403, { ok: false, error: 'LICENSE_REVOKED', message: '该授权已被吊销' });
        }

        let removedDevice = false;
        let removedSeatLease = false;
        storage.runTransaction(() => {
          sweepStaleSeatLeases(now, licenseId);
          removedDevice = removeDevice(lic, deviceId);
          removedSeatLease = removeSeatLease(licenseId, deviceId);
          storage.consumeRecoveryCode(ver.record.codeId, now);
        });

        const remainingPool = safeGet(ledger.seatLeases, licenseId);
        return sendJson(res, 200, {
          ok: true,
          unbound: removedDevice || removedSeatLease,
          removedDevice,
          removedSeatLease,
          licenseId,
          deviceId,
          activeDevices: Object.keys(lic.devices || {}).length,
          seatsUsed: remainingPool ? Object.keys(remainingPool).length : 0,
        });
      }

      if (method === 'POST' && pathname === '/api/v1/license/issue') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const edition = String(body.edition || 'proLifetime').trim();
        const allowed = new Set(['proYearly', 'proLifetime', 'team', 'enterprise']);
        if (!allowed.has(edition)) {
          return sendJson(res, 400, { ok: false, error: `Invalid edition '${edition}'` });
        }
        const licensee = String(body.licensee || '').trim();
        if (!licensee) {
          return sendJson(res, 400, { ok: false, error: 'licensee is required' });
        }
        const now = Date.now();
        const licenseId = String(body.licenseId || randomId('CD-LIC', 5)).trim();
        if (!licenseId || isUnsafeKey(licenseId)) {
          return sendJson(res, 400, { ok: false, error: 'Invalid licenseId' });
        }
        const codeAlphabet = '23456789ABCDEFGHJKLMNPQRSTUVWXYZ';
        const genShortCode = () => {
          const groups = [];
          for (let g = 0; g < 4; g += 1) {
            let chunk = '';
            const rnd = crypto.randomBytes(4);
            for (let i = 0; i < 4; i += 1) chunk += codeAlphabet[rnd[i] % codeAlphabet.length];
            groups.push(chunk);
          }
          return `CD-${groups.join('-')}`;
        };
        const licenseCode = String(body.licenseCode || genShortCode()).trim().toUpperCase();
        const durationDays =
          body.durationDays !== undefined
            ? Number(body.durationDays)
            : edition === 'proYearly'
              ? 365
              : 0;
        if (!Number.isFinite(durationDays) || durationDays < 0 || durationDays > 36500) {
          return sendJson(res, 400, { ok: false, error: 'Invalid durationDays' });
        }
        const rawSeats =
          body.seats !== undefined ? Number(body.seats) : edition === 'enterprise' ? 0 : 3;
        if (!Number.isFinite(rawSeats) || rawSeats < 0 || rawSeats > 100_000) {
          return sendJson(res, 400, { ok: false, error: 'Invalid seats' });
        }
        const rawMaintYears = body.maintenanceYears !== undefined ? Number(body.maintenanceYears) : 1;
        if (!Number.isFinite(rawMaintYears) || rawMaintYears < 1 || rawMaintYears > 100) {
          return sendJson(res, 400, { ok: false, error: 'Invalid maintenanceYears' });
        }
        const rawPaidCents = body.paidAmountCents !== undefined ? Number(body.paidAmountCents) : 0;
        if (!Number.isFinite(rawPaidCents) || rawPaidCents < 0 || rawPaidCents > 100_000_000) {
          return sendJson(res, 400, { ok: false, error: 'Invalid paidAmountCents' });
        }
        const productId =
          edition === 'proYearly'
            ? 'cn.fwpt.cleardiff.pro.yearly'
            : edition === 'proLifetime'
              ? 'cn.fwpt.cleardiff.pro.lifetime'
              : edition === 'team'
                ? 'cn.fwpt.cleardiff.team.seat'
                : 'cn.fwpt.cleardiff.enterprise.site';
        const defaultFeatures =
          edition === 'team' || edition === 'enterprise'
            ? ['desktop', 'cli', 'offline-cert', 'enterprise-policy', 'audit-log']
            : ['desktop', 'offline-cert'];
        const payload = {
          licenseId,
          productId,
          edition,
          licensee,
          email: body.email ? String(body.email).trim() : undefined,
          seats: Math.trunc(rawSeats),
          issuedAt: now,
          expiresAt: durationDays > 0 ? now + Math.trunc(durationDays) * MS_PER_DAY : 0,
          maintenanceUntil: now + Math.trunc(rawMaintYears) * YEAR_MS,
          features: Array.isArray(body.features) && body.features.length ? body.features.map(String) : defaultFeatures,
          orderId: body.orderId ? String(body.orderId).trim() : undefined,
          notes: body.notes ? String(body.notes).trim() : undefined,
        };
        const token = signLicensePayload(payload, privateKeyObj);
        const certificate = buildCdlicEnvelope(token, payload);
        const issuedRec = {
          licenseId,
          licenseCode,
          orderId: payload.orderId || null,
          salesChannel: String(body.salesChannel || '').trim().slice(0, 32),
          externalOrderNo: String(body.externalOrderNo || '').trim().slice(0, 80),
          paidAmountCents: Math.trunc(rawPaidCents),
          devices: Object.create(null),
          status: 'active',
          payload,
          token,
          certificate,
          createdAt: now,
        };
        setLicense(licenseId, issuedRec);
        return sendJson(res, 201, { ok: true, licenseId, licenseCode, token, certificate, payload });
      }

      if (method === 'POST' && pathname === '/api/v1/license/activate') {
        const rl = checkRateLimit('license_verify', req, rateLimitConfig.licenseVerify);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: '激活请求过于频繁，请稍后重试', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const rawInput = String(body.licenseCode || body.code || body.token || '').trim();
        const machineId = String(body.machineId || body.deviceId || '').trim().slice(0, 128);
        const deviceName = String(body.deviceName || '未命名设备').trim().slice(0, 80);
        const platform = String(body.platform || 'unknown').trim().slice(0, 40);
        const appVersion = String(body.appVersion || '').trim().slice(0, 32);
        if (!rawInput) return sendJson(res, 400, { ok: false, error: '请输入激活码或授权证书' });
        if (!isValidMachineId(machineId)) return sendJson(res, 400, { ok: false, error: '缺少有效设备标识 machineId' });

        const normCode = rawInput.toUpperCase().replace(/[^A-Z0-9-]/g, '');

        // FWPT Unified Suite Pass (FWP- / FWPT-) activation bridge
        if (isFwptSuiteCode(rawInput)) {
          const now = Date.now();
          const suiteCode = rawInput.toUpperCase();
          const suiteResp = await callFwptInquiry(
            '/api/v1/inquiry/license/activate',
            {
              appKey: 'cleardiff',
              licenseCode: suiteCode,
              deviceId: machineId,
              deviceName: deviceName || `ClearDiff (${platform || 'desktop'})`,
              platform: platform || 'desktop',
              appVersion,
            },
            getClientIp(req),
          );
          if (!suiteResp.ok || !suiteResp.data?.activated) {
            const msg = suiteResp.message || '全家桶通票激活验证失败';
            const statusCode = suiteResp.networkError
              ? 503
              : /上限/.test(msg)
                ? 409
                : /吊销|过期|不含/.test(msg)
                  ? 403
                  : 404;
            const errorCode = suiteResp.networkError
              ? 'SUITE_SERVICE_UNAVAILABLE'
              : /上限/.test(msg)
                ? 'DEVICE_LIMIT_REACHED'
                : /吊销/.test(msg)
                  ? 'LICENSE_REVOKED'
                  : /过期/.test(msg)
                    ? 'LICENSE_EXPIRED'
                    : /不含/.test(msg)
                      ? 'SUITE_APP_NOT_INCLUDED'
                      : 'LICENSE_NOT_FOUND';
            return sendJson(res, statusCode, { ok: false, code: errorCode, errorCode, error: msg });
          }
          const d = suiteResp.data;
          const licenseId = String(d.licenseId || '').trim() || randomId('ULIC-FWP', 5);
          const rawExpiryStr = String(d.expiresAt ?? '').trim();
          const expMs = parseFwptExpiryMs(rawExpiryStr);
          if (rawExpiryStr && (expMs <= 0 || expMs <= now)) {
            return sendJson(res, 403, {
              ok: false,
              code: 'LICENSE_EXPIRED',
              errorCode: 'LICENSE_EXPIRED',
              error: '该全家桶通票已过期',
            });
          }
          const edition = expMs > now ? 'proYearly' : 'proLifetime';
          const expiresAt = edition === 'proYearly' ? expMs : 0;
          const seats = Math.max(1, Math.trunc(Number(d.maxDevices || 5)));
          const activeDevices = Math.max(1, Math.trunc(Number(d.activeDevices || 1)));
          const licensee = String(d.customerName || 'FWPT 全家桶通票').trim().slice(0, 80) || 'FWPT 全家桶通票';
          const payload = {
            licenseId,
            productId: FWPT_SUITE_PRODUCT_ID,
            edition,
            licensee,
            seats,
            issuedAt: now,
            expiresAt,
            maintenanceUntil: edition === 'proYearly' ? expMs : now + YEAR_MS,
            features: ['desktop', 'cli', 'offline-cert', 'enterprise-policy', 'audit-log', 'fwpt-suite'],
            notes: `FWPT Unified Suite Pass (${suiteCode})`,
          };
          const token = signLicensePayload(payload, privateKeyObj);
          const certificate = buildCdlicEnvelope(token, payload);
          return sendJson(res, 200, {
            ok: true,
            isSuitePass: true,
            licenseId,
            licenseCode: suiteCode,
            token,
            certificate,
            payload,
            maxDevices: seats,
            activeDevices,
            devices: [],
          });
        }

        // Security: require secret licenseCode or valid signed CLEARDIFF1 token (never bare public licenseId)
        let lic = findLicenseBySecretInput(rawInput, normCode);
        if (!lic && rawInput.startsWith(`${LICENSE_PREFIX}.`)) {
          const chk = verifyLicenseToken(rawInput, publicKeyObj);
          if (!chk.error && chk.payload?.licenseId) {
            lic = safeGet(ledger.licenses, chk.payload.licenseId) || null;
          }
        }
        if (!lic) {
          return sendJson(res, 404, { ok: false, error: '激活码不存在，请核对是否输入正确' });
        }
        const revRec = safeGet(ledger.revoked, lic.licenseId) || null;
        if (revRec || lic.status === 'revoked') {
          return sendJson(res, 403, { ok: false, error: revRec?.reason || '该激活码已被吊销' });
        }
        const now = Date.now();
        const exp = Number(lic.payload?.expiresAt || 0);
        if (exp > 0 && exp < now) {
          return sendJson(res, 403, { ok: false, error: '该授权已过期' });
        }
        if (!lic.devices || typeof lic.devices !== 'object' || Array.isArray(lic.devices)) {
          lic.devices = Object.create(null);
        }
        const seats = Number(lic.payload?.seats ?? 1);
        const existing = safeGet(lic.devices, machineId);
        const currentCount = Object.keys(lic.devices).length;
        if (!existing && seats > 0 && currentCount >= seats) {
          return sendJson(res, 409, {
            ok: false,
            code: 'DEVICE_LIMIT_REACHED',
            error: `该激活码已达到最大允许机器数（${currentCount}/${seats} 台），请先在旧设备解绑或联系客服释放席位`,
            activeDevices: currentCount,
            maxDevices: seats,
          });
        }
        const devRecord = {
          machineId,
          deviceName,
          platform,
          appVersion,
          lastIp: getClientIp(req),
          activatedAt: existing?.activatedAt || now,
          lastSeenAt: now,
        };
        saveDevice(lic, machineId, devRecord);
        pruneEnterpriseDevices(lic);
        const activeCount = Object.keys(lic.devices).length;
        return sendJson(res, 200, {
          ok: true,
          licenseId: lic.licenseId,
          licenseCode: lic.licenseCode || '',
          token: lic.token,
          certificate: lic.certificate,
          payload: lic.payload,
          maxDevices: seats,
          activeDevices: activeCount,
          // Only expose caller's own device entry without IP addresses (prevents cross-user PII leakage)
          devices: [
            {
              machineId: devRecord.machineId,
              deviceName: devRecord.deviceName,
              platform: devRecord.platform,
              appVersion: devRecord.appVersion,
              activatedAt: devRecord.activatedAt,
              lastSeenAt: devRecord.lastSeenAt,
            },
          ],
        });
      }

      if (method === 'POST' && pathname === '/api/v1/license/deactivate') {
        const rl = checkRateLimit('license_deactivate', req, rateLimitConfig.licenseVerify);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: '解绑请求过于频繁，请稍后重试', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const rawCode = String(body.licenseCode || body.code || '').trim();
        const rawLicenseId = String(body.licenseId || '').trim();
        const rawToken = String(body.token || '').trim();
        const rawInput = rawCode || rawToken || rawLicenseId;
        const machineId = String(body.machineId || body.deviceId || '').trim();
        if (!rawInput || !isValidMachineId(machineId)) {
          return sendJson(res, 400, { ok: false, error: '缺少 licenseId/code 或有效 machineId' });
        }

        // FWPT Unified Suite Pass (FWP- / FWPT- / ULIC-FWP- / suite CLEARDIFF1. token) deactivation bridge
        let suiteDeactPayload = null;
        if (isFwptSuiteCode(rawCode)) {
          suiteDeactPayload = { appKey: 'cleardiff', licenseCode: rawCode.toUpperCase(), deviceId: machineId };
        } else if (rawLicenseId.startsWith('ULIC-FWP-') || rawLicenseId.startsWith('ULIC-FWPT-')) {
          suiteDeactPayload = { appKey: 'cleardiff', licenseId: rawLicenseId, deviceId: machineId };
        } else if (rawCode.startsWith('ULIC-FWP-') || rawCode.startsWith('ULIC-FWPT-')) {
          suiteDeactPayload = { appKey: 'cleardiff', licenseId: rawCode, deviceId: machineId };
        } else {
          const tokCand = rawToken.startsWith(`${LICENSE_PREFIX}.`)
            ? rawToken
            : rawCode.startsWith(`${LICENSE_PREFIX}.`)
              ? rawCode
              : '';
          if (tokCand) {
            const chk = verifyLicenseToken(tokCand, publicKeyObj);
            if (isFwptSuitePayload(chk.payload)) {
              if (!chk.valid && !chk.expired) {
                return sendJson(res, 401, {
                  ok: false,
                  errorCode: 'INVALID_TOKEN',
                  error: chk.error || '全家桶授权校验未通过，无法解绑设备',
                });
              }
              suiteDeactPayload = {
                appKey: 'cleardiff',
                licenseId: chk.payload.licenseId,
                deviceId: machineId,
              };
            }
          }
        }
        if (suiteDeactPayload) {
          const suiteDeact = await callFwptInquiry(
            '/api/v1/inquiry/license/deactivate',
            suiteDeactPayload,
            getClientIp(req),
          );
          if (!suiteDeact.ok) {
            return sendJson(res, suiteDeact.networkError ? 503 : 404, {
              ok: false,
              errorCode: suiteDeact.networkError ? 'SUITE_SERVICE_UNAVAILABLE' : 'LICENSE_NOT_FOUND',
              error: suiteDeact.message || '解绑全家桶通票设备失败',
            });
          }
          return sendJson(res, 200, {
            ok: true,
            isSuitePass: true,
            deactivated: true,
            removed: Boolean(suiteDeact.data?.removed),
            licenseId: String(suiteDeact.data?.licenseId || suiteDeactPayload.licenseId || ''),
            activeDevices: Number(suiteDeact.data?.activeDevices || 0),
          });
        }

        // Security: local license deactivation requires secret licenseCode, signed CLEARDIFF1 token, or Admin auth
        const secretInput = rawCode || rawToken;
        const normCode = secretInput.toUpperCase().replace(/[^A-Z0-9-]/g, '');
        let lic = secretInput ? findLicenseBySecretInput(secretInput, normCode) : null;
        if (!lic && secretInput.startsWith(`${LICENSE_PREFIX}.`)) {
          const chk = verifyLicenseToken(secretInput, publicKeyObj);
          if (!chk.error && chk.payload?.licenseId) {
            lic = safeGet(ledger.licenses, chk.payload.licenseId) || null;
          }
        }
        if (!lic && rawLicenseId && isAdminAuthorized(req)) {
          lic = licenseByIdUpper.get(rawLicenseId.toUpperCase()) || null;
        }
        if (!lic) return sendJson(res, 404, { ok: false, error: '未找到对应授权记录或凭证不足' });
        if (lic.devices && typeof lic.devices === 'object' && safeGet(lic.devices, machineId)) {
          removeDevice(lic, machineId);
        }
        return sendJson(res, 200, { ok: true, licenseId: lic.licenseId, activeDevices: Object.keys(lic.devices || {}).length });
      }

      if (method === 'POST' && pathname === '/api/v1/admin/licenses/update') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const licenseId = String(body.licenseId || '').trim();
        const lic = safeGet(ledger.licenses, licenseId);
        if (!lic) return sendJson(res, 404, { ok: false, error: 'License not found' });
        const now = Date.now();
        let payloadChanged = false;
        if (body.seats !== undefined && body.seats !== null && String(body.seats) !== '') {
          const v = Number(body.seats);
          if (!Number.isFinite(v)) return sendJson(res, 400, { ok: false, error: 'Invalid seats' });
          lic.payload.seats = Math.max(0, Math.min(999, Math.trunc(v)));
          payloadChanged = true;
        }
        if (body.maxDevices !== undefined && body.maxDevices !== null && String(body.maxDevices) !== '') {
          const v = Number(body.maxDevices);
          if (!Number.isFinite(v)) return sendJson(res, 400, { ok: false, error: 'Invalid maxDevices' });
          lic.payload.seats = Math.max(0, Math.min(999, Math.trunc(v)));
          payloadChanged = true;
        }
        if (body.edition && ['proLifetime', 'proYearly', 'team', 'enterprise'].includes(String(body.edition))) {
          lic.payload.edition = String(body.edition);
          payloadChanged = true;
        }
        if (body.licensee !== undefined) {
          lic.payload.licensee = String(body.licensee || '').trim().slice(0, 120) || lic.payload.licensee;
          payloadChanged = true;
        }
        if (body.email !== undefined) {
          lic.payload.email = String(body.email || '').trim().slice(0, 120) || undefined;
          payloadChanged = true;
        }
        if (body.notes !== undefined) {
          lic.payload.notes = String(body.notes || '').trim().slice(0, 240) || undefined;
          payloadChanged = true;
        }
        if (body.extendDays !== undefined && String(body.extendDays).trim() !== '') {
          const d = Number(body.extendDays);
          if (!Number.isFinite(d) || d < 0 || d > 36500) {
            return sendJson(res, 400, { ok: false, error: 'Invalid extendDays' });
          }
          if (d > 0) {
            const base = Number(lic.payload.expiresAt || 0) > now ? Number(lic.payload.expiresAt) : now;
            lic.payload.expiresAt = base + d * MS_PER_DAY;
            payloadChanged = true;
          }
        } else if (body.expiresAt !== undefined) {
          const expV = Number(body.expiresAt || 0);
          if (!Number.isFinite(expV) || expV < 0) {
            return sendJson(res, 400, { ok: false, error: 'Invalid expiresAt' });
          }
          lic.payload.expiresAt = Math.trunc(expV);
          payloadChanged = true;
        }
        if (body.salesChannel !== undefined) lic.salesChannel = String(body.salesChannel || '').trim().slice(0, 32);
        if (body.externalOrderNo !== undefined) lic.externalOrderNo = String(body.externalOrderNo || '').trim().slice(0, 80);
        if (body.paidAmountCents !== undefined) {
          const pc = Number(body.paidAmountCents || 0);
          if (!Number.isFinite(pc) || pc < 0) return sendJson(res, 400, { ok: false, error: 'Invalid paidAmountCents' });
          lic.paidAmountCents = Math.trunc(pc);
        }
        if (body.status === 'revoked') {
          revokeLicenseInLedger(licenseId, String(body.revokedReason || 'admin_revoked'), now);
        } else if (body.status === 'active') {
          unrevokeLicenseInLedger(licenseId);
        }
        if (payloadChanged) {
          if (lic.token) licenseByToken.delete(lic.token);
          lic.token = signLicensePayload(lic.payload, privateKeyObj);
          lic.certificate = buildCdlicEnvelope(lic.token, lic.payload);
        }
        saveLicense(lic);
        return sendJson(res, 200, {
          ok: true,
          licenseId,
          licenseCode: lic.licenseCode || '',
          seats: lic.payload.seats,
          status: safeGet(ledger.revoked, licenseId) ? 'revoked' : lic.status,
          token: lic.token,
        });
      }

      if (method === 'POST' && pathname === '/api/v1/admin/licenses/unbind-device') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const licenseId = String(body.licenseId || '').trim();
        const machineId = String(body.machineId || '').trim();
        const lic = safeGet(ledger.licenses, licenseId);
        if (!lic) return sendJson(res, 404, { ok: false, error: 'License not found' });
        if (!lic.devices || typeof lic.devices !== 'object' || Array.isArray(lic.devices)) {
          lic.devices = Object.create(null);
        }
        if (machineId) {
          removeDevice(lic, machineId);
        } else {
          clearLicenseDevices(lic);
        }
        return sendJson(res, 200, { ok: true, licenseId, activeDevices: Object.keys(lic.devices).length });
      }

      if (method === 'POST' && pathname === '/api/v1/license/verify') {
        const rl = checkRateLimit('license_verify', req, rateLimitConfig.licenseVerify);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            {
              ok: false,
              error: '核验请求过于频繁，请稍后重试 / Too many verification requests',
              retryAfterSecs: rl.retryAfterSecs,
            },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const checkedAt = Date.now();
        const machineId = String(body.machineId || body.deviceId || '').trim().slice(0, 128);
        const validMachineId = isValidMachineId(machineId);
        const rawSuiteCode = String(body.licenseCode || body.code || '').trim();

        // Direct FWPT Unified Suite Pass code verification when no token is provided
        if (!body.token && isFwptSuiteCode(rawSuiteCode)) {
          const suiteCheck = await callFwptInquiry(
            '/api/v1/inquiry/license/verify',
            {
              appKey: 'cleardiff',
              licenseCode: rawSuiteCode.toUpperCase(),
              ...(validMachineId ? { deviceId: machineId } : {}),
            },
            getClientIp(req),
          );
          if (suiteCheck.networkError) {
            return sendJson(res, 503, {
              ok: false,
              isSuitePass: true,
              errorCode: 'SUITE_SERVICE_UNAVAILABLE',
              error: suiteCheck.message || '全家桶授权中心暂不可达',
            });
          }
          const d = suiteCheck.data || {};
          const expired = Boolean(d.expired);
          const revoked = Boolean(d.revoked);
          const valid = Boolean(suiteCheck.ok && d.valid) && !revoked && !expired;
          return sendJson(res, 200, {
            ok: true,
            isSuitePass: true,
            valid,
            expired,
            revoked,
            revokedReason: revoked ? String(d.reason || 'revoked') : null,
            ...(validMachineId ? { deviceBound: Boolean(d.deviceBound) } : {}),
            checkedAt,
            data: d,
          });
        }

        const check = verifyLicenseToken(body.token, publicKeyObj);
        if (!check.payload) {
          return sendJson(res, 200, { ok: true, valid: false, error: check.error });
        }

        // FWPT Unified Suite Pass signed CLEARDIFF1. token online verification bridge
        if (isFwptSuitePayload(check.payload)) {
          const suiteCheck = await callFwptInquiry(
            '/api/v1/inquiry/license/verify',
            {
              appKey: 'cleardiff',
              licenseId: check.payload.licenseId,
              ...(validMachineId ? { deviceId: machineId } : {}),
            },
            getClientIp(req),
          );
          if (suiteCheck.networkError) {
            return sendJson(res, 200, {
              ok: true,
              isSuitePass: true,
              networkFallback: true,
              valid: check.valid,
              expired: Boolean(check.expired),
              revoked: false,
              revokedReason: null,
              checkedAt,
              payload: check.payload,
            });
          }
          const d = suiteCheck.data || {};
          const expired = Boolean(check.expired || d.expired);
          const revoked = Boolean(d.revoked) || (!expired && (!suiteCheck.ok || !d.valid));
          const revokedReason = revoked
            ? String(d.reason || suiteCheck.message || 'suite_revoked')
            : null;
          const deviceOk = validMachineId ? Boolean(d.deviceBound) : true;
          const attestation = signRevocationAttestation(
            {
              licenseId: check.payload.licenseId,
              revoked,
              reason: revokedReason || undefined,
              checkedAt,
            },
            privateKeyObj,
          );
          return sendJson(res, 200, {
            ok: true,
            isSuitePass: true,
            valid: Boolean(suiteCheck.ok && d.valid) && !revoked && !expired && deviceOk,
            expired,
            revoked,
            revokedReason,
            ...(validMachineId ? { deviceBound: Boolean(d.deviceBound) } : {}),
            checkedAt,
            attestation,
            payload: check.payload,
          });
        }

        const revRec = safeGet(ledger.revoked, check.payload.licenseId) || null;
        const revoked = Boolean(revRec);
        const licRec = safeGet(ledger.licenses, check.payload.licenseId);
        if (check.valid && !revoked && licRec && validMachineId) {
          if (!licRec.devices || typeof licRec.devices !== 'object' || Array.isArray(licRec.devices)) {
            licRec.devices = Object.create(null);
          }
          const seats = Number(licRec.payload?.seats ?? 1);
          const existing = safeGet(licRec.devices, machineId);
          if (existing || seats <= 0 || Object.keys(licRec.devices).length < seats) {
            const nextName = String(body.deviceName || existing?.deviceName || '未命名设备').trim().slice(0, 80);
            const nextPlatform = String(body.platform || existing?.platform || 'unknown').trim().slice(0, 40);
            const nextAppVer = String(body.appVersion || existing?.appVersion || '').trim().slice(0, 32);
            const nextIp = getClientIp(req);
            const metaChanged =
              !existing ||
              existing.deviceName !== nextName ||
              existing.platform !== nextPlatform ||
              existing.appVersion !== nextAppVer ||
              existing.lastIp !== nextIp;
            const staleLastSeen = !existing || checkedAt - Number(existing.lastSeenAt || 0) >= LAST_SEEN_PERSIST_INTERVAL_MS;
            const updatedDev = {
              machineId,
              deviceName: nextName,
              platform: nextPlatform,
              appVersion: nextAppVer,
              lastIp: nextIp,
              activatedAt: existing?.activatedAt || checkedAt,
              lastSeenAt: checkedAt,
            };
            safeSet(licRec.devices, machineId, updatedDev);
            if (metaChanged || staleLastSeen) {
              saveDevice(licRec, machineId, updatedDev);
            }
            pruneEnterpriseDevices(licRec);
          }
        }
        const attestation = signRevocationAttestation(
          {
            licenseId: check.payload.licenseId,
            revoked,
            reason: revRec?.reason || undefined,
            checkedAt,
          },
          privateKeyObj,
        );
        return sendJson(res, 200, {
          ok: true,
          valid: check.valid && !revoked,
          expired: Boolean(check.expired),
          revoked,
          revokedReason: revRec?.reason || null,
          checkedAt,
          attestation,
          payload: check.payload,
        });
      }

      if (method === 'POST' && pathname === '/api/v1/license/revoke') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const licenseId = String(body.licenseId || '').trim();
        if (!licenseId || isUnsafeKey(licenseId) || /[\r\n]/.test(licenseId)) {
          return sendJson(res, 400, { ok: false, error: 'licenseId is required' });
        }
        revokeLicenseInLedger(licenseId, String(body.reason || 'revoked'));
        return sendJson(res, 200, { ok: true, licenseId, revoked: true, crlVersion: ledger.meta.crlVersion });
      }

      // Ed25519 Signed Certificate Revocation List (offline verifiable by desktop clients)
      if (method === 'GET' && pathname === '/api/v1/license/crl') {
        const rl = checkRateLimit('license_crl', req, rateLimitConfig.crl);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many CRL requests', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const crl = buildSignedCrl(
          Object.keys(ledger.revoked),
          Number(ledger.meta?.crlVersion || 1),
          privateKeyObj,
          Date.now(),
        );
        return sendJson(res, 200, { ok: true, ...crl });
      }

      // Team Seat Binding & Enterprise Floating License Pool: Checkout
      if (method === 'POST' && pathname === '/api/v1/seats/checkout') {
        const rl = checkRateLimit('seats_checkout', req, rateLimitConfig.seats);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many seat checkout requests', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const deviceId = String(body.deviceId || body.machineId || '').trim().slice(0, 128);
        if (!isValidMachineId(deviceId)) {
          return sendJson(res, 400, { ok: false, error: 'INVALID_DEVICE_ID', message: '缺少有效 deviceId' });
        }
        const mode = String(body.mode || 'floating').trim().toLowerCase();
        if (mode !== 'fixed' && mode !== 'floating') {
          return sendJson(res, 400, { ok: false, error: 'INVALID_MODE', message: 'mode 仅支持 fixed 或 floating' });
        }
        const deviceName = String(body.deviceName || '未命名设备').trim().slice(0, 80);
        const appVersion = String(body.appVersion || '').trim().slice(0, 32);
        const platform = String(body.platform || 'unknown').trim().slice(0, 40);
        const now = Date.now();

        const resolved = resolveLicenseFromSeatInput(
          body.licenseToken || body.token,
          body.activationCode || body.licenseCode || body.code,
          now,
        );
        if (!resolved.ok) {
          return sendJson(res, resolved.statusCode, {
            ok: false,
            error: resolved.error,
            message: resolved.message,
          });
        }
        const { licenseId, payload } = resolved;
        sweepStaleSeatLeases(now, licenseId);

        const pool = getOrCreateSeatPool(licenseId);
        const seatsTotal = Math.max(0, Math.trunc(Number(payload?.seats ?? 1)));
        const existing = safeGet(pool, deviceId);
        const currentUsed = Object.keys(pool).length;
        if (!existing && seatsTotal > 0 && currentUsed >= seatsTotal) {
          const activeDevices = Object.values(pool).map(redactSeatLeaseSummary);
          return sendJson(res, 409, {
            ok: false,
            error: 'SEATS_EXHAUSTED',
            message: `授权席位已满（${currentUsed}/${seatsTotal}），请稍后重试或释放空闲设备 / Licensed seat pool exhausted`,
            seatsTotal,
            seatsUsed: currentUsed,
            activeDevices,
          });
        }

        const leaseId = existing?.leaseId || randomId('CD-LEASE', 8);
        const issuedAt = existing?.issuedAt || now;
        const expiresAt =
          mode === 'floating' ? now + floatingLeaseMs : Math.trunc(Number(payload?.expiresAt || 0));
        const heartbeatIntervalSec = mode === 'floating' ? floatingHeartbeatIntervalSec : 0;
        const nextSeatsUsed = existing ? currentUsed : currentUsed + 1;

        const signed = signSeatLeasePayload(
          {
            leaseId,
            licenseId,
            deviceId,
            deviceName,
            mode,
            issuedAt,
            lastHeartbeatAt: now,
            expiresAt,
            heartbeatIntervalSec,
            seatsTotal,
            seatsUsed: nextSeatsUsed,
          },
          privateKeyObj,
        );

        const leaseRec = {
          leaseId,
          licenseId,
          deviceId,
          deviceName,
          appVersion,
          platform,
          mode,
          seatsTotal,
          issuedAt,
          lastHeartbeatAt: now,
          expiresAt,
          heartbeatIntervalSec,
          leaseToken: signed.leaseToken,
          signatureHex: signed.signatureHex,
        };
        saveSeatLease(licenseId, deviceId, leaseRec);
        pruneEnterpriseSeatPool(licenseId, pool, seatsTotal);

        const seatsUsed = Object.keys(pool).length;
        return sendJson(res, 200, {
          ok: true,
          leaseId,
          licenseId,
          deviceId,
          mode,
          expiresAt,
          heartbeatIntervalSec,
          leaseToken: signed.leaseToken,
          signatureHex: signed.signatureHex,
          seatsTotal,
          seatsUsed,
          lease: leaseRec,
        });
      }

      // Team Seat Binding & Enterprise Floating License Pool: Heartbeat
      if (method === 'POST' && pathname === '/api/v1/seats/heartbeat') {
        const rl = checkRateLimit('seats_heartbeat', req, rateLimitConfig.seats);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many heartbeat requests', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const now = Date.now();
        const rawLeaseToken = String(body.leaseToken || '').trim();
        const rawLicenseToken = String(body.licenseToken || body.token || '').trim();
        let licenseId = String(body.licenseId || '').trim();
        let deviceId = String(body.deviceId || body.machineId || '').trim().slice(0, 128);
        let expectedLeaseId = String(body.leaseId || '').trim();

        if (rawLeaseToken) {
          const leaseChk = verifySeatLeaseToken(rawLeaseToken, publicKeyObj, now);
          if (!leaseChk.payload) {
            return sendJson(res, 401, {
              ok: false,
              error: 'INVALID_LEASE_TOKEN',
              message: leaseChk.error || '无效的席位租约签名',
            });
          }
          if (licenseId && licenseId !== leaseChk.payload.licenseId) {
            return sendJson(res, 403, { ok: false, error: 'LICENSE_MISMATCH', message: 'licenseId 与租约不匹配' });
          }
          if (deviceId && deviceId !== leaseChk.payload.deviceId) {
            return sendJson(res, 403, { ok: false, error: 'DEVICE_MISMATCH', message: 'deviceId 与租约不匹配' });
          }
          licenseId = leaseChk.payload.licenseId;
          deviceId = leaseChk.payload.deviceId;
          expectedLeaseId = leaseChk.payload.leaseId;
        } else if (rawLicenseToken) {
          const resolved = resolveLicenseFromSeatInput(rawLicenseToken, '', now);
          if (!resolved.ok) {
            return sendJson(res, resolved.statusCode, {
              ok: false,
              error: resolved.error,
              message: resolved.message,
            });
          }
          if (licenseId && licenseId !== resolved.licenseId) {
            return sendJson(res, 403, { ok: false, error: 'LICENSE_MISMATCH', message: 'licenseId 与授权不匹配' });
          }
          licenseId = resolved.licenseId;
        } else {
          return sendJson(res, 401, {
            ok: false,
            error: 'AUTH_REQUIRED',
            message: '心跳续租需要有效的 leaseToken 或 licenseToken',
          });
        }

        if (!licenseId || isUnsafeKey(licenseId) || !isValidMachineId(deviceId)) {
          return sendJson(res, 400, { ok: false, error: 'INVALID_REQUEST', message: '缺少有效 licenseId 或 deviceId' });
        }

        const lic = safeGet(ledger.licenses, licenseId) || null;
        const revRec = safeGet(ledger.revoked, licenseId) || null;
        if (revRec || lic?.status === 'revoked') {
          removeSeatPool(licenseId);
          return sendJson(res, 403, {
            ok: false,
            error: 'LICENSE_REVOKED',
            reason: revRec?.reason || 'revoked',
          });
        }
        const licExp = Number(lic?.payload?.expiresAt || 0);
        if (licExp > 0 && now > licExp) {
          return sendJson(res, 403, { ok: false, error: 'LICENSE_EXPIRED', message: '授权已过期' });
        }

        sweepStaleSeatLeases(now, licenseId);
        const pool = safeGet(ledger.seatLeases, licenseId);
        const leaseRec = pool ? safeGet(pool, deviceId) : null;
        if (!leaseRec) {
          return sendJson(res, 404, {
            ok: false,
            error: 'LEASE_NOT_FOUND',
            message: '席位租约已过期或已被释放，请重新签出 / Seat lease expired or released',
          });
        }
        if (expectedLeaseId && leaseRec.leaseId !== expectedLeaseId) {
          return sendJson(res, 409, {
            ok: false,
            error: 'LEASE_SUPERSEDED',
            message: '当前设备已签出新租约，旧租约已失效 / Lease superseded',
          });
        }

        const seatsTotal = Math.max(0, Math.trunc(Number(lic?.payload?.seats ?? leaseRec.seatsTotal ?? 1)));
        const seatsUsed = Object.keys(pool).length;
        leaseRec.lastHeartbeatAt = now;
        if (body.appVersion) {
          leaseRec.appVersion = String(body.appVersion).trim().slice(0, 32);
        }
        if (leaseRec.mode === 'floating') {
          leaseRec.expiresAt = now + floatingLeaseMs;
          leaseRec.heartbeatIntervalSec = floatingHeartbeatIntervalSec;
        }
        const signed = signSeatLeasePayload(
          {
            leaseId: leaseRec.leaseId,
            licenseId,
            deviceId,
            deviceName: leaseRec.deviceName,
            mode: leaseRec.mode,
            issuedAt: leaseRec.issuedAt,
            lastHeartbeatAt: leaseRec.lastHeartbeatAt,
            expiresAt: leaseRec.expiresAt,
            heartbeatIntervalSec: leaseRec.heartbeatIntervalSec,
            seatsTotal,
            seatsUsed,
          },
          privateKeyObj,
        );
        leaseRec.leaseToken = signed.leaseToken;
        leaseRec.signatureHex = signed.signatureHex;
        saveSeatLease(licenseId, deviceId, leaseRec);

        return sendJson(res, 200, {
          ok: true,
          leaseId: leaseRec.leaseId,
          licenseId,
          deviceId,
          mode: leaseRec.mode,
          expiresAt: leaseRec.expiresAt,
          heartbeatIntervalSec: leaseRec.heartbeatIntervalSec,
          leaseToken: signed.leaseToken,
          signatureHex: signed.signatureHex,
          seatsTotal,
          seatsUsed,
          lease: leaseRec,
        });
      }

      // Team Seat Binding & Enterprise Floating License Pool: Release
      if (method === 'POST' && pathname === '/api/v1/seats/release') {
        const rl = checkRateLimit('seats_release', req, rateLimitConfig.seats);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many release requests', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const now = Date.now();
        const rawLeaseToken = String(body.leaseToken || '').trim();
        const rawLicenseToken = String(body.licenseToken || body.token || '').trim();
        const rawCode = String(body.activationCode || body.licenseCode || body.code || '').trim();
        let licenseId = String(body.licenseId || '').trim();
        const deviceId = String(body.deviceId || body.machineId || '').trim().slice(0, 128);

        if (!isValidMachineId(deviceId)) {
          return sendJson(res, 400, { ok: false, error: 'INVALID_DEVICE_ID', message: '缺少有效 deviceId' });
        }

        let authorized = false;
        let authLicenseId = '';

        if (rawLeaseToken) {
          const leaseChk = verifySeatLeaseToken(rawLeaseToken, publicKeyObj, now);
          if (!leaseChk.payload) {
            return sendJson(res, 401, { ok: false, error: 'INVALID_LEASE_TOKEN', message: leaseChk.error || '无效的 leaseToken' });
          }
          if (leaseChk.payload.deviceId !== deviceId) {
            return sendJson(res, 403, { ok: false, error: 'DEVICE_MISMATCH', message: '租约与目标 deviceId 不匹配，禁止代释放他人席位' });
          }
          if (licenseId && licenseId !== leaseChk.payload.licenseId) {
            return sendJson(res, 403, { ok: false, error: 'LICENSE_MISMATCH', message: '租约与 licenseId 不匹配' });
          }
          authLicenseId = leaseChk.payload.licenseId;
          authorized = true;
        } else if (rawLicenseToken) {
          const tokChk = verifyLicenseToken(rawLicenseToken, publicKeyObj, now);
          if (!tokChk.payload) {
            return sendJson(res, 401, { ok: false, error: 'INVALID_LICENSE', message: tokChk.error || '无效的 licenseToken' });
          }
          if (licenseId && licenseId !== tokChk.payload.licenseId) {
            return sendJson(res, 403, { ok: false, error: 'LICENSE_MISMATCH', message: 'licenseToken 与 licenseId 不匹配' });
          }
          authLicenseId = tokChk.payload.licenseId;
          authorized = true;
        } else if (rawCode) {
          const normCode = rawCode.toUpperCase().replace(/[^A-Z0-9-]/g, '');
          const lic = findLicenseBySecretInput(rawCode, normCode);
          if (!lic) {
            return sendJson(res, 401, { ok: false, error: 'UNAUTHORIZED_RELEASE', message: '无效的激活码凭证' });
          }
          if (licenseId && licenseId !== lic.licenseId) {
            return sendJson(res, 403, { ok: false, error: 'LICENSE_MISMATCH', message: '激活码与 licenseId 不匹配' });
          }
          authLicenseId = lic.licenseId;
          authorized = true;
        } else if (isAdminAuthorized(req)) {
          if (!licenseId || isUnsafeKey(licenseId)) {
            return sendJson(res, 400, { ok: false, error: 'LICENSE_ID_REQUIRED', message: '缺少 licenseId' });
          }
          authLicenseId = licenseId;
          authorized = true;
        }

        if (!authorized || !authLicenseId || isUnsafeKey(authLicenseId)) {
          return sendJson(res, 401, {
            ok: false,
            error: 'UNAUTHORIZED_RELEASE',
            message: '释放席位必须提供匹配的 leaseToken 或 licenseToken',
          });
        }
        licenseId = authLicenseId;

        sweepStaleSeatLeases(now, licenseId);
        const existed = removeSeatLease(licenseId, deviceId);
        const pool = safeGet(ledger.seatLeases, licenseId);
        const lic = safeGet(ledger.licenses, licenseId);
        const seatsTotal = Math.max(0, Math.trunc(Number(lic?.payload?.seats ?? 0)));
        const seatsUsed = pool ? Object.keys(pool).length : 0;
        return sendJson(res, 200, {
          ok: true,
          released: existed,
          licenseId,
          deviceId,
          seatsTotal,
          seatsUsed,
        });
      }

      // Team Seat Binding & Enterprise Floating License Pool: Status
      if (method === 'GET' && pathname === '/api/v1/seats/status') {
        const rl = checkRateLimit('seats_status', req, rateLimitConfig.seats);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many seat status requests', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const now = Date.now();
        const isAdmin = isAdminAuthorized(req);
        let licenseId = String(url.searchParams.get('licenseId') || '').trim();
        let tokenPayload = null;

        if (!isAdmin) {
          const licTok = extractLicenseTokenHeader(req);
          if (!licTok) {
            return sendJson(res, 401, {
              ok: false,
              error: 'AUTH_REQUIRED',
              message: '查询席位状态需要 X-License-Token 或管理员认证',
            });
          }
          const chk = verifyLicenseToken(licTok, publicKeyObj, now);
          if (!chk.payload) {
            return sendJson(res, 401, { ok: false, error: 'INVALID_LICENSE', message: chk.error || '授权令牌无效' });
          }
          if (licenseId && licenseId !== chk.payload.licenseId) {
            return sendJson(res, 403, { ok: false, error: 'LICENSE_MISMATCH', message: '无权查看其他授权席位状态' });
          }
          licenseId = chk.payload.licenseId;
          tokenPayload = chk.payload;
        }

        if (isAdmin && !licenseId) {
          sweepStaleSeatLeases(now);
          const pools = Object.entries(ledger.seatLeases).map(([lid, pool]) => {
            const lic = safeGet(ledger.licenses, lid);
            const seatsTotal = Math.max(0, Math.trunc(Number(lic?.payload?.seats ?? 0)));
            const devs = Object.values(pool || {}).map(formatAdminSeatLease);
            return {
              licenseId: lid,
              licensee: lic?.payload?.licensee || '',
              edition: lic?.payload?.edition || '',
              seatsTotal,
              seatsUsed: devs.length,
              seatsAvailable: seatsTotal > 0 ? Math.max(0, seatsTotal - devs.length) : null,
              activeDevices: devs,
            };
          });
          return sendJson(res, 200, {
            ok: true,
            floatingLeaseSec,
            poolCount: pools.length,
            pools,
          });
        }

        if (!licenseId || isUnsafeKey(licenseId)) {
          return sendJson(res, 400, { ok: false, error: 'INVALID_LICENSE_ID', message: '无效 licenseId' });
        }

        sweepStaleSeatLeases(now, licenseId);
        const lic = safeGet(ledger.licenses, licenseId) || null;
        const effectivePayload = lic?.payload || tokenPayload;
        if (!effectivePayload) {
          return sendJson(res, 404, { ok: false, error: 'LICENSE_NOT_FOUND', message: '授权不存在' });
        }
        const revRec = safeGet(ledger.revoked, licenseId) || null;
        const pool = safeGet(ledger.seatLeases, licenseId) || Object.create(null);
        const seatsTotal = Math.max(0, Math.trunc(Number(effectivePayload.seats ?? 1)));
        const callerDeviceId = String(
          req.headers['x-device-id'] || url.searchParams.get('deviceId') || '',
        ).trim();
        const activeDevices = Object.values(pool).map((lease) => {
          if (isAdmin) return formatAdminSeatLease(lease);
          const summary = redactSeatLeaseSummary(lease);
          if (callerDeviceId && lease.deviceId === callerDeviceId) {
            return { ...summary, isSelf: true };
          }
          return summary;
        });
        const seatsUsed = activeDevices.length;
        return sendJson(res, 200, {
          ok: true,
          licenseId,
          edition: effectivePayload.edition || '',
          licensee: effectivePayload.licensee || '',
          revoked: Boolean(revRec || lic?.status === 'revoked'),
          seatsTotal,
          seatsUsed,
          seatsAvailable: seatsTotal > 0 ? Math.max(0, seatsTotal - seatsUsed) : null,
          floatingLeaseSec,
          activeDevices,
        });
      }

      // Admin Force-Release a Device from Team / Enterprise Seat Pool
      if (method === 'POST' && pathname === '/api/v1/admin/seats/revoke-device') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const licenseId = String(body.licenseId || '').trim();
        const deviceId = String(body.deviceId || body.machineId || '').trim();
        if (!licenseId || isUnsafeKey(licenseId)) {
          return sendJson(res, 400, { ok: false, error: 'licenseId is required' });
        }
        if (!deviceId && body.all !== true) {
          return sendJson(res, 400, { ok: false, error: 'deviceId is required (or set all: true)' });
        }
        const now = Date.now();
        sweepStaleSeatLeases(now, licenseId);
        const pool = safeGet(ledger.seatLeases, licenseId);
        let removedCount = 0;
        const lic = safeGet(ledger.licenses, licenseId);
        storage.runTransaction(() => {
          if (pool) {
            if (body.all === true) {
              removedCount = Object.keys(pool).length;
              removeSeatPool(licenseId);
            } else if (removeSeatLease(licenseId, deviceId)) {
              removedCount = 1;
            }
          }
          if (lic && lic.devices && typeof lic.devices === 'object') {
            if (body.all === true) {
              clearLicenseDevices(lic);
            } else if (deviceId) {
              removeDevice(lic, deviceId);
            }
          }
        });
        const remainingPool = safeGet(ledger.seatLeases, licenseId);
        const seatsTotal = Math.max(0, Math.trunc(Number(lic?.payload?.seats ?? 0)));
        const seatsUsed = remainingPool ? Object.keys(remainingPool).length : 0;
        return sendJson(res, 200, {
          ok: true,
          revoked: removedCount > 0,
          removedCount,
          licenseId,
          deviceId: deviceId || null,
          seatsTotal,
          seatsUsed,
        });
      }

      // Active Admin Refund API (invokes official WeChat APIv3 / Alipay RSA2 refund gateway & revokes certificate)
      if (method === 'POST' && pathname === '/api/v1/admin/orders/refund') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const orderId = String(body.orderId || '').trim();
        const reason = String(body.reason || '14-day refund request').trim().slice(0, 200);
        const order = safeGet(ledger.orders, orderId);
        if (!order) {
          return sendJson(res, 404, { ok: false, error: 'Order not found' });
        }
        if (order.status === 'refunded') {
          return sendJson(res, 200, {
            ok: true,
            orderId,
            status: 'refunded',
            refund: safeGet(ledger.refunds, orderId) || null,
            alreadyRefunded: true,
          });
        }
        if (order.status !== 'paid') {
          return sendJson(res, 400, { ok: false, error: `Only paid orders can be refunded (current status: ${order.status})` });
        }
        if (refundInFlight.has(orderId)) {
          return sendJson(res, 409, { ok: false, error: 'Refund already in progress for this order' });
        }
        refundInFlight.add(orderId);
        try {
          if (!order.outRefundNo) {
            order.outRefundNo = `REF-${orderId}`.slice(0, 64);
            saveOrder(order);
          }
          let gatewayResult = {
            mode: 'manual',
            outRefundNo: order.outRefundNo,
            gatewayRefundId: null,
            status: 'MANUAL_REFUNDED',
          };
          if (order.payChannel === 'wechat' && wechatReady) {
            const wcRef = await createWechatRefund(order, reason, gateways.wechat, fetchImpl);
            gatewayResult = { mode: 'wechat_v3', ...wcRef };
          } else if (order.payChannel === 'alipay' && alipayReady) {
            const aliRef = await createAlipayRefund(order, reason, gateways.alipay, fetchImpl);
            gatewayResult = { mode: 'alipay_rsa2', ...aliRef };
          } else if (order.payChannel === 'stripe' && gateways.stripe.secretKey && (order.gatewayPaymentIntentId || order.gatewayTradeNo)) {
            const stRef = await refundStripePayment(order, reason, gateways.stripe, fetchImpl);
            gatewayResult = { mode: 'stripe', ...stRef };
          } else if (order.payChannel === 'paypal' && paypalReady && order.gatewayTradeNo) {
            const ppRef = await refundPayPalCapture(order, reason, gateways.paypal, fetchImpl);
            gatewayResult = { mode: 'paypal', ...ppRef };
          }
          order.status = 'refunded';
          order.refundedAt = Date.now();
          const refundRec = {
            orderId,
            licenseId: order.licenseId || null,
            currency: order.currency || 'CNY',
            amountFen: order.amountFen,
            amountMinor: order.amountMinor ?? order.amountFen,
            payChannel: order.payChannel,
            reason,
            mode: gatewayResult.mode,
            outRefundNo: gatewayResult.outRefundNo,
            gatewayRefundId: gatewayResult.gatewayRefundId,
            gatewayStatus: gatewayResult.status,
            refundedAt: order.refundedAt,
          };
          storage.runTransaction(() => {
            saveOrder(order);
            if (order.licenseId) {
              revokeLicenseInLedger(order.licenseId, `refund:${reason}`, order.refundedAt);
            }
            saveRefund(orderId, refundRec);
          });
          return sendJson(res, 200, {
            ok: true,
            orderId,
            status: 'refunded',
            revokedLicenseId: order.licenseId || null,
            refund: refundRec,
          });
        } finally {
          refundInFlight.delete(orderId);
        }
      }

      if (method === 'POST' && pathname === '/api/v1/admin/orders/update') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const orderId = String(body.orderId || '').trim();
        const order = safeGet(ledger.orders, orderId);
        if (!order) {
          return sendJson(res, 404, { ok: false, error: '订单不存在 / Order not found' });
        }
        if (body.planName !== undefined) {
          const pn = String(body.planName || '').trim().slice(0, 80);
          if (pn) order.planName = pn;
        }
        if (body.quantity !== undefined && String(body.quantity).trim() !== '') {
          const rawQty = Number(body.quantity);
          if (!Number.isFinite(rawQty) || rawQty < 1 || rawQty > 999) {
            return sendJson(res, 400, { ok: false, error: '订单数量无效' });
          }
          order.quantity = Math.trunc(rawQty);
        }
        if (body.amountFen !== undefined && String(body.amountFen).trim() !== '') {
          const fen = Number(body.amountFen);
          if (!Number.isFinite(fen) || fen < 0 || fen > 100_000_000) {
            return sendJson(res, 400, { ok: false, error: '订单金额格式无效' });
          }
          order.amountFen = Math.round(fen);
          order.amountMinor = order.amountFen;
        } else if (body.amountYuan !== undefined && String(body.amountYuan).trim() !== '') {
          const yuan = Number(body.amountYuan);
          if (!Number.isFinite(yuan) || yuan < 0 || yuan > 1_000_000) {
            return sendJson(res, 400, { ok: false, error: '订单金额格式无效' });
          }
          order.amountFen = Math.round(yuan * 100);
          order.amountMinor = order.amountFen;
        }
        if (body.payChannel !== undefined && String(body.payChannel).trim() !== '') {
          const ch = String(body.payChannel).trim().toLowerCase();
          if (!['wechat', 'alipay', 'stripe', 'paddle', 'paypal', 'manual'].includes(ch)) {
            return sendJson(res, 400, { ok: false, error: '支付渠道仅支持 wechat / alipay / stripe / paddle / paypal / manual' });
          }
          order.payChannel = ch;
          order.paymentMethod = ch;
        }
        if (body.licenseeName !== undefined) order.licenseeName = String(body.licenseeName || '').trim().slice(0, 120);
        if (body.contactEmail !== undefined) order.contactEmail = String(body.contactEmail || '').trim().slice(0, 120);
        if (body.gatewayTradeNo !== undefined) order.gatewayTradeNo = String(body.gatewayTradeNo || '').trim().slice(0, 80);
        if (body.adminNote !== undefined) order.adminNote = String(body.adminNote || '').trim().slice(0, 240);
        if (body.status !== undefined && String(body.status).trim() !== '') {
          const st = String(body.status).trim().toLowerCase();
          if (!['pending', 'paid', 'refunded', 'cancelled', 'expired'].includes(st)) {
            return sendJson(res, 400, { ok: false, error: '订单状态无效' });
          }
          if (order.status === 'pending' && st === 'paid') {
            return sendJson(res, 400, { ok: false, error: '待确认订单请使用「确认收款发证」自动签发证书' });
          }
          order.status = st;
        }
        order.updatedAt = Date.now();
        saveOrder(order);
        return sendJson(res, 200, { ok: true, orderId, order });
      }

      if (method === 'POST' && pathname === '/api/v1/admin/orders/delete') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const orderId = String(body.orderId || '').trim();
        const force = body.force === true;
        const order = safeGet(ledger.orders, orderId);
        if (!order) {
          return sendJson(res, 404, { ok: false, error: '订单不存在 / Order not found' });
        }
        if (order.status === 'paid' && order.licenseId && !force) {
          return sendJson(res, 409, { ok: false, error: '该订单已支付并关联证书，请先主动退款或勾选强制删除' });
        }
        storage.runTransaction(() => {
          deleteOrder(orderId);
          const inv = safeGet(ledger.invoices, orderId);
          if (inv && inv.status !== 'issued') {
            removeInvoice(orderId);
          }
        });
        return sendJson(res, 200, { ok: true, deleted: true, orderId });
      }

      // Invoice Request Workflow (Customer with X-Order-Token or Admin)
      if (method === 'POST' && pathname === '/api/v1/invoices/request') {
        const rl = checkRateLimit('invoice_req', req, rateLimitConfig.invoiceRequest);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many invoice requests', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const orderId = String(body.orderId || '').trim();
        const order = safeGet(ledger.orders, orderId);
        if (!order) {
          return sendJson(res, 404, { ok: false, error: '订单不存在 / Order not found' });
        }
        const headerToken = String(req.headers['x-order-token'] || body.orderToken || '').trim();
        if (!isAdminAuthorized(req) && !timingSafeStrEqual(headerToken, order.guestToken)) {
          return sendJson(res, 403, { ok: false, error: '无权为该订单申请发票 / Unauthorized order token' });
        }
        if (order.status !== 'paid') {
          return sendJson(res, 400, { ok: false, error: '仅已支付订单支持申请电子发票 / Only paid orders are eligible for invoicing' });
        }
        const invoiceType = String(body.invoiceType || 'personal').trim();
        if (!['personal', 'enterprise_normal', 'enterprise_special'].includes(invoiceType)) {
          return sendJson(res, 400, { ok: false, error: 'Invalid invoiceType' });
        }
        const title = String(body.title || '').trim().slice(0, 160);
        const taxId = String(body.taxId || '').trim().slice(0, 40);
        const receiverEmail = String(body.receiverEmail || order.contactEmail || '').trim().slice(0, 120);
        if (!title) {
          return sendJson(res, 400, { ok: false, error: '请填写发票抬头 / Invoice title is required' });
        }
        if (invoiceType !== 'personal' && !taxId) {
          return sendJson(res, 400, { ok: false, error: '企业发票必须填写纳税人识别号 / Tax ID is required for enterprise invoices' });
        }
        if (!receiverEmail || !receiverEmail.includes('@')) {
          return sendJson(res, 400, { ok: false, error: '请填写有效的电子发票接收邮箱 / Valid receiver email is required' });
        }
        const existing = safeGet(ledger.invoices, orderId);
        if (existing && existing.status === 'issued') {
          return sendJson(res, 200, { ok: true, invoice: existing, alreadyIssued: true });
        }
        const invoiceRec = {
          invoiceRequestId: existing?.invoiceRequestId || randomId('CDINV', 5),
          orderId,
          amountFen: order.amountFen,
          invoiceType,
          title,
          taxId,
          receiverEmail,
          remarks: String(body.remarks || '').trim().slice(0, 200),
          status: 'requested',
          providerMode: 'pending_manual',
          dispatchState: 'pending_manual',
          providerTaskId: null,
          providerError: null,
          requestedAt: Date.now(),
          issuedAt: 0,
          invoiceNo: null,
          downloadUrl: null,
          pdfUrl: null,
          ofdUrl: null,
        };
        const einvoiceResult = await dispatchEInvoiceIssuance(invoiceRec, order, einvoiceConfig, {
          fetchImpl,
          dnsLookup: options.einvoiceDnsLookup,
          resolveDns: options.einvoiceResolveDns,
          allowPrivateEndpoints: einvoiceConfig.allowPrivateEndpoints,
        });
        invoiceRec.providerMode = einvoiceResult.mode;
        invoiceRec.dispatchState = einvoiceResult.status;
        invoiceRec.providerTaskId = einvoiceResult.providerTaskId;
        invoiceRec.providerError = einvoiceResult.error;
        if (einvoiceResult.pdfUrl) invoiceRec.pdfUrl = einvoiceResult.pdfUrl;
        if (einvoiceResult.ofdUrl) invoiceRec.ofdUrl = einvoiceResult.ofdUrl;
        if (einvoiceResult.status === 'issued' && einvoiceResult.invoiceNo) {
          invoiceRec.status = 'issued';
          invoiceRec.invoiceNo = einvoiceResult.invoiceNo;
          invoiceRec.downloadUrl = einvoiceResult.pdfUrl || einvoiceResult.ofdUrl || null;
          invoiceRec.issuedAt = Date.now();
        } else if (einvoiceResult.dispatched) {
          invoiceRec.status = 'processing';
        }
        saveInvoice(orderId, invoiceRec);
        return sendJson(res, 201, { ok: true, invoice: invoiceRec, einvoice: einvoiceResult });
      }

      // External Electronic Invoice (数电票) Provider Webhook Callback (HMAC-verified)
      if (method === 'POST' && pathname === '/api/v1/webhooks/einvoice') {
        const rl = checkRateLimit('webhook_einvoice', req, rateLimitConfig.webhooks);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many e-invoice webhook requests', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        if (!einvoiceConfig.hmacSecret) {
          return sendJson(res, 503, { ok: false, error: 'E-invoice webhook secret not configured' });
        }
        const raw = await readBody(req);
        const sigCheck = verifyEInvoiceWebhookSignature(req.headers, raw, einvoiceConfig);
        if (!sigCheck.ok) {
          return sendJson(res, 401, { ok: false, error: sigCheck.error });
        }
        const body = parseJsonObject(raw);
        const eventId = String(body.eventId || body.id || '').trim();
        if (eventId && markWebhookEventSeen(`einvoice:${eventId}`, 'einvoice')) {
          return sendJson(res, 200, { ok: true, duplicate: true });
        }
        const orderId = String(body.orderId || '').trim();
        const requestId = String(body.requestId || body.invoiceRequestId || '').trim();
        const providerTaskId = String(body.providerTaskId || body.taskId || '').trim();
        let inv = orderId ? safeGet(ledger.invoices, orderId) : null;
        if (!inv && (requestId || providerTaskId)) {
          for (const candidate of Object.values(ledger.invoices)) {
            if (
              (requestId && candidate.invoiceRequestId === requestId) ||
              (providerTaskId && candidate.providerTaskId === providerTaskId)
            ) {
              inv = candidate;
              break;
            }
          }
        }
        if (!inv) {
          return sendJson(res, 404, { ok: false, error: 'Invoice record not found' });
        }
        const ev = String(body.status || body.event || '').trim().toLowerCase();
        if (ev === 'issued' || ev === 'invoice.issued' || ev === 'success') {
          const invoiceNo = String(body.invoiceNo || '').trim().slice(0, 80);
          if (!invoiceNo) {
            return sendJson(res, 400, { ok: false, error: 'invoiceNo is required for issued event' });
          }
          const validateDocUrl = (val, field) => {
            if (val === undefined || val === null || String(val).trim() === '') return { ok: true, url: null };
            const chk = validateEInvoiceEndpointUrl(String(val), {
              allowHttp: true,
              allowPrivateEndpoints: einvoiceConfig.allowPrivateEndpoints,
            });
            if (!chk.ok) return { ok: false, error: `${field}: ${chk.error}` };
            return { ok: true, url: chk.url };
          };
          const pdfChk = validateDocUrl(body.pdfUrl, 'pdfUrl');
          if (!pdfChk.ok) return sendJson(res, 400, { ok: false, error: pdfChk.error });
          const ofdChk = validateDocUrl(body.ofdUrl, 'ofdUrl');
          if (!ofdChk.ok) return sendJson(res, 400, { ok: false, error: ofdChk.error });
          const dlChk = validateDocUrl(body.downloadUrl, 'downloadUrl');
          if (!dlChk.ok) return sendJson(res, 400, { ok: false, error: dlChk.error });

          inv.status = 'issued';
          inv.providerMode = 'external_api';
          inv.dispatchState = 'issued';
          inv.providerError = null;
          if (providerTaskId) inv.providerTaskId = providerTaskId.slice(0, 120);
          inv.invoiceNo = invoiceNo;
          if (pdfChk.url) inv.pdfUrl = pdfChk.url;
          if (ofdChk.url) inv.ofdUrl = ofdChk.url;
          inv.downloadUrl = dlChk.url || inv.pdfUrl || inv.ofdUrl || inv.downloadUrl;
          inv.issuedAt = Date.now();
          saveInvoice(inv.orderId, inv);
          return sendJson(res, 200, { ok: true, invoice: inv });
        }
        if (ev === 'failed' || ev === 'invoice.failed') {
          if (inv.status !== 'issued') {
            inv.status = 'requested';
            inv.providerMode = 'pending_manual';
            inv.dispatchState = 'failed';
            inv.providerError = String(body.error || body.message || 'Provider issuance failed').slice(0, 240);
            saveInvoice(inv.orderId, inv);
          }
          return sendJson(res, 200, { ok: true, invoice: inv });
        }
        return sendJson(res, 400, { ok: false, error: `Unsupported e-invoice event '${ev}'` });
      }

      const invoiceGetMatch = pathname.match(/^\/api\/v1\/invoices\/([A-Za-z0-9_-]+)$/);
      if (method === 'GET' && invoiceGetMatch) {
        const rl = checkRateLimit('invoice_poll', req, rateLimitConfig.orderPoll);
        if (!rl.allowed) {
          return sendJson(
            res,
            429,
            { ok: false, error: 'Too many invoice queries', retryAfterSecs: rl.retryAfterSecs },
            { 'Retry-After': String(rl.retryAfterSecs) },
          );
        }
        const orderId = invoiceGetMatch[1];
        const order = safeGet(ledger.orders, orderId);
        if (!order) {
          return sendJson(res, 404, { ok: false, error: 'Order not found' });
        }
        const headerToken = String(req.headers['x-order-token'] || '').trim();
        if (!isAdminAuthorized(req) && !timingSafeStrEqual(headerToken, order.guestToken)) {
          return sendJson(res, 403, { ok: false, error: 'Unauthorized' });
        }
        return sendJson(res, 200, { ok: true, invoice: safeGet(ledger.invoices, orderId) || null });
      }

      if (method === 'POST' && pathname === '/api/v1/admin/invoices/issue') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = parseJsonObject(raw);
        const orderId = String(body.orderId || '').trim();
        const inv = safeGet(ledger.invoices, orderId);
        if (!inv) {
          return sendJson(res, 404, { ok: false, error: 'Invoice request not found for order' });
        }
        const invoiceNo = String(body.invoiceNo || '').trim().slice(0, 80);
        if (!invoiceNo) {
          return sendJson(res, 400, { ok: false, error: 'invoiceNo is required' });
        }
        let downloadUrl = null;
        if (body.downloadUrl !== undefined && body.downloadUrl !== null && String(body.downloadUrl).trim() !== '') {
          const candidateUrl = String(body.downloadUrl).trim().slice(0, 512);
          if (!isValidHttpUrl(candidateUrl)) {
            return sendJson(res, 400, { ok: false, error: 'downloadUrl must be a valid http(s) URL' });
          }
          downloadUrl = candidateUrl;
        }
        let pdfUrl = inv.pdfUrl || null;
        if (body.pdfUrl !== undefined && body.pdfUrl !== null && String(body.pdfUrl).trim() !== '') {
          const candidatePdf = String(body.pdfUrl).trim().slice(0, 512);
          if (!isValidHttpUrl(candidatePdf)) {
            return sendJson(res, 400, { ok: false, error: 'pdfUrl must be a valid http(s) URL' });
          }
          pdfUrl = candidatePdf;
        }
        let ofdUrl = inv.ofdUrl || null;
        if (body.ofdUrl !== undefined && body.ofdUrl !== null && String(body.ofdUrl).trim() !== '') {
          const candidateOfd = String(body.ofdUrl).trim().slice(0, 512);
          if (!isValidHttpUrl(candidateOfd)) {
            return sendJson(res, 400, { ok: false, error: 'ofdUrl must be a valid http(s) URL' });
          }
          ofdUrl = candidateOfd;
        }
        inv.status = 'issued';
        inv.dispatchState = 'issued';
        inv.providerError = null;
        inv.invoiceNo = invoiceNo;
        inv.pdfUrl = pdfUrl;
        inv.ofdUrl = ofdUrl;
        inv.downloadUrl = downloadUrl || pdfUrl || ofdUrl;
        inv.issuedAt = Date.now();
        saveInvoice(orderId, inv);
        return sendJson(res, 200, { ok: true, invoice: inv });
      }

      if (method === 'GET' && pathname === '/api/v1/admin/orders') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const statusFilter = String(url.searchParams.get('status') || '').trim().toLowerCase();
        const list = Object.values(ledger.orders)
          .filter((o) => !statusFilter || String(o.status || '').toLowerCase() === statusFilter)
          .sort((a, b) => Number(b.createdAt || 0) - Number(a.createdAt || 0))
          .slice(0, 200)
          .map((o) => ({
            orderId: o.orderId,
            planId: o.planId,
            planName: o.planName,
            currency: o.currency || 'CNY',
            quantity: o.quantity,
            amountFen: o.amountFen,
            amountMinor: o.amountMinor ?? o.amountFen,
            payChannel: o.payChannel,
            paymentMethod: o.paymentMethod || o.payChannel,
            paymentMode: o.paymentMode || 'manual_qr',
            gatewaySessionId: o.gatewaySessionId || '',
            gatewayTradeNo: o.gatewayTradeNo || '',
            licenseeName: o.licenseeName,
            contactEmail: o.contactEmail,
            emailDeliveryStatus: o.emailDeliveryStatus || null,
            status: o.status,
            createdAt: o.createdAt,
            expiresAt: o.expiresAt || 0,
            paidAt: o.paidAt,
            refundedAt: o.refundedAt || 0,
            licenseId: o.licenseId,
            licenseToken: o.licenseToken || '',
            adminNote: o.adminNote || '',
            certificate: o.certificate || null,
          }));
        return sendJson(res, 200, { ok: true, count: list.length, orders: list });
      }

      if (method === 'GET' && pathname === '/api/v1/admin/licenses') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const statusFilter = String(url.searchParams.get('status') || '').trim().toLowerCase();
        const list = Object.values(ledger.licenses)
          .filter((l) => {
            const eff = safeGet(ledger.revoked, l.licenseId) ? 'revoked' : String(l.status || 'active').toLowerCase();
            return !statusFilter || eff === statusFilter;
          })
          .sort((a, b) => Number(b.createdAt || 0) - Number(a.createdAt || 0))
          .slice(0, 300)
          .map((l) => {
            const p = l.payload || {};
            const rev = safeGet(ledger.revoked, l.licenseId) || null;
            const devs = l.devices && typeof l.devices === 'object' && !Array.isArray(l.devices)
              ? Object.values(l.devices)
              : (Array.isArray(l.devices) ? l.devices : []);
            return {
              licenseId: l.licenseId,
              licenseCode: l.licenseCode || '',
              orderId: l.orderId || p.orderId || null,
              salesChannel: l.salesChannel || '',
              externalOrderNo: l.externalOrderNo || '',
              paidAmountCents: Number(l.paidAmountCents || 0),
              productId: p.productId || '',
              edition: p.edition || '',
              licensee: p.licensee || '',
              email: p.email || '',
              seats: Number(p.seats ?? 1),
              maxDevices: Number(p.seats ?? 1),
              activeDevices: devs.length,
              devices: devs,
              issuedAt: Number(p.issuedAt || l.createdAt || 0),
              expiresAt: Number(p.expiresAt || 0),
              maintenanceUntil: Number(p.maintenanceUntil || 0),
              features: Array.isArray(p.features) ? p.features : [],
              status: rev ? 'revoked' : (l.status || 'active'),
              revokedAt: rev?.revokedAt || 0,
              revokedReason: rev?.reason || null,
              createdAt: Number(l.createdAt || p.issuedAt || 0),
              notes: p.notes || '',
              token: l.token || '',
              certificate: l.certificate || null,
            };
          });
        return sendJson(res, 200, { ok: true, count: list.length, licenses: list });
      }

      if (method === 'GET' && pathname === '/api/v1/admin/refunds') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const list = Object.values(ledger.refunds || {})
          .sort((a, b) => Number(b.refundedAt || 0) - Number(a.refundedAt || 0))
          .slice(0, 200);
        return sendJson(res, 200, { ok: true, count: list.length, refunds: list });
      }

      if (method === 'GET' && pathname === '/api/v1/admin/invoices') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const list = Object.values(ledger.invoices)
          .sort((a, b) => Number(b.requestedAt || 0) - Number(a.requestedAt || 0))
          .slice(0, 200);
        return sendJson(res, 200, { ok: true, count: list.length, invoices: list });
      }

      if (method === 'GET' && pathname === '/api/v1/admin/overview') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const orders = Object.values(ledger.orders);
        const paidOrders = orders.filter((o) => o.status === 'paid');
        const pendingOrders = orders.filter((o) => o.status === 'pending');
        const refundedOrders = orders.filter((o) => o.status === 'refunded');
        const revenueByCurrency = { CNY: 0, USD: 0, EUR: 0 };
        for (const o of paidOrders) {
          const curr = String(o.currency || 'CNY').toUpperCase();
          const minor = Number(o.amountMinor ?? o.amountFen ?? 0);
          revenueByCurrency[curr] = (revenueByCurrency[curr] || 0) + minor;
        }
        const revenueFen = revenueByCurrency.CNY;
        const pendingInvoices = Object.values(ledger.invoices).filter(
          (i) => i.status === 'requested' || i.status === 'processing',
        ).length;
        sweepStaleSeatLeases(Date.now());
        let activeSeatLeases = 0;
        for (const pool of Object.values(ledger.seatLeases)) {
          if (pool && typeof pool === 'object') {
            activeSeatLeases += Object.keys(pool).length;
          }
        }
        return sendJson(res, 200, {
          ok: true,
          version: SERVER_VERSION,
          storageBackend: storage.backend,
          totalOrders: orders.length,
          paidOrders: paidOrders.length,
          pendingOrders: pendingOrders.length,
          refundedOrders: refundedOrders.length,
          revenueFen,
          revenueYuan: revenueFen / 100,
          revenueByCurrency,
          activeLicenses: Object.values(ledger.licenses).filter((l) => l.status === 'active' && !safeGet(ledger.revoked, l.licenseId)).length,
          revokedLicenses: Object.keys(ledger.revoked).length,
          crlVersion: Number(ledger.meta?.crlVersion || 1),
          activeSeatLeases,
          pendingInvoices,
          totalInvoices: Object.keys(ledger.invoices).length,
        });
      }

      return sendJson(res, 404, { ok: false, error: 'Not found' });
    } catch (err) {
      const code = Number(err?.statusCode) || 500;
      if (code >= 500) {
        console.error('[cleardiff-license-server] Unhandled request error:', err);
        return sendJson(res, code, { ok: false, error: 'Internal server error' });
      }
      const extraHeaders = code === 413 ? { Connection: 'close' } : {};
      return sendJson(res, code, { ok: false, error: err?.message || 'Bad request' }, extraHeaders);
    }
  });

  server.headersTimeout = 10_000;
  server.requestTimeout = 30_000;
  server.keepAliveTimeout = 15_000;
  server.on('close', () => {
    cleanupResourcesSync();
  });
  const origServerClose = server.close.bind(server);
  server.close = (cb) => {
    if (!server.listening) {
      cleanupResourcesSync();
    }
    return origServerClose(cb);
  };

  return { server, publicKeyHex: pubKeyHex, ledger, storage, flushLedger, flushPendingEmails };
}

function runCli(argv) {
  if (argv.includes('--keygen')) {
    const kp = generateEd25519Keypair();
    console.log(JSON.stringify(kp, null, 2));
    return true;
  }
  if (argv.includes('--issue')) {
    const take = (flag, fallback = '') => {
      const idx = argv.indexOf(flag);
      return idx >= 0 && argv[idx + 1] ? argv[idx + 1] : fallback;
    };
    const keyFile = take('--key-file');
    if (!keyFile || !fs.existsSync(keyFile)) {
      console.error('Error: --key-file <keys.json> is required');
      process.exit(2);
    }
    const keys = JSON.parse(fs.readFileSync(keyFile, 'utf8'));
    const privateKeyObj = crypto.createPrivateKey(keys.privateKeyPem);
    const edition = take('--edition', 'proLifetime');
    const licensee = take('--licensee');
    if (!licensee) {
      console.error('Error: --licensee <name> is required');
      process.exit(2);
    }
    const email = take('--email') || undefined;
    const seats = Number(take('--seats', edition === 'enterprise' ? '0' : '1'));
    const days = Number(take('--days', edition === 'proYearly' ? '365' : '0'));
    const now = Date.now();
    const productId =
      edition === 'proYearly'
        ? 'cn.fwpt.cleardiff.pro.yearly'
        : edition === 'proLifetime'
          ? 'cn.fwpt.cleardiff.pro.lifetime'
          : edition === 'team'
            ? 'cn.fwpt.cleardiff.team.seat'
            : 'cn.fwpt.cleardiff.enterprise.site';
    const payload = {
      licenseId: take('--license-id', randomId('CD-LIC', 5)),
      productId,
      edition,
      licensee,
      email,
      seats,
      issuedAt: now,
      expiresAt: days > 0 ? now + days * MS_PER_DAY : 0,
      maintenanceUntil: now + YEAR_MS,
      features:
        edition === 'team' || edition === 'enterprise'
          ? ['desktop', 'cli', 'offline-cert', 'enterprise-policy', 'audit-log']
          : ['desktop', 'offline-cert'],
      orderId: take('--order-id') || undefined,
      notes: take('--notes') || undefined,
    };
    const token = signLicensePayload(payload, privateKeyObj);
    const env = buildCdlicEnvelope(token, payload);
    const outPath = take('--out');
    if (outPath) {
      fs.writeFileSync(outPath, JSON.stringify(env, null, 2) + '\n', 'utf8');
      console.log(`Wrote signed certificate to ${outPath} (${payload.licenseId})`);
    } else {
      console.log(JSON.stringify(env, null, 2));
    }
    return true;
  }
  return false;
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  if (!runCli(process.argv.slice(2))) {
    const port = Number(process.env.PORT || 8790);
    const host = process.env.HOST || '0.0.0.0';
    const { server, publicKeyHex, flushLedger } = createLicenseServer({ enforceClientPublicKey: true });
    const gracefulShutdown = (sig) => {
      console.log(`[cleardiff-license-server] received ${sig}, flushing ledger and shutting down...`);
      server.close(async () => {
        try {
          await flushLedger();
        } catch {
          // ignore
        }
        process.exit(0);
      });
      setTimeout(() => process.exit(0), 5_000).unref();
    };
    process.on('SIGTERM', () => gracefulShutdown('SIGTERM'));
    process.on('SIGINT', () => gracefulShutdown('SIGINT'));
    server.listen(port, host, () => {
      console.log(`[cleardiff-license-server v${SERVER_VERSION}] listening on http://${host}:${port} (pubkey=${publicKeyHex})`);
    });
  }
}
