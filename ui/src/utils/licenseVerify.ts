/**
 * Pure offline Ed25519 verifier for HarmonyOS PC / Web runtimes (zero network calls).
 * Desktop (Tauri) builds delegate verification to Rust `cleardiff-core::license`.
 * Both runtimes verify the exact same `CLEARDIFF1.<payload_b64url>.<sig_b64url>` format.
 */
import type { LicenseEdition, LicenseStatusDto } from '../api/types';

export const LICENSE_PREFIX = 'CLEARDIFF1';
export const HARMONY_LICENSE_STORAGE_KEY = 'cleardiff_offline_license_v1';

/** Official production Ed25519 public verifying key (matches `crates/cleardiff-core/src/license.rs`). */
export const DEFAULT_LICENSE_PUBLIC_KEY_HEX =
  'c7bb10b015278b14ba70ba71a2d18a3e23f49862a28e6f23f6452d729f202b2d';

// SPKI DER prefix for 32-byte raw Ed25519 public key (RFC 8410)
const ED25519_SPKI_PREFIX = new Uint8Array([
  0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
]);

const ALLOWED_COMMERCIAL_EDITIONS = new Set<LicenseEdition>([
  'proYearly',
  'proLifetime',
  'team',
  'enterprise',
]);

function hexToBytes(hex: string): Uint8Array {
  const clean = hex.trim();
  if (!/^[0-9a-fA-F]{64}$/.test(clean)) {
    throw new Error('验签公钥格式无效 / Invalid Ed25519 public key hex');
  }
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i++) {
    out[i] = Number.parseInt(clean.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function base64UrlToBytes(b64url: string): Uint8Array {
  if (!b64url || !/^[A-Za-z0-9_-]+$/.test(b64url)) {
    throw new Error('授权编码格式无效 / Invalid base64url encoding');
  }
  const padded = b64url.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (b64url.length % 4)) % 4);
  const bin = atob(padded);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

export function extractLicenseTokenFromInput(raw: string): string {
  const trimmed = raw.trim().replace(/^\uFEFF/, '').trim();
  if (!trimmed) {
    throw new Error('授权凭证内容为空 / License content is empty');
  }
  if (trimmed.startsWith('{')) {
    const parsed = JSON.parse(trimmed) as { token?: string };
    if (typeof parsed.token === 'string' && parsed.token.trim().startsWith(`${LICENSE_PREFIX}.`)) {
      return parsed.token.trim();
    }
    throw new Error('授权文件缺少有效 CLEARDIFF1 令牌 / Missing valid CLEARDIFF1 token');
  }
  let inBlock = false;
  const lines: string[] = [];
  for (const line of trimmed.split(/\r?\n/)) {
    const l = line.trim();
    if (l.startsWith('-----BEGIN CLEARDIFF LICENSE-----')) {
      inBlock = true;
      continue;
    }
    if (l.startsWith('-----END CLEARDIFF LICENSE-----')) break;
    if (inBlock) lines.push(l);
    else if (l.startsWith(`${LICENSE_PREFIX}.`)) return l;
  }
  const cand = inBlock ? lines.join('') : trimmed.replace(/\s+/g, '');
  if (!cand.startsWith(`${LICENSE_PREFIX}.`)) {
    throw new Error('授权格式不正确 / Invalid CLEARDIFF1 token or .cdlic certificate');
  }
  return cand;
}

export async function verifyOfflineLicenseTokenWeb(
  raw: string,
  pubKeyHex: string = DEFAULT_LICENSE_PUBLIC_KEY_HEX,
  nowMs: number = Date.now(),
): Promise<LicenseStatusDto> {
  const token = extractLicenseTokenFromInput(raw);
  const parts = token.split('.');
  if (parts.length !== 3 || parts[0] !== LICENSE_PREFIX) {
    throw new Error('授权令牌结构不完整 / Malformed license token');
  }
  const [, payloadB64, sigB64] = parts;
  const sigBytes = base64UrlToBytes(sigB64);
  if (sigBytes.length !== 64) {
    throw new Error('授权签名长度无效 / Invalid signature length');
  }

  const rawPub = hexToBytes(pubKeyHex);
  const spki = new Uint8Array(ED25519_SPKI_PREFIX.length + rawPub.length);
  spki.set(ED25519_SPKI_PREFIX, 0);
  spki.set(rawPub, ED25519_SPKI_PREFIX.length);

  if (typeof crypto === 'undefined' || !crypto.subtle) {
    throw new Error('当前运行环境不支持本地数字证书验签 / Local certificate signature verification unavailable');
  }
  const key = await crypto.subtle.importKey('spki', spki, { name: 'Ed25519' }, false, ['verify']);
  const signingInput = new TextEncoder().encode(`${LICENSE_PREFIX}.${payloadB64}`);
  const ok = await crypto.subtle.verify(
    'Ed25519',
    key,
    new Uint8Array(sigBytes),
    new Uint8Array(signingInput),
  );
  if (!ok) {
    throw new Error('授权数字签名校验未通过 / Digital signature verification failed');
  }

  const payloadJson = new TextDecoder('utf-8').decode(base64UrlToBytes(payloadB64));
  const payload = JSON.parse(payloadJson) as {
    licenseId?: string;
    productId?: string;
    edition?: LicenseEdition;
    licensee?: string;
    email?: string;
    seats?: number;
    issuedAt?: number;
    expiresAt?: number;
    maintenanceUntil?: number;
    features?: string[];
    orderId?: string;
    notes?: string;
  };
  if (!payload.licenseId || !payload.productId || !payload.licensee || !payload.edition) {
    throw new Error('授权凭证缺少必要字段 / License payload missing required fields');
  }
  if (
    payload.productId !== 'cn.fwpt.cleardiff' &&
    !payload.productId.startsWith('cn.fwpt.cleardiff.')
  ) {
    throw new Error('授权产品标识不匹配 / Product ID mismatch');
  }
  if (!ALLOWED_COMMERCIAL_EDITIONS.has(payload.edition)) {
    throw new Error('授权版本类型无效 / Unsupported license edition');
  }

  const expiresAt = Number(payload.expiresAt ?? 0);
  if (!Number.isFinite(expiresAt) || expiresAt < 0) {
    throw new Error('授权到期时间无效 / Invalid license expiry timestamp');
  }
  if (payload.edition === 'proYearly' && expiresAt <= 0) {
    throw new Error('按年订阅授权缺少有效到期时间 / Yearly license missing expiry timestamp');
  }
  const expired = expiresAt > 0 && nowMs > expiresAt;
  return {
    state: expired ? 'expired' : 'active',
    edition: payload.edition,
    commercial: !expired,
    verifiedBySignature: true,
    licenseId: payload.licenseId,
    licensee: payload.licensee,
    email: payload.email ?? null,
    seats: Number(payload.seats ?? 1),
    issuedAt: Number(payload.issuedAt || 0),
    expiresAt,
    maintenanceUntil: Number(payload.maintenanceUntil || 0),
    features: Array.isArray(payload.features) ? payload.features : [],
    orderId: payload.orderId ?? null,
    notes: payload.notes ?? null,
    source: 'workspace',
    sourcePath: null,
    error: expired ? '商业订阅授权已到期 / Commercial subscription expired' : null,
  };
}

export function noncommercialLicenseStatus(): LicenseStatusDto {
  return {
    state: 'noncommercial',
    edition: 'noncommercial',
    commercial: false,
    verifiedBySignature: false,
    licenseId: null,
    licensee: null,
    email: null,
    seats: 0,
    issuedAt: 0,
    expiresAt: 0,
    maintenanceUntil: 0,
    features: [],
    orderId: null,
    notes: null,
    source: 'none',
    sourcePath: null,
    error: null,
  };
}
