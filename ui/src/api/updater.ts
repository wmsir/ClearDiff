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
  source: 'fwpt' | 'github';
  channel: UpdateChannel;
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
    publishedAt: (data.publishedAt || '').trim(),
    source: 'fwpt',
    channel,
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

/**
 * Checks for updates with domestic mirror priority (`fwpt.cn`) and automatic fallback
 * to GitHub Releases when the mirror manifest is unavailable.
 */
export async function checkForUpdates(
  currentVersion: string,
  channel: UpdateChannel = 'stable',
  timeoutMs = 8000,
): Promise<UpdateCheckResult> {
  // 1. Primary: domestic mirror manifest on fwpt.cn (fast & reliable in Mainland China)
  try {
    const manifest = await fetchJsonWithTimeout<DomesticManifestPayload>(
      DOMESTIC_UPDATE_MANIFEST,
      { Accept: 'application/json' },
      Math.min(timeoutMs, 5000),
    );
    const parsed = parseDomesticManifest(manifest, currentVersion, channel);
    if (parsed) return parsed;
  } catch {
    // Fall through cleanly to GitHub Releases API
  }

  // 2. Fallback: GitHub Releases API
  if (channel === 'beta') {
    const releases = await fetchJsonWithTimeout<GithubReleasePayload[]>(
      GITHUB_RELEASES_ALL_API,
      { Accept: 'application/vnd.github+json' },
      timeoutMs,
    );
    const candidate = (Array.isArray(releases) ? releases : []).find((r) => !r.draft);
    if (candidate) {
      const parsed = parseGithubRelease(candidate, currentVersion, 'beta');
      if (parsed) return parsed;
    }
  } else {
    const data = await fetchJsonWithTimeout<GithubReleasePayload>(
      GITHUB_RELEASES_API,
      { Accept: 'application/vnd.github+json' },
      timeoutMs,
    );
    const parsed = parseGithubRelease(data, currentVersion, 'stable');
    if (parsed) return parsed;
  }

  throw new Error('Invalid release payload');
}
