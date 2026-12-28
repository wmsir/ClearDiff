/**
 * 明镜比对 ClearDiff — Provider-Agnostic Electronic Invoice (数电票) Adapter
 * Zero external dependencies (Node.js >= 20).
 *
 * Environment variables:
 *   CLEARDIFF_EINVOICE_API_URL      - External e-invoice provider issuance HTTPS endpoint
 *   CLEARDIFF_EINVOICE_API_KEY      - Provider API key / Bearer token
 *   CLEARDIFF_EINVOICE_HMAC_SECRET  - Shared HMAC-SHA256 secret for request & webhook signing
 *   CLEARDIFF_EINVOICE_TAX_ID       - Seller taxpayer identification number (销方税号)
 *   CLEARDIFF_EINVOICE_TIMEOUT_MS   - Optional HTTP timeout in ms (default 10000)
 *
 * When unconfigured, cleanly returns `{ mode: 'pending_manual', dispatched: false }` so the
 * license server preserves the existing manual invoicing workflow without failing.
 */

import crypto from 'node:crypto';
import dns from 'node:dns';
import net from 'node:net';

export const DEFAULT_EINVOICE_TIMEOUT_MS = 10_000;
export const MAX_EINVOICE_WEBHOOK_SKEW_SECS = 300;

function timingSafeHexEqual(a, b) {
  const sa = String(a || '').trim().toLowerCase();
  const sb = String(b || '').trim().toLowerCase();
  if (!sa || !sb) return false;
  const ha = crypto.createHash('sha256').update(sa, 'utf8').digest();
  const hb = crypto.createHash('sha256').update(sb, 'utf8').digest();
  return crypto.timingSafeEqual(ha, hb);
}

function isPrivateOrReservedIpv4(ip) {
  const parts = ip.split('.').map((p) => Number(p));
  if (parts.length !== 4 || parts.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) {
    return true;
  }
  const [a, b] = parts;
  if (a === 0) return true; // 0.0.0.0/8
  if (a === 10) return true; // 10.0.0.0/8
  if (a === 100 && b >= 64 && b <= 127) return true; // 100.64.0.0/10 CGNAT
  if (a === 127) return true; // 127.0.0.0/8 loopback
  if (a === 169 && b === 254) return true; // 169.254.0.0/16 link-local / cloud metadata
  if (a === 172 && b >= 16 && b <= 31) return true; // 172.16.0.0/12
  if (a === 192 && b === 168) return true; // 192.168.0.0/16
  if (a === 192 && b === 0 && (parts[2] === 0 || parts[2] === 2)) return true; // IETF / TEST-NET-1
  if (a === 198 && (b === 18 || b === 19)) return true; // benchmark
  if (a >= 224) return true; // multicast & reserved
  return false;
}

function isPrivateOrReservedIp(rawIp) {
  const ip = String(rawIp || '')
    .trim()
    .replace(/^\[|\]$/g, '')
    .toLowerCase();
  const v = net.isIP(ip);
  if (v === 4) {
    return isPrivateOrReservedIpv4(ip);
  }
  if (v === 6) {
    if (ip === '::' || ip === '::1') return true;
    if (ip.startsWith('::ffff:')) {
      const mapped = ip.slice(7);
      if (net.isIP(mapped) === 4) return isPrivateOrReservedIpv4(mapped);
    }
    if (ip.startsWith('fc') || ip.startsWith('fd')) return true; // ULA fc00::/7
    if (/^fe[89ab][0-9a-f]:/i.test(ip) || /^fe[89ab]/.test(ip.split(':')[0] || '')) return true; // link-local fe80::/10
    if (ip.startsWith('ff')) return true; // multicast
    return false;
  }
  return true;
}

function isBlockedHostname(hostname) {
  const h = String(hostname || '')
    .trim()
    .toLowerCase()
    .replace(/\.$/, '');
  if (!h) return true;
  if (
    h === 'localhost' ||
    h.endsWith('.localhost') ||
    h.endsWith('.local') ||
    h.endsWith('.internal') ||
    h === 'metadata' ||
    h === 'metadata.google.internal' ||
    h === 'instance-data'
  ) {
    return true;
  }
  return false;
}

/**
 * Validates an external e-invoice API URL or downloadable PDF/OFD URL against SSRF rules.
 */
export function validateEInvoiceEndpointUrl(rawUrl, options = {}) {
  const allowPrivateEndpoints = options.allowPrivateEndpoints === true;
  const allowHttp = options.allowHttp === true || allowPrivateEndpoints;
  const trimmed = String(rawUrl || '').trim();
  if (!trimmed || trimmed.length > 2048) {
    return { ok: false, error: 'E-invoice URL is empty or too long' };
  }
  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: 'Malformed e-invoice URL' };
  }
  if (parsed.protocol !== 'https:' && !(allowHttp && parsed.protocol === 'http:')) {
    return {
      ok: false,
      error: allowHttp
        ? 'E-invoice URL must use http:// or https://'
        : 'E-invoice API URL must use https://',
    };
  }
  if (parsed.username || parsed.password) {
    return { ok: false, error: 'E-invoice URL must not embed credentials' };
  }
  const host = parsed.hostname.replace(/^\[|\]$/g, '');
  if (!allowPrivateEndpoints) {
    if (isBlockedHostname(host)) {
      return { ok: false, error: `SSRF blocked host: ${host}` };
    }
    if (net.isIP(host) !== 0 && isPrivateOrReservedIp(host)) {
      return { ok: false, error: `SSRF blocked private/reserved IP: ${host}` };
    }
  }
  return { ok: true, url: parsed.toString(), hostname: host };
}

/**
 * Optional DNS-level SSRF check to prevent DNS rebinding onto loopback / RFC1918 / metadata IPs.
 */
export async function validateEInvoiceDns(hostname, options = {}) {
  if (options.allowPrivateEndpoints === true) {
    return { ok: true };
  }
  if (net.isIP(hostname) !== 0) {
    return isPrivateOrReservedIp(hostname)
      ? { ok: false, error: `SSRF blocked private/reserved IP: ${hostname}` }
      : { ok: true };
  }
  const lookupFn =
    typeof options.dnsLookup === 'function'
      ? options.dnsLookup
      : (h) => dns.promises.lookup(h, { all: true });
  let records;
  try {
    records = await lookupFn(hostname);
  } catch (err) {
    return { ok: false, error: `DNS lookup failed for ${hostname}: ${err?.message || err}` };
  }
  const list = Array.isArray(records) ? records : records ? [records] : [];
  if (list.length === 0) {
    return { ok: false, error: `No DNS records resolved for ${hostname}` };
  }
  for (const rec of list) {
    const addr = typeof rec === 'string' ? rec : rec?.address;
    if (!addr || isPrivateOrReservedIp(addr)) {
      return { ok: false, error: `SSRF blocked resolved private/reserved IP (${addr || 'unknown'})` };
    }
  }
  return { ok: true };
}

export function loadEInvoiceConfig(options = {}, env = process.env) {
  const apiUrl = String(options.apiUrl ?? env.CLEARDIFF_EINVOICE_API_URL ?? '').trim();
  const apiKey = String(options.apiKey ?? env.CLEARDIFF_EINVOICE_API_KEY ?? '').trim();
  const hmacSecret = String(options.hmacSecret ?? env.CLEARDIFF_EINVOICE_HMAC_SECRET ?? '').trim();
  const sellerTaxId = String(options.sellerTaxId ?? env.CLEARDIFF_EINVOICE_TAX_ID ?? '').trim();
  const rawTimeout = Number(options.timeoutMs ?? env.CLEARDIFF_EINVOICE_TIMEOUT_MS ?? DEFAULT_EINVOICE_TIMEOUT_MS);
  const timeoutMs =
    Number.isFinite(rawTimeout) && rawTimeout >= 500 && rawTimeout <= 60_000
      ? Math.trunc(rawTimeout)
      : DEFAULT_EINVOICE_TIMEOUT_MS;

  return {
    apiUrl,
    apiKey,
    hmacSecret,
    sellerTaxId,
    timeoutMs,
    allowPrivateEndpoints: options.allowPrivateEndpoints === true,
  };
}

export function isEInvoiceConfigured(config) {
  return Boolean(config && config.apiUrl && config.apiKey && config.hmacSecret && config.sellerTaxId);
}

export function signEInvoiceRequest(rawBody, hmacSecret, timestampSecs, nonce) {
  const canonical = `${timestampSecs}.${nonce}.${rawBody}`;
  return crypto.createHmac('sha256', String(hmacSecret)).update(canonical, 'utf8').digest('hex');
}

export function verifyEInvoiceWebhookSignature(
  headers,
  rawBody,
  config,
  nowSecs = Math.floor(Date.now() / 1000),
) {
  const secret = String(config?.hmacSecret || '').trim();
  if (!secret) {
    return { ok: false, error: 'E-invoice webhook secret is not configured' };
  }
  const sigHeader = String(
    headers['x-einvoice-signature'] || headers['x-cleardiff-signature'] || '',
  ).trim();
  if (!sigHeader) {
    return { ok: false, error: 'Missing X-EInvoice-Signature header' };
  }
  const tsHeader = String(
    headers['x-einvoice-timestamp'] || headers['x-cleardiff-timestamp'] || '',
  ).trim();
  const nonceHeader = String(headers['x-einvoice-nonce'] || '').trim();

  if (tsHeader) {
    const tsNum = Number(tsHeader);
    if (!Number.isFinite(tsNum) || Math.abs(nowSecs - tsNum) > MAX_EINVOICE_WEBHOOK_SKEW_SECS) {
      return { ok: false, error: 'E-invoice webhook timestamp expired or invalid' };
    }
    const candidate = nonceHeader ? `${tsHeader}.${nonceHeader}.${rawBody}` : `${tsHeader}.${rawBody}`;
    const expected = crypto.createHmac('sha256', secret).update(candidate, 'utf8').digest('hex');
    if (timingSafeHexEqual(sigHeader, expected)) {
      return { ok: true };
    }
    return { ok: false, error: 'Invalid e-invoice webhook HMAC signature' };
  }

  const expectedPlain = crypto.createHmac('sha256', secret).update(rawBody, 'utf8').digest('hex');
  if (timingSafeHexEqual(sigHeader, expectedPlain)) {
    return { ok: true };
  }
  return { ok: false, error: 'Invalid e-invoice webhook HMAC signature' };
}

function sanitizeOptionalExternalUrl(raw, allowPrivateEndpoints = false) {
  if (raw === undefined || raw === null || String(raw).trim() === '') return null;
  const chk = validateEInvoiceEndpointUrl(String(raw), {
    allowHttp: true,
    allowPrivateEndpoints,
  });
  return chk.ok ? chk.url : null;
}

/**
 * Dispatches an electronic VAT invoice (数电票) issuance request to the configured provider.
 * Falls back cleanly to `{ mode: 'pending_manual', dispatched: false }` when unconfigured.
 */
export async function dispatchEInvoiceIssuance(invoiceRec, order, config, options = {}) {
  if (!isEInvoiceConfigured(config)) {
    return {
      mode: 'pending_manual',
      dispatched: false,
      status: 'pending_manual',
      providerTaskId: null,
      invoiceNo: null,
      pdfUrl: null,
      ofdUrl: null,
      error: null,
    };
  }

  const allowPrivateEndpoints =
    options.allowPrivateEndpoints === true || config.allowPrivateEndpoints === true;
  const urlCheck = validateEInvoiceEndpointUrl(config.apiUrl, { allowPrivateEndpoints });
  if (!urlCheck.ok) {
    return {
      mode: 'pending_manual',
      dispatched: false,
      status: 'dispatch_failed',
      providerTaskId: null,
      invoiceNo: null,
      pdfUrl: null,
      ofdUrl: null,
      error: urlCheck.error,
    };
  }

  const fetchImpl = options.fetchImpl || fetch;
  const shouldCheckDns =
    options.resolveDns === true ||
    (options.resolveDns !== false && (typeof options.dnsLookup === 'function' || fetchImpl === fetch));
  if (shouldCheckDns) {
    const dnsCheck = await validateEInvoiceDns(urlCheck.hostname, {
      allowPrivateEndpoints,
      dnsLookup: options.dnsLookup,
    });
    if (!dnsCheck.ok) {
      return {
        mode: 'pending_manual',
        dispatched: false,
        status: 'dispatch_failed',
        providerTaskId: null,
        invoiceNo: null,
        pdfUrl: null,
        ofdUrl: null,
        error: dnsCheck.error,
      };
    }
  }

  const payload = {
    requestId: invoiceRec.invoiceRequestId,
    orderId: order.orderId,
    sellerTaxId: config.sellerTaxId,
    invoiceType: invoiceRec.invoiceType,
    buyerTitle: invoiceRec.title,
    buyerTaxId: invoiceRec.taxId || '',
    receiverEmail: invoiceRec.receiverEmail,
    amountFen: Number(order.amountFen || invoiceRec.amountFen || 0),
    amountYuan: (Number(order.amountFen || invoiceRec.amountFen || 0) / 100).toFixed(2),
    itemName: `明镜比对 ClearDiff 商业授权 (${order.planName || order.planId || 'Commercial'})`.slice(0, 120),
    quantity: Number(order.quantity || 1),
    remarks: String(invoiceRec.remarks || '').slice(0, 200),
  };
  const rawBody = JSON.stringify(payload);
  const timestampSecs = Math.floor(Date.now() / 1000);
  const nonce = crypto.randomBytes(12).toString('hex');
  const signature = signEInvoiceRequest(rawBody, config.hmacSecret, timestampSecs, nonce);

  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), config.timeoutMs || DEFAULT_EINVOICE_TIMEOUT_MS);
  try {
    const resp = await fetchImpl(urlCheck.url, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Accept: 'application/json',
        Authorization: `Bearer ${config.apiKey}`,
        'X-Api-Key': config.apiKey,
        'X-Seller-Tax-Id': config.sellerTaxId,
        'X-EInvoice-Timestamp': String(timestampSecs),
        'X-EInvoice-Nonce': nonce,
        'X-EInvoice-Signature': signature,
      },
      body: rawBody,
      signal: ctrl.signal,
    });
    const data = await resp.json().catch(() => ({}));
    if (!resp.ok) {
      return {
        mode: 'pending_manual',
        dispatched: false,
        status: 'dispatch_failed',
        providerTaskId: null,
        invoiceNo: null,
        pdfUrl: null,
        ofdUrl: null,
        error: `E-invoice provider HTTP ${resp.status}: ${data.error || data.message || 'request rejected'}`,
      };
    }

    const providerTaskId =
      String(data.providerTaskId || data.taskId || data.serialNo || '').trim().slice(0, 120) || null;
    const invoiceNo = String(data.invoiceNo || '').trim().slice(0, 80) || null;
    const pdfUrl = sanitizeOptionalExternalUrl(data.pdfUrl || data.downloadUrl, allowPrivateEndpoints);
    const ofdUrl = sanitizeOptionalExternalUrl(data.ofdUrl, allowPrivateEndpoints);
    const rawStatus = String(data.status || (invoiceNo ? 'issued' : 'submitted')).trim().toLowerCase();
    const issued = rawStatus === 'issued' && Boolean(invoiceNo);

    return {
      mode: 'external_api',
      dispatched: true,
      status: issued ? 'issued' : 'submitted',
      providerTaskId,
      invoiceNo,
      pdfUrl,
      ofdUrl,
      error: null,
    };
  } catch (err) {
    return {
      mode: 'pending_manual',
      dispatched: false,
      status: 'dispatch_failed',
      providerTaskId: null,
      invoiceNo: null,
      pdfUrl: null,
      ofdUrl: null,
      error: err?.name === 'AbortError'
        ? `E-invoice provider timed out after ${config.timeoutMs}ms`
        : String(err?.message || err),
    };
  } finally {
    clearTimeout(timer);
  }
}
