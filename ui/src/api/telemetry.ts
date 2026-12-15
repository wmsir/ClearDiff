import type { AppInfoDto } from './types';
import { isHarmonyRuntime, isTauriRuntime } from './ipc';

export const FWPT_DEVICE_PING_URL = 'https://fwpt.cn/api/v1/inquiry/device-ping';
const DEVICE_ID_STORAGE_KEY = 'fwpt_device_id';
const OPTOUT_STORAGE_KEY = 'fwpt_telemetry_optout';
const HEARTBEAT_INTERVAL_MS = 30 * 60 * 1000;
const REQUEST_TIMEOUT_MS = 5000;

function randomHex32(): string {
  const bytes = new Uint8Array(16);
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i++) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

function getOrCreateDeviceId(): string {
  try {
    const existing = localStorage.getItem(DEVICE_ID_STORAGE_KEY);
    if (existing && /^[a-zA-Z0-9._:-]{8,64}$/.test(existing)) {
      return existing;
    }
    const fresh = randomHex32();
    localStorage.setItem(DEVICE_ID_STORAGE_KEY, fresh);
    return fresh;
  } catch {
    return randomHex32();
  }
}

export function clearTelemetryDeviceId(): void {
  try {
    localStorage.removeItem(DEVICE_ID_STORAGE_KEY);
  } catch {
    // ignore storage errors
  }
}

export function isTelemetryOptedOut(): boolean {
  try {
    return localStorage.getItem(OPTOUT_STORAGE_KEY) === '1';
  } catch {
    return false;
  }
}

export function setTelemetryOptOut(optOut: boolean): void {
  try {
    if (optOut) {
      localStorage.setItem(OPTOUT_STORAGE_KEY, '1');
      // Immediately erase any locally stored random device ID when telemetry is disabled
      localStorage.removeItem(DEVICE_ID_STORAGE_KEY);
    } else {
      localStorage.removeItem(OPTOUT_STORAGE_KEY);
    }
  } catch {
    // ignore storage errors
  }
}

function normalizeOs(rawPlatform: string | undefined): string {
  const p = (rawPlatform || '').trim().toLowerCase();
  if (p.includes('win')) return 'windows';
  if (p.includes('mac') || p.includes('darwin')) return 'macos';
  if (p.includes('linux')) return 'linux';
  const ua = typeof navigator !== 'undefined' ? navigator.userAgent : '';
  if (/Windows/i.test(ua)) return 'windows';
  if (/Macintosh|Mac OS/i.test(ua)) return 'macos';
  if (/Linux/i.test(ua)) return 'linux';
  return 'web';
}

function detectChannel(info: AppInfoDto | null): string {
  if (info?.portable) return 'portable';
  if (isTauriRuntime()) return 'desktop';
  return 'web';
}

export async function pingPlatformDevice(
  info: AppInfoDto | null,
  fallbackVersion: string,
  locale?: string,
  isAllowed?: () => boolean,
): Promise<void> {
  // HarmonyOS PC & Mac App Store builds strictly never send telemetry.
  if (isHarmonyRuntime() || info?.distributionChannel === 'macAppStore') {
    clearTelemetryDeviceId();
    return;
  }
  // Strict opt-in: require explicit isAllowed() === true before creating deviceId or sending anything.
  if (!isAllowed || !isAllowed() || isTelemetryOptedOut()) {
    clearTelemetryDeviceId();
    return;
  }
  if (typeof fetch !== 'function') return;
  const controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
  const timeoutId = controller ? window.setTimeout(() => controller.abort(), REQUEST_TIMEOUT_MS) : null;
  try {
    const payload = {
      appKey: 'cleardiff',
      deviceId: getOrCreateDeviceId(),
      appVersion: (info?.version || fallbackVersion || '').trim().slice(0, 32),
      os: normalizeOs(info?.platform),
      arch: (info?.arch || '').trim().slice(0, 32),
      channel: detectChannel(info),
      locale: (locale || (typeof navigator !== 'undefined' ? navigator.language : '') || '').slice(0, 24),
    };
    await fetch(FWPT_DEVICE_PING_URL, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
      keepalive: true,
      signal: controller?.signal,
    });
  } catch {
    // Non-blocking fail-open telemetry
  } finally {
    if (timeoutId !== null) window.clearTimeout(timeoutId);
  }
}

export function startPlatformTelemetry(
  getInfo: () => AppInfoDto | null,
  fallbackVersion: string,
  getLocale: () => string,
  isAllowed?: () => boolean,
): () => void {
  if (isHarmonyRuntime()) {
    return () => {};
  }
  let disposed = false;
  const initialTimer = window.setTimeout(() => {
    if (!disposed) void pingPlatformDevice(getInfo(), fallbackVersion, getLocale(), isAllowed);
  }, 3000);
  const intervalTimer = window.setInterval(() => {
    if (!disposed) void pingPlatformDevice(getInfo(), fallbackVersion, getLocale(), isAllowed);
  }, HEARTBEAT_INTERVAL_MS);

  return () => {
    disposed = true;
    window.clearTimeout(initialTimer);
    window.clearInterval(intervalTimer);
  };
}
