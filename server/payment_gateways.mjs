/**
 * Official Payment Gateways:
 *   - Domestic (CNY): WeChat Pay APIv3 (Native) & Alipay OpenAPI (RSA2 Precreate)
 *   - International (USD / EUR / CNY): Stripe Checkout, Paddle Billing v2, PayPal REST v2
 * Zero external npm dependencies — uses Node.js >= 20 built-in `node:crypto`, `node:net`, & `fetch`.
 */

import crypto from 'node:crypto';
import fs from 'node:fs';
import net from 'node:net';

export const DEFAULT_GATEWAY_TIMEOUT_MS = 10_000;
export const DEFAULT_WEBHOOK_TOLERANCE_SECS = 300;

function isPrivateOrReservedIpv4(ip) {
  const parts = ip.split('.').map((p) => Number(p));
  if (parts.length !== 4 || parts.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) {
    return true;
  }
  const [a, b] = parts;
  if (a === 0 || a === 10 || a === 127 || a >= 224) return true;
  if (a === 100 && b >= 64 && b <= 127) return true;
  if (a === 169 && b === 254) return true;
  if (a === 172 && b >= 16 && b <= 31) return true;
  if (a === 192 && b === 168) return true;
  if (a === 192 && b === 0 && (parts[2] === 0 || parts[2] === 2)) return true;
  if (a === 198 && (b === 18 || b === 19)) return true;
  return false;
}

function isPrivateOrReservedIp(rawIp) {
  const ip = String(rawIp || '').trim().replace(/^\[|\]$/g, '').toLowerCase();
  const v = net.isIP(ip);
  if (v === 4) return isPrivateOrReservedIpv4(ip);
  if (v === 6) {
    if (ip === '::' || ip === '::1') return true;
    if (ip.startsWith('::ffff:')) {
      const mapped = ip.slice(7);
      if (net.isIP(mapped) === 4) return isPrivateOrReservedIpv4(mapped);
    }
    if (ip.startsWith('fc') || ip.startsWith('fd') || ip.startsWith('ff')) return true;
    if (/^fe[89ab][0-9a-f]?/i.test(ip.split(':')[0] || '')) return true;
    return false;
  }
  return true;
}

function isBlockedGatewayHostname(hostname) {
  const h = String(hostname || '').trim().toLowerCase().replace(/\.$/, '');
  if (!h) return true;
  return (
    h === 'localhost' ||
    h.endsWith('.localhost') ||
    h.endsWith('.local') ||
    h.endsWith('.internal') ||
    h === 'metadata' ||
    h === 'metadata.google.internal' ||
    h === 'instance-data'
  );
}

/**
 * Validates outbound payment gateway API endpoints against SSRF rules.
 */
export function validateGatewayEndpointUrl(rawUrl, options = {}) {
  const allowPrivateEndpoints = options.allowPrivateEndpoints === true;
  const allowHttp = options.allowHttp === true || allowPrivateEndpoints;
  const trimmed = String(rawUrl || '').trim();
  if (!trimmed || trimmed.length > 2048) {
    return { ok: false, error: 'Payment gateway URL is empty or too long' };
  }
  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: 'Malformed payment gateway URL' };
  }
  if (parsed.protocol !== 'https:' && !(allowHttp && parsed.protocol === 'http:')) {
    return {
      ok: false,
      error: allowHttp
        ? 'Payment gateway URL must use http:// or https://'
        : 'Payment gateway URL must use https://',
    };
  }
  if (parsed.username || parsed.password) {
    return { ok: false, error: 'Payment gateway URL must not embed credentials' };
  }
  const host = parsed.hostname.replace(/^\[|\]$/g, '');
  if (!allowPrivateEndpoints) {
    if (isBlockedGatewayHostname(host)) {
      return { ok: false, error: `SSRF blocked payment gateway host: ${host}` };
    }
    if (net.isIP(host) !== 0 && isPrivateOrReservedIp(host)) {
      return { ok: false, error: `SSRF blocked private/reserved IP: ${host}` };
    }
  }
  return { ok: true, url: parsed.toString(), hostname: host };
}

function assertSafeGatewayUrl(rawUrl, allowPrivateEndpoints = false) {
  const chk = validateGatewayEndpointUrl(rawUrl, { allowPrivateEndpoints });
  if (!chk.ok) {
    throw new Error(chk.error);
  }
  return chk.url;
}

function timingSafeHexEqual(expectedHex, candidateHex) {
  const a = String(expectedHex || '').trim().toLowerCase();
  const b = String(candidateHex || '').trim().toLowerCase();
  if (!/^[0-9a-f]+$/.test(a) || !/^[0-9a-f]+$/.test(b) || a.length !== b.length || a.length % 2 !== 0) {
    return false;
  }
  const bufA = Buffer.from(a, 'hex');
  const bufB = Buffer.from(b, 'hex');
  if (bufA.length !== bufB.length) return false;
  return crypto.timingSafeEqual(bufA, bufB);
}

function parseStrictMinorFromDecimalStr(raw) {
  const s = String(raw ?? '').trim();
  if (!/^\d+(?:\.\d{1,2})?$/.test(s)) return null;
  const [whole, frac = ''] = s.split('.');
  if (whole.length > 10) return null;
  const minor = Number(whole) * 100 + Number(frac.padEnd(2, '0'));
  return Number.isSafeInteger(minor) ? minor : null;
}

function resolveOrderTemplateUrl(template, orderId) {
  return String(template || '').replace(/\{ORDER_ID\}/g, encodeURIComponent(String(orderId || '')));
}

function loadPemFromConfig(inlinePem, filePath) {
  if (inlinePem && String(inlinePem).trim()) {
    return String(inlinePem).replace(/\\n/g, '\n').trim();
  }
  if (filePath && fs.existsSync(filePath)) {
    return fs.readFileSync(filePath, 'utf8').trim();
  }
  return '';
}

function tryCreatePrivateKey(pem) {
  if (!pem) return null;
  try {
    return crypto.createPrivateKey(pem);
  } catch {
    return null;
  }
}

function tryCreatePublicKey(pem) {
  if (!pem) return null;
  try {
    return crypto.createPublicKey(pem);
  } catch {
    return null;
  }
}

async function fetchWithTimeout(fetchImpl, url, init, timeoutMs = 10_000) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    return await fetchImpl(url, { ...init, signal: ctrl.signal });
  } finally {
    clearTimeout(timer);
  }
}

export function loadGatewayConfig(options = {}, env = process.env) {
  const wechatPrivateKeyPem = loadPemFromConfig(
    options.wechat?.privateKeyPem ?? env.WECHAT_PRIVATE_KEY_PEM,
    options.wechat?.privateKeyFile ?? env.WECHAT_PRIVATE_KEY_FILE,
  );
  const wechatPlatformPublicKeyPem = loadPemFromConfig(
    options.wechat?.platformPublicKeyPem ?? env.WECHAT_PLATFORM_PUBLIC_KEY_PEM,
    options.wechat?.platformPublicKeyFile ?? env.WECHAT_PLATFORM_PUBLIC_KEY_FILE,
  );
  const wechat = {
    mchId: String(options.wechat?.mchId ?? env.WECHAT_MCH_ID ?? '').trim(),
    appId: String(options.wechat?.appId ?? env.WECHAT_APP_ID ?? '').trim(),
    serialNo: String(options.wechat?.serialNo ?? env.WECHAT_SERIAL_NO ?? '').trim(),
    apiV3Key: String(options.wechat?.apiV3Key ?? env.WECHAT_APIV3_KEY ?? '').trim(),
    notifyUrl: String(options.wechat?.notifyUrl ?? env.WECHAT_NOTIFY_URL ?? '').trim(),
    privateKeyPem: wechatPrivateKeyPem,
    platformPublicKeyPem: wechatPlatformPublicKeyPem,
    privateKeyObj: tryCreatePrivateKey(wechatPrivateKeyPem),
    platformPublicKeyObj: tryCreatePublicKey(wechatPlatformPublicKeyPem),
    apiBase: String(options.wechat?.apiBase ?? env.WECHAT_API_BASE ?? 'https://api.mch.weixin.qq.com').replace(
      /\/+$/,
      '',
    ),
  };

  const alipayPrivateKeyPem = loadPemFromConfig(
    options.alipay?.privateKeyPem ?? env.ALIPAY_PRIVATE_KEY_PEM,
    options.alipay?.privateKeyFile ?? env.ALIPAY_PRIVATE_KEY_FILE,
  );
  const alipayPublicKeyPem = loadPemFromConfig(
    options.alipay?.alipayPublicKeyPem ?? env.ALIPAY_PUBLIC_KEY_PEM,
    options.alipay?.alipayPublicKeyFile ?? env.ALIPAY_PUBLIC_KEY_FILE,
  );
  const alipay = {
    appId: String(options.alipay?.appId ?? env.ALIPAY_APP_ID ?? '').trim(),
    sellerId: String(options.alipay?.sellerId ?? env.ALIPAY_SELLER_ID ?? '').trim(),
    notifyUrl: String(options.alipay?.notifyUrl ?? env.ALIPAY_NOTIFY_URL ?? '').trim(),
    privateKeyPem: alipayPrivateKeyPem,
    alipayPublicKeyPem,
    privateKeyObj: tryCreatePrivateKey(alipayPrivateKeyPem),
    alipayPublicKeyObj: tryCreatePublicKey(alipayPublicKeyPem),
    gatewayUrl: String(
      options.alipay?.gatewayUrl ?? env.ALIPAY_GATEWAY_URL ?? 'https://openapi.alipay.com/gateway.do',
    ).trim(),
  };

  const stripe = {
    secretKey: String(
      options.stripe?.secretKey ?? env.STRIPE_SECRET_KEY ?? env.CLEARDIFF_STRIPE_SECRET_KEY ?? '',
    ).trim(),
    webhookSecret: String(
      options.stripe?.webhookSecret ?? env.STRIPE_WEBHOOK_SECRET ?? env.CLEARDIFF_STRIPE_WEBHOOK_SECRET ?? '',
    ).trim(),
    successUrl: String(
      options.stripe?.successUrl ??
        env.STRIPE_SUCCESS_URL ??
        env.CLEARDIFF_STRIPE_SUCCESS_URL ??
        'https://fwpt.cn/cleardiff.html?checkout=success&order={ORDER_ID}',
    ).trim(),
    cancelUrl: String(
      options.stripe?.cancelUrl ??
        env.STRIPE_CANCEL_URL ??
        env.CLEARDIFF_STRIPE_CANCEL_URL ??
        'https://fwpt.cn/cleardiff.html?checkout=cancel&order={ORDER_ID}',
    ).trim(),
    apiBase: String(
      options.stripe?.apiBase ?? env.STRIPE_API_BASE ?? 'https://api.stripe.com',
    )
      .trim()
      .replace(/\/+$/, ''),
    timeoutMs: Number(options.stripe?.timeoutMs ?? DEFAULT_GATEWAY_TIMEOUT_MS),
    allowPrivateEndpoints: options.stripe?.allowPrivateEndpoints === true,
  };

  const paddleEnv = String(options.paddle?.environment ?? env.PADDLE_ENV ?? 'live').trim().toLowerCase();
  let paddlePriceIds = {};
  if (options.paddle?.priceIds && typeof options.paddle.priceIds === 'object') {
    paddlePriceIds = { ...options.paddle.priceIds };
  } else if (env.PADDLE_PRICE_MAP_JSON) {
    try {
      const parsed = JSON.parse(String(env.PADDLE_PRICE_MAP_JSON));
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        paddlePriceIds = parsed;
      }
    } catch {
      // ignore invalid price map json
    }
  }
  const paddle = {
    apiKey: String(
      options.paddle?.apiKey ?? env.PADDLE_API_KEY ?? env.CLEARDIFF_PADDLE_API_KEY ?? '',
    ).trim(),
    webhookSecret: String(
      options.paddle?.webhookSecret ?? env.PADDLE_WEBHOOK_SECRET ?? env.CLEARDIFF_PADDLE_WEBHOOK_SECRET ?? '',
    ).trim(),
    environment: paddleEnv === 'sandbox' ? 'sandbox' : 'live',
    apiBase: String(
      options.paddle?.apiBase ??
        env.PADDLE_API_BASE ??
        (paddleEnv === 'sandbox' ? 'https://sandbox-api.paddle.com' : 'https://api.paddle.com'),
    )
      .trim()
      .replace(/\/+$/, ''),
    checkoutUrlBase: String(
      options.paddle?.checkoutUrlBase ?? env.PADDLE_CHECKOUT_URL ?? '',
    ).trim(),
    priceIds: paddlePriceIds,
    timeoutMs: Number(options.paddle?.timeoutMs ?? DEFAULT_GATEWAY_TIMEOUT_MS),
    allowPrivateEndpoints: options.paddle?.allowPrivateEndpoints === true,
  };

  const paypalEnv = String(options.paypal?.environment ?? env.PAYPAL_ENV ?? 'live').trim().toLowerCase();
  const paypal = {
    clientId: String(
      options.paypal?.clientId ?? env.PAYPAL_CLIENT_ID ?? env.CLEARDIFF_PAYPAL_CLIENT_ID ?? '',
    ).trim(),
    clientSecret: String(
      options.paypal?.clientSecret ?? env.PAYPAL_CLIENT_SECRET ?? env.CLEARDIFF_PAYPAL_CLIENT_SECRET ?? '',
    ).trim(),
    webhookId: String(
      options.paypal?.webhookId ?? env.PAYPAL_WEBHOOK_ID ?? env.CLEARDIFF_PAYPAL_WEBHOOK_ID ?? '',
    ).trim(),
    environment: paypalEnv === 'sandbox' ? 'sandbox' : 'live',
    apiBase: String(
      options.paypal?.apiBase ??
        env.PAYPAL_API_BASE ??
        (paypalEnv === 'sandbox' ? 'https://api-m.sandbox.paypal.com' : 'https://api-m.paypal.com'),
    )
      .trim()
      .replace(/\/+$/, ''),
    returnUrl: String(
      options.paypal?.returnUrl ??
        env.PAYPAL_RETURN_URL ??
        env.CLEARDIFF_PAYPAL_RETURN_URL ??
        'https://fwpt.cn/cleardiff.html?checkout=paypal_return&order={ORDER_ID}',
    ).trim(),
    cancelUrl: String(
      options.paypal?.cancelUrl ??
        env.PAYPAL_CANCEL_URL ??
        env.CLEARDIFF_PAYPAL_CANCEL_URL ??
        'https://fwpt.cn/cleardiff.html?checkout=cancel&order={ORDER_ID}',
    ).trim(),
    timeoutMs: Number(options.paypal?.timeoutMs ?? DEFAULT_GATEWAY_TIMEOUT_MS),
    allowPrivateEndpoints: options.paypal?.allowPrivateEndpoints === true,
  };

  return { wechat, alipay, stripe, paddle, paypal };
}

export function isWechatConfigured(wc) {
  return Boolean(
    wc &&
      wc.mchId &&
      wc.appId &&
      wc.serialNo &&
      wc.apiV3Key &&
      Buffer.byteLength(wc.apiV3Key, 'utf8') === 32 &&
      wc.notifyUrl &&
      wc.privateKeyObj &&
      wc.platformPublicKeyObj,
  );
}

export function isAlipayConfigured(ali) {
  return Boolean(ali && ali.appId && ali.notifyUrl && ali.privateKeyObj && ali.alipayPublicKeyObj);
}

export function isStripeConfigured(st) {
  return Boolean(st && st.secretKey && st.webhookSecret);
}

export function isPaddleConfigured(pd) {
  return Boolean(pd && pd.apiKey && pd.webhookSecret);
}

export function isPayPalConfigured(pp) {
  return Boolean(pp && pp.clientId && pp.clientSecret);
}

// ---------------------------------------------------------------------------
// WeChat Pay APIv3 Native
// ---------------------------------------------------------------------------

export function buildWechatV3AuthorizationHeader(
  method,
  canonicalPath,
  bodyStr,
  wc,
  timestampSecs = Math.floor(Date.now() / 1000),
  nonceStr = crypto.randomBytes(16).toString('hex'),
) {
  const message = `${method.toUpperCase()}\n${canonicalPath}\n${timestampSecs}\n${nonceStr}\n${bodyStr}\n`;
  const signer = crypto.createSign('RSA-SHA256');
  signer.update(message, 'utf8');
  signer.end();
  const keyObj = wc.privateKeyObj || crypto.createPrivateKey(wc.privateKeyPem);
  const signature = signer.sign(keyObj, 'base64');
  return (
    `WECHATPAY2-SHA256-RSA2048 ` +
    `mchid="${wc.mchId}",nonce_str="${nonceStr}",timestamp="${timestampSecs}",serial_no="${wc.serialNo}",signature="${signature}"`
  );
}

export async function createWechatNativeOrder(order, wc, fetchImpl = fetch) {
  const canonicalPath = '/v3/pay/transactions/native';
  const payload = {
    appid: wc.appId,
    mchid: wc.mchId,
    description: `明镜比对 ClearDiff · ${order.planName}`.slice(0, 127),
    out_trade_no: order.orderId,
    notify_url: wc.notifyUrl,
    amount: {
      total: order.amountFen,
      currency: 'CNY',
    },
  };
  const bodyStr = JSON.stringify(payload);
  const authHeader = buildWechatV3AuthorizationHeader('POST', canonicalPath, bodyStr, wc);
  const resp = await fetchWithTimeout(fetchImpl, `${wc.apiBase}${canonicalPath}`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Accept: 'application/json',
      Authorization: authHeader,
      'User-Agent': 'ClearDiff-LicenseServer/1.6',
    },
    body: bodyStr,
  });
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok || !data.code_url) {
    throw new Error(`WeChat Pay APIv3 order creation failed (${resp.status}): ${data.message || JSON.stringify(data)}`);
  }
  return { codeUrl: String(data.code_url), raw: data };
}

export function verifyWechatWebhookSignature(headers, rawBody, wc, nowSecs = Math.floor(Date.now() / 1000)) {
  const ts = String(headers['wechatpay-timestamp'] || '').trim();
  const nonce = String(headers['wechatpay-nonce'] || '').trim();
  const sig = String(headers['wechatpay-signature'] || '').trim();
  if (!ts || !nonce || !sig) {
    return { ok: false, error: 'Missing WeChat Pay signature headers' };
  }
  const tsNum = Number(ts);
  if (!Number.isFinite(tsNum) || Math.abs(nowSecs - tsNum) > 300) {
    return { ok: false, error: 'WeChat Pay webhook timestamp expired' };
  }
  const message = `${ts}\n${nonce}\n${rawBody}\n`;
  try {
    const verifier = crypto.createVerify('RSA-SHA256');
    verifier.update(message, 'utf8');
    verifier.end();
    const keyObj = wc.platformPublicKeyObj || crypto.createPublicKey(wc.platformPublicKeyPem);
    const valid = verifier.verify(keyObj, sig, 'base64');
    return valid ? { ok: true } : { ok: false, error: 'Invalid WeChat Pay RSA-SHA256 signature' };
  } catch (err) {
    return { ok: false, error: `WeChat Pay signature verification error: ${err.message}` };
  }
}

export function decryptWechatV3Resource(resource, apiV3Key) {
  if (!resource || !resource.ciphertext || !resource.nonce) {
    throw new Error('Malformed WeChat Pay encrypted resource');
  }
  const keyBuf = Buffer.from(String(apiV3Key), 'utf8');
  if (keyBuf.length !== 32) {
    throw new Error('WECHAT_APIV3_KEY must be exactly 32 UTF-8 bytes');
  }
  const ctAndTag = Buffer.from(String(resource.ciphertext), 'base64');
  if (ctAndTag.length < 17) {
    throw new Error('Ciphertext too short');
  }
  const ciphertext = ctAndTag.subarray(0, ctAndTag.length - 16);
  const authTag = ctAndTag.subarray(ctAndTag.length - 16);
  const decipher = crypto.createDecipheriv('aes-256-gcm', keyBuf, Buffer.from(String(resource.nonce), 'utf8'));
  if (resource.associated_data) {
    decipher.setAAD(Buffer.from(String(resource.associated_data), 'utf8'));
  }
  decipher.setAuthTag(authTag);
  const plain = Buffer.concat([decipher.update(ciphertext), decipher.final()]).toString('utf8');
  return JSON.parse(plain);
}

// ---------------------------------------------------------------------------
// Alipay OpenAPI RSA2 (alipay.trade.precreate)
// ---------------------------------------------------------------------------

function formatAlipayTimestamp(date = new Date()) {
  // Alipay expects CST (UTC+8) "YYYY-MM-DD HH:mm:ss"
  const cst = new Date(date.getTime() + 8 * 60 * 60 * 1000);
  const pad = (n) => String(n).padStart(2, '0');
  return `${cst.getUTCFullYear()}-${pad(cst.getUTCMonth() + 1)}-${pad(cst.getUTCDate())} ${pad(
    cst.getUTCHours(),
  )}:${pad(cst.getUTCMinutes())}:${pad(cst.getUTCSeconds())}`;
}

export function buildAlipaySignString(params, skipSignType = false) {
  return Object.keys(params)
    .filter((k) => {
      if (k === 'sign') return false;
      if (skipSignType && k === 'sign_type') return false;
      const v = params[k];
      return v !== undefined && v !== null && String(v) !== '';
    })
    .sort()
    .map((k) => `${k}=${params[k]}`)
    .join('&');
}

export function signAlipayRsa2(params, privateKeyPemOrObj) {
  const signContent = buildAlipaySignString(params, false);
  const signer = crypto.createSign('RSA-SHA256');
  signer.update(signContent, 'utf8');
  signer.end();
  const keyObj =
    typeof privateKeyPemOrObj === 'string'
      ? crypto.createPrivateKey(privateKeyPemOrObj)
      : privateKeyPemOrObj;
  return signer.sign(keyObj, 'base64');
}

export function verifyAlipayRsa2Notify(paramsObj, alipayPublicKeyPemOrObj) {
  const sig = String(paramsObj.sign || '').trim();
  if (!sig) return { ok: false, error: 'Missing Alipay sign parameter' };
  const signContent = buildAlipaySignString(paramsObj, true);
  try {
    const verifier = crypto.createVerify('RSA-SHA256');
    verifier.update(signContent, 'utf8');
    verifier.end();
    const keyObj =
      typeof alipayPublicKeyPemOrObj === 'string'
        ? crypto.createPublicKey(alipayPublicKeyPemOrObj)
        : alipayPublicKeyPemOrObj;
    const valid = verifier.verify(keyObj, sig, 'base64');
    return valid ? { ok: true } : { ok: false, error: 'Invalid Alipay RSA2 signature' };
  } catch (err) {
    return { ok: false, error: `Alipay RSA2 verify error: ${err.message}` };
  }
}

export async function createAlipayPrecreateOrder(order, ali, fetchImpl = fetch) {
  const bizContent = JSON.stringify({
    out_trade_no: order.orderId,
    total_amount: (order.amountFen / 100).toFixed(2),
    subject: `明镜比对 ClearDiff · ${order.planName}`.slice(0, 128),
  });
  const params = {
    app_id: ali.appId,
    method: 'alipay.trade.precreate',
    format: 'JSON',
    charset: 'utf-8',
    sign_type: 'RSA2',
    timestamp: formatAlipayTimestamp(),
    version: '1.0',
    notify_url: ali.notifyUrl,
    biz_content: bizContent,
  };
  params.sign = signAlipayRsa2(params, ali.privateKeyObj || ali.privateKeyPem);
  const body = new URLSearchParams(params).toString();
  const resp = await fetchWithTimeout(fetchImpl, ali.gatewayUrl, {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded;charset=utf-8' },
    body,
  });
  const data = await resp.json().catch(() => ({}));
  const res = data.alipay_trade_precreate_response || {};
  if (!resp.ok || res.code !== '10000' || !res.qr_code) {
    throw new Error(
      `Alipay precreate failed (${resp.status}): ${res.sub_msg || res.msg || JSON.stringify(data)}`,
    );
  }
  return { qrCode: String(res.qr_code), raw: res };
}

// ---------------------------------------------------------------------------
// Active Gateway Refunds (WeChat APIv3 Domestic Refund & Alipay Trade Refund)
// ---------------------------------------------------------------------------

export async function createWechatRefund(order, reason, wc, fetchImpl = fetch) {
  const canonicalPath = '/v3/refund/domestic/refunds';
  const outRefundNo = String(order.outRefundNo || `REF-${order.orderId}`).slice(0, 64);
  const payload = {
    out_trade_no: order.orderId,
    out_refund_no: outRefundNo,
    reason: String(reason || 'Customer 14-day refund request').slice(0, 80),
    notify_url: wc.notifyUrl,
    amount: {
      refund: order.amountFen,
      total: order.amountFen,
      currency: 'CNY',
    },
  };
  const bodyStr = JSON.stringify(payload);
  const authHeader = buildWechatV3AuthorizationHeader('POST', canonicalPath, bodyStr, wc);
  const resp = await fetchWithTimeout(fetchImpl, `${wc.apiBase}${canonicalPath}`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Accept: 'application/json',
      Authorization: authHeader,
      'User-Agent': 'ClearDiff-LicenseServer/1.6',
    },
    body: bodyStr,
  });
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok || !data.refund_id) {
    throw new Error(`WeChat Pay APIv3 refund failed (${resp.status}): ${data.message || JSON.stringify(data)}`);
  }
  return {
    outRefundNo,
    gatewayRefundId: String(data.refund_id),
    status: String(data.status || 'PROCESSING'),
    raw: data,
  };
}

export async function createAlipayRefund(order, reason, ali, fetchImpl = fetch) {
  const outRequestNo = String(order.outRefundNo || `REF-${order.orderId}`).slice(0, 64);
  const bizContent = JSON.stringify({
    out_trade_no: order.orderId,
    refund_amount: (order.amountFen / 100).toFixed(2),
    refund_reason: String(reason || 'Customer 14-day refund request').slice(0, 256),
    out_request_no: outRequestNo,
  });
  const params = {
    app_id: ali.appId,
    method: 'alipay.trade.refund',
    format: 'JSON',
    charset: 'utf-8',
    sign_type: 'RSA2',
    timestamp: formatAlipayTimestamp(),
    version: '1.0',
    biz_content: bizContent,
  };
  params.sign = signAlipayRsa2(params, ali.privateKeyObj || ali.privateKeyPem);
  const body = new URLSearchParams(params).toString();
  const resp = await fetchWithTimeout(fetchImpl, ali.gatewayUrl, {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded;charset=utf-8' },
    body,
  });
  const data = await resp.json().catch(() => ({}));
  const res = data.alipay_trade_refund_response || {};
  if (!resp.ok || res.code !== '10000') {
    throw new Error(
      `Alipay refund failed (${resp.status}): ${res.sub_msg || res.msg || JSON.stringify(data)}`,
    );
  }
  return {
    outRefundNo: outRequestNo,
    gatewayRefundId: String(res.trade_no || outRequestNo),
    status: res.fund_change === 'Y' ? 'SUCCESS' : 'PROCESSING',
    raw: res,
  };
}

// ---------------------------------------------------------------------------
// Stripe Checkout Sessions, Webhook HMAC-SHA256 Verification & Refunds
// ---------------------------------------------------------------------------

export async function createStripeCheckoutSession(order, st, fetchImpl = fetch) {
  if (!st || !st.secretKey) {
    throw new Error('Stripe secretKey is not configured');
  }
  const endpoint = assertSafeGatewayUrl(
    `${st.apiBase || 'https://api.stripe.com'}/v1/checkout/sessions`,
    st.allowPrivateEndpoints === true,
  );
  const currency = String(order.currency || 'USD').trim().toUpperCase();
  const quantity = Math.max(1, Math.trunc(Number(order.quantity || 1)));
  const totalMinor = Math.trunc(Number(order.amountMinor ?? order.amountFen ?? 0));
  if (!Number.isSafeInteger(totalMinor) || totalMinor <= 0) {
    throw new Error('Invalid order amountMinor for Stripe Checkout');
  }
  const unitAmount =
    totalMinor % quantity === 0 ? Math.trunc(totalMinor / quantity) : totalMinor;
  const lineQty = totalMinor % quantity === 0 ? quantity : 1;

  const params = new URLSearchParams();
  params.set('mode', 'payment');
  params.set('client_reference_id', String(order.orderId));
  params.set('success_url', resolveOrderTemplateUrl(st.successUrl, order.orderId));
  params.set('cancel_url', resolveOrderTemplateUrl(st.cancelUrl, order.orderId));
  if (order.contactEmail && String(order.contactEmail).includes('@')) {
    params.set('customer_email', String(order.contactEmail).trim());
  }
  params.set('line_items[0][price_data][currency]', currency.toLowerCase());
  params.set('line_items[0][price_data][unit_amount]', String(unitAmount));
  params.set(
    'line_items[0][price_data][product_data][name]',
    `ClearDiff · ${order.planName || order.planId}`.slice(0, 120),
  );
  params.set('line_items[0][quantity]', String(lineQty));
  params.set('metadata[order_id]', String(order.orderId));
  params.set('metadata[plan_id]', String(order.planId || ''));
  params.set('metadata[currency]', currency);
  params.set('metadata[amount_minor]', String(totalMinor));
  params.set('payment_intent_data[metadata][order_id]', String(order.orderId));

  const resp = await fetchWithTimeout(
    fetchImpl,
    endpoint,
    {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${st.secretKey}`,
        'Content-Type': 'application/x-www-form-urlencoded',
        Accept: 'application/json',
        'Idempotency-Key': `cd-stripe-co-${order.orderId}`,
        'User-Agent': 'ClearDiff-LicenseServer/1.8',
      },
      body: params.toString(),
    },
    st.timeoutMs || DEFAULT_GATEWAY_TIMEOUT_MS,
  );
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok || !data.id || !data.url) {
    const errMsg = data?.error?.message || JSON.stringify(data);
    throw new Error(`Stripe Checkout session creation failed (${resp.status}): ${errMsg}`);
  }
  return {
    sessionId: String(data.id),
    checkoutUrl: String(data.url),
    paymentIntentId: data.payment_intent ? String(data.payment_intent) : null,
    raw: data,
  };
}

/**
 * Verifies a Stripe webhook `Stripe-Signature` header (`t=...,v1=...`) with ±300s replay protection
 * and constant-time HMAC-SHA256 comparison. Supports multiple `v1` signatures for secret rotation.
 */
export function verifyStripeWebhookSignature(
  rawBody,
  stripeSignatureHeader,
  secret,
  nowSecs = Math.floor(Date.now() / 1000),
  toleranceSecs = DEFAULT_WEBHOOK_TOLERANCE_SECS,
) {
  const sec = String(secret || '').trim();
  if (!sec) {
    return { ok: false, error: 'Stripe webhook secret is not configured' };
  }
  const header = String(stripeSignatureHeader || '').trim();
  if (!header) {
    return { ok: false, error: 'Missing Stripe-Signature header' };
  }
  let timestampStr = '';
  const v1Sigs = [];
  for (const part of header.split(',')) {
    const eqIdx = part.indexOf('=');
    if (eqIdx === -1) continue;
    const key = part.slice(0, eqIdx).trim();
    const val = part.slice(eqIdx + 1).trim();
    if (key === 't' && !timestampStr) {
      timestampStr = val;
    } else if (key === 'v1' && val) {
      v1Sigs.push(val);
    }
  }
  if (!timestampStr || v1Sigs.length === 0) {
    return { ok: false, error: 'Malformed Stripe-Signature header (missing t or v1)' };
  }
  if (!/^\d{1,12}$/.test(timestampStr)) {
    return { ok: false, error: 'Invalid Stripe-Signature timestamp' };
  }
  const tsNum = Number(timestampStr);
  if (!Number.isFinite(tsNum) || Math.abs(nowSecs - tsNum) > toleranceSecs) {
    return { ok: false, error: 'Stripe webhook timestamp outside replay tolerance window' };
  }
  const signedPayload = `${timestampStr}.${String(rawBody ?? '')}`;
  const expectedHex = crypto.createHmac('sha256', sec).update(signedPayload, 'utf8').digest('hex');
  const matched = v1Sigs.some((sig) => timingSafeHexEqual(expectedHex, sig));
  if (!matched) {
    return { ok: false, error: 'Invalid Stripe webhook HMAC-SHA256 signature' };
  }
  return { ok: true, timestamp: tsNum };
}

export async function refundStripePayment(order, reason, st, fetchImpl = fetch) {
  if (!st || !st.secretKey) {
    throw new Error('Stripe secretKey is not configured');
  }
  const endpoint = assertSafeGatewayUrl(
    `${st.apiBase || 'https://api.stripe.com'}/v1/refunds`,
    st.allowPrivateEndpoints === true,
  );
  const tradeRef = String(order.gatewayPaymentIntentId || order.gatewayTradeNo || '').trim();
  if (!tradeRef) {
    throw new Error('Stripe refund requires a recorded payment_intent or charge ID on the order');
  }
  const outRefundNo = String(order.outRefundNo || `REF-${order.orderId}`).slice(0, 64);
  const amountMinor = Math.trunc(Number(order.amountMinor ?? order.amountFen ?? 0));
  const params = new URLSearchParams();
  if (tradeRef.startsWith('ch_')) {
    params.set('charge', tradeRef);
  } else {
    params.set('payment_intent', tradeRef);
  }
  if (amountMinor > 0) {
    params.set('amount', String(amountMinor));
  }
  params.set('reason', 'requested_by_customer');
  params.set('metadata[order_id]', String(order.orderId));
  params.set('metadata[note]', String(reason || 'Customer refund request').slice(0, 200));

  const resp = await fetchWithTimeout(
    fetchImpl,
    endpoint,
    {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${st.secretKey}`,
        'Content-Type': 'application/x-www-form-urlencoded',
        Accept: 'application/json',
        'Idempotency-Key': `cd-stripe-ref-${outRefundNo}`,
        'User-Agent': 'ClearDiff-LicenseServer/1.8',
      },
      body: params.toString(),
    },
    st.timeoutMs || DEFAULT_GATEWAY_TIMEOUT_MS,
  );
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok || !data.id) {
    const errMsg = data?.error?.message || JSON.stringify(data);
    throw new Error(`Stripe refund failed (${resp.status}): ${errMsg}`);
  }
  return {
    outRefundNo,
    gatewayRefundId: String(data.id),
    status: String(data.status || 'succeeded').toUpperCase(),
    raw: data,
  };
}

// ---------------------------------------------------------------------------
// Paddle Billing v2 Transactions & Webhook HMAC-SHA256 Verification
// ---------------------------------------------------------------------------

export async function createPaddleTransaction(order, pd, fetchImpl = fetch) {
  if (!pd || !pd.apiKey) {
    throw new Error('Paddle apiKey is not configured');
  }
  const endpoint = assertSafeGatewayUrl(
    `${pd.apiBase || 'https://api.paddle.com'}/transactions`,
    pd.allowPrivateEndpoints === true,
  );
  const currency = String(order.currency || 'USD').trim().toUpperCase();
  const quantity = Math.max(1, Math.trunc(Number(order.quantity || 1)));
  const totalMinor = Math.trunc(Number(order.amountMinor ?? order.amountFen ?? 0));
  if (!Number.isSafeInteger(totalMinor) || totalMinor <= 0) {
    throw new Error('Invalid order amountMinor for Paddle transaction');
  }
  const unitAmount = totalMinor % quantity === 0 ? Math.trunc(totalMinor / quantity) : totalMinor;
  const lineQty = totalMinor % quantity === 0 ? quantity : 1;

  const mappedPriceId = pd.priceIds && typeof pd.priceIds === 'object' ? pd.priceIds[order.planId] : '';
  const item = mappedPriceId
    ? { price_id: String(mappedPriceId), quantity: lineQty }
    : {
        quantity: lineQty,
        price: {
          description: `ClearDiff · ${order.planName || order.planId}`.slice(0, 120),
          unit_price: {
            amount: String(unitAmount),
            currency_code: currency,
          },
          product: {
            name: `ClearDiff · ${order.planName || order.planId}`.slice(0, 120),
            tax_category: 'standard',
          },
        },
      };

  const payload = {
    currency_code: currency,
    items: [item],
    custom_data: {
      order_id: String(order.orderId),
      plan_id: String(order.planId || ''),
      currency,
      amount_minor: String(totalMinor),
    },
    ...(pd.checkoutUrlBase ? { checkout: { url: pd.checkoutUrlBase } } : {}),
  };

  const resp = await fetchWithTimeout(
    fetchImpl,
    endpoint,
    {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${pd.apiKey}`,
        'Content-Type': 'application/json',
        Accept: 'application/json',
        'User-Agent': 'ClearDiff-LicenseServer/1.8',
      },
      body: JSON.stringify(payload),
    },
    pd.timeoutMs || DEFAULT_GATEWAY_TIMEOUT_MS,
  );
  const data = await resp.json().catch(() => ({}));
  const tx = data?.data && typeof data.data === 'object' ? data.data : data;
  if (!resp.ok || !tx?.id) {
    const errMsg = data?.error?.detail || data?.error?.message || JSON.stringify(data);
    throw new Error(`Paddle transaction creation failed (${resp.status}): ${errMsg}`);
  }
  const fallbackCheckoutUrl = pd.checkoutUrlBase
    ? `${pd.checkoutUrlBase}${pd.checkoutUrlBase.includes('?') ? '&' : '?'}_ptxn=${encodeURIComponent(tx.id)}`
    : '';
  return {
    transactionId: String(tx.id),
    checkoutUrl: String(tx.checkout?.url || fallbackCheckoutUrl),
    raw: tx,
  };
}

/**
 * Verifies a Paddle Billing v2 `Paddle-Signature` header (`ts=...;h1=...`)
 * over `${ts}:${rawBody}` using constant-time HMAC-SHA256 comparison and ±300s replay protection.
 */
export function verifyPaddleWebhookSignature(
  rawBody,
  paddleSignatureHeader,
  secret,
  nowSecs = Math.floor(Date.now() / 1000),
  toleranceSecs = DEFAULT_WEBHOOK_TOLERANCE_SECS,
) {
  const sec = String(secret || '').trim();
  if (!sec) {
    return { ok: false, error: 'Paddle webhook secret is not configured' };
  }
  const header = String(paddleSignatureHeader || '').trim();
  if (!header) {
    return { ok: false, error: 'Missing Paddle-Signature header' };
  }
  let tsStr = '';
  const h1Sigs = [];
  for (const part of header.split(';')) {
    const eqIdx = part.indexOf('=');
    if (eqIdx === -1) continue;
    const key = part.slice(0, eqIdx).trim();
    const val = part.slice(eqIdx + 1).trim();
    if (key === 'ts' && !tsStr) {
      tsStr = val;
    } else if (key === 'h1' && val) {
      h1Sigs.push(val);
    }
  }
  if (!tsStr || h1Sigs.length === 0) {
    return { ok: false, error: 'Malformed Paddle-Signature header (missing ts or h1)' };
  }
  if (!/^\d{1,12}$/.test(tsStr)) {
    return { ok: false, error: 'Invalid Paddle-Signature timestamp' };
  }
  const tsNum = Number(tsStr);
  if (!Number.isFinite(tsNum) || Math.abs(nowSecs - tsNum) > toleranceSecs) {
    return { ok: false, error: 'Paddle webhook timestamp outside replay tolerance window' };
  }
  const signedPayload = `${tsStr}:${String(rawBody ?? '')}`;
  const expectedHex = crypto.createHmac('sha256', sec).update(signedPayload, 'utf8').digest('hex');
  const matched = h1Sigs.some((sig) => timingSafeHexEqual(expectedHex, sig));
  if (!matched) {
    return { ok: false, error: 'Invalid Paddle webhook HMAC-SHA256 signature' };
  }
  return { ok: true, timestamp: tsNum };
}

// ---------------------------------------------------------------------------
// PayPal REST API v2 (OAuth2 Client Credentials, Orders, Capture & Webhook Verify)
// ---------------------------------------------------------------------------

export async function getPayPalAccessToken(pp, fetchImpl = fetch) {
  if (!pp || !pp.clientId || !pp.clientSecret) {
    throw new Error('PayPal clientId and clientSecret are not configured');
  }
  const endpoint = assertSafeGatewayUrl(
    `${pp.apiBase || 'https://api-m.paypal.com'}/v1/oauth2/token`,
    pp.allowPrivateEndpoints === true,
  );
  const basic = Buffer.from(`${pp.clientId}:${pp.clientSecret}`, 'utf8').toString('base64');
  const resp = await fetchWithTimeout(
    fetchImpl,
    endpoint,
    {
      method: 'POST',
      headers: {
        Authorization: `Basic ${basic}`,
        'Content-Type': 'application/x-www-form-urlencoded',
        Accept: 'application/json',
        'User-Agent': 'ClearDiff-LicenseServer/1.8',
      },
      body: 'grant_type=client_credentials',
    },
    pp.timeoutMs || DEFAULT_GATEWAY_TIMEOUT_MS,
  );
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok || !data.access_token) {
    throw new Error(
      `PayPal OAuth2 token request failed (${resp.status}): ${data.error_description || data.error || JSON.stringify(data)}`,
    );
  }
  return {
    accessToken: String(data.access_token),
    expiresIn: Number(data.expires_in || 32400),
  };
}

export async function createPayPalOrder(order, pp, fetchImpl = fetch) {
  const { accessToken } = await getPayPalAccessToken(pp, fetchImpl);
  const endpoint = assertSafeGatewayUrl(
    `${pp.apiBase || 'https://api-m.paypal.com'}/v2/checkout/orders`,
    pp.allowPrivateEndpoints === true,
  );
  const currency = String(order.currency || 'USD').trim().toUpperCase();
  const totalMinor = Math.trunc(Number(order.amountMinor ?? order.amountFen ?? 0));
  if (!Number.isSafeInteger(totalMinor) || totalMinor <= 0) {
    throw new Error('Invalid order amountMinor for PayPal order');
  }
  const payload = {
    intent: 'CAPTURE',
    purchase_units: [
      {
        reference_id: String(order.orderId),
        custom_id: String(order.orderId),
        invoice_id: String(order.orderId),
        description: `ClearDiff · ${order.planName || order.planId}`.slice(0, 127),
        amount: {
          currency_code: currency,
          value: (totalMinor / 100).toFixed(2),
        },
      },
    ],
    application_context: {
      brand_name: 'ClearDiff',
      user_action: 'PAY_NOW',
      return_url: resolveOrderTemplateUrl(pp.returnUrl, order.orderId),
      cancel_url: resolveOrderTemplateUrl(pp.cancelUrl, order.orderId),
    },
  };

  const resp = await fetchWithTimeout(
    fetchImpl,
    endpoint,
    {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${accessToken}`,
        'Content-Type': 'application/json',
        Accept: 'application/json',
        'PayPal-Request-Id': `cd-pp-${order.orderId}`,
        'User-Agent': 'ClearDiff-LicenseServer/1.8',
      },
      body: JSON.stringify(payload),
    },
    pp.timeoutMs || DEFAULT_GATEWAY_TIMEOUT_MS,
  );
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok || !data.id) {
    throw new Error(`PayPal order creation failed (${resp.status}): ${data.message || JSON.stringify(data)}`);
  }
  const links = Array.isArray(data.links) ? data.links : [];
  const approveLink =
    links.find((l) => l && (l.rel === 'approve' || l.rel === 'payer-action'))?.href || '';
  return {
    paypalOrderId: String(data.id),
    approveUrl: String(approveLink),
    status: String(data.status || 'CREATED'),
    raw: data,
  };
}

export async function capturePayPalOrder(paypalOrderId, pp, fetchImpl = fetch) {
  const cleanId = String(paypalOrderId || '').trim();
  if (!/^[A-Za-z0-9_-]{4,64}$/.test(cleanId)) {
    throw new Error('Invalid PayPal order ID format');
  }
  const { accessToken } = await getPayPalAccessToken(pp, fetchImpl);
  const endpoint = assertSafeGatewayUrl(
    `${pp.apiBase || 'https://api-m.paypal.com'}/v2/checkout/orders/${encodeURIComponent(cleanId)}/capture`,
    pp.allowPrivateEndpoints === true,
  );
  const resp = await fetchWithTimeout(
    fetchImpl,
    endpoint,
    {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${accessToken}`,
        'Content-Type': 'application/json',
        Accept: 'application/json',
        'PayPal-Request-Id': `cd-pp-cap-${cleanId}`,
        'User-Agent': 'ClearDiff-LicenseServer/1.8',
      },
      body: '{}',
    },
    pp.timeoutMs || DEFAULT_GATEWAY_TIMEOUT_MS,
  );
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok || !data.id) {
    throw new Error(`PayPal capture failed (${resp.status}): ${data.message || JSON.stringify(data)}`);
  }
  const pu = Array.isArray(data.purchase_units) ? data.purchase_units[0] : null;
  const capture = Array.isArray(pu?.payments?.captures) ? pu.payments.captures[0] : null;
  const amtObj = capture?.amount || pu?.amount || {};
  const currency = String(amtObj.currency_code || '').trim().toUpperCase();
  const amountMinor = parseStrictMinorFromDecimalStr(amtObj.value);
  const customId = String(capture?.custom_id || pu?.custom_id || pu?.reference_id || '').trim();
  return {
    paypalOrderId: String(data.id),
    status: String(capture?.status || data.status || '').toUpperCase(),
    captureId: capture?.id ? String(capture.id) : null,
    currency,
    amountMinor,
    customId,
    raw: data,
  };
}

function isTrustedPayPalCertUrl(rawUrl, allowPrivateEndpoints = false) {
  const chk = validateGatewayEndpointUrl(rawUrl, { allowPrivateEndpoints });
  if (!chk.ok) return false;
  if (allowPrivateEndpoints) return true;
  const h = chk.hostname.toLowerCase();
  return h === 'api.paypal.com' || h === 'api.sandbox.paypal.com' || h.endsWith('.paypal.com');
}

export async function verifyPayPalWebhookSignature(
  headers,
  rawBody,
  pp,
  fetchImpl = fetch,
  nowSecs = Math.floor(Date.now() / 1000),
  toleranceSecs = DEFAULT_WEBHOOK_TOLERANCE_SECS,
) {
  if (!pp || !pp.clientId || !pp.clientSecret || !pp.webhookId) {
    return { ok: false, error: 'PayPal webhook verification is not configured (missing client credentials or webhookId)' };
  }
  const authAlgo = String(headers['paypal-auth-algo'] || '').trim();
  const certUrl = String(headers['paypal-cert-url'] || '').trim();
  const transmissionId = String(headers['paypal-transmission-id'] || '').trim();
  const transmissionSig = String(headers['paypal-transmission-sig'] || '').trim();
  const transmissionTime = String(headers['paypal-transmission-time'] || '').trim();
  if (!authAlgo || !certUrl || !transmissionId || !transmissionSig || !transmissionTime) {
    return { ok: false, error: 'Missing required PayPal webhook verification headers' };
  }
  const txMs = Date.parse(transmissionTime);
  if (!Number.isFinite(txMs) || Math.abs(nowSecs - Math.floor(txMs / 1000)) > toleranceSecs) {
    return { ok: false, error: 'PayPal webhook transmission time outside replay tolerance window' };
  }
  if (!isTrustedPayPalCertUrl(certUrl, pp.allowPrivateEndpoints === true)) {
    return { ok: false, error: 'Untrusted PayPal cert URL' };
  }
  let webhookEvent;
  try {
    webhookEvent = JSON.parse(String(rawBody || ''));
  } catch {
    return { ok: false, error: 'Malformed PayPal webhook JSON payload' };
  }
  try {
    const { accessToken } = await getPayPalAccessToken(pp, fetchImpl);
    const endpoint = assertSafeGatewayUrl(
      `${pp.apiBase || 'https://api-m.paypal.com'}/v1/notifications/verify-webhook-signature`,
      pp.allowPrivateEndpoints === true,
    );
    const resp = await fetchWithTimeout(
      fetchImpl,
      endpoint,
      {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${accessToken}`,
          'Content-Type': 'application/json',
          Accept: 'application/json',
          'User-Agent': 'ClearDiff-LicenseServer/1.8',
        },
        body: JSON.stringify({
          auth_algo: authAlgo,
          cert_url: certUrl,
          transmission_id: transmissionId,
          transmission_sig: transmissionSig,
          transmission_time: transmissionTime,
          webhook_id: pp.webhookId,
          webhook_event: webhookEvent,
        }),
      },
      pp.timeoutMs || DEFAULT_GATEWAY_TIMEOUT_MS,
    );
    const data = await resp.json().catch(() => ({}));
    if (resp.ok && String(data.verification_status || '').toUpperCase() === 'SUCCESS') {
      return { ok: true, transmissionId };
    }
    return {
      ok: false,
      error: `PayPal webhook signature verification failed (${data.verification_status || resp.status})`,
    };
  } catch (err) {
    return { ok: false, error: `PayPal webhook verification error: ${err?.message || err}` };
  }
}

export async function refundPayPalCapture(order, reason, pp, fetchImpl = fetch) {
  const captureId = String(order.gatewayTradeNo || '').trim();
  if (!/^[A-Za-z0-9_-]{4,64}$/.test(captureId)) {
    throw new Error('PayPal refund requires a valid capture ID on the order');
  }
  const { accessToken } = await getPayPalAccessToken(pp, fetchImpl);
  const endpoint = assertSafeGatewayUrl(
    `${pp.apiBase || 'https://api-m.paypal.com'}/v2/payments/captures/${encodeURIComponent(captureId)}/refund`,
    pp.allowPrivateEndpoints === true,
  );
  const outRefundNo = String(order.outRefundNo || `REF-${order.orderId}`).slice(0, 64);
  const currency = String(order.currency || 'USD').trim().toUpperCase();
  const amountMinor = Math.trunc(Number(order.amountMinor ?? order.amountFen ?? 0));
  const payload = {
    invoice_id: outRefundNo,
    note_to_payer: String(reason || 'Customer refund request').slice(0, 255),
    ...(amountMinor > 0
      ? { amount: { currency_code: currency, value: (amountMinor / 100).toFixed(2) } }
      : {}),
  };
  const resp = await fetchWithTimeout(
    fetchImpl,
    endpoint,
    {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${accessToken}`,
        'Content-Type': 'application/json',
        Accept: 'application/json',
        'PayPal-Request-Id': `cd-pp-ref-${outRefundNo}`,
        'User-Agent': 'ClearDiff-LicenseServer/1.8',
      },
      body: JSON.stringify(payload),
    },
    pp.timeoutMs || DEFAULT_GATEWAY_TIMEOUT_MS,
  );
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok || !data.id) {
    throw new Error(`PayPal refund failed (${resp.status}): ${data.message || JSON.stringify(data)}`);
  }
  return {
    outRefundNo,
    gatewayRefundId: String(data.id),
    status: String(data.status || 'COMPLETED').toUpperCase(),
    raw: data,
  };
}
