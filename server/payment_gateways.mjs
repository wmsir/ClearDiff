/**
 * Official WeChat Pay APIv3 (Native) & Alipay OpenAPI (RSA2 Precreate) Payment Gateways.
 * Zero external npm dependencies — uses Node.js >= 20 built-in `node:crypto` & `fetch`.
 */

import crypto from 'node:crypto';
import fs from 'node:fs';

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

  return { wechat, alipay };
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
