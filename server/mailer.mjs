/**
 * 明镜比对 ClearDiff — Zero-Dependency Transactional Email Delivery Module
 * Uses Node.js built-in `node:net`, `node:tls`, `node:crypto`, `node:dns`, and `fetch`.
 *
 * Transport priority:
 *   1. SMTP over implicit TLS (port 465) or STARTTLS (port 587)
 *      Env: CLEARDIFF_SMTP_HOST, CLEARDIFF_SMTP_PORT, CLEARDIFF_SMTP_USER,
 *           CLEARDIFF_SMTP_PASS, CLEARDIFF_SMTP_FROM
 *   2. HTTP Email Webhook fallback (SSRF-validated + HMAC-SHA256 signed)
 *      Env: CLEARDIFF_MAIL_WEBHOOK_URL, CLEARDIFF_MAIL_WEBHOOK_SECRET
 *   3. Graceful no-op (`status: "skipped_unconfigured"`) when neither is configured.
 *
 * Security:
 *   - Strict CRLF / NUL header injection rejection across all header & attachment fields
 *   - RFC 5321 dot-stuffing on SMTP DATA payloads
 *   - Strict SSRF & DNS-rebinding guard on HTTP email webhooks
 */

import crypto from 'node:crypto';
import dns from 'node:dns';
import net from 'node:net';
import tls from 'node:tls';

export const DEFAULT_MAILER_TIMEOUT_MS = 10_000;
export const DEFAULT_SMTP_PORT = 465;

const HEADER_INJECTION_RE = /[\r\n\0]/;
const SIMPLE_EMAIL_RE = /^[A-Za-z0-9.!#$%&'*+/=?^_`{|}~-]{1,64}@[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)+$/;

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

function isBlockedHostname(hostname) {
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
 * Validates that a header value contains no CRLF or NUL characters (prevents SMTP header injection).
 */
export function validateEmailHeaderValue(value, fieldName = 'header') {
  const str = String(value ?? '');
  if (HEADER_INJECTION_RE.test(str)) {
    throw new Error(`Invalid ${fieldName}: CRLF or NUL characters are forbidden`);
  }
  return str.trim();
}

/**
 * Extracts and strictly validates a bare email address from either `user@domain.com`
 * or `Display Name <user@domain.com>`. Rejects CRLF injection and malformed syntax.
 */
export function extractAndValidateEmail(rawAddress, fieldName = 'email') {
  const cleaned = validateEmailHeaderValue(rawAddress, fieldName);
  if (!cleaned || cleaned.length > 320) {
    throw new Error(`Invalid ${fieldName}: empty or exceeds maximum length`);
  }
  let bare = cleaned;
  let displayName = '';
  const angleIdx = cleaned.indexOf('<');
  if (angleIdx !== -1 || cleaned.includes('>')) {
    const m = cleaned.match(/^([^<>]*?)<([^<>]+)>$/);
    if (!m) {
      throw new Error(`Invalid ${fieldName}: malformed address format`);
    }
    displayName = m[1].trim().replace(/^"(.*)"$/, '$1').trim();
    bare = m[2].trim();
  }
  if (!bare || bare.length > 254 || !SIMPLE_EMAIL_RE.test(bare)) {
    throw new Error(`Invalid ${fieldName}: malformed email address`);
  }
  return { bare, displayName };
}

export function isValidEmailAddress(rawEmail) {
  try {
    extractAndValidateEmail(rawEmail);
    return true;
  } catch {
    return false;
  }
}

/**
 * Validates HTTP email webhook URL against SSRF rules.
 */
export function validateMailWebhookUrl(rawUrl, options = {}) {
  const allowPrivateEndpoints = options.allowPrivateEndpoints === true;
  const allowHttp = options.allowHttp === true || allowPrivateEndpoints;
  const trimmed = String(rawUrl || '').trim();
  if (!trimmed || trimmed.length > 2048) {
    return { ok: false, error: 'Mail webhook URL is empty or too long' };
  }
  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: 'Malformed mail webhook URL' };
  }
  if (parsed.protocol !== 'https:' && !(allowHttp && parsed.protocol === 'http:')) {
    return {
      ok: false,
      error: allowHttp
        ? 'Mail webhook URL must use http:// or https://'
        : 'Mail webhook URL must use https://',
    };
  }
  if (parsed.username || parsed.password) {
    return { ok: false, error: 'Mail webhook URL must not embed credentials' };
  }
  const host = parsed.hostname.replace(/^\[|\]$/g, '');
  if (!allowPrivateEndpoints) {
    if (isBlockedHostname(host)) {
      return { ok: false, error: `SSRF blocked mail webhook host: ${host}` };
    }
    if (net.isIP(host) !== 0 && isPrivateOrReservedIp(host)) {
      return { ok: false, error: `SSRF blocked private/reserved IP: ${host}` };
    }
  }
  return { ok: true, url: parsed.toString(), hostname: host };
}

async function validateMailWebhookDns(hostname, options = {}) {
  if (options.allowPrivateEndpoints === true) return { ok: true };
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

export function loadMailerConfig(options = {}, env = process.env) {
  const smtpHost = String(options.smtp?.host ?? env.CLEARDIFF_SMTP_HOST ?? '').trim();
  const rawPort = Number(options.smtp?.port ?? env.CLEARDIFF_SMTP_PORT ?? DEFAULT_SMTP_PORT);
  const smtpPort = Number.isInteger(rawPort) && rawPort >= 1 && rawPort <= 65535 ? rawPort : DEFAULT_SMTP_PORT;
  const smtpUser = String(options.smtp?.user ?? env.CLEARDIFF_SMTP_USER ?? '').trim();
  const smtpPass = String(options.smtp?.pass ?? env.CLEARDIFF_SMTP_PASS ?? '');
  const smtpFrom = String(
    options.smtp?.from ?? env.CLEARDIFF_SMTP_FROM ?? (smtpUser && smtpUser.includes('@') ? `ClearDiff <${smtpUser}>` : ''),
  ).trim();
  const rawSecure = options.smtp?.secure ?? env.CLEARDIFF_SMTP_SECURE;
  const smtpSecure =
    rawSecure === true || String(rawSecure).toLowerCase() === 'true' || String(rawSecure) === '1'
      ? true
      : rawSecure === false || String(rawSecure).toLowerCase() === 'false' || String(rawSecure) === '0'
        ? false
        : smtpPort === 465;

  const rawTimeout = Number(
    options.timeoutMs ?? options.smtp?.timeoutMs ?? env.CLEARDIFF_SMTP_TIMEOUT_MS ?? DEFAULT_MAILER_TIMEOUT_MS,
  );
  const timeoutMs =
    Number.isFinite(rawTimeout) && rawTimeout >= 500 && rawTimeout <= 60_000
      ? Math.trunc(rawTimeout)
      : DEFAULT_MAILER_TIMEOUT_MS;

  const webhookUrl = String(options.webhook?.url ?? env.CLEARDIFF_MAIL_WEBHOOK_URL ?? '').trim();
  const webhookSecret = String(options.webhook?.secret ?? env.CLEARDIFF_MAIL_WEBHOOK_SECRET ?? '').trim();
  const webhookFrom = String(
    options.webhook?.from ?? smtpFrom ?? env.CLEARDIFF_SMTP_FROM ?? 'ClearDiff <no-reply@fwpt.cn>',
  ).trim();

  return {
    smtp: {
      host: smtpHost,
      port: smtpPort,
      user: smtpUser,
      pass: smtpPass,
      from: smtpFrom,
      secure: smtpSecure,
      ehloDomain: String(options.smtp?.ehloDomain || 'fwpt.cn').trim(),
      rejectUnauthorized:
        options.smtp?.rejectUnauthorized !== undefined
          ? Boolean(options.smtp.rejectUnauthorized)
          : String(env.CLEARDIFF_SMTP_REJECT_UNAUTHORIZED ?? 'true').toLowerCase() !== 'false',
      tlsOptions: options.smtp?.tlsOptions && typeof options.smtp.tlsOptions === 'object' ? options.smtp.tlsOptions : {},
      timeoutMs,
    },
    webhook: {
      url: webhookUrl,
      secret: webhookSecret,
      from: webhookFrom || 'ClearDiff <no-reply@fwpt.cn>',
      timeoutMs,
      allowPrivateEndpoints: options.webhook?.allowPrivateEndpoints === true,
    },
    silent: options.silent === true,
  };
}

export function isSmtpConfigured(config) {
  const s = config?.smtp;
  return Boolean(s && s.host && s.port && s.from);
}

export function isMailWebhookConfigured(config) {
  const w = config?.webhook;
  return Boolean(w && w.url);
}

export function getMailerMode(config) {
  if (isSmtpConfigured(config)) return 'smtp';
  if (isMailWebhookConfigured(config)) return 'webhook';
  return 'unconfigured';
}

function encodeRfc2047IfNeeded(value) {
  const clean = validateEmailHeaderValue(value, 'header');
  if (/^[\x20-\x7E]*$/.test(clean)) {
    return clean;
  }
  return `=?UTF-8?B?${Buffer.from(clean, 'utf8').toString('base64')}?=`;
}

function formatAddressHeader(rawAddress, fieldName) {
  const { bare, displayName } = extractAndValidateEmail(rawAddress, fieldName);
  if (!displayName) return `<${bare}>`;
  const encodedName = encodeRfc2047IfNeeded(displayName);
  const safeDisplay = encodedName.startsWith('=?UTF-8?') ? encodedName : `"${encodedName.replace(/(["\\])/g, '\\$1')}"`;
  return `${safeDisplay} <${bare}>`;
}

function wrapBase64(bufOrStr) {
  const b64 = Buffer.isBuffer(bufOrStr)
    ? bufOrStr.toString('base64')
    : Buffer.from(String(bufOrStr), 'utf8').toString('base64');
  const lines = [];
  for (let i = 0; i < b64.length; i += 76) {
    lines.push(b64.slice(i, i + 76));
  }
  return lines.join('\r\n');
}

function sanitizeAttachmentFilename(name) {
  const clean = validateEmailHeaderValue(name, 'attachment.filename');
  if (!clean || clean.includes('/') || clean.includes('\\') || clean.includes('"') || clean.includes(';')) {
    throw new Error('Invalid attachment.filename: forbidden path or delimiter characters');
  }
  return clean.slice(0, 128);
}

/**
 * Builds a standards-compliant MIME multipart email with strict CRLF injection guards.
 */
export function buildMimeMessage({
  from,
  to,
  subject,
  text = '',
  html = '',
  replyTo = '',
  attachments = [],
  date = new Date(),
  messageId = '',
}) {
  const fromParsed = extractAndValidateEmail(from, 'from');
  const toParsed = extractAndValidateEmail(to, 'to');
  const cleanSubject = validateEmailHeaderValue(subject, 'subject');
  if (!cleanSubject) {
    throw new Error('Invalid subject: email subject is required');
  }

  const fromHeader = formatAddressHeader(from, 'from');
  const toHeader = formatAddressHeader(to, 'to');
  const replyToHeader = replyTo ? formatAddressHeader(replyTo, 'replyTo') : '';
  const msgDomain = fromParsed.bare.split('@')[1] || 'fwpt.cn';
  const cleanMsgId = messageId
    ? validateEmailHeaderValue(messageId, 'messageId')
    : `<${Date.now()}.${crypto.randomBytes(8).toString('hex')}@${msgDomain}>`;

  const altBoundary = `----=_CD_Alt_${crypto.randomBytes(12).toString('hex')}`;
  const mixBoundary = `----=_CD_Mix_${crypto.randomBytes(12).toString('hex')}`;

  const headers = [
    `From: ${fromHeader}`,
    `To: ${toHeader}`,
    ...(replyToHeader ? [`Reply-To: ${replyToHeader}`] : []),
    `Subject: ${encodeRfc2047IfNeeded(cleanSubject)}`,
    `Date: ${date.toUTCString()}`,
    `Message-ID: ${cleanMsgId}`,
    'MIME-Version: 1.0',
    'Auto-Submitted: auto-generated',
  ];

  const altParts = [];
  if (text || !html) {
    altParts.push(
      `--${altBoundary}\r\n` +
        'Content-Type: text/plain; charset=UTF-8\r\n' +
        'Content-Transfer-Encoding: base64\r\n\r\n' +
        wrapBase64(text || ''),
    );
  }
  if (html) {
    altParts.push(
      `--${altBoundary}\r\n` +
        'Content-Type: text/html; charset=UTF-8\r\n' +
        'Content-Transfer-Encoding: base64\r\n\r\n' +
        wrapBase64(html),
    );
  }
  const altBody = `${altParts.join('\r\n')}\r\n--${altBoundary}--`;

  const normalizedAttachments = Array.isArray(attachments) ? attachments : [];
  if (normalizedAttachments.length === 0) {
    headers.push(`Content-Type: multipart/alternative; boundary="${altBoundary}"`);
    return {
      envelopeFrom: fromParsed.bare,
      envelopeTo: toParsed.bare,
      messageId: cleanMsgId,
      raw: `${headers.join('\r\n')}\r\n\r\n${altBody}\r\n`,
    };
  }

  headers.push(`Content-Type: multipart/mixed; boundary="${mixBoundary}"`);
  const mixParts = [
    `--${mixBoundary}\r\n` +
      `Content-Type: multipart/alternative; boundary="${altBoundary}"\r\n\r\n` +
      altBody,
  ];

  for (const att of normalizedAttachments) {
    const filename = sanitizeAttachmentFilename(att?.filename || 'attachment.bin');
    const contentType = validateEmailHeaderValue(
      att?.contentType || 'application/octet-stream',
      'attachment.contentType',
    );
    if (!/^[a-z0-9!#$&^_.+-]+\/[a-z0-9!#$&^_.+-]+$/i.test(contentType)) {
      throw new Error('Invalid attachment.contentType');
    }
    const contentBuf = Buffer.isBuffer(att?.content)
      ? att.content
      : Buffer.from(String(att?.content ?? ''), 'utf8');
    mixParts.push(
      `--${mixBoundary}\r\n` +
        `Content-Type: ${contentType}; name="${filename}"\r\n` +
        `Content-Disposition: attachment; filename="${filename}"\r\n` +
        'Content-Transfer-Encoding: base64\r\n\r\n' +
        wrapBase64(contentBuf),
    );
  }

  return {
    envelopeFrom: fromParsed.bare,
    envelopeTo: toParsed.bare,
    messageId: cleanMsgId,
    raw: `${headers.join('\r\n')}\r\n\r\n${mixParts.join('\r\n')}\r\n--${mixBoundary}--\r\n`,
  };
}

class SmtpLineReader {
  constructor(socket) {
    this.socket = socket;
    this.buffer = '';
    this.lines = [];
    this.waiters = [];
    this.fatalError = null;
    this.closed = false;

    this._onData = (chunk) => {
      this.buffer += chunk.toString('utf8');
      let idx;
      while ((idx = this.buffer.indexOf('\n')) !== -1) {
        const line = this.buffer.slice(0, idx).replace(/\r$/, '');
        this.buffer = this.buffer.slice(idx + 1);
        if (this.waiters.length > 0) {
          const w = this.waiters.shift();
          w.resolve(line);
        } else {
          this.lines.push(line);
        }
      }
    };
    this._onError = (err) => {
      this.fatalError = err;
      this._rejectAll(err);
    };
    this._onClose = () => {
      this.closed = true;
      this._rejectAll(new Error('SMTP connection closed unexpectedly'));
    };
    this._onTimeout = () => {
      const err = new Error('SMTP socket timeout');
      this.fatalError = err;
      this._rejectAll(err);
    };

    socket.on('data', this._onData);
    socket.on('error', this._onError);
    socket.on('close', this._onClose);
    socket.on('timeout', this._onTimeout);
  }

  _rejectAll(err) {
    while (this.waiters.length > 0) {
      const w = this.waiters.shift();
      w.reject(err);
    }
  }

  detach() {
    this.socket.removeListener('data', this._onData);
    this.socket.removeListener('error', this._onError);
    this.socket.removeListener('close', this._onClose);
    this.socket.removeListener('timeout', this._onTimeout);
  }

  readLine(timeoutMs) {
    if (this.lines.length > 0) {
      return Promise.resolve(this.lines.shift());
    }
    if (this.fatalError) return Promise.reject(this.fatalError);
    if (this.closed) return Promise.reject(new Error('SMTP connection already closed'));
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        const idx = this.waiters.indexOf(waiter);
        if (idx !== -1) this.waiters.splice(idx, 1);
        reject(new Error(`SMTP response timed out after ${timeoutMs}ms`));
      }, timeoutMs);
      const waiter = {
        resolve: (line) => {
          clearTimeout(timer);
          resolve(line);
        },
        reject: (err) => {
          clearTimeout(timer);
          reject(err);
        },
      };
      this.waiters.push(waiter);
    });
  }

  async readResponse(timeoutMs) {
    const lines = [];
    let code = 0;
    while (true) {
      const line = await this.readLine(timeoutMs);
      lines.push(line);
      const m = line.match(/^(\d{3})([ -])(.*)$/);
      if (!m) {
        throw new Error(`Malformed SMTP response line: ${line}`);
      }
      code = Number(m[1]);
      if (m[2] === ' ') {
        return { code, lines, text: lines.join('\n') };
      }
      if (lines.length > 64) {
        throw new Error('SMTP response exceeded maximum line count');
      }
    }
  }
}

function writeSocketAsync(socket, data) {
  return new Promise((resolve, reject) => {
    socket.write(data, 'utf8', (err) => {
      if (err) reject(err);
      else resolve();
    });
  });
}

function dotStuffSmtpData(rawMime) {
  const normalized = rawMime.replace(/\r?\n/g, '\r\n');
  return normalized
    .split('\r\n')
    .map((line) => (line.startsWith('.') ? `.${line}` : line))
    .join('\r\n');
}

function parseEhloCapabilities(lines) {
  const caps = new Set();
  const authMethods = new Set();
  for (const line of lines.slice(1)) {
    const body = line.slice(4).trim().toUpperCase();
    if (!body) continue;
    const parts = body.split(/\s+/);
    caps.add(parts[0]);
    if (parts[0] === 'AUTH') {
      for (const m of parts.slice(1)) authMethods.add(m);
    }
  }
  return { caps, authMethods };
}

/**
 * Sends a pre-built MIME email over SMTP with implicit TLS (465) or STARTTLS (587).
 */
export async function sendViaSmtp(mimeMsg, smtpConfig) {
  const host = validateEmailHeaderValue(smtpConfig.host, 'smtp.host');
  if (!host || /\s/.test(host)) {
    throw new Error('Invalid smtp.host');
  }
  const port = Number(smtpConfig.port || DEFAULT_SMTP_PORT);
  const timeoutMs = Number(smtpConfig.timeoutMs || DEFAULT_MAILER_TIMEOUT_MS);
  const ehloDomain = validateEmailHeaderValue(smtpConfig.ehloDomain || 'fwpt.cn', 'smtp.ehloDomain').replace(
    /[^A-Za-z0-9.-]/g,
    '',
  ) || 'fwpt.cn';

  let socket = null;
  let reader = null;

  try {
    if (smtpConfig.secure) {
      socket = await new Promise((resolve, reject) => {
        const s = tls.connect(
          {
            host,
            port,
            servername: net.isIP(host) === 0 ? host : undefined,
            rejectUnauthorized: smtpConfig.rejectUnauthorized !== false,
            ...(smtpConfig.tlsOptions || {}),
          },
          () => resolve(s),
        );
        s.setTimeout(timeoutMs);
        s.once('error', reject);
        s.once('timeout', () => reject(new Error(`SMTP TLS connect timed out after ${timeoutMs}ms`)));
      });
    } else {
      socket = await new Promise((resolve, reject) => {
        const s = net.connect({ host, port }, () => resolve(s));
        s.setTimeout(timeoutMs);
        s.once('error', reject);
        s.once('timeout', () => reject(new Error(`SMTP TCP connect timed out after ${timeoutMs}ms`)));
      });
    }

    reader = new SmtpLineReader(socket);
    const sendCmd = async (cmd, expectedCodes) => {
      await writeSocketAsync(socket, `${cmd}\r\n`);
      const resp = await reader.readResponse(timeoutMs);
      if (!expectedCodes.includes(resp.code)) {
        throw new Error(`SMTP command failed (${resp.code}): ${resp.text}`);
      }
      return resp;
    };

    const banner = await reader.readResponse(timeoutMs);
    if (banner.code !== 220) {
      throw new Error(`Unexpected SMTP banner (${banner.code}): ${banner.text}`);
    }

    let ehlo = await sendCmd(`EHLO ${ehloDomain}`, [250]);
    let { caps, authMethods } = parseEhloCapabilities(ehlo.lines);

    if (!smtpConfig.secure) {
      if (!caps.has('STARTTLS')) {
        throw new Error('SMTP server does not advertise STARTTLS; refusing cleartext submission');
      }
      await sendCmd('STARTTLS', [220]);
      reader.detach();
      const rawSocket = socket;
      socket = await new Promise((resolve, reject) => {
        const tlsSock = tls.connect(
          {
            socket: rawSocket,
            servername: net.isIP(host) === 0 ? host : undefined,
            rejectUnauthorized: smtpConfig.rejectUnauthorized !== false,
            ...(smtpConfig.tlsOptions || {}),
          },
          () => resolve(tlsSock),
        );
        tlsSock.setTimeout(timeoutMs);
        tlsSock.once('error', reject);
        tlsSock.once('timeout', () => reject(new Error(`SMTP STARTTLS handshake timed out after ${timeoutMs}ms`)));
      });
      reader = new SmtpLineReader(socket);
      ehlo = await sendCmd(`EHLO ${ehloDomain}`, [250]);
      ({ caps, authMethods } = parseEhloCapabilities(ehlo.lines));
    }

    if (smtpConfig.user) {
      const user = validateEmailHeaderValue(smtpConfig.user, 'smtp.user');
      const pass = String(smtpConfig.pass ?? '');
      if (HEADER_INJECTION_RE.test(pass)) {
        throw new Error('Invalid smtp.pass: control characters are forbidden');
      }
      if (authMethods.has('PLAIN') || (!authMethods.has('LOGIN') && authMethods.size === 0)) {
        const token = Buffer.from(`\0${user}\0${pass}`, 'utf8').toString('base64');
        await sendCmd(`AUTH PLAIN ${token}`, [235]);
      } else {
        await sendCmd('AUTH LOGIN', [334]);
        await sendCmd(Buffer.from(user, 'utf8').toString('base64'), [334]);
        await sendCmd(Buffer.from(pass, 'utf8').toString('base64'), [235]);
      }
    }

    await sendCmd(`MAIL FROM:<${mimeMsg.envelopeFrom}>`, [250]);
    await sendCmd(`RCPT TO:<${mimeMsg.envelopeTo}>`, [250, 251]);
    await sendCmd('DATA', [354]);
    const stuffed = dotStuffSmtpData(mimeMsg.raw);
    await writeSocketAsync(socket, `${stuffed}\r\n.\r\n`);
    const dataResp = await reader.readResponse(timeoutMs);
    if (dataResp.code !== 250) {
      throw new Error(`SMTP DATA rejected (${dataResp.code}): ${dataResp.text}`);
    }
    try {
      await sendCmd('QUIT', [221, 250]);
    } catch {
      // ignore QUIT transport close race
    }
    return {
      ok: true,
      delivered: true,
      mode: 'smtp',
      status: 'sent',
      messageId: mimeMsg.messageId,
      smtpResponse: dataResp.text,
    };
  } finally {
    if (reader) {
      try {
        reader.detach();
      } catch {
        // ignore
      }
    }
    if (socket && !socket.destroyed) {
      socket.destroy();
    }
  }
}

export function signMailWebhookPayload(rawBody, secret, timestampSecs) {
  return crypto
    .createHmac('sha256', String(secret))
    .update(`${timestampSecs}.${rawBody}`, 'utf8')
    .digest('hex');
}

/**
 * Sends a transactional email via SSRF-validated, HMAC-signed HTTP webhook.
 */
export async function sendViaMailWebhook(mailPayload, webhookConfig, options = {}) {
  const allowPrivateEndpoints =
    options.allowPrivateEndpoints === true || webhookConfig.allowPrivateEndpoints === true;
  const urlCheck = validateMailWebhookUrl(webhookConfig.url, { allowPrivateEndpoints });
  if (!urlCheck.ok) {
    throw new Error(urlCheck.error);
  }
  const fetchImpl = options.fetchImpl || fetch;
  const shouldCheckDns =
    options.resolveDns === true ||
    (options.resolveDns !== false && (typeof options.dnsLookup === 'function' || fetchImpl === fetch));
  if (shouldCheckDns) {
    const dnsCheck = await validateMailWebhookDns(urlCheck.hostname, {
      allowPrivateEndpoints,
      dnsLookup: options.dnsLookup,
    });
    if (!dnsCheck.ok) {
      throw new Error(dnsCheck.error);
    }
  }

  const fromParsed = extractAndValidateEmail(mailPayload.from || webhookConfig.from, 'from');
  const toParsed = extractAndValidateEmail(mailPayload.to, 'to');
  const cleanSubject = validateEmailHeaderValue(mailPayload.subject, 'subject');
  const attachments = (Array.isArray(mailPayload.attachments) ? mailPayload.attachments : []).map((att) => ({
    filename: sanitizeAttachmentFilename(att?.filename || 'attachment.bin'),
    contentType: validateEmailHeaderValue(att?.contentType || 'application/octet-stream', 'attachment.contentType'),
    contentBase64: Buffer.isBuffer(att?.content)
      ? att.content.toString('base64')
      : Buffer.from(String(att?.content ?? ''), 'utf8').toString('base64'),
  }));

  const timestampSecs = Math.floor(Date.now() / 1000);
  const bodyObj = {
    from: fromParsed.bare,
    to: toParsed.bare,
    subject: cleanSubject,
    text: String(mailPayload.text || ''),
    html: String(mailPayload.html || ''),
    attachments,
    timestamp: timestampSecs,
  };
  const rawBody = JSON.stringify(bodyObj);
  const headers = {
    'Content-Type': 'application/json',
    Accept: 'application/json',
    'X-ClearDiff-Mail-Timestamp': String(timestampSecs),
  };
  if (webhookConfig.secret) {
    headers['X-ClearDiff-Mail-Signature'] = signMailWebhookPayload(rawBody, webhookConfig.secret, timestampSecs);
  }

  const ctrl = new AbortController();
  const timeoutMs = Number(webhookConfig.timeoutMs || DEFAULT_MAILER_TIMEOUT_MS);
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    const resp = await fetchImpl(urlCheck.url, {
      method: 'POST',
      headers,
      body: rawBody,
      signal: ctrl.signal,
    });
    const data = await resp.json().catch(() => ({}));
    if (!resp.ok) {
      throw new Error(`Mail webhook HTTP ${resp.status}: ${data.error || data.message || 'delivery failed'}`);
    }
    return {
      ok: true,
      delivered: true,
      mode: 'webhook',
      status: 'sent',
      messageId: String(data.messageId || data.id || `wh-${timestampSecs}`),
    };
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Unified transactional email sender:
 *   1. Validates all headers & email addresses strictly (rejects CRLF injection even when unconfigured!).
 *   2. Uses SMTP (TLS/STARTTLS) if configured; otherwise HTTP webhook if configured;
 *      otherwise logs cleanly and returns `{ ok: true, delivered: false, status: 'skipped_unconfigured' }`.
 */
export async function sendTransactionalEmail(config, mail, options = {}) {
  const fromAddr = mail.from || config?.smtp?.from || config?.webhook?.from || 'ClearDiff <no-reply@fwpt.cn>';
  // Always validate headers & build MIME payload to enforce CRLF injection rejection unconditionally
  const mimeMsg = buildMimeMessage({
    from: fromAddr,
    to: mail.to,
    subject: mail.subject,
    text: mail.text || '',
    html: mail.html || '',
    replyTo: mail.replyTo || '',
    attachments: mail.attachments || [],
  });

  if (typeof options.customSender === 'function') {
    return options.customSender({ ...mail, from: fromAddr, mime: mimeMsg });
  }

  if (isSmtpConfigured(config)) {
    return sendViaSmtp(mimeMsg, config.smtp);
  }

  if (isMailWebhookConfigured(config)) {
    return sendViaMailWebhook({ ...mail, from: fromAddr }, config.webhook, options);
  }

  if (!config?.silent && options.silent !== true) {
    console.info(
      `[cleardiff-mailer] Email delivery skipped (unconfigured): to=${mimeMsg.envelopeTo} subject="${mail.subject}"`,
    );
  }
  return {
    ok: true,
    delivered: false,
    mode: 'unconfigured',
    status: 'skipped_unconfigured',
    messageId: mimeMsg.messageId,
  };
}

function escapeHtml(raw) {
  return String(raw ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

/**
 * Sends a ClearDiff commercial license certificate email attaching `ClearDiff-License.cdlic`.
 */
export async function sendLicenseDeliveryEmail(config, params, options = {}) {
  const licensee = String(params.licensee || 'ClearDiff User').trim();
  const licenseId = String(params.licenseId || '').trim();
  const licenseCode = String(params.licenseCode || '').trim();
  const edition = String(params.edition || '').trim();
  const orderId = String(params.orderId || '').trim();
  const certificate = params.certificate || {};
  const cdlicContent = `${JSON.stringify(certificate, null, 2)}\n`;

  const subject = `明镜比对 ClearDiff 商业授权证书 (${licenseId}) / Your ClearDiff License Certificate`;
  const text = [
    `您好 ${licensee}，`,
    '',
    '感谢您购买明镜比对 ClearDiff 商业授权！您的离线授权证书文件 ClearDiff-License.cdlic 已随本邮件附件发送。',
    '',
    `授权编号 (License ID): ${licenseId}`,
    ...(licenseCode ? [`激活码 (Activation Code): ${licenseCode}`] : []),
    ...(orderId ? [`订单编号 (Order ID): ${orderId}`] : []),
    `授权版本 (Edition): ${edition}`,
    '',
    '激活方式 / How to Activate:',
    '1. 下载附件 ClearDiff-License.cdlic 并妥善保存。',
    '2. 打开 ClearDiff 客户端 -> 商业授权 -> 导入证书文件，选择 ClearDiff-License.cdlic 即可离线激活。',
    '',
    'Hello ' + licensee + ',',
    'Thank you for purchasing ClearDiff! Your offline license certificate (ClearDiff-License.cdlic) is attached to this email.',
    'Open ClearDiff -> License -> Import Certificate and select ClearDiff-License.cdlic to activate.',
  ].join('\n');

  const html = `<!doctype html>
<html lang="zh-CN">
<body style="font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif; color: #1f2937; line-height: 1.6;">
  <div style="max-width: 600px; margin: 0 auto; padding: 24px; border: 1px solid #e5e7eb; border-radius: 10px;">
    <h2 style="margin-top: 0; color: #111827;">明镜比对 ClearDiff 商业授权证书</h2>
    <p>您好 <strong>${escapeHtml(licensee)}</strong>，感谢支持 ClearDiff！您的离线授权证书已作为附件 <code>ClearDiff-License.cdlic</code> 发送。</p>
    <table style="width: 100%; border-collapse: collapse; margin: 16px 0; font-size: 14px;">
      <tr><td style="padding: 6px 0; color: #6b7280;">授权编号 / License ID</td><td style="padding: 6px 0;"><strong>${escapeHtml(licenseId)}</strong></td></tr>
      ${licenseCode ? `<tr><td style="padding: 6px 0; color: #6b7280;">激活码 / Code</td><td style="padding: 6px 0;"><code>${escapeHtml(licenseCode)}</code></td></tr>` : ''}
      ${orderId ? `<tr><td style="padding: 6px 0; color: #6b7280;">订单号 / Order ID</td><td style="padding: 6px 0;">${escapeHtml(orderId)}</td></tr>` : ''}
      <tr><td style="padding: 6px 0; color: #6b7280;">版本 / Edition</td><td style="padding: 6px 0;">${escapeHtml(edition)}</td></tr>
    </table>
    <p style="font-size: 14px; color: #374151;">请打开 ClearDiff 客户端，进入「商业授权」并导入附件 <strong>ClearDiff-License.cdlic</strong> 即可完成离线激活。</p>
    <hr style="border: none; border-top: 1px solid #e5e7eb; margin: 20px 0;" />
    <p style="font-size: 13px; color: #6b7280;">Your offline certificate <strong>ClearDiff-License.cdlic</strong> is attached. Open ClearDiff &rarr; License &rarr; Import Certificate to activate.</p>
  </div>
</body>
</html>`;

  return sendTransactionalEmail(
    config,
    {
      to: params.to,
      subject,
      text,
      html,
      attachments: [
        {
          filename: 'ClearDiff-License.cdlic',
          contentType: 'application/json',
          content: Buffer.from(cdlicContent, 'utf8'),
        },
      ],
    },
    options,
  );
}

/**
 * Sends a 6-digit one-time verification code for self-service license recovery & device unbind.
 */
export async function sendRecoveryCodeEmail(config, params, options = {}) {
  const code = String(params.code || '').trim();
  const ttlMinutes = Math.max(1, Math.trunc(Number(params.ttlMinutes || 10)));
  const subject = `明镜比对 ClearDiff 自助找回验证码：${code} / ClearDiff Recovery Code`;
  const text = [
    '您正在申请 ClearDiff 授权自助找回 / 设备解绑验证码：',
    '',
    `验证码 / Verification Code: ${code}`,
    '',
    `该验证码在 ${ttlMinutes} 分钟内有效，最多可验证 5 次。如非本人操作，请忽略此邮件。`,
    '',
    `Your one-time ClearDiff recovery code is ${code}. Valid for ${ttlMinutes} minutes (up to 5 attempts).`,
  ].join('\n');

  const html = `<!doctype html>
<html lang="zh-CN">
<body style="font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif; color: #1f2937; line-height: 1.6;">
  <div style="max-width: 520px; margin: 0 auto; padding: 24px; border: 1px solid #e5e7eb; border-radius: 10px;">
    <h2 style="margin-top: 0; color: #111827;">ClearDiff 授权自助找回验证码</h2>
    <p>请在自助服务页面输入以下 6 位一次性验证码（${ttlMinutes} 分钟内有效）：</p>
    <div style="font-size: 32px; font-weight: 700; letter-spacing: 8px; padding: 14px 20px; background: #f3f4f6; border-radius: 8px; text-align: center; color: #111827; margin: 16px 0;">${escapeHtml(code)}</div>
    <p style="font-size: 13px; color: #6b7280;">Your one-time ClearDiff license recovery code is <strong>${escapeHtml(code)}</strong> (valid for ${ttlMinutes} minutes). If you did not request this, you may safely ignore this email.</p>
  </div>
</body>
</html>`;

  return sendTransactionalEmail(
    config,
    {
      to: params.to,
      subject,
      text,
      html,
    },
    options,
  );
}
