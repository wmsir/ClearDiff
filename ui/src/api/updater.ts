import { invoke } from '@tauri-apps/api/core';

export const DOMESTIC_UPDATE_MANIFEST = 'https://fwpt.cn/downloads/cleardiff/latest.json';
export const DOMESTIC_DOWNLOAD_PAGE = 'https://fwpt.cn/cleardiff.html';
export const GITHUB_RELEASES_API = 'https://api.github.com/repos/wmsir/ClearDiff/releases/latest';
export const GITHUB_RELEASES_ALL_API = 'https://api.github.com/repos/wmsir/ClearDiff/releases?per_page=10';
export const GITHUB_RELEASES_PAGE = 'https://github.com/wmsir/ClearDiff/releases';

export type UpdateChannel = 'stable' | 'beta';

export interface UpdateCheckResult {
  currentVersion: string;
  latestVersion: string;
  hasUpdate: boolean;
  releaseUrl: string;
  releaseName: string;
  releaseNotes: string;
  publishedAt: string;
  source: 'fwpt' | 'github' | 'tauri-signed';
  channel: UpdateChannel;
  /** True when a cryptographically signed Tauri v2 updater package is ready for one-click install. */
  canOneClickInstall?: boolean;
  /** Direct platform/architecture-matched installer URL when available. */
  assetUrl?: string;
  assetName?: string;
  assetSize?: number;
}

interface ParsedSemver {
  major: number;
  minor: number;
  patch: number;
  pre: string[];
}

export function normalizeVersion(raw: string): string {
  return raw.trim().replace(/^[vV]/, '');
}

export function parseSemver(raw: string): ParsedSemver | null {
  const clean = normalizeVersion(raw).split('+')[0] ?? '';
  const [core, ...preParts] = clean.split('-');
  const nums = core.split('.');
  if (nums.length < 2 || nums.length > 3) return null;
  const major = Number(nums[0]);
  const minor = Number(nums[1]);
  const patch = nums.length === 3 ? Number(nums[2]) : 0;
  if (![major, minor, patch].every((n) => Number.isInteger(n) && n >= 0)) return null;
  const preStr = preParts.join('-').trim();
  const pre = preStr ? preStr.split('.').filter(Boolean) : [];
  return { major, minor, patch, pre };
}

/**
 * Returns > 0 if `a` is newer than `b`, 0 if equal, < 0 if older.
 */
export function compareSemver(a: string, b: string): number {
  const pa = parseSemver(a);
  const pb = parseSemver(b);
  if (!pa || !pb) {
    return normalizeVersion(a).localeCompare(normalizeVersion(b), undefined, { numeric: true });
  }
  if (pa.major !== pb.major) return pa.major - pb.major;
  if (pa.minor !== pb.minor) return pa.minor - pb.minor;
  if (pa.patch !== pb.patch) return pa.patch - pb.patch;
  if (pa.pre.length === 0 && pb.pre.length === 0) return 0;
  if (pa.pre.length === 0) return 1;
  if (pb.pre.length === 0) return -1;
  const len = Math.max(pa.pre.length, pb.pre.length);
  for (let i = 0; i < len; i++) {
    const sa = pa.pre[i];
    const sb = pb.pre[i];
    if (sa === undefined) return -1;
    if (sb === undefined) return 1;
    const na = /^\d+$/.test(sa) ? Number(sa) : null;
    const nb = /^\d+$/.test(sb) ? Number(sb) : null;
    if (na !== null && nb !== null) {
      if (na !== nb) return na - nb;
    } else if (na !== null) {
      return -1;
    } else if (nb !== null) {
      return 1;
    } else if (sa !== sb) {
      return sa < sb ? -1 : 1;
    }
  }
  return 0;
}

export function sanitizeReleaseUrl(raw: unknown, fallback: string = DOMESTIC_DOWNLOAD_PAGE): string {
  if (typeof raw === 'string') {
    const trimmed = raw.trim();
    if (
      trimmed.startsWith('https://fwpt.cn/') ||
      trimmed === 'https://fwpt.cn' ||
      trimmed.startsWith('https://github.com/wmsir/ClearDiff/')
    ) {
      return trimmed;
    }
  }
  return fallback;
}

export interface DomesticManifestPayload {
  version?: string;
  betaVersion?: string;
  releaseUrl?: string;
  betaReleaseUrl?: string;
  releaseName?: string;
  notes?: string;
  publishedAt?: string;
  pub_date?: string;
  platforms?: Record<string, { url?: string; signature?: string }>;
}

export function parseDomesticManifest(
  data: DomesticManifestPayload,
  currentVersion: string,
  channel: UpdateChannel = 'stable',
): UpdateCheckResult | null {
  const rawVer =
    channel === 'beta' && data.betaVersion && compareSemver(data.betaVersion, data.version || '0.0.0') >= 0
      ? data.betaVersion
      : data.version;
  const latestVersion = normalizeVersion(rawVer || '');
  if (!latestVersion) return null;
  const currentNorm = normalizeVersion(currentVersion);
  const rawUrl = channel === 'beta' && data.betaReleaseUrl ? data.betaReleaseUrl : data.releaseUrl;
  return {
    currentVersion: currentNorm,
    latestVersion,
    hasUpdate: compareSemver(latestVersion, currentNorm) > 0,
    releaseUrl: sanitizeReleaseUrl(rawUrl, DOMESTIC_DOWNLOAD_PAGE),
    releaseName: (data.releaseName || `v${latestVersion}`).trim(),
    releaseNotes: (data.notes || '').trim(),
    publishedAt: (data.publishedAt || data.pub_date || '').trim(),
    source: 'fwpt',
    channel,
    canOneClickInstall: Boolean(data.platforms && Object.keys(data.platforms).length > 0),
  };
}

export interface GithubReleasePayload {
  tag_name?: string;
  name?: string;
  html_url?: string;
  body?: string;
  published_at?: string;
  draft?: boolean;
  prerelease?: boolean;
}

export function parseGithubRelease(
  data: GithubReleasePayload,
  currentVersion: string,
  channel: UpdateChannel = 'stable',
): UpdateCheckResult | null {
  const latestVersion = normalizeVersion(data.tag_name || data.name || '');
  if (!latestVersion) return null;
  const currentNorm = normalizeVersion(currentVersion);
  return {
    currentVersion: currentNorm,
    latestVersion,
    hasUpdate: compareSemver(latestVersion, currentNorm) > 0,
    releaseUrl: sanitizeReleaseUrl(data.html_url, GITHUB_RELEASES_PAGE),
    releaseName: (data.name || `v${latestVersion}`).trim(),
    releaseNotes: (data.body || '').trim(),
    publishedAt: (data.published_at || '').trim(),
    source: 'github',
    channel,
  };
}

function appendCacheBuster(url: string): string {
  const sep = url.includes('?') ? '&' : '?';
  return `${url}${sep}t=${Math.floor(Date.now() / 1000)}`;
}

async function fetchJsonWithTimeout<T>(
  url: string,
  headers: Record<string, string>,
  timeoutMs: number,
): Promise<T> {
  const controller = new AbortController();
  const timer = globalThis.setTimeout(() => controller.abort(), timeoutMs);
  try {
    const resp = await fetch(url, {
      method: 'GET',
      headers,
      cache: 'no-store',
      signal: controller.signal,
    });
    if (!resp.ok) {
      throw new Error(`HTTP ${resp.status}`);
    }
    return (await resp.json()) as T;
  } finally {
    globalThis.clearTimeout(timer);
  }
}

function isTauriDesktopRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

/**
 * Checks for updates via native Rust backend in Tauri desktop (immune to WebView CORS/CSP
 * and capable of matching exact platform/arch/portable installers), falling back to
 * cache-busted JS fetch in web preview, HarmonyOS, or Node test environments.
 */
export async function checkForUpdates(
  currentVersion: string,
  channel: UpdateChannel = 'stable',
  timeoutMs = 8000,
  customEndpoint?: string | null,
): Promise<UpdateCheckResult> {
  if (isTauriDesktopRuntime()) {
    const nativeRes = await invoke<UpdateCheckResult>('check_for_update_cmd', {
      channel,
      customEndpoint: customEndpoint ?? null,
    });
    const allowCustom = Boolean(
      customEndpoint && (customEndpoint.startsWith('https://') || customEndpoint.startsWith('http://')),
    );
    return {
      ...nativeRes,
      releaseUrl: allowCustom
        ? nativeRes.releaseUrl || DOMESTIC_DOWNLOAD_PAGE
        : sanitizeReleaseUrl(nativeRes.releaseUrl, DOMESTIC_DOWNLOAD_PAGE),
      assetUrl: nativeRes.assetUrl
        ? allowCustom
          ? nativeRes.assetUrl
          : sanitizeReleaseUrl(nativeRes.assetUrl, '')
        : '',
      source: nativeRes.source === 'github' ? 'github' : 'fwpt',
      channel: nativeRes.channel === 'beta' ? 'beta' : 'stable',
    };
  }

  const manifestUrl =
    customEndpoint && (customEndpoint.startsWith('https://') || customEndpoint.startsWith('http://'))
      ? customEndpoint
      : DOMESTIC_UPDATE_MANIFEST;
  const isCustomEnterprise = manifestUrl !== DOMESTIC_UPDATE_MANIFEST;

  let domesticResult: UpdateCheckResult | null = null;
  try {
    const manifest = await fetchJsonWithTimeout<DomesticManifestPayload>(
      appendCacheBuster(manifestUrl),
      { Accept: 'application/json' },
      Math.min(timeoutMs, 5000),
    );
    domesticResult = parseDomesticManifest(manifest, currentVersion, channel);
  } catch {
    // Fall through cleanly to GitHub Releases API (unless locked to custom intranet URL)
  }

  if (isCustomEnterprise) {
    if (domesticResult) return domesticResult;
    throw new Error('Enterprise update manifest unreachable');
  }

  // Always cross-check GitHub when domestic manifest failed OR reported no newer version
  // (prevents a temporarily stale mirror from blocking updates).
  let githubResult: UpdateCheckResult | null = null;
  if (!domesticResult || !domesticResult.hasUpdate) {
    try {
      if (channel === 'beta') {
        const releases = await fetchJsonWithTimeout<GithubReleasePayload[]>(
          GITHUB_RELEASES_ALL_API,
          { Accept: 'application/vnd.github+json' },
          timeoutMs,
        );
        const candidate = (Array.isArray(releases) ? releases : []).find((r) => !r.draft);
        if (candidate) {
          githubResult = parseGithubRelease(candidate, currentVersion, 'beta');
        }
      } else {
        const data = await fetchJsonWithTimeout<GithubReleasePayload>(
          GITHUB_RELEASES_API,
          { Accept: 'application/vnd.github+json' },
          timeoutMs,
        );
        githubResult = parseGithubRelease(data, currentVersion, 'stable');
      }
    } catch {
      // Keep domestic result if GitHub is blocked/slow in Mainland China
    }
  }

  if (domesticResult && githubResult) {
    return compareSemver(githubResult.latestVersion, domesticResult.latestVersion) > 0
      ? githubResult
      : domesticResult;
  }
  if (domesticResult) return domesticResult;
  if (githubResult) return githubResult;

  throw new Error('Invalid release payload');
}

export interface SignedUpdateProgress {
  downloadedBytes: number;
  contentLength: number | null;
  phase: 'checking' | 'downloading' | 'installing' | 'done';
}

/**
 * Performs a cryptographically signed one-click update using Tauri v2's `tauri-plugin-updater`.
 * Verifies the minisign Ed25519 signature automatically before installing.
 * Returns `true` if a signed update was installed (caller should notify/relaunch), `false` if unavailable.
 */
export async function downloadAndInstallSignedUpdate(
  onProgress?: (p: SignedUpdateProgress) => void,
): Promise<{ installed: boolean; version?: string; fallbackReason?: string }> {
  if (typeof window === 'undefined' || !('__TAURI_INTERNALS__' in window)) {
    return { installed: false, fallbackReason: 'Not running in Tauri desktop runtime' };
  }
  try {
    onProgress?.({ downloadedBytes: 0, contentLength: null, phase: 'checking' });
    const mod = await import('@tauri-apps/plugin-updater');
    const update = await mod.check();
    if (!update) {
      return { installed: false, fallbackReason: 'No signed updater artifact published for this platform yet' };
    }
    let downloadedBytes = 0;
    let contentLength: number | null = null;
    await update.downloadAndInstall((event) => {
      if (event.event === 'Started') {
        contentLength = event.data.contentLength ?? null;
        onProgress?.({ downloadedBytes: 0, contentLength, phase: 'downloading' });
      } else if (event.event === 'Progress') {
        downloadedBytes += event.data.chunkLength;
        onProgress?.({ downloadedBytes, contentLength, phase: 'downloading' });
      } else if (event.event === 'Finished') {
        onProgress?.({ downloadedBytes, contentLength, phase: 'installing' });
      }
    });
    onProgress?.({ downloadedBytes, contentLength, phase: 'done' });
    return { installed: true, version: update.version };
  } catch (err) {
    return {
      installed: false,
      fallbackReason: err instanceof Error ? err.message : String(err),
    };
  }
}
