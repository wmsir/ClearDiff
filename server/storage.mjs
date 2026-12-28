/**
 * 明镜比对 ClearDiff — SQLite WAL & Atomic JSON Fallback Storage Engine
 * Zero external npm dependencies — uses Node.js >= 22 built-in `node:sqlite` (`DatabaseSync`)
 * with automatic graceful fallback to debounced atomic JSON persistence when `node:sqlite`
 * is unavailable or `CLEARDIFF_STORAGE_BACKEND=json` is configured.
 *
 * Normalized SQLite tables (WAL mode, synchronous=NORMAL, busy_timeout=5000):
 *   - meta
 *   - orders
 *   - licenses
 *   - devices
 *   - seat_leases
 *   - invoices
 *   - webhook_events
 *   - recovery_codes
 *   - revoked
 *   - refunds
 *
 * Zero-Data-Loss Migration:
 *   On first boot with an empty SQLite database, automatically detects legacy
 *   `<dataDir>/ledger.json` (or `<dataDir>/cleardiff_ledger.json`), imports all
 *   records transactionally, and archives the legacy file to `<file>.migrated.bak`.
 */

import crypto from 'node:crypto';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';

export const STORAGE_BACKENDS = Object.freeze(['sqlite', 'json']);
export const DEFAULT_SQLITE_FILENAME = 'cleardiff_licenses.db';
export const DEFAULT_JSON_FILENAME = 'cleardiff_ledger.json';
export const LEGACY_JSON_CANDIDATES = Object.freeze(['ledger.json', 'cleardiff_ledger.json']);

const require = createRequire(import.meta.url);

let cachedSqliteModule = undefined;

function loadNodeSqliteSync() {
  if (cachedSqliteModule !== undefined) {
    return cachedSqliteModule;
  }
  try {
    const mod = require('node:sqlite');
    if (mod && typeof mod.DatabaseSync === 'function') {
      cachedSqliteModule = mod;
      return cachedSqliteModule;
    }
  } catch {
    // Running on older Node.js without built-in node:sqlite
  }
  cachedSqliteModule = null;
  return null;
}

export function isSqliteAvailable() {
  return loadNodeSqliteSync() !== null;
}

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

function normalizeEmail(raw) {
  return String(raw || '').trim().toLowerCase();
}

function stripDevicesForLicenseRow(lic) {
  const copy = { ...lic };
  delete copy.devices;
  return copy;
}

function createEmptyLedgerShape() {
  return {
    orders: Object.create(null),
    licenses: Object.create(null),
    revoked: Object.create(null),
    invoices: Object.create(null),
    refunds: Object.create(null),
    seatLeases: Object.create(null),
    meta: { crlVersion: 1 },
  };
}

function sanitizeLoadedJsonLedger(loaded) {
  const base = createEmptyLedgerShape();
  if (!loaded || typeof loaded !== 'object' || Array.isArray(loaded)) {
    return base;
  }
  const rawSeatPools = toNullProto(loaded.seatLeases);
  const cleanSeatPools = Object.create(null);
  for (const [lid, pool] of Object.entries(rawSeatPools)) {
    if (pool && typeof pool === 'object' && !Array.isArray(pool)) {
      cleanSeatPools[lid] = toNullProto(pool);
    }
  }
  const rawLicenses = toNullProto(loaded.licenses);
  for (const lic of Object.values(rawLicenses)) {
    if (lic && typeof lic === 'object') {
      if (lic.devices && typeof lic.devices === 'object' && !Array.isArray(lic.devices)) {
        lic.devices = toNullProto(lic.devices);
      } else {
        lic.devices = Object.create(null);
      }
    }
  }
  const loadedCrlVer = Number(loaded.meta?.crlVersion);
  const meta = {
    ...(loaded.meta && typeof loaded.meta === 'object' && !Array.isArray(loaded.meta) ? loaded.meta : {}),
    crlVersion: Number.isSafeInteger(loadedCrlVer) && loadedCrlVer >= 1 ? loadedCrlVer : 1,
  };
  return {
    orders: toNullProto(loaded.orders),
    licenses: rawLicenses,
    revoked: toNullProto(loaded.revoked),
    invoices: toNullProto(loaded.invoices),
    refunds: toNullProto(loaded.refunds),
    seatLeases: cleanSeatPools,
    meta,
  };
}

function atomicWriteJsonSync(filePath, obj) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  const tmp = `${filePath}.${process.pid}.${Date.now()}.${crypto.randomBytes(4).toString('hex')}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify(obj), 'utf8');
  fs.renameSync(tmp, filePath);
}

async function atomicWriteJsonAsync(filePath, jsonStr) {
  await fs.promises.mkdir(path.dirname(filePath), { recursive: true });
  const tmp = `${filePath}.${process.pid}.${Date.now()}.${crypto.randomBytes(4).toString('hex')}.tmp`;
  await fs.promises.writeFile(tmp, jsonStr, 'utf8');
  await fs.promises.rename(tmp, filePath);
}

const SQLITE_SCHEMA_SQL = `
CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value_json TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS orders (
  order_id TEXT PRIMARY KEY,
  plan_id TEXT NOT NULL,
  status TEXT NOT NULL,
  pay_channel TEXT NOT NULL,
  currency TEXT NOT NULL DEFAULT 'CNY',
  amount_minor INTEGER NOT NULL,
  contact_email TEXT NOT NULL DEFAULT '',
  license_id TEXT,
  gateway_session_id TEXT,
  gateway_trade_no TEXT,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL DEFAULT 0,
  paid_at INTEGER NOT NULL DEFAULT 0,
  data_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_orders_status ON orders(status);
CREATE INDEX IF NOT EXISTS idx_orders_email ON orders(contact_email);
CREATE INDEX IF NOT EXISTS idx_orders_created_at ON orders(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_orders_gateway_session ON orders(gateway_session_id);
CREATE INDEX IF NOT EXISTS idx_orders_gateway_trade_no ON orders(gateway_trade_no);

CREATE TABLE IF NOT EXISTS licenses (
  license_id TEXT PRIMARY KEY,
  license_code TEXT,
  order_id TEXT,
  edition TEXT NOT NULL DEFAULT '',
  email TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'active',
  token TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL DEFAULT 0,
  data_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_licenses_code ON licenses(license_code);
CREATE INDEX IF NOT EXISTS idx_licenses_email ON licenses(email);
CREATE INDEX IF NOT EXISTS idx_licenses_status ON licenses(status);
CREATE INDEX IF NOT EXISTS idx_licenses_order_id ON licenses(order_id);

CREATE TABLE IF NOT EXISTS devices (
  license_id TEXT NOT NULL,
  machine_id TEXT NOT NULL,
  device_name TEXT NOT NULL DEFAULT '',
  platform TEXT NOT NULL DEFAULT '',
  app_version TEXT NOT NULL DEFAULT '',
  last_ip TEXT NOT NULL DEFAULT '',
  activated_at INTEGER NOT NULL DEFAULT 0,
  last_seen_at INTEGER NOT NULL DEFAULT 0,
  data_json TEXT NOT NULL,
  PRIMARY KEY (license_id, machine_id)
);
CREATE INDEX IF NOT EXISTS idx_devices_license ON devices(license_id);

CREATE TABLE IF NOT EXISTS seat_leases (
  license_id TEXT NOT NULL,
  device_id TEXT NOT NULL,
  lease_id TEXT NOT NULL,
  mode TEXT NOT NULL DEFAULT 'floating',
  issued_at INTEGER NOT NULL DEFAULT 0,
  last_heartbeat_at INTEGER NOT NULL DEFAULT 0,
  expires_at INTEGER NOT NULL DEFAULT 0,
  data_json TEXT NOT NULL,
  PRIMARY KEY (license_id, device_id)
);
CREATE INDEX IF NOT EXISTS idx_seat_leases_expires ON seat_leases(expires_at);
CREATE INDEX IF NOT EXISTS idx_seat_leases_license ON seat_leases(license_id);

CREATE TABLE IF NOT EXISTS invoices (
  order_id TEXT PRIMARY KEY,
  invoice_request_id TEXT,
  provider_task_id TEXT,
  status TEXT NOT NULL DEFAULT 'requested',
  requested_at INTEGER NOT NULL DEFAULT 0,
  issued_at INTEGER NOT NULL DEFAULT 0,
  data_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_invoices_status ON invoices(status);
CREATE INDEX IF NOT EXISTS idx_invoices_request_id ON invoices(invoice_request_id);
CREATE INDEX IF NOT EXISTS idx_invoices_provider_task ON invoices(provider_task_id);

CREATE TABLE IF NOT EXISTS webhook_events (
  event_key TEXT PRIMARY KEY,
  provider TEXT NOT NULL DEFAULT '',
  seen_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_webhook_events_expires ON webhook_events(expires_at);

CREATE TABLE IF NOT EXISTS recovery_codes (
  code_id TEXT PRIMARY KEY,
  email TEXT NOT NULL,
  code_hash TEXT NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0,
  max_attempts INTEGER NOT NULL DEFAULT 5,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  consumed_at INTEGER NOT NULL DEFAULT 0,
  ip_address TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_recovery_codes_email ON recovery_codes(email, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_recovery_codes_expires ON recovery_codes(expires_at);

CREATE TABLE IF NOT EXISTS revoked (
  license_id TEXT PRIMARY KEY,
  revoked_at INTEGER NOT NULL,
  reason TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS refunds (
  order_id TEXT PRIMARY KEY,
  license_id TEXT,
  refunded_at INTEGER NOT NULL,
  data_json TEXT NOT NULL
);
`;

function createSqliteBackend(dataDir, options = {}) {
  const sqliteMod = loadNodeSqliteSync();
  if (!sqliteMod) {
    throw new Error('node:sqlite is not available in this Node.js runtime');
  }

  fs.mkdirSync(dataDir, { recursive: true });
  const dbPath = path.join(dataDir, options.dbFileName || DEFAULT_SQLITE_FILENAME);
  const db = new sqliteMod.DatabaseSync(dbPath);
  let closed = false;
  let txDepth = 0;
  let migratedFrom = null;

  db.exec('PRAGMA journal_mode = WAL;');
  db.exec('PRAGMA synchronous = NORMAL;');
  db.exec('PRAGMA busy_timeout = 5000;');
  db.exec(SQLITE_SCHEMA_SQL);

  const jmRow = db.prepare('PRAGMA journal_mode').get();
  const journalMode = String(jmRow?.journal_mode || 'unknown').toLowerCase();
  const walMode = journalMode === 'wal';

  const stmts = {
    getMeta: db.prepare('SELECT value_json FROM meta WHERE key = ?'),
    allMeta: db.prepare('SELECT key, value_json FROM meta'),
    setMeta: db.prepare(
      'INSERT INTO meta (key, value_json, updated_at) VALUES (?, ?, ?) ' +
        'ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at',
    ),

    upsertOrder: db.prepare(
      'INSERT INTO orders (order_id, plan_id, status, pay_channel, currency, amount_minor, contact_email, ' +
        'license_id, gateway_session_id, gateway_trade_no, created_at, expires_at, paid_at, data_json) ' +
        'VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ' +
        'ON CONFLICT(order_id) DO UPDATE SET ' +
        'plan_id=excluded.plan_id, status=excluded.status, pay_channel=excluded.pay_channel, ' +
        'currency=excluded.currency, amount_minor=excluded.amount_minor, contact_email=excluded.contact_email, ' +
        'license_id=excluded.license_id, gateway_session_id=excluded.gateway_session_id, ' +
        'gateway_trade_no=excluded.gateway_trade_no, created_at=excluded.created_at, ' +
        'expires_at=excluded.expires_at, paid_at=excluded.paid_at, data_json=excluded.data_json',
    ),
    deleteOrder: db.prepare('DELETE FROM orders WHERE order_id = ?'),
    allOrders: db.prepare('SELECT order_id, data_json FROM orders'),
    findOrderBySession: db.prepare('SELECT data_json FROM orders WHERE gateway_session_id = ? LIMIT 1'),
    findOrderByTradeNo: db.prepare('SELECT data_json FROM orders WHERE gateway_trade_no = ? LIMIT 1'),

    upsertLicense: db.prepare(
      'INSERT INTO licenses (license_id, license_code, order_id, edition, email, status, token, created_at, expires_at, data_json) ' +
        'VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ' +
        'ON CONFLICT(license_id) DO UPDATE SET ' +
        'license_code=excluded.license_code, order_id=excluded.order_id, edition=excluded.edition, ' +
        'email=excluded.email, status=excluded.status, token=excluded.token, ' +
        'created_at=excluded.created_at, expires_at=excluded.expires_at, data_json=excluded.data_json',
    ),
    allLicenses: db.prepare('SELECT license_id, data_json FROM licenses'),
    findLicensesByEmail: db.prepare(
      'SELECT license_id, data_json FROM licenses WHERE email = ? ORDER BY created_at DESC',
    ),

    upsertDevice: db.prepare(
      'INSERT INTO devices (license_id, machine_id, device_name, platform, app_version, last_ip, activated_at, last_seen_at, data_json) ' +
        'VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ' +
        'ON CONFLICT(license_id, machine_id) DO UPDATE SET ' +
        'device_name=excluded.device_name, platform=excluded.platform, app_version=excluded.app_version, ' +
        'last_ip=excluded.last_ip, activated_at=excluded.activated_at, last_seen_at=excluded.last_seen_at, ' +
        'data_json=excluded.data_json',
    ),
    deleteDevice: db.prepare('DELETE FROM devices WHERE license_id = ? AND machine_id = ?'),
    clearDevices: db.prepare('DELETE FROM devices WHERE license_id = ?'),
    allDevices: db.prepare('SELECT license_id, machine_id, data_json FROM devices'),
    devicesByLicense: db.prepare('SELECT machine_id, data_json FROM devices WHERE license_id = ?'),

    upsertSeatLease: db.prepare(
      'INSERT INTO seat_leases (license_id, device_id, lease_id, mode, issued_at, last_heartbeat_at, expires_at, data_json) ' +
        'VALUES (?, ?, ?, ?, ?, ?, ?, ?) ' +
        'ON CONFLICT(license_id, device_id) DO UPDATE SET ' +
        'lease_id=excluded.lease_id, mode=excluded.mode, issued_at=excluded.issued_at, ' +
        'last_heartbeat_at=excluded.last_heartbeat_at, expires_at=excluded.expires_at, data_json=excluded.data_json',
    ),
    deleteSeatLease: db.prepare('DELETE FROM seat_leases WHERE license_id = ? AND device_id = ?'),
    deleteSeatPool: db.prepare('DELETE FROM seat_leases WHERE license_id = ?'),
    allSeatLeases: db.prepare('SELECT license_id, device_id, data_json FROM seat_leases'),

    upsertInvoice: db.prepare(
      'INSERT INTO invoices (order_id, invoice_request_id, provider_task_id, status, requested_at, issued_at, data_json) ' +
        'VALUES (?, ?, ?, ?, ?, ?, ?) ' +
        'ON CONFLICT(order_id) DO UPDATE SET ' +
        'invoice_request_id=excluded.invoice_request_id, provider_task_id=excluded.provider_task_id, ' +
        'status=excluded.status, requested_at=excluded.requested_at, issued_at=excluded.issued_at, data_json=excluded.data_json',
    ),
    deleteInvoice: db.prepare('DELETE FROM invoices WHERE order_id = ?'),
    allInvoices: db.prepare('SELECT order_id, data_json FROM invoices'),

    upsertRevoked: db.prepare(
      'INSERT INTO revoked (license_id, revoked_at, reason) VALUES (?, ?, ?) ' +
        'ON CONFLICT(license_id) DO UPDATE SET revoked_at=excluded.revoked_at, reason=excluded.reason',
    ),
    deleteRevoked: db.prepare('DELETE FROM revoked WHERE license_id = ?'),
    allRevoked: db.prepare('SELECT license_id, revoked_at, reason FROM revoked'),

    upsertRefund: db.prepare(
      'INSERT INTO refunds (order_id, license_id, refunded_at, data_json) VALUES (?, ?, ?, ?) ' +
        'ON CONFLICT(order_id) DO UPDATE SET license_id=excluded.license_id, refunded_at=excluded.refunded_at, data_json=excluded.data_json',
    ),
    allRefunds: db.prepare('SELECT order_id, data_json FROM refunds'),

    getWebhookEvent: db.prepare('SELECT event_key, seen_at, expires_at FROM webhook_events WHERE event_key = ?'),
    upsertWebhookEvent: db.prepare(
      'INSERT INTO webhook_events (event_key, provider, seen_at, expires_at) VALUES (?, ?, ?, ?) ' +
        'ON CONFLICT(event_key) DO UPDATE SET provider=excluded.provider, seen_at=excluded.seen_at, expires_at=excluded.expires_at',
    ),
    pruneWebhookEvents: db.prepare('DELETE FROM webhook_events WHERE expires_at <= ?'),

    insertRecoveryCode: db.prepare(
      'INSERT INTO recovery_codes (code_id, email, code_hash, attempts, max_attempts, created_at, expires_at, consumed_at, ip_address) ' +
        'VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)',
    ),
    invalidatePriorRecoveryCodes: db.prepare(
      'UPDATE recovery_codes SET consumed_at = ? WHERE email = ? AND consumed_at = 0',
    ),
    getLatestRecoveryCode: db.prepare(
      'SELECT code_id, email, code_hash, attempts, max_attempts, created_at, expires_at, consumed_at, ip_address ' +
        'FROM recovery_codes WHERE email = ? ORDER BY created_at DESC LIMIT 1',
    ),
    incrementRecoveryAttempts: db.prepare(
      'UPDATE recovery_codes SET attempts = attempts + 1 WHERE code_id = ?',
    ),
    consumeRecoveryCode: db.prepare(
      'UPDATE recovery_codes SET consumed_at = ? WHERE code_id = ?',
    ),
    pruneRecoveryCodes: db.prepare(
      'DELETE FROM recovery_codes WHERE expires_at <= ? OR (consumed_at > 0 AND consumed_at <= ?)',
    ),
  };

  function runTransaction(fn) {
    if (closed) return undefined;
    if (txDepth > 0) {
      txDepth += 1;
      try {
        return fn();
      } finally {
        txDepth -= 1;
      }
    }
    txDepth = 1;
    db.exec('BEGIN IMMEDIATE');
    try {
      const result = fn();
      db.exec('COMMIT');
      return result;
    } catch (err) {
      try {
        db.exec('ROLLBACK');
      } catch {
        // ignore rollback failure
      }
      throw err;
    } finally {
      txDepth = 0;
    }
  }

  function setMeta(key, value) {
    if (closed) return;
    stmts.setMeta.run(String(key), JSON.stringify(value), Date.now());
  }

  function getMeta(key) {
    if (closed) return undefined;
    const row = stmts.getMeta.get(String(key));
    if (!row) return undefined;
    try {
      return JSON.parse(row.value_json);
    } catch {
      return undefined;
    }
  }

  function upsertOrder(order) {
    if (closed || !order || !order.orderId) return;
    const amountMinor = Number(order.amountMinor ?? order.amountFen ?? 0);
    stmts.upsertOrder.run(
      String(order.orderId),
      String(order.planId || ''),
      String(order.status || 'pending'),
      String(order.payChannel || order.paymentMethod || ''),
      String(order.currency || 'CNY').toUpperCase(),
      Number.isFinite(amountMinor) ? Math.trunc(amountMinor) : 0,
      normalizeEmail(order.contactEmail),
      order.licenseId ? String(order.licenseId) : null,
      order.gatewaySessionId ? String(order.gatewaySessionId) : null,
      order.gatewayTradeNo ? String(order.gatewayTradeNo) : null,
      Math.trunc(Number(order.createdAt || 0)),
      Math.trunc(Number(order.expiresAt || 0)),
      Math.trunc(Number(order.paidAt || 0)),
      JSON.stringify(order),
    );
  }

  function deleteOrder(orderId) {
    if (closed || !orderId) return;
    stmts.deleteOrder.run(String(orderId));
  }

  function upsertLicense(lic) {
    if (closed || !lic || !lic.licenseId) return;
    const email = normalizeEmail(lic.payload?.email || lic.email);
    const edition = String(lic.payload?.edition || '');
    const expiresAt = Math.trunc(Number(lic.payload?.expiresAt || 0));
    const withoutDevices = stripDevicesForLicenseRow(lic);
    stmts.upsertLicense.run(
      String(lic.licenseId),
      lic.licenseCode ? String(lic.licenseCode).toUpperCase() : null,
      lic.orderId ? String(lic.orderId) : (lic.payload?.orderId ? String(lic.payload.orderId) : null),
      edition,
      email,
      String(lic.status || 'active'),
      String(lic.token || ''),
      Math.trunc(Number(lic.createdAt || lic.payload?.issuedAt || 0)),
      expiresAt,
      JSON.stringify(withoutDevices),
    );
  }

  function upsertDevice(licenseId, machineId, devRec) {
    if (closed || !licenseId || !machineId || !devRec) return;
    stmts.upsertDevice.run(
      String(licenseId),
      String(machineId),
      String(devRec.deviceName || ''),
      String(devRec.platform || ''),
      String(devRec.appVersion || ''),
      String(devRec.lastIp || ''),
      Math.trunc(Number(devRec.activatedAt || 0)),
      Math.trunc(Number(devRec.lastSeenAt || 0)),
      JSON.stringify(devRec),
    );
  }

  function deleteDevice(licenseId, machineId) {
    if (closed || !licenseId || !machineId) return;
    stmts.deleteDevice.run(String(licenseId), String(machineId));
  }

  function clearDevices(licenseId) {
    if (closed || !licenseId) return;
    stmts.clearDevices.run(String(licenseId));
  }

  function upsertLicenseWithDevices(lic) {
    if (closed || !lic || !lic.licenseId) return;
    runTransaction(() => {
      upsertLicense(lic);
      if (lic.devices && typeof lic.devices === 'object' && !Array.isArray(lic.devices)) {
        for (const [mid, dev] of Object.entries(lic.devices)) {
          if (!isUnsafeKey(mid) && dev && typeof dev === 'object') {
            upsertDevice(lic.licenseId, mid, dev);
          }
        }
      }
    });
  }

  function upsertRevocation(licenseId, revRec) {
    if (closed || !licenseId || !revRec) return;
    stmts.upsertRevoked.run(
      String(licenseId),
      Math.trunc(Number(revRec.revokedAt || Date.now())),
      String(revRec.reason || 'revoked'),
    );
  }

  function deleteRevocation(licenseId) {
    if (closed || !licenseId) return;
    stmts.deleteRevoked.run(String(licenseId));
  }

  function upsertSeatLease(licenseId, deviceId, leaseRec) {
    if (closed || !licenseId || !deviceId || !leaseRec) return;
    stmts.upsertSeatLease.run(
      String(licenseId),
      String(deviceId),
      String(leaseRec.leaseId || ''),
      leaseRec.mode === 'fixed' ? 'fixed' : 'floating',
      Math.trunc(Number(leaseRec.issuedAt || 0)),
      Math.trunc(Number(leaseRec.lastHeartbeatAt || 0)),
      Math.trunc(Number(leaseRec.expiresAt || 0)),
      JSON.stringify(leaseRec),
    );
  }

  function deleteSeatLease(licenseId, deviceId) {
    if (closed || !licenseId || !deviceId) return;
    stmts.deleteSeatLease.run(String(licenseId), String(deviceId));
  }

  function deleteSeatPool(licenseId) {
    if (closed || !licenseId) return;
    stmts.deleteSeatPool.run(String(licenseId));
  }

  function upsertInvoice(orderId, invRec) {
    if (closed || !orderId || !invRec) return;
    stmts.upsertInvoice.run(
      String(orderId),
      invRec.invoiceRequestId ? String(invRec.invoiceRequestId) : null,
      invRec.providerTaskId ? String(invRec.providerTaskId) : null,
      String(invRec.status || 'requested'),
      Math.trunc(Number(invRec.requestedAt || 0)),
      Math.trunc(Number(invRec.issuedAt || 0)),
      JSON.stringify(invRec),
    );
  }

  function deleteInvoice(orderId) {
    if (closed || !orderId) return;
    stmts.deleteInvoice.run(String(orderId));
  }

  function upsertRefund(orderId, refundRec) {
    if (closed || !orderId || !refundRec) return;
    stmts.upsertRefund.run(
      String(orderId),
      refundRec.licenseId ? String(refundRec.licenseId) : null,
      Math.trunc(Number(refundRec.refundedAt || Date.now())),
      JSON.stringify(refundRec),
    );
  }

  function markWebhookEventSeen(eventKey, provider, ttlMs, now = Date.now()) {
    if (closed || !eventKey) return false;
    const key = String(eventKey);
    const existing = stmts.getWebhookEvent.get(key);
    if (existing && Number(existing.expires_at) > now) {
      return true;
    }
    stmts.upsertWebhookEvent.run(key, String(provider || ''), now, now + Math.max(1000, Number(ttlMs || 86_400_000)));
    return false;
  }

  function pruneExpiredWebhookEvents(now = Date.now()) {
    if (closed) return 0;
    const res = stmts.pruneWebhookEvents.run(now);
    return Number(res?.changes || 0);
  }

  function createRecoveryCode(rec) {
    if (closed || !rec || !rec.codeId || !rec.email) return null;
    const emailNorm = normalizeEmail(rec.email);
    const now = Math.trunc(Number(rec.createdAt || Date.now()));
    runTransaction(() => {
      stmts.invalidatePriorRecoveryCodes.run(now, emailNorm);
      stmts.insertRecoveryCode.run(
        String(rec.codeId),
        emailNorm,
        String(rec.codeHash || ''),
        Math.trunc(Number(rec.attempts || 0)),
        Math.trunc(Number(rec.maxAttempts || 5)),
        now,
        Math.trunc(Number(rec.expiresAt || now + 600_000)),
        Math.trunc(Number(rec.consumedAt || 0)),
        String(rec.ipAddress || ''),
      );
    });
    return {
      codeId: String(rec.codeId),
      email: emailNorm,
      codeHash: String(rec.codeHash || ''),
      attempts: Math.trunc(Number(rec.attempts || 0)),
      maxAttempts: Math.trunc(Number(rec.maxAttempts || 5)),
      createdAt: now,
      expiresAt: Math.trunc(Number(rec.expiresAt || now + 600_000)),
      consumedAt: Math.trunc(Number(rec.consumedAt || 0)),
      ipAddress: String(rec.ipAddress || ''),
    };
  }

  function getLatestRecoveryCode(email) {
    if (closed || !email) return null;
    const row = stmts.getLatestRecoveryCode.get(normalizeEmail(email));
    if (!row) return null;
    return {
      codeId: row.code_id,
      email: row.email,
      codeHash: row.code_hash,
      attempts: Number(row.attempts || 0),
      maxAttempts: Number(row.max_attempts || 5),
      createdAt: Number(row.created_at || 0),
      expiresAt: Number(row.expires_at || 0),
      consumedAt: Number(row.consumed_at || 0),
      ipAddress: row.ip_address || '',
    };
  }

  function incrementRecoveryCodeAttempts(codeId) {
    if (closed || !codeId) return;
    stmts.incrementRecoveryAttempts.run(String(codeId));
  }

  function consumeRecoveryCode(codeId, now = Date.now()) {
    if (closed || !codeId) return;
    stmts.consumeRecoveryCode.run(Math.trunc(Number(now)), String(codeId));
  }

  function pruneExpiredRecoveryCodes(now = Date.now()) {
    if (closed) return 0;
    const retainConsumedCutoff = now - 24 * 60 * 60 * 1000;
    const res = stmts.pruneRecoveryCodes.run(now, retainConsumedCutoff);
    return Number(res?.changes || 0);
  }

  function findLicensesByEmail(email) {
    if (closed || !email) return [];
    const rows = stmts.findLicensesByEmail.all(normalizeEmail(email));
    const results = [];
    for (const row of rows) {
      try {
        const lic = JSON.parse(row.data_json);
        const devices = Object.create(null);
        for (const dRow of stmts.devicesByLicense.all(row.license_id)) {
          if (!isUnsafeKey(dRow.machine_id)) {
            devices[dRow.machine_id] = JSON.parse(dRow.data_json);
          }
        }
        lic.devices = devices;
        results.push(lic);
      } catch {
        // skip corrupted row
      }
    }
    return results;
  }

  function findOrderByGatewaySessionId(sessionId) {
    if (closed || !sessionId) return null;
    const row = stmts.findOrderBySession.get(String(sessionId));
    if (!row) return null;
    try {
      return JSON.parse(row.data_json);
    } catch {
      return null;
    }
  }

  function findOrderByGatewayTradeNo(tradeNo) {
    if (closed || !tradeNo) return null;
    const row = stmts.findOrderByTradeNo.get(String(tradeNo));
    if (!row) return null;
    try {
      return JSON.parse(row.data_json);
    } catch {
      return null;
    }
  }

  function isDatabaseEmpty() {
    if (getMeta('migrated_from_json')) return false;
    const tables = ['orders', 'licenses', 'invoices', 'revoked', 'refunds', 'seat_leases'];
    for (const tbl of tables) {
      const row = db.prepare(`SELECT COUNT(*) AS c FROM ${tbl}`).get();
      if (Number(row?.c || 0) > 0) return false;
    }
    return true;
  }

  function migrateLegacyJsonIfNeeded() {
    if (!isDatabaseEmpty()) return;
    const candidates = Array.isArray(options.legacyJsonNames)
      ? options.legacyJsonNames
      : LEGACY_JSON_CANDIDATES;
    for (const fileName of candidates) {
      const srcPath = path.join(dataDir, fileName);
      if (!fs.existsSync(srcPath)) continue;
      let parsed;
      try {
        parsed = JSON.parse(fs.readFileSync(srcPath, 'utf8'));
      } catch (err) {
        console.warn(
          `[cleardiff-storage] Skipping unreadable legacy JSON '${srcPath}':`,
          err?.message || err,
        );
        continue;
      }
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) continue;
      const clean = sanitizeLoadedJsonLedger(parsed);
      const counts = {
        orders: 0,
        licenses: 0,
        devices: 0,
        revoked: 0,
        invoices: 0,
        refunds: 0,
        seatLeases: 0,
      };
      runTransaction(() => {
        for (const [k, v] of Object.entries(clean.meta || {})) {
          if (!isUnsafeKey(k)) {
            setMeta(k, v);
          }
        }
        for (const [oid, order] of Object.entries(clean.orders)) {
          if (!isUnsafeKey(oid) && order && typeof order === 'object') {
            if (!order.orderId) order.orderId = oid;
            upsertOrder(order);
            counts.orders += 1;
          }
        }
        for (const [lid, lic] of Object.entries(clean.licenses)) {
          if (!isUnsafeKey(lid) && lic && typeof lic === 'object') {
            if (!lic.licenseId) lic.licenseId = lid;
            upsertLicense(lic);
            counts.licenses += 1;
            if (lic.devices && typeof lic.devices === 'object') {
              for (const [mid, dev] of Object.entries(lic.devices)) {
                if (!isUnsafeKey(mid) && dev && typeof dev === 'object') {
                  upsertDevice(lic.licenseId, mid, dev);
                  counts.devices += 1;
                }
              }
            }
          }
        }
        for (const [lid, rev] of Object.entries(clean.revoked)) {
          if (!isUnsafeKey(lid) && rev && typeof rev === 'object') {
            upsertRevocation(lid, rev);
            counts.revoked += 1;
          }
        }
        for (const [oid, inv] of Object.entries(clean.invoices)) {
          if (!isUnsafeKey(oid) && inv && typeof inv === 'object') {
            upsertInvoice(oid, inv);
            counts.invoices += 1;
          }
        }
        for (const [oid, ref] of Object.entries(clean.refunds)) {
          if (!isUnsafeKey(oid) && ref && typeof ref === 'object') {
            upsertRefund(oid, ref);
            counts.refunds += 1;
          }
        }
        for (const [lid, pool] of Object.entries(clean.seatLeases)) {
          if (!isUnsafeKey(lid) && pool && typeof pool === 'object') {
            for (const [did, lease] of Object.entries(pool)) {
              if (!isUnsafeKey(did) && lease && typeof lease === 'object') {
                upsertSeatLease(lid, did, lease);
                counts.seatLeases += 1;
              }
            }
          }
        }
        setMeta('migrated_from_json', {
          sourceFile: fileName,
          migratedAt: Date.now(),
          counts,
        });
      });

      const backupPath = `${srcPath}.migrated.bak`;
      try {
        if (fs.existsSync(backupPath)) {
          fs.renameSync(srcPath, `${srcPath}.${Date.now()}.migrated.bak`);
        } else {
          fs.renameSync(srcPath, backupPath);
        }
      } catch (err) {
        console.warn(
          `[cleardiff-storage] Imported '${srcPath}' into SQLite, but archiving failed:`,
          err?.message || err,
        );
      }
      migratedFrom = { sourceFile: fileName, backupPath, counts };
      break;
    }
  }

  migrateLegacyJsonIfNeeded();

  function loadLedgerSnapshot() {
    const ledger = createEmptyLedgerShape();
    for (const row of stmts.allMeta.all()) {
      if (!isUnsafeKey(row.key)) {
        try {
          ledger.meta[row.key] = JSON.parse(row.value_json);
        } catch {
          // ignore
        }
      }
    }
    const ver = Number(ledger.meta.crlVersion);
    ledger.meta.crlVersion = Number.isSafeInteger(ver) && ver >= 1 ? ver : 1;

    for (const row of stmts.allOrders.all()) {
      if (!isUnsafeKey(row.order_id)) {
        try {
          ledger.orders[row.order_id] = JSON.parse(row.data_json);
        } catch {
          // ignore
        }
      }
    }
    for (const row of stmts.allLicenses.all()) {
      if (!isUnsafeKey(row.license_id)) {
        try {
          const lic = JSON.parse(row.data_json);
          lic.devices = Object.create(null);
          ledger.licenses[row.license_id] = lic;
        } catch {
          // ignore
        }
      }
    }
    for (const row of stmts.allDevices.all()) {
      if (!isUnsafeKey(row.license_id) && !isUnsafeKey(row.machine_id)) {
        const lic = ledger.licenses[row.license_id];
        if (lic) {
          try {
            lic.devices[row.machine_id] = JSON.parse(row.data_json);
          } catch {
            // ignore
          }
        }
      }
    }
    for (const row of stmts.allRevoked.all()) {
      if (!isUnsafeKey(row.license_id)) {
        ledger.revoked[row.license_id] = {
          revokedAt: Number(row.revoked_at || 0),
          reason: String(row.reason || 'revoked'),
        };
      }
    }
    for (const row of stmts.allInvoices.all()) {
      if (!isUnsafeKey(row.order_id)) {
        try {
          ledger.invoices[row.order_id] = JSON.parse(row.data_json);
        } catch {
          // ignore
        }
      }
    }
    for (const row of stmts.allRefunds.all()) {
      if (!isUnsafeKey(row.order_id)) {
        try {
          ledger.refunds[row.order_id] = JSON.parse(row.data_json);
        } catch {
          // ignore
        }
      }
    }
    for (const row of stmts.allSeatLeases.all()) {
      if (!isUnsafeKey(row.license_id) && !isUnsafeKey(row.device_id)) {
        if (!ledger.seatLeases[row.license_id]) {
          ledger.seatLeases[row.license_id] = Object.create(null);
        }
        try {
          ledger.seatLeases[row.license_id][row.device_id] = JSON.parse(row.data_json);
        } catch {
          // ignore
        }
      }
    }
    return ledger;
  }

  function flushSync() {
    if (closed) return;
    try {
      db.exec('PRAGMA wal_checkpoint(PASSIVE);');
    } catch {
      // ignore checkpoint errors if busy
    }
  }

  async function flush() {
    flushSync();
  }

  function close() {
    if (closed) return;
    closed = true;
    try {
      db.exec('PRAGMA wal_checkpoint(TRUNCATE);');
    } catch {
      // ignore checkpoint error on shutdown
    }
    try {
      db.close();
    } catch {
      // ignore double close
    }
  }

  function getInfo() {
    return {
      backend: 'sqlite',
      dbPath,
      jsonPath: null,
      walMode,
      journalMode,
      migratedFrom,
    };
  }

  return {
    backend: 'sqlite',
    dbPath,
    walMode,
    loadLedgerSnapshot,
    runTransaction,
    upsertOrder,
    deleteOrder,
    upsertLicense,
    upsertLicenseWithDevices,
    upsertDevice,
    deleteDevice,
    clearDevices,
    upsertRevocation,
    deleteRevocation,
    upsertSeatLease,
    deleteSeatLease,
    deleteSeatPool,
    upsertInvoice,
    deleteInvoice,
    upsertRefund,
    setMeta,
    getMeta,
    markWebhookEventSeen,
    pruneExpiredWebhookEvents,
    createRecoveryCode,
    getLatestRecoveryCode,
    incrementRecoveryCodeAttempts,
    consumeRecoveryCode,
    pruneExpiredRecoveryCodes,
    findLicensesByEmail,
    findOrderByGatewaySessionId,
    findOrderByGatewayTradeNo,
    flush,
    flushSync,
    close,
    getInfo,
    /** Internal escape hatch for diagnostics/testing */
    _db: db,
  };
}

function createJsonFallbackBackend(dataDir, options = {}) {
  fs.mkdirSync(dataDir, { recursive: true });
  const jsonPath = path.join(dataDir, options.jsonFileName || DEFAULT_JSON_FILENAME);
  const legacyPath = path.join(dataDir, 'ledger.json');
  const readPath = fs.existsSync(jsonPath) ? jsonPath : fs.existsSync(legacyPath) ? legacyPath : jsonPath;

  let loaded = null;
  if (fs.existsSync(readPath)) {
    try {
      loaded = JSON.parse(fs.readFileSync(readPath, 'utf8'));
    } catch {
      loaded = null;
    }
  }
  const state = sanitizeLoadedJsonLedger(loaded);
  const webhookEvents = toNullProto(loaded?.webhookEvents);
  const recoveryCodes = Array.isArray(loaded?.recoveryCodes) ? loaded.recoveryCodes.slice(-500) : [];

  let dirty = false;
  let writing = false;
  let writePromise = null;
  let timer = null;
  let retryTimer = null;
  let closed = false;

  function buildFullSerializedObject() {
    return {
      ...state,
      webhookEvents,
      recoveryCodes,
    };
  }

  async function runAsyncPersistLoop() {
    if (writing || closed) return;
    writing = true;
    writePromise = (async () => {
      try {
        while (dirty && !closed) {
          dirty = false;
          const jsonStr = JSON.stringify(buildFullSerializedObject());
          await atomicWriteJsonAsync(jsonPath, jsonStr);
        }
      } catch (err) {
        if (!closed) {
          console.error('[cleardiff-storage] Async JSON persist failed, scheduling retry:', err?.message || err);
          dirty = true;
          if (!retryTimer) {
            retryTimer = setTimeout(() => {
              retryTimer = null;
              void runAsyncPersistLoop();
            }, 1_000);
            if (typeof retryTimer.unref === 'function') retryTimer.unref();
          }
        }
      } finally {
        writing = false;
      }
    })();
    await writePromise;
  }

  function schedulePersist() {
    if (closed) return;
    dirty = true;
    if (timer) return;
    timer = setTimeout(() => {
      timer = null;
      void runAsyncPersistLoop();
    }, 25);
    if (typeof timer.unref === 'function') timer.unref();
  }

  function flushSync() {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    if (retryTimer) {
      clearTimeout(retryTimer);
      retryTimer = null;
    }
    if (dirty) {
      dirty = false;
      try {
        atomicWriteJsonSync(jsonPath, buildFullSerializedObject());
      } catch (err) {
        console.error('[cleardiff-storage] Sync JSON flush failed:', err?.message || err);
      }
    }
  }

  async function flush() {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    if (writePromise) {
      await writePromise;
    }
    if (dirty && !closed) {
      await runAsyncPersistLoop();
    } else if (dirty) {
      flushSync();
    }
  }

  function close() {
    if (closed) return;
    closed = true;
    flushSync();
  }

  return {
    backend: 'json',
    dbPath: null,
    walMode: false,
    loadLedgerSnapshot: () => state,
    runTransaction: (fn) => {
      const res = fn();
      schedulePersist();
      return res;
    },
    upsertOrder: (order) => {
      if (order?.orderId && !isUnsafeKey(order.orderId)) {
        state.orders[order.orderId] = order;
        schedulePersist();
      }
    },
    deleteOrder: (orderId) => {
      if (orderId && !isUnsafeKey(orderId)) {
        delete state.orders[orderId];
        schedulePersist();
      }
    },
    upsertLicense: (lic) => {
      if (lic?.licenseId && !isUnsafeKey(lic.licenseId)) {
        state.licenses[lic.licenseId] = lic;
        schedulePersist();
      }
    },
    upsertLicenseWithDevices: (lic) => {
      if (lic?.licenseId && !isUnsafeKey(lic.licenseId)) {
        state.licenses[lic.licenseId] = lic;
        schedulePersist();
      }
    },
    upsertDevice: (licenseId, machineId, devRec) => {
      const lic = !isUnsafeKey(licenseId) ? state.licenses[licenseId] : null;
      if (lic && !isUnsafeKey(machineId)) {
        if (!lic.devices || typeof lic.devices !== 'object') lic.devices = Object.create(null);
        lic.devices[machineId] = devRec;
        schedulePersist();
      }
    },
    deleteDevice: (licenseId, machineId) => {
      const lic = !isUnsafeKey(licenseId) ? state.licenses[licenseId] : null;
      if (lic?.devices && !isUnsafeKey(machineId)) {
        delete lic.devices[machineId];
        schedulePersist();
      }
    },
    clearDevices: (licenseId) => {
      const lic = !isUnsafeKey(licenseId) ? state.licenses[licenseId] : null;
      if (lic) {
        lic.devices = Object.create(null);
        schedulePersist();
      }
    },
    upsertRevocation: (licenseId, revRec) => {
      if (licenseId && !isUnsafeKey(licenseId)) {
        state.revoked[licenseId] = revRec;
        schedulePersist();
      }
    },
    deleteRevocation: (licenseId) => {
      if (licenseId && !isUnsafeKey(licenseId)) {
        delete state.revoked[licenseId];
        schedulePersist();
      }
    },
    upsertSeatLease: (licenseId, deviceId, leaseRec) => {
      if (licenseId && deviceId && !isUnsafeKey(licenseId) && !isUnsafeKey(deviceId)) {
        if (!state.seatLeases[licenseId]) state.seatLeases[licenseId] = Object.create(null);
        state.seatLeases[licenseId][deviceId] = leaseRec;
        schedulePersist();
      }
    },
    deleteSeatLease: (licenseId, deviceId) => {
      if (licenseId && deviceId && !isUnsafeKey(licenseId) && !isUnsafeKey(deviceId)) {
        const pool = state.seatLeases[licenseId];
        if (pool) {
          delete pool[deviceId];
          if (Object.keys(pool).length === 0) delete state.seatLeases[licenseId];
          schedulePersist();
        }
      }
    },
    deleteSeatPool: (licenseId) => {
      if (licenseId && !isUnsafeKey(licenseId)) {
        delete state.seatLeases[licenseId];
        schedulePersist();
      }
    },
    upsertInvoice: (orderId, invRec) => {
      if (orderId && !isUnsafeKey(orderId)) {
        state.invoices[orderId] = invRec;
        schedulePersist();
      }
    },
    deleteInvoice: (orderId) => {
      if (orderId && !isUnsafeKey(orderId)) {
        delete state.invoices[orderId];
        schedulePersist();
      }
    },
    upsertRefund: (orderId, refundRec) => {
      if (orderId && !isUnsafeKey(orderId)) {
        state.refunds[orderId] = refundRec;
        schedulePersist();
      }
    },
    setMeta: (key, value) => {
      if (key && !isUnsafeKey(key)) {
        state.meta[key] = value;
        schedulePersist();
      }
    },
    getMeta: (key) => (key && !isUnsafeKey(key) ? state.meta[key] : undefined),
    markWebhookEventSeen: (eventKey, provider, ttlMs, now = Date.now()) => {
      if (!eventKey || isUnsafeKey(eventKey)) return false;
      const prev = webhookEvents[eventKey];
      if (prev && Number(prev.expiresAt || 0) > now) return true;
      webhookEvents[eventKey] = { provider: String(provider || ''), seenAt: now, expiresAt: now + Math.max(1000, Number(ttlMs || 86_400_000)) };
      schedulePersist();
      return false;
    },
    pruneExpiredWebhookEvents: (now = Date.now()) => {
      let removed = 0;
      for (const [k, v] of Object.entries(webhookEvents)) {
        if (!v || Number(v.expiresAt || 0) <= now) {
          delete webhookEvents[k];
          removed += 1;
        }
      }
      if (removed > 0) schedulePersist();
      return removed;
    },
    createRecoveryCode: (rec) => {
      const emailNorm = normalizeEmail(rec?.email);
      const now = Math.trunc(Number(rec?.createdAt || Date.now()));
      for (const prev of recoveryCodes) {
        if (prev.email === emailNorm && !prev.consumedAt) {
          prev.consumedAt = now;
        }
      }
      const entry = {
        codeId: String(rec.codeId),
        email: emailNorm,
        codeHash: String(rec.codeHash || ''),
        attempts: Math.trunc(Number(rec.attempts || 0)),
        maxAttempts: Math.trunc(Number(rec.maxAttempts || 5)),
        createdAt: now,
        expiresAt: Math.trunc(Number(rec.expiresAt || now + 600_000)),
        consumedAt: Math.trunc(Number(rec.consumedAt || 0)),
        ipAddress: String(rec.ipAddress || ''),
      };
      recoveryCodes.push(entry);
      if (recoveryCodes.length > 5000) recoveryCodes.splice(0, recoveryCodes.length - 5000);
      schedulePersist();
      return entry;
    },
    getLatestRecoveryCode: (email) => {
      const emailNorm = normalizeEmail(email);
      for (let i = recoveryCodes.length - 1; i >= 0; i -= 1) {
        if (recoveryCodes[i].email === emailNorm) return recoveryCodes[i];
      }
      return null;
    },
    incrementRecoveryCodeAttempts: (codeId) => {
      const found = recoveryCodes.find((r) => r.codeId === codeId);
      if (found) {
        found.attempts = Number(found.attempts || 0) + 1;
        schedulePersist();
      }
    },
    consumeRecoveryCode: (codeId, now = Date.now()) => {
      const found = recoveryCodes.find((r) => r.codeId === codeId);
      if (found) {
        found.consumedAt = Math.trunc(Number(now));
        schedulePersist();
      }
    },
    pruneExpiredRecoveryCodes: (now = Date.now()) => {
      const retainCutoff = now - 24 * 60 * 60 * 1000;
      let removed = 0;
      for (let i = recoveryCodes.length - 1; i >= 0; i -= 1) {
        const r = recoveryCodes[i];
        if (r.expiresAt <= now || (r.consumedAt > 0 && r.consumedAt <= retainCutoff)) {
          recoveryCodes.splice(i, 1);
          removed += 1;
        }
      }
      if (removed > 0) schedulePersist();
      return removed;
    },
    findLicensesByEmail: (email) => {
      const emailNorm = normalizeEmail(email);
      return Object.values(state.licenses)
        .filter((lic) => normalizeEmail(lic?.payload?.email || lic?.email) === emailNorm)
        .sort((a, b) => Number(b.createdAt || 0) - Number(a.createdAt || 0));
    },
    findOrderByGatewaySessionId: (sessionId) => {
      if (!sessionId) return null;
      return Object.values(state.orders).find((o) => o && o.gatewaySessionId === sessionId) || null;
    },
    findOrderByGatewayTradeNo: (tradeNo) => {
      if (!tradeNo) return null;
      return Object.values(state.orders).find((o) => o && o.gatewayTradeNo === tradeNo) || null;
    },
    flush,
    flushSync,
    close,
    getInfo: () => ({
      backend: 'json',
      dbPath: null,
      jsonPath,
      walMode: false,
      journalMode: 'json',
      migratedFrom: null,
    }),
  };
}

/**
 * Creates the ClearDiff license ledger storage engine.
 * Defaults to SQLite WAL (`node:sqlite` DatabaseSync) with automatic fallback to atomic JSON.
 */
export function createLedgerStorage(options = {}, env = process.env) {
  const dataDir = options.dataDir || env.CLEARDIFF_DATA_DIR || path.resolve(process.cwd(), 'data');
  const requestedRaw = String(
    options.backend ?? env.CLEARDIFF_STORAGE_BACKEND ?? 'sqlite',
  )
    .trim()
    .toLowerCase();
  const requested = requestedRaw === 'json' ? 'json' : 'sqlite';

  if (requested === 'sqlite' && options.forceJsonFallback !== true && isSqliteAvailable()) {
    try {
      return createSqliteBackend(dataDir, options);
    } catch (err) {
      console.warn(
        '[cleardiff-storage] SQLite WAL backend initialization failed, falling back to atomic JSON storage:',
        err?.message || err,
      );
    }
  }
  return createJsonFallbackBackend(dataDir, options);
}
