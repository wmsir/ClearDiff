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
 *   GET  /healthz                  - Service health, public key hex, order & license counts
 *   GET  /api/v1/plans             - Pricing catalog (¥29/年, ¥79 永久, ¥199/席位 团队版)
 *   POST /api/v1/orders/create     - Create WeChat/Alipay checkout order (returns guest orderToken)
 *   GET  /api/v1/orders/:orderId   - Poll order status & retrieve signed CLEARDIFF1 certificate once paid
 *   POST /api/v1/orders/confirm    - (Admin Bearer) Idempotently mark order paid & auto-mint certificate
 *   POST /api/v1/webhooks/payment  - (HMAC X-ClearDiff-Signature or Admin) Auto-mint on paid / revoke on refund
 *   POST /api/v1/license/issue     - (Admin Bearer) Mint custom Pro / Team / Enterprise Site offline certificate
 *   POST /api/v1/license/verify    - Verify Ed25519 token + expiry + revocation status
 *   POST /api/v1/license/revoke    - (Admin Bearer) Revoke a license ID (e.g. refund)
 *   GET  /api/v1/admin/overview    - (Admin Bearer) Orders, revenue & issued certificates summary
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
  createAlipayPrecreateOrder,
  createAlipayRefund,
  createWechatNativeOrder,
  createWechatRefund,
  decryptWechatV3Resource,
  isAlipayConfigured,
  isWechatConfigured,
  loadGatewayConfig,
  verifyAlipayRsa2Notify,
  verifyWechatWebhookSignature,
} from './payment_gateways.mjs';

export const SERVER_VERSION = '1.6.2';
export const CLIENT_EMBEDDED_PUBLIC_KEY_HEX =
  'c7bb10b015278b14ba70ba71a2d18a3e23f49862a28e6f23f6452d729f202b2d';
export const LICENSE_PREFIX = 'CLEARDIFF1';
export const REVOCATION_PREFIX = 'CLEARDIFF_REV1';
export const LICENSE_FORMAT_ID = 'cleardiff-license-v1';
export const FWPT_SUITE_PRODUCT_ID = 'cn.fwpt.cleardiff.fwpt_suite';
export const MS_PER_DAY = 24 * 60 * 60 * 1000;
export const YEAR_MS = 365 * MS_PER_DAY;
export const ORDER_TTL_MS = 30 * 60 * 1000;
export const MAX_BODY_BYTES = 128 * 1024;
export const AUTO_UPGRADE_LIFETIME_YEARS = 3;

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
    priceFen: 2900,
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
    priceFen: 7900,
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
    priceFen: 19900,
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
]);

export const PLANS_BY_ID = new Map(COMMERCIAL_PLANS.map((p) => [p.planId, p]));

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

const PLANS_RESPONSE_JSON = JSON.stringify({
  ok: true,
  currency: 'CNY',
  plans: COMMERCIAL_PLANS,
});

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

function atomicWriteJsonSync(filePath, obj) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  const tmp = `${filePath}.${process.pid}.${Date.now()}.${crypto.randomBytes(4).toString('hex')}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify(obj), 'utf8');
  fs.renameSync(tmp, filePath);
}

async function atomicWriteJsonAsync(filePath, jsonStr) {
  const tmp = `${filePath}.${process.pid}.${Date.now()}.${crypto.randomBytes(4).toString('hex')}.tmp`;
  await fs.promises.writeFile(tmp, jsonStr, 'utf8');
  await fs.promises.rename(tmp, filePath);
}

export function createLicenseServer(options = {}) {
  const dataDir = options.dataDir || process.env.CLEARDIFF_DATA_DIR || path.resolve(process.cwd(), 'data');
  const statePath = path.join(dataDir, 'cleardiff_ledger.json');
  const adminToken = String(options.adminToken ?? process.env.CLEARDIFF_ADMIN_TOKEN ?? '').trim();
  const webhookSecret = String(options.webhookSecret ?? process.env.CLEARDIFF_WEBHOOK_SECRET ?? '').trim();
  const allowEphemeralKey =
    options.allowEphemeralKey === true || process.env.CLEARDIFF_ALLOW_EPHEMERAL_KEY === '1';
  const gateways = loadGatewayConfig(options.gateways || {}, process.env);
  const fetchImpl = options.fetchImpl || fetch;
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

  // Sliding-window per-IP rate limiter to protect checkout, polling, verification, and invoice endpoints
  const rateLimitConfig = {
    windowMs: Math.max(1000, Number(options.rateLimits?.windowMs ?? 60_000)),
    ordersCreate: Math.max(1, Number(options.rateLimits?.ordersCreate ?? 15)),
    licenseVerify: Math.max(1, Number(options.rateLimits?.licenseVerify ?? 60)),
    orderPoll: Math.max(1, Number(options.rateLimits?.orderPoll ?? 120)),
    invoiceRequest: Math.max(1, Number(options.rateLimits?.invoiceRequest ?? 15)),
    adminAuthFail: Math.max(1, Number(options.rateLimits?.adminAuthFail ?? 20)),
    webhooks: Math.max(1, Number(options.rateLimits?.webhooks ?? 120)),
  };
  const MAX_RATE_BUCKETS = 20_000;
  const MAX_ENTERPRISE_DEVICES = 2_000;
  const MAX_UNPAID_ORDERS = 5_000;
  const MAX_WEBHOOK_REPLAY_ENTRIES = 10_000;
  const WEBHOOK_REPLAY_TTL_MS = 24 * 60 * 60 * 1000;
  const LAST_SEEN_PERSIST_INTERVAL_MS = 15 * 60 * 1000;
  const EXPIRED_ORDER_RETENTION_MS = 2 * 60 * 60 * 1000;
  const rateBuckets = new Map();
  const seenWebhookEvents = new Map();
  const refundInFlight = new Set();

  function markWebhookEventSeen(eventKey) {
    if (!eventKey) return false;
    const now = Date.now();
    const prev = seenWebhookEvents.get(eventKey);
    if (prev !== undefined && now - prev < WEBHOOK_REPLAY_TTL_MS) {
      return true;
    }
    seenWebhookEvents.delete(eventKey);
    seenWebhookEvents.set(eventKey, now);
    while (seenWebhookEvents.size > MAX_WEBHOOK_REPLAY_ENTRIES) {
      const oldestKey = seenWebhookEvents.keys().next().value;
      if (oldestKey === undefined) break;
      seenWebhookEvents.delete(oldestKey);
    }
    return false;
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

  function checkRateLimit(bucketName, req, limit) {
    if (options.disableRateLimit === true) return { allowed: true, retryAfterSecs: 0 };
    const ip = getClientIp(req);
    const key = `${bucketName}:${ip}`;
    const now = Date.now();
    const cutoff = now - rateLimitConfig.windowMs;
    const existing = rateBuckets.get(key);
    const arr = existing ? existing.filter((ts) => ts > cutoff) : [];
    if (arr.length >= limit) {
      const oldest = arr[0] || now;
      const retryAfterSecs = Math.max(1, Math.ceil((oldest + rateLimitConfig.windowMs - now) / 1000));
      // Refresh LRU position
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

  fs.mkdirSync(path.dirname(statePath), { recursive: true });
  let ledger = {
    orders: Object.create(null),
    licenses: Object.create(null),
    revoked: Object.create(null),
    invoices: Object.create(null),
    refunds: Object.create(null),
  };
  if (fs.existsSync(statePath)) {
    try {
      const loaded = JSON.parse(fs.readFileSync(statePath, 'utf8'));
      if (loaded && typeof loaded === 'object') {
        ledger = {
          orders: toNullProto(loaded.orders),
          licenses: toNullProto(loaded.licenses),
          revoked: toNullProto(loaded.revoked),
          invoices: toNullProto(loaded.invoices),
          refunds: toNullProto(loaded.refunds),
        };
      }
    } catch {
      // keep clean ledger on corrupted boot file
    }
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
    }
  }

  function deleteOrder(orderId) {
    if (safeDel(ledger.orders, orderId)) {
      ordersCount = Math.max(0, ordersCount - 1);
      unpaidOrderIds.delete(orderId);
      return true;
    }
    return false;
  }

  function setLicense(licenseId, lic) {
    const existed = safeGet(ledger.licenses, licenseId) !== undefined;
    if (safeSet(ledger.licenses, licenseId, lic)) {
      if (!existed) licensesCount += 1;
      indexLicense(lic);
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
    for (let i = 0; i < excess; i++) {
      safeDel(licRec.devices, keys[i]);
    }
  }

  // Debounced single-flight async persistence prevents blocking the Node event loop on every request,
  // while still guaranteeing atomic writes, error retry, and synchronous flush on server shutdown.
  let persistDirty = false;
  let persistWriting = false;
  let persistTimer = null;
  let persistRetryTimer = null;
  let serverClosed = false;

  async function runAsyncPersistLoop() {
    if (persistWriting || serverClosed) return;
    persistWriting = true;
    try {
      while (persistDirty && !serverClosed) {
        persistDirty = false;
        const jsonStr = JSON.stringify(ledger);
        await atomicWriteJsonAsync(statePath, jsonStr);
      }
    } catch (err) {
      if (!serverClosed) {
        console.error('[cleardiff-license-server] Async ledger persist failed, scheduling retry:', err?.message || err);
        persistDirty = true;
        if (!persistRetryTimer) {
          persistRetryTimer = setTimeout(() => {
            persistRetryTimer = null;
            void runAsyncPersistLoop();
          }, 1_000);
          if (typeof persistRetryTimer.unref === 'function') {
            persistRetryTimer.unref();
          }
        }
      }
    } finally {
      persistWriting = false;
    }
  }

  function persist() {
    if (serverClosed) return;
    persistDirty = true;
    if (persistTimer) return;
    persistTimer = setTimeout(() => {
      persistTimer = null;
      void runAsyncPersistLoop();
    }, 25);
    if (typeof persistTimer.unref === 'function') {
      persistTimer.unref();
    }
  }

  function flushPersistSync() {
    if (persistTimer) {
      clearTimeout(persistTimer);
      persistTimer = null;
    }
    if (persistRetryTimer) {
      clearTimeout(persistRetryTimer);
      persistRetryTimer = null;
    }
    if (persistDirty) {
      persistDirty = false;
      try {
        atomicWriteJsonSync(statePath, ledger);
      } catch (err) {
        console.error('[cleardiff-license-server] Sync ledger flush failed:', err?.message || err);
      }
    }
  }

  // Periodic background maintenance: sweep expired rate buckets, replay cache, and expired unpaid orders.
  const maintenanceTimer = setInterval(() => {
    const now = Date.now();
    const cutoff = now - rateLimitConfig.windowMs;
    for (const [k, v] of rateBuckets.entries()) {
      if (!v.length || v[v.length - 1] <= cutoff) {
        rateBuckets.delete(k);
      }
    }
    for (const [k, ts] of seenWebhookEvents.entries()) {
      if (now - ts >= WEBHOOK_REPLAY_TTL_MS) {
        seenWebhookEvents.delete(k);
      }
    }
    if (pruneExpiredUnpaidOrders(now, false)) {
      persist();
    }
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

    if (plan.planId === 'pro_yearly') {
      const qtyYears = Math.max(1, Math.min(3, Number(order.quantity || 1)));
      if (qtyYears >= AUTO_UPGRADE_LIFETIME_YEARS) {
        edition = 'proLifetime';
        productId = 'cn.fwpt.cleardiff.pro.lifetime';
        expiresAt = 0;
        autoUpgradedToLifetime = true;
      } else {
        expiresAt = nowMs + qtyYears * YEAR_MS;
      }
    } else if (plan.planId === 'team_seat') {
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
    setLicense(licenseId, rec);
    order.status = 'paid';
    order.paidAt = nowMs;
    order.licenseId = licenseId;
    order.licenseToken = token;
    order.certificate = certificate;
    unpaidOrderIds.delete(order.orderId);
    persist();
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
        return sendJson(res, 200, {
          ok: true,
          service: 'cleardiff-license-server',
          version: SERVER_VERSION,
          publicKeyHex: pubKeyHex,
          paymentGateways: {
            wechat: wechatReady ? 'wechat_v3' : 'manual',
            alipay: alipayReady ? 'alipay_rsa2' : 'manual',
          },
          ordersCount,
          licensesCount,
        });
      }

      if (method === 'GET' && pathname === '/api/v1/plans') {
        return sendJson(res, 200, PLANS_RESPONSE_JSON, {
          'Cache-Control': 'public, max-age=300',
        });
      }

      if (method === 'POST' && pathname === '/api/v1/orders/create') {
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
        const plan = PLANS_BY_ID.get(String(body.planId || 'pro_lifetime').trim());
        if (!plan) {
          return sendJson(res, 400, { ok: false, error: '无效的授权方案 / Invalid planId' });
        }
        const rawQty = body.quantity === undefined || body.quantity === null || body.quantity === '' ? 1 : Number(body.quantity);
        if (!Number.isFinite(rawQty) || !Number.isInteger(rawQty) || rawQty < plan.minQty || rawQty > plan.maxQty) {
          return sendJson(res, 400, {
            ok: false,
            error: `购买数量必须为 ${plan.minQty}~${plan.maxQty} 之间的整数 / Invalid quantity`,
          });
        }
        const qty = rawQty;
        const payChannel = String(body.payChannel || body.channel || 'wechat').trim().toLowerCase();
        if (payChannel !== 'wechat' && payChannel !== 'alipay') {
          return sendJson(res, 400, { ok: false, error: '仅支持微信或支付宝渠道 / Supported channels: wechat, alipay' });
        }
        const licenseeName = String(body.licenseeName || body.licensee || '').trim().slice(0, 120);
        const contactEmail = String(body.contactEmail || body.email || '').trim().slice(0, 120);
        if (!licenseeName && !contactEmail) {
          return sendJson(res, 400, { ok: false, error: '请填写授权持有人姓名/企业名称或接收邮箱' });
        }
        const now = Date.now();
        const orderId = randomId('CDORD', 5);
        const guestToken = crypto.randomBytes(24).toString('base64url');
        const amountFen = plan.priceFen * qty;
        const order = {
          orderId,
          guestToken,
          planId: plan.planId,
          planName: plan.name,
          quantity: qty,
          amountFen,
          payChannel,
          licenseeName: licenseeName || contactEmail,
          contactEmail,
          status: 'pending',
          createdAt: now,
          expiresAt: now + ORDER_TTL_MS,
          paidAt: 0,
          licenseId: null,
          licenseToken: null,
          certificate: null,
        };
        let paymentInfo = {
          mode: 'manual_qr',
          channel: payChannel,
          qrCodeUrl: null,
        };
        if (payChannel === 'wechat' && wechatReady) {
          const wcRes = await createWechatNativeOrder(order, gateways.wechat, fetchImpl);
          paymentInfo = { mode: 'official_api', channel: 'wechat', qrCodeUrl: wcRes.codeUrl };
        } else if (payChannel === 'alipay' && alipayReady) {
          const aliRes = await createAlipayPrecreateOrder(order, gateways.alipay, fetchImpl);
          paymentInfo = { mode: 'official_api', channel: 'alipay', qrCodeUrl: aliRes.qrCode };
        }
        order.paymentMode = paymentInfo.mode;
        order.qrCodeUrl = paymentInfo.qrCodeUrl;
        setOrder(orderId, order);
        persist();
        return sendJson(res, 201, {
          ok: true,
          order: {
            orderId: order.orderId,
            planId: order.planId,
            planName: order.planName,
            quantity: order.quantity,
            amountFen: order.amountFen,
            payChannel: order.payChannel,
            licenseeName: order.licenseeName,
            contactEmail: order.contactEmail,
            status: order.status,
            createdAt: order.createdAt,
            expiresAt: order.expiresAt,
          },
          payment: paymentInfo,
          orderToken: guestToken,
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
          persist();
        }
        return sendJson(res, 200, {
          ok: true,
          order: {
            orderId: order.orderId,
            planId: order.planId,
            planName: order.planName,
            quantity: order.quantity,
            amountFen: order.amountFen,
            payChannel: order.payChannel,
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
          const rec = mintCertificateForOrder(order);
          return sendJson(res, 200, {
            ok: true,
            orderId: order.orderId,
            status: 'paid',
            licenseId: rec.licenseId,
          });
        }
        if (event === 'refunded' || event === 'payment.refunded') {
          order.status = 'refunded';
          unpaidOrderIds.delete(order.orderId);
          const linkedLic = order.licenseId ? safeGet(ledger.licenses, order.licenseId) : null;
          if (linkedLic) {
            linkedLic.status = 'revoked';
            safeSet(ledger.revoked, order.licenseId, {
              revokedAt: Date.now(),
              reason: String(body.reason || 'refund'),
            });
          }
          persist();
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
        if (eventId && markWebhookEventSeen(`wechat:${eventId}`)) {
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
          order.status = 'refunded';
          unpaidOrderIds.delete(order.orderId);
          const linkedLic = order.licenseId ? safeGet(ledger.licenses, order.licenseId) : null;
          if (linkedLic) {
            linkedLic.status = 'revoked';
            safeSet(ledger.revoked, order.licenseId, {
              revokedAt: Date.now(),
              reason: 'wechat_refund',
            });
          }
          persist();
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
        if (notifyId && markWebhookEventSeen(`alipay:${notifyId}`)) {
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
          order.status = 'refunded';
          unpaidOrderIds.delete(order.orderId);
          const linkedLic = order.licenseId ? safeGet(ledger.licenses, order.licenseId) : null;
          if (linkedLic) {
            linkedLic.status = 'revoked';
            safeSet(ledger.revoked, order.licenseId, {
              revokedAt: Date.now(),
              reason: 'alipay_refund',
            });
          }
          persist();
        }
        res.writeHead(200, { 'Content-Type': 'text/plain; charset=utf-8' });
        res.end('success');
        return;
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
        persist();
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
        safeSet(lic.devices, machineId, devRecord);
        pruneEnterpriseDevices(lic);
        persist();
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
          safeDel(lic.devices, machineId);
          persist();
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
          lic.status = 'revoked';
          safeSet(ledger.revoked, licenseId, { revokedAt: now, reason: String(body.revokedReason || 'admin_revoked') });
        } else if (body.status === 'active') {
          lic.status = 'active';
          safeDel(ledger.revoked, licenseId);
        }
        if (payloadChanged) {
          if (lic.token) licenseByToken.delete(lic.token);
          lic.token = signLicensePayload(lic.payload, privateKeyObj);
          lic.certificate = buildCdlicEnvelope(lic.token, lic.payload);
          indexLicense(lic);
        }
        persist();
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
          safeDel(lic.devices, machineId);
        } else {
          lic.devices = Object.create(null);
        }
        persist();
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
            safeSet(licRec.devices, machineId, {
              machineId,
              deviceName: nextName,
              platform: nextPlatform,
              appVersion: nextAppVer,
              lastIp: nextIp,
              activatedAt: existing?.activatedAt || checkedAt,
              lastSeenAt: checkedAt,
            });
            pruneEnterpriseDevices(licRec);
            if (metaChanged || staleLastSeen) {
              persist();
            }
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
        if (!licenseId || isUnsafeKey(licenseId)) {
          return sendJson(res, 400, { ok: false, error: 'licenseId is required' });
        }
        safeSet(ledger.revoked, licenseId, {
          revokedAt: Date.now(),
          reason: String(body.reason || 'revoked'),
        });
        const lic = safeGet(ledger.licenses, licenseId);
        if (lic) {
          lic.status = 'revoked';
        }
        persist();
        return sendJson(res, 200, { ok: true, licenseId, revoked: true });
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
            persist();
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
          }
          order.status = 'refunded';
          order.refundedAt = Date.now();
          unpaidOrderIds.delete(orderId);
          const linkedLic = order.licenseId ? safeGet(ledger.licenses, order.licenseId) : null;
          if (linkedLic) {
            linkedLic.status = 'revoked';
            safeSet(ledger.revoked, order.licenseId, {
              revokedAt: order.refundedAt,
              reason: `refund:${reason}`,
            });
          }
          const refundRec = {
            orderId,
            licenseId: order.licenseId || null,
            amountFen: order.amountFen,
            payChannel: order.payChannel,
            reason,
            mode: gatewayResult.mode,
            outRefundNo: gatewayResult.outRefundNo,
            gatewayRefundId: gatewayResult.gatewayRefundId,
            gatewayStatus: gatewayResult.status,
            refundedAt: order.refundedAt,
          };
          safeSet(ledger.refunds, orderId, refundRec);
          persist();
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
        } else if (body.amountYuan !== undefined && String(body.amountYuan).trim() !== '') {
          const yuan = Number(body.amountYuan);
          if (!Number.isFinite(yuan) || yuan < 0 || yuan > 1_000_000) {
            return sendJson(res, 400, { ok: false, error: '订单金额格式无效' });
          }
          order.amountFen = Math.round(yuan * 100);
        }
        if (body.payChannel !== undefined && String(body.payChannel).trim() !== '') {
          const ch = String(body.payChannel).trim().toLowerCase();
          if (!['wechat', 'alipay', 'manual'].includes(ch)) {
            return sendJson(res, 400, { ok: false, error: '支付渠道仅支持 wechat / alipay / manual' });
          }
          order.payChannel = ch;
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
          if (st === 'pending' || st === 'expired') {
            unpaidOrderIds.add(orderId);
          } else {
            unpaidOrderIds.delete(orderId);
          }
        }
        order.updatedAt = Date.now();
        persist();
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
        deleteOrder(orderId);
        const inv = safeGet(ledger.invoices, orderId);
        if (inv && inv.status !== 'issued') {
          safeDel(ledger.invoices, orderId);
        }
        persist();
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
          requestedAt: Date.now(),
          issuedAt: 0,
          invoiceNo: null,
          downloadUrl: null,
        };
        safeSet(ledger.invoices, orderId, invoiceRec);
        persist();
        return sendJson(res, 201, { ok: true, invoice: invoiceRec });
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
        inv.status = 'issued';
        inv.invoiceNo = invoiceNo;
        inv.downloadUrl = downloadUrl;
        inv.issuedAt = Date.now();
        persist();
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
            quantity: o.quantity,
            amountFen: o.amountFen,
            payChannel: o.payChannel,
            paymentMode: o.paymentMode || 'manual_qr',
            gatewayTradeNo: o.gatewayTradeNo || '',
            licenseeName: o.licenseeName,
            contactEmail: o.contactEmail,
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
        const revenueFen = paidOrders.reduce((acc, o) => acc + Number(o.amountFen || 0), 0);
        const pendingInvoices = Object.values(ledger.invoices).filter((i) => i.status === 'requested').length;
        return sendJson(res, 200, {
          ok: true,
          version: SERVER_VERSION,
          totalOrders: orders.length,
          paidOrders: paidOrders.length,
          pendingOrders: pendingOrders.length,
          refundedOrders: refundedOrders.length,
          revenueFen,
          revenueYuan: revenueFen / 100,
          activeLicenses: Object.values(ledger.licenses).filter((l) => l.status === 'active' && !safeGet(ledger.revoked, l.licenseId)).length,
          revokedLicenses: Object.keys(ledger.revoked).length,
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
    serverClosed = true;
    clearInterval(maintenanceTimer);
    flushPersistSync();
  });

  return { server, publicKeyHex: pubKeyHex, ledger };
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
    const { server, publicKeyHex } = createLicenseServer({ enforceClientPublicKey: true });
    const gracefulShutdown = (sig) => {
      console.log(`[cleardiff-license-server] received ${sig}, flushing ledger and shutting down...`);
      server.close(() => process.exit(0));
      setTimeout(() => process.exit(0), 5_000).unref();
    };
    process.on('SIGTERM', () => gracefulShutdown('SIGTERM'));
    process.on('SIGINT', () => gracefulShutdown('SIGINT'));
    server.listen(port, host, () => {
      console.log(`[cleardiff-license-server v${SERVER_VERSION}] listening on http://${host}:${port} (pubkey=${publicKeyHex})`);
    });
  }
}
