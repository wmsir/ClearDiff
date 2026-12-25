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

export const SERVER_VERSION = '1.5.1';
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

function randomId(prefix, bytes = 6) {
  return `${prefix}-${crypto.randomBytes(bytes).toString('hex').toUpperCase()}`;
}

function timingSafeStrEqual(a, b) {
  const ba = Buffer.from(String(a || ''), 'utf8');
  const bb = Buffer.from(String(b || ''), 'utf8');
  if (ba.length === 0 || ba.length !== bb.length) return false;
  return crypto.timingSafeEqual(ba, bb);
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
  const LAST_SEEN_PERSIST_INTERVAL_MS = 15 * 60 * 1000;
  const EXPIRED_ORDER_RETENTION_MS = 7 * 24 * 60 * 60 * 1000;
  const rateBuckets = new Map();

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

  function getClientIp(req) {
    const remote = String(req.socket?.remoteAddress || 'unknown');
    if (isTrustedProxySocket(remote)) {
      const xff = String(req.headers['x-forwarded-for'] || '').split(',')[0].trim();
      if (xff) return xff;
    }
    return remote;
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
  let ledger = { orders: {}, licenses: {}, revoked: {}, invoices: {}, refunds: {} };
  if (fs.existsSync(statePath)) {
    try {
      const loaded = JSON.parse(fs.readFileSync(statePath, 'utf8'));
      if (loaded && typeof loaded === 'object') {
        ledger = {
          orders: loaded.orders || {},
          licenses: loaded.licenses || {},
          revoked: loaded.revoked || {},
          invoices: loaded.invoices || {},
          refunds: loaded.refunds || {},
        };
      }
    } catch {
      // keep clean ledger on corrupted boot file
    }
  }

  // O(1) secondary lookup indices for licenses (avoids O(L) Object.values().find() scans).
  const licenseByCode = new Map();
  const licenseByIdUpper = new Map();
  const licenseByToken = new Map();
  function indexLicense(lic) {
    if (!lic || !lic.licenseId) return;
    licenseByIdUpper.set(String(lic.licenseId).toUpperCase(), lic);
    if (lic.licenseCode) {
      licenseByCode.set(String(lic.licenseCode).toUpperCase(), lic);
    }
    if (lic.token) {
      licenseByToken.set(String(lic.token), lic);
    }
  }
  function findLicenseByInput(rawInput, normCode) {
    return (
      licenseByCode.get(normCode) ||
      licenseByIdUpper.get(normCode) ||
      licenseByToken.get(rawInput) ||
      null
    );
  }
  for (const lic of Object.values(ledger.licenses)) {
    indexLicense(lic);
  }

  function pruneEnterpriseDevices(licRec) {
    const seats = Number(licRec.payload?.seats ?? 1);
    if (seats > 0 || !licRec.devices) return;
    const keys = Object.keys(licRec.devices);
    if (keys.length <= MAX_ENTERPRISE_DEVICES) return;
    keys.sort((a, b) => Number(licRec.devices[a]?.lastSeenAt || 0) - Number(licRec.devices[b]?.lastSeenAt || 0));
    const excess = keys.length - MAX_ENTERPRISE_DEVICES;
    for (let i = 0; i < excess; i++) {
      delete licRec.devices[keys[i]];
    }
  }

  // Debounced single-flight async persistence prevents blocking the Node event loop on every request,
  // while still guaranteeing atomic writes and synchronous flush on server shutdown.
  let persistDirty = false;
  let persistWriting = false;
  let persistTimer = null;

  async function runAsyncPersistLoop() {
    if (persistWriting) return;
    persistWriting = true;
    try {
      while (persistDirty) {
        persistDirty = false;
        const jsonStr = JSON.stringify(ledger);
        await atomicWriteJsonAsync(statePath, jsonStr);
      }
    } catch {
      // Best-effort async write; next mutation or close will retry cleanly.
    } finally {
      persistWriting = false;
    }
  }

  function persist() {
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
    if (persistDirty) {
      persistDirty = false;
      try {
        atomicWriteJsonSync(statePath, ledger);
      } catch {
        // ignore shutdown flush failure if temp dir already removed
      }
    }
  }

  // Periodic background maintenance: sweep expired rate buckets and prune ancient unpaid expired orders.
  const maintenanceTimer = setInterval(() => {
    const now = Date.now();
    const cutoff = now - rateLimitConfig.windowMs;
    for (const [k, v] of rateBuckets.entries()) {
      if (!v.length || v[v.length - 1] <= cutoff) {
        rateBuckets.delete(k);
      }
    }
    let prunedOrders = false;
    for (const [oid, o] of Object.entries(ledger.orders)) {
      if (
        o &&
        (o.status === 'expired' || (o.status === 'pending' && now > Number(o.expiresAt || 0))) &&
        now - Number(o.createdAt || 0) > EXPIRED_ORDER_RETENTION_MS
      ) {
        delete ledger.orders[oid];
        prunedOrders = true;
      }
    }
    if (prunedOrders) {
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
    if (order.licenseId && ledger.licenses[order.licenseId]) {
      return ledger.licenses[order.licenseId];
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
      status: 'active',
      payload,
      token,
      certificate,
      createdAt: nowMs,
    };
    ledger.licenses[licenseId] = rec;
    indexLicense(rec);
    order.status = 'paid';
    order.paidAt = nowMs;
    order.licenseId = licenseId;
    order.licenseToken = token;
    order.certificate = certificate;
    persist();
    return rec;
  }

  function readBody(req) {
    return new Promise((resolve, reject) => {
      const chunks = [];
      let total = 0;
      req.on('data', (c) => {
        total += c.length;
        if (total > MAX_BODY_BYTES) {
          reject(Object.assign(new Error('Request body too large'), { statusCode: 413 }));
          req.destroy();
          return;
        }
        chunks.push(c);
      });
      req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
      req.on('error', reject);
    });
  }

  function sendJson(res, status, data, extraHeaders = {}) {
    const body = JSON.stringify(data);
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

  function isUnsafeKey(key) {
    return key === '__proto__' || key === 'constructor' || key === 'prototype';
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

      if (isAdminOnlyRoute(pathname) && !isAdminAuthorized(req)) {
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
          ordersCount: Object.keys(ledger.orders).length,
          licensesCount: Object.keys(ledger.licenses).length,
        });
      }

      if (method === 'GET' && pathname === '/api/v1/plans') {
        return sendJson(res, 200, {
          ok: true,
          currency: 'CNY',
          plans: COMMERCIAL_PLANS,
        });
      }

      if (method === 'POST' && pathname === '/api/v1/orders/create') {
        const rl = checkRateLimit('orders_create', req, rateLimitConfig.ordersCreate);
        if (!rl.allowed) {
          res.setHeader('Retry-After', String(rl.retryAfterSecs));
          return sendJson(res, 429, {
            ok: false,
            error: '请求过于频繁，请稍后重试 / Too many order requests; please retry shortly',
            retryAfterSecs: rl.retryAfterSecs,
          });
        }
        const raw = await readBody(req);
        const body = raw ? JSON.parse(raw) : {};
        const plan = PLANS_BY_ID.get(String(body.planId || 'pro_lifetime').trim());
        if (!plan) {
          return sendJson(res, 400, { ok: false, error: '无效的授权方案 / Invalid planId' });
        }
        const qty = Math.max(plan.minQty, Math.min(plan.maxQty, Math.trunc(Number(body.quantity || 1))));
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
        ledger.orders[orderId] = order;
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
          res.setHeader('Retry-After', String(rl.retryAfterSecs));
          return sendJson(res, 429, { ok: false, error: 'Too many poll requests', retryAfterSecs: rl.retryAfterSecs });
        }
        const orderId = orderMatch[1];
        const order = ledger.orders[orderId];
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
        const body = raw ? JSON.parse(raw) : {};
        const order = ledger.orders[String(body.orderId || '').trim()];
        if (!order) {
          return sendJson(res, 404, { ok: false, error: 'Order not found' });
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
        const raw = await readBody(req);
        const sigHeader = String(req.headers['x-cleardiff-signature'] || '').trim();
        const sigValid =
          webhookSecret &&
          sigHeader &&
          timingSafeStrEqual(
            sigHeader,
            crypto.createHmac('sha256', webhookSecret).update(raw, 'utf8').digest('hex'),
          );
        if (!sigValid && !isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Invalid webhook signature' });
        }
        const body = raw ? JSON.parse(raw) : {};
        const event = String(body.event || '').trim().toLowerCase();
        const order = ledger.orders[String(body.orderId || '').trim()];
        if (!order) {
          return sendJson(res, 404, { ok: false, error: 'Order not found' });
        }
        if (event === 'paid' || event === 'payment.succeeded') {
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
          if (order.licenseId && ledger.licenses[order.licenseId]) {
            ledger.licenses[order.licenseId].status = 'revoked';
            ledger.revoked[order.licenseId] = {
              revokedAt: Date.now(),
              reason: String(body.reason || 'refund'),
            };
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
          res.setHeader('Retry-After', String(rl.retryAfterSecs));
          return sendJson(res, 429, { code: 'FAIL', message: 'Too many webhook requests' });
        }
        if (!wechatReady) {
          return sendJson(res, 503, { code: 'FAIL', message: 'WeChat Pay APIv3 gateway not configured' });
        }
        const raw = await readBody(req);
        const sigCheck = verifyWechatWebhookSignature(req.headers, raw, gateways.wechat);
        if (!sigCheck.ok) {
          return sendJson(res, 401, { code: 'FAIL', message: sigCheck.error });
        }
        const body = raw ? JSON.parse(raw) : {};
        const eventType = String(body.event_type || '').trim();
        let plain;
        try {
          plain = decryptWechatV3Resource(body.resource, gateways.wechat.apiV3Key);
        } catch {
          return sendJson(res, 400, { code: 'FAIL', message: 'Failed to decrypt WeChat payment resource' });
        }
        if (plain.mchid && plain.mchid !== gateways.wechat.mchId) {
          return sendJson(res, 400, { code: 'FAIL', message: 'Merchant ID mismatch' });
        }
        const orderId = String(plain.out_trade_no || '').trim();
        const order = !isUnsafeKey(orderId) && Object.prototype.hasOwnProperty.call(ledger.orders, orderId)
          ? ledger.orders[orderId]
          : null;
        if (!order) {
          return sendJson(res, 404, { code: 'FAIL', message: 'Order not found' });
        }
        if (eventType === 'TRANSACTION.SUCCESS' && plain.trade_state === 'SUCCESS') {
          const paidFen = Number(plain.amount?.total);
          if (!Number.isInteger(paidFen) || paidFen !== order.amountFen) {
            return sendJson(res, 400, { code: 'FAIL', message: 'WeChat payment amount mismatch' });
          }
          order.gatewayTradeNo = String(plain.transaction_id || '');
          mintCertificateForOrder(order);
          return sendJson(res, 200, { code: 'SUCCESS', message: '成功' });
        }
        if (eventType === 'REFUND.SUCCESS' || plain.refund_status === 'SUCCESS') {
          order.status = 'refunded';
          if (order.licenseId && ledger.licenses[order.licenseId]) {
            ledger.licenses[order.licenseId].status = 'revoked';
            ledger.revoked[order.licenseId] = {
              revokedAt: Date.now(),
              reason: 'wechat_refund',
            };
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
          res.setHeader('Retry-After', String(rl.retryAfterSecs));
          res.writeHead(429, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        if (!alipayReady) {
          res.writeHead(503, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        const raw = await readBody(req);
        const paramsObj = Object.fromEntries(new URLSearchParams(raw).entries());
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
        const order = ledger.orders[String(paramsObj.out_trade_no || '').trim()];
        if (!order) {
          res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        const status = String(paramsObj.trade_status || '').trim();
        const paidFen = Math.round(Number(paramsObj.total_amount) * 100);
        if (!Number.isInteger(paidFen) || paidFen <= 0 || paidFen !== order.amountFen) {
          res.writeHead(400, { 'Content-Type': 'text/plain; charset=utf-8' });
          res.end('fail');
          return;
        }
        if (status === 'TRADE_SUCCESS' || status === 'TRADE_FINISHED') {
          order.gatewayTradeNo = String(paramsObj.trade_no || '');
          mintCertificateForOrder(order);
        } else if (status === 'TRADE_CLOSED' && Number(paramsObj.refund_fee || 0) > 0) {
          order.status = 'refunded';
          if (order.licenseId && ledger.licenses[order.licenseId]) {
            ledger.licenses[order.licenseId].status = 'revoked';
            ledger.revoked[order.licenseId] = {
              revokedAt: Date.now(),
              reason: 'alipay_refund',
            };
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
        const body = raw ? JSON.parse(raw) : {};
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
          seats: body.seats !== undefined ? Math.max(0, Math.trunc(Number(body.seats))) : edition === 'enterprise' ? 0 : 3,
          issuedAt: now,
          expiresAt: durationDays > 0 ? now + durationDays * MS_PER_DAY : 0,
          maintenanceUntil: now + Math.max(1, Number(body.maintenanceYears || 1)) * YEAR_MS,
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
          paidAmountCents: Math.max(0, Math.trunc(Number(body.paidAmountCents || 0))),
          devices: {},
          status: 'active',
          payload,
          token,
          certificate,
          createdAt: now,
        };
        ledger.licenses[licenseId] = issuedRec;
        indexLicense(issuedRec);
        persist();
        return sendJson(res, 201, { ok: true, licenseId, licenseCode, token, certificate, payload });
      }

      if (method === 'POST' && pathname === '/api/v1/license/activate') {
        const rl = checkRateLimit('license_verify', req, rateLimitConfig.licenseVerify);
        if (!rl.allowed) {
          res.setHeader('Retry-After', String(rl.retryAfterSecs));
          return sendJson(res, 429, { ok: false, error: '激活请求过于频繁，请稍后重试', retryAfterSecs: rl.retryAfterSecs });
        }
        const raw = await readBody(req);
        const body = raw ? JSON.parse(raw) : {};
        const rawInput = String(body.licenseCode || body.code || body.token || '').trim();
        const machineId = String(body.machineId || body.deviceId || '').trim().slice(0, 128);
        const deviceName = String(body.deviceName || '未命名设备').trim().slice(0, 80);
        const platform = String(body.platform || 'unknown').trim().slice(0, 40);
        const appVersion = String(body.appVersion || '').trim().slice(0, 32);
        if (!rawInput) return sendJson(res, 400, { ok: false, error: '请输入激活码或授权证书' });
        if (machineId.length < 4) return sendJson(res, 400, { ok: false, error: '缺少有效设备标识 machineId' });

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
          const expMs = parseFwptExpiryMs(d.expiresAt);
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

        let lic = findLicenseByInput(rawInput, normCode);
        if (!lic && rawInput.startsWith('CLEARDIFF1.')) {
          const chk = verifyLicenseToken(rawInput, publicKeyObj);
          if (chk.payload?.licenseId && ledger.licenses[chk.payload.licenseId]) {
            lic = ledger.licenses[chk.payload.licenseId];
          }
        }
        if (!lic) {
          return sendJson(res, 404, { ok: false, error: '激活码不存在，请核对是否输入正确' });
        }
        const revRec = ledger.revoked[lic.licenseId] || null;
        if (revRec || lic.status === 'revoked') {
          return sendJson(res, 403, { ok: false, error: revRec?.reason || '该激活码已被吊销' });
        }
        const now = Date.now();
        const exp = Number(lic.payload?.expiresAt || 0);
        if (exp > 0 && exp < now) {
          return sendJson(res, 403, { ok: false, error: '该授权已过期' });
        }
        if (!lic.devices || typeof lic.devices !== 'object' || Array.isArray(lic.devices)) {
          lic.devices = {};
        }
        const seats = Number(lic.payload?.seats ?? 1);
        const existing = lic.devices[machineId];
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
        lic.devices[machineId] = {
          machineId,
          deviceName,
          platform,
          appVersion,
          lastIp: getClientIp(req),
          activatedAt: existing?.activatedAt || now,
          lastSeenAt: now,
        };
        pruneEnterpriseDevices(lic);
        persist();
        const devicesList = Object.values(lic.devices);
        return sendJson(res, 200, {
          ok: true,
          licenseId: lic.licenseId,
          licenseCode: lic.licenseCode || '',
          token: lic.token,
          certificate: lic.certificate,
          payload: lic.payload,
          maxDevices: seats,
          activeDevices: devicesList.length,
          devices: devicesList,
        });
      }

      if (method === 'POST' && pathname === '/api/v1/license/deactivate') {
        const rl = checkRateLimit('license_deactivate', req, rateLimitConfig.licenseVerify);
        if (!rl.allowed) {
          res.setHeader('Retry-After', String(rl.retryAfterSecs));
          return sendJson(res, 429, { ok: false, error: '解绑请求过于频繁，请稍后重试', retryAfterSecs: rl.retryAfterSecs });
        }
        const raw = await readBody(req);
        const body = raw ? JSON.parse(raw) : {};
        const rawCode = String(body.licenseCode || body.code || '').trim();
        const rawLicenseId = String(body.licenseId || '').trim();
        const rawToken = String(body.token || '').trim();
        const rawInput = rawCode || rawLicenseId || rawToken;
        const machineId = String(body.machineId || body.deviceId || '').trim();
        if (!rawInput || !machineId) {
          return sendJson(res, 400, { ok: false, error: '缺少 licenseId/code 或 machineId' });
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

        const normCode = rawInput.toUpperCase().replace(/[^A-Z0-9-]/g, '');
        const lic = findLicenseByInput(rawInput, normCode);
        if (!lic) return sendJson(res, 404, { ok: false, error: '未找到对应授权记录' });
        if (lic.devices && typeof lic.devices === 'object' && lic.devices[machineId]) {
          delete lic.devices[machineId];
          persist();
        }
        return sendJson(res, 200, { ok: true, licenseId: lic.licenseId, activeDevices: Object.keys(lic.devices || {}).length });
      }

      if (method === 'POST' && pathname === '/api/v1/admin/licenses/update') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = raw ? JSON.parse(raw) : {};
        const licenseId = String(body.licenseId || '').trim();
        const lic = ledger.licenses[licenseId];
        if (!lic) return sendJson(res, 404, { ok: false, error: 'License not found' });
        const now = Date.now();
        let payloadChanged = false;
        if (body.seats !== undefined && body.seats !== null && String(body.seats) !== '') {
          lic.payload.seats = Math.max(0, Math.min(999, Math.trunc(Number(body.seats))));
          payloadChanged = true;
        }
        if (body.maxDevices !== undefined && body.maxDevices !== null && String(body.maxDevices) !== '') {
          lic.payload.seats = Math.max(0, Math.min(999, Math.trunc(Number(body.maxDevices))));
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
        if (body.extendDays && Number(body.extendDays) > 0) {
          const base = Number(lic.payload.expiresAt || 0) > now ? Number(lic.payload.expiresAt) : now;
          lic.payload.expiresAt = base + Number(body.extendDays) * MS_PER_DAY;
          payloadChanged = true;
        } else if (body.expiresAt !== undefined) {
          lic.payload.expiresAt = Math.max(0, Math.trunc(Number(body.expiresAt || 0)));
          payloadChanged = true;
        }
        if (body.salesChannel !== undefined) lic.salesChannel = String(body.salesChannel || '').trim().slice(0, 32);
        if (body.externalOrderNo !== undefined) lic.externalOrderNo = String(body.externalOrderNo || '').trim().slice(0, 80);
        if (body.paidAmountCents !== undefined) lic.paidAmountCents = Math.max(0, Math.trunc(Number(body.paidAmountCents || 0)));
        if (body.status === 'revoked') {
          lic.status = 'revoked';
          ledger.revoked[licenseId] = { revokedAt: now, reason: String(body.revokedReason || 'admin_revoked') };
        } else if (body.status === 'active') {
          lic.status = 'active';
          delete ledger.revoked[licenseId];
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
          status: ledger.revoked[licenseId] ? 'revoked' : lic.status,
          token: lic.token,
        });
      }

      if (method === 'POST' && pathname === '/api/v1/admin/licenses/unbind-device') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = raw ? JSON.parse(raw) : {};
        const licenseId = String(body.licenseId || '').trim();
        const machineId = String(body.machineId || '').trim();
        const lic = ledger.licenses[licenseId];
        if (!lic) return sendJson(res, 404, { ok: false, error: 'License not found' });
        if (!lic.devices || typeof lic.devices !== 'object') lic.devices = {};
        if (machineId) {
          delete lic.devices[machineId];
        } else {
          lic.devices = {};
        }
        persist();
        return sendJson(res, 200, { ok: true, licenseId, activeDevices: Object.keys(lic.devices).length });
      }

      if (method === 'POST' && pathname === '/api/v1/license/verify') {
        const rl = checkRateLimit('license_verify', req, rateLimitConfig.licenseVerify);
        if (!rl.allowed) {
          res.setHeader('Retry-After', String(rl.retryAfterSecs));
          return sendJson(res, 429, {
            ok: false,
            error: '核验请求过于频繁，请稍后重试 / Too many verification requests',
            retryAfterSecs: rl.retryAfterSecs,
          });
        }
        const raw = await readBody(req);
        const body = raw ? JSON.parse(raw) : {};
        const checkedAt = Date.now();
        const machineId = String(body.machineId || body.deviceId || '').trim().slice(0, 128);
        const rawSuiteCode = String(body.licenseCode || body.code || '').trim();

        // Direct FWPT Unified Suite Pass code verification when no token is provided
        if (!body.token && isFwptSuiteCode(rawSuiteCode)) {
          const suiteCheck = await callFwptInquiry(
            '/api/v1/inquiry/license/verify',
            {
              appKey: 'cleardiff',
              licenseCode: rawSuiteCode.toUpperCase(),
              ...(machineId.length >= 4 ? { deviceId: machineId } : {}),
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
            ...(machineId.length >= 4 ? { deviceBound: Boolean(d.deviceBound) } : {}),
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
              ...(machineId.length >= 4 ? { deviceId: machineId } : {}),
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
          const deviceOk = machineId.length >= 4 ? Boolean(d.deviceBound) : true;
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
            ...(machineId.length >= 4 ? { deviceBound: Boolean(d.deviceBound) } : {}),
            checkedAt,
            attestation,
            payload: check.payload,
          });
        }

        const revRec = ledger.revoked[check.payload.licenseId] || null;
        const revoked = Boolean(revRec);
        const licRec = ledger.licenses[check.payload.licenseId];
        if (check.valid && !revoked && licRec && machineId.length >= 4) {
          if (!licRec.devices || typeof licRec.devices !== 'object' || Array.isArray(licRec.devices)) {
            licRec.devices = {};
          }
          const seats = Number(licRec.payload?.seats ?? 1);
          const existing = licRec.devices[machineId];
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
            licRec.devices[machineId] = {
              machineId,
              deviceName: nextName,
              platform: nextPlatform,
              appVersion: nextAppVer,
              lastIp: nextIp,
              activatedAt: existing?.activatedAt || checkedAt,
              lastSeenAt: checkedAt,
            };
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
        const body = raw ? JSON.parse(raw) : {};
        const licenseId = String(body.licenseId || '').trim();
        if (!licenseId) return sendJson(res, 400, { ok: false, error: 'licenseId is required' });
        ledger.revoked[licenseId] = {
          revokedAt: Date.now(),
          reason: String(body.reason || 'revoked'),
        };
        if (ledger.licenses[licenseId]) {
          ledger.licenses[licenseId].status = 'revoked';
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
        const body = raw ? JSON.parse(raw) : {};
        const orderId = String(body.orderId || '').trim();
        const reason = String(body.reason || '14-day refund request').trim().slice(0, 200);
        const order = ledger.orders[orderId];
        if (!order) {
          return sendJson(res, 404, { ok: false, error: 'Order not found' });
        }
        if (order.status === 'refunded') {
          return sendJson(res, 200, {
            ok: true,
            orderId,
            status: 'refunded',
            refund: ledger.refunds[orderId] || null,
            alreadyRefunded: true,
          });
        }
        if (order.status !== 'paid') {
          return sendJson(res, 400, { ok: false, error: `Only paid orders can be refunded (current status: ${order.status})` });
        }
        let gatewayResult = {
          mode: 'manual',
          outRefundNo: `REF-${orderId}`,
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
        if (order.licenseId && ledger.licenses[order.licenseId]) {
          ledger.licenses[order.licenseId].status = 'revoked';
          ledger.revoked[order.licenseId] = {
            revokedAt: order.refundedAt,
            reason: `refund:${reason}`,
          };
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
        ledger.refunds[orderId] = refundRec;
        persist();
        return sendJson(res, 200, {
          ok: true,
          orderId,
          status: 'refunded',
          revokedLicenseId: order.licenseId || null,
          refund: refundRec,
        });
      }

      if (method === 'POST' && pathname === '/api/v1/admin/orders/update') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = raw ? JSON.parse(raw) : {};
        const orderId = String(body.orderId || '').trim();
        const order = ledger.orders[orderId];
        if (!order) {
          return sendJson(res, 404, { ok: false, error: '订单不存在 / Order not found' });
        }
        if (body.planName !== undefined) {
          const pn = String(body.planName || '').trim().slice(0, 80);
          if (pn) order.planName = pn;
        }
        if (body.quantity !== undefined && String(body.quantity).trim() !== '') {
          const qty = Math.max(1, Math.min(999, Math.trunc(Number(body.quantity))));
          if (Number.isFinite(qty)) order.quantity = qty;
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
        const body = raw ? JSON.parse(raw) : {};
        const orderId = String(body.orderId || '').trim();
        const force = body.force === true;
        const order = ledger.orders[orderId];
        if (!order) {
          return sendJson(res, 404, { ok: false, error: '订单不存在 / Order not found' });
        }
        if (order.status === 'paid' && order.licenseId && !force) {
          return sendJson(res, 409, { ok: false, error: '该订单已支付并关联证书，请先主动退款或勾选强制删除' });
        }
        delete ledger.orders[orderId];
        if (ledger.invoices && ledger.invoices[orderId] && ledger.invoices[orderId].status !== 'issued') {
          delete ledger.invoices[orderId];
        }
        persist();
        return sendJson(res, 200, { ok: true, deleted: true, orderId });
      }

      // Invoice Request Workflow (Customer with X-Order-Token or Admin)
      if (method === 'POST' && pathname === '/api/v1/invoices/request') {
        const rl = checkRateLimit('invoice_req', req, rateLimitConfig.invoiceRequest);
        if (!rl.allowed) {
          res.setHeader('Retry-After', String(rl.retryAfterSecs));
          return sendJson(res, 429, { ok: false, error: 'Too many invoice requests', retryAfterSecs: rl.retryAfterSecs });
        }
        const raw = await readBody(req);
        const body = raw ? JSON.parse(raw) : {};
        const orderId = String(body.orderId || '').trim();
        const order = ledger.orders[orderId];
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
        const existing = ledger.invoices[orderId];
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
        ledger.invoices[orderId] = invoiceRec;
        persist();
        return sendJson(res, 201, { ok: true, invoice: invoiceRec });
      }

      const invoiceGetMatch = pathname.match(/^\/api\/v1\/invoices\/([A-Za-z0-9_-]+)$/);
      if (method === 'GET' && invoiceGetMatch) {
        const rl = checkRateLimit('invoice_poll', req, rateLimitConfig.orderPoll);
        if (!rl.allowed) {
          res.setHeader('Retry-After', String(rl.retryAfterSecs));
          return sendJson(res, 429, { ok: false, error: 'Too many invoice queries', retryAfterSecs: rl.retryAfterSecs });
        }
        const orderId = invoiceGetMatch[1];
        const order = ledger.orders[orderId];
        if (!order) {
          return sendJson(res, 404, { ok: false, error: 'Order not found' });
        }
        const headerToken = String(req.headers['x-order-token'] || '').trim();
        if (!isAdminAuthorized(req) && !timingSafeStrEqual(headerToken, order.guestToken)) {
          return sendJson(res, 403, { ok: false, error: 'Unauthorized' });
        }
        return sendJson(res, 200, { ok: true, invoice: ledger.invoices[orderId] || null });
      }

      if (method === 'POST' && pathname === '/api/v1/admin/invoices/issue') {
        if (!isAdminAuthorized(req)) {
          return sendJson(res, 401, { ok: false, error: 'Admin authorization required' });
        }
        const raw = await readBody(req);
        const body = raw ? JSON.parse(raw) : {};
        const orderId = String(body.orderId || '').trim();
        const inv = ledger.invoices[orderId];
        if (!inv) {
          return sendJson(res, 404, { ok: false, error: 'Invoice request not found for order' });
        }
        const invoiceNo = String(body.invoiceNo || '').trim().slice(0, 80);
        if (!invoiceNo) {
          return sendJson(res, 400, { ok: false, error: 'invoiceNo is required' });
        }
        inv.status = 'issued';
        inv.invoiceNo = invoiceNo;
        inv.downloadUrl = body.downloadUrl ? String(body.downloadUrl).trim().slice(0, 512) : null;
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
            const eff = ledger.revoked[l.licenseId] ? 'revoked' : String(l.status || 'active').toLowerCase();
            return !statusFilter || eff === statusFilter;
          })
          .sort((a, b) => Number(b.createdAt || 0) - Number(a.createdAt || 0))
          .slice(0, 300)
          .map((l) => {
            const p = l.payload || {};
            const rev = ledger.revoked[l.licenseId] || null;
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
          activeLicenses: Object.values(ledger.licenses).filter((l) => l.status === 'active' && !ledger.revoked[l.licenseId]).length,
          revokedLicenses: Object.keys(ledger.revoked).length,
          pendingInvoices,
          totalInvoices: Object.keys(ledger.invoices).length,
        });
      }

      return sendJson(res, 404, { ok: false, error: 'Not found' });
    } catch (err) {
      const code = err?.statusCode || 500;
      return sendJson(res, code, { ok: false, error: err?.message || 'Internal error' });
    }
  });

  server.headersTimeout = 10_000;
  server.requestTimeout = 30_000;
  server.keepAliveTimeout = 15_000;
  server.on('close', () => {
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
    server.listen(port, host, () => {
      console.log(`[cleardiff-license-server v${SERVER_VERSION}] listening on http://${host}:${port} (pubkey=${publicKeyHex})`);
    });
  }
}
